//! DTE — Deep Texture Editor core (WP3; чистая комната по описанию поведения Bryce,
//! без кода Bryce): граф скалярных полей [0,1] на UV.
//!
//! Узлы: Noise (fBm / ridged), Ramp (smoothstep), Blend (7 режимов смешения из 18
//! у Bryce), Warp (доменная деформация), Const. Граф ацикличен по построению:
//! каждый узел ссылается только на предыдущие — рекурсия ограничена длиной графа.
//!
//! Выходы: (а) 16-битная карта высот `heightfield` — регенерация в любом разрешении
//! даёт те же высоты в общих точках (как DTE-террейн у Bryce); (б) далее — альбедо,
//! bump и альфа материалов (WP4).

use crate::math::smoothstep;
use crate::noise::{fbm2, ridged2};
use crate::terrain::HeightField;

pub const MAX_NODES: usize = 64;
pub const MAX_DEPTH: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixMode {
    Mix,
    Mul,
    Add,
    Screen,
    Diff,
    Max,
    Min,
    Overlay,
    SoftLight,
    HardLight,
    Dodge,
    Burn,
    Exclusion,
    Subtract,
    Divide,
    Average,
    Negate,
    Reflect,
}

impl MixMode {
    pub fn name(self) -> &'static str {
        match self {
            MixMode::Mix => "mix",
            MixMode::Mul => "mul",
            MixMode::Add => "add",
            MixMode::Screen => "screen",
            MixMode::Diff => "diff",
            MixMode::Max => "max",
            MixMode::Min => "min",
            MixMode::Overlay => "overlay",
            MixMode::SoftLight => "softlight",
            MixMode::HardLight => "hardlight",
            MixMode::Dodge => "dodge",
            MixMode::Burn => "burn",
            MixMode::Exclusion => "exclusion",
            MixMode::Subtract => "subtract",
            MixMode::Divide => "divide",
            MixMode::Average => "average",
            MixMode::Negate => "negate",
            MixMode::Reflect => "reflect",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "mix" => MixMode::Mix,
            "mul" => MixMode::Mul,
            "add" => MixMode::Add,
            "screen" => MixMode::Screen,
            "diff" => MixMode::Diff,
            "max" => MixMode::Max,
            "min" => MixMode::Min,
            "overlay" => MixMode::Overlay,
            "softlight" => MixMode::SoftLight,
            "hardlight" => MixMode::HardLight,
            "dodge" => MixMode::Dodge,
            "burn" => MixMode::Burn,
            "exclusion" => MixMode::Exclusion,
            "subtract" => MixMode::Subtract,
            "divide" => MixMode::Divide,
            "average" => MixMode::Average,
            "negate" => MixMode::Negate,
            "reflect" => MixMode::Reflect,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    /// fBm или ridged-шум: x = u·freq + ox, z = v·freq + oy.
    Noise { seed: u32, freq: f32, ox: f32, oy: f32, octaves: u32, lac: f32, gain: f32, ridged: bool },
    /// smoothstep(e0, e1, input).
    Ramp { input: u32, e0: f32, e1: f32 },
    /// x = a, m = mode(a, b), результат = mix(x, m, amount).
    Blend { a: u32, b: u32, mode: MixMode, amount: f32 },
    /// Доменная деформация: input(u + amp·(wu−0.5), v + amp·(wv−0.5)).
    Warp { input: u32, wu: u32, wv: u32, amp: f32 },
    Const { v: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct DteGraph {
    pub nodes: Vec<NodeKind>,
    /// Индекс узла-выхода (0..nodes.len()).
    pub output: u32,
}

impl DteGraph {
    /// Проверка: непустой граф, ≤ MAX_NODES, все ссылки — только на предыдущие узлы
    /// (ацикличность), output в границах.
    pub fn new(nodes: Vec<NodeKind>, output: u32) -> Result<Self, String> {
        if nodes.is_empty() {
            return Err("DTE: пустой граф".to_string());
        }
        if nodes.len() > MAX_NODES {
            return Err(format!("DTE: {} узлов > MAX_NODES {MAX_NODES}", nodes.len()));
        }
        for (i, n) in nodes.iter().enumerate() {
            let i = i as u32;
            let chk = |r: u32, what: &str| -> Result<(), String> {
                if r >= i {
                    return Err(format!(
                        "DTE: узел {i} ({what}) ссылается на {r} — допустимы только предыдущие узлы (ацикличность)"
                    ));
                }
                Ok(())
            };
            match n {
                NodeKind::Noise { .. } | NodeKind::Const { .. } => {}
                NodeKind::Ramp { input, .. } => chk(*input, "ramp")?,
                NodeKind::Blend { a, b, .. } => {
                    chk(*a, "blend.a")?;
                    chk(*b, "blend.b")?;
                }
                NodeKind::Warp { input, wu, wv, .. } => {
                    chk(*input, "warp.input")?;
                    chk(*wu, "warp.wu")?;
                    chk(*wv, "warp.wv")?;
                }
            }
        }
        if output as usize >= nodes.len() {
            return Err(format!("DTE: output {output} вне графа ({} узлов)", nodes.len()));
        }
        Ok(DteGraph { nodes, output })
    }

    /// Значение узла idx в UV (u, v) ∈ R². Результат в [0,1] для узлов, кроме Add/Blend(mul…)
    /// без ограничения — потребители (heightfield, материалы) клампят сами.
    pub fn eval(&self, idx: u32, u: f32, v: f32) -> f32 {
        self.eval_depth(idx, u, v, 0)
    }

    fn eval_depth(&self, idx: u32, u: f32, v: f32, depth: u32) -> f32 {
        if depth > MAX_DEPTH || idx as usize >= self.nodes.len() {
            return 0.0;
        }
        match &self.nodes[idx as usize] {
            NodeKind::Noise { seed, freq, ox, oy, octaves, lac, gain, ridged } => {
                let x = u * freq + ox;
                let z = v * freq + oy;
                if *ridged {
                    ridged2(x, z, *octaves, *seed, *lac, *gain)
                } else {
                    fbm2(x, z, *octaves, *seed, *lac, *gain)
                }
                .clamp(0.0, 1.0)
            }
            NodeKind::Ramp { input, e0, e1 } => {
                smoothstep(*e0, *e1, self.eval_depth(*input, u, v, depth + 1))
            }
            NodeKind::Blend { a, b, mode, amount } => {
                let x = self.eval_depth(*a, u, v, depth + 1);
                let y = self.eval_depth(*b, u, v, depth + 1);
                let m = match mode {
                    MixMode::Mix => y,
                    MixMode::Mul => x * y,
                    MixMode::Add => x + y,
                    MixMode::Screen => 1.0 - (1.0 - x) * (1.0 - y),
                    MixMode::Diff => (x - y).abs(),
                    MixMode::Max => x.max(y),
                    MixMode::Min => x.min(y),
                    MixMode::Overlay => {
                        if x < 0.5 { 2.0 * x * y } else { 1.0 - 2.0 * (1.0 - x) * (1.0 - y) }
                    }
                    MixMode::SoftLight => (x + (2.0 * y - 1.0) * x * (1.0 - x)).clamp(0.0, 1.0),
                    MixMode::HardLight => {
                        if y < 0.5 { 2.0 * x * y } else { 1.0 - 2.0 * (1.0 - x) * (1.0 - y) }
                    }
                    MixMode::Dodge => {
                        if y >= 0.999 { 1.0 } else { (x / (1.0 - y)).min(1.0) }
                    }
                    MixMode::Burn => {
                        if y <= 0.001 { 0.0 } else { (1.0 - (1.0 - x) / y).max(0.0) }
                    }
                    MixMode::Exclusion => x + y - 2.0 * x * y,
                    MixMode::Subtract => (x - y).max(0.0),
                    MixMode::Divide => (x / y.max(1e-4)).min(1.0),
                    MixMode::Average => 0.5 * (x + y),
                    MixMode::Negate => 1.0 - x,
                    MixMode::Reflect => {
                        if y >= 0.999 { 1.0 } else { (x * x / (1.0 - y)).min(1.0) }
                    }
                };
                x + (m - x) * amount.clamp(0.0, 1.0)
            }
            NodeKind::Warp { input, wu, wv, amp } => {
                let du = self.eval_depth(*wu, u, v, depth + 1) - 0.5;
                let dv = self.eval_depth(*wv, u, v, depth + 1) - 0.5;
                self.eval_depth(*input, u + amp * du, v + amp * dv, depth + 1).clamp(0.0, 1.0)
            }
            NodeKind::Const { v } => v.clamp(0.0, 1.0),
        }
    }
}

/// Канонический DTE-граф «RIDGED FIELD»: fBm + ridged-хребты (Ramp sharpen, Blend),
/// доменный Warp двумя fBm-полями. Демо к WP3 (террейн по кнопке `--dte-terrain`).
pub fn ridged_field(seed: u32) -> DteGraph {
    let nodes = vec![
        NodeKind::Noise { seed, freq: 3.1, ox: 3.7, oy: -1.9, octaves: 6, lac: 2.02, gain: 0.5, ridged: false },
        NodeKind::Noise { seed: seed ^ 0x9E37_79B9, freq: 2.3, ox: 11.3, oy: -4.7, octaves: 6, lac: 2.07, gain: 0.52, ridged: true },
        NodeKind::Ramp { input: 1, e0: 0.25, e1: 0.95 },
        NodeKind::Blend { a: 0, b: 2, mode: MixMode::Mix, amount: 0.60 },
        NodeKind::Noise { seed: seed ^ 0x1234_5678, freq: 5.0, ox: -7.1, oy: 2.3, octaves: 4, lac: 2.0, gain: 0.5, ridged: false },
        NodeKind::Noise { seed: seed ^ 0x8765_4321, freq: 5.0, ox: 4.2, oy: 9.6, octaves: 4, lac: 2.0, gain: 0.5, ridged: false },
        NodeKind::Warp { input: 3, wu: 4, wv: 5, amp: 0.35 },
    ];
    DteGraph::new(nodes, 6).expect("канонический граф ацикличен")
}

/// 16-битная карта высот из DTE-графа:
/// q = round(clamp(v,0,1)·65535) (u16), h = h_min + q/65535·(h_max − h_min).
/// Значение узла — функция только UV, поэтому регенерация с другой сеткой даёт
/// те же q в общих точках (без потери детализации).
pub fn heightfield(g: &DteGraph, out: u32, n: usize, size: f32, h_min: f32, h_max: f32) -> HeightField {
    let out = if out as usize >= g.nodes.len() { g.output } else { out };
    HeightField::from_fn(n, size, |x, z| {
        let v = g.eval(out, x / size, z / size).clamp(0.0, 1.0);
        let q = (v * 65535.0).round() as u16;
        h_min + (q as f32 / 65535.0) * (h_max - h_min)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::smoothstep;

    #[test]
    fn graph_rejects_cycles_and_bad_output() {
        // self-ref
        let bad = vec![NodeKind::Ramp { input: 0, e0: 0.0, e1: 1.0 }];
        assert!(DteGraph::new(bad, 0).is_err());
        // forward ref
        let bad = vec![
            NodeKind::Ramp { input: 1, e0: 0.0, e1: 1.0 },
            NodeKind::Const { v: 0.5 },
        ];
        assert!(DteGraph::new(bad, 0).is_err());
        // output вне графа
        let ok_nodes = vec![NodeKind::Const { v: 0.5 }];
        assert!(DteGraph::new(ok_nodes.clone(), 1).is_err());
        assert!(DteGraph::new(Vec::new(), 0).is_err());
        // корректный
        assert!(DteGraph::new(ok_nodes, 0).is_ok());
        // TOO many
        assert!(DteGraph::new(vec![NodeKind::Const { v: 0.5 }; MAX_NODES + 1], 0).is_err());
    }

    #[test]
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
    fn blend_modes_exact() {
        let c = |v: f32| NodeKind::Const { v };
        let cases = [
            (MixMode::Mix, 0.25f32),
            (MixMode::Mul, 0.125),
            (MixMode::Add, 0.75),
            (MixMode::Screen, 0.625),
            (MixMode::Diff, 0.25),
            (MixMode::Max, 0.5),
            (MixMode::Min, 0.25),
        ];
        for (mode, want) in cases {
            let g = DteGraph::new(
                vec![c(0.5), c(0.25), NodeKind::Blend { a: 0, b: 1, mode, amount: 1.0 }],
                2,
            )
            .unwrap();
            let got = g.eval(2, 0.3, 0.7);
            assert!((got - want).abs() < 1e-6, "{mode:?}: got {got}, want {want}");
        }
        // amount = 0 → всегда a
        let g = DteGraph::new(
            vec![c(0.5), c(0.25), NodeKind::Blend { a: 0, b: 1, mode: MixMode::Mul, amount: 0.0 }],
            2,
        )
        .unwrap();
        assert!((g.eval(2, 0.0, 0.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn ramp_and_warp_behave() {
        let g = DteGraph::new(
            vec![
                NodeKind::Const { v: 0.0 },
                NodeKind::Const { v: 1.0 },
                NodeKind::Ramp { input: 1, e0: 0.0, e1: 1.0 },
                NodeKind::Ramp { input: 0, e0: 0.0, e1: 1.0 },
            ],
            2,
        )
        .unwrap();
        assert_eq!(g.eval(2, 0.1, 0.1), 1.0);
        assert_eq!(g.eval(3, 0.1, 0.1), 0.0);
        // warp константы не меняет значение (сдвиг UV для Const безразличен)
        let g = DteGraph::new(
            vec![
                NodeKind::Const { v: 0.4 },
                NodeKind::Const { v: 0.9 },
                NodeKind::Const { v: 0.1 },
                NodeKind::Warp { input: 0, wu: 1, wv: 2, amp: 0.5 },
            ],
            3,
        )
        .unwrap();
        assert!((g.eval(3, 0.5, 0.5) - 0.4).abs() < 1e-6);
        // Warp реально меняет гладкое поле
        let nodes = vec![
            NodeKind::Noise { seed: 3, freq: 2.0, ox: 0.0, oy: 0.0, octaves: 4, lac: 2.0, gain: 0.5, ridged: false },
            NodeKind::Noise { seed: 9, freq: 3.0, ox: 1.0, oy: 2.0, octaves: 3, lac: 2.0, gain: 0.5, ridged: false },
            NodeKind::Warp { input: 0, wu: 1, wv: 1, amp: 0.6 },
        ];
        let g = DteGraph::new(nodes, 2).unwrap();
        let mut diff = 0.0f32;
        for i in 0..50 {
            let u = i as f32 * 0.021;
            let base = fbm2(u * 2.0, u * 0.5 * 2.0, 4, 3, 2.0, 0.5);
            diff += (g.eval(2, u, u * 0.5) - base).abs();
        }
        assert!(diff > 1e-3, "warp не изменил поле: {diff}");
    }

    #[test]
    fn ridged_field_range_deterministic() {
        let g = ridged_field(7);
        let g2 = ridged_field(7);
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for iy in 0..40 {
            for ix in 0..40 {
                let u = ix as f32 / 40.0;
                let v = iy as f32 / 40.0;
                let a = g.eval(g.output, u, v);
                let b = g2.eval(g2.output, u, v);
                assert_eq!(a, b, "DTE обязан быть детерминированным");
                assert!((0.0..=1.0).contains(&a), "выход вне [0,1]: {a}");
                min = min.min(a);
                max = max.max(a);
            }
        }
        assert!(max - min > 0.3, "поле вырождено: [{min}, {max}]");
        // Шум реально меняется по полю и другой seed даёт другое поле
        let g3 = ridged_field(8);
        assert_ne!(g.eval(g.output, 0.3, 0.4), g3.eval(g3.output, 0.3, 0.4));
    }

    #[test]
    fn heightmap_16bit_regenerates_identically() {
        let g = ridged_field(7);
        let h64 = heightfield(&g, g.output, 64, 1024.0, -12.0, 170.0);
        let h256 = heightfield(&g, g.output, 256, 1024.0, -12.0, 170.0);
        // общие точки: вершины сетки 64² совпадают с каждой 4-й вершиной 256²
        let mut checked = 0;
        for iz in 0..=64 {
            for ix in 0..=64 {
                let a = h64.h[iz * 65 + ix];
                let b = h256.h[(iz * 4) * 257 + (ix * 4)];
                assert_eq!(a, b, "регенерация в другом разрешении: ({ix},{iz}) {a} != {b}");
                // и обе лежат на 16-битной сетке значений
                let k = (a - (-12.0)) / 182.0 * 65535.0;
                assert!((k - k.round()).abs() < 1e-2, "высота не из 16-битной сетки: {k}");
                checked += 1;
            }
        }
        assert_eq!(checked, 65 * 65);
        // границы диапазона: поле в [h_min, h_max]; пик заметно выше моря
        assert!(h64.max_h <= 170.0 + 1e-3, "max_h выше h_max: {}", h64.max_h);
        assert!(h64.max_h > 50.0, "рельеф подозрительно низкий: {}", h64.max_h);
        assert!(h64.h.iter().all(|&v| v >= -12.0 - 1e-3 && v <= 170.0 + 1e-3));
        assert!(h64.h.iter().any(|&v| v < 14.0), "должны быть низины ниже уровня моря 14 (побережье)");
        assert!(h64.h.iter().all(|&v| v >= -12.0), "ниже h_min");
    }

    #[test]
    fn heightfield_via_dte_has_relief() {
        let g = ridged_field(7);
        let f = heightfield(&g, g.output, 96, 1024.0, -12.0, 170.0);
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &v in &f.h {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        assert!(hi - lo > 60.0, "рельеф из DTE плоский: [{lo}, {hi}]");
        assert_eq!(smoothstep(0.0, 1.0, 0.5), 0.5);
    }
}
