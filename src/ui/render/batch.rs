//! The UI's boxes: each layer's own (`LayerBatch`, kept until the layer
//! changes), and all of them together, in drawing order, as they're on the
//! GPU (`UiRendering`).

use std::collections::HashMap;

use wgpu::{Buffer, Device};

use crate::core::shader_library::UI;
use crate::scene_manager::node::properties::Material;
use crate::core::app::Size;
use crate::ui::render::vertex::{ImageVertex, VertexUi};
use crate::core::window::CursorIcon;


/// One layer's boxes, images and blur, as `UiNode::paint` last drew them -
/// drawn again only when something in the layer changed (see
/// `UiLayer::update`). Indices count from the layer's own first vertex.
#[derive(Default)]
pub(crate) struct LayerBatch {
    pub(crate) vertices: Vec<VertexUi>,
    pub(crate) indices: Vec<u16>,
    /// Where each material's boxes start in `indices`, and the material - its
    /// place in `materials`.
    pub(crate) runs: Vec<(u32, u16)>,
    /// Every material it draws with, with its key (see `material_key`).
    pub(crate) materials: Vec<(String, Material)>,
    /// Its image quads: material, image path, the quads.
    /// Its image quads: material, image path, whether it's drawn behind the boxes (see `UiNode::behind_boxes`),
    /// the quads.
    pub(crate) image_quads: Vec<(u16, String, bool, Vec<ImageVertex>)>,
    pub(crate) uses_blur: bool,
    /// Which painting this is - a new number each time it's painted, so the
    /// UI can tell whether what's on the GPU is still every layer's latest.
    /// 0: never painted.
    pub(crate) version: u64,
    /// What it was painted for: the layout size, the scale to real pixels
    /// and the debug outlines - any of them different, it's painted again.
    pub(crate) painted_for: Option<(Size, u32, bool)>,
    /// Painted for an sRGB screen (see `UiFrame::srgb`): the boxes' colors are decoded to linear as they go into
    /// the vertices, because the screen encodes what the shader writes - without it a dark fill comes out much
    /// lighter than its color says (0F1A24 drew as 495A69). Text is already right; so are the engine's other
    /// colors (sky, gizmos, lines, materials), which each do this same decode.
    pub(crate) srgb: bool,
}

/// The key a material's shader instance is kept under - its shader, or (with
/// values of its own) the shader and those, so nodes setting the same ones
/// share it.
fn material_key(material: &Material) -> String {
    if material.params.is_empty() { material.shader.clone() } else { format!("{}@ui{:?}", material.shader, material.params) }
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

    /// `material`'s place in `materials`, added the first time - None is
    /// engine/ui.
    pub(crate) fn material_id(&mut self, material: Option<&Material>) -> u16 {
        let found = match material {
            Some(material) => self.materials.iter().position(|(_, known)| known == material),
            None => self.materials.iter().position(|(_, known)| known.shader == UI && known.params.is_empty()),
        };
        let id = found.unwrap_or_else(|| {
            let material = material.cloned().unwrap_or_else(|| Material::shader(UI));
            self.materials.push((material_key(&material), material));
            self.materials.len() - 1
        });
        id as u16
    }

    /// The boxes added from here on are drawn with `material` - call before
    /// adding a node's own.
    pub(crate) fn use_material(&mut self, material: Option<&Material>) {
        let id = self.material_id(material);
        let start = self.indices.len() as u32;
        match self.runs.last_mut() {
            Some((_, last)) if *last == id => {}
            // Nothing drawn with the last one - it's replaced.
            Some((last_start, last)) if *last_start == start => *last = id,
            _ => self.runs.push((start, id)),
        }
    }

    /// Adds an image quad, drawn with `material`.
    pub(crate) fn push_image(&mut self, material: Option<&Material>, path: &str, behind: bool, quad: [ImageVertex; 4]) {
        let id = self.material_id(material);
        match self.image_quads.iter_mut().find(|(known, known_path, known_behind, _)| *known == id && known_path == path && *known_behind == behind) {
            Some((_, _, _, quads)) => quads.extend_from_slice(&quad),
            None => self.image_quads.push((id, path.to_owned(), behind, quad.to_vec())),
        }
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
    // Image quads, by material (its place in `materials`) and image path -
    // every node drawing the same image with the same material shares one
    // draw call (see Ui::build_image_draws).
    pub image_quads: HashMap<(u16, String, bool), Vec<ImageVertex>>,
    /// Where each material's quads start in `indices`, and the material (its
    /// place in `materials`) - a run lasts until the next one (or the end).
    /// Drawn one draw call per run.
    pub runs: Vec<(u32, u16)>,
    /// Every material the quads use, with the key its shader instance is
    /// kept under - one entry a key.
    pub materials: Vec<(String, Material)>,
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
    /// Scratch for `compose`: a layer's material places, as places in
    /// `materials` - kept so it isn't allocated each time.
    pub(crate) material_ids: Vec<u16>,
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
            // The layer's materials, as places in this one's.
            let ids = &mut self.material_ids;
            ids.clear();
            for (key, material) in &batch.materials {
                let id = match self.materials.iter().position(|(known, _)| known == key) {
                    Some(id) => id,
                    None => {
                        self.materials.push((key.clone(), material.clone()));
                        self.materials.len() - 1
                    }
                };
                ids.push(id as u16);
            }
            self.runs.extend(batch.runs.iter().map(|(at, id)| (start + at, ids[*id as usize])));
            for (id, path, behind, quads) in &batch.image_quads {
                self.image_quads.entry((ids[*id as usize], path.clone(), *behind)).or_default().extend_from_slice(quads);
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
    pub fn runs_between(&self, from: u32, to: u32) -> impl Iterator<Item = (std::ops::Range<u32>, &str)> {
        self.runs.iter().enumerate().filter_map(move |(index, (start, id))| {
            let end = self.runs.get(index + 1).map_or(self.num_indices, |(next, _)| *next);
            let (start, end) = ((*start).max(from), end.min(to));
            (start < end).then(|| (start..end, self.materials[*id as usize].0.as_str()))
        })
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
