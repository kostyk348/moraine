# Moraine — clean-room замена Bryce 3D с GPU и арт-GUI (AGPL-3.0)

**Не порт и не содержит кода/ассетов Bryce.** Решение, конфликты, паритет и волны — в [`DECISION.md`](DECISION.md) (v0.4).

![Moraine Atelier — GPU](docs/ui-gpu.png)

## Что это (v0.14.0)

- **`moraine`** — ядро (Rust, **0 зависимостей**): процедурный рельеф (fBm + ridged, точное пересечение луча
  с билинейной поверхностью, 2-уровневый DDA, f32), небо с облаками, вода (Fresnel + отражение), тени, туман,
  ACES, свой PNG/PPM.
  - **Арт-проход v0.4.1**: низкое тёплое солнце сзади-слева (az 140°, el 13°, 3.1), глубокое синее небо
    с тёплой полосой у горизонта, облака с контрастом света/тени, снег на пиках (амплитуда рельефа 225,
    max_h 139.5), тёмные прибрежные скалы (r 10/5.5/4.2, albedo ≈0.10–0.12) вместо кремовых сфер у объектива,
    узкое гало солнца. Кадр 640×360×8: **lum 128, std 45.5, sat 38.5 %** (было 20.7 %), тёмных `<45` — 5.4 %.
  - **Сцены `*.moraine.json` v1** (WP2): камера, небо, рельеф, валуны; мини-JSON без зависимостей, строгая
    схема с путями ошибок; CLI `--scene/--save-scene`.
  - **DTE-ядро** (WP3): граф скалярных полей — Noise (fBm/ridged), Ramp, Blend (7 режимов), Warp, Const;
    ацикличность; **16-битная карта высот** с регенерацией в любом разрешении; CLI `--dte-terrain`.
  - **Материалы и объекты (WP4, сцена v2)**: `Material{albedo, шум, bump, spec, gloss, reflect, emission, opacity, ior}`
    на 4 слоях рельефа (трава/песок/скала/снег + пороги) и на каждом объекте; **сферы и боксы с поворотом Y**;
    bump→нормаль (fBm-градиент), блики Блинна-Фонга, отражения до глубины 2, самосвет; JSON **v2** (v1 читается).
  - **Стекло (WP5, узел 24)**: `opacity`/`ior` — преломление по Снеллиусу (вход/выход, ПВО), Шлик·небо,
    прозрачные тени (`sun_visibility`); вкладка **ОПТИКА** и пресет **СТЕКЛО** в редакторе.
  - **HDR-вывод (узел 27)**: `.exr` (OpenEXR scanline, каналы B/G/R HALF, свой писатель) и `.pfm` (f32) из
    `render_linear` (без тонмаппинга); **DTE — 18 режимов смешения**.
  - **Свет (WP6, узлы 13/25/26)**: `lights[]` до 32 (точечные и прожекторные, затухание, конус, тени и блики);
    **мягкие тени солнца** (`sky.sun_soft_deg`>0 — 3 луча по диску); **HDRI/IBL** — equirect `.pfm/.exr` (`env` в сцене:
    фон/туман/ambient/отражения). В редакторе: `+ СВЕТ`, вкладка СВЕТ, слайдер МЯГКОСТЬ.
  - **Примитивы и сцена (WP7, узлы 10/16/19/21)**: **цилиндр/усечённый конус** (+ЦИЛ), **ель** (ствол+3 конуса,
    +ЕЛЬ), **инстансы** (`instances` у объекта, слайдеры КОПИИ/РАЗБРОС), **Terrain Editor** — правки `raise/flatten`
    (`terrain.edits`) и **кисть рельефа** (ПКМ по кадру — поднять, Ctrl+ПКМ — опустить). CPU ≡ WGSL.
  - **Обмен и анимация (WP8, узлы 22/28)**: экспорт **OBJ** (`--export-obj`), импорт/экспорт **DEM** Esri ASCII
    (`terrain.dem`, `--export-dem`); **таймлайн** `timeline` (солнце/экспозиция/камера, `--time SEC`, слайдер ВРЕМЯ в GUI).
  - **Неявные объекты (WP9, узлы 17/18)**: **CSG** `kind:"csg"` (`union/subtract/intersect` двух примитивов
    sphere/box/cylinder) и **metaballs** (`metaballs[]`: шары + порог Σr²/d² + материал) — CPU-путь;
    GPU-бэкенд такие сцены отклоняет понятной ошибкой.
  - **Стилизации кадра (WP11)**: `--style toon|posterize|noir|blueprint|grain|vignette` или `"style"` в сцене;
    чип СТИЛЬ в GUI; в редакторе — **undo/redo** (Ctrl+Z / Ctrl+Y).
  - **Кроссплатформенный CI**: `.github/workflows/ci.yml` — тесты и сборка под Linux/Windows/macOS,
    архивы `moraine-<os>-*` в артефактах и в релизе по тегу `v*`.
  - **Световые лучи от солнца (WP13, узел 14 → ✅)**: `--god-rays F` / `sky.god_rays` (0..4) / чип `ЛУЧИ` в GUI;
    экранная пост-функция (потому идентична для CPU и GPU), демо `scenes/wp13-rays.moraine.json`.
  - **Импорт OBJ-мешей (WP12, узел 22 → ✅)**: `{"kind":"mesh", "file":"scenes/models/torus.obj", …}` —
    BVH + Möller–Trumbore, кэш `Arc<Mesh>`, CPU-путь (GPU отклоняет); демо `scenes/wp12-mesh.moraine.json`.
  - **Lattice-деформации (WP10, узел 20)**: `"lattice": [[..],[..],[..]]` у sphere/box/cylinder —
    аффинное растяжение/скос/наклон (`p_local = L·(p−c)`, нормаль `Lᵀ·n`); CPU-путь, GPU отклоняет.
