"""Анализ кадра Moraine: PNG → яркость/контраст/насыщенность по зонам, доля тёмных/светлых, топ-цвета.
Использование: python scripts/analyze.py out/art1.png"""
import sys
import zlib
import struct
from collections import Counter


def decode(path):
    d = open(path, "rb").read()
    assert d[:8] == b"\x89PNG\r\n\x1a\n"
    pos = 8
    idat = bytearray()
    w = h = ch = 0
    while pos < len(d):
        ln, typ = struct.unpack(">I4s", d[pos:pos + 8])
        ch_data = d[pos + 8:pos + 8 + ln]
        pos += 12 + ln
        if typ == b"IHDR":
            w, h, bd, ct = struct.unpack(">IIBB", ch_data[:10])
            ch = 3 if ct == 2 else 4
        elif typ == b"IDAT":
            idat += ch_data
        elif typ == b"IEND":
            break
    raw = zlib.decompress(bytes(idat))
    stride = w * ch
    out = bytearray(h * stride)
    prev = bytearray(stride)
    p = 0
    for y in range(h):
        f = raw[p]
        p += 1
        line = bytearray(raw[p:p + stride])
        p += stride
        if f == 1:
            for i in range(ch, stride):
                line[i] = (line[i] + line[i - ch]) & 0xFF
        elif f == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif f == 3:
            for i in range(stride):
                a = line[i - ch] if i >= ch else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 0xFF
        elif f == 4:
            for i in range(stride):
                a = line[i - ch] if i >= ch else 0
                b = prev[i]
                c = prev[i - ch] if i >= ch else 0
                pa = abs(b - c)
                pb = abs(a - c)
                pc = abs(a + b - 2 * c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 0xFF
        out[y * stride:(y + 1) * stride] = line
        prev = line
    return w, h, ch, out


def lum(p):
    return 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]


def main():
    path = sys.argv[1]
    w, h, ch, a = decode(path)

    def rgb(x, y):
        i = (y * w + x) * ch
        return a[i], a[i + 1], a[i + 2]

    zones = {
        "sky_top": (0, h // 5),
        "sky_mid": (h // 5, int(h * 0.38)),
        "horizon": (int(h * 0.38), int(h * 0.45)),
        "terrain": (int(h * 0.45), int(h * 0.62)),
        "water": (int(h * 0.62), h),
    }
    print(f"{path}: {w}x{h}")
    for name, (y0, y1) in zones.items():
        px = [rgb(x, y) for y in range(y0, y1, 2) for x in range(0, w, 3)]
        l = [lum(p) for p in px]
        m = sum(l) / len(l)
        sg = (sum((v - m) ** 2 for v in l) / len(l)) ** 0.5
        sat = sum((max(p) - min(p)) / max(1, max(p)) for p in px) / len(px) * 100
        mean_rgb = [round(sum(p[i] for p in px) / len(px)) for i in range(3)]
        print(f"  {name:8s} lum {m:5.1f} std {sg:5.1f} sat {sat:4.1f}% rgb {mean_rgb}")

    # весь кадр
    allpx = [rgb(x, y) for y in range(0, h, 2) for x in range(0, w, 2)]
    l = [lum(p) for p in allpx]
    m = sum(l) / len(l)
    sg = (sum((v - m) ** 2 for v in l) / len(l)) ** 0.5
    sat = sum((max(p) - min(p)) / max(1, max(p)) for p in allpx) / len(allpx) * 100
    pct = lambda f: round(100 * sum(1 for v in l if f(v)) / len(l), 1)
    print(f"  ALL      lum {m:5.1f} std {sg:5.1f} sat {sat:4.1f}%  <40:{pct(lambda v: v < 40)}%  >220:{pct(lambda v: v > 220)}%")
    # топ-цветов (квантование /16)
    c = Counter((p[0] >> 4, p[1] >> 4, p[2] >> 4) for p in allpx)
    top = [(f"#{k[0]*16+8:02x}{k[1]*16+8:02x}{k[2]*16+8:02x}", round(100 * n / len(allpx), 1)) for k, n in c.most_common(5)]
    print("  top:", " ".join(f"{t} {p}%" for t, p in top))
    # тёмные акценты (скалы): самые тёмные 1 % в зоне воды
    wl = [lum(p) for p in allpx if lum(p) < 45]
    print(f"  dark accents (<45): {len(wl)} px ({100*len(wl)/len(allpx):.1f}%)")


if __name__ == "__main__":
    main()
