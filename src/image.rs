//! Вывод изображения без внешних крейтов: PPM (P6) и PNG (RGB8, zlib stored-блоки).
//! PNG детерминирован и валиден: его принимает любой декодер, включая Python zlib.

use std::fs::File;
use std::io::{self, BufWriter, Write};

const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0usize;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

const CRC_TABLE: [u32; 256] = make_crc_table();

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = CRC_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

pub fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

pub fn write_ppm(path: &str, w: usize, h: usize, rgb: &[u8]) -> io::Result<()> {
    assert_eq!(rgb.len(), w * h * 3);
    let mut f = BufWriter::new(File::create(path)?);
    write!(f, "P6\n{w} {h}\n255\n")?;
    f.write_all(rgb)?;
    f.flush()
}

fn write_chunk(f: &mut impl Write, kind: &[u8; 4], data: &[u8]) -> io::Result<()> {
    f.write_all(&(data.len() as u32).to_be_bytes())?;
    f.write_all(kind)?;
    f.write_all(data)?;
    let mut buf = Vec::with_capacity(4 + data.len());
    buf.extend_from_slice(kind);
    buf.extend_from_slice(data);
    f.write_all(&crc32(&buf).to_be_bytes())
}

/// PNG RGB8: каждый ряд с фильтром None, zlib-поток из stored-блоков (до 65535 байт).
pub fn write_png(path: &str, w: usize, h: usize, rgb: &[u8]) -> io::Result<()> {
    assert_eq!(rgb.len(), w * h * 3);
    let stride = w * 3;
    let mut raw = Vec::with_capacity((stride + 1) * h);
    for y in 0..h {
        raw.push(0u8); // filter type 0
        raw.extend_from_slice(&rgb[y * stride..(y + 1) * stride]);
    }
    let mut z = Vec::with_capacity(raw.len() + 64 + raw.len() / 65_535 * 5);
    z.push(0x78);
    z.push(0x01);
    let mut off = 0usize;
    while off < raw.len() {
        let end = (off + 65_535).min(raw.len());
        let last = end == raw.len();
        z.push(if last { 0x01 } else { 0x00 }); // BFINAL | BTYPE=00 (stored)
        let len = (end - off) as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(&raw[off..end]);
        off = end;
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut f = BufWriter::new(File::create(path)?);
    f.write_all(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])?;
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 бит/канал, RGB, deflate, filter 0, без interlace
    write_chunk(&mut f, b"IHDR", &ihdr)?;
    write_chunk(&mut f, b"IDAT", &z)?;
    write_chunk(&mut f, b"IEND", &[])?;
    f.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_checksums() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(crc32(b""), 0);
        assert_eq!(adler32(b""), 1);
    }
}
