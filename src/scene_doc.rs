//! Формат сцены `*.moraine.json` v2 (WP4; чтение v1 сохранено). Своя сериализация без
//! зависимостей: мини-JSON (парсер + писатель) и строгая валидация схемы с путями ошибок.
//!
//! Схема v2:
//! ```json
//! { "version": 2, "name": "study-07",
//!   "camera":  { "pos": [x,y,z], "target": [x,y,z], "fov_y_deg": 50 },
//!   "sky":     { "sun_az_deg": 140.0, "sun_el_deg": 13.0, "cloud_cover": 0.38,
//!                "fog": 0.00025, "ambient": 0.18, "exposure": 1.0 },
//!   "terrain": { "seed": 7, "n": 192, "sea_level": 14, "water": true,
//!                "materials": { "snow_line": [0.68, 0.86], "rock_slope": [0.22, 0.5],
//!                               "rock_rel": [0.45, 0.8],
//!                               "grass": {mat}, "sand": {mat}, "rock": {mat}, "snow": {mat} } },
//!   "objects": [
//!     { "kind": "sphere", "center": [x,y,z], "r": 10, "material": {mat} },
//!     { "kind": "box", "center": [x,y,z], "size": [hx,hy,hz], "yaw_deg": 0, "material": {mat} } ] }
//! ```
//! `{mat}` = `{"albedo": [r,g,b], "noise_scale": .0, "noise_amt": .0, "bump": .0,
//!              "bump_scale": .1, "spec": .0, "gloss": 48.0, "reflect": .0, "emission": [0,0,0]}`
//! (в JSON все поля материала необязательны, кроме явно указанных — остальные из Material::default()).
//! v1 (только чтение): `boulders: [{c, r, albedo}]` без материалов террейна.
//! Неизвестные поля — ошибка. `.bry/.br6` сознательно не поддерживается (см. DECISION.md).

use crate::camera::Camera;
use crate::material::{Material, TerrainMaterials};
use crate::math::V3;
use crate::anim::{self, Key, Timeline};
use crate::style::Style;
use crate::scene::{Ball, BoolOp, CsgPrim, InstancesSpec, Lattice, MetaballGroup, Light, LightKind, TerrainEdit, Object, Scene, SceneParams, Shape};

pub const FORMAT_VERSION: u32 = 2;
pub const MIN_VERSION: u32 = 1;
pub const DEFAULT_SCENE_NAME: &str = "study-07";
pub const MAX_OBJECTS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct CameraSpec {
    pub pos: [f32; 3],
    pub target: [f32; 3],
    pub fov_y_deg: f32,
}

