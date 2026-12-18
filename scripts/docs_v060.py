"""Документы v0.6.0: CHANGELOG, DECISION §12 + паритет 10/9/11, README."""


def rep(s, a, b, cnt=1):
    assert s.count(a) == cnt, (s.count(a), a[:90])
    return s.replace(a, b)


# ───────── CHANGELOG ─────────
p = "CHANGELOG.md"
s = open(p, encoding="utf-8").read()
entry = '''# Changelog

## 0.6.0 — 2026-12-18 (WP5: прозрачность/преломление, HDR EXR/PFM, DTE 18 режимов, вкладка ОПТИКА)

### Ядро (`moraine`)
- **Прозрачность/преломление (узел 24 → ✅)**: в `Material` поля `opacity` (1 — непрозрачный, <1 — стекло) и
  `ior` (1..3). Луч через прозрачный объект идёт по Снеллиусу (`refract_wgsl` ≡ WGSL `refract`), вход/выход
  (выход — повторное пересечение изнутри), ПВО → отражение. Композиция слоя:
  `base·opacity + блик + F·sky(reflect) + behind·(1−opacity)(1−F)`, `F` — Шлик (F0 = ((ior−1)/(ior+1))²).
  Глубина прозрачных цепочек ≤ 3.
- **Тени с прозрачностью**: `sun_visibility` — цепочка до 4 пересечений, объект с `opacity<1` пропускает
  `(1−opacity)`; рельеф/непрозрачное блокируют полностью. Стеклянный шар больше не даёт полную тень.
- **`lit_surface` → (base, spec)**: блик не гаснет от opacity (стеклянный блик полной силы).
- **HDR-вывод (узел 27 → ✅)**: `src/hdr.rs` — OpenEXR (scanline, NO_COMPRESSION, каналы B/G/R HALF,
  round-to-nearest-even f16) и PFM (f32 RGB, little-endian); `render::render_linear` (f32, exposure применён,
  без тонмаппинга); `render()` теперь = render_linear + ACES/гамма (PNG-регресс байт-в-байт).
  CLI: `--out file.exr` / `file.pfm` (только CPU), PNG `--out` без изменений.
- **DTE: 18 режимов смешения (узел 23)**: к 7 добавлены `overlay, softlight, hardlight, dodge, burn,
  exclusion, subtract, divide, average, negate, reflect` (имена парсятся `MixMode::parse`, значения 0..1).
- JSON v2: поля материала `opacity`, `ior` (необязательные, дефолты 1.0/1.5; валидация 0..1 и 1..3).
- Пресет `Material::glass()`: albedo (0.86,0.93,0.96), spec 0.9, gloss 220, opacity 0.12, ior 1.5.

### GPU (WGSL ≡ CPU)
- `Mat`/`Surf` + `opacity/ior`, `Lit { base, spec }`, `sun_vis` (прозрачные тени), стеклянная ветка в
  `trace_all` (refract/ПВО, Френель·sky, вес (1−op)(1−F)); упаковка m2 `[gloss, reflect, opacity, ior]`.
- Приёмка `--objects-demo` (бокс + золото reflect + **стеклянный шар** + лава emission): mean **0.007/255**,
  **99.986 % ≤2** → PASS. default — без изменений.

### GUI (`moraine-ui`)
- Третья вкладка **ОПТИКА**: ОПАКОВНОСТЬ (0..1), ПРЕЛОМЛЕНИЕ IOR (1..2.5), ЭМИССИЯ R/G/B (0..4).
- Пресет **СТЕКЛО/GLASS** (7 пресетов, сетка 4+3).
- Вкладки ФОРМА | МАТЕРИАЛ | ОПТИКА; все поля материала сохраняются в JSON v2.

### Проверено
- Тесты ядра: **44/44** (было 37: +2 DTE, +1 material glass, +1 scene_doc glass, +3 hdr f16/EXR/PFM).
- PNG-регресс: `render()` после выделения `render_linear` — **байт-в-байт** равен прежнему кадру.
- EXR: magic/version 2, 8 атрибутов, таблица смещений монотонна, размер файла = расчётный (348793 Б на
  320×180), свой декодер в тесте читает scanline; PFM: тело 320·180·12 Б, строки снизу вверх.
- HDR-диапазон: PFM max 2.053 (302 значения > 1 на 320×180×4) — HDR-данные не обрезаны.
- Стекло: `ior=1, opacity=0` — шар практически невидим (227/57600 пикселей, только следы тумана/глубины);
  `ior=1.5` — линзовое искажение/перевёрнутый фон, блик, френелевский край; тень стекла снята (`sun_visibility`).

'''
i = s.index('\n## 0.5.0')
s = entry + s[i + 1:]
open(p, "w", encoding="utf-8", newline="\n").write(s)
print("changelog ok")

