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
/// Чтение PFM (цветной, scale<0 — little-endian, строки снизу вверх) → RGB f32 сверху вниз.
/// Это парный читатель к `pfm_bytes` (нужен для env-карт и регрессионных тестов).
pub fn read_pfm(b: &[u8]) -> Result<(usize, usize, Vec<f32>), String> {
    if !b.starts_with(b"PF") {
        return Err("pfm: ожидался PF".into());
    }
    let nl1 = b.iter().position(|&c| c == b'\n').ok_or("pfm: нет заголовка")?;
    let rest = &b[nl1 + 1..];
    let nl2 = rest.iter().position(|&c| c == b'\n').ok_or("pfm: нет размеров")?;
    let dims = std::str::from_utf8(&rest[..nl2]).map_err(|_| "pfm: размеры не utf8")?;
    let mut wh = dims.split_whitespace();
    let w: usize = wh.next().and_then(|x| x.parse().ok()).ok_or("pfm: w")?;
    let h: usize = wh.next().and_then(|x| x.parse().ok()).ok_or("pfm: h")?;
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(format!("pfm: размер {w}x{h} вне 1..8192"));
    }
    let rest2 = &rest[nl2 + 1..];
    let nl3 = rest2.iter().position(|&c| c == b'\n').ok_or("pfm: нет scale")?;
    let scale: f32 = std::str::from_utf8(&rest2[..nl3])
        .ok()
        .and_then(|x| x.parse().ok())
        .ok_or("pfm: scale не число")?;
    if scale == 0.0 || !scale.is_finite() {
        return Err("pfm: scale=0".into());
    }
    let body = &rest2[nl3 + 1..];
    if body.len() != w * h * 12 {
        return Err(format!("pfm: тело {} Б, ожидалось {}", body.len(), w * h * 12));
    }
    let le = scale < 0.0;
    let cell = |k: usize| -> f32 {
        let t = [body[k * 4], body[k * 4 + 1], body[k * 4 + 2], body[k * 4 + 3]];
        if le { f32::from_le_bytes(t) } else { f32::from_be_bytes(t) }
    };
    let mut out = vec![0f32; w * h * 3];
    let abs = scale.abs();
    if abs != 1.0 {
        // масштаб ≠ 1: значения умножаются на abs (стандарт PFM)
    }
    for fy in 0..h {
        let y = h - 1 - fy; // в файле первая строка — нижняя
        for x in 0..w {
            for c in 0..3 {
                out[(y * w + x) * 3 + c] = cell((fy * w + x) * 3 + c) * abs;
            }
        }
    }
    Ok((w, h, out))
}

/// Чтение EXR (подмножество Moraine: scanline, NO_COMPRESSION, B/G/R HALF) → RGB f32 сверху вниз.
pub fn read_exr(b: &[u8]) -> Result<(usize, usize, Vec<f32>), String> {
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
        if i >= b.len() {
            return Err("exr: обрыв заголовка".into());
        }
        if b[i] == 0 {
            i += 1;
            break;
        }
        let rd_str = |i: &mut usize| -> Result<String, String> {
            let s = &b[*i..];
            let z = s.iter().position(|&c| c == 0).ok_or("exr: нет нуля в строке")?;
            let s = String::from_utf8(s[..z].to_vec()).map_err(|_| "exr: имя не utf8")?;
            *i += z + 1;
            Ok(s)
        };
        let name = rd_str(&mut i)?;
        let _typ = rd_str(&mut i)?;
        if i + 4 > b.len() {
            return Err("exr: обрыв размера атрибута".into());
        }
        let size = u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        i += 4;
        if i + size > b.len() {
            return Err("exr: атрибут за границей файла".into());
        }
        let data = &b[i..i + size];
        match name.as_str() {
            "dataWindow" => {
                for k in 0..4 {
                    dw[k] = i32::from_le_bytes(data[k * 4..k * 4 + 4].try_into().unwrap());
                }
            }
            "channels" => {
                let mut p = 0usize;
                while p < data.len() && data[p] != 0 {
                    let z = data[p..].iter().position(|&c| c == 0).ok_or("exr: chlist")?;
                    let nm = String::from_utf8(data[p..p + z].to_vec()).map_err(|_| "exr: канал")?;
                    p += z + 1;
                    let pt = i32::from_le_bytes(data[p..p + 4].try_into().unwrap());
                    p += 4 + 4 + 8;
                    chans.push((nm, pt));
                }
            }
            _ => {}
        }
        i += size;
    }
    let w = (dw[2] - dw[0] + 1) as usize;
    let h = (dw[3] - dw[1] + 1) as usize;
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(format!("exr: dataWindow {w}x{h}"));
    }
    if i + h * 8 > b.len() {
        return Err("exr: обрыв таблицы смещений".into());
    }
    let mut offs = Vec::with_capacity(h);
    for k in 0..h {
        offs.push(u64::from_le_bytes(b[i + k * 8..i + k * 8 + 8].try_into().unwrap()) as usize);
    }
    let mut out = vec![0f32; w * h * 3];
    let mut seen = vec![false; h];
    for &off in &offs {
        if off + 8 > b.len() {
            return Err("exr: смещение за границей".into());
        }
        let yy = i32::from_le_bytes(b[off..off + 4].try_into().unwrap());
        let sz = i32::from_le_bytes(b[off + 4..off + 8].try_into().unwrap()) as usize;
        let y = yy as usize;
        if y >= h || seen[y] {
            return Err(format!("exr: scanline y={yy} вне/дубль"));
        }
        if sz != w * chans.len() * 2 {
            return Err(format!("exr: dataSize={sz}, ожидалось {}", w * chans.len() * 2));
        }
        if off + 8 + sz > b.len() {
            return Err("exr: блок за границей".into());
        }
        seen[y] = true;
        let mut p = off + 8;
        for (nm, pt) in &chans {
            if *pt != 1 {
                return Err(format!("exr: канал {nm} pixel_type={pt}, ждали HALF"));
            }
            let ci = match nm.as_str() {
                "R" => 0,
                "G" => 1,
                "B" => 2,
                _ => return Err(format!("exr: лишний канал {nm}")),
            };
            for x in 0..w {
                let hv = u16::from_le_bytes(b[p..p + 2].try_into().unwrap());
                p += 2;
                out[(y * w + x) * 3 + ci] = f16_to_f32(hv);
            }
        }
    }
    if seen.iter().any(|&v| !v) {
        return Err("exr: не все scanline прочитаны".into());
    }
    Ok((w, h, out))
}

pub fn write_pfm(path: &str, w: usize, h: usize, rgb: &[f32]) -> Result<(), String> {
    let bytes = pfm_bytes(w, h, rgb)?;
    std::fs::write(path, &bytes).map_err(|e| format!("PFM: {path}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (dw, dh, dec) = read_exr(&b).expect("свой декодер обязан прочитать");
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
