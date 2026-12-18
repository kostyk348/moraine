//! Неявные объекты (WP9, узлы 17/18): CSG-булевы операции над примитивами (интервалы луча)
//! и metaballs (скалярное поле Σ r²/d² = threshold, марш по лучу).
//! Только CPU-путь; GPU-бэкенд такие сцены отклоняет с понятной ошибкой.

use crate::math::{Ray, V3};
use crate::scene::{BoolOp, CsgPrim, CsgShape, MetaballGroup};

// ───────────────────────────── CSG: интервалы и SDF ─────────────────────────────

fn box_local(p: &CsgPrim, q: V3) -> V3 {
    match p.shape {
        CsgShape::Box { yaw_deg, .. } => {
            let yaw = yaw_deg.to_radians();
            let (s, c) = (yaw.sin(), yaw.cos());
            let rel = q - p.c;
            V3::new(c * rel.x - s * rel.z, rel.y, s * rel.x + c * rel.z)
        }
        _ => q - p.c,
    }
}

fn box_local_dir(p: &CsgPrim, d: V3) -> V3 {
    match p.shape {
        CsgShape::Box { yaw_deg, .. } => {
            let yaw = yaw_deg.to_radians();
            let (s, c) = (yaw.sin(), yaw.cos());
            V3::new(c * d.x - s * d.z, d.y, s * d.x + c * d.z)
        }
        _ => d,
    }
}

/// Интервал [t0, t1] пересечения луча с выпуклым примитивом (в пределах tmin..tmax).
pub fn prim_interval(p: &CsgPrim, ray: &Ray, tmin: f32, tmax: f32) -> Option<(f32, f32)> {
    match p.shape {
        CsgShape::Sphere { r } => {
            let oc = ray.o - p.c;
            let b = oc.dot(ray.d);
            let cc = oc.dot(oc) - r * r;
            let disc = b * b - cc;
            if disc < 0.0 {
                return None;
            }
            let sq = disc.sqrt();
            let (t0, t1) = (-b - sq, -b + sq);
            if t1 <= tmin || t0 >= tmax {
                return None;
            }
            Some((t0.max(tmin), t1.min(tmax)))
        }
        CsgShape::Box { half, .. } => {
            let lo = box_local(p, ray.o);
            let ld = box_local_dir(p, ray.d);
            let (lo_a, ld_a, h_a) = ([lo.x, lo.y, lo.z], [ld.x, ld.y, ld.z], [half.x, half.y, half.z]);
            let mut t0 = f32::NEG_INFINITY;
            let mut t1 = f32::INFINITY;
            for i in 0..3 {
                if ld_a[i].abs() < 1e-9 {
                    if lo_a[i].abs() > h_a[i] {
                        return None;
                    }
                    continue;
                }
                let inv = 1.0 / ld_a[i];
                let mut a = (-h_a[i] - lo_a[i]) * inv;
                let mut b = (h_a[i] - lo_a[i]) * inv;
                if a > b {
                    std::mem::swap(&mut a, &mut b);
                }
                t0 = t0.max(a);
                t1 = t1.min(b);
            }
            if t0 > t1 || t1 <= tmin || t0 >= tmax {
                return None;
            }
            Some((t0.max(tmin), t1.min(tmax)))
        }
        CsgShape::Cylinder { r0, r1, h } => {
            let ox = ray.o.x - p.c.x;
            let oz = ray.o.z - p.c.z;
            let oy = ray.o.y - p.c.y;
            let (dx, dy, dz) = (ray.d.x, ray.d.y, ray.d.z);
            let k = (r1 - r0) / h;
            let rr = r0 + k * oy;
            let a = dx * dx + dz * dz - k * k * dy * dy;
            let b = 2.0 * (ox * dx + oz * dz - k * dy * rr);
            let cc = ox * ox + oz * oz - rr * rr;
            // сбор всех границ (бок и крышки), затем интервал = [min,max], если середина внутри
            let mut ts: Vec<f32> = Vec::with_capacity(6);
            if a.abs() > 1e-12 {
                let disc = b * b - 4.0 * a * cc;
                if disc >= 0.0 {
                    let sq = disc.sqrt();
                    for t in [(-b - sq) / (2.0 * a), (-b + sq) / (2.0 * a)] {
                        let y = oy + t * dy;
                        if y >= 0.0 && y <= h {
                            ts.push(t);
                        }
                    }
                }
            }
            if dy.abs() > 1e-9 {
                for (yy, rad) in [(0.0f32, r0), (h, r1)] {
                    if rad <= 1e-6 {
                        continue;
                    }
                    let t = (yy - oy) / dy;
                    let x = ox + t * dx;
                    let z = oz + t * dz;
                    if x * x + z * z <= rad * rad {
                        ts.push(t);
                    }
                }
            }
            if ts.len() < 2 {
                return None;
            }
            ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let (t0, t1) = (ts[0], *ts.last().unwrap());
            if t1 <= tmin || t0 >= tmax {
                return None;
            }
            Some((t0.max(tmin), t1.min(tmax)))
        }
    }
}

