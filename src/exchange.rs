//! Обмен сцены с внешним миром (WP8, узел 22): экспорт OBJ (рельеф + примитивы сцены)
//! и DEM в Esri ASCII grid (.asc): экспорт/импорт как карта высот рельефа.
//! Только свои форматы текста; без внешних крейтов. Импорт треугольных OBJ-мешей не
//! поддерживается (у рендера нет BVH по треугольникам) — это отражено в паритете.

use crate::math::V3;
use crate::scene::{Object, Scene, Shape};
use crate::terrain::HeightField;

/// Результат экспорта OBJ: текст + счётчики.
pub struct ObjExport {
    pub text: String,
    pub verts: usize,
    pub faces: usize,
}

fn fmt_f(v: f32) -> String {
    // компактно и детерминированно
    let s = format!("{v:.5}");
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s.is_empty() || s == "-0" { "0".to_string() } else { s }
}

struct Mesh {
    verts: Vec<V3>,
    /// Грани: 3 или 4 индекса (0-based внутри Mesh).
    faces: Vec<Vec<usize>>,
}

fn push_quad(faces: &mut Vec<Vec<usize>>, a: usize, b: usize, c: usize, d: usize) {
    faces.push(vec![a, b, c, d]);
}

fn sphere_mesh(c: V3, r: f32, seg_u: usize, seg_v: usize) -> Mesh {
    let mut verts = Vec::new();
    let mut faces = Vec::new();
    let su = seg_u.max(6);
    let sv = seg_v.max(4);
    // верхний полюс (0), затем кольца, затем нижний полюс
    let top = verts.len();
    verts.push(c + V3::new(0.0, r, 0.0));
    let mut rings: Vec<usize> = Vec::new();
    for iv in 1..sv {
        let phi = std::f32::consts::PI * iv as f32 / sv as f32; // 0..pi
        let y = phi.cos();
        let rr = phi.sin();
        let start = verts.len();
        for iu in 0..su {
            let th = std::f32::consts::TAU * iu as f32 / su as f32;
            verts.push(c + V3::new(r * rr * th.cos(), r * y, r * rr * th.sin()) * 1.0);
        }
        rings.push(start);
    }
    let bot = verts.len();
    verts.push(c - V3::new(0.0, r, 0.0));
    // верхняя шапка
    let r0 = rings[0];
    for iu in 0..su {
        let a = r0 + iu;
        let b = r0 + (iu + 1) % su;
        faces.push(vec![top, b, a]);
    }
    // пояса
    for k in 0..rings.len() - 1 {
        let (ra, rb) = (rings[k], rings[k + 1]);
        for iu in 0..su {
            let i0 = iu;
            let i1 = (iu + 1) % su;
            push_quad(&mut faces, ra + i0, ra + i1, rb + i1, rb + i0);
        }
    }
    // нижняя шапка
    let rl = *rings.last().unwrap();
    for iu in 0..su {
        let a = rl + iu;
        let b = rl + (iu + 1) % su;
        faces.push(vec![bot, a, b]);
    }
    Mesh { verts, faces }
}

