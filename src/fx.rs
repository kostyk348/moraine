//! Волюметрика экранного пространства (WP13, узел 14): радиальные световые лучи от солнца
//! (`god rays`) как чистая детерминированная пост-функция от 8-битного RGB-кадра.
//! Применяется в хосте после рендера (CLI / GUI-воркер) — поэтому одинакова для CPU- и GPU-пути,
//! как и стили. O(w·h·RAYS) без аллокаций кроме маски источника.

use crate::camera::Camera;
use crate::math::V3;

const RAYS: usize = 14;

/// Куда на экране светит солнце: нормализованные координаты (u — вправо, v — вниз),
/// согласованные с `Camera::ray`. None — солнце за камерой (z ≤ 0.05) или слишком сбоку.
pub fn sun_screen(cam: &Camera, sun_dir: V3) -> Option<(f32, f32)> {
    let fwd = (cam.target - cam.pos).norm();
    let right = fwd.cross(V3::new(0.0, 1.0, 0.0)).norm();
    let up = right.cross(fwd);
    let half_h = (cam.fov_y_deg.to_radians() * 0.5).tan().max(1e-4);
    let half_w = half_h * cam.aspect.max(1e-4);
    let d = sun_dir.norm();
    let z = d.dot(fwd);
    if z <= 0.05 {
        return None;
    }
    let sx = d.dot(right) / (z * half_w);
    let sy = d.dot(up) / (z * half_h);
    let u = 0.5 + 0.5 * sx;
    let v = 0.5 - 0.5 * sy;
    if !(-0.5..=1.5).contains(&u) || !(-0.5..=1.5).contains(&v) {
        return None;
    }
    Some((u, v))
}

#[inline]
fn lum(r: u8, g: u8, b: u8) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

