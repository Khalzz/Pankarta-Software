//! The sun's shadows - cascaded shadow maps: the scene's depth seen from the
//! sun, drawn before the frame plan (see App::render_shadow_pass), which
//! standard_template.wgsl compares every pixel against to know whether the
//! sun reaches it.
//!
//! One map can't be both sharp up close and reach far - so there are a few
//! (`Shadows::cascades`), each read within a sphere around the camera, the
//! nearest `Shadows::near` across, the last reaching `Shadows::distance`,
//! each the same number of times bigger than the one before. All
//! are the same resolution, so the small near one is sharp and the far ones
//! coarser, where a texel is smaller on screen anyway. A pixel reads the
//! smallest sphere it's in - by its distance from the camera, so where one
//! hands over to the next is a circle around the camera, whichever way it
//! looks and the sun shines - blending into the next toward its edge. Each
//! map is a box around its sphere, as the sun sees it.
//!
//! Casters holding still - they and their meshes, for a moment (STILL_AFTER) -
//! are drawn into a map of their
//! own per cascade, kept from frame to frame - drawn again only when what's in
//! it would change: one of them moves, stops or goes, the sun turns, one gets
//! another material or texture, or the box moves - not when a material's
//! values change, which don't change a shadow's shape. (A shader that moves
//! vertices could: what it's on always counts as moving.) That's put back into the map read (when
//! it changed, or something moving was drawn over it last frame) as the
//! first draw of a pass that starts cleared (see shadow_restore.wgsl - far
//! cheaper on a tile-based GPU than copying it and drawing over the copy),
//! and only what moves is drawn over it. So the boxes don't move with
//! every step of the camera: each moves in steps of a quarter of its size (and
//! is that much bigger, so the camera's surroundings are always in it) - and
//! always by whole texels of its map, or shadow edges would shimmer.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use nalgebra::{Matrix4, Orthographic3, Point3, Vector3, Vector4};

use crate::rendering::instance_management::InstanceRaw;
use crate::rendering::models::model::{ModelVertex, Vertex};
use crate::rendering::models::textures::Texture;

/// How every shadow looks - for every scene, until it's set again (see
/// Renderer::set_shadows). Whether a light casts any is its own (see
/// `Light::shadows`), and whether a node casts and gets them its model's
/// (see `Model::casts_shadows`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadows {
    /// Off: no shadows anywhere, whatever the lights say - and nothing spent
    /// on them.
    pub enabled: bool,
    /// How far from the camera (world units) shadows are drawn - they fade
    /// out toward it.
    pub distance: f32,
    /// How many shadow maps share that distance (1 to `MAX_CASCADES`) - more,
    /// a smaller step in sharpness from one to the next (see `near`).
    pub cascades: u32,
    /// How far from the camera (world units) the nearest, sharpest map
    /// reaches. The maps between it and the last (`distance`) are spread
    /// evenly - each the same number of times bigger than the one before:
    /// (distance / near) ^ (1 / (cascades - 1)). Where one hands over to
    /// the next, its texels get that many times bigger; around 3 (the
    /// default's) that's hard to see - much past 5, the next map's
    /// shadows show as visibly blurrier just past the circle. So a long
    /// `distance` with a small `near` (a cockpit's fine shadows, and a
    /// landscape's out to kilometers) wants more maps.
    pub near: f32,
    /// Each map's size, in texels each way - bigger, sharper (and more
    /// memory: 2048 is 32 MB a map - the one read, and the still casters').
    pub resolution: u32,
    /// How far either way their edges fade, in texels of the map - a smooth
    /// fade with no noise, from one of a few filters: under 0.5 hard (the
    /// texels' steps show), up to 1.5 about 1.5 texels, up to 2.5 about 2.4,
    /// past that about 3 (the most).
    pub softness: f32,
    /// The least a shadow's edge fades over either way, in meters, however
    /// fine the maps' texels - so close-up shadows (sharp maps) blend in
    /// smoothly instead of ending in a hard line. The wider of this and
    /// `softness` texels wins. Where it's more than 3 of a map's texels, the
    /// next, coarser map is read there instead (just as smooth, no slower).
    /// 0: `softness` alone.
    pub blur: f32,
    /// Whether shadows fall on see-through meshes (glTF alpha mode Blend -
    /// glass, flames), drawn in the "transparent" pass. They never cast any;
    /// off, they don't get darkened by others' either.
    pub on_transparent: bool,
    /// How the edges are faded - see `ShadowFilter`.
    pub filter: ShadowFilter,
}