fn box_mesh(c: V3, half: V3, yaw_deg: f32) -> Mesh {
    let yaw = yaw_deg.to_radians();
    let (s, co) = (yaw.sin(), yaw.cos());
    let rot = |p: V3| -> V3 { V3::new(co * p.x + s * p.z, p.y, -s * p.x + co * p.z) };
    let mut verts = Vec::with_capacity(8);
    for &sy in &[-1.0f32, 1.0] {
        for &sz in &[-1.0f32, 1.0] {
            for &sx in &[-1.0f32, 1.0] {
                verts.push(c + rot(V3::new(sx * half.x, sy * half.y, sz * half.z)));
            }
        }
    }
    // индексы: idx = y*4 + z*2 + x (x,y,z ∈ {0,1} где 0 = -half)
    let idx = |x: usize, y: usize, z: usize| -> usize { y * 4 + z * 2 + x };
    let mut faces = Vec::with_capacity(6);
    // +x (x=1): нормаль +x — против часовой при взгляде с +x
    faces.push(vec![idx(1, 0, 0), idx(1, 1, 0), idx(1, 1, 1), idx(1, 0, 1)]);
    // -x (x=0)
    faces.push(vec![idx(0, 0, 1), idx(0, 1, 1), idx(0, 1, 0), idx(0, 0, 0)]);
    // +y (y=1)
    faces.push(vec![idx(0, 1, 0), idx(0, 1, 1), idx(1, 1, 1), idx(1, 1, 0)]);
    // -y (y=0)
    faces.push(vec![idx(0, 0, 1), idx(0, 0, 0), idx(1, 0, 0), idx(1, 0, 1)]);
    // +z (z=1)
    faces.push(vec![idx(0, 0, 1), idx(1, 0, 1), idx(1, 1, 1), idx(0, 1, 1)]);
    // -z (z=0)
    faces.push(vec![idx(0, 1, 0), idx(1, 1, 0), idx(1, 0, 0), idx(0, 0, 0)]);
    Mesh { verts, faces }
}

fn cylinder_mesh(c: V3, r0: f32, r1: f32, h: f32, seg: usize) -> Mesh {
    let su = seg.max(6);
    let mut verts = Vec::new();
    let mut faces = Vec::new();
    let ring = |verts: &mut Vec<V3>, r: f32, y: f32| -> Option<usize> {
        if r <= 1e-4 {
            let i = verts.len();
            verts.push(V3::new(c.x, c.y + y, c.z));
            return Some(i);
        }
        let start = verts.len();
        for iu in 0..su {
            let th = std::f32::consts::TAU * iu as f32 / su as f32;
            verts.push(V3::new(c.x + r * th.cos(), c.y + y, c.z + r * th.sin()));
        }
        Some(start)
    };
    let bot = ring(&mut verts, r0, 0.0).unwrap();
    let top = ring(&mut verts, r1, h).unwrap();
    if r0 > 1e-4 && r1 > 1e-4 {
        for iu in 0..su {
            let i1 = (iu + 1) % su;
            // бок: снаружи против часовой (снизу вверх, взгляд снаружи)
            push_quad(&mut faces, top + iu, top + i1, bot + i1, bot + iu);
        }
    } else if r1 <= 1e-4 && r0 > 1e-4 {
        for iu in 0..su {
            let i1 = (iu + 1) % su;
            faces.push(vec![top, bot + i1, bot + iu]);
        }
    } else if r0 <= 1e-4 && r1 > 1e-4 {
        for iu in 0..su {
            let i1 = (iu + 1) % su;
            faces.push(vec![bot, top + i1, top + iu]);
        }
    }
    // крышки (если радиус > 0)
    if r0 > 1e-4 {
        let ctr = verts.len();
        verts.push(V3::new(c.x, c.y, c.z));
        for iu in 0..su {
            let i1 = (iu + 1) % su;
            faces.push(vec![ctr, bot + iu, bot + i1]);
        }
    }
    if r1 > 1e-4 {
        let ctr = verts.len();
        verts.push(V3::new(c.x, c.y + h, c.z));
        for iu in 0..su {
            let i1 = (iu + 1) % su;
            faces.push(vec![ctr, top + i1, top + iu]);
        }
    }
    Mesh { verts, faces }
}

fn object_mesh(o: &Object) -> Option<Mesh> {
    match o.shape {
        Shape::Sphere { r } => Some(sphere_mesh(o.c, r, 24, 12)),
        Shape::Box { half } => Some(box_mesh(o.c, half, o.yaw_deg)),
        Shape::Cylinder { r0, r1, h } => Some(cylinder_mesh(o.c, r0, r1, h, 24)),
        Shape::Tree { .. } => None,
        Shape::Csg { .. } => None,
        Shape::Mesh { .. } | Shape::MeshData(_) => None,
    }
}

