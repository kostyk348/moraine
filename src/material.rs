//! Материалы Moraine (WP4): параметрическая модель поверхности.
//!
//! Одна и та же математика на CPU (`src/render.rs`) и GPU (`gpu/src/shader.wgsl`):
//! - альбедо: `albedo * (1 + noise_amt * (2*n - 1))`, `n = fbm2(x*s, z*s + y*s/2, 4 oct, seed 77, 2.0, 0.5)`
//! - bump: `h(p) = fbm2(x*s, z*s + y*s/2, 3 oct, seed 131, 2.1, 0.55)`, градиент центральной разностью
//!   с шагом `e = 0.5/s`: `n' = norm(n - bump*(h(p+e_x)-h(p-e_x), 0, h(p+e_z)-h(p-e_z)))`,
//!   если n'.y < 0.05 — приподнимаем (нормаль не уходит под горизонт)
//! - блик: Блинн-Фонг `pow(max(n·h,0), gloss) * spec * sun_intensity * 0.25` (только при видимом солнце)
//! - отражение: доля `reflect` (0..1) — луч отражается от нормали (глубина ≤ 2)
//! - самосвет: `emission` (линейный, до тонмаппинга)

use crate::math::V3;
use crate::noise::fbm2;

pub const SEED_ALBEDO: u32 = 77;
pub const SEED_BUMP: u32 = 131;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// Базовый цвет (линейный).
    pub albedo: V3,
    /// Масштаб шума альбедо (1/ед.); 0 — без шума.
    pub noise_scale: f32,
    /// Амплитуда шума альбедо, 0..1.
    pub noise_amt: f32,
    /// Сила bump-возмущения нормали; 0 — выкл.
    pub bump: f32,
    /// Масштаб шума bump (1/ед.).
    pub bump_scale: f32,
    /// Сила блика (0 — без блика).
    pub spec: f32,
    /// Степень блика (power).
    pub gloss: f32,
    /// Доля зеркального отражения, 0..1.
    pub reflect: f32,
    /// Самосвет (линейный).
    pub emission: V3,
    /// Непрозрачность: 1 — обычная поверхность; <1 — пропускает (стекло), доля поверхности = opacity.
    pub opacity: f32,
    /// Показатель преломления (1..3) для прозрачных материалов.
    pub ior: f32,
}

impl Default for Material {
    /// Нейтральный серый материал без шума/блика/отражения.
    fn default() -> Self {
        Material {
            albedo: V3::new(0.5, 0.5, 0.5),
            noise_scale: 0.0,
            noise_amt: 0.0,
            bump: 0.0,
            bump_scale: 0.1,
            spec: 0.0,
            gloss: 48.0,
            reflect: 0.0,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 1.0,
            ior: 1.5,
        }
    }
}

/// Шум материала: `fbm2(x*s, z*s + y*s/2, 4, 77, 2.0, 0.5)`.
#[inline]
pub fn noise_at(p: V3, scale: f32) -> f32 {
    fbm2(
        p.x * scale,
        p.z * scale + p.y * (scale * 0.5),
        4,
        SEED_ALBEDO,
        2.0,
        0.5,
    )
}

/// Высота bump-поля для градиента (3 октавы, seed 131).
#[inline]
pub fn bump_h(p: V3, s: f32) -> f32 {
    fbm2(
        p.x * s,
        p.z * s + p.y * (s * 0.5),
        3,
        SEED_BUMP,
        2.1,
        0.55,
    )
}

/// Возмущение нормали градиентом bump-поля. CPU ≡ WGSL `bump_n`.
#[inline]
pub fn bump_normal_at(p: V3, n: V3, bump: f32, s: f32) -> V3 {
    if bump <= 1e-4 {
        return n;
    }
    let s = s.max(1e-4);
    let e = 0.5 / s;
    let hx = bump_h(p + V3::new(e, 0.0, 0.0), s) - bump_h(p - V3::new(e, 0.0, 0.0), s);
    let hz = bump_h(p + V3::new(0.0, 0.0, e), s) - bump_h(p - V3::new(0.0, 0.0, e), s);
    let nn = V3::new(n.x - bump * hx, n.y, n.z - bump * hz).norm();
    if nn.y < 0.05 {
        V3::new(nn.x, 0.05, nn.z).norm()
    } else {
        nn
    }
}