impl CameraSpec {
    /// Камера исходного кадра STUDY 07.
    pub fn study07() -> Self {
        CameraSpec {
            pos: [512.0, 84.0, 1120.0],
            target: [505.0, 30.0, 400.0],
            fov_y_deg: 50.0,
        }
    }
    pub fn to_camera(&self, aspect: f32) -> Camera {
        Camera {
            pos: V3::new(self.pos[0], self.pos[1], self.pos[2]),
            target: V3::new(self.target[0], self.target[1], self.target[2]),
            fov_y_deg: self.fov_y_deg,
            aspect,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneDoc {
    pub name: String,
    pub camera: CameraSpec,
    pub params: SceneParams,
    pub objects: Vec<Object>,
    /// Путь к карте окружения (.pfm/.exr) из поля корня `env`; грузится в `build`.
    pub env_path: Option<String>,
    /// Путь к DEM-файлу (.asc) из `terrain.dem`; грузится в `build`.
    pub dem_path: Option<String>,
    /// Таймлайн анимации (WP8, узел 28): ключи камеры/солнца/экспозиции.
    pub timeline: Option<Timeline>,
    /// Стиль-постобработка кадра (WP11); None — без стилизации.
    pub style: Style,
}

impl SceneDoc {
    /// Документ из текущих параметров: камера STUDY 07, объекты по умолчанию.
    pub fn from_params(p: &SceneParams) -> Self {
        SceneDoc {
            name: DEFAULT_SCENE_NAME.to_string(),
            camera: CameraSpec::study07(),
            params: p.clone(),
            objects: p.default_objects(),
            env_path: None,
            dem_path: None,
            timeline: None,
            style: Style::None,
        }
    }

    /// Собрать Scene + Camera (aspect — от кадра). Если задан `env` и params.env пуст —
    /// карта окружения читается здесь; ошибка чтения печатается и не валит сцену.
    pub fn build(&self, aspect: f32) -> (Scene, Camera) {
        let mut p = self.params.clone();
        if p.env.is_none() {
            if let Some(path) = &self.env_path {
                match crate::env::EnvMap::from_file(path) {
                    Ok(e) => p.env = Some(std::sync::Arc::new(e)),
                    Err(err) => eprintln!("moraine: env «{path}»: {err} — пропущено"),
                }
            }
        }
        if p.dem.is_none() {
            if let Some(path) = &self.dem_path {
                let loaded = std::fs::read_to_string(path)
                    .map_err(|e| format!("{path}: {e}"))
                    .and_then(|t| crate::exchange::parse_dem_asc(&t));
                match loaded {
                    Ok(d) => p.dem = Some(std::sync::Arc::new(d)),
                    Err(err) => eprintln!("moraine: dem «{path}»: {err} — пропущено"),
                }
            }
        }
        let mut objs = self.objects.clone();
        for o in objs.iter_mut() {
            if let Shape::Mesh { file } = &o.shape {
                let f = file.clone();
                o.shape = match crate::mesh::load_cached(&f) {
                    Ok(m) => Shape::MeshData(m),
                    Err(e) => {
                        eprintln!("moraine: mesh «{f}»: {e} — пропущено");
                        Shape::MeshData(std::sync::Arc::new(crate::mesh::Mesh::empty(&f)))
                    }
                };
            }
        }
        (
            p.build_with_objects(objs),
            self.camera.to_camera(aspect),
        )
    }

    /// Документ на момент времени t: если есть таймлайн — камера, солнце и экспозиция
    /// интерполируются по ключам; иначе возвращается копия без изменений.
    pub fn at_time(&self, t: f32) -> SceneDoc {
        let mut d = self.clone();
        if let Some(tl) = &self.timeline {
            let s = anim::sample(&tl.keys, t);
            if let Some(v) = s.sun_az_deg {
                d.params.sun_az_deg = v;
            }
            if let Some(v) = s.sun_el_deg {
                d.params.sun_el_deg = v;
            }
            if let Some(v) = s.exposure {
                d.params.exposure = v;
            }
            if let Some(v) = s.cam_pos {
                d.camera.pos = v;
            }
            if let Some(v) = s.cam_target {
                d.camera.target = v;
            }
        }
        d
    }

    /// Сериализация в JSON (детерминированный порядок полей, короткая запись f32).
    pub fn to_json(&self) -> String {
        let p = &self.params;
        let tm = &p.terrain_materials;
        let mut s = String::new();
        s.push_str("{\n");
        s.push_str(&format!("  \"version\": {FORMAT_VERSION},\n"));
        s.push_str(&format!("  \"name\": \"{}\",\n", esc(&self.name)));
        s.push_str(&format!(
            "  \"camera\": {{\"pos\": [{}, {}, {}], \"target\": [{}, {}, {}], \"fov_y_deg\": {}}},\n",
            self.camera.pos[0], self.camera.pos[1], self.camera.pos[2],
            self.camera.target[0], self.camera.target[1], self.camera.target[2],
            self.camera.fov_y_deg
        ));
        s.push_str(&format!(
            "  \"sky\": {{\"sun_az_deg\": {}, \"sun_el_deg\": {}, \"cloud_cover\": {}, \"fog\": {}, \"ambient\": {}, \"exposure\": {}, \"sun_soft_deg\": {}{}}},\n",
            p.sun_az_deg, p.sun_el_deg, p.cloud_cover, p.fog, p.ambient, p.exposure, p.sun_soft_deg,
            if p.god_rays > 0.0 { format!(", \"god_rays\": {}", p.god_rays) } else { String::new() }
        ));
        s.push_str(&format!(
            "  \"terrain\": {{\"seed\": {}, \"n\": {}, \"sea_level\": {}, \"water\": {}{},\n    \"materials\": {{\"snow_line\": [{}, {}], \"rock_slope\": [{}, {}], \"rock_rel\": [{}, {}],\n",
            p.seed, p.terrain_n, p.sea_level, p.water,
            match &self.dem_path {
                Some(dp) => format!(", \"dem\": \"{}\", \"dem_scale\": {}", esc(dp), p.dem_scale),
                None => String::new(),
            },
            tm.snow_lo, tm.snow_hi, tm.rock_slope_lo, tm.rock_slope_hi, tm.rock_rel_lo, tm.rock_rel_hi
        ));
        for (i, (name, m)) in [("grass", &tm.grass), ("sand", &tm.sand), ("rock", &tm.rock), ("snow", &tm.snow)]
            .iter()
            .enumerate()
        {
            let sep = if i == 3 { "" } else { "," };
            s.push_str(&format!("      \"{name}\": {}{sep}\n", mat_json(m)));
        }
        if p.terrain_edits.is_empty() {
            s.push_str("    }},\n");
        } else {
            s.push_str("    },\n    \"edits\": [");
            for (i, e) in p.terrain_edits.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str("\n      ");
                s.push_str(&edit_json(e));
            }
            s.push_str("\n    ]},\n");
        }
        s.push_str("  \"objects\": [");
        for (i, o) in self.objects.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("\n    ");
            match o.shape {
                Shape::Sphere { r } => {
                    s.push_str(&format!(
                        "{{\"kind\": \"sphere\", \"center\": [{}, {}, {}], \"r\": {}, \"material\": {}{}}}",
                        o.c.x, o.c.y, o.c.z, r, mat_json(&o.material), inst_json(o)
                    ));
                }
                Shape::Box { half } => {
                    s.push_str(&format!(
                        "{{\"kind\": \"box\", \"center\": [{}, {}, {}], \"size\": [{}, {}, {}], \"yaw_deg\": {}, \"material\": {}{}}}",
                        o.c.x, o.c.y, o.c.z, half.x, half.y, half.z, o.yaw_deg, mat_json(&o.material), inst_json(o)
                    ));
                }
                Shape::Cylinder { r0, r1, h } => {
                    s.push_str(&format!(
                        "{{\"kind\": \"cylinder\", \"center\": [{}, {}, {}], \"r0\": {}, \"r1\": {}, \"h\": {}, \"material\": {}{}}}",
                        o.c.x, o.c.y, o.c.z, r0, r1, h, mat_json(&o.material), inst_json(o)
                    ));
                }
                Shape::Tree { h } => {
                    s.push_str(&format!(
                        "{{\"kind\": \"tree\", \"center\": [{}, {}, {}], \"height\": {}{}}}",
                        o.c.x, o.c.y, o.c.z, h, inst_json(o)
                    ));
                }
                Shape::Csg { op, ref a, ref b } => {
                    s.push_str(&format!(
                        "{{\"kind\": \"csg\", \"op\": \"{}\", \"a\": {}, \"b\": {}, \"material\": {}{}}}",
                        op_str(op),
                        prim_json(a),
                        prim_json(b),
                        mat_json(&o.material),
                        inst_json(o)
                    ));
                }
                Shape::Mesh { ref file } => {
                    s.push_str(&format!(
                        "{{\"kind\": \"mesh\", \"center\": [{}, {}, {}], \"file\": \"{}\", \"yaw_deg\": {}, \"material\": {}{}}}",
                        o.c.x, o.c.y, o.c.z, esc(file), o.yaw_deg, mat_json(&o.material), inst_json(o)
                    ));
                }
                Shape::MeshData(_) => s.push_str("null"),
            }
        }
        if !self.objects.is_empty() {
            s.push_str("\n  ");
        }
        s.push(']');
        if !p.lights.is_empty() {
            s.push_str(",\n  \"lights\": [");
            for (i, l) in p.lights.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str("\n    ");
                s.push_str(&light_json(l));
            }
            s.push_str("\n  ]");
        }
        if let Some(e) = &self.env_path {
            s.push_str(&format!(",\n  \"env\": \"{}\"", esc(e)));
        }
        if self.style != Style::None {
            s.push_str(&format!(",\n  \"style\": \"{}\"", self.style.name()));
        }
        if !p.metaballs.is_empty() {
            s.push_str(",\n  \"metaballs\": [");
            for (i, g) in p.metaballs.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str("\n    ");
                s.push_str(&metaball_json(g));
            }
            s.push_str("\n  ]");
        }
        if let Some(tl) = &self.timeline {
            s.push_str(&format!(",\n  \"timeline\": {{\"duration\": {}, \"keys\": [", tl.duration));
            for (i, k) in tl.keys.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str("\n    ");
                s.push_str(&key_json(k));
            }
            s.push_str("\n  ]}");
        }
        s.push_str("\n}\n");
        s
    }

    /// Разбор JSON со строгой проверкой схемы (v1 и v2). Ошибка — с путём до поля.
    pub fn from_json(text: &str) -> Result<SceneDoc, String> {
        let root = parse_json(text)?;
        let o = as_obj(&root, "корень")?;
        let ver = want_num(o, "version", "корень")?;
        if ver.fract() != 0.0 || ver < MIN_VERSION as f32 || ver > FORMAT_VERSION as f32 {
            return Err(format!(
                "версия {} не поддерживается (поддерживаются {MIN_VERSION}..{FORMAT_VERSION})",
                trim_num(ver)
            ));
        }
        let v2 = ver == 2.0;
        if v2 {
            check_keys(o, &["version", "name", "camera", "sky", "terrain", "objects", "lights", "env", "timeline", "metaballs", "style"], "корень")?;
        } else {
            check_keys(o, &["version", "name", "camera", "sky", "terrain", "boulders", "lights", "env", "timeline", "metaballs", "style"], "корень")?;
        }
        let name = match get(o, "name") {
            Some(J::Str(s)) => s.clone(),
            Some(J::Num(n)) => trim_num(*n as f32),
            Some(_) => return Err("корень.name: ожидалась строка".to_string()),
            None => DEFAULT_SCENE_NAME.to_string(),
        };

        let mut camera = CameraSpec::study07();
        if let Some(c) = get(o, "camera") {
            let co = as_obj(c, "camera")?;
            check_keys(co, &["pos", "target", "fov_y_deg"], "camera")?;
            camera.pos = want_vec3(co, "pos", "camera")?;
            camera.target = want_vec3(co, "target", "camera")?;
            camera.fov_y_deg = opt_num(co, "fov_y_deg", camera.fov_y_deg, "camera")?;
            if !(5.0..=140.0).contains(&camera.fov_y_deg) {
                return Err(format!("camera.fov_y_deg: {} вне 5..140", trim_num(camera.fov_y_deg)));
            }
        }

        let mut p = SceneParams::default();
        if let Some(sk) = get(o, "sky") {
            let so = as_obj(sk, "sky")?;
            check_keys(
                so,
                &["sun_az_deg", "sun_el_deg", "cloud_cover", "fog", "ambient", "exposure", "sun_soft_deg", "god_rays"],
                "sky",
            )?;
            p.sun_az_deg = opt_num(so, "sun_az_deg", p.sun_az_deg, "sky")?;
            p.sun_el_deg = opt_num(so, "sun_el_deg", p.sun_el_deg, "sky")?;
            p.cloud_cover = opt_num(so, "cloud_cover", p.cloud_cover, "sky")?;
            p.fog = opt_num(so, "fog", p.fog, "sky")?;
            p.ambient = opt_num(so, "ambient", p.ambient, "sky")?;
            p.exposure = opt_num(so, "exposure", p.exposure, "sky")?;
            p.sun_soft_deg = opt_num(so, "sun_soft_deg", p.sun_soft_deg, "sky")?;
            if !(0.0..=5.0).contains(&p.sun_soft_deg) {
                return Err("sky.sun_soft_deg: нужно 0..5".to_string());
            }
            p.god_rays = opt_num(so, "god_rays", p.god_rays, "sky")?;
            if !(0.0..=4.0).contains(&p.god_rays) {
                return Err("sky.god_rays: нужно 0..4".to_string());
            }
            if !(0.0..=1.0).contains(&p.cloud_cover) {
                return Err("sky.cloud_cover: нужно 0..1".to_string());
            }
            if p.fog < 0.0 || p.fog > 1.0 {
                return Err("sky.fog: нужно 0..1".to_string());
            }
            if !(p.ambient >= 0.0 && p.ambient <= 4.0) {
                return Err("sky.ambient: нужно 0..4".to_string());
            }
            if !(p.exposure > 0.0 && p.exposure <= 16.0) {
                return Err("sky.exposure: нужно (0..16]".to_string());
            }
            if !(-90.0..=90.0).contains(&p.sun_el_deg) {
                return Err("sky.sun_el_deg: нужно -90..90".to_string());
            }
        }

        if let Some(te) = get(o, "terrain") {
            let to = as_obj(te, "terrain")?;
            check_keys(to, &["seed", "n", "sea_level", "water", "materials", "edits", "dem", "dem_scale"], "terrain")?;
            p.seed = want_u32(to, "seed", "terrain")?;
            p.terrain_n = want_u32(to, "n", "terrain")? as usize;
            if !(8..=4096).contains(&p.terrain_n) {
                return Err(format!("terrain.n: {} вне 8..4096", p.terrain_n));
            }
            p.sea_level = opt_num(to, "sea_level", p.sea_level, "terrain")?;
            if let Some(w) = get(to, "water") {
                p.water = match w {
                    J::Bool(b) => *b,
                    _ => return Err("terrain.water: ожидался true/false".to_string()),
                };
            }
            if let Some(mt) = get(to, "materials") {
                if !v2 {
                    return Err("terrain.materials: поле появилось в версии 2 (у файла version 1)".to_string());
                }
                p.terrain_materials = parse_terrain_materials(mt, "terrain.materials")?;
            }
            if let Some(ed) = get(to, "edits") {
                if !v2 {
                    return Err("terrain.edits: поле появилось в версии 2 (у файла version 1)".to_string());
                }
                let J::Arr(items) = ed else {
                    return Err("terrain.edits: ожидался массив".to_string());
                };
                if items.len() > 256 {
                    return Err(format!("terrain.edits: {} > 256", items.len()));
                }
                let mut ve = Vec::with_capacity(items.len());
                for (i, it) in items.iter().enumerate() {
                    ve.push(parse_edit(it, &format!("terrain.edits[{i}]"))?);
                }
                p.terrain_edits = ve;
            }
        }

        let mut dem_path: Option<String> = None;
        if let Some(te) = get(o, "terrain") {
            if let Ok(to) = as_obj(te, "terrain") {
                if let Some(d) = get(to, "dem") {
                    match d {
                        J::Str(x) => dem_path = Some(x.clone()),
                        _ => return Err("terrain.dem: ожидалась строка (путь к .asc)".to_string()),
                    }
                }
                p.dem_scale = opt_num(to, "dem_scale", p.dem_scale, "terrain")?;
                if !(p.dem_scale > 0.0 && p.dem_scale <= 100.0) {
                    return Err("terrain.dem_scale: нужно (0..100]".to_string());
                }
            }
        }
        let mut objects = p.default_objects();
        if v2 {
            if let Some(ob) = get(o, "objects") {
                let J::Arr(items) = ob else {
                    return Err("objects: ожидался массив".to_string());
                };
                if items.len() > MAX_OBJECTS {
                    return Err(format!("objects: {} > MAX_OBJECTS {MAX_OBJECTS}", items.len()));
                }
                let mut v = Vec::with_capacity(items.len());
                for (i, it) in items.iter().enumerate() {
                    let ctx = format!("objects[{i}]");
                    let oo = as_obj(it, &ctx)?;
                    let kind = match get(oo, "kind") {
                        Some(J::Str(s)) => s.clone(),
                        Some(_) => return Err(format!("{ctx}.kind: ожидалась строка")),
                        None => return Err(format!("{ctx}.kind: поле обязательно")),
                    };
                    match kind.as_str() {
                        "sphere" => {
                            check_keys(oo, &["kind", "center", "r", "material", "instances", "lattice"], &ctx)?;
                            let c = want_vec3(oo, "center", &ctx)?;
                            let r = want_num(oo, "r", &ctx)?;
                            if !(r > 0.0 && r.is_finite()) {
                                return Err(format!("{ctx}.r: радиус должен быть > 0"));
                            }
                            let mat = match get(oo, "material") {
                                Some(m) => parse_material(m, &format!("{ctx}.material"))?,
                                None => Material::default(),
                            };
                            let mut ob = Object::sphere(V3::new(c[0], c[1], c[2]), r, mat);
                            ob.instances = parse_instances(oo, &ctx)?;
                            ob.lattice = parse_lattice(oo, &ctx)?;
                            v.push(ob);
                        }
                        "box" => {
                            check_keys(oo, &["kind", "center", "size", "yaw_deg", "material", "instances", "lattice"], &ctx)?;
                            let c = want_vec3(oo, "center", &ctx)?;
                            let sz = want_vec3(oo, "size", &ctx)?;
                            if sz.iter().any(|v| !(*v > 0.0 && v.is_finite())) {
                                return Err(format!("{ctx}.size: полуразмеры должны быть > 0"));
                            }
                            let yaw = opt_num(oo, "yaw_deg", 0.0, &ctx)?;
                            if !yaw.is_finite() {
                                return Err(format!("{ctx}.yaw_deg: не число"));
                            }
                            let mat = match get(oo, "material") {
                                Some(m) => parse_material(m, &format!("{ctx}.material"))?,
                                None => Material::default(),
                            };
                            let mut ob = Object::boxx(
                                V3::new(c[0], c[1], c[2]),
                                V3::new(sz[0], sz[1], sz[2]),
                                yaw,
                                mat,
                            );
                            ob.instances = parse_instances(oo, &ctx)?;
                            ob.lattice = parse_lattice(oo, &ctx)?;
                            v.push(ob);
                        }
                        "cylinder" => {
                            check_keys(oo, &["kind", "center", "r0", "r1", "h", "material", "instances", "lattice"], &ctx)?;
                            let c = want_vec3(oo, "center", &ctx)?;
                            let r0 = want_num(oo, "r0", &ctx)?;
                            let r1 = want_num(oo, "r1", &ctx)?;
                            let h = want_num(oo, "h", &ctx)?;
                            if !(r0 >= 0.0 && r1 >= 0.0 && r0.is_finite() && r1.is_finite()) {
                                return Err(format!("{ctx}.r0/r1: радиусы должны быть >= 0"));
                            }
                            if !(r0 > 0.0 || r1 > 0.0) {
                                return Err(format!("{ctx}: оба радиуса нулевые"));
                            }
                            if !(h > 0.0 && h.is_finite()) {
                                return Err(format!("{ctx}.h: высота должна быть > 0"));
                            }
                            let mat = match get(oo, "material") {
                                Some(m) => parse_material(m, &format!("{ctx}.material"))?,
                                None => Material::default(),
                            };
                            let mut ob = Object::cylinder(V3::new(c[0], c[1], c[2]), r0, r1, h, mat);
                            ob.instances = parse_instances(oo, &ctx)?;
                            ob.lattice = parse_lattice(oo, &ctx)?;
                            v.push(ob);
                        }
                        "tree" => {
                            check_keys(oo, &["kind", "center", "height", "instances"], &ctx)?;
                            let c = want_vec3(oo, "center", &ctx)?;
                            let h = want_num(oo, "height", &ctx)?;
                            if !(h > 0.5 && h.is_finite() && h <= 200.0) {
                                return Err(format!("{ctx}.height: высота должна быть 0.5..200"));
                            }
                            let mut ob = Object::tree(V3::new(c[0], c[1], c[2]), h);
                            ob.instances = parse_instances(oo, &ctx)?;
                            v.push(ob);
                        }
                        "mesh" => {
                            check_keys(oo, &["kind", "center", "file", "yaw_deg", "material", "instances"], &ctx)?;
                            let c = want_vec3(oo, "center", &ctx)?;
                            let file = match get(oo, "file") {
                                Some(J::Str(f)) if !f.trim().is_empty() => f.clone(),
                                Some(J::Str(_)) => return Err(format!("{ctx}.file: пустое имя файла")),
                                Some(_) => return Err(format!("{ctx}.file: ожидалась строка")),
                                None => return Err(format!("{ctx}.file: поле обязательно")),
                            };
                            crate::mesh::load_cached(&file).map_err(|e| format!("{ctx}.file: {e}"))?;
                            let yaw = opt_num(oo, "yaw_deg", 0.0, &ctx)?;
                            if !yaw.is_finite() {
                                return Err(format!("{ctx}.yaw_deg: не число"));
                            }
                            let mat = match get(oo, "material") {
                                Some(m) => parse_material(m, &format!("{ctx}.material"))?,
                                None => Material::default(),
                            };
                            let mut ob = Object::mesh(V3::new(c[0], c[1], c[2]), file, yaw, mat);
                            ob.instances = parse_instances(oo, &ctx)?;
                            v.push(ob);
                        }
                        "csg" => {
                            check_keys(oo, &["kind", "op", "a", "b", "material", "instances"], &ctx)?;
                            let op = match get(oo, "op") {
                                Some(J::Str(s)) => match s.as_str() {
                                    "union" => BoolOp::Union,
                                    "subtract" => BoolOp::Subtract,
                                    "intersect" => BoolOp::Intersect,
                                    other => {
                                        return Err(format!(
                                            "{ctx}.op: ожидалось \"union\"|\"subtract\"|\"intersect\", получено «{other}»"
                                        ))
                                    }
                                },
                                Some(_) => return Err(format!("{ctx}.op: ожидалась строка")),
                                None => return Err(format!("{ctx}.op: поле обязательно")),
                            };
                            let a = match get(oo, "a") {
                                Some(x) => parse_csg_prim(x, &format!("{ctx}.a"))?,
                                None => return Err(format!("{ctx}.a: поле обязательно")),
                            };
                            let b = match get(oo, "b") {
                                Some(x) => parse_csg_prim(x, &format!("{ctx}.b"))?,
                                None => return Err(format!("{ctx}.b: поле обязательно")),
                            };
                            let mat = match get(oo, "material") {
                                Some(m) => parse_material(m, &format!("{ctx}.material"))?,
                                None => Material::default(),
                            };
                            let mut ob = Object::csg(op, a, b, mat);
                            ob.instances = parse_instances(oo, &ctx)?;
                            v.push(ob);
                        }
                        other => {
                            return Err(format!(
                                "{ctx}.kind: ожидалось \"sphere\", \"box\", \"cylinder\", \"tree\", \"mesh\" или \"csg\", получено «{other}»"
                            ));
                        }
                    }
                }
                objects = v;
            }
        } else if let Some(bs) = get(o, "boulders") {
            // v1: [{c, r, albedo}] → сферы с материалом-камнем (тот же albedo)
            let J::Arr(items) = bs else {
                return Err("boulders: ожидался массив".to_string());
            };
            if items.len() > MAX_OBJECTS {
                return Err(format!("boulders: {} > MAX_OBJECTS {MAX_OBJECTS}", items.len()));
            }
            let mut v = Vec::with_capacity(items.len());
            for (i, it) in items.iter().enumerate() {
                let ctx = format!("boulders[{i}]");
                let bo = as_obj(it, &ctx)?;
                check_keys(bo, &["c", "r", "albedo"], &ctx)?;
                let c = want_vec3(bo, "c", &ctx)?;
                let r = want_num(bo, "r", &ctx)?;
                if !(r > 0.0 && r.is_finite()) {
                    return Err(format!("{ctx}.r: радиус должен быть > 0"));
                }
                let a = want_vec3(bo, "albedo", &ctx)?;
                v.push(Object::sphere(
                    V3::new(c[0], c[1], c[2]),
                    r,
                    Material::boulder().with_albedo(V3::new(a[0], a[1], a[2])),
                ));
            }
            objects = v;
        }
        p.terrain_dte = None;
        let mut lights: Vec<Light> = Vec::new();
        if v2 {
            if let Some(ls) = get(o, "lights") {
                let J::Arr(items) = ls else {
                    return Err("lights: ожидался массив".to_string());
                };
                if items.len() > 32 {
                    return Err(format!("lights: {} > 32", items.len()));
                }
                for (i, it) in items.iter().enumerate() {
                    lights.push(parse_light(it, &format!("lights[{i}]"))?);
                }
            }
        }
        p.lights = lights;
        let mut metas: Vec<MetaballGroup> = Vec::new();
        if let Some(ms) = get(o, "metaballs") {
            if !v2 {
                return Err("metaballs: поле появилось в версии 2 (у файла version 1)".to_string());
            }
            let J::Arr(items) = ms else {
                return Err("metaballs: ожидался массив".to_string());
            };
            if items.len() > 8 {
                return Err(format!("metaballs: {} > 8", items.len()));
            }
            for (i, it) in items.iter().enumerate() {
                metas.push(parse_metaball(it, &format!("metaballs[{i}]"))?);
            }
        }
        p.metaballs = metas;
        let env_path = match get(o, "env") {
            Some(J::Str(x)) => Some(x.clone()),
            Some(_) => return Err("env: ожидалась строка (путь к .pfm/.exr)".to_string()),
            None => None,
        };

        if !cam_finite(&camera) {
            return Err("camera: нечисловые координаты".to_string());
        }
        for ob in &objects {
            if !(ob.c.x.is_finite() && ob.c.y.is_finite() && ob.c.z.is_finite()) {
                return Err("objects: нечисловые координаты".to_string());
            }
        }
        let timeline = match get(o, "timeline") {
            Some(t) => Some(parse_timeline(t)?),
            None => None,
        };
        let style = match get(o, "style") {
            Some(J::Str(x)) => Style::parse(x).ok_or_else(|| {
                format!("style: неизвестный стиль «{x}» (none|toon|posterize|noir|blueprint|grain|vignette)")
            })?,
            Some(_) => return Err("style: ожидалась строка".to_string()),
            None => Style::None,
        };
        Ok(SceneDoc { name, camera, params: p, objects, env_path, dem_path, timeline, style })
    }
}

