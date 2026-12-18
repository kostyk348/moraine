# Changelog

## 0.14.0 — 2026-12-18 (WP13: god rays от солнца; узел 14 → ✅; паритет 23/6/1)

### Ядро (`moraine`)
- **`src/fx.rs`**: `sun_screen(&Camera, sun_dir)` — проекция солнца в экранные (u,v), None за камерой/сбоку;
  `god_rays(w, h, rgb, sun, strength, color)` — радиальные световые лучи (маска luma>0.72 + размытие 3×3,
  14 шагов к источнику, тёплый цвет, `0.085·strength`), детерминировано, O(w·h·14), no-op при 0.
- **`SceneParams.god_rays`** (0..4): JSON `sky.god_rays` (только при >0 — дефолтный кадр и сцены байт-в-байт),
  CLI `--god-rays F` (exit 2 вне 0..4), строгие ошибки.
- Применяется в хосте (CLI/GUI-воркер) после рендера/стиля — одинаково для CPU и GPU; HDR-линейный не трогается.

### GUI
- Чип `ЛУЧИ: 0.0` в кадре (цикл 0 → 0.4 → 0.8 → 1.2), словарь RU/EN ("rays").

### Проверено
- Ядра **84/84** (+3). GPU `--mode compare` PASS. CLI: `--god-rays 9` → «нужно 0..4».
- Демо `scenes/wp13-rays.moraine.json`: lum 151.8 → 157.7, >220 9.5 % → 15.0 %; рендер 1.33 с.

## 0.13.0 — 2026-12-18 (WP12: импорт OBJ-мешей с BVH; паритет 22/7/1)

### Ядро (`moraine`)
- **`src/mesh.rs`**: `Mesh::parse_obj` (`v`/`f`, `v/vt/vn`, отрицательные индексы, веер, ошибки с номерами
  строк), BVH median-split, Möller–Trumbore, `Mesh::hit`, `load_cached` (`Arc`-кэш по пути).
- **OBJ-импорт в сцене**: `Shape::Mesh { file }` → `Shape::MeshData(Arc<Mesh>)` при сборке; `Object::mesh`;
  `hit` в локальном кадре (center+yaw), `bound_r`, `exchange` пропускает меши.
- **JSON**: `{"kind": "mesh", "center": [...], "file": "...", "yaw_deg": ..., "material": ...}`; строгие
  ошибки `objects[i].file: …`; `Shape::Mesh/Csg` и `MeshData` сериализуются/отклоняются корректно.
- **GPU**: отклоняет сцены с `Mesh` (`CSG/metaballs/lattice/mesh … --backend cpu`).
- **GUI**: outliner показывает `МЕШ (OBJ)` + имя файла; ФОРМА для меша — пустая (правится в JSON).

### CI
- Первый прогон CI (v0.12.0): core-tests ubuntu/windows/macos — success, сборка workspace на всех ОС
  прошла, упал только smoke из-за отсутствующего каталога `out/`; исправлено `mkdir -p out` + проверка файла.

### Проверено
- Тесты ядра: **81/81** (+5). GPU `--lib` 2/2; `cargo check -p moraine-ui` чисто.
- Демо `scenes/wp12-mesh.moraine.json` (тор `scenes/models/torus.obj` + сфера): CPU 640×360×8 — 2.75 с,
  lum 127.9, std 45.6, <40 1.0 %, >220 0.4 %; `--mode compare` PASS.
- Паритет: **22 ✅ / 7 🟡 / 1 ⬜** (97 % затронуто, 73 % сделано). Остались 🟡: Sky Lab, вода, DTE-цвета/
  Ramp/alpha/bump+граф, волюметрика, reflect+refract, GUI (ввод чисел/редакторы), 3D-текст (нет движка).

## 0.12.0 — 2026-12-18 (WP11: стилизации кадра, undo/redo, кроссплатформенный CI)

