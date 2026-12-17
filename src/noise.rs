//! Детерминированный процедурный шум: value noise, fBm, ridged fBm.
//! Никакого состояния: результат зависит только от (x, z, seed, octaves).

#[inline]
pub fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
pub fn hash2i(ix: i32, iz: i32, seed: u32) -> u32 {
    let a = (ix as u32).wrapping_mul(0x9E37_79B1);
    let b = (iz as u32).wrapping_mul(0x85EB_CA77);
    hash_u32(a ^ b.rotate_left(13) ^ seed.wrapping_mul(0xC2B2_AE3D))
}

/// Равномерное значение в [0, 1) по целочисленной решётке.
#[inline]
pub fn hash2f(ix: i32, iz: i32, seed: u32) -> f32 {
    ((hash2i(ix, iz, seed) >> 8) as f32) * (1.0 / 16_777_216.0)
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise с гладкой интерполяцией. O(1), 4 хэша.
pub fn value_noise2(x: f32, z: f32, seed: u32) -> f32 {
    let xf = x.floor();
    let zf = z.floor();
    let fx = x - xf;
    let fz = z - zf;
    let ix = xf as i32;
    let iz = zf as i32;
    let a = hash2f(ix, iz, seed);
    let b = hash2f(ix + 1, iz, seed);
    let c = hash2f(ix, iz + 1, seed);
    let d = hash2f(ix + 1, iz + 1, seed);
    let u = fade(fx);
    let v = fade(fz);
    let ab = a + (b - a) * u;
    let cd = c + (d - c) * u;
    ab + (cd - ab) * v
}

/// Обычный fBm, нормированный в [0, 1]. Стоимость O(octaves).
pub fn fbm2(x: f32, z: f32, octaves: u32, seed: u32, lacunarity: f32, gain: f32) -> f32 {
    let mut amp = 1.0f32;
    let mut freq = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    let mut s = seed;
    for _ in 0..octaves {
        sum += amp * value_noise2(x * freq, z * freq, s);
        norm += amp;
        amp *= gain;
        freq *= lacunarity;
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    }
    if norm > 0.0 {
        sum / norm
    } else {
        0.0
    }
}

/// Ridged multifractal: гребни на n=0.5, взвешивание по предыдущей октаве.
/// Даёт «горные» хребты вместо холмов. Нормирован в [0, 1].
pub fn ridged2(x: f32, z: f32, octaves: u32, seed: u32, lacunarity: f32, gain: f32) -> f32 {
    let mut amp = 1.0f32;
    let mut freq = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    let mut weight = 1.0f32;
    let mut s = seed;
    for _ in 0..octaves {
        let n = value_noise2(x * freq, z * freq, s);
        let r = 1.0 - (2.0 * n - 1.0).abs();
        let r2 = r * r * weight;
        weight = (r2 * 2.0).clamp(0.0, 1.0);
        sum += amp * r2;
        norm += amp;
        amp *= gain;
        freq *= lacunarity;
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    }
    if norm > 0.0 {
        sum / norm
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_ranged() {
        for i in 0..64 {
            let x = i as f32 * 0.37;
            let z = i as f32 * -0.21 + 3.0;
            let a = fbm2(x, z, 6, 12345, 2.0, 0.5);
            let b = fbm2(x, z, 6, 12345, 2.0, 0.5);
            assert_eq!(a, b, "fBm обязан быть детерминированным");
            assert!((0.0..=1.0).contains(&a), "fBm вне [0,1]: {a}");
            let r = ridged2(x, z, 6, 77, 2.07, 0.52);
            assert!((0.0..=1.0).contains(&r), "ridged вне [0,1]: {r}");
        }
    }

    #[test]
    fn different_seed_differs() {
        let a = fbm2(1.3, 2.7, 5, 1, 2.0, 0.5);
        let b = fbm2(1.3, 2.7, 5, 2, 2.0, 0.5);
        assert!((a - b).abs() > 1e-4);
    }

    #[test]
    fn value_noise_continuous() {
        // шаг 1e-3 по x: изменение не больше 4e-3 (липшицевость)
        let mut prev = value_noise2(0.0, 0.3, 9);
        for i in 1..=1000 {
            let v = value_noise2(i as f32 * 1e-3, 0.3, 9);
            assert!((v - prev).abs() < 4e-3, "разрыв в value noise на шаге {i}");
            prev = v;
        }
    }
}
