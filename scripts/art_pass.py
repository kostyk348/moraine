"""Арт-проход v0.4.1: свет, палитра, валуны → скалы. Одинаково для CPU (render.rs) и GPU (shader.wgsl)."""
import re


def patch(path, reps, regex_reps=()):
    s = open(path, encoding="utf-8").read()
    for a, b in reps:
        assert s.count(a) == 1, (path, s.count(a), a[:80])
        s = s.replace(a, b)
    for pat, rep in regex_reps:
        s2, n = re.subn(pat, rep, s)
        assert n == 1, (path, n, pat[:60])
        s = s2
    open(path, "w", encoding="utf-8", newline="\n").write(s)
    print("ok", path)


# ── scene.rs: дефолты, цвета неба, скалы, тесты ──
patch(
    "src/scene.rs",
    [
        (
            "            sun_az_deg: 128.2,\n            sun_el_deg: 24.2,\n            cloud_cover: 0.34,\n"
            "            sea_level: 14.0,\n            water: true,\n            fog: 0.00030,\n"
            "            exposure: 1.0,\n            ambient: 0.22,\n",
            "            sun_az_deg: 168.0,\n            sun_el_deg: 17.0,\n            cloud_cover: 0.40,\n"
            "            sea_level: 14.0,\n            water: true,\n            fog: 0.00035,\n"
            "            exposure: 1.15,\n            ambient: 0.14,\n",
        ),
        (
            "            sun_color: V3::new(1.0, 0.86, 0.68),\n            sun_intensity: 1.75,\n"
            "            zenith: V3::new(0.10, 0.21, 0.46),\n            horizon: V3::new(0.52, 0.57, 0.66),\n"
            "            ground: V3::new(0.10, 0.11, 0.13),\n",
            "            sun_color: V3::new(1.0, 0.76, 0.50),\n            sun_intensity: 2.4,\n"
            "            zenith: V3::new(0.05, 0.11, 0.32),\n            horizon: V3::new(0.60, 0.64, 0.70),\n"
            "            ground: V3::new(0.07, 0.075, 0.085),\n",
        ),
        (
            "            Sphere { c: V3::new(548.0, sea + 8.0, 962.0), r: 18.0, albedo: V3::new(0.42, 0.39, 0.35) },\n"
            "            Sphere { c: V3::new(596.0, sea + 3.0, 986.0), r: 9.0, albedo: V3::new(0.36, 0.34, 0.31) },\n"
            "            Sphere { c: V3::new(505.0, sea + 4.5, 1002.0), r: 6.5, albedo: V3::new(0.40, 0.37, 0.33) },\n",
            "            Sphere { c: V3::new(408.0, sea + 5.0, 896.0), r: 10.0, albedo: V3::new(0.12, 0.11, 0.10) },\n"
            "            Sphere { c: V3::new(442.0, sea + 2.5, 922.0), r: 5.5, albedo: V3::new(0.10, 0.095, 0.09) },\n"
            "            Sphere { c: V3::new(372.0, sea + 2.0, 934.0), r: 4.2, albedo: V3::new(0.11, 0.10, 0.095) },\n",
        ),
        (
            "    /// Валуны по умолчанию: три сферы у южного берега (привязаны к уровню моря).\n",
            "    /// Скалы по умолчанию: три тёмных сферы у южного берега (привязаны к уровню моря).\n",
        ),
        # тест солнца: новые az/el
        (
            "        // исходный вектор (-0.55, 0.40, 0.70).norm()\n"
            "        let o = V3::new(-0.55, 0.40, 0.70).norm();\n"
            "        assert!((d - o).len() < 2e-3, \"sun_dir={d:?} vs {o:?}\");\n",
            "        // боковой-передний свет az 168°, el 17°: (-0.9354, 0.2924, 0.1988)\n"
            "        let o = V3::new(-0.9354, 0.2924, 0.1988);\n"
            "        assert!((d - o).len() < 2e-3, \"sun_dir={d:?} vs {o:?}\");\n"
            "        assert!(d.z < 0.35 && d.x < -0.5 && d.y > 0.15 && d.y < 0.45, \"свет должен быть низким боковым: {d:?}\");\n",
        ),
        (
            "        assert!((hi.boulders[0].c.y - 38.0).abs() < 1e-4);\n",
            "        assert!((hi.boulders[0].c.y - 35.0).abs() < 1e-4);\n",
        ),
    ],
)

