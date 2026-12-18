//! Импорт OBJ-мешей (WP12, узел 22): парсер `v`/`f` (с `v/vt/vn`, отрицательными индексами,
//! триангуляцией веером), BVH по треугольникам (median-split по длинной оси центроидов) и
//! пересечение луча (Möller–Trumbore, двустороннее). Только CPU-путь: GPU-бэкенд такие сцены
//! отклоняет до инициализации (как CSG/metaballs/lattice).
//!
//! Оценки: парсер O(N); BVH O(N log N) построение (копия центроидов), память ~2 узла/лист;
//! пересечение O(log N) в среднем, худший случай O(N) (вырожденная геометрия).
//! Кэш загруженных мешей — глобальный `OnceLock<Mutex<HashMap<путь, Arc<Mesh>>>>`
//! (файл читается один раз за процесс; правка файла подхватится после перезапуска).

use crate::math::V3;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, Debug)]
pub struct Tri {
    pub a: V3,
    pub b: V3,
    pub c: V3,
}

#[derive(Clone, Copy, Debug)]
pub struct BvhNode {
    pub min: V3,
    pub max: V3,
    pub left: i32,
    pub right: i32,
    pub start: u32,
    pub count: u32,
}

pub struct Mesh {
    pub name: String,
    pub tris: Vec<Tri>,
    /// Индексы треугольников в порядке обхода листьев BVH.
    pub order: Vec<u32>,
    pub nodes: Vec<BvhNode>,
    pub min: V3,
    pub max: V3,
}

impl PartialEq for Mesh {
    /// Сравнение только по идентичности (в документах меши не хранятся — там путь к файлу).
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone, Copy)]
struct Tb {
    min: V3,
    max: V3,
    cen: V3,
}

#[inline]
fn tb_of(t: &Tri) -> Tb {
    let min = V3::new(t.a.x.min(t.b.x).min(t.c.x), t.a.y.min(t.b.y).min(t.c.y), t.a.z.min(t.b.z).min(t.c.z));
    let max = V3::new(t.a.x.max(t.b.x).max(t.c.x), t.a.y.max(t.b.y).max(t.c.y), t.a.z.max(t.b.z).max(t.c.z));
    Tb { min, max, cen: (min + max) * 0.5 }
}

impl Mesh {
    pub fn empty(name: &str) -> Mesh {
        Mesh {
            name: name.to_string(),
            tris: Vec::new(),
            order: Vec::new(),
            nodes: Vec::new(),
            min: V3::new(0.0, 0.0, 0.0),
            max: V3::new(0.0, 0.0, 0.0),
        }
    }

    /// Габаритный радиус вокруг локального начала координат.
    pub fn bound_r(&self) -> f32 {
        self.min.len().max(self.max.len())
    }

    /// Разбор OBJ-текста: `v x y z`, `f a b c [d…]` (индексы 1-based, отрицательные — от конца;
    /// формы `a`, `a/b`, `a//b`, `a/b/c`). Прочее (`vt`, `vn`, `o`, `g`, `usemtl`, `#`) пропускается.
    pub fn parse_obj(text: &str, name: &str) -> Result<Mesh, String> {
        let mut verts: Vec<V3> = Vec::new();
        let mut tris: Vec<Tri> = Vec::new();
        for (ln0, raw) in text.lines().enumerate() {
            let ln = ln0 + 1;
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut it = line.split_whitespace();
            match it.next().unwrap_or("") {
                "v" => {
                    let mut c = [0f32; 3];
                    for i in 0..3 {
                        let s = it.next().ok_or_else(|| format!("строка {ln}: у «v» меньше 3 координат"))?;
                        let v: f32 = s.parse().map_err(|_| format!("строка {ln}: «{s}» не число"))?;
                        if !v.is_finite() {
                            return Err(format!("строка {ln}: координата не конечная"));
                        }
                        c[i] = v;
                    }
                    verts.push(V3::new(c[0], c[1], c[2]));
                }
                "f" => {
                    let mut idx: Vec<usize> = Vec::new();
                    for s in it {
                        let first = s.split('/').next().unwrap_or("");
                        let n: i64 = first
                            .parse()
                            .map_err(|_| format!("строка {ln}: «{s}» не индекс"))?;
                        if n == 0 {
                            return Err(format!("строка {ln}: индекс 0 недопустим (1-based)"));
                        }
                        let vi = if n > 0 { n - 1 } else { verts.len() as i64 + n };
                        if vi < 0 || vi as usize >= verts.len() {
                            return Err(format!(
                                "строка {ln}: индекс {n} вне диапазона (вершин {})",
                                verts.len()
                            ));
                        }
                        idx.push(vi as usize);
                    }
                    if idx.len() < 3 {
                        return Err(format!("строка {ln}: у грани меньше 3 вершин"));
                    }
                    for k in 1..idx.len() - 1 {
                        let (a, b, c) = (verts[idx[0]], verts[idx[k]], verts[idx[k + 1]]);
                        tris.push(Tri { a, b, c });
                    }
                }
                _ => {}
            }
        }
        if tris.is_empty() {
            return Err("в OBJ нет граней (f)".to_string());
        }
        let tbs: Vec<Tb> = tris.iter().map(tb_of).collect();
        let mut mn = tbs[0].min;
        let mut mx = tbs[0].max;
        for t in &tbs {
            mn = V3::new(mn.x.min(t.min.x), mn.y.min(t.min.y), mn.z.min(t.min.z));
            mx = V3::new(mx.x.max(t.max.x), mx.y.max(t.max.y), mx.z.max(t.max.z));
        }
        let mut order: Vec<u32> = (0..tris.len() as u32).collect();
        let mut nodes: Vec<BvhNode> = Vec::with_capacity(tris.len() * 2);
        build_rec(&tbs, &mut order, 0, &mut nodes);
        Ok(Mesh { name: name.to_string(), tris, order, nodes, min: mn, max: mx })
    }

