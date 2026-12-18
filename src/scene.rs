//! Описание сцены: параметры (SceneParams) + собранные данные (Scene: террейн, вода,
//! небо, объекты, материалы). Модуль собирает данные, но не рендерит; рендер знает сцену
//! через эти поля. Слайдеры GUI и флаги CLI меняют только `SceneParams`/объекты.

use std::sync::Arc;

use crate::dte::DteGraph;
use crate::env::EnvMap;
use crate::material::TerrainMaterials;
use crate::material::{Material, LAYER_GRASS, LAYER_ROCK, LAYER_SAND, LAYER_SNOW};
use crate::mesh::Mesh;
use crate::math::{Ray, V3};
use crate::noise::{fbm2, ridged2};
use crate::sky::Sky;
use crate::terrain::HeightField;

/// Форма объекта сцены (WP4): сфера или повёрнутый вокруг Y ящик.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Sphere { r: f32 },
    /// Полуразмеры (hx, hy, hz); ящик может быть повёрнут на yaw_deg вокруг Y.
    Box { half: V3 },
    /// Вертикальный усечённый конус (цилиндр при r0=r1, конус при r1≈0): низ в c.y радиуса r0,
    /// верх в c.y+h радиуса r1 (WP7). Поворот вокруг Y не влияет.
    Cylinder { r0: f32, r1: f32, h: f32 },
    /// Процедурная ель (WP7): h — высота; при сборке сцены разворачивается в ствол + 3 конуса.
    Tree { h: f32 },
    /// CSG-объект (узел 17, WP9): булева операция над двумя выпуклыми примитивами (CPU-путь).
    Csg { op: BoolOp, a: Box<CsgPrim>, b: Box<CsgPrim> },
    /// Импорт OBJ-меша (WP12, узел 22): путь к файлу в документе; при сборке сцены
    /// заменяется на `MeshData` (загруженный меш с BVH, CPU-путь).
    Mesh { file: String },
    /// Загруженный меш (только рантайм; в JSON не пишется).
    MeshData(Arc<Mesh>),
}

/// Разброс копий объекта (узел 19, инстансы): count копий (1..=32), центр в c, смещения
/// в диске радиуса radius (детерминированный хэш от seed), высота — по рельефу.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InstancesSpec {
    pub count: u32,
    pub radius: f32,
    pub seed: u32,
}

/// Булева операция CSG (узел 17, WP9).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoolOp {
    Union,
    Subtract,
    Intersect,
}

/// Примитив внутри CSG (выпуклое тело; вложенный CSG запрещён).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CsgShape {
    Sphere { r: f32 },
    Box { half: V3, yaw_deg: f32 },
    Cylinder { r0: f32, r1: f32, h: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CsgPrim {
    pub c: V3,
    pub shape: CsgShape,
}

impl CsgPrim {
    pub fn sphere(c: V3, r: f32) -> Self {
        CsgPrim { c, shape: CsgShape::Sphere { r } }
    }
    pub fn boxx(c: V3, half: V3, yaw_deg: f32) -> Self {
        CsgPrim { c, shape: CsgShape::Box { half, yaw_deg } }
    }
    pub fn cylinder(c: V3, r0: f32, r1: f32, h: f32) -> Self {
        CsgPrim { c, shape: CsgShape::Cylinder { r0, r1, h } }
    }
    pub fn bound_r(&self) -> f32 {
        match self.shape {
            CsgShape::Sphere { r } => r,
            CsgShape::Box { half, .. } => half.len(),
            CsgShape::Cylinder { r0, r1, h } => (r0.max(r1).powi(2) + h * h).sqrt(),
        }
    }
}

/// Шар метаболов (узел 18, WP9): центр и радиус влияния.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ball {
    pub c: V3,
    pub r: f32,
}

/// Группа метаболов: шары + порог изоповерхности (Σ r²/d² = threshold) + материал.
#[derive(Clone, Debug, PartialEq)]
pub struct MetaballGroup {
    pub balls: Vec<Ball>,
    pub material: Material,
    pub threshold: f32,
}

/// Правка рельефа (узел 16, Terrain Editor): применяется в `HeightField::apply_edits`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TerrainEdit {
    /// Поднять/опустить на delta (метры) с плавным спадом smoothstep к краю radius.
    Raise { x: f32, z: f32, radius: f32, delta: f32 },
    /// Подтянуть к высоте target с силой strength (0..1) и спадом к краю radius.
    Flatten { x: f32, z: f32, radius: f32, target: f32, strength: f32 },
}

impl TerrainEdit {
    pub fn center_radius(&self) -> (f32, f32, f32) {
        match *self {
            TerrainEdit::Raise { x, z, radius, .. } | TerrainEdit::Flatten { x, z, radius, .. } => (x, z, radius),
        }
    }
    /// Вклад правки в высоту точки (x, z).
    #[inline]
    pub fn apply(&self, x: f32, z: f32, h: &mut f32) {
        match *self {
            TerrainEdit::Raise { x: ex, z: ez, radius, delta } => {
                let w = edit_falloff(x, z, ex, ez, radius);
                *h += delta * w;
            }
            TerrainEdit::Flatten { x: ex, z: ez, radius, target, strength } => {
                let w = (edit_falloff(x, z, ex, ez, radius) * strength).clamp(0.0, 1.0);
                *h = *h + (target - *h) * w;
            }
        }
    }
}

#[inline]
fn edit_falloff(x: f32, z: f32, ex: f32, ez: f32, radius: f32) -> f32 {
    if !(radius > 0.0) {
        return 0.0;
    }
    let d = ((x - ex) * (x - ex) + (z - ez) * (z - ez)).sqrt();
    if d >= radius {
        return 0.0;
    }
    let t = 1.0 - d / radius;
    t * t * (3.0 - 2.0 * t)
}

/// Детерминированное [0,1) от индекса и seed (для инстансов; не зависит от платформы).
fn hash_unit(i: u32, seed: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B1) ^ seed.wrapping_mul(0x85EB_CA77);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Аффинная решётка-деформация объекта (узел 20, WP10): локальные координаты
/// `p_local = L · (p − c)`; хранит матрицу L (3×3, построчно) и обратную L⁻¹.
/// Растяжение по осям, скос (shear), поворот-масштаб: сфера → эллипсоид, бокс → параллелепипед.
/// Нормаль мира из локальной: Lᵀ·n. Только CPU-путь (GPU такие сцены отклоняет).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lattice {
    pub m: [[f32; 3]; 3],
    pub inv: [[f32; 3]; 3],
}

fn mat3_mul(m: &[[f32; 3]; 3], v: V3) -> V3 {
    V3::new(
        m[0][0] * v.x + m[0][1] * v.y + m[0][2] * v.z,
        m[1][0] * v.x + m[1][1] * v.y + m[1][2] * v.z,
        m[2][0] * v.x + m[2][1] * v.y + m[2][2] * v.z,
    )
}

