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
use moraine::camera::Camera;
use moraine::math::V3;
use moraine::render::{RenderConfig, Totals};
use moraine::scene::SceneParams;
use moraine::scene_doc::SceneDoc;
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
    params: SceneParams,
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

fn worker(ctx: egui::Context, rx: Receiver<Job>, tx: Sender<Done>) {
    for job in rx {
        let scene = job.params.build();
        let cam = Camera {
            pos: V3::new(512.0, 84.0, 1120.0),
            target: V3::new(505.0, 30.0, 400.0),
            fov_y_deg: 50.0,
            aspect: job.w as f32 / job.h as f32,
        };
        let cfg = RenderConfig {
            w: job.w,
            h: job.h,
            spp: job.spp,
            seed: job.params.seed,
            threads: job.threads,
            fog: job.params.fog,
            exposure: job.params.exposure,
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
            Ok((rgb, totals)) => {
                done.rgb = rgb;
                done.totals = totals;
                if job.kind == JobKind::Full {
                    let _ = std::fs::create_dir_all("out");
                    let path = format!(
                        "out/study-{:02}-{}x{}spp{}.png",
                        job.params.seed, job.w, job.h, job.spp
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
    params: SceneParams,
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
        // Стартовая сцена: scenes/start.moraine.json (если лежит рядом) — WP2
        let mut params = SceneParams::default();
        if let Ok(txt) = std::fs::read_to_string("scenes/start.moraine.json") {
            if let Ok(doc) = SceneDoc::from_json(&txt) {
                params = doc.params;
            }
        }
        MoraineApp {
            params,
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
            params: self.params.clone(),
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
        let path = format!("out/shot-seed{:02}-{w}x{h}.png", self.params.seed);
        match moraine::image::write_png(&path, w, h, &rgb) {
            Ok(()) => self.toast = Some((format!("→ {path}"), Instant::now())),
            Err(e) => self.toast = Some((format!("(!) png: {e}"), Instant::now())),
        }
    }

    fn apply_preset(&mut self, pr: Preset) {
        self.params.sun_az_deg = pr.az;
        self.params.sun_el_deg = pr.el;
        self.params.cloud_cover = pr.cloud;
        self.params.fog = pr.fog;
        self.params.ambient = pr.ambient;
        self.params.exposure = pr.exposure;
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
            format!("{} {:02}", tr(self.lang, "study"), self.params.seed),
            FontId::new(34.0, f.display.clone()),
            EMBER,
        );
        p.text(
            pos2(header.right(), header.top() + 46.0),
            Align2::RIGHT_TOP,
            format!(
                "{} {}² · HALF-FLOAT · {}",
                tr(self.lang, "grid"),
                self.params.terrain_n,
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

        let mut v = self.params.sun_az_deg;
        if slider(ui, p, &f, x, y, w, "az", tr(self.lang, "az"), &mut v, 0.0, 360.0, 128.0, |v| {
            format!("{v:.0}°")
        }) {
            self.params.sun_az_deg = v;
            changed = true;
        }
        y += 44.0;

        let mut v = self.params.sun_el_deg;
        if slider(ui, p, &f, x, y, w, "el", tr(self.lang, "el"), &mut v, 3.0, 80.0, 23.6, |v| {
            format!("{v:.1}°")
        }) {
            self.params.sun_el_deg = v;
            changed = true;
        }
        y += 52.0;

        y += section(p, &f, x, y, w, "02", tr(self.lang, "s02"));

        let mut v = self.params.cloud_cover;
        if slider(ui, p, &f, x, y, w, "cloud", tr(self.lang, "cloud"), &mut v, 0.0, 1.0, 0.34, |v| {
            format!("{v:.2}")
        }) {
            self.params.cloud_cover = v;
            changed = true;
        }
        y += 44.0;

        let mut v = self.params.fog * 1000.0;
        if slider(ui, p, &f, x, y, w, "fog", tr(self.lang, "fog"), &mut v, 0.0, 1.2, 0.30, |v| {
            format!("{v:.2}")
        }) {
            self.params.fog = v / 1000.0;
            changed = true;
        }
        y += 44.0;

        let mut v = self.params.ambient;
        if slider(ui, p, &f, x, y, w, "amb", tr(self.lang, "amb"), &mut v, 0.05, 0.55, 0.22, |v| {
            format!("{v:.2}")
        }) {
            self.params.ambient = v;
            changed = true;
        }
        y += 44.0;

        let mut v = self.params.exposure;
        if slider(ui, p, &f, x, y, w, "exp", tr(self.lang, "exp"), &mut v, 0.6, 1.6, 1.0, |v| {
            format!("{v:.2}")
        }) {
            self.params.exposure = v;
            changed = true;
        }
        y += 52.0;

        y += section(p, &f, x, y, w, "03", tr(self.lang, "s03"));

        let mut v = self.params.sea_level;
        if slider(ui, p, &f, x, y, w, "sea", tr(self.lang, "sea"), &mut v, 0.0, 40.0, 14.0, |v| {
            format!("{v:.1}")
        }) {
            self.params.sea_level = v;
            changed = true;
        }
        y += 44.0;

        let mut v = self.params.seed as f32;
        if slider(ui, p, &f, x, y, w, "seed", tr(self.lang, "seed"), &mut v, 1.0, 60.0, 7.0, |v| {
            format!("{:02}", v.round() as u32)
        }) {
            let s = (v.round() as u32).clamp(1, 60);
            if s != self.params.seed {
                self.params.seed = s;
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
            let doc = SceneDoc::from_params(&self.params);
            let _ = std::fs::create_dir_all("scenes");
            let path = format!("scenes/study-{:02}.moraine.json", self.params.seed);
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

    fn paint_stage(&self, ui: &Ui, p: &Painter, stage: Rect) {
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

        // подписи под кадром
        let cap_y = stage.bottom() - pad - 13.0;
        p.text(
            pos2(stage.left() + pad, cap_y),
            Align2::LEFT_TOP,
            format!(
                "{} {:02} — fBm + RIDGED · {} {:.1}",
                tr(self.lang, "study"),
                self.params.seed,
                tr(self.lang, "sea"),
                self.params.sea_level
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
        let _ = ui;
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
        let stage = Rect::from_min_max(
            pos2(rail.right() + 22.0, main_top),
            pos2(rect.right() - MARGIN - strip_w, main_bot),
        );

        self.paint_rail(ui, &p, rail);
        self.paint_stage(ui, &p, stage);
        self.paint_footer(ui, &ctx, &p, footer);

        // вертикальная подпись у правого края (повёрнута на 90°)
        let cap = format!(
            "MORAINE ATELIER · STUDY {:02} · fBm + RIDGED · CLEAN-ROOM · AGPL-3.0",
            self.params.seed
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
    let row = Rect::from_min_size(pos2(x, y), vec2(w, 38.0));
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
    let ty = y + 27.0;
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
        let hh = if i % 2 == 0 { 4.0 } else { 2.5 };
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
        [pos2(thumb_x, ty - 6.0), pos2(thumb_x, ty + 6.0)],
        Stroke::new(1.0, if active { EMBER } else { INK }),
    );
    let r = if active {
        6.0
    } else if hovered {
        5.5
    } else {
        4.5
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
        "savescene" => if ru { "СОХРАНИТЬ СЦЕНУ → scenes/study-NN.moraine.json" } else { "SAVE SCENE → scenes/study-NN.moraine.json" },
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
            .with_inner_size([1360.0, 800.0])
            .with_min_inner_size([1080.0, 680.0])
            .with_title("MORAINE ATELIER — STUDY 07"),
        ..Default::default()
    };
    eframe::run_native(
        "moraine-ui",
        options,
        Box::new(move |cc| Ok(Box::new(MoraineApp::new(cc, start_gpu, start_lang)))),
    )
}