    /// Ближайшее пересечение луча (единичное d) с мешем: (t, нормаль, обращённая к лучу).
    pub fn hit(&self, o: &V3, d: &V3, tmin: f32, tmax: f32) -> Option<(f32, V3)> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut stack = [0i32; 64];
        let mut sp = 0usize;
        stack[sp] = 0;
        sp += 1;
        let mut best_t = tmax;
        let mut best_n: Option<V3> = None;
        while sp > 0 {
            sp -= 1;
            let ni = stack[sp];
            if ni < 0 || ni as usize >= self.nodes.len() {
                continue;
            }
            let n = &self.nodes[ni as usize];
            let mut t0 = tmin;
            let mut t1 = best_t;
            if !slab(o, d, &n.min, &n.max, &mut t0, &mut t1) {
                continue;
            }
            if n.count > 0 {
                for k in n.start..n.start + n.count {
                    let ti = self.order[k as usize] as usize;
                    if ti >= self.tris.len() {
                        continue;
                    }
                    let tr = &self.tris[ti];
                    if let Some((t, nrm)) = tri_hit(o, d, tr, tmin, best_t) {
                        if t < best_t {
                            best_t = t;
                            best_n = Some(nrm);
                        }
                    }
                }
            }
            if sp + 2 > stack.len() {
                continue; // защита от переполнения стека на вырожденном дереве
            }
            if n.left >= 0 {
                stack[sp] = n.left;
                sp += 1;
            }
            if n.right >= 0 {
                stack[sp] = n.right;
                sp += 1;
            }
        }
        best_n.map(|n| (best_t, n))
    }
}

fn build_rec(tbs: &[Tb], order: &mut [u32], base: u32, nodes: &mut Vec<BvhNode>) -> i32 {
    let id = nodes.len() as i32;
    nodes.push(BvhNode { min: V3::new(0.0, 0.0, 0.0), max: V3::new(0.0, 0.0, 0.0), left: -1, right: -1, start: 0, count: 0 });
    let mut mn = V3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut mx = V3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut cmn = V3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut cmx = V3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &i in order.iter() {
        let t = &tbs[i as usize];
        mn = V3::new(mn.x.min(t.min.x), mn.y.min(t.min.y), mn.z.min(t.min.z));
        mx = V3::new(mx.x.max(t.max.x), mx.y.max(t.max.y), mx.z.max(t.max.z));
        cmn = V3::new(cmn.x.min(t.cen.x), cmn.y.min(t.cen.y), cmn.z.min(t.cen.z));
        cmx = V3::new(cmx.x.max(t.cen.x), cmx.y.max(t.cen.y), cmx.z.max(t.cen.z));
    }
    if order.len() <= 4 {
        nodes[id as usize] = BvhNode { min: mn, max: mx, left: -1, right: -1, start: base, count: order.len() as u32 };
        return id;
    }
    let ex = cmx.x - cmn.x;
    let ey = cmx.y - cmn.y;
    let ez = cmx.z - cmn.z;
    let axis = if ex >= ey && ex >= ez { 0 } else if ey >= ez { 1 } else { 2 };
    let mid = order.len() / 2;
    order.sort_by(|&a, &b| {
        let ca = &tbs[a as usize].cen;
        let cb = &tbs[b as usize].cen;
        let (va, vb) = match axis {
            0 => (ca.x, cb.x),
            1 => (ca.y, cb.y),
            _ => (ca.z, cb.z),
        };
        va.partial_cmp(&vb).unwrap_or(std::cmp::Ordering::Equal)
    });
    let (lo, hi) = order.split_at_mut(mid);
    let left = build_rec(tbs, lo, base, nodes);
    let right = build_rec(tbs, hi, base + mid as u32, nodes);
    nodes[id as usize] = BvhNode { min: mn, max: mx, left, right, start: 0, count: 0 };
    id
}