impl Lattice {
    /// Проверка и обращение матрицы; |det| < 1e-4 — ошибка «вырожденная».
    pub fn new(m: [[f32; 3]; 3]) -> Result<Self, String> {
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        if !det.is_finite() || det.abs() < 1e-4 {
            return Err("lattice: вырожденная матрица (|det| < 1e-4)".into());
        }
        let d = 1.0 / det;
        let inv = [
            [
                (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * d,
                (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * d,
                (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * d,
            ],
            [
                (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * d,
                (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * d,
                (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * d,
            ],
            [
                (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * d,
                (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * d,
                (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * d,
            ],
        ];
        Ok(Lattice { m, inv })
    }
    #[inline]
    pub fn apply(&self, p: V3) -> V3 {
        mat3_mul(&self.m, p)
    }
    #[inline]
    pub fn apply_inv(&self, p: V3) -> V3 {
        mat3_mul(&self.inv, p)
    }
    /// Нормаль мира из локальной: для p_local = L·(p−c) градиент G(L(p−c)) даёт Lᵀ·n_local
    /// (а не L⁻ᵀ — та формула верна для отображения «локальное→мировое», а у нас обратное).
    pub fn normal_to_world(&self, n: V3) -> V3 {
        let m = &self.m;
        V3::new(
            m[0][0] * n.x + m[1][0] * n.y + m[2][0] * n.z,
            m[0][1] * n.x + m[1][1] * n.y + m[2][1] * n.z,
            m[0][2] * n.x + m[1][2] * n.y + m[2][2] * n.z,
        )
        .norm()
    }
    fn frob(m: &[[f32; 3]; 3]) -> f32 {
        let mut t = 0.0f32;
        for r in m {
            for v in r {
                t += v * v;
            }
        }
        t.sqrt()
    }
}

/// Объект сцены: геометрия + материал (inline; в Scene получает индекс материала).
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub c: V3,
    pub shape: Shape,
    /// Поворот вокруг Y в градусах (для сферы игнорируется).
    pub yaw_deg: f32,
    pub material: Material,
    /// Индекс в `Scene.materials`; выставляется при сборке сцены (в документе 0).
    pub mat_idx: usize,
    /// Инстансы (WP7): None — один объект.
    pub instances: Option<InstancesSpec>,
    /// Аффинная решётка-деформация (WP10): None — без деформации.
    pub lattice: Option<Lattice>,
}

impl Object {
    pub fn sphere(c: V3, r: f32, material: Material) -> Self {
        Object { c, shape: Shape::Sphere { r }, yaw_deg: 0.0, material, mat_idx: 0, instances: None, lattice: None }
    }
    pub fn boxx(c: V3, half: V3, yaw_deg: f32, material: Material) -> Self {
        Object { c, shape: Shape::Box { half }, yaw_deg, material, mat_idx: 0, instances: None, lattice: None }
    }
    /// Цилиндр/усечённый конус: низ в c.y (r0), верх в c.y+h (r1).
    pub fn cylinder(c: V3, r0: f32, r1: f32, h: f32, material: Material) -> Self {
        Object { c, shape: Shape::Cylinder { r0, r1, h }, yaw_deg: 0.0, material, mat_idx: 0, instances: None, lattice: None }
    }
    /// CSG-объект: op(a, b) с одним материалом (CPU-путь; GPU-бэкенд такие сцены отклоняет).
    /// Объект-меш из OBJ-файла (WP12): вершины меша в локальных координатах (мировые при c=0),
    /// `yaw_deg` — поворот вокруг Y, `c` — смещение.
    pub fn mesh(c: V3, file: String, yaw_deg: f32, material: Material) -> Object {
        Object { c, shape: Shape::Mesh { file }, yaw_deg, material, mat_idx: 0, instances: None, lattice: None }
    }

    pub fn csg(op: BoolOp, a: CsgPrim, b: CsgPrim, material: Material) -> Self {
        Object {
            c: V3::new(0.0, 0.0, 0.0),
            shape: Shape::Csg { op, a: Box::new(a), b: Box::new(b) },
            yaw_deg: 0.0,
            material,
            mat_idx: 0,
            instances: None, lattice: None,
        }
    }

    /// Процедурная ель высотой h (разворачивается при сборке сцены).
    pub fn tree(c: V3, h: f32) -> Self {
        Object { c, shape: Shape::Tree { h }, yaw_deg: 0.0, material: Material::default(), mat_idx: 0, instances: None, lattice: None }
    }
    /// Задать инстансы (разброс копий по диску).
    pub fn with_instances(mut self, count: u32, radius: f32, seed: u32) -> Self {
        self.instances = Some(InstancesSpec { count, radius, seed });
        self
    }
    /// Задать аффинную решётку-деформацию (узел 20, WP10).
    pub fn with_lattice(mut self, l: Lattice) -> Self {
        self.lattice = Some(l);
        self
    }
    /// Код типа для kind-карты: 2 — сфера, 4 — бокс, 5 — цилиндр/конус (0 небо, 1 рельеф, 3 вода).
    pub fn kind_id(&self) -> u8 {
        match self.shape {
            Shape::Sphere { .. } => 2,
            Shape::Box { .. } => 4,
            Shape::Cylinder { .. } | Shape::Tree { .. } => 5,
            Shape::Csg { .. } => 6,
            Shape::Mesh { .. } | Shape::MeshData(_) => 7,
        }
    }
    /// Габаритный радиус (для отбраковки/камеры).
    pub fn bound_r(&self) -> f32 {
        if let Some(lt) = &self.lattice {
            let tmp = Object {
                c: V3::new(0.0, 0.0, 0.0),
                shape: self.shape.clone(),
                yaw_deg: self.yaw_deg,
                material: self.material.clone(),
                mat_idx: self.mat_idx,
                instances: None,
                lattice: None,
            };
            return tmp.bound_r() * Lattice::frob(&lt.inv).max(1e-3);
        }
        if let Shape::Csg { a, b, .. } = &self.shape {
            return a.bound_r().max(b.bound_r());
        }
        match self.shape {
            Shape::Sphere { r } => r,
            Shape::Box { half } => half.len(),
            Shape::Cylinder { r0, r1, h } => (r0.max(r1).powi(2) + h * h).sqrt(),
            Shape::Tree { h } => h,
            Shape::Csg { .. } => 0.0,
            Shape::Mesh { .. } => 0.0,
            Shape::MeshData(ref m) => m.bound_r(),
        }
    }

    /// Ближайшее пересечение луча с объектом в (tmin, tmax): (t, нормаль в точке входа).
    /// O(1): сфера — квадратное уравнение; бокс — slab-тест в локальной системе (поворот -yaw).
    pub fn hit(&self, ray: &Ray, tmin: f32, tmax: f32) -> Option<(f32, V3)> {
        if let Some(lt) = &self.lattice {
            // деформация: считаем у недеформированного двойника в локальном кадре (t сохраняется)
            let tmp = Object {
                c: V3::new(0.0, 0.0, 0.0),
                shape: self.shape.clone(),
                yaw_deg: self.yaw_deg,
                material: self.material.clone(),
                mat_idx: self.mat_idx,
                instances: None,
                lattice: None,
            };
            // направление в локальном кадре НЕ единичное — нормируем и пересчитываем параметр:
            // |d_l| = s, t_local = s·t_world (иначе квадратное уравнение сферы врёт на масштабе)
            let dl = lt.apply(ray.d);
            let s = dl.len().max(1e-8);
            let ray_l = Ray { o: lt.apply(ray.o - self.c), d: dl * (1.0 / s) };
            let (t_l, nl) = tmp.hit(&ray_l, tmin * s, tmax * s)?;
            return Some((t_l / s, lt.normal_to_world(nl)));
        }
        if let Shape::Csg { op, a, b } = &self.shape {
            return crate::implicit::csg_hit(*op, a, b, ray, tmin, tmax);
        }
        match self.shape {
            Shape::Mesh { .. } => None,
            Shape::MeshData(ref m) => {
                let yaw = self.yaw_deg.to_radians();
                let (sy, cy) = (yaw.sin(), yaw.cos());
                let rel = ray.o - self.c;
                let lo = V3::new(cy * rel.x - sy * rel.z, rel.y, sy * rel.x + cy * rel.z);
                let ld = V3::new(cy * ray.d.x - sy * ray.d.z, ray.d.y, sy * ray.d.x + cy * ray.d.z);
                let (t, n) = m.hit(&lo, &ld, tmin, tmax)?;
                let nw = V3::new(cy * n.x + sy * n.z, n.y, -sy * n.x + cy * n.z);
                Some((t, nw.norm()))
            }
            Shape::Sphere { r } => {
                let oc = ray.o - self.c;
                let b = oc.dot(ray.d);
                let cc = oc.dot(oc) - r * r;
                let disc = b * b - cc;
                if disc < 0.0 {
                    return None;
                }
                let sq = disc.sqrt();
                let t1 = -b - sq;
                if t1 > tmin && t1 < tmax {
                    return Some((t1, (ray.o + ray.d * t1 - self.c).norm()));
                }
                let t2 = -b + sq;
                if t2 > tmin && t2 < tmax {
                    return Some((t2, (ray.o + ray.d * t2 - self.c).norm()));
                }
                None
            }
            Shape::Box { half } => {
                let yaw = self.yaw_deg.to_radians();
                let (s, c) = (yaw.sin(), yaw.cos());
                let rel = ray.o - self.c;
                // мир → локаль: поворот на -yaw вокруг Y
                let lo = V3::new(c * rel.x - s * rel.z, rel.y, s * rel.x + c * rel.z);
                let ld = V3::new(c * ray.d.x - s * ray.d.z, ray.d.y, s * ray.d.x + c * ray.d.z);
                let lo_a = [lo.x, lo.y, lo.z];
                let ld_a = [ld.x, ld.y, ld.z];
                let h_a = [half.x, half.y, half.z];
                let mut t_enter = f32::NEG_INFINITY;
                let mut t_exit = f32::INFINITY;
                let mut enter_axis = 0usize;
                let mut exit_axis = 0usize;
                for i in 0..3 {
                    if ld_a[i].abs() < 1e-9 {
                        if lo_a[i].abs() > h_a[i] {
                            return None;
                        }
                        continue;
                    }
                    let inv = 1.0 / ld_a[i];
                    let mut t1 = (-h_a[i] - lo_a[i]) * inv;
                    let mut t2 = (h_a[i] - lo_a[i]) * inv;
                    if t1 > t2 {
                        std::mem::swap(&mut t1, &mut t2);
                    }
                    if t1 > t_enter {
                        t_enter = t1;
                        enter_axis = i;
                    }
                    if t2 < t_exit {
                        t_exit = t2;
                        exit_axis = i;
                    }
                }
                if t_enter > t_exit {
                    return None;
                }
                // нормаль в локальных координатах: по оси входа (снаружи) или выхода (изнутри)
                let (t_hit, axis, sign) = if t_enter > tmin && t_enter < tmax {
                    (t_enter, enter_axis, -if ld_a[enter_axis] >= 0.0 { 1.0 } else { -1.0 })
                } else if t_exit > tmin && t_exit < tmax && t_enter <= tmin {
                    (t_exit, exit_axis, if ld_a[exit_axis] >= 0.0 { 1.0 } else { -1.0 })
                } else {
                    return None;
                };
                let mut ln = V3::default();
                match axis {
                    0 => ln.x = sign,
                    1 => ln.y = sign,
                    _ => ln.z = sign,
                }
                // локаль → мир: поворот на +yaw вокруг Y
                let nw = V3::new(c * ln.x + s * ln.z, ln.y, -s * ln.x + c * ln.z);
                Some((t_hit, nw))
            }
            Shape::Cylinder { r0, r1, h } => {
                let ox = ray.o.x - self.c.x;
                let oz = ray.o.z - self.c.z;
                let oy = ray.o.y - self.c.y;
                let (dx, dy, dz) = (ray.d.x, ray.d.y, ray.d.z);
                let k = (r1 - r0) / h;
                let rr = r0 + k * oy;
                let a = dx * dx + dz * dz - k * k * dy * dy;
                let b = 2.0 * (ox * dx + oz * dz - k * dy * rr);
                let cc = ox * ox + oz * oz - rr * rr;
                let mut best: Option<(f32, V3)> = None;
                if a.abs() > 1e-12 {
                    let disc = b * b - 4.0 * a * cc;
                    if disc >= 0.0 {
                        let sq = disc.sqrt();
                        for t in [(-b - sq) / (2.0 * a), (-b + sq) / (2.0 * a)] {
                            if t > tmin && t < tmax {
                                let y = oy + t * dy;
                                if y >= 0.0 && y <= h {
                                    let x = ox + t * dx;
                                    let z = oz + t * dz;
                                    let ry = r0 + k * y;
                                    let n = V3::new(x, -k * ry, z).norm();
                                    if best.map_or(true, |(bt, _)| t < bt) {
                                        best = Some((t, n));
                                    }
                                }
                            }
                        }
                    }
                }
                if dy.abs() > 1e-9 {
                    for (yy, rad, ny) in [(0.0f32, r0, -1.0f32), (h, r1, 1.0f32)] {
                        if rad <= 1e-6 {
                            continue;
                        }
                        let t = (yy - oy) / dy;
                        if t > tmin && t < tmax {
                            let x = ox + t * dx;
                            let z = oz + t * dz;
                            if x * x + z * z <= rad * rad && best.map_or(true, |(bt, _)| t < bt) {
                                best = Some((t, V3::new(0.0, ny, 0.0)));
                            }
                        }
                    }
                }
                best
            }
            Shape::Tree { .. } => None,
            Shape::Csg { .. } => None,
        }
    }

    /// Нормаль в точке p без возмущения (для сферы — радиальная; для бокса — по грани).
    pub fn normal_at(&self, p: V3) -> V3 {
        if let Some(lt) = &self.lattice {
            let tmp = Object {
                c: V3::new(0.0, 0.0, 0.0),
                shape: self.shape.clone(),
                yaw_deg: self.yaw_deg,
                material: self.material.clone(),
                mat_idx: self.mat_idx,
                instances: None,
                lattice: None,
            };
            let nl = tmp.normal_at(lt.apply(p - self.c));
            return lt.normal_to_world(nl);
        }
        if let Shape::Csg { a, b, .. } = &self.shape {
            if crate::implicit::prim_sdf(a, p).abs() <= crate::implicit::prim_sdf(b, p).abs() {
                return crate::implicit::prim_normal(a, p);
            }
            return crate::implicit::prim_normal(b, p);
        }
        match self.shape {
            Shape::Sphere { .. } => (p - self.c).norm(),
            Shape::Cylinder { r0, r1, h } => {
                let rel = p - self.c;
                let k = (r1 - r0) / h;
                if rel.y <= 1e-4 {
                    V3::new(0.0, -1.0, 0.0)
                } else if rel.y >= h - 1e-4 {
                    V3::new(0.0, 1.0, 0.0)
                } else {
                    V3::new(rel.x, -k * (r0 + k * rel.y), rel.z).norm()
                }
            }
            Shape::Tree { .. } => V3::new(0.0, 1.0, 0.0),
            Shape::Csg { .. } => V3::new(0.0, 1.0, 0.0),
            Shape::Mesh { .. } | Shape::MeshData(_) => V3::new(0.0, 1.0, 0.0),
            Shape::Box { half } => {
                let yaw = self.yaw_deg.to_radians();
                let (s, c) = (yaw.sin(), yaw.cos());
                let rel = p - self.c;
                let lo = V3::new(c * rel.x - s * rel.z, rel.y, s * rel.x + c * rel.z);
                let q = V3::new(
                    (lo.x / half.x.max(1e-6)).abs(),
                    (lo.y / half.y.max(1e-6)).abs(),
                    (lo.z / half.z.max(1e-6)).abs(),
                );
                let (ax, sg) = if q.x >= q.y && q.x >= q.z {
                    (0usize, if lo.x >= 0.0 { 1.0 } else { -1.0 })
                } else if q.y >= q.z {
                    (1usize, if lo.y >= 0.0 { 1.0 } else { -1.0 })
                } else {
                    (2usize, if lo.z >= 0.0 { 1.0 } else { -1.0 })
                };
                let mut ln = V3::default();
                match ax {
                    0 => ln.x = sg,
                    1 => ln.y = sg,
                    _ => ln.z = sg,
                }
                V3::new(c * ln.x + s * ln.z, ln.y, -s * ln.x + c * ln.z)
            }
        }
    }
}

/// Источник света (WP6, узел 25): точечный или прожектор.
/// Затухание: intensity / (1 + d²/radius²); прожектор дополнительно умножает на
/// smoothstep(cos(angle), cos(angle−soft), dot(−L, dir)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightKind {
    Point,
    Spot {
        /// Единичный вектор, КУДА светит прожектор.
        dir: V3,
        /// Полуугол конуса, градусы (1..89).
        angle_deg: f32,
        /// Ширина мягкого края, градусы (0..angle).
        soft_deg: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    pub pos: V3,
    pub color: V3,
    pub intensity: f32,
    /// Радиус затухания (мировые единицы).
    pub radius: f32,
    pub kind: LightKind,
}

impl Light {
    pub fn point(pos: V3, color: V3, intensity: f32, radius: f32) -> Self {
        Light { pos, color, intensity, radius, kind: LightKind::Point }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn spot(pos: V3, dir: V3, angle_deg: f32, soft_deg: f32, color: V3, intensity: f32, radius: f32) -> Self {
        Light {
            pos,
            color,
            intensity,
            radius,
            kind: LightKind::Spot { dir: dir.norm(), angle_deg, soft_deg },
        }
    }
}

/// Предел объектов в собранной Scene (с учётом елей и инстансов).
pub const MAX_SCENE_OBJECTS: usize = 160;

/// Позиции копий объекта: без инстансов — [(c, 0)], иначе count точек в диске radius
/// (детерминированный хэш от seed); высота — по рельефу с сохранением dy = c.y − h(c.x, c.z).
fn placements(o: &Object, terrain: &HeightField) -> Vec<(V3, f32)> {
    let out0 = vec![(o.c, 0.0)];
    let Some(spec) = &o.instances else {
        return out0;
    };
    let n = spec.count.clamp(1, 32) as usize;
    if n == 1 {
        return out0;
    }
    let dy = o.c.y - terrain.height_clamped(o.c.x, o.c.z);
    let r = spec.radius.max(0.0);
    let mut v = Vec::with_capacity(n);
    v.push((o.c, 0.0));
    for i in 1..n {
        let h1 = hash_unit(i as u32, spec.seed);
        let h2 = hash_unit(i as u32, spec.seed ^ 0x9E37_79B9);
        let h3 = hash_unit(i as u32, spec.seed ^ 0x85EB_CA6B);
        let ang = h1 * std::f32::consts::TAU;
        let rad = r * h2.sqrt();
        let x = (o.c.x + ang.cos() * rad).clamp(2.0, terrain.size - 2.0);
        let z = (o.c.z + ang.sin() * rad).clamp(2.0, terrain.size - 2.0);
        let y = terrain.height_clamped(x, z) + dy;
        v.push((V3::new(x, y, z), (h3 - 0.5) * 360.0));
    }
    v
}

/// Ель: ствол (усечённый цилиндр) + 3 яруса конусов; материалы — кора и хвоя.
fn expand_tree(o: &Object) -> Vec<Object> {
    let Shape::Tree { h } = o.shape else {
        return vec![o.clone()];
    };
    let bark = Material {
        albedo: V3::new(0.16, 0.10, 0.062),
        noise_scale: 0.09,
        noise_amt: 0.35,
        bump: 0.45,
        bump_scale: 0.22,
        spec: 0.06,
        gloss: 6.0,
        reflect: 0.0,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 1.0,
        ior: 1.5,
    };
    let leaf = Material {
        albedo: V3::new(0.040, 0.105, 0.032),
        noise_scale: 0.07,
        noise_amt: 0.55,
        bump: 0.90,
        bump_scale: 0.28,
        spec: 0.10,
        gloss: 14.0,
        reflect: 0.0,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 1.0,
        ior: 1.5,
    };
    let c = o.c;
    let mut v = Vec::with_capacity(4);
    v.push(Object {
        c: V3::new(c.x, c.y, c.z),
        shape: Shape::Cylinder { r0: h * 0.055, r1: h * 0.030, h: h * 0.34 },
        yaw_deg: o.yaw_deg,
        material: bark,
        mat_idx: 0,
        instances: None, lattice: None,
    });
    for (y0, r, th) in [(0.26f32, 0.30f32, 0.42f32), (0.56, 0.22, 0.34), (0.82, 0.15, 0.22)] {
        v.push(Object {
            c: V3::new(c.x, c.y + h * y0, c.z),
            shape: Shape::Cylinder { r0: h * r, r1: h * 0.012, h: h * th },
            yaw_deg: o.yaw_deg,
            material: leaf,
            mat_idx: 0,
            instances: None, lattice: None,
        });
    }
    v
}

pub struct Scene {
    pub terrain: HeightField,
    pub water_y: Option<f32>,
    pub sky: Sky,
    /// Объекты сцены (валуны/скалы/ящики); у каждого mat_idx в `materials`.
    pub objects: Vec<Object>,
    /// Материалы: [0..4] — слои рельефа (grass, sand, rock, snow), далее — материалы объектов.
    pub materials: Vec<Material>,
    /// Пороги смешения слоёв рельефа.
    pub tmats: TerrainMaterials,
    pub seed: u32,
    /// Угловой радиус солнца в радианах (0 — жёсткие тени), WP6.
    pub sun_soft_rad: f32,
    /// Метаболы (узел 18, WP9): группы шаров с порогом и материалом (CPU-путь).
    pub metaballs: Vec<MetaballGroup>,
    /// Источники света кроме солнца (WP6).
    pub lights: Vec<Light>,
    /// Карта окружения HDRI (IBL, WP6); None — аналитическое небо.
    pub env: Option<Arc<EnvMap>>,
}

/// Параметры сцены — то, что крутят слайдеры GUI и флаги CLI.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneParams {
    pub seed: u32,
    pub terrain_n: usize,
    /// Азимут солнца, градусы: 0° = +X, 90° = +Z.
    pub sun_az_deg: f32,
    /// Высота солнца над горизонтом, градусы.
    pub sun_el_deg: f32,
    pub cloud_cover: f32,
    pub sea_level: f32,
    pub water: bool,
    /// Плотность тумана на единицу расстояния.
    pub fog: f32,
    pub exposure: f32,
    pub ambient: f32,
    /// DTE-граф рельефа (WP3): если задан — высоты из 16-битной карты графа (dte.rs).
    pub terrain_dte: Option<DteGraph>,
    /// Материалы слоёв рельефа и пороги их смешения (WP4).
    pub terrain_materials: TerrainMaterials,
    /// Угловой радиус солнца (мягкость теней), градусы: 0 — жёсткие тени.
    pub sun_soft_deg: f32,
    /// Световые лучи от солнца (WP13, узел 14): 0 — выкл, 1 — норма; экранная пост-функция fx::god_rays.
    pub god_rays: f32,
    /// Дополнительные источники света (до 32).
    pub lights: Vec<Light>,
    /// Карта окружения HDRI (equirect .pfm/.exr); None — аналитическое небо.
    pub env: Option<Arc<EnvMap>>,
    /// Правки рельефа (Terrain Editor, WP7): raise/flatten поверх процедурной карты.
    pub terrain_edits: Vec<TerrainEdit>,
    /// DEM-карта высот (WP8, узел 22): если задана — заменяет процедурный рельеф.
    pub dem: Option<Arc<crate::exchange::DemGrid>>,
    /// Множитель высот DEM (метры на единицу сетки).
    pub dem_scale: f32,
    /// Группы метаболов (узел 18, WP9); до 8 групп по 16 шаров.
    pub metaballs: Vec<MetaballGroup>,
}

impl Default for SceneParams {
    fn default() -> Self {
        SceneParams {
            seed: 7,
            terrain_n: 192,
            sun_az_deg: 140.0,
            sun_el_deg: 13.0,
            cloud_cover: 0.38,
            sea_level: 14.0,
            water: true,
            fog: 0.00025,
            exposure: 1.0,
            ambient: 0.18,
            terrain_dte: None,
            terrain_materials: TerrainMaterials::default(),
            sun_soft_deg: 0.0,
            god_rays: 0.0,
            lights: Vec::new(),
            env: None,
            terrain_edits: Vec::new(),
            dem: None,
            dem_scale: 1.0,
            metaballs: Vec::new(),
        }
    }
}

impl SceneParams {
    /// Единичный вектор НА солнце из азимута/высоты.
    pub fn sun_dir(&self) -> V3 {
        let el = self.sun_el_deg.clamp(-20.0, 89.9).to_radians();
        let az = self.sun_az_deg.to_radians();
        V3::new(el.cos() * az.cos(), el.sin(), el.cos() * az.sin()).norm()
    }

    /// Скалы по умолчанию: три тёмных сферы у южного берега (привязаны к уровню моря).
    pub fn default_objects(&self) -> Vec<Object> {
        let sea = self.sea_level;
        let base = Material::boulder();
        vec![
            Object::sphere(V3::new(408.0, sea + 5.0, 896.0), 10.0, base.with_albedo(V3::new(0.12, 0.11, 0.10))),
            Object::sphere(V3::new(442.0, sea + 2.5, 922.0), 5.5, base.with_albedo(V3::new(0.10, 0.095, 0.09))),
            Object::sphere(V3::new(372.0, sea + 2.0, 934.0), 4.2, base.with_albedo(V3::new(0.11, 0.10, 0.095))),
        ]
    }

    /// Собрать сцену из параметров: рельеф (DTE или встроенный остров) → небо → объекты.
    /// O(N²·octaves) на рельеф; материалы объектов получают индексы в Scene.materials.
    pub fn build_with_objects(&self, objects: Vec<Object>) -> Scene {
        let size = 1024.0f32;
        let seed = self.seed;
        let mut terrain = if let Some(d) = &self.dem {
            crate::exchange::terrain_from_dem(d, self.terrain_n, size, self.dem_scale)
        } else {
            match &self.terrain_dte {
                Some(g) => crate::dte::heightfield(g, g.output, self.terrain_n, size, -12.0, 170.0),
                None => HeightField::from_fn(self.terrain_n, size, move |x, z| {
                    terrain_height(x, z, size, seed)
                }),
            }
        };
        terrain.apply_edits(&self.terrain_edits);
        let sea = self.sea_level;
        let sky = Sky {
            sun_dir: self.sun_dir(),
            sun_color: V3::new(1.0, 0.68, 0.40),
            sun_intensity: 3.1,
            zenith: V3::new(0.006, 0.020, 0.10),
            horizon: V3::new(0.20, 0.32, 0.52),
            ground: V3::new(0.07, 0.075, 0.085),
            ambient: self.ambient,
            cloud_cover: self.cloud_cover,
            cloud_alt: 900.0,
            cloud_seed: seed ^ 0x51ED_270B,
            cloud_drift: 0.35,
        };
        let tm = self.terrain_materials;
        let mut materials = vec![tm.grass, tm.sand, tm.rock, tm.snow];
        debug_assert_eq!(LAYER_GRASS, 0);
        debug_assert_eq!(LAYER_SAND, 1);
        debug_assert_eq!(LAYER_ROCK, 2);
        debug_assert_eq!(LAYER_SNOW, 3);
        // WP7: раскрытие елей (tree → ствол + 3 конуса) и инстансов (count копий по диску, высота по рельефу)
        let mut expanded: Vec<Object> = Vec::new();
        for o in objects {
            for (pos, dyaw) in placements(&o, &terrain) {
                let mut oo = o.clone();
                oo.instances = None;
                oo.c = pos;
                oo.yaw_deg = o.yaw_deg + dyaw;
                if matches!(oo.shape, Shape::Tree { .. }) {
                    expanded.extend(expand_tree(&oo));
                } else {
                    expanded.push(oo);
                }
            }
        }
        let mut objects = expanded;
        objects.truncate(MAX_SCENE_OBJECTS);
        for o in &mut objects {
            o.mat_idx = materials.len();
            materials.push(o.material);
        }
        let mut lights = self.lights.clone();
        lights.truncate(32);
        let mut metaballs = self.metaballs.clone();
        metaballs.truncate(8);
        for g in &mut metaballs {
            g.balls.truncate(16);
            if !(g.threshold > 0.0) {
                g.threshold = 1.0;
            }
        }
        metaballs.retain(|g| !g.balls.is_empty());
        Scene {
            terrain,
            water_y: if self.water { Some(sea) } else { None },
            sky,
            objects,
            materials,
            tmats: tm,
            seed,
            sun_soft_rad: self.sun_soft_deg.max(0.0).to_radians(),
            metaballs,
            lights,
            env: self.env.clone(),
        }
    }

    /// Сцена с объектами по умолчанию.
    pub fn build(&self) -> Scene {
        self.build_with_objects(self.default_objects())
    }
}

/// Процедурная высота острова: fBm (основа) + ridged (хребты) + island-маска.
/// Детерминирована по (x, z, seed).
pub fn terrain_height(x: f32, z: f32, size: f32, seed: u32) -> f32 {
    let u = x / size;
    let v = z / size;
    let cx = u * 2.0 - 1.0;
    let cz = v * 2.0 - 1.0;
    let d = (cx * cx + cz * cz).sqrt();
    // 1 внутри радиуса ~0.3, 0 за ~1.05
    let t = ((d - 1.05) / (0.30 - 1.05)).clamp(0.0, 1.0);
    let falloff = t * t * (3.0 - 2.0 * t);
    let base = fbm2(u * 3.1 + 3.7, v * 3.1 - 1.9, 6, seed, 2.02, 0.5);
    let ridge = ridged2(u * 2.3 + 11.3, v * 2.3 - 4.7, 6, seed ^ 0x9E37_79B9, 2.07, 0.52);
    let raw = 0.48 * base + 0.62 * ridge.powf(1.5);
    raw * falloff * 225.0 - 12.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Ray;

    #[test]
    fn sphere_hit_and_miss() {
        let o = Object::sphere(V3::new(0.0, 0.0, 0.0), 1.0, Material::new(V3::splat(0.5)));
        let hit = Ray::new(V3::new(0.0, 0.0, 5.0), V3::new(0.0, 0.0, -1.0));
        let (t, n) = o.hit(&hit, 1e-3, 1e3).expect("должен попасть");
        assert!((t - 4.0).abs() < 1e-5);
        assert!((n - V3::new(0.0, 0.0, 1.0)).len() < 1e-5, "нормаль сферы: {n:?}");
        let miss = Ray::new(V3::new(0.0, 2.0, 5.0), V3::new(0.0, 0.0, -1.0));
        assert!(o.hit(&miss, 1e-3, 1e3).is_none());
    }

    #[test]
    fn box_hit_axis_and_yaw() {
        let b = Object::boxx(V3::new(0.0, 0.0, 0.0), V3::new(2.0, 1.0, 3.0), 0.0, Material::default());
        // луч спереди по -z: вход в z=+3 → t=2 (из z=5)
        let r = Ray::new(V3::new(0.5, 0.0, 5.0), V3::new(0.0, 0.0, -1.0));
        let (t, n) = b.hit(&r, 1e-3, 1e3).expect("попадание в бокс");
        assert!((t - 2.0).abs() < 1e-5, "t={t}");
        assert!((n - V3::new(0.0, 0.0, 1.0)).len() < 1e-5, "n={n:?}");
        // мимо по x (x=3 > hx=2)
        let miss = Ray::new(V3::new(3.0, 0.0, 5.0), V3::new(0.0, 0.0, -1.0));
        assert!(b.hit(&miss, 1e-3, 1e3).is_none());
        // сверху по -y: вход в y=+1 из y=4 → t=3, нормаль +y
        let top = Ray::new(V3::new(0.0, 4.0, 0.0), V3::new(0.0, -1.0, 0.0));
        let (t2, n2) = b.hit(&top, 1e-3, 1e3).expect("сверху");
        assert!((t2 - 3.0).abs() < 1e-5 && (n2 - V3::new(0.0, 1.0, 0.0)).len() < 1e-5);
        // поворот на 90°: полуразмер (2,1,3) → мировой размах по z ±2, по x ±3
        // луч сбоку по -x на z=2.5: без поворота попадает в грань x=+2 (t=8.0, нормаль +x)…
        let side = Ray::new(V3::new(10.0, 0.0, 2.5), V3::new(-1.0, 0.0, 0.0));
        let (t3a, n3a) = b.hit(&side, 1e-3, 1e3).expect("без поворота луч проходит (|z|<3)");
        assert!((t3a - 8.0).abs() < 1e-5 && (n3a - V3::new(1.0, 0.0, 0.0)).len() < 1e-5, "t3a={t3a} n3a={n3a:?}");
        // …после поворота 90° — мимо (|z|=2.5 > 2)
        let yawed = Object::boxx(V3::new(0.0, 0.0, 0.0), V3::new(2.0, 1.0, 3.0), 90.0, Material::default());
        assert!(yawed.hit(&side, 1e-3, 1e3).is_none(), "после 90° луч на z=2.5 должен идти мимо");
        // на z=1.5 после поворота — попадает: мировая грань x=+3 (из локальной z=+3) → t=7.0, нормаль +x
        let side2 = Ray::new(V3::new(10.0, 0.0, 1.5), V3::new(-1.0, 0.0, 0.0));
        let (t3, n3) = yawed.hit(&side2, 1e-3, 1e3).expect("повёрнутый бокс ловит луч на z=1.5");
        assert!((t3 - 7.0).abs() < 1e-4, "t3={t3}");
        assert!((n3 - V3::new(1.0, 0.0, 0.0)).len() < 1e-5, "n3={n3:?}");
        // луч изнутри: выход через грань
        let inside = Ray::new(V3::new(0.0, 0.0, 0.0), V3::new(0.0, 0.0, 1.0));
        let (t4, n4) = b.hit(&inside, 1e-3, 1e3).expect("выход изнутри");
        assert!((t4 - 3.0).abs() < 1e-5 && (n4 - V3::new(0.0, 0.0, 1.0)).len() < 1e-5);
    }

    #[test]
    fn terrain_has_sea_below_and_peaks_above() {
        let s = SceneParams { terrain_n: 64, ..Default::default() }.build();
        assert!(s.terrain.max_h > 60.0, "пики слишком низкие: {}", s.terrain.max_h);
        let sea = s.water_y.unwrap();
        assert!(s.terrain.height_clamped(2.0, 2.0) < sea);
        assert!(s.terrain.height_clamped(512.0, 512.0) > sea);
    }

    #[test]
    fn default_sun_matches_original_shot() {
        let p = SceneParams::default();
        let d = p.sun_dir();
        // свет сзади-слева az 140°, el 13°: (-0.7464, 0.2250, 0.6264)
        let o = V3::new(-0.7464, 0.2250, 0.6264);
        assert!((d - o).len() < 2e-3, "sun_dir={d:?} vs {o:?}");
        assert!(d.z > 0.4 && d.x < -0.5 && d.y > 0.15 && d.y < 0.45, "свет сзади-слева, низкий: {d:?}");
        let p2 = SceneParams { sun_az_deg: 300.0, sun_el_deg: 60.0, ..Default::default() };
        assert!((p2.sun_dir() - d).len() > 0.5);
        assert!(p2.sun_dir().y > 0.85);
    }

    #[test]
    fn water_toggle_and_sea_level_affect_scene() {
        let dry = SceneParams { water: false, terrain_n: 32, ..Default::default() }.build();
        assert!(dry.water_y.is_none());
        let hi = SceneParams { sea_level: 30.0, terrain_n: 32, ..Default::default() }.build();
        assert_eq!(hi.water_y, Some(30.0));
        assert!((hi.objects[0].c.y - 35.0).abs() < 1e-4);
    }

    #[test]
    fn scene_materials_layout_and_object_indices() {
        let p = SceneParams { terrain_n: 16, ..Default::default() };
        let rock = Material::rock();
        let gold = Material { albedo: V3::new(1.0, 0.7, 0.2), reflect: 0.8, ..Material::default() };
        let objs = vec![
            Object::sphere(V3::new(100.0, 20.0, 100.0), 5.0, rock),
            Object::boxx(V3::new(200.0, 20.0, 200.0), V3::new(4.0, 3.0, 2.0), 30.0, gold),
        ];
        let s = p.build_with_objects(objs);
        assert_eq!(s.materials.len(), 4 + 2);
        assert_eq!(s.materials[LAYER_GRASS], p.terrain_materials.grass);
        assert_eq!(s.materials[LAYER_SNOW], p.terrain_materials.snow);
        assert_eq!(s.objects[0].mat_idx, 4);
        assert_eq!(s.objects[1].mat_idx, 5);
        assert_eq!(s.materials[5], gold);
        assert_eq!(s.materials[s.objects[1].mat_idx].reflect, 0.8);
    }
}

#[cfg(test)]
mod wp7_tests {
    use super::*;
    use crate::math::Ray;

    #[test]
    fn cylinder_hit_side_caps_and_cone() {
        let m = Material::default();
        let c = Object::cylinder(V3::new(0.0, 0.0, 0.0), 2.0, 2.0, 10.0, m.clone());
        // сбоку в центр: вход на x=-2
        let r = Ray { o: V3::new(-10.0, 5.0, 0.0), d: V3::new(1.0, 0.0, 0.0) };
        let (t, n) = c.hit(&r, 1e-2, 1e5).expect("бок цилиндра");
        assert!((t - 8.0).abs() < 1e-4, "t={t}");
        assert!((n - V3::new(-1.0, 0.0, 0.0)).len() < 1e-5, "n={n:?}");
        // сверху: крышка y=10, нормаль +Y
        let rd = Ray { o: V3::new(0.5, 20.0, 0.2), d: V3::new(0.0, -1.0, 0.0) };
        let (t2, n2) = c.hit(&rd, 1e-2, 1e5).expect("крышка");
        assert!((t2 - 10.0).abs() < 1e-4, "t2={t2}");
        assert!(n2.y > 0.99);
        // мимо оси
        let rm = Ray { o: V3::new(3.0, 20.0, 0.0), d: V3::new(0.0, -1.0, 0.0) };
        assert!(c.hit(&rm, 1e-2, 1e5).is_none());
        // конус r0=4 → r1=0, h=8: на y=4 радиус 2 → вход x=-2 при старте с x=-10 → t=8
        let cone = Object::cylinder(V3::new(0.0, 0.0, 0.0), 4.0, 0.0, 8.0, m);
        let r3 = Ray { o: V3::new(-10.0, 4.0, 0.0), d: V3::new(1.0, 0.0, 0.0) };
        let (t3, n3) = cone.hit(&r3, 1e-2, 1e5).expect("бок конуса");
        assert!((t3 - 8.0).abs() < 1e-3, "t3={t3}");
        assert!(n3.x < 0.8 && n3.y > 0.2, "наклонная нормаль: {n3:?}");
    }

    #[test]
    fn tree_expands_and_instances_are_deterministic() {
        let mut p = SceneParams::default();
        p.terrain_n = 48;
        let mk = || vec![Object::tree(V3::new(480.0, 30.0, 900.0), 30.0).with_instances(5, 60.0, 7)];
        let s = p.build_with_objects(mk());
        assert_eq!(s.objects.len(), 5 * 4, "5 елей × (ствол + 3 конуса)");
        assert!(s.objects.iter().all(|o| matches!(o.shape, Shape::Cylinder { .. })));
        let s2 = p.build_with_objects(mk());
        let a: Vec<V3> = s.objects.iter().map(|o| o.c).collect();
        let b: Vec<V3> = s2.objects.iter().map(|o| o.c).collect();
        assert_eq!(a, b, "инстансы детерминированы");
        assert_eq!(s.objects[0].c, V3::new(480.0, 30.0, 900.0), "первая копия — исходный центр");
        // каждая ель стоит на рельефе: низ ствола = height_clamped(x,z) + dy
        let dy = 30.0 - p.build().terrain.height_clamped(480.0, 900.0);
        let c4 = s.objects[4].c;
        let h = p.build().terrain.height_clamped(c4.x, c4.z);
        assert!((c4.y - (h + dy)).abs() < 1.0, "ель на рельефе: {} vs {}", c4.y, h + dy);
        // лимит объектов соблюдён
        let big = vec![Object::sphere(V3::new(400.0, 30.0, 900.0), 3.0, Material::default()).with_instances(32, 50.0, 1); 8];
        assert_eq!(p.build_with_objects(big).objects.len(), MAX_SCENE_OBJECTS);
    }

    #[test]
    fn terrain_edits_raise_flatten_and_bounds() {
        let mut p = SceneParams::default();
        p.terrain_n = 48;
        let base = p.build();
        let mx = base.terrain.height_clamped(480.0, 900.0);
        let far0 = base.terrain.height_clamped(120.0, 120.0);
        let mut p2 = p.clone();
        p2.terrain_edits = vec![TerrainEdit::Raise { x: 480.0, z: 900.0, radius: 60.0, delta: 20.0 }];
        let s2 = p2.build();
        let m2 = s2.terrain.height_clamped(480.0, 900.0);
        assert!(m2 > mx + 15.0 && m2 <= mx + 20.5, "центр поднят на ~delta (с учётом билинейной сетки): {mx:.1} → {m2:.1}");
        assert!((s2.terrain.height_clamped(120.0, 120.0) - far0).abs() < 1e-4, "вне радиуса — без изменений");
        assert!(s2.terrain.max_h > base.terrain.max_h - 0.01);
        // flatten приводит к target в центре
        let mut p3 = p.clone();
        p3.terrain_edits = vec![TerrainEdit::Flatten { x: 480.0, z: 900.0, radius: 40.0, target: 50.0, strength: 1.0 }];
        let s3 = p3.build();
        let h3 = s3.terrain.height_clamped(480.0, 900.0);
        assert!(h3 > mx + 12.0 && (h3 - 50.0).abs() < 6.0, "flatten тянет к target (билинейно): {mx:.1} → {h3:.1}");
        // bmax пересчитан: блок у правки содержит новую высоту
        let bi_max = s2.terrain.bmax.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(bi_max >= s2.terrain.max_h - 0.01, "bmax покрывает max_h");
    }
}

#[cfg(test)]
mod wp10_geom_tests {
    use super::*;
    use crate::math::Ray;

    #[test]
    fn lattice_ellipsoid_and_shear_normal() {
        // L = diag(0.5, 1, 1): сфера r=10 → эллипсоид с полуосью X = 20 (растяжение в 2 раза)
        let l = Lattice::new([[0.5, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]).unwrap();
        let o = Object::sphere(V3::new(0.0, 30.0, 0.0), 10.0, Material::boulder()).with_lattice(l);
        let r = Ray { o: V3::new(-40.0, 30.0, 0.0), d: V3::new(1.0, 0.0, 0.0) };
        let (t, n) = o.hit(&r, 1e-2, 1e5).expect("эллипсоид");
        assert!((t - 20.0).abs() < 1e-3, "вход x=−20: t={t}");
        assert!(n.x < -0.99, "нормаль −x: {n:?}");
        let ry = Ray { o: V3::new(0.0, 60.0, 0.0), d: V3::new(0.0, -1.0, 0.0) };
        let (ty, ny) = o.hit(&ry, 1e-2, 1e5).expect("верх эллипсоида");
        assert!((ty - 20.0).abs() < 1e-3, "t={ty}");
        assert!(ny.y > 0.99, "нормаль +Y: {ny:?}");
        let rz = Ray { o: V3::new(0.0, 30.0, -30.0), d: V3::new(0.0, 0.0, 1.0) };
        let (tz, nz) = o.hit(&rz, 1e-2, 1e5).expect("бок эллипсоида");
        assert!((tz - 20.0).abs() < 1e-3, "t={tz}");
        assert!(nz.z < -0.99);
        // вне эллипсоида: луч по x на y=30+12 (за полуосью Y=10) мимо
        let rmiss = Ray { o: V3::new(-40.0, 42.0, 0.0), d: V3::new(1.0, 0.0, 0.0) };
        assert!(o.hit(&rmiss, 1e-2, 1e5).is_none());

        // скос L=[[1,0,.5],[0,1,0],[0,0,1]]: x_l = x + 0.5z — наклонены грани X (грани Z остались
        // плоскостями z=±5). Луч по +X входит в наклонную грань X: нормаль Lᵀ(−1,0,0) ~ (−0.8944, 0, −0.4472)
        let sh = Lattice::new([[1.0, 0.0, 0.5], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]).unwrap();
        let b = Object::boxx(V3::new(0.0, 0.0, 0.0), V3::new(5.0, 5.0, 5.0), 0.0, Material::rock()).with_lattice(sh);
        let rx = Ray { o: V3::new(-20.0, 0.0, 0.0), d: V3::new(1.0, 0.0, 0.0) };
        let (tsh, nsh) = b.hit(&rx, 1e-2, 1e5).expect("скошенный бокс");
        assert!((tsh - 15.0).abs() < 1e-3, "t={tsh}");
        assert!((nsh.x + 0.8944272).abs() < 1e-3 && (nsh.z + 0.4472136).abs() < 1e-3, "наклонная нормаль: {nsh:?}");
        // луч по +Z входит в грань z=−5 — она не наклонена, нормаль ровно −Z
        let rz2 = Ray { o: V3::new(0.0, 0.0, -20.0), d: V3::new(0.0, 0.0, 1.0) };
        let (tz2, nz2) = b.hit(&rz2, 1e-2, 1e5).unwrap();
        assert!((tz2 - 15.0).abs() < 1e-3, "t={tz2}");
        assert!(nz2.z < -0.99 && nz2.x.abs() < 1e-4, "грань Z без наклона: {nz2:?}");
        // без деформации та же грань X даёт ровно −X
        let b0 = Object::boxx(V3::new(0.0, 0.0, 0.0), V3::new(5.0, 5.0, 5.0), 0.0, Material::rock());
        let (_, n0) = b0.hit(&rx, 1e-2, 1e5).unwrap();
        assert!(n0.x < -0.99 && n0.z.abs() < 1e-4, "{n0:?}");
    }
}
