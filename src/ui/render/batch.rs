//! The UI's boxes: each layer's own (`LayerBatch`, kept until the layer
//! changes), and all of them together, in drawing order, as they're on the
//! GPU (`UiRendering`).

use std::collections::HashMap;

use wgpu::{Buffer, Device};

use crate::rendering::shader_library::UI;
use crate::scene_manager::node::properties::Material;
use crate::app::Size;
use crate::rendering::vertex::{ImageVertex, VertexUi};
use crate::window::CursorIcon;


/// One layer's boxes, images and blur, as `UiNode::paint` last drew them -
/// drawn again only when something in the layer changed (see
/// `UiLayer::update`). Indices count from the layer's own first vertex.
#[derive(Default)]
pub(crate) struct LayerBatch {
    pub(crate) vertices: Vec<VertexUi>,
    pub(crate) indices: Vec<u16>,
    /// Where each material's boxes start in `indices` - see `UiRendering::runs`.
    pub(crate) runs: Vec<(u32, String)>,
    pub(crate) materials: HashMap<String, Material>,
    pub(crate) image_quads: HashMap<(String, String), Vec<ImageVertex>>,
    pub(crate) uses_blur: bool,
    /// Which painting this is - a new number each time it's painted, so the
    /// UI can tell whether what's on the GPU is still every layer's latest.
    /// 0: never painted.
    pub(crate) version: u64,
    /// What it was painted for: the layout size, the scale to real pixels
    /// and the debug outlines - any of them different, it's painted again.
    pub(crate) painted_for: Option<(Size, u32, bool)>,
}

impl LayerBatch {
    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.runs.clear();
        self.materials.clear();
        self.image_quads.clear();
        self.uses_blur = false;
    }

    /// The number the next box's first vertex gets.
    pub(crate) fn next_vertex(&self) -> u16 {
        self.vertices.len() as u16
    }

    /// The material key for a node's `material` - its shader, or (with values
    /// of its own) the shader and those, so nodes setting the same ones share
    /// it. None: engine/ui. Kept in `materials`.
    pub(crate) fn material_key(&mut self, material: Option<&Material>) -> String {
        let material = material.cloned().unwrap_or_else(|| Material::shader(UI));
        let key = if material.params.is_empty() { material.shader.clone() } else { format!("{}@ui{:?}", material.shader, material.params) };
        self.materials.entry(key.clone()).or_insert(material);
        key
    }

    /// Adds a box (`UiNode::compute_quad`'s vertices and indices), drawn with
    /// `material`.
    pub(crate) fn push_box(&mut self, material: Option<&Material>, (vertices, indices): (Vec<VertexUi>, Vec<u16>)) {
        let key = self.material_key(material);
        let start = self.indices.len() as u32;
        match self.runs.last() {
            Some((_, last)) if *last == key => {}
            // Nothing drawn with the last one - it's replaced.
            Some((last_start, _)) if *last_start == start => self.runs.last_mut().expect("just matched").1 = key,
            _ => self.runs.push((start, key)),
        }
        self.vertices.extend_from_slice(&vertices);
        self.indices.extend_from_slice(&indices);
    }
}

pub struct UiRendering {
    pub vertex_buffer: Buffer,
    pub index_buffer: Buffer,
    pub vertices: Vec<VertexUi>,
    pub indices: Vec<u16>,
    pub num_vertices: u16,
    pub num_indices: u32,
    // Where on-top pass's quads start within indices/vertices (everything
    // before this index is the main pass, everything from here on is the
    // on-top pass) - see `compose` (the only writer) and
    // App::render_ui_pass (the only reader, which draws the two ranges as
    // separate draw_indexed calls so the on-top quads - and, more importantly,
    // the on-top *text*, a wholly separate draw pass - land above the main
    // pass's instead of every node's text piling into one shared final pass
    // with no z-order relative to any quad drawn after it).
    pub main_index_count: u32,
    // Image quads, keyed by material and image path - every node drawing
    // the same image with the same material shares one draw call (see
    // Ui::build_image_draws).
    pub image_quads: HashMap<(String, String), Vec<ImageVertex>>,
    /// Where each material's quads start in `indices` - a run lasts until the
    /// next one (or the end). Drawn one draw call per run.
    pub runs: Vec<(u32, String)>,
    /// Every material the quads use, by key - see `LayerBatch::material_key`.
    pub materials: HashMap<String, Material>,
    /// The cursor asked for by the topmost node under the mouse this frame
    /// (see `UiNode::set_cursor`) - None: no node there asks for one.
    pub hover_cursor: Option<CursorIcon>,
    /// Whether the on-top pass has a node with `background_blur` - the blur
    /// only runs when something uses it.
    pub uses_blur: bool,
    /// Whether the main layer has a blurred node.
    pub main_uses_blur: bool,
    /// Whether a text input (see widgets::text_input) is being typed into -
    /// a game should ignore its own keyboard controls while it is.
    pub text_input_focused: bool,
    /// Screen points per UI unit - see Ui::scale_factor. Kept here too so the
    /// layout pass can turn the mouse into UI units (see `mouse`).
    pub(crate) ui_scale: f32,
}