### Ядро (`moraine`)
- **`src/style.rs`**: 7 стилей-постобработок (`none/toon/posterize/noir/blueprint/grain/vignette`),
  `Style::parse/name/key/next`, `apply()` — детерминированная O(w·h) функция от 8-битного RGB.
- JSON-корень `"style"` (round-trip, строгие ошибки), CLI `--style NAME` (exit 2 на неизвестный),
  обработка исключает `.exr/.pfm` (линейный HDR).

### GUI (`moraine-ui`)
- **Undo/redo**: авто-снимки с группировкой по паузе ≥0.4 с, стек 32, Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z,
  тосты ОТМЕНЕНО/ПОВТОРЕНО.
- Чип стиля в кадре (`СТИЛЬ: …`) — клик циклически меняет стиль; воркер применяет стиль к кадру,
  полученному от CPU или GPU.

### CI (`.github/workflows/ci.yml`)
- Матрица ubuntu/windows/macos: тесты ядра и GPU-хоста; сборка 3 крейтов, smoke CLI, упаковка
  zip/tar.gz, upload-artifact; на тегах `v*` — прикрепление архивов к GitHub Release.

### Проверено
- Тесты ядра: **76/76** (+5). CLI: 6 стилей → 6 разных SHA; `style: noir` из сцены сохраняется;
  неизвестный стиль — exit 2; `cargo check -p moraine-ui` без ошибок/предупреждений.

## 0.11.0 — 2026-12-18 (WP10: Lattice/аффинные деформации)

### Ядро (`moraine`)
- **`Lattice` (узел 20 → ✅)**: `Lattice::new([[f32;3];3])` (|det| ≥ 1e-4, обратная матрица);
  `Object.lattice: Option<Lattice>`, `Object::with_lattice`. `p_local = L·(p−c)`: растяжение (сфера→эллипсоид),
  скос (бокс→параллелепипед), наклон колонн. `hit`: луч в локальный кадр (направление нормируется,
  `t_local = s·t_world`), нормаль мира `Lᵀ·n_local`; `normal_at`, `bound_r` учитывают решётку.
- JSON: `"lattice"` (3×3 построчно) у sphere/box/cylinder; строгие ошибки с путями; у tree/csg запрещено.
- GPU: ранний отказ для `CSG/metaballs/lattice` (WGSL не менялся).

### Проверено
- Тесты ядра: **72/72** (+1 scene: эллипсоид/скос/нормали; +1 scene_doc: round-trip + 5 ошибок).
  В отладке поймана и исправлена ошибка преобразования нормали: для `world→local` нужна `Lᵀ`, а не `L⁻ᵀ`;
  также нормировка направления в локальном кадре (иначе сфера даёт ложный промах).
- `scenes/wp10-demo.moraine.json`: CPU 640×360×8 — 3.35 с, кадр в норме (lum 127.7, <40 1.3 %, >220 0.4 %).

### Паритет: 21 ✅ / 8 🟡 / 1 ⬜ (97 % затронуто, 70 % сделано)
Остался один ⬜ — `.bry` (сознательно); 8 🟡 — частично сделанные (Sky Lab, вода, DTE-материалы, волюметрика,
reflect+refract, DTE-граф/Ramp, OBJ-импорт, GUI-части).

## 0.10.0 — 2026-12-18 (WP9: CSG/boolean и Metaballs)

### Ядро (`moraine`)
- **CSG (узел 17 → ✅)**: `BoolOp::{Union, Subtract, Intersect}`, `CsgShape`, `CsgPrim`, `Shape::Csg`, `Object::csg`;
  `src/implicit.rs`: интервалы луча для sphere/box(yaw)/cylinder, операции над интервалами, `csg_hit` с выбором
  границы по SDF и инверсией нормали B у Subtract.
- **Metaballs (узел 18 → ✅)**: `Ball`, `MetaballGroup` (порог Σr²/d²), `Scene/SceneParams.metaballs`;
  `metaball_hit` (охватывающая сфера, Ньютон с ограничением шага, бисекция), нормаль −∇field; шейдинг и тени
  как у объектов (без стекла).
