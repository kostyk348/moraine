"""WP5: DTE 18 режимов; Material.opacity/ior; рефракция CPU; JSON-поля."""
p = "src/dte.rs"
s = open(p, encoding="utf-8").read()


def rep(s, a, b, cnt=1):
    assert s.count(a) == cnt, (s.count(a), a[:80])
    return s.replace(a, b)


s = rep(
    s,
    "pub enum MixMode {\n    Mix,\n    Mul,\n    Add,\n    Screen,\n    Diff,\n    Max,\n    Min,\n}",
    "pub enum MixMode {\n    Mix,\n    Mul,\n    Add,\n    Screen,\n    Diff,\n    Max,\n    Min,\n"
    "    Overlay,\n    SoftLight,\n    HardLight,\n    Dodge,\n    Burn,\n    Exclusion,\n"
    "    Subtract,\n    Divide,\n    Average,\n    Negate,\n    Reflect,\n}",
)
s = rep(
    s,
    "            MixMode::Min => \"min\",\n        }\n    }",
    "            MixMode::Min => \"min\",\n            MixMode::Overlay => \"overlay\",\n"
    "            MixMode::SoftLight => \"softlight\",\n            MixMode::HardLight => \"hardlight\",\n"
    "            MixMode::Dodge => \"dodge\",\n            MixMode::Burn => \"burn\",\n"
    "            MixMode::Exclusion => \"exclusion\",\n            MixMode::Subtract => \"subtract\",\n"
    "            MixMode::Divide => \"divide\",\n            MixMode::Average => \"average\",\n"
    "            MixMode::Negate => \"negate\",\n            MixMode::Reflect => \"reflect\",\n        }\n    }",
)
s = rep(
    s,
    "            \"min\" => MixMode::Min,\n            _ => return None,\n        })",
    "            \"min\" => MixMode::Min,\n            \"overlay\" => MixMode::Overlay,\n"
    "            \"softlight\" => MixMode::SoftLight,\n            \"hardlight\" => MixMode::HardLight,\n"
    "            \"dodge\" => MixMode::Dodge,\n            \"burn\" => MixMode::Burn,\n"
    "            \"exclusion\" => MixMode::Exclusion,\n            \"subtract\" => MixMode::Subtract,\n"
    "            \"divide\" => MixMode::Divide,\n            \"average\" => MixMode::Average,\n"
    "            \"negate\" => MixMode::Negate,\n            \"reflect\" => MixMode::Reflect,\n"
    "            _ => return None,\n        })",
)
s = rep(
    s,
    "                    MixMode::Min => x.min(y),\n                };",
    "                    MixMode::Min => x.min(y),\n"
    "                    MixMode::Overlay => {\n"
    "                        if x < 0.5 { 2.0 * x * y } else { 1.0 - 2.0 * (1.0 - x) * (1.0 - y) }\n"
    "                    }\n"
    "                    MixMode::SoftLight => (x + (2.0 * y - 1.0) * x * (1.0 - x)).clamp(0.0, 1.0),\n"
    "                    MixMode::HardLight => {\n"
    "                        if y < 0.5 { 2.0 * x * y } else { 1.0 - 2.0 * (1.0 - x) * (1.0 - y) }\n"
    "                    }\n"
    "                    MixMode::Dodge => {\n"
    "                        if y >= 0.999 { 1.0 } else { (x / (1.0 - y)).min(1.0) }\n"
    "                    }\n"
    "                    MixMode::Burn => {\n"
    "                        if y <= 0.001 { 0.0 } else { (1.0 - (1.0 - x) / y).max(0.0) }\n"
    "                    }\n"
    "                    MixMode::Exclusion => x + y - 2.0 * x * y,\n"
    "                    MixMode::Subtract => (x - y).max(0.0),\n"
    "                    MixMode::Divide => (x / y.max(1e-4)).min(1.0),\n"
    "                    MixMode::Average => 0.5 * (x + y),\n"
    "                    MixMode::Negate => 1.0 - x,\n"
    "                    MixMode::Reflect => {\n"
    "                        if y >= 0.999 { 1.0 } else { (x * x / (1.0 - y)).min(1.0) }\n"
    "                    }\n"
    "                };",
)
s = rep(
    s,
    "    #[test]\n    fn blend_modes_exact() {",
    """    #[test]
    fn mix_mode_names_roundtrip_all_18() {
        let all = [
            MixMode::Mix, MixMode::Mul, MixMode::Add, MixMode::Screen, MixMode::Diff, MixMode::Max,
            MixMode::Min, MixMode::Overlay, MixMode::SoftLight, MixMode::HardLight, MixMode::Dodge,
            MixMode::Burn, MixMode::Exclusion, MixMode::Subtract, MixMode::Divide, MixMode::Average,
            MixMode::Negate, MixMode::Reflect,
        ];
        assert_eq!(all.len(), 18);
        for m in all {
            assert_eq!(MixMode::parse(m.name()), Some(m), "имя режима {m:?}");
        }
    }

    #[test]
    fn new_eleven_modes_exact_and_bounded() {
        let c = |v: f32| NodeKind::Const { v };
        // x = 0.5, y = 0.25, amount = 1
        let cases = [
            (MixMode::Overlay, 0.25f32),
            (MixMode::SoftLight, 0.375),
            (MixMode::HardLight, 0.25),
            (MixMode::Dodge, 2.0f32 / 3.0),
            (MixMode::Burn, 0.0),
            (MixMode::Exclusion, 0.5),
            (MixMode::Subtract, 0.25),
            (MixMode::Divide, 1.0),
            (MixMode::Average, 0.375),
            (MixMode::Negate, 0.5),
            (MixMode::Reflect, 1.0f32 / 3.0),
        ];
        for (mode, want) in cases {
            let g = DteGraph::new(
                vec![c(0.5), c(0.25), NodeKind::Blend { a: 0, b: 1, mode, amount: 1.0 }],
                2,
            )
            .unwrap();
            let got = g.eval(2, 0.3, 0.7);
            assert!((got - want).abs() < 1e-5, "{mode:?}: got {got}, want {want}");
        }
        // границы [0,1] на сетке крайних значений
        let new_modes = [
            MixMode::Overlay, MixMode::SoftLight, MixMode::HardLight, MixMode::Dodge,
            MixMode::Burn, MixMode::Exclusion, MixMode::Subtract, MixMode::Divide,
            MixMode::Average, MixMode::Negate, MixMode::Reflect,
        ];
        for mode in new_modes {
            for x in [0.0f32, 0.3, 0.5, 1.0] {
                for y in [0.0f32, 0.4, 0.99, 1.0] {
                    let g = DteGraph::new(
                        vec![c(x), c(y), NodeKind::Blend { a: 0, b: 1, mode, amount: 1.0 }],
                        2,
                    )
                    .unwrap();
                    let v = g.eval(2, 0.1, 0.2);
                    assert!(v.is_finite() && (0.0..=1.0).contains(&v), "{mode:?} x={x} y={y} → {v}");
                }
            }
        }
    }

    #[test]
    fn blend_modes_exact() {""",
)
open(p, "w", encoding="utf-8", newline="\n").write(s)
print("dte ok")