fn mat_json(m: &Material) -> String {
    format!(
        "{{\"albedo\": [{}, {}, {}], \"noise_scale\": {}, \"noise_amt\": {}, \"bump\": {}, \"bump_scale\": {}, \"spec\": {}, \"gloss\": {}, \"reflect\": {}, \"emission\": [{}, {}, {}], \"opacity\": {}, \"ior\": {}}}",
        m.albedo.x, m.albedo.y, m.albedo.z,
        m.noise_scale, m.noise_amt, m.bump, m.bump_scale, m.spec, m.gloss, m.reflect,
        m.emission.x, m.emission.y, m.emission.z, m.opacity, m.ior
    )
}

fn parse_material(j: &J, ctx: &str) -> Result<Material, String> {
    let o = as_obj(j, ctx)?;
    check_keys(
        o,
        &["albedo", "noise_scale", "noise_amt", "bump", "bump_scale", "spec", "gloss", "reflect", "emission", "opacity", "ior"],
        ctx,
    )?;
    let mut m = Material::default();
    if get(o, "albedo").is_some() {
        let a = want_vec3(o, "albedo", ctx)?;
        if a.iter().any(|v| !(*v >= 0.0 && *v <= 8.0 && v.is_finite())) {
            return Err(format!("{ctx}.albedo: компоненты должны быть 0..8"));
        }
        m.albedo = V3::new(a[0], a[1], a[2]);
    }
    m.noise_scale = opt_num(o, "noise_scale", m.noise_scale, ctx)?;
    m.noise_amt = opt_num(o, "noise_amt", m.noise_amt, ctx)?;
    m.bump = opt_num(o, "bump", m.bump, ctx)?;
    m.bump_scale = opt_num(o, "bump_scale", m.bump_scale, ctx)?;
    m.spec = opt_num(o, "spec", m.spec, ctx)?;
    m.gloss = opt_num(o, "gloss", m.gloss, ctx)?;
    m.reflect = opt_num(o, "reflect", m.reflect, ctx)?;
    m.opacity = opt_num(o, "opacity", m.opacity, ctx)?;
    m.ior = opt_num(o, "ior", m.ior, ctx)?;
    if get(o, "emission").is_some() {
        let e = want_vec3(o, "emission", ctx)?;
        if e.iter().any(|v| !(*v >= 0.0 && *v <= 16.0 && v.is_finite())) {
            return Err(format!("{ctx}.emission: компоненты должны быть 0..16"));
        }
        m.emission = V3::new(e[0], e[1], e[2]);
    }
    if !(m.noise_scale >= 0.0 && m.noise_scale <= 100.0) {
        return Err(format!("{ctx}.noise_scale: нужно 0..100"));
    }
    if !(0.0..=1.0).contains(&m.noise_amt) {
        return Err(format!("{ctx}.noise_amt: нужно 0..1"));
    }
    if !(0.0..=4.0).contains(&m.bump) {
        return Err(format!("{ctx}.bump: нужно 0..4"));
    }
    if !(m.bump_scale > 0.0 && m.bump_scale <= 100.0) {
        return Err(format!("{ctx}.bump_scale: нужно (0..100]"));
    }
    if !(0.0..=4.0).contains(&m.spec) {
        return Err(format!("{ctx}.spec: нужно 0..4"));
    }
    if !(1.0..=512.0).contains(&m.gloss) {
        return Err(format!("{ctx}.gloss: нужно 1..512"));
    }
    if !(0.0..=1.0).contains(&m.reflect) {
        return Err(format!("{ctx}.reflect: нужно 0..1"));
    }
    if !(0.0..=1.0).contains(&m.opacity) {
        return Err(format!("{ctx}.opacity: нужно 0..1"));
    }
    if !(1.0..=3.0).contains(&m.ior) {
        return Err(format!("{ctx}.ior: нужно 1..3"));
    }
    Ok(m)
}

fn want_pair(o: &[(String, J)], k: &str, ctx: &str) -> Result<[f32; 2], String> {
    match get(o, k) {
        Some(J::Arr(a)) if a.len() == 2 => {
            let mut out = [0.0f32; 2];
            for (i, v) in a.iter().enumerate() {
                match v {
                    J::Num(n) => out[i] = *n as f32,
                    _ => return Err(format!("{ctx}.{k}[{i}]: ожидалось число")),
                }
            }
            Ok(out)
        }
        Some(J::Arr(a)) => Err(format!("{ctx}.{k}: нужно 2 числа, дано {}", a.len())),
        Some(_) => Err(format!("{ctx}.{k}: ожидался массив [a, b]")),
        None => Err(format!("{ctx}.{k}: поле обязательно")),
    }
}

fn parse_terrain_materials(j: &J, ctx: &str) -> Result<TerrainMaterials, String> {
    let o = as_obj(j, ctx)?;
    check_keys(
        o,
        &["grass", "sand", "rock", "snow", "snow_line", "rock_slope", "rock_rel"],
        ctx,
    )?;
    let mut tm = TerrainMaterials::default();
    for (key, slot) in [
        ("grass", 0usize),
        ("sand", 1),
        ("rock", 2),
        ("snow", 3),
    ] {
        if let Some(m) = get(o, key) {
            let parsed = parse_material(m, &format!("{ctx}.{key}"))?;
            match slot {
                0 => tm.grass = parsed,
                1 => tm.sand = parsed,
                2 => tm.rock = parsed,
                _ => tm.snow = parsed,
            }
        }
    }
    if get(o, "snow_line").is_some() {
        let [a, b] = want_pair(o, "snow_line", ctx)?;
        if !(a >= 0.0 && a < b && b <= 2.0) {
            return Err(format!("{ctx}.snow_line: нужно 0 ≤ lo < hi ≤ 2"));
        }
        tm.snow_lo = a;
        tm.snow_hi = b;
    }
    if get(o, "rock_slope").is_some() {
        let [a, b] = want_pair(o, "rock_slope", ctx)?;
        if !(a >= 0.0 && a < b && b <= 1.0) {
            return Err(format!("{ctx}.rock_slope: нужно 0 ≤ lo < hi ≤ 1"));
        }
        tm.rock_slope_lo = a;
        tm.rock_slope_hi = b;
    }
    if get(o, "rock_rel").is_some() {
        let [a, b] = want_pair(o, "rock_rel", ctx)?;
        if !(a >= 0.0 && a < b && b <= 2.0) {
            return Err(format!("{ctx}.rock_rel: нужно 0 ≤ lo < hi ≤ 2"));
        }
        tm.rock_rel_lo = a;
        tm.rock_rel_hi = b;
    }
    Ok(tm)
}

fn cam_finite(c: &CameraSpec) -> bool {
    c.pos.iter().all(|v| v.is_finite()) && c.target.iter().all(|v| v.is_finite())
}

fn trim_num(v: f32) -> String {
    format!("{v}")
}

// ───────────────────────────── мини-JSON (без зависимостей) ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

