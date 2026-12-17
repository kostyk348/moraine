//! moraine — CLI-обёртка над библиотекой (бэкенд CPU или GPU).
//! UI: отдельный бинарник `moraine-ui` (крейт ui/, egui).

use std::time::Instant;

use moraine::backend;
use moraine::camera::Camera;
use moraine::image;
use moraine::math::V3;
use moraine::render::RenderConfig;
use moraine::scene::SceneParams;

fn print_help() {
    println!(
        "moraine 0.2.0 — clean-room ландшафтный рендер (CLI; GUI — moraine-ui)\n\
         \n\
         Использование: moraine [опции]\n\
           --out PATH      выходной файл: .png (по умолчанию frame.png) или .ppm\n\
           --w N --h N     разрешение кадра (640x360)\n\
           --spp N         семплов на пиксель (8)\n\
           --terrain N     сетка террейна N×N ячеек, 8..4096 (192)\n\
           --seed N        зерно процедурного рельефа и шума сэмплов (7)\n\
           --backend NAME  cpu (по умолчанию) или gpu (веха M1, пока Err)\n\
           --fog X         плотность тумана, 0 отключает (0.00030)\n\
           --exposure X    экспозиция до тонмаппинга (1.0)\n\
           --threads N     потоков рендера (по числу ядер)\n\
           --dry           отключить воду\n\
           --help          эта справка\n\
         \n\
         Оценка: кадр O(W·H·spp·лучей_на_сэмпл), пересечение рельефа — AABB O(1) +\n\
         блочный DDA O(блоков вдоль луча) + точное квадратное уравнение в ячейке."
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
    let mut params = SceneParams::default();
    let mut backend_name = String::from("cpu");
    let mut threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4);

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let needs_value = matches!(
            a,
            "--out" | "--w" | "--h" | "--spp" | "--terrain" | "--seed" | "--fog" | "--exposure" | "--threads" | "--backend"
        );
        if needs_value {
            let Some(v) = args.get(i + 1) else {
                eprintln!("{a}: нужно значение");
                std::process::exit(2);
            };
            match a {
                "--out" => out = v.clone(),
                "--w" => w = v.parse().unwrap_or_else(|_| die(&format!("--w: не число: {v}"))),
                "--h" => h = v.parse().unwrap_or_else(|_| die(&format!("--h: не число: {v}"))),
                "--spp" => {
                    spp = v.parse().unwrap_or_else(|_| die(&format!("--spp: не число: {v}")));
                    spp = spp.max(1);
                }
                "--terrain" => {
                    let n: usize = v.parse().unwrap_or_else(|_| die(&format!("--terrain: не число: {v}")));
                    params.terrain_n = n.clamp(8, 4096);
                }
                "--seed" => params.seed = v.parse().unwrap_or_else(|_| die(&format!("--seed: не число: {v}"))),
                "--fog" => params.fog = v.parse().unwrap_or_else(|_| die(&format!("--fog: не число: {v}"))),
                "--exposure" => {
                    params.exposure = v.parse().unwrap_or_else(|_| die(&format!("--exposure: не число: {v}")))
                }
                "--threads" => {
                    threads = v.parse().unwrap_or_else(|_| die(&format!("--threads: не число: {v}")));
                    threads = threads.max(1);
                }
                "--backend" => backend_name = v.clone(),
                _ => unreachable!(),
            }
            i += 2;
            continue;
        }
        match a {
            "--dry" => params.water = false,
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

    let t0 = Instant::now();
    let scene = params.build();
    let build_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let cam = Camera {
        pos: V3::new(512.0, 84.0, 1120.0),
        target: V3::new(505.0, 30.0, 400.0),
        fov_y_deg: 50.0,
        aspect: w as f32 / h as f32,
    };
    let cfg = RenderConfig {
        w,
        h,
        spp,
        seed: params.seed,
        threads,
        fog: params.fog,
        exposure: params.exposure,
    };
    let be = backend::by_name(&backend_name);
    println!(
        "moraine: backend {} ({:?}), terrain {n}x{n} cells, cell {:.3}, max_h {:.1}, build {:.1} ms, water {}, seed {}, sun {:.0}°/{:.1}°",
        be.name(),
        be.status(),
        scene.terrain.cell,
        scene.terrain.max_h,
        build_ms,
        params.water,
        params.seed,
        params.sun_az_deg,
        params.sun_el_deg,
        n = params.terrain_n
    );

    let t1 = Instant::now();
    let (rgb, tot) = match be.render(&scene, &cam, &cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("moraine: рендер не выполнен: {e}");
            std::process::exit(1);
        }
    };
    let render_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let t2 = Instant::now();
    let res = if out.to_ascii_lowercase().ends_with(".ppm") {
        image::write_ppm(&out, w, h, &rgb)
    } else {
        image::write_png(&out, w, h, &rgb)
    };
    if let Err(e) = res {
        eprintln!("ошибка записи {out}: {e}");
        std::process::exit(1);
    }
    let write_ms = t2.elapsed().as_secs_f64() * 1000.0;

    let all_rays = tot.rays + tot.shadow_rays;
    let rays_per_px = all_rays as f64 / (w as f64 * h as f64);
    let cells_per_ray = tot.cells as f64 / tot.rays.max(1) as f64;
    let mray = all_rays as f64 / 1e6;
    let mray_s = mray / (render_ms / 1000.0).max(1e-9);
    let px = w * h;
    let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    println!("moraine: {w}x{h} spp {spp} threads {threads} → render {render_ms:.1} ms");
    println!("moraine: лучей {all_rays} ({mray:.2} Mray, {rays_per_px:.1} луч/пиксель, {mray_s:.2} Mray/s на {px} px)");
    println!(
        "moraine: блоков {} ячеек {} ({cells_per_ray:.1} ячеек/луч); png {write_ms:.1} ms; файл {out} ({bytes} байт)",
        tot.blocks, tot.cells
    );
}
