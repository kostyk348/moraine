"""Независимый декодер PNG (RGB/RGBA, фильтры 0-4) на stdlib zlib: проверка,
что в скриншоте окна реально присутствуют цвета палитры Moraine Atelier."""
import struct
import sys
import zlib


def decode(path):
    d = open(path, "rb").read()
    assert d[:8] == b"\x89PNG\r\n\x1a\n"
    off, idat = 8, b""
    w = h = ct = bd = 0
    while off < len(d):
        (ln,) = struct.unpack(">I", d[off : off + 4])
        k = d[off + 4 : off + 8]
        b = d[off + 8 : off + 8 + ln]
        if k == b"IHDR":
            w, h, bd, ct, _, _, _ = struct.unpack(">IIBBBBB", b)
        elif k == b"IDAT":
            idat += b
        off += 12 + ln
    assert bd == 8 and ct in (2, 6), (bd, ct)
    bpp = 3 if ct == 2 else 4
    raw = zlib.decompress(idat)
    stride = w * bpp
    out = bytearray(h * stride)
    prev = bytearray(stride)
    pos = 0
    for y in range(h):
        f = raw[pos]
        pos += 1
        line = bytearray(raw[pos : pos + stride])
        pos += stride
        if f == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 0xFF
        elif f == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif f == 3:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 0xFF
        elif f == 4:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                b_ = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b_ - c
                pa, pb, pc = abs(p - a), abs(p - b_), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b_ if pb <= pc else c)
                line[i] = (line[i] + pr) & 0xFF
        out[y * stride : (y + 1) * stride] = line
        prev = line
    return w, h, bpp, out


if __name__ == "__main__":
    w, h, bpp, px = decode(sys.argv[1])
    targets = {
        "BG #0A0C0E": (0x0A, 0x0C, 0x0E),
        "PANEL #0F1317": (0x0F, 0x13, 0x17),
        "INK #E9E2D1": (0xE9, 0xE2, 0xD1),
        "CYAN #7FD8E4": (0x7F, 0xD8, 0xE4),
        "EMBER #F0632F": (0xF0, 0x63, 0x2F),
    }
    counts = {k: 0 for k in targets}
    total = w * h
    for i in range(0, len(px), bpp * 3):  # каждая 3-я точка
        r, g, b = px[i], px[i + 1], px[i + 2]
        for k, (tr, tg, tb) in targets.items():
            if abs(r - tr) <= 6 and abs(g - tg) <= 6 and abs(b - tb) <= 6:
                counts[k] += 1
    print(f"shot {w}x{h} bpp={bpp} total={total}")
    for k, v in counts.items():
        print(f"  {k}: {v} сэмплов ({100.0 * v / (total / 3):.2f}%)")
    assert all(v > 0 for v in counts.values()), "какой-то цвет палитры не найден — это не наш UI или тема не применилась"
    print("OK: все пять токенов палитры присутствуют в пикселях окна")