const MAX_JSON_DEPTH: u32 = 48;

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn err(&self, msg: &str) -> String {
        format!("JSON: {msg} (позиция {})", self.i)
    }
    fn parse(&mut self) -> Result<J, String> {
        self.ws();
        let v = self.value(0)?;
        self.ws();
        if self.i != self.b.len() {
            return Err(self.err("лишние данные после значения"));
        }
        Ok(v)
    }
    fn value(&mut self, depth: u32) -> Result<J, String> {
        if depth > MAX_JSON_DEPTH {
            return Err(self.err("слишком большая вложенность"));
        }
        self.ws();
        let c = *self.b.get(self.i).ok_or_else(|| self.err("неожиданный конец"))?;
        match c {
            b'{' => self.obj(depth),
            b'[' => self.arr(depth),
            b'"' => self.string().map(J::Str),
            b't' => self.lit("true", J::Bool(true)),
            b'f' => self.lit("false", J::Bool(false)),
            b'n' => self.lit("null", J::Null),
            b'-' | b'0'..=b'9' => self.num(),
            _ => Err(self.err(&format!("неожиданный символ «{}»", c as char))),
        }
    }
    fn lit(&mut self, word: &str, v: J) -> Result<J, String> {
        if self.b[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(self.err(&format!("ожидалось {word}")))
        }
    }
    fn obj(&mut self, depth: u32) -> Result<J, String> {
        self.i += 1;
        let mut out = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(J::Obj(out));
        }
        loop {
            self.ws();
            if self.b.get(self.i) != Some(&b'"') {
                return Err(self.err("ожидалось имя поля в кавычках"));
            }
            let name = self.string()?;
            self.ws();
            if self.b.get(self.i) != Some(&b':') {
                return Err(self.err("ожидалось «:»"));
            }
            self.i += 1;
            let v = self.value(depth + 1)?;
            if out.iter().any(|(k, _): &(String, J)| *k == name) {
                return Err(self.err(&format!("дублирующееся поле «{name}»")));
            }
            out.push((name, v));
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b'}') => {
                    self.i += 1;
                    return Ok(J::Obj(out));
                }
                _ => return Err(self.err("ожидалось «,» или «}»")),
            }
        }
    }
    fn arr(&mut self, depth: u32) -> Result<J, String> {
        self.i += 1;
        let mut out = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(J::Arr(out));
        }
        loop {
            out.push(self.value(depth + 1)?);
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b']') => {
                    self.i += 1;
                    return Ok(J::Arr(out));
                }
                _ => return Err(self.err("ожидалось «,» или «]»")),
            }
        }
    }
    fn string(&mut self) -> Result<String, String> {
        self.i += 1; // открывающая кавычка
        let mut out = String::new();
        loop {
            let &c = self.b.get(self.i).ok_or_else(|| self.err("незакрытая строка"))?;
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let &e = self.b.get(self.i).ok_or_else(|| self.err("обрыв escape"))?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = self.b.get(self.i..self.i + 4).ok_or_else(|| self.err("обрыв \\u"))?;
                            let s = std::str::from_utf8(hex).map_err(|_| self.err("\\u: не hex"))?;
                            let code = u32::from_str_radix(s, 16).map_err(|_| self.err("\\u: не hex"))?;
                            self.i += 4;
                            if (0xD800..=0xDFFF).contains(&code) {
                                return Err(self.err("\\u: суррогаты не поддерживаются (пишите UTF-8)"));
                            }
                            out.push(char::from_u32(code).ok_or_else(|| self.err("\\u: недопустимый код"))?);
                        }
                        _ => return Err(self.err("неизвестный escape")),
                    }
                }
                c if c < 0x20 => return Err(self.err("управляющий символ в строке")),
                c => {
                    // UTF-8: скопировать байт и продолжить (валидность проверит компилятор строки)
                    out.push(c as char);
                    // многобайтные последовательности UTF-8: перечитать как байты
                    if c >= 0x80 {
                        // пересобрать корректно: push as char ломает UTF-8, поэтому откатываемся
                        out.pop();
                        let start = self.i - 1;
                        let len = utf8_len(c).ok_or_else(|| self.err("битый UTF-8"))?;
                        let bytes = self
                            .b
                            .get(start..start + len)
                            .ok_or_else(|| self.err("обрыв UTF-8"))?;
                        let s = std::str::from_utf8(bytes).map_err(|_| self.err("битый UTF-8"))?;
                        out.push_str(s);
                        self.i = start + len;
                    }
                }
            }
        }
    }
    fn num(&mut self) -> Result<J, String> {
        let start = self.i;
        while self.i < self.b.len()
            && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| self.err("число не UTF-8"))?;
        let v: f64 = s.parse().map_err(|_| self.err(&format!("плохое число «{s}»")))?;
        if !v.is_finite() {
            return Err(self.err("число вне диапазона"));
        }
        Ok(J::Num(v))
    }
}

fn utf8_len(b: u8) -> Option<usize> {
    if b < 0x80 {
        Some(1)
    } else if b >> 5 == 0b110 {
        Some(2)
    } else if b >> 4 == 0b1110 {
        Some(3)
    } else if b >> 3 == 0b1111_0 {
        Some(4)
    } else {
        None
    }
}

/// Разбор JSON-текста. Ошибка содержит позицию.
pub fn parse_json(text: &str) -> Result<J, String> {
    let mut p = Parser { b: text.as_bytes(), i: 0 };
    // BOM — пропустить
    if p.b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        p.i = 3;
    }
    p.parse()
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

// ───────────────────────────── доступ к полям схемы ─────────────────────────────

fn as_obj<'a>(j: &'a J, ctx: &str) -> Result<&'a [(String, J)], String> {
    match j {
        J::Obj(o) => Ok(o),
        _ => Err(format!("{ctx}: ожидался объект")),
    }
}

fn get<'a>(o: &'a [(String, J)], k: &str) -> Option<&'a J> {
    o.iter().find(|(n, _)| n == k).map(|(_, v)| v)
}

fn check_keys(o: &[(String, J)], allowed: &[&str], ctx: &str) -> Result<(), String> {
    for (k, _) in o {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("{ctx}: неизвестное поле «{k}» (допустимы: {})", allowed.join(", ")));
        }
    }
    Ok(())
}

fn want_num(o: &[(String, J)], k: &str, ctx: &str) -> Result<f32, String> {
    match get(o, k) {
        Some(J::Num(n)) => Ok(*n as f32),
        Some(_) => Err(format!("{ctx}.{k}: ожидалось число")),
        None => Err(format!("{ctx}.{k}: поле обязательно")),
    }
}

fn opt_num(o: &[(String, J)], k: &str, def: f32, ctx: &str) -> Result<f32, String> {
    match get(o, k) {
        Some(J::Num(n)) => Ok(*n as f32),
        Some(_) => Err(format!("{ctx}.{k}: ожидалось число")),
        None => Ok(def),
    }
}

fn want_u32(o: &[(String, J)], k: &str, ctx: &str) -> Result<u32, String> {
    let v = want_num(o, k, ctx)?;
    if !(v >= 0.0) || v.fract() != 0.0 || v > u32::MAX as f32 {
        return Err(format!("{ctx}.{k}: ожидалось целое неотрицательное, получено {}", trim_num(v)));
    }
    Ok(v as u32)
}

fn want_vec3(o: &[(String, J)], k: &str, ctx: &str) -> Result<[f32; 3], String> {
    match get(o, k) {
        Some(J::Arr(a)) if a.len() == 3 => {
            let mut out = [0.0f32; 3];
            for (i, v) in a.iter().enumerate() {
                match v {
                    J::Num(n) => out[i] = *n as f32,
                    _ => return Err(format!("{ctx}.{k}[{i}]: ожидалось число")),
                }
            }
            Ok(out)
        }
        Some(J::Arr(a)) => Err(format!("{ctx}.{k}: нужно 3 числа, дано {}", a.len())),
        Some(_) => Err(format!("{ctx}.{k}: ожидался массив [x, y, z]")),
        None => Err(format!("{ctx}.{k}: поле обязательно")),
    }
}


/// Фрагмент `, "instances": {...}` для JSON объекта (пустая строка, если инстансов нет).
fn inst_json(o: &Object) -> String {
    let mut out = match &o.instances {
        Some(i) if i.count > 1 => format!(
            ", \"instances\": {{\"count\": {}, \"radius\": {}, \"seed\": {}}}",
            i.count, i.radius, i.seed
        ),
        _ => String::new(),
    };
    if let Some(l) = &o.lattice {
        let m = &l.m;
        out.push_str(&format!(
            ", \"lattice\": [[{}, {}, {}], [{}, {}, {}], [{}, {}, {}]]",
            m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2]
        ));
    }
    out
}

/// Необязательное поле `lattice` (3×3, построчно): аффинная деформация объекта (WP10).
fn parse_lattice(oo: &[(String, J)], ctx: &str) -> Result<Option<Lattice>, String> {
    let Some(l) = get(oo, "lattice") else {
        return Ok(None);
    };
    let lctx = format!("{ctx}.lattice");
    let J::Arr(rows) = l else {
        return Err(format!("{lctx}: ожидался массив 3×3"));
    };
    if rows.len() != 3 {
        return Err(format!("{lctx}: строк {}, нужно 3", rows.len()));
    }
    let mut m = [[0f32; 3]; 3];
    for (i, r) in rows.iter().enumerate() {
        let J::Arr(vals) = r else {
            return Err(format!("{lctx}[{i}]: ожидался массив из 3 чисел"));
        };
        if vals.len() != 3 {
            return Err(format!("{lctx}[{i}]: длина {}, нужно 3", vals.len()));
        }
        for (j, v) in vals.iter().enumerate() {
            let J::Num(x) = v else {
                return Err(format!("{lctx}[{i}][{j}]: ожидалось число"));
            };
            if !x.is_finite() {
                return Err(format!("{lctx}[{i}][{j}]: не конечно"));
            }
            m[i][j] = *x as f32;
        }
    }
    Lattice::new(m).map(Some).map_err(|e| format!("{lctx}: {e}"))
}

/// Разбор необязательного поля `instances` (узел 19, WP7).
fn parse_instances(oo: &[(String, J)], ctx: &str) -> Result<Option<InstancesSpec>, String> {
    let Some(i) = get(oo, "instances") else {
        return Ok(None);
    };
    let ictx = format!("{ctx}.instances");
    let io = as_obj(i, &ictx)?;
    check_keys(io, &["count", "radius", "seed"], &ictx)?;
    let cnt = want_num(io, "count", &ictx)?;
    if cnt.fract() != 0.0 || !(1.0..=32.0).contains(&cnt) {
        return Err(format!("{ictx}.count: нужно целое 1..32"));
    }
    let radius = opt_num(io, "radius", 60.0, &ictx)?;
    if !(0.0..=400.0).contains(&radius) {
        return Err(format!("{ictx}.radius: нужно 0..400"));
    }
    let seed = opt_num(io, "seed", 1.0, &ictx)?;
    if seed.fract() != 0.0 || !(0.0..=1.0e6).contains(&seed) {
        return Err(format!("{ictx}.seed: нужно целое 0..1000000"));
    }
    Ok(Some(InstancesSpec { count: cnt as u32, radius, seed: seed as u32 }))
}

fn edit_json(e: &TerrainEdit) -> String {
    match *e {
        TerrainEdit::Raise { x, z, radius, delta } => format!(
            "{{\"op\": \"raise\", \"x\": {x}, \"z\": {z}, \"radius\": {radius}, \"delta\": {delta}}}"
        ),
        TerrainEdit::Flatten { x, z, radius, target, strength } => format!(
            "{{\"op\": \"flatten\", \"x\": {x}, \"z\": {z}, \"radius\": {radius}, \"target\": {target}, \"strength\": {strength}}}"
        ),
    }
}

/// Разбор одной правки рельефа (узел 16, WP7).
fn parse_edit(it: &J, ctx: &str) -> Result<TerrainEdit, String> {
    let oo = as_obj(it, ctx)?;
    let op = match get(oo, "op") {
        Some(J::Str(s)) => s.clone(),
        Some(_) => return Err(format!("{ctx}.op: ожидалась строка")),
        None => return Err(format!("{ctx}.op: поле обязательно")),
    };
    let x = want_num(oo, "x", ctx)?;
    let z = want_num(oo, "z", ctx)?;
    if !(x.is_finite() && z.is_finite() && (-256.0..=1280.0).contains(&x) && (-256.0..=1280.0).contains(&z)) {
        return Err(format!("{ctx}: x/z вне -256..1280"));
    }
    let radius = want_num(oo, "radius", ctx)?;
    if !(radius > 0.0 && radius <= 400.0) {
        return Err(format!("{ctx}.radius: нужно (0..400]"));
    }
    match op.as_str() {
        "raise" => {
            check_keys(oo, &["op", "x", "z", "radius", "delta"], ctx)?;
            let delta = want_num(oo, "delta", ctx)?;
            if !(-80.0..=80.0).contains(&delta) {
                return Err(format!("{ctx}.delta: нужно -80..80"));
            }
            Ok(TerrainEdit::Raise { x, z, radius, delta })
        }
        "flatten" => {
            check_keys(oo, &["op", "x", "z", "radius", "target", "strength"], ctx)?;
            let target = want_num(oo, "target", ctx)?;
            if !(target > -100.0 && target <= 400.0) {
                return Err(format!("{ctx}.target: нужно -100..400"));
            }
            let strength = opt_num(oo, "strength", 1.0, ctx)?;
            if !(0.0..=1.0).contains(&strength) {
                return Err(format!("{ctx}.strength: нужно 0..1"));
            }
            Ok(TerrainEdit::Flatten { x, z, radius, target, strength })
        }
        other => Err(format!("{ctx}.op: ожидалось \"raise\" или \"flatten\", получено «{other}»")),
    }
}

