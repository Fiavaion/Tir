//! Terrain viewport: a GPU-displaced grid lit by the sun and sky, with slope/mask overlays, a
//! water surface, contour lines and a top-down 2D mode (PRD FR-V1, FR-V2). Renders into any
//! texture view, so the same code drives the egui viewport and the headless screenshot test.
//!
//! The pieces a new view mode builds on:
//! - [`ViewCamera`] / [`CameraFrame`] (camera.rs): any camera, reverse-Z depth;
//! - [`Atmosphere`] and [`ATMOSPHERE_WGSL`]: the shared sky, height fog and output encoding,
//!   bound as group 0 by every pass;
//! - [`prepare`] / [`ViewLoader`]: new fields are made ready for the GPU off the UI thread,
//!   within a memory budget; [`TerrainRenderer::apply`] only copies bytes.
//!
//! Bind groups: 0 = the frame (view + atmosphere), 1 = the terrain (fields and baked data),
//! 2 = the landscape material, 3 = free (instanced foliage).

mod atmosphere;
mod camera;
mod foliage;
mod material;
mod pick;
mod prepare;
pub mod walk;

pub use atmosphere::{
    AMBIENT, Atmosphere, BACKGROUND_2D, CLEAR_TURBIDITY, FOG_SCALE_HEIGHT_M, MIST_DENSITY,
    air_mass, sun_direction,
};
pub use camera::{
    Camera, CameraFrame, DISTANCE_MAX_M, DISTANCE_MIN_M, FOV_Y_DEG, NEAR_M, ORBIT_RAD_PER_PX,
    PAN_PER_PX, PITCH_MAX, PITCH_MIN, Projection, SceneBounds, ViewCamera,
};
pub use foliage::{
    MAX_PLANTS, PLANT_LAYERS, PLANT_SHAPES, PlantBins, PlantInstance, TILE_M, vertices_per_plant,
};
pub use material::{
    FAR_END_M, FAR_START_M, FAR_TILING_FACTOR, LayerLook, LayerTexture, MACRO_SIZE_M,
    MACRO_STRENGTH, MAX_LAYERS, MaterialLook, PackedWeights, TexRole,
};
pub use pick::Surface;
pub use prepare::{
    AO_MAX_SIDE, EdgeLook, PreparedView, VIEW_BUDGET_BYTES, VIEW_MAX_SIDE, ViewBudget, ViewInputs,
    ViewLoader, ao_source, average_down, edge_look, horizon_ao, prepare,
};

use bytemuck::{Pod, Zeroable};
pub use glam;
use glam::Vec3;
use prepare::{DRY_TEXEL, Texels};
use std::collections::VecDeque;
use std::sync::Arc;
use tir_core::{ColourField, Field};
pub use wgpu;

/// The frame's WGSL: the View and Atmosphere uniforms (group 0), the sky, height fog and
/// output encoding, and the sky pass. Prepend it to any pass that draws into the picture.
pub const ATMOSPHERE_WGSL: &str = include_str!("atmosphere.wgsl");
/// The terrain and water passes.
const TERRAIN_WGSL: &str = concat!(
    include_str!("atmosphere.wgsl"),
    include_str!("field.wgsl"),
    include_str!("terrain.wgsl")
);
/// Instanced foliage (groups 0–2 as the terrain, 3 = instances).
const FOLIAGE_WGSL: &str = concat!(
    include_str!("atmosphere.wgsl"),
    include_str!("field.wgsl"),
    include_str!("terrain.wgsl"),
    include_str!("foliage.wgsl")
);
/// The slope and shadow bakes.
const BAKE_WGSL: &str = concat!(include_str!("field.wgsl"), include_str!("bake.wgsl"));

/// `View` in atmosphere.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewU {
    view_proj_rel: [[f32; 4]; 4],
    eye: [f32; 4],
    forward: [f32; 4],
    ray_x: [f32; 4],
    ray_y: [f32; 4],
    background: [f32; 4],
}

/// `Terrain` in terrain.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TerrainU {
    extent: [f32; 4],
    place: [f32; 4],
    grid: [f32; 4],
    params: [f32; 4],
    look: [f32; 4],
    /// Ring count, ground detail on (0/1).
    detail: [f32; 4],
    base_hole: [f32; 4],
    rings: [[f32; 4]; MAX_RINGS],
    holes: [[f32; 4]; MAX_RINGS],
    /// Deep water's colour (linear), the depth its bottom fades out at (m).
    water: [f32; 4],
    /// Surf (0..1), the height of the ground beyond the map (m), that ground is sea (0/1),
    /// that sea's depth where it meets the map (m).
    shore: [f32; 4],
    /// Mean colour of the map's border (linear), present (0/1).
    edge_colour: [f32; 4],
    /// Tree crown width (m) and whether the colour's alpha is the share under crowns (0/1).
    cover: [f32; 4],
    /// Mean colour of the border's wet cells (linear), present (0/1): the floor of the sea
    /// beyond the map.
    sea_floor: [f32; 4],
}

/// Most near-eye rings at ground level.
pub const MAX_RINGS: usize = 8;
/// Cells per side of one ring (4 × 4 patches), as `RING_CELLS` in terrain.wgsl.
pub const RING_CELLS: u32 = 128;
const RING_PATCHES: u32 = 16;
/// The finest ring's cells are no larger than this, metres.
pub const RING0_CELL_M: f32 = 0.3;
/// A uv rect that holds nothing (`NO_HOLE` in terrain.wgsl).
const NO_HOLE: [f32; 4] = [2.0, 2.0, -1.0, -1.0];

/// Where the near-eye rings sit for one frame: see "ground level" in terrain.wgsl.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rings {
    pub count: u32,
    /// Per ring: origin in its own cells (x, z), its cells per mesh cell.
    pub rings: [[f32; 4]; MAX_RINGS],
    /// Per ring: the uv rect the next finer ring draws instead.
    pub holes: [[f32; 4]; MAX_RINGS],
    /// The uv rect the rings draw instead of the whole-map mesh.
    pub base_hole: [f32; 4],
}

impl Rings {
    /// Rings around `eye` (viewport frame) on a mesh of `grid` cells over `extent_m`: enough
    /// halvings of the mesh cell to reach [`RING0_CELL_M`], each ring snapped to every other
    /// cell of its grid so it lines up with the next coarser one.
    pub fn around(grid: (u32, u32), extent_m: [f32; 2], eye: Vec3) -> Rings {
        let n = [grid.0.max(1) as f32, grid.1.max(1) as f32];
        let cell = (extent_m[0] / n[0]).max(extent_m[1] / n[1]);
        let count = if cell > RING0_CELL_M {
            ((cell / RING0_CELL_M).log2().ceil() as u32).min(MAX_RINGS as u32)
        } else {
            0
        };
        let eg = [eye.x / extent_m[0] * n[0], eye.z / extent_m[1] * n[1]];
        let mut r = Rings {
            count,
            rings: [[0.0; 4]; MAX_RINGS],
            holes: [NO_HOLE; MAX_RINGS],
            base_hole: NO_HOLE,
        };
        let half = (RING_CELLS / 2) as f32;
        let footprint = |o: [f32; 2], sub: f32| {
            [
                (o[0] + 2.0) / (n[0] * sub),
                (o[1] + 2.0) / (n[1] * sub),
                (o[0] + RING_CELLS as f32 - 2.0) / (n[0] * sub),
                (o[1] + RING_CELLS as f32 - 2.0) / (n[1] * sub),
            ]
        };
        for k in 0..count as usize {
            let sub = (1u32 << (count as usize - k)) as f32;
            let snap = |g: f32| (g * sub * 0.5).floor() * 2.0 - half;
            let o = [snap(eg[0]), snap(eg[1])];
            r.rings[k] = [o[0], o[1], sub, 0.0];
            let inner = footprint(o, sub);
            if k + 1 < count as usize {
                r.holes[k + 1] = inner;
            } else {
                r.base_hole = inner;
            }
        }
        r
    }
}

/// `Bake` in bake.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BakeU {
    extent: [f32; 4],
    sun: [f32; 4],
}

/// One material layer in the shader's uniform block (`MatLayer` in terrain.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct MatLayerU {
    /// Tint (linear) and 1 / tiling in metres.
    tint_tiling: [f32; 4],
    /// Mean colour times tint (linear); w = 1 when the layer has a colour texture.
    mean: [f32; 4],
    /// Roughness scale, height blend (0/1), sharpness, has normal (1) + has roughness (2) +
    /// triplanar (4).
    params: [f32; 4],
    /// The camera's place within one tile, per axis, for the near and the far tiling: the
    /// shader tiles from the camera so fine tilings keep their precision on large maps.
    /// `off_far[3]` is 1 / far tiling.
    off_near: [f32; 4],
    off_far: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct MatU {
    /// Layer count, textured (0/1).
    info: [f32; 4],
    /// Far start and end (m), macro size (m) and strength.
    dist: [f32; 4],
    layers: [MatLayerU; MAX_LAYERS],
}

/// The textured preview's GPU side: one texture array per role, what each slice holds, and
/// the slices still to copy.
struct MaterialGpu {
    arrays: [wgpu::Texture; 3],
    /// True once the arrays are full size (they start 1 × 1 until a material has textures).
    allocated: bool,
    /// Content key in each role's slice, by layer.
    keys: [[Option<u64>; MAX_LAYERS]; 3],
    pending: VecDeque<(usize, Arc<LayerTexture>)>,
    weights: wgpu::Texture,
    weights_size: (u32, u32),
    has_weights: bool,
    params: MatU,
    has_textures: bool,
    buffer: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// Slices copied so far (tests read it to check the cache).
    uploads: u64,
}

/// `eye / tiling` modulo one tile, per axis, worked out in double precision; w is 1 / tiling.
fn tile_offset(eye: Vec3, tiling_m: f64) -> [f32; 4] {
    let f = |c: f32| (f64::from(c) / tiling_m).rem_euclid(1.0) as f32;
    [f(eye.x), f(eye.y), f(eye.z), (1.0 / tiling_m) as f32]
}

/// Slices copied to the GPU per rendered frame while a material's textures arrive, so a
/// frame never stalls on many megabytes at once.
const UPLOADS_PER_FRAME: usize = 3;
/// Mesh cells per side of one instanced patch (u16 indices).
pub const PATCH_CELLS: u32 = 32;
const PATCH_INDICES: u32 = PATCH_CELLS * PATCH_CELLS * 6;
/// Most mesh cells along the longer side; detail beyond it comes from the height texture.
pub const MESH_MAX: u32 = 2048;
/// Fewest mesh cells along a side.
pub const MESH_MIN: u32 = 16;
/// Longest side of the baked shadow texture.
pub const SHADOW_MAX_SIDE: u32 = 2048;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SLOPE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
const LIFTED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const COLOUR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Reverse-Z: nothing drawn is farther than 0.
const DEPTH_CLEAR: f32 = 0.0;

/// Palette used when no colour node feeds the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Biome {
    Temperate = 0,
    Alpine = 1,
    Desert = 2,
    Volcanic = 3,
    Arctic = 4,
}

impl Biome {
    pub const ALL: [Biome; 5] = [
        Biome::Temperate,
        Biome::Alpine,
        Biome::Desert,
        Biome::Volcanic,
        Biome::Arctic,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Biome::Temperate => "Temperate",
            Biome::Alpine => "Alpine",
            Biome::Desert => "Desert",
            Biome::Volcanic => "Volcanic",
            Biome::Arctic => "Arctic",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    None = 0,
    Slope = 1,
    Mask = 2,
    Hillshade = 3,
}

#[derive(Clone, Debug)]
pub struct ViewSettings {
    pub overlay: Overlay,
    /// Compass bearing the sun shines from, degrees clockwise from north (the top of the map).
    pub sun_bearing_deg: f32,
    pub sun_altitude_deg: f32,
    pub contour_interval_m: f32,
    pub water_level_m: f32,
    pub exaggeration: f32,
    pub use_colour: bool,
    pub biome: Biome,
    /// Snow line in metres; `NEG_INFINITY` lets the biome choose.
    pub snow_line_m: f32,
    pub shadows: bool,
    pub ambient_occlusion: bool,
    /// Fog density per metre at the fog's base height (0 = none).
    pub fog: f32,
    /// Height over which the fog thins by e, metres.
    pub fog_scale_height_m: f32,
    /// Height where the fog has its full density, metres; `None` = the terrain's lowest point.
    pub fog_base_m: Option<f32>,
    /// Haze in the sky: 2 = clear, 10 = hazy.
    pub turbidity: f32,
    /// Show the material's real tiled textures; off shows each layer's mean colour.
    pub textured: bool,
    /// Ground level (Play here): fine rings and micro-relief near the eye, and sharper near
    /// shadows.
    pub ground_level: bool,
    /// The eye is under water: the picture fades to murky water instead of air.
    pub underwater: bool,
    /// Draw foliage instances given with [`TerrainRenderer::set_foliage`].
    pub show_foliage: bool,
    /// No air (a moon): a black sky, no haze and no skylight.
    pub airless: bool,
    /// No rain to speak of (a sand sea): the bare ground is smooth, wind-rippled sand.
    pub dry: bool,
    /// Depth of a low mist lying in the valleys, metres (0 = none).
    pub valley_fog_m: f32,
    /// How far you can see through the haze at the lowest ground, metres: land this far off
    /// fades almost into the sky. `None` takes the fog's density from the haze (`fog`).
    pub visibility_m: Option<f32>,
    /// How lakes, rivers and the sea look.
    pub water: WaterLook,
    /// In perspective, draw the ground (or sea) beyond the map out to the horizon and the
    /// map's cut sides; off, the map floats on the sky.
    pub map_edge: bool,
}

/// Fog density per metre at the default haze (1).
pub const DEFAULT_FOG: f32 = 2.2e-5;
/// How much haze raises the sky's turbidity: haze 1 is a fine day, 2 a hazy one.
const HAZE_TURBIDITY: f32 = 1.0;
/// Optical depth at which land meets the sky at 2% contrast: −ln 0.02, the meteorological
/// definition of visibility.
const KOSCHMIEDER: f32 = 3.912;

/// How water looks: the colour of deep water, how clear it is, and the surf on its shores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterLook {
    /// Colour of deep water (display sRGB, 0..1).
    pub colour: [f32; 3],
    /// Depth at which the bottom fades out of sight, metres: about 25 over tropical sand, 1 in
    /// a muddy estuary.
    pub clarity_m: f32,
    /// Surf on the sea's shores: 0 calm, 1 open-ocean breakers. Rivers and lakes are always
    /// calm.
    pub surf: f32,
}