/// How a shadow's edge fades (`Shadows::filter`) - over the same width
/// (`softness`, `blur`) and about as many reads either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShadowFilter {
    /// The same weighted grid of reads at every pixel: smooth, no noise -
    /// but where a map's texels are bigger than the screen's pixels, the
    /// texels' steps show along an edge, smoothed.
    #[default]
    Grid,
    /// Reads scattered over a disk, turned a different way at each pixel:
    /// the steps turn into fine grain instead - which TAA would smooth
    /// away, where there is one.
    Scattered,
}

impl Default for Shadows {
    fn default() -> Self {
        // 4 maps over 40 m: the nearest within ~1.5 m of the camera at
        // ~3.6 mm a texel, edges fading over ~1.5 texels either way (the
        // 3x3 filter, 4 reads - ~1 cm up close): smooth, crisp, and cheap.
        // Measured on the shadows example (M1 Pro, things moving and the
        // camera flying): about 1.2 ms of GPU a frame, where 2048 texels
        // and the 5x5 filter took about 4 ms and looked nearly the same -
        // 1536 texels is the step up in sharpness (~2.2 ms). Each map
        // 4 MB, 32 MB in all. Nothing past 40 m casts.
        Self { enabled: true, distance: 40.0, cascades: 4, near: 1.5, resolution: 1024, softness: 1.0, blur: 0.0, on_transparent: true, filter: ShadowFilter::Grid }
    }
}

/// The most shadow maps there can be - the light's uniform has room for
/// this many.
pub const MAX_CASCADES: usize = 6;

/// How many steps a cascade's box moves in across its size - see the module
/// doc.
const CACHE_STEPS: f32 = 4.0;

/// How far toward the sun (world units) past a box its map covers - so a
/// tall thing outside it, between the sun and the box, still shades what's
/// in it.
const CASTER_REACH: f32 = 200.0;

/// How far away from the sun (world units) past a box its map covers - so
/// the ground under a camera that's higher than the nearest box is half
/// tall is still in that sharp map, instead of the map ending a step or so
/// below the camera (where the shaders hand over to the next one).
const RECEIVER_REACH: f32 = 10.0;

/// Maps OpenGL's [-1, 1] NDC z-range to wgpu's [0, 1] - not reversed, unlike
/// the camera's (see projection::OPENGL_TO_WGPU_MATRIX): an orthographic
/// depth is spread evenly, so there's no precision to win back by reversing.
#[rustfmt::skip]
const OPENGL_TO_WGPU_DEPTH: Matrix4<f32> = Matrix4::new(
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 0.5, 0.5,
    0.0, 0.0, 0.0, 1.0,
);

/// A cascade's view from the sun, laid out like the camera's uniform
/// (CameraUniform) - the shadow pass binds it where the camera goes, so a
/// material's own vertex shader draws from the sun unchanged.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SunView {
    view_proj: [[f32; 4]; 4],
    view_position: [f32; 4],
    near: f32,
    far: f32,
    orthographic: f32,
    _padding: f32,
    forward: [f32; 4],
}

/// Every cascade's view from the sun, in one buffer, each at its own
/// offset (`stride` apart: a uniform binding's offset has to be a multiple of
/// the device's alignment) - written in one go each frame, not a write per
/// cascade.
struct SunViews {
    buffer: wgpu::Buffer,
    stride: u64,
}