fn op_str(op: BoolOp) -> &'static str {
    match op {
        BoolOp::Union => "union",
        BoolOp::Subtract => "subtract",
        BoolOp::Intersect => "intersect",
    }
}

fn prim_json(p: &CsgPrim) -> String {
    match p.shape {
        crate::scene::CsgShape::Sphere { r } => format!(
            "{{\"shape\": \"sphere\", \"center\": [{}, {}, {}], \"r\": {r}}}",
            p.c.x, p.c.y, p.c.z
        ),
        crate::scene::CsgShape::Box { half, yaw_deg } => format!(
            "{{\"shape\": \"box\", \"center\": [{}, {}, {}], \"size\": [{}, {}, {}], \"yaw_deg\": {yaw_deg}}}",
            p.c.x, p.c.y, p.c.z, half.x, half.y, half.z
        ),
        crate::scene::CsgShape::Cylinder { r0, r1, h } => format!(
            "{{\"shape\": \"cylinder\", \"center\": [{}, {}, {}], \"r0\": {r0}, \"r1\": {r1}, \"h\": {h}}}",
            p.c.x, p.c.y, p.c.z
        ),
    }
}

/// Примитив CSG (`a`/`b`): только sphere/box/cylinder, вложенный csg запрещён.
fn parse_csg_prim(it: &J, ctx: &str) -> Result<CsgPrim, String> {
    let oo = as_obj(it, ctx)?;
    let shape = match get(oo, "shape") {
        Some(J::Str(s)) => s.clone(),
        Some(_) => return Err(format!("{ctx}.shape: ожидалась строка")),
        None => return Err(format!("{ctx}.shape: поле обязательно")),
    };
    match shape.as_str() {
        "sphere" => {
            check_keys(oo, &["shape", "center", "r"], ctx)?;
            let c = want_vec3(oo, "center", ctx)?;
            let r = want_num(oo, "r", ctx)?;
            if !(r > 0.0 && r.is_finite()) {
                return Err(format!("{ctx}.r: радиус должен быть > 0"));
            }
            Ok(CsgPrim::sphere(V3::new(c[0], c[1], c[2]), r))
        }
        "box" => {
            check_keys(oo, &["shape", "center", "size", "yaw_deg"], ctx)?;
            let c = want_vec3(oo, "center", ctx)?;
            let sz = want_vec3(oo, "size", ctx)?;
            if sz.iter().any(|v| !(*v > 0.0 && v.is_finite())) {
                return Err(format!("{ctx}.size: полуразмеры должны быть > 0"));
            }
            let yaw = opt_num(oo, "yaw_deg", 0.0, ctx)?;
            if !yaw.is_finite() {
                return Err(format!("{ctx}.yaw_deg: не число"));
            }
            Ok(CsgPrim::boxx(V3::new(c[0], c[1], c[2]), V3::new(sz[0], sz[1], sz[2]), yaw))
        }
        "cylinder" => {
            check_keys(oo, &["shape", "center", "r0", "r1", "h"], ctx)?;
            let c = want_vec3(oo, "center", ctx)?;
            let r0 = want_num(oo, "r0", ctx)?;
            let r1 = want_num(oo, "r1", ctx)?;
            let h = want_num(oo, "h", ctx)?;
            if !(r0 >= 0.0 && r1 >= 0.0 && r0.is_finite() && r1.is_finite()) {
                return Err(format!("{ctx}.r0/r1: радиусы должны быть >= 0"));
            }
            if !(r0 > 0.0 || r1 > 0.0) {
                return Err(format!("{ctx}: оба радиуса нулевые"));
            }
            if !(h > 0.0 && h.is_finite()) {
                return Err(format!("{ctx}.h: высота должна быть > 0"));
            }
            Ok(CsgPrim::cylinder(V3::new(c[0], c[1], c[2]), r0, r1, h))
        }
        "csg" => Err(format!("{ctx}.shape: вложенный csg запрещён (только sphere/box/cylinder)")),
        other => Err(format!(
            "{ctx}.shape: ожидалось \"sphere\"|\"box\"|\"cylinder\", получено «{other}»"
        )),
    }
}

fn metaball_json(g: &MetaballGroup) -> String {
    let balls: Vec<String> = g
        .balls
        .iter()
        .map(|b| format!("[{}, {}, {}, {}]", b.c.x, b.c.y, b.c.z, b.r))
        .collect();
    format!(
        "{{\"threshold\": {}, \"material\": {}, \"balls\": [{}]}}",
        g.threshold,
        mat_json(&g.material),
        balls.join(", ")
    )
}

/// Группа метаболов (узел 18, WP9): threshold 0.05..100, 1..16 шаров [x,y,z,r], material?
fn parse_metaball(it: &J, ctx: &str) -> Result<MetaballGroup, String> {
    let oo = as_obj(it, ctx)?;
    check_keys(oo, &["threshold", "material", "balls"], ctx)?;
    let threshold = opt_num(oo, "threshold", 1.0, ctx)?;
    if !(0.05..=100.0).contains(&threshold) {
        return Err(format!("{ctx}.threshold: нужно 0.05..100"));
    }
    let material = match get(oo, "material") {
        Some(m) => parse_material(m, &format!("{ctx}.material"))?,
        None => Material::default(),
    };
    let Some(J::Arr(items)) = get(oo, "balls") else {
        return Err(format!("{ctx}.balls: обязательный массив [[x,y,z,r], ...]"));
    };
    if items.is_empty() || items.len() > 16 {
        return Err(format!("{ctx}.balls: {} шаров (нужно 1..16)", items.len()));
    }
    let mut balls = Vec::with_capacity(items.len());
    for (k, b) in items.iter().enumerate() {
        let bctx = format!("{ctx}.balls[{k}]");
        let J::Arr(vals) = b else {
            return Err(format!("{bctx}: ожидался массив [x, y, z, r]"));
        };
        if vals.len() != 4 {
            return Err(format!("{bctx}: длина {}, нужно 4 (x, y, z, r)", vals.len()));
        }
        let mut nums = [0f32; 4];
        for (j, v) in vals.iter().enumerate() {
            let J::Num(x) = v else {
                return Err(format!("{bctx}[{j}]: ожидалось число"));
            };
            nums[j] = *x as f32;
        }
        if nums.iter().any(|x| !x.is_finite()) {
            return Err(format!("{bctx}: нечисловые координаты"));
        }
        if !(nums[3] > 0.0) {
            return Err(format!("{bctx}[3]: радиус должен быть > 0"));
        }
        balls.push(Ball { c: V3::new(nums[0], nums[1], nums[2]), r: nums[3] });
    }
    Ok(MetaballGroup { balls, material, threshold })
}

fn vec3_json(v: &[f32; 3]) -> String {
    format!("[{}, {}, {}]", v[0], v[1], v[2])
}

fn key_json(k: &Key) -> String {
    let mut s = format!("{{\"t\": {}", k.t);
    if let Some(v) = k.sun_az_deg {
        s.push_str(&format!(", \"sun_az_deg\": {v}"));
    }
    if let Some(v) = k.sun_el_deg {
        s.push_str(&format!(", \"sun_el_deg\": {v}"));
    }
    if let Some(v) = k.exposure {
        s.push_str(&format!(", \"exposure\": {v}"));
    }
    if let Some(v) = k.cam_pos {
        s.push_str(&format!(", \"cam_pos\": {}", vec3_json(&v)));
    }
    if let Some(v) = k.cam_target {
        s.push_str(&format!(", \"cam_target\": {}", vec3_json(&v)));
    }
    s.push('}');
    s
}

/// Разбор таймлайна (узел 28, WP8). Ошибки — с путём timeline.keys[i].поле.
fn parse_timeline(t: &J) -> Result<Timeline, String> {
    let to = as_obj(t, "timeline")?;
    check_keys(to, &["duration", "keys"], "timeline")?;
    let duration = want_num(to, "duration", "timeline")?;
    let J::Arr(items) = get(to, "keys").ok_or("timeline.keys: поле обязательно")? else {
        return Err("timeline.keys: ожидался массив".to_string());
    };
    if items.len() > 64 {
        return Err(format!("timeline.keys: {} > 64", items.len()));
    }
    let mut keys = Vec::with_capacity(items.len());
    for (i, it) in items.iter().enumerate() {
        let ctx = format!("timeline.keys[{i}]");
        let ko = as_obj(it, &ctx)?;
        check_keys(
            ko,
            &["t", "sun_az_deg", "sun_el_deg", "exposure", "cam_pos", "cam_target"],
            &ctx,
        )?;
        let mut k = Key::at(want_num(ko, "t", &ctx)?);
        if get(ko, "sun_az_deg").is_some() {
            k.sun_az_deg = Some(want_num(ko, "sun_az_deg", &ctx)?);
        }
        if get(ko, "sun_el_deg").is_some() {
            k.sun_el_deg = Some(want_num(ko, "sun_el_deg", &ctx)?);
        }
        if get(ko, "exposure").is_some() {
            k.exposure = Some(want_num(ko, "exposure", &ctx)?);
        }
        if get(ko, "cam_pos").is_some() {
            let a = want_vec3(ko, "cam_pos", &ctx)?;
            k.cam_pos = Some([a[0], a[1], a[2]]);
        }
        if get(ko, "cam_target").is_some() {
            let a = want_vec3(ko, "cam_target", &ctx)?;
            k.cam_target = Some([a[0], a[1], a[2]]);
        }
        keys.push(k);
    }
    let tl = Timeline { duration, keys };
    anim::validate(&tl).map_err(|e| format!("timeline: {e}"))?;
    Ok(tl)
}

fn light_json(l: &Light) -> String {
    match l.kind {
        LightKind::Point => format!(
            "{{\"kind\": \"point\", \"pos\": [{}, {}, {}], \"color\": [{}, {}, {}], \"intensity\": {}, \"radius\": {}}}",
            l.pos.x, l.pos.y, l.pos.z, l.color.x, l.color.y, l.color.z, l.intensity, l.radius
        ),
        LightKind::Spot { dir, angle_deg, soft_deg } => format!(
            "{{\"kind\": \"spot\", \"pos\": [{}, {}, {}], \"dir\": [{}, {}, {}], \"angle_deg\": {}, \"soft_deg\": {}, \"color\": [{}, {}, {}], \"intensity\": {}, \"radius\": {}}}",
            l.pos.x, l.pos.y, l.pos.z, dir.x, dir.y, dir.z, angle_deg, soft_deg,
            l.color.x, l.color.y, l.color.z, l.intensity, l.radius
        ),
    }
}

