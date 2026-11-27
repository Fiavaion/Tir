//! Headless render of a graph with the viewport renderer: `tir snapshot` and the pictures
//! the assistant looks at.

use anyhow::{Context, Result};
use std::path::Path;
use tir_core::{CancelToken, CookTarget, Engine, Graph};
use tir_project::ProjectMeta;

/// What to render and from where. `None` fields take the project's `[view]`, then defaults.
#[derive(Clone, Debug, Default)]
pub struct SnapshotOptions {
    pub res: u32,
    pub width: u32,
    pub height: u32,
    pub biome: Option<String>,
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    pub distance: Option<f32>,
    pub sun_alt: Option<f32>,
    pub sun_bearing: Option<f32>,
    pub haze: Option<f32>,
    pub water: Option<f32>,
    pub no_colour: bool,
    /// The project's landscape material: its layers paint the terrain, as in the viewport.
    pub materials: Option<tir_core::Materials>,
    /// Show the material's mean colours instead of its textures.
    pub no_textures: bool,
    /// Show this node's first output as a mask on the terrain, in grey (the viewport's Mask
    /// view, as when the node is selected).
    pub mask: Option<tir_core::NodeId>,
    /// Orbit this point (metres east and south of the map's north-west corner, on the ground)
    /// instead of the map's centre: with a short distance, a close look at one place.
    pub at: Option<[f32; 2]>,
    /// Draw as Play mode does at ground level: fine detail and sharper shadows near the eye.
    pub ground_level: bool,
}

impl SnapshotOptions {
    /// The small picture the assistant judges (768×480 from a 512² cook).
    pub fn assistant() -> Self {
        SnapshotOptions {
            res: 512,
            width: 768,
            height: 480,
            ..Default::default()
        }
    }
}

/// Apply a project's air and water (`[view]`) to the viewer's settings: haze, valley fog,
/// an airless sky, and the water's colour, clarity and surf. What the project leaves out
/// takes the viewer's default, so one project's water never carries over to the next.
pub fn apply_air_and_water(view: &tir_project::ViewMeta, s: &mut tir_viewport::ViewSettings) {
    let d = tir_viewport::ViewSettings::default();
    s.set_haze(view.haze.unwrap_or(1.0));
    s.valley_fog_m = view.valley_fog.unwrap_or(d.valley_fog_m).max(0.0);
    s.visibility_m = view.visibility.filter(|v| *v > 0.0).or(d.visibility_m);
    s.airless = view.airless.unwrap_or(d.airless);
    s.dry = view.dry.unwrap_or(d.dry);
    s.water = tir_viewport::WaterLook {
        colour: view.water_colour.unwrap_or(d.water.colour),
        clarity_m: view.water_clarity.unwrap_or(d.water.clarity_m),
        surf: view.surf.unwrap_or(d.water.surf),
    };
}

