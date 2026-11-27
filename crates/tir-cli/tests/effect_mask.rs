//! The Effect mask that land-changing nodes carry: the engine blends a node's Height outputs
//! back towards the land it was given, `a + (b - a) * m`. Unwired, every shipped Scene and
//! Recipe cooks byte for byte as it did before the pin existed; wired, it is the same blend
//! as a Layer With Mask, survives a save and load, and CPU and GPU agree within the erosion
//! parity tolerance.

mod common;

use std::sync::Arc;
use tir_core::{
    CancelToken, CookCtx, CookError, CookTarget, DataKind, EFFECT_MASK_PIN, Engine, Extent, Field,
    Graph, NodeId, NodeImpl, NodeSchema, ParamValue, Params, PinRef, Registry, Value,
};

/// The nodes that carry an Effect mask. Rivers and Sea lay water (masking them leaves water
/// standing at the mask's edge, as masking a group after the water would); Plateau and Invert
/// have no land coming in; combiners and selectors already take a mask or choose by one.
const EFFECT_NODES: [&str; 14] = [
    "blur",
    "clamp",
    "crest_sharpen",
    "erode_min",
    "erosion",
    "fill_sinks",
    "hydraulic_erode",
    "normalize",
    "remap",
    "sharpen",
    "terrace",
    "thermal_erode",
    "transform",
    "warp",
];

fn pin(node: NodeId, pin: u16) -> PinRef {
    PinRef { node, pin }
}

fn add(g: &mut Graph, t: &str, params: &[(&str, ParamValue)]) -> NodeId {
    let mut p = tir_nodes::registry().schema(t).unwrap().default_params();
    for (k, v) in params {
        p.insert((*k).into(), v.clone());
    }
    g.add_node(t, p, [0.0; 2])
}

fn bits(v: &[Value]) -> Vec<Vec<u32>> {
    v.iter()
        .map(|v| match v {
            Value::Height(f) | Value::Mask(f) => f.data.iter().map(|x| x.to_bits()).collect(),
            Value::Colour(c) => c.data.iter().flatten().map(|x| x.to_bits()).collect(),
            Value::Direction(d) => d.data.iter().flatten().map(|x| x.to_bits()).collect(),
        })
        .collect()
}

/// A node as it was before it had an Effect mask: the same type and cook, without the pin.
struct WithoutEffectMask {
    inner: Arc<dyn NodeImpl>,
    schema: NodeSchema,
}

impl NodeImpl for WithoutEffectMask {
    fn schema(&self) -> &NodeSchema {
        &self.schema
    }
    fn cook(
        &self,
        ctx: &CookCtx,
        inputs: &[Option<Value>],
        params: &Params,
    ) -> Result<Vec<Value>, CookError> {
        self.inner.cook(ctx, inputs, params)
    }
}

fn registry_without_effect_masks() -> Registry {
    let full = tir_nodes::registry();
    let mut reg = Registry::new();
    for s in full.schemas() {
        let mut schema = s.clone();
        schema.inputs.retain(|p| !p.effect_mask);
        reg.register(WithoutEffectMask {
            inner: full.get(&s.type_id).unwrap().clone(),
            schema,
        });
    }
    reg
}

#[test]
fn the_effect_mask_is_on_the_land_changing_nodes_and_comes_last() {
    let reg = tir_nodes::registry();
    let mut with: Vec<&str> = Vec::new();
    for s in reg.schemas() {
        let pins: Vec<usize> = (0..s.inputs.len())
            .filter(|&i| s.inputs[i].effect_mask)
            .collect();
        if pins.is_empty() {
            continue;
        }
        with.push(&s.type_id);
        assert_eq!(pins, vec![s.inputs.len() - 1], "{}: one, last", s.type_id);
        let p = &s.inputs[pins[0]];
        assert!(p.optional && p.kind == DataKind::Mask && !p.mask_only);
        assert_eq!(p.name, EFFECT_MASK_PIN);
        assert!(s.inputs.iter().any(|p| p.kind == DataKind::Height));
        assert_eq!(s.outputs[0].kind, DataKind::Height, "{}", s.type_id);
        assert!(s.help.ends_with(tir_core::EFFECT_MASK_HELP));
    }
    with.sort();
    assert_eq!(with, EFFECT_NODES);
    // The group mask input of Layer With Mask is not an Effect mask.
    let lwm = reg.schema("layer_with_mask").unwrap();
    assert_eq!(lwm.effect_mask_pin(), None);
    assert_eq!(
        lwm.inputs[tir_core::groups::MASK_INPUT as usize].name,
        "mask"
    );
}