# ═══════════════════════ material.rs: opacity / ior ═══════════════════════
p = "src/material.rs"
s = open(p, encoding="utf-8").read()
s = rep(
    s,
    "    /// Самосвет (линейный).\n    pub emission: V3,\n}",
    "    /// Самосвет (линейный).\n    pub emission: V3,\n"
    "    /// Непрозрачность: 1 — обычная поверхность; <1 — пропускает (стекло), доля поверхности = opacity.\n"
    "    pub opacity: f32,\n"
    "    /// Показатель преломления (1..3) для прозрачных материалов.\n"
    "    pub ior: f32,\n}",
)
s = rep(
    s,
    "            reflect: 0.0,\n            emission: V3::new(0.0, 0.0, 0.0),\n        }\n    }\n}",
    "            reflect: 0.0,\n            emission: V3::new(0.0, 0.0, 0.0),\n            opacity: 1.0,\n            ior: 1.5,\n        }\n    }\n}",
)
s = rep(
    s,
    "            reflect: 0.0,\n            emission: V3::new(0.0, 0.0, 0.0),\n        }\n    }\n\n    pub fn with_albedo",
    "            reflect: 0.0,\n            emission: V3::new(0.0, 0.0, 0.0),\n            opacity: 1.0,\n            ior: 1.5,\n        }\n    }\n\n    pub fn with_albedo",
)
# пресеты grass/sand/rock/snow/boulder: после их emission-строк добавить поля
s = s.replace(
    "            reflect: 0.0,\n            emission: V3::new(0.0, 0.0, 0.0),\n        }\n    }\n",
    "            reflect: 0.0,\n            emission: V3::new(0.0, 0.0, 0.0),\n            opacity: 1.0,\n            ior: 1.5,\n        }\n    }\n",
)
s = rep(
    s,
    "            spec: 0.45,\n            gloss: 64.0,\n            reflect: 0.05,\n            emission: V3::new(0.0, 0.0, 0.0),\n        }\n    }",
    "            spec: 0.45,\n            gloss: 64.0,\n            reflect: 0.05,\n            emission: V3::new(0.0, 0.0, 0.0),\n            opacity: 1.0,\n            ior: 1.5,\n        }\n    }",
)
# добавить glass() перед boulder-докблоком
s = rep(
    s,
    "    /// Прибрежный камень (валуны/скалы по умолчанию).\n    pub fn boulder() -> Self {",
    "    /// Стекло: почти невидимое, сильный блик, преломление ior 1.5.\n"
    "    pub fn glass() -> Self {\n"
    "        Material {\n"
    "            albedo: V3::new(0.86, 0.93, 0.96),\n"
    "            noise_scale: 0.0,\n"
    "            noise_amt: 0.0,\n"
    "            bump: 0.0,\n"
    "            bump_scale: 0.1,\n"
    "            spec: 0.90,\n"
    "            gloss: 220.0,\n"
    "            reflect: 0.0,\n"
    "            emission: V3::new(0.0, 0.0, 0.0),\n"
    "            opacity: 0.12,\n"
    "            ior: 1.5,\n"
    "        }\n"
    "    }\n\n"
    "    /// Прибрежный камень (валуны/скалы по умолчанию).\n    pub fn boulder() -> Self {",
)
# тест стекла
s = rep(
    s,
    "    #[test]\n    fn terrain_materials_defaults_match_layers() {",
    """    #[test]
    fn glass_material_defaults_and_opacity() {
        let g = Material::glass();
        assert!(g.opacity < 0.2 && g.ior == 1.5 && g.spec > 0.5);
        assert_eq!(Material::default().opacity, 1.0);
        assert_eq!(Material::rock().ior, 1.5);
        assert_eq!(Material::default().ior, 1.5);
    }

    #[test]
    fn terrain_materials_defaults_match_layers() {""",
)
open(p, "w", encoding="utf-8", newline="\n").write(s)
print("material ok")

