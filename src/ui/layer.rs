//! A node's screen UI - a tree of `UiNode`s it owns, laid out over the
//! window and drawn above the scene:
//!
//!     Node::new("hud")
//!         .with_property(UiLayer::new(
//!             UiNode::container()
//!                 .set_padding(10.0)
//!                 .set_child("fps", text("-", &TextStyle::default())),
//!         ))
//!         .with_behavior(Hud)
//!
//! Its behaviors change it through the property - paths are from the layer's
//! root, "panel/title" being the root's child "panel"'s child "title":
//!
//!     if let Some(label) = node.get_property_mut::<UiLayer>().and_then(|ui| ui.label_mut("fps")) {
//!         label.set_text(format!("{fps} fps"));
//!     }
//!
//! It lives and dies with its node: despawning the node takes its UI away,
//! and a scene switch takes every layer with the scene. Layers stack by
//! `z_index` (higher on top); one that `blocks_input` (a modal) keeps clicks
//! and hover from reaching the layers under it.

use std::collections::HashMap;
use std::hash::Hasher;

use glyphon::FontSystem;

use crate::ui::components::container::Container;
use crate::ui::components::image::ImageNode;
use crate::ui::components::label::Label;
use crate::ui::frame::UiFrame;
use crate::ui::render::batch::LayerBatch;
use crate::ui::ui_node::UiNode;

/// See the module doc.
pub struct UiLayer {
    pub(crate) root: UiNode,
    pub(crate) z_index: i32,
    pub(crate) blocks_input: bool,
    pub(crate) visible: bool,
    /// The room (UI units) `root` was last laid out in - None until it's
    /// first drawn, and cleared by `relayout`. Laid out again when the room
    /// changes (a resize, a new UI scale).
    pub(crate) laid_out_for: Option<(f32, f32)>,
    /// Its boxes as last painted - see `update`.
    pub(crate) batch: LayerBatch,
    /// The way to each node `get_mut` found, by path - the child positions
    /// leading there, checked against the path on every use.
    routes: HashMap<String, Box<[u16]>>,
}

impl UiLayer {
    /// A layer showing `root`, laid out against the whole window.
    pub fn new(root: UiNode) -> Self {
        Self { root, z_index: 0, blocks_input: false, visible: true, laid_out_for: None, batch: LayerBatch::default(), routes: HashMap::new() }
    }

    /// Where it stacks among the scene's layers - higher is drawn over lower
    /// (a pause menu over the HUD). 0 by default; equal ones stack by node id.
    pub fn z_index(mut self, z_index: i32) -> Self {
        self.z_index = z_index;
        self
    }

    /// Keeps hover and clicks from reaching the layers under it while it's
    /// visible - a modal. Off by default.
    pub fn blocks_input(mut self, blocks: bool) -> Self {
        self.blocks_input = blocks;
        self
    }

    /// Shown or not, to start with - see `set_visible`.
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Shows or hides the whole layer - hidden, it's not drawn and takes no
    /// input (it doesn't block any either).
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn set_z_index(&mut self, z_index: i32) {
        self.z_index = z_index;
    }

    pub fn set_blocks_input(&mut self, blocks: bool) {
        self.blocks_input = blocks;
    }

    /// Works out its nodes' `set_size`/`set_position` values again next
    /// frame - after adding nodes built with them. A resize does it on its
    /// own; any other change lays it out by itself.
    pub fn relayout(&mut self) {
        self.laid_out_for = None;
    }

    /// The node at `path` - "" is the root.
    pub fn get(&self, path: &str) -> Option<&UiNode> {
        match self.routes.get(path) {
            Some(route) => self.root.follow(route, path).or_else(|| self.root.find(path)),
            None => self.root.find(path),
        }
    }

    /// The node at `path`, to change - for what every node has (`set_active`,
    /// `set_enabled`, `set_alpha`, `update_style`), and widgets' values
    /// (`input_value`, `toggle_value`, `dropdown_selected`...). A path is
    /// searched for once; after that the layer remembers the way there.
    pub fn get_mut(&mut self, path: &str) -> Option<&mut UiNode> {
        let known = self.routes.get(path).is_some_and(|route| self.root.follow(route, path).is_some());
        if !known {
            let route = self.root.route_to(path)?;
            self.routes.insert(path.to_owned(), route.into_boxed_slice());
        }
        self.root.follow_mut(&self.routes[path])
    }

    /// The text node at `path` (see `widgets::text`) - None if there's none,
    /// or it isn't one.
    pub fn label_mut(&mut self, path: &str) -> Option<&mut Label> {
        self.get_mut(path)?.as_label_mut()
    }

    /// The image node at `path` - None if there's none, or it isn't one.
    pub fn image_mut(&mut self, path: &str) -> Option<&mut ImageNode> {
        self.get_mut(path)?.as_image_mut()
    }

    /// The container at `path` - None if there's none, or it isn't one.
    pub fn container_mut(&mut self, path: &str) -> Option<&mut Container> {
        self.get_mut(path)?.as_container_mut()
    }

    /// One frame of the layer (see docs/ui.md): input and animation every
    /// frame, then layout and paint only when something in it changed.
    pub(crate) fn update(&mut self, frame: &mut UiFrame, fonts: &mut FontSystem, hit_testable: bool) {
        self.root.input(frame, fonts, hit_testable, false);
        self.root.animate(frame.delta_time);
        let changes = self.root.take_changes();
        if changes.structure {
            self.routes.clear();
        }

        let mut lay_out = changes.layout;
        if self.laid_out_for != Some(frame.room) {
            self.root.resolve(frame.room.0, frame.room.1);
            self.laid_out_for = Some(frame.room);
            lay_out = true;
        }
        if lay_out {
            self.lay_out(fonts);
        }

        let painted_for = (frame.size, frame.dpi_scale.to_bits(), frame.debug_bounds);
        if lay_out || changes.look || frame.repaint || self.batch.painted_for != Some(painted_for) {
            self.batch.clear();
            self.batch.srgb = frame.srgb;
            self.root.paint(&mut self.batch, &frame.size, frame.dpi_scale, None);
            if frame.debug_bounds {
                self.root.paint_bounds(&mut self.batch, &frame.size, frame.dpi_scale);
            }
            frame.paintings += 1;
            self.batch.version = frame.paintings;
            self.batch.painted_for = Some(painted_for);
        }
    }

    /// Lays the tree out until it settles: a container is placed before its
    /// children, so one whose size comes from them can take a second go.
    fn lay_out(&mut self, fonts: &mut FontSystem) {
        let rects = |root: &UiNode| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            root.hash_rects(&mut hasher);
            hasher.finish()
        };
        for _ in 0..4 {
            let before = rects(&self.root);
            self.root.measure_fit();
            self.root.layout(fonts, None);
            if rects(&self.root) == before {
                break;
            }
        }
    }
}
