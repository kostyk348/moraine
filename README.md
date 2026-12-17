# Moraine — clean-room ландшафтный рендерер с GPU и арт-GUI (AGPL-3.0)

**Не порт и не содержит кода/ассетов Bryce.** Решение, конфликты, паритет и волны — в [`DECISION.md`](DECISION.md) (v0.3).

![Moraine Atelier — GPU](docs/ui-gpu.png)

## Что это (v0.3.0)

- **`moraine`** — ядро (Rust, **0 зависимостей**): процедурный рельеф (fBm + ridged, точное пересечение
  луча с билинейной поверхностью, 2-уровневый DDA, арифметика f32 — одна с GPU), небо с облаками, вода
  (Fresnel + отражение), тени, туман, ACES, свой PNG/PPM. CLI `moraine`.
- **`moraine-gpu`** — GPU-бэкенд (WP1): **wgpu 30 compute**, WGSL-порт рендера (`gpu/src/shader.wgsl`);
  приёмка против CPU: средняя разница **0.004/255**, **99.977 %** пикселей ≤ 2/255 на 640×360×8.
  CLI `moraine-gpu --mode compare|gpu|cpu|kinds`.
- **`moraine-ui`** — GUI на egui/eframe 0.37, тема «Moraine Atelier» (ни одного стандартного виджета):
  переключатели **CPU/GPU**, **EN↔RU**, живые слайдеры, пресеты, превью, RENDER и SAVE PNG.

| | |
|---|---|
| ![EN · CPU](docs/ui.png) | ![RU · CPU](docs/ui-ru.png) |

## Сборка и запуск

```bash
cargo test --release -p moraine          # 18/18
cargo test --release -p moraine-gpu --lib # 1/1

cargo build --release -p moraine-ui      # GUI (eframe 0.37; первый билд ~15 мин, потом ~2–6 мин)
./target/release/moraine-ui.exe          # окно; ключи: --gpu  --ru  --help
./target/release/moraine.exe --out frame.png --w 640 --h 360 --spp 8 --terrain 192 --seed 7

# GPU: приёмка CPU↔GPU (код 0 = PASS, 1 = FAIL)
cargo build --release -p moraine-gpu
./target/release/moraine-gpu.exe --mode compare --w 640 --h 360 --spp 8 --terrain 192
```

Опции CLI `moraine`: `--out` `--w` `--h` `--spp` `--terrain` `--seed` `--backend cpu|gpu` `--fog`
`--exposure` `--threads` `--dry` `--help`. GUI: `--gpu` (старт на GPU), `--ru` (русская раскладка).

> Windows-заметки: (1) на Intel UHD / Win 11 дефолтный выбор бэкенда wgpu падал с 139 — на Windows по
> умолчанию ставится `WGPU_BACKEND=dx12` (пользовательский env уважается); (2) компиляция GPU-шейдера
> драйвером занимает 20–46 с **на процесс** (FXC/DXC) — GUI греет wgpu в фоне после старта;
> (3) шрифты Georgia/Consolas/Segoe UI читаются из `C:\Windows\Fonts` в рантайме.

## Замеры (17.12.2026, Intel UHD dx12, 4 потока CPU)

| Прогон | CPU | GPU | Расхождение CPU↔GPU |
|---|---|---|---|
| 640×360 × 8 spp, terrain 192² | 2259 мс | **76.6 мс (29.5×)** | mean 0.004/255 · **99.977 % ≤2** · max 24 |
| 960×540 × 8 spp, terrain 192² | 10668 мс | **186.0 мс (57.4×)** | mean 0.004/255 · **99.978 % ≤2** · max 54 |
| 160×90 × 1 spp, terrain 64² | 34.6 мс | 23.0 мс | mean 0.002/255 · 99.993 % ≤2 · max 5 |
| Kind-карта 160×90 (геометрия, без джиттера) | — | — | **0 / 14400** расхождений |
| GUI GPU, 960×540 × 8 (подпись в окне) | — | **0.12 с** | кадр `out/study-07-960x540spp8.png` |

CLI CPU на 640×360×8 в спокойной системе: 0.85–0.96 с (2.9–3.2 Mray/s); 1280×720×16 — 6.72 с.
Инициализация wgpu: instance 14–43 мс · adapter 0.3–0.7 с · device 0.6–1.1 с · shader+pipeline 21–46 с.

## Паритет с Bryce: 6 ✅ / 10 🟡 / 14 ⬜ из 30 (затронуто 53 %, сделано 20 %)

Волны: **WP0** (ядро+CLI) ✅ · **WP0.5** (GUI-каркас) ✅ · **WP1** (GPU wgpu compute) ✅ ·
далее WP2 `*.moraine.json` v1 → WP3 DTE-ядро → WP4 материалы → WP5 формы/CSG → WP6 Terrain Editor →
WP7 свет/EXR → WP8 анимация и полировка. Детали — `DECISION.md` §6–§7.

## Структура

```
Cargo.toml            workspace: [".", "gpu", "ui"]
src/                  ядро moraine (lib + bin), 0 зависимостей
gpu/                  moraine-gpu: wgpu 30 compute + shader.wgsl + CLI --mode compare|kinds
ui/                   moraine-ui: eframe/egui 0.37, арт-тема, CPU/GPU, EN↔RU
docs/                 frame.png · frame-1280.png · ui.png · ui-gpu.png · ui-ru.png
out/                  кадры и результаты: study-NN-WxHsppS.png, gpu-640.png, gpu-960.png
scripts/              check_png.py · check_shot.py · count_parity.py
DECISION.md           решение v0.3 · CHANGELOG.md
```

## Лицензия

**AGPL-3.0-or-later** (выбор владельца; полный текст — [`LICENSE`](LICENSE)). Зависимости GUI/GPU — MIT/Apache (egui/eframe/wgpu). Шрифты в
репозиторий не входят. Целевой релиз: один `moraine-ui.exe` + папка `out/` рядом; GitHub-релиз — после WP2.