# ═══════════════════════ scene_doc.rs: opacity/ior в JSON ═══════════════════════
p = "src/scene_doc.rs"
s = open(p, encoding="utf-8").read()
s = rep(
    s,
    "        &[\"albedo\", \"noise_scale\", \"noise_amt\", \"bump\", \"bump_scale\", \"spec\", \"gloss\", \"reflect\", \"emission\"],",
    "        &[\"albedo\", \"noise_scale\", \"noise_amt\", \"bump\", \"bump_scale\", \"spec\", \"gloss\", \"reflect\", \"emission\", \"opacity\", \"ior\"],",
)
s = rep(
    s,
    "    m.reflect = opt_num(o, \"reflect\", m.reflect, ctx)?;",
    "    m.reflect = opt_num(o, \"reflect\", m.reflect, ctx)?;\n"
    "    m.opacity = opt_num(o, \"opacity\", m.opacity, ctx)?;\n"
    "    m.ior = opt_num(o, \"ior\", m.ior, ctx)?;",
)
s = rep(
    s,
    "    if !(0.0..=1.0).contains(&m.reflect) {\n        return Err(format!(\"{ctx}.reflect: нужно 0..1\"));\n    }\n    Ok(m)",
    "    if !(0.0..=1.0).contains(&m.reflect) {\n        return Err(format!(\"{ctx}.reflect: нужно 0..1\"));\n    }\n"
    "    if !(0.0..=1.0).contains(&m.opacity) {\n        return Err(format!(\"{ctx}.opacity: нужно 0..1\"));\n    }\n"
    "    if !(1.0..=3.0).contains(&m.ior) {\n        return Err(format!(\"{ctx}.ior: нужно 1..3\"));\n    }\n    Ok(m)",
)
s = rep(
    s,
    "        \"{{\\\"albedo\\\": [{}, {}, {}], \\\"noise_scale\\\": {}, \\\"noise_amt\\\": {}, \\\"bump\\\": {}, \\\"bump_scale\\\": {}, \\\"spec\\\": {}, \\\"gloss\\\": {}, \\\"reflect\\\": {}, \\\"emission\\\": [{}, {}, {}]}}\",",
    "        \"{{\\\"albedo\\\": [{}, {}, {}], \\\"noise_scale\\\": {}, \\\"noise_amt\\\": {}, \\\"bump\\\": {}, \\\"bump_scale\\\": {}, \\\"spec\\\": {}, \\\"gloss\\\": {}, \\\"reflect\\\": {}, \\\"emission\\\": [{}, {}, {}], \\\"opacity\\\": {}, \\\"ior\\\": {}}}\",",
)
s = rep(
    s,
    "        m.emission.x, m.emission.y, m.emission.z\n    )\n}",
    "        m.emission.x, m.emission.y, m.emission.z, m.opacity, m.ior\n    )\n}",
)
# в кейсы ошибок — проверка opacity/ior
s = rep(
    s,
    '            ("{\\"version\\": 1, \\"terrain\\": {\\"seed\\": 7, \\"n\\": 64, \\"materials\\": {}}}", "версии 2"),\n',
    '            ("{\\"version\\": 1, \\"terrain\\": {\\"seed\\": 7, \\"n\\": 64, \\"materials\\": {}}}", "версии 2"),\n'
    '            ("{\\"version\\": 2, \\"objects\\": [{\\"kind\\": \\"sphere\\", \\"center\\": [1,2,3], \\"r\\": 1, \\"material\\": {\\"opacity\\": 2}}]}", "opacity"),\n'
    '            ("{\\"version\\": 2, \\"objects\\": [{\\"kind\\": \\"sphere\\", \\"center\\": [1,2,3], \\"r\\": 1, \\"material\\": {\\"ior\\": 0.5}}]}", "ior"),\n',
)
# тест: стекло в JSON
s = rep(
    s,
    "    #[test]\n    fn v1_boulders_still_parse() {",
    """    #[test]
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
        // без opacity/ior в файле — дефолты (непрозрачный, ior 1.5)
        let d2 = SceneDoc::from_json(r#"{"version": 2, "objects": [{"kind": "sphere", "center": [1,2,3], "r": 1, "material": {"albedo": [0.5,0.5,0.5]}}]}"#).unwrap();
        assert_eq!(d2.objects[0].material.opacity, 1.0);
        assert_eq!(d2.objects[0].material.ior, 1.5);
    }

    #[test]
    fn v1_boulders_still_parse() {""",
)
open(p, "w", encoding="utf-8", newline="\n").write(s)
print("scene_doc ok")