impl Material {
    pub const fn new(albedo: V3) -> Self {
        Material {
            albedo,
            noise_scale: 0.0,
            noise_amt: 0.0,
            bump: 0.0,
            bump_scale: 0.1,
            spec: 0.0,
            gloss: 48.0,
            reflect: 0.0,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 1.0,
            ior: 1.5,
        }
    }

    pub fn with_albedo(mut self, albedo: V3) -> Self {
        self.albedo = albedo;
        self
    }

    /// Альбедо в точке p с шумом (CPU ≡ WGSL `mat_albedo`).
    #[inline]
    pub fn albedo_at(&self, p: V3) -> V3 {
        if self.noise_scale <= 0.0 || self.noise_amt <= 0.0 {
            return self.albedo;
        }
        let nz = noise_at(p, self.noise_scale);
        let f = 1.0 + self.noise_amt * (2.0 * nz - 1.0);
        V3::new(
            (self.albedo.x * f).max(0.0),
            (self.albedo.y * f).max(0.0),
            (self.albedo.z * f).max(0.0),
        )
    }

    /// Нормаль с учётом bump.
    #[inline]
    pub fn bump_normal(&self, p: V3, n: V3) -> V3 {
        bump_normal_at(p, n, self.bump, self.bump_scale)
    }

    /// Трава острова (слой рельефа).
    pub fn grass() -> Self {
        Material {
            albedo: V3::new(0.09, 0.20, 0.05),
            noise_scale: 0.013,
            noise_amt: 0.28,
            bump: 0.35,
            bump_scale: 0.09,
            spec: 0.0,
            gloss: 24.0,
            reflect: 0.0,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 1.0,
            ior: 1.5,
        }
    }

    /// Песок берега.
    pub fn sand() -> Self {
        Material {
            albedo: V3::new(0.45, 0.37, 0.25),
            noise_scale: 0.02,
            noise_amt: 0.18,
            bump: 0.25,
            bump_scale: 0.12,
            spec: 0.05,
            gloss: 16.0,
            reflect: 0.0,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 1.0,
            ior: 1.5,
        }
    }

    /// Скала (склоны и высоты).
    pub fn rock() -> Self {
        Material {
            albedo: V3::new(0.17, 0.145, 0.12),
            noise_scale: 0.03,
            noise_amt: 0.30,
            bump: 0.55,
            bump_scale: 0.07,
            spec: 0.18,
            gloss: 32.0,
            reflect: 0.0,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 1.0,
            ior: 1.5,
        }
    }

    /// Снег на пиках.
    pub fn snow() -> Self {
        Material {
            albedo: V3::new(0.86, 0.88, 0.93),
            noise_scale: 0.015,
            noise_amt: 0.10,
            bump: 0.20,
            bump_scale: 0.05,
            spec: 0.45,
            gloss: 64.0,
            reflect: 0.05,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 1.0,
            ior: 1.5,
        }
    }

    /// Стекло: почти невидимое, сильный блик, преломление ior 1.5.
    pub fn glass() -> Self {
        Material {
            albedo: V3::new(0.86, 0.93, 0.96),
            noise_scale: 0.0,
            noise_amt: 0.0,
            bump: 0.0,
            bump_scale: 0.1,
            spec: 0.90,
            gloss: 220.0,
            reflect: 0.0,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 0.12,
            ior: 1.5,
        }
    }

    /// Прибрежный камень (валуны/скалы по умолчанию).
    pub fn boulder() -> Self {
        Material {
            albedo: V3::new(0.12, 0.11, 0.10),
            noise_scale: 0.11,
            noise_amt: 0.30,
            bump: 0.50,
            bump_scale: 0.11,
            spec: 0.35,
            gloss: 24.0,
            reflect: 0.0,
            emission: V3::new(0.0, 0.0, 0.0),
            opacity: 1.0,
            ior: 1.5,
        }
    }
}

