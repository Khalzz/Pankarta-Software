use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash};

use gltf::material::AlphaMode;

use crate::core::app::App;
use crate::core::frame::run::{hash_of, hash_step};
use crate::core::gpu::{color_attachment, depth_attachment};
use crate::world3d::World3D;
use crate::core::frame::{FramePlan, FrameStep};
use crate::world3d::instance_management::{mesh_material, InstanceData, ModelDataInstance};
use crate::environment::shadows::Cascade;
use crate::visuals::render_sets::RenderSets;
use crate::gizmos::renderer::GIZMO_TEXT;
use crate::visuals::node_visuals::{NODE_LINES, NODE_TEXT};
use crate::core::shader_library::{Kind, Placement, BLIT, SDF_TEXT, STANDARD, THICK_LINES};
use crate::scene_manager::manager::SceneManager;
use crate::scene_manager::node::node::Node;
use crate::scene_manager::node::properties::Material;
use crate::scene_manager::render_bridge::{self, Draw};
use crate::ui::ui::Ui;
use crate::world_origin::WorldOrigin;

/// A mesh's name without the `#primN` an object with several materials
/// loads its later ones with (see Model::meshes_named_mut).
pub(super) fn mesh_base_name(key: &str) -> &str {
    key.split("#prim").next().unwrap_or(key)
}

/// A model's instances, as runs of one material and one set of mesh
/// materials each (see ModelDataInstance::material_ranges, run_meshes) - or,
/// before the first frame's are worked out, all of them with
/// engine/standard.
pub(super) fn material_runs(model: &ModelDataInstance) -> impl Iterator<Item = (&str, std::ops::Range<u32>, &[(String, String)])> {
    let before_first_frame = model.material_ranges.is_empty().then(|| (STANDARD, 0..model.instance_count, &[][..]));
    model.material_ranges.iter().zip(model.run_meshes.iter())
        .map(|((material, instances), meshes)| (material.as_str(), instances.clone(), &meshes[..]))
        .chain(before_first_frame)
}

/// The material a run drawn with `material` and the mesh materials `meshes`
/// draws the mesh `mesh_key` with: one set for that very part of an object
/// with several materials (`"MFD#prim20"` - its screen alone), else the one
/// set for the whole object (`"MFD"`), else `material`.
pub(super) fn run_mesh_material<'a>(meshes: &'a [(String, String)], mesh_key: &str, material: &'a str) -> &'a str {
    let base = mesh_base_name(mesh_key);
    let own = if base.len() < mesh_key.len() { mesh_material(meshes, mesh_key) } else { None };
    own.or_else(|| mesh_material(meshes, base)).unwrap_or(material)
}

/// What `material` is set up from - its shader, its texture, whether it has
/// values of its own (see `Material::key`) and its meshes' materials - into
/// `hasher`. Not the values: those can change every frame, and are written on
/// their own (see `update_material_values`).
fn hash_material(material: &Material, hasher: &mut DefaultHasher) {
    material.shader.hash(hasher);
    material.texture.hash(hasher);
    (material.params.is_empty(), material.world_period.is_none()).hash(hasher);
    for (mesh, mesh_material) in &material.meshes {
        mesh.hash(hasher);
        hash_material(mesh_material, hasher);
    }
}

/// Everything the active scene's nodes `ids` draw with a material of their
/// own.
fn node_materials<'a>(scenes: &'a SceneManager, ids: &[String]) -> Vec<Draw<'a>> {
    let Some(content) = scenes.content() else { return Vec::new() };
    ids.iter()
        .filter_map(|id| content.nodes.get(id))
        .flat_map(render_bridge::draws)
        .filter(|draw| draw.material.is_some())
        .collect()
}

/// What `node` draws with materials of its own, as one number for
/// `App::materials_fingerprint`: each draw hashed on its own, added up.
fn node_material_print(node: &Node, instances: &HashMap<String, InstanceData>) -> u64 {
    render_bridge::draws(node).iter()
        .filter_map(|draw| {
            let material = draw.material.as_ref()?;
            Some(hash_of(|hasher| {
                draw.id.hash(hasher);
                hash_material(material, hasher);
                instances.get(&draw.id).map(|instance| &instance.model_ref).hash(hasher);
            }))
        })
        .fold(0u64, u64::wrapping_add)
}