impl Default for WaterLook {
    /// Temperate water: grey-green, a few metres clear, a little surf.
    fn default() -> Self {
        WaterLook {
            colour: [0.10, 0.24, 0.27],
            clarity_m: 4.0,
            surf: 0.3,
        }
    }
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings {
            overlay: Overlay::None,
            sun_bearing_deg: 150.0,
            sun_altitude_deg: 30.0,
            contour_interval_m: 0.0,
            water_level_m: f32::NEG_INFINITY,
            exaggeration: 1.0,
            use_colour: true,
            biome: Biome::Temperate,
            snow_line_m: f32::NEG_INFINITY,
            shadows: true,
            ambient_occlusion: true,
            fog: DEFAULT_FOG,
            fog_scale_height_m: FOG_SCALE_HEIGHT_M,
            fog_base_m: None,
            turbidity: CLEAR_TURBIDITY,
            textured: true,
            ground_level: false,
            underwater: false,
            show_foliage: true,
            airless: false,
            dry: false,
            valley_fog_m: 0.0,
            visibility_m: None,
            water: WaterLook::default(),
            map_edge: true,
        }
    }
}

impl ViewSettings {
    /// Haze as a project's `[view]` gives it: 0 clear, 1 the default, 2 thick.
    pub fn haze(&self) -> f32 {
        self.fog / DEFAULT_FOG
    }

    /// Set the haze (0 clear, 1 the default, 2 thick): the fog's density. The sky pales with
    /// it (see [`Self::atmosphere`]).
    pub fn set_haze(&mut self, haze: f32) {
        self.fog = DEFAULT_FOG * haze.max(0.0);
    }

    /// Fog density per metre at the lowest ground: from the visibility when one is set
    /// (Koschmieder: land fades to 2% contrast over the visibility distance), else the haze's.
    pub fn fog_density(&self) -> f32 {
        match self.visibility_m {
            Some(v) if v > 0.0 => KOSCHMIEDER / v.max(1.0),
            _ => self.fog.max(0.0),
        }
    }

    /// The sky and the fog these settings describe over terrain whose lowest point is
    /// `lowest_m` (metres). Heights scale with the exaggeration, as the terrain does. Haze
    /// thickens the fog and pales the sky; a visibility, when set, gives the fog's density
    /// instead; valley fog lies on the lowest ground.
    pub fn atmosphere(&self, lowest_m: f32) -> Atmosphere {
        let ex = self.exaggeration;
        let exs = ex.abs().max(1e-3);
        Atmosphere {
            sun_dir: sun_direction(self.sun_bearing_deg, self.sun_altitude_deg),
            turbidity: self.turbidity + HAZE_TURBIDITY * self.haze().max(0.0),
            fog_density: self.fog_density(),
            fog_scale_height_m: self.fog_scale_height_m * exs,
            fog_base_m: self.fog_base_m.unwrap_or(lowest_m) * ex,
            mist_density: if self.valley_fog_m > 0.0 {
                MIST_DENSITY
            } else {
                0.0
            },
            mist_scale_height_m: self.valley_fog_m.max(1.0) * exs,
            mist_base_m: lowest_m * ex,
            airless: self.airless,
            dry: self.dry,
            ..Atmosphere::default()
        }
    }
}

/// The depth buffer and its view, kept until the picture changes size.
struct Depth {
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// What the shadow texture was baked for.
#[derive(Clone, Copy, PartialEq)]
struct ShadowKey {
    sun: Vec3,
    exaggeration: f32,
    on: bool,
    generation: u64,
}

/// Field textures and the samplers that read them (group 1).
struct Fields {
    height: wgpu::Texture,
    colour: wgpu::Texture,
    mask: wgpu::Texture,
    ao: wgpu::Texture,
    water: wgpu::Texture,
    slope: wgpu::Texture,
    shadow: wgpu::Texture,
    /// Share under lifted crowns (R8, the colours' size), or 1 × 1 when there are none.
    lifted: wgpu::Texture,
}

pub struct TerrainRenderer {
    pipeline: wgpu::RenderPipeline,
    /// Ground level: the near-eye rings, and the whole-map mesh with the rings' hole.
    ring_pipeline: wgpu::RenderPipeline,
    base_clip_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    foliage_pipeline: wgpu::RenderPipeline,
    foliage_layout: wgpu::BindGroupLayout,
    foliage_buf: wgpu::Buffer,
    /// The binned instances and their GPU copy (none until [`Self::set_foliage`]).
    foliage: Option<(std::sync::Arc<PlantBins>, wgpu::BindGroup)>,
    water_pipeline: wgpu::RenderPipeline,
    /// Beyond the map: the ground or sea out to the horizon, and the map's cut sides.
    backdrop_pipeline: wgpu::RenderPipeline,
    skirt_pipeline: wgpu::RenderPipeline,
    slope_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    terrain_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    bake_layout: wgpu::BindGroupLayout,
    view_buf: wgpu::Buffer,
    atmos_buf: wgpu::Buffer,
    terrain_buf: wgpu::Buffer,
    bake_buf: wgpu::Buffer,
    frame_group: wgpu::BindGroup,
    terrain_group: wgpu::BindGroup,
    material_group: wgpu::BindGroup,
    /// Reads the slopes (with a 1 × 1 stand-in) and the shadows (with the real slopes).
    slope_bake_group: wgpu::BindGroup,
    shadow_bake_group: wgpu::BindGroup,
    sampler: wgpu::Sampler,
    colour_sampler: wgpu::Sampler,
    fields: Fields,
    patch_indices: wgpu::Buffer,
    has_water: bool,
    water_top: f32,
    material: MaterialGpu,
    depth: Option<Depth>,
    budget: ViewBudget,
    shadow_key: Option<ShadowKey>,
    /// Bumped by every new view (for the shadow bake).
    generation: u64,
    /// The shown mask: its texture is the mask averaged down by this factor; the mask's size.
    mask_factor: u32,
    mask_source: (u32, u32),
    /// Mesh cells along x and z.
    pub grid: (u32, u32),
    pub extent_m: [f32; 2],
    /// World position of the extent's corner, metres.
    pub origin_m: [f32; 2],
    pub height_range: (f32, f32),
    pub has_colour: bool,
    /// Crown width (metres) when the colour carries its tree cover (in the colour's alpha).
    crown_m: Option<f32>,
    /// Whether the cover has lifted crowns (in `Fields::lifted`).
    has_lifted: bool,
    pub has_mask: bool,
    /// The map's border: what the ground beyond it continues.
    edge: EdgeLook,
    format: wgpu::TextureFormat,
    /// Full-resolution height of the shown view, for the value probe and picking (shared with
    /// whoever cooked it, never copied).
    pub field: Option<Arc<Field>>,
    /// The height texture's texels as a field (the field itself unless it was averaged down).
    display: Option<Arc<Field>>,
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    filterable: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    filtering: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(if filtering {
            wgpu::SamplerBindingType::Filtering
        } else {
            wgpu::SamplerBindingType::NonFiltering
        }),
        count: None,
    }
}

/// A filterable 2-D array texture binding for the fragment stage (material textures).
fn array_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        count: None,
    }
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

fn uniform_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// How one pipeline draws.
struct PipelineSpec<'a> {
    label: &'a str,
    module: &'a wgpu::ShaderModule,
    layout: &'a wgpu::PipelineLayout,
    vs: &'a str,
    fs: &'a str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    /// Depth write and test, or no depth at all.
    depth: Option<(bool, wgpu::CompareFunction)>,
}

