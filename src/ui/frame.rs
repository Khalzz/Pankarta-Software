//! The UI's part of each frame, run by `App::render`: every layer's update
//! (`prepare_ui_content`), the mouse cursor, and running what was clicked.

use glyphon::TextArea;

use crate::core::app::{App, Size};
use crate::input::input::Input;
use crate::ui::layer::UiLayer;
use crate::scene_manager::node::Node;
use crate::scene_manager::scene_access::{SceneAccess, SceneChanges};
use crate::scene_manager::scene::Scene;
use crate::ui::ui_node::{ClickHandler, UiNode};
use crate::core::window::CursorIcon;

/// What every layer's update reads this frame, and what it found - see
/// `UiLayer::update`.
pub(crate) struct UiFrame<'a> {
    pub(crate) input: &'a Input,
    /// The mouse, in UI units.
    pub(crate) mouse: (f32, f32),
    pub(crate) delta_time: f32,
    /// The room the layers lay out in, in UI units (see `Ui::size`).
    pub(crate) room: (f32, f32),
    /// `room` rounded - what positions become screen space with.
    pub(crate) size: Size,
    /// Real backing pixels per UI unit.
    pub(crate) dpi_scale: f32,
    pub(crate) debug_bounds: bool,
    /// Paint every layer, changed or not (`Ui::has_changed`).
    pub(crate) repaint: bool,
    /// The number of the last painting (see `LayerBatch::version`).
    pub(crate) paintings: u64,
    /// The screen is an sRGB one: it encodes what's drawn, so a box's colors are decoded to linear first
    /// (see `LayerBatch::srgb`).
    pub(crate) srgb: bool,
    /// The cursor the topmost node under the mouse asks for.
    pub(crate) cursor: Option<CursorIcon>,
    /// A text input is being typed into.
    pub(crate) typing: bool,
}

