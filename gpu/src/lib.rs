//! Moraine GPU-бэкенд (WP1): wgpu 30 compute, WGSL-порт `moraine::render`.
//! Контракт — `moraine::backend::RenderBackend` (name "GPU", status Ready).
//!
//! Устройство: один compute-шейдер (`shader.wgsl`), по одному invocation на пиксель;
//! входы — heights/bmax/spheres/uniform в storage/uniform-буферах, выход — `array<u32>` (0x00RRGGBB).
//! CPU-бэкенд остаётся эталоном: приёмка WP1 — ≤ 2/255 средней разницы на ≥ 99 % пикселей.

use std::future::Future;
use std::pin::pin;
use std::sync::OnceLock;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use moraine::backend::{BackendStatus, RenderBackend};
use moraine::camera::Camera;
use moraine::math::V3;
use moraine::render::{RenderConfig, Totals};
use moraine::scene::Scene;

const SHADER: &str = include_str!("shader.wgsl");
const UNIFORM_BYTES: usize = 18 * 16;
const WG: u32 = 64;

// ── минимальный block_on: wgpu-фьючи на нативе резолвятся на месте ──
const NOOP_VTABLE: RawWakerVTable = RawWakerVTable::new(
    |_| RawWaker::new(std::ptr::null(), &NOOP_VTABLE),
    |_| {},
    |_| {},
    |_| {},
);

fn block_on<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &NOOP_VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

struct GpuCtx {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bind_layout: wgpu::BindGroupLayout,
    adapter: String,
    init_ms: f64,
}

fn ctx() -> Result<&'static GpuCtx, String> {
    static CTX: OnceLock<Result<GpuCtx, String>> = OnceLock::new();
    CTX.get_or_init(init).as_ref().map_err(|e| e.clone())
}

