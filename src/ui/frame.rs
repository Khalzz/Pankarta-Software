//! The UI's part of each frame, run by `App::render`: the engine's own
//! "add a camera" message, laying out and building every layer
//! (`prepare_ui_content`), the mouse cursor, and running what was clicked.

use glyphon::TextArea;

use crate::app::App;
use crate::ui::layer::UiLayer;
use crate::ui::ui::Ui;
use crate::scene_manager::node::Node;
use crate::scene_manager::scene_access::{SceneAccess, SceneChanges};
use crate::scene_manager::scene::Scene;
use crate::common::color::Color;
use crate::ui::ui_node::{ClickHandler, UiNode};
use crate::ui::ui_transform::PositionValue;

impl App {
    // Reserved UI key for the message below - never something a scene should
    // add/remove itself.
    const NO_CAMERA_MESSAGE_KEY: &str = "__no_camera_message";

    // Ensures/removes the "Add a camera to the scene" label to match the
    // active scene's SceneCameras::has_active_camera() each frame -
    // render_pass.rs's own render_opaque_pass already clears to black and
    // skips every draw in that case (see its own comment); this is the other
    // half, the actual visible text, via the ordinary UI pass, which runs
    // unconditionally on top regardless of what the 3D passes did.
    pub(crate) fn sync_no_camera_message(&mut self) {
        // Suppressed while: a real camera exists; a scene is being opened;
        // or no scene has opened yet at all.
        if self.scene_manager.cameras().is_some_and(|c| c.has_active_camera()) || self.scene_manager.is_switching() || self.scene_manager.active_scene.is_none() {
            if self.ui.renderizable_elements.remove(Self::NO_CAMERA_MESSAGE_KEY).is_some() {
                self.ui.has_changed = true;
            }
            return;
        }

        if self.ui.renderizable_elements.contains_key(Self::NO_CAMERA_MESSAGE_KEY) {
            return;
        }

        let (screen_width, screen_height) = self.ui.size();
        let mut label = UiNode::label("Add a camera to the scene", Some(500.0), Some(40.0))
            .set_position(PositionValue::Center(0.0), PositionValue::Center(0.0))
            .set_text_color(Color::Rgb(255, 255, 255))
            // set_position alone only centers the label's own box on screen -
            // text inside it defaults to left-aligned (see ui_node.rs's
            // effective_style.align.unwrap_or(Align::Left)), which reads as
            // visibly off-center since the box (500px) is wider than the text.
            .set_align(glyphon::cosmic_text::Align::Center);
        label.resolve(screen_width, screen_height);
        self.ui.add_to_ui(Self::NO_CAMERA_MESSAGE_KEY.to_owned(), label);
        self.ui.has_changed = true;
    }

