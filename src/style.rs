//! Стили-постобработки кадра (WP11): чистая функция от 8-битного RGB-кадра,
//! детерминированная, O(w·h) без аллокаций (кроме копии яркости для контуров Toon).
//! Применяется ПОСЛЕ рендера (тонмаппинг/гамма уже сделаны) в CLI, GUI и GPU-хосте —
//! поэтому стили одинаковы для CPU- и GPU-путей.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    None,
    Toon,
    Posterize,
    Noir,
    Blueprint,
    Grain,
    Vignette,
}

/// Все стили по кругу (для чипа в GUI и валидации).
pub const ALL_STYLES: [Style; 7] = [
    Style::None,
    Style::Toon,
    Style::Posterize,
    Style::Noir,
    Style::Blueprint,
    Style::Grain,
    Style::Vignette,
];

impl Style {
    pub fn parse(s: &str) -> Option<Style> {
        match s.to_ascii_lowercase().as_str() {
            "none" | "off" | "0" => Some(Style::None),
            "toon" | "comic" | "cel" => Some(Style::Toon),
            "posterize" | "poster" => Some(Style::Posterize),
            "noir" | "mono" | "bw" => Some(Style::Noir),
            "blueprint" | "cyanotype" => Some(Style::Blueprint),
            "grain" | "film" => Some(Style::Grain),
            "vignette" | "vig" => Some(Style::Vignette),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Style::None => "none",
            Style::Toon => "toon",
            Style::Posterize => "posterize",
            Style::Noir => "noir",
            Style::Blueprint => "blueprint",
            Style::Grain => "grain",
            Style::Vignette => "vignette",
        }
    }
    /// Ключ словаря GUI (`tr(lang, style.key())`).
    pub fn key(self) -> &'static str {
        match self {
            Style::None => "st_none",
            Style::Toon => "st_toon",
            Style::Posterize => "st_poster",
            Style::Noir => "st_noir",
            Style::Blueprint => "st_blue",
            Style::Grain => "st_grain",
            Style::Vignette => "st_vig",
        }
    }
    /// Следующий стиль по кругу.
    pub fn next(self) -> Style {
        let i = ALL_STYLES.iter().position(|&s| s == self).unwrap_or(0);
        ALL_STYLES[(i + 1) % ALL_STYLES.len()]
    }
}

#[inline]
fn luma(r: u8, g: u8, b: u8) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