/// Render `graph` to RGBA8 (`width × height`). Needs an engine with a GPU backend.
pub fn render_rgba(
    engine: &Engine,
    graph: &Graph,
    meta: &ProjectMeta,
    dir: Option<&Path>,
    o: &SnapshotOptions,
) -> Result<Vec<u8>> {
    let view = &meta.view;
    let yaw = o.yaw.or(view.yaw).unwrap_or(45.0);
    let pitch = o.pitch.or(view.pitch).unwrap_or(30.0);
    let distance = o.distance.or(view.distance).unwrap_or(1.1);
    let sun_alt = o.sun_alt.or(view.sun_altitude).unwrap_or(30.0);
    let sun_bearing = o.sun_bearing.or(view.sun_bearing).unwrap_or(150.0);
    let haze = o.haze.or(view.haze);
    let node = graph.result_node().context("no nodes")?;
    let target = CookTarget::square(o.res, meta.extent);
    let cancel = CancelToken::new();
    let (values, _) = engine.cook(graph, node, &target, &cancel, dir)?;
    let field = values
        .first()
        .and_then(|v| v.field())
        .context("no height")?;
    let colour_node = graph.topo_order().into_iter().rev().find(|id| {
        engine
            .registry
            .schema(&graph.nodes[id].type_id)
            .is_some_and(|s| {
                s.outputs
                    .first()
                    .is_some_and(|o| o.kind == tir_core::DataKind::Colour)
            })
    });
    let mut colour = match colour_node {
        Some(cn) if !o.no_colour => engine
            .cook(graph, cn, &target, &cancel, dir)
            .ok()
            .and_then(|(cv, _)| cv.into_iter().next())
            .and_then(|v| v.colour().cloned()),
        _ => None,
    };
    // A material paints the terrain as the viewport does: mean colours, textures on top. If
    // its masks cannot be cooked, the picture is drawn without it rather than not at all.
    let material = match &o.materials {
        Some(m) if !o.no_colour => match crate::materials::preview(
            graph,
            engine,
            m,
            colour_node,
            field,
            &target,
            &cancel,
            dir,
            !o.no_textures,
        ) {
            Ok(pv) => Some(pv),
            Err(e) => {
                eprintln!(
                    "warning: the material could not be previewed ({e:#}); drawing without it"
                );
                None
            }
        },
        _ => None,
    };
    if let Some(pv) = &material {
        colour = Some(pv.colour.clone());
    }
    let gpu = engine
        .backend
        .as_ref()
        .and_then(|b| b.as_any().downcast_ref::<tir_hal::GpuBackend>())
        .context("snapshot needs a GPU")?;
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut r =
        tir_viewport::TerrainRenderer::new(device, tir_viewport::wgpu::TextureFormat::Rgba8Unorm);
    let water_node = graph.topo_order().into_iter().rev().find(|id| {
        engine
            .registry
            .schema(&graph.nodes[id].type_id)
            .is_some_and(|s| s.outputs.iter().any(|o| o.name == "water"))
    });
    let water_field = water_node.and_then(|wn| {
        let schema = engine.registry.schema(&graph.nodes[&wn].type_id)?;
        let pin = schema.outputs.iter().position(|o| o.name == "water")?;
        engine
            .cook(graph, wn, &target, &cancel, dir)
            .ok()
            .and_then(|(v, _)| v.into_iter().nth(pin))
            .and_then(|v| v.field().cloned())
    });
    let mask = match o.mask {
        Some(n) => {
            let (v, _) = engine.cook(graph, n, &target, &cancel, dir)?;
            let m = v
                .into_iter()
                .next()
                .and_then(|v| v.coerce(tir_core::DataKind::Mask))
                .context("the mask node makes no mask")?;
            Some(m.field().context("no mask")?.clone())
        }
        None => None,
    };
    r.upload(
        device,
        queue,
        field,
        colour.as_deref(),
        mask.as_deref(),
        water_field.as_deref(),
    );
    if let Some(pv) = &material {
        r.set_material(device, queue, Some(&pv.look), Some(&pv.packed));
    }
    let size = meta.extent.size_m[0];
    let (lo, hi) = field.min_max();
    let mut cam = tir_viewport::Camera::for_terrain(size, (lo + hi) * 0.5);
    cam.yaw = yaw.to_radians();
    cam.pitch = pitch.to_radians();
    cam.distance = size * distance;
    if let Some([x, z]) = o.at {
        let px = |v: f32, side: f32, n: u32| {
            ((v / side * n as f32) as i64).clamp(0, n as i64 - 1) as u32
        };
        let [sx, sz] = meta.extent.size_m;
        let ground = field.get(px(x, sx, field.w), px(z, sz, field.h));
        cam.target = tir_viewport::glam::Vec3::new(x, ground, z);
    }
    let mut settings = tir_viewport::ViewSettings {
        sun_altitude_deg: sun_alt,
        sun_bearing_deg: sun_bearing,
        textured: !o.no_textures,
        ground_level: o.ground_level,
        ..Default::default()
    };
    apply_air_and_water(
        &tir_project::ViewMeta {
            haze,
            ..view.clone()
        },
        &mut settings,
    );
    if mask.is_some() {
        settings.overlay = tir_viewport::Overlay::Mask;
    }
    if let Some(b) = &o.biome {
        settings.biome = tir_viewport::Biome::ALL
            .into_iter()
            .find(|x| x.label().eq_ignore_ascii_case(b))
            .context("unknown biome")?;
    }
    if let Some(w) = o.water {
        settings.water_level_m = w;
    }
    // What the cooks said (a frozen node cooked again at a size it was not saved at, say).
    for w in cancel.warnings() {
        eprintln!("warning: {w}");
    }
    r.render_to_image(device, queue, o.width, o.height, &cam, &settings)
}

/// Encode RGBA8 as PNG bytes.
pub fn png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header()?.write_image_data(rgba)?;
    Ok(out)
}

/// Render and encode in one go.
pub fn render_png(
    engine: &Engine,
    graph: &Graph,
    meta: &ProjectMeta,
    dir: Option<&Path>,
    o: &SnapshotOptions,
) -> Result<Vec<u8>> {
    let rgba = render_rgba(engine, graph, meta, dir, o)?;
    png(&rgba, o.width, o.height)
}