- **`moraine-gpu`** — GPU-бэкенд (WP1): wgpu 30 compute + WGSL-порт рендера; приёмка против CPU-эталона:
  mean **0.004/255**, **99.977 %** пикселей ≤2/255 (640×360×8), ускорение **29.5×**. CLI `--mode compare|gpu|cpu|kinds`.
- **`moraine-ui`** — **редактор** на egui/eframe 0.37, тема «Moraine Atelier»: **CPU/GPU**, **EN↔RU**;
  левая рейка — солнце/воздух/земля + 4 пресета погоды; **правая панель «04 ОБЪЕКТЫ»** — список объектов,
  `+ СФЕРА`/`+ БОКС`/`× УДАЛИТЬ`, вкладки **ФОРМА** (X/Z/Y, радиус|SX/SY/SZ, поворот Y) и **МАТЕРИАЛ**
  (6 пресетов: КАМЕНЬ/ПЕСОК/МОХ/СНЕГ/ЗОЛОТО/ЛАВА; АЛЬБЕДО R/G/B, ШУМ, BUMP, БЛИК, ГЛЯНЕЦ, ОТРАЖЕНИЕ);
  **орбита камеры** мышью (drag вокруг target, колесо — зум, двойной клик — сброс); RENDER, SAVE PNG, SAVE SCENE (v2);
  стартует из `scenes/start.moraine.json`.

| | |
|---|---|
| ![EN · CPU](docs/ui.png) | ![RU · CPU](docs/ui-ru.png) |

## Сборка и запуск

