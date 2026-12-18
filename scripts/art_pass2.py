"""Арт-проход v0.4.1, шаг 2: глубже небо/облака, жёстче контраст света, темнее альбедо. CPU == WGSL."""
import re


def rd(p):
    return open(p, encoding="utf-8").read()


def wr(p, s):
    open(p, "w", encoding="utf-8", newline="\n").write(s)
    print("ok", p)


# ── scene.rs: constants ──
p = "src/scene.rs"
s = rd(p)
for a, b in [
    ("sun_color: V3::new(1.0, 0.76, 0.50),\n            sun_intensity: 2.4,", "sun_color: V3::new(1.0, 0.72, 0.42),\n            sun_intensity: 3.0,"),
    ("zenith: V3::new(0.05, 0.11, 0.32),\n            horizon: V3::new(0.60, 0.64, 0.70),", "zenith: V3::new(0.02, 0.05, 0.20),\n            horizon: V3::new(0.50, 0.54, 0.60),"),
    ("exposure: 1.15,\n            ambient: 0.14,", "exposure: 1.0,\n            ambient: 0.10,"),
]:
    assert s.count(a) == 1, a
    s = s.replace(a, b)
wr(p, s)

# ── render.rs material constants ──
p = "src/render.rs"
s = rd(p)
for a, b in [
    ("let rock = V3::new(0.23, 0.20, 0.18);", "let rock = V3::new(0.15, 0.13, 0.12);"),
    ("let grass = V3::new(0.10, 0.20, 0.07);", "let grass = V3::new(0.075, 0.17, 0.045);"),
    ("let sand = V3::new(0.52, 0.44, 0.30);", "let sand = V3::new(0.45, 0.37, 0.25);"),
    ("let snow = V3::new(0.88, 0.90, 0.94);", "let snow = V3::new(0.86, 0.88, 0.93);"),
    ("let deep = V3::new(0.008, 0.040, 0.052);", "let deep = V3::new(0.004, 0.020, 0.032);"),
]:
    assert s.count(a) == 1, a
    s = s.replace(a, b)
# облака (CPU): контраст света/тени
a = "            let lit = 0.55 + 0.50 * sd.max(0.0);\n            let shade = 0.62 + 0.55 * (n - edge).clamp(0.0, 1.0);\n            let cloud_col =\n                (self.horizon * 0.50 + self.sun_color * 0.50 * lit).hadamard(V3::splat(shade));"
b = "            let lit = 0.25 + 0.95 * sd.max(0.0);\n            let shade = 0.42 + 0.95 * (n - edge).clamp(0.0, 1.0);\n            let cloud_col =\n                (self.horizon * 0.35 + self.sun_color * 0.65 * lit).hadamard(V3::splat(shade));"
assert s.count(a) == 1
s = s.replace(a, b)
# градиент неба чуть круче: pow 0.42 → 0.55
a = "let t = (y.max(0.0)).powf(0.42);"
assert s.count(a) == 1
s = s.replace(a, "let t = (y.max(0.0)).powf(0.55);")
wr(p, s)

# ── shader.wgsl: то же ──
p = "gpu/src/shader.wgsl"
s = rd(p)
for a, b in [
    ("let rock = vec3<f32>(0.23, 0.20, 0.18);", "let rock = vec3<f32>(0.15, 0.13, 0.12);"),
    ("let grass = vec3<f32>(0.10, 0.20, 0.07);", "let grass = vec3<f32>(0.075, 0.17, 0.045);"),
    ("let sand = vec3<f32>(0.52, 0.44, 0.30);", "let sand = vec3<f32>(0.45, 0.37, 0.25);"),
    ("let snow = vec3<f32>(0.88, 0.90, 0.94);", "let snow = vec3<f32>(0.86, 0.88, 0.93);"),
    ("let deep = vec3<f32>(0.008, 0.040, 0.052);", "let deep = vec3<f32>(0.004, 0.020, 0.032);"),
    ("    let t = pow(max(y, 0.0), 0.42);", "    let t = pow(max(y, 0.0), 0.55);"),
    ("        let lit = 0.55 + 0.50 * sd;\n        let shade = 0.62 + 0.55 * clamp(n - edge, 0.0, 1.0);\n        let cloud_col = (U.horizon.rgb * 0.50 + U.sun_color.rgb * 0.50 * lit) * shade;",
     "        let lit = 0.25 + 0.95 * sd;\n        let shade = 0.42 + 0.95 * clamp(n - edge, 0.0, 1.0);\n        let cloud_col = (U.horizon.rgb * 0.35 + U.sun_color.rgb * 0.65 * lit) * shade;"),
]:
    assert s.count(a) == 1, a
    s = s.replace(a, b)
wr(p, s)
