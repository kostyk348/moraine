//! Описание сцены: параметры (SceneParams) + собранные данные (Scene: террейн, вода,
//! небо, объекты, материалы). Модуль собирает данные, но не рендерит; рендер знает сцену
//! через эти поля. Слайдеры GUI и флаги CLI меняют только `SceneParams`/объекты.

use std::sync::Arc;

use crate::dte::DteGraph;
use crate::env::EnvMap;
use crate::material::TerrainMaterials;
use crate::material::{Material, LAYER_GRASS, LAYER_ROCK, LAYER_SAND, LAYER_SNOW};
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
}

impl Object {
    pub fn sphere(c: V3, r: f32, material: Material) -> Self {
        Object { c, shape: Shape::Sphere { r }, yaw_deg: 0.0, material, mat_idx: 0 }
    }
    pub fn boxx(c: V3, half: V3, yaw_deg: f32, material: Material) -> Self {
        Object { c, shape: Shape::Box { half }, yaw_deg, material, mat_idx: 0 }
    }
    /// Код типа для kind-карты: 2 — сфера, 4 — бокс (0 небо, 1 рельеф, 3 вода).
    pub fn kind_id(&self) -> u8 {
        match self.shape {
            Shape::Sphere { .. } => 2,
            Shape::Box { .. } => 4,
        }
    }
    /// Габаритный радиус (для отбраковки/камеры).
    pub fn bound_r(&self) -> f32 {
        match self.shape {
            Shape::Sphere { r } => r,
            Shape::Box { half } => half.len(),
        }
    }

    /// Ближайшее пересечение луча с объектом в (tmin, tmax): (t, нормаль в точке входа).
    /// O(1): сфера — квадратное уравнение; бокс — slab-тест в локальной системе (поворот -yaw).
    pub fn hit(&self, ray: &Ray, tmin: f32, tmax: f32) -> Option<(f32, V3)> {
        match self.shape {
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
        }
    }

    /// Нормаль в точке p без возмущения (для сферы — радиальная; для бокса — по грани).
    pub fn normal_at(&self, p: V3) -> V3 {
        match self.shape {
            Shape::Sphere { .. } => (p - self.c).norm(),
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
    /// Дополнительные источники света (до 32).
    pub lights: Vec<Light>,
    /// Карта окружения HDRI (equirect .pfm/.exr); None — аналитическое небо.
    pub env: Option<Arc<EnvMap>>,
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
            lights: Vec::new(),
            env: None,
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
        let terrain = match &self.terrain_dte {
            Some(g) => crate::dte::heightfield(g, g.output, self.terrain_n, size, -12.0, 170.0),
            None => HeightField::from_fn(self.terrain_n, size, move |x, z| {
                terrain_height(x, z, size, seed)
            }),
        };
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
        let mut objects = objects;
        objects.truncate(64);
        for o in &mut objects {
            o.mat_idx = materials.len();
            materials.push(o.material);
        }
        let mut lights = self.lights.clone();
        lights.truncate(32);
        Scene {
            terrain,
            water_y: if self.water { Some(sea) } else { None },
            sky,
            objects,
            materials,
            tmats: tm,
            seed,
            sun_soft_rad: self.sun_soft_deg.max(0.0).to_radians(),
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