```bash
cargo test --release -p moraine            # 31/31 (ядро + DTE + JSON-сцены)
cargo test --release -p moraine-gpu --lib  # 1/1

cargo build --release -p moraine           # CLI
./target/release/moraine.exe --out frame.png --w 640 --h 360 --spp 8 --terrain 192 --seed 7
./target/release/moraine.exe --scene scenes/study-07.moraine.json --out frame.png --w 640 --h 360 --spp 8
./target/release/moraine.exe --dte-terrain --out dte.png --w 640 --h 360 --spp 8   # рельеф из DTE-графа
./target/release/moraine.exe --save-scene my.moraine.json --out x.png --w 64 --h 36 --spp 1

cargo build --release -p moraine-gpu       # GPU-бэкенд + приёмка
./target/release/moraine-gpu.exe --mode compare --w 640 --h 360 --spp 8 --terrain 192   # 0 = PASS

cargo build --release -p moraine-ui        # GUI (eframe 0.37; первый билд ~15 мин)
./target/release/moraine-ui.exe            # ключи: --gpu  --ru  --help
```

Сцена `*.moraine.json` v1:

```json
{
  "version": 2, "name": "study-07",
  "camera": {"pos": [512, 84, 1120], "target": [505, 30, 400], "fov_y_deg": 50},
  "sky": {"sun_az_deg": 140, "sun_el_deg": 13, "cloud_cover": 0.38, "fog": 0.00025, "ambient": 0.18, "exposure": 1},
  "terrain": {"seed": 7, "n": 192, "sea_level": 14, "water": true,
    "materials": {"snow_line": [0.68, 0.86], "rock_slope": [0.22, 0.5], "rock_rel": [0.45, 0.8],
      "grass": {"albedo": [0.09, 0.2, 0.05], "noise_scale": 0.013, "noise_amt": 0.28, "bump": 0.35, "bump_scale": 0.09, "spec": 0, "gloss": 24, "reflect": 0, "emission": [0, 0, 0]}}},
  "objects": [
    {"kind": "sphere", "center": [408, 19, 896], "r": 10, "material": {"albedo": [0.12, 0.11, 0.1], "...": "..."}},
    {"kind": "box", "center": [480, 20, 900], "size": [12, 9, 8], "yaw_deg": 25, "material": {"albedo": [0.35, 0.33, 0.3], "reflect": 0.55}}
  ]
}
```
v1 (`boulders: [{c, r, albedo}]`) по-прежнему читается; запись всегда v2.

Порядок CLI: `--scene` загружает документ → явные флаги (`--seed --terrain --fog --exposure --dry --dte-terrain`)
накладываются сверху → `--save-scene` пишет итог. Ошибки сцены — код возврата 2 с путём до поля.

## Замеры (17.12.2026, Intel UHD dx12, 4 потока CPU)

| Прогон | CPU | GPU | Расхождение CPU↔GPU |
|---|---|---|---|
| 640×360 × 8 spp, terrain 192² | ~0.9–2.3 с (нагрузка) | **76.6 мс (29.5×)** | mean 0.004/255 · 99.977 % ≤2 · max 24 |
| 960×540 × 8 spp, terrain 192² | 10.7 с (в том же прогоне) | **186.0 мс (57.4×)** | mean 0.004/255 · 99.978 % ≤2 · max 54 |
| 160×90 × 1 spp, terrain 64² | 34.6 мс | 23.0 мс | mean 0.002/255 · 99.993 % ≤2 |
| Kind-карта (геометрия) | — | — | 0 / 14400 расхождений |
| CLI 640×360×8 (v0.4.1) | 1.30 с (≈2.1 Mray/s) | — | сцена == дефолт: **byte-identical** |
| CLI 1280×720×16 (v0.4.1) | 26.7 с, 22.49 Mray, 0.84 Mray/s | — | `docs/frame-1280.png` |
| GPU-приёмка после арт-прохода, 160×90×1, t64 | 71.9 мс | 239.3 мс | mean 0.007/255 · **99.986 % ≤2** · max 65 → PASS |
| `--dte-terrain` 640×360×8 | 6.26 с, max_h 139.4 | — | DTE-кадр темнее: 39 % пикселей <40 (зубчатый ridged-рельеф без island-falloff; см. DECISION §10) |