impl App {
    // Every visible layer, the scene's and the engine's (a dropdown's list,
    // toasts), bottom to top by z index (see `layer_order`), each updated (see
    // UiLayer::update) - only a layer that changed is laid out and painted
    // again. When what's to be drawn is what's on the GPU already, nothing is
    // sent. A layer that blocks input keeps hover and clicks from every layer
    // under it. Text is drawn after the boxes of its pass, so there are two
    // passes: the second starts at the lowest blocking layer or the first
    // engine layer, so a modal's box covers the text under it.
    pub(crate) fn prepare_ui_content(&mut self) {
        let size = self.ui.layout_size();
        let mut frame = UiFrame {
            input: &self.input,
            mouse: self.ui.ui_rendering.mouse(&self.input),
            delta_time: self.time.unscaled_delta_time,
            room: self.ui.size(),
            size,
            // UI units -> real backing pixels: the display's own (see
            // Window::pixel_size) times the UI's scale (see UiScaling).
            dpi_scale: self.window.pixel_size.width as f32 / size.width as f32,
            debug_bounds: self.ui.debug_bounds,
            repaint: self.ui.has_changed,
            paintings: self.ui.paintings,
            srgb: self.gpu.config.format.is_srgb(),
            cursor: None,
            typing: false,
        };

        let scene_nodes = self.scene_manager.active_scene.as_mut().map(|scene| scene.content.nodes.iter_mut());
        let mut layers: Vec<(LayerKey<&str>, &mut UiLayer)> = scene_nodes.into_iter().flatten()
            .filter_map(|node| node.id_and_property_mut::<UiLayer>().map(|(id, layer)| (LayerKey::Scene(id), layer)))
            .chain(self.ui.layers.iter_mut().map(|(key, layer)| (LayerKey::Engine(key.as_str()), layer)))
            .filter(|(_, layer)| layer.visible)
            .collect();
        layers.sort_by(|(a_key, a), (b_key, b)| (a.z_index, a_key).cmp(&(b.z_index, b_key)));

        // The topmost layer that blocks input - nothing under it takes any.
        let topmost_blocking = layers.iter().rposition(|(_, layer)| layer.blocks_input);
        // Where the second pass starts.
        let split = layers.iter()
            .position(|(key, layer)| layer.blocks_input || matches!(key, LayerKey::Engine(_)))
            .unwrap_or(layers.len());

        // The engine's one font system, held for the whole update.
        let mut fonts = crate::common::fonts::font_system();
        let updating = crate::core::tooling::profile::scope("ui: update");
        for (index, (_, layer)) in layers.iter_mut().enumerate() {
            let hit_testable = topmost_blocking.map_or(true, |topmost| index >= topmost);
            layer.update(&mut frame, &mut fonts, hit_testable);
        }
        drop(updating);
        self.ui.paintings = frame.paintings;
        self.ui.ui_rendering.hover_cursor = frame.cursor;
        self.ui.ui_rendering.text_input_focused = frame.typing;
        self.ui.has_changed = false;

        let unchanged = split == self.ui.drawn_split
            && layers.len() == self.ui.drawn.len()
            && layers.iter().zip(&self.ui.drawn).all(|((_, layer), drawn)| layer.batch.version == *drawn);
        // Unless every layer's latest painting is on the GPU already, in
        // this order: all of them put together and sent, with the text and
        // the image draws.
        if !unchanged {
            self.ui.drawn.clear();
            self.ui.drawn.extend(layers.iter().map(|(_, layer)| layer.batch.version));
            self.ui.drawn_split = split;

            let uploading = crate::core::tooling::profile::scope("ui: upload");
            let rendering = &mut self.ui.ui_rendering;
            rendering.compose(layers.iter().map(|(_, layer)| &layer.batch), split);
            if !rendering.vertices.is_empty() {
                rendering.ensure_vertex_capacity(&self.gpu.device);
                self.gpu.queue.write_buffer(&rendering.vertex_buffer, 0, bytemuck::cast_slice(rendering.vertices.as_slice()));
            }
            if !rendering.indices.is_empty() {
                rendering.ensure_index_capacity(&self.gpu.device);
                // write_buffer needs a multiple of 4 bytes - an odd number of
                // u16 indices can't happen, every box has 6.
                self.gpu.queue.write_buffer(&rendering.index_buffer, 0, bytemuck::cast_slice(&rendering.indices));
            }
            drop(uploading);

            // The text, prepared only when it differs from what each renderer was
            // last prepared with - an empty list too, since prepare is what clears
            // the last batch (the frame a modal closes).
            let preparing_text = crate::core::tooling::profile::scope("ui: text");
            let mut text_areas: [Vec<TextArea>; 2] = [Vec::new(), Vec::new()];
            for (index, (_, layer)) in layers.iter().enumerate() {
                layer.root.text_areas(frame.dpi_scale, &mut text_areas[usize::from(index >= split)]);
            }
            let [text_areas, text_areas_on_top] = text_areas;
            let keys = [crate::ui::render::text::text_areas_key(&text_areas), crate::ui::render::text::text_areas_key(&text_areas_on_top)];
            let text = &mut self.ui.text;
            if text.prepared[0] != Some(keys[0]) {
                text.text_renderer.prepare(&self.gpu.device, &self.gpu.queue, &mut fonts, &mut text.text_atlas, &text.viewport, text_areas, &mut text.text_cache).unwrap();
                text.prepared[0] = Some(keys[0]);
            }
            if text.prepared[1] != Some(keys[1]) {
                text.text_renderer_on_top.prepare(&self.gpu.device, &self.gpu.queue, &mut fonts, &mut text.text_atlas, &text.viewport, text_areas_on_top, &mut text.text_cache).unwrap();
                text.prepared[1] = Some(keys[1]);
            }
            drop(preparing_text);
        }
        drop(fonts);
        drop(layers);
        if !unchanged {
            self.ui.build_image_draws(&self.gpu.device, &self.gpu.queue);
        }

        // An image that turned up while the scene runs loads now. Not while
        // a scene loads - its images are on the loading thread.
        if !self.scene_manager.is_switching() {
            let paths = self.ui.ui_rendering.image_quads.keys().map(|(_, path, _)| path.as_str());
            self.assets.images.load_missing(&self.gpu.device, &self.gpu.queue, paths);
        }
    }