- JSON v2: `kind:"csg"` (a/b — примитивы, вложенный csg запрещён), корневой `metaballs[]`; строгий разбор.
- `render.rs`: `Hit::Metaball`; `sun_visibility` учитывает метаболы (opacity); `exchange`: CSG в OBJ пропускается.

### GPU
- `WgpuBackend::run` до инициализации GPU отклоняет сцены с CSG/metaballs понятной ошибкой (тест `rejects_csg_and_metaballs_before_gpu_init`);
  WGSL не менялся, обычные сцены — как в v0.8.0.

### GUI
- Outliner показывает `CSG · ВЫЧИТАНИЕ/ОБЪЕДИНЕНИЕ/ПЕРЕСЕЧЕНИЕ` (RU/EN); вкладка ФОРМА для CSG пустая (правка в JSON).

### Проверено
- Тесты ядра: **70/70** (+4: implicit CSG/metaballs, scene_doc round-trip/ошибки); `moraine-gpu --lib`: 2/2.
- `scenes/wp9-demo.moraine.json` (3 CSG + 3 метабола): CPU 640×360×8 — 2.75 с, кадр в норме.

## 0.9.0 — 2026-12-18 (WP8: OBJ/DEM-обмен, анимация/таймлайн)

### Ядро (`moraine`)
- **`src/exchange.rs`**: `export_obj(&Scene)` — Wavefront OBJ (рельеф квадами + сфера/бокс/цилиндр/ель;
  `o terrain`, `o obj_i`, `usemtl mat_N`); `dem_asc(&HeightField)` / `parse_dem_asc(&str)` — Esri ASCII grid;
  `DemGrid::sample` (билинейно, NODATA→0), `terrain_from_dem(dem, n, size, scale)`.
- **`src/anim.rs`**: `Key`, `Timeline`, `sample(keys, t)` — дорожки `sun_az_deg/sun_el_deg/exposure/cam_pos/cam_target`
  с кусочно-линейной интерполяцией и крайними значениями; `validate`.
- `SceneParams.{dem, dem_scale}`; `SceneDoc.{dem_path, timeline}`; `SceneDoc::at_time(t) -> SceneDoc`;
  JSON `terrain.dem`/`terrain.dem_scale` и корневой `timeline` (строгий разбор, ошибки с путями).
- `SceneDoc::build` грузит DEM-файл (ошибка → предупреждение, сцена живёт).

### CLI
- `--time SEC` (применяет таймлайн; без таймлайна — exit 2), `--export-obj PATH`, `--export-dem PATH`.

### GUI
- Слайдер **ВРЕМЯ (с)** в левой рейке, когда у сцены есть `timeline`; задания рендера строятся из `doc.at_time(t)`;
  сохранение сцены пишет таймлайн. Стартовая сцена `scenes/start.moraine.json` получила таймлайн 6 с
  (t=0 — STUDY 07, t=6 — закат, экспозиция 1.25, камера выше/ближе).

### Проверено
- Тесты ядра: **66/66** (+2 anim, +2 exchange, +3 scene_doc WP8; было 59).
- `--time 0` на сцене с таймлайном — **байт-в-байт** как дефолтный кадр; `--time 3/6` рендерятся
  (`docs/demo-wp8.png` — закат t=6, 2.4 с на 640×360×8).
- OBJ STUDY 07: 38 047 вершин, 37 728 граней, 1.92 МБ; DEM: 193×193 `.asc` 302 КБ; сцена с `terrain.dem`
  рендерится без предупреждений (max_h 139.5, как у процедурной).

## 0.8.0 — 2026-12-18 (WP7: цилиндр/конус, ель, инстансы, Terrain Editor)

