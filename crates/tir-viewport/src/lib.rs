//! Terrain viewport: a GPU-displaced grid lit by a hillshade, with slope/mask overlays, a water
//! plane, contour lines and a top-down 2D mode (PRD FR-V1, FR-V2). Renders into any texture view,
//! so the same code drives the egui viewport and the headless screenshot test.

use bytemuck::{Pod, Zeroable};
use glam::camera::rh::{proj::directx as proj, view};
use glam::{Mat4, Vec3};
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
        let bind_group = make_bind_group(
            device,
            &bind_layout,
            &uniforms,
            &height_tex,
            &colour_tex,
            &mask_tex,
            &ao_tex,
            &water_tex,
            &sampler,
            &colour_sampler,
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
        self.grid_n = height.w.min(height.h).clamp(16, 1024);
        self.has_colour = colour.is_some();
        self.has_mask = mask.is_some();
        if let Some(c) = colour {
            self.colour_tex = make_tex(device, c.w, c.h, wgpu::TextureFormat::Rgba8Unorm);
            let bytes: Vec<u8> = c
                .data
                .iter()
                .flat_map(|p| {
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
        let ao = horizon_ao(height);
        self.ao_tex = make_tex(device, height.w, height.h, wgpu::TextureFormat::R8Unorm);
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
                bytes_per_row: Some(height.w),
                rows_per_image: Some(height.h),
            },
            wgpu::Extent3d {
                width: height.w,
                height: height.h,
                depth_or_array_layers: 1,
            },
        );
        self.bind_group = make_bind_group(
            device,
            &self.bind_layout,
            &self.uniforms,
            &self.height_tex,
            &self.colour_tex,
            &self.mask_tex,
            &self.ao_tex,
            &self.water_tex,
            &self.sampler,
            &self.colour_sampler,
        );
        self.field = Some(height.clone());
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
        if settings.water_level_m.is_finite() || self.has_water {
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

#[allow(clippy::too_many_arguments)]
fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    height: &wgpu::Texture,
    colour: &wgpu::Texture,
    mask: &wgpu::Texture,
    ao: &wgpu::Texture,
    water: &wgpu::Texture,
    sampler: &wgpu::Sampler,
    colour_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(
                    &height.create_view(&Default::default()),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(
                    &colour.create_view(&Default::default()),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(
                    &mask.create_view(&Default::default()),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(colour_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&ao.create_view(&Default::default())),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(
                    &water.create_view(&Default::default()),
                ),
            },
        ],
    })
}

/// Horizon-based ambient occlusion of a height field (Timonen 2013 style): for 8 azimuths,
/// the maximum elevation angle to the terrain along the ray, sampled at doubling strides.
/// Returns one byte per cell, 255 = fully open.
pub fn horizon_ao(f: &Field) -> Vec<u8> {
    use rayon::prelude::*;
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
}