/// Радиальные световые лучи: яркие участки (небо у солнца, блики) растягиваются к точке
/// источника `sun` (нормированные u,v). `strength`: 0 — no-op. Семя не нужно — детерминировано.
pub fn god_rays(w: usize, h: usize, rgb: &mut [u8], sun: (f32, f32), strength: f32, color: V3) {
    if strength <= 0.0 || w == 0 || h == 0 || rgb.len() < w * h * 3 || !strength.is_finite() {
        return;
    }
    let sx = sun.0.clamp(-0.5, 1.5) * w as f32;
    let sy = sun.1.clamp(-0.5, 1.5) * h as f32;
    // маска ярких пикселей (порог 0.72 лумы), слегка размытая по 3×3 для мягкости
    let mut mask = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            let l = lum(rgb[i], rgb[i + 1], rgb[i + 2]);
            mask[y * w + x] = ((l - 0.72) * 3.0).max(0.0);
        }
    }
    let mut soft = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            let mut cnt = 0.0;
            for dy in -1i32..=1 {
                let yy = y as i32 + dy;
                if yy < 0 || yy >= h as i32 {
                    continue;
                }
                for dx in -1i32..=1 {
                    let xx = x as i32 + dx;
                    if xx < 0 || xx >= w as i32 {
                        continue;
                    }
                    acc += mask[yy as usize * w + xx as usize];
                    cnt += 1.0;
                }
            }
            soft[y * w + x] = if cnt > 0.0 { acc / cnt } else { 0.0 };
        }
    }
    let k_add = 0.085 * strength.min(4.0);
    let (cr, cg, cb) = (color.x.clamp(0.0, 1.0), color.y.clamp(0.0, 1.0), color.z.clamp(0.0, 1.0));
    // накопление «вдоль луча к солнцу»: для каждого пикселя шагаем к источнику
    for y in 0..h {
        for x in 0..w {
            let dx = sx - x as f32;
            let dy = sy - y as f32;
            let mut acc = 0.0;
            for k in 0..RAYS {
                let f = (k as f32 + 0.5) / RAYS as f32 * 0.55;
                let px = x as f32 + dx * f;
                let py = y as f32 + dy * f;
                if px < 0.0 || py < 0.0 || px >= (w as f32 - 1.0) || py >= (h as f32 - 1.0) {
                    continue;
                }
                let ix = px as usize;
                let iy = py as usize;
                let fx = px - ix as f32;
                let fy = py - iy as f32;
                let m00 = soft[iy * w + ix];
                let m10 = soft[iy * w + ix + 1];
                let m01 = soft[(iy + 1) * w + ix];
                let m11 = soft[(iy + 1) * w + ix + 1];
                let m = (m00 * (1.0 - fx) + m10 * fx) * (1.0 - fy) + (m01 * (1.0 - fx) + m11 * fx) * fy;
                acc += m * (1.0 - f * 0.9);
            }
            let add = acc * k_add / RAYS as f32 * 3.0;
            if add > 0.001 {
                let i = (y * w + x) * 3;
                rgb[i] = (rgb[i] as f32 + add * cr * 255.0).min(255.0) as u8;
                rgb[i + 1] = (rgb[i + 1] as f32 + add * cg * 255.0).min(255.0) as u8;
                rgb[i + 2] = (rgb[i + 2] as f32 + add * cb * 255.0).min(255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_screen_projection() {
        let cam = Camera { pos: V3::new(0.0, 0.0, 0.0), target: V3::new(0.0, 0.0, 10.0), fov_y_deg: 60.0, aspect: 1.0 };
        let c = sun_screen(&cam, V3::new(0.0, 0.0, 1.0)).unwrap();
        assert!((c.0 - 0.5).abs() < 1e-5 && (c.1 - 0.5).abs() < 1e-5, "{c:?}");
        // в мире +X — это левая часть экрана (right = fwd × up = −X), вверх → v меньше
        let l = sun_screen(&cam, V3::new(0.3, 0.0, 1.0)).unwrap();
        assert!(l.0 < 0.5, "{l:?}");
        let r = sun_screen(&cam, V3::new(-0.3, 0.0, 1.0)).unwrap();
        assert!(r.0 > 0.5, "{r:?}");
        let hi = sun_screen(&cam, V3::new(0.0, 0.3, 1.0)).unwrap();
        assert!(hi.1 < 0.5, "{hi:?}");
        // за камерой или слишком сбоку — None
        assert!(sun_screen(&cam, V3::new(0.0, 0.0, -1.0)).is_none());
        assert!(sun_screen(&cam, V3::new(5.0, 0.0, 1.0)).is_none());
    }

    fn frame(w: usize, h: usize) -> Vec<u8> {
        let mut v = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                // тёмный фон + яркое пятно у (w*3/4, h/2)
                let bx = (w * 3 / 4) as i32;
                let by = (h / 2) as i32;
                let hot = (x as i32 - bx).pow(2) + (y as i32 - by).pow(2) <= 4;
                if hot {
                    v[i] = 255;
                    v[i + 1] = 235;
                    v[i + 2] = 190;
                } else {
                    v[i] = 10;
                    v[i + 1] = 12;
                    v[i + 2] = 14;
                }
            }
        }
        v
    }

    #[test]
    fn god_rays_deterministic_and_directional() {
        let (w, h) = (48, 24);
        let base = frame(w, h);
        // strength 0 — no-op
        let mut a = base.clone();
        god_rays(w, h, &mut a, (0.25, 0.5), 0.0, V3::new(1.0, 0.84, 0.58));
        assert_eq!(a, base);
        // два прогона идентичны
        let mut r1 = base.clone();
        god_rays(w, h, &mut r1, (0.25, 0.5), 1.0, V3::new(1.0, 0.84, 0.58));
        let mut r2 = base.clone();
        god_rays(w, h, &mut r2, (0.25, 0.5), 1.0, V3::new(1.0, 0.84, 0.58));
        assert_eq!(r1, r2);
        assert_ne!(r1, base);
        // пиксель ЗА пятном по лучу от солнца (солнце x=12, пятно x=36, пиксель x=44) стал ярче
        let i = ((h / 2) * w + (w - 4)) * 3;
        assert!(r1[i] as u16 + r1[i + 1] as u16 + r1[i + 2] as u16 > base[i] as u16 + base[i + 1] as u16 + base[i + 2] as u16, "луч не прошёл");
        // тёплый оттенок: прирост красного ≥ синего
        assert!(r1[i] as u16 - base[i] as u16 >= r1[i + 2] as u16 - base[i + 2] as u16);
        // пиксель вдали от луча (левый верхний угол) не тронут
        assert_eq!(&r1[0..3], &base[0..3]);
        // сила 2.0 ярче силы 1.0 (не переполняя)
        let mut r3 = base.clone();
        god_rays(w, h, &mut r3, (0.25, 0.5), 2.0, V3::new(1.0, 0.84, 0.58));
        assert!(r3[i] >= r1[i]);
    }
}
