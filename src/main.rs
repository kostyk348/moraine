//! moraine — CLI (v0.4): сцены `*.moraine.json` (WP2), DTE-рельеф (WP3), бэкенды CPU/GPU.
//!
//! Порядок: `--scene` загружает документ (камера + параметры + примитивы), затем
//! явные флаги (`--seed`, `--terrain`, `--fog`, `--exposure`, `--dry`, `--dte-terrain`)
//! накладываются поверх. `--save-scene` пишет текущий документ.

use std::time::Instant;

use moraine::backend;
use moraine::dte;
use moraine::exchange;
use moraine::image;
use moraine::render::RenderConfig;
use moraine::scene::SceneParams;
use moraine::scene_doc::{SceneDoc, FORMAT_VERSION};

fn print_help() {
    println!(
        "moraine 0.14.0 — clean-room ландшафтный рендер (CLI; GUI — moraine-ui)\n\
         \n\
         Использование: moraine [опции]\n\
           --out PATH         выходной файл: .png (frame.png), .ppm, .exr (HALF) или .pfm (f32) — HDR линейный (CPU)\n\
           --w N --h N        разрешение кадра (640x360)\n\
           --spp N            семплов на пиксель (8)\n\
           --scene PATH       загрузить сцену *.moraine.json (формат v1: камера, небо, рельеф, валуны)\n\
           --save-scene PATH  сохранить текущую сцену в *.moraine.json (после применения флагов)\n\
           --time SEC          применить таймлайн сцены (timeline) на момент SEC\n\
           --export-obj PATH   экспорт сцены в Wavefront OBJ (рельеф + примитивы)\n\
           --export-dem PATH   экспорт рельефа в Esri ASCII grid (.asc)\n\
           --style NAME        стиль-постобработка: toon|posterize|noir|blueprint|grain|vignette|none\n\
           --god-rays F        световые лучи от солнца: 0 — выкл, 1 — норма (0..4)\n\
           --dte-terrain      рельеф из DTE-графа (WP3: 16-битная карта высот, канонический RIDGED FIELD)\n\
           --terrain N        сетка террейна N×N ячеек, 8..4096 (192)\n\
           --seed N           зерно процедурного рельефа и шума сэмплов (7)\n\
           --backend NAME     cpu (по умолчанию) или gpu (wgpu compute, WP1)\n\
           --fog X            плотность тумана, 0 отключает (0.00030)\n\
           --exposure X       экспозиция до тонмаппинга (1.0)\n\
           --threads N        потоков рендера CPU (по числу ядер)\n\
           --dry              отключить воду\n\
           --help             эта справка\n\
         \n\
         Схема сцены v2: version, name, camera{{pos,target,fov_y_deg}},\n\
         sky{{sun_az_deg,sun_el_deg,cloud_cover,fog,ambient,exposure}},\n\
         terrain{{seed,n,sea_level,water,materials{{grass,sand,rock,snow,snow_line,rock_slope,rock_rel}}}},\n\
         objects[{{kind:\"sphere\",center,r,material}} | {{kind:\"box\",center,size,yaw_deg,material}}];\n\
         файлы v1 (boulders) читаются."
    );
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(2);
}

