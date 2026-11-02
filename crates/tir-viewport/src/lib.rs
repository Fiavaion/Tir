//! Terrain viewport: a GPU-displaced grid lit by a hillshade, with slope/mask overlays, a water
//! plane, contour lines and a top-down 2D mode (PRD FR-V1, FR-V2). Renders into any texture view,
//! so the same code drives the egui viewport and the headless screenshot test.

mod material;
mod pick;

pub use material::{
    FAR_END_M, FAR_START_M, FAR_TILING_FACTOR, LayerLook, LayerTexture, MACRO_SIZE_M,
    MACRO_STRENGTH, MAX_LAYERS, MaterialLook, PackedWeights, TexRole,
};

use bytemuck::{Pod, Zeroable};
pub use glam;
use glam::camera::rh::{proj::directx as proj, view};
use glam::{Mat4, Vec3};
pub use pick::Surface;
use rayon::prelude::*;
use std::collections::VecDeque;
use std::sync::Arc;
use tir_core::{ColourField, Field};
pub use wgpu;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    sun: [f32; 4],
    extent: [f32; 4],
    params: [f32; 4],
    flags: [f32; 4],
    eye: [f32; 4],
    look: [f32; 4],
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
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
    pub two_d: bool,
}

impl Camera {
    pub fn for_extent(size_m: f32) -> Self {
        Self::for_terrain(size_m, 0.0)
    }

    /// Look at the centre of the extent at the given height (use the terrain's mid height).
    pub fn for_terrain(size_m: f32, mid_height_m: f32) -> Self {
        Camera {
            yaw: 0.8,
            pitch: 0.42,
            distance: size_m * 0.95,
            target: Vec3::new(size_m * 0.5, mid_height_m, size_m * 0.5),
            two_d: false,
        }
    }

    pub fn eye(&self) -> Vec3 {
        if self.two_d {
            return self.target + Vec3::new(0.0, self.distance, 0.0);
        }
        let d = Vec3::new(
            self.yaw.cos() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.sin() * self.pitch.cos(),
        );
        self.target + d * self.distance
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let eye = self.eye();
        if self.two_d {
            let half = self.distance * 0.5;
            let view = view::look_at_mat4(eye, self.target, Vec3::new(0.0, 0.0, -1.0));
            let proj = proj::orthographic(
                -half * aspect,
                half * aspect,
                -half,
                half,
                1.0,
                self.distance * 4.0,
            );
            proj * view
        } else {
            let view = view::look_at_mat4(eye, self.target, Vec3::Y);
            let proj =
                proj::perspective(45f32.to_radians(), aspect, 1.0, self.distance * 20.0 + 1e4);
            proj * view
        }
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw += dx * 0.01;
        self.pitch = (self.pitch + dy * 0.01).clamp(0.05, 1.5);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(10.0, 1e6);
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        let scale = self.distance * 0.0015;
        if self.two_d {
            self.target += Vec3::new(-dx * scale, 0.0, -dy * scale);
        } else {
            let right = Vec3::new(-self.yaw.sin(), 0.0, self.yaw.cos());
            let fwd = Vec3::new(-self.yaw.cos(), 0.0, -self.yaw.sin());
            self.target += right * (-dx * scale) + fwd * (dy * scale);
        }
    }

    /// The ray through a normalised screen point (−1..1, y up): its start on the near plane and
    /// its unit direction.
    pub fn ray(&self, ndc: [f32; 2], aspect: f32) -> (Vec3, Vec3) {
        let inv = self.view_proj(aspect).inverse();
        let near = inv.project_point3(Vec3::new(ndc[0], ndc[1], 0.0));
        let far = inv.project_point3(Vec3::new(ndc[0], ndc[1], 1.0));
        (near, (far - near).normalize_or_zero())
    }

    /// Where a viewport point lands on the screen (−1..1, y up), if it is in front of the camera.
    pub fn project(&self, p: Vec3, aspect: f32) -> Option<[f32; 2]> {
        let c = self.view_proj(aspect) * p.extend(1.0);
        (c.w > 1e-6).then(|| [c.x / c.w, c.y / c.w])
    }