/// Writes the values (params) that changed since they were last written, of
/// every material set up - for a frame where nothing else about them did.
/// `draws`: what the nodes that may have changed draw (see `node_materials`
/// - another's values haven't changed); `fullscreen`:
/// the Fullscreen steps' materials that are ready.
fn update_material_values(shaders: &mut crate::core::shader_library::ShaderLibrary, frame: &mut crate::core::frame::Frame, visuals: &crate::visuals::Visuals, ui: &Ui, origin: &WorldOrigin, draws: &[Draw], fullscreen: &HashSet<String>) {
    let mut written = 0;
    // A material with no values is its shader's, shared - nothing to write.
    let has_values = |material: &Material| !material.params.is_empty() || material.world_period.is_some();
    for draw in draws {
        let Some(material) = draw.material.as_deref() else { continue };
        let mut update = |key: String, material: &Material| {
            let params = origin_params(material, origin);
            written += shaders.update_params(&key, params.as_ref().unwrap_or(&material.params)) as u32;
        };
        if has_values(material) {
            update(material.key(&draw.id), material);
        }
        for (mesh, mesh_material) in material.meshes.iter().filter(|(_, material)| has_values(material)) {
            update(mesh_material.mesh_key(&draw.id, mesh), mesh_material);
        }
    }
    for (key, material) in &ui.ui_rendering.materials {
        written += shaders.update_params(key, &material.params) as u32;
    }
    for (name, lines) in visuals.render_sets.all_lines().filter(|(_, lines)| has_values(&lines.material)) {
        written += shaders.update_params(&RenderSets::lines_key(name, lines), &lines.material.params) as u32;
    }
    for (name, text) in visuals.render_sets.all_text().filter(|(_, text)| has_values(&text.material)) {
        written += shaders.update_params(&RenderSets::text_key(name, text), &text.material.params) as u32;
    }
    // The game sets these itself (ShaderLibrary::set_instance), any time.
    for key in fullscreen {
        shaders.prepare_fullscreen(key);
    }
    frame.log.values += written;
}

impl App {
    /// The 3D world's part of the frame before its plan's steps: every
    /// material placed (and which Fullscreen materials are ready, returned),
    /// the draw list, culling, and the sun's shadow maps.
    pub(crate) fn prepare_world_3d(&mut self, plan: &FramePlan, encoder: &mut wgpu::CommandEncoder) -> HashSet<String> {
        let preparing = crate::core::tooling::profile::scope("rec materials + draw list");
        let fullscreen_ready = {
            let _timed = crate::core::tooling::profile::scope("place materials");
            self.place_materials(plan)
        };
        {
            let _timed = crate::core::tooling::profile::scope("draw list");
            self.update_draw_list(plan);
        }
        drop(preparing);
        let culling = crate::core::tooling::profile::scope("rec culling");
        // What the camera sees of every model, for the scene passes' draws
        // (see render_pipeline::culling).
        if let (Some(list), true) = (&self.world3d.draw_list, self.scene_manager.cameras().is_some_and(|c| c.has_active_camera())) {
            let view_proj = self.frame.camera.local_view_proj();
            let drawn = &self.assets.models.drawn;
            let timestamps = self.frame.gpu_timer.compute_passes(crate::core::tooling::gpu_timer::Span::Cull);
            if !self.world3d.culling.run(&self.gpu.queue, encoder, view_proj, &list.culls, |model_ref| drawn.get(model_ref).map(|model| model.model.radius()), timestamps) {
                self.frame.gpu_timer.unmark(crate::core::tooling::gpu_timer::Span::Cull);
            }
        }
        self.frame.gpu_timer.mark(encoder, || "culling".to_owned());
        drop(culling);
        let shadows = crate::core::tooling::profile::scope("rec shadows");
        // The sun's shadow map, before anything reads it - once the
        // materials are placed, which says which meshes cast.
        self.render_shadow_pass(encoder);
        self.frame.gpu_timer.mark(encoder, || "shadows".to_owned());
        drop(shadows);
        fullscreen_ready
    }

    // Every model with an instance to draw, by its key.
    pub(super) fn drawn_models(&self) -> impl Iterator<Item = (&String, &ModelDataInstance)> {
        self.assets.models.drawn.iter().filter(|(_, model)| model.instance_count > 0)
    }