/// Экспорт сцены в OBJ: рельеф (сетка с шагом ≤128 по стороне, квады) + все примитивы
/// (`o obj_i`, `usemtl mat_{idx}`). O(N²) по рельефу, O(seg²) на объект.
pub fn export_obj(scene: &Scene) -> ObjExport {
    let mut text = String::new();
    text.push_str("# moraine OBJ export (clean-room)\n# units: world units; y — up\n");
    let mut verts = 0usize;
    let mut faces = 0usize;
    let out_v = |s: &mut String, p: V3, verts: &mut usize| {
        s.push_str(&format!("v {} {} {}\n", fmt_f(p.x), fmt_f(p.y), fmt_f(p.z)));
        *verts += 1;
    };
    // ── рельеф ──
    let t = &scene.terrain;
    let stride = (t.n / 128).max(1);
    let nv = t.n / stride + 1;
    let row = t.n + 1;
    text.push_str("o terrain\nusemtl terrain\n");
    for iz in 0..nv {
        for ix in 0..nv {
            let (hx, hz) = (ix * stride, iz * stride);
            let p = V3::new(hx as f32 * t.cell, t.h[hz * row + hx], hz as f32 * t.cell);
            out_v(&mut text, p, &mut verts);
        }
    }
    for iz in 0..nv - 1 {
        for ix in 0..nv - 1 {
            let a = iz * nv + ix + 1;
            let b = a + 1;
            let c = b + nv;
            let d = a + nv;
            text.push_str(&format!("f {a} {b} {c} {d}\n"));
            faces += 1;
        }
    }
    // ── объекты ──
    for (i, o) in scene.objects.iter().enumerate() {
        let Some(m) = object_mesh(o) else {
            continue;
        };
        text.push_str(&format!("o obj_{i}\nusemtl mat_{}\n", o.mat_idx));
        let base = verts;
        for &p in &m.verts {
            out_v(&mut text, p, &mut verts);
        }
        for f in &m.faces {
            text.push('f');
            for &vi in f {
                text.push_str(&format!(" {}", base + vi + 1));
            }
            text.push('\n');
            faces += 1;
        }
    }
    ObjExport { text, verts, faces }
}

// ───────────────────────── DEM (Esri ASCII grid) ─────────────────────────

/// Карта высот DEM: значения в метрах, строки сверху (север) вниз.
#[derive(Clone, Debug, PartialEq)]
pub struct DemGrid {
    pub ncols: usize,
    pub nrows: usize,
    pub cellsize: f32,
    pub xll: f32,
    pub yll: f32,
    pub nodata: f32,
    pub values: Vec<f32>,
}

/// Экспорт рельефа в Esri ASCII grid (ncols/nrows = n+1; xll=0, yll=0; строки с севера).
pub fn dem_asc(terrain: &HeightField) -> String {
    let m = terrain.n + 1;
    let mut s = String::with_capacity(m * m * 10 + 128);
    s.push_str(&format!(
        "ncols {m}\nnrows {m}\nxllcorner 0\nyllcorner 0\ncellsize {}\nNODATA_value -9999\n",
        fmt_f(terrain.cell)
    ));
    let row = terrain.n + 1;
    for iz in (0..=terrain.n).rev() {
        for ix in 0..=terrain.n {
            if ix > 0 {
                s.push(' ');
            }
            s.push_str(&fmt_f(terrain.h[iz * row + ix]));
        }
        s.push('\n');
    }
    s
}