    // The mouse cursor for this frame: a debug window's while the mouse is over
    // one, otherwise whatever the UI node under it asks for (UiNode::set_cursor),
    // otherwise the arrow. Left alone while the mouse is locked - it's hidden.
    pub(crate) fn apply_cursor(&mut self) {
        if self.window.is_cursor_locked() {
            return;
        }
        let icon = if self.debug_windows_shown() && self.debug_ui.ctx.is_pointer_over_area() {
            self.debug_ui.cursor
        } else {
            self.ui.ui_rendering.hover_cursor.unwrap_or_default()
        };
        self.window.set_cursor_icon(icon);
    }

    // Runs the `.on_click(...)` of the node clicked this frame (see
    // UiNode::clicked_paths, from the drawing pass above) - only the one drawn
    // on top, when a click lands on several (a dropdown's list over the row
    // under it). Then the `on_select` of a dropdown whose list was picked from.
    //
    // A handler in a scene layer runs like a behavior: its node is taken out
    // of the scene while it runs, and handed to it with the rest of the scene
    // (`SceneAccess`) and the app - what it spawns or despawns is done right
    // after. One in the engine's own UI only gets the app.
    pub(crate) fn fire_ui_click_handlers(&mut self) {
        // A node is only clicked the frame the left button goes down (see
        // UiNode::is_clicked) - every other frame there's nothing to look for.
        if !self.input.mouse_left_button_just_pressed() {
            return;
        }
        // A debug window sits on top of the game's own UI. A click on it must
        // not also hit the button underneath.
        if self.debug_windows_shown() && self.debug_ui.ctx.is_pointer_over_area() {
            return;
        }
        // A frozen scene (another one is being opened) doesn't react.
        if self.scene_manager.is_switching() {
            return;
        }

        // Everything clicked, in the order it's drawn (see prepare_ui_content).
        let mut clicked: Vec<(LayerKey<String>, String)> = Vec::new();
        let mut paths = Vec::new();
        for key in self.layer_order() {
            let layer = match &key {
                LayerKey::Scene(id) => self.scene_manager.active_scene.as_ref()
                    .and_then(|scene| scene.content.nodes.get(id))
                    .and_then(|node| node.get_property::<UiLayer>()),
                LayerKey::Engine(key) => self.ui.layers.iter().find(|(layer_key, _)| layer_key == key).map(|(_, layer)| layer),
            };
            if let Some(layer) = layer {
                layer.root.clicked_paths("", &mut paths);
                clicked.extend(paths.drain(..).map(|path| (key.clone(), path)));
            }
        }

        match clicked.pop() {
            Some((LayerKey::Engine(key), path)) => {
                let Some(handler) = self.ui.layer_mut(&key).and_then(|layer| layer.get_mut(&path)).and_then(|node| node.take_click_handler()) else { return };
                // A game's handler has no node to be given in the
                // engine's own UI - only the engine's own run there.
                let handler = match handler {
                    ClickHandler::Engine(mut on_click) => {
                        on_click(self);
                        ClickHandler::Engine(on_click)
                    }
                    game => game,
                };
                // Unless the click took the layer away (a dropdown's list closing).
                if let Some(node) = self.ui.layer_mut(&key).and_then(|layer| layer.get_mut(&path)) {
                    node.restore_click_handler(handler);
                }
            }
            Some((LayerKey::Scene(node), path)) => {
                self.with_layer_node(&node, |node, scene, app| {
                    let Some(handler) = layer_node(node, &path).and_then(|ui_node| ui_node.take_click_handler()) else { return };
                    let handler = match handler {
                        ClickHandler::Engine(mut on_click) => {
                            on_click(app);
                            ClickHandler::Engine(on_click)
                        }
                        ClickHandler::Node(mut on_click) => {
                            on_click(node, scene, app);
                            ClickHandler::Node(on_click)
                        }
                    };
                    if let Some(ui_node) = layer_node(node, &path) {
                        ui_node.restore_click_handler(handler);
                    }
                });
            }
            None => {}
        }

        // An option picked from a dropdown's list (the engine's own UI, just
        // clicked) - its dropdown's on_select, from its layer.
        let mut picked = Vec::new();
        if let Some(scene) = self.scene_manager.active_scene.as_ref() {
            for id in scene_layer_order(scene) {
                let mut found = Vec::new();
                if let Some(layer) = scene.content.nodes.get(&id).and_then(|node| node.get_property::<UiLayer>()) {
                    layer.root.picked_dropdowns("", &mut found);
                }
                picked.extend(found.into_iter().map(|(_, index, on_select)| (id.clone(), index, on_select)));
            }
        }
        for (id, index, on_select) in picked {
            self.with_layer_node(&id, |node, scene, app| {
                // Taken out while it runs, so it can set a new one.
                let Some(mut on_select_fn) = on_select.borrow_mut().take() else { return };
                on_select_fn(node, scene, app, index);
                on_select.borrow_mut().get_or_insert(on_select_fn);
            });
        }
    }

