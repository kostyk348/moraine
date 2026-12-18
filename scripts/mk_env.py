"""Сделать demo env-карту (PFM 64x32, equirect) и сцену scenes/wp6-demo.moraine.json (свет+мягкое солнце+env)."""
import json
import math
import struct
from pathlib import Path

root = Path(__file__).resolve().parent.parent
env_dir = root / "scenes" / "env"
env_dir.mkdir(parents=True, exist_ok=True)
w, h = 64, 32
rows = []
# PFM: строки снизу вверх; канал R,G,B подряд (float32 LE)
for fy in range(h):
    y = h - 1 - fy  # y сверху вниз
    v = (y + 0.5) / h  # 0 зенит .. 1 надир
    el = (0.5 - v) * math.pi  # +pi/2 .. -pi/2
    ey = math.sin(el)
    for x in range(w):
        az = (x + 0.5) / w * 2 * math.pi - math.pi
        if ey >= 0:
            t = max(0.0, 1.0 - ey) ** 7
            # лёгкая азимутальная вариация: тёплый закат с одной стороны
            warm = 0.5 + 0.5 * math.cos(az - 2.4)
            r = 0.035 + (0.95 * t) * (0.55 + 0.45 * warm)
            g = 0.085 + (0.55 * t) * (0.45 + 0.40 * warm)
            b = 0.28 + (0.24 * t) * (0.9 - 0.2 * warm)
        else:
            d = (-ey) ** 0.5
            r = 0.90 * (1 - d) + 0.03 * d
            g = 0.55 * (1 - d) + 0.03 * d
            b = 0.32 * (1 - d) + 0.035 * d
        rows.append((r, g, b))
    # порядок в файле: сначала R-плоскость? нет — PFM хранит RGB-интерливно? По спецификации PFM: каналы
    # в каждой строке ЧЕРЕДУЮТСЯ (R G B R G B ...) — как в нашем pfm_bytes (интерливно по пикселям).

with open(env_dir / "dusk-grad.pfm", "wb") as f:
    f.write(b"PF\n64 32\n-1.0\n")
    for (r, g, b) in rows:
        f.write(struct.pack("<3f", r, g, b))

print("env written:", (env_dir / "dusk-grad.pfm").stat().st_size, "bytes")

# сцена: берём стартовую и добавляем свет/мягкость/env
src = json.loads((root / "scenes" / "start.moraine.json").read_text(encoding="utf-8"))
src["name"] = "wp6-demo"
src["sky"]["sun_soft_deg"] = 0.9
src["env"] = "scenes/env/dusk-grad.pfm"
src["lights"] = [
    {"kind": "point", "pos": [452.0, 62.0, 880.0], "color": [1.0, 0.72, 0.42], "intensity": 4.5, "radius": 75.0},
    {
        "kind": "spot",
        "pos": [560.0, 92.0, 950.0],
        "dir": [-0.35, -0.8, -0.45],
        "angle_deg": 34.0,
        "soft_deg": 14.0,
        "color": [0.55, 0.8, 1.0],
        "intensity": 3.0,
        "radius": 180.0,
    },
]
(root / "scenes" / "wp6-demo.moraine.json").write_text(
    json.dumps(src, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n"
)
print("scene written")