/// Разбор Esri ASCII grid. Ошибки — с указанием, что именно не так.
pub fn parse_dem_asc(text: &str) -> Result<DemGrid, String> {
    let mut toks = text.split_whitespace().peekable();
    let mut ncols = None;
    let mut nrows = None;
    let mut cellsize = None;
    let mut xll = 0.0f32;
    let mut yll = 0.0f32;
    let mut nodata = -9999.0f32;
    // заголовок: пары «ключ значение», пока ключ не числовой
    loop {
        let Some(k) = toks.peek() else {
            break;
        };
        let kl = k.to_ascii_lowercase();
        let is_key = kl.chars().next().map_or(false, |c| c.is_ascii_alphabetic());
        if !is_key {
            break;
        }
        let key = kl.clone();
        toks.next();
        let Some(v) = toks.next() else {
            return Err(format!("dem: у ключа {key} нет значения"));
        };
        let num = |v: &str| -> Result<f32, String> {
            v.parse::<f32>().map_err(|_| format!("dem: {key}: не число «{v}»"))
        };
        match key.as_str() {
            "ncols" => ncols = Some(num(v)?),
            "nrows" => nrows = Some(num(v)?),
            "cellsize" => cellsize = Some(num(v)?),
            "xllcorner" | "xllcenter" => xll = num(v)?,
            "yllcorner" | "yllcenter" => yll = num(v)?,
            "nodata_value" => nodata = num(v)?,
            other => return Err(format!("dem: неизвестный ключ заголовка «{other}»")),
        }
    }
    let ncols_f = ncols.ok_or("dem: нет ncols")?;
    let nrows_f = nrows.ok_or("dem: нет nrows")?;
    let cs = cellsize.ok_or("dem: нет cellsize")?;
    if ncols_f.fract() != 0.0 || nrows_f.fract() != 0.0 {
        return Err("dem: ncols/nrows должны быть целыми".into());
    }
    let (ncols, nrows) = (ncols_f as i64, nrows_f as i64);
    if !(2..=1025).contains(&ncols) || !(2..=1025).contains(&nrows) {
        return Err(format!("dem: размер {ncols}x{nrows} вне 2..1025"));
    }
    if !(cs > 0.0 && cs.is_finite()) {
        return Err("dem: cellsize должен быть > 0".into());
    }
    let need = ncols as usize * nrows as usize;
    let mut values = Vec::with_capacity(need);
    for (i, t) in toks.enumerate() {
        if values.len() >= need {
            return Err(format!("dem: лишние значения (больше {need}, начиная с #{i})"));
        }
        let v: f32 = t.parse().map_err(|_| format!("dem: значение #{i} не число: «{t}»"))?;
        if !v.is_finite() {
            return Err(format!("dem: значение #{i} не конечно"));
        }
        values.push(v);
    }
    if values.len() != need {
        return Err(format!("dem: значений {}, ожидалось {need} ({}×{})", values.len(), ncols, nrows));
    }
    Ok(DemGrid { ncols: ncols as usize, nrows: nrows as usize, cellsize: cs, xll, yll, nodata, values })
}

impl DemGrid {
    /// Билинейная высота в координатах мира DEM (x, y); NODATA подменяется нулём.
    #[inline]
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let fx = ((x - self.xll) / self.cellsize).clamp(0.0, (self.ncols - 1) as f32);
        let fy_b = ((y - self.yll) / self.cellsize).clamp(0.0, (self.nrows - 1) as f32);
        let fy = (self.nrows - 1) as f32 - fy_b; // строка сверху (север)
        let ix0 = fx.floor() as usize;
        let iy0 = fy.floor() as usize;
        let ix1 = (ix0 + 1).min(self.ncols - 1);
        let iy1 = (iy0 + 1).min(self.nrows - 1);
        let tx = fx - ix0 as f32;
        let ty = fy - iy0 as f32;
        let val = |ix: usize, iy: usize| -> f32 {
            let v = self.values[iy * self.ncols + ix];
            if (v - self.nodata).abs() < 1e-6 { 0.0 } else { v }
        };
        let top = val(ix0, iy0) + (val(ix1, iy0) - val(ix0, iy0)) * tx;
        let bot = val(ix0, iy1) + (val(ix1, iy1) - val(ix0, iy1)) * tx;
        top + (bot - top) * ty
    }
}