impl UiRendering {
    /// The mouse, in UI units - where the UI's hit-tests compare it.
    pub(crate) fn mouse(&self, input: &crate::input::input::Input) -> (f32, f32) {
        let scale = self.ui_scale.max(0.0001);
        (input.mouse_x() as f32 / scale, input.mouse_y() as f32 / scale)
    }
}

impl UiRendering {
    /// Puts every visible layer's batch together, bottom to top - the main
    /// pass up to layer `split`, the on-top pass from it.
    pub(crate) fn compose<'a>(&mut self, batches: impl Iterator<Item = &'a LayerBatch>, split: usize) {
        self.vertices.clear();
        self.indices.clear();
        self.runs.clear();
        self.materials.clear();
        self.image_quads.clear();
        self.uses_blur = false;
        self.main_uses_blur = false;
        let mut split_at = None;
        for (index, batch) in batches.enumerate() {
            if index == split {
                split_at = Some(self.indices.len() as u32);
                self.main_uses_blur = std::mem::take(&mut self.uses_blur);
            }
            let base = self.vertices.len() as u16;
            let start = self.indices.len() as u32;
            self.vertices.extend_from_slice(&batch.vertices);
            self.indices.extend(batch.indices.iter().map(|index| index + base));
            self.runs.extend(batch.runs.iter().map(|(at, key)| (start + at, key.clone())));
            for (key, material) in &batch.materials {
                self.materials.entry(key.clone()).or_insert_with(|| material.clone());
            }
            for (key, quads) in &batch.image_quads {
                self.image_quads.entry(key.clone()).or_default().extend_from_slice(quads);
            }
            self.uses_blur |= batch.uses_blur;
        }
        if split_at.is_none() {
            self.main_uses_blur = std::mem::take(&mut self.uses_blur);
        }
        self.num_vertices = self.vertices.len() as u16;
        self.num_indices = self.indices.len() as u32;
        self.main_index_count = split_at.unwrap_or(self.num_indices);
    }

    /// The runs (see `runs`) within the indices `from..to`: each one's range
    /// there and its material key.
    pub fn runs_between(&self, from: u32, to: u32) -> Vec<(std::ops::Range<u32>, &str)> {
        let mut between = Vec::new();
        for (index, (start, key)) in self.runs.iter().enumerate() {
            let end = self.runs.get(index + 1).map_or(self.num_indices, |(next, _)| *next);
            let (start, end) = ((*start).max(from), end.min(to));
            if start < end {
                between.push((start..end, key.as_str()));
            }
        }
        between
    }

    /// Recreates vertex_buffer if `vertices` no longer fits in it - buffers start
    /// at a fixed initial size (see Ui::new) since most frames don't need more,
    /// but a UI complex enough to exceed it (e.g. a modal with many rows, see
    /// main_menu::rebind_modal) would otherwise panic on the write_buffer call
    /// right after this (Queue::write_buffer validates the copy fits the
    /// destination buffer - it doesn't grow it). Doubles rather than growing to
    /// the exact size needed, so a UI that fluctuates near the boundary isn't
    /// reallocating every single frame.
    pub fn ensure_vertex_capacity(&mut self, device: &Device) {
        let needed = (self.vertices.len() * std::mem::size_of::<VertexUi>()) as u64;
        if needed > self.vertex_buffer.size() {
            let new_size = needed.max(self.vertex_buffer.size() * 2);
            self.vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: new_size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
    }

    /// Same idea as ensure_vertex_capacity, for index_buffer/indices.
    pub fn ensure_index_capacity(&mut self, device: &Device) {
        let needed = (self.indices.len() * std::mem::size_of::<u16>()) as u64;
        if needed > self.index_buffer.size() {
            let new_size = needed.max(self.index_buffer.size() * 2);
            self.index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: new_size,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
    }
}
