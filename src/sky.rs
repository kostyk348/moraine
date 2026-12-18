//! Аналитическое небо: градиент зенит→горизонт, солнечный диск с гало,
//! процедурный слой облаков на плоскости (fBm), полусферический ambient.
//! Знает только направление луча и свои параметры.

use crate::math::{smoothstep, V3};
use crate::noise::fbm2;

#[derive(Clone)]
pub struct Sky {
    pub sun_dir: V3,      // единичный вектор НА солнце
    pub sun_color: V3,    // HDR-цвет прямого света (без множителя intensity)
    pub sun_intensity: f32,
    pub zenith: V3,
    pub horizon: V3,
    pub ground: V3,
    pub ambient: f32,
    pub cloud_cover: f32, // 0..1
    pub cloud_alt: f32,   // высота слоя облаков в мировых единицах
    pub cloud_seed: u32,
    pub cloud_drift: f32,
}

impl Sky {
    /// Излучение неба в направлении d (HDR).
    pub fn radiance(&self, d: V3) -> V3 {
        let y = d.y;
        let mut c = if y >= 0.0 {
            // горизонт ярче и теплее, зенит синее
            let t = (y.max(0.0)).powf(0.55);
            self.horizon.lerp(self.zenith, t)
        } else {
            self.ground.lerp(self.horizon, (1.0 + y).clamp(0.0, 1.0).powf(1.5))
        };

        // тёплая полоса у горизонта на стороне солнца (закатный воздух)
        if y > 0.0 {
            let warm = (1.0 - y.min(1.0)).powf(5.0) * (0.30 + 0.70 * d.dot(self.sun_dir).max(0.0));
            c = c + self.sun_color * (warm * 0.32);
        }
        let sd = d.dot(self.sun_dir).max(0.0);
        if sd > 0.0 {
            // диск ~0.5° + два гало-ореола
            let disc = smoothstep(0.99985, 0.99993, sd) * 22.0;
            let glow = sd.powf(180.0) * 0.60 + sd.powf(90.0) * 0.45 + sd.powf(18.0) * 0.08;
            c = c + self.sun_color * (disc + glow * self.sun_intensity);
        }

        // облака: пересечение луча с плоскостью y = cloud_alt
        if self.cloud_cover > 0.0 && y > 0.012 {
            let k = self.cloud_alt / y;
            // масштаб 1/мировые единицы; ограничиваем, чтобы шум не уходил в бесконечность
            let kk = k.min(60_000.0) * 0.0005;
            let qx = d.x * kk + self.cloud_drift;
            let qz = d.z * kk;
            let n = fbm2(qx, qz, 5, self.cloud_seed, 2.05, 0.52);
            let edge = 1.0 - self.cloud_cover;
            let cov = smoothstep(edge, edge + 0.28, n);
            // борт облака: подмешиваем сам шум, чтобы не было «молока»
            let fade = smoothstep(0.012, 0.14, y);
            let lit = 0.25 + 0.95 * sd.max(0.0);
            let shade = 0.42 + 0.95 * (n - edge).clamp(0.0, 1.0);
            let cloud_col =
                (self.horizon * 0.35 + self.sun_color * 0.65 * lit).hadamard(V3::splat(shade));
            c = c.lerp(cloud_col, cov * fade * 0.82);
        }
        c
    }

    /// Приближённый полусферический ambient для нормали n.
    pub fn hemisphere(&self, n: V3) -> V3 {
        let up = n.y.max(0.0);
        let band = self.ground * 0.35 + self.horizon * 0.55;
        let top = band.lerp(self.zenith, up.sqrt())
            + self.sun_color * (self.sun_intensity * 0.045 * (0.5 + 0.5 * n.dot(self.sun_dir)).max(0.0));
        top * self.ambient
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_sky() -> Sky {
        Sky {
            sun_dir: V3::new(-0.55, 0.40, 0.70).norm(),
            sun_color: V3::new(1.0, 0.86, 0.68),
            sun_intensity: 3.2,
            zenith: V3::new(0.12, 0.26, 0.55) * 1.15,
            horizon: V3::new(0.78, 0.82, 0.88) * 0.95,
            ground: V3::new(0.20, 0.21, 0.23),
            ambient: 0.42,
            cloud_cover: 0.45,
            cloud_alt: 900.0,
            cloud_seed: 5,
            cloud_drift: 0.0,
        }
    }

    #[test]
    fn radiance_is_finite_everywhere() {
        let s = test_sky();
        for i in 0..200 {
            let a = i as f32 * 0.1;
            for el in [-0.9f32, -0.05, 0.0, 0.013, 0.2, 0.9, 1.0] {
                let d = V3::new(a.cos() * (1.0 - el * el).max(0.0).sqrt(), el, a.sin() * (1.0 - el * el).max(0.0).sqrt()).norm();
                let c = s.radiance(d);
                assert!(c.x.is_finite() && c.y.is_finite() && c.z.is_finite());
                assert!(c.x >= 0.0 && c.y >= 0.0 && c.z >= 0.0, "отрицательное излучение {c:?}");
            }
        }
    }

    #[test]
    fn sun_direction_is_bright() {
        let s = test_sky();
        let sun = s.radiance(s.sun_dir);
        let away = s.radiance(-s.sun_dir + V3::new(0.0, 0.6, 0.0));
        assert!(sun.luminance() > away.luminance() * 5.0);
    }
}
