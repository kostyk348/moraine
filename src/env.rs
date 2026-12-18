//! HDRI/IBL (WP6, узел 26): equirect-карта окружения из .pfm/.exr (наши форматы).
//! Выборка билинейная; формула направления совпадает с WGSL `env_sample`:
//! `u = atan2(d.z, d.x)/(2π)+0.5`, `v = acos(clamp(d.y,−1,1))/π` (v=0 — зенит).

use crate::hdr;
use crate::math::V3;

pub const PI_F: f32 = 3.14159265;

#[derive(Clone, Debug, PartialEq)]
pub struct EnvMap {
    /// Ширина equirect-карты.
    pub w: usize,
    /// Высота equirect-карты.
    pub h: usize,
    /// RGB f32 сверху вниз (как в PFM/EXR после чтения), w*h*3.
    pub data: Vec<f32>,
}

impl EnvMap {
    pub fn from_file(path: &str) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let low = path.to_ascii_lowercase();
        if low.ends_with(".pfm") {
            let (w, h, data) = hdr::read_pfm(&bytes)?;
            Self::new(w, h, data)
        } else if low.ends_with(".exr") {
            let (w, h, data) = hdr::read_exr(&bytes)?;
            Self::new(w, h, data)
        } else {
            Err("env: поддерживаются .pfm и .exr (uncompressed HALF)".into())
        }
    }

    pub fn new(w: usize, h: usize, data: Vec<f32>) -> Result<Self, String> {
        if w < 2 || h < 2 || w > 4096 || h > 2048 || data.len() != w * h * 3 {
            return Err(format!("env: неверный размер {w}x{h} (нужно 2..4096 x 2..2048, len={})", data.len()));
        }
        Ok(EnvMap { w, h, data })
    }

    /// Проверочная equirect-градиентная карта (небо/горизонт/земля) — для тестов и demo.
    pub fn gradient(w: usize, h: usize) -> Self {
        let mut data = vec![0.0f32; w * h * 3];
        let zen = V3::new(0.05, 0.12, 0.35);
        let hor = V3::new(0.85, 0.62, 0.40);
        let gnd = V3::new(0.08, 0.075, 0.07);
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            let el = (0.5 - v) * PI_F; // +π/2 .. -π/2
            let ey = el.sin();
            let c = if ey >= 0.0 {
                zen.lerp(hor, (1.0 - ey).powf(3.0))
            } else {
                hor.lerp(gnd, (-ey).powf(0.5))
            };
            for x in 0..w {
                let i = (y * w + x) * 3;
                data[i] = c.x;
                data[i + 1] = c.y;
                data[i + 2] = c.z;
            }
        }
        EnvMap { w, h, data }
    }

    #[inline]
    fn texel(&self, x: usize, y: usize) -> V3 {
        let i = (y * self.w + x) * 3;
        V3::new(self.data[i], self.data[i + 1], self.data[i + 2])
    }

    /// Билинейная выборка по направлению d (CPU ≡ WGSL `env_sample`).
    pub fn sample(&self, d: V3) -> V3 {
        let d = d.norm();
        let u = (d.z.atan2(d.x) / (2.0 * PI_F) + 0.5).clamp(0.0, 1.0);
        let v = (d.y.clamp(-1.0, 1.0).acos() / PI_F).clamp(0.0, 1.0);
        let fx = u * self.w as f32 - 0.5;
        let fy = v * self.h as f32 - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let tx = fx - x0;
        let ty = fy - y0;
        let w = self.w as i64;
        let h = self.h as i64;
        let xa = (x0 as i64).rem_euclid(w) as usize;
        let xb = (x0 as i64 + 1).rem_euclid(w) as usize;
        let ya = (y0 as i64).clamp(0, h - 1) as usize;
        let yb = (y0 as i64 + 1).clamp(0, h - 1) as usize;
        let c00 = self.texel(xa, ya);
        let c10 = self.texel(xb, ya);
        let c01 = self.texel(xa, yb);
        let c11 = self.texel(xb, yb);
        let top = c00.lerp(c10, tx);
        let bot = c01.lerp(c11, tx);
        let r = top.lerp(bot, ty);
        V3::new(r.x.max(0.0), r.y.max(0.0), r.z.max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_env_samples_deterministically() {
        let e = EnvMap::gradient(32, 16);
        let up = e.sample(V3::new(0.0, 1.0, 0.0));
        let side = e.sample(V3::new(1.0, 0.01, 0.0));
        let down = e.sample(V3::new(0.0, -1.0, 0.0));
        // зенит синее, горизонт теплее, низ тёмный
        assert!(up.z > up.x, "зенит должен быть синим: {up:?}");
        assert!(side.x > side.z, "горизонт тёплый: {side:?}");
        assert!(down.luminance() < side.luminance());
        // детерминизм и непрерывность по долготе (шов)
        assert_eq!(e.sample(V3::new(0.3, 0.4, 0.5)), e.sample(V3::new(0.3, 0.4, 0.5)));
        let a = e.sample(V3::new(-1.0, 0.05, 1e-4));
        let b = e.sample(V3::new(-1.0, 0.05, -1e-4));
        assert!((a - b).len() < 0.15, "шов u: {a:?} vs {b:?}");
    }

    #[test]
    fn env_from_pfm_bytes_roundtrip() {
        let e = EnvMap::gradient(16, 8);
        let bytes = crate::hdr::pfm_bytes(16, 8, &e.data).unwrap();
        let (w, h, data) = crate::hdr::read_pfm(&bytes).unwrap();
        let e2 = EnvMap::new(w, h, data).unwrap();
        assert_eq!(e, e2);
        // и EXR (HALF) — с точностью half
        let ex = crate::hdr::exr_bytes(16, 8, &e.data).unwrap();
        let (w2, h2, d2) = crate::hdr::read_exr(&ex).unwrap();
        assert_eq!((w2, h2), (16, 8));
        for (a, b) in e.data.iter().zip(d2.iter()) {
            assert!((a - b).abs() < 2e-3 * a.abs().max(1.0));
        }
    }

    #[test]
    fn env_rejects_bad_sizes() {
        assert!(EnvMap::new(1, 4, vec![0.0; 12]).is_err());
        assert!(EnvMap::new(4, 4, vec![0.0; 5]).is_err());
    }
}
