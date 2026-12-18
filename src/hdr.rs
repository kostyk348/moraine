//! HDR-вывод (WP5, узел 27 паритета): OpenEXR (scanline, NO_COMPRESSION, каналы B/G/R HALF)
//! и PFM (float32 RGB, little-endian). Без зависимостей.
//!
//! EXR-раскладка: magic 0x01312f76, version=2 (scanline, single-part); заголовок — атрибуты
//! (name\0 type\0 size u32 data), порядок как у писателей OpenEXR (channels, compression,
//! dataWindow, displayWindow, lineOrder, pixelAspectRatio, screenWindowCenter, screenWindowWidth),
//! терминатор 0; таблица смещений u64×h; блоки scanline: y i32, size i32, затем каналы
//! в порядке chlist (B, G, R — алфавитно), в каждом w значений HALF little-endian.
//! PFM: "PF\n{w} {h}\n-1.0\n" + строки снизу вверх, RGB f32 LE.

/// f32 → IEEE 754 binary16 (round-to-nearest-even; переполнение → inf, субнормали).
pub fn f32_to_f16(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x7F_FFFF;
    if exp == 255 {
        // inf/nan
        return sign | 0x7C00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7C00; // переполнение → inf
    }
    if e <= 0 {
        if e < -10 {
            return sign; // под нулём
        }
        let m = (mant | 0x80_0000) >> (14 - e);
        return sign | (m as u16);
    }
    let mut h = sign | ((e as u16) << 10) | ((mant >> 13) as u16);
    let round = (mant >> 12) & 1;
    if round == 1 {
        h = h.wrapping_add(1);
    }
    h
}

/// binary16 → f32.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1F) as u32;
    let mant = (h & 0x3FF) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // субнормаль: нормализуем
            let mut e = 127 - 15 + 1;
            let mut m = mant;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | ((e as u32) << 23) | ((m & 0x3FF) << 13)
        }
    } else if exp == 31 {
        sign | 0x7F80_0000 | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

fn put_attr(out: &mut Vec<u8>, name: &str, typ: &str, data: &[u8]) {
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(typ.as_bytes());
    out.push(0);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
}

/// EXR в память: w×h линейных RGB f32 (top-down) → scanline HALF EXR.
pub fn exr_bytes(w: usize, h: usize, rgb: &[f32]) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || rgb.len() != w * h * 3 {
        return Err(format!(
            "EXR: неверный буфер (w={w}, h={h}, len={} != {})",
            rgb.len(),
            w * h * 3
        ));
    }
    let mut f: Vec<u8> = Vec::with_capacity(64 + 8 * h + h * (8 + w * 6));
    f.extend_from_slice(&[0x76, 0x2F, 0x31, 0x01]); // magic
    f.extend_from_slice(&2u32.to_le_bytes()); // version 2, scanline single-part

    // channels: B, G, R (алфавитный порядок обязателен)
    let mut ch = Vec::new();
    for name in ["B", "G", "R"] {
        ch.extend_from_slice(name.as_bytes());
        ch.push(0);
        ch.extend_from_slice(&1i32.to_le_bytes()); // pixel_type = HALF
        ch.push(0u8); // pLinear
        ch.extend_from_slice(&[0u8; 3]); // reserved
        ch.extend_from_slice(&1i32.to_le_bytes()); // xSampling
        ch.extend_from_slice(&1i32.to_le_bytes()); // ySampling
    }
    ch.push(0); // конец chlist
    put_attr(&mut f, "channels", "chlist", &ch);
    put_attr(&mut f, "compression", "compression", &[0u8]); // NO_COMPRESSION

    let mut box2i = Vec::with_capacity(16);
    box2i.extend_from_slice(&0i32.to_le_bytes());
    box2i.extend_from_slice(&0i32.to_le_bytes());
    box2i.extend_from_slice(&((w as i32) - 1).to_le_bytes());
    box2i.extend_from_slice(&((h as i32) - 1).to_le_bytes());
    put_attr(&mut f, "dataWindow", "box2i", &box2i);
    put_attr(&mut f, "displayWindow", "box2i", &box2i);
    put_attr(&mut f, "lineOrder", "lineOrder", &[0u8]); // INCREASING_Y
    put_attr(&mut f, "pixelAspectRatio", "float", &1.0f32.to_le_bytes());
    let mut v2f = Vec::with_capacity(8);
    v2f.extend_from_slice(&0f32.to_le_bytes());
    v2f.extend_from_slice(&0f32.to_le_bytes());
    put_attr(&mut f, "screenWindowCenter", "v2f", &v2f);
    put_attr(&mut f, "screenWindowWidth", "float", &1.0f32.to_le_bytes());
    f.push(0); // конец заголовка

    let payload = w * 3 * 2; // 3 канала × HALF
    let block = 8 + payload;
    let data_start = (f.len() as u64) + 8 * (h as u64);
    for y in 0..h {
        f.extend_from_slice(&(data_start + (y as u64) * (block as u64)).to_le_bytes());
    }
    for y in 0..h {
        f.extend_from_slice(&(y as i32).to_le_bytes());
        f.extend_from_slice(&(payload as i32).to_le_bytes());
        // каналы в порядке chlist: B (2), G (1), R (0)
        for c in [2usize, 1, 0] {
            for x in 0..w {
                let v = rgb[(y * w + x) * 3 + c];
                f.extend_from_slice(&f32_to_f16(v).to_le_bytes());
            }
        }
    }
    Ok(f)
}

