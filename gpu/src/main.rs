//! moraine-gpu — CLI GPU-бэкенда (WP1) с приёмкой `--compare`:
//! рендерит один кадр на CPU (эталон) и на GPU (wgpu compute) и печатает метрики различия.
//!
//! Критерий WP1 (решение владельца): средняя по пикселям разница max-канала ≤ 2/255
//! и ≥ 99 % пикселей с разницей ≤ 2/255. Код возврата 0 — PASS, 1 — FAIL.

use std::time::Instant;

use moraine::backend::{CpuBackend, RenderBackend};
use moraine::camera::Camera;
use moraine::image;
use moraine::math::V3;
use moraine::render::RenderConfig;
use moraine::scene::SceneParams;
use moraine_gpu::{diff_stats, probe, WgpuBackend};

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(2);
}

fn main() {
    #[cfg(target_os = "windows")]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        std::env::set_var("WGPU_BACKEND", "dx12");
    }

    let mut out = String::from("out/gpu.png");
    let mut w = 640usize;
    let mut h = 360usize;
    let mut spp = 8u32;
    let mut params = SceneParams::default();
    let mut mode = String::from("compare");
    let mut objects_demo = false;
    let mut wp6_demo = false;
    let mut wp7_demo = false;
    let mut tol = 2u8;
    let mut min_pass = 0.99f64;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let needs = matches!(
            a,
            "--out" | "--w" | "--h" | "--spp" | "--terrain" | "--seed" | "--fog" | "--exposure" | "--mode" | "--tol" | "--min-pass"
        );
        if needs {
            let Some(v) = args.get(i + 1) else {
                die(&format!("{a}: нужно значение"));
            };
            match a {
                "--out" => out = v.clone(),
                "--w" => w = v.parse().unwrap_or_else(|_| die("--w: не число")),
                "--h" => h = v.parse().unwrap_or_else(|_| die("--h: не число")),
                "--spp" => spp = v.parse::<u32>().unwrap_or_else(|_| die("--spp: не число")).max(1),
                "--terrain" => params.terrain_n = v.parse::<usize>().unwrap_or_else(|_| die("--terrain: не число")).clamp(8, 4096),
                "--seed" => params.seed = v.parse().unwrap_or_else(|_| die("--seed: не число")),
                "--fog" => params.fog = v.parse().unwrap_or_else(|_| die("--fog: не число")),
                "--exposure" => params.exposure = v.parse().unwrap_or_else(|_| die("--exposure: не число")),
                "--mode" => mode = v.clone(),
                "--tol" => tol = v.parse().unwrap_or_else(|_| die("--tol: не число")),
                "--min-pass" => min_pass = v.parse().unwrap_or_else(|_| die("--min-pass: не число")),
                _ => unreachable!(),
            }
            i += 2;
            continue;
        }
        match a {
            "--dry" => params.water = false,
            "--objects-demo" => objects_demo = true,
            "--wp6-demo" => { objects_demo = true; wp6_demo = true; }
            "--wp7-demo" => wp7_demo = true,
            "--help" | "-h" => {
                println!(
                    "moraine-gpu — GPU-бэкенд Moraine (wgpu compute)\n\
                     \n\
                     --mode compare|cpu|gpu   что делать (compare: CPU vs GPU + метрики, код 0/1)\n\
                     --out PATH               куда писать PNG (по умолчанию out/gpu.png; gpu/compare)\n\
                     --w N --h N              разрешение (640x360)\n\
                     --spp N                  сэмплов на пиксель (8)\n\
                     --terrain N --seed N --fog X --exposure X --dry\n\
                     --objects-demo           демо-объекты: бокс, золотой шар (reflect), стеклянный шар (opacity/ior), лавовый бокс (emission)\n\
                     --wp6-demo               + объекты, точечный свет, прожектор, мягкое солнце 0.9°, env-карта 64×32\n\
                     --wp7-demo               цилиндр, конус, ель с инстансами, камни-инстансы, правки рельефа (raise+flatten)\n\
                     --tol N                  допуск на пиксель в 1/255 (2)\n\
                     --min-pass F             минимальная доля пикселей в допуске (0.99)\n\
                     \n\
                     Критерий WP1: средняя разница max-канала ≤ 2/255 и ≥ 99 % пикселей ≤ 2/255."
                );
                return;
            }
            other => die(&format!("неизвестный аргумент: {other} (см. --help)")),
        }
        i += 1;
    }

    let info = match probe() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("moraine-gpu: {e}");
            std::process::exit(1);
        }
    };
    println!("moraine-gpu: адаптер {info}");
    let scene = if wp7_demo {
        use moraine::material::Material;
        use moraine::scene::{Object, TerrainEdit};
        let mut p7 = params.clone();
        p7.terrain_edits = vec![
            TerrainEdit::Raise { x: 470.0, z: 905.0, radius: 85.0, delta: 16.0 },
            TerrainEdit::Flatten { x: 520.0, z: 880.0, radius: 60.0, target: 38.0, strength: 0.7 },
        ];
        let mut objs = p7.default_objects();
        objs.push(Object::cylinder(
            V3::new(455.0, 22.0, 878.0),
            9.0,
            6.0,
            26.0,
            Material::rock().with_albedo(V3::new(0.34, 0.31, 0.27)),
        ));
        objs.push(Object::cylinder(
            V3::new(500.0, 26.0, 890.0),
            0.5,
            11.0,
            30.0,
            Material::boulder().with_albedo(V3::new(0.30, 0.28, 0.26)),
        ));
        objs.push(Object::tree(V3::new(444.0, 22.0, 896.0), 30.0).with_instances(5, 55.0, 11));
        objs.push(Object::sphere(V3::new(548.0, 22.0, 884.0), 4.5, Material::boulder()).with_instances(10, 70.0, 5));
        p7.build_with_objects(objs)
    } else if objects_demo {
        use moraine::material::Material;
        use moraine::scene::Object;
        let mut objs = params.default_objects();
        objs.push(Object::boxx(
            V3::new(480.0, 20.0, 900.0),
            V3::new(12.0, 9.0, 8.0),
            25.0,
            Material {
                albedo: V3::new(0.35, 0.33, 0.30),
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
            },
        ));
        objs.push(Object::sphere(
            V3::new(532.0, 27.0, 915.0),
            11.0,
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
            },
        ));
        objs.push(Object::sphere(
            V3::new(462.0, 29.0, 886.0),
            12.0,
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
            },
        ));
        objs.push(Object::boxx(
            V3::new(586.0, 20.0, 934.0),
            V3::new(10.0, 7.0, 10.0),
            -15.0,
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
            },
        ));
        let mut scene = params.clone().build_with_objects(objs);
        if wp6_demo {
            use moraine::scene::Light;
            let mut p2 = params.clone();
            p2.sun_soft_deg = 0.9;
            let mut l1 = Light::point(V3::new(470.0, 58.0, 860.0), V3::new(1.0, 0.72, 0.42), 6.0, 70.0);
            l1.radius = 70.0;
            let l2 = Light::spot(
                V3::new(560.0, 92.0, 950.0),
                V3::new(-0.35, -0.8, -0.45),
                34.0,
                14.0,
                V3::new(0.55, 0.8, 1.0),
                9.0,
                180.0,
            );
            p2.lights = vec![l1, l2];
            p2.env = Some(std::sync::Arc::new(moraine::env::EnvMap::gradient(64, 32)));
            scene = p2.build_with_objects(scene.objects.iter().map(|o| {
                let mut c = o.clone();
                c.mat_idx = 0;
                c
            }).collect());
        }
        scene
    } else {
        params.build()
    };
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
        threads: 1, // не используется GPU-путём; CPU-путь ниже получает свои потоки
        fog: params.fog,
        exposure: params.exposure,
    };
    let cpu_cfg = RenderConfig {
        threads: std::thread::available_parallelism().map(|v| v.get()).unwrap_or(4),
        ..cfg
    };
    println!(
        "moraine-gpu: {w}x{h} spp {spp} terrain {}² seed {} water {}",
        params.terrain_n, params.seed, params.water
    );

    let gpu = WgpuBackend;
    let cpu = CpuBackend;

    match mode.as_str() {
        "cpu" => {
            let t = Instant::now();
            let (rgb, tot) = cpu.render(&scene, &cam, &cpu_cfg).expect("CPU");
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            let _ = std::fs::create_dir_all("out");
            image::write_png(&out, w, h, &rgb).expect("png");
            println!(
                "cpu: {ms:.1} ms, {} лучей, {:.2} Mray/s → {out}",
                tot.rays + tot.shadow_rays,
                (tot.rays + tot.shadow_rays) as f64 / 1e6 / (ms / 1000.0).max(1e-9)
            );
        }
        "gpu" => {
            let t = Instant::now();
            match gpu.render(&scene, &cam, &cfg) {
                Ok((rgb, _tot)) => {
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    let _ = std::fs::create_dir_all("out");
                    image::write_png(&out, w, h, &rgb).expect("png");
                    println!(
                        "gpu: {ms:.1} ms (первичных {} сэмплов, {:.2} Мсэмпл/с) → {out}",
                        w * h * spp as usize,
                        (w * h) as f64 * spp as f64 / 1e6 / (ms / 1000.0).max(1e-9)
                    );
                }
                Err(e) => {
                    eprintln!("gpu: {e}");
                    std::process::exit(1);
                }
            }
        }
        "kinds" => {
            let cpu_k = moraine_gpu::classify_cpu(&scene, &cam, w, h);
            let gpu_k = match gpu.render_kinds(&scene, &cam, w, h) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("gpu: {e}");
                    std::process::exit(1);
                }
            };
            let mut conf = [[0u64; 4]; 4];
            let mut bad: Vec<(usize, usize, u8, u8)> = Vec::new();
            for i in 0..w * h {
                let a = (cpu_k[i * 3] / 80) as usize;
                let b = (gpu_k[i * 3] / 80) as usize;
                conf[a][b] += 1;
                if a != b {
                    bad.push((i % w, i / w, a as u8, b as u8));
                }
            }
            let names = ["sky", "terrain", "sphere", "water"];
            println!("kinds: cpu→gpu матрица (строка cpu, столбец gpu):");
            println!("        gpu:  sky  terr  sph   water");
            for a in 0..4 {
                println!(
                    "  cpu {:<6} {:5} {:5} {:5} {:5}",
                    names[a], conf[a][0], conf[a][1], conf[a][2], conf[a][3]
                );
            }
            println!("kinds: расхождений {} из {} ({:.2}%)", bad.len(), w * h, 100.0 * bad.len() as f64 / (w * h) as f64);
            for (x, y, a, b) in bad.iter().take(12) {
                println!("  пиксель ({x},{y}): cpu {} → gpu {}", names[*a as usize], names[*b as usize]);
            }
            let _ = std::fs::create_dir_all("out");
            image::write_png("out/kinds-cpu.png", w, h, &cpu_k).expect("png");
            image::write_png("out/kinds-gpu.png", w, h, &gpu_k).expect("png");
        }
        _ => {
            let t_cpu = Instant::now();
            let (rgb_cpu, tot_cpu) = cpu.render(&scene, &cam, &cpu_cfg).expect("CPU");
            let cpu_ms = t_cpu.elapsed().as_secs_f64() * 1000.0;

            let t_gpu = Instant::now();
            let (rgb_gpu, _tot_gpu) = match gpu.render(&scene, &cam, &cfg) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("gpu: {e}");
                    std::process::exit(1);
                }
            };
            let gpu_ms = t_gpu.elapsed().as_secs_f64() * 1000.0;

            let (mean, maxd, pass_frac, gt8) = diff_stats(&rgb_cpu, &rgb_gpu, tol);
            let passed = mean <= tol as f64 && pass_frac >= min_pass;
            let _ = std::fs::create_dir_all("out");
            image::write_png(&out, w, h, &rgb_gpu).expect("png");

            let cpu_mray = (tot_cpu.rays + tot_cpu.shadow_rays) as f64 / 1e6;
            println!(
                "cpu: {cpu_ms:.1} ms ({cpu_mray:.2} Mray, {:.2} Mray/s)",
                cpu_mray / (cpu_ms / 1000.0).max(1e-9)
            );
            println!(
                "gpu: {gpu_ms:.1} ms ({:.2}× быстрее CPU по кадру; первичных сэмплов {:.2} M)",
                cpu_ms / gpu_ms.max(1e-9),
                (w * h) as f64 * spp as f64 / 1e6
            );
            println!(
                "diff: средняя по пикселям max-канала = {mean:.3}/255, максимум = {maxd}, пикселей ≤ {tol}: {:.3} %, > 8: {:.3} %",
                100.0 * pass_frac,
                100.0 * gt8
            );
            println!(
                "criterion: средняя ≤ {tol} И доля ≤ {tol} ≥ {:.1} % → {}",
                100.0 * min_pass,
                if passed { "PASS" } else { "FAIL" }
            );
            println!("png (gpu): {out}");
            if !passed {
                std::process::exit(1);
            }
        }
    }
}
