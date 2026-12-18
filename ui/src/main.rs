//! Moraine Atelier — кастомный egui-интерфейс. Это не «дефолтный egui»: ни одного
//! стандартного виджета — все слайдеры, кнопки и чипы нарисованы вручную (Painter),
//! тема задана токенами ниже (палитра, шкала, сетка), шрифты — системные
//! (Georgia/Consolas/Segoe UI) с откатом на дефолтные egui.
//!
//! Дизайн-токены (числа, не прилагательные):
//! - палитра: bg #0A0C0E · panel #0F1317 · hair #222A32 · ink #E9E2D1 · muted #6C7884
//!            accent glacier #7FD8E4 · accent ember #F0632F
//! - сетка: внешнее поле 26, паспарту 22, зазор rail↔сцена 22, правая полоса 26
//! - шкала кеглей: 42 (wordmark, Georgia) / 34 (индекс) / 11.5 (значения) /
//!   10.5 (подписи) / 10 (секции, чипы) / 9 (сноски)
//! - радиусы: 0 (сцена/фон) и 2 px (кнопки, чипы); тени выключены — рамки-хайрлайны 1 px
//! - акценты: cyan — выбранное/заполнение, ember — активный драг/номер студии

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Painter, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui,
};
use moraine::backend::{CpuBackend, RenderBackend};
use moraine::math::{Ray, V3};
use moraine::render::{RenderConfig, Totals};
use moraine::material::Material;
use moraine::scene::{InstancesSpec, Light, LightKind, Object, SceneParams, Shape as ObjShape, TerrainEdit};
use moraine::scene_doc::{CameraSpec, SceneDoc};
use moraine_gpu::{probe, WgpuBackend};

// ───────────────────────────── дизайн-токены ─────────────────────────────

const BG: Color32 = Color32::from_rgb(0x0A, 0x0C, 0x0E);
const PANEL: Color32 = Color32::from_rgb(0x0F, 0x13, 0x17);
const PANEL2: Color32 = Color32::from_rgb(0x14, 0x19, 0x1F);
const HAIR: Color32 = Color32::from_rgb(0x22, 0x2A, 0x32);
const INK: Color32 = Color32::from_rgb(0xE9, 0xE2, 0xD1);
const MUTED: Color32 = Color32::from_rgb(0x6C, 0x78, 0x84);
const DIM: Color32 = Color32::from_rgb(0x45, 0x50, 0x5B);
const CYAN: Color32 = Color32::from_rgb(0x7F, 0xD8, 0xE4);
const EMBER: Color32 = Color32::from_rgb(0xF0, 0x63, 0x2F);

const MARGIN: f32 = 26.0;
const PREVIEW_W: usize = 480;
const PREVIEW_H: usize = 270;
const FULL_W: usize = 960;
const FULL_H: usize = 540;

// ───────────────────────────── шрифты ─────────────────────────────

#[derive(Clone)]
struct Fonts {
    display: FontFamily,
    mono: FontFamily,
}

fn load_fonts(ctx: &egui::Context) -> Fonts {
    let mut defs = FontDefinitions::default();
    let dir = Path::new("C:/Windows/Fonts");
    let add = |defs: &mut FontDefinitions, name: &str, file: &str| -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                defs.font_data
                    .insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        }
    };
    let has_display = add(&mut defs, "mo-display", "georgia.ttf");
    let has_mono = add(&mut defs, "mo-mono", "consola.ttf");
    let has_body = add(&mut defs, "mo-body", "segoeui.ttf");

    if has_display {
        defs.families.insert(
            FontFamily::Name("mo-display".into()),
            vec!["mo-display".to_owned(), "Ubuntu-Light".to_owned()],
        );
    }
    if has_mono {
        defs.families.insert(
            FontFamily::Name("mo-mono".into()),
            vec!["mo-mono".to_owned(), "Hack".to_owned()],
        );
    }
    if has_body {
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "mo-body".to_owned());
    }
    ctx.set_fonts(defs);
    Fonts {
        display: if has_display {
            FontFamily::Name("mo-display".into())
        } else {
            FontFamily::Proportional
        },
        mono: if has_mono {
            FontFamily::Name("mo-mono".into())
        } else {
            FontFamily::Monospace
        },
    }
}

// ───────────────────────────── задания рендера ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum JobKind {
    Preview,
    Full,
}

struct Job {
    id: u64,
    kind: JobKind,
    doc: SceneDoc,
    w: usize,
    h: usize,
    spp: u32,
    threads: usize,
    backend: u8,
}

struct Done {
    id: u64,
    kind: JobKind,
    w: usize,
    h: usize,
    spp: u32,
    rgb: Vec<u8>,
    ms: f64,
    totals: Totals,
    saved: Option<String>,
    err: Option<String>,
    backend: u8,
}

struct Shown {
    w: usize,
    h: usize,
    spp: u32,
    ms: f64,
    totals: Totals,
    backend: u8,
}

#[derive(Clone, Copy)]
struct Preset {
    name: &'static str,
    key: &'static str,
    az: f32,
    el: f32,
    cloud: f32,
    fog: f32,
    ambient: f32,
    exposure: f32,
}