fn make_pipeline(device: &wgpu::Device, s: PipelineSpec) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(s.label),
        layout: Some(s.layout),
        vertex: wgpu::VertexState {
            module: s.module,
            entry_point: Some(s.vs),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: s.module,
            entry_point: Some(s.fs),
            targets: &[Some(wgpu::ColorTargetState {
                format: s.format,
                blend: s.blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: s.depth.map(|(write, compare)| wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(write),
            depth_compare: Some(compare),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Indices of one patch: (PATCH_CELLS + 1)² vertices, two triangles a cell.
fn patch_indices() -> Vec<u16> {
    let n = PATCH_CELLS as u16;
    let row = n + 1;
    let mut out = Vec::with_capacity(PATCH_INDICES as usize);
    for y in 0..n {
        for x in 0..n {
            let a = y * row + x;
            let (b, c, d) = (a + 1, a + row, a + row + 1);
            out.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    out
}

impl TerrainRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        use wgpu::ShaderStages as S;
        let vf = S::VERTEX_FRAGMENT;
        let frame_layout = layout(
            device,
            "frame",
            &[uniform_entry(0, vf), uniform_entry(1, S::FRAGMENT)],
        );
        let terrain_layout = layout(
            device,
            "terrain",
            &[
                uniform_entry(0, vf),
                texture_entry(1, vf, false),
                texture_entry(2, S::FRAGMENT, true),
                texture_entry(3, S::FRAGMENT, false),
                sampler_entry(4, vf, false),
                sampler_entry(5, vf, true),
                texture_entry(6, S::FRAGMENT, true),
                texture_entry(7, vf, false),
                texture_entry(8, vf, true),
                texture_entry(9, S::FRAGMENT, true),
                texture_entry(10, S::FRAGMENT, true),
            ],
        );
        let material_layout = layout(
            device,
            "material",
            &[
                // Layer weights, then the colour, normal and roughness arrays.
                array_entry(0),
                array_entry(1),
                array_entry(2),
                array_entry(3),
                uniform_entry(4, S::FRAGMENT),
                sampler_entry(5, S::FRAGMENT, true),
            ],
        );
        let bake_layout = layout(
            device,
            "bake",
            &[
                uniform_entry(0, S::FRAGMENT),
                texture_entry(1, S::FRAGMENT, false),
                sampler_entry(2, S::FRAGMENT, false),
                texture_entry(3, S::FRAGMENT, true),
                sampler_entry(4, S::FRAGMENT, true),
            ],
        );
        let pipeline_layout = |label: &str, groups: &[&wgpu::BindGroupLayout]| {
            let groups: Vec<Option<&wgpu::BindGroupLayout>> =
                groups.iter().map(|g| Some(*g)).collect();
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &groups,
                immediate_size: 0,
            })
        };
        let sky_layout = pipeline_layout("sky", &[&frame_layout]);
        let terrain_pl = pipeline_layout(
            "terrain",
            &[&frame_layout, &terrain_layout, &material_layout],
        );
        let bake_pl = pipeline_layout("bake", &[&bake_layout]);
        let foliage_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("foliage"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: S::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                uniform_entry(1, S::VERTEX),
            ],
        });
        let foliage_pl = pipeline_layout(
            "foliage",
            &[
                &frame_layout,
                &terrain_layout,
                &material_layout,
                &foliage_layout,
            ],
        );
        let module = |label: &str, src: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            })
        };
        let sky_module = module("sky", ATMOSPHERE_WGSL);
        let terrain_module = module("terrain", TERRAIN_WGSL);
        let bake_module = module("bake", BAKE_WGSL);
        let foliage_module = module("foliage", FOLIAGE_WGSL);
        let foliage_pipeline = make_pipeline(
            device,
            PipelineSpec {
                label: "foliage",
                module: &foliage_module,
                layout: &foliage_pl,
                vs: "vs_plant",
                fs: "fs_plant",
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                depth: Some((true, wgpu::CompareFunction::Greater)),
            },
        );
        let foliage_buf = {
            use wgpu::util::DeviceExt;
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("foliage-u"),
                contents: bytemuck::bytes_of(&foliage::FoliageU::new()),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };
        let sky_pipeline = make_pipeline(
            device,
            PipelineSpec {
                label: "sky",
                module: &sky_module,
                layout: &sky_layout,
                vs: "vs_sky",
                fs: "fs_sky",
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                depth: Some((false, wgpu::CompareFunction::Always)),
            },
        );
        let pipeline = make_pipeline(
            device,
            PipelineSpec {
                label: "terrain",
                module: &terrain_module,
                layout: &terrain_pl,
                vs: "vs_main",
                fs: "fs_main",
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                depth: Some((true, wgpu::CompareFunction::Greater)),
            },
        );
        let clipped = |label: &str, vs: &str| {
            make_pipeline(
                device,
                PipelineSpec {
                    label,
                    module: &terrain_module,
                    layout: &terrain_pl,
                    vs,
                    fs: "fs_clip",
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    depth: Some((true, wgpu::CompareFunction::Greater)),
                },
            )
        };
        let ring_pipeline = clipped("terrain-rings", "vs_ring");
        let base_clip_pipeline = clipped("terrain-base", "vs_base");
        let water_pipeline = make_pipeline(
            device,
            PipelineSpec {
                label: "water",
                module: &terrain_module,
                layout: &terrain_pl,
                vs: "vs_water",
                fs: "fs_water",
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                depth: Some((false, wgpu::CompareFunction::Greater)),
            },
        );
        // Drawn after the terrain, each fragment testing its own depth.
        let backdrop_pipeline = make_pipeline(
            device,
            PipelineSpec {
                label: "backdrop",
                module: &terrain_module,
                layout: &terrain_pl,
                vs: "vs_sky",
                fs: "fs_backdrop",
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                depth: Some((true, wgpu::CompareFunction::Greater)),
            },
        );
        let skirt_pipeline = make_pipeline(
            device,
            PipelineSpec {
                label: "skirt",
                module: &terrain_module,
                layout: &terrain_pl,
                vs: "vs_skirt",
                fs: "fs_skirt",
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                depth: Some((true, wgpu::CompareFunction::Greater)),
            },
        );
        let bake = |label: &str, fs: &str, format| {
            make_pipeline(
                device,
                PipelineSpec {
                    label,
                    module: &bake_module,
                    layout: &bake_pl,
                    vs: "vs_full",
                    fs,
                    format,
                    blend: None,
                    depth: None,
                },
            )
        };
        let slope_pipeline = bake("bake-slopes", "fs_slopes", SLOPE_FORMAT);
        let shadow_pipeline = bake("bake-shadow", "fs_shadow", SHADOW_FORMAT);
        let view_buf = uniform_buffer(device, "view-u", std::mem::size_of::<ViewU>());
        let atmos_buf = uniform_buffer(
            device,
            "atmosphere-u",
            std::mem::size_of::<atmosphere::AtmosphereU>(),
        );
        let terrain_buf = uniform_buffer(device, "terrain-u", std::mem::size_of::<TerrainU>());
        let bake_buf = uniform_buffer(device, "bake-u", std::mem::size_of::<BakeU>());
        let frame_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame"),
            layout: &frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: view_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: atmos_buf.as_entire_binding(),
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let colour_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let fields = Fields {
            height: make_tex(device, 1, 1, wgpu::TextureFormat::R32Float),
            colour: make_tex(device, 1, 1, COLOUR_FORMAT),
            mask: make_tex(device, 1, 1, wgpu::TextureFormat::R32Float),
            ao: make_tex(device, 1, 1, AO_FORMAT),
            water: make_tex(device, 1, 1, wgpu::TextureFormat::R32Float),
            slope: make_target(device, 1, 1, SLOPE_FORMAT),
            shadow: make_target(device, 1, 1, SHADOW_FORMAT),
            lifted: make_tex(device, 1, 1, LIFTED_FORMAT),
        };
        let material = MaterialGpu {
            arrays: TexRole::ALL.map(|r| make_array(device, r.format(), 1, 1, 1, 1)),
            allocated: false,
            keys: [[None; MAX_LAYERS]; 3],
            pending: VecDeque::new(),
            weights: make_array(device, wgpu::TextureFormat::Rgba8Unorm, 1, 1, 1, 2),
            weights_size: (1, 1),
            has_weights: false,
            params: MatU::default(),
            has_textures: false,
            buffer: uniform_buffer(device, "material-u", std::mem::size_of::<MatU>()),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("material"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 8,
                ..Default::default()
            }),
            uploads: 0,
        };
        let terrain_group = make_terrain_group(
            device,
            &terrain_layout,
            &terrain_buf,
            &fields,
            &sampler,
            &colour_sampler,
        );
        let material_group = make_material_group(device, &material_layout, &material);
        let [slope_bake_group, shadow_bake_group] = make_bake_groups(
            device,
            &bake_layout,
            &bake_buf,
            &fields,
            &sampler,
            &colour_sampler,
        );
        let patch_indices = {
            use wgpu::util::DeviceExt;
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("patch"),
                contents: bytemuck::cast_slice(&patch_indices()),
                usage: wgpu::BufferUsages::INDEX,
            })
        };
        TerrainRenderer {
            pipeline,
            ring_pipeline,
            base_clip_pipeline,
            sky_pipeline,
            foliage_pipeline,
            foliage_layout,
            foliage_buf,
            foliage: None,
            water_pipeline,
            backdrop_pipeline,
            skirt_pipeline,
            slope_pipeline,
            shadow_pipeline,
            terrain_layout,
            material_layout,
            bake_layout,
            view_buf,
            atmos_buf,
            terrain_buf,
            bake_buf,
            frame_group,
            terrain_group,
            material_group,
            slope_bake_group,
            shadow_bake_group,
            sampler,
            colour_sampler,
            fields,
            patch_indices,
            has_water: false,
            water_top: f32::NEG_INFINITY,
            material,
            depth: None,
            budget: ViewBudget::for_device(device),
            shadow_key: None,
            generation: 0,
            mask_factor: 1,
            mask_source: (1, 1),
            grid: (MESH_MIN, MESH_MIN),
            extent_m: [1.0, 1.0],
            origin_m: [0.0, 0.0],
            height_range: (0.0, 1.0),
            has_colour: false,
            crown_m: None,
            has_lifted: false,
            has_mask: false,
            edge: EdgeLook {
                ground_m: 0.0,
                sea_m: f32::NEG_INFINITY,
                sea_depth_m: 0.0,
                colour: None,
                sea_colour: None,
            },
            format,
            field: None,
            display: None,
        }
    }

    /// How large the view's textures may be (from the device's limits unless set).
    pub fn budget(&self) -> ViewBudget {
        self.budget
    }

    pub fn set_budget(&mut self, budget: ViewBudget) {
        self.budget = budget;
    }

    /// Upload a new height field (and optional colour / mask / water at any resolution),
    /// preparing it on this thread. Copies the fields; callers holding them in `Arc`s use
    /// [`Self::upload_shared`], and the UI prepares on a [`ViewLoader`] and calls
    /// [`Self::apply`].
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        height: &Field,
        colour: Option<&ColourField>,
        mask: Option<&Field>,
        water: Option<&Field>,
    ) {
        self.upload_shared(
            device,
            queue,
            ViewInputs {
                height: Arc::new(height.clone()),
                colour: colour.map(|c| Arc::new(c.clone())),
                mask: mask.map(|m| Arc::new(m.clone())),
                water: water.map(|w| Arc::new(w.clone())),
            },
        );
    }

    /// Prepare `inputs` on this thread and show them.
    pub fn upload_shared(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        inputs: ViewInputs,
    ) {
        let view = prepare(inputs, self.budget);
        self.apply(device, queue, view);
    }

    /// Show a prepared view: copies its texels into new textures and bakes the slopes. No
    /// per-cell CPU work.
    pub fn apply(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, view: PreparedView) {
        let PreparedView {
            field,
            range,
            height,
            colour,
            crown_m,
            lifted,
            mask,
            water,
            ao,
            edge,
        } = view;
        self.edge = edge;
        let f = &mut self.fields;
        f.height = texture_from(device, queue, &height, wgpu::TextureFormat::R32Float, 4);
        self.has_colour = colour.is_some();
        self.crown_m = crown_m;
        self.has_lifted = lifted.is_some();
        f.lifted = match &lifted {
            Some(l) => texture_from(device, queue, l, LIFTED_FORMAT, 1),
            None => make_tex(device, 1, 1, LIFTED_FORMAT),
        };
        f.colour = match &colour {
            Some(c) => texture_from(device, queue, c, COLOUR_FORMAT, 4),
            None => make_tex(device, 1, 1, COLOUR_FORMAT),
        };
        self.has_mask = mask.is_some();
        match &mask {
            Some(m) => {
                f.mask = texture_from(device, queue, &m.texels, wgpu::TextureFormat::R32Float, 4);
                self.mask_factor = m.factor;
                self.mask_source = m.source;
            }
            None => {
                f.mask = make_tex(device, 1, 1, wgpu::TextureFormat::R32Float);
                self.mask_factor = 1;
                self.mask_source = (1, 1);
            }
        }
        self.has_water = water.is_some();
        match &water {
            Some((wt, top)) => {
                f.water = texture_from(device, queue, wt, wgpu::TextureFormat::R32Float, 4);
                self.water_top = *top;
            }
            None => {
                f.water = make_tex(device, 1, 1, wgpu::TextureFormat::R32Float);
                self.water_top = f32::NEG_INFINITY;
            }
        }
        f.ao = texture_from(device, queue, &ao, AO_FORMAT, 2);
        f.slope = make_target(device, height.w, height.h, SLOPE_FORMAT);
        let (sw, sh) = shadow_size(height.w, height.h);
        f.shadow = make_target(device, sw, sh, SHADOW_FORMAT);
        self.extent_m = field.extent.size_m;
        self.origin_m = field.extent.origin_m;
        self.height_range = range;
        self.grid = mesh_dims(height.w, height.h);
        self.generation += 1;
        self.shadow_key = None;
        self.rebind_terrain(device);
        // Slopes once per view; the shadow is baked by the next render.
        self.write_bake(queue, Vec3::Y, 1.0, false);
        let mut enc = device.create_command_encoder(&Default::default());
        bake_pass(
            &mut enc,
            &self.fields.slope,
            &self.slope_pipeline,
            &self.slope_bake_group,
        );
        queue.submit([enc.finish()]);
        self.display = Some(match &height.bytes {
            prepare::TexBytes::Field(f) => Arc::clone(f),
            prepare::TexBytes::Owned(_) => Arc::clone(&field),
        });
        self.field = Some(field);
    }

    /// Show `mask` in the Mask view (or none), leaving everything else as it is: cheaper than
    /// a whole new view. A mask over the budget is averaged down here, on the calling thread.
    pub fn set_mask(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mask: Option<&Field>) {
        self.has_mask = mask.is_some();
        let Some(m) = mask else {
            self.fields.mask = make_tex(device, 1, 1, wgpu::TextureFormat::R32Float);
            self.mask_factor = 1;
            self.mask_source = (1, 1);
            self.rebind_terrain(device);
            return;
        };
        let factor = self.budget.factor(m.w, m.h, 4);
        let (tw, th) = (m.w.div_ceil(factor), m.h.div_ceil(factor));
        let size = self.fields.mask.size();
        if (size.width, size.height) != (tw, th) {
            self.fields.mask = make_tex(device, tw, th, wgpu::TextureFormat::R32Float);
            self.rebind_terrain(device);
        }
        if factor == 1 {
            write_f32(queue, &self.fields.mask, m.w, m.h, &m.data);
        } else {
            let a = average_down(m, factor);
            write_f32(queue, &self.fields.mask, a.w, a.h, &a.data);
        }
        self.mask_factor = factor;
        self.mask_source = (m.w, m.h);
    }

    /// Copy the pixels `x0..x0 + w` × `y0..y0 + h` of `mask` into the Mask view's texture,
    /// which must already hold a mask of its size (a brush stroke's patch). False when it
    /// does not, and nothing was copied.
    pub fn write_mask_rect(&mut self, queue: &wgpu::Queue, mask: &Field, rect: [u32; 4]) -> bool {
        let [x0, y0, w, h] = rect;
        if !self.has_mask
            || self.mask_source != (mask.w, mask.h)
            || w == 0
            || h == 0
            || u64::from(x0) + u64::from(w) > u64::from(mask.w)
            || u64::from(y0) + u64::from(h) > u64::from(mask.h)
        {
            return false;
        }
        let at = |x, y| wgpu::TexelCopyTextureInfo {
            texture: &self.fields.mask,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        };
        if self.mask_factor == 1 {
            let start = (y0 * mask.w + x0) as usize;
            let end = ((y0 + h - 1) * mask.w + x0 + w) as usize;
            queue.write_texture(
                at(x0, y0),
                bytemuck::cast_slice(&mask.data[start..end]),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mask.w * 4),
                    rows_per_image: Some(h),
                },
                extent3d(w, h),
            );
        } else {
            let ([tx, ty, tw, th], bytes) = prepare::mask_patch(mask, rect, self.mask_factor);
            queue.write_texture(
                at(tx, ty),
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(tw * 4),
                    rows_per_image: Some(th),
                },
                extent3d(tw, th),
            );
        }
        true
    }

    fn rebind_terrain(&mut self, device: &wgpu::Device) {
        self.terrain_group = make_terrain_group(
            device,
            &self.terrain_layout,
            &self.terrain_buf,
            &self.fields,
            &self.sampler,
            &self.colour_sampler,
        );
        [self.slope_bake_group, self.shadow_bake_group] = make_bake_groups(
            device,
            &self.bake_layout,
            &self.bake_buf,
            &self.fields,
            &self.sampler,
            &self.colour_sampler,
        );
    }

    fn rebind_material(&mut self, device: &wgpu::Device) {
        self.material_group = make_material_group(device, &self.material_layout, &self.material);
    }

    /// Show `look` with per-pixel `weights` (from the same cook as the height), or no
    /// material. Only textures whose content differs from what a slice holds are queued for
    /// copying; tint, tiling and the other numbers just update a uniform. Weights over the
    /// budget are averaged down here (the cook can do it first with [`PackedWeights::fitted`]).
    pub fn set_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        look: Option<&MaterialLook>,
        weights: Option<&PackedWeights>,
    ) {
        let budget = self.budget;
        let m = &mut self.material;
        let mut rebind = false;
        m.params = MatU::default();
        m.has_textures = false;
        m.pending.clear();
        if let Some(look) = look {
            let count = look.layers.len().min(MAX_LAYERS);
            m.params.info = [count as f32, 0.0, 0.0, 0.0];
            m.params.dist = [FAR_START_M, FAR_END_M, MACRO_SIZE_M, MACRO_STRENGTH];
            for (k, l) in look.layers.iter().take(MAX_LAYERS).enumerate() {
                let tint = l.tint;
                m.params.layers[k] = MatLayerU {
                    tint_tiling: [tint[0], tint[1], tint[2], 1.0 / l.tiling_m.max(1e-3)],
                    mean: [
                        l.mean[0] * tint[0],
                        l.mean[1] * tint[1],
                        l.mean[2] * tint[2],
                        l.albedo.is_some() as u32 as f32,
                    ],
                    params: [
                        l.roughness_scale,
                        l.height_blend as u32 as f32,
                        l.sharpness,
                        (l.normal.is_some() as u32
                            + 2 * l.roughness.is_some() as u32
                            + 4 * l.triplanar as u32) as f32,
                    ],
                    // Filled in per frame from the camera.
                    off_near: [0.0; 4],
                    off_far: [0.0; 4],
                };
                for role in TexRole::ALL {
                    if let Some(t) = l.texture(role)
                        && m.keys[role as usize][k] != Some(t.key)
                    {
                        m.pending.push_back((k, t.clone()));
                    }
                }
            }
            m.has_textures = look.has_textures();
            if m.has_textures && !m.allocated {
                m.arrays = TexRole::ALL.map(|r| {
                    make_array(
                        device,
                        r.format(),
                        r.size(),
                        r.size(),
                        r.mip_count(),
                        MAX_LAYERS as u32,
                    )
                });
                m.allocated = true;
                rebind = true;
            }
        }
        m.has_weights = false;
        if let Some(pw) = weights.filter(|_| look.is_some()) {
            let fitted = pw.fitted(budget);
            let pw = fitted.as_ref().unwrap_or(pw);
            if m.weights_size != (pw.w, pw.h) {
                m.weights = make_array(device, wgpu::TextureFormat::Rgba8Unorm, pw.w, pw.h, 1, 2);
                m.weights_size = (pw.w, pw.h);
                rebind = true;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &m.weights,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &pw.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pw.w * 4),
                    rows_per_image: Some(pw.h),
                },
                wgpu::Extent3d {
                    width: pw.w,
                    height: pw.h,
                    depth_or_array_layers: 2,
                },
            );
            m.has_weights = true;
        }
        if rebind {
            self.rebind_material(device);
        }
    }

    /// Copy up to `budget` queued texture slices to the GPU. Returns true while some remain;
    /// the textured preview waits for all of them and shows mean colours until then.
    pub fn upload_textures(&mut self, queue: &wgpu::Queue, budget: usize) -> bool {
        let m = &mut self.material;
        for _ in 0..budget {
            let Some((layer, t)) = m.pending.pop_front() else {
                break;
            };
            let role = t.role;
            let ch = role.channels() as u32;
            for (level, bytes) in t.mips.iter().enumerate() {
                let size = (role.size() >> level).max(1);
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &m.arrays[role as usize],
                        mip_level: level as u32,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer as u32,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(size * ch),
                        rows_per_image: Some(size),
                    },
                    extent3d(size, size),
                );
            }
            m.keys[role as usize][layer] = Some(t.key);
            m.uploads += 1;
        }
        !m.pending.is_empty()
    }

    /// Give back the texture arrays (about 60 MB) while the textured preview is off. They are
    /// made again, and every slice copied again, when the next material with textures arrives.
    fn release_textures(&mut self, device: &wgpu::Device) {
        let m = &mut self.material;
        m.arrays = TexRole::ALL.map(|r| make_array(device, r.format(), 1, 1, 1, 1));
        m.allocated = false;
        m.keys = [[None; MAX_LAYERS]; 3];
        m.pending.clear();
        m.has_textures = false;
        self.rebind_material(device);
    }

    /// Draw these instances as foliage (or none). Bin them off the UI thread first
    /// ([`PlantBins::new`]); this only copies their bytes.
    pub fn set_foliage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bins: Option<std::sync::Arc<PlantBins>>,
    ) {
        self.foliage = bins.filter(|b| !b.is_empty()).map(|b| {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("plants"),
                size: b.bytes().len() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, b.bytes());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("foliage"),
                layout: &self.foliage_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.foliage_buf.as_entire_binding(),
                    },
                ],
            });
            (b, group)
        });
    }

    /// The foliage instances being drawn, if any.
    pub fn foliage(&self) -> Option<&std::sync::Arc<PlantBins>> {
        self.foliage.as_ref().map(|(b, _)| b)
    }

    /// The ground as drawn, for the first-person walker: exactly the mesh's triangles at
    /// `exaggeration`, with `water` levels (metres) and a flat `sea_m` (or `NEG_INFINITY`).
    pub fn ground(
        &self,
        exaggeration: f32,
        water: Option<Arc<Field>>,
        sea_m: f32,
    ) -> Option<walk::Ground> {
        let d = self.display.as_ref()?;
        Some(walk::Ground::new(Arc::clone(d), self.grid, exaggeration).with_water(water, sea_m))
    }

    /// Texture slices still waiting to be copied.
    pub fn textures_pending(&self) -> usize {
        self.material.pending.len()
    }

    /// Texture slices copied since the renderer was made.
    #[cfg(test)]
    fn texture_uploads(&self) -> u64 {
        self.material.uploads
    }

    /// True when the next frame draws real textures rather than mean colours.
    pub fn textured(&self, settings: &ViewSettings) -> bool {
        let m = &self.material;
        settings.textured && m.has_textures && m.has_weights && m.pending.is_empty()
    }

    /// Height (m) and slope (degrees) under a ground point of the viewport's frame, for the
    /// value probe. The slope reads each axis at its own cell size.
    pub fn probe(&self, wx: f32, wz: f32) -> Option<(f32, f32)> {
        let f = self.field.as_ref()?;
        if wx < 0.0 || wz < 0.0 || wx > self.extent_m[0] || wz > self.extent_m[1] {
            return None;
        }
        let px = wx / self.extent_m[0] * f.w as f32;
        let py = wz / self.extent_m[1] * f.h as f32;
        let h = f.sample(px, py);
        let x = (px as i64).min(f.w as i64 - 1);
        let y = (py as i64).min(f.h as i64 - 1);
        let (mx, my) = (
            f.extent.size_m[0] / f.w as f32,
            f.extent.size_m[1] / f.h as f32,
        );
        let dx = (f.get_clamped(x + 1, y) - f.get_clamped(x - 1, y)) / (2.0 * mx);
        let dy = (f.get_clamped(x, y + 1) - f.get_clamped(x, y - 1)) / (2.0 * my);
        Some((h, (dx * dx + dy * dy).sqrt().atan().to_degrees()))
    }

    /// The ground beyond the map: its height (metres), whether it is sea, and how deep that
    /// sea is where it meets the map (metres). The sea where the border is mostly under water
    /// or a sea level is set above the border's low ground; otherwise flat ground at the
    /// border's low height, so the map's cut sides show.
    fn beyond(&self, settings: &ViewSettings) -> (f32, bool, f32) {
        let (mut sea, mut depth) = (self.edge.sea_m, self.edge.sea_depth_m);
        let level = settings.water_level_m;
        if level.is_finite() && level > self.edge.ground_m && level > sea {
            sea = level;
            depth = level - self.edge.ground_m;
        }
        if sea.is_finite() {
            (sea, true, depth.max(0.0))
        } else {
            (self.edge.ground_m, false, 0.0)
        }
    }

    /// The lowest and highest drawn height of everything the next frame shows.
    fn scene_bounds(&self, settings: &ViewSettings) -> SceneBounds {
        let ex = settings.exaggeration;
        let (lo, hi) = self.height_range;
        let mut b = SceneBounds::new(lo * ex, hi * ex);
        let mut take = |y: f32| {
            if y.is_finite() {
                b = SceneBounds::new(b.y_min.min(y), b.y_max.max(y));
            }
        };
        take(settings.water_level_m * ex);
        if self.has_water {
            take(self.water_top * ex);
        }
        b
    }

    fn ensure_depth(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        if !matches!(&self.depth, Some(d) if d.size == (w, h)) {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size: extent3d(w, h),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some(Depth {
                view: t.create_view(&Default::default()),
                size: (w, h),
            });
        }
    }

    fn write_bake(&self, queue: &wgpu::Queue, sun: Vec3, exaggeration: f32, on: bool) {
        let b = BakeU {
            extent: [
                self.extent_m[0],
                self.extent_m[1],
                self.height_range.1,
                exaggeration,
            ],
            sun: [sun.x, sun.y, sun.z, on as u32 as f32],
        };
        queue.write_buffer(&self.bake_buf, 0, bytemuck::bytes_of(&b));
    }

    /// Bake the sun's shadow into its texture when the sun, the exaggeration or the view
    /// changed since the last bake.
    fn bake_shadows(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sun: Vec3,
        settings: &ViewSettings,
    ) {
        let key = ShadowKey {
            sun,
            exaggeration: settings.exaggeration,
            on: settings.shadows,
            generation: self.generation,
        };
        if self.shadow_key == Some(key) {
            return;
        }
        self.write_bake(queue, sun, settings.exaggeration, settings.shadows);
        bake_pass(
            encoder,
            &self.fields.shadow,
            &self.shadow_pipeline,
            &self.shadow_bake_group,
        );
        self.shadow_key = Some(key);
    }

    /// Render into `target` (which must have `self.format`) as `camera` sees it. Clears
    /// colour and depth.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        w: u32,
        h: u32,
        camera: &dyn ViewCamera,
        settings: &ViewSettings,
    ) {
        self.ensure_depth(device, w, h);
        let aspect = w as f32 / h.max(1) as f32;
        let (lo, hi) = self.height_range;
        let frame = camera.frame(aspect, self.scene_bounds(settings));
        let top_down = frame.is_orthographic();
        let eye = frame.eye;
        let srgb = self.format.is_srgb();
        let atmos = settings.atmosphere(lo);
        let (ray_x, ray_y) = frame.ray_steps();
        let v4 = |v: Vec3, w: f32| [v.x, v.y, v.z, w];
        let bg = BACKGROUND_2D;
        let view = ViewU {
            view_proj_rel: frame.view_proj_relative().to_cols_array_2d(),
            eye: v4(eye, top_down as u32 as f32),
            forward: v4(frame.forward, srgb as u32 as f32),
            ray_x: v4(ray_x, 0.0),
            ray_y: v4(ray_y, 0.0),
            background: [
                bg[0],
                bg[1],
                bg[2],
                (settings.underwater && !top_down) as u32 as f32,
            ],
        };
        queue.write_buffer(&self.view_buf, 0, bytemuck::bytes_of(&view));
        queue.write_buffer(
            &self.atmos_buf,
            0,
            bytemuck::bytes_of(&atmos.uniform(!top_down)),
        );
        let (nx, ny) = self.grid;
        let patches = (nx.div_ceil(PATCH_CELLS), ny.div_ceil(PATCH_CELLS));
        let ground_level = settings.ground_level && !top_down;
        let rings = if ground_level {
            Rings::around(self.grid, self.extent_m, eye)
        } else {
            Rings::around((1, 1), [1.0, 1.0], Vec3::ZERO)
        };
        let snow = if settings.snow_line_m.is_finite() {
            settings.snow_line_m
        } else {
            -1e9
        };
        let sea = if settings.water_level_m.is_finite() {
            settings.water_level_m
        } else {
            DRY_TEXEL
        };
        let beyond = self.beyond(settings);
        let terrain = TerrainU {
            extent: [self.extent_m[0], self.extent_m[1], lo, hi],
            place: [
                self.origin_m[0],
                self.origin_m[1],
                settings.exaggeration,
                self.has_water as u32 as f32,
            ],
            grid: [nx as f32, ny as f32, PATCH_CELLS as f32, patches.0 as f32],
            params: [
                settings.overlay as u32 as f32,
                if top_down && settings.contour_interval_m <= 0.0 {
                    ((hi - lo) / 10.0).max(1.0)
                } else {
                    settings.contour_interval_m
                },
                sea,
                (settings.use_colour && self.has_colour) as u32 as f32,
            ],
            look: [
                settings.biome as u32 as f32,
                snow,
                self.has_mask as u32 as f32,
                settings.ambient_occlusion as u32 as f32,
            ],
            detail: {
                let (angle, metres) = pixel_span(&frame, h);
                [
                    rings.count as f32,
                    ground_level as u32 as f32,
                    angle,
                    metres,
                ]
            },
            base_hole: rings.base_hole,
            rings: rings.rings,
            holes: rings.holes,
            water: {
                let c = settings.water.colour.map(srgb_to_linear);
                [c[0], c[1], c[2], settings.water.clarity_m.max(0.05)]
            },
            shore: [
                settings.water.surf.clamp(0.0, 1.0),
                beyond.0,
                beyond.1 as u32 as f32,
                beyond.2,
            ],
            edge_colour: match self.edge.colour {
                Some(c) => [c[0], c[1], c[2], 1.0],
                None => [0.0; 4],
            },
            cover: match self.crown_m {
                Some(m) if settings.use_colour && self.has_colour => {
                    [m.max(1.0), 1.0, self.has_lifted as u32 as f32, 0.0]
                }
                _ => [0.0; 4],
            },
            sea_floor: match self.edge.sea_colour {
                Some(c) => [c[0], c[1], c[2], 1.0],
                None => [0.0; 4],
            },
        };
        queue.write_buffer(&self.terrain_buf, 0, bytemuck::bytes_of(&terrain));
        self.bake_shadows(queue, encoder, atmos.sun_dir, settings);
        if settings.textured {
            self.upload_textures(queue, UPLOADS_PER_FRAME);
        } else if self.material.allocated {
            self.release_textures(device);
        }
        let mut mat = self.material.params;
        mat.info[1] = self.textured(settings) as u32 as f32;
        // Tiles are anchored to the world, so the camera's place in them is taken from its
        // world position.
        let eye_world = eye + Vec3::new(self.origin_m[0], 0.0, self.origin_m[1]);
        for l in mat.layers.iter_mut() {
            if l.tint_tiling[3] > 0.0 {
                let tiling = 1.0 / f64::from(l.tint_tiling[3]);
                l.off_near = tile_offset(eye_world, tiling);
                l.off_far = tile_offset(eye_world, tiling * f64::from(FAR_TILING_FACTOR));
            }
        }
        queue.write_buffer(&self.material.buffer, 0, bytemuck::bytes_of(&mat));
        let clear = if srgb { bg.map(srgb_to_linear) } else { bg };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("terrain"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(clear[0]),
                        g: f64::from(clear[1]),
                        b: f64::from(clear[2]),
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth.as_ref().expect("made above").view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(DEPTH_CLEAR),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.frame_group, &[]);
        pass.set_pipeline(&self.sky_pipeline);
        pass.draw(0..3, 0..1);
        pass.set_bind_group(1, &self.terrain_group, &[]);
        pass.set_bind_group(2, &self.material_group, &[]);
        pass.set_index_buffer(self.patch_indices.slice(..), wgpu::IndexFormat::Uint16);
        let instances = patches.0 * patches.1;
        if ground_level && rings.count > 0 {
            pass.set_pipeline(&self.ring_pipeline);
            pass.draw_indexed(0..PATCH_INDICES, 0, 0..rings.count * RING_PATCHES);
            pass.set_pipeline(&self.base_clip_pipeline);
        } else {
            pass.set_pipeline(&self.pipeline);
        }
        pass.draw_indexed(0..PATCH_INDICES, 0, 0..instances);
        if settings.show_foliage
            && !top_down
            && let Some((bins, group)) = &self.foliage
        {
            pass.set_pipeline(&self.foliage_pipeline);
            pass.set_bind_group(3, group, &[]);
            for (layer, range) in bins.draws(eye) {
                pass.draw(0..vertices_per_plant(layer), range);
            }
        }
        // The Mask view shows the mask alone: no water surface over lakes and rivers.
        let mask_view = settings.overlay == Overlay::Mask && self.has_mask;
        // Beyond the map (not seen from above): its cut sides, then the ground or sea out to
        // the horizon, wherever nothing nearer was drawn.
        if settings.map_edge && !top_down && !mask_view {
            pass.set_pipeline(&self.skirt_pipeline);
            pass.draw(0..4 * nx.max(ny) * 6, 0..1);
            pass.set_pipeline(&self.backdrop_pipeline);
            pass.draw(0..3, 0..1);
        }
        if !mask_view && (settings.water_level_m.is_finite() || self.has_water) {
            pass.set_pipeline(&self.water_pipeline);
            pass.draw_indexed(0..PATCH_INDICES, 0, 0..instances);
        }
    }

    /// Render to an offscreen RGBA8 texture and read it back (screenshots, tests). Either
    /// RGBA8 format gives the same bytes: an sRGB target encodes in hardware, a plain one in
    /// the shader. Blocks until the GPU is done, so it is for tools and tests, never the UI.
    pub fn render_to_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        w: u32,
        h: u32,
        camera: &dyn ViewCamera,
        settings: &ViewSettings,
    ) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(
            self.format == wgpu::TextureFormat::Rgba8Unorm
                || self.format == wgpu::TextureFormat::Rgba8UnormSrgb,
            "offscreen needs an RGBA8 renderer"
        );
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: extent3d(w, h),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let bpr = (w * 4).div_ceil(256) * 256;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shot"),
            size: u64::from(bpr) * u64::from(h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // A picture is taken once, so it waits for every texture.
        if settings.textured {
            self.upload_textures(queue, usize::MAX);
        }
        let mut enc = device.create_command_encoder(&Default::default());
        self.render(device, queue, &mut enc, &view, w, h, camera, settings);
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(h),
                },
            },
            extent3d(w, h),
        );
        queue.submit([enc.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        rx.recv()??;
        let data = slice.get_mapped_range()?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h {
            let s = (row * bpr) as usize;
            out.extend_from_slice(&data[s..s + (w * 4) as usize]);
        }
        drop(data);
        staging.unmap();
        Ok(out)
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn extent3d(w: u32, h: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: w.max(1),
        height: h.max(1),
        depth_or_array_layers: 1,
    }
}

/// What one pixel of a picture `h` pixels high spans: the angle in perspective (radians,
/// else 0) and the metres top-down (else 0). The terrain shader fades its surface detail by it.
fn pixel_span(frame: &CameraFrame, h: u32) -> (f32, f32) {
    let rows = h.max(1) as f32;
    match frame.projection {
        Projection::Perspective { fov_y, .. } => (2.0 * (fov_y * 0.5).tan() / rows, 0.0),
        Projection::Orthographic { half_h, .. } => (0.0, 2.0 * half_h / rows),
    }
}

/// The baked shadow's size: the height's, scaled down to at most [`SHADOW_MAX_SIDE`].
fn shadow_size(w: u32, h: u32) -> (u32, u32) {
    let k = w.max(h).div_ceil(SHADOW_MAX_SIDE).max(1);
    (w.div_ceil(k), h.div_ceil(k))
}

/// Mesh cells along x and z for height texels `w` × `h`: one per texel up to [`MESH_MAX`] on
/// the longer side, keeping the proportions, at least [`MESH_MIN`].
pub fn mesh_dims(w: u32, h: u32) -> (u32, u32) {
    let longest = w.max(h).max(1);
    let side = |n: u32| {
        let scaled = (u64::from(n) * u64::from(MESH_MAX.min(longest))).div_ceil(u64::from(longest));
        (scaled as u32).clamp(MESH_MIN, MESH_MAX)
    };
    (side(w), side(h))
}

fn make_tex(device: &wgpu::Device, w: u32, h: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("field"),
        size: extent3d(w, h),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// A texture that bakes render into and the terrain pass samples.
fn make_target(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("baked"),
        size: extent3d(w, h),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

/// A texture of `texels`, `texel_bytes` per texel.
fn texture_from(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texels: &Texels,
    format: wgpu::TextureFormat,
    texel_bytes: u32,
) -> wgpu::Texture {
    let t = make_tex(device, texels.w, texels.h, format);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &t,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        texels.bytes(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texels.w * texel_bytes),
            rows_per_image: Some(texels.h),
        },
        extent3d(texels.w, texels.h),
    );
    t
}

fn write_f32(queue: &wgpu::Queue, tex: &wgpu::Texture, w: u32, h: u32, data: &[f32]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        extent3d(w, h),
    );
}