fn main() {
    let mut out = String::from("frame.png");
    let mut w = 640usize;
    let mut h = 360usize;
    let mut spp = 8u32;
    let mut backend_name = String::from("cpu");
    let mut threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4);
    let mut scene_path: Option<String> = None;
    let mut save_scene: Option<String> = None;
    // явные переопределения поверх сцены
    let mut ov_seed: Option<u32> = None;
    let mut ov_terrain: Option<usize> = None;
    let mut ov_fog: Option<f32> = None;
    let mut ov_exposure: Option<f32> = None;
    let mut ov_dry = false;
    let mut ov_dte = false;
    let mut style_override: Option<moraine::style::Style> = None;
    let mut god_rays_override: Option<f32> = None;
    let mut time_at: Option<f32> = None;
    let mut export_obj_path: Option<String> = None;
    let mut export_dem_path: Option<String> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let needs_value = matches!(
            a,
            "--out"
                | "--w"
                | "--h"
                | "--spp"
                | "--terrain"
                | "--seed"
                | "--fog"
                | "--exposure"
                | "--threads"
                | "--backend"
                | "--scene"
                | "--save-scene"
                | "--time"
                | "--export-obj"
                | "--export-dem"
                | "--style"
                | "--god-rays"
        );
        if needs_value {
            let Some(v) = args.get(i + 1) else {
                die(&format!("{a}: нужно значение"));
            };
            match a {
                "--out" => out = v.clone(),
                "--w" => w = v.parse().unwrap_or_else(|_| die(&format!("--w: не число: {v}"))),
                "--h" => h = v.parse().unwrap_or_else(|_| die(&format!("--h: не число: {v}"))),
                "--spp" => spp = v.parse::<u32>().unwrap_or_else(|_| die(&format!("--spp: не число: {v}"))).max(1),
                "--terrain" => {
                    let n: usize = v.parse().unwrap_or_else(|_| die(&format!("--terrain: не число: {v}")));
                    ov_terrain = Some(n.clamp(8, 4096));
                }
                "--seed" => ov_seed = Some(v.parse().unwrap_or_else(|_| die(&format!("--seed: не число: {v}")))),
                "--fog" => ov_fog = Some(v.parse().unwrap_or_else(|_| die(&format!("--fog: не число: {v}")))),
                "--exposure" => {
                    ov_exposure = Some(v.parse().unwrap_or_else(|_| die(&format!("--exposure: не число: {v}"))));
                }
                "--threads" => {
                    let n: usize = v.parse().unwrap_or_else(|_| die(&format!("--threads: не число: {v}")));
                    threads = n.max(1);
                }
                "--backend" => backend_name = v.clone(),
                "--scene" => scene_path = Some(v.clone()),
                "--save-scene" => save_scene = Some(v.clone()),
                "--time" => {
                    time_at = Some(v.parse().unwrap_or_else(|_| die(&format!("--time: не число: {v}"))));
                }
                "--export-obj" => export_obj_path = Some(v.clone()),
                "--export-dem" => export_dem_path = Some(v.clone()),
                "--style" => {
                    style_override = Some(moraine::style::Style::parse(v).unwrap_or_else(|| {
                        die(&format!("--style: неизвестный стиль «{v}» (none|toon|posterize|noir|blueprint|grain|vignette)"))
                    }));
                }
                "--god-rays" => {
                    let f: f32 = v.parse().unwrap_or_else(|_| die(&format!("--god-rays: «{v}» не число")));
                    if !(0.0..=4.0).contains(&f) {
                        die("--god-rays: нужно 0..4");
                    }
                    god_rays_override = Some(f);
                }
                _ => unreachable!(),
            }
            i += 2;
            continue;
        }
        match a {
            "--dry" => ov_dry = true,
            "--dte-terrain" => ov_dte = true,
            "--help" | "-h" => {
                print_help();
                return;
            }
            other => {
                eprintln!("неизвестный аргумент: {other} (см. --help)");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    if w == 0 || h == 0 {
        die("размер кадра должен быть больше нуля");
    }

    // 1) документ сцены: из файла или дефолтный (камера STUDY 07, валуны по умолчанию)
    let mut doc = match &scene_path {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .unwrap_or_else(|e| die(&format!("--scene {path}: {e}")));
            let d = SceneDoc::from_json(&text)
                .unwrap_or_else(|e| die(&format!("--scene {path}: {e}")));
            println!("moraine: сцена «{}» загружена из {path} (формат v{FORMAT_VERSION})", d.name);
            d
        }
        None => SceneDoc::from_params(&SceneParams::default()),
    };
    // 2) явные флаги поверх сцены
    if let Some(s) = ov_seed {
        doc.params.seed = s;
    }
    if let Some(n) = ov_terrain {
        doc.params.terrain_n = n;
    }
    if let Some(f) = ov_fog {
        doc.params.fog = f;
    }
    if let Some(e) = ov_exposure {
        doc.params.exposure = e;
    }
    if ov_dry {
        doc.params.water = false;
    }
    if ov_dte {
        doc.params.terrain_dte = Some(dte::ridged_field(doc.params.seed));
    }
    // 3) сохранить итоговую сцену
    if let Some(path) = &save_scene {
        match std::fs::write(path, doc.to_json()) {
            Ok(()) => println!("moraine: сцена сохранена → {path}"),
            Err(e) => die(&format!("--save-scene {path}: {e}")),
        }
    }
    if let Some(st) = style_override {
        doc.style = st;
    }
    if let Some(gr) = god_rays_override {
        doc.params.god_rays = gr;
    }
    if let Some(t) = time_at {
        let Some(tl) = &doc.timeline else {
            die("--time: у сцены нет таймлайна (поле timeline)");
        };
        let dur = tl.duration;
        let keys = tl.keys.len();
        doc = doc.at_time(t);
        println!("moraine: время {t:.3} с (таймлайн {dur:.2} с, ключей {keys})");
    }

    let aspect = w as f32 / h as f32;
    let t0 = Instant::now();
    let (scene, cam) = doc.build(aspect);
    let build_ms = t0.elapsed().as_secs_f64() * 1000.0;
    if let Some(path) = &export_obj_path {
        let e = exchange::export_obj(&scene);
        match std::fs::write(path, &e.text) {
            Ok(()) => println!("moraine: OBJ → {path} ({} вершин, {} граней, {} Б)", e.verts, e.faces, e.text.len()),
            Err(err) => die(&format!("--export-obj {path}: {err}")),
        }
    }
    if let Some(path) = &export_dem_path {
        let asc = exchange::dem_asc(&scene.terrain);
        match std::fs::write(path, &asc) {
            Ok(()) => println!("moraine: DEM → {path} ({}×{} ячеек, {} Б)", scene.terrain.n + 1, scene.terrain.n + 1, asc.len()),
            Err(err) => die(&format!("--export-dem {path}: {err}")),
        }
    }

    let cfg = RenderConfig {
        w,
        h,
        spp,
        seed: doc.params.seed,
        threads,
        fog: doc.params.fog,
        exposure: doc.params.exposure,
    };
    let be = backend::by_name(&backend_name);
    println!(
        "moraine: backend {} ({:?}), сцена «{}», terrain {n}x{n} cells, cell {:.3}, max_h {:.1}, build {:.1} ms, water {}, seed {}, sun {:.1}°/{:.1}°, dte={}, objects {}",
        be.name(),
        be.status(),
        doc.name,
        scene.terrain.cell,
        scene.terrain.max_h,
        build_ms,
        doc.params.water,
        doc.params.seed,
        doc.params.sun_az_deg,
        doc.params.sun_el_deg,
        doc.params.terrain_dte.is_some(),
        scene.objects.len(),
        n = doc.params.terrain_n
    );

    let low = out.to_ascii_lowercase();
    let is_exr = low.ends_with(".exr");
    let is_pfm = low.ends_with(".pfm");
    let want_hdr = is_exr || is_pfm;
    if want_hdr && be.name() != "CPU" {
        eprintln!("moraine: .exr/.pfm — только CPU-бэкенд (--backend cpu)");
        std::process::exit(2);
    }

    let t1 = Instant::now();
    let mut rgb8: Vec<u8> = Vec::new();
    let style_on = doc.style;
    let mut lin: Vec<f32> = Vec::new();
    let tot = if want_hdr {
        let (l, tot) = moraine::render::render_linear(&scene, &cam, &cfg);
        lin = l;
        tot
    } else {
        match be.render(&scene, &cam, &cfg) {
            Ok((v, tot)) => {
                rgb8 = v;
                tot
            }
            Err(e) => {
                eprintln!("moraine: рендер не выполнен: {e}");
                std::process::exit(1);
            }
        }
    };
    let render_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let t2 = Instant::now();
    if style_on != moraine::style::Style::None {
        moraine::style::apply(style_on, w, h, &mut rgb8);
    }
    if doc.params.god_rays > 0.0 && !rgb8.is_empty() {
        if let Some((u, v)) = moraine::fx::sun_screen(&cam, scene.sky.sun_dir) {
            moraine::fx::god_rays(w, h, &mut rgb8, (u, v), doc.params.god_rays, moraine::math::V3::new(1.0, 0.84, 0.58));
        }
    }
    let res = if is_exr {
        moraine::hdr::write_exr(&out, w, h, &lin)
    } else if is_pfm {
        moraine::hdr::write_pfm(&out, w, h, &lin)
    } else if low.ends_with(".ppm") {
        image::write_ppm(&out, w, h, &rgb8).map_err(|e| e.to_string())
    } else {
        image::write_png(&out, w, h, &rgb8).map_err(|e| e.to_string())
    };
    if let Err(e) = res {
        eprintln!("ошибка записи {out}: {e}");
        std::process::exit(1);
    }
    let write_ms = t2.elapsed().as_secs_f64() * 1000.0;
    if want_hdr {
        println!("moraine: HDR линейный буфер (exposure применён, без тонмаппинга): {} f32 на канал", w * h * 3);
    }

    let all_rays = tot.rays + tot.shadow_rays;
    let rays_per_px = all_rays as f64 / (w as f64 * h as f64);
    let cells_per_ray = tot.cells as f64 / tot.rays.max(1) as f64;
    let mray = all_rays as f64 / 1e6;
    let mray_s = mray / (render_ms / 1000.0).max(1e-9);
    let px = w * h;
    let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    if doc.style != moraine::style::Style::None {
        println!("moraine: стиль кадра — {}", doc.style.name());
    }
    println!("moraine: {w}x{h} spp {spp} threads {threads} → render {render_ms:.1} ms");
    println!(
        "moraine: лучей {all_rays} ({mray:.2} Mray, {rays_per_px:.1} луч/пиксель, {mray_s:.2} Mray/s на {px} px)"
    );
    println!(
        "moraine: блоков {} ячеек {} ({cells_per_ray:.1} ячеек/луч); png {write_ms:.1} ms; файл {out} ({bytes} байт)",
        tot.blocks, tot.cells
    );
}