/// Запись EXR-файла.
pub fn write_exr(path: &str, w: usize, h: usize, rgb: &[f32]) -> Result<(), String> {
    let bytes = exr_bytes(w, h, rgb)?;
    std::fs::write(path, &bytes).map_err(|e| format!("EXR: {path}: {e}"))
}

/// PFM в память: "PF\n{w} {h}\n-1.0\n" + строки y=h-1..0, по пикселю R,G,B f32 LE.
pub fn pfm_bytes(w: usize, h: usize, rgb: &[f32]) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || rgb.len() != w * h * 3 {
        return Err(format!("PFM: неверный буфер (w={w}, h={h}, len={})", rgb.len()));
    }
    let header = format!("PF\n{w} {h}\n-1.0\n");
    let mut out = Vec::with_capacity(header.len() + w * h * 12);
    out.extend_from_slice(header.as_bytes());
    for y in (0..h).rev() {
        for x in 0..w {
            let i = (y * w + x) * 3;
            for k in 0..3 {
                out.extend_from_slice(&rgb[i + k].to_le_bytes());
            }
        }
    }
    Ok(out)
}

/// Запись PFM-файла.
pub fn write_pfm(path: &str, w: usize, h: usize, rgb: &[f32]) -> Result<(), String> {
    let bytes = pfm_bytes(w, h, rgb)?;
    std::fs::write(path, &bytes).map_err(|e| format!("PFM: {path}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Минимальный декодер EXR (для проверки формата в тестах): заголовок + dataWindow +
    /// таблица смещений + блоки scanline → f32.
    fn decode_exr(b: &[u8]) -> Result<(usize, usize, Vec<f32>), String> {
        if b.len() < 8 || b[..4] != [0x76, 0x2F, 0x31, 0x01] {
            return Err("не EXR magic".into());
        }
        let ver = u32::from_le_bytes(b[4..8].try_into().unwrap());
        if ver != 2 {
            return Err(format!("version={ver}"));
        }
        let mut i = 8usize;
        let mut dw = [0i32; 4];
        let mut chans: Vec<(String, i32)> = Vec::new();
        loop {
            if b[i] == 0 {
                i += 1;
                break;
            }
            let rd_str = |i: &mut usize| -> String {
                let s = &b[*i..];
                let z = s.iter().position(|&c| c == 0).unwrap();
                let s = String::from_utf8(s[..z].to_vec()).unwrap();
                *i += z + 1;
                s
            };
            let name = rd_str(&mut i);
            let _typ = rd_str(&mut i);
            let size = u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
            i += 4;
            let data = &b[i..i + size];
            match name.as_str() {
                "dataWindow" => {
                    for k in 0..4 {
                        dw[k] = i32::from_le_bytes(data[k * 4..k * 4 + 4].try_into().unwrap());
                    }
                }
                "channels" => {
                    let mut p = 0usize;
                    while data[p] != 0 {
                        let z = data[p..].iter().position(|&c| c == 0).unwrap();
                        let nm = String::from_utf8(data[p..p + z].to_vec()).unwrap();
                        p += z + 1;
                        let pt = i32::from_le_bytes(data[p..p + 4].try_into().unwrap());
                        p += 4 + 4 + 8; // pLinear+reserved, xSampling, ySampling
                        chans.push((nm, pt));
                    }
                }
                _ => {}
            }
            i += size;
        }
        let w = (dw[2] - dw[0] + 1) as usize;
        let h = (dw[3] - dw[1] + 1) as usize;
        // таблица смещений: h × u64 сразу после заголовка
        let mut offs = Vec::with_capacity(h);
        for k in 0..h {
            offs.push(u64::from_le_bytes(b[i + k * 8..i + k * 8 + 8].try_into().unwrap()) as usize);
        }
        let mut out = vec![0f32; w * h * 3];
        for (y, &off) in offs.iter().enumerate() {
            let yy = i32::from_le_bytes(b[off..off + 4].try_into().unwrap());
            let sz = i32::from_le_bytes(b[off + 4..off + 8].try_into().unwrap()) as usize;
            if yy as usize != y {
                return Err(format!("порядок scanline: y={yy}, ожидалось {y}"));
            }
            if sz != w * chans.len() * 2 {
                return Err(format!("dataSize={sz}"));
            }
            let mut p = off + 8;
            for (nm, pt) in &chans {
                if *pt != 1 {
                    return Err(format!("канал {nm}: pixel_type={pt}, ждали HALF"));
                }
                let ci = match nm.as_str() {
                    "R" => 0,
                    "G" => 1,
                    "B" => 2,
                    _ => return Err(format!("лишний канал {nm}")),
                };
                for x in 0..w {
                    let hv = u16::from_le_bytes(b[p..p + 2].try_into().unwrap());
                    p += 2;
                    out[(y * w + x) * 3 + ci] = f16_to_f32(hv);
                }
            }
        }
        Ok((w, h, out))
    }

    #[test]
    fn f16_roundtrip_and_specials() {
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(1.0), 0x3C00);
        assert_eq!(f32_to_f16(-1.0), 0xBC00);
        assert_eq!(f32_to_f16(0.5), 0x3800);
        assert_eq!(f32_to_f16(2.0), 0x4000);
        assert_eq!(f32_to_f16(65504.0), 0x7BFF); // max HALF
        assert_eq!(f32_to_f16(1.0e9), 0x7C00); // overflow → inf
        assert_eq!(f16_to_f32(0x3C00), 1.0);
        assert_eq!(f16_to_f32(0xBC00), -1.0);
        assert!((f16_to_f32(0x3800) - 0.5).abs() < 1e-9);
        // на представимых значениях idempotent
        for v in [0.0f32, 0.0001, 0.25, 0.5, 1.0, 1.5, 2.0, 3.14159, 100.0, 65504.0, -7.5] {
            let h = f32_to_f16(v);
            assert_eq!(f32_to_f16(f16_to_f32(h)), h, "v={v}");
        }
        // точность: относительная погрешность ≤ 2^-10
        for v in [0.1f32, 0.3, 1.234, 9.876, 250.5] {
            let r = f16_to_f32(f32_to_f16(v));
            assert!(((r - v) / v).abs() < 1.0 / 1024.0, "v={v} r={r}");
        }
    }

    #[test]
    fn exr_structure_and_roundtrip() {
        let (w, h) = (5usize, 3usize);
        let mut rgb = vec![0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                rgb[i] = x as f32 * 0.5 + 0.1; // R
                rgb[i + 1] = y as f32 * 1.25; // G
                rgb[i + 2] = 3.5 + (x + y) as f32 * 0.01; // B (HDR > 1)
            }
        }
        let b = exr_bytes(w, h, &rgb).unwrap();
        assert_eq!(&b[..4], &[0x76, 0x2F, 0x31, 0x01]);
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 2);
        // в файле встречаются имена атрибутов
        let has = |needle: &str| b.windows(needle.len()).any(|w| w == needle.as_bytes());
        for nm in ["channels", "compression", "dataWindow", "displayWindow", "lineOrder", "pixelAspectRatio", "screenWindowCenter", "screenWindowWidth"] {
            assert!(has(nm), "нет атрибута {nm}");
        }
        let (dw, dh, dec) = decode_exr(&b).expect("свой декодер обязан прочитать");
        assert_eq!((dw, dh), (w, h));
        for (a, d) in rgb.iter().zip(dec.iter()) {
            assert!(((a - d).abs()) <= 1e-3 * a.abs().max(1.0), "a={a} d={d}");
        }
    }

    #[test]
    fn pfm_roundtrip() {
        let (w, h) = (4usize, 2usize);
        let rgb: Vec<f32> = (0..w * h * 3).map(|i| i as f32 * 0.37 - 2.0).collect();
        let b = pfm_bytes(w, h, &rgb).unwrap();
        let head = "PF\n4 2\n-1.0\n";
        assert!(b.starts_with(head.as_bytes()));
        let body = &b[head.len()..];
        assert_eq!(body.len(), w * h * 12);
        let f = |k: usize| f32::from_le_bytes(body[k * 4..k * 4 + 4].try_into().unwrap());
        // последняя строка f32-данных = верхняя строка изображения в PFM (снизу вверх)
        for x in 0..w {
            let src = (0 * w + x) * 3; // y=0 сверху
            let dst_row = (h - 1) * w + x; // в файле y=0 — последняя строка
            assert_eq!(f(dst_row * 3), rgb[src]);
            assert_eq!(f(dst_row * 3 + 1), rgb[src + 1]);
            assert_eq!(f(dst_row * 3 + 2), rgb[src + 2]);
        }
    }
}
