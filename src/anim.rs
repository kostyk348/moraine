//! Анимация сцены (WP8, узел 28): таймлайн-ключи камеры/солнца/экспозиции.
//! Ключ задаёт необязательные поля; дорожка поля — кусочно-линейная по ключам, где оно
//! задано; до первого/после последнего — крайнее значение; поле без ключей не трогается.
//! Без состояния, без времени: `sample(keys, t)` детерминирован (CPU/CLI/GUI).

/// Ключ таймлайна: время t (секунды) и необязательные каналы.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub t: f32,
    pub sun_az_deg: Option<f32>,
    pub sun_el_deg: Option<f32>,
    pub exposure: Option<f32>,
    pub cam_pos: Option<[f32; 3]>,
    pub cam_target: Option<[f32; 3]>,
}

impl Key {
    pub fn at(t: f32) -> Self {
        Key { t, sun_az_deg: None, sun_el_deg: None, exposure: None, cam_pos: None, cam_target: None }
    }
}

/// Таймлайн: длительность (сек) и ключи (отсортированы по t, 2..=64).
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub duration: f32,
    pub keys: Vec<Key>,
}

/// Интерполированный срез по времени.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub sun_az_deg: Option<f32>,
    pub sun_el_deg: Option<f32>,
    pub exposure: Option<f32>,
    pub cam_pos: Option<[f32; 3]>,
    pub cam_target: Option<[f32; 3]>,
}

fn scalar_track(keys: &[Key], t: f32, f: impl Fn(&Key) -> Option<f32>) -> Option<f32> {
    let pts: Vec<(f32, f32)> = keys.iter().filter_map(|k| f(k).map(|v| (k.t, v))).collect();
    if pts.is_empty() {
        return None;
    }
    if t <= pts[0].0 {
        return Some(pts[0].1);
    }
    for w in pts.windows(2) {
        if t <= w[1].0 {
            let u = ((t - w[0].0) / (w[1].0 - w[0].0).max(1e-6)).clamp(0.0, 1.0);
            return Some(w[0].1 + (w[1].1 - w[0].1) * u);
        }
    }
    Some(pts.last().unwrap().1)
}

fn vec3_track(keys: &[Key], t: f32, f: impl Fn(&Key) -> Option<[f32; 3]>) -> Option<[f32; 3]> {
    let pts: Vec<(f32, [f32; 3])> = keys.iter().filter_map(|k| f(k).map(|v| (k.t, v))).collect();
    if pts.is_empty() {
        return None;
    }
    let lerp = |a: [f32; 3], b: [f32; 3], u: f32| -> [f32; 3] {
        [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u, a[2] + (b[2] - a[2]) * u]
    };
    if t <= pts[0].0 {
        return Some(pts[0].1);
    }
    for w in pts.windows(2) {
        if t <= w[1].0 {
            let u = ((t - w[0].0) / (w[1].0 - w[0].0).max(1e-6)).clamp(0.0, 1.0);
            return Some(lerp(w[0].1, w[1].1, u));
        }
    }
    Some(pts.last().unwrap().1)
}

/// Интерполяция всех каналов таймлайна на момент времени t (секунды).
/// O(K) — проход по ключам; K ≤ 64.
pub fn sample(keys: &[Key], t: f32) -> Sample {
    Sample {
        sun_az_deg: scalar_track(keys, t, |k| k.sun_az_deg),
        sun_el_deg: scalar_track(keys, t, |k| k.sun_el_deg),
        exposure: scalar_track(keys, t, |k| k.exposure),
        cam_pos: vec3_track(keys, t, |k| k.cam_pos),
        cam_target: vec3_track(keys, t, |k| k.cam_target),
    }
}

