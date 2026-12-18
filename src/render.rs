//! Ядро рендера: первичный луч → ближайшее пересечение → шейдинг → туман;
//! отражения для воды (глубина ≤ 2), тени по направлению на солнце.
//! Параллелизм: горизонтальные полосы кадра, по потоку на полосу, без локов.
//!
//! Границы модуля: знает Scene, Camera, математику. Не знает про файлы и CLI.

use std::sync::mpsc;

use crate::camera::Camera;
use crate::math::{smoothstep, Ray, V3};
use crate::noise::{fbm2, hash_u32};
use crate::scene::{Scene, Sphere};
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
    Sphere(usize),
}

/// Главная точка входа рендера: возвращает RGB8 (w*h*3) и счётчики.
pub fn render(scene: &Scene, cam: &Camera, cfg: &RenderConfig) -> (Vec<u8>, Totals) {
    let w = cfg.w;
    let h = cfg.h;
    let threads = cfg.threads.max(1).min(h);
    let band = (h + threads - 1) / threads;
    let mut img = vec![0u8; w * h * 3];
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
                        col = col * (1.0 / cfg.spp as f32);
                        let px = tonemap(col * cfg.exposure);
                        row[x * 3] = px[0];
                        row[x * 3 + 1] = px[1];
                        row[x * 3 + 2] = px[2];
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

fn trace(scene: &Scene, ray: &Ray, depth: u32, acc: &mut Acc, cfg: &RenderConfig) -> V3 {
    acc.rays += 1;
    let mut best = f32::INFINITY;
    let mut kind = Hit::None;

    let mut tc = TerrainCounters::default();
    if let Some(t) = scene.terrain.intersect(ray, 1e-2, 1e5, &mut tc) {
        best = t;
        kind = Hit::Terrain;
    }
    acc.blocks += tc.blocks;
    acc.cells += tc.cells;

    for (i, s) in scene.boulders.iter().enumerate() {
        if let Some(t) = s.intersect(ray, 1e-2, best) {
            best = t;
            kind = Hit::Sphere(i);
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
        Hit::None => scene.sky.radiance(ray.d),
        Hit::Terrain => shade_terrain(scene, ray, best, acc, cfg),
        Hit::Water => shade_water(scene, ray, best, depth, acc, cfg),
        Hit::Sphere(i) => shade_sphere(scene, &scene.boulders[i], ray, best, acc, cfg),
    }
}

/// Занят ли путь к бесконечности по направлению d (тень). Считает и небо-независимые
/// препятствия: террейн и валуны.
fn occluded(scene: &Scene, o: V3, d: V3, acc: &mut Acc) -> bool {
    acc.shadow += 1;
    let r = Ray { o, d };
    let mut tc = TerrainCounters::default();
    let hit = scene.terrain.intersect(&r, 0.05, 1e5, &mut tc).is_some();
    acc.blocks += tc.blocks;
    acc.cells += tc.cells;
    if hit {
        return true;
    }
    scene.boulders.iter().any(|s| s.intersect(&r, 0.05, 1e5).is_some())
}

fn shade_terrain(scene: &Scene, ray: &Ray, t: f32, acc: &mut Acc, cfg: &RenderConfig) -> V3 {
    let p = ray.at(t);
    let n = scene.terrain.normal(p.x, p.z);
    let slope = 1.0 - n.y; // 0 — плато, 1 — вертикальная стена
    let sea = scene.water_y.unwrap_or(0.0);
    let rel = ((p.y - sea) / 125.0).clamp(0.0, 1.0);

    let rock = V3::new(0.17, 0.145, 0.12);
    let grass = V3::new(0.09, 0.20, 0.05);
    let sand = V3::new(0.45, 0.37, 0.25);
    let snow = V3::new(0.86, 0.88, 0.93);

    // берег → трава, пятна по шуму
    let mut albedo = grass.lerp(sand, 1.0 - smoothstep(0.0, 0.10, rel));
    let m = fbm2(p.x * 0.013, p.z * 0.013, 4, 77, 2.0, 0.5);
    albedo = albedo * (0.72 + 0.56 * m);
    // склон и высота → скала
    let rock_w = smoothstep(0.22, 0.50, slope).max(smoothstep(0.45, 0.80, rel));
    albedo = albedo.lerp(rock, rock_w);
    // вершины → снег (на пологих)
    let snow_w = smoothstep(0.68, 0.86, rel) * (1.0 - smoothstep(0.30, 0.55, slope));
    albedo = albedo.lerp(snow, snow_w);
    // мелкая зернистость
    let grain = fbm2(p.x * 0.09, p.z * 0.09, 3, 131, 2.1, 0.55);
    albedo = albedo * (0.86 + 0.28 * grain);

    let sun = scene.sky.sun_dir;
    let ndl = n.dot(sun).max(0.0);
    let mut direct = V3::default();
    if ndl > 0.0 && !occluded(scene, p + n * 0.05, sun, acc) {
        direct = scene.sky.sun_color * (scene.sky.sun_intensity * ndl);
    }
    let amb = scene.sky.hemisphere(n);
    let col = albedo.hadamard(direct + amb);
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
                &Ray {
                    o: p + V3::new(0.0, 0.05, 0.0),
                    d: rdir,
                },
                depth + 1,
                acc,
                cfg,
            )
        } else {
            scene.sky.radiance(rdir)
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

fn shade_sphere(
    scene: &Scene,
    s: &Sphere,
    ray: &Ray,
    t: f32,
    acc: &mut Acc,
    cfg: &RenderConfig,
) -> V3 {
    let p = ray.at(t);
    let n = (p - s.c).norm();
    let sun = scene.sky.sun_dir;
    let ndl = n.dot(sun).max(0.0);
    let mut direct = V3::default();
    if ndl > 0.0 && !occluded(scene, p + n * 0.05, sun, acc) {
        direct = scene.sky.sun_color * (scene.sky.sun_intensity * ndl);
    }
    let m = fbm2(p.x * 0.11, p.y * 0.11 + p.z * 0.07, 4, 55, 2.0, 0.55);
    let albedo = s.albedo * (0.70 + 0.60 * m);
    let amb = scene.sky.hemisphere(n);
    let hv = (sun + (-ray.d)).norm();
    let spec = n.dot(hv).max(0.0).powf(48.0) * 0.35;
    let col = albedo.hadamard(direct + amb)
        + scene.sky.sun_color * (spec * scene.sky.sun_intensity * 0.25);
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
    let fc = scene.sky.radiance(hd);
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
