//! `Ui` (`app.ui`): the UI system's state - the engine's own UI, the GPU
//! buffers and text renderers, the blur bindings and the UI's scale.

use std::collections::HashMap;

use crate::core::app::Size;

use glyphon::{Cache, SwashCache, TextAtlas, TextRenderer};
use wgpu::{util::DeviceExt, BindGroup, BindGroupLayout, BindGroupLayoutDescriptor, Buffer, Device, Queue, SurfaceConfiguration};

use crate::core::texture::Texture;
use crate::core::frame::blur::BlurRender;
use crate::ui::render::vertex::ImageVertex;
use crate::ui::layer::UiLayer;
use crate::ui::widgets::toast::Toasts;


use crate::ui::render::batch::UiRendering;
use crate::ui::render::text::TextRendering;

/// One batched draw call built from UiRendering::image_quads for a single frame -
/// rebuilt each time prepare_ui_content runs, consumed by render_ui_pass. Its
/// quads are a stretch of `Ui::image_vertex_buffer`/`image_index_buffer`,
/// which every image shares.
pub struct ImageDraw {
    pub path: String,
    /// Its material's key - see UiRendering::materials.
    pub material: String,
    /// Its indices in `Ui::image_index_buffer` - counted from its first
    /// vertex, `base_vertex`.
    pub indices: std::ops::Range<u32>,
    pub base_vertex: i32,
    /// Drawn before the pass's boxes (see `UiNode::behind_boxes`), not after.
    pub behind: bool,
}


/// # Ui - `app.ui`
/// The system that lays out, draws and routes input for every `UiLayer` in
/// the active scene (a game's UI is a node with that property - see
/// `UiLayer`), plus the engine's own UI (toasts, a
/// dropdown's open list), which it keeps itself. Holds:
///     - **ui_rendering**: values to render the UI with, like the vertex and index buffers and which material each run of quads is drawn with (Ui shaders - see engine::core::shader_library)
///     - **text**: what text is drawn with - the glyph atlas and renderers
///     - the UI's global settings: `scaling`, `scale`, `debug_bounds`, `toasts`

pub struct Ui {
    /// The engine's own layers (a dropdown's open list, toasts), by key -
    /// drawn and clicked with the scene's, by z index (see `LIST_Z`,
    /// `TOAST_Z`). A game's are in its scene's nodes.
    pub(crate) layers: Vec<(String, UiLayer)>,
    pub ui_rendering: UiRendering,
    pub text: TextRendering,
    /// Paints every layer again next frame, whether it changed or not.
    pub has_changed: bool,
    /// The last layer painting's number (see `LayerBatch::version`).
    pub(crate) paintings: u64,
    /// Which paintings are on the GPU now, bottom to top, and the layer
    /// the on-top pass starts at - the same next frame, nothing is sent.
    pub(crate) drawn: Vec<u64>,
    pub(crate) drawn_split: usize,
    // Lets the UI shader sample BlurRender's sharp scene_color texture directly
    // for any node with background_blur set (see UiNode::set_background_blur) -
    // rebuilt (texture view + screen_size contents both change) on resize, see
    // Ui::resize_blur_binding.
    blur_bind_group_layout: BindGroupLayout,
    pub(crate) blur_bind_group: BindGroup,
    // The same, sampling BlurRender::backdrop (the frame with the HUD already
    // drawn) - what the on-top pass blurs, so a modal's blurred backdrop
    // shows the HUD behind it instead of painting over it with the world.
    pub(crate) blur_bind_group_on_top: BindGroup,
    screen_size_buffer: Buffer,
    // This frame's image draw calls - the images themselves are in
    // app.assets (see ImageCache::get), by path.
    pub image_draws: Vec<ImageDraw>,
    // Every image draw's quads, one after another - kept from frame to
    // frame and only made bigger when they don't fit (see grow_buffer).
    pub(crate) image_vertex_buffer: Buffer,
    pub(crate) image_index_buffer: Buffer,
    // Draws an outline at every node's rect, over each layer, so layout bugs
    // (like a hover hit-test not lining up with what's drawn) can be seen.
    pub debug_bounds: bool,
    /// The toasts showing now, and where they stack - see widgets::toast.
    pub toasts: Toasts,
    /// How the UI follows the window's size - see `UiScaling`.
    pub scaling: UiScaling,
    /// An extra size multiplier over `scaling` - a "UI size" setting (1.0:
    /// as designed).
    pub scale: f32,
    /// The scale in use - `scaling` for the window's size, times `scale` -
    /// and the room the UI lays out in (the window's size divided by it).
    /// Kept up by App each frame; see `scale_factor`/`size`.
    applied_scale: f32,
    size: (f32, f32),
}

