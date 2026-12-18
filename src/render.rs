//! Ядро рендера: первичный луч → ближайшее пересечение → шейдинг → туман;
//! отражения (вода по Френелю; материалы с `reflect > 0`), глубина ≤ 2, тени на солнце.
//! Параллелизм: горизонтальные полосы кадра, по потоку на полосу, без локов.
//!
//! Границы модуля: знает Scene, Camera, математику. Не знает про файлы и CLI.
//! Математика шейдинга совпадает с `gpu/src/shader.wgsl` (CPU — эталон приёмки WP1).

use std::sync::mpsc;

use crate::camera::Camera;
use crate::material::{bump_h, bump_normal_at, Material};
use crate::math::{mix, smoothstep, Ray, V3};
use crate::noise::{fbm2, hash_u32};
use crate::scene::{MetaballGroup, Object, Scene};
use crate::terrain::TerrainCounters;

#[derive(Clone, Copy)]
pub struct RenderConfig {
    pub w: usize,
    pub h: usize,
    pub spp: u32,
    pub seed: u32,
    pub threads: usize,
    pub fog: f32,
    pub exposure: f32,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Totals {
    pub rays: u64,
    pub shadow_rays: u64,
    pub blocks: u64,
    pub cells: u64,
}

#[derive(Default)]
struct Acc {
    rays: u64,
    shadow: u64,
    blocks: u64,
    cells: u64,
}

#[derive(Clone, Copy)]
enum Hit {
    None,
    Terrain,
    Water,
    Object(usize),
    Metaball(usize),
}

/// Линейный HDR-рендер: w*h*3 f32 (exposure применён, тонмаппинга и гаммы НЕТ).
pub fn render_linear(scene: &Scene, cam: &Camera, cfg: &RenderConfig) -> (Vec<f32>, Totals) {
    let w = cfg.w;
    let h = cfg.h;
    let threads = cfg.threads.max(1).min(h);
    let band = (h + threads - 1) / threads;
    let mut img = vec![0f32; w * h * 3];
    let (tx, rx) = mpsc::channel::<Acc>();

    std::thread::scope(|s| {
        for (ti, chunk) in img.chunks_mut(band * w * 3).enumerate() {
            let tx = tx.clone();
            s.spawn(move || {
                let mut acc = Acc::default();
                let r0 = ti * band;
                for (ri, row) in chunk.chunks_mut(w * 3).enumerate() {
                    let y = r0 + ri;
                    for x in 0..w {
                        let mut col = V3::default();
                        for si in 0..cfg.spp {
                            // джиттер по подпикселю: детерминированный хэш (x, y, sample, seed)
                            let h1 = hash_u32(
                                (x as u32).wrapping_mul(0x9E37_79B1)
                                    ^ (y as u32).wrapping_mul(0x85EB_CA77)
                                    ^ cfg.seed.wrapping_mul(0xC2B2_AE3D)
                                    ^ si.wrapping_mul(0x27D4_EB2F),
                            );
                            let h2 = hash_u32(h1 ^ 0xA511_E9B3);
                            let jx = ((h1 >> 8) as f32) * (1.0 / 16_777_216.0);
                            let jy = ((h2 >> 8) as f32) * (1.0 / 16_777_216.0);
                            let u = (x as f32 + jx) / w as f32;
                            let v = (y as f32 + jy) / h as f32;
                            let r = cam.ray(u, v);
                            col = col + trace(scene, &r, 0, &mut acc, cfg);
                        }
                        col = col * (1.0 / cfg.spp as f32) * cfg.exposure;
                        row[x * 3] = col.x;
                        row[x * 3 + 1] = col.y;
                        row[x * 3 + 2] = col.z;
                    }
                }
                let _ = tx.send(acc);
            });
        }
        drop(tx);
    });

    let mut totals = Totals::default();
    while let Ok(a) = rx.try_recv() {
        totals.rays += a.rays;
        totals.shadow_rays += a.shadow;
        totals.blocks += a.blocks;
        totals.cells += a.cells;
    }
    (img, totals)
}

/// Главная точка входа рендера: возвращает RGB8 (ACES + гамма 2.2) и счётчики.
pub fn render(scene: &Scene, cam: &Camera, cfg: &RenderConfig) -> (Vec<u8>, Totals) {
    let (lin, totals) = render_linear(scene, cam, cfg);
    let mut out = Vec::with_capacity(lin.len());
    for px in lin.chunks_exact(3) {
        let t = tonemap(V3::new(px[0], px[1], px[2]));
        out.extend_from_slice(&t);
    }
    (out, totals)
}

fn trace(scene: &Scene, ray: &Ray, depth: u32, acc: &mut Acc, cfg: &RenderConfig) -> V3 {
    acc.rays += 1;
    let mut best = f32::INFINITY;
    let mut kind = Hit::None;
    let mut n_geom = V3::new(0.0, 1.0, 0.0);

    let mut tc = TerrainCounters::default();
    if let Some(t) = scene.terrain.intersect(ray, 1e-2, 1e5, &mut tc) {
        best = t;
        kind = Hit::Terrain;
    }
    acc.blocks += tc.blocks;
    acc.cells += tc.cells;

    for (i, o) in scene.objects.iter().enumerate() {
        if let Some((t, n)) = o.hit(ray, 1e-2, best) {
            best = t;
            kind = Hit::Object(i);
            n_geom = n;
        }
    }
    for (gi, g) in scene.metaballs.iter().enumerate() {
        if let Some((t, n)) = crate::implicit::metaball_hit(g, ray, 1e-2, best) {
            best = t;
            kind = Hit::Metaball(gi);
            n_geom = n;
        }
    }
    if let Some(wy) = scene.water_y {
        if ray.d.y.abs() > 1e-6 {
            let t = (wy - ray.o.y) / ray.d.y;
            if t > 1e-2 && t < best {
                best = t;
                kind = Hit::Water;
            }
        }
    }

    match kind {
        Hit::None => bg(scene, ray.d),
        Hit::Terrain => shade_terrain(scene, ray, best, depth, acc, cfg),
        Hit::Water => shade_water(scene, ray, best, depth, acc, cfg),
        Hit::Object(i) => shade_object(scene, &scene.objects[i], ray, best, n_geom, depth, acc, cfg),
        Hit::Metaball(i) => shade_metaball(scene, &scene.metaballs[i], ray, best, n_geom, depth, acc, cfg),
    }
}

/// Шейдинг метаболов (узел 18): как объект без стекла — albedo/bump/блик/отражение/туман.
#[allow(clippy::too_many_arguments)]
fn shade_metaball(
    scene: &Scene,
    g: &MetaballGroup,
    ray: &Ray,
    t: f32,
    n_geom: V3,
    depth: u32,
    acc: &mut Acc,
    cfg: &RenderConfig,
) -> V3 {
    let p = ray.at(t);
    let mat: &Material = &g.material;
    let n = mat.bump_normal(p, n_geom);
    let albedo = mat.albedo_at(p);
    let (base, sp) = lit_surface(scene, p, n, ray.d, albedo, mat.spec, mat.gloss, mat.emission, acc);
    let mut col = base + sp;
    if mat.reflect > 1e-3 && depth < 2 {
        let rdir = ray.d.reflect(n);
        let r = trace(scene, &Ray { o: p + n * 0.05, d: rdir }, depth + 1, acc, cfg);
        col = col.lerp(r, mat.reflect.min(1.0));
    }
    apply_fog(scene, col, ray.d, t, cfg)
}

/// Преломление по Снеллиусу — та же формула, что WGSL `refract(e1, e2, eta)`:
/// e2 — нормаль против луча; при полном внутреннем отражении возвращает нулевой вектор.
#[inline]
fn refract_wgsl(e1: V3, e2: V3, eta: f32) -> V3 {
    let c = e2.dot(e1);
    let k = 1.0 - eta * eta * (1.0 - c * c);
    if k < 0.0 {
        return V3::new(0.0, 0.0, 0.0);
    }
    e1 * eta - e2 * (eta * c + k.sqrt())
}

/// Цвет окружения по направлению: env-карта (IBL, узел 26) или аналитическое небо. CPU ≡ WGSL `bg`.
fn bg(scene: &Scene, d: V3) -> V3 {
    match &scene.env {
        Some(e) => e.sample(d),
        None => scene.sky.radiance(d),
    }
}

/// Ambient: аналитическая полусфера или IBL-приближение env(n′)·ambient (CPU ≡ WGSL `ambient`).
fn ambient(scene: &Scene, n: V3) -> V3 {
    match &scene.env {
        Some(e) => e.sample(V3::new(n.x, n.y.max(0.05), n.z).norm()) * scene.sky.ambient,
        None => scene.sky.hemisphere(n),
    }
}

/// Видимость солнца по направлению d: 1 — открыто, 0 — блокировано.
/// Непрозрачные объекты и рельеф блокируют полностью; прозрачный объект (opacity<1)
/// пропускает долю (1−opacity) — цепочка до 4 прозрачных пересечений (CPU ≡ WGSL `sun_vis`).
/// `max_t` ограничивает дистанцию (для точечных/прожекторных источников — расстояние до лампы).
fn sun_visibility(scene: &Scene, o: V3, d: V3, max_t: f32, acc: &mut Acc) -> f32 {
    let mut vis = 1.0f32;
    let mut origin = o;
    let mut max_t = max_t;
    for _ in 0..4 {
        if max_t <= 0.05 {
            return vis;
        }
        acc.shadow += 1;
        let r = Ray { o: origin, d };
        let mut tc = TerrainCounters::default();
        let t_terr_opt = scene.terrain.intersect(&r, 0.05, max_t, &mut tc);
        acc.blocks += tc.blocks;
        acc.cells += tc.cells;
        let mut best = t_terr_opt.unwrap_or(max_t);
        let mut hit_obj: Option<usize> = None;
        for (i, ob) in scene.objects.iter().enumerate() {
            if let Some((t, _)) = ob.hit(&r, 0.05, best) {
                best = t;
                hit_obj = Some(i);
            }
        }
        let mut mb_gi: Option<usize> = None;
        for (gi, g) in scene.metaballs.iter().enumerate() {
            if let Some((t, _)) = crate::implicit::metaball_hit(g, &r, 0.05, best) {
                best = t;
                mb_gi = Some(gi);
                hit_obj = None;
            }
        }
        if let Some(gi) = mb_gi {
            let op = scene.metaballs[gi].material.opacity.clamp(0.0, 1.0);
            if op >= 0.999 {
                return 0.0;
            }
            vis *= 1.0 - op;
            if vis < 0.01 {
                return vis;
            }
            origin = origin + d * (best + 0.05);
            max_t -= best + 0.05;
            continue;
        }
        match hit_obj {
            Some(i) => {
                let op = scene.objects[i].material.opacity.clamp(0.0, 1.0);
                if op >= 0.999 {
                    return 0.0;
                }
                vis *= 1.0 - op;
                if vis < 0.01 {
                    return vis;
                }
                origin = origin + d * (best + 0.05);
                max_t -= best + 0.05;
            }
            None => {
                if t_terr_opt.is_some() {
                    return 0.0;
                }
                return vis;
            }
        }
    }
    vis
}

/// Мягкая видимость солнца (узел 13, WP6): при `sun_soft_rad > 0` — 3 луча по диску
/// (центр и ±soft в базисе, перпендикулярном солнцу); при 0 — один жёсткий луч. CPU ≡ WGSL `sun_vis_soft`.
fn sun_visibility_soft(scene: &Scene, o: V3, acc: &mut Acc) -> f32 {
    let sun = scene.sky.sun_dir;
    let soft = scene.sun_soft_rad;
    if soft <= 1e-5 {
        return sun_visibility(scene, o, sun, 1e5, acc);
    }
    let up = if sun.y.abs() < 0.95 { V3::new(0.0, 1.0, 0.0) } else { V3::new(1.0, 0.0, 0.0) };
    let u = sun.cross(up).norm();
    let t = soft.tan();
    let v0 = sun_visibility(scene, o, sun, 1e5, acc);
    let v1 = sun_visibility(scene, o, (sun + u * t).norm(), 1e5, acc);
    let v2 = sun_visibility(scene, o, (sun - u * t).norm(), 1e5, acc);
    (v0 + v1 + v2) * (1.0 / 3.0)
}

/// Общая модель освещения поверхностей (CPU ≡ WGSL `lit_surface`):
/// возвращает (base, spec). base = albedo·(солнце·тень + Σ лампы + ambient) + emission;
/// spec = солнечный блик + блики ламп (Блинна-Фонга, множитель 0.25). Туман не применяется.
#[allow(clippy::too_many_arguments)]
fn lit_surface(
    scene: &Scene,
    p: V3,
    n: V3,
    rd: V3,
    albedo: V3,
    spec: f32,
    gloss: f32,
    emission: V3,
    acc: &mut Acc,
) -> (V3, V3) {
    let sun = scene.sky.sun_dir;
    let ndl = n.dot(sun).max(0.0);
    let mut vis = 0.0f32;
    if ndl > 0.0 {
        vis = sun_visibility_soft(scene, p + n * 0.05, acc);
    }
    let direct = scene.sky.sun_color * (scene.sky.sun_intensity * ndl * vis);
    // точечные и прожекторные источники (узел 25)
    let mut l_direct = V3::new(0.0, 0.0, 0.0);
    let mut l_spec = V3::new(0.0, 0.0, 0.0);
    let pw = gloss.clamp(1.0, 512.0);
    for l in &scene.lights {
        let vv = l.pos - p;
        let d2 = vv.dot(vv);
        let dist = d2.sqrt();
        if dist < 1e-3 {
            continue;
        }
        let ld = vv * (1.0 / dist);
        let nl = n.dot(ld).max(0.0);
        if nl <= 0.0 {
            continue;
        }
        let mut att = l.intensity / (1.0 + d2 / (l.radius * l.radius).max(1e-6));
        if let crate::scene::LightKind::Spot { dir, angle_deg, soft_deg } = l.kind {
            let cos_o = angle_deg.clamp(0.0, 89.0).to_radians().cos();
            let cos_i = (angle_deg - soft_deg.max(0.0)).clamp(0.0, 89.0).to_radians().cos();
            let c = (-ld).dot(dir);
            att *= crate::math::smoothstep(cos_o, cos_i.max(cos_o + 1e-4), c);
        }
        if att <= 1e-6 {
            continue;
        }
        let lv = sun_visibility(scene, p + n * 0.05, ld, dist - 0.05, acc);
        if lv <= 0.0 {
            continue;
        }
        l_direct = l_direct + l.color * (att * nl * lv);
        if spec > 0.0 {
            let hl = (ld + (-rd)).norm();
            l_spec = l_spec + l.color * (n.dot(hl).max(0.0).powf(pw) * spec * 0.25 * att * lv);
        }
    }
    let amb = ambient(scene, n);
    let hv = (sun + (-rd)).norm();
    let sp = if spec > 0.0 && vis > 0.0 {
        n.dot(hv).max(0.0).powf(pw) * spec * scene.sky.sun_intensity * 0.25
    } else {
        0.0
    };
    (
        albedo.hadamard(direct + l_direct + amb) + emission,
        scene.sky.sun_color * sp + l_spec,
    )
}

fn shade_terrain(scene: &Scene, ray: &Ray, t: f32, depth: u32, acc: &mut Acc, cfg: &RenderConfig) -> V3 {
    let p = ray.at(t);
    let n0 = scene.terrain.normal(p.x, p.z);
    let slope = 1.0 - n0.y; // 0 — плато, 1 — вертикальная стена
    let sea = scene.water_y.unwrap_or(0.0);
    let rel = ((p.y - sea) / 125.0).clamp(0.0, 1.0);
    let tm = &scene.tmats;
    let m = &scene.materials;
    let (mg, ms, mr, mn) = (m[0], m[1], m[2], m[3]);

    let sand_w = 1.0 - smoothstep(0.0, 0.10, rel);
    let rock_w = smoothstep(tm.rock_slope_lo, tm.rock_slope_hi, slope)
        .max(smoothstep(tm.rock_rel_lo, tm.rock_rel_hi, rel));
    let snow_w = smoothstep(tm.snow_lo, tm.snow_hi, rel) * (1.0 - smoothstep(0.30, 0.55, slope));

    // веса слоёв (алгебраически равны последовательному lerp) — шум считается только для
    // слоёв с заметным весом: экономия ~2× против 4 albedo_at на каждый пиксель
    let k_r = 1.0 - rock_w;
    let k_n = 1.0 - snow_w;
    let w_g = (1.0 - sand_w) * k_r * k_n;
    let w_s = sand_w * k_r * k_n;
    let w_r = rock_w * k_n;
    let w_n = snow_w;
    let mut albedo = V3::default();
    if w_g > 0.004 {
        albedo = albedo + mg.albedo_at(p) * w_g;
    }
    if w_s > 0.004 {
        albedo = albedo + ms.albedo_at(p) * w_s;
    }
    if w_r > 0.004 {
        albedo = albedo + mr.albedo_at(p) * w_r;
    }
    if w_n > 0.004 {
        albedo = albedo + mn.albedo_at(p) * w_n;
    }
    // мелкое зерно рельефа (как в v0.4.1): bump_h с масштабом 0.09
    let grain = bump_h(p, 0.09);
    albedo = albedo * (0.86 + 0.28 * grain);

    let bl = |g: f32, s: f32, r: f32, n: f32| -> f32 { mix(mix(mix(g, s, sand_w), r, rock_w), n, snow_w) };
    let bump = bl(mg.bump, ms.bump, mr.bump, mn.bump);
    let bscale = bl(mg.bump_scale, ms.bump_scale, mr.bump_scale, mn.bump_scale);
    let spec = bl(mg.spec, ms.spec, mr.spec, mn.spec);
    let gloss = bl(mg.gloss, ms.gloss, mr.gloss, mn.gloss);
    let refl = bl(mg.reflect, ms.reflect, mr.reflect, mn.reflect);
    let emis = mg.emission.lerp(ms.emission, sand_w).lerp(mr.emission, rock_w).lerp(mn.emission, snow_w);

    let n = bump_normal_at(p, n0, bump, bscale);
    let (base, sp) = lit_surface(scene, p, n, ray.d, albedo, spec, gloss, emis, acc);
    let mut col = base + sp;
    if refl > 1e-3 && depth < 2 {
        let rdir = ray.d.reflect(n);
        let r = trace(scene, &Ray { o: p + n * 0.05, d: rdir }, depth + 1, acc, cfg);
        col = col.lerp(r, refl.min(1.0));
    }
    apply_fog(scene, col, ray.d, t, cfg)
}

#[allow(clippy::too_many_arguments)]
fn shade_object(
    scene: &Scene,
    obj: &Object,
    ray: &Ray,
    t: f32,
    n_geom: V3,
    depth: u32,
    acc: &mut Acc,
    cfg: &RenderConfig,
) -> V3 {
    let p = ray.at(t);
    let mat: &Material = &obj.material;
    let n = mat.bump_normal(p, n_geom);
    let albedo = mat.albedo_at(p);
    let (base, sp) = lit_surface(scene, p, n, ray.d, albedo, mat.spec, mat.gloss, mat.emission, acc);
    let mut col = base + sp;
    if mat.opacity < 0.999 && depth < 3 {
        // стекло: base·opacity + блик + Френель·небо + преломлённый фон·(1−op)(1−F)
        let op = mat.opacity.clamp(0.0, 1.0);
        let ior = mat.ior.clamp(1.0, 3.0);
        let entering = ray.d.dot(n) < 0.0;
        let nli = if entering { n } else { -n };
        let eta = if entering { 1.0 / ior } else { ior };
        let mut d2 = refract_wgsl(ray.d, nli, eta);
        if d2.len() < 0.5 {
            d2 = ray.d.reflect(nli); // полное внутреннее отражение
        }
        let off = if entering { -n * 0.05 } else { n * 0.05 };
        let behind = trace(scene, &Ray { o: p + off, d: d2.norm() }, depth + 1, acc, cfg);
        let cos_i = ray.d.dot(n).abs().clamp(0.0, 1.0);
        let f0 = ((ior - 1.0) / (ior + 1.0)).powi(2);
        let fres = f0 + (1.0 - f0) * (1.0 - cos_i).powi(5);
        let sky_r = bg(scene, ray.d.reflect(n));
        col = base * op + sp + sky_r * (fres * (1.0 - op)) + behind * ((1.0 - op) * (1.0 - fres));
    } else if mat.reflect > 1e-3 && depth < 2 {
        let rdir = ray.d.reflect(n);
        let r = trace(scene, &Ray { o: p + n * 0.05, d: rdir }, depth + 1, acc, cfg);
        col = col.lerp(r, mat.reflect.min(1.0));
    }
    apply_fog(scene, col, ray.d, t, cfg)
}

fn shade_water(
    scene: &Scene,
    ray: &Ray,
    t: f32,
    depth: u32,
    acc: &mut Acc,
    cfg: &RenderConfig,
) -> V3 {
    let p = ray.at(t);
    // рябь: производная fBm по центральной разности (e = 1.25 мира)
    let e = 1.25f32;
    let hs = |x: f32, z: f32| -> f32 { fbm2(x * 0.045, z * 0.045, 3, 911, 2.0, 0.5) };
    let hx = hs(p.x + e, p.z) - hs(p.x - e, p.z);
    let hz = hs(p.x, p.z + e) - hs(p.x, p.z - e);
    let k = 26.0f32;
    let n = V3::new(-hx * k / (2.0 * e), 1.0, -hz * k / (2.0 * e)).norm();

    let cosi = (-ray.d).dot(n).max(0.0);
    let fres = 0.02 + 0.98 * (1.0 - cosi).powi(5);
    let rdir = ray.d.reflect(n);
    let refl = if rdir.y > 0.0 {
        if depth < 2 {
            trace(
                scene,
                &Ray { o: p + V3::new(0.0, 0.05, 0.0), d: rdir },
                depth + 1,
                acc,
                cfg,
            )
        } else {
            bg(scene, rdir)
        }
    } else {
        V3::new(0.02, 0.05, 0.07)
    };
    let deep = V3::new(0.004, 0.020, 0.032);
    let mut col = deep.lerp(refl, fres);
    // солнечный блик на воде
    let sd = rdir.dot(scene.sky.sun_dir).max(0.0);
    col = col
        + scene.sky.sun_color
            * ((sd.powf(700.0) * 14.0 + sd.powf(60.0) * 0.20) * scene.sky.sun_intensity);
    apply_fog(scene, col, ray.d, t, cfg)
}

#[inline]
fn apply_fog(scene: &Scene, col: V3, d: V3, t: f32, cfg: &RenderConfig) -> V3 {
    if cfg.fog <= 0.0 {
        return col;
    }
    let f = (1.0 - (-cfg.fog * t).exp()).min(0.92);
    // дымка — цвет неба у горизонта в этом азимуте
    let hd = V3::new(d.x, 0.035, d.z).norm();
    let fc = bg(scene, hd);
    col.lerp(fc, f)
}

/// ACES-аппроксимация (Narkowicz) + гамма 2.2.
#[inline]
fn aces(x: f32) -> f32 {
    let x = x.max(0.0);
    ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
}

#[inline]
fn tonemap(c: V3) -> [u8; 3] {
    let f = |v: f32| -> u8 { (aces(v).powf(1.0 / 2.2) * 255.0 + 0.5) as u8 };
    [f(c.x), f(c.y), f(c.z)]
}

#[cfg(test)]
mod wp6_tests {
    use super::*;
    use crate::env::EnvMap;
    use crate::scene::{Light, LightKind, SceneParams};
    use std::sync::Arc;

