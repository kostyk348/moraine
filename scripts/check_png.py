"""Независимая проверка PNG, который пишет moraine: декодируем через stdlib zlib
(RGB8, filter 0, stored-блоки), считаем статистику и печатаем ASCII-превью."""
import json
import struct
import sys
import zlib

path = sys.argv[1]
data = open(path, "rb").read()
assert data[:8] == b"\x89PNG\r\n\x1a\n", "не PNG"
off = 8
idat = b""
w = h = 0
while off < len(data):
    (ln,) = struct.unpack(">I", data[off : off + 4])
    kind = data[off + 4 : off + 8]
    body = data[off + 8 : off + 8 + ln]
    (crc,) = struct.unpack(">I", data[off + 8 + ln : off + 12 + ln])
    assert zlib.crc32(kind + body) & 0xFFFFFFFF == crc, f"CRC не сходится в {kind}"
    if kind == b"IHDR":
        w, h, depth, ctype, comp, filt, inter = struct.unpack(">IIBBBBB", body)
        assert (depth, ctype, comp, filt, inter) == (8, 2, 0, 0, 0), (depth, ctype)
    elif kind == b"IDAT":
        idat += body
    off += 12 + ln
raw = zlib.decompress(idat)
assert len(raw) == (w * 3 + 1) * h, "размер распакованных данных не сходится"
stride = w * 3
rows = []
for y in range(h):
    assert raw[y * (stride + 1)] == 0, "ожидался filter 0"
    rows.append(raw[y * (stride + 1) + 1 : (y + 1) * (stride + 1)])
px = b"".join(rows)


def mean(y0, y1):
    s = [0, 0, 0]
    n = 0
    for y in range(y0, y1):
        row = rows[y]
        for x in range(0, w, 4):
            for c in range(3):
                s[c] += row[x * 3 + c]
            n += 1
    return [round(v / n, 1) for v in s]


lum = [0.2126 * px[i] + 0.7152 * px[i + 1] + 0.0722 * px[i + 2] for i in range(0, len(px), 3)]
mean_all = sum(lum) / len(lum)
var = sum((v - mean_all) ** 2 for v in lum) / len(lum)
uniq = len(set(px[i : i + 3] for i in range(0, len(px), 3 * 7)))
# горизонт: первая строка сверху, где средняя синева (b-r) падает ниже 8
horizon_row = None
for y in range(h):
    row = rows[y]
    br = sum(row[x * 3 + 2] - row[x * 3] for x in range(0, w, 3)) / (w // 3)
    if br < 8:
        horizon_row = y
        break
top = mean(0, h // 5)
mid = mean(h // 3, h // 2)
bot = mean(h * 2 // 3, h)
print(
    json.dumps(
        {
            "w": w,
            "h": h,
            "bytes": len(data),
            "mean_rgb_sky": top,
            "mean_rgb_mid": mid,
            "mean_rgb_bottom": bot,
            "luminance_mean": round(mean_all, 1),
            "luminance_std": round(var**0.5, 1),
            "unique_colors_sampled_1in7": uniq,
            "horizon_row": horizon_row,
            "pct_clipped_white": round(100 * sum(1 for v in lum if v >= 254.5) / len(lum), 2),
            "pct_clipped_black": round(100 * sum(1 for v in lum if v <= 0.5) / len(lum), 2),
        },
        ensure_ascii=False,
        indent=1,
    )
)
# ASCII-превью 96×30
ramp = " .:-=+*#%@"
ch, cw = 30, 96
for cy in range(ch):
    line = ""
    for cx in range(cw):
        y = min(h - 1, cy * h // ch)
        x = min(w - 1, cx * w // cw)
        v = lum[y * w + x] / 255.0
        line += ramp[min(len(ramp) - 1, int(v * len(ramp)))]
    print(line)