/// How the UI follows the window's size. Everything the UI places and sizes
/// - positions, sizes, padding, text, borders, corners, blur - is in UI
/// units; this says how many screen points one is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiScaling {
    /// One unit is one point, whatever the window's size - a smaller window
    /// shows the same UI in less room.
    Fixed,
    /// The UI is designed for a window `reference_height` tall and scaled to
    /// the real one, so it always covers the same share of the window - at
    /// half the height (a smaller window, or a lower fullscreen resolution)
    /// it's drawn at half the size.
    WithWindow { reference_height: f32 },
}

impl Default for UiScaling {
    /// Designed for 1080p.
    fn default() -> Self {
        UiScaling::WithWindow { reference_height: 1080.0 }
    }
}

impl Ui {
    /// Where a dropdown's open list stacks: over every scene layer.
    pub(crate) const LIST_Z: i32 = i32::MAX - 1;
    /// Where toasts stack: over everything, a dropdown's list included.
    pub(crate) const TOAST_Z: i32 = i32::MAX;

    /// Whether a dropdown's list is open - while it is, a click is the
    /// list's, not the world's under it (a game reading the mouse itself
    /// should leave it alone).
    pub fn dropdown_open(&self) -> bool {
        self.layers.iter().any(|(key, _)| key.starts_with("__dropdown"))
    }

    /// The UI's own shaders: the toasts' icons and the dropdowns' chevron.
    pub(crate) fn add_shaders(shaders: &mut crate::core::shader_library::ShaderLibrary) {
        crate::ui::widgets::toast::add_icon_shaders(shaders);
        crate::ui::widgets::dropdown::add_icon_shaders(shaders);
    }

    /// How many screen points one UI unit is now - see `UiScaling`.
    pub fn scale_factor(&self) -> f32 {
        self.applied_scale
    }

    /// The room the UI lays out in, in UI units - the window's size divided
    /// by `scale_factor`. What every `UiLayer` is sized and placed against.
    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    /// `size` as a `Size` (UI units, rounded, at least 1) - what its layout
    /// pass turns positions into screen space with.
    pub fn layout_size(&self) -> Size {
        let (width, height) = self.size;
        Size { width: width.round().max(1.0) as u32, height: height.round().max(1.0) as u32 }
    }

    /// Lays the engine's own UI out again in the UI's current room (see
    /// `size`) - after a resize or a change of scale. Scene layers notice the
    /// new room on their own (see `UiLayer::lay_out`).
    pub(crate) fn relayout(&mut self) {
        for (_, layer) in &mut self.layers {
            layer.relayout();
        }
        self.has_changed = true;
    }

    /// Works out the scale for a window `width` x `height` points - true if
    /// it changed, and the UI has to be laid out again (see `relayout`).
    pub(crate) fn update_scale(&mut self, width: u32, height: u32) -> bool {
        let fitted = match self.scaling {
            UiScaling::Fixed => 1.0,
            UiScaling::WithWindow { reference_height } => height as f32 / reference_height.max(1.0),
        };
        let scale = (fitted * self.scale).max(0.05);
        let size = (width as f32 / scale, height as f32 / scale);
        let changed = scale != self.applied_scale || size != self.size;
        self.applied_scale = scale;
        self.size = size;
        self.ui_rendering.ui_scale = scale;
        changed
    }

