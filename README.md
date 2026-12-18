# Moraine — clean-room замена Bryce 3D с GPU и арт-GUI (AGPL-3.0)

**Не порт и не содержит кода/ассетов Bryce.** Решение, конфликты, паритет и волны — в [`DECISION.md`](DECISION.md) (v0.4).

![Moraine Atelier — GPU](docs/ui-gpu.png)

## Что это (v0.4.1)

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
- **`moraine-gpu`** — GPU-бэкенд (WP1): wgpu 30 compute + WGSL-порт рендера; приёмка против CPU-эталона:
  mean **0.004/255**, **99.977 %** пикселей ≤2/255 (640×360×8), ускорение **29.5×**. CLI `--mode compare|gpu|cpu|kinds`.
- **`moraine-ui`** — GUI на egui/eframe 0.37, тема «Moraine Atelier»: **CPU/GPU** (960×540×8: CPU 6.17–8.49 с, GPU 0.36 с),
  **EN↔RU**, слайдеры,
  пресеты DAWN/NOON/DUSK/STORM, живое превью, RENDER, SAVE PNG, **SAVE SCENE** (пишет `scenes/study-NN.moraine.json`);
  стартует из `scenes/start.moraine.json`, если файл рядом.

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
  "version": 1, "name": "study-07",
  "camera": {"pos": [512, 84, 1120], "target": [505, 30, 400], "fov_y_deg": 50},
  "sky": {"sun_az_deg": 128.2, "sun_el_deg": 24.2, "cloud_cover": 0.34, "fog": 0.0003, "ambient": 0.22, "exposure": 1},
  "terrain": {"seed": 7, "n": 192, "sea_level": 14, "water": true},
  "boulders": [{"c": [548, 22, 962], "r": 18, "albedo": [0.42, 0.39, 0.35]}]
}
```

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

## Паритет с Bryce: 7 ✅ / 10 🟡 / 13 ⬜ из 30 (затронуто 57 %, сделано 23 %)

Закрыто: fractal terrain, солнце+ambient, AA, PNG/PPM, 64-bit, CLI, **DTE→16-бит heightmap (регенерация)**.
Каркас: Sky Lab, вода, примитивы-сферы, материалы, bump, тени, туман, отражения, DTE-граф (ядро), GUI.
Не начато: Terrain Editor, boolean/CSG, metaballs, instancing, lattice, trees, OBJ/DEM, прозрачность, источники
света, HDRI, EXR, анимация; `.bry` сознательно нет (замена — свой JSON).

Волны: WP0 ✅ · WP0.5 ✅ · WP1 ✅ · **WP2 ✅** · **WP3-ядро ✅** · дальше **WP4** (материалы + DTE-каналы:
цвета/альфа/bump, 18 режимов, bump→нормаль, spec/reflect, прозрачность, JSON v2 с графом) →
WP5 формы/CSG/metaballs/instancing → WP6 Terrain Editor → WP7 свет/EXR → WP8 анимация/полировка.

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