const PRESETS: [Preset; 4] = [
    Preset { name: "DAWN", key: "dawn", az: 118.0, el: 9.0, cloud: 0.44, fog: 0.00042, ambient: 0.26, exposure: 1.05 },
    Preset { name: "NOON", key: "noon", az: 205.0, el: 52.0, cloud: 0.30, fog: 0.00022, ambient: 0.20, exposure: 1.0 },
    Preset { name: "DUSK", key: "dusk", az: 100.0, el: 5.5, cloud: 0.38, fog: 0.00050, ambient: 0.30, exposure: 1.08 },
    Preset { name: "STORM", key: "storm", az: 170.0, el: 18.0, cloud: 0.80, fog: 0.00080, ambient: 0.16, exposure: 0.95 },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdTab {
    Shape,
    Mat,
    Opt,
}

struct MatPreset {
    key: &'static str,
    make: fn() -> Material,
}

fn mp_stone() -> Material {
    Material {
        albedo: V3::new(0.30, 0.28, 0.25),
        noise_scale: 0.05,
        noise_amt: 0.30,
        bump: 0.60,
        bump_scale: 0.08,
        spec: 0.25,
        gloss: 24.0,
        reflect: 0.0,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 1.0,
        ior: 1.5,
    }
}
fn mp_sand() -> Material {
    Material {
        albedo: V3::new(0.55, 0.45, 0.30),
        noise_scale: 0.03,
        noise_amt: 0.20,
        bump: 0.35,
        bump_scale: 0.10,
        spec: 0.08,
        gloss: 16.0,
        reflect: 0.0,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 1.0,
        ior: 1.5,
    }
}
fn mp_moss() -> Material {
    Material {
        albedo: V3::new(0.10, 0.22, 0.06),
        noise_scale: 0.04,
        noise_amt: 0.30,
        bump: 0.40,
        bump_scale: 0.09,
        spec: 0.05,
        gloss: 16.0,
        reflect: 0.0,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 1.0,
        ior: 1.5,
    }
}
fn mp_snow() -> Material {
    Material {
        albedo: V3::new(0.88, 0.90, 0.95),
        noise_scale: 0.02,
        noise_amt: 0.10,
        bump: 0.20,
        bump_scale: 0.05,
        spec: 0.50,
        gloss: 64.0,
        reflect: 0.04,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 1.0,
        ior: 1.5,
    }
}
fn mp_gold() -> Material {
    Material {
        albedo: V3::new(0.95, 0.70, 0.25),
        noise_scale: 0.01,
        noise_amt: 0.05,
        bump: 0.0,
        bump_scale: 0.1,
        spec: 0.80,
        gloss: 96.0,
        reflect: 0.55,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 1.0,
        ior: 1.5,
    }
}
fn mp_glass() -> Material {
    Material {
        albedo: V3::new(0.86, 0.93, 0.96),
        noise_scale: 0.0,
        noise_amt: 0.0,
        bump: 0.0,
        bump_scale: 0.1,
        spec: 0.90,
        gloss: 220.0,
        reflect: 0.0,
        emission: V3::new(0.0, 0.0, 0.0),
        opacity: 0.12,
        ior: 1.5,
    }
}
fn mp_lava() -> Material {
    Material {
        albedo: V3::new(0.25, 0.05, 0.02),
        noise_scale: 0.06,
        noise_amt: 0.40,
        bump: 0.50,
        bump_scale: 0.12,
        spec: 0.10,
        gloss: 16.0,
        reflect: 0.0,
        emission: V3::new(1.4, 0.25, 0.04),
        opacity: 1.0,
        ior: 1.5,
    }
}

const MAT_PRESETS: [MatPreset; 7] = [
    MatPreset { key: "stone", make: mp_stone },
    MatPreset { key: "sand", make: mp_sand },
    MatPreset { key: "moss", make: mp_moss },
    MatPreset { key: "snow", make: mp_snow },
    MatPreset { key: "gold", make: mp_gold },
    MatPreset { key: "glass", make: mp_glass },
    MatPreset { key: "lava", make: mp_lava },
];

fn worker(ctx: egui::Context, rx: Receiver<Job>, tx: Sender<Done>) {
    for job in rx {
        let (scene, cam) = job.doc.build(job.w as f32 / job.h as f32);
        let pr = &job.doc.params;
        let cfg = RenderConfig {
            w: job.w,
            h: job.h,
            spp: job.spp,
            seed: pr.seed,
            threads: job.threads,
            fog: pr.fog,
            exposure: pr.exposure,
        };
        let t1 = Instant::now();
        let res = if job.backend == 1 {
            WgpuBackend.render(&scene, &cam, &cfg)
        } else {
            CpuBackend.render(&scene, &cam, &cfg)
        };
        let ms = t1.elapsed().as_secs_f64() * 1000.0;

        let mut done = Done {
            id: job.id,
            kind: job.kind,
            w: job.w,
            h: job.h,
            spp: job.spp,
            rgb: Vec::new(),
            ms,
            totals: Totals::default(),
            saved: None,
            err: None,
            backend: job.backend,
        };
        match res {
            Ok((mut rgb, totals)) => {
                if job.doc.style != moraine::style::Style::None {
                    moraine::style::apply(job.doc.style, job.w, job.h, &mut rgb);
                }
                if job.doc.params.god_rays > 0.0 {
                    if let Some((u, v)) = moraine::fx::sun_screen(&cam, scene.sky.sun_dir) {
                        moraine::fx::god_rays(job.w, job.h, &mut rgb, (u, v), job.doc.params.god_rays, moraine::math::V3::new(1.0, 0.84, 0.58));
                    }
                }
                done.rgb = rgb;
                done.totals = totals;
                if job.kind == JobKind::Full {
                    let _ = std::fs::create_dir_all("out");
                    let path = format!(
                        "out/study-{:02}-{}x{}spp{}.png",
                        job.doc.params.seed, job.w, job.h, job.spp
                    );
                    match moraine::image::write_png(&path, job.w, job.h, &done.rgb) {
                        Ok(()) => done.saved = Some(path),
                        Err(e) => done.err = Some(format!("PNG не записан: {e}")),
                    }
                }
            }
            Err(e) => done.err = Some(e),
        }
        let _ = tx.send(done);
        ctx.request_repaint();
    }
}

// ───────────────────────────── приложение ─────────────────────────────

struct MoraineApp {
    doc: SceneDoc,
    fonts: Fonts,
    tx: Sender<Job>,
    rx: Receiver<Done>,
    seq: u64,
    inflight: Vec<(u64, JobKind)>,
    dirty_since: Option<Instant>,
    auto_full: bool,
    tex: Option<TextureHandle>,
    last: Option<Shown>,
    last_rgb: Option<(Vec<u8>, usize, usize)>,
    toast: Option<(String, Instant)>,
    presets_active: Option<&'static str>,
    backend: u8,
    lang: Lang,
    tab: EdTab,
    sel_obj: usize,
    obj_page: usize,
    /// Приближённая сетка высот 48×48 для кисти рельефа (seed, высоты).
    brush_grid: Option<(u32, Vec<f32>)>,
    /// Последняя точка мазка кисти (анти-дребезг).
    last_dab: Option<(f32, f32)>,
    /// Текущее время таймлайна (сек), анимация сцены.
    time_cur: f32,
    /// WP11: стек отмены/повтора и авто-снимки (серии движений = один шаг).
    undo_stack: Vec<SceneDoc>,
    redo_stack: Vec<SceneDoc>,
    last_snap_doc: SceneDoc,
    last_commit: Option<Instant>,
}

impl MoraineApp {
    fn new(cc: &eframe::CreationContext<'_>, backend: u8, lang: Lang) -> Self {
        let fonts = load_fonts(&cc.egui_ctx);
        // Прогрев GPU-бэкенда в фоне: компиляция шейдера драйвером длится десятки секунд —
        // лучше один раз после старта, чем фризом при первом переключении на GPU.
        let _ = std::thread::Builder::new()
            .name("gpu-warm".into())
            .spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                let _ = probe();
            });
        let (tx, rx_job) = channel::<Job>();
        let (tx_done, rx) = channel::<Done>();
        let ctx = cc.egui_ctx.clone();
        std::thread::Builder::new()
            .name("moraine-render".into())
            .spawn(move || worker(ctx, rx_job, tx_done))
            .expect("не удалось стартовать поток рендера");
        // Стартовая сцена: scenes/start.moraine.json (если лежит рядом) — форматы v1/v2
        let doc = std::fs::read_to_string("scenes/start.moraine.json")
            .ok()
            .and_then(|txt| SceneDoc::from_json(&txt).ok())
            .unwrap_or_else(|| SceneDoc::from_params(&SceneParams::default()));
        MoraineApp {
            last_snap_doc: doc.clone(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_commit: None,
            doc,
            fonts,
            tx,
            rx,
            seq: 0,
            inflight: Vec::new(),
            dirty_since: Some(Instant::now()),
            auto_full: true,
            tex: None,
            last: None,
            last_rgb: None,
            toast: None,
            presets_active: None,
            backend,
            lang,
            tab: EdTab::Shape,
            sel_obj: 0,
            obj_page: 0,
            brush_grid: None,
            last_dab: None,
            time_cur: 0.0,
        }
    }

    fn start_job(&mut self, ctx: &egui::Context, kind: JobKind, w: usize, h: usize, spp: u32) {
        self.seq += 1;
        let threads = std::thread::available_parallelism()
            .map(|v| v.get())
            .unwrap_or(4);
        let job = Job {
            id: self.seq,
            kind,
            doc: if self.doc.timeline.is_some() {
                self.doc.at_time(self.time_cur)
            } else {
                self.doc.clone()
            },
            w,
            h,
            spp,
            threads,
            backend: self.backend,
        };
        self.inflight.push((job.id, kind));
        let _ = self.tx.send(job);
        ctx.request_repaint();
    }

    fn start_full(&mut self, ctx: &egui::Context) {
        if self.inflight.iter().any(|(_, k)| *k == JobKind::Full) {
            return;
        }
        self.start_job(ctx, JobKind::Full, FULL_W, FULL_H, 8);
    }

    fn on_done(&mut self, ctx: &egui::Context, d: Done) {
        self.inflight.retain(|(id, _)| *id != d.id);
        if !d.rgb.is_empty() {
            self.tex = Some(ctx.load_texture(
                "moraine-frame",
                egui::ColorImage::from_rgb([d.w, d.h], &d.rgb),
                TextureOptions::LINEAR,
            ));
            self.last_rgb = Some((d.rgb, d.w, d.h));
            let saved = d.saved.clone();
            self.last = Some(Shown {
                w: d.w,
                h: d.h,
                spp: d.spp,
                ms: d.ms,
                totals: d.totals,
                backend: d.backend,
            });
            if let Some(p) = saved {
                self.toast = Some((format!("→ {p}"), Instant::now()));
            }
            if d.kind == JobKind::Preview && self.auto_full {
                self.auto_full = false;
                self.start_full(ctx);
            }
        }
        if let Some(e) = d.err {
            self.toast = Some((format!("(!) {e}"), Instant::now()));
        }
    }

    fn save_current(&mut self) {
        let Some((rgb, w, h)) = self.last_rgb.clone() else {
            return;
        };
        let _ = std::fs::create_dir_all("out");
        let path = format!("out/shot-seed{:02}-{w}x{h}.png", self.doc.params.seed);
        match moraine::image::write_png(&path, w, h, &rgb) {
            Ok(()) => self.toast = Some((format!("→ {path}"), Instant::now())),
            Err(e) => self.toast = Some((format!("(!) png: {e}"), Instant::now())),
        }
    }

    fn apply_preset(&mut self, pr: Preset) {
        self.doc.params.sun_az_deg = pr.az;
        self.doc.params.sun_el_deg = pr.el;
        self.doc.params.cloud_cover = pr.cloud;
        self.doc.params.fog = pr.fog;
        self.doc.params.ambient = pr.ambient;
        self.doc.params.exposure = pr.exposure;
        self.presets_active = Some(pr.name);
        self.auto_full = false;
        self.dirty_since = Some(Instant::now());
    }

    // ───────────────────────── рисование частей окна ─────────────────────────

    fn paint_header(&self, p: &Painter, header: Rect) {
        let f = &self.fonts;
        p.text(
            pos2(header.left(), header.top() - 4.0),
            Align2::LEFT_TOP,
            "MORAINE",
            FontId::new(42.0, f.display.clone()),
            INK,
        );
        p.text(
            pos2(header.left() + 2.0, header.top() + 46.0),
            Align2::LEFT_TOP,
            tr(self.lang, "tagline"),
            FontId::new(10.0, f.mono.clone()),
            MUTED,
        );
        p.text(
            pos2(header.right(), header.top() - 8.0),
            Align2::RIGHT_TOP,
            format!("{} {:02}", tr(self.lang, "study"), self.doc.params.seed),
            FontId::new(34.0, f.display.clone()),
            EMBER,
        );
        p.text(
            pos2(header.right(), header.top() + 46.0),
            Align2::RIGHT_TOP,
            format!(
                "{} {}² · HALF-FLOAT · {}",
                tr(self.lang, "grid"),
                self.doc.params.terrain_n,
                if self.backend == 1 { "GPU" } else { "CPU" }
            ),
            FontId::new(10.0, f.mono.clone()),
            MUTED,
        );
    }

    fn paint_rail(&mut self, ui: &Ui, p: &Painter, rail: Rect) {
        let f = self.fonts.clone();
        let (x, w) = (rail.left(), rail.width());
        let mut y = rail.top() + 4.0;
        let mut changed = false;

        y += section(p, &f, x, y, w, "01", tr(self.lang, "s01"));

        let mut v = self.doc.params.sun_az_deg;
        if slider(ui, p, &f, x, y, w, "az", tr(self.lang, "az"), &mut v, 0.0, 360.0, 140.0, |v| {
            format!("{v:.0}°")
        }) {
            self.doc.params.sun_az_deg = v;
            changed = true;
        }
        y += 36.0;

        let mut v = self.doc.params.sun_el_deg;
        if slider(ui, p, &f, x, y, w, "el", tr(self.lang, "el"), &mut v, 3.0, 80.0, 13.0, |v| {
            format!("{v:.1}°")
        }) {
            self.doc.params.sun_el_deg = v;
            changed = true;
        }
        y += 36.0;

        let mut v = self.doc.params.sun_soft_deg;
        if slider(ui, p, &f, x, y, w, "soft", tr(self.lang, "soft"), &mut v, 0.0, 2.0, 0.0, |v| {
            format!("{v:.2}°")
        }) {
            self.doc.params.sun_soft_deg = v;
            changed = true;
        }
        y += 42.0;

        y += section(p, &f, x, y, w, "02", tr(self.lang, "s02"));

        let mut v = self.doc.params.cloud_cover;
        if slider(ui, p, &f, x, y, w, "cloud", tr(self.lang, "cloud"), &mut v, 0.0, 1.0, 0.38, |v| {
            format!("{v:.2}")
        }) {
            self.doc.params.cloud_cover = v;
            changed = true;
        }
        y += 36.0;

        let mut v = self.doc.params.fog * 1000.0;
        if slider(ui, p, &f, x, y, w, "fog", tr(self.lang, "fog"), &mut v, 0.0, 1.2, 0.25, |v| {
            format!("{v:.2}")
        }) {
            self.doc.params.fog = v / 1000.0;
            changed = true;
        }
        y += 36.0;

        let mut v = self.doc.params.ambient;
        if slider(ui, p, &f, x, y, w, "amb", tr(self.lang, "amb"), &mut v, 0.05, 0.55, 0.18, |v| {
            format!("{v:.2}")
        }) {
            self.doc.params.ambient = v;
            changed = true;
        }
        y += 36.0;

        let mut v = self.doc.params.exposure;
        if slider(ui, p, &f, x, y, w, "exp", tr(self.lang, "exp"), &mut v, 0.6, 1.6, 1.0, |v| {
            format!("{v:.2}")
        }) {
            self.doc.params.exposure = v;
            changed = true;
        }
        y += 42.0;

        y += section(p, &f, x, y, w, "03", tr(self.lang, "s03"));

        let mut v = self.doc.params.sea_level;
        if slider(ui, p, &f, x, y, w, "sea", tr(self.lang, "sea"), &mut v, 0.0, 40.0, 14.0, |v| {
            format!("{v:.1}")
        }) {
            self.doc.params.sea_level = v;
            changed = true;
        }
        y += 36.0;

        let mut v = self.doc.params.seed as f32;
        if slider(ui, p, &f, x, y, w, "seed", tr(self.lang, "seed"), &mut v, 1.0, 60.0, 7.0, |v| {
            format!("{:02}", v.round() as u32)
        }) {
            let s = (v.round() as u32).clamp(1, 60);
            if s != self.doc.params.seed {
                self.doc.params.seed = s;
                changed = true;
            }
        }
        if let Some(tl) = self.doc.timeline.clone() {
            y += 42.0;
            let mut v = self.time_cur;
            let dur = tl.duration;
            if slider(ui, p, &f, x, y, w, "time", tr(self.lang, "time"), &mut v, 0.0, dur, 0.0, |v| {
                format!("{v:.2} s")
            }) {
                self.time_cur = v.clamp(0.0, dur);
                changed = true;
            }
        }

        p.text(
            pos2(x, rail.bottom() - 6.0),
            Align2::LEFT_BOTTOM,
            tr(self.lang, "note"),
            FontId::new(9.0, f.mono.clone()),
            DIM,
        );

        // SAVE SCENE: пишет scenes/study-NN.moraine.json (без системного диалога)
        let sr = Rect::from_min_size(pos2(x, rail.bottom() - 30.0), vec2(w, 16.0));
        let sresp = ui.interact(sr, ui.make_persistent_id("mo-save-scene"), Sense::click());
        let shov = sresp.hovered();
        if shov {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        p.text(
            pos2(x, sr.top()),
            Align2::LEFT_TOP,
            tr(self.lang, "savescene"),
            FontId::new(9.5, f.mono.clone()),
            if shov { CYAN } else { MUTED },
        );
        if sresp.clicked() {
            let doc = self.doc.clone();
            let _ = std::fs::create_dir_all("scenes");
            let path = format!("scenes/study-{:02}.moraine.json", self.doc.params.seed);
            match std::fs::write(&path, doc.to_json()) {
                Ok(()) => self.toast = Some((format!("→ {path}"), Instant::now())),
                Err(e) => self.toast = Some((format!("(!) scene: {e}"), Instant::now())),
            }
        }

        if changed {
            self.presets_active = None;
            self.auto_full = false;
            self.dirty_since = Some(Instant::now());
        }
    }

    fn paint_stage(&mut self, ui: &Ui, ctx: &egui::Context, p: &Painter, stage: Rect) {
        let f = &self.fonts;
        let cr = egui::CornerRadius::same(2);
        p.rect_filled(stage, cr, PANEL);
        p.rect_stroke(stage, cr, Stroke::new(1.0, HAIR), StrokeKind::Inside);

        let pad = 22.0;
        let cap_h = 28.0;
        let frame_area = Rect::from_min_max(
            pos2(stage.left() + pad, stage.top() + pad),
            pos2(stage.right() - pad, stage.bottom() - pad - cap_h),
        );

        // вписать кадр по аспекту
        let (iw, ih) = self
            .last
            .as_ref()
            .map(|s| (s.w, s.h))
            .unwrap_or((PREVIEW_W, PREVIEW_H));
        let ar = iw as f32 / ih as f32;
        let mut fw = frame_area.width();
        let mut fh = fw / ar;
        if fh > frame_area.height() {
            fh = frame_area.height();
            fw = fh * ar;
        }
        let img = Rect::from_center_size(frame_area.center(), vec2(fw, fh));

        if let Some(t) = &self.tex {
            p.image(
                t.id(),
                img,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            p.rect_filled(img, egui::CornerRadius::ZERO, Color32::from_rgb(4, 5, 6));
            p.text(
                img.center(),
                Align2::CENTER_CENTER,
                tr(self.lang, "placeholder"),
                FontId::new(10.5, f.mono.clone()),
                MUTED,
            );
        }

        // регистрационные метки (уголки) снаружи кадра
        let b = img.expand(7.0);
        let arm = 11.0;
        let ms = Stroke::new(1.0, DIM);
        for (corner, dx, dy) in [
            (b.left_top(), 1.0, 1.0),
            (b.right_top(), -1.0, 1.0),
            (b.left_bottom(), 1.0, -1.0),
            (b.right_bottom(), -1.0, -1.0),
        ] {
            p.line_segment([corner, pos2(corner.x + arm * dx, corner.y)], ms);
            p.line_segment([corner, pos2(corner.x, corner.y + arm * dy)], ms);
        }
        // серединные засечки
        let mk = 5.0;
        for (x, y, hx, hy) in [
            (b.center_top().x, b.center_top().y, mk, 0.0),
            (b.center_bottom().x, b.center_bottom().y, mk, 0.0),
            (b.left_center().x, b.left_center().y, 0.0, mk),
            (b.right_center().x, b.right_center().y, 0.0, mk),
        ] {
            p.line_segment([pos2(x - hx, y - hy), pos2(x + hx, y + hy)], ms);
        }

        // статус-строка «LIVE»
        let (dot, label) = if let Some((_, k)) = self.inflight.first() {
            (
                EMBER,
                match k {
                    JobKind::Preview => tr(self.lang, "rprev"),
                    JobKind::Full => tr(self.lang, "rframe"),
                },
            )
        } else {
            (CYAN, "LIVE")
        };
        let sx = stage.left() + pad;
        let sy = stage.top() + 11.0;
        p.circle_filled(pos2(sx + 3.0, sy + 5.0), 2.5, dot);
        p.text(
            pos2(sx + 13.0, sy),
            Align2::LEFT_TOP,
            label,
            FontId::new(9.5, f.mono.clone()),
            if dot == EMBER { EMBER } else { MUTED },
        );
        // WP11: чип стиля-постобработки (клик циклически меняет стиль кадра)
        {
            let srect = Rect::from_min_size(pos2(sx + 58.0, sy - 2.0), vec2(168.0, 15.0));
            let slabel = format!("{}: {}", tr(self.lang, "style"), tr(self.lang, self.doc.style.key()));
            if chip(ui, p, f, srect, "stylechip", &slabel, self.doc.style != moraine::style::Style::None) {
                self.doc.style = self.doc.style.next();
                self.presets_active = None;
                self.auto_full = false;
                self.dirty_since = Some(Instant::now());
            }
        }
        // WP13: чип световых лучей от солнца (цикл 0 / 0.4 / 0.8 / 1.2)
        {
            let rrect = Rect::from_min_size(pos2(sx + 232.0, sy - 2.0), vec2(112.0, 15.0));
            let rl = format!("{}: {:.1}", tr(self.lang, "rays"), self.doc.params.god_rays);
            if chip(ui, p, f, rrect, "rayschip", &rl, self.doc.params.god_rays > 0.0) {
                let cur = self.doc.params.god_rays;
                let nx = if cur < 0.2 {
                    0.4
                } else if cur < 0.6 {
                    0.8
                } else if cur < 1.0 {
                    1.2
                } else {
                    0.0
                };
                self.doc.params.god_rays = nx;
                self.presets_active = None;
                self.auto_full = false;
                self.dirty_since = Some(Instant::now());
            }
        }

        p.text(
            pos2(stage.right() - pad, sy),
            Align2::RIGHT_TOP,
            tr(self.lang, "brushhint"),
            FontId::new(9.0, f.mono.clone()),
            DIM,
        );

        // подписи под кадром
        let cap_y = stage.bottom() - pad - 13.0;
        p.text(
            pos2(stage.left() + pad, cap_y),
            Align2::LEFT_TOP,
            format!(
                "{} {:02} — fBm + RIDGED · {} {:.1}",
                tr(self.lang, "study"),
                self.doc.params.seed,
                tr(self.lang, "sea"),
                self.doc.params.sea_level
            ),
            FontId::new(10.0, f.mono.clone()),
            MUTED,
        );
        let right_cap = match &self.last {
            Some(s) => {
                let mray = (s.totals.rays + s.totals.shadow_rays) as f64 / 1e6;
                let rate = mray / (s.ms / 1000.0).max(1e-9);
                if s.backend == 1 {
                    format!("{}×{} · {} SPP · {:.2} s · GPU", s.w, s.h, s.spp, s.ms / 1000.0)
                } else {
                    format!(
                        "{}×{} · {} SPP · {:.2} s · {:.1} Mray/s",
                        s.w, s.h, s.spp, s.ms / 1000.0, rate
                    )
                }
            }
            None => "…".to_string(),
        };
        p.text(
            pos2(stage.right() - pad, cap_y),
            Align2::RIGHT_TOP,
            right_cap,
            FontId::new(10.0, f.mono.clone()),
            MUTED,
        );

        // Камера-орбита вокруг target (drag), зум колесом, двойной клик — сброс STUDY 07
        let resp = ui.interact(img, ui.make_persistent_id("mo-orbit"), Sense::click_and_drag());
        let mut cam_changed = false;
        if resp.double_clicked() {
            self.doc.camera = CameraSpec::study07();
            cam_changed = true;
        } else if resp.dragged_by(egui::PointerButton::Primary) {
            let d = resp.drag_delta();
            let cam = &self.doc.camera;
            let t = V3::new(cam.target[0], cam.target[1], cam.target[2]);
            let p0 = V3::new(cam.pos[0], cam.pos[1], cam.pos[2]);
            let off = p0 - t;
            let dist = off.len().max(1e-3);
            let el = (off.y / dist).clamp(-1.0, 1.0).asin();
            let az = off.z.atan2(off.x);
            let az2 = az + d.x * 0.006;
            let el2 = (el + d.y * 0.006).clamp(0.03, 1.45);
            let np = t + V3::new(el2.cos() * az2.cos(), el2.sin(), el2.cos() * az2.sin()) * dist;
            self.doc.camera.pos = [np.x, np.y, np.z];
            cam_changed = true;
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 {
                let cam = &self.doc.camera;
                let t = V3::new(cam.target[0], cam.target[1], cam.target[2]);
                let p0 = V3::new(cam.pos[0], cam.pos[1], cam.pos[2]);
                let off = p0 - t;
                let dist = (off.len() * (-scroll * 0.002).exp()).clamp(60.0, 2600.0);
                let np = t + off.norm() * dist;
                self.doc.camera.pos = [np.x, np.y, np.z];
                cam_changed = true;
            }
        }
        if resp.dragged() {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        } else if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        // Terrain Editor (WP7): ПКМ-перетаскивание по кадру — кисть рельефа (Ctrl — опустить).
        if resp.dragged_by(egui::PointerButton::Secondary) {
            if let Some(pp) = ctx.pointer_interact_pos() {
                if img.contains(pp) {
                    let u = (pp.x - img.left()) / img.width();
                    let v = (pp.y - img.top()) / img.height();
                    let cam = self.doc.camera.to_camera(img.width() / img.height());
                    let ray = cam.ray(u, v);
                    let down = ui.input(|i| i.modifiers.ctrl);
                    if self.sculpt_at(&ray, down) {
                        self.presets_active = None;
                        self.auto_full = false;
                        self.dirty_since = Some(Instant::now());
                    }
                    ctx.set_cursor_icon(CursorIcon::Grabbing);
                }
            }
        }
        if cam_changed {
            self.presets_active = None;
            self.auto_full = false;
            self.dirty_since = Some(Instant::now());
        }
    }

    /// Приближённая сетка рельефа 48×48 (базовый fBm по seed) — для кисти и постановки объектов.
    fn ensure_grid(&mut self) {
        const GN: usize = 48;
        let seed = self.doc.params.seed;
        let need = match &self.brush_grid {
            Some((s, _)) => *s != seed,
            None => true,
        };
        if need || self.brush_grid.as_ref().map_or(true, |(_, g)| g.len() != (GN + 1) * (GN + 1)) {
            let row = GN + 1;
            let mut gh = vec![0f32; row * row];
            for iz in 0..=GN {
                let z = iz as f32 / GN as f32 * 1024.0;
                for ix in 0..=GN {
                    let x = ix as f32 / GN as f32 * 1024.0;
                    gh[iz * row + ix] = moraine::scene::terrain_height(x, z, 1024.0, seed);
                }
            }
            self.brush_grid = Some((seed, gh));
        }
    }

    /// Высота рельефа в точке: билинейно по приближённой сетке + все правки (террейн-эдит).
    fn approx_height(&self, x: f32, z: f32) -> f32 {
        const GN: usize = 48;
        let Some((_, gh)) = &self.brush_grid else {
            return 0.0;
        };
        let gx = (x / 1024.0 * GN as f32).clamp(0.0, GN as f32 - 1e-4);
        let gz = (z / 1024.0 * GN as f32).clamp(0.0, GN as f32 - 1e-4);
        let ix = gx as usize;
        let iz = gz as usize;
        let tx = gx - ix as f32;
        let tz = gz - iz as f32;
        let row = GN + 1;
        let top = gh[iz * row + ix] + (gh[iz * row + ix + 1] - gh[iz * row + ix]) * tx;
        let bot = gh[(iz + 1) * row + ix] + (gh[(iz + 1) * row + ix + 1] - gh[(iz + 1) * row + ix]) * tx;
        let mut v = top + (bot - top) * tz;
        for e in &self.doc.params.terrain_edits {
            e.apply(x, z, &mut v);
        }
        v
    }

    /// Высота земли для постановки нового объекта (строит сетку при необходимости).
    fn ground_y(&mut self, x: f32, z: f32) -> f32 {
        self.ensure_grid();
        self.approx_height(x, z)
    }

    /// Кисть рельефа (Terrain Editor, узел 16): луч из камеры через пиксель → первое пересечение
    /// с приближённой сеткой высот (шаг 2.0 мира, до 1500) → TerrainEdit::Raise (Ctrl — вниз).
    /// Не чаще, чем раз в 0.3 радиуса кисти; лимит 256 правок. O(шаги · E).
    fn sculpt_at(&mut self, ray: &Ray, down: bool) -> bool {
        if self.doc.params.terrain_edits.len() >= 256 {
            return false;
        }
        self.ensure_grid();
        let mut t = 1.0f32;
        let mut hit: Option<V3> = None;
        while t < 1500.0 {
            let pos = ray.o + ray.d * t;
            if pos.x > 0.0 && pos.x < 1024.0 && pos.z > 0.0 && pos.z < 1024.0 {
                let h = self.approx_height(pos.x, pos.z);
                if pos.y <= h {
                    hit = Some(V3::new(pos.x, h, pos.z));
                    break;
                }
            }
            t += 2.0;
        }
        let Some(p) = hit else {
            return false;
        };
        let radius = 46.0f32;
        if let Some((lx, lz)) = self.last_dab {
            if (lx - p.x) * (lx - p.x) + (lz - p.z) * (lz - p.z) < (radius * 0.3) * (radius * 0.3) {
                return false;
            }
        }
        let delta = if down { -6.0 } else { 6.0 };
        self.doc.params.terrain_edits.push(TerrainEdit::Raise { x: p.x, z: p.z, radius, delta });
        self.last_dab = Some((p.x, p.z));
        true
    }

    fn paint_editor(&mut self, ui: &Ui, p: &Painter, rect: Rect) {
        let f = self.fonts.clone();
        let (x, w) = (rect.left(), rect.width());
        let mut y = rect.top() + 4.0;
        let mut changed = false;

        y += section(p, &f, x, y, w, "04", tr(self.lang, "objects"));
        let n_obj = self.doc.objects.len();
        let n_l = self.doc.params.lights.len();
        let n = n_obj + n_l;
        let per_page = 5usize;
        let pages = ((n + per_page - 1) / per_page).max(1);
        if self.obj_page >= pages {
            self.obj_page = pages - 1;
        }
        if n > 0 && self.sel_obj >= n {
            self.sel_obj = n - 1;
        }
        let page = self.obj_page;
        for r in 0..per_page {
            let idx = page * per_page + r;
            if idx >= n {
                break;
            }
            let row = Rect::from_min_size(pos2(x, y + r as f32 * 18.0), vec2(w, 17.0));
            let resp = ui.interact(row, ui.make_persistent_id(("mo-objrow", idx)), Sense::click());
            let sel = idx == self.sel_obj;
            let hov = resp.hovered();
            if sel {
                p.rect_filled(row, egui::CornerRadius::same(2), Color32::from_rgb(0x0F, 0x23, 0x27));
            } else if hov {
                p.rect_filled(row, egui::CornerRadius::same(2), PANEL2);
            }
            let (kind, dims) = if idx < n_obj {
                let o = &self.doc.objects[idx];
                match o.shape {
                    ObjShape::Sphere { r } => (tr(self.lang, "kindsphere"), format!("r {r:.1}")),
                    ObjShape::Box { half } => (
                        tr(self.lang, "kindbox"),
                        format!("{:.0}×{:.0}×{:.0} · {:.0}°", half.x, half.y, half.z, o.yaw_deg),
                    ),
                    ObjShape::Cylinder { r0, r1, h } => (
                        tr(self.lang, "kindcyl"),
                        format!("r {:.0}→{:.0} · h {:.0}", r0, r1, h),
                    ),
                    ObjShape::Tree { h } => (tr(self.lang, "kindtree"), format!("h {:.0}", h)),
                    ObjShape::Csg { op, .. } => (
                        tr(self.lang, "kindcsg"),
                        match op {
                            moraine::scene::BoolOp::Union => tr(self.lang, "csgunion"),
                            moraine::scene::BoolOp::Subtract => tr(self.lang, "csgsub"),
                            moraine::scene::BoolOp::Intersect => tr(self.lang, "csgint"),
                        }
                        .to_string(),
                    ),
                    ObjShape::Mesh { ref file } => (
                        tr(self.lang, "kindmesh"),
                        file.rsplit('/').next().unwrap_or("OBJ").to_string(),
                    ),
                    ObjShape::MeshData(_) => (tr(self.lang, "kindmesh"), "OBJ".to_string()),
                }
            } else {
                let l = &self.doc.params.lights[idx - n_obj];
                let knd = match l.kind {
                    LightKind::Point => "kindpoint",
                    LightKind::Spot { .. } => "kindspot",
                };
                (tr(self.lang, knd), format!("I {:.1} · r {:.0}", l.intensity, l.radius))
            };
            p.text(
                pos2(row.left() + 6.0, row.top() + 2.0),
                Align2::LEFT_TOP,
                format!("{:02}", idx + 1),
                FontId::new(9.5, f.mono.clone()),
                EMBER,
            );
            p.text(
                pos2(row.left() + 28.0, row.top() + 2.0),
                Align2::LEFT_TOP,
                kind,
                FontId::new(9.5, f.mono.clone()),
                if sel { CYAN } else { INK },
            );
            p.text(
                pos2(row.right() - 6.0, row.top() + 2.0),
                Align2::RIGHT_TOP,
                dims,
                FontId::new(9.0, f.mono.clone()),
                MUTED,
            );
            if hov {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                self.sel_obj = idx;
            }
        }
        y += per_page as f32 * 18.0;
        let pr_l = Rect::from_min_size(pos2(x, y), vec2(22.0, 16.0));
        let pr_r = Rect::from_min_size(pos2(x + w - 22.0, y), vec2(22.0, 16.0));
        if chip(ui, p, &f, pr_l, "objprev", "‹", false) && page > 0 {
            self.obj_page = page - 1;
        }
        if chip(ui, p, &f, pr_r, "objnext", "›", false) && page + 1 < pages {
            self.obj_page = page + 1;
        }
        p.text(
            pos2(x + w * 0.5, y + 2.0),
            Align2::CENTER_TOP,
            format!("{} / {}", page + 1, pages),
            FontId::new(9.0, f.mono.clone()),
            DIM,
        );
        y += 22.0;

        let bw = (w - 9.0) / 4.0;
        let row1 = [
            Rect::from_min_size(pos2(x, y), vec2(bw, 22.0)),
            Rect::from_min_size(pos2(x + bw + 3.0, y), vec2(bw, 22.0)),
            Rect::from_min_size(pos2(x + 2.0 * (bw + 3.0), y), vec2(bw, 22.0)),
            Rect::from_min_size(pos2(x + 3.0 * (bw + 3.0), y), vec2(bw, 22.0)),
        ];
        let bw2 = (w - 4.0) / 2.0;
        let b_light = Rect::from_min_size(pos2(x, y + 25.0), vec2(bw2, 22.0));
        let b_del = Rect::from_min_size(pos2(x + bw2 + 4.0, y + 25.0), vec2(bw2, 22.0));
        let sea = self.doc.params.sea_level;
        let k = n_obj as f32;
        if chip(ui, p, &f, row1[0], "addsph", tr(self.lang, "addsphere"), false) && n_obj < 64 {
            let c = V3::new(450.0 + (k * 23.0) % 150.0, sea + 7.0, 905.0 - (k * 11.0) % 40.0);
            self.doc.objects.push(Object::sphere(
                c,
                9.0,
                Material::boulder().with_albedo(V3::new(0.30, 0.28, 0.25)),
            ));
            self.sel_obj = self.doc.objects.len() - 1;
            self.obj_page = self.sel_obj / per_page;
            changed = true;
        }
        if chip(ui, p, &f, row1[1], "addbox", tr(self.lang, "addbox"), false) && n_obj < 64 {
            let c = V3::new(470.0 + (k * 17.0) % 120.0, sea + 7.0, 915.0 - (k * 9.0) % 30.0);
            self.doc.objects.push(Object::boxx(
                c,
                V3::new(9.0, 6.0, 7.0),
                15.0,
                Material::rock().with_albedo(V3::new(0.32, 0.30, 0.27)),
            ));
            self.sel_obj = self.doc.objects.len() - 1;
            self.obj_page = self.sel_obj / per_page;
            changed = true;
        }
        if chip(ui, p, &f, row1[2], "addcyl", tr(self.lang, "addcyl"), false) && n_obj < 64 {
            let (cx, cz) = (465.0 + (k * 29.0) % 110.0, 912.0 - (k * 13.0) % 34.0);
            let gy = self.ground_y(cx, cz);
            self.doc.objects.push(Object::cylinder(
                V3::new(cx, gy - 1.0, cz),
                8.5,
                6.0,
                22.0,
                Material::rock().with_albedo(V3::new(0.34, 0.31, 0.27)),
            ));
            self.sel_obj = self.doc.objects.len() - 1;
            self.obj_page = self.sel_obj / per_page;
            changed = true;
        }
        if chip(ui, p, &f, row1[3], "addtree", tr(self.lang, "addtree"), false) && n_obj < 64 {
            let (cx, cz) = (505.0 + (k * 31.0) % 120.0, 904.0 - (k * 17.0) % 30.0);
            let gy = self.ground_y(cx, cz);
            self.doc.objects.push(Object::tree(V3::new(cx, gy - 0.5, cz), 30.0));
            self.sel_obj = self.doc.objects.len() - 1;
            self.obj_page = self.sel_obj / per_page;
            changed = true;
        }
        if chip(ui, p, &f, b_light, "addlight", tr(self.lang, "addlight"), false) && n_l < 32 {
            let kk = n_l as f32;
            let pos = V3::new(
                440.0 + (kk * 37.0) % 140.0,
                self.doc.params.sea_level + 46.0,
                880.0 - (kk * 23.0) % 50.0,
            );
            let t = V3::new(self.doc.camera.target[0], self.doc.camera.target[1], self.doc.camera.target[2]);
            let dir = (t - pos).norm();
            self.doc.params.lights.push(Light::spot(
                pos, dir, 32.0, 12.0, V3::new(1.0, 0.82, 0.60), 8.0, 70.0,
            ));
            self.sel_obj = n_obj + self.doc.params.lights.len() - 1;
            self.obj_page = self.sel_obj / per_page;
            changed = true;
        }
        if chip(ui, p, &f, b_del, "delobj", tr(self.lang, "delobj"), false) && n > 0 {
            if self.sel_obj >= n_obj {
                let li = self.sel_obj - n_obj;
                if li < n_l {
                    self.doc.params.lights.remove(li);
                }
            } else {
                self.doc.objects.remove(self.sel_obj.min(n_obj - 1));
            }
            let m = self.doc.objects.len() + self.doc.params.lights.len();
            self.sel_obj = if m == 0 { 0 } else { self.sel_obj.min(m - 1) };
            changed = true;
        }
        y += 54.0;

        if self.sel_obj >= n_obj && n_l > 0 {
            // Светильник (WP6): вместо вкладок ФОРМА/МАТЕРИАЛ/ОПТИКА — свойства источника света.
            let li = (self.sel_obj - n_obj).min(n_l - 1);
            let target = V3::new(
                self.doc.camera.target[0],
                self.doc.camera.target[1],
                self.doc.camera.target[2],
            );
            if let Some(l) = self.doc.params.lights.get_mut(li) {
                y += section(p, &f, x, y, w, "05", tr(self.lang, "light"));
                let mut v = l.intensity;
                if slider(ui, p, &f, x, y, w, "olint", tr(self.lang, "lint"), &mut v, 0.0, 40.0, 8.0, |v| format!("{v:.1}")) {
                    l.intensity = v;
                    changed = true;
                }
                y += 34.0;
                let mut v = l.radius;
                if slider(ui, p, &f, x, y, w, "olrad", tr(self.lang, "lradius"), &mut v, 5.0, 300.0, 70.0, |v| format!("{v:.0}")) {
                    l.radius = v;
                    changed = true;
                }
                y += 34.0;
                let mut v = l.color.x;
                if slider(ui, p, &f, x, y, w, "olcr", tr(self.lang, "lcr"), &mut v, 0.0, 2.0, 1.0, |v| format!("{v:.2}")) {
                    l.color.x = v;
                    changed = true;
                }
                y += 34.0;
                let mut v = l.color.y;
                if slider(ui, p, &f, x, y, w, "olcg", tr(self.lang, "lcg"), &mut v, 0.0, 2.0, 0.82, |v| format!("{v:.2}")) {
                    l.color.y = v;
                    changed = true;
                }
                y += 34.0;
                let mut v = l.color.z;
                if slider(ui, p, &f, x, y, w, "olcb", tr(self.lang, "lcb"), &mut v, 0.0, 2.0, 0.60, |v| format!("{v:.2}")) {
                    l.color.z = v;
                    changed = true;
                }
                y += 34.0;
                let (mut ang, mut soft) = match l.kind {
                    LightKind::Point => (0.0f32, 12.0f32),
                    LightKind::Spot { angle_deg, soft_deg, .. } => (angle_deg, soft_deg),
                };
                let mut v = ang;
                let point_lbl = tr(self.lang, "lpoint");
                if slider(ui, p, &f, x, y, w, "olang", tr(self.lang, "langle"), &mut v, 0.0, 80.0, 0.0, |v| {
                    if v < 0.5 { point_lbl.to_string() } else { format!("{v:.0}°") }
                }) {
                    ang = v;
                    if ang < 0.5 {
                        l.kind = LightKind::Point;
                    } else {
                        let dir = (target - l.pos).norm();
                        l.kind = LightKind::Spot { dir, angle_deg: ang, soft_deg: soft.min(ang) };
                    }
                    changed = true;
                }
                y += 34.0;
                let mut v = soft;
                if slider(ui, p, &f, x, y, w, "olsoft", tr(self.lang, "lsoft"), &mut v, 0.0, 40.0, 12.0, |v| format!("{v:.0}°")) {
                    soft = v;
                    if let LightKind::Spot { dir, angle_deg, .. } = l.kind {
                        l.kind = LightKind::Spot { dir, angle_deg, soft_deg: soft.min(angle_deg) };
                    }
                    changed = true;
                }
            }
        } else {
            let tw = (w - 8.0) / 3.0;
            let t1 = Rect::from_min_size(pos2(x, y), vec2(tw, 20.0));
            let t2 = Rect::from_min_size(pos2(x + tw + 4.0, y), vec2(tw, 20.0));
            let t3 = Rect::from_min_size(pos2(x + 2.0 * (tw + 4.0), y), vec2(tw, 20.0));
            if seg(ui, p, &f, t1, tr(self.lang, "tabshape"), self.tab == EdTab::Shape) {
                self.tab = EdTab::Shape;
            }
            if seg(ui, p, &f, t2, tr(self.lang, "tabmat"), self.tab == EdTab::Mat) {
                self.tab = EdTab::Mat;
            }
            if seg(ui, p, &f, t3, tr(self.lang, "tabopt"), self.tab == EdTab::Opt) {
                self.tab = EdTab::Opt;
            }
            y += 26.0;

            if let Some(obj) = self.doc.objects.get_mut(self.sel_obj) {
                match self.tab {
                    EdTab::Shape => {
                        let mut v = obj.c.x;
                        if slider(ui, p, &f, x, y, w, "objx", tr(self.lang, "objx"), &mut v, 0.0, 1024.0, 512.0, |v| format!("{v:.0}")) {
                            obj.c.x = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = obj.c.z;
                        if slider(ui, p, &f, x, y, w, "objz", tr(self.lang, "objz"), &mut v, 0.0, 1024.0, 900.0, |v| format!("{v:.0}")) {
                            obj.c.z = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = obj.c.y;
                        if slider(ui, p, &f, x, y, w, "objy", tr(self.lang, "objy"), &mut v, 0.0, 220.0, 20.0, |v| format!("{v:.1}")) {
                            obj.c.y = v;
                            changed = true;
                        }
                        y += 34.0;
                        match &mut obj.shape {
                            ObjShape::Sphere { r } => {
                                let mut v = *r;
                                if slider(ui, p, &f, x, y, w, "objr", tr(self.lang, "objr"), &mut v, 0.5, 40.0, 9.0, |v| format!("{v:.1}")) {
                                    *r = v;
                                    changed = true;
                                }
                            }
                            ObjShape::Box { half } => {
                                let mut v = half.x;
                                if slider(ui, p, &f, x, y, w, "objsx", tr(self.lang, "objsx"), &mut v, 0.5, 60.0, 9.0, |v| format!("{v:.1}")) {
                                    half.x = v;
                                    changed = true;
                                }
                                y += 34.0;
                                let mut v = half.y;
                                if slider(ui, p, &f, x, y, w, "objsy", tr(self.lang, "objsy"), &mut v, 0.5, 60.0, 6.0, |v| format!("{v:.1}")) {
                                    half.y = v;
                                    changed = true;
                                }
                                y += 34.0;
                                let mut v = half.z;
                                if slider(ui, p, &f, x, y, w, "objsz", tr(self.lang, "objsz"), &mut v, 0.5, 60.0, 7.0, |v| format!("{v:.1}")) {
                                    half.z = v;
                                    changed = true;
                                }
                                y += 34.0;
                                let mut v = obj.yaw_deg;
                                if slider(ui, p, &f, x, y, w, "objyaw", tr(self.lang, "objyaw"), &mut v, -180.0, 180.0, 0.0, |v| format!("{v:.0}°")) {
                                    obj.yaw_deg = v;
                                    changed = true;
                                }
                            }
                        ObjShape::Cylinder { r0, r1, h } => {
                            let mut v = *r0;
                            if slider(ui, p, &f, x, y, w, "objr0", tr(self.lang, "objr0"), &mut v, 0.0, 40.0, 8.0, |v| format!("{v:.1}")) {
                                *r0 = v;
                                changed = true;
                            }
                            y += 34.0;
                            let mut v = *r1;
                            if slider(ui, p, &f, x, y, w, "objr1", tr(self.lang, "objr1"), &mut v, 0.0, 40.0, 6.0, |v| format!("{v:.1}")) {
                                *r1 = v;
                                changed = true;
                            }
                            y += 34.0;
                            let mut v = *h;
                            if slider(ui, p, &f, x, y, w, "objcylh", tr(self.lang, "objh"), &mut v, 2.0, 120.0, 22.0, |v| format!("{v:.1}")) {
                                *h = v;
                                changed = true;
                            }
                            y += 34.0;
                        }
                        ObjShape::Tree { h } => {
                            let mut v = *h;
                            if slider(ui, p, &f, x, y, w, "objtreeh", tr(self.lang, "objh"), &mut v, 4.0, 90.0, 30.0, |v| format!("{v:.1}")) {
                                *h = v;
                                changed = true;
                            }
                        }
                        ObjShape::Csg { .. } => {
                            // CSG-геометрия редактируется в JSON (a/b/op); здесь только заголовок
                        }
                        ObjShape::Mesh { .. } | ObjShape::MeshData(_) => {
                            // WP12: путь к OBJ и поворот правятся в JSON (kind:"mesh", file, yaw_deg)
                        }
                    }
                    // инстансы (узел 19, WP7): копии + разброс (высота по рельефу при сборке)
                    y += 34.0;
                    let (cur_cnt, cur_rad, cur_seed) = match &obj.instances {
                        Some(i) => (i.count as f32, i.radius, i.seed),
                        None => (
                            1.0,
                            60.0,
                            ((self.sel_obj as u32).wrapping_mul(2_654_435_761).wrapping_add(17)) % 1_000_000,
                        ),
                    };
                    let mut v = cur_cnt;
                    let mut cnt2 = cur_cnt;
                    if slider(ui, p, &f, x, y, w, "objcnt", tr(self.lang, "objcnt"), &mut v, 1.0, 24.0, 1.0, |v| format!("{v:.0}")) {
                        cnt2 = v.round();
                        changed = true;
                    }
                    y += 34.0;
                    let mut v = cur_rad;
                    let mut rad2 = cur_rad;
                    if slider(ui, p, &f, x, y, w, "objrad", tr(self.lang, "objrad"), &mut v, 0.0, 200.0, 60.0, |v| format!("{v:.0}")) {
                        rad2 = v;
                        changed = true;
                    }
                    if (cnt2.round() as u32) != cur_cnt.round() as u32 || (rad2 - cur_rad).abs() > 1e-4 {
                        obj.instances = if cnt2.round() as u32 <= 1 {
                            None
                        } else {
                            Some(InstancesSpec { count: cnt2.round() as u32, radius: rad2, seed: cur_seed })
                        };
                    }
                }
                    EdTab::Mat => {
                        let cw = (w - 3.0 * 3.0) / 4.0;
                        let mut clicked: Option<usize> = None;
                        for (i, pr) in MAT_PRESETS.iter().enumerate() {
                            let cx = x + (i % 4) as f32 * (cw + 3.0);
                            let cy = y + (i / 4) as f32 * 21.0;
                            let rr = Rect::from_min_size(pos2(cx, cy), vec2(cw, 18.0));
                            if chip(ui, p, &f, rr, pr.key, tr(self.lang, pr.key), false) {
                                clicked = Some(i);
                            }
                        }
                        if let Some(i) = clicked {
                            obj.material = (MAT_PRESETS[i].make)();
                            changed = true;
                        }
                        y += 2.0 * 21.0 + 2.0;
                        let m = &mut obj.material;
                        let mut v = m.albedo.x;
                        if slider(ui, p, &f, x, y, w, "malbr", tr(self.lang, "malbr"), &mut v, 0.0, 1.0, 0.30, |v| format!("{v:.2}")) {
                            m.albedo.x = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.albedo.y;
                        if slider(ui, p, &f, x, y, w, "malbg", tr(self.lang, "malbg"), &mut v, 0.0, 1.0, 0.30, |v| format!("{v:.2}")) {
                            m.albedo.y = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.albedo.z;
                        if slider(ui, p, &f, x, y, w, "malbb", tr(self.lang, "malbb"), &mut v, 0.0, 1.0, 0.30, |v| format!("{v:.2}")) {
                            m.albedo.z = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.noise_amt;
                        if slider(ui, p, &f, x, y, w, "mnoise", tr(self.lang, "mnoise"), &mut v, 0.0, 1.0, 0.30, |v| format!("{v:.2}")) {
                            m.noise_amt = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.bump;
                        if slider(ui, p, &f, x, y, w, "mbump", tr(self.lang, "mbump"), &mut v, 0.0, 1.5, 0.60, |v| format!("{v:.2}")) {
                            m.bump = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.spec;
                        if slider(ui, p, &f, x, y, w, "mspec", tr(self.lang, "mspec"), &mut v, 0.0, 1.5, 0.25, |v| format!("{v:.2}")) {
                            m.spec = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.gloss;
                        if slider(ui, p, &f, x, y, w, "mgloss", tr(self.lang, "mgloss"), &mut v, 1.0, 256.0, 24.0, |v| format!("{v:.0}")) {
                            m.gloss = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.reflect;
                        if slider(ui, p, &f, x, y, w, "mrefl", tr(self.lang, "mrefl"), &mut v, 0.0, 1.0, 0.0, |v| format!("{v:.2}")) {
                            m.reflect = v;
                            changed = true;
                        }
                    }
                    EdTab::Opt => {
                        let m = &mut obj.material;
                        let mut v = m.opacity;
                        if slider(ui, p, &f, x, y, w, "mopac", tr(self.lang, "mopac"), &mut v, 0.0, 1.0, 1.0, |v| format!("{v:.2}")) {
                            m.opacity = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.ior;
                        if slider(ui, p, &f, x, y, w, "mior", tr(self.lang, "mior"), &mut v, 1.0, 2.5, 1.5, |v| format!("{v:.2}")) {
                            m.ior = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.emission.x;
                        if slider(ui, p, &f, x, y, w, "memr", tr(self.lang, "memr"), &mut v, 0.0, 4.0, 0.0, |v| format!("{v:.2}")) {
                            m.emission.x = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.emission.y;
                        if slider(ui, p, &f, x, y, w, "memg", tr(self.lang, "memg"), &mut v, 0.0, 4.0, 0.0, |v| format!("{v:.2}")) {
                            m.emission.y = v;
                            changed = true;
                        }
                        y += 34.0;
                        let mut v = m.emission.z;
                        if slider(ui, p, &f, x, y, w, "memb", tr(self.lang, "memb"), &mut v, 0.0, 4.0, 0.0, |v| format!("{v:.2}")) {
                            m.emission.z = v;
                            changed = true;
                        }
                    }
                }
            } else {
                p.text(
                    pos2(x, y + 4.0),
                    Align2::LEFT_TOP,
                    tr(self.lang, "noobj"),
                    FontId::new(9.5, f.mono.clone()),
                    DIM,
                );
            }
        }

        if changed {
            self.presets_active = None;
            self.auto_full = false;
            self.dirty_since = Some(Instant::now());
        }
    }

    fn paint_footer(&mut self, ui: &Ui, ctx: &egui::Context, p: &Painter, footer: Rect) {
        let f = self.fonts.clone();
        let cy = footer.center().y;
        let mut x = footer.left();

        let full_busy = self.inflight.iter().any(|(_, k)| *k == JobKind::Full);
        let brect = Rect::from_min_size(pos2(x, cy - 19.0), vec2(176.0, 38.0));
        let label = if full_busy {
            tr(self.lang, "rendering").to_string()
        } else {
            format!("{} {FULL_W}×{FULL_H}", tr(self.lang, "render"))
        };
        if button(ui, p, &f, brect, &label, BtnKind::Solid, !full_busy) {
            self.auto_full = false;
            self.start_full(ctx);
        }
        x += 176.0 + 10.0;

        let srect = Rect::from_min_size(pos2(x, cy - 19.0), vec2(118.0, 38.0));
        if button(ui, p, &f, srect, tr(self.lang, "save"), BtnKind::Accent, self.last_rgb.is_some()) {
            self.save_current();
        }
        x += 118.0 + 22.0;

        p.line_segment([pos2(x, cy - 14.0), pos2(x, cy + 14.0)], Stroke::new(1.0, HAIR));
        x += 18.0;

        for pr in PRESETS.iter() {
            let rr = Rect::from_min_size(pos2(x, cy - 13.0), vec2(60.0, 26.0));
            let active = self.presets_active == Some(pr.name);
            if chip(ui, p, &f, rr, pr.name, tr(self.lang, pr.key), active) {
                self.apply_preset(*pr);
            }
            x += 60.0 + 6.0;
        }
        // Язык: чип показывает, на какой переключится (EN <-> RU)
        let lang_r = Rect::from_min_size(pos2(x + 4.0, cy - 13.0), vec2(44.0, 26.0));
        let target = match self.lang {
            Lang::En => "RU",
            Lang::Ru => "EN",
        };
        if chip(ui, p, &f, lang_r, "lang", target, false) {
            self.lang = match self.lang {
                Lang::En => Lang::Ru,
                Lang::Ru => Lang::En,
            };
        }

        // Бэкенды: CPU / GPU (WGSL-порт, WP1) — кликабельны, переключают рендер
        let seg_w = 60.0;
        let cpu_r = Rect::from_min_size(pos2(footer.right() - seg_w * 2.0 - 4.0, cy - 13.0), vec2(seg_w, 26.0));
        let gpu_r = Rect::from_min_size(pos2(footer.right() - seg_w, cy - 13.0), vec2(seg_w, 26.0));
        if seg(ui, p, &f, cpu_r, "CPU", self.backend == 0) && self.backend != 0 {
            self.backend = 0;
            self.auto_full = false;
            self.dirty_since = Some(Instant::now());
        }
        if seg(ui, p, &f, gpu_r, "GPU", self.backend == 1) && self.backend != 1 {
            self.backend = 1;
            self.auto_full = false;
            self.dirty_since = Some(Instant::now());
        }
        p.text(
            pos2(cpu_r.left() - 10.0, cy),
            Align2::RIGHT_CENTER,
            tr(self.lang, "backend"),
            FontId::new(9.0, f.mono.clone()),
            DIM,
        );
    }
}

impl eframe::App for MoraineApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // WP11: undo/redo (Ctrl+Z, Ctrl+Y / Ctrl+Shift+Z) и авто-снимки состояния
        let (mut want_undo, mut want_redo) = (false, false);
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                    if modifiers.ctrl || modifiers.command {
                        match key {
                            egui::Key::Z => {
                                if modifiers.shift {
                                    want_redo = true;
                                } else {
                                    want_undo = true;
                                }
                            }
                            egui::Key::Y => want_redo = true,
                            _ => {}
                        }
                    }
                }
            }
        });
        if want_undo {
            if let Some(prev) = self.undo_stack.pop() {
                self.redo_stack.push(self.doc.clone());
                if self.redo_stack.len() > 32 {
                    self.redo_stack.remove(0);
                }
                self.doc = prev;
                self.last_snap_doc = self.doc.clone();
                self.last_commit = None;
                self.presets_active = None;
                self.auto_full = false;
                self.dirty_since = Some(Instant::now());
                self.toast = Some((tr(self.lang, "undone").to_string(), Instant::now()));
            }
        }
        if want_redo {
            if let Some(next) = self.redo_stack.pop() {
                self.undo_stack.push(self.doc.clone());
                if self.undo_stack.len() > 32 {
                    self.undo_stack.remove(0);
                }
                self.doc = next;
                self.last_snap_doc = self.doc.clone();
                self.last_commit = None;
                self.presets_active = None;
                self.auto_full = false;
                self.dirty_since = Some(Instant::now());
                self.toast = Some((tr(self.lang, "redone").to_string(), Instant::now()));
            }
        }
        // снимок до изменения: если документ отличается от снимка и прошло ≥0.4 с — запомнить шаг
        if self.doc != self.last_snap_doc {
            let ready = self.last_commit.map_or(true, |t| t.elapsed() >= Duration::from_millis(400));
            if ready {
                self.undo_stack.push(self.last_snap_doc.clone());
                if self.undo_stack.len() > 32 {
                    self.undo_stack.remove(0);
                }
                self.redo_stack.clear();
                self.last_commit = Some(Instant::now());
            }
            self.last_snap_doc = self.doc.clone();
        }

        while let Ok(d) = self.rx.try_recv() {
            self.on_done(&ctx, d);
        }

        // дебаунс превью: 170 мс после последней правки
        if let Some(t0) = self.dirty_since {
            if t0.elapsed() >= Duration::from_millis(170) {
                if self.inflight.is_empty() {
                    self.dirty_since = None;
                    self.start_job(&ctx, JobKind::Preview, PREVIEW_W, PREVIEW_H, 2);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(30));
            }
        }
        if !self.inflight.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }

        let rect = ui.max_rect();
        let p = ui.painter().clone();
        p.rect_filled(rect, egui::CornerRadius::ZERO, BG);
        p.rect_stroke(
            rect.shrink(0.5),
            egui::CornerRadius::ZERO,
            Stroke::new(1.0, Color32::from_rgb(0x14, 0x19, 0x1E)),
            StrokeKind::Inside,
        );

        let header = Rect::from_min_size(
            pos2(rect.left() + MARGIN, rect.top() + 16.0),
            vec2(rect.width() - 2.0 * MARGIN, 70.0),
        );
        self.paint_header(&p, header);
        let hline_y = header.bottom() + 8.0;
        p.line_segment(
            [pos2(header.left(), hline_y), pos2(header.right(), hline_y)],
            Stroke::new(1.0, HAIR),
        );

        let footer_h = 64.0;
        let footer = Rect::from_min_max(
            pos2(rect.left() + MARGIN, rect.bottom() - MARGIN - footer_h + 6.0),
            pos2(rect.right() - MARGIN, rect.bottom() - MARGIN + 6.0),
        );
        p.line_segment(
            [pos2(footer.left(), footer.top() - 12.0), pos2(footer.right(), footer.top() - 12.0)],
            Stroke::new(1.0, HAIR),
        );

        let main_top = hline_y + 20.0;
        let main_bot = footer.top() - 26.0;
        let rail_w = 286.0;
        let rail = Rect::from_min_max(
            pos2(rect.left() + MARGIN, main_top),
            pos2(rect.left() + MARGIN + rail_w, main_bot),
        );
        let strip_w = 26.0;
        let edit_w = 306.0;
        let edit = Rect::from_min_max(
            pos2(rect.right() - MARGIN - strip_w - edit_w, main_top),
            pos2(rect.right() - MARGIN - strip_w, main_bot),
        );
        let stage = Rect::from_min_max(
            pos2(rail.right() + 22.0, main_top),
            pos2(edit.left() - 22.0, main_bot),
        );

        self.paint_rail(ui, &p, rail);
        self.paint_stage(ui, &ctx, &p, stage);
        self.paint_editor(ui, &p, edit);
        self.paint_footer(ui, &ctx, &p, footer);

        // вертикальная подпись у правого края (повёрнута на 90°)
        let cap = format!(
            "MORAINE ATELIER · STUDY {:02} · fBm + RIDGED · CLEAN-ROOM · AGPL-3.0",
            self.doc.params.seed
        );
        let galley = p.layout_no_wrap(cap, FontId::new(9.0, self.fonts.mono.clone()), DIM);
        let len = galley.size().x;
        let pos = pos2(rect.right() - 18.0, rect.center().y - len * 0.5);
        p.add(Shape::Text(
            egui::epaint::TextShape::new(pos, galley, DIM).with_angle(std::f32::consts::FRAC_PI_2),
        ));

        // тост над футером
        if let Some((msg, t0)) = self.toast.clone() {
            let age = t0.elapsed().as_secs_f32();
            if age < 5.5 {
                let a = if age > 4.5 { (5.5 - age).max(0.0) } else { 1.0 };
                p.text(
                    pos2(footer.right(), footer.top() - 26.0),
                    Align2::RIGHT_BOTTOM,
                    msg,
                    FontId::new(10.5, self.fonts.mono.clone()),
                    CYAN.gamma_multiply(a),
                );
                ctx.request_repaint_after(Duration::from_millis(80));
            } else {
                self.toast = None;
            }
        }
    }
}

// ───────────────────────────── кастомные виджеты ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum BtnKind {
    Solid,
    Accent,
}

fn section(p: &Painter, f: &Fonts, x: f32, y: f32, w: f32, idx: &str, title: &str) -> f32 {
    p.text(pos2(x, y), Align2::LEFT_TOP, idx, FontId::new(10.0, f.mono.clone()), EMBER);
    p.text(
        pos2(x + 24.0, y),
        Align2::LEFT_TOP,
        title,
        FontId::new(10.0, f.mono.clone()),
        INK,
    );
    p.line_segment([pos2(x, y + 19.0), pos2(x + w, y + 19.0)], Stroke::new(1.0, HAIR));
    32.0
}

/// Слайдер-«арт»: хайрлайн-трек, засечки, заполнение cyan/ember, ромб-бегунок.
/// Двойной клик — сброс к значению по умолчанию. Возвращает true при изменении.
#[allow(clippy::too_many_arguments)]
fn slider(
    ui: &Ui,
    p: &Painter,
    f: &Fonts,
    x: f32,
    y: f32,
    w: f32,
    id: &'static str,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    default: f32,
    fmt: impl Fn(f32) -> String,
) -> bool {
    let row = Rect::from_min_size(pos2(x, y), vec2(w, 32.0));
    let resp = ui.interact(row, ui.make_persistent_id(("mo-slider", id)), Sense::click_and_drag());
    let mut changed = false;

    if resp.double_clicked() && (default - *value).abs() > f32::EPSILON {
        *value = default;
        changed = true;
    }
    let (tx0, tx1) = (x + 6.0, x + w - 6.0);
    if resp.clicked() || resp.dragged() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - tx0) / (tx1 - tx0)).clamp(0.0, 1.0);
            let nv = min + t * (max - min);
            if (nv - *value).abs() > 1e-7 {
                *value = nv;
                changed = true;
            }
        }
    }
    let v = value.clamp(min, max);
    let t = (v - min) / (max - min);
    let ty = y + 22.0;
    let thumb_x = tx0 + t * (tx1 - tx0);
    let active = resp.dragged() || resp.is_pointer_button_down_on();
    let hovered = resp.hovered() || active;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }

    p.text(
        pos2(x, y),
        Align2::LEFT_TOP,
        label,
        FontId::new(10.5, f.mono.clone()),
        if hovered { INK } else { MUTED },
    );
    p.text(
        pos2(x + w, y),
        Align2::RIGHT_TOP,
        fmt(v),
        FontId::new(11.5, f.mono.clone()),
        if active { EMBER } else { INK },
    );

    for i in 0..=4 {
        let tx = tx0 + (tx1 - tx0) * (i as f32 / 4.0);
        let hh = if i % 2 == 0 { 3.0 } else { 1.5 };
        p.line_segment([pos2(tx, ty - hh), pos2(tx, ty + hh)], Stroke::new(1.0, HAIR));
    }
    p.line_segment(
        [pos2(tx0, ty), pos2(tx1, ty)],
        Stroke::new(1.0, Color32::from_rgb(0x2C, 0x35, 0x3E)),
    );
    p.line_segment(
        [pos2(tx0, ty), pos2(thumb_x, ty)],
        Stroke::new(2.0, if active { EMBER } else { CYAN }),
    );
    p.line_segment(
        [pos2(thumb_x, ty - 4.5), pos2(thumb_x, ty + 4.5)],
        Stroke::new(1.0, if active { EMBER } else { INK }),
    );
    let r = if active {
        4.5
    } else if hovered {
        4.0
    } else {
        3.5
    };
    let pts = vec![
        pos2(thumb_x, ty - r),
        pos2(thumb_x + r, ty),
        pos2(thumb_x, ty + r),
        pos2(thumb_x - r, ty),
    ];
    p.add(Shape::convex_polygon(
        pts,
        if active { EMBER } else { INK },
        Stroke::new(1.0, BG),
    ));
    changed
}

fn button(
    ui: &Ui,
    p: &Painter,
    f: &Fonts,
    rect: Rect,
    label: &str,
    kind: BtnKind,
    enabled: bool,
) -> bool {
    let resp = ui.interact(rect, ui.make_persistent_id(("mo-btn", label)), Sense::click());
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let r = egui::CornerRadius::same(2);
    let (bg, border, fg) = match kind {
        BtnKind::Solid => {
            if !enabled {
                (Color32::from_rgb(0x33, 0x39, 0x40), Color32::TRANSPARENT, BG)
            } else if hovered {
                (CYAN, CYAN, BG)
            } else {
                (INK, INK, BG)
            }
        }
        BtnKind::Accent => {
            if !enabled {
                (Color32::TRANSPARENT, HAIR, DIM)
            } else if hovered {
                (CYAN, CYAN, BG)
            } else {
                (Color32::TRANSPARENT, CYAN, CYAN)
            }
        }
    };
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, r, bg);
    }
    if border != Color32::TRANSPARENT {
        p.rect_stroke(rect, r, Stroke::new(1.0, border), StrokeKind::Inside);
    }
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::new(11.0, f.mono.clone()),
        fg,
    );
    enabled && resp.clicked()
}