    /// The UI's own bind group for its boxes (group 2 of a Ui shader - see
    /// ui_template.wgsl): the sharp scene, its blur levels (an array - see
    /// BlurRender), the screen size - so a box can be frosted glass (see
    /// UiNode::set_background_blur).
    pub fn box_bind_group_layout(device: &Device) -> BindGroupLayout {
        device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("ui_blur_bind_group_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        })
    }

    /// `box_layout`: what its boxes' bind groups are made with -
    /// ShaderLibrary::overlay_layout(Overlay::UiBox); its images' are
    /// app.assets' (see ImageCache::get). They're drawn with Ui shaders (see
    /// engine::core::shader_library) - engine/ui unless a node says
    /// otherwise (UiNode::set_material).
    #[allow(clippy::too_many_arguments)]
    pub fn new(device: &Device, queue: &Queue, config: &SurfaceConfiguration, blur: &BlurRender, box_layout: &BindGroupLayout) -> Self {
        let text_cache = SwashCache::new();
        let cache = Cache::new(device);
        let mut viewport = glyphon::Viewport::new(device, &cache);
        viewport.update(queue, glyphon::Resolution { width: config.width, height: config.height });
        let mut text_atlas = TextAtlas::new(&device, queue, &cache, config.format);
        let text_renderer: TextRenderer = TextRenderer::new(
            &mut text_atlas,
            &device,
            wgpu::MultisampleState::default(),
            None,
        );
        let text_renderer_on_top: TextRenderer = TextRenderer::new(
            &mut text_atlas,
            &device,
            wgpu::MultisampleState::default(),
            None,
        );

        let blur_bind_group_layout = box_layout.clone();
        let screen_size_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ui_screen_size_buffer"),
            contents: bytemuck::cast_slice(&[config.width as f32, config.height as f32, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let blur_bind_group = Self::build_blur_bind_group(device, &blur_bind_group_layout, &blur.scene_color, blur, &screen_size_buffer);
        let blur_bind_group_on_top = Self::build_blur_bind_group(device, &blur_bind_group_layout, &blur.backdrop, blur, &screen_size_buffer);

        let ui_rendering = UiRendering {
            vertex_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 5000,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            index_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 5000,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            vertices: Vec::new(),
            indices: Vec::new(),
            num_vertices: 0,
            num_indices: 0,
            main_index_count: 0,
            image_quads: HashMap::new(),
            runs: Vec::new(),
            materials: Vec::new(),
            material_ids: Vec::new(),
            hover_cursor: None,
            uses_blur: false,
            main_uses_blur: false,
            text_input_focused: false,
            ui_scale: 1.0,
        };

        Self {
            text: TextRendering {
                text_renderer,
                text_renderer_on_top,
                text_cache,
                text_atlas,
                viewport,
                _cache: cache,
                prepared: [None; 2],
            },
            ui_rendering,
            layers: Vec::new(),
            has_changed: true,
            paintings: 0,
            drawn: Vec::new(),
            drawn_split: 0,
            blur_bind_group_layout,
            blur_bind_group,
            blur_bind_group_on_top,
            screen_size_buffer,
            image_draws: Vec::new(),
            image_vertex_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("UI image vertices"),
                size: 4096,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            image_index_buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("UI image indices"),
                size: 4096,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            debug_bounds: false,
            toasts: Toasts::default(),
            scaling: UiScaling::default(),
            scale: 1.0,
            // Until App's first update_scale (see App::run).
            applied_scale: 1.0,
            size: (config.width as f32, config.height as f32),
        }
    }

    /// `sharp`: what's behind, unblurred - the scene, or the backdrop.
    fn build_blur_bind_group(device: &Device, layout: &BindGroupLayout, sharp: &Texture, blur: &BlurRender, screen_size_buffer: &Buffer) -> BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui_blur_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&sharp.view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sharp.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&blur.levels_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&blur.sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: screen_size_buffer.as_entire_binding() },
            ],
        })
    }

    // Called from App::resize, after Frame::resize has already rebuilt
    // BlurRender's textures at the new resolution - their view identities change
    // on every resize (BlurRender::resize fully recreates them), so the bind
    // group has to be rebuilt to point at them; screen_size has to be rewritten
    // too, since ui_template.wgsl uses it both to turn a fragment's pixel
    // position into a UV for sampling scene_color/blurred, and to convert a
    // node's background_blur pixel radius into that same UV space.
    pub fn resize_blur_binding(&mut self, device: &Device, queue: &Queue, blur: &BlurRender, width: u32, height: u32) {
        queue.write_buffer(&self.screen_size_buffer, 0, bytemuck::cast_slice(&[width as f32, height as f32, 0.0, 0.0]));
        self.text.viewport.update(queue, glyphon::Resolution { width, height });
        self.blur_bind_group = Self::build_blur_bind_group(device, &self.blur_bind_group_layout, &blur.scene_color, blur, &self.screen_size_buffer);
        self.blur_bind_group_on_top = Self::build_blur_bind_group(device, &self.blur_bind_group_layout, &blur.backdrop, blur, &self.screen_size_buffer);
    }

    /// Every image path the engine's own UI draws - for app.assets to keep
    /// with the scene's (see `SceneManager::apply_open`).
    pub(crate) fn image_paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for (_, layer) in &self.layers {
            layer.root.collect_image_paths(&mut paths);
        }
        paths
    }

    // Rebuilds the batched image draw calls from UiRendering::image_quads -
    // one draw per distinct image path (and material), however many nodes share
    // it, all written into the two shared image buffers. Called from
    // App::prepare_ui_content when what's drawn changed.
    pub fn build_image_draws(&mut self, device: &Device, queue: &Queue) {
        self.image_draws.clear();
        let mut all_vertices: Vec<ImageVertex> = Vec::new();
        let mut all_indices: Vec<u16> = Vec::new();

        for ((material, path, behind), vertices) in &self.ui_rendering.image_quads {
            let material = &self.ui_rendering.materials[*material as usize].0;
            let first_index = all_indices.len() as u32;
            let quad_count = (vertices.len() / 4) as u32;
            for quad in 0..quad_count {
                let base = (quad * 4) as u16;
                all_indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
            self.image_draws.push(ImageDraw {
                path: path.clone(),
                material: material.clone(),
                indices: first_index..all_indices.len() as u32,
                base_vertex: all_vertices.len() as i32,
                behind: *behind,
            });
            all_vertices.extend_from_slice(vertices);
        }
        if all_indices.is_empty() {
            return;
        }

        let vertex_bytes: &[u8] = bytemuck::cast_slice(&all_vertices);
        crate::core::gpu::grow_buffer(&mut self.image_vertex_buffer, device, vertex_bytes.len() as u64, wgpu::BufferUsages::VERTEX);
        queue.write_buffer(&self.image_vertex_buffer, 0, vertex_bytes);
        // 6 indices of 2 bytes a quad - always a multiple of the 4 bytes
        // write_buffer needs.
        let index_bytes: &[u8] = bytemuck::cast_slice(&all_indices);
        crate::core::gpu::grow_buffer(&mut self.image_index_buffer, device, index_bytes.len() as u64, wgpu::BufferUsages::INDEX);
        queue.write_buffer(&self.image_index_buffer, 0, index_bytes);
    }

    /// Adds one of the engine's own layers under `key`, replacing one
    /// already there.
    pub(crate) fn add_layer(&mut self, key: impl Into<String>, layer: UiLayer) {
        let key = key.into();
        self.remove_layer(&key);
        self.layers.push((key, layer));
    }

    pub(crate) fn remove_layer(&mut self, key: &str) {
        self.layers.retain(|(layer_key, _)| layer_key != key);
    }

    pub(crate) fn layer_mut(&mut self, key: &str) -> Option<&mut UiLayer> {
        self.layers.iter_mut().find(|(layer_key, _)| layer_key == key).map(|(_, layer)| layer)
    }
}