/// Разбор одного источника света (WP6, узел 25). Ошибки — с путём lights[i].поле.
fn parse_light(it: &J, ctx: &str) -> Result<Light, String> {
    let oo = as_obj(it, ctx)?;
    let kind = match get(oo, "kind") {
        Some(J::Str(s)) => s.clone(),
        Some(_) => return Err(format!("{ctx}.kind: ожидалась строка")),
        None => return Err(format!("{ctx}.kind: поле обязательно")),
    };
    let pw = want_vec3(oo, "pos", ctx)?;
    let pos = V3::new(pw[0], pw[1], pw[2]);
    if !(pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite()) {
        return Err(format!("{ctx}.pos: нечисловые координаты"));
    }
    let color = match get(oo, "color") {
        Some(_) => {
            let c = want_vec3(oo, "color", ctx)?;
            V3::new(c[0], c[1], c[2])
        }
        None => V3::new(1.0, 0.9, 0.75),
    };
    if !(color.x >= 0.0 && color.y >= 0.0 && color.z >= 0.0 && color.x.is_finite() && color.y.is_finite() && color.z.is_finite()) {
        return Err(format!("{ctx}.color: нужно 3 числа >= 0"));
    }
    let intensity = opt_num(oo, "intensity", 8.0, ctx)?;
    if !(0.0..=1.0e4).contains(&intensity) {
        return Err(format!("{ctx}.intensity: нужно 0..10000"));
    }
    let radius = opt_num(oo, "radius", 60.0, ctx)?;
    if !(radius > 0.0 && radius <= 1.0e5) {
        return Err(format!("{ctx}.radius: нужно (0..100000]"));
    }
    match kind.as_str() {
        "point" => {
            check_keys(oo, &["kind", "pos", "color", "intensity", "radius"], ctx)?;
            Ok(Light::point(pos, color, intensity, radius))
        }
        "spot" => {
            check_keys(
                oo,
                &["kind", "pos", "dir", "angle_deg", "soft_deg", "color", "intensity", "radius"],
                ctx,
            )?;
            let dw = want_vec3(oo, "dir", ctx)?;
            let dv = V3::new(dw[0], dw[1], dw[2]);
            if dv.len() < 1e-6 {
                return Err(format!("{ctx}.dir: нулевой вектор"));
            }
            let angle_deg = want_num(oo, "angle_deg", ctx)?;
            if !(1.0..=89.0).contains(&angle_deg) {
                return Err(format!("{ctx}.angle_deg: нужно 1..89"));
            }
            let soft_deg = opt_num(oo, "soft_deg", 0.0, ctx)?;
            if !(0.0..=angle_deg).contains(&soft_deg) {
                return Err(format!("{ctx}.soft_deg: нужно 0..angle_deg"));
            }
            Ok(Light::spot(pos, dv, angle_deg, soft_deg, color, intensity, radius))
        }
        other => Err(format!("{ctx}.kind: ожидалось \"point\" или \"spot\", получено «{other}»")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::V3;

    #[test]
    fn roundtrip_default() {
        let p = SceneParams::default();
        let doc = SceneDoc::from_params(&p);
        let json = doc.to_json();
        assert!(json.contains("\"version\": 2"));
        let back = SceneDoc::from_json(&json).expect("round-trip обязан разбираться");
        assert_eq!(doc, back);
        // и повторная сериализация совпадает байт-в-байт (детерминизм)
        assert_eq!(json, back.to_json());
    }

    #[test]
    fn defaults_for_omitted_blocks() {
        for ver in ["{\"version\": 2}", "{\"version\": 1}"] {
            let doc = SceneDoc::from_json(ver).unwrap();
            assert_eq!(doc.params.terrain_n, 192);
            assert_eq!(doc.params.seed, 7);
            assert_eq!(doc.params.sun_az_deg, 140.0);
            assert_eq!(doc.camera, CameraSpec::study07());
            assert_eq!(doc.objects.len(), 3);
            assert_eq!(doc.name, "study-07");
            assert_eq!(doc.params.terrain_materials, TerrainMaterials::default());
            // по умолчанию объекты — сферы с материалом-камнем
            assert!(matches!(doc.objects[0].shape, Shape::Sphere { .. }));
            assert_eq!(doc.objects[0].material.bump_scale, Material::boulder().bump_scale);
        }
    }

    #[test]
    fn custom_v2_scene_with_box_and_materials() {
        let json = r#"{
          "version": 2, "name": "острів — тест",
          "camera": {"pos": [1, 2, 3], "target": [4, 5, 6], "fov_y_deg": 60},
          "sky": {"sun_az_deg": 300, "sun_el_deg": 60, "cloud_cover": 0.1, "fog": 0.0, "ambient": 0.3, "exposure": 1.2},
          "terrain": {"seed": 42, "n": 32, "sea_level": 5, "water": false,
            "materials": {"snow_line": [0.5, 0.7], "rock_slope": [0.2, 0.4], "rock_rel": [0.4, 0.9],
              "grass": {"albedo": [0.2, 0.4, 0.1], "noise_amt": 0.1, "bump": 0.3},
              "snow": {"albedo": [0.9, 0.9, 0.95], "reflect": 0.2}}},
          "objects": [
            {"kind": "sphere", "center": [10, 20, 30], "r": 4,
             "material": {"albedo": [0.95, 0.7, 0.25], "spec": 0.8, "gloss": 96, "reflect": 0.6}},
            {"kind": "box", "center": [60, 18, 70], "size": [5, 4, 3], "yaw_deg": 30,
             "material": {"albedo": [0.3, 0.3, 0.3], "bump": 0.5, "bump_scale": 0.2, "emission": [0.5, 0.1, 0.0]}}
          ]
        }"#;
        let doc = SceneDoc::from_json(json).unwrap();
        assert_eq!(doc.name, "острів — тест");
        assert_eq!(doc.params.seed, 42);
        assert_eq!(doc.params.terrain_n, 32);
        assert!(!doc.params.water);
        assert_eq!(doc.params.terrain_materials.grass.albedo, V3::new(0.2, 0.4, 0.1));
        assert_eq!(doc.params.terrain_materials.snow.reflect, 0.2);
        assert_eq!(doc.params.terrain_materials.snow_lo, 0.5);
        assert_eq!(doc.params.terrain_materials.rock_rel_hi, 0.9);
        assert_eq!(doc.objects.len(), 2);
        assert_eq!(doc.objects[0].material.reflect, 0.6);
        assert_eq!(doc.objects[0].material.gloss, 96.0);
        match doc.objects[1].shape {
            Shape::Box { half } => {
                assert_eq!(half, V3::new(5.0, 4.0, 3.0));
                assert_eq!(doc.objects[1].yaw_deg, 30.0);
            }
            _ => panic!("ожидался бокс"),
        }
        assert_eq!(doc.objects[1].material.emission, V3::new(0.5, 0.1, 0.0));

        let (scene, cam) = doc.build(16.0 / 9.0);
        assert!(scene.water_y.is_none());
        assert_eq!(scene.objects.len(), 2);
        assert_eq!(scene.materials.len(), 4 + 2);
        assert_eq!(scene.materials[0], doc.params.terrain_materials.grass);
        assert_eq!(scene.objects[0].mat_idx, 4);
        assert_eq!(scene.materials[scene.objects[1].mat_idx].emission, V3::new(0.5, 0.1, 0.0));
        assert_eq!(cam.pos.x, 1.0);
        assert!((cam.aspect - 16.0 / 9.0).abs() < 1e-6);
        // escaped строка и материалы переживают round-trip
        let j2 = doc.to_json();
        let back = SceneDoc::from_json(&j2).unwrap();
        assert_eq!(doc.name, back.name);
        assert_eq!(doc.objects, back.objects);
        assert_eq!(doc.params.terrain_materials, back.params.terrain_materials);
    }

    #[test]
    fn glass_object_roundtrip() {
        let json = r#"{"version": 2, "objects": [{"kind": "sphere", "center": [500, 28, 900], "r": 12,
            "material": {"albedo": [0.86, 0.93, 0.96], "spec": 0.9, "gloss": 220, "opacity": 0.12, "ior": 1.5}}]}"#;
        let doc = SceneDoc::from_json(json).expect("стекло должно читаться");
        let m = doc.objects[0].material;
        assert_eq!(m.opacity, 0.12);
        assert_eq!(m.ior, 1.5);
        assert_eq!(m.reflect, 0.0);
        let back = SceneDoc::from_json(&doc.to_json()).unwrap();
        assert_eq!(doc, back);
        let d2 = SceneDoc::from_json(r#"{"version": 2, "objects": [{"kind": "sphere", "center": [1,2,3], "r": 1, "material": {"albedo": [0.5,0.5,0.5]}}]}"#).unwrap();
        assert_eq!(d2.objects[0].material.opacity, 1.0);
        assert_eq!(d2.objects[0].material.ior, 1.5);
    }

    #[test]
    fn v1_boulders_still_parse() {
        let json = r#"{
          "version": 1, "name": "old",
          "terrain": {"seed": 7, "n": 64, "sea_level": 14, "water": true},
          "boulders": [{"c": [10, 20, 30], "r": 4, "albedo": [0.1, 0.2, 0.3]}]
        }"#;
        let doc = SceneDoc::from_json(json).expect("v1 обязан читаться");
        assert_eq!(doc.objects.len(), 1);
        match doc.objects[0].shape {
            Shape::Sphere { r } => assert_eq!(r, 4.0),
            _ => panic!("ожидалась сфера"),
        }
        assert_eq!(doc.objects[0].material.albedo, V3::new(0.1, 0.2, 0.3));
        assert_eq!(doc.objects[0].material.noise_scale, Material::boulder().noise_scale);
        assert_eq!(doc.params.terrain_materials, TerrainMaterials::default());
        // запись — уже v2, повторно читается
        let j2 = doc.to_json();
        assert!(j2.contains("\"version\": 2"));
        let back = SceneDoc::from_json(&j2).unwrap();
        assert_eq!(doc, back);
    }

    #[test]
    fn errors_have_paths() {
        let cases = [
            ("{\"version\": 3}", "версия 3"),
            ("{\"version\": 1, \"terrain\": {\"seed\": 7, \"n\": 99999}}", "terrain.n"),
            ("{\"version\": 1, \"terrain\": {\"seed\": 1.5}}", "terrain.seed"),
            ("{\"version\": 1, \"sky\": {\"exposure\": 0}}", "sky.exposure"),
            ("{\"version\": 1, \"sky\": {\"cloud_cover\": 3}}", "sky.cloud_cover"),
            ("{\"version\": 1, \"boulders\": [{\"c\": [1,2], \"r\": 1, \"albedo\": [0,0,0]}]}", "boulders[0].c"),
            ("{\"version\": 1, \"camera\": {\"pos\": [1,2,3], \"target\": [1,2,3], \"fov_y_deg\": 500}}", "fov_y_deg"),
            ("{\"version\": 1, \"terrain\": {\"seed\": 1}, \"bogus\": 1}", "неизвестное поле «bogus»"),
            ("{\"version\": 1, }", "JSON"),
            ("{\"version\": 1", "JSON"),
            ("[1,2,3]", "корень"),
            ("{\"version\": 1, \"terrain\": {\"seed\": \"7\"}}", "ожидалось число"),
            ("{\"version\": 1, \"terrain\": {\"seed\": 7, \"n\": 64, \"water\": 1}}", "true/false"),
            // v2-специфичные
            ("{\"version\": 2, \"boulders\": []}", "неизвестное поле «boulders»"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"cone\", \"center\": [1,2,3]}]}", "objects[0].kind"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"sphere\", \"center\": [1,2,3], \"r\": 0}]}", "objects[0].r"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"box\", \"center\": [1,2,3], \"size\": [1,-2,3]}]}", "objects[0].size"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"sphere\", \"center\": [1,2], \"r\": 1}]}", "objects[0].center"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"sphere\", \"center\": [1,2,3], \"r\": 1, \"material\": {\"reflect\": 3}}]}", "reflect"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"sphere\", \"center\": [1,2,3], \"r\": 1, \"material\": {\"bogus\": 1}}]}", "неизвестное поле «bogus»"),
            ("{\"version\": 2, \"terrain\": {\"seed\": 7, \"n\": 64, \"materials\": {\"grass\": {\"noise_amt\": 5}}}}", "noise_amt"),
            ("{\"version\": 2, \"terrain\": {\"seed\": 7, \"n\": 64, \"materials\": {\"snow_line\": [0.9, 0.5]}}}", "snow_line"),
            ("{\"version\": 1, \"terrain\": {\"seed\": 7, \"n\": 64, \"materials\": {}}}", "версии 2"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"sphere\", \"center\": [1,2,3], \"r\": 1, \"material\": {\"opacity\": 2}}]}", "opacity"),
            ("{\"version\": 2, \"objects\": [{\"kind\": \"sphere\", \"center\": [1,2,3], \"r\": 1, \"material\": {\"ior\": 0.5}}]}", "ior"),
        ];
        for (json, needle) in cases {
            let e = SceneDoc::from_json(json).expect_err(&format!("должно быть ошибкой: {json}"));
            assert!(e.contains(needle), "ошибка «{e}» не содержит «{needle}» для {json}");
        }
    }

    #[test]
    fn json_parser_basics() {
        assert_eq!(parse_json(" null ").unwrap(), J::Null);
        assert_eq!(parse_json("true").unwrap(), J::Bool(true));
        assert_eq!(parse_json("1.5e-3").unwrap(), J::Num(0.0015));
        assert_eq!(
            parse_json("[1, -2, 3.5]").unwrap(),
            J::Arr(vec![J::Num(1.0), J::Num(-2.0), J::Num(3.5)])
        );
        let s = parse_json("{\"a\": \"x\\n\\u0041\\\"\", \"b\": [true, null]}").unwrap();
        if let J::Obj(o) = s {
            assert_eq!(o[0].1, J::Str("x\nA\"".to_string()));
        } else {
            panic!("ожидался объект");
        }
        // дубликаты и мусор
        assert!(parse_json("{\"a\":1,\"a\":2}").is_err());
        assert!(parse_json("1 2").is_err());
        assert!(parse_json("{\"a\":}").is_err());
        // UTF-8 строка не ломается
        let u = parse_json("{\"name\": \"ЭТЮД 07 — море\"}").unwrap();
        if let J::Obj(o) = u {
            assert_eq!(o[0].1, J::Str("ЭТЮД 07 — море".to_string()));
        }
    }

    #[test]
    fn write_then_parse_escapes() {
        let mut doc = SceneDoc::from_params(&SceneParams::default());
        doc.name = "a\"b\\c\n".to_string();
        let back = SceneDoc::from_json(&doc.to_json()).unwrap();
        assert_eq!(back.name, doc.name);
    }

    #[test]
    fn study07_fixture_matches_default_cli_camera() {
        let p = SceneParams::default();
        let doc = SceneDoc::from_params(&p);
        assert_eq!(doc.camera.to_camera(1.0).pos, V3::new(512.0, 84.0, 1120.0));
        assert_eq!(doc.objects.len(), 3);
        assert!((doc.objects[0].c.y - (p.sea_level + 5.0)).abs() < 1e-5);
    }
}