    // Rebuilds UI vertex/index/text buffers from this frame's UI - every frame
    // while there's any: this pass is also where hover, press, clicks,
    // scrolling and style transitions are worked out, so it has to run for
    // them to respond. With none, only when something marked it changed (the
    // last node removed, say) - then it's cleared once and skipped after.
    //
    // What's drawn, bottom to top: the engine's own UI (the "add a camera"
    // message), the active scene's `UiLayer`s by z index, the engine's
    // always_on_top UI (a dropdown's open list), then its
    // overlay (toasts). Something that blocks input - a layer with
    // `blocks_input`, or any active always_on_top node - keeps hover and
    // clicks from everything under it. Text is drawn after the boxes of its
    // pass, so there are two passes: everything from the lowest blocking
    // layer up goes in the second, so a modal's box covers the text under it.
    pub(crate) fn prepare_ui_content(&mut self) {
        let has_layers = self.scene_manager.active_scene.as_ref().is_some_and(|scene| !scene_layer_order(scene).is_empty());
        if !self.ui.has_changed && self.ui.renderizable_elements.is_empty() && !has_layers {
            self.ui.ui_rendering.hover_cursor = None;
            return;
        }

        // Two separate batches (see TextRendering::text_renderer_on_top's own doc
        // comment for why one shared Vec/one glyphon TextRenderer can't do this).
        let mut text_areas: Vec<TextArea> = Vec::new();
        let mut text_areas_on_top: Vec<TextArea> = Vec::new();

        self.ui.ui_rendering.clear();

        // Taken out up front: this function's TextAreas borrow from inside
        // the nodes for its whole remaining duration, so the map can't be
        // borrowed again for them partway through. Put back once text_areas
        // has been consumed.
        let mut on_top_nodes: Vec<(String, UiNode)> = Vec::new();
        for key in &self.ui.always_on_top {
            if let Some(node) = self.ui.renderizable_elements.remove(key) {
                on_top_nodes.push((key.clone(), node));
            }
        }
        let mut overlay_nodes: Vec<(String, UiNode)> = Vec::new();
        for key in &self.ui.overlay {
            if let Some(node) = self.ui.renderizable_elements.remove(key) {
                overlay_nodes.push((key.clone(), node));
            }
        }

        // UI units -> real backing pixels: the display's own (see
        // Window::pixel_size's own doc comment) times the UI's scale (see
        // UiScaling) - node_content_preparation needs this to place glyphon
        // TextAreas and draw every box. Worked out from the same rounded room
        // the layout uses, so the two always agree.
        let ui_size = self.ui.layout_size();
        let dpi_scale = self.window.pixel_size.width as f32 / ui_size.width as f32;
        let (room_width, room_height) = self.ui.size();

        // The scene's layers, bottom to top (the same order as
        // scene_layer_order), each laid out in the window's room - again
        // whenever that changes.
        let mut layers: Vec<(String, &mut UiLayer)> = match self.scene_manager.active_scene.as_mut() {
            Some(scene) => scene.content.nodes.iter_mut()
                .filter_map(|node| {
                    let id = node.id.clone();
                    node.get_property_mut::<UiLayer>().filter(|layer| layer.visible).map(|layer| (id, layer))
                })
                .collect(),
            None => Vec::new(),
        };
        layers.sort_by(|(a_id, a), (b_id, b)| a.z_index.cmp(&b.z_index).then_with(|| a_id.cmp(b_id)));
        for (_, layer) in &mut layers {
            layer.lay_out(room_width, room_height);
        }

        // Each thing drawn has an index, bottom to top: the engine's own UI,
        // then the layers, then always_on_top, then the overlay.
        let layers_start = self.ui.renderizable_elements.len();
        let on_top_start = layers_start + layers.len();
        // The topmost thing that blocks input - nothing under it takes any.
        let topmost_blocking = on_top_nodes.iter().rposition(|(_, node)| node.is_active).map(|index| on_top_start + index)
            .or_else(|| layers.iter().rposition(|(_, layer)| layer.blocks_input).map(|index| layers_start + index));
        let hit_testable = |index: usize| topmost_blocking.map_or(true, |topmost| index >= topmost);
        // Where the second pass starts - the lowest blocking layer, or the
        // engine's always_on_top UI.
        let second_pass_start = layers.iter().position(|(_, layer)| layer.blocks_input).map_or(on_top_start, |index| layers_start + index);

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

        for (_key, ui_node) in &mut self.ui.renderizable_elements {
            prepare_node!(ui_node);
        }
        for (_id, layer) in &mut layers {
            prepare_node!(layer.root);
        }
        for (_key, ui_node) in &mut on_top_nodes {
            prepare_node!(ui_node);
        }
        for (_key, ui_node) in &mut overlay_nodes {
            prepare_node!(ui_node);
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

        // Puts the engine's always_on_top and overlay nodes back now that
        // text_areas (the last thing that held any borrow into them) is
        // fully consumed - see where they were taken out, above.
        for (key, node) in on_top_nodes {
            self.ui.renderizable_elements.insert(key, node);
        }
        for (key, node) in overlay_nodes {
            self.ui.renderizable_elements.insert(key, node);
        }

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
        enum Clicked {
            Engine(String),
            Layer { node: String, path: String },
        }
        let mut clicked: Vec<Clicked> = Vec::new();
        let mut paths = Vec::new();
        let ui = &self.ui;
        let layered = |key: &String| ui.always_on_top.contains(key) || ui.overlay.contains(key);
        for (key, node) in ui.renderizable_elements.iter().filter(|(key, _)| !layered(key)) {
            node.clicked_paths(key, &mut paths);
            clicked.extend(paths.drain(..).map(Clicked::Engine));
        }
        if let Some(scene) = self.scene_manager.active_scene.as_ref() {
            for id in scene_layer_order(scene) {
                if let Some(layer) = scene.content.nodes.get(&id).and_then(|node| node.get_property::<UiLayer>()) {
                    layer.root.clicked_paths("", &mut paths);
                    clicked.extend(paths.drain(..).map(|path| Clicked::Layer { node: id.clone(), path }));
                }
            }
        }
        for key in ui.always_on_top.iter().chain(&ui.overlay) {
            if let Some(node) = ui.renderizable_elements.get(key) {
                node.clicked_paths(key, &mut paths);
                clicked.extend(paths.drain(..).map(Clicked::Engine));
            }
        }

        match clicked.pop() {
            Some(Clicked::Engine(path)) => {
                if let Some(handler) = Ui::get_ui_node(&mut self.ui.renderizable_elements, &path).and_then(|node| node.take_click_handler()) {
                    // A game's handler has no node to be given in the
                    // engine's own UI - only the engine's own run there.
                    let handler = match handler {
                        ClickHandler::Engine(mut on_click) => {
                            on_click(self);
                            ClickHandler::Engine(on_click)
                        }
                        game => game,
                    };
                    if let Some(node) = Ui::get_ui_node(&mut self.ui.renderizable_elements, &path) {
                        node.restore_click_handler(handler);
                    }
                }
            }
            Some(Clicked::Layer { node, path }) => {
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