### Ядро (`moraine`)
- **Цилиндр/усечённый конус (узел 10 → ✅)**: `Shape::Cylinder { r0, r1, h }`; `Object::cylinder`; квадратика боковой
  поверхности + крышки, нормали бок/крышки; JSON `kind:"cylinder"`.
- **Ель (узел 21 → ✅)**: `Shape::Tree { h }`, `Object::tree`; при сборке — ствол + 3 конуса (материалы кора/хвоя).
- **Инстансы (узел 19 → ✅)**: `InstancesSpec { count, radius, seed }` (`.with_instances`), JSON `"instances"`;
  разброс детерминированным хэшем в диске, высота по рельефу, yaw-джиттер; предел `MAX_SCENE_OBJECTS = 160`.
- **Terrain Editor (узел 16 → ✅)**: `TerrainEdit::{Raise, Flatten}`; `HeightField::apply_edits` (точечно
  по ячейкам, пересчёт `max_h`/`bmax`); JSON `terrain.edits[]` (≤256).
- scene_doc: `instances` у всех видов объектов, валидация с путями; 59/59 тестов (+3 scene WP7, +2 JSON WP7).

### GPU (WGSL ≡ CPU)
- `cylinder_hit` в WGSL (kind=2; p1.xyz = r0,r1,h), kinds-debug 5 = цилиндр; `--wp7-demo` — цилиндр, конус, ель с
  5 инстансами, камни ×10, right edits (raise+flatten).

### GUI (`moraine-ui`)
- Кнопки в 2 ряда: `+ СФЕРА / + БОКС / + ЦИЛ / + ЕЛЬ` и `+ СВЕТ / × УДАЛИТЬ`; новые объекты ставятся на рельеф (`ground_y`).
- Outliner: ЦИЛИНДР (`r 9→6 · h 26`), ЕЛЬ (`h 30`); вкладка ФОРМА: радиусы низ/верх + высота / высота ели + КОПИИ/РАЗБРОС.
- **Кисть рельефа**: ПКМ-драг по кадру — поднять, Ctrl+ПКМ — опустить (`TerrainEdit::Raise`, r=46, ±6 м, сетка 48²
  + правки), подсказка в углу кадра; орбита камеры осталась на ЛКМ.

### Проверено
- Тесты ядра: **59/59**; default PNG 640×360×8 — байт-в-байт с v0.7.0.
- `scenes/wp7-demo.moraine.json` (35 объектов: 5 елей × 4 + 10 камней + цилиндр + конус + 3 скалы): CPU 640×360×8 — 6.1 с.
- GPU `--wp7-demo` compare (см. отчёт волны).

## 0.7.0 — 2026-12-18 (WP6: источники света, мягкие тени, HDRI/IBL, редактор света)

### Ядро (`moraine`)
- **Источники света (узел 25 → ✅)**: `Light` / `LightKind::{Point, Spot{dir, angle_deg, soft_deg}}`;
  `Scene.lights` ≤32, `SceneParams.lights`; JSON v2 `"lights"` (строгий разбор, ошибки `lights[i].поле`).
  Модель: `att = I/(1+d²/r²)`; конус прожектора ×smoothstep(cos angle, cos(angle−soft), dot(−L,dir));
  диффуз `color·att·n·L·vis`; блик Блинна-Фонга `color·pow(n·h,gloss)·spec·0.25·att·vis`.
- **Мягкие тени солнца (узел 13 → ✅)**: `SceneParams.sun_soft_deg` (0..5) / `Scene.sun_soft_rad`;
  при >0 — 3 луча по диску (центр, ±soft в перпендикулярном базисе) и среднее; 0 — один жёсткий луч.
- `sun_visibility(scene, o, d, max_t, acc)` — ограничение дистанции: тень лампы не перекрывается объектами за лампой.
- **HDRI/IBL (узел 26 → ✅)**: `src/env.rs` `EnvMap` (equirect RGB f32, билинейно, CPU ≡ WGSL);
  `hdr::read_pfm` и `hdr::read_exr` (публичные, с проверками границ); `bg(d)` заменяет небо в фоне/тумане/отражениях;
  `ambient(n) = env(n′)·ambient`; при `env=None` путь прежний (default PNG байт-в-байт).