fn chip(ui: &Ui, p: &Painter, f: &Fonts, rect: Rect, id: &str, label: &str, active: bool) -> bool {
    let resp = ui.interact(rect, ui.make_persistent_id(("mo-chip", id)), Sense::click());
    let hov = resp.hovered();
    let (bd, fg, fill) = if active {
        (CYAN, CYAN, Color32::from_rgb(0x0F, 0x23, 0x27))
    } else if hov {
        (INK, INK, PANEL2)
    } else {
        (HAIR, MUTED, Color32::TRANSPARENT)
    };
    let r = egui::CornerRadius::same(2);
    if fill != Color32::TRANSPARENT {
        p.rect_filled(rect, r, fill);
    }
    p.rect_stroke(rect, r, Stroke::new(1.0, bd), StrokeKind::Inside);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::new(10.0, f.mono.clone()),
        fg,
    );
    if hov {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn seg(ui: &Ui, p: &Painter, f: &Fonts, rect: Rect, label: &str, active: bool) -> bool {
    let resp = ui.interact(rect, ui.make_persistent_id(("mo-seg", label)), Sense::click());
    let hov = resp.hovered();
    let r = egui::CornerRadius::same(2);
    let (bd, fg, fill) = if active {
        (CYAN, CYAN, Color32::from_rgb(0x0F, 0x23, 0x27))
    } else if hov {
        (INK, INK, PANEL2)
    } else {
        (HAIR, MUTED, Color32::TRANSPARENT)
    };
    if fill != Color32::TRANSPARENT {
        p.rect_filled(rect, r, fill);
    }
    p.rect_stroke(rect, r, Stroke::new(1.0, bd), StrokeKind::Inside);
    p.text(rect.center(), Align2::CENTER_CENTER, label, FontId::new(10.0, f.mono.clone()), fg);
    if hov {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    En,
    Ru,
}

fn tr(l: Lang, key: &'static str) -> &'static str {
    let ru = l == Lang::Ru;
    match key {
        "tagline" => if ru { "АТЕЛЬЕ ПРОЦЕДУРНОГО ЛАНДШАФТА — CLEAN-ROOM РЕАЛИЗАЦИЯ — AGPL-3.0" } else { "PROCEDURAL LANDSCAPE ATELIER — CLEAN-ROOM REIMPLEMENTATION — AGPL-3.0" },
        "study" => if ru { "ЭТЮД" } else { "STUDY" },
        "grid" => if ru { "СЕТКА" } else { "GRID" },
        "s01" => if ru { "СОЛНЦЕ" } else { "SUN" },
        "s02" => if ru { "ВОЗДУХ" } else { "AIR" },
        "s03" => if ru { "ЗЕМЛЯ" } else { "LAND" },
        "az" => if ru { "АЗИМУТ" } else { "AZIMUTH" },
        "el" => if ru { "ВЫСОТА" } else { "ELEVATION" },
        "cloud" => if ru { "ОБЛАЧНОСТЬ" } else { "CLOUD COVER" },
        "fog" => if ru { "ТУМАН ×10⁻³" } else { "FOG ×10⁻³" },
        "amb" => if ru { "СВЕТ НЕБА" } else { "AMBIENT" },
        "exp" => if ru { "ЭКСПОЗИЦИЯ" } else { "EXPOSURE" },
        "sea" => if ru { "УРОВЕНЬ МОРЯ" } else { "SEA LEVEL" },
        "seed" => if ru { "ЗЕРНО" } else { "SEED" },
        "note" => if ru { "12 ОКТАВ · ТОЧНОЕ ПОПАДАНИЕ · DDA 2 УРОВНЯ" } else { "12 OCTAVES · EXACT BILINEAR HIT · 2-LEVEL DDA" },
        "placeholder" => if ru { "РЕНДЕР ЭТЮДА…" } else { "RENDERING STUDY…" },
        "rprev" => if ru { "РЕНДЕР ПРЕВЬЮ" } else { "RENDERING PREVIEW" },
        "rframe" => if ru { "РЕНДЕР КАДРА" } else { "RENDERING FRAME" },
        "render" => if ru { "РЕНДЕР" } else { "RENDER" },
        "rendering" => if ru { "РЕНДЕР…" } else { "RENDERING…" },
        "save" => if ru { "СОХРАНИТЬ PNG" } else { "SAVE PNG" },
        "backend" => if ru { "БЭКЕНД" } else { "BACKEND" },
        "dawn" => if ru { "РАССВЕТ" } else { "DAWN" },
        "noon" => if ru { "ПОЛДЕНЬ" } else { "NOON" },
        "dusk" => if ru { "ЗАКАТ" } else { "DUSK" },
        "storm" => if ru { "ШТОРМ" } else { "STORM" },
        "savescene" => if ru { "СОХРАНИТЬ СЦЕНУ → scenes/*.moraine.json" } else { "SAVE SCENE → scenes/*.moraine.json" },
        "objects" => if ru { "ОБЪЕКТЫ" } else { "OBJECTS" },
        "tabshape" => if ru { "ФОРМА" } else { "SHAPE" },
        "tabmat" => if ru { "МАТЕРИАЛ" } else { "MATERIAL" },
        "addsphere" => if ru { "+ СФЕРА" } else { "+ SPHERE" },
        "addbox" => if ru { "+ БОКС" } else { "+ BOX" },
        "delobj" => if ru { "× УДАЛИТЬ" } else { "× DELETE" },
        "kindsphere" => if ru { "СФЕРА" } else { "SPHERE" },
        "kindbox" => if ru { "БОКС" } else { "BOX" },
        "noobj" => if ru { "НЕТ ОБЪЕКТОВ — ДОБАВЬТЕ СПРАВА" } else { "NO OBJECTS — ADD ONE ABOVE" },
        "objx" => "X",
        "objz" => "Z",
        "objy" => if ru { "ВЫСОТА Y" } else { "HEIGHT Y" },
        "objr" => if ru { "РАДИУС" } else { "RADIUS" },
        "objsx" => "SX",
        "objsy" => "SY",
        "objsz" => "SZ",
        "objyaw" => if ru { "ПОВОРОТ Y" } else { "YAW Y" },
        "malbr" => if ru { "АЛЬБЕДО R" } else { "ALBEDO R" },
        "malbg" => if ru { "АЛЬБЕДО G" } else { "ALBEDO G" },
        "malbb" => if ru { "АЛЬБЕДО B" } else { "ALBEDO B" },
        "mnoise" => if ru { "ШУМ АЛЬБЕДО" } else { "NOISE" },
        "mbump" => "BUMP",
        "mspec" => if ru { "БЛИК" } else { "SPECULAR" },
        "mgloss" => if ru { "ГЛЯНЕЦ" } else { "GLOSS" },
        "mrefl" => if ru { "ОТРАЖЕНИЕ" } else { "REFLECT" },
        "tabopt" => if ru { "ОПТИКА" } else { "OPTICS" },
        "mopac" => if ru { "ОПАКОВОСТЬ" } else { "OPACITY" },
        "mior" => if ru { "ПРЕЛОМЛЕНИЕ IOR" } else { "IOR" },
        "memr" => if ru { "ЭМИССИЯ R" } else { "EMISSION R" },
        "memg" => if ru { "ЭМИССИЯ G" } else { "EMISSION G" },
        "memb" => if ru { "ЭМИССИЯ B" } else { "EMISSION B" },
        "glass" => if ru { "СТЕКЛО" } else { "GLASS" },
        "soft" => if ru { "МЯГКОСТЬ" } else { "SUN SOFT" },
        "light" => if ru { "СВЕТ" } else { "LIGHT" },
        "lint" => if ru { "ЯРКОСТЬ" } else { "INTENSITY" },
        "lradius" => if ru { "РАДИУС" } else { "RADIUS" },
        "lcr" => if ru { "СВЕТ R" } else { "LIGHT R" },
        "lcg" => if ru { "СВЕТ G" } else { "LIGHT G" },
        "lcb" => if ru { "СВЕТ B" } else { "LIGHT B" },
        "langle" => if ru { "УГОЛ" } else { "ANGLE" },
        "lsoft" => if ru { "КРАЙ КОНУСА" } else { "CONE EDGE" },
        "lpoint" => if ru { "ТОЧКА" } else { "POINT" },
        "addlight" => if ru { "+ СВЕТ" } else { "+ LIGHT" },
        "kindpoint" => if ru { "ТОЧЕЧНЫЙ" } else { "POINT" },
        "kindspot" => if ru { "ПРОЖЕКТОР" } else { "SPOT" },
        "brushhint" => if ru { "ПКМ — КИСТЬ РЕЛЬЕФА · CTRL+ПКМ — ВНИЗ" } else { "RMB — TERRAIN BRUSH · CTRL+RMB — LOWER" },
        "addcyl" => if ru { "+ ЦИЛ" } else { "+ CYL" },
        "addtree" => if ru { "+ ЕЛЬ" } else { "+ FIR" },
        "objr0" => if ru { "РАДИУС НИЗ" } else { "R BOTTOM" },
        "objr1" => if ru { "РАДИУС ВЕРХ" } else { "R TOP" },
        "objh" => if ru { "ВЫСОТА" } else { "HEIGHT" },
        "objcnt" => if ru { "КОПИИ" } else { "COPIES" },
        "objrad" => if ru { "РАЗБРОС" } else { "SCATTER" },
        "kindcyl" => if ru { "ЦИЛИНДР" } else { "CYLINDER" },
        "kindtree" => if ru { "ЕЛЬ" } else { "FIR" },
        "time" => if ru { "ВРЕМЯ" } else { "TIME" },
        "kindcsg" => if ru { "CSG" } else { "CSG" },
        "csgunion" => if ru { "ОБЪЕДИНЕНИЕ" } else { "UNION" },
        "csgsub" => if ru { "ВЫЧИТАНИЕ" } else { "SUBTRACT" },
        "csgint" => if ru { "ПЕРЕСЕЧЕНИЕ" } else { "INTERSECT" },
        "kindmesh" => if ru { "МЕШ (OBJ)" } else { "MESH (OBJ)" },
        "rays" => if ru { "ЛУЧИ" } else { "SUN RAYS" },
        "style" => if ru { "СТИЛЬ" } else { "STYLE" },
        "st_none" => if ru { "БЕЗ" } else { "NONE" },
        "st_toon" => if ru { "КОМИКС" } else { "TOON" },
        "st_poster" => if ru { "ПОСТЕР" } else { "POSTER" },
        "st_noir" => if ru { "НУАР" } else { "NOIR" },
        "st_blue" => if ru { "ЧЕРТЁЖ" } else { "BLUEPRINT" },
        "st_grain" => if ru { "ПЛЁНКА" } else { "GRAIN" },
        "st_vig" => if ru { "ВИНЬЕТКА" } else { "VIGNETTE" },
        "undone" => if ru { "ОТМЕНЕНО" } else { "UNDONE" },
        "redone" => if ru { "ПОВТОРЕНО" } else { "REDONE" },
        "stone" => if ru { "КАМЕНЬ" } else { "STONE" },
        "sand" => if ru { "ПЕСОК" } else { "SAND" },
        "moss" => if ru { "МОХ" } else { "MOSS" },
        "snow" => if ru { "СНЕГ" } else { "SNOW" },
        "gold" => if ru { "ЗОЛОТО" } else { "GOLD" },
        "lava" => if ru { "ЛАВА" } else { "LAVA" },
        _ => key,
    }
}

fn main() -> eframe::Result {
    // На这台 машине (Intel UHD, Windows 11) дефолтный выбор бэкенда wgpu даёт
    // SIGSEGV (139) на старте; DX12 работает. Поэтому на Windows dx12 — по умолчанию,
    // но пользовательский WGPU_BACKEND (vulkan/gl) не перетираем.
    #[cfg(target_os = "windows")]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        std::env::set_var("WGPU_BACKEND", "dx12");
    }
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("moraine-ui — Moraine Atelier (GUI на egui)

  --gpu   стартовать с GPU-бэкендом (wgpu compute, WP1)
  --ru    стартовать с русской раскладкой (EN <-> RU в футере)
  --help  эта справка");
        return Ok(());
    }
    let start_gpu = if argv.iter().any(|a| a == "--gpu") { 1u8 } else { 0u8 };
    let start_lang = if argv.iter().any(|a| a == "--ru") { Lang::Ru } else { Lang::En };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1420.0, 748.0])
            .with_min_inner_size([1180.0, 700.0])
            .with_title("MORAINE ATELIER — STUDY 07"),
        ..Default::default()
    };
    eframe::run_native(
        "moraine-ui",
        options,
        Box::new(move |cc| Ok(Box::new(MoraineApp::new(cc, start_gpu, start_lang)))),
    )
}