/// One cascade's part of the shadow pass.
pub(crate) struct Cascade {
    /// Its layer of the maps read, drawn into.
    pub(crate) view: wgpu::TextureView,
    /// Its layer of the still casters' maps.
    pub(crate) still_view: wgpu::TextureView,
    /// Its view from the sun - its part of `SunViews` - bound as the camera.
    pub(crate) bind_group: wgpu::BindGroup,
    /// This frame's view-projection, and half its box's size.
    view_proj: Matrix4<f32>,
    half: f32,
    /// Where its box is, which way the sun shines - see `update`.
    pub(crate) placed: u64,
    /// What its still casters' map was last drawn for - see
    /// App::render_shadow_pass. None: never.
    pub(crate) still_drawn: Option<u64>,
    /// What its layer of the maps read holds just the still casters' map
    /// for, as `still_drawn` - so it isn't copied again while nothing moves.
    /// None: moving casters were drawn over it (or never copied).
    pub(crate) copied: Option<u64>,
}

impl Cascade {
    /// Whether anything in the sphere at `center` (camera-relative) of
    /// `radius` can fall in its box - across the box; along the sun, it
    /// reaches far enough to take anything.
    pub(crate) fn sees(&self, center: Vector3<f32>, radius: f32) -> bool {
        let at = self.view_proj * Vector4::new(center.x, center.y, center.z, 1.0);
        let reach = 1.0 + radius / self.half;
        at.x.abs() <= reach && at.y.abs() <= reach
    }
}

/// This frame's cascades, for the light's uniform (see
/// App::update_lighting).
pub struct CascadeFit {
    /// Each one's view-projection - unused ones left as they are.
    pub view_proj: [[[f32; 4]; 4]; MAX_CASCADES],
    /// Each one's texel, in world units.
    pub texel: [f32; MAX_CASCADES],
    /// How far from the camera each one is read (world units).
    pub radius: [f32; MAX_CASCADES],
}

pub struct ShadowRender {
    /// Every cascade's map, as layers of one texture - the whole of it is
    /// what the light binds (`map.view`, a 2D array).
    pub(crate) map: Texture,
    /// The still casters' maps, the same way - put back into `map` when it
    /// doesn't already hold just them (see `Cascade::copied`): the first
    /// draw of the pass, with `restore_pipeline` and `restore_bind_group`.
    pub(crate) still_map: wgpu::Texture,
    pub(crate) restore_pipeline: wgpu::RenderPipeline,
    pub(crate) restore_bind_group: wgpu::BindGroup,
    pub(crate) cascades: Vec<Cascade>,
    sun_views: SunViews,
    /// Each map's texels each way.
    resolution: u32,
    /// The camera's bind group layout - what each cascade's view is bound as.
    camera_layout: wgpu::BindGroupLayout,
    /// What most meshes cast with: depth only - and one whose texture cuts
    /// its shape out (alpha mode Mask) with what's see-through left out.
    pub(crate) depth_pipeline: wgpu::RenderPipeline,
    pub(crate) cutout_pipeline: wgpu::RenderPipeline,
    /// DebugViews::shadows - see `draw_debug`.
    debug_pipeline: wgpu::RenderPipeline,
    debug_layout: wgpu::BindGroupLayout,
    debug_bind_group: wgpu::BindGroup,
    /// Whether the shadow pass draws this frame - shadows on, a sun casting
    /// them, seen by a camera (see App::update_lighting).
    pub(crate) active: bool,
    /// The casters that held still this frame (which, where, what they're
    /// drawn with) - their maps are drawn again when it changes (see
    /// App::write_instance_buffers).
    pub(crate) still_casters: u64,
    /// Every drawn node's pose (position, rotation, scale), and every drawn
    /// model's meshes' places on it as one number, last frame - what tells a
    /// still caster from a moving one.
    pub(crate) poses: rustc_hash::FxHashMap<String, Held<[f32; 10]>>,
    pub(crate) meshes: HashMap<String, Held<u64>>,
}