# ── render.rs: материалы, снег, вода ──
patch(
    "src/render.rs",
    [
        (
            "    let rock = V3::new(0.36, 0.33, 0.30);\n    let grass = V3::new(0.17, 0.29, 0.12);\n"
            "    let sand = V3::new(0.60, 0.53, 0.38);\n    let snow = V3::new(0.92, 0.94, 0.97);\n",
            "    let rock = V3::new(0.23, 0.20, 0.18);\n    let grass = V3::new(0.10, 0.20, 0.07);\n"
            "    let sand = V3::new(0.52, 0.44, 0.30);\n    let snow = V3::new(0.88, 0.90, 0.94);\n",
        ),
        (
            "    let snow_w = smoothstep(0.78, 0.93, rel) * (1.0 - smoothstep(0.30, 0.55, slope));\n",
            "    let snow_w = smoothstep(0.68, 0.86, rel) * (1.0 - smoothstep(0.30, 0.55, slope));\n",
        ),
        (
            "    let deep = V3::new(0.012, 0.050, 0.066);\n",
            "    let deep = V3::new(0.008, 0.040, 0.052);\n",
        ),
    ],
)

# ── shader.wgsl: те же константы ──
patch(
    "gpu/src/shader.wgsl",
    [
        (
            "    let rock = vec3<f32>(0.36, 0.33, 0.30);\n    let grass = vec3<f32>(0.17, 0.29, 0.12);\n"
            "    let sand = vec3<f32>(0.60, 0.53, 0.38);\n    let snow = vec3<f32>(0.92, 0.94, 0.97);\n",
            "    let rock = vec3<f32>(0.23, 0.20, 0.18);\n    let grass = vec3<f32>(0.10, 0.20, 0.07);\n"
            "    let sand = vec3<f32>(0.52, 0.44, 0.30);\n    let snow = vec3<f32>(0.88, 0.90, 0.94);\n",
        ),
        (
            "    let snow_w = sstep(0.78, 0.93, rel) * (1.0 - sstep(0.30, 0.55, slope));\n",
            "    let snow_w = sstep(0.68, 0.86, rel) * (1.0 - sstep(0.30, 0.55, slope));\n",
        ),
        (
            "    let deep = vec3<f32>(0.012, 0.050, 0.066);\n",
            "    let deep = vec3<f32>(0.008, 0.040, 0.052);\n",
        ),
    ],
)

# ── ui: дефолты слайдеров (сброс двойным кликом) под новые параметры ──
patch(
    "ui/src/main.rs",
    [
        ('&mut v, 0.0, 360.0, 128.0, |v| {', '&mut v, 0.0, 360.0, 168.0, |v| {'),
        ('&mut v, 3.0, 80.0, 23.6, |v| {', '&mut v, 3.0, 80.0, 17.0, |v| {'),
        ('&mut v, 0.0, 1.0, 0.34, |v| {', '&mut v, 0.0, 1.0, 0.40, |v| {'),
        ('&mut v, 0.0, 1.2, 0.30, |v| {', '&mut v, 0.0, 1.2, 0.35, |v| {'),
        ('&mut v, 0.05, 0.55, 0.22, |v| {', '&mut v, 0.05, 0.55, 0.14, |v| {'),
        ('&mut v, 0.6, 1.6, 1.0, |v| {', '&mut v, 0.6, 1.6, 1.15, |v| {'),
    ],
)
