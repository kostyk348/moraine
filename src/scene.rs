//! Описание сцены: параметры (SceneParams) + собранные данные (Scene: террейн, вода,
//! небо, примитивы). Модуль собирает данные, но не рендерит; рендер знает сцену через
//! эти поля. Слайдеры GUI и флаги CLI меняют только `SceneParams`.

use crate::math::{Ray, V3};
use crate::noise::{fbm2, ridged2};
use crate::dte::DteGraph;
use crate::sky::Sky;
use crate::terrain::HeightField;

#[derive(Clone, Debug, PartialEq)]
pub struct Sphere {
    pub c: V3,
    pub r: f32,
    pub albedo: V3,
}

impl Sphere {
    /// Ближайшее пересечение в (tmin, tmax). O(1).
    #[inline]
    pub fn intersect(&self, ray: &Ray, tmin: f32, tmax: f32) -> Option<f32> {
        let oc = ray.o - self.c;
        let b = oc.dot(ray.d);
        let cc = oc.dot(oc) - self.r * self.r;
        let disc = b * b - cc;
        if disc < 0.0 {
            return None;
        }
        let sq = disc.sqrt();
        let t1 = -b - sq;
        if t1 > tmin && t1 < tmax {
            return Some(t1);
        }
        let t2 = -b + sq;
        if t2 > tmin && t2 < tmax {
            return Some(t2);
        }
        None
    }
}

pub struct Scene {
    pub terrain: HeightField,
    pub water_y: Option<f32>,
    pub sky: Sky,
    pub boulders: Vec<Sphere>,
    pub seed: u32,
}

/// Параметры сцены — то, что крутят слайдеры GUI и флаги CLI.
/// Значения по умолчанию воспроизводят исходный кадр STUDY 07 (docs/frame.png).
#[derive(Clone, Debug, PartialEq)]
pub struct SceneParams {
    pub seed: u32,
    pub terrain_n: usize,
    /// Азимут солнца, градусы: 0° = +X, 90° = +Z. 128.2° — слева-сзади от камеры.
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
    pub fn default_boulders(&self) -> Vec<Sphere> {
        let sea = self.sea_level;
        vec![
            Sphere { c: V3::new(408.0, sea + 5.0, 896.0), r: 10.0, albedo: V3::new(0.12, 0.11, 0.10) },
            Sphere { c: V3::new(442.0, sea + 2.5, 922.0), r: 5.5, albedo: V3::new(0.10, 0.095, 0.09) },
            Sphere { c: V3::new(372.0, sea + 2.0, 934.0), r: 4.2, albedo: V3::new(0.11, 0.10, 0.095) },
        ]
    }

    /// Собрать сцену из параметров: рельеф (DTE или встроенный остров) → небо → примитивы.
    pub fn build_with_boulders(&self, boulders: Vec<Sphere>) -> Scene {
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
        Scene {
            terrain,
            water_y: if self.water { Some(sea) } else { None },
            sky,
            boulders,
            seed,
        }
    }

    /// Сцена с валунами по умолчанию.
    pub fn build(&self) -> Scene {
        self.build_with_boulders(self.default_boulders())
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

    #[test]
    fn sphere_intersect_hits_and_misses() {
        let s = Sphere {
            c: V3::new(0.0, 0.0, 0.0),
            r: 1.0,
            albedo: V3::splat(0.5),
        };
        let hit = Ray::new(V3::new(0.0, 0.0, 5.0), V3::new(0.0, 0.0, -1.0));
        let t = s.intersect(&hit, 1e-3, 1e3).expect("должен попасть");
        assert!((t - 4.0).abs() < 1e-5);
        let miss = Ray::new(V3::new(0.0, 2.0, 5.0), V3::new(0.0, 0.0, -1.0));
        assert!(s.intersect(&miss, 1e-3, 1e3).is_none());
    }

    #[test]
    fn terrain_has_sea_below_and_peaks_above() {
        let s = SceneParams {
            terrain_n: 64,
            ..Default::default()
        }
        .build();
        assert!(s.terrain.max_h > 60.0, "пики слишком низкие: {}", s.terrain.max_h);
        let sea = s.water_y.unwrap();
        // угол поля — под водой (край острова)
        assert!(s.terrain.height_clamped(2.0, 2.0) < sea);
        // центр — суша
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
        // азимут/высота реально меняют направление
        let p2 = SceneParams {
            sun_az_deg: 300.0,
            sun_el_deg: 60.0,
            ..Default::default()
        };
        assert!((p2.sun_dir() - d).len() > 0.5);
        assert!(p2.sun_dir().y > 0.85);
    }

    #[test]
    fn water_toggle_and_sea_level_affect_scene() {
        let dry = SceneParams {
            water: false,
            terrain_n: 32,
            ..Default::default()
        }
        .build();
        assert!(dry.water_y.is_none());
        let hi = SceneParams {
            sea_level: 30.0,
            terrain_n: 32,
            ..Default::default()
        }
        .build();
        assert_eq!(hi.water_y, Some(30.0));
        assert!((hi.boulders[0].c.y - 35.0).abs() < 1e-4);
    }
}