/// How long something has to hold still to be drawn with the still casters.
/// More than a frame: what's moved by a fixed step holds still for the frames
/// between two steps, and every change of sides draws the still maps again.
const STILL_AFTER: Duration = Duration::from_millis(200);

/// A value, and since when it's been the same.
pub(crate) struct Held<T> {
    pub value: T,
    since: Instant,
}

impl<T: PartialEq> Held<T> {
    /// `value` this frame, after `last` the frame before.
    pub fn next(last: Option<&Self>, value: T, now: Instant) -> Self {
        let since = last.filter(|last| last.value == value).map_or(now, |last| last.since);
        Self { value, since }
    }

    /// `next`, in place.
    pub fn update(&mut self, value: T, now: Instant) {
        if self.value != value {
            self.value = value;
            self.since = now;
        }
    }

    pub fn is_still(&self, now: Instant) -> bool {
        now.duration_since(self.since) >= STILL_AFTER
    }
}

/// The most the slope bias pushes a face back - see create_shadow_pipeline.
const SHADOW_BIAS_CLAMP: f32 = 0.00005;

/// How far the slope bias pushes a face back, in texels of its own map along
/// its slope. Half a texel: what a texel's depth (taken at its centre) can be
/// off from the surface at any point in it. The rest is the reading shader's
/// (standard_template.wgsl's cascade_shadow): it lifts the point a texel's
/// slope toward the sun for the 2x2 texels each read blends, and compares
/// every read further out at the surface's own depth there.
///
/// It was 2 - so every surface was pushed 3 texels' slope in all, twice what
/// it needs. In a fine map that's well under a millimeter and didn't show; in
/// a coarse one (~2.5 mm texels, a cockpit at 2048 read past its first map)
/// it's a centimeter or two on a sloped face, the size of a cockpit's bezels,
/// rails and edges - their shadows smudged or went.
const SHADOW_SLOPE_TEXELS: f32 = 0.5;

/// A shadow pass pipeline: drawn with `layout` (the model pipelines'), from
/// `module`'s `vs_main`, and `fragment` if any (none: depth only). Both
/// sides of every face: a double-sided mesh casts like it's drawn, and a
/// single-sided one seen from behind by the sun (a plane's underside) still
/// casts. The slope bias pushes faces the sun sees edge-on back a little, so
/// they don't shadow themselves in stripes (the shader's own offsets do the
/// rest) - but never more than SHADOW_BIAS_CLAMP: unclamped, a face the sun
/// sees nearly edge-on (a box's side under a high sun) goes back so far it
/// stops casting, and light leaks in a bright band around the shadows of
/// what's close to the surface it falls on. `bias` is `shadow_bias`'s.
pub(crate) fn create_shadow_pipeline(device: &wgpu::Device, label: &str, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule, fragment: Option<&str>, bias: wgpu::DepthBiasState) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState { module, entry_point: Some("vs_main"), buffers: &[ModelVertex::desc(), InstanceRaw::desc()], compilation_options: Default::default() },
        fragment: fragment.map(|entry_point| wgpu::FragmentState { module, entry_point: Some(entry_point), targets: &[], compilation_options: Default::default() }),
        primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: Texture::DEPTH_FORMAT,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias,
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

/// The shadow pass's depth bias on a GPU that can (`can_clamp`) or can't
/// clamp it (wgpu's OpenGL backend - see docs/graphics_backend.md). Where it
/// can't, there's no slope bias at all: unclamped it leaks light (see
/// create_shadow_pipeline), so only the constant part stays.
pub(crate) fn shadow_bias(can_clamp: bool) -> wgpu::DepthBiasState {
    if can_clamp {
        // The clamp is in depth (0..1 across the map's box, which runs
        // CASTER_REACH and RECEIVER_REACH plus the box's own size along
        // the sun - 210 to ~610 m): about 1 to 3 cm.
        wgpu::DepthBiasState { constant: 1, slope_scale: SHADOW_SLOPE_TEXELS, clamp: SHADOW_BIAS_CLAMP }
    } else {
        wgpu::DepthBiasState { constant: 1, slope_scale: 0.0, clamp: 0.0 }
    }
}

