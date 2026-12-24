//! The `UiNodeContent::Container` payload - a node that lays out other nodes rather
//! than rendering content of its own. Most of what makes a container behave (size,
//! padding, orientation, background/border/rounding, hover, click, its children)
//! actually lives on the owning `UiNode`/`Style` - this struct only holds what's
//! genuinely container-specific.
//!
//! - `Container::new(gap, children)` - `gap` is the space between stacked
//!   children; `children` is the ordered `(id, UiNode)` list built up via
//!   `UiNode::set_child(...)`.
//!
//! `UiNode::layout` places the children, `UiNode::paint` draws the box.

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
    // every child like a plain container. See UiNode::layout.
    pub(crate) scrollable: bool,
    // Set via UiNode::set_clip_children - clips its children to its own content
    // rect like `scrollable`, without the scrolling or the scrollbar.
    pub(crate) clip_children: bool,
    // Where its content is scrolled to, in UI units - eased toward
    // scroll_target (see UiNode::animate). Always 0.0 unless scrollable.
    pub(crate) scroll_offset: f32,
    // Where the mouse wheel scrolled it to (see UiNode::input) - kept within
    // [0.0, max_scroll].
    pub(crate) scroll_target: f32,
    // How far it can scroll, and how long its content is along its
    // orientation - from its last layout (see UiNode::layout).
    pub(crate) max_scroll: f32,
    pub(crate) content_length: f32,
    // A child it's to scroll to at its next layout (see `UiNode::scroll_to_child`).
    pub(crate) scroll_to_child: Option<String>,
    // How the scrollbar a scrollable container draws looks.
    pub(crate) scrollbar: Scrollbar,
    // The tallest a Fit-height container grows to, in UI units (see
    // UiNode::set_max_height) - past it, a scrollable one scrolls.
    pub(crate) max_height: Option<f32>,
    // Its children were replaced since the UI last looked (see
    // `UiNode::take_changes`).
    changed: bool,
}

impl Container {
    pub fn new(gap: f32, children: Vec<(String, UiNode)>) -> Self {
        Self { gap, children, scrollable: false, clip_children: false, scroll_offset: 0.0, scroll_target: 0.0, max_scroll: 0.0, content_length: 0.0, scroll_to_child: None, scrollbar: Scrollbar::default(), max_height: None, changed: true }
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

    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}
