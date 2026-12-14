//! The `UiNodeContent::Container` payload - a node that lays out other nodes rather
//! than rendering content of its own. Most of what makes a container behave (size,
//! padding, orientation, background/border/rounding, hover, click, its children)
//! actually lives on the owning `UiNode`/`Style` - this struct only holds what's
//! genuinely container-specific.
//!
//! - `Container::new(gap, children)` - `gap` is the space between stacked
//!   children; `children` is the ordered `(id, UiNode)` list built up via
//!   `UiNode::set_child(...)`.
//! - `ui_node_data_creation(...)` - appends this container's own background/border
//!   quad (already computed by the caller, see `UiNode::compute_vertices`) into the
//!   shared vertex/index buffers. Doesn't touch children - `UiNode::
//!   node_content_preparation`'s Container branch lays those out and recurses into
//!   them itself.

use crate::app::Size;
use crate::rendering::vertex::VertexUi;
use crate::common::color::Color;
use crate::ui::ui_node::UiNode;

/// How a scrollable container's scrollbar looks - see `UiNode::set_scrollbar`.
#[derive(Clone, Copy, Debug)]
pub struct Scrollbar {
    /// The bar's whole length - where the thumb can travel.
    pub track: Color,
    /// The part showing which slice of the content is in view.
    pub thumb: Color,
    /// In pixels.
    pub width: f32,
}

impl Default for Scrollbar {
    fn default() -> Self {
        Self { track: Color::Rgba(255, 255, 255, 10), thumb: Color::Rgba(255, 255, 255, 255), width: 5.0 }
    }
}

pub struct Container {
    pub(crate) gap: f32,
    // Vec, not HashMap - children render/lay out in insertion order (HashMap has no
    // iteration-order guarantee at all, which made .set_child(...) render in a
    // different order than it was called in).
    pub(crate) children: Vec<(String, UiNode)>,
    // Set via UiNode::set_scrollable - whether this container clips its children
    // to its own content rect and lets mouse-wheel input scroll through whatever
    // overflows (Vertical orientation only), instead of always growing to fit
    // every child like a plain container. See UiNode::node_content_preparation's
    // Container branch for the actual scroll/clip logic.
    pub(crate) scrollable: bool,
    // Set via UiNode::set_clip_children - clips its children to its own content
    // rect like `scrollable`, without the scrolling or the scrollbar.
    pub(crate) clip_children: bool,
    // Current, lerped-each-frame scroll position in pixels (see
    // node_content_preparation's SCROLL_SMOOTH_MS) - what children are actually
    // laid out against. Always 0.0 unless scrollable.
    pub(crate) scroll_offset: f32,
    // Where scroll_offset is lerping toward - bumped by mouse-wheel input while
    // hovered, clamped to [0.0, max_scroll] every frame (see
    // node_content_preparation) so it can't run away past the real content.
    pub(crate) scroll_target: f32,
    // How the scrollbar a scrollable container draws looks.
    pub(crate) scrollbar: Scrollbar,
    // Its children were replaced since the UI last looked (see
    // `UiNode::take_changes`).
    changed: bool,
}

impl Container {
    pub fn new(gap: f32, children: Vec<(String, UiNode)>) -> Self {
        Self { gap, children, scrollable: false, clip_children: false, scroll_offset: 0.0, scroll_target: 0.0, scrollbar: Scrollbar::default(), changed: true }
    }

    /// Its children, in the order they're laid out, with their ids.
    pub fn children(&self) -> impl Iterator<Item = (&str, &UiNode)> {
        self.children.iter().map(|(id, child)| (id.as_str(), child))
    }

    /// Its children, to change them - each one's own setters say what
    /// changed. To add or remove children, `set_children`.
    pub fn children_mut(&mut self) -> impl Iterator<Item = (&str, &mut UiNode)> {
        self.children.iter_mut().map(|(id, child)| (id.as_str(), child))
    }

    /// Its child `id`, to change it.
    pub fn child_mut(&mut self, id: &str) -> Option<&mut UiNode> {
        self.children.iter_mut().find(|(child_id, _)| child_id == id).map(|(_, child)| child)
    }

    /// Replaces all its children.
    pub fn set_children(&mut self, children: Vec<(String, UiNode)>) {
        self.children = children;
        self.changed = true;
    }

    /// The space between its children, in UI units.
    pub fn gap(&self) -> f32 {
        self.gap
    }

    #[cfg_attr(not(test), allow(dead_code))] // read by the layer update, see docs/ui.md
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn ui_node_data_creation(&self, _size: &Size, vertices: &mut Vec<VertexUi>, vertices_slice: &[VertexUi], indices: &mut Vec<u16>, indices_slice: &[u16]) -> (u16, u32) {
        vertices.extend_from_slice(vertices_slice);
        indices.extend_from_slice(indices_slice);

        (vertices_slice.len() as u16, indices_slice.len() as u32)
    }
}