# ───────── DECISION: паритет + §12 ─────────
p = "DECISION.md"
s = open(p, encoding="utf-8").read()
s = rep(
    s,
    "**8 ✅ / 9 🟡 / 13 ⬜ из 30** → затронуто 17/30 = **57 %**, сделано 8/30 = **27 %**",
    "**10 ✅ / 9 🟡 / 11 ⬜ из 30** → затронуто 19/30 = **63 %**, сделано 10/30 = **33 %**",
)
s = rep(
    s,
    "| 9 | Вода | 🟡 | Fresnel + отражение ≤2 + рябь + блик (CPU/GPU); нет преломления/глубины |",
    "| 9 | Вода | 🟡 | Fresnel + отражение ≤2 + рябь + блик (CPU/GPU); нет преломления/глубины воды и каустик |",
)
s = rep(
    s,
    "| 15 | Ray tracer: отражения | 🟡 | только вода (глубина 2); отражающих материалов/преломлений нет |",
    "| 15 | Ray tracer: отражения | 🟡 | вода (Френель) + материалы `reflect` (≤2), стекло с преломлением/ПВО/Френелем (одна ветка луча); ветвления reflect+refract одновременно нет |",
)
s = rep(
    s,
    "| 23 | DTE (Deep Texture Editor) — граф компонентов | 🟡 | ядро: 5 типов узлов, 7 режимов смешения, ацикличность, RIDGED FIELD; **нет 18 режимов/3 цветов, каналов color/alpha/bump, редактора в GUI** (WP4) |",
    "| 23 | DTE (Deep Texture Editor) — граф компонентов | 🟡 | ядро: 5 типов узлов, **18 режимов смешения** (mix/mul/add/screen/diff/max/min/overlay/softlight/hardlight/dodge/burn/exclusion/subtract/divide/average/negate/reflect), ацикличность, RIDGED FIELD, 16-бит heightmap; **нет цветовых Ramp-палитр, каналов alpha/bump-материалов из DTE, редактора графа в GUI** |",
)
s = rep(
    s,
    "| 24 | Прозрачные / преломляющие материалы | ⬜ | нет (WP4) |",
    "| 24 | Прозрачные / преломляющие материалы | ✅ | `Material.opacity/ior`: Снеллиус (CPU ≡ WGSL `refract`), вход/выход, ПВО, Шлик·sky, `sun_visibility` (стекло не даёт полную тень); тест `glass_object_roundtrip`, GPU `--objects-demo` PASS; приближение: одна ветка (refract ИЛИ reflect), без дисперсии/поглощения |",
)
s = rep(
    s,
    "| 27 | EXR / HDR-вывод | ⬜ | только PNG/PPM 8 бит (WP7) |",
    "| 27 | EXR / HDR-вывод | ✅ | `src/hdr.rs`: OpenEXR (scanline, uncompressed, B/G/R HALF) + PFM (f32); `render_linear`; CLI `--out *.exr/*.pfm` (CPU); тесты f16/EXR/PFM + структурная проверка файла; нет ZIP/PIZ-сжатия и multilayer-RGB-каналов |",
)
s = rep(
    s,
    "| 30 | GUI (окна, панели, слайдеры) | 🟡 | редактор: outliner объектов (sphere/box, +/×, pager), вкладки ФОРМА/МАТЕРИАЛ, 6 пресетов материалов, 8 материальных слайдеров, орбита камеры мышью/зум, CPU/GPU, EN↔RU, RENDER/SAVE PNG/SCENE; нет ввода точных чисел, undo, редактора слоёв рельефа и DTE-графа в GUI |",
    "| 30 | GUI (окна, панели, слайдеры) | 🟡 | редактор: outliner объектов (sphere/box, +/×, pager), вкладки ФОРМА/МАТЕРИАЛ/ОПТИКА, 7 пресетов (вкл. СТЕКЛО), 13 материальных слайдеров (alb R/G/B, шум, bump, spec, gloss, reflect, opacity, ior, emission R/G/B), орбита камеры мышью/зум, CPU/GPU, EN↔RU, RENDER/SAVE PNG/SCENE; нет ввода точных чисел, undo, редактора слоёв рельефа и DTE-графа в GUI |",
)
add = '''

---

## 12. v0.6.0 — WP5: прозрачность/преломление, HDR (EXR/PFM), DTE 18 режимов

**Закрыто 2 узла (24, 27); паритет 10 ✅ / 9 🟡 / 11 ⬜ (63 % затронуто, 33 % сделано).**

### Прозрачность/преломление (узел 24)
- `Material.opacity` (1 — непрозрачный; <1 — стекло) и `Material.ior` (1..3; дефолт 1.5).
- Луч: вход -> `refract(d, n, 1/ior)` (Снеллиус, та же формула WGSL `refract`), внутри сферы/бокса повторное
  пересечение даёт выход -> `refract(…, ior)` наружу; ПВО -> отражение. Глубина прозрачных цепочек ≤3.
- Вклад в цвет: `base·opacity + spec + F·sky(reflect) + behind·(1−opacity)(1−F)`, `F` — Шлик,
  `F0 = ((ior−1)/(ior+1))²`. Блик (Blinn-Phong) НЕ умножается на opacity — иначе стекло выглядело матовым
  (исправлено после первого рендера: шар читался как «серый купол»).
- **`sun_visibility`**: прозрачный объект пропускает `(1−opacity)` (цепочка до 4 пересечений), рельеф и
  непрозрачные блокируют полностью — стеклянный шар больше не отбрасывает полную тень (это и были «лишние»
  изменившиеся пиксели вне шара при `opacity=0`).
- Проверки: `ior=1, opacity=0` — шар невидим с точностью 0.4 % пикселей (следы тумана/глубины);
  `ior=1.5` — линзовое искажение, перевёрнутый фон, блик, френелевский край (кадр `out/wp5-glass-close.png`);
  GPU `--objects-demo` (стеклянный шар в сцене) — mean 0.007/255, 99.986 % ≤2, PASS.

### HDR (узел 27)
- `src/hdr.rs`: EXR (scanline, NO_COMPRESSION, chlist B/G/R HALF, round-to-nearest-even f16) и PFM (f32, LE,
  строки снизу вверх). Размер EXR на 320×180 = **348793 Б** = 8 + header + 8·h + h·(8 + w·6) — сошлось с
  точностью до байта; свой декодер в тестах читает файл обратно; PFM-тело = 320·180·12 Б.
- `render::render_linear` (f32, exposure применён, без тонмаппинга); `render()` = render_linear + ACES/гамма,
  **PNG-регресс байт-в-байт** совпал с v0.5.0.
- HDR-данные не обрезаны: PFM max 2.053, 302 значения > 1 (солнечные блики/вода).
- CLI: `--out file.exr|.pfm` (только CPU; GPU-бэкенд отклоняется с кодом 2).

### DTE: 18 режимов (узел 23, частично)
- `MixMode`: к 7 добавлены overlay, softlight, hardlight, dodge, burn, exclusion, subtract, divide, average,
  negate, reflect; тесты: имена (parse/name round-trip), точные значения 11 новых, границы [0,1] на сетке.
- Осталось для ✅ узла 23: цветовые Ramp-палитры и каналы альфа/bump из DTE, редактор графа в GUI.

### GUI
- Вкладка **ОПТИКА** (ОПАКОВОСТЬ, ПРЕЛОМЛЕНИЕ IOR, ЭМИССИЯ R/G/B), пресет **СТЕКЛО** (7 пресетов, сетка 4+3).
- Вкладки ФОРМА | МАТЕРИАЛ | ОПТИКА — бюджет высоты 540 px сохранён.

### Что осталось до полного паритета (11 ⬜ + 9 🟡)
- ⬜: Terrain Editor (16), Boolean/CSG (17), Metaballs (18), Instancing (19), Lattice (20), Trees (21),
  OBJ/DEM (22), источники света (25), HDRI/IBL (26), анимация (28), `.bry` (29 — сознательно).
- 🟡: Sky Lab (8: пресеты неба/многослойные облака/объёмный туман), вода (9: глубина/каустики), примитивы
  (10: цилиндры/меши), материалы (11: DTE-цвета/текстуры), тени (13: мягкие), волюметрика (14), отражения
  (15: ветвление reflect+refract), DTE (23: цвета/alpha/bump/редактор), GUI (30: ввод чисел/undo/редакторы).
'''
if "## 12. v0.6.0" not in s:
    s = s.rstrip("\n") + add