#[cfg(test)]
mod wp6_tests {
    use super::*;

    #[test]
    fn lights_and_env_roundtrip() {
        let mut p = SceneParams::default();
        p.sun_soft_deg = 0.8;
        p.lights = vec![
            Light::point(V3::new(500.0, 70.0, 880.0), V3::new(1.0, 0.8, 0.55), 9.5, 55.0),
            Light::spot(
                V3::new(700.0, 120.0, 700.0),
                V3::new(-0.3, -0.7, -0.65),
                28.0,
                8.0,
                V3::new(0.6, 0.8, 1.0),
                14.0,
                140.0,
            ),
        ];
        let mut doc = SceneDoc::from_params(&p);
        doc.env_path = Some("maps/dusk.pfm".to_string());
        let js = doc.to_json();
        let back = SceneDoc::from_json(&js).expect("round-trip");
        assert_eq!(doc, back);
        assert_eq!(back.params.lights.len(), 2);
        assert_eq!(back.params.sun_soft_deg, 0.8);
        assert_eq!(back.env_path.as_deref(), Some("maps/dusk.pfm"));
    }

    #[test]
    fn bad_lights_error_with_path() {
        let base = |l: &str| {
            format!(
                r#"{{"version": 2, "objects": [], "lights": [{}]}}"#,
                l
            )
        };
        let cases: Vec<(String, &str)> = vec![
            (base(r#"{"kind": "laser", "pos": [1,2,3]}"#), "lights[0].kind"),
            (base(r#"{"kind": "spot", "pos": [1,2,3]}"#), "lights[0].dir"),
            (base(r#"{"kind": "spot", "pos": [1,2,3], "dir": [0,0,0], "angle_deg": 20}"#), "lights[0].dir"),
            (base(r#"{"kind": "spot", "pos": [1,2,3], "dir": [0,-1,0], "angle_deg": 0}"#), "lights[0].angle_deg"),
            (base(r#"{"kind": "spot", "pos": [1,2,3], "dir": [0,-1,0], "angle_deg": 20, "soft_deg": 30}"#), "lights[0].soft_deg"),
            (base(r#"{"kind": "point", "pos": [1,2,3], "radius": 0}"#), "lights[0].radius"),
            (base(r#"{"kind": "point", "pos": [1,2,3], "intensity": -1}"#), "lights[0].intensity"),
            (base(r#"{"kind": "point", "pos": [1,2,3], "wat": 1}"#), "неизвестное поле «wat»"),
            (base(r#"{"kind": "point"}"#), "lights[0].pos"),
        ];
        for (js, want) in cases {
            let err = SceneDoc::from_json(&js).expect_err(want).to_string();
            assert!(err.contains(want), "ожидали «{want}» в ошибке: {err}");
        }
        let err = SceneDoc::from_json(r#"{"version": 2, "sky": {"sun_soft_deg": 9}}"#).unwrap_err();
        assert!(err.contains("sun_soft_deg"), "{err}");
        let err = SceneDoc::from_json(r#"{"version": 2, "env": 5}"#).unwrap_err();
        assert!(err.contains("env"), "{err}");
    }

    #[test]
    fn default_doc_has_no_lights_and_soft_zero() {
        let js = SceneDoc::from_params(&SceneParams::default()).to_json();
        assert!(!js.contains("lights"));
        assert!(!js.contains("env"));
        assert!(js.contains("\"sun_soft_deg\": 0"));
        let back = SceneDoc::from_json(&js).unwrap();
        assert!(back.params.lights.is_empty());
        assert!(back.params.sun_soft_deg == 0.0);
        assert!(back.env_path.is_none());
    }
}

#[cfg(test)]
mod wp7_tests {
    use super::*;

    #[test]
    fn cylinder_tree_instances_edits_roundtrip() {
        let mut p = SceneParams::default();
        p.terrain_edits = vec![
            TerrainEdit::Raise { x: 480.0, z: 900.0, radius: 48.0, delta: 12.0 },
            TerrainEdit::Raise { x: 520.0, z: 860.0, radius: 36.0, delta: -6.5 },
            TerrainEdit::Flatten { x: 500.0, z: 900.0, radius: 60.0, target: 30.0, strength: 0.8 },
        ];
        let mut doc = SceneDoc::from_params(&p);
        doc.objects.clear();
        doc.objects.push(Object::cylinder(
            V3::new(430.0, 14.0, 880.0),
            9.0,
            4.0,
            22.0,
            Material::boulder(),
        ));
        doc.objects.push(Object::cylinder(V3::new(470.0, 14.0, 860.0), 0.001, 8.0, 26.0, Material::rock()));
        doc.objects.push(Object::tree(V3::new(500.0, 18.0, 900.0), 30.0));
        doc.objects.push(
            Object::sphere(V3::new(420.0, 16.0, 920.0), 6.0, Material::boulder())
                .with_instances(14, 70.0, 3),
        );
        let js = doc.to_json();
        let back = SceneDoc::from_json(&js).expect("round-trip");
        assert_eq!(doc, back);
        assert!(js.contains("\"kind\": \"cylinder\""));
        assert!(js.contains("\"kind\": \"tree\""));
        assert!(js.contains("\"instances\": {\"count\": 14"));
        assert!(js.contains("\"edits\""));
    }

    #[test]
    fn bad_wp7_fields_error_with_path() {
        let cases: Vec<(String, &str)> = vec![
            (r#"{"version": 2, "objects": [{"kind": "cylinder", "center": [1,2,3], "r0": 0, "r1": 0, "h": 5}]}"#.into(), "objects[0]: оба радиуса нулевые"),
            (r#"{"version": 2, "objects": [{"kind": "cylinder", "center": [1,2,3], "r0": 3, "r1": 1, "h": 0}]}"#.into(), "objects[0].h"),
            (r#"{"version": 2, "objects": [{"kind": "tree", "center": [1,2,3], "height": 0.2}]}"#.into(), "objects[0].height"),
            (r#"{"version": 2, "objects": [{"kind": "sphere", "center": [1,2,3], "r": 2, "instances": {"count": 40}}]}"#.into(), "objects[0].instances.count"),
            (r#"{"version": 2, "objects": [{"kind": "sphere", "center": [1,2,3], "r": 2, "instances": {"count": 3, "radius": 900}}]}"#.into(), "objects[0].instances.radius"),
            (r#"{"version": 2, "objects": [{"kind": "sphere", "center": [1,2,3], "r": 2, "instances": {"count": 3, "wat": 1}}]}"#.into(), "неизвестное поле «wat»"),
            (r#"{"version": 2, "objects": [{"kind": "cone"}]}"#.into(), "objects[0].kind"),
            (r#"{"version": 2, "terrain": {"seed": 1, "n": 32, "edits": [{"op": "carve", "x": 5, "z": 5, "radius": 10}]}}"#.into(), "terrain.edits[0].op"),
            (r#"{"version": 2, "terrain": {"seed": 1, "n": 32, "edits": [{"op": "raise", "x": 5, "z": 5, "radius": 10, "delta": 500}]}}"#.into(), "terrain.edits[0].delta"),
            (r#"{"version": 2, "terrain": {"seed": 1, "n": 32, "edits": [{"op": "flatten", "x": 5, "z": 5, "radius": 10, "target": 20, "strength": 2}]}}"#.into(), "terrain.edits[0].strength"),
        ];
        for (js, want) in cases {
            let err = SceneDoc::from_json(&js).unwrap_err();
            assert!(err.contains(want), "ожидали «{want}» в ошибке: {err}");
        }
    }
}

#[cfg(test)]
mod wp8_tests {
    use super::*;

    #[test]
    fn timeline_and_dem_roundtrip() {
        let mut p = SceneParams::default();
        p.dem_scale = 1.25;
        let doc0 = SceneDoc::from_params(&p);
        let mut doc = doc0.clone();
        doc.dem_path = Some("scenes/dem/study-07.asc".to_string());
        let mut k0 = Key::at(0.0);
        k0.sun_az_deg = Some(140.0);
        k0.cam_pos = Some(doc.camera.pos);
        k0.cam_target = Some(doc.camera.target);
        let mut k1 = Key::at(6.0);
        k1.sun_az_deg = Some(250.0);
        k1.sun_el_deg = Some(7.0);
        k1.exposure = Some(1.25);
        k1.cam_pos = Some([560.0, 70.0, 1160.0]);
        doc.timeline = Some(Timeline { duration: 6.0, keys: vec![k0, k1] });
        let js = doc.to_json();
        let back = SceneDoc::from_json(&js).expect("round-trip");
        assert_eq!(doc, back);
        // at_time: t=0 — базовые значения, t=3 — середина, t=6 — вторая точка
        let a0 = doc.at_time(0.0);
        assert_eq!(a0.params.sun_az_deg, 140.0);
        let a3 = doc.at_time(3.0);
        assert!((a3.params.sun_az_deg - 195.0).abs() < 1e-3);
        // sun_el_deg задан только в последнем ключе → константа 7.0 на всём отрезке
        assert!((a3.params.sun_el_deg - 7.0).abs() < 1e-3);
        assert!((a3.camera.pos[0] - (doc.camera.pos[0] + 560.0) * 0.5).abs() < 1e-2);
        let a6 = doc.at_time(6.0);
        assert_eq!(a6.params.sun_az_deg, 250.0);
        assert_eq!(a6.camera.pos, [560.0, 70.0, 1160.0]);
        // без таймлайна at_time — копия
        let plain = doc0.at_time(5.0);
        assert_eq!(plain, doc0);
    }

    #[test]
    fn bad_timeline_error_with_path() {
        let cases: Vec<(&str, &str)> = vec![
            (r#"{"version": 2, "timeline": {"duration": 5, "keys": []}}"#, "timeline.keys"),
            (r#"{"version": 2, "timeline": {"duration": 5, "keys": [{"t": 0, "sun_az_deg": 1}, {"t": 1}]}}"#, "timeline.keys[1]"),
            (r#"{"version": 2, "timeline": {"duration": 5, "keys": [{"t": 0, "sun_az_deg": 1}, {"t": 9, "exposure": 1}]}}"#, "timeline.keys[1].t"),
            (r#"{"version": 2, "timeline": {"duration": 5, "keys": [{"t": 0, "sun_az_deg": 1, "wat": 1}]}}"#, "неизвестное поле «wat»"),
            (r#"{"version": 2, "terrain": {"seed": 1, "n": 32, "dem": 5}}"#, "terrain.dem"),
            (r#"{"version": 2, "terrain": {"seed": 1, "n": 32, "dem_scale": 0}}"#, "dem_scale"),
            (r#"{"version": 2, "terrain": {"seed": 1, "n": 32, "dem_scale": 200}}"#, "dem_scale"),
        ];
        for (js, want) in cases {
            let err = SceneDoc::from_json(js).unwrap_err();
            assert!(err.contains(want), "ожидали «{want}» в ошибке: {err}");
        }
    }

    #[test]
    fn dem_scene_builds_from_asc_file() {
        // экспортируем рельеф по умолчанию в out/, читаем сценой через terrain.dem
        let mut p = SceneParams::default();
        p.terrain_n = 32; // маленькая сетка для теста
        let base = p.build();
        let asc = crate::exchange::dem_asc(&base.terrain);
        let tmp = std::env::temp_dir().join("moraine_dem_test.asc");
        std::fs::write(&tmp, &asc).unwrap();
        let path = tmp.to_string_lossy().replace('\\', "/");
        let js = format!(
            r#"{{"version": 2, "terrain": {{"seed": 7, "n": 32, "sea_level": 14, "water": false, "dem": "{path}"}}, "objects": []}}"#
        );
        let doc = SceneDoc::from_json(&js).expect("дем-сцена");
        let (scene, _) = doc.build(1.0);
        // высоты DEM-рельефа близки к исходным (сетка та же 32, DEM 33×33 → растяжка 1:1)
        let mut max_err = 0.0f32;
        for (a, b) in scene.terrain.h.iter().zip(base.terrain.h.iter()) {
            max_err = max_err.max((a - b).abs());
        }
        assert!(max_err < 0.05, "DEM-рельеф в сцене: ошибка {max_err}");
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod wp9_tests {
    use super::*;

    #[test]
    fn csg_and_metaballs_roundtrip() {
        let mut p = SceneParams::default();
        let mut g = MetaballGroup {
            balls: vec![
                Ball { c: V3::new(480.0, 30.0, 900.0), r: 14.0 },
                Ball { c: V3::new(496.0, 30.0, 900.0), r: 10.0 },
            ],
            material: Material::boulder(),
            threshold: 1.0,
        };
        g.material.albedo = V3::new(0.4, 0.2, 0.1);
        p.metaballs = vec![g];
        let mut doc = SceneDoc::from_params(&p);
        doc.objects.clear();
        doc.objects.push(Object::csg(
            BoolOp::Subtract,
            CsgPrim::sphere(V3::new(500.0, 28.0, 890.0), 14.0),
            CsgPrim::boxx(V3::new(500.0, 28.0, 890.0), V3::new(5.0, 9.0, 6.0), 30.0),
            Material::boulder(),
        ));
        doc.objects.push(Object::csg(
            BoolOp::Union,
            CsgPrim::cylinder(V3::new(440.0, 20.0, 900.0), 6.0, 4.0, 18.0),
            CsgPrim::sphere(V3::new(440.0, 38.0, 900.0), 6.0),
            Material::rock(),
        ));
        doc.objects.push(Object::csg(
            BoolOp::Intersect,
            CsgPrim::sphere(V3::new(420.0, 24.0, 920.0), 10.0),
            CsgPrim::sphere(V3::new(426.0, 24.0, 920.0), 10.0),
            Material::default(),
        ));
        let js = doc.to_json();
        let back = SceneDoc::from_json(&js).expect("round-trip csg/metaballs");
        assert_eq!(doc, back);
        assert!(js.contains("\"kind\": \"csg\""));
        assert!(js.contains("\"metaballs\""));
        assert!(js.contains("\"shape\": \"cylinder\""));
    }

    #[test]
    fn bad_csg_metaballs_error_with_path() {
        let cases: Vec<(String, &str)> = vec![
            (r#"{"version": 2, "objects": [{"kind": "csg", "op": "xor", "a": {"shape": "sphere", "center": [0,0,0], "r": 1}, "b": {"shape": "sphere", "center": [1,0,0], "r": 1}}]}"#.into(), "objects[0].op"),
            (r#"{"version": 2, "objects": [{"kind": "csg", "op": "union", "a": {"shape": "csg"}, "b": {"shape": "sphere", "center": [1,0,0], "r": 1}}]}"#.into(), "objects[0].a.shape"),
            (r#"{"version": 2, "objects": [{"kind": "csg", "op": "union", "a": {"shape": "sphere", "center": [0,0,0], "r": 0}, "b": {"shape": "sphere", "center": [1,0,0], "r": 1}}]}"#.into(), "objects[0].a.r"),
            (r#"{"version": 2, "objects": [{"kind": "csg", "op": "union", "a": {"shape": "sphere", "center": [0,0,0], "r": 1}}]}"#.into(), "objects[0].b"),
            (r#"{"version": 2, "metaballs": [{"balls": []}]}"#.into(), "metaballs[0].balls"),
            (r#"{"version": 2, "metaballs": [{"balls": [[1,2,3,0]]}]}"#.into(), "metaballs[0].balls[0][3]"),
            (r#"{"version": 2, "metaballs": [{"balls": [[1,2,3,4]], "threshold": 0}]}"#.into(), "metaballs[0].threshold"),
            (r#"{"version": 2, "metaballs": [{"balls": [[1,2,3]]}]}"#.into(), "metaballs[0].balls[0]"),
            (r#"{"version": 2, "metaballs": [{"balls": [[1,2,3,4]], "wat": 1}]}"#.into(), "неизвестное поле «wat»"),
        ];
        for (js, want) in cases {
            let err = SceneDoc::from_json(&js).unwrap_err();
            assert!(err.contains(want), "ожидали «{want}» в ошибке: {err}");
        }
    }
}

#[cfg(test)]
mod wp10_tests {
    use super::*;

    #[test]
    fn lattice_roundtrip_and_errors() {
        let p = SceneParams::default();
        let mut doc = SceneDoc::from_params(&p);
        doc.objects.clear();
        let l = Lattice::new([[0.5, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.25]]).unwrap();
        doc.objects.push(Object::sphere(V3::new(500.0, 30.0, 900.0), 10.0, Material::rock()).with_lattice(l));
        let mut doc2 = doc.clone();
        // деформированный бокс со скосом
        let lb = Lattice::new([[1.0, 0.3, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]).unwrap();
        doc2.objects.push(Object::boxx(V3::new(460.0, 24.0, 880.0), V3::new(6.0, 6.0, 6.0), 0.0, Material::rock()).with_lattice(lb));
        let js = doc2.to_json();
        let back = SceneDoc::from_json(&js).expect("round-trip lattice");
        assert_eq!(doc2, back);
        assert!(js.contains("\"lattice\": [[0.5, 0, 0]"));
        let bad: Vec<(String, &str)> = vec![
            (r#"{"version": 2, "objects": [{"kind": "sphere", "center": [0,0,0], "r": 5, "lattice": [[0,0,0],[0,1,0],[0,0,1]]}]}"#.into(), "вырожденная"),
            (r#"{"version": 2, "objects": [{"kind": "sphere", "center": [0,0,0], "r": 5, "lattice": [[1,0],[0,1]]}]}"#.into(), "строк"),
            (r#"{"version": 2, "objects": [{"kind": "sphere", "center": [0,0,0], "r": 5, "lattice": [[1,0,0],[0,1,0],[0,0,1,2]]}]}"#.into(), "длина"),
            (r#"{"version": 2, "objects": [{"kind": "sphere", "center": [0,0,0], "r": 5, "lattice": [[1,0,0],[0,"x",0],[0,0,1]]}]}"#.into(), "lattice[1][1]: ожидалось число"),
            (r#"{"version": 2, "objects": [{"kind": "tree", "center": [0,0,0], "height": 20, "lattice": [[1,0,0],[0,1,0],[0,0,1]]}]}"#.into(), "неизвестное поле «lattice»"),
        ];
        for (js, want) in bad {
            let err = SceneDoc::from_json(&js).unwrap_err();
            assert!(err.contains(want), "ожидали «{want}» в ошибке: {err}");
        }
    }
}

#[cfg(test)]
mod wp11_tests {
    use super::*;

    #[test]
    fn style_roundtrip_and_errors() {
        let mut doc = SceneDoc::from_params(&SceneParams::default());
        assert!(doc.to_json().contains("\"style\"") == false, "none не пишется");
        for st in crate::style::ALL_STYLES.iter().skip(1) {
            doc.style = *st;
            let js = doc.to_json();
            let back = SceneDoc::from_json(&js).unwrap_or_else(|e| panic!("{}: {e}", st.name()));
            assert_eq!(back.style, *st);
            assert_eq!(back, doc);
        }
        let err = SceneDoc::from_json(r#"{"version": 2, "style": "oil"}"#).unwrap_err();
        assert!(err.contains("style") && err.contains("oil"), "{err}");
        let err = SceneDoc::from_json(r#"{"version": 2, "style": 3}"#).unwrap_err();
        assert!(err.contains("ожидалась строка"), "{err}");
    }
}

#[cfg(test)]
mod wp12_tests {
    use super::*;

    fn tmp_obj(tag: &str, body: &str) -> String {
        let mut p = std::env::temp_dir();
        p.push(format!("moraine_wp12_{}_{}.obj", tag, std::process::id()));
        std::fs::write(&p, body).unwrap();
        p.to_string_lossy().replace('\\', "/")
    }

    const TETRA: &str = "v 0 0 0\nv 10 0 0\nv 0 10 0\nv 0 0 10\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n";

    #[test]
    fn mesh_scene_roundtrip_and_hit() {
        let f = tmp_obj("ok", TETRA);
        let js = format!(
            r#"{{"version": 2, "objects": [{{"kind": "mesh", "center": [100, 5, 200], "file": "{f}", "yaw_deg": 30, "material": {{"albedo": [0.4,0.3,0.2]}}}}]}}"#
        );
        let doc = SceneDoc::from_json(&js).unwrap();
        assert!(matches!(doc.objects[0].shape, Shape::Mesh { .. }));
        let out = doc.to_json();
        assert!(out.contains("\"kind\": \"mesh\"") && out.contains("\"file\": \""), "{out}");
        let back = SceneDoc::from_json(&out).unwrap();
        assert_eq!(back, doc);
        // сборка: меш загружен, луч попадает в призму-тетраэдр над центром
        let (scene, _cam) = doc.build(1.0);
        assert!(matches!(scene.objects[0].shape, Shape::MeshData(_)));
        let (s2, _) = doc.build(1.0);
        // кэш: та же Arc-геометрия
        let (a, b) = match (&scene.objects[0].shape, &s2.objects[0].shape) {
            (Shape::MeshData(x), Shape::MeshData(y)) => (x.clone(), y.clone()),
            _ => panic!("MeshData"),
        };
        assert!(std::sync::Arc::ptr_eq(&a, &b), "кэш меша должен возвращать ту же Arc");
        let r = crate::math::Ray { o: V3::new(101.0, 6.0, 300.0), d: V3::new(0.0, 0.0, -1.0) };
        let (t, n) = scene.objects[0].hit(&r, 1e-2, 1e6).expect("луч в тетраэдр");
        assert!(t > 40.0 && t < 200.0, "t={t}");
        assert!(n.x.is_finite() && n.y.is_finite() && n.z.is_finite(), "{n:?}");
        let _ = std::fs::remove_file(f.replace('/', "\\"));
    }

    #[test]
    fn mesh_errors_with_paths() {
        let cases: Vec<(String, &str)> = vec![
            (r#"{"version": 2, "objects": [{"kind": "mesh", "center": [0,0,0]}]}"#.into(), "objects[0].file: поле обязательно"),
            (r#"{"version": 2, "objects": [{"kind": "mesh", "center": [0,0,0], "file": "  "}]}"#.into(), "objects[0].file: пустое имя"),
            (r#"{"version": 2, "objects": [{"kind": "mesh", "center": [0,0,0], "file": 5}]}"#.into(), "objects[0].file: ожидалась строка"),
            (
                format!(r#"{{"version": 2, "objects": [{{"kind": "mesh", "center": [0,0,0], "file": "no_such_{}.obj"}}]}}"#, std::process::id()),
                "objects[0].file: не удалось прочитать",
            ),
            (r#"{"version": 2, "objects": [{"kind": "mesh", "center": [0,0,0], "file": "x.obj", "wat": 1}]}"#.into(), "неизвестное поле «wat»"),
        ];
        for (js, want) in cases {
            let e = SceneDoc::from_json(&js).unwrap_err();
            assert!(e.contains(want), "ждём «{want}», получили «{e}»");
        }
        // файл без граней / битый OBJ
        let bad = tmp_obj("bad", "v 0 0 0\nv 1 0 0\n");
        let js = format!(r#"{{"version": 2, "objects": [{{"kind": "mesh", "center": [0,0,0], "file": "{bad}"}}]}}"#);
        let e = SceneDoc::from_json(&js).unwrap_err();
        assert!(e.contains("objects[0].file:") && e.contains("нет граней"), "{e}");
        let _ = std::fs::remove_file(bad.replace('/', "\\"));
        // yaw не число
        let f = tmp_obj("yaw", TETRA);
        let js = format!(r#"{{"version": 2, "objects": [{{"kind": "mesh", "center": [0,0,0], "file": "{f}", "yaw_deg": "a"}}]}}"#);
        let e = SceneDoc::from_json(&js).unwrap_err();
        assert!(e.contains("yaw_deg") || e.contains("не число"), "{e}");
        let _ = std::fs::remove_file(f.replace('/', "\\"));
    }
}

#[cfg(test)]
mod wp13_tests {
    use super::*;

    #[test]
    fn god_rays_roundtrip_and_errors() {
        let doc0 = SceneDoc::from_params(&SceneParams::default());
        let j0 = doc0.to_json();
        assert!(!j0.contains("god_rays"), "0 не пишется");
        let mut doc = SceneDoc::from_params(&SceneParams::default());
        doc.params.god_rays = 0.8;
        let js = doc.to_json();
        assert!(js.contains("\"god_rays\": 0.8"), "{js}");
        let back = SceneDoc::from_json(&js).unwrap();
        assert_eq!(back.params.god_rays, 0.8);
        assert_eq!(back, doc);
        let e = SceneDoc::from_json(r#"{"version": 2, "sky": {"god_rays": -1}}"#).unwrap_err();
        assert!(e.contains("god_rays") && e.contains("0..4"), "{e}");
        let e = SceneDoc::from_json(r#"{"version": 2, "sky": {"god_rays": 9}}"#).unwrap_err();
        assert!(e.contains("0..4"), "{e}");
        let e = SceneDoc::from_json(r#"{"version": 2, "sky": {"god_rays": "x"}}"#).unwrap_err();
        assert!(e.contains("god_rays"), "{e}");
    }
}