/// Приближённое расстояние со знаком (< 0 внутри) — для выбора границы и нормали.
pub fn prim_sdf(p: &CsgPrim, q: V3) -> f32 {
    match p.shape {
        CsgShape::Sphere { r } => (q - p.c).len() - r,
        CsgShape::Box { half, .. } => {
            let l = box_local(p, q);
            let dx = l.x.abs() - half.x;
            let dy = l.y.abs() - half.y;
            let dz = l.z.abs() - half.z;
            let out = V3::new(dx.max(0.0), dy.max(0.0), dz.max(0.0)).len();
            out + dx.max(dy.max(dz)).min(0.0)
        }
        CsgShape::Cylinder { r0, r1, h } => {
            let rel = q - p.c;
            let k = (r1 - r0) / h;
            let ry = r0 + k * rel.y.clamp(0.0, h);
            let rad = (rel.x * rel.x + rel.z * rel.z).sqrt() - ry;
            let vy = (-rel.y).max(rel.y - h);
            if rad > 0.0 && vy > 0.0 {
                (rad * rad + vy * vy).sqrt()
            } else {
                rad.max(vy)
            }
        }
    }
}

/// Наружная нормаль примитива в точке q (та же формула, что у Object::normal_at).
pub fn prim_normal(p: &CsgPrim, q: V3) -> V3 {
    match p.shape {
        CsgShape::Sphere { .. } => (q - p.c).norm(),
        CsgShape::Box { half, yaw_deg } => {
            let yaw = yaw_deg.to_radians();
            let (s, c) = (yaw.sin(), yaw.cos());
            let rel = q - p.c;
            let lo = V3::new(c * rel.x - s * rel.z, rel.y, s * rel.x + c * rel.z);
            let qx = (lo.x / half.x.max(1e-6)).abs();
            let qy = (lo.y / half.y.max(1e-6)).abs();
            let qz = (lo.z / half.z.max(1e-6)).abs();
            let mut ln = V3::default();
            if qx >= qy && qx >= qz {
                ln.x = if lo.x >= 0.0 { 1.0 } else { -1.0 };
            } else if qy >= qz {
                ln.y = if lo.y >= 0.0 { 1.0 } else { -1.0 };
            } else {
                ln.z = if lo.z >= 0.0 { 1.0 } else { -1.0 };
            }
            V3::new(c * ln.x + s * ln.z, ln.y, -s * ln.x + c * ln.z)
        }
        CsgShape::Cylinder { r0, r1, h } => {
            let rel = q - p.c;
            let k = (r1 - r0) / h;
            if rel.y <= 1e-4 {
                V3::new(0.0, -1.0, 0.0)
            } else if rel.y >= h - 1e-4 {
                V3::new(0.0, 1.0, 0.0)
            } else {
                V3::new(rel.x, -k * (r0 + k * rel.y), rel.z).norm()
            }
        }
    }
}

fn merge_union(mut a: Vec<(f32, f32)>, b: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    a.extend(b);
    a.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<(f32, f32)> = Vec::new();
    for iv in a {
        if let Some(last) = out.last_mut() {
            if iv.0 <= last.1 + 1e-6 {
                last.1 = last.1.max(iv.1);
                continue;
            }
        }
        out.push(iv);
    }
    out
}

fn subtract_intervals(a: Vec<(f32, f32)>, b: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = a;
    for (b0, b1) in b {
        let mut next = Vec::new();
        for (a0, a1) in out {
            if b1 <= a0 || b0 >= a1 {
                next.push((a0, a1));
            } else {
                if a0 < b0 {
                    next.push((a0, b0));
                }
                if b1 < a1 {
                    next.push((b1, a1));
                }
            }
        }
        out = next;
    }
    out
}