#[inline]
fn hash01(x: usize, y: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
fn put(rgb: &mut [u8], i: usize, r: f32, g: f32, b: f32) {
    rgb[i] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    rgb[i + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    rgb[i + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
}

/// Применить стиль к RGB-кадру w×h на месте. Неизвестный/None — no-op.
pub fn apply(style: Style, w: usize, h: usize, rgb: &mut [u8]) {
    if style == Style::None || w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return;
    }
    match style {
        Style::None => {}
        Style::Toon => {
            // лума-карта для контуров (порог скачка яркости между соседями)
            let mut l = vec![0f32; w * h];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    l[y * w + x] = luma(rgb[i], rgb[i + 1], rgb[i + 2]);
                }
            }
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let c = l[y * w + x];
                    // 3 полосы лума + подтяжка насыщенности
                    let q = if c < 0.33 { 0.30 } else if c < 0.62 { 0.62 } else { 0.98 };
                    let k = if c > 0.02 { q / c } else { 1.0 };
                    let mut r = (rgb[i] as f32 / 255.0 * k - (c * k - q) * 0.6).clamp(0.0, 1.0);
                    let mut g = (rgb[i + 1] as f32 / 255.0 * k - (c * k - q) * 0.6).clamp(0.0, 1.0);
                    let mut b = (rgb[i + 2] as f32 / 255.0 * k - (c * k - q) * 0.6).clamp(0.0, 1.0);
                    // насыщенность ×1.25 вокруг лума
                    let lg = luma((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8);
                    r = (lg + (r - lg) * 1.25).clamp(0.0, 1.0);
                    g = (lg + (g - lg) * 1.25).clamp(0.0, 1.0);
                    b = (lg + (b - lg) * 1.25).clamp(0.0, 1.0);
                    // контур: сильный перепад с правым/нижним соседом
                    let mut edge = false;
                    if x + 1 < w && (c - l[y * w + x + 1]).abs() > 0.16 {
                        edge = true;
                    }
                    if y + 1 < h && (c - l[(y + 1) * w + x]).abs() > 0.16 {
                        edge = true;
                    }
                    if edge {
                        put(rgb, i, 0.05, 0.05, 0.07);
                    } else {
                        put(rgb, i, r, g, b);
                    }
                }
            }
        }
        Style::Posterize => {
            // 4 уровня на канал (ступени 64)
            let q = |v: u8| -> u8 { (((v as u32) / 64) * 64 + 32).min(255) as u8 };
            for i in (0..w * h * 3).step_by(3) {
                rgb[i] = q(rgb[i]);
                rgb[i + 1] = q(rgb[i + 1]);
                rgb[i + 2] = q(rgb[i + 2]);
            }
        }
        Style::Noir => {
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let c = luma(rgb[i], rgb[i + 1], rgb[i + 2]);
                    // контраст S-кривой + лёгкое зерно
                    let s = ((c - 0.5) * 1.65 + 0.5 + (hash01(x, y) - 0.5) * 0.08).clamp(0.0, 1.0);
                    put(rgb, i, s, s, s);
                }
            }
        }
        Style::Blueprint => {
            // «синька»: тёмное → яркие линии чертежа; фон глубокий синий
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let c = luma(rgb[i], rgb[i + 1], rgb[i + 2]);
                    let ink = (1.0 - c).powf(1.6); // тёмные области — штрихи
                    let r = 0.04 + 0.90 * ink;
                    let g = 0.12 + 0.78 * ink;
                    let b = 0.35 + 0.55 * ink;
                    put(rgb, i, r, g, b);
                }
            }
        }
        Style::Grain => {
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let n = (hash01(x, y) - 0.5) * 0.14;
                    put(
                        rgb,
                        i,
                        rgb[i] as f32 / 255.0 + n,
                        rgb[i + 1] as f32 / 255.0 + n,
                        rgb[i + 2] as f32 / 255.0 + n,
                    );
                }
            }
        }
        Style::Vignette => {
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 3;
                    let dx = x as f32 / w as f32 - 0.5;
                    let dy = y as f32 / h as f32 - 0.5;
                    let r2 = dx * dx + dy * dy;
                    let k = (1.0 - (r2 * 1.9).powf(1.4) * 0.75).clamp(0.15, 1.0);
                    put(
                        rgb,
                        i,
                        rgb[i] as f32 / 255.0 * k,
                        rgb[i + 1] as f32 / 255.0 * k,
                        rgb[i + 2] as f32 / 255.0 * k,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: usize, h: usize) -> Vec<u8> {
        // градиент + резкая граница (для контура Toon)
        let mut v = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                let (r, g, b) = if x < w / 2 { (90, 140, 200) } else { (230, 190, 120) };
                v[i] = (r as f32 * (0.4 + 0.6 * y as f32 / h as f32)) as u8;
                v[i + 1] = g;
                v[i + 2] = b;
            }
        }
        v
    }

    #[test]
    fn parse_names_and_cycle() {
        for &st in &ALL_STYLES {
            assert_eq!(Style::parse(st.name()), Some(st), "{}", st.name());
        }
        assert_eq!(Style::parse("off"), Some(Style::None));
        assert_eq!(Style::parse("wat"), None);
        // цикл всех стилей возвращается в исходный
        let mut cur = Style::None;
        for _ in 0..ALL_STYLES.len() {
            cur = cur.next();
        }
        assert_eq!(cur, Style::None);
        for &st in &ALL_STYLES {
            assert!(st.key().starts_with("st_"));
        }
    }

    #[test]
    fn styles_are_deterministic_and_distinct() {
        let (w, h) = (32, 20);
        let base = frame(w, h);
        // None — no-op
        let mut a = base.clone();
        apply(Style::None, w, h, &mut a);
        assert_eq!(a, base);
        let mut outs: Vec<Vec<u8>> = Vec::new();
        for &st in ALL_STYLES.iter().skip(1) {
            let mut f1 = base.clone();
            apply(st, w, h, &mut f1);
            let mut f2 = base.clone();
            apply(st, w, h, &mut f2);
            assert_eq!(f1, f2, "{} не детерминирован", st.name());
            assert_ne!(f1, base, "{} не изменил кадр", st.name());
            // значения не выходят за 8 бит (тип u8) и кадр не пустой
            assert!(f1.chunks(3).any(|p| p.iter().any(|&v| v > 8)), "{} чёрный", st.name());
            outs.push(f1);
        }
        // стили различаются между собой
        for i in 0..outs.len() {
            for j in i + 1..outs.len() {
                assert_ne!(outs[i], outs[j], "стили {} и {} совпали", ALL_STYLES[i + 1].name(), ALL_STYLES[j + 1].name());
            }
        }
    }

    #[test]
    fn posterize_has_four_levels_and_toon_draws_ink() {
        let (w, h) = (32, 20);
        let base = frame(w, h);
        let mut p = base.clone();
        apply(Style::Posterize, w, h, &mut p);
        for &v in &p {
            assert!(v == 32 || v == 96 || v == 160 || v == 224 || v == 255, "ступень {v}");
        }
        let mut t = base.clone();
        apply(Style::Toon, w, h, &mut t);
        // на границе x=w/2−1/… должен появиться тёмный контур (ink)
        let ink = (0..h).filter(|&y| {
            let i = (y * w + w / 2 - 1) * 3;
            t[i] < 20 && t[i + 1] < 20 && t[i + 2] < 25
        }).count();
        assert!(ink > h / 2, "контур Toon на границе: {ink} из {h}");
    }
}
