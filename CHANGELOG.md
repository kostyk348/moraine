# Changelog

## 0.4.1 — 2026-12-17 (арт-проход: свет, палитра, скалы вместо «яиц»)

Диагноз: кадр был блёклым (lum std 44–48, sat 20 %, 0 тёмных пикселей <45): солнце за спиной камеры
(фронтальный свет), широкое гало `sd^4·0.05 + sd^24·0.16` заливало полнеба белым, валуны — светло-кремовые
сферы у объектива на переднем плане, светлые альбедо, ambient 0.22.

### Изменено (CPU `sky.rs`/`render.rs`/`scene.rs` == GPU `shader.wgsl`)
- Свет: `sun_az_deg 140`, `sun_el_deg 13`, `sun_intensity 3.1`, `sun_color (1.0, 0.68, 0.40)`, `ambient 0.18`,
  `exposure 1.0`, `fog 0.00025`, `cloud_cover 0.38`.
- Небо: зенит `(0.006, 0.020, 0.10)`, горизонт `(0.20, 0.32, 0.52)`, градиент `pow(y, 0.55)`; тёплая полоса
  у горизонта на стороне солнца (`warm = (1−y)^5·(0.30+0.70·sd)`, ×0.32); гало сужено
  (`sd^180·0.60 + sd^90·0.45 + sd^18·0.08`); облака с контрастом свет/тень (`lit 0.25+0.95·sd`,
  `shade 0.42+0.95·(n−edge)`, `0.35·horizon + 0.65·sun·lit`).
- Материалы: rock `(0.17, 0.145, 0.12)`, grass `(0.09, 0.20, 0.05)`, sand `(0.45, 0.37, 0.25)`,
  snow `(0.86, 0.88, 0.93)` с линии `rel 0.68..0.86`, deep water `(0.004, 0.020, 0.032)`.
- Рельеф: амплитуда 170 → 225 (max_h 102.5 → 139.5), снег на пиках.
- Примитивы: три тёмные прибрежные скалы (r 10/5.5/4.2, albedo ≈0.10–0.12, у южного берега слева)
  вместо трёх кремовых сфер перед камерой.
- GUI-слайдеры (сброс двойным кликом) под новые дефолты; JSON-схема v1 без изменений.

### Проверено
- Метрики кадра 640×360×8: `lum 128.0`, `std 45.5`, **`sat 38.5 %`** (было 20.7 %), тёмных `<45` — 5.4 %,
  >220 — 0.4 %; небо `sat 35 %`, рельеф `sat 41 %`, вода `sat 47.5 %`.
- 31/31 тестов; GPU-приёмка и GUI — см. отчёт сессии.

## 0.4.0 — 2026-12-17 (WP2: сцены *.moraine.json v1; WP3-ядро: DTE → 16-бит карта высот)

### Добавлено
- **`src/scene_doc.rs`** — свой формат сцены `*.moraine.json` v1 без зависимостей:
  мини-JSON (парсер с позициями ошибок, писатель с экранированием, BOM/UTF-8), строгая схема
  (`version, name, camera{pos,target,fov_y_deg}, sky{...}, terrain{seed,n,sea_level,water}, boulders[...]`),
  `SceneDoc::{from_params, to_json, from_json, build(aspect)}`, неизвестные поля и дубликаты — ошибка.
- CLI: `--scene PATH` (камера + параметры + примитивы), `--save-scene PATH`, `--dte-terrain`;
  явные флаги накладываются поверх сцены. Ошибки сцены — exit 2 с путём (`--scene nope` / `version 9`).
- **`src/dte.rs`** — ядро Deep Texture Editor: `DteGraph` (ацикличен: ссылки только назад, ≤64 узлов,
  глубина ≤32), 5 типов узлов (`Noise` fBm/ridged, `Ramp`, `Blend`, `Warp`, `Const`), 7 режимов смешения
  (`mix, mul, add, screen, diff, max, min`), канонический граф `ridged_field(seed)`,
  `heightfield(g, out, n, size, h_min, h_max)` — 16-битная карта (q = round(v·65535)) с регенерацией
  в любом разрешении. `SceneParams.terrain_dte: Option<DteGraph>`; `Scene::{build_with_boulders, build}`,
  `SceneParams::default_boulders()`.
- GUI: строка **SAVE SCENE / СОХРАНИТЬ СЦЕНУ → scenes/study-NN.moraine.json** в рейке (клик пишет сцену);
  старт читает `scenes/start.moraine.json`, если лежит рядом.
- Фикстуры: `scenes/study-07.moraine.json`, `scenes/start.moraine.json`; кадр `out/dte-640.png`.
- Тесты: +6 DTE + 7 JSON-сцены → **31/31**.

### Проверено
- `moraine --scene scenes/study-07.moraine.json` → кадр **байт-в-байт** равен дефолтному (`cmp` OK).
- Round-trip `--save-scene` (seed 42) → перечитывается; 13 кейсов ошибок схемы.
- DTE: 64² vs 256² — 65×65 общих вершин равны точно; значения на сетке q/65535 (тест).
- `--dte-terrain --seed 7`: max_h 139.4, рендер 640×360×8 = 1697.0 мс; кадр mean 102.2 / std 51.2,
  70.0 % сэмплов отличаются от встроенного рельефа.
- CLI 640×360×8: 914.8 мс (2.99 Mray/s).

### Не проверено
- Клик по SAVE SCENE мышью (код/скриншот `docs/ui-v04.png`), DTE в JSON (v1 намеренно без него — WP4),
  GPU с DTE-рельефом, DTE на 4096², Linux.

## 0.3.0 — 2026-12-17 (WP1: GPU wgpu compute + RU/EN)
- Крейт `gpu/` (`moraine-gpu`): wgpu 30 compute, WGSL-порт `render.rs`, `--mode compare|cpu|gpu|kinds`;
  приёмка CPU↔GPU: mean 0.004/255, 99.977 % ≤2 (640×360×8), 29.5×; 960×540×8 — 57.4×, 99.978 %.
- GUI: переключатели CPU|GPU и EN↔RU, фоновый прогрев wgpu, флаги `--gpu`, `--ru`.
- Исправлено: CPU-DDA переведён на f32 (общая численная дорога с GPU); `seed = u32(...)` вместо bitcast в шейдере.
- Репозиторий опубликован: https://github.com/kostyk348/moraine (public, AGPL-3.0, LICENSE).

## 0.2.0 — 2026-12-17
- Ответы владельца: чёрный ящик; полноценная замена; GUI egui «арт-проект»; AGPL-3.0; `.bry` не надо; CPU+GPU.
- `backend::RenderBackend` (CPU Ready / GPU Planned), `SceneParams` + `build()`, крейт `ui/` (арт-тема,
  слайдеры, пресеты, превью, SAVE), вынос ядра в lib, `scripts/check_shot.py`, dx12 по умолчанию.
- 18/18 тестов; паритет 6 ✅ / 10 🟡 / 14 ⬜ из 30.

## 0.1.0 — 2026-12-17
- Первый скелет: CPU ray tracer, свой PNG/PPM, CLI. 15 тестов. DECISION.md v0.1 (6 ✅ / 9 🟡 / 15 ⬜).