    /// Unproject a normalised screen point (−1..1) onto the terrain plane y=0 in world metres.
    pub fn ground_point(&self, ndc_x: f32, ndc_y: f32, aspect: f32) -> Option<(f32, f32)> {
        let inv = self.view_proj(aspect).inverse();
        let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        let dir = far - near;
        if dir.y.abs() < 1e-6 {
            return None;
        }
        let t = -near.y / dir.y;
        if t < 0.0 {
            return None;
        }
        let p = near + dir * t;
        Some((p.x, p.z))
    }
}

#[derive(Clone, Debug)]
pub struct ViewSettings {
    pub overlay: Overlay,
    pub sun_azimuth_deg: f32,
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
    /// Fog density per metre (0 = none).
    pub fog: f32,
    /// Show the material's real tiled textures; off shows each layer's mean colour.
    pub textured: bool,
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings {
            overlay: Overlay::None,
            sun_azimuth_deg: 300.0,
            sun_altitude_deg: 30.0,
            contour_interval_m: 0.0,
            water_level_m: f32::NEG_INFINITY,
            exaggeration: 1.0,
            use_colour: true,
            biome: Biome::Temperate,
            snow_line_m: f32::NEG_INFINITY,
            shadows: true,
            ambient_occlusion: true,
            fog: 0.000012,
            textured: true,
        }
    }
}

pub struct TerrainRenderer {
    pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    water_pipeline: wgpu::RenderPipeline,
    ao_tex: wgpu::Texture,
    water_tex: wgpu::Texture,
    has_water: bool,
    uniforms: wgpu::Buffer,
    bind_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    colour_sampler: wgpu::Sampler,
    height_tex: wgpu::Texture,
    colour_tex: wgpu::Texture,
    mask_tex: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    material: MaterialGpu,
    depth: Option<(wgpu::Texture, u32, u32)>,
    pub grid_n: u32,
    pub extent_m: [f32; 2],
    pub height_range: (f32, f32),
    pub has_colour: bool,
    pub has_mask: bool,
    format: wgpu::TextureFormat,
    /// CPU copy of the last height field for the value probe.
    pub field: Option<Field>,
}