    fn cfg() -> RenderConfig {
        RenderConfig { w: 48, h: 27, spp: 1, seed: 7, threads: 2, fog: 0.00025, exposure: 1.0 }
    }

    fn mean_lum(scene: &Scene, cam: &Camera) -> f64 {
        let (rgb, _) = render(scene, cam, &cfg());
        let mut s = 0u64;
        for p in rgb.chunks(3) {
            s += p[0] as u64 + p[1] as u64 + p[2] as u64;
        }
        s as f64 / rgb.len() as f64
    }

    fn cam() -> Camera {
        let p = SceneParams::default();
        let d = crate::scene_doc::SceneDoc::from_params(&p);
        d.camera.to_camera(48.0 / 27.0)
    }

    #[test]
    fn point_light_adds_light_to_scene() {
        let base = mean_lum(&SceneParams::default().build(), &cam());
        let mut p = SceneParams::default();
        p.lights = vec![Light::point(V3::new(500.0, 60.0, 900.0), V3::new(1.0, 0.8, 0.5), 6.0, 80.0)];
        let lit = mean_lum(&p.build(), &cam());
        assert!(lit > base + 0.3, "лампа должна осветлить кадр: base={base:.2} lit={lit:.2}");
        // свет с нулевой интенсивностью ничего не меняет
        let mut p0 = SceneParams::default();
        p0.lights = vec![Light::point(V3::new(500.0, 60.0, 900.0), V3::new(1.0, 0.8, 0.5), 0.0, 80.0)];
        assert_eq!(mean_lum(&p0.build(), &cam()), base);
    }

