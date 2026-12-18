//! Формат сцены `*.moraine.json` v1 (WP2). Своя сериализация без зависимостей:
//! мини-JSON (парсер + писатель) и строгая валидация схемы с путями ошибок.
//!
//! Схема v1:
//! ```json
//! { "version": 1, "name": "study-07",
//!   "camera":  { "pos": [x,y,z], "target": [x,y,z], "fov_y_deg": 50 },
//!   "sky":     { "sun_az_deg": 140.0, "sun_el_deg": 13.0, "cloud_cover": 0.38,
//!                "fog": 0.0003, "ambient": 0.22, "exposure": 1.0 },
//!   "terrain": { "seed": 7, "n": 192, "sea_level": 14, "water": true },
//!   "boulders":[ { "c": [x,y,z], "r": 18, "albedo": [r,g,b] }, ... ] }
//! ```
//! Необязательные блоки/поля берутся из `SceneParams::default()`. Неизвестные поля —
//! ошибка (ловит опечатки). `.bry/.br6` сознательно не поддерживается (закрытый
//! Axiom-контейнер, см. DECISION.md).

use crate::camera::Camera;
use crate::math::V3;
use crate::scene::{Scene, SceneParams, Sphere};

pub const FORMAT_VERSION: u32 = 1;
pub const DEFAULT_SCENE_NAME: &str = "study-07";
pub const MAX_BOULDERS: usize = 64;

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
    pub boulders: Vec<Sphere>,
}

impl SceneDoc {
    /// Документ из текущих параметров: камера STUDY 07, валуны по умолчанию.
    pub fn from_params(p: &SceneParams) -> Self {
        SceneDoc {
            name: DEFAULT_SCENE_NAME.to_string(),
            camera: CameraSpec::study07(),
            params: p.clone(),
            boulders: p.default_boulders(),
        }
    }

    /// Собрать Scene + Camera (aspect — от кадра).
    pub fn build(&self, aspect: f32) -> (Scene, Camera) {
        (
            self.params.build_with_boulders(self.boulders.clone()),
            self.camera.to_camera(aspect),
        )
    }

