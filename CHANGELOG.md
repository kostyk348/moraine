# Changelog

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