/// Пороговые параметры смешения слоёв рельефа + сами слои (индексы 0..4 в Scene.materials).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainMaterials {
    pub grass: Material,
    pub sand: Material,
    pub rock: Material,
    pub snow: Material,
    /// Снег: rel от `snow_lo` до `snow_hi` (по высоте над морем / 125).
    pub snow_lo: f32,
    pub snow_hi: f32,
    /// Скала по склону (slope = 1 - n.y).
    pub rock_slope_lo: f32,
    pub rock_slope_hi: f32,
    /// Скала по высоте (rel).
    pub rock_rel_lo: f32,
    pub rock_rel_hi: f32,
}

impl Default for TerrainMaterials {
    fn default() -> Self {
        TerrainMaterials {
            grass: Material::grass(),
            sand: Material::sand(),
            rock: Material::rock(),
            snow: Material::snow(),
            snow_lo: 0.68,
            snow_hi: 0.86,
            rock_slope_lo: 0.22,
            rock_slope_hi: 0.50,
            rock_rel_lo: 0.45,
            rock_rel_hi: 0.80,
        }
    }
}

/// Индексы слоёв рельефа в Scene.materials (фиксированный порядок).
pub const LAYER_GRASS: usize = 0;
pub const LAYER_SAND: usize = 1;
pub const LAYER_ROCK: usize = 2;
pub const LAYER_SNOW: usize = 3;
pub const TERRAIN_LAYERS: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_albedo_noise_is_deterministic_and_bounded() {
        let m = Material::grass();
        let p = V3::new(123.0, 40.0, 456.0);
        let a1 = m.albedo_at(p);
        let a2 = m.albedo_at(p);
        assert_eq!(a1, a2);
        // модуляция в пределах [1-amt, 1+amt] * albedo
        let lo = m.albedo.x * (1.0 - m.noise_amt) - 1e-4;
        let hi = m.albedo.x * (1.0 + m.noise_amt);
        assert!(a1.x >= lo.min(m.albedo.x) && a1.x <= hi + 1e-3, "a1.x={} lo={lo} hi={hi}", a1.x);
        // без шума — ровно albedo
        let flat = Material::new(V3::new(0.2, 0.3, 0.4));
        assert_eq!(flat.albedo_at(p), V3::new(0.2, 0.3, 0.4));
    }

    #[test]
    fn bump_normal_perturbs_and_stays_above_horizon() {
        let up = V3::new(0.0, 1.0, 0.0);
        let m = Material::rock();
        let p = V3::new(300.0, 20.0, 500.0);
        let n = m.bump_normal(p, up);
        assert!((n.len() - 1.0).abs() < 1e-4, "нормаль не единичная: {n:?}");
        assert!(n.y > 0.0 && n.y >= 0.05 - 1e-6);
        // вне рельефа? bump заметно меняет направление
        assert!((n - up).len() > 0.05, "bump не возмущает нормаль: {n:?}");
        // bump=0 — нормаль не меняется
        let flat = Material::new(V3::new(0.3, 0.3, 0.3));
        assert_eq!(flat.bump_normal(p, up), up);
        // CPU совпадает с bump_normal_at
        assert_eq!(bump_normal_at(p, up, m.bump, m.bump_scale), n);
    }

    #[test]
    fn glass_material_defaults_and_opacity() {
        let g = Material::glass();
        assert!(g.opacity < 0.2 && g.ior == 1.5 && g.spec > 0.5);
        assert_eq!(Material::default().opacity, 1.0);
        assert_eq!(Material::rock().ior, 1.5);
        assert_eq!(Material::default().ior, 1.5);
    }

    #[test]
    fn terrain_materials_defaults_match_layers() {
        let tm = TerrainMaterials::default();
        assert_eq!(tm.grass, Material::grass());
        assert_eq!(tm.sand, Material::sand());
        assert_eq!(tm.rock, Material::rock());
        assert_eq!(tm.snow, Material::snow());
        assert!(tm.snow_lo < tm.snow_hi && tm.rock_slope_lo < tm.rock_slope_hi);
    }
}
