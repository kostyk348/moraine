//! Heightfield-террейн: квадратная сетка (n+1)×(n+1), билинейная интерполяция
//! внутри ячейки, точное пересечение луча с билинейной поверхностью (квадратное
//! уравнение на ячейку) и двухуровневый DDA: блоки (block×block ячеек, кэш
//! максимума высоты) → ячейки.
//!
//! Численная дорога — f32 (та же, что в GPU-шейдере gpu/src/shader.wgsl):
//! высоты хранятся как f32, и оба бэкенда (CPU/GPU) обязаны идти одной
//! арифметикой, иначе на дальних ячейках луч «перекидывает» в соседнюю
//! ячейку и кадры расходятся (проверено: f64-DDA давал 6.6/255, f32 — ≤2/255).
//!
//! Границы модуля: знает только математику и свои данные; о камере, свете,
//! материалах и выводе изображения — ничего.

use crate::math::{Ray, V3};

/// Предохранитель от зацикливания DDA на вырожденных лучах.
pub const MAX_DDA_ITERS: u32 = 16_384;

#[derive(Clone, Copy, Debug, Default)]
pub struct TerrainCounters {
    pub blocks: u64,
    pub cells: u64,
}

pub struct HeightField {
    pub n: usize,          // ячеек по стороне (вершин n+1)
    pub size: f32,         // мир: [0, size] × [0, size]
    pub max_h: f32,        // максимум высоты по всей сетке
    pub h: Vec<f32>,       // (n+1)*(n+1), шаг по z = строка
    pub cell: f32,         // size / n
    pub block: usize,      // ячеек в блоке по стороне
    pub bn: usize,         // блоков по стороне
    pub bmax: Vec<f32>,    // максимум высоты в блоке
}

impl HeightField {
    /// Строит поле из функции высоты f(x, z), x,z ∈ [0, size].
    pub fn from_fn(n: usize, size: f32, f: impl Fn(f32, f32) -> f32) -> Self {
        assert!(n >= 2, "сетка минимум 2×2 ячейки");
        let row = n + 1;
        let mut h = vec![0.0f32; row * row];
        let mut max_h = f32::NEG_INFINITY;
        for iz in 0..=n {
            let z = iz as f32 / n as f32 * size;
            for ix in 0..=n {
                let x = ix as f32 / n as f32 * size;
                let v = f(x, z);
                h[iz * row + ix] = v;
                if v > max_h {
                    max_h = v;
                }
            }
        }
        let block = 8usize;
        let bn = (n + block - 1) / block;
        let mut bmax = vec![f32::NEG_INFINITY; bn * bn];
        for iz in 0..n {
            for ix in 0..n {
                let c = h[iz * row + ix]
                    .max(h[iz * row + ix + 1])
                    .max(h[(iz + 1) * row + ix])
                    .max(h[(iz + 1) * row + ix + 1]);
                let bi = (iz / block) * bn + (ix / block);
                if c > bmax[bi] {
                    bmax[bi] = c;
                }
            }
        }
        HeightField {
            n,
            size,
            max_h,
            h,
            cell: size / n as f32,
            block,
            bn,
            bmax,
        }
    }

    #[inline]
    fn h_at(&self, ix: usize, iz: usize) -> f32 {
        self.h[iz * (self.n + 1) + ix]
    }

    /// Применяет правки рельефа (Terrain Editor, WP7): raise/flatten по сетке точечно
    /// (только ячейки в радиусе правки), затем пересчитывает max_h и bmax. O(Σ r²/cell² + n²).
    pub fn apply_edits(&mut self, edits: &[crate::scene::TerrainEdit]) {
        if edits.is_empty() {
            return;
        }
        let row = self.n + 1;
        for e in edits {
            let (ex, ez, er) = e.center_radius();
            if !(er > 0.0) {
                continue;
            }
            let ix0 = ((ex - er) / self.cell).floor().max(0.0) as usize;
            let ix1 = (((ex + er) / self.cell).ceil() as usize).min(self.n);
            let iz0 = ((ez - er) / self.cell).floor().max(0.0) as usize;
            let iz1 = (((ez + er) / self.cell).ceil() as usize).min(self.n);
            for iz in iz0..=iz1 {
                let z = iz as f32 * self.cell;
                for ix in ix0..=ix1 {
                    let x = ix as f32 * self.cell;
                    let mut v = self.h[iz * row + ix];
                    e.apply(x, z, &mut v);
                    self.h[iz * row + ix] = v;
                }
            }
        }
        // пересчёт максимумов (max_h + блочные bmax) — O(n²)
        self.max_h = f32::NEG_INFINITY;
        for &v in &self.h {
            if v > self.max_h {
                self.max_h = v;
            }
        }
        self.bmax.fill(f32::NEG_INFINITY);
        let (block, bn) = (self.block, self.bn);
        for iz in 0..self.n {
            for ix in 0..self.n {
                let c = self.h[iz * row + ix]
                    .max(self.h[iz * row + ix + 1])
                    .max(self.h[(iz + 1) * row + ix])
                    .max(self.h[(iz + 1) * row + ix + 1]);
                let bi = (iz / block) * bn + (ix / block);
                if c > self.bmax[bi] {
                    self.bmax[bi] = c;
                }
            }
        }
    }