fn intersect_intervals(a: Vec<(f32, f32)>, b: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for &(a0, a1) in &a {
        for &(b0, b1) in &b {
            let lo = a0.max(b0);
            let hi = a1.min(b1);
            if hi > lo + 1e-6 {
                out.push((lo, hi));
            }
        }
    }
    out.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// Пересечение луча с CSG-объектом: ближайшая точка входа (или выхода) в (tmin, tmax) и нормаль.
/// Нормаль берётся у той границы, что ближе по SDF; у Subtract граница B инвертируется.
pub fn csg_hit(op: BoolOp, a: &CsgPrim, b: &CsgPrim, ray: &Ray, tmin: f32, tmax: f32) -> Option<(f32, V3)> {
    let ia: Vec<(f32, f32)> = prim_interval(a, ray, -1e30, 1e30).into_iter().collect();
    let ib: Vec<(f32, f32)> = prim_interval(b, ray, -1e30, 1e30).into_iter().collect();
    let ivs = match op {
        BoolOp::Union => merge_union(ia, ib),
        BoolOp::Subtract => subtract_intervals(ia, ib),
        BoolOp::Intersect => intersect_intervals(ia, ib),
    };
    for (t0, t1) in ivs {
        if t1 <= tmin || t0 >= tmax {
            continue;
        }
        let t_hit = if t0 >= tmin && t0 < tmax {
            t0
        } else if t1 > tmin && t1 < tmax {
            t1
        } else {
            continue;
        };
        let p = ray.at(t_hit);
        let da = prim_sdf(a, p).abs();
        let db = prim_sdf(b, p).abs();
        let (prim, flip) = if da <= db { (a, false) } else { (b, matches!(op, BoolOp::Subtract)) };
        let mut n = prim_normal(prim, p);
        if flip {
            n = -n;
        }
        return Some((t_hit, n.norm()));
    }
    None
}

// ───────────────────────────── Metaballs ─────────────────────────────

/// Скалярное поле: Σ r²/d² (0 вдали, →∞ в центре шара).
pub fn ball_field(balls: &[(V3, f32)], q: V3) -> f32 {
    let mut f = 0.0f32;
    for &(c, r) in balls {
        let d2 = (q - c).dot(q - c).max(1e-6);
        f += r * r / d2;
    }
    f
}

/// Градиент поля по точке (указывает ВНУТРЬ; наружная нормаль = −нормализованный градиент).
pub fn ball_grad(balls: &[(V3, f32)], q: V3) -> V3 {
    let mut g = V3::new(0.0, 0.0, 0.0);
    for &(c, r) in balls {
        let d = q - c;
        let d2 = d.dot(d).max(1e-6);
        let w = -2.0 * r * r / (d2 * d2);
        g = g + d * w;
    }
    g
}

/// Охватывающая сфера группы: центр = среднее центров, радиус с запасом на перекрытие.
pub fn metaball_bounds(balls: &[(V3, f32)]) -> (V3, f32) {
    let mut c = V3::new(0.0, 0.0, 0.0);
    for &(p, _) in balls {
        c = c + p;
    }
    let inv = 1.0 / balls.len().max(1) as f32;
    c = c * inv;
    let mut rb = 0.0f32;
    let mut sum_r2 = 0.0f32;
    for &(p, r) in balls {
        rb = rb.max((p - c).len() + r);
        sum_r2 += r * r;
    }
    (c, rb + 0.45 * sum_r2.sqrt())
}

/// Марш по лучу до изоуровня field == threshold: ≤96 шагов (Ньютон с релаксацией 0.8),
/// затем 8 итераций бисекции. Возвращает (t, наружная нормаль) или None.
pub fn metaball_hit(g: &MetaballGroup, ray: &Ray, tmin: f32, tmax: f32) -> Option<(f32, V3)> {
    if g.balls.is_empty() {
        return None;
    }
    let balls: Vec<(V3, f32)> = g.balls.iter().map(|b| (b.c, b.r)).collect();
    let (bc, br) = metaball_bounds(&balls);
    let oc = ray.o - bc;
    let b = oc.dot(ray.d);
    let cc = oc.dot(oc) - br * br;
    let disc = b * b - cc;
    if disc < 0.0 {
        return None;
    }
    let sq = disc.sqrt();
    let ta = (-b - sq).max(tmin);
    let tb = (-b + sq).min(tmax);
    if ta >= tb {
        return None;
    }
    let thr = g.threshold.max(1e-4);
    let fval = |q: V3| -> f32 { ball_field(&balls, q) - thr }; // <0 снаружи, >0 внутри
    let mut t = ta;
    let mut t_out = ta;
    for _ in 0..96 {
        if t >= tb {
            return None;
        }
        let q = ray.at(t);
        let f = fval(q);
        if f >= 0.0 {
            // бисекция между последней точкой снаружи и текущей
            let (mut lo, mut hi) = (t_out, t);
            for _ in 0..10 {
                let mid = 0.5 * (lo + hi);
                if fval(ray.at(mid)) >= 0.0 {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let th = 0.5 * (lo + hi);
            let qh = ray.at(th);
            let gr = ball_grad(&balls, qh);
            let gl = gr.len().max(1e-6);
            return Some((th, gr * (-1.0 / gl)));
        }
        t_out = t;
        let gr = ball_grad(&balls, q).len().max(1e-6);
        // шаг Ньютона с релаксацией, ограниченный долей охватывающей сферы:
        // вдали поле плоско (grad→0) и чистая оценка −f/|∇f| даёт огромный прыжок
        let step = (-f / gr * 0.6).clamp(0.05, 0.35 * br);
        t += step;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::Material;
    use crate::scene::Ball;

    fn r(o: V3, d: V3) -> Ray {
        Ray { o, d: d.norm() }
    }

    #[test]
    fn csg_subtract_union_intersect() {
        let a = CsgPrim::sphere(V3::new(0.0, 0.0, 0.0), 10.0);
        let b = CsgPrim::sphere(V3::new(8.0, 0.0, 0.0), 10.0);
        let ray = r(V3::new(-20.0, 0.0, 0.0), V3::new(1.0, 0.0, 0.0));
        let (t, n) = csg_hit(BoolOp::Subtract, &a, &b, &ray, 1e-2, 1e5).expect("subtract hit");
        assert!((t - 10.0).abs() < 1e-3, "t={t}");
        assert!(n.x < -0.9);
        // справа: A−B = [−10,−2] → вход в x=−2 из x=20 → t=22, нормаль инвертирована
        let ray2 = r(V3::new(20.0, 0.0, 0.0), V3::new(-1.0, 0.0, 0.0));
        let (t2, n2) = csg_hit(BoolOp::Subtract, &a, &b, &ray2, 1e-2, 1e5).expect("subtract hole");
        assert!((t2 - 22.0).abs() < 1e-2, "t2={t2}");
        assert!(n2.x > 0.9, "нормаль отверстия наружу: {n2:?}");
        let (tu, _) = csg_hit(BoolOp::Union, &a, &b, &ray, 1e-2, 1e5).unwrap();
        assert!((tu - 10.0).abs() < 1e-3);
        let (ti, ni) = csg_hit(BoolOp::Intersect, &a, &b, &ray, 1e-2, 1e5).unwrap();
        assert!((ti - 18.0).abs() < 1e-2, "ti={ti}");
        assert!(ni.x < -0.9);
        let far = CsgPrim::sphere(V3::new(50.0, 0.0, 0.0), 5.0);
        assert!(csg_hit(BoolOp::Intersect, &a, &far, &ray, 1e-2, 1e5).is_none());
        // бокс (yaw 20°) минус шар: вход в повёрнутую грань ≈ 20 − 6.408
        let bx = CsgPrim::boxx(V3::new(0.0, 0.0, 0.0), V3::new(5.0, 5.0, 5.0), 20.0);
        let hole = CsgPrim::sphere(V3::new(0.0, 0.0, 0.0), 2.0);
        let rayz = r(V3::new(0.0, 0.0, -20.0), V3::new(0.0, 0.0, 1.0));
        let (tb, _) = csg_hit(BoolOp::Subtract, &bx, &hole, &rayz, 1e-2, 1e5).unwrap();
        // вдоль оси x=0 грань повёрнутого бокса пересекает луч в z = −5/cos20 → t = 20 − 5.3209 = 14.679
        assert!((tb - 14.679).abs() < 0.02, "вход в повёрнутый бокс: {tb}");
    }

    #[test]
    fn metaball_single_ball_and_overlap() {
        let g = MetaballGroup {
            balls: vec![Ball { c: V3::new(0.0, 0.0, 0.0), r: 5.0 }],
            material: Material::default(),
            threshold: 1.0,
        };
        let ray = r(V3::new(-20.0, 0.0, 0.0), V3::new(1.0, 0.0, 0.0));
        let (t, n) = metaball_hit(&g, &ray, 1e-2, 1e5).expect("метабол");
        assert!((t - 15.0).abs() < 0.05, "t={t} (ожидали 15)");
        assert!(n.x < -0.99, "нормаль: {n:?}");
        let miss = r(V3::new(-20.0, 7.0, 0.0), V3::new(1.0, 0.0, 0.0));
        assert!(metaball_hit(&g, &miss, 1e-2, 1e5).is_none());
        let g2 = MetaballGroup {
            balls: vec![
                Ball { c: V3::new(0.0, 0.0, 0.0), r: 5.0 },
                Ball { c: V3::new(6.0, 0.0, 0.0), r: 5.0 },
            ],
            material: Material::default(),
            threshold: 1.0,
        };
        let (t2, _) = metaball_hit(&g2, &ray, 1e-2, 1e5).unwrap();
        assert!(t2 < 15.0, "перекрытие выносит поверхность вперёд: t2={t2}");
        // порог выше → поверхность меньше (дальше от центра)
        let mut g3 = g.clone();
        g3.threshold = 4.0;
        let (t3, _) = metaball_hit(&g3, &ray, 1e-2, 1e5).unwrap();
        assert!((t3 - 17.5).abs() < 0.1, "порог 4: r/√4=2.5 → t=17.5, получили {t3}");
    }
}