/// Feeds `values`' exact bits to `hasher` - for telling whether a pose or a
/// direction changed at all. -0 as 0 (the same number, other bits).
pub(crate) fn hash_floats(values: &[f32], hasher: &mut impl Hasher) {
    for value in values {
        (value + 0.0).to_bits().hash(hasher);
    }
}

impl ShadowRender {
    /// `model_layout` is the model pipelines' (the mesh's texture, the
    /// camera, the mesh's transform, the light) - the shadow pass is bound
    /// the same way. `bias`: see `shadow_bias`.
    pub fn new(device: &wgpu::Device, settings: &Shadows, model_layout: &wgpu::PipelineLayout, camera_layout: &wgpu::BindGroupLayout, color_format: wgpu::TextureFormat, bias: wgpu::DepthBiasState) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow_depth"),
            source: wgpu::ShaderSource::Wgsl(crate::rendering::models::model::with_part_poses(include_str!("../../shaders/environment/shadow_depth.wgsl")).into()),
        });
        let depth_pipeline = create_shadow_pipeline(device, "shadow_depth", model_layout, &module, None, bias);
        let cutout_pipeline = create_shadow_pipeline(device, "shadow_cutout", model_layout, &module, Some("fs_cutout"), bias);

        let debug_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow_debug_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                // As unfilterable floats, not Depth - see shadow_maps.wgsl.
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false },
                count: None,
            }],
        });
        let debug_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow_maps_debug"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../../shaders/debug/shadow_maps.wgsl").into()),
        });
        let debug_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow_debug_pipeline_layout"),
            bind_group_layouts: &[&debug_layout],
            push_constant_ranges: &[],
        });
        let debug_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow_debug"),
            layout: Some(&debug_pipeline_layout),
            vertex: wgpu::VertexState { module: &debug_module, entry_point: Some("vs_main"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &debug_module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState { format: color_format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // Writes the still map's depth back - over everything, whatever was
        // there (the pass starts cleared).
        let restore_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow_restore"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../../shaders/environment/shadow_restore.wgsl").into()),
        });
        let restore_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow_restore"),
            layout: Some(&debug_pipeline_layout),
            vertex: wgpu::VertexState { module: &restore_module, entry_point: Some("vs_main"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &restore_module, entry_point: Some("fs_main"), targets: &[], compilation_options: Default::default() }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: Texture::DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let (resolution, count) = Self::size_of(settings);
        let (map, still_map, cascades, sun_views) = Self::create_maps(device, camera_layout, resolution, count);
        let debug_bind_group = Self::create_debug_bind_group(device, &debug_layout, &map.view);
        let restore_bind_group = Self::create_debug_bind_group(device, &debug_layout, &Self::array_view(&still_map));
        Self {
            map,
            still_map,
            restore_pipeline,
            restore_bind_group,
            cascades,
            sun_views,
            resolution,
            camera_layout: camera_layout.clone(),
            depth_pipeline,
            cutout_pipeline,
            debug_pipeline,
            debug_layout,
            debug_bind_group,
            active: false,
            still_casters: 0,
            meshes: HashMap::new(),
            poses: Default::default(),
        }
    }

    /// `settings`' resolution and cascade count, kept to what can be made.
    fn size_of(settings: &Shadows) -> (u32, u32) {
        (settings.resolution.max(1), settings.cascades.clamp(1, MAX_CASCADES as u32))
    }

    /// The maps read and the still casters' - `count` layers each,
    /// `resolution` texels each way - the first with a comparison sampler
    /// (filtered, so every lookup already blends the 4 texels around it),
    /// and each cascade's layers and view from the sun.
    fn create_maps(device: &wgpu::Device, camera_layout: &wgpu::BindGroupLayout, resolution: u32, count: u32) -> (Texture, wgpu::Texture, Vec<Cascade>, SunViews) {
        let maps = |label, usage| device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: resolution, height: resolution, depth_or_array_layers: count },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Texture::DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
            view_formats: &[],
        });
        let texture = maps("shadow_maps", wgpu::TextureUsages::TEXTURE_BINDING);
        let still_map = maps("still_shadow_maps", wgpu::TextureUsages::TEXTURE_BINDING);
        let view = Self::array_view(&texture);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let layer = |texture: &wgpu::Texture, layer| texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let size = std::mem::size_of::<SunView>() as u64;
        let alignment = device.limits().min_uniform_buffer_offset_alignment as u64;
        let stride = size.div_ceil(alignment) * alignment;
        // Written before it's first read (see `update`).
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow_sun_views"),
            size: stride * count as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cascades = (0..count).map(|index| {
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shadow_sun_view"),
                layout: camera_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &buffer, offset: stride * index as u64, size: wgpu::BufferSize::new(size) }),
                }],
            });
            Cascade { view: layer(&texture, index), still_view: layer(&still_map, index), bind_group, view_proj: Matrix4::identity(), half: 1.0, placed: 0, still_drawn: None, copied: None }
        }).collect();
        (Texture { texture, view, sampler }, still_map, cascades, SunViews { buffer, stride })
    }

    /// Every layer of `maps`, as the 2D array the shaders read - an array
    /// even with one layer.
    fn array_view(maps: &wgpu::Texture) -> wgpu::TextureView {
        maps.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
    }

    /// Binds `maps` (a 2D array of depth) for the debug view or putting the
    /// still map back.
    fn create_debug_bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, maps: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow_maps_bind_group"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(maps) }],
        })
    }

    pub fn resolution(&self) -> u32 {
        self.resolution
    }

    /// Whether `settings` needs other maps than these (another resolution or
    /// cascade count) - see `resize`.
    pub fn needs_resize(&self, settings: &Shadows) -> bool {
        Self::size_of(settings) != (self.resolution, self.cascades.len() as u32)
    }

    /// New maps for `settings` - the light's bind group holds the old ones,
    /// so it has to be built again too (see Renderer::set_shadows).
    pub fn resize(&mut self, device: &wgpu::Device, settings: &Shadows) {
        let (resolution, count) = Self::size_of(settings);
        (self.map, self.still_map, self.cascades, self.sun_views) = Self::create_maps(device, &self.camera_layout, resolution, count);
        self.debug_bind_group = Self::create_debug_bind_group(device, &self.debug_layout, &self.map.view);
        self.restore_bind_group = Self::create_debug_bind_group(device, &self.debug_layout, &Self::array_view(&self.still_map));
        self.resolution = resolution;
    }

    /// Places every cascade's box for this frame - shining along `toward_sun`
    /// negated, around the camera at `camera_position` (the world's; what
    /// the maps hold is camera-relative, like everything drawn) - and writes
    /// its view from the sun for the shadow pass. Returned for the light's
    /// uniform.
    pub fn update(&mut self, queue: &wgpu::Queue, toward_sun: Vector3<f32>, camera_position: Vector3<f32>, settings: &Shadows) -> CascadeFit {
        let shining = -toward_sun;
        // Any up that isn't the way it shines.
        let up = if shining.y.abs() > 0.99 { Vector3::z() } else { Vector3::y() };
        let origin = Point3::origin();
        let view = Matrix4::look_at_rh(&origin, &(origin + shining), &up);
        // The camera in the sun's view - x, y across the map, z along the sun.
        let across = view.transform_vector(&camera_position);

        // Every cascade's SunView, at its offset - one write for them all.
        let mut views = vec![0u8; self.sun_views.stride as usize * self.cascades.len()];
        let mut fit = CascadeFit { view_proj: [[[0.0; 4]; 4]; MAX_CASCADES], texel: [0.0; MAX_CASCADES], radius: [0.0; MAX_CASCADES] };
        let last = self.cascades.len() - 1;
        let resolution = self.resolution;
        let distance = settings.distance.max(0.01);
        let near = settings.near.clamp(0.01, distance);
        // How many times bigger each sphere is than the one before.
        let growth = if last == 0 { 1.0 } else { (distance / near).powf(1.0 / last as f32) };
        for (index, cascade) in self.cascades.iter_mut().enumerate() {
            // Each sphere `growth` times the one before - the first `near`,
            // the last `distance` - in a box a step bigger, so the sphere is
            // in it wherever the camera is within a step.
            let reach = distance / growth.powi((last - index) as i32);
            let half = reach * (1.0 + 1.0 / CACHE_STEPS);
            let texel = 2.0 * half / resolution as f32;
            // A step is a whole number of texels.
            let step = ((reach / CACHE_STEPS) / texel).round().max(1.0) * texel;
            // The box's centre: the step nearest the camera, in the sun's
            // view - less where the camera is, to be camera-relative.
            let grid = across.map(|along| (along / step).round());
            let centre = grid * step - across;
            // Looking down -z: from CASTER_REACH past the box toward the
            // sun to RECEIVER_REACH past its far side.
            let projection = Orthographic3::new(centre.x - half, centre.x + half, centre.y - half, centre.y + half, -(centre.z + half + CASTER_REACH), half + RECEIVER_REACH - centre.z);
            let view_proj = OPENGL_TO_WGPU_DEPTH * projection.to_homogeneous() * view;
            let raw: [[f32; 4]; 4] = view_proj.into();
            // The sun looks down its view's -z.
            let forward = -Vector3::new(view[(2, 0)], view[(2, 1)], view[(2, 2)]);
            let sun_view = SunView { view_proj: raw, view_position: [0.0, 0.0, 0.0, 1.0], near: 0.0, far: 1.0, orthographic: 1.0, _padding: 0.0, forward: [forward.x, forward.y, forward.z, 0.0] };
            let offset = self.sun_views.stride as usize * index;
            views[offset..offset + std::mem::size_of::<SunView>()].copy_from_slice(bytemuck::bytes_of(&sun_view));

            let mut hasher = DefaultHasher::new();
            hash_floats(&[grid.x, grid.y, grid.z, step, half], &mut hasher);
            hash_floats(toward_sun.as_slice(), &mut hasher);
            cascade.placed = hasher.finish();
            cascade.view_proj = view_proj;
            cascade.half = half;
            fit.view_proj[index] = raw;
            fit.texel[index] = texel;
            fit.radius[index] = reach;
        }
        queue.write_buffer(&self.sun_views.buffer, 0, &views);
        fit
    }

    /// Draws `DebugViews::shadows` over `view` (`size` pixels): every
    /// cascade's map, nearest first, in a row of squares along the bottom
    /// left.
    pub(crate) fn draw_debug(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, size: [u32; 2]) {
        let side = (size[1] / 4).min(size[0] / self.cascades.len() as u32).max(1) as f32;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Shadow maps debug"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        render_pass.set_pipeline(&self.debug_pipeline);
        render_pass.set_bind_group(0, &self.debug_bind_group, &[]);
        for index in 0..self.cascades.len() as u32 {
            render_pass.set_viewport(index as f32 * side, size[1] as f32 - side, side, side, 0.0, 1.0);
            render_pass.draw(0..3, index..index + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caster_moved_by_a_fixed_step_is_never_still_between_steps() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut held = Held::next(None, 0, start);
        for ms in (0..1000).step_by(3) {
            held = Held::next(Some(&held), ms / 16, at(ms));
            assert!(!held.is_still(at(ms)));
        }
        held = Held::next(Some(&held), 999, at(1000));
        held = Held::next(Some(&held), 999, at(1100));
        assert!(!held.is_still(at(1100)));
        held = Held::next(Some(&held), 999, at(1200));
        assert!(held.is_still(at(1200)));
    }
}
