//! The UI's part of each frame, run by `App::render`: laying out and
//! building every layer (`prepare_ui_content`), the mouse cursor, and
//! running what was clicked.

use glyphon::TextArea;

use crate::app::App;
use crate::ui::layer::UiLayer;
use crate::scene_manager::node::Node;
use crate::scene_manager::scene_access::{SceneAccess, SceneChanges};
use crate::scene_manager::scene::Scene;
use crate::ui::ui_node::{ClickHandler, UiNode};

impl App {
    // Rebuilds UI vertex/index/text buffers from this frame's UI - every frame
    // while there's any: this pass is also where hover, press, clicks,
    // scrolling and style transitions are worked out, so it has to run for
    // them to respond. With none, only when something marked it changed (the
    // last layer removed, say) - then it's cleared once and skipped after.
    //
    // Every visible layer is drawn, the scene's and the engine's (a
    // dropdown's list, toasts), bottom to top by z index (see `layer_order`).
    // A layer that blocks input keeps hover and clicks from every layer under
    // it. Text is drawn after the boxes of its pass, so there are two passes:
    // the second starts at the lowest blocking layer or the first engine
    // layer, so a modal's box covers the text under it.
    pub(crate) fn prepare_ui_content(&mut self) {
        let scene_layers = self.scene_manager.active_scene.as_ref().is_some_and(|scene| !scene_layer_order(scene).is_empty());
        if !self.ui.has_changed && self.ui.layers.is_empty() && !scene_layers {
            self.ui.ui_rendering.hover_cursor = None;
            return;
        }

        // Two separate batches (see TextRendering::text_renderer_on_top's own doc
        // comment for why one shared Vec/one glyphon TextRenderer can't do this).
        let mut text_areas: Vec<TextArea> = Vec::new();
        let mut text_areas_on_top: Vec<TextArea> = Vec::new();

        self.ui.ui_rendering.clear();

        // UI units -> real backing pixels: the display's own (see
        // Window::pixel_size's own doc comment) times the UI's scale (see
        // UiScaling) - node_content_preparation needs this to place glyphon
        // TextAreas and draw every box. Worked out from the same rounded room
        // the layout uses, so the two always agree.
        let ui_size = self.ui.layout_size();
        let dpi_scale = self.window.pixel_size.width as f32 / ui_size.width as f32;
        let (room_width, room_height) = self.ui.size();

        // Every visible layer, bottom to top (as `layer_order`), each laid out
        // in the window's room - again whenever that changes.
        let scene_nodes = self.scene_manager.active_scene.as_mut().map(|scene| scene.content.nodes.iter_mut());
        let mut layers: Vec<(LayerKey, &mut UiLayer)> = scene_nodes.into_iter().flatten()
            .filter_map(|node| {
                let id = node.id.clone();
                node.get_property_mut::<UiLayer>().map(|layer| (LayerKey::Scene(id), layer))
            })
            .chain(self.ui.layers.iter_mut().map(|(key, layer)| (LayerKey::Engine(key.clone()), layer)))
            .filter(|(_, layer)| layer.visible)
            .collect();
        layers.sort_by(|(a_key, a), (b_key, b)| (a.z_index, a_key).cmp(&(b.z_index, b_key)));
        for (_, layer) in &mut layers {
            layer.lay_out(room_width, room_height);
        }

        // The topmost layer that blocks input - nothing under it takes any.
        let topmost_blocking = layers.iter().rposition(|(_, layer)| layer.blocks_input);
        let hit_testable = |index: usize| topmost_blocking.map_or(true, |topmost| index >= topmost);
        // Where the second pass starts.
        let second_pass_start = layers.iter()
            .position(|(key, layer)| layer.blocks_input || matches!(key, LayerKey::Engine(_)))
            .unwrap_or(layers.len());

        // The engine's one font system, held for the whole pass (and handed
        // down) - text shaped in here can't take it again.
        let mut fonts = crate::common::fonts::font_system();
        let delta_time = self.time.unscaled_delta_time;

        // Debug bounds overlay (Ui::debug_bounds, no key) - has to run before
        // node_content_preparation, not after: that call's returned TextAreas
        // keep the node borrowed until text_areas is consumed. Reads the rect
        // from the start of this frame - an invisible tradeoff for a debug
        // overlay. A macro rather than a closure, since a closure capturing
        // &mut self.ui.ui_rendering would conflict with the borrows of the
        // nodes around it.
        let mut index = 0usize;
        let mut first_pass_closed = false;
        let laying_out = crate::tooling::profile::scope("ui: layout and input");
        macro_rules! prepare_node {
            ($ui_node:expr) => {
                // Everything up to here is the first pass - see UiRendering::
                // main_index_count's own doc comment.
                if !first_pass_closed && index >= second_pass_start {
                    self.ui.ui_rendering.main_index_count = self.ui.ui_rendering.num_indices;
                    self.ui.ui_rendering.main_uses_blur = std::mem::take(&mut self.ui.ui_rendering.uses_blur);
                    first_pass_closed = true;
                }
                if self.ui.debug_bounds {
                    $ui_node.debug_bounds_preparation(&ui_size, dpi_scale, &mut self.ui.ui_rendering);
                }
                $ui_node.measure_fit();
                // None - a tree's root starts unclipped; a scrollable
                // container clips its own descendants.
                let areas = $ui_node.node_content_preparation(&ui_size, dpi_scale, &mut self.ui.ui_rendering, &self.input, &mut fonts, &mut self.ui.text.text_cache, delta_time, hit_testable(index), None, None, false);
                if first_pass_closed { text_areas_on_top.extend(areas) } else { text_areas.extend(areas) }
                index += 1;
            };
        }

        for (_, layer) in &mut layers {
            prepare_node!(layer.root);
        }
        if !first_pass_closed {
            self.ui.ui_rendering.main_index_count = self.ui.ui_rendering.num_indices;
            self.ui.ui_rendering.main_uses_blur = std::mem::take(&mut self.ui.ui_rendering.uses_blur);
        }
        drop(laying_out);

        // The boxes, written only when they differ from what the buffers hold
        // (see docs/ui_rendering.md).
        let uploading = crate::tooling::profile::scope("ui: upload");
        let rendering = &mut self.ui.ui_rendering;
        let same = |a: &[crate::rendering::vertex::VertexUi], b: &[crate::rendering::vertex::VertexUi]| bytemuck::cast_slice::<_, u8>(a) == bytemuck::cast_slice::<_, u8>(b);
        if !rendering.vertices.is_empty() && !same(&rendering.vertices, &rendering.uploaded_vertices) {
            rendering.ensure_vertex_capacity(&self.renderer.device);
            self.renderer.queue.write_buffer(&rendering.vertex_buffer, 0, bytemuck::cast_slice(rendering.vertices.as_slice()));
            rendering.uploaded_vertices.clone_from(&rendering.vertices);
        }
        if !rendering.indices.is_empty() && rendering.indices != rendering.uploaded_indices {
            rendering.ensure_index_capacity(&self.renderer.device);
            self.renderer.queue.write_buffer(&rendering.index_buffer, 0, bytemuck::cast_slice(&rendering.indices));
            rendering.uploaded_indices.clone_from(&rendering.indices);
        }
        drop(uploading);

        // The text, prepared only when it differs from what each renderer was
        // last prepared with - an empty list too, since prepare is what clears
        // the last batch (the frame a modal closes).
        let preparing_text = crate::tooling::profile::scope("ui: text");
        let keys = [crate::ui::render::text::text_areas_key(&text_areas), crate::ui::render::text::text_areas_key(&text_areas_on_top)];
        let text = &mut self.ui.text;
        if text.prepared[0] != Some(keys[0]) {
            text.text_renderer.prepare(&self.renderer.device, &self.renderer.queue, &mut fonts, &mut text.text_atlas, &self.renderer.glyphon.viewport, text_areas, &mut text.text_cache).unwrap();
            text.prepared[0] = Some(keys[0]);
        }
        if text.prepared[1] != Some(keys[1]) {
            text.text_renderer_on_top.prepare(&self.renderer.device, &self.renderer.queue, &mut fonts, &mut text.text_atlas, &self.renderer.glyphon.viewport, text_areas_on_top, &mut text.text_cache).unwrap();
            text.prepared[1] = Some(keys[1]);
        }
        drop(preparing_text);
        drop(fonts);

        drop(layers);

        // An image that turned up while the scene runs loads now. Not while
        // a scene loads - its images are on the loading thread.
        if !self.scene_manager.is_switching() {
            let paths = self.ui.ui_rendering.image_quads.keys().map(|(_, path)| path.as_str());
            self.assets.images.load_missing(&self.renderer.device, &self.renderer.queue, paths);
        }

        self.ui.build_image_draws(&self.renderer.device, &self.renderer.queue);

        self.ui.has_changed = false;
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
        let mut clicked: Vec<(LayerKey, String)> = Vec::new();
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
    fn layer_order(&self) -> Vec<LayerKey> {
        let scene_layers = self.scene_manager.active_scene.iter().flat_map(|scene| scene.content.nodes.iter())
            .filter_map(|node| node.get_property::<UiLayer>().map(|layer| (layer, LayerKey::Scene(node.id.clone()))));
        let engine_layers = self.ui.layers.iter().map(|(key, layer)| (layer, LayerKey::Engine(key.clone())));
        let mut layers: Vec<(i32, LayerKey)> = scene_layers.chain(engine_layers)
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
enum LayerKey {
    Scene(String),
    Engine(String),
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