/// Every shipped Scene and Recipe that leaves its Effect masks unwired cooks to the same bytes,
/// under the same cache keys, as with nodes that have no Effect mask at all. A graph that wires
/// one on purpose (Shield Volcano Coast's summit) cannot be loaded without the pin, so it is
/// left out here; the wired mask is covered by the blend tests below.
#[test]
fn unwired_effect_masks_leave_every_shipped_graph_byte_identical() {
    let with = Engine::new(tir_nodes::shared_registry());
    let without = Engine::new(Arc::new(registry_without_effect_masks()));
    let mut checked = 0;
    let mut builds: Vec<(String, tir_project::Project, tempfile::TempDir)> = Vec::new();
    for s in tir_learn::all_scenes() {
        let dir = tempfile::tempdir().unwrap();
        let p = tir_learn::build_scene(s.slug, &dir.path().join("p.tir")).unwrap();
        builds.push((format!("scene:{}", s.slug), p, dir));
    }
    for r in tir_learn::all_recipes() {
        let dir = tempfile::tempdir().unwrap();
        let p = tir_learn::build_recipe(r.slug, &dir.path().join("p.tir")).unwrap();
        builds.push((format!("recipe:{}", r.slug), p, dir));
    }
    let reg = tir_nodes::registry();
    let wires_a_mask = |g: &Graph| {
        g.wires.iter().any(|w| {
            reg.schema(&g.nodes[&w.to.node].type_id)
                .is_some_and(|s| s.effect_mask_pin() == Some(w.to.pin as usize))
        })
    };
    for (name, p, _dir) in builds.iter().filter(|(_, p, _)| !wires_a_mask(&p.graph)) {
        let out = p.graph.result_node().unwrap();
        let t = CookTarget::square(64, p.meta.extent);
        assert_eq!(
            with.keys(&p.graph, out, &t, p.dir.as_deref()),
            without.keys(&p.graph, out, &t, p.dir.as_deref()),
            "{name}: cache keys"
        );
        let cook = |e: &Engine| {
            e.cook(&p.graph, out, &t, &CancelToken::new(), p.dir.as_deref())
                .unwrap_or_else(|e| panic!("{name}: {e}"))
                .0
        };
        assert_eq!(bits(&cook(&with)), bits(&cook(&without)), "{name}: bytes");
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} graphs");
}

/// Hills → Blur with an Island Falloff as its Effect mask (white in the middle, black at the
/// edges), beside the same blend made with a Layer With Mask.
fn masked_blur() -> (Graph, NodeId, NodeId, NodeId) {
    let mut g = Graph::new();
    let hills = add(&mut g, "fractal_noise", &[]);
    let blur = add(&mut g, "blur", &[("radius", ParamValue::Float(150.0))]);
    let select = add(&mut g, "island_falloff", &[]);
    g.connect(pin(hills, 0), pin(blur, 0)).unwrap();
    g.connect(pin(select, 0), pin(blur, 1)).unwrap();
    // The same blend as a Layer With Mask, from an unmasked Blur.
    let plain = add(&mut g, "blur", &[("radius", ParamValue::Float(150.0))]);
    let lwm = add(&mut g, "layer_with_mask", &[]);
    g.connect(pin(hills, 0), pin(plain, 0)).unwrap();
    g.connect(pin(hills, 0), pin(lwm, 0)).unwrap();
    g.connect(pin(plain, 0), pin(lwm, 1)).unwrap();
    g.connect(pin(select, 0), pin(lwm, 2)).unwrap();
    g.output = Some(blur);
    (g, hills, blur, lwm)
}

#[test]
fn an_effect_mask_is_the_layer_with_mask_blend() {
    let (g, hills, blur, lwm) = masked_blur();
    let engine = common::engine(true);
    let t = CookTarget::square(96, Extent::square(4000.0));
    let cook = |n| engine.cook(&g, n, &t, &CancelToken::new(), None).unwrap().0;
    let masked = cook(blur);
    assert_eq!(bits(&masked[..1]), bits(&cook(lwm)[..1]));
    // It does something, and not everywhere.
    let mut unmasked = g.clone();
    unmasked.disconnect(pin(blur, 1)).unwrap();
    let full = engine
        .cook(&unmasked, blur, &t, &CancelToken::new(), None)
        .unwrap()
        .0;
    let land = engine
        .cook(&g, hills, &t, &CancelToken::new(), None)
        .unwrap()
        .0;
    let (m, f, l) = (
        masked[0].field().unwrap(),
        full[0].field().unwrap(),
        land[0].field().unwrap(),
    );
    let differs = |a: &Field, b: &Field| a.data.iter().zip(&b.data).any(|(x, y)| x != y);
    assert!(differs(m, f) && differs(m, l));
    assert!(
        m.data.iter().zip(&l.data).any(|(x, y)| x == y),
        "black keeps the land"
    );
}

#[test]
fn a_wired_effect_mask_survives_save_and_load() {
    let (g, _, blur, _) = masked_blur();
    let dir = tempfile::tempdir().unwrap();
    let mut p = tir_project::Project::new("Masked blur");
    p.graph = g;
    let path = dir.path().join("masked.tir");
    p.save(&path).unwrap();
    let back = tir_project::Project::load(&path).unwrap();
    assert_eq!(
        back.graph.input_wire(pin(blur, 1)),
        p.graph.input_wire(pin(blur, 1))
    );
    let engine = common::engine(true);
    let t = CookTarget::square(64, Extent::square(4000.0));
    let cook = |g: &Graph| {
        engine
            .cook(g, blur, &t, &CancelToken::new(), None)
            .unwrap()
            .0
    };
    assert_eq!(bits(&cook(&p.graph)), bits(&cook(&back.graph)));
}