fn init() -> Result<GpuCtx, String> {
    let dbg = std::env::var_os("MORAINE_GPU_DEBUG").is_some();
    let t0 = std::time::Instant::now();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    if dbg { eprintln!("[gpu-init] instance: {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0); }
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .map_err(|e| format!("GPU: адаптер не найден ({e})"))?;
    let info = adapter.get_info();
    if dbg { eprintln!("[gpu-init] adapter: {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0); }
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("moraine-gpu"),
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        memory_hints: wgpu::MemoryHints::Performance,
        ..Default::default()
    }))
    .map_err(|e| format!("GPU: устройство не создано ({e})"))?;

    if dbg { eprintln!("[gpu-init] device: {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0); }
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("moraine.wgsl"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("moraine-trace"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    if let Some(err) = block_on(scope.pop()) {
        return Err(format!("GPU: ошибка валидации шейдера/пайплайна: {err}"));
    }
    let bind_layout = pipeline.get_bind_group_layout(0);
    if dbg { eprintln!("[gpu-init] shader+pipeline: {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0); }
    let init_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(GpuCtx {
        device,
        queue,
        pipeline,
        bind_layout,
        adapter: format!("{} ({:?})", info.name, info.backend),
        init_ms,
    })
}

/// Прогрев/диагностика: инициализирует устройство и возвращает строку «адаптер (бэкенд), init N мс».
pub fn probe() -> Result<String, String> {
    let c = ctx()?;
    Ok(format!("{} — init {:.0} мс", c.adapter, c.init_ms))
}

/// Устройство уже инициализировано (для CLI: не спамить временем инициализации).
pub fn init_ms() -> f64 {
    ctx().map(|c| c.init_ms).unwrap_or(0.0)
}

fn put4(u: &mut [u8], slot: usize, v: [f32; 4]) {
    for (i, x) in v.iter().enumerate() {
        u[slot * 16 + i * 4..slot * 16 + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}

fn as_bytes(v: &[f32]) -> &[u8] {
    // f32: без padding, выравнивание 4; len*4 байт — корректный взгляд.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4) }
}

/// GPU-бэкенд: статус Ready (WP1). Первый вызов инициализирует wgpu (дорого), далее — кэш.
pub struct WgpuBackend;

impl WgpuBackend {
    /// Диагностический рендер: в R-канале — тип поверхности (0 небо, 1 рельеф, 2 сфера, 3 вода),
    /// без джиттера и шейдинга. Сравнивается с `classify_cpu`.
    pub fn render_kinds(&self, scene: &Scene, cam: &Camera, w: usize, h: usize) -> Result<Vec<u8>, String> {
        let cfg = RenderConfig {
            w,
            h,
            spp: 1,
            seed: 0,
            threads: 1,
            fog: 0.0,
            exposure: 1.0,
        };
        self.run(scene, cam, &cfg, true).map(|(rgb, _)| rgb)
    }

    fn run(
        &self,
        scene: &Scene,
        cam: &Camera,
        cfg: &RenderConfig,
        debug_kinds: bool,
    ) -> Result<(Vec<u8>, Totals), String> {
        if !scene.metaballs.is_empty()
            || scene
                .objects
                .iter()
                .any(|o| {
                    matches!(
                        o.shape,
                        moraine::scene::Shape::Csg { .. }
                            | moraine::scene::Shape::Mesh { .. }
                            | moraine::scene::Shape::MeshData(_)
                    ) || o.lattice.is_some()
                })
        {
            return Err(
                "GPU-бэкенд: в сцене есть CSG/metaballs/lattice/mesh — они реализованы только в CPU-пути (--backend cpu)"
                    .into(),
            );
        }
        let c = ctx()?;
        let (w, h) = (cfg.w, cfg.h);
        if w == 0 || h == 0 {
            return Err("GPU: пустой кадр".into());
        }

        // ── uniform 18×vec4 = 288 байт (раскладка — shader.wgsl::Params) ──
        let t = &scene.terrain;
        let sky = &scene.sky;
        let sun = sky.sun_dir;
        let water_y = scene.water_y.unwrap_or(1e30);
        let fwd = (cam.target - cam.pos).norm();
        let right = fwd.cross(V3::new(0.0, 1.0, 0.0)).norm();
        let up = right.cross(fwd);
        let half_h = (cam.fov_y_deg.to_radians() * 0.5).tan();
        let mut u = [0u8; UNIFORM_BYTES];
        put4(&mut u, 0, [t.size, t.cell, 1.0 / t.cell, t.n as f32]);
        put4(&mut u, 1, [t.block as f32, t.bn as f32, t.max_h, water_y]);
        put4(&mut u, 2, [sun.x, sun.y, sun.z, sky.sun_intensity]);
        put4(&mut u, 3, [sky.sun_color.x, sky.sun_color.y, sky.sun_color.z, sky.ambient]);
        put4(&mut u, 4, [sky.zenith.x, sky.zenith.y, sky.zenith.z, sky.cloud_cover]);
        put4(&mut u, 5, [sky.horizon.x, sky.horizon.y, sky.horizon.z, sky.cloud_alt]);
        put4(&mut u, 6, [sky.ground.x, sky.ground.y, sky.ground.z, sky.cloud_drift]);
        put4(&mut u, 7, [cfg.fog, cfg.exposure, scene.objects.len() as f32, if debug_kinds { 1.0 } else { 0.0 }]);
        put4(&mut u, 8, [cam.pos.x, cam.pos.y, cam.pos.z, 0.0]);
        put4(&mut u, 9, [fwd.x, fwd.y, fwd.z, cam.aspect]);
        put4(&mut u, 10, [right.x, right.y, right.z, half_h]);
        put4(&mut u, 11, [up.x, up.y, up.z, 0.0]);
        put4(&mut u, 12, [w as f32, h as f32, cfg.spp as f32, cfg.seed as f32]);
        u[13 * 16..13 * 16 + 4].copy_from_slice(&sky.cloud_seed.to_le_bytes());
        let tm = &scene.tmats;
        put4(&mut u, 14, [tm.snow_lo, tm.snow_hi, tm.rock_slope_lo, tm.rock_slope_hi]);
        put4(&mut u, 15, [tm.rock_rel_lo, tm.rock_rel_hi, 0.0, 0.0]);
        let (env_w, env_h, has_env) = match &scene.env {
            Some(e) => (e.w as f32, e.h as f32, 1.0f32),
            None => (0.0, 0.0, 0.0),
        };
        put4(&mut u, 16, [scene.lights.len() as f32, env_w, env_h, has_env]);
        put4(&mut u, 17, [scene.sun_soft_rad, 0.0, 0.0, 0.0]);

        // ── источники света: 4 vec4 на свет (WP6) ──
        let mut lights: Vec<f32> = Vec::with_capacity(scene.lights.len() * 16 + 16);
        for l in &scene.lights {
            lights.extend_from_slice(&[l.pos.x, l.pos.y, l.pos.z, l.radius]);
            lights.extend_from_slice(&[l.color.x, l.color.y, l.color.z, l.intensity]);
            match l.kind {
                moraine::scene::LightKind::Point => {
                    lights.extend_from_slice(&[0.0, 0.0, 0.0, 0.0]);
                    lights.extend_from_slice(&[0.0, 0.0, 0.0, 0.0]);
                }
                moraine::scene::LightKind::Spot { dir, angle_deg, soft_deg } => {
                    lights.extend_from_slice(&[dir.x, dir.y, dir.z, 1.0]);
                    lights.extend_from_slice(&[angle_deg, soft_deg, 0.0, 0.0]);
                }
            }
        }
        if lights.is_empty() {
            lights.extend_from_slice(&[0.0; 16]);
        }
        // ── env-карта: equirect RGB f32 (WP6) ──
        let env_data: Vec<f32> = match &scene.env {
            Some(e) => e.data.clone(),
            None => vec![0.0; 3],
        };

        // ── объекты: 3 vec4 на объект [c, kind],[r|half],[sin yaw, cos yaw, mat_idx, 0] ──
        let mut sph: Vec<f32> = Vec::with_capacity(scene.objects.len() * 12 + 12);
        for o in &scene.objects {
            let (kindf, p1) = match o.shape {
                moraine::scene::Shape::Sphere { r } => (0.0f32, [r, 0.0f32, 0.0, 0.0]),
                moraine::scene::Shape::Box { half } => (1.0f32, [half.x, half.y, half.z, 0.0]),
                moraine::scene::Shape::Cylinder { r0, r1, h } => (2.0f32, [r0, r1, h, 0.0]),
                // Tree разворачивается при сборке сцены; сюда не попадает
                moraine::scene::Shape::Tree { .. } => (0.0f32, [0.01f32, 0.0, 0.0, 0.0]),
                moraine::scene::Shape::Csg { .. } => (0.0f32, [0.01f32, 0.0, 0.0, 0.0]),
                moraine::scene::Shape::Mesh { .. } | moraine::scene::Shape::MeshData(_) => (0.0f32, [0.01f32, 0.0, 0.0, 0.0]),
            };
            let yaw = o.yaw_deg.to_radians();
            sph.extend_from_slice(&[o.c.x, o.c.y, o.c.z, kindf]);
            sph.extend_from_slice(&p1);
            sph.extend_from_slice(&[yaw.sin(), yaw.cos(), o.mat_idx as f32, 0.0]);
        }
        if sph.is_empty() {
            sph.extend_from_slice(&[0.0; 12]);
        }
        // ── материалы: 4 vec4 на материал ──
        let mut mats: Vec<f32> = Vec::with_capacity(scene.materials.len() * 16 + 16);
        for m in &scene.materials {
            mats.extend_from_slice(&[m.albedo.x, m.albedo.y, m.albedo.z, m.noise_scale]);
            mats.extend_from_slice(&[m.noise_amt, m.bump, m.bump_scale, m.spec]);
            mats.extend_from_slice(&[m.gloss, m.reflect, m.opacity, m.ior]);
            mats.extend_from_slice(&[m.emission.x, m.emission.y, m.emission.z, 0.0]);
        }
        if mats.is_empty() {
            mats.extend_from_slice(&[0.0; 16]);
        }

        let dev = &c.device;
        let mk_buf = |label: &str, bytes: &[u8], usage: wgpu::BufferUsages| -> wgpu::Buffer {
            let buf = dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes.len().max(4) as u64,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            c.queue.write_buffer(&buf, 0, bytes);
            buf
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let h_buf = mk_buf("heights", as_bytes(&t.h), storage);
        let b_buf = mk_buf("bmax", as_bytes(&t.bmax), storage);
        let s_buf = mk_buf("objects", as_bytes(&sph), storage);
        let m_buf = mk_buf("materials", as_bytes(&mats), storage);
        let u_buf = mk_buf("params", &u, storage | wgpu::BufferUsages::UNIFORM);
        let l_buf = mk_buf("lights", as_bytes(&lights), storage);
        let e_buf = mk_buf("env", as_bytes(&env_data), storage);
        let out_bytes = (w * h * 4) as u64;
        let out_buf = dev.create_buffer(&wgpu::BufferDescriptor {
            label: Some("out"),
            size: out_bytes,
            usage: storage | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let stage = dev.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moraine-bg"),
            layout: &c.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: h_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: b_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: s_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: u_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: out_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: m_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: l_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: e_buf.as_entire_binding() },
            ],
        });

        let scope = dev.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut enc = dev.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("moraine") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("trace"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&c.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            let total = (w * h) as u32;
            pass.dispatch_workgroups((total + WG - 1) / WG, 1, 1);
        }
        enc.copy_buffer_to_buffer(&out_buf, 0, &stage, 0, out_bytes);
        c.queue.submit(Some(enc.finish()));

        let slice = stage.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = dev.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        if let Some(err) = block_on(scope.pop()) {
            return Err(format!("GPU: ошибка выполнения: {err}"));
        }
        rx.recv()
            .map_err(|e| format!("GPU: map_async канал закрыт ({e})"))?
            .map_err(|e| format!("GPU: map_async ({e})"))?;

        let data = slice
            .get_mapped_range()
            .map_err(|e| format!("GPU: get_mapped_range ({e})"))?;
        let mut rgb = Vec::with_capacity(w * h * 3);
        for px in data.chunks_exact(4) {
            let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
            rgb.push(((v >> 16) & 0xFF) as u8);
            rgb.push(((v >> 8) & 0xFF) as u8);
            rgb.push((v & 0xFF) as u8);
        }
        drop(data);
        stage.unmap();
        drop(bind);

        // Счётчики: GPU не считает ячейки/тени; rays = первичные сэмплы (w*h*spp).
        let totals = Totals {
            rays: (w * h) as u64 * cfg.spp as u64,
            shadow_rays: 0,
            blocks: 0,
            cells: 0,
        };
        Ok((rgb, totals))
    }
}

impl RenderBackend for WgpuBackend {
    fn name(&self) -> &'static str {
        "GPU"
    }

    fn status(&self) -> BackendStatus {
        BackendStatus::Ready
    }

    fn render(&self, scene: &Scene, cam: &Camera, cfg: &RenderConfig) -> Result<(Vec<u8>, Totals), String> {
        self.run(scene, cam, cfg, false)
    }
}

/// CPU-классификация пикселя (какая поверхность первично): 0 небо, 1 рельеф, 2 сфера, 3 вода.
/// R = kind*80, тот же формат, что даёт GPU в debug_kinds.
pub fn classify_cpu(scene: &Scene, cam: &Camera, w: usize, h: usize) -> Vec<u8> {
    use moraine::terrain::TerrainCounters;
    let mut out = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let v = (y as f32 + 0.5) / h as f32;
            let r = cam.ray(u, v);
            let mut best = f32::INFINITY;
            let mut kind = 0u8;
            let mut tc = TerrainCounters::default();
            if let Some(t) = scene.terrain.intersect(&r, 1e-2, 1e5, &mut tc) {
                best = t;
                kind = 1;
            }
            for ob in &scene.objects {
                if let Some((t, _)) = ob.hit(&r, 1e-2, best) {
                    best = t;
                    kind = ob.kind_id();
                }
            }
            if let Some(wy) = scene.water_y {
                if r.d.y.abs() > 1e-6 {
                    let t = (wy - r.o.y) / r.d.y;
                    if t > 1e-2 && t < best {
                        kind = 3;
                    }
                }
            }
            out[(y * w + x) * 3] = kind * 80;
        }
    }
    out
}

/// Сравнение двух RGB-кадров одной формы: (среднее по пикселям от max-канала, максимум,
/// доля пикселей с max-каналом ≤ tol, доля > 8).
pub fn diff_stats(a: &[u8], b: &[u8], tol: u8) -> (f64, u8, f64, f64) {
    assert_eq!(a.len(), b.len());
    let n = a.len() / 3;
    if n == 0 {
        return (0.0, 0, 1.0, 0.0);
    }
    let mut sum = 0u64;
    let mut maxd = 0u8;
    let mut le = 0u64;
    let mut gt8 = 0u64;
    for i in 0..n {
        let o = i * 3;
        let d = (a[o].abs_diff(b[o]))
            .max(a[o + 1].abs_diff(b[o + 1]))
            .max(a[o + 2].abs_diff(b[o + 2]));
        sum += d as u64;
        if d > maxd {
            maxd = d;
        }
        if d <= tol {
            le += 1;
        }
        if d > 8 {
            gt8 += 1;
        }
    }
    (sum as f64 / n as f64, maxd, le as f64 / n as f64, gt8 as f64 / n as f64)
}

#[cfg(test)]
mod tests {
    use super::diff_stats;

    #[test]
    fn diff_stats_basic() {
        let a = [0u8, 10, 20, 100, 100, 100];
        let b = [0u8, 10, 20, 102, 110, 100];
        let (mean, maxd, le2, gt8) = diff_stats(&a, &b, 2);
        assert!((mean - (0.0 + 10.0) / 2.0).abs() < 1e-9);
        assert_eq!(maxd, 10);
        assert!((le2 - 0.5).abs() < 1e-9);
        assert!((gt8 - 0.5).abs() < 1e-9);
    }
    #[test]
    fn rejects_csg_and_metaballs_before_gpu_init() {
        use moraine::camera::Camera;
        use moraine::material::Material;
        use moraine::math::V3;
        use moraine::render::RenderConfig;
        use moraine::scene::{Ball, BoolOp, CsgPrim, MetaballGroup, Object, SceneParams};
        use moraine::backend::RenderBackend;
        let cam = Camera { pos: V3::new(512.0, 84.0, 1120.0), target: V3::new(505.0, 30.0, 400.0), fov_y_deg: 50.0, aspect: 1.0 };
        let cfg = RenderConfig { w: 8, h: 8, spp: 1, seed: 7, threads: 1, fog: 0.0, exposure: 1.0 };
        let mut p = SceneParams::default();
        p.terrain_n = 16;
        let s = p.build_with_objects(vec![Object::csg(
            BoolOp::Union,
            CsgPrim::sphere(V3::new(500.0, 30.0, 880.0), 5.0),
            CsgPrim::sphere(V3::new(506.0, 30.0, 880.0), 5.0),
            Material::boulder(),
        )]);
        let e = super::WgpuBackend.render(&s, &cam, &cfg).unwrap_err();
        assert!(e.contains("CSG/metaballs"), "ошибка: {e}");
        let mut p2 = SceneParams::default();
        p2.terrain_n = 16;
        p2.metaballs = vec![MetaballGroup {
            balls: vec![Ball { c: V3::new(500.0, 30.0, 880.0), r: 6.0 }],
            material: Material::default(),
            threshold: 1.0,
        }];
        let s2 = p2.build();
        let e2 = super::WgpuBackend.render(&s2, &cam, &cfg).unwrap_err();
        assert!(e2.contains("CSG/metaballs"), "ошибка: {e2}");
    }

}
