//! The UI's boxes for this frame: vertices and indices, which material
//! each run of them is drawn with, and what's already on the GPU.

use std::collections::HashMap;

use wgpu::{Buffer, Device};

use crate::rendering::shader_library::UI;
use crate::scene_manager::node::properties::Material;
use crate::rendering::vertex::{ImageVertex, VertexUi};
use crate::window::CursorIcon;


pub struct UiRendering {
    pub vertex_buffer: Buffer,
    pub index_buffer: Buffer,
    pub vertices: Vec<VertexUi>,
    pub indices: Vec<u16>,
    /// What's in vertex_buffer/index_buffer now - the same again next frame,
    /// they aren't written (see App::prepare_ui_content).
    pub uploaded_vertices: Vec<VertexUi>,
    pub uploaded_indices: Vec<u16>,
    pub num_vertices: u16,
    pub num_indices: u32,
    // Where always_on_top nodes' quads start within indices/vertices (everything
    // before this index is the main pass, everything from here on is the
    // on-top pass) - see App::prepare_ui_content (the only writer) and
    // App::render_ui_pass (the only reader, which draws the two ranges as
    // separate draw_indexed calls so the on-top quads - and, more importantly,
    // the on-top *text*, a wholly separate draw pass - land above the main
    // pass's instead of every node's text piling into one shared final pass
    // with no z-order relative to any quad drawn after it).
    pub main_index_count: u32,
    // Quads queued by UiNodeContent::Image this frame, keyed by material (see
    // `material_key`) and image path (not a per-node id) - several nodes
    // referencing the same file with the same material end up in the same
    // entry, batched into one draw call per distinct pair in prepare_ui_content.
    pub image_quads: HashMap<(String, String), Vec<ImageVertex>>,
    /// Where each material's quads start in `indices` - a run lasts until the
    /// next one (or the end). Drawn one draw call per run.
    pub runs: Vec<(u32, String)>,
    /// Every material the quads use, by key - see `material_key`.
    pub materials: HashMap<String, Material>,
    /// The cursor asked for by the topmost node under the mouse this frame
    /// (see `UiNode::set_cursor`) - None: no node there asks for one.
    pub hover_cursor: Option<CursorIcon>,
    /// Whether a node drawn so far this frame has `background_blur` - set by
    /// the nodes, and moved into `main_uses_blur` at the main/on-top
    /// boundary (see App::prepare_ui_content), so after it, it's only the
    /// always-on-top layer's. The blur only runs when something uses it.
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
    /// The material key for a node's `material` - its shader, or (with values
    /// of its own) the shader and those, so nodes setting the same ones share
    /// it. None: engine/ui. Kept in `materials`.
    pub fn material_key(&mut self, material: Option<&Material>) -> String {
        let material = material.cloned().unwrap_or_else(|| Material::shader(UI));
        let key = if material.params.is_empty() { material.shader.clone() } else { format!("{}@ui{:?}", material.shader, material.params) };
        self.materials.entry(key.clone()).or_insert(material);
        key
    }

    /// The quads pushed from here on are drawn with `material` (see
    /// `material_key`) - call before pushing a node's own quad.
    pub fn use_material(&mut self, material: Option<&Material>) {
        let key = self.material_key(material);
        match self.runs.last() {
            Some((_, last)) if *last == key => {}
            Some((start, _)) if *start == self.num_indices => {
                // Nothing pushed with the last one - it's replaced.
                self.runs.last_mut().expect("just matched").1 = key;
            }
            _ => self.runs.push((self.num_indices, key)),
        }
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

    /// Empties everything for a new frame's quads.
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.num_vertices = 0;
        self.indices.clear();
        self.num_indices = 0;
        self.image_quads.clear();
        self.runs.clear();
        self.materials.clear();
        self.hover_cursor = None;
        self.uses_blur = false;
        self.main_uses_blur = false;
        self.text_input_focused = false;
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