DTE-регенерация: 64² vs 256² — 65×65 общих вершин **равны точно** (q = u16, h = h_min + q/65535·(h_max−h_min)).

## Паритет с Bryce: 23 ✅ / 6 🟡 / 1 ⬜ из 30 (затронуто 97 %, сделано 77 %)

Закрыто: fractal terrain, солнце+ambient, AA, PNG/PPM, 64-bit, CLI, DTE→16-бит heightmap, bump→нормаль,
прозрачность/преломление (стекло), HDR EXR/PFM, **мягкие тени**, **источники света (point/spot)**, **HDRI/IBL (env-карты)**.
Каркас: Sky Lab, вода, примитивы (сфера+бокс), материалы (v2 + glass: 13 параметров), тени (жёсткие),
туман, отражения (вода+материалы+стекло), DTE-граф (18 режимов), GUI-редактор (ФОРМА/МАТЕРИАЛ/ОПТИКА),
орбита камеры.
Не начато: Terrain Editor, boolean/CSG, metaballs, instancing, lattice, trees, OBJ/DEM, источники света,
HDRI/IBL, мягкие тени, объёмный туман, анимация; `.bry` сознательно нет (замена — свой JSON).

Волны: WP0 ✅ · WP0.5 ✅ · WP1 ✅ · WP2 ✅ · WP3-ядро ✅ · WP4 ✅ · WP5 ✅ · WP6 ✅ · WP7 ✅ · **WP8 ✅ (OBJ/DEM-обмен, анимация/таймлайн)** ·
**WP9 ✅ (CSG/boolean, metaballs)** · **WP10 ✅ (Lattice/деформации)** · дальше — добор 8 🟡 (Sky Lab, вода,
волюметрика, DTE-цвета/bump/граф, OBJ-импорт, ввод чисел/undo, редактор env/слоёв). Сознательно нет: `.bry`.

**Чем уже лучше Bryce (измеримо):** 64-bit native (Bryce 7 — 32-bit, стоп с 2018) · GPU-бэкенд с
автоприёмкой ≤2/255·99 % · открытый JSON вместо закрытого Axiom · 31 автотест · ядро без зависимостей ·
AGPL-3.0 · RU/EN GUI. **Чего ещё нет** — см. паритет 7/30: богатство DTE, boolean, trees, анимация.

## Структура

```
Cargo.toml            workspace: [".", "gpu", "ui"]
src/                  ядро moraine (lib + bin), 0 зависимостей
  dte.rs              DTE-ядро: DteGraph (5 типов узлов, 7 режимов), 16-бит heightfield, ridged_field
  scene_doc.rs        *.moraine.json v1: мини-JSON, схема, SceneDoc::{to_json,from_json,build}
  terrain.rs sky.rs scene.rs camera.rs render.rs backend.rs image.rs noise.rs math.rs main.rs
gpu/                  moraine-gpu: wgpu 30 compute + shader.wgsl + --mode compare|kinds
ui/                   moraine-ui: eframe/egui 0.37, арт-тема, CPU/GPU, EN↔RU, SAVE SCENE
scenes/               study-07.moraine.json · start.moraine.json
docs/                 frame.png · frame-1280.png · ui.png · ui-gpu.png · ui-ru.png · ui-v04.png
out/                  результаты прогонов: study-*.png, dte-640.png, gpu-*.png
scripts/              check_png.py · check_shot.py · count_parity.py
DECISION.md           решение v0.4 · CHANGELOG.md · LICENSE (AGPL-3.0)
```

## Лицензия

**AGPL-3.0-or-later** (полный текст — [`LICENSE`](LICENSE)). Зависимости GUI/GPU — MIT/Apache
(egui/eframe/wgpu). Шрифты в репозиторий не входят (читаются из `C:\Windows\Fonts` в рантайме; фолбэк — egui).