/// Ресемплинг DEM на сетку рельефа n×n (мир [0,size]²) с множителем высоты scale.
/// DEM-координаты берутся как мировые (xll/yll/cellsize); крайние значения прижимаются.
pub fn terrain_from_dem(dem: &DemGrid, n: usize, size: f32, scale: f32) -> HeightField {
    let sx = size / ((dem.ncols - 1) as f32 * dem.cellsize).max(1e-6);
    let sy = size / ((dem.nrows - 1) as f32 * dem.cellsize).max(1e-6);
    HeightField::from_fn(n, size, |x, z| {
        let v = dem.sample(dem.xll + x / sx, dem.yll + z / sy);
        v * scale
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::Material;
    use crate::scene::{Object, SceneParams};

    #[test]
    fn obj_export_has_terrain_and_primitives() {
        let mut p = SceneParams::default();
        p.terrain_n = 32;
        let objs = vec![
            Object::sphere(V3::new(450.0, 30.0, 900.0), 8.0, Material::boulder()),
            Object::boxx(V3::new(480.0, 30.0, 880.0), V3::new(6.0, 4.0, 5.0), 20.0, Material::rock()),
            Object::cylinder(V3::new(500.0, 20.0, 860.0), 5.0, 2.0, 14.0, Material::rock()),
            Object::tree(V3::new(520.0, 26.0, 840.0), 24.0),
        ];
        let scene = p.build_with_objects(objs);
        let e = export_obj(&scene);
        assert!(e.text.starts_with("# moraine OBJ export"));
        assert!(e.text.contains("o terrain"));
        assert!(e.text.contains("usemtl terrain"));
        // sphere/box (1) + tree 4 примитива
        assert_eq!(scene.objects.len(), 7);
        for i in 0..7 {
            assert!(e.text.contains(&format!("o obj_{i}")), "нет o obj_{i}");
            assert!(e.text.contains(&format!("usemtl mat_{}", scene.objects[i].mat_idx)));
        }
        let nv = e.text.lines().filter(|l| l.starts_with("v ")).count();
        let nf = e.text.lines().filter(|l| l.starts_with("f ")).count();
        assert_eq!(nv, e.verts);
        assert_eq!(nf, e.faces);
        assert!(e.verts > 100 && e.faces > 100);
        // каждая грань ссылается на существующие вершины (1..=verts)
        for l in e.text.lines().filter(|l| l.starts_with("f ")) {
            for tok in l.split_whitespace().skip(1) {
                let idx: usize = tok.parse().expect("индекс вершины");
                assert!(idx >= 1 && idx <= e.verts, "индекс {idx} вне 1..={}", e.verts);
            }
        }
    }

    #[test]
    fn dem_roundtrip_and_errors() {
        let mut p = SceneParams::default();
        p.terrain_n = 48;
        let scene = p.build();
        let asc = dem_asc(&scene.terrain);
        assert!(asc.starts_with("ncols 49\nnrows 49\n"));
        let dem = parse_dem_asc(&asc).expect("разбор своего DEM");
        assert_eq!((dem.ncols, dem.nrows), (49, 49));
        // обратно в рельеф: высоты совпадают с точностью печати (%.5)
        let hf = terrain_from_dem(&dem, 48, 1024.0, 1.0);
        let mut max_err = 0.0f32;
        for (a, b) in hf.h.iter().zip(scene.terrain.h.iter()) {
            max_err = max_err.max((a - b).abs());
        }
        assert!(max_err < 2e-3, "DEM round-trip ошибка {max_err}");
        // ошибки разбора — с причиной
        assert!(parse_dem_asc("ncols 4\nnrows 4\ncellsize 10\n1 2 3\n").unwrap_err().contains("значений"));
        assert!(parse_dem_asc("ncols 4\nnrows 4\ncellsize 1\nwat 1 2 3\n").unwrap_err().contains("неизвестный ключ"));
        assert!(parse_dem_asc("ncols 4\nnrows 4\ncellsize 1\n1 2 x 4\n").unwrap_err().contains("не число"));
        assert!(parse_dem_asc("ncols 4\nnrows 4\ncellsize -1\n").unwrap_err().contains("cellsize"));
        assert!(parse_dem_asc("ncols 4000\nnrows 4\ncellsize 1\n").unwrap_err().contains("вне"));
        assert!(parse_dem_asc("ncols 2\nnrows 2\nfoo 1\n").unwrap_err().contains("неизвестный ключ"));
    }
}