    /// Сериализация в JSON (детерминированный порядок полей, короткая запись f32).
    pub fn to_json(&self) -> String {
        let p = &self.params;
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
            "  \"sky\": {{\"sun_az_deg\": {}, \"sun_el_deg\": {}, \"cloud_cover\": {}, \"fog\": {}, \"ambient\": {}, \"exposure\": {}}},\n",
            p.sun_az_deg, p.sun_el_deg, p.cloud_cover, p.fog, p.ambient, p.exposure
        ));
        s.push_str(&format!(
            "  \"terrain\": {{\"seed\": {}, \"n\": {}, \"sea_level\": {}, \"water\": {}}},\n",
            p.seed, p.terrain_n, p.sea_level, p.water
        ));
        s.push_str("  \"boulders\": [");
        for (i, b) in self.boulders.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                "\n    {{\"c\": [{}, {}, {}], \"r\": {}, \"albedo\": [{}, {}, {}]}}",
                b.c.x, b.c.y, b.c.z, b.r, b.albedo.x, b.albedo.y, b.albedo.z
            ));
        }
        if !self.boulders.is_empty() {
            s.push_str("\n  ");
        }
        s.push_str("]\n}\n");
        s
    }

    /// Разбор JSON со строгой проверкой схемы. Ошибка — с путём до поля.
    pub fn from_json(text: &str) -> Result<SceneDoc, String> {
        let root = parse_json(text)?;
        let o = as_obj(&root, "корень")?;
        check_keys(o, &["version", "name", "camera", "sky", "terrain", "boulders"], "корень")?;

        let ver = want_num(o, "version", "корень")?;
        if ver != FORMAT_VERSION as f32 {
            return Err(format!(
                "версия {} не поддерживается (поддерживается {FORMAT_VERSION})",
                trim_num(ver)
            ));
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
                &["sun_az_deg", "sun_el_deg", "cloud_cover", "fog", "ambient", "exposure"],
                "sky",
            )?;
            p.sun_az_deg = opt_num(so, "sun_az_deg", p.sun_az_deg, "sky")?;
            p.sun_el_deg = opt_num(so, "sun_el_deg", p.sun_el_deg, "sky")?;
            p.cloud_cover = opt_num(so, "cloud_cover", p.cloud_cover, "sky")?;
            p.fog = opt_num(so, "fog", p.fog, "sky")?;
            p.ambient = opt_num(so, "ambient", p.ambient, "sky")?;
            p.exposure = opt_num(so, "exposure", p.exposure, "sky")?;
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
            check_keys(to, &["seed", "n", "sea_level", "water"], "terrain")?;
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
        }

        let mut boulders = p.default_boulders();
        if let Some(bs) = get(o, "boulders") {
            let J::Arr(items) = bs else {
                return Err("boulders: ожидался массив".to_string());
            };
            if items.len() > MAX_BOULDERS {
                return Err(format!("boulders: {} > MAX_BOULDERS {MAX_BOULDERS}", items.len()));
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
                v.push(Sphere {
                    c: V3::new(c[0], c[1], c[2]),
                    r,
                    albedo: V3::new(a[0], a[1], a[2]),
                });
            }
            boulders = v;
        }
        p.terrain_dte = None;

        if !(cam_finite(&camera)) {
            return Err("camera: нечисловые координаты".to_string());
        }
        for b in &boulders {
            if !(b.c.x.is_finite() && b.c.y.is_finite() && b.c.z.is_finite()) {
                return Err("boulders: нечисловые координаты".to_string());
            }
        }
        Ok(SceneDoc {
            name,
            camera,
            params: p,
            boulders,
        })
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_default() {
        let p = SceneParams::default();
        let doc = SceneDoc::from_params(&p);
        let json = doc.to_json();
        let back = SceneDoc::from_json(&json).expect("round-trip обязан разбираться");
        assert_eq!(doc, back);
        // и повторная сериализация совпадает байт-в-байт (детерминизм)
        assert_eq!(json, back.to_json());
    }

    #[test]
    fn defaults_for_omitted_blocks() {
        let doc = SceneDoc::from_json("{\"version\": 1}").unwrap();
        assert_eq!(doc.params.terrain_n, 192);
        assert_eq!(doc.params.seed, 7);
        assert_eq!(doc.params.sun_az_deg, 140.0);
        assert_eq!(doc.camera, CameraSpec::study07());
        assert_eq!(doc.boulders.len(), 3);
        assert_eq!(doc.name, "study-07");
    }

    #[test]
    fn custom_scene_parses_and_builds() {
        let json = r#"{
          "version": 1, "name": "острів — тест",
          "camera": {"pos": [1, 2, 3], "target": [4, 5, 6], "fov_y_deg": 60},
          "sky": {"sun_az_deg": 300, "sun_el_deg": 60, "cloud_cover": 0.1, "fog": 0.0, "ambient": 0.3, "exposure": 1.2},
          "terrain": {"seed": 42, "n": 32, "sea_level": 5, "water": false},
          "boulders": [{"c": [10, 20, 30], "r": 4, "albedo": [0.1, 0.2, 0.3]}]
        }"#;
        let doc = SceneDoc::from_json(json).unwrap();
        assert_eq!(doc.name, "острів — тест");
        assert_eq!(doc.params.seed, 42);
        assert_eq!(doc.params.terrain_n, 32);
        assert!(!doc.params.water);
        assert_eq!(doc.boulders.len(), 1);
        assert_eq!(doc.boulders[0].r, 4.0);
        let (scene, cam) = doc.build(16.0 / 9.0);
        assert!(scene.water_y.is_none());
        assert_eq!(scene.boulders.len(), 1);
        assert_eq!(cam.pos.x, 1.0);
        assert!((cam.aspect - 16.0 / 9.0).abs() < 1e-6);
        // escaped строка переживает round-trip
        let j2 = doc.to_json();
        let back = SceneDoc::from_json(&j2).unwrap();
        assert_eq!(doc.name, back.name);
    }

    #[test]
    fn errors_have_paths() {
        let cases = [
            ("{\"version\": 2}", "версия 2"),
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
        assert_eq!(doc.boulders.len(), 3);
        assert!((doc.boulders[0].c.y - (p.sea_level + 5.0)).abs() < 1e-5);
    }
}
