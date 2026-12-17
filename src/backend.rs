//! Контракт бэкендов рендера: CPU (готов) и GPU (веха M1, wgpu compute).
//! Оба за одним трейтом — переключение в CLI (`--backend`) и в GUI без правок рендера.

use crate::camera::Camera;
use crate::render::{self, RenderConfig, Totals};
use crate::scene::Scene;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendStatus {
    /// Работает и проверен прогоном.
    Ready,
    /// Интерфейс зафиксирован, реализация — следующая веха.
    Planned,
}

pub trait RenderBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn status(&self) -> BackendStatus;
    /// RGB8 (w*h*3) + счётчики. Ошибка — человекочитаемая строка.
    fn render(&self, scene: &Scene, cam: &Camera, cfg: &RenderConfig) -> Result<(Vec<u8>, Totals), String>;
}

/// CPU-бэкенд: `render::render` (точный DDA по блокам/ячейкам, потоки-полосы).
pub struct CpuBackend;

impl RenderBackend for CpuBackend {
    fn name(&self) -> &'static str {
        "CPU"
    }
    fn status(&self) -> BackendStatus {
        BackendStatus::Ready
    }
    fn render(&self, scene: &Scene, cam: &Camera, cfg: &RenderConfig) -> Result<(Vec<u8>, Totals), String> {
        Ok(render::render(scene, cam, cfg))
    }
}

/// GPU-бэкенд (wgpu compute): тот же контракт `intersect` (AABB → блоки → ячейки),
/// параллельная первичная трассировка в compute-шейдере. Веха M1.
pub struct GpuBackend;

impl RenderBackend for GpuBackend {
    fn name(&self) -> &'static str {
        "GPU"
    }
    fn status(&self) -> BackendStatus {
        BackendStatus::Planned
    }
    fn render(&self, _scene: &Scene, _cam: &Camera, _cfg: &RenderConfig) -> Result<(Vec<u8>, Totals), String> {
        Err("GPU-бэкенд (wgpu compute) ещё не реализован — веха M1, см. DECISION.md §8".to_string())
    }
}

/// Выбор по имени: "cpu" (по умолчанию) или "gpu".
pub fn by_name(name: &str) -> Box<dyn RenderBackend> {
    match name.to_ascii_lowercase().as_str() {
        "gpu" | "wgpu" => Box::new(GpuBackend),
        _ => Box::new(CpuBackend),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_is_ready_gpu_is_planned_and_errs() {
        let cpu = CpuBackend;
        let gpu = GpuBackend;
        assert_eq!(cpu.status(), BackendStatus::Ready);
        assert_eq!(gpu.status(), BackendStatus::Planned);
        assert!(matches!(by_name("CPU").status(), BackendStatus::Ready));
        assert!(matches!(by_name("gpu").status(), BackendStatus::Planned));
        let scene = crate::scene::SceneParams {
            terrain_n: 16,
            ..Default::default()
        }
        .build();
        let cam = crate::camera::Camera {
            pos: crate::math::V3::new(512.0, 84.0, 1120.0),
            target: crate::math::V3::new(505.0, 30.0, 400.0),
            fov_y_deg: 50.0,
            aspect: 1.0,
        };
        let cfg = RenderConfig {
            w: 32,
            h: 18,
            spp: 1,
            seed: 1,
            threads: 1,
            fog: 0.0,
            exposure: 1.0,
        };
        let err = gpu.render(&scene, &cam, &cfg).unwrap_err();
        assert!(err.contains("M1"), "ошибка GPU должна называть веху: {err}");
        let ok = cpu.render(&scene, &cam, &cfg).unwrap();
        assert_eq!(ok.0.len(), 32 * 18 * 3);
    }
}