/// Строгая проверка таймлайна при разборе JSON.
pub fn validate(tl: &Timeline) -> Result<(), String> {
    if !(tl.duration > 0.0 && tl.duration <= 3600.0 && tl.duration.is_finite()) {
        return Err("timeline.duration: нужно (0..3600]".into());
    }
    if !(2..=64).contains(&tl.keys.len()) {
        return Err(format!("timeline.keys: {} (нужно 2..64)", tl.keys.len()));
    }
    let mut prev = f32::NEG_INFINITY;
    for (i, k) in tl.keys.iter().enumerate() {
        if !k.t.is_finite() || k.t < 0.0 || k.t > tl.duration {
            return Err(format!("timeline.keys[{i}].t: {:.3} вне 0..duration", k.t));
        }
        if k.t < prev {
            return Err(format!("timeline.keys[{i}].t: ключи должны идти по неубыванию t"));
        }
        prev = k.t;
        let has_any = k.sun_az_deg.is_some()
            || k.sun_el_deg.is_some()
            || k.exposure.is_some()
            || k.cam_pos.is_some()
            || k.cam_target.is_some();
        if !has_any {
            return Err(format!("timeline.keys[{i}]: нет ни одного канала (sun_az_deg/…/cam_target)"));
        }
        if let Some(e) = k.sun_el_deg {
            if !(-20.0..=89.9).contains(&e) {
                return Err(format!("timeline.keys[{i}].sun_el_deg: нужно -20..89.9"));
            }
        }
        if let Some(e) = k.exposure {
            if !(e > 0.0 && e <= 16.0) {
                return Err(format!("timeline.keys[{i}].exposure: нужно (0..16]"));
            }
        }
        for (name, v) in [("cam_pos", k.cam_pos), ("cam_target", k.cam_target)] {
            if let Some(p) = v {
                if p.iter().any(|c| !c.is_finite()) {
                    return Err(format!("timeline.keys[{i}].{name}: нечисловые координаты"));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tl() -> Timeline {
        let mut a = Key::at(0.0);
        a.sun_az_deg = Some(100.0);
        a.sun_el_deg = Some(20.0);
        a.cam_pos = Some([0.0, 10.0, 0.0]);
        let mut b = Key::at(4.0);
        b.sun_az_deg = Some(180.0);
        b.exposure = Some(1.4);
        b.cam_pos = Some([0.0, 30.0, 0.0]);
        b.cam_target = Some([10.0, 0.0, 0.0]);
        Timeline { duration: 4.0, keys: vec![a, b] }
    }

    #[test]
    fn sample_interpolates_and_clamps() {
        let t = tl();
        let s0 = sample(&t.keys, 0.0);
        let s2 = sample(&t.keys, 2.0);
        let s9 = sample(&t.keys, 9.0);
        assert_eq!(s0.sun_az_deg, Some(100.0));
        assert_eq!(s2.sun_az_deg, Some(140.0));
        assert_eq!(s9.sun_az_deg, Some(180.0));
        assert_eq!(s2.cam_pos, Some([0.0, 20.0, 0.0]));
        // exposure задан только в t=4 → на всём отрезке 1.4 (крайнее)
        assert_eq!(s0.exposure, Some(1.4));
        assert_eq!(s2.exposure, Some(1.4));
        // cam_target тоже только в t=4
        assert_eq!(s0.cam_target, Some([10.0, 0.0, 0.0]));
        // поле без ключей остаётся None (не трогаем базу)
        assert_eq!(s2.sun_el_deg, Some(20.0));
        assert!(sample(&t.keys[0..1], 1.0).cam_target.is_none());
    }

    #[test]
    fn validate_catches_errors() {
        assert!(validate(&tl()).is_ok());
        let mut bad = tl();
        bad.duration = 0.0;
        assert!(validate(&bad).unwrap_err().contains("duration"));
        let mut bad = tl();
        bad.keys[1].t = 1.0; // порядок ещё ок (1.0 > 0.0), но проверим пустой канал
        bad.keys[1] = Key::at(1.0);
        assert!(validate(&bad).unwrap_err().contains("нет ни одного канала"));
        let mut bad = tl();
        for k in &mut bad.keys {
            k.sun_el_deg = Some(120.0);
        }
        assert!(validate(&bad).unwrap_err().contains("sun_el_deg"));
        let mut bad = tl();
        bad.keys.reverse();
        assert!(validate(&bad).unwrap_err().contains("неубыванию"));
    }
}