# ═══════════════════════ render.rs: рефракция ═══════════════════════
p = "src/render.rs"
s = open(p, encoding="utf-8").read()
s = rep(
    s,
    "/// Занят ли путь к бесконечности по направлению d (тень).",
    """/// Преломление по Снеллиусу — та же формула, что WGSL `refract(e1, e2, eta)`:
/// e2 — нормаль против луча; при полном внутреннем отражении возвращает нулевой вектор.
#[inline]
fn refract_wgsl(e1: V3, e2: V3, eta: f32) -> V3 {
    let c = e2.dot(e1);
    let k = 1.0 - eta * eta * (1.0 - c * c);
    if k < 0.0 {
        return V3::new(0.0, 0.0, 0.0);
    }
    e1 * eta - e2 * (eta * c + k.sqrt())
}

/// Занят ли путь к бесконечности по направлению d (тень).""",
)
s = rep(
    s,
    """    let direct = lit_surface(scene, p, n, ray.d, albedo, mat.spec, mat.gloss, mat.emission, acc);
    let mut col = direct;
    if mat.reflect > 1e-3 && depth < 2 {
        let rdir = ray.d.reflect(n);
        let r = trace(scene, &Ray { o: p + n * 0.05, d: rdir }, depth + 1, acc, cfg);
        col = col.lerp(r, mat.reflect.min(1.0));
    }
    apply_fog(scene, col, ray.d, t, cfg)
}""",
    """    let direct = lit_surface(scene, p, n, ray.d, albedo, mat.spec, mat.gloss, mat.emission, acc);
    let mut col = direct;
    if mat.opacity < 0.999 && depth < 3 {
        // прозрачность: доля opacity достаётся поверхности, остальное — преломлённому лучу
        let op = mat.opacity.clamp(0.0, 1.0);
        let ior = mat.ior.clamp(1.0, 3.0);
        let entering = ray.d.dot(n) < 0.0;
        let nli = if entering { n } else { -n };
        let eta = if entering { 1.0 / ior } else { ior };
        let mut d2 = refract_wgsl(ray.d, nli, eta);
        if d2.len() < 0.5 {
            d2 = ray.d.reflect(nli); // полное внутреннее отражение
        }
        let off = if entering { -n * 0.05 } else { n * 0.05 };
        let behind = trace(scene, &Ray { o: p + off, d: d2.norm() }, depth + 1, acc, cfg);
        col = direct * op + behind * (1.0 - op);
    } else if mat.reflect > 1e-3 && depth < 2 {
        let rdir = ray.d.reflect(n);
        let r = trace(scene, &Ray { o: p + n * 0.05, d: rdir }, depth + 1, acc, cfg);
        col = col.lerp(r, mat.reflect.min(1.0));
    }
    apply_fog(scene, col, ray.d, t, cfg)
}""",
)
open(p, "w", encoding="utf-8", newline="\n").write(s)
print("render ok")