    #[test]
    fn spot_cone_is_directional() {
        // прожектор над островом, луч вниз: светит; луч в небо: не светит (конус=0 вклада)
        let base = mean_lum(&SceneParams::default().build(), &cam());
        let mut down = SceneParams::default();
        down.lights = vec![Light::spot(V3::new(500.0, 90.0, 900.0), V3::new(0.0, -1.0, 0.0), 25.0, 5.0, V3::new(1.0, 1.0, 1.0), 10.0, 120.0)];
        let a = mean_lum(&down.build(), &cam());
        assert!(a > base + 0.2, "луч вниз должен светить: {base:.2} → {a:.2}");
        let mut up = down.clone();
        up.lights = vec![Light::spot(V3::new(500.0, 90.0, 900.0), V3::new(0.0, 1.0, 0.0), 25.0, 5.0, V3::new(1.0, 1.0, 1.0), 10.0, 120.0)];
        assert_eq!(mean_lum(&up.build(), &cam()), base, "луч в небо не должен ничего менять");
        assert!(matches!(down.lights[0].kind, LightKind::Spot { .. }));
    }

    #[test]
    fn sun_softness_changes_shadow_edge_only_slightly() {
        let hard = SceneParams::default().build();
        let mut p = SceneParams::default();
        p.sun_soft_deg = 1.5;
        let soft = p.build();
        let (a, _) = render(&hard, &cam(), &cfg());
        let (b, _) = render(&soft, &cam(), &cfg());
        let diff: u32 = a.iter().zip(b.iter()).map(|(x, y)| x.abs_diff(*y) as u32).sum();
        assert!(diff > 50, "мягкие тени должны менять кадр (сумма |Δ| = {diff})");
        let ma: f64 = a.iter().map(|&v| v as f64).sum::<f64>() / a.len() as f64;
        let mb: f64 = b.iter().map(|&v| v as f64).sum::<f64>() / b.len() as f64;
        assert!((ma - mb).abs() < 1.2, "средняя яркость не должна скакать: {ma:.2} vs {mb:.2}");
        // жёсткий путь детерминирован по построению: soft=0 — один луч
        assert_eq!(hard.sun_soft_rad, 0.0);
        assert!(soft.sun_soft_rad > 0.02);
    }

    #[test]
    fn env_map_replaces_sky_background() {
        let base_scene = SceneParams::default().build();
        let mut p = SceneParams::default();
        p.env = Some(Arc::new(EnvMap::gradient(16, 8)));
        let env_scene = p.build();
        // верхние строки кадра — небо: сравнение с аналитическим небом должно отличаться
        let c = cam();
        let cfg1 = RenderConfig { w: 48, h: 27, spp: 1, seed: 7, threads: 2, fog: 0.00025, exposure: 1.0 };
        let (a, _) = render(&base_scene, &c, &cfg1);
        let (b, _) = render(&env_scene, &c, &cfg1);
        let top_n = 48 * 3;
        let mut d = 0u64;
        for i in 0..top_n * 3 {
            d += a[i].abs_diff(b[i]) as u64;
        }
        assert!(d > 200, "env-карта должна заменить небо (Δ верхней полосы = {d})");
        // и быть детерминированной
        let (b2, _) = render(&env_scene, &c, &cfg1);
        assert_eq!(b, b2);
    }
}