/// Hydraulic Erode (GPU-backed) with an Effect mask: CPU and GPU agree within the erosion
/// parity tolerance. Without a hardware adapter there is nothing to compare.
#[test]
fn a_masked_gpu_node_agrees_with_the_cpu() {
    if !common::has_gpu() {
        eprintln!("no wgpu adapter: skipping the CPU/GPU parity check");
        return;
    }
    let mut g = Graph::new();
    let hills = add(&mut g, "fractal_noise", &[]);
    let erode = add(&mut g, "hydraulic_erode", &[]);
    let slope = add(&mut g, "slope_select", &[]);
    g.connect(pin(hills, 0), pin(erode, 0)).unwrap();
    g.connect(pin(hills, 0), pin(slope, 0)).unwrap();
    let em = tir_nodes::registry()
        .schema("hydraulic_erode")
        .unwrap()
        .effect_mask_pin()
        .unwrap() as u16;
    g.connect(pin(slope, 0), pin(erode, em)).unwrap();
    let t = CookTarget::square(129, Extent::square(4000.0));
    let cook = |cpu: bool| {
        let (v, _) = common::engine(cpu)
            .cook(&g, erode, &t, &CancelToken::new(), None)
            .unwrap();
        (**v[0].field().unwrap()).clone()
    };
    let (cpu, gpu) = (cook(true), cook(false));
    let (lo, hi) = cpu.min_max();
    let mean = cpu
        .data
        .iter()
        .zip(&gpu.data)
        .map(|(a, b)| (a - b).abs() as f64)
        .sum::<f64>()
        / cpu.data.len() as f64;
    let rel = mean / (hi - lo).max(1.0) as f64;
    assert!(
        rel < 0.01,
        "CPU and GPU differ by {:.3}% of relief",
        rel * 100.0
    );
    // Each backend is still deterministic with the mask wired.
    assert_eq!(gpu.data, cook(false).data);
}

/// A node's change masks (deposits, wear, sediment, scree, lakes) follow its Effect mask: zero where the
/// mask is black, and what the node made where it is white. Erosion's flow describes the land
/// it was given, not the change, so the mask leaves it alone.
#[test]
fn change_masks_are_zero_where_the_effect_mask_is_black() {
    let t = CookTarget::square(65, Extent::square(4000.0));
    let engine = common::engine(true);
    // (node, params, outputs that follow the mask, outputs that do not)
    type Case = (
        &'static str,
        Vec<(&'static str, ParamValue)>,
        Vec<usize>,
        Vec<usize>,
    );
    let cases: Vec<Case> = vec![
        ("hydraulic_erode", vec![], vec![1, 2, 3, 4], vec![]),
        ("erosion", vec![], vec![2, 3], vec![1]),
        (
            "thermal_erode",
            vec![("angle", ParamValue::Float(5.0))],
            vec![1, 2],
            vec![],
        ),
        (
            "fill_sinks",
            vec![("max_depth", ParamValue::Float(1000.0))],
            vec![1],
            vec![],
        ),
    ];
    for (node, params, follow, keep) in cases {
        let schema = tir_nodes::registry().schema(node).unwrap().clone();
        let em = schema.effect_mask_pin().unwrap() as u16;
        let mut graph = Graph::new();
        let hills = add(&mut graph, "fractal_noise", &[]);
        let n = add(&mut graph, node, &params);
        let select = add(&mut graph, "island_falloff", &[]);
        graph.connect(pin(hills, 0), pin(n, 0)).unwrap();
        graph.connect(pin(select, 0), pin(n, em)).unwrap();
        let cook = |graph: &Graph, id| {
            engine
                .cook(graph, id, &t, &CancelToken::new(), None)
                .unwrap_or_else(|e| panic!("{node}: {e}"))
                .0
        };
        let masked = cook(&graph, n);
        let m = cook(&graph, select)[0].field().unwrap().clone();
        let mut open = graph.clone();
        open.disconnect(pin(n, em)).unwrap();
        let unmasked = cook(&open, n);
        assert!(m.data.contains(&0.0), "{node}: some black");
        for &o in &follow {
            let (got, was) = (masked[o].field().unwrap(), unmasked[o].field().unwrap());
            let name = &schema.outputs[o].name;
            assert!(schema.outputs[o].follows_effect_mask, "{node}.{name}");
            assert!(
                was.data
                    .iter()
                    .zip(&m.data)
                    .any(|(&w, &m)| m == 0.0 && w != 0.0),
                "{node}.{name}: has something to hide"
            );
            for ((&got, &was), &m) in got.data.iter().zip(&was.data).zip(&m.data) {
                assert_eq!(got, was * m.clamp(0.0, 1.0), "{node}.{name}");
                if m == 0.0 {
                    assert_eq!(got, 0.0, "{node}.{name}: zero where black");
                }
            }
        }
        for &o in &keep {
            assert!(!schema.outputs[o].follows_effect_mask);
            assert_eq!(
                bits(&masked[o..=o]),
                bits(&unmasked[o..=o]),
                "{node}.{}",
                schema.outputs[o].name
            );
        }
    }
}