#[inline]
fn axis_slab(o: f32, d: f32, mn: f32, mx: f32, t0: &mut f32, t1: &mut f32) -> bool {
    if d.abs() < 1e-12 {
        return o >= mn && o <= mx;
    }
    let inv = 1.0 / d;
    let mut a = (mn - o) * inv;
    let mut b = (mx - o) * inv;
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    if a > *t0 {
        *t0 = a;
    }
    if b < *t1 {
        *t1 = b;
    }
    *t0 <= *t1
}

#[inline]
fn slab(o: &V3, d: &V3, mn: &V3, mx: &V3, t0: &mut f32, t1: &mut f32) -> bool {
    axis_slab(o.x, d.x, mn.x, mx.x, t0, t1)
        && axis_slab(o.y, d.y, mn.y, mx.y, t0, t1)
        && axis_slab(o.z, d.z, mn.z, mx.z, t0, t1)
}

/// Möller–Trumbore, без отсечения обратных сторон; нормаль обращается к лучу.
#[inline]
fn tri_hit(o: &V3, d: &V3, t: &Tri, tmin: f32, tmax: f32) -> Option<(f32, V3)> {
    let e1 = t.b - t.a;
    let e2 = t.c - t.a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-10 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = *o - t.a;
    let u = tv.dot(p) * inv;
    if !(-1e-6..=1.0 + 1e-6).contains(&u) {
        return None;
    }
    let q = tv.cross(e1);
    let v = d.dot(q) * inv;
    if v < -1e-6 || u + v > 1.0 + 1e-6 {
        return None;
    }
    let tt = e2.dot(q) * inv;
    if tt <= tmin || tt >= tmax {
        return None;
    }
    let mut n = e1.cross(e2).norm();
    if n.dot(*d) > 0.0 {
        n = n * -1.0;
    }
    Some((tt, n))
}

fn cache() -> &'static Mutex<HashMap<String, Arc<Mesh>>> {
    static C: OnceLock<Mutex<HashMap<String, Arc<Mesh>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Загрузить OBJ из файла (с кэшем по пути в пределах процесса).
pub fn load_cached(path: &str) -> Result<Arc<Mesh>, String> {
    if let Ok(g) = cache().lock() {
        if let Some(m) = g.get(path) {
            return Ok(m.clone());
        }
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("не удалось прочитать «{path}»: {e}"))?;
    let name = std::path::Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string());
    let m = Arc::new(Mesh::parse_obj(&text, &name)?);
    if let Ok(mut g) = cache().lock() {
        g.insert(path.to_string(), m.clone());
    }
    Ok(m)
}

