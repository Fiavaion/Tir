//! The Phase 3 mask examples, built the way the app's menus build them: "mountains only above
//! the lake" (an Erosion group masked by a Height Select) and "dunes cut out of mesas" (Cut out
//! another group). Each cooks, does what it says, and CPU and GPU agree within the erosion
//! parity tolerance (mean height difference under 1% of the relief), never bytes.

use tir_core::groups;
use tir_core::{
    CancelToken, CookTarget, Engine, Extent, Field, Graph, GroupId, NodeId, ParamValue, PinRef,
};

fn pin(node: NodeId, pin: u16) -> PinRef {
    PinRef { node, pin }
}

fn add(g: &mut Graph, t: &str, params: &[(&str, ParamValue)], x: f32) -> NodeId {
    let reg = tir_nodes::registry();
    let mut p = reg.schema(t).unwrap().default_params();
    for (k, v) in params {
        p.insert((*k).into(), v.clone());
    }
    g.add_node(t, p, [x, 0.0])
}

fn cook(engine: &Engine, g: &Graph, n: NodeId, t: &CookTarget) -> Field {
    let (v, _) = engine.cook(g, n, t, &CancelToken::new(), None).unwrap();
    let f = v[0].field().unwrap();
    assert!(f.data.iter().all(|x| x.is_finite()));
    (**f).clone()
}

/// CPU and GPU results agree within the erosion parity tolerance. Without a GPU there is
/// nothing to compare (the GPU engine would fall back to the CPU), so that part is skipped.
fn backends_agree(g: &Graph, out: NodeId, t: &CookTarget) {
    if tir_hal::GpuBackend::new().is_err() {
        eprintln!("no wgpu adapter: skipping the CPU/GPU parity check");
        return;
    }
    let cpu = cook(&tir_cli::make_engine(true), g, out, t);
    let gpu = cook(&tir_cli::make_engine(false), g, out, t);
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
}

#[test]
fn mountains_only_above_the_lake() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let mountain = add(&mut g, "mountain", &[], 0.0);
    let erosion = add(&mut g, "erosion", &[], 200.0);
    g.connect(pin(mountain, 0), pin(erosion, 0)).unwrap();
    g.output = Some(erosion);
    let t = CookTarget::square(129, Extent::square(8000.0));
    let cpu = tir_cli::make_engine(true);
    let land = cook(&cpu, &g, mountain, &t);
    // The lake fills the plain and the foot of the mountain.
    let (lo, hi) = land.min_max();
    let lake = lo + (hi - lo) * 0.2;
    let above = land.data.iter().filter(|v| **v > lake).count();
    let select = add(
        &mut g,
        "height_select",
        &[
            ("min", ParamValue::Float(lake)),
            ("softness", ParamValue::Float(1.0)),
        ],
        200.0,
    );
    g.connect(pin(mountain, 0), pin(select, 0)).unwrap();
    groups::group_nodes(&g, "Erosion", &[erosion])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let eroded = cook(&cpu, &g, erosion, &t);
    let mask = groups::mask_group(&g, &reg, GroupId(1), Some(pin(select, 0))).unwrap();
    mask.apply(&mut g).unwrap();
    let out = g.result_node().unwrap();
    assert_eq!(g.nodes[&out].type_id, "layer_with_mask");
    let result = cook(&cpu, &g, out, &t);
    let (mut below, mut above_eroded) = (0, 0);
    for i in 0..land.data.len() {
        if land.data[i] < lake - 1.0 {
            // Below the lake level the land is untouched by the erosion.
            assert_eq!(result.data[i], land.data[i], "cell {i}");
            below += 1;
        } else if land.data[i] > lake && (result.data[i] - eroded.data[i]).abs() < 1e-3 {
            // Above it, the eroded land.
            above_eroded += 1;
        }
    }
    assert!(below > 1000, "some land is below the lake ({below})");
    assert!(
        above > 1000 && above_eroded == above,
        "{above_eroded} of {above} eroded"
    );
    assert_ne!(eroded.data, land.data);
    backends_agree(&g, out, &t);
}

#[test]
fn dunes_cut_out_of_mesas() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let x = |i: usize| i as f32 * 200.0;
    let plain = add(&mut g, "plane", &[], x(0));
    let rock = add(&mut g, "fractal_noise", &[], x(1));
    let plateau = add(
        &mut g,
        "plateau",
        &[
            ("floor", ParamValue::Float(0.0)),
            ("cliff", ParamValue::Float(1.0)),
        ],
        x(2),
    );
    let mesas_on_land = add(
        &mut g,
        "blend",
        &[("mode", ParamValue::Enum("max".into()))],
        x(3),
    );
    let dunes = add(&mut g, "dunes", &[], x(4));
    let dunes_on_land = add(&mut g, "blend", &[], x(5));
    for (from, to) in [
        (rock, pin(plateau, 0)),
        (plain, pin(mesas_on_land, 0)),
        (plateau, pin(mesas_on_land, 1)),
        (mesas_on_land, pin(dunes_on_land, 0)),
        (dunes, pin(dunes_on_land, 1)),
    ] {
        g.connect(pin(from, 0), to).unwrap();
    }
    g.output = Some(dunes_on_land);
    groups::group_nodes(&g, "Mesas", &[rock, plateau, mesas_on_land])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    groups::group_nodes(&g, "Dunes", &[dunes, dunes_on_land])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let (mesas, dunes_group) = (GroupId(1), GroupId(2));
    assert_eq!(g.groups[&mesas].entry, Some(pin(mesas_on_land, 0)));
    assert_eq!(g.groups[&dunes_group].entry, Some(pin(dunes_on_land, 0)));

    let t = CookTarget::square(129, Extent::square(6000.0));
    let cpu = tir_cli::make_engine(true);
    let mesa_land = cook(&cpu, &g, mesas_on_land, &t);
    let with_dunes = cook(&cpu, &g, dunes_on_land, &t);

    let first_new = g.next_id;
    let cut = groups::cut_out_group(&g, &reg, dunes_group, mesas).unwrap();
    cut.apply(&mut g).unwrap();
    let change = NodeId(first_new);
    let out = g.result_node().unwrap();
    assert_eq!(g.nodes[&change].type_id, "change_mask");
    assert_eq!(g.groups[&dunes_group].exit, Some(pin(out, 0)));
    let footprint = {
        let (v, _) = cpu.cook(&g, change, &t, &CancelToken::new(), None).unwrap();
        (**v[0].field().unwrap()).clone()
    };
    let result = cook(&cpu, &g, out, &t);
    let (mut on, mut off) = (0, 0);
    for i in 0..result.data.len() {
        match footprint.data[i] {
            // On the mesas: the mesas alone, no dunes.
            1.0 => {
                assert_eq!(result.data[i], mesa_land.data[i], "cell {i}");
                on += 1;
            }
            // Off them: the dunes as before.
            0.0 => {
                assert!(
                    (result.data[i] - with_dunes.data[i]).abs() < 1e-3,
                    "cell {i}"
                );
                off += 1;
            }
            _ => {}
        }
    }
    let n = result.data.len();
    assert!(
        on > n / 20 && off > n / 20,
        "footprint {on} of {n}, outside {off}"
    );
    backends_agree(&g, out, &t);
}