- `SceneDoc.env_path` — поле `"env"` корня (путь .pfm/.exr), грузится в `SceneDoc::build`.

### GPU (WGSL ≡ CPU)
- Буферы `g_lights` (4 vec4/свет: `[pos,radius] [color,intensity] [dir,kind] [angle,soft,0,0]`),
  `g_env` (equirect RGB f32); uniform 18×vec4: `extra=[light_count,env_w,env_h,has_env]`, `extra2=[sun_soft,0,0,0]`.
- `sun_vis(o,d,max_t)`, `bg`/`ambient`/`env_sample`; **все теневые лучи в одном цикле с одним вызовом `sun_vis`** —
  компиляция шейдера после WP6-оптимизации 90 с (до оптимизации размножение инлайна давало 6м46с).
- Приёмка: default PASS (mean 0.007/255, 99.986 % ≤2); **`--wp6-demo`** (2 лампы + мягкое солнце 0.9° + env 64×32):
  mean **0.011/255**, max 55, ≤2: **99.972 %** → PASS.

### GUI (`moraine-ui`)
- Смешанный outliner: объекты + светильники (ПРОЖЕКТОР/ТОЧЕЧНЫЙ), pager по общему списку; кнопка **`+ СВЕТ`**;
  вкладка **СВЕТ** (ЯРКОСТЬ, РАДИУС, СВЕТ R/G/B, УГОЛ: 0 = ТОЧКА, КРАЙ КОНУСА); при выборе света вкладки ФОРМА/МАТЕРИАЛ/ОПТИКА скрыты.
- Слайдер **МЯГКОСТЬ** солнца (0..2°) в секции 01 СОЛНЦЕ.

### Проверено
- Тесты ядра: **54/54** (+3 env, +3 scene_doc lights/env, +2 hdr readers в составе env; +4 render WP6: лампа, конус, мягкие тени, env).
- Регресс default PNG 640×360×8 — **байт-в-байт** совпал с `docs/frame.png` (sun_soft=0, lights=[], env=None).
- `--wp6-demo` CPU 640×360×8 — 2.8–4.6 с (3 теневых луча солнца + 2 лампы + env).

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

## 0.5.0 — 2026-12-18 (WP4: материалы, объекты сцены, редактор в GUI)

### Ядро (`moraine`)
- **`src/material.rs`**: `Material { albedo, noise_scale, noise_amt, bump, bump_scale, spec, gloss, reflect, emission }`,
  `TerrainMaterials { grass, sand, rock, snow, snow_line, rock_slope, rock_rel }`. Шум альбедо:
  `albedo*(1+amt*(2·fbm(x·s, z·s+y·s/2, 4 окт, seed 77)−1))`; bump: градиент fBm(3 окт, seed 131) центральной
  разностью `e=0.5/s`, нормаль не уходит под горизонт (y≥0.05); пресеты слоёв/камня.
- **`src/scene.rs`**: `Shape::{Sphere{r}, Box{half}}`, `Object { c, shape, yaw_deg, material, mat_idx }`
  (`hit` — сфера/слэб-тест бокса в локальной системе с поворотом yaw; вход снаружи и выход изнутри; `normal_at`);
  `Scene { objects, materials (0..4 — слои рельефа, далее материалы объектов), tmats }`;
  `SceneParams.terrain_materials`; `default_objects()`, `build_with_objects()`.
- **`src/render.rs`**: общая модель `lit_surface` — солнце·тень + полусферический ambient + Блинн-Фонг
  `pow(n·h, gloss)·spec·I·0.25` (только при видимом солнце) + emission; рельеф: 4 материала-слоя, веса
  (алгебра = последовательный lerp), шум альбедо только для слоёв с весом >0.004; bump/spec/gloss/reflect
  смешиваются той же цепочкой; объекты: bump/альбедо/spec/reflect/emission своего материала;
  отражения `reflect>0` до глубины 2; тени и отражения учитывают боксы.