    /// Билинейная высота в точке (x, z); координаты вне поля прижимаются к краю.
    pub fn height_clamped(&self, x: f32, z: f32) -> f32 {
        let gx = (x / self.cell).clamp(0.0, self.n as f32 - 1e-4);
        let gz = (z / self.cell).clamp(0.0, self.n as f32 - 1e-4);
        let ix = gx as usize;
        let iz = gz as usize;
        let u = gx - ix as f32;
        let v = gz - iz as f32;
        let h00 = self.h_at(ix, iz);
        let h10 = self.h_at(ix + 1, iz);
        let h01 = self.h_at(ix, iz + 1);
        let h11 = self.h_at(ix + 1, iz + 1);
        h00 + (h10 - h00) * u + (h01 - h00) * v + (h11 - h10 - h01 + h00) * u * v
    }

    /// Нормаль из центральной разности по билинейной поверхности.
    pub fn normal(&self, x: f32, z: f32) -> V3 {
        let e = self.cell * 0.5;
        let hx = self.height_clamped(x + e, z) - self.height_clamped(x - e, z);
        let hz = self.height_clamped(x, z + e) - self.height_clamped(x, z - e);
        V3::new(-hx, 2.0 * e, -hz).norm()
    }

    /// Ближайшее пересечение луча с поверхностью в интервале (tmin, tmax).
    pub fn intersect(
        &self,
        ray: &Ray,
        tmin: f32,
        tmax: f32,
        c: &mut TerrainCounters,
    ) -> Option<f32> {
        let o = [ray.o.x, ray.o.y, ray.o.z];
        let d = [ray.d.x, ray.d.y, ray.d.z];

        // 1) отсечение по AABB всего поля [0,size]×[0,max_h]×[0,size]
        let mut t0 = tmin;
        let mut t1 = tmax;
        let hi = [self.size, self.max_h + 1e-3, self.size];
        for a in 0..3 {
            if d[a].abs() < 1e-12 {
                if o[a] < 0.0 || o[a] > hi[a] {
                    return None;
                }
            } else {
                let mut ta = (0.0 - o[a]) / d[a];
                let mut tb = (hi[a] - o[a]) / d[a];
                if ta > tb {
                    std::mem::swap(&mut ta, &mut tb);
                }
                if ta > t0 {
                    t0 = ta;
                }
                if tb < t1 {
                    t1 = tb;
                }
                if t0 > t1 {
                    return None;
                }
            }
        }
        if t1 <= t0 {
            return None;
        }

        // 2) DDA по блокам, в кандидатах — DDA по ячейкам блока
        let bstep = self.block as f32 * self.cell;
        let bn = self.bn as i32;
        let px = o[0] + d[0] * t0;
        let pz = o[2] + d[2] * t0;
        let mut ix = ((px / bstep).floor() as i32).clamp(0, bn - 1);
        let mut iz = ((pz / bstep).floor() as i32).clamp(0, bn - 1);
        let sx = if d[0] > 0.0 {
            1
        } else if d[0] < 0.0 {
            -1
        } else {
            0
        };
        let sz = if d[2] > 0.0 {
            1
        } else if d[2] < 0.0 {
            -1
        } else {
            0
        };
        let inf = f32::INFINITY;
        let mut tmax_x = if sx != 0 {
            (if sx > 0 {
                (ix + 1) as f32 * bstep
            } else {
                ix as f32 * bstep
            } - px)
                / d[0]
                + t0
        } else {
            inf
        };
        let mut tmax_z = if sz != 0 {
            (if sz > 0 {
                (iz + 1) as f32 * bstep
            } else {
                iz as f32 * bstep
            } - pz)
                / d[2]
                + t0
        } else {
            inf
        };
        let tdelta_x = if sx != 0 { bstep / d[0].abs() } else { inf };
        let tdelta_z = if sz != 0 { bstep / d[2].abs() } else { inf };

        let mut tcur = t0;
        let mut iters = 0u32;
        while tcur < t1 && iters < MAX_DDA_ITERS {
            iters += 1;
            let tnext = tmax_x.min(tmax_z).min(t1);
            c.blocks += 1;
            let bmax = self.bmax[(iz * bn + ix) as usize] + 1e-3;
            let y0 = o[1] + d[1] * tcur;
            let y1 = o[1] + d[1] * tnext;
            if y0.min(y1) <= bmax && y0.max(y1) >= 0.0 {
                if let Some(t) = self.intersect_block(&o, &d, tcur, tnext, ix, iz, bmax, c) {
                    return Some(t);
                }
            }
            if tnext >= t1 {
                break;
            }
            if tmax_x <= tmax_z {
                tcur = tmax_x;
                tmax_x += tdelta_x;
                ix += sx;
                if ix < 0 || ix >= bn {
                    break;
                }
            } else {
                tcur = tmax_z;
                tmax_z += tdelta_z;
                iz += sz;
                if iz < 0 || iz >= bn {
                    break;
                }
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn intersect_block(
        &self,
        o: &[f32; 3],
        d: &[f32; 3],
        ta: f32,
        tb: f32,
        bx: i32,
        bz: i32,
        bmax: f32,
        c: &mut TerrainCounters,
    ) -> Option<f32> {
        let n = self.n as i32;
        let cell = self.cell;
        let blk = self.block as i32;
        let x_lo = bx * blk;
        let x_hi = (x_lo + blk).min(n);
        let z_lo = bz * blk;
        let z_hi = (z_lo + blk).min(n);
        let px = o[0] + d[0] * ta;
        let pz = o[2] + d[2] * ta;
        let mut ix = ((px / cell).floor() as i32).clamp(x_lo, x_hi - 1);
        let mut iz = ((pz / cell).floor() as i32).clamp(z_lo, z_hi - 1);
        let sx = if d[0] > 0.0 {
            1
        } else if d[0] < 0.0 {
            -1
        } else {
            0
        };
        let sz = if d[2] > 0.0 {
            1
        } else if d[2] < 0.0 {
            -1
        } else {
            0
        };
        let inf = f32::INFINITY;
        let mut tmax_x = if sx != 0 {
            (if sx > 0 {
                (ix + 1) as f32 * cell
            } else {
                ix as f32 * cell
            } - px)
                / d[0]
                + ta
        } else {
            inf
        };
        let mut tmax_z = if sz != 0 {
            (if sz > 0 {
                (iz + 1) as f32 * cell
            } else {
                iz as f32 * cell
            } - pz)
                / d[2]
                + ta
        } else {
            inf
        };
        let tdelta_x = if sx != 0 { cell / d[0].abs() } else { inf };
        let tdelta_z = if sz != 0 { cell / d[2].abs() } else { inf };
        let max_iters = (x_hi - x_lo + z_hi - z_lo + 4) as u32 * 2;
        let mut tcur = ta;
        let mut iters = 0u32;
        while tcur < tb && iters < max_iters {
            iters += 1;
            let tnext = tmax_x.min(tmax_z).min(tb);
            c.cells += 1;
            let y0 = o[1] + d[1] * tcur;
            let y1 = o[1] + d[1] * tnext;
            if y0.min(y1) <= bmax && y0.max(y1) >= 0.0 {
                if let Some(t) = self.hit_cell(o, d, ix, iz, tcur, tnext) {
                    return Some(t);
                }
            }
            if tnext >= tb {
                break;
            }
            if tmax_x <= tmax_z {
                tcur = tmax_x;
                tmax_x += tdelta_x;
                ix += sx;
                if ix < x_lo || ix >= x_hi {
                    break;
                }
            } else {
                tcur = tmax_z;
                tmax_z += tdelta_z;
                iz += sz;
                if iz < z_lo || iz >= z_hi {
                    break;
                }
            }
        }
        None
    }

    /// Точное пересечение с билинейной ячейкой (ix, iz) на отрезке t ∈ [ta, tb].
    /// h(u,v) = h00 + a·u + b·v + c·u·v, u,v линейны по t ⇒ квадратное уравнение.
    fn hit_cell(
        &self,
        o: &[f32; 3],
        d: &[f32; 3],
        ix: i32,
        iz: i32,
        ta: f32,
        tb: f32,
    ) -> Option<f32> {
        if ta >= tb {
            return None;
        }
        let cell = self.cell;
        let x0 = ix as f32 * cell;
        let z0 = iz as f32 * cell;
        let inv = 1.0 / cell;
        let (ux, uz) = (ix as usize, iz as usize);
        let h00 = self.h_at(ux, uz);
        let h10 = self.h_at(ux + 1, uz);
        let h01 = self.h_at(ux, uz + 1);
        let h11 = self.h_at(ux + 1, uz + 1);
        let a = h10 - h00;
        let b = h01 - h00;
        let cc = h11 - h10 - h01 + h00;
        let u0 = (o[0] - x0) * inv;
        let ux_ = d[0] * inv;
        let v0 = (o[2] - z0) * inv;
        let vz_ = d[2] * inv;
        let qa = cc * ux_ * vz_;
        let qb = a * ux_ + b * vz_ + cc * (u0 * vz_ + v0 * ux_) - d[1];
        let qc = h00 + a * u0 + b * v0 + cc * u0 * v0 - o[1];
        let eps = 1e-9;
        if qa.abs() < eps {
            if qb.abs() < eps {
                return None;
            }
            let t = -qc / qb;
            return if t >= ta && t <= tb { Some(t) } else { None };
        }
        let disc = qb * qb - 4.0 * qa * qc;
        if disc < 0.0 {
            return None;
        }
        let sq = disc.sqrt();
        let r1 = (-qb - sq) / (2.0 * qa);
        let r2 = (-qb + sq) / (2.0 * qa);
        let (lo, hi) = if r1 <= r2 { (r1, r2) } else { (r2, r1) };
        if lo >= ta && lo <= tb {
            return Some(lo);
        }
        if hi >= ta && hi <= tb {
            return Some(hi);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_plane_exact() {
        let f = HeightField::from_fn(16, 100.0, |_, _| 10.0);
        let mut c = TerrainCounters::default();
        let r = Ray::new(V3::new(37.3, 60.0, 81.9), V3::new(0.0, -1.0, 0.0));
        let t = f.intersect(&r, 1e-3, 1e4, &mut c).expect("прямой вниз луч обязан попасть");
        assert!((t - 50.0).abs() < 1e-3, "t={t}");
        let p = r.at(t);
        assert!((p.y - 10.0).abs() < 1e-3);
    }

    #[test]
    fn oblique_hits_lie_on_bilinear_surface() {
        let f = HeightField::from_fn(32, 100.0, |x, z| {
            crate::noise::fbm2(x * 0.05, z * 0.05, 4, 3, 2.0, 0.5) * 30.0
        });
        let mut c = TerrainCounters::default();
        let mut hits = 0;
        for i in 0..80 {
            let ang = i as f32 * 0.0785 + 0.31;
            // старт на 15 единиц от центра и на 45 по высоте (рельеф ≤ 30), крутой вниз
            let d = V3::new(ang.cos() * 0.527, -0.85, ang.sin() * 0.527).norm();
            let r = Ray::new(V3::new(50.0 + 15.0 * ang.cos(), 45.0, 50.0 + 15.0 * ang.sin()), d);
            if let Some(t) = f.intersect(&r, 1e-3, 1e4, &mut c) {
                let p = r.at(t);
                let hs = f.height_clamped(p.x, p.z);
                assert!(
                    (p.y - hs).abs() < 2e-2,
                    "луч {i}: точка попадания p.y={} против поверхности {}",
                    p.y,
                    hs
                );
                hits += 1;
            }
        }
        assert!(hits >= 30, "слишком мало попаданий: {hits}");
    }

    #[test]
    fn ray_above_max_misses_quickly() {
        let f = HeightField::from_fn(64, 100.0, |_, _| 10.0);
        let mut c = TerrainCounters::default();
        let r = Ray::new(V3::new(-20.0, 30.0, 50.0), V3::new(1.0, 0.0, 0.0));
        assert!(f.intersect(&r, 1e-3, 1e4, &mut c).is_none());
        assert_eq!(c.blocks, 0, "AABB-отсечение обязано отсечь до DDA");
    }

    #[test]
    fn horizontal_ray_inside_box_terminates() {
        // Высокий шпиль в центре (max_h ≈ 55): горизонтальный луч на y=30 обязан воткнуться.
        let f = HeightField::from_fn(32, 100.0, |x, z| {
            let dx = x - 50.0;
            let dz = z - 50.0;
            5.0 + 50.0 * (-(dx * dx + dz * dz) / 60.0).exp()
        });
        let mut c = TerrainCounters::default();
        let r = Ray::new(V3::new(0.0, 30.0, 50.0), V3::new(1.0, 0.0, 0.0));
        let t = f.intersect(&r, 1e-3, 1e4, &mut c);
        assert!(t.is_some(), "горизонтальный луч на y=30 обязан воткнуться в шпиль");
        assert!(c.blocks > 0 && c.cells > 0 && c.cells < 50_000);
        // Луч выше шпиля отсекается AABB до DDA: ни одного блока.
        let mut c2 = TerrainCounters::default();
        let r2 = Ray::new(V3::new(0.0, 80.0, 50.0), V3::new(1.0, 0.0, 0.0));
        assert!(f.intersect(&r2, 1e-3, 1e4, &mut c2).is_none());
        assert_eq!(c2.blocks, 0);
        // Диагональ с dy=0 на высоте 8 (внутри AABB, выше плато 5): DDA завершается, не виснет.
        let mut c3 = TerrainCounters::default();
        let r3 = Ray::new(V3::new(0.0, 8.0, 25.0), V3::new(1.0, 0.0, 0.31).norm());
        let _ = f.intersect(&r3, 1e-3, 1e4, &mut c3);
        assert!(c3.cells < 50_000);
    }
}