impl TerrainRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain"),
            source: wgpu::ShaderSource::Wgsl(include_str!("terrain.wgsl").into()),
        });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // Material: layer weights, then the colour, normal and roughness arrays.
                array_entry(8),
                array_entry(9),
                array_entry(10),
                array_entry(11),
                wgpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 13,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain"),
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });
        let make_pipeline = |label: &str,
                             vs: &str,
                             fs: &str,
                             blend: Option<wgpu::BlendState>,
                             depth_write: bool,
                             depth_compare: wgpu::CompareFunction| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(depth_compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make_pipeline(
            "terrain",
            "vs_main",
            "fs_main",
            Some(wgpu::BlendState::REPLACE),
            true,
            wgpu::CompareFunction::Less,
        );
        let sky_pipeline = make_pipeline(
            "sky",
            "vs_sky",
            "fs_sky",
            Some(wgpu::BlendState::REPLACE),
            false,
            wgpu::CompareFunction::Always,
        );
        let water_pipeline = make_pipeline(
            "water",
            "vs_water",
            "fs_water",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
            wgpu::CompareFunction::Less,
        );
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain-u"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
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
        let height_tex = make_tex(device, 1, 1, wgpu::TextureFormat::R32Float);
        let colour_tex = make_tex(device, 1, 1, wgpu::TextureFormat::Rgba8Unorm);
        let mask_tex = make_tex(device, 1, 1, wgpu::TextureFormat::R32Float);
        let ao_tex = make_tex(device, 1, 1, wgpu::TextureFormat::R8Unorm);
        let water_tex = make_tex(device, 1, 1, wgpu::TextureFormat::R32Float);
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
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("material-u"),
                size: std::mem::size_of::<MatU>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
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
        let bind_group = make_bind_group(
            device,
            &bind_layout,
            &uniforms,
            [&height_tex, &colour_tex, &mask_tex, &ao_tex, &water_tex],
            &sampler,
            &colour_sampler,
            &material,
        );
        TerrainRenderer {
            pipeline,
            sky_pipeline,
            water_pipeline,
            ao_tex,
            water_tex,
            has_water: false,
            uniforms,
            bind_layout,
            sampler,
            colour_sampler,
            height_tex,
            colour_tex,
            mask_tex,
            bind_group,
            material,
            depth: None,
            grid_n: 256,
            extent_m: [1.0, 1.0],
            height_range: (0.0, 1.0),
            has_colour: false,
            has_mask: false,
            format,
            field: None,
        }
    }

    /// Upload a new height field (and optional colour / mask at any resolution).
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        height: &Field,
        colour: Option<&ColourField>,
        mask: Option<&Field>,
        water: Option<&Field>,
    ) {
        self.height_tex = make_tex(device, height.w, height.h, wgpu::TextureFormat::R32Float);
        self.has_water = water.is_some();
        match water {
            Some(wf) => {
                self.water_tex = make_tex(device, wf.w, wf.h, wgpu::TextureFormat::R32Float);
                write_f32(queue, &self.water_tex, wf.w, wf.h, &wf.data);
            }
            None => {
                self.water_tex = make_tex(device, 1, 1, wgpu::TextureFormat::R32Float);
                write_f32(queue, &self.water_tex, 1, 1, &[-1.0e9]);
            }
        }
        write_f32(queue, &self.height_tex, height.w, height.h, &height.data);
        self.extent_m = height.extent.size_m;
        self.height_range = height.min_max();
        self.grid_n = mesh_grid(height.w, height.h);
        self.has_colour = colour.is_some();
        self.has_mask = mask.is_some();
        if let Some(c) = colour {
            self.colour_tex = make_tex(device, c.w, c.h, wgpu::TextureFormat::Rgba8Unorm);
            // Parallel: an 8192² colour field is 67 million pixels.
            let bytes: Vec<u8> = c
                .data
                .par_iter()
                .flat_map_iter(|p| {
                    p.iter()
                        .map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8)
                })
                .collect();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.colour_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(c.w * 4),
                    rows_per_image: Some(c.h),
                },
                wgpu::Extent3d {
                    width: c.w,
                    height: c.h,
                    depth_or_array_layers: 1,
                },
            );
        }
        if let Some(m) = mask {
            self.mask_tex = make_tex(device, m.w, m.h, wgpu::TextureFormat::R32Float);
            write_f32(queue, &self.mask_tex, m.w, m.h, &m.data);
        }
        // Occlusion is soft, so it is worked out on at most AO_MAX_SIDE² cells and stretched
        // over the terrain by the sampler: 4096² and 8192² previews do not stall the UI thread.
        let ao_src = ao_source(height);
        let ao_field = ao_src.as_ref().unwrap_or(height);
        let ao = horizon_ao(ao_field);
        self.ao_tex = make_tex(device, ao_field.w, ao_field.h, wgpu::TextureFormat::R8Unorm);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.ao_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &ao,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ao_field.w),
                rows_per_image: Some(ao_field.h),
            },
            wgpu::Extent3d {
                width: ao_field.w,
                height: ao_field.h,
                depth_or_array_layers: 1,
            },
        );
        self.rebind(device);
        self.field = Some(height.clone());
    }

    /// Show `mask` in the Mask view (or none), leaving everything else as it is: cheaper than
    /// [`Self::upload`], which also recomputes the ambient occlusion.
    pub fn set_mask(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mask: Option<&Field>) {
        self.has_mask = mask.is_some();
        let Some(m) = mask else {
            return;
        };
        let size = self.mask_tex.size();
        if (size.width, size.height) != (m.w, m.h) {
            self.mask_tex = make_tex(device, m.w, m.h, wgpu::TextureFormat::R32Float);
            self.rebind(device);
        }
        write_f32(queue, &self.mask_tex, m.w, m.h, &m.data);
    }

    /// Copy the pixels `x0..x0 + w` × `y0..y0 + h` of `mask` into the Mask view's texture,
    /// which must already hold a mask of its size (a brush stroke's patch). False when it
    /// does not, and nothing was copied.
    pub fn write_mask_rect(&mut self, queue: &wgpu::Queue, mask: &Field, rect: [u32; 4]) -> bool {
        let [x0, y0, w, h] = rect;
        let size = self.mask_tex.size();
        if !self.has_mask
            || (size.width, size.height) != (mask.w, mask.h)
            || w == 0
            || h == 0
            || x0 + w > mask.w
            || y0 + h > mask.h
        {
            return false;
        }
        let start = (y0 * mask.w + x0) as usize;
        let end = ((y0 + h - 1) * mask.w + x0 + w) as usize;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.mask_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: x0, y: y0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&mask.data[start..end]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(mask.w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        true
    }

    fn rebind(&mut self, device: &wgpu::Device) {
        self.bind_group = make_bind_group(
            device,
            &self.bind_layout,
            &self.uniforms,
            [
                &self.height_tex,
                &self.colour_tex,
                &self.mask_tex,
                &self.ao_tex,
                &self.water_tex,
            ],
            &self.sampler,
            &self.colour_sampler,
            &self.material,
        );
    }

    /// Show `look` with per-pixel `weights` (from the same cook as the height), or no
    /// material. Only textures whose content differs from what a slice holds are queued for
    /// copying; tint, tiling and the other numbers just update a uniform.
    pub fn set_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        look: Option<&MaterialLook>,
        weights: Option<&PackedWeights>,
    ) {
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
            self.rebind(device);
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
                    wgpu::Extent3d {
                        width: size,
                        height: size,
                        depth_or_array_layers: 1,
                    },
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
        self.rebind(device);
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

    /// Height in metres under a ground point, for the value probe.
    pub fn probe(&self, wx: f32, wz: f32) -> Option<(f32, f32)> {
        let f = self.field.as_ref()?;
        if wx < 0.0 || wz < 0.0 || wx > self.extent_m[0] || wz > self.extent_m[1] {
            return None;
        }
        let px = wx / self.extent_m[0] * f.w as f32;
        let py = wz / self.extent_m[1] * f.h as f32;
        let h = f.sample(px, py);
        let x = (px as u32).min(f.w - 1);
        let y = (py as u32).min(f.h - 1);
        Some((h, f.slope_deg(x, y)))
    }

    fn ensure_depth(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        if !matches!(&self.depth, Some((_, dw, dh)) if *dw == w && *dh == h) {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some((t, w, h));
        }
    }

    /// Render into `target` (which must have `self.format`). Clears colour and depth.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        w: u32,
        h: u32,
        camera: &Camera,
        settings: &ViewSettings,
    ) {
        self.ensure_depth(device, w, h);
        let aspect = w as f32 / h.max(1) as f32;
        let az = settings.sun_azimuth_deg.to_radians();
        let alt = settings.sun_altitude_deg.to_radians();
        let sun = [az.cos() * alt.cos(), alt.sin(), -az.sin() * alt.cos(), 0.25];
        let (lo, hi) = self.height_range;
        let vp = camera.view_proj(aspect);
        let eye = camera.eye();
        let snow = if settings.snow_line_m.is_finite() {
            settings.snow_line_m
        } else {
            -1e9
        };
        let u = Uniforms {
            view_proj: vp.to_cols_array_2d(),
            inv_view_proj: vp.inverse().to_cols_array_2d(),
            sun,
            extent: [self.extent_m[0], self.extent_m[1], lo, hi],
            params: [
                self.grid_n as f32,
                settings.overlay as u32 as f32,
                if camera.two_d && settings.contour_interval_m <= 0.0 {
                    ((hi - lo) / 10.0).max(1.0)
                } else {
                    settings.contour_interval_m
                },
                settings.water_level_m,
            ],
            flags: [
                (settings.use_colour && self.has_colour) as u32 as f32,
                camera.two_d as u32 as f32,
                self.has_mask as u32 as f32,
                settings.exaggeration,
            ],
            eye: [eye.x, eye.y, eye.z, settings.fog.max(0.0)],
            look: [
                settings.biome as u32 as f32,
                snow,
                settings.shadows as u32 as f32,
                settings.ambient_occlusion as u32 as f32,
            ],
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
        if settings.textured {
            self.upload_textures(queue, UPLOADS_PER_FRAME);
        } else if self.material.allocated {
            self.release_textures(device);
        }
        let mut mat = self.material.params;
        mat.info[1] = self.textured(settings) as u32 as f32;
        for l in mat.layers.iter_mut() {
            if l.tint_tiling[3] > 0.0 {
                let tiling = 1.0 / f64::from(l.tint_tiling[3]);
                l.off_near = tile_offset(eye, tiling);
                l.off_far = tile_offset(eye, tiling * f64::from(FAR_TILING_FACTOR));
            }
        }
        queue.write_buffer(&self.material.buffer, 0, bytemuck::bytes_of(&mat));
        let depth_view = self
            .depth
            .as_ref()
            .unwrap()
            .0
            .create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("terrain"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.11,
                        g: 0.12,
                        b: 0.14,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_pipeline(&self.sky_pipeline);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&self.pipeline);
        pass.draw(0..self.grid_n * self.grid_n * 6, 0..1);
        // The Mask view shows the mask alone: no water surface over lakes and rivers.
        let mask_view = settings.overlay == Overlay::Mask && self.has_mask;
        if !mask_view && (settings.water_level_m.is_finite() || self.has_water) {
            pass.set_pipeline(&self.water_pipeline);
            pass.draw(0..self.grid_n * self.grid_n * 6, 0..1);
        }
    }

    /// Render to an offscreen RGBA8 texture and read it back (screenshots, tests).
    pub fn render_to_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        w: u32,
        h: u32,
        camera: &Camera,
        settings: &ViewSettings,
    ) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(
            self.format == wgpu::TextureFormat::Rgba8Unorm
                || self.format == wgpu::TextureFormat::Rgba8UnormSrgb,
            "offscreen needs an RGBA8 renderer"
        );
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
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
            size: (bpr * h) as u64,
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
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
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