- **`src/scene_doc.rs`**: формат **v2** — `terrain.materials` (4 материала + snow_line/rock_slope/rock_rel),
  `objects[] = {kind:"sphere", center, r, material}` | `{kind:"box", center, size:[hx,hy,hz], yaw_deg, material}`;
  чтение **v1** сохранено (`boulders` → сферы с материалом-камнем; v1+`materials` → ошибка «версии 2»);
  `version` 1..2; строгая валидация (albedo 0..8, noise_amt 0..1, bump 0..4, bump_scale (0..100],
  spec 0..4, gloss 1..512, reflect 0..1, emission 0..16; пути `objects[i].…`, `terrain.materials.grass.…`).
- CLI: `--scene/--save-scene` работают с v2; `objects N` в логе.

### GPU (WGSL ≡ CPU)
- `g_mats` (4 vec4/материал), `g_objs` (3 vec4/объект: `[c, kind]`, `[r|half]`, `[sin,cos,mat_idx,0]`),
  uniform 14→16 vec4 (`tmat0/tmat1` — пороги слоёв); `mat_at/mat_albedo/bump_h/bump_n`, `object_hit`
  (сфера+бокс), `Surf`, `lit_surface`, `shade_terrain/shade_object`, итеративный `trace_all`
  (отражения до глубины 2, туман по слоям, вода как раньше), debug-kinds 0/1/2/3/4.
- `moraine-gpu --objects-demo`: демо-сцена (бокс, золотой шар `reflect 0.55`, лавовый бокс `emission`)
  для приёмки CPU↔GPU новых путей.

### GUI (редактор) — `moraine-ui`
- `MoraineApp.doc: SceneDoc` (камера + параметры + объекты), старт из `scenes/start.moraine.json` (v1/v2).
- **Правая панель «04 ОБЪЕКТЫ»**: список (5 на страницу, `‹ 1/N ›`), выбор строки; `+ СФЕРА`, `+ БОКС`,
  `× УДАЛИТЬ`; вкладки `ФОРМА | МАТЕРИАЛ`: X/Z/Y, радиус (или SX/SY/SZ), поворот Y; пресеты
  КАМЕНЬ/ПЕСОК/МОХ/СНЕГ/ЗОЛОТО/ЛАВА; слайдеры АЛЬБЕДО R/G/B, ШУМ, BUMP, БЛИК, ГЛЯНЕЦ, ОТРАЖЕНИЕ.
- **Орбита камеры**: drag по кадру — вращение вокруг target, колесо — зум (60..2600), двойной клик — сброс STUDY 07;
  камера пишется в `camera` сцены.
- SAVE SCENE пишет документ v2 (камера, материалы, объекты); компактный слайдер (строка 32 px) и ритм
  панелей под экран 1456×764; окно 1420×748 (min 1180×700).
- Исправлено: коллизия имён `Shape` (egui) → `ObjShape` (moraine).

### Проверено
- Тесты ядра: **37/37** (+6: material×3, scene box/yaw/материалы×2, scene_doc v2/v1-совместимость).
- GPU-приёмка (CPU↔GPU): default 160×90×1 — mean 0.007/255, 99.986 % ≤2, PASS;
  `--objects-demo` (бокс+золото-отражение+эмиссия) — mean 0.007/255, 99.986 % ≤2, PASS.
- Кадр 640×360×8: lum 127.9 / std 45.6 / sat 38.5 % — визуально совпадает с v0.4.1 (материалы дали
  шум-альбедо по слоям и bump-нормали); CPU 6217.9 мс (2.84 Mray; было 1.30 с — плата за шум материалов,
  см. DECISION §11).
- Сцена `scenes/study-07.moraine.json` перегенерирована в v2 (round-trip тесты).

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