impl std::fmt::Debug for Mesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mesh({}, {} tris)", self.name, self.tris.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUBE: &str = "\
# единичный куб 2x2x2 в начале координат
v -1 -1 -1
v 1 -1 -1
v 1 1 -1
v -1 1 -1
v -1 -1 1
v 1 -1 1
v 1 1 1
v -1 1 1
f 1 4 3 2
f 5 6 7 8
f 1 2 6 5
f 2 3 7 6
f 3 4 8 7
f 4 1 5 8
";

    #[test]
    fn cube_hit_miss_and_normals() {
        let m = Mesh::parse_obj(CUBE, "cube.obj").unwrap();
        assert_eq!(m.tris.len(), 12);
        assert!((m.min.x + 1.0).abs() < 1e-6 && (m.max.z - 1.0).abs() < 1e-6);
        let (t, n) = m.hit(&V3::new(0.0, 0.0, -5.0), &V3::new(0.0, 0.0, 1.0), 1e-3, 1e3).unwrap();
        assert!((t - 4.0).abs() < 1e-4, "t={t}");
        assert!(n.z < -0.99, "нормаль −Z: {n:?}");
        // с другой стороны — нормаль +Z
        let (t2, n2) = m.hit(&V3::new(0.0, 0.0, 5.0), &V3::new(0.0, 0.0, -1.0), 1e-3, 1e3).unwrap();
        assert!((t2 - 4.0).abs() < 1e-4, "t={t2}");
        assert!(n2.z > 0.99, "нормаль +Z: {n2:?}");
        // сверху вниз — крышка y=1
        let (t3, n3) = m.hit(&V3::new(0.0, 5.0, 0.0), &V3::new(0.0, -1.0, 0.0), 1e-3, 1e3).unwrap();
        assert!((t3 - 4.0).abs() < 1e-4, "t={t3}");
        assert!(n3.y > 0.99, "{n3:?}");
        // мимо
        assert!(m.hit(&V3::new(3.0, 0.0, -5.0), &V3::new(0.0, 0.0, 1.0), 1e-3, 1e3).is_none());
        // tmax меньше расстояния — мимо
        assert!(m.hit(&V3::new(0.0, 0.0, -5.0), &V3::new(0.0, 0.0, 1.0), 1e-3, 3.9).is_none());
        // пустой меш не падает
        let e = Mesh::empty("e");
        assert!(e.hit(&V3::new(0.0, 0.0, 0.0), &V3::new(0.0, 0.0, 1.0), 1e-3, 1e3).is_none());
        let _ = e.bound_r();
    }

    #[test]
    fn parse_forms_negative_indices_and_errors() {
        // v/vt/vn, отрицательные индексы, треугольник
        let txt = "v 0 0 0\nv 4 0 0\nv 0 4 0\nvt 0 0\nvn 0 0 1\nf 1/1/1 2/1/1 3/1/1\nf -3/1 -2/1 -1/1\n";
        let m = Mesh::parse_obj(txt, "t.obj").unwrap();
        assert_eq!(m.tris.len(), 2);
        // треугольник в плоскости z=0: луч вдоль −Z попадает в (1, 1, 0)
        let (t, n) = m.hit(&V3::new(1.0, 1.0, 3.0), &V3::new(0.0, 0.0, -1.0), 1e-3, 1e3).unwrap();
        assert!((t - 3.0).abs() < 1e-4, "t={t}");
        assert!(n.z > 0.99, "нормаль к лучу: {n:?}");
        assert!(m.hit(&V3::new(3.0, 3.0, 3.0), &V3::new(0.0, 0.0, -1.0), 1e-3, 1e3).is_none());

        // ошибки с номерами строк
        let e = Mesh::parse_obj("v 0 0 0\nv 1 0 0\nf 1 2 3\n", "b.obj").unwrap_err();
        assert!(e.contains("строка 3") && e.contains("вне диапазона"), "{e}");
        let e = Mesh::parse_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 0\n", "b.obj").unwrap_err();
        assert!(e.contains("индекс 0"), "{e}");
        let e = Mesh::parse_obj("v 0 0\n", "b.obj").unwrap_err();
        assert!(e.contains("строка 1") && e.contains("меньше 3"), "{e}");
        let e = Mesh::parse_obj("v a 0 0\n", "b.obj").unwrap_err();
        assert!(e.contains("не число"), "{e}");
        let e = Mesh::parse_obj("v 0 0 0\nf 1 1\n", "b.obj").unwrap_err();
        assert!(e.contains("меньше 3 вершин"), "{e}");
        let e = Mesh::parse_obj("v 0 0 0\n", "b.obj").unwrap_err();
        assert!(e.contains("нет граней"), "{e}");
    }

    #[test]
    fn bvh_handles_many_tris_in_grid() {
        // сетка 10×6×2 = 120 треугольников (две пластины-«пола»)
        let mut txt = String::new();
        let (nx, nz) = (10usize, 6usize);
        for z in 0..=nz {
            for x in 0..=nx {
                txt.push_str(&format!("v {} {} {}\n", x as f32 * 0.5, 0.0, z as f32 * 0.5));
            }
        }
        let stride = nx + 1;
        for z in 0..nz {
            for x in 0..nx {
                let a = z * stride + x + 1;
                let b = a + 1;
                let c = a + stride;
                let d = c + 1;
                txt.push_str(&format!("f {a} {b} {d}\nf {a} {d} {c}\n"));
            }
        }
        let m = Mesh::parse_obj(&txt, "grid.obj").unwrap();
        assert_eq!(m.tris.len(), nx * nz * 2);
        // луч сверху вниз в x=2.3, z=1.2 → y=0, t=10 при старте с y=10
        let (t, n) = m.hit(&V3::new(2.3, 10.0, 1.2), &V3::new(0.0, -1.0, 0.0), 1e-3, 1e3).unwrap();
        assert!((t - 10.0).abs() < 1e-4, "t={t}");
        assert!(n.y > 0.99, "{n:?}");
        assert!(m.hit(&V3::new(-1.0, 10.0, 1.2), &V3::new(0.0, -1.0, 0.0), 1e-3, 1e3).is_none());
        // все лучи по сетке попадают
        let mut hits = 0;
        for z in 0..nz {
            for x in 0..nx {
                let px = x as f32 * 0.5 + 0.25;
                let pz = z as f32 * 0.5 + 0.25;
                if m.hit(&V3::new(px, 5.0, pz), &V3::new(0.0, -1.0, 0.0), 1e-3, 1e3).is_some() {
                    hits += 1;
                }
            }
        }
        assert_eq!(hits, nx * nz);
    }
}