open(p, "w", encoding="utf-8", newline="\n").write(s)
print("decision ok")

# ───────── README ─────────
p = "README.md"
s = open(p, encoding="utf-8").read()
s = rep(s, "## Что это (v0.5.0)", "## Что это (v0.6.0)")
s = rep(
    s,
    "  - **Материалы и объекты (WP4, сцена v2)**: `Material{albedo, шум, bump, spec, gloss, reflect, emission}`",
    "  - **Материалы и объекты (WP4, сцена v2)**: `Material{albedo, шум, bump, spec, gloss, reflect, emission, opacity, ior}`",
)
s = rep(
    s,
    "    сферы и боксы с поворотом Y**; bump→нормаль (fBm-градиент), блики Блинна-Фонга, отражения до глубины 2, самосвет; JSON **v2** (v1 читается).",
    "    сферы и боксы с поворотом Y**; bump→нормаль (fBm-градиент), блики Блинна-Фонга, отражения до глубины 2, самосвет;\n    **прозрачность/преломление** (Снеллиус, ПВО, Фринель·небо, стекло не даёт полную тень); JSON **v2** (v1 читается).\n  - **HDR-вывод**: `.exr` (OpenEXR scanline, B/G/R HALF) и `.pfm` (f32) через `render_linear`; **DTE: 18 режимов** смешения.",
)
s = rep(
    s,
    "## Паритет с Bryce: 8 ✅ / 9 🟡 / 13 ⬜ из 30 (затронуто 57 %, сделано 27 %)",
    "## Паритет с Bryce: 10 ✅ / 9 🟡 / 11 ⬜ из 30 (затронуто 63 %, сделано 33 %)",
)
s = rep(
    s,
    "Закрыто: fractal terrain, солнце+ambient, AA, PNG/PPM, 64-bit, CLI, **DTE→16-бит heightmap**, **bump→нормаль**.",
    "Закрыто: fractal terrain, солнце+ambient, AA, PNG/PPM, 64-bit, CLI, DTE→16-бит heightmap, bump→нормаль,\n**прозрачность/преломление**, **HDR EXR/PFM**.",
)
s = rep(
    s,
    "Волны: WP0 ✅ · WP0.5 ✅ · WP1 ✅ · WP2 ✅ · WP3-ядро ✅ · **WP4 ✅ (материалы/объекты/редактор; JSON v2)** ·\nдальше **WP4b/WP5**: прозрачность/преломление, цилиндры/меши, DTE-материалы (цветовые Ramp, 18 режимов),\nредактор слоёв рельефа и DTE-графа в GUI, ввод чисел/undo, CSG/metaballs/instancing → WP6 Terrain Editor → WP7 свет/EXR → WP8 анимация.",
    "Волны: WP0 ✅ · WP0.5 ✅ · WP1 ✅ · WP2 ✅ · WP3-ядро ✅ · WP4 ✅ · **WP5 ✅ (стекло, HDR EXR/PFM, DTE 18 режимов, вкладка ОПТИКА)** ·\nдальше **WP6**: Terrain Editor, CSG/boolean, metaballs, instancing, lattice, trees, OBJ/DEM, источники света, HDRI/IBL,\nмягкие тени, объёмный туман, DTE-цвета/альфа/bump + редактор графа, ввод чисел/undo, анимация.",
)
open(p, "w", encoding="utf-8", newline="\n").write(s)
print("readme ok")