/// One full-screen bake into `target`.
fn bake_pass(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::Texture,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let view = target.create_view(&Default::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("bake"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

fn make_array(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    w: u32,
    h: u32,
    mips: u32,
    layers: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("material"),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: layers.max(1),
        },
        mip_level_count: mips.max(1),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn array_view(t: &wgpu::Texture) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn view_entry(binding: u32, v: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(v),
    }
}

fn sampler_bind(binding: u32, s: &wgpu::Sampler) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Sampler(s),
    }
}

fn make_terrain_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    f: &Fields,
    sampler: &wgpu::Sampler,
    colour_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let [height, colour, mask, ao, water, slope, shadow, lifted] = [
        &f.height, &f.colour, &f.mask, &f.ao, &f.water, &f.slope, &f.shadow, &f.lifted,
    ]
    .map(|t| t.create_view(&Default::default()));
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            view_entry(1, &height),
            view_entry(2, &colour),
            view_entry(3, &mask),
            sampler_bind(4, sampler),
            sampler_bind(5, colour_sampler),
            view_entry(6, &ao),
            view_entry(7, &water),
            view_entry(8, &slope),
            view_entry(9, &shadow),
            view_entry(10, &lifted),
        ],
    })
}

fn make_material_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    material: &MaterialGpu,
) -> wgpu::BindGroup {
    let weights = array_view(&material.weights);
    let [albedo, normal, rough] = material.arrays.each_ref().map(array_view);
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("material"),
        layout,
        entries: &[
            view_entry(0, &weights),
            view_entry(1, &albedo),
            view_entry(2, &normal),
            view_entry(3, &rough),
            wgpu::BindGroupEntry {
                binding: 4,
                resource: material.buffer.as_entire_binding(),
            },
            sampler_bind(5, &material.sampler),
        ],
    })
}