    /// Every visible layer, the scene's and the engine's, bottom to top: by
    /// z index, then by key - the order they're drawn and clicked in.
    fn layer_order(&self) -> Vec<LayerKey<String>> {
        let scene_layers = self.scene_manager.active_scene.iter().flat_map(|scene| scene.content.nodes.iter())
            .filter_map(|node| node.get_property::<UiLayer>().map(|layer| (layer, LayerKey::Scene(node.id.clone()))));
        let engine_layers = self.ui.layers.iter().map(|(key, layer)| (layer, LayerKey::Engine(key.clone())));
        let mut layers: Vec<(i32, LayerKey<String>)> = scene_layers.chain(engine_layers)
            .filter(|(layer, _)| layer.visible)
            .map(|(layer, key)| (layer.z_index, key))
            .collect();
        layers.sort();
        layers.into_iter().map(|(_, key)| key).collect()
    }

    /// Runs `run` with the active scene's node `id` - taken out of the scene
    /// while it runs, like a behavior's node (see `SceneAccess`) - then does
    /// what it spawned and despawned.
    pub(crate) fn with_layer_node(&mut self, id: &str, run: impl FnOnce(&mut Node, &mut SceneAccess, &mut App)) {
        let Some(mut scene) = self.scene_manager.active_scene.take() else { return };
        let mut changes = SceneChanges::default();
        if let Some(mut node) = scene.content.nodes.remove(id) {
            run(&mut node, &mut SceneAccess::new(&mut scene.content.nodes, &mut scene.cameras, &mut changes), self);
            scene.content.nodes.put_back(node);
        }
        scene.apply_changes(self, changes);
        self.scene_manager.active_scene = Some(scene);
    }
}

/// A layer: on a scene's node (its id), or one of the engine's own (its key).
/// Scene layers sort before engine ones at the same z index.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LayerKey<S> {
    Scene(S),
    Engine(S),
}

/// The ids of the scene's visible `UiLayer` nodes, bottom to top: by z
/// index, then by id - the order they're drawn and clicked in.
fn scene_layer_order(scene: &Scene) -> Vec<String> {
    let mut layers: Vec<(i32, String)> = scene.content.nodes.iter()
        .filter_map(|node| node.get_property::<UiLayer>().filter(|layer| layer.visible).map(|layer| (layer.z_index, node.id.clone())))
        .collect();
    layers.sort();
    layers.into_iter().map(|(_, id)| id).collect()
}

/// The node at `path` in `node`'s `UiLayer`.
fn layer_node<'a>(node: &'a mut Node, path: &str) -> Option<&'a mut UiNode> {
    node.get_property_mut::<UiLayer>()?.get_mut(path)
}