fn make_tex(device: &wgpu::Device, w: u32, h: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("field"),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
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
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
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

/// `fields` are the height, colour, mask, AO and water textures, in binding order.
fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    fields: [&wgpu::Texture; 5],
    sampler: &wgpu::Sampler,
    colour_sampler: &wgpu::Sampler,
    material: &MaterialGpu,
) -> wgpu::BindGroup {
    let [height, colour, mask, ao, water] = fields.map(|t| t.create_view(&Default::default()));
    let weights = array_view(&material.weights);
    let [albedo, normal, rough] = material.arrays.each_ref().map(array_view);
    let view = |binding, v| wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(v),
    };
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            view(1, &height),
            view(2, &colour),
            view(3, &mask),
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(colour_sampler),
            },
            view(6, &ao),
            view(7, &water),
            view(8, &weights),
            view(9, &albedo),
            view(10, &normal),
            view(11, &rough),
            wgpu::BindGroupEntry {
                binding: 12,
                resource: material.buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::Sampler(&material.sampler),
            },
        ],
    })
}

/// Most grid points per side of the terrain mesh; the textures keep their full resolution.
pub const MESH_MAX: u32 = 2048;

/// Grid points per side for a height field of `w`×`h` cells.
pub fn mesh_grid(w: u32, h: u32) -> u32 {
    w.min(h).clamp(16, MESH_MAX)
}