    // Renders into BlurRender's scene_color (an offscreen copy of the swapchain),
    // not the swapchain view itself - the UI pass needs something already-rendered
    // it can sample from for background_blur, and you can't read a texture that's
    // also the render target currently being written to. BlurRender::render blits
    // scene_color onto the real swapchain view right before the UI pass runs, so
    // this indirection is invisible for every scene not using background_blur.
    pub(crate) fn render_opaque_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let view = &self.frame.blur.scene_color.view;
        // No real camera to render from (see SceneCameras::has_active_camera)
        // - skip every model/skybox draw below, but still clear to the
        // environment's clear color rather than hardcoding black.
        let has_camera = self.scene_manager.cameras().is_some_and(|c| c.has_active_camera());
        let clear_color = self.current_sky().clear_color;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Opaque Render Pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Clear(clear_color))],
            // Reversed-Z: clear to 0.0 ("infinitely far") instead of 1.0.
            depth_stencil_attachment: depth_attachment(&self.frame.depth.texture.view, wgpu::LoadOp::Clear(0.0)),
            occlusion_query_set: None,
            timestamp_writes: self.frame.gpu_timer.render_pass(crate::core::tooling::gpu_timer::Span::Opaque),
        });

        if !has_camera {
            return;
        }

        // The sky is a cube around the camera, drawn as if infinitely far -
        // which only works with perspective: an orthographic lens would see
        // it as a small square. It gets the clear color behind it instead.
        let orthographic = self.scene_manager.cameras().is_some_and(|c| c.active().projection.is_orthographic());
        if let Some(skybox) = self.current_sky().skybox.as_ref().filter(|_| !orthographic) {
            skybox.render(&mut render_pass, &self.frame.camera.bind_group);
        }

        // A shader that reads this pass's depth (the ocean) draws in a later
        // pass instead, after the frame plan's CopyDepth - it can't read the
        // depth it's writing.
        self.draw_materials(&mut render_pass, "opaque");
    }

    // Same scene_color target as render_opaque_pass above, and for the same reason.
    pub(crate) fn render_transparent_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        // render_opaque_pass already cleared to black and drew nothing - see
        // its own comment on has_active_camera - nothing for this pass to add.
        if !self.scene_manager.cameras().is_some_and(|c| c.has_active_camera()) {
            return;
        }

        let view = &self.frame.blur.scene_color.view;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Transparent Render Pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: depth_attachment(&self.frame.depth.texture.view, wgpu::LoadOp::Load),
            occlusion_query_set: None,
            timestamp_writes: None,
        });

        self.draw_materials(&mut render_pass, "transparent");
    }

    /// A scene pass of the game's own (any name but "opaque" and
    /// "transparent" - a "water" pass, say): over the world drawn
    /// so far, against its depth - every model whose material's shader draws
    /// in `pass`.
    pub(crate) fn render_scene_pass(&mut self, encoder: &mut wgpu::CommandEncoder, pass: &str) {
        if !self.scene_manager.cameras().is_some_and(|c| c.has_active_camera()) {
            return;
        }
        let view = &self.frame.blur.scene_color.view;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Scene pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: depth_attachment(&self.frame.depth.texture.view, wgpu::LoadOp::Load),
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        self.draw_materials(&mut render_pass, pass);
    }

    /// Where each material in use is drawn this frame
    /// (`App::material_placements`), for `plan`'s scene passes - building
    /// any shader that isn't yet (see ShaderLibrary::placement) - and the
    /// plan's Fullscreen steps' materials made ready: the ones that can be
    /// used (the others draw engine/blit).
    ///
    /// Done again only when something it reads changed since the last time
    /// (see `materials_fingerprint`) - otherwise what it set up then is still
    /// right, and kept, with just the values that changed written.
    fn place_materials(&mut self, plan: &FramePlan) -> HashSet<String> {
        let changed = self.update_material_prints();
        let fingerprint = self.materials_fingerprint(plan);
        if let Some((_, ready)) = self.frame.placed.as_ref().filter(|(last, _)| *last == fingerprint) {
            let ready = ready.clone();
            let draws = node_materials(&self.scene_manager, &changed);
            update_material_values(&mut self.shaders, &mut self.frame, &self.visuals, &self.ui, &self.origin, &draws, &ready);
            return ready;
        }
        self.frame.log.setups += 1;
        self.frame.material_setup += 1;
        let ready = self.set_up_materials(plan);
        // Building shaders just now counted as a change: what's built after
        // it, not before, is what the next frame compares against.
        let fingerprint = self.materials_fingerprint(plan);
        self.frame.placed = Some((fingerprint, ready.clone()));
        ready
    }

    /// The active scene's nodes whose materials may have changed - touched
    /// since the last frame (see SceneNodes::take_touched), or changed since
    /// the instance sync - with their prints (SceneContent::material_prints)
    /// worked out again. A node that's gone has its print taken off. See
    /// docs/change_tracking.md.
    fn update_material_prints(&mut self) -> Vec<String> {
        let Some(content) = self.scene_manager.content_mut() else { return Vec::new() };
        let mut touched = content.nodes.take_touched();
        touched.extend(content.nodes.iter().filter(|node| node.draw_changed()).map(|node| node.id.clone()));
        let mut changed = Vec::with_capacity(touched.len());
        for id in touched {
            let print = content.nodes.get(&id).map(|node| node_material_print(node, &content.renderizable_instances));
            let old = match print {
                Some(print) => content.material_prints.insert(id.clone(), print),
                None => content.material_prints.remove(&id),
            };
            content.material_print_total = content.material_print_total.wrapping_sub(old.unwrap_or(0)).wrapping_add(print.unwrap_or(0));
            if print.is_some() {
                changed.push(id);
            }
        }
        changed
    }

    /// Everything `place_materials` reads, as one number: the frame plan's
    /// steps, every node's material (and the model it's drawn with), every
    /// drawn model and its materials, the UI's and the line and text
    /// sets' materials, and the shader library's changes - all but the
    /// materials' values. Anything added to
    /// what `set_up_materials` reads has to be added here too - or a change
    /// to it won't show until something else changes.
    ///
    /// The same whatever order maps hand their entries out in: each entry is
    /// hashed on its own, and the hashes added up.
    fn materials_fingerprint(&self, plan: &FramePlan) -> u64 {
        let mut total = hash_of(|hasher| {
            for step in &plan.steps {
                hash_step(step, hasher);
            }
            self.shaders.changes().hash(hasher);
        });
        // Every node's material, kept up to date by update_material_prints.
        if let Some(content) = self.scene_manager.content() {
            total = total.wrapping_add(content.material_print_total);
        }
        for (model_ref, model) in &self.assets.models.drawn {
            // Its stamp stands for its meshes: they're never others in the
            // same entry.
            total = total.wrapping_add(hash_of(|hasher| {
                (model_ref, model.stamp).hash(hasher);
                for (material, _) in &model.material_ranges {
                    material.hash(hasher);
                }
                for meshes in &model.run_meshes {
                    meshes.hash(hasher);
                }
            }));
        }
        for (key, material) in &self.ui.ui_rendering.materials {
            total = total.wrapping_add(hash_of(|hasher| {
                ("ui", key).hash(hasher);
                hash_material(material, hasher);
            }));
        }
        for (name, lines) in self.visuals.render_sets.all_lines() {
            total = total.wrapping_add(hash_of(|hasher| {
                ("lines", name).hash(hasher);
                hash_material(&lines.material, hasher);
            }));
        }
        for (name, text) in self.visuals.render_sets.all_text() {
            total = total.wrapping_add(hash_of(|hasher| {
                ("text", name).hash(hasher);
                hash_material(&text.material, hasher);
            }));
        }
        let visuals = &self.visuals.node_visuals;
        total = total.wrapping_add(hash_of(|hasher| ("node_visuals", visuals.uses_lines(), visuals.uses_text(), self.gizmos.renderer.as_ref().is_some_and(|renderer| renderer.uses_text())).hash(hasher)));
        total
    }

    /// Sets up every material in use - see `place_materials`.
    fn set_up_materials(&mut self, plan: &FramePlan) -> HashSet<String> {
        let passes: HashSet<String> = plan.steps.iter()
            .filter_map(|step| match step {
                FrameStep::Scene { pass } => Some(pass.clone()),
                _ => None,
            })
            .collect();
        // Every node's material instance - its shader and its own values -
        // and its meshes' (see InstanceData::mesh_materials).
        let mut mesh_keys: HashSet<String> = HashSet::new();
        // Textures loaded with the scene are ready; one a node spawned since
        // brought is loaded now, through the AssetManager.
        if let Some(content) = self.scene_manager.content() {
            let textures: Vec<String> = content.nodes.iter()
                .flat_map(render_bridge::draws)
                .filter_map(|draw| draw.material)
                .flat_map(|material| material.textures().cloned().collect::<Vec<_>>())
                .collect();
            self.assets.textures.load_missing(&self.gpu.device, &self.gpu.queue, textures.iter().map(String::as_str));
        }
        if let Some(content) = self.scene_manager.content() {
            for draw in content.nodes.iter().flat_map(render_bridge::draws) {
                let Some(material) = &draw.material else { continue };
                let material: &Material = material;
                let key = material.key(&draw.id);
                let params = origin_params(material, &self.origin);
                self.shaders.set_instance(&key, &material.shader, params.as_ref().unwrap_or(&material.params));
                self.shaders.set_instance_texture(&key, material.texture.as_deref());
                for (mesh, mesh_material) in &material.meshes {
                    let key = mesh_material.mesh_key(&draw.id, mesh);
                    let params = origin_params(mesh_material, &self.origin);
                    self.shaders.set_instance(&key, &mesh_material.shader, params.as_ref().unwrap_or(&mesh_material.params));
                    self.shaders.set_instance_texture(&key, mesh_material.texture.as_deref());
                    mesh_keys.insert(key);
                }
            }
        }
        let mut materials: HashSet<String> = self.assets.models.drawn.values()
            .flat_map(|model| model.material_ranges.iter().map(|(material, _)| material.clone()))
            .chain(mesh_keys)
            .collect();
        materials.insert(STANDARD.to_owned());
        self.frame.material_placements.clear();
        for material in &materials {
            let placement = self.shaders.placement(material, &passes);
            self.frame.material_placements.insert(material.clone(), placement);
        }
        // The Fullscreen steps' materials - and engine/blit, what they fall
        // back to.
        let mut fullscreen: HashSet<String> = plan.steps.iter()
            .filter_map(|step| match step {
                FrameStep::Fullscreen { shader } => Some(shader.clone()),
                _ => None,
            })
            .collect();
        fullscreen.insert(BLIT.to_owned());
        materials.extend(fullscreen.iter().cloned());
        // The 2D things' materials - the UI's (see UiRendering::materials),
        // each line and text set's - and the flashing magenta ones they fall
        // back to.
        let mut overlays: Vec<(String, Kind)> = Vec::new();
        for (key, material) in &self.ui.ui_rendering.materials {
            self.shaders.set_instance(key, &material.shader, &material.params);
            overlays.push((key.clone(), Kind::Ui));
        }
        for (name, lines) in self.visuals.render_sets.all_lines() {
            let key = RenderSets::lines_key(name, lines);
            self.shaders.set_instance(&key, &lines.material.shader, &lines.material.params);
            overlays.push((key, Kind::Lines));
        }
        for (name, text) in self.visuals.render_sets.all_text() {
            let key = RenderSets::text_key(name, text);
            self.shaders.set_instance(&key, &text.material.shader, &text.material.params);
            overlays.push((key, Kind::Text));
        }
        // The nodes' lines and text, once a scene has any.
        if self.visuals.node_visuals.uses_lines() {
            self.shaders.set_instance(NODE_LINES, THICK_LINES, &Default::default());
            overlays.push((NODE_LINES.to_owned(), Kind::Lines));
        }
        if self.visuals.node_visuals.uses_text() {
            self.shaders.set_instance(NODE_TEXT, SDF_TEXT, &Default::default());
            overlays.push((NODE_TEXT.to_owned(), Kind::Text));
        }
        // The gizmos' text, once there's been any.
        if self.gizmos.renderer.as_ref().is_some_and(|renderer| renderer.uses_text()) {
            self.shaders.set_instance(GIZMO_TEXT, SDF_TEXT, &Default::default());
            overlays.push((GIZMO_TEXT.to_owned(), Kind::Text));
        }
        materials.extend(overlays.iter().map(|(key, _)| key.clone()));
        materials.extend(["engine/ui_error", "engine/sdf_text_error", "engine/thick_lines_error"].map(str::to_owned));
        self.shaders.retain_instances(&materials);
        let ready: HashSet<String> = fullscreen.into_iter().filter(|key| self.shaders.prepare_fullscreen(key)).collect();
        self.frame.overlay_materials.clear();
        for (key, kind) in overlays {
            if let Some(drawn) = self.shaders.prepare_overlay(&key, kind) {
                self.frame.overlay_materials.insert(key, drawn);
            }
        }
        // The bind groups 0 of materials with their own (params, textures) -
        // one for each mesh texture they're drawn with.
        for (model_ref, model) in &self.assets.models.drawn {
            for meshes in model.model.mesh_lists.values() {
                for (mesh_key, mesh) in meshes {
                    let mut keys: Vec<&str> = model.material_ranges.iter().zip(&model.run_meshes)
                        .map(|((material, _), meshes)| run_mesh_material(meshes, mesh_key, material))
                        .collect();
                    keys.sort_unstable();
                    keys.dedup();
                    for key in keys {
                        let placed = self.frame.material_placements.get(key).is_some_and(|placement| *placement != Placement::Error);
                        if placed && self.shaders.has_group0(key) {
                            // Its own texture, when it has one, instead of the mesh's.
                            let diffuse = self.shaders.instance_texture(key)
                                .and_then(|path| self.assets.textures.get(path))
                                .map_or(&model.model.materials[mesh.material].diffuse_texture, |texture| &texture.texture);
                            self.shaders.prepare_group0(key, model_ref, mesh.material, diffuse);
                        }
                    }
                }
            }
        }
        ready
    }

    /// Draws, into `render_pass`, everything in the scene pass `pass` (see
    /// render_pipeline::draw_list).
    fn draw_materials(&self, render_pass: &mut wgpu::RenderPass<'_>, pass: &str) {
        render_pass.execute_bundles(self.world3d.draw_list.as_ref().and_then(|list| list.bundle(pass)));
    }

    /// The sun's shadow maps (see environment::shadows) - when
    /// it has shadows this frame. For each cascade: its still casters' map
    /// drawn again if what's in it changed, put back into the map read
    /// unless that already holds just it, and the moving casters in its box
    /// drawn over that.
    fn render_shadow_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if !self.environment.shadows.active {
            return;
        }
        // What the still casters' maps show - which casters, and what they're
        // drawn with - besides where each cascade is.
        let still = hash_of(|hasher| {
            self.world3d.shadow_casting.still_casters.hash(hasher);
            self.shaders.changes().hash(hasher);
            self.still_caster_materials().hash(hasher);
        });
        let keys: Vec<u64> = self.environment.shadows.cascades.iter().map(|cascade| cascade.placed ^ still).collect();
        let mut moved = Vec::with_capacity(keys.len());
        let (mut still_maps, mut restored_maps) = (0, 0);

        let shadows = &self.environment.shadows;
        for (index, cascade) in shadows.cascades.iter().enumerate() {
            let key = Some(keys[index]);
            if cascade.still_drawn != key {
                still_maps += 1;
                let mut render_pass = Self::begin_shadow_pass(encoder, &cascade.still_view, wgpu::LoadOp::Clear(1.0));
                self.draw_shadow_casters(&mut render_pass, cascade, true);
            }
            let moving = self.drawn_models().any(|(_, model)| model.shadow_runs.iter().any(|run| !run.still && cascade.sees(run.center, run.radius)));
            // Unless the map read already holds just the still casters' -
            // nothing moving was drawn over it, and they haven't changed:
            // a cleared pass, the still map put back, what moves over it.
            if moving || cascade.copied != key {
                restored_maps += 1;
                let mut render_pass = Self::begin_shadow_pass(encoder, &cascade.view, wgpu::LoadOp::Clear(1.0));
                render_pass.set_pipeline(&shadows.restore_pipeline);
                render_pass.set_bind_group(0, &shadows.restore_bind_group, &[]);
                render_pass.draw(0..3, index as u32..index as u32 + 1);
                if moving {
                    self.draw_shadow_casters(&mut render_pass, cascade, false);
                }
            }
            moved.push(moving);
        }
        for ((cascade, key), moving) in self.environment.shadows.cascades.iter_mut().zip(keys).zip(moved) {
            cascade.still_drawn = Some(key);
            cascade.copied = (!moving).then_some(key);
        }
        self.frame.log.still_maps += still_maps;
        self.frame.log.restored_maps += restored_maps;
    }

    /// What the still casters' materials change about their shadows, as one
    /// number: which each is drawn with, whether it can be, and the textures
    /// cutting shapes out. Not its values - see
    /// environment::shadows.
    fn still_caster_materials(&self) -> u64 {
        let mut total = 0u64;
        for (model_ref, model) in self.drawn_models().filter(|(_, model)| model.shadow_runs.iter().any(|run| run.still)) {
            let still = model.shadow_runs.iter().filter(|run| run.still);
            let runs = still.clone().map(|run| ("", &run.material));
            let meshes = still.flat_map(|run| run.meshes.iter().map(|(mesh, material)| (mesh.as_str(), material)));
            for (mesh, material) in runs.chain(meshes) {
                total = total.wrapping_add(hash_of(|hasher| {
                    let error = self.frame.material_placements.get(material).map(|placement| *placement == Placement::Error);
                    (model_ref, model.stamp, mesh, material, error, self.shaders.instance_texture(material)).hash(hasher);
                }));
            }
            // Which of the model's own textures a cut-out mesh is drawn with.
            for (mesh_key, mesh) in model.model.mesh_lists.values().flatten().filter(|(_, mesh)| mesh.alpha_mode == AlphaMode::Mask) {
                total = total.wrapping_add(hash_of(|hasher| (model_ref, mesh_key, mesh.material).hash(hasher)));
            }
        }
        total
    }

    fn begin_shadow_pass<'e>(encoder: &'e mut wgpu::CommandEncoder, view: &wgpu::TextureView, load: wgpu::LoadOp<f32>) -> wgpu::RenderPass<'e> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Shadow Pass"),
            color_attachments: &[],
            depth_stencil_attachment: depth_attachment(view, load),
            occlusion_query_set: None,
            timestamp_writes: None,
        })
    }

    /// The casters that held still (`still`) or the moving ones, that can
    /// fall in `cascade`'s box, into the shadow pass `render_pass`: every
    /// solid mesh and cut-out one (alpha mode Mask) whose material casts
    /// shadows (`casts_shadows`) - with its material's own vertex code if
    /// it moves vertices, else the shadow pass's own (leaving out what a
    /// cut-out one's texture leaves out).
    fn draw_shadow_casters(&self, render_pass: &mut wgpu::RenderPass<'_>, cascade: &Cascade, still: bool) {
        let shadows = &self.world3d.shadow_casting;
        // Drawn from the sun - bound where the camera goes; and the light
        // without the maps being drawn into.
        render_pass.set_bind_group(1, &cascade.bind_group, &[]);
        render_pass.set_bind_group(3, &self.frame.light.rendering_data.unshadowed_bind_group, &[]);
        let mut bound: Option<&wgpu::RenderPipeline> = None;
        for (model_ref, model_data) in self.drawn_models() {
            let mut runs = model_data.shadow_runs.iter().filter(|run| run.still == still && cascade.sees(run.center, run.radius)).peekable();
            if runs.peek().is_none() {
                continue;
            }
            render_pass.set_vertex_buffer(0, model_data.model.vertex_buffer.slice(..));
            render_pass.set_vertex_buffer(1, model_data.instance_buffer.slice(..));
            render_pass.set_index_buffer(model_data.model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for run in runs {
                for list in ["opaque", "transparent"] {
                    let Some(meshes) = model_data.model.mesh_lists.get(list) else { continue };
                    for (mesh_key, mesh) in meshes {
                        let cutout = mesh.alpha_mode == AlphaMode::Mask;
                        // See-through (blended) meshes don't cast - nor
                        // hidden ones.
                        if !mesh.visible || (list == "transparent" && !cutout) {
                            continue;
                        }
                        let key = run_mesh_material(&run.meshes, mesh_key, &run.material);
                        let Some(placement) = self.frame.material_placements.get(key) else { continue };
                        let error = *placement == Placement::Error;
                        if !error && !self.shaders.settings(key).is_none_or(|settings| settings.casts_shadows) {
                            continue;
                        }
                        // Its texture - the material's own, else the mesh's.
                        let own_texture = self.shaders.instance_texture(key).and_then(|path| self.assets.textures.get(path)).filter(|_| !error);
                        let texture = own_texture.map_or(&model_data.model.materials[mesh.material].bind_group, |texture| &texture.bind_group);
                        let (pipeline, group0) = match self.shaders.shadow_pipeline(key).filter(|_| !error) {
                            Some(pipeline) => {
                                let group0 = if self.shaders.has_group0(key) {
                                    let Some(group0) = self.shaders.group0(key, model_ref, mesh.material) else { continue };
                                    group0
                                } else {
                                    texture
                                };
                                (pipeline, group0)
                            }
                            None if cutout => (&shadows.cutout_pipeline, texture),
                            None => (&shadows.depth_pipeline, texture),
                        };
                        if !bound.is_some_and(|bound| std::ptr::eq(bound, pipeline)) {
                            render_pass.set_pipeline(pipeline);
                            bound = Some(pipeline);
                        }
                        render_pass.set_bind_group(0, group0, &[]);
                        render_pass.set_bind_group(2, &mesh.transform_bind_group, &[]);
                        render_pass.draw_indexed(mesh.first_index..mesh.first_index + mesh.num_elements, mesh.base_vertex, run.instances.clone());
                    }
                }
            }
        }
    }

    /// The debug views that are on (see `World3D::debug`), over the world
    /// drawn so far: its models' edges, then - in place of the world - its
    /// depth.
    pub(crate) fn draw_debug_views(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let crate::core::gpu::Gpu { device, config, .. } = &self.gpu;
        let crate::core::frame::Frame { blur, depth: depth_render, camera, .. } = &mut self.frame;
        let World3D { debug, wireframe, .. } = &mut self.world3d;
        let environment = &self.environment;
        if debug.wireframe && self.scene_manager.cameras().is_some_and(|cameras| cameras.has_active_camera()) {
            wireframe.draw(device, encoder, &blur.scene_color.view, &depth_render.texture.view, &camera.bind_group, &self.assets.models.drawn);
        }
        if debug.depth {
            depth_render.render(&blur.scene_color.view, encoder);
        }
        if environment.debug.shadows && environment.shadows.active {
            environment.shadows.draw_debug(encoder, &blur.scene_color.view, [config.width, config.height]);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn material_hash(material: &Material) -> u64 {
        hash_of(|hasher| hash_material(material, hasher))
    }

    #[test]
    fn one_part_of_an_object_takes_its_own_material_before_the_whole_objects() {
        // Sorted by name, as runs keep them
        let meshes = vec![("MFD".to_owned(), "bezel".to_owned()), ("MFD#prim20".to_owned(), "screen".to_owned())];
        assert_eq!(run_mesh_material(&meshes, "MFD#prim20", "jet"), "screen");
        assert_eq!(run_mesh_material(&meshes, "MFD#prim3", "jet"), "bezel");
        assert_eq!(run_mesh_material(&meshes, "MFD", "jet"), "bezel");
        assert_eq!(run_mesh_material(&meshes, "Wing", "jet"), "jet");
    }

    #[test]
    fn a_material_hashes_differently_once_its_setup_changes() {
        let base = Material::shader("hologram").param("tint", [1.0, 0.2, 0.2, 0.8]);
        assert_eq!(material_hash(&base), material_hash(&base.clone()));
        assert_eq!(material_hash(&base), material_hash(&base.clone().param("tint", [1.0, 0.2, 0.2, 0.9])), "a value is written on its own");
        assert_ne!(material_hash(&base), material_hash(&Material::shader("hologram")), "no values: the shader's shared material");
        assert_ne!(material_hash(&base), material_hash(&base.clone().texture("a.png")), "its texture");
        assert_ne!(material_hash(&Material::shader("hologram")), material_hash(&Material::shader("hologram").world_period(8.0)), "a period alone makes it the node's own");
        assert_ne!(material_hash(&base), material_hash(&Material::shader("glow").param("tint", [1.0, 0.2, 0.2, 0.8])), "the shader");
        assert_ne!(material_hash(&base), material_hash(&base.clone().mesh("Canopy", Material::shader("glass"))), "a mesh's material");
    }

}

/// `material`'s params with the floating origin's offset added, for a
/// shader whose pattern is fixed in the world (`Material::world_period`,
/// and engine/tiled in the world): where the scene's (0, 0, 0) is in the
/// world, modulo the period - None (its own params as they are) for any
/// other material, or while that offset is zero.
fn origin_params(material: &crate::scene_manager::node::properties::Material, origin: &crate::world_origin::WorldOrigin) -> Option<std::collections::BTreeMap<String, crate::core::shader_library::ParamValue>> {
    // engine/tiled's period is its tile size, in the world - read from its
    // params, so a tiled material from a data file, or one whose tile size
    // is changed while it's drawn (`Material::set`), is right too.
    let period = if material.shader == crate::core::shader_library::TILED {
        let first = |name: &str| material.params.get(name).and_then(|value| value.0.first().copied());
        if first("world").is_none_or(|world| world <= 0.5) {
            return None;
        }
        first("tile_size")?
    } else {
        material.world_period?
    };
    let offset = origin.wrapped(period);
    if offset == nalgebra::Vector3::zeros() {
        return None;
    }
    let mut params = material.params.clone();
    params.insert("origin_offset".to_owned(), [offset.x, offset.y, offset.z].into());
    Some(params)
}
