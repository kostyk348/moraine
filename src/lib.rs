//! Moraine — clean-room рендерер процедурного ландшафта.
//!
//! Ядро не зависит ни от одного внешнего крейта. Интерфейс (`moraine-ui`, egui/eframe)
//! и CLI (`moraine`) — отдельные бинарники поверх этой библиотеки.
//!
//! Границы модулей:
//! - `math`, `noise` — примитивы (без знания о сцене);
//! - `terrain::HeightField` — сетка высот, точное пересечение луча, блочный DDA (без знания о свете);
//! - `sky::Sky` — аналитическое небо, облака, ambient (только направление луча);
//! - `scene` — сборка данных: рельеф + небо + примитивы + параметры;
//! - `camera` — pinhole-луч по (u, v);
//! - `render` — CPU ray tracer (первичный луч, тени, отражение воды, туман, тонмаппинг);
//! - `backend` — контракт бэкендов (CPU готов, GPU — веха M1);
//! - `image` — вывод PNG/PPM без зависимостей.

pub mod backend;
pub mod camera;
pub mod anim;
pub mod dte;
pub mod exchange;
pub mod env;
pub mod fx;
pub mod hdr;
pub mod image;
pub mod implicit;
pub mod material;
pub mod math;
pub mod mesh;
pub mod noise;
pub mod render;
pub mod scene;
pub mod scene_doc;
pub mod sky;
pub mod style;
pub mod terrain;