/// Longest side, in cells, that ambient occlusion is worked out on.
pub const AO_MAX_SIDE: u32 = 1024;

/// `f` averaged down by a whole factor so its longest side is at most [`AO_MAX_SIDE`]; `None`
/// when it already is.
pub fn ao_source(f: &Field) -> Option<Field> {
    let k = f.w.max(f.h).div_ceil(AO_MAX_SIDE);
    if k <= 1 {
        return None;
    }
    let (w, h) = ((f.w / k).max(1), (f.h / k).max(1));
    let mut out = Field::new(w, h, f.extent);
    out.data
        .par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let mut sum = 0.0f32;
                for j in 0..k {
                    for i in 0..k {
                        sum += f.get(x as u32 * k + i, y as u32 * k + j);
                    }
                }
                *o = sum / (k * k) as f32;
            }
        });
    Some(out)
}

/// Horizon-based ambient occlusion of a height field (Timonen 2013 style): for 8 azimuths,
/// the maximum elevation angle to the terrain along the ray, sampled at doubling strides.
/// Returns one byte per cell, 255 = fully open.
pub fn horizon_ao(f: &Field) -> Vec<u8> {
    let (w, h) = (f.w as i64, f.h as i64);
    let mpp = f.extent.metres_per_px(f.w).max(1e-6);
    let dirs: [(i64, i64); 8] = [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (-1, 1),
        (1, -1),
        (-1, -1),
    ];
    let max_r = (w.max(h) / 4).max(2);
    let mut out = vec![255u8; (w * h) as usize];
    out.par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let (x, y) = (x as i64, y as i64);
                let h0 = f.get(x as u32, y as u32);
                let mut occ = 0.0f32;
                for (dx, dy) in dirs {
                    let diag = if dx != 0 && dy != 0 {
                        std::f32::consts::SQRT_2
                    } else {
                        1.0
                    };
                    let mut best = 0.0f32;
                    let mut r = 1i64;
                    while r <= max_r {
                        let (sx, sy) = (x + dx * r, y + dy * r);
                        if sx < 0 || sy < 0 || sx >= w || sy >= h {
                            break;
                        }
                        let t = (f.get(sx as u32, sy as u32) - h0) / (r as f32 * diag * mpp);
                        if t > best {
                            best = t;
                        }
                        r = if r < 4 { r + 1 } else { r * 2 };
                    }
                    // sin of the horizon angle: share of the hemisphere that is blocked.
                    occ += best / (1.0 + best * best).sqrt();
                }
                let open = (1.0 - occ / 8.0).clamp(0.0, 1.0);
                *o = (open.powf(1.5) * 255.0) as u8;
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn camera_ground_point_hits_the_centre() {
        let c = Camera::for_extent(1000.0);
        let (x, z) = c.ground_point(0.0, 0.0, 1.0).unwrap();
        assert!(
            (x - 500.0).abs() < 5.0 && (z - 500.0).abs() < 5.0,
            "{x} {z}"
        );
    }

    #[test]
    fn renders_a_non_blank_hillshaded_terrain_headless() {
        let Ok(gpu) = tir_hal::GpuBackend::new() else {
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
        let Ok(gpu) = tir_hal::GpuBackend::new() else {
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

    fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
        a.iter()
            .zip(b)
            .map(|(&x, &y)| (f64::from(x) - f64::from(y)).abs())
            .sum::<f64>()
            / a.len() as f64
    }

    #[test]
    fn textured_preview_matches_mean_colours_for_a_flat_texture_and_falls_back() {
        let Ok(gpu) = tir_hal::GpuBackend::new() else {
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
        let Ok(gpu) = tir_hal::GpuBackend::new() else {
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
        let Ok(gpu) = tir_hal::GpuBackend::new() else {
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
    fn the_mesh_grid_follows_the_field_up_to_2048() {
        assert_eq!(mesh_grid(4096, 4096), 2048);
        assert_eq!(mesh_grid(8192, 8192), 2048);
        assert_eq!(mesh_grid(2048, 2048), 2048);
        assert_eq!(mesh_grid(1024, 2048), 1024);
        assert_eq!(mesh_grid(4, 4), 16);
    }

    #[test]
    fn occlusion_is_worked_out_on_at_most_1024_cells_a_side() {
        let small = Field::new(1024, 1024, Extent::square(100.0));
        assert!(ao_source(&small).is_none());
        let mut big = Field::new(4096, 4096, Extent::square(100.0));
        big.data
            .iter_mut()
            .enumerate()
            .for_each(|(i, v)| *v = (i % 4) as f32);
        let a = ao_source(&big).unwrap();
        assert_eq!((a.w, a.h), (1024, 1024));
        assert!((a.get(3, 3) - 1.5).abs() < 1e-5);
        let odd = Field::new(3000, 3000, Extent::square(100.0));
        let o = ao_source(&odd).unwrap();
        assert!(o.w <= 1024 && o.w >= 750, "{}", o.w);
    }
}