/// The slope bake's group (a 1 × 1 stand-in where the slopes go, since it draws them) and the
/// shadow bake's (the real slopes).
fn make_bake_groups(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    f: &Fields,
    sampler: &wgpu::Sampler,
    linear: &wgpu::Sampler,
) -> [wgpu::BindGroup; 2] {
    let height = f.height.create_view(&Default::default());
    let none = make_tex(device, 1, 1, SLOPE_FORMAT).create_view(&Default::default());
    let slope = f.slope.create_view(&Default::default());
    [&none, &slope].map(|s| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bake"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                view_entry(1, &height),
                sampler_bind(2, sampler),
                view_entry(3, s),
                sampler_bind(4, linear),
            ],
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn renders_a_non_blank_hillshaded_terrain_headless() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        let extent = Extent::square(2000.0);
        let f = Field::from_fn(128, 128, extent, |x, y| {
            ((x as f32 * 0.15).sin() + (y as f32 * 0.1).cos()) * 150.0 + 300.0
        });
        r.upload(&gpu.device, &gpu.queue, &f, None, None, None);
        let cam = Camera::for_extent(2000.0);
        let img = r
            .render_to_image(
                &gpu.device,
                &gpu.queue,
                256,
                192,
                &cam,
                &ViewSettings::default(),
            )
            .unwrap();
        assert_eq!(img.len(), 256 * 192 * 4);
        // Not blank: many distinct colours; shading varies.
        let mut distinct = std::collections::HashSet::new();
        for px in img.chunks(4) {
            distinct.insert([px[0], px[1], px[2]]);
        }
        assert!(distinct.len() > 200, "only {} colours", distinct.len());
        // Write a PNG for eyeballing.
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screenshots");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("viewport-smoke.png");
        let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), 256, 192);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
        // 2D view with contours renders too.
        let mut cam2 = cam.clone();
        cam2.two_d = true;
        let img2 = r
            .render_to_image(
                &gpu.device,
                &gpu.queue,
                128,
                128,
                &cam2,
                &ViewSettings::default(),
            )
            .unwrap();
        assert!(img2.chunks(4).any(|p| p[0] < 60), "no contour pixels");
        assert!((r.probe(1000.0, 1000.0).unwrap().0 - f.sample(64.0, 64.0)).abs() < 1.0);
    }

    /// What one frame of painting costs on the GPU at the 1009² preview: a brush patch copied
    /// into the mask, the terrain drawn at 1600 × 1000 and waited for, plus picking the surface
    /// under the pointer. Run with `cargo test --release -p tir-viewport painting_frame_cost --
    /// --ignored --nocapture`.
    #[test]
    #[ignore]
    fn painting_frame_cost_at_1009() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let extent = Extent::square(4096.0);
        let res = 1009;
        let f = Field::from_fn(res, res, extent, |x, y| {
            ((x as f32 * 0.02).sin() + (y as f32 * 0.015).cos()) * 300.0 + 600.0
        });
        let mut mask = Field::new(res, res, extent);
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &f, None, Some(&mask), None);
        let (w, h) = (1600, 1000);
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let cam = Camera::for_terrain(4096.0, 600.0);
        let s = ViewSettings {
            overlay: Overlay::Mask,
            ..Default::default()
        };
        let surface = Surface::new(&f, 1.0);
        let frames = 120;
        let mut pick_ms = 0.0;
        let t0 = std::time::Instant::now();
        for i in 0..frames {
            let tp = std::time::Instant::now();
            let hit = surface.pick(&cam, [-0.5 + i as f32 / frames as f32, 0.0], 1.6);
            pick_ms += tp.elapsed().as_secs_f64() * 1e3;
            assert!(hit.is_some());
            // An 80 × 80 patch, as a 150 m brush makes on a 4096 m map at 1009².
            let x0 = 100 + i * 6;
            for y in 400..480 {
                for x in x0..x0 + 80 {
                    mask.set(x, y, 1.0);
                }
            }
            assert!(r.write_mask_rect(&gpu.queue, &mask, [x0, 400, 80, 80]));
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            r.render(&gpu.device, &gpu.queue, &mut enc, &view, w, h, &cam, &s);
            gpu.queue.submit([enc.finish()]);
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .unwrap();
        }
        let per = t0.elapsed().as_secs_f64() * 1e3 / frames as f64;
        eprintln!(
            "frame: {per:.2} ms ({:.0} fps); pick {:.3} ms",
            1e3 / per,
            pick_ms / frames as f64
        );
        assert!(per < 20.0, "{per} ms a frame");
    }

    /// GPU time of a lit frame (sky, terrain, map edge and a sea) at 1600 × 1000 over a 1009²
    /// map. Run with `cargo test --release -p tir-viewport lit_frame_cost -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore]
    fn lit_frame_cost_at_1009() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let per = lit_frame_ms(&gpu, None);
        eprintln!("lit frame: {per:.2} ms ({:.0} fps)", 1e3 / per);
    }

    /// The same frame over a forest: a green colour field, drawn from its colours alone and
    /// then with its cover saying it is all under crowns (the canopy's cost). Run with `cargo
    /// test --release -p tir-viewport forest_frame_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn forest_frame_cost_at_1009() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        // Alternated and the fastest of each kept: the GPU's clocks wander between runs.
        let (mut plain, mut crowns) = (f64::MAX, f64::MAX);
        for _ in 0..3 {
            plain = plain.min(lit_frame_ms(&gpu, Some(false)));
            crowns = crowns.min(lit_frame_ms(&gpu, Some(true)));
        }
        eprintln!("forest frame: {plain:.2} ms from colours alone, {crowns:.2} ms with crowns");
    }

    /// Milliseconds per lit frame; `forest`: a green colour field, with its tree cover or not.
    fn lit_frame_ms(gpu: &tir_hal::GpuBackend, forest: Option<bool>) -> f64 {
        let extent = Extent::square(4096.0);
        let res = 1009;
        let f = Field::from_fn(res, res, extent, |x, y| {
            ((x as f32 * 0.02).sin() + (y as f32 * 0.015).cos()) * 300.0 + 600.0
        });
        let colour = forest.map(|cover| {
            let mut c = ColourField::new(res, res, extent);
            c.data.fill([0.02, 0.06, 0.015, 1.0]);
            if cover {
                c.cover = Some(Arc::new(tir_core::Cover {
                    woods: vec![1.0; c.data.len()],
                    lifted: Vec::new(),
                    conifer: Vec::new(),
                    crown_m: 10.0,
                }));
            }
            c
        });
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &f, colour.as_ref(), None, None);
        let (w, h) = (1600, 1000);
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent3d(w, h),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let mut cam = Camera::for_terrain(4096.0, 600.0);
        cam.pitch = 0.4;
        let s = ViewSettings {
            water_level_m: 450.0,
            ..Default::default()
        };
        let frames = 200;
        let mut t0 = std::time::Instant::now();
        for i in 0..frames + 20 {
            // The first frames bake the shadow and warm up.
            if i == 20 {
                t0 = std::time::Instant::now();
            }
            cam.yaw = i as f32 * 0.01;
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            r.render(&gpu.device, &gpu.queue, &mut enc, &view, w, h, &cam, &s);
            gpu.queue.submit([enc.finish()]);
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .unwrap();
        }
        t0.elapsed().as_secs_f64() * 1e3 / frames as f64
    }

    /// A texture of `role` filled by `px(x, y)` (RGBA8).
    fn texture(key: u64, role: TexRole, px: impl Fn(usize, usize) -> [u8; 4]) -> Arc<LayerTexture> {
        let n = role.size() as usize;
        let mut rgba = Vec::with_capacity(n * n * 4);
        for y in 0..n {
            for x in 0..n {
                rgba.extend(px(x, y));
            }
        }
        Arc::new(LayerTexture::from_rgba(key, role, &rgba))
    }

    fn layer(albedo: Option<Arc<LayerTexture>>, mean: [f32; 3]) -> LayerLook {
        LayerLook {
            tint: [1.0; 3],
            tiling_m: 20.0,
            roughness_scale: 1.0,
            height_blend: false,
            sharpness: 0.5,
            triplanar: true,
            mean,
            albedo,
            normal: None,
            roughness: None,
        }
    }

    /// A hilly 2 km terrain, its renderer, and a mean-colour field of `mean` everywhere (what
    /// the M1 preview uploads for a one-layer material).
    fn scene(gpu: &tir_hal::GpuBackend, mean: [f32; 3]) -> (TerrainRenderer, Field) {
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        let f = Field::from_fn(128, 128, Extent::square(2000.0), |x, y| {
            ((x as f32 * 0.15).sin() + (y as f32 * 0.1).cos()) * 150.0 + 300.0
        });
        let mut c = ColourField::new(128, 128, f.extent);
        c.data
            .iter_mut()
            .for_each(|p| *p = [mean[0], mean[1], mean[2], 1.0]);
        r.upload(&gpu.device, &gpu.queue, &f, Some(&c), None, None);
        (r, f)
    }

    fn shot(gpu: &tir_hal::GpuBackend, r: &mut TerrainRenderer, s: &ViewSettings) -> Vec<u8> {
        let cam = Camera::for_terrain(2000.0, 300.0);
        r.render_to_image(&gpu.device, &gpu.queue, 192, 128, &cam, s)
            .unwrap()
    }

    #[test]
    fn tree_cover_draws_crowns_on_woods_and_leaves_bare_ground_as_it_was() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let s = ViewSettings::default();
        let with_cover = |f: &Field, colour: [f32; 3], woods: f32| {
            let mut c = ColourField::new(f.w, f.h, f.extent);
            c.data.fill([colour[0], colour[1], colour[2], 1.0]);
            c.cover = Some(Arc::new(tir_core::Cover {
                woods: vec![woods; c.data.len()],
                lifted: Vec::new(),
                conifer: Vec::new(),
                crown_m: 12.0,
            }));
            c
        };
        let luma = |px: &[u8]| {
            let v: Vec<f64> = px
                .chunks(4)
                .map(|p| {
                    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
                })
                .collect();
            let m = v.iter().sum::<f64>() / v.len() as f64;
            let sd = (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt();
            (m, sd)
        };
        // Bare rock with a cover of no trees is drawn as it was without one.
        let rock = [0.1, 0.09, 0.08];
        let (mut r, f) = scene(&gpu, rock);
        let plain = shot(&gpu, &mut r, &s);
        r.upload(
            &gpu.device,
            &gpu.queue,
            &f,
            Some(&with_cover(&f, rock, 0.0)),
            None,
            None,
        );
        assert_eq!(plain, shot(&gpu, &mut r, &s), "bare ground changed");
        // Green ground all under crowns: darker than the field's colour, and broken up.
        let green = [0.03, 0.09, 0.02];
        let (mut r, f) = scene(&gpu, green);
        let flat = luma(&shot(&gpu, &mut r, &s));
        r.upload(
            &gpu.device,
            &gpu.queue,
            &f,
            Some(&with_cover(&f, green, 1.0)),
            None,
            None,
        );
        let woods = luma(&shot(&gpu, &mut r, &s));
        assert!(
            woods.0 < flat.0,
            "canopy not darker: {woods:?} against {flat:?}"
        );
        assert!(
            woods.1 > flat.1,
            "canopy not broken up: {woods:?} against {flat:?}"
        );
        // The same crowns at the same place on every draw.
        assert_eq!(shot(&gpu, &mut r, &s), shot(&gpu, &mut r, &s));
        // Lifted woods (among fields) keep nearer their colour's tone, still broken up.
        let mut lifted = with_cover(&f, green, 1.0);
        Arc::make_mut(lifted.cover.as_mut().unwrap()).lifted = vec![1.0; lifted.data.len()];
        r.upload(&gpu.device, &gpu.queue, &f, Some(&lifted), None, None);
        let parcel = luma(&shot(&gpu, &mut r, &s));
        assert!(
            (parcel.0 - flat.0).abs() < (woods.0 - flat.0).abs(),
            "lifted woods {parcel:?}, woods {woods:?}, colour {flat:?}"
        );
        assert!(parcel.1 > flat.1, "lifted woods not broken up: {parcel:?}");
    }

    fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
        a.iter()
            .zip(b)
            .map(|(&x, &y)| (f64::from(x) - f64::from(y)).abs())
            .sum::<f64>()
            / a.len() as f64
    }

    #[test]
    fn no_tree_crowns_on_faces_too_steep_to_hold_trees() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let s = ViewSettings::default();
        let rock = [0.12, 0.1, 0.08];
        // A four-sided pyramid over the whole 2 km map, its faces `deg` steep, drawn the colour
        // of bare rock with no trees and then with a belt of woods 100 m wide round its lower
        // slopes (the face above it bare, as woods at a cliff's foot).
        let pair = |deg: f32| {
            let rise = deg.to_radians().tan();
            let ring = |x: f32, y: f32| (x - 63.5).abs().max((y - 63.5).abs()) * 2000.0 / 127.0;
            let f = Field::from_fn(128, 128, Extent::square(2000.0), |x, y| {
                (1000.0 - ring(x as f32, y as f32)) * rise
            });
            let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
            let cam = Camera::for_terrain(2000.0, 500.0 * rise);
            let mut shot = |share: f32| {
                let mut c = ColourField::new(f.w, f.h, f.extent);
                c.data.fill([rock[0], rock[1], rock[2], 1.0]);
                let w = c.data.len() / 128;
                let woods = (0..c.data.len())
                    .map(|i| {
                        let d = ring((i % w) as f32, (i / w) as f32);
                        if (550.0..650.0).contains(&d) {
                            share
                        } else {
                            0.0
                        }
                    })
                    .collect();
                c.cover = Some(Arc::new(tir_core::Cover {
                    woods,
                    lifted: Vec::new(),
                    conifer: Vec::new(),
                    crown_m: 12.0,
                }));
                r.upload(&gpu.device, &gpu.queue, &f, Some(&c), None, None);
                r.render_to_image(&gpu.device, &gpu.queue, 192, 128, &cam, &s)
                    .unwrap()
            };
            let open = shot(0.0);
            mean_abs_diff(&open, &shot(1.0))
        };
        // At 30° the crowns are drawn; at 60° none are, and the face is as if bare.
        let gentle = pair(30.0);
        let steep = pair(60.0);
        assert!(gentle > 0.5, "no crowns on a 30° slope: {gentle}");
        assert!(
            steep < 0.05,
            "crowns on a 60° face: {steep} (30°: {gentle})"
        );
    }

    #[test]
    fn textured_preview_matches_mean_colours_for_a_flat_texture_and_falls_back() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        // sRGB 180, 120, 60 is linear ≈ 0.456, 0.188, 0.045.
        let mean = [180u8, 120, 60].map(|c| {
            let c = f32::from(c) / 255.0;
            ((c + 0.055) / 1.055).powf(2.4)
        });
        let (mut r, f) = scene(&gpu, mean);
        let s = ViewSettings::default();
        let m1 = shot(&gpu, &mut r, &s);
        let weights = PackedWeights::pack(&[&vec![1.0; f.data.len()]], f.w, f.h);

        // No textures: the material changes nothing, the mean colours stay.
        let plain = MaterialLook {
            layers: vec![layer(None, mean)],
        };
        r.set_material(&gpu.device, &gpu.queue, Some(&plain), Some(&weights));
        assert!(!r.textured(&s));
        assert_eq!(shot(&gpu, &mut r, &s), m1);

        // A flat texture of the mean colour looks the same as the mean colour.
        let flat = texture(1, TexRole::Albedo, |_, _| [180, 120, 60, 255]);
        let look = MaterialLook {
            layers: vec![layer(Some(flat), mean)],
        };
        r.set_material(&gpu.device, &gpu.queue, Some(&look), Some(&weights));
        assert_eq!(r.textures_pending(), 1);
        let textured = shot(&gpu, &mut r, &s);
        assert!(r.textured(&s));
        // The macro variation (±25 % at 120 m) moves single pixels; on average the colour is
        // the mean colour.
        let avg = |img: &[u8]| img.iter().map(|&c| f64::from(c)).sum::<f64>() / img.len() as f64;
        let d = (avg(&textured) - avg(&m1)).abs();
        assert!(
            d < 4.0,
            "textured differs from mean colours by {d} on average"
        );
        assert!(mean_abs_diff(&textured, &m1) < 20.0);

        // Textured preview off: the mean colours again.
        let off = ViewSettings {
            textured: false,
            ..ViewSettings::default()
        };
        assert_eq!(shot(&gpu, &mut r, &off), m1);
        // Off gives the texture arrays back; the next material makes them and copies again.
        assert!(!r.material.allocated && !r.textured(&s));
        let before = r.texture_uploads();
        r.set_material(&gpu.device, &gpu.queue, Some(&look), Some(&weights));
        assert_eq!(r.textures_pending(), 1);
        shot(&gpu, &mut r, &s);
        assert!(r.material.allocated && r.textured(&s));
        assert_eq!(r.texture_uploads(), before + 1);
        // No material at all.
        r.set_material(&gpu.device, &gpu.queue, None, None);
        assert_eq!(shot(&gpu, &mut r, &s), m1);
    }

    #[test]
    fn textures_show_and_are_uploaded_once_per_content() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let (mut r, f) = scene(&gpu, [0.2; 3]);
        let s = ViewSettings::default();
        let m1 = shot(&gpu, &mut r, &s);
        let n = f.data.len();
        // Two layers split down the middle; 8 m checkers and a bumpy normal map.
        let half: Vec<f32> = (0..n).map(|i| ((i % 128) < 64) as u32 as f32).collect();
        let other: Vec<f32> = half.iter().map(|w| 1.0 - w).collect();
        let weights = PackedWeights::pack(&[&half, &other], f.w, f.h);
        let checker = texture(10, TexRole::Albedo, |x, y| {
            let v = if (x / 128 + y / 128) % 2 == 0 {
                200
            } else {
                40
            };
            [v, v, v, 255]
        });
        let bumps = texture(11, TexRole::Normal, |x, _| {
            let t = (x as f32 / 32.0).sin();
            [(128.0 + 90.0 * t) as u8, 128, 230, 255]
        });
        let rough = texture(12, TexRole::Roughness, |_, _| [128, 128, 128, 255]);
        let mut look = MaterialLook {
            layers: vec![
                LayerLook {
                    normal: Some(bumps.clone()),
                    roughness: Some(rough.clone()),
                    ..layer(Some(checker.clone()), [0.2; 3])
                },
                layer(Some(checker.clone()), [0.2; 3]),
            ],
        };
        look.layers[1].tint = [1.0, 0.3, 0.3];
        r.set_material(&gpu.device, &gpu.queue, Some(&look), Some(&weights));
        assert_eq!(r.textures_pending(), 4);
        // The viewport copies a few slices per frame and shows mean colours until all are in.
        r.upload_textures(&gpu.queue, 1);
        assert!(!r.textured(&s));
        let img = shot(&gpu, &mut r, &s);
        assert_eq!(r.texture_uploads(), 4);
        assert!(mean_abs_diff(&img, &m1) > 5.0, "textures did not show");
        let red = img
            .chunks(4)
            .filter(|p| u16::from(p[0]) > u16::from(p[1]) + 30)
            .count();
        assert!(red > 500, "tinted layer missing: {red}");

        // Tiling, tint and roughness edits upload nothing; a new texture uploads one slice.
        look.layers[0].tiling_m = 3.0;
        look.layers[1].tint = [1.0; 3];
        r.set_material(&gpu.device, &gpu.queue, Some(&look), Some(&weights));
        assert_eq!(r.textures_pending(), 0);
        let img2 = shot(&gpu, &mut r, &s);
        assert_eq!(r.texture_uploads(), 4);
        assert_ne!(img, img2);
        look.layers[1].albedo = Some(texture(13, TexRole::Albedo, |_, _| [90, 90, 90, 255]));
        r.set_material(&gpu.device, &gpu.queue, Some(&look), Some(&weights));
        assert_eq!(r.textures_pending(), 1);
        shot(&gpu, &mut r, &s);
        assert_eq!(r.texture_uploads(), 5);

        // All eight layers fit.
        let eight: Vec<Vec<f32>> = (0..8)
            .map(|k| {
                (0..n)
                    .map(|i| ((i % 128) / 16 == k) as u32 as f32)
                    .collect()
            })
            .collect();
        let refs: Vec<&[f32]> = eight.iter().map(|l| l.as_slice()).collect();
        let look8 = MaterialLook {
            layers: (0..8)
                .map(|k| LayerLook {
                    normal: Some(bumps.clone()),
                    roughness: Some(rough.clone()),
                    ..layer(
                        Some(texture(20 + k, TexRole::Albedo, |_, _| {
                            [(k * 30) as u8, 100, 200 - (k * 20) as u8, 255]
                        })),
                        [0.2; 3],
                    )
                })
                .collect(),
        };
        r.set_material(
            &gpu.device,
            &gpu.queue,
            Some(&look8),
            Some(&PackedWeights::pack(&refs, f.w, f.h)),
        );
        let img8 = shot(&gpu, &mut r, &s);
        assert!(r.textured(&s));
        let mut distinct = std::collections::HashSet::new();
        for px in img8.chunks(4) {
            distinct.insert([px[0] / 16, px[1] / 16, px[2] / 16]);
        }
        assert!(distinct.len() > 40, "only {} colours", distinct.len());

        // A layer projected from above only (not triplanar) draws its steep slopes differently.
        let mut top = look8.clone();
        top.layers.iter_mut().for_each(|l| l.triplanar = false);
        r.set_material(
            &gpu.device,
            &gpu.queue,
            Some(&top),
            Some(&PackedWeights::pack(&refs, f.w, f.h)),
        );
        assert_eq!(r.textures_pending(), 0, "same textures");
        assert_ne!(shot(&gpu, &mut r, &s), img8);
    }

    #[test]
    fn tiling_from_the_camera_keeps_fine_textures_precise_on_large_maps() {
        // 5 cm tiles 12 km from the origin, a point 3.2 m from the camera.
        let eye = Vec3::new(11_999.37, 812.4, 11_873.9);
        let r = Vec3::new(3.21, -1.7, 2.05);
        let tiling = 0.05f64;
        let truth = |e: f32, d: f32| ((f64::from(e) + f64::from(d)) / tiling).rem_euclid(1.0);
        let off = tile_offset(eye, tiling);
        // What the shader does: offset plus camera-relative position, in f32.
        let inv = (1.0 / tiling) as f32;
        let ours = [r.x * inv + off[0], r.z * inv + off[2]];
        let naive = [(eye.x + r.x) * inv, (eye.z + r.z) * inv];
        let err = |a: f32, b: f64| {
            let d = (f64::from(a) - b).rem_euclid(1.0);
            d.min(1.0 - d)
        };
        let texel = 1.0 / f64::from(TexRole::Albedo.size());
        for (k, (e, d)) in [(eye.x, r.x), (eye.z, r.z)].into_iter().enumerate() {
            assert!(
                err(ours[k], truth(e, d)) < texel,
                "{k}: {}",
                err(ours[k], truth(e, d))
            );
        }
        assert!(
            err(naive[0], truth(eye.x, r.x)) > texel,
            "the old way was fine after all"
        );
    }

    #[test]
    fn the_shaders_height_blend_matches_blend_weights() {
        let Some(gpu) = tir_hal::test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let lin = |c: u8| {
            let c = f32::from(c) / 255.0;
            ((c + 0.055) / 1.055).powf(2.4)
        };
        let srgb = |c: f32| {
            let s = if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            (s * 255.0 + 0.5) as u8
        };
        let f = Field::from_fn(64, 64, Extent::square(2000.0), |_, _| 500.0);
        // Unequal weights: 0.7 of a dark height-blend layer, 0.3 of a bright weight-blend one.
        let (w0, w1) = (0.7f32, 0.3f32);
        let weights = PackedWeights::pack(
            &[&vec![w0; f.data.len()], &vec![w1; f.data.len()]],
            f.w,
            f.h,
        );
        let one = PackedWeights::pack(&[&vec![1.0f32; f.data.len()]], f.w, f.h);
        let s = ViewSettings {
            shadows: false,
            ambient_occlusion: false,
            fog: 0.0,
            ..Default::default()
        };
        let mut cam = Camera::for_terrain(2000.0, 500.0);
        cam.two_d = true;
        let draw = |look: &MaterialLook, w: &PackedWeights| {
            let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
            r.upload(&gpu.device, &gpu.queue, &f, None, None, None);
            r.set_material(&gpu.device, &gpu.queue, Some(look), Some(w));
            let img = r
                .render_to_image(&gpu.device, &gpu.queue, 96, 96, &cam, &s)
                .unwrap();
            assert!(r.textured(&s));
            img
        };
        let (dark, bright) = (30u8, 230u8);
        let layers = |height_blend: bool| MaterialLook {
            layers: vec![
                LayerLook {
                    height_blend,
                    sharpness: 0.6,
                    ..layer(
                        Some(texture(1, TexRole::Albedo, |_, _| [dark, dark, dark, 255])),
                        [0.0; 3],
                    )
                },
                layer(
                    Some(texture(2, TexRole::Albedo, |_, _| {
                        [bright, bright, bright, 255]
                    })),
                    [0.0; 3],
                ),
            ],
        };
        let height = draw(&layers(true), &weights);
        let weight = draw(&layers(false), &weights);
        // What blend_weights predicts, drawn as one flat layer of that colour.
        let luma = |c: f32| (0.2126 + 0.7152 + 0.0722) * c;
        let b = material::blend_weights(
            &[w0, w1],
            &[luma(lin(dark)), luma(lin(bright))],
            &layers(true).layers,
        );
        // The low dark layer gives ground to the bright one, but both still show.
        assert!(b[0] > 0.6 && b[0] < w0 + 0.2 && b[1] > 0.05, "{b:?}");
        assert!((b[0] - w0).abs() > 0.03, "same as the weights: {b:?}");
        let want = srgb(b[0] * lin(dark) + b[1] * lin(bright));
        let predicted = draw(
            &MaterialLook {
                layers: vec![layer(
                    Some(texture(3, TexRole::Albedo, |_, _| [want, want, want, 255])),
                    [0.0; 3],
                )],
            },
            &one,
        );
        let d = mean_abs_diff(&height, &predicted);
        assert!(d < 2.0, "shader and blend_weights differ by {d}");
        assert!(
            mean_abs_diff(&height, &weight) > 5.0,
            "height blend did nothing"
        );
    }

    #[test]
    fn the_mesh_follows_the_texels_up_to_2048_keeping_proportions() {
        assert_eq!(mesh_dims(4096, 4096), (2048, 2048));
        assert_eq!(mesh_dims(8192, 4096), (2048, 1024));
        assert_eq!(mesh_dims(2048, 2048), (2048, 2048));
        assert_eq!(mesh_dims(1024, 2048), (1024, 2048));
        assert_eq!(mesh_dims(300, 40), (300, 40));
        assert_eq!(mesh_dims(4, 4), (16, 16));
        // Patches cover the mesh; their far edges fold onto it.
        assert_eq!(patch_indices().len() as u32, PATCH_INDICES);
        assert!(
            patch_indices()
                .iter()
                .all(|&i| u32::from(i) < (PATCH_CELLS + 1).pow(2))
        );
    }

    #[test]
    fn the_shaders_constants_match_the_cpus() {
        let t = include_str!("terrain.wgsl");
        for line in [
            format!(
                "const HOLLOW_RANGE_M: f32 = {:.1};",
                prepare::HOLLOW_RANGE_M
            ),
            format!("const DRY: f32 = {:.1e};", prepare::DRY),
        ] {
            assert!(t.contains(&line), "missing {line}");
        }
        assert_eq!(shadow_size(8192, 4096), (2048, 1024));
        assert_eq!(shadow_size(1000, 30), (1000, 30));
    }

    #[test]
    fn a_pixel_spans_the_view_angle_or_the_map_width_over_the_rows() {
        let persp = CameraFrame::look(
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::Y,
            Projection::Perspective {
                fov_y: 90f32.to_radians(),
                aspect: 1.0,
                near: NEAR_M,
            },
        );
        let (a, m) = pixel_span(&persp, 1000);
        assert!((a - 0.002).abs() < 1e-6 && m == 0.0, "{a} {m}");
        let ortho = CameraFrame::look(
            Vec3::Y * 100.0,
            Vec3::NEG_Y,
            Vec3::NEG_Z,
            Projection::Orthographic {
                half_w: 600.0,
                half_h: 500.0,
                near: 0.1,
                far: 1000.0,
            },
        );
        assert_eq!(pixel_span(&ortho, 500), (0.0, 2.0));
    }

    fn gpu() -> Option<std::sync::Arc<tir_hal::GpuBackend>> {
        let g = tir_hal::test_support::gpu();
        if g.is_none() {
            eprintln!("no GPU; skipping");
        }
        g
    }

    fn srgb_u8(c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        s * 255.0
    }

    fn aces(x: f32) -> f32 {
        ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
    }

    /// Mean red of the pixels in the middle half of an image.
    fn centre_mean(img: &[u8], w: u32, h: u32) -> f32 {
        let mut sum = 0.0;
        let mut n = 0.0;
        for y in h / 4..h * 3 / 4 {
            for x in w / 4..w * 3 / 4 {
                sum += f32::from(img[((y * w + x) * 4) as usize]);
                n += 1.0;
            }
        }
        sum / n
    }

    #[test]
    fn a_non_square_extent_shades_its_y_slopes_at_their_own_cell_size() {
        let Some(gpu) = gpu() else { return };
        // 4 km across x, 1 km across y on a square grid: y cells are 4× shorter. Planes
        // rising 0.2 m per metre along z, then along x.
        let extent = Extent {
            origin_m: [0.0, 0.0],
            size_m: [4000.0, 1000.0],
        };
        let along_y = Field::from_fn(128, 128, extent, |_, y| {
            (y as f32 + 0.5) * (1000.0 / 128.0) * 0.2
        });
        let along_x = Field::from_fn(128, 128, extent, |x, _| {
            (x as f32 + 0.5) * (4000.0 / 128.0) * 0.2
        });
        let s = ViewSettings {
            overlay: Overlay::Hillshade,
            shadows: false,
            ambient_occlusion: false,
            sun_bearing_deg: 0.0,
            sun_altitude_deg: 30.0,
            contour_interval_m: 1e6,
            ..Default::default()
        };
        let mut cam = Camera::for_terrain(4000.0, 0.0);
        cam.target = Vec3::new(2000.0, 0.0, 500.0);
        cam.distance = 800.0;
        cam.two_d = true;
        let sun = sun_direction(0.0, 30.0);
        let want = |n: Vec3| {
            let ndl = n.normalize().dot(sun).max(0.0);
            srgb_u8(aces(0.9 * (ndl * 0.85 + 0.15)))
        };
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        for (f, n) in [
            (&along_y, Vec3::new(0.0, 1.0, -0.2)),
            (&along_x, Vec3::new(-0.2, 1.0, 0.0)),
        ] {
            r.upload(&gpu.device, &gpu.queue, f, None, None, None);
            let img = r
                .render_to_image(&gpu.device, &gpu.queue, 64, 64, &cam, &s)
                .unwrap();
            let got = centre_mean(&img, 64, 64);
            assert!(
                (got - want(n)).abs() < 3.0,
                "normal {n}: shaded {got}, want {}",
                want(n)
            );
        }
    }

    #[test]
    fn the_flat_beside_a_cliff_is_shaded_flat_not_turned_away() {
        let Some(gpu) = gpu() else { return };
        // A 200 m step one cell wide across a flat map of 10 m cells, rising towards +x, lit
        // from the west so its face is lit. The sharpened slope used to ring beside the step:
        // the flat a cell or two either side read a steep slope facing away, drawn dark.
        let extent = Extent::square(640.0);
        let step = Field::from_fn(64, 64, extent, |x, _| match x {
            0..=31 => 100.0,
            32 => 200.0,
            _ => 300.0,
        });
        let s = ViewSettings {
            overlay: Overlay::Hillshade,
            shadows: false,
            ambient_occlusion: false,
            sun_bearing_deg: 270.0,
            sun_altitude_deg: 30.0,
            contour_interval_m: 1e6,
            ..Default::default()
        };
        let mut cam = Camera::for_terrain(640.0, 0.0);
        cam.target = Vec3::new(320.0, 200.0, 320.0);
        cam.distance = 200.0;
        cam.two_d = true;
        let sun = sun_direction(270.0, 30.0);
        let flat = srgb_u8(aces(0.9 * (Vec3::Y.dot(sun).max(0.0) * 0.85 + 0.15)));
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &step, None, None, None);
        let img = r
            .render_to_image(&gpu.device, &gpu.queue, 64, 64, &cam, &s)
            .unwrap();
        let shade = |x: u32, y: u32| f32::from(img[((y * 64 + x) * 4) as usize]);
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for y in 16..48 {
            for x in 16..48 {
                lo = lo.min(shade(x, y));
                hi = hi.max(shade(x, y));
            }
        }
        assert!(
            hi > flat + 10.0,
            "the lit face shows: brightest {hi}, flat {flat}"
        );
        assert!(
            lo > flat - 3.0,
            "nothing darker than the flat: darkest {lo}, flat {flat}"
        );
    }

    fn lake() -> (Field, Field) {
        let ext = Extent::square(2000.0);
        let n = 48;
        let bowl = Field::from_fn(n, n, ext, |x, y| {
            let (u, v) = (x as f32 / n as f32 - 0.5, y as f32 / n as f32 - 0.5);
            40.0 + 900.0 * (u * u + v * v)
        });
        let water = Field::from_fn(n, n, ext, |x, y| {
            if bowl.get(x, y) < 120.0 {
                120.0
            } else {
                -1.0e9
            }
        });
        (bowl, water)
    }

    #[test]
    fn the_shoreline_follows_the_ground_not_the_cells() {
        let Some(gpu) = gpu() else { return };
        let (bowl, water) = lake();
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &bowl, None, None, Some(&water));
        let mut cam = Camera::for_terrain(2000.0, 100.0);
        cam.two_d = true;
        cam.distance = 2000.0;
        let s = ViewSettings {
            overlay: Overlay::Hillshade,
            contour_interval_m: 1e6,
            ..Default::default()
        };
        let n = 256;
        let img = r
            .render_to_image(&gpu.device, &gpu.queue, n, n, &cam, &s)
            .unwrap();
        // Water is blue, the hillshaded ground grey. Compare with where the ground lies under
        // the lake's level.
        let (mut wrong, mut wet) = (0u32, 0u32);
        for y in 0..n {
            for x in 0..n {
                let p = &img[((y * n + x) * 4) as usize..][..4];
                let blue = i32::from(p[2]) > i32::from(p[0]) + 15;
                let (px, pz) = (
                    (x as f32 + 0.5) / n as f32 * 48.0,
                    (y as f32 + 0.5) / n as f32 * 48.0,
                );
                let under = bowl.sample(px, pz) < 120.0;
                wet += under as u32;
                wrong += (blue != under) as u32;
            }
        }
        // Before: whole cells (5 px) cut back along the shore. Now only the edge pixels.
        assert!(wet > 5000, "{wet}");
        assert!(wrong < wet / 50, "{wrong} of {wet} lake pixels misplaced");
    }

    #[test]
    fn exaggeration_changes_the_shape_of_water_never_its_colour() {
        let Some(gpu) = gpu() else { return };
        let (bowl, water) = lake();
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &bowl, None, None, Some(&water));
        let mut cam = Camera::for_terrain(2000.0, 100.0);
        cam.two_d = true;
        let mut shot = |ex: f32| {
            let s = ViewSettings {
                exaggeration: ex,
                contour_interval_m: 1e6,
                ..Default::default()
            };
            r.render_to_image(&gpu.device, &gpu.queue, 96, 96, &cam, &s)
                .unwrap()
        };
        let one = shot(1.0);
        let two = shot(2.5);
        // The lake's middle, where the water hides the ground's shading.
        let mid = |img: &[u8]| -> Vec<u8> {
            (40..56)
                .flat_map(|y| (40..56).map(move |x| (y * 96 + x) * 4))
                .flat_map(|i| img[i..i + 3].to_vec())
                .collect()
        };
        let d = mean_abs_diff(&mid(&one), &mid(&two));
        assert!(d < 1.0, "{d}");
    }

    #[test]
    fn an_srgb_target_matches_a_plain_one() {
        let Some(gpu) = gpu() else { return };
        let (bowl, water) = lake();
        let cam = Camera::for_terrain(2000.0, 150.0);
        let mask = bowl.normalised();
        // Without and with the lake's water surface.
        for (lake, worst) in [(None, 0.6), (Some(&water), 1.5)] {
            let mut shots = vec![];
            for format in [
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureFormat::Rgba8UnormSrgb,
            ] {
                let mut r = TerrainRenderer::new(&gpu.device, format);
                r.upload(&gpu.device, &gpu.queue, &bowl, None, Some(&mask), lake);
                for overlay in [Overlay::None, Overlay::Mask] {
                    let s = ViewSettings {
                        overlay,
                        ..ViewSettings::default()
                    };
                    shots.push(
                        r.render_to_image(&gpu.device, &gpu.queue, 128, 96, &cam, &s)
                            .unwrap(),
                    );
                }
            }
            // The same bytes up to 8-bit rounding: not encoded twice (which lifts every dark
            // value by tens). The water's thin reflection blends in linear light on an sRGB
            // target and in display values on a plain one, a little apart.
            for k in 0..2 {
                let d = mean_abs_diff(&shots[k], &shots[k + 2]);
                assert!(d < worst, "{k}: {d}");
            }
        }
    }

    #[test]
    fn clear_shallows_show_the_bottom_and_murky_water_hides_it() {
        let Some(gpu) = gpu() else { return };
        let (bowl, water) = lake();
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &bowl, None, None, Some(&water));
        let mut cam = Camera::for_terrain(2000.0, 100.0);
        cam.two_d = true;
        let shot = |r: &mut TerrainRenderer, clarity_m: f32| {
            let s = ViewSettings {
                overlay: Overlay::Hillshade,
                contour_interval_m: 1e6,
                water: WaterLook {
                    clarity_m,
                    ..WaterLook::default()
                },
                ..Default::default()
            };
            let img = r
                .render_to_image(&gpu.device, &gpu.queue, 96, 96, &cam, &s)
                .unwrap();
            // Mean brightness in the lake's middle, 60–80 m deep.
            let mut sum = 0.0;
            for y in 40..56 {
                for x in 40..56 {
                    let i = (y * 96 + x) * 4;
                    sum += f32::from(img[i]) + f32::from(img[i + 1]) + f32::from(img[i + 2]);
                }
            }
            sum / (16.0 * 16.0 * 3.0)
        };
        let clear = shot(&mut r, 400.0);
        let murky = shot(&mut r, 1.0);
        assert!(clear > murky + 30.0, "clear {clear}, murky {murky}");
    }

    #[test]
    fn the_ground_beyond_the_map_fills_the_view_below_the_horizon() {
        let Some(gpu) = gpu() else { return };
        // A small flat map seen from above at an angle: below the horizon, around the map,
        // the ground beyond is drawn, not the sky's backdrop.
        let f = Field::from_fn(32, 32, Extent::square(1000.0), |_, _| 50.0);
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &f, None, None, None);
        let (w, h) = (96u32, 64u32);
        let cam = CameraFrame::look(
            Vec3::new(500.0, 900.0, -1500.0),
            Vec3::new(0.0, -0.45, 1.0).normalize(),
            Vec3::Y,
            Projection::Perspective {
                fov_y: FOV_Y_DEG.to_radians(),
                aspect: w as f32 / h as f32,
                near: NEAR_M,
            },
        );
        let s = ViewSettings {
            fog: 0.0,
            ..Default::default()
        };
        let img = r
            .render_to_image(&gpu.device, &gpu.queue, w, h, &cam, &s)
            .unwrap();
        let atmos = s.atmosphere(50.0);
        let enc = |c: Vec3| [c.x, c.y, c.z].map(|v| srgb_u8(aces(v)));
        // The bottom corners lie outside the map, looking down.
        for x in [1, w - 2] {
            let y = h - 2;
            let ndc = [
                (x as f32 + 0.5) / w as f32 * 2.0 - 1.0,
                1.0 - (y as f32 + 0.5) / h as f32 * 2.0,
            ];
            let (_, dir) = cam.ray(ndc);
            assert!(dir.y < 0.0);
            let sky = enc(atmos.sky_colour(dir));
            let i = ((y * w + x) * 4) as usize;
            let off: f32 = (0..3).map(|c| (f32::from(img[i + c]) - sky[c]).abs()).sum();
            assert!(
                off > 20.0,
                "pixel {x}: {:?} is the sky's {sky:?}",
                &img[i..i + 3]
            );
        }
    }

    /// A map that is all sea runs on into the sea beyond without a seam: no pale band along
    /// its far edge (the sea beyond was drawn with its own reflection under the map's water)
    /// and no step in colour where the two meet.
    #[test]
    fn the_sea_beyond_the_map_meets_the_map_s_sea_without_a_seam() {
        let Some(gpu) = gpu() else { return };
        let ext = Extent::square(1000.0);
        let floor = Field::from_fn(32, 32, ext, |_, _| -40.0);
        let sea = Field::from_fn(32, 32, ext, |_, _| 0.0);
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &floor, None, None, Some(&sea));
        let (w, h) = (160u32, 100u32);
        // Low over the near edge, looking along the map, so its far edge is one screen row.
        let cam = CameraFrame::look(
            Vec3::new(500.0, 60.0, -300.0),
            Vec3::new(0.0, -0.06, 1.0).normalize(),
            Vec3::Y,
            Projection::Perspective {
                fov_y: FOV_Y_DEG.to_radians(),
                aspect: w as f32 / h as f32,
                near: NEAR_M,
            },
        );
        let s = ViewSettings::default();
        let img = r
            .render_to_image(&gpu.device, &gpu.queue, w, h, &cam, &s)
            .unwrap();
        // Each row's mean over the middle columns (over the map, ripples averaged out).
        let row = |y: u32| -> f32 {
            let xs = w / 3..2 * w / 3;
            let n = xs.len() as f32;
            xs.map(|x| {
                let i = ((y * w + x) * 4) as usize;
                (0..3).map(|c| f32::from(img[i + c])).sum::<f32>()
            })
            .sum::<f32>()
                / n
        };
        // Row by row from just below the horizon to the bottom of the picture: the sea beyond
        // the far edge, the map's sea, then the sea beyond the near edge (the eye is outside
        // the map). It darkens steadily towards the eye. A seam shows as a row brighter than
        // the one above it (the old sea beyond the near edge, +84) or a sudden drop (the old
        // pale band beyond the far edge, -111).
        let m: Vec<f32> = (h / 2..h).map(row).collect();
        for (k, p) in m.windows(2).enumerate() {
            let y = h / 2 + k as u32;
            assert!(p[1] - p[0] < 5.0, "row {y} to {}: brighter, {m:?}", y + 1);
            assert!(p[0] - p[1] < 40.0, "row {y} to {}: a step, {m:?}", y + 1);
        }
    }

    /// Visibility sets the fog's density in metres you can see, whatever the map's size; left
    /// unset the haze sets it as before, and the sky's paleness stays the haze's either way.
    #[test]
    fn visibility_sets_how_far_the_land_fades() {
        let d = ViewSettings::default();
        assert_eq!(d.visibility_m, None);
        assert_eq!(d.atmosphere(0.0).fog_density, DEFAULT_FOG);
        let s = ViewSettings {
            visibility_m: Some(12_000.0),
            ..Default::default()
        };
        let a = s.atmosphere(0.0);
        assert_eq!(a.turbidity, d.atmosphere(0.0).turbidity);
        // Level ground 12 km off, seen from the lowest ground, keeps 2% of its contrast; at
        // 3 km it keeps most of it.
        let eye = Vec3::ZERO;
        let far = a.transmittance(eye, Vec3::new(12_000.0, 0.0, 0.0));
        let near = a.transmittance(eye, Vec3::new(3_000.0, 0.0, 0.0));
        assert!((far - 0.02).abs() < 1e-3, "{far}");
        assert!(near > 0.35 && near < 0.5, "{near}");
        // The default haze leaves a 12 km view almost clear.
        let clear = d
            .atmosphere(0.0)
            .transmittance(eye, Vec3::new(12_000.0, 0.0, 0.0));
        assert!(clear > 0.7, "{clear}");
    }

    #[test]
    fn far_terrain_fades_into_the_sky_at_the_horizon() {
        let Some(gpu) = gpu() else { return };
        // A flat plain 40 km across seen from 30 m up: thick fog hides its far edge.
        let f = Field::from_fn(64, 64, Extent::square(40_000.0), |_, _| 0.0);
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &f, None, None, None);
        let (w, h) = (64u32, 128u32);
        let cam = CameraFrame::look(
            Vec3::new(20_000.0, 30.0, 100.0),
            Vec3::Z,
            Vec3::Y,
            Projection::Perspective {
                fov_y: FOV_Y_DEG.to_radians(),
                aspect: w as f32 / h as f32,
                near: NEAR_M,
            },
        );
        let s = ViewSettings {
            fog: 4e-3,
            ..Default::default()
        };
        let img = r
            .render_to_image(&gpu.device, &gpu.queue, w, h, &cam, &s)
            .unwrap();
        // Down the middle column, through the ground, the line where the plain ends and the
        // sky: every pixel is the sky's colour in its direction, with the ground (fully
        // fogged) taking the colour just above the horizon. No band where they meet.
        let atmos = s.atmosphere(0.0);
        let enc = |c: Vec3| [c.x, c.y, c.z].map(|v| srgb_u8(aces(v)));
        let x = w / 2;
        let mut worst = 0.0f32;
        for y in 0..h {
            let ndc = [
                (x as f32 + 0.5) / w as f32 * 2.0 - 1.0,
                1.0 - (y as f32 + 0.5) / h as f32 * 2.0,
            ];
            let (_, dir) = cam.ray(ndc);
            // Ground nearer than 3 km still shows through the fog.
            if dir.y < -30.0 / 3000.0 {
                continue;
            }
            let want = enc(if dir.y < 0.0 {
                atmos.fog_colour(dir)
            } else {
                atmos.sky_colour(dir)
            });
            let i = ((y * w + x) * 4) as usize;
            for c in 0..3 {
                worst = worst.max((f32::from(img[i + c]) - want[c]).abs());
            }
        }
        assert!(worst <= 3.0, "off the sky by {worst}");
    }

    #[test]
    fn a_view_over_budget_is_averaged_down_and_still_painted_in_place() {
        let Some(gpu) = gpu() else { return };
        let ext = Extent::square(2000.0);
        let f = Field::from_fn(256, 256, ext, |x, y| {
            ((x as f32 * 0.05).sin() + (y as f32 * 0.04).cos()) * 120.0 + 300.0
        });
        let mut mask = Field::new(256, 256, ext);
        let cam = Camera::for_terrain(2000.0, 300.0);
        let s = ViewSettings {
            overlay: Overlay::Mask,
            ..Default::default()
        };
        let mut full = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        let mut small = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        small.set_budget(ViewBudget {
            max_side: 100,
            max_bytes: VIEW_BUDGET_BYTES,
        });
        for r in [&mut full, &mut small] {
            r.upload(&gpu.device, &gpu.queue, &f, None, Some(&mask), None);
        }
        assert_eq!(small.fields.height.size().width, 86);
        assert_eq!(small.fields.mask.size().width, 86);
        // A brush patch, written in place into both.
        for y in 100..140 {
            for x in 60..120 {
                mask.set(x, y, 1.0);
            }
        }
        for r in [&mut full, &mut small] {
            assert!(r.write_mask_rect(&gpu.queue, &mask, [60, 100, 60, 40]));
        }
        let a = full
            .render_to_image(&gpu.device, &gpu.queue, 128, 96, &cam, &s)
            .unwrap();
        let b = small
            .render_to_image(&gpu.device, &gpu.queue, 128, 96, &cam, &s)
            .unwrap();
        let d = mean_abs_diff(&a, &b);
        assert!(d < 4.0, "{d}");
        // The patch matches showing the whole painted mask afresh.
        small.set_mask(&gpu.device, &gpu.queue, Some(&mask));
        let c = small
            .render_to_image(&gpu.device, &gpu.queue, 128, 96, &cam, &s)
            .unwrap();
        assert_eq!(b, c);
        // The probe still reads the full-resolution field.
        assert_eq!(small.probe(1000.0, 1000.0), full.probe(1000.0, 1000.0));
    }

    #[test]
    fn the_probe_reads_slopes_at_each_axis_cell_size() {
        let Some(gpu) = gpu() else { return };
        let extent = Extent {
            origin_m: [0.0, 0.0],
            size_m: [4000.0, 1000.0],
        };
        // 45° along y on 7.8 m cells (x cells are 31 m).
        let f = Field::from_fn(128, 128, extent, |_, y| (y as f32 + 0.5) * (1000.0 / 128.0));
        let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        r.upload(&gpu.device, &gpu.queue, &f, None, None, None);
        let (_, slope) = r.probe(2000.0, 500.0).unwrap();
        assert!((slope - 45.0).abs() < 0.5, "{slope}");
    }

    #[test]
    fn the_ui_path_prepares_off_thread_and_shows_the_same_picture() {
        let Some(gpu) = gpu() else { return };
        let f = Arc::new(Field::from_fn(128, 128, Extent::square(2000.0), |x, y| {
            ((x as f32 * 0.15).sin() + (y as f32 * 0.1).cos()) * 150.0 + 300.0
        }));
        let cam = Camera::for_terrain(2000.0, 300.0);
        let s = ViewSettings::default();
        let mut a = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        a.upload(&gpu.device, &gpu.queue, &f, None, None, None);
        let mut b = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        let mut loader = ViewLoader::new(|| {});
        loader.request(
            ViewInputs {
                height: f.clone(),
                colour: None,
                mask: None,
                water: None,
            },
            b.budget(),
        );
        let view = loader.wait().unwrap();
        b.apply(&gpu.device, &gpu.queue, view);
        assert!(
            Arc::ptr_eq(b.field.as_ref().unwrap(), &f),
            "shared, not copied"
        );
        let ia = a
            .render_to_image(&gpu.device, &gpu.queue, 96, 64, &cam, &s)
            .unwrap();
        let ib = b
            .render_to_image(&gpu.device, &gpu.queue, 96, 64, &cam, &s)
            .unwrap();
        assert_eq!(ia, ib);
    }
}
