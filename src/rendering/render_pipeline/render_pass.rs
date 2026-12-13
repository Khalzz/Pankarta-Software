use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use gltf::material::AlphaMode;
use wgpu::RenderPassDepthStencilAttachment;

use crate::app::App;
use crate::rendering::lines::Lines;
use crate::rendering::renderer::Renderer;
use crate::rendering::frame::{FramePlan, FrameStep};
use crate::rendering::instance_management::{mesh_material, ModelDataInstance};
use crate::rendering::render_pipeline::shadow_renderer::Cascade;
use crate::rendering::render_sets::RenderSets;
use crate::rendering::gizmos::renderer::GIZMO_TEXT;
use crate::rendering::node_visuals::{NODE_LINES, NODE_TEXT};
use crate::rendering::shader_library::{Kind, Overlay, Placement, BLIT, SDF_TEXT, STANDARD, THICK_LINES};
use crate::scene_manager::manager::SceneManager;
use crate::scene_manager::node::properties::Material;
use crate::scene_manager::render_bridge::{self, Draw};
use crate::rendering::ui::ui::Ui;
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
/// draws the mesh `mesh_key` with: the mesh's own, else `material`.
pub(super) fn run_mesh_material<'a>(meshes: &'a [(String, String)], mesh_key: &str, material: &'a str) -> &'a str {
    mesh_material(meshes, mesh_base_name(mesh_key)).unwrap_or(material)
}

/// What `hashing` writes into a fresh hasher, as one number.
fn hash_of(hashing: impl FnOnce(&mut DefaultHasher)) -> u64 {
    let mut hasher = DefaultHasher::new();
    hashing(&mut hasher);
    hasher.finish()
}

/// What `step` is - its kind and what it names - into `hasher`.
fn hash_step(step: &FrameStep, hasher: &mut DefaultHasher) {
    std::mem::discriminant(step).hash(hasher);
    match step {
        FrameStep::Scene { pass } => pass.hash(hasher),
        FrameStep::Target { name, clear } => (name, clear).hash(hasher),
        FrameStep::Lines { set } | FrameStep::Text { set } => set.hash(hasher),
        FrameStep::Ui { layer } => (*layer as u8).hash(hasher),
        FrameStep::Fullscreen { shader } => shader.hash(hasher),
        FrameStep::Custom { name, .. } => name.hash(hasher),
        FrameStep::CopyDepth | FrameStep::Particles | FrameStep::Nodes3D | FrameStep::Nodes2D | FrameStep::EndTarget => {}
    }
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

/// Everything the active scene's nodes draw with a material of their own.
fn node_materials(scenes: &SceneManager) -> Vec<Draw<'_>> {
    scenes.content().into_iter()
        .flat_map(|content| content.nodes.iter())
        .flat_map(render_bridge::draws)
        .filter(|draw| draw.material.is_some())
        .collect()
}

/// Writes the values (params) that changed since they were last written, of
/// every material set up - for a frame where nothing else about them did.
/// `draws`: what the nodes draw (see `node_materials`); `fullscreen`:
/// the Fullscreen steps' materials that are ready.
fn update_material_values(renderer: &mut Renderer, ui: &Ui, origin: &WorldOrigin, draws: &[Draw], fullscreen: &HashSet<String>) {
    let shaders = &mut renderer.shaders;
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
    for (name, lines) in renderer.render_sets.all_lines().filter(|(_, lines)| has_values(&lines.material)) {
        written += shaders.update_params(&RenderSets::lines_key(name, lines), &lines.material.params) as u32;
    }
    for (name, text) in renderer.render_sets.all_text().filter(|(_, text)| has_values(&text.material)) {
        written += shaders.update_params(&RenderSets::text_key(name, text), &text.material.params) as u32;
    }
    // The game sets these itself (ShaderLibrary::set_instance), any time.
    for key in fullscreen {
        shaders.prepare_fullscreen(key);
    }
    renderer.frame_log.values += written;
}

pub(crate) fn color_attachment(view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        resolve_target: None,
        ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
    })
}

pub(crate) fn depth_attachment(view: &wgpu::TextureView, load: wgpu::LoadOp<f32>) -> Option<RenderPassDepthStencilAttachment<'_>> {
    Some(RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Store }),
        stencil_ops: None,
    })
}

impl App {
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
    fn render_opaque_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let view = &self.renderer.blur.scene_color.view;
        // No real camera to render from (see SceneCameras::has_active_camera)
        // - skip every model/skybox draw below, but still clear to the
        // environment's clear color rather than hardcoding black.
        // App::sync_no_camera_message puts the actual "Add a camera to the
        // scene" text up via the separate UI pass, which still runs normally
        // on top of whatever this clears to (and suppresses itself while a
        // scene loads - see its own comment).
        let has_camera = self.scene_manager.cameras().is_some_and(|c| c.has_active_camera());
        let clear_color = self.current_environment().clear_color;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Opaque Render Pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Clear(clear_color))],
            // Reversed-Z: clear to 0.0 ("infinitely far") instead of 1.0.
            depth_stencil_attachment: depth_attachment(&self.renderer.depth_render.texture.view, wgpu::LoadOp::Clear(0.0)),
            occlusion_query_set: None,
            timestamp_writes: self.renderer.gpu_timer.render_pass(crate::tooling::gpu_timer::Span::Opaque),
        });

        if !has_camera {
            return;
        }

        // The sky is a cube around the camera, drawn as if infinitely far -
        // which only works with perspective: an orthographic lens would see
        // it as a small square. It gets the clear color behind it instead.
        let orthographic = self.scene_manager.cameras().is_some_and(|c| c.active().projection.is_orthographic());
        if let Some(skybox) = self.current_environment().skybox.as_ref().filter(|_| !orthographic) {
            skybox.render(&mut render_pass, &self.renderer.camera_resources.bind_group);
        }

        // A shader that reads this pass's depth (the ocean) draws in a later
        // pass instead, after the frame plan's CopyDepth - it can't read the
        // depth it's writing.
        self.draw_materials(&mut render_pass, "opaque");
    }

    // Same scene_color target as render_opaque_pass above, and for the same reason.
    fn render_transparent_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        // render_opaque_pass already cleared to black and drew nothing - see
        // its own comment on has_active_camera - nothing for this pass to add.
        if !self.scene_manager.cameras().is_some_and(|c| c.has_active_camera()) {
            return;
        }

        let view = &self.renderer.blur.scene_color.view;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Transparent Render Pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: depth_attachment(&self.renderer.depth_render.texture.view, wgpu::LoadOp::Load),
            occlusion_query_set: None,
            timestamp_writes: None,
        });

        self.draw_materials(&mut render_pass, "transparent");
    }

    /// A scene pass of the game's own (any name but "opaque" and
    /// "transparent" - a "water" pass, say): over the world drawn
    /// so far, against its depth - every model whose material's shader draws
    /// in `pass`.
    fn render_scene_pass(&mut self, encoder: &mut wgpu::CommandEncoder, pass: &str) {
        if !self.scene_manager.cameras().is_some_and(|c| c.has_active_camera()) {
            return;
        }
        let view = &self.renderer.blur.scene_color.view;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Scene pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: depth_attachment(&self.renderer.depth_render.texture.view, wgpu::LoadOp::Load),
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
        // Walked once for both - a node's draws take some working out.
        let draws = node_materials(&self.scene_manager);
        let fingerprint = self.materials_fingerprint(plan, &draws);
        if let Some((_, ready)) = self.renderer.placed.as_ref().filter(|(last, _)| *last == fingerprint) {
            let ready = ready.clone();
            update_material_values(&mut self.renderer, &self.ui, &self.origin, &draws, &ready);
            return ready;
        }
        drop(draws);
        self.renderer.frame_log.setups += 1;
        self.renderer.material_setup += 1;
        let ready = self.set_up_materials(plan);
        // Building shaders just now counted as a change: what's built after
        // it, not before, is what the next frame compares against.
        let fingerprint = self.materials_fingerprint(plan, &node_materials(&self.scene_manager));
        self.renderer.placed = Some((fingerprint, ready.clone()));
        ready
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
    fn materials_fingerprint(&self, plan: &FramePlan, draws: &[Draw]) -> u64 {
        let mut total = hash_of(|hasher| {
            for step in &plan.steps {
                hash_step(step, hasher);
            }
            self.renderer.shaders.changes().hash(hasher);
        });
        if let Some(content) = self.scene_manager.content() {
            for draw in draws {
                let Some(material) = &draw.material else { continue };
                total = total.wrapping_add(hash_of(|hasher| {
                    draw.id.hash(hasher);
                    hash_material(material, hasher);
                    content.renderizable_instances.get(&draw.id).map(|instance| &instance.model_ref).hash(hasher);
                }));
            }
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
        for (name, lines) in self.renderer.render_sets.all_lines() {
            total = total.wrapping_add(hash_of(|hasher| {
                ("lines", name).hash(hasher);
                hash_material(&lines.material, hasher);
            }));
        }
        for (name, text) in self.renderer.render_sets.all_text() {
            total = total.wrapping_add(hash_of(|hasher| {
                ("text", name).hash(hasher);
                hash_material(&text.material, hasher);
            }));
        }
        let visuals = &self.renderer.node_visuals;
        total = total.wrapping_add(hash_of(|hasher| ("node_visuals", visuals.uses_lines(), visuals.uses_text(), self.renderer.gizmo_renderer.uses_text()).hash(hasher)));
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
            self.assets.textures.load_missing(&self.renderer.device, &self.renderer.queue, textures.iter().map(String::as_str));
        }
        if let Some(content) = self.scene_manager.content() {
            for draw in content.nodes.iter().flat_map(render_bridge::draws) {
                let Some(material) = &draw.material else { continue };
                let material: &Material = material;
                let key = material.key(&draw.id);
                let params = origin_params(material, &self.origin);
                self.renderer.shaders.set_instance(&key, &material.shader, params.as_ref().unwrap_or(&material.params));
                self.renderer.shaders.set_instance_texture(&key, material.texture.as_deref());
                for (mesh, mesh_material) in &material.meshes {
                    let key = mesh_material.mesh_key(&draw.id, mesh);
                    let params = origin_params(mesh_material, &self.origin);
                    self.renderer.shaders.set_instance(&key, &mesh_material.shader, params.as_ref().unwrap_or(&mesh_material.params));
                    self.renderer.shaders.set_instance_texture(&key, mesh_material.texture.as_deref());
                    mesh_keys.insert(key);
                }
            }
        }
        let mut materials: HashSet<String> = self.assets.models.drawn.values()
            .flat_map(|model| model.material_ranges.iter().map(|(material, _)| material.clone()))
            .chain(mesh_keys)
            .collect();
        materials.insert(STANDARD.to_owned());
        self.renderer.material_placements.clear();
        for material in &materials {
            let placement = self.renderer.shaders.placement(material, &passes);
            self.renderer.material_placements.insert(material.clone(), placement);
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
            self.renderer.shaders.set_instance(key, &material.shader, &material.params);
            overlays.push((key.clone(), Kind::Ui));
        }
        for (name, lines) in self.renderer.render_sets.all_lines() {
            let key = RenderSets::lines_key(name, lines);
            self.renderer.shaders.set_instance(&key, &lines.material.shader, &lines.material.params);
            overlays.push((key, Kind::Lines));
        }
        for (name, text) in self.renderer.render_sets.all_text() {
            let key = RenderSets::text_key(name, text);
            self.renderer.shaders.set_instance(&key, &text.material.shader, &text.material.params);
            overlays.push((key, Kind::Text));
        }
        // The nodes' lines and text, once a scene has any.
        if self.renderer.node_visuals.uses_lines() {
            self.renderer.shaders.set_instance(NODE_LINES, THICK_LINES, &Default::default());
            overlays.push((NODE_LINES.to_owned(), Kind::Lines));
        }
        if self.renderer.node_visuals.uses_text() {
            self.renderer.shaders.set_instance(NODE_TEXT, SDF_TEXT, &Default::default());
            overlays.push((NODE_TEXT.to_owned(), Kind::Text));
        }
        // The gizmos' text, once there's been any.
        if self.renderer.gizmo_renderer.uses_text() {
            self.renderer.shaders.set_instance(GIZMO_TEXT, SDF_TEXT, &Default::default());
            overlays.push((GIZMO_TEXT.to_owned(), Kind::Text));
        }
        materials.extend(overlays.iter().map(|(key, _)| key.clone()));
        materials.extend(["engine/ui_error", "engine/sdf_text_error", "engine/thick_lines_error"].map(str::to_owned));
        self.renderer.shaders.retain_instances(&materials);
        let ready: HashSet<String> = fullscreen.into_iter().filter(|key| self.renderer.shaders.prepare_fullscreen(key)).collect();
        self.renderer.overlay_materials.clear();
        for (key, kind) in overlays {
            if let Some(drawn) = self.renderer.shaders.prepare_overlay(&key, kind) {
                self.renderer.overlay_materials.insert(key, drawn);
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
                        let placed = self.renderer.material_placements.get(key).is_some_and(|placement| *placement != Placement::Error);
                        if placed && self.renderer.shaders.has_group0(key) {
                            // Its own texture, when it has one, instead of the mesh's.
                            let diffuse = self.renderer.shaders.instance_texture(key)
                                .and_then(|path| self.assets.textures.get(path))
                                .map_or(&model.model.materials[mesh.material].diffuse_texture, |texture| &texture.texture);
                            self.renderer.shaders.prepare_group0(key, model_ref, mesh.material, diffuse);
                        }
                    }
                }
            }
        }
        ready
    }

    /// Runs the Fullscreen material `key` (see ShaderLibrary::prepare_fullscreen)
    /// over all of `view`.
    fn draw_fullscreen(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, key: &str) {
        let Some((pipeline, bind_group)) = self.renderer.shaders.fullscreen(key) else { return };
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Fullscreen pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.set_bind_group(1, &self.renderer.light.rendering_data.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Draws, into `render_pass`, everything in the scene pass `pass` (see
    /// render_pipeline::draw_list).
    fn draw_materials(&self, render_pass: &mut wgpu::RenderPass<'_>, pass: &str) {
        render_pass.execute_bundles(self.renderer.draw_list.as_ref().and_then(|list| list.bundle(pass)));
    }

    /// The sun's shadow maps (see render_pipeline::shadow_renderer) - when
    /// it has shadows this frame. For each cascade: its still casters' map
    /// drawn again if what's in it changed, put back into the map read
    /// unless that already holds just it, and the moving casters in its box
    /// drawn over that.
    fn render_shadow_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if !self.renderer.shadows.active {
            return;
        }
        // What the still casters' maps show - which casters, and what they're
        // drawn with - besides where each cascade is.
        let still = hash_of(|hasher| {
            self.renderer.shadows.still_casters.hash(hasher);
            self.renderer.shaders.changes().hash(hasher);
            self.still_caster_materials().hash(hasher);
        });
        let keys: Vec<u64> = self.renderer.shadows.cascades.iter().map(|cascade| cascade.placed ^ still).collect();
        let mut moved = Vec::with_capacity(keys.len());
        let (mut still_maps, mut restored_maps) = (0, 0);

        let shadows = &self.renderer.shadows;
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
        for ((cascade, key), moving) in self.renderer.shadows.cascades.iter_mut().zip(keys).zip(moved) {
            cascade.still_drawn = Some(key);
            cascade.copied = (!moving).then_some(key);
        }
        self.renderer.frame_log.still_maps += still_maps;
        self.renderer.frame_log.restored_maps += restored_maps;
    }

    /// What the still casters' materials change about their shadows, as one
    /// number: which each is drawn with, whether it can be, and the textures
    /// cutting shapes out. Not its values - see
    /// render_pipeline::shadow_renderer.
    fn still_caster_materials(&self) -> u64 {
        let mut total = 0u64;
        for (model_ref, model) in self.drawn_models().filter(|(_, model)| model.shadow_runs.iter().any(|run| run.still)) {
            let still = model.shadow_runs.iter().filter(|run| run.still);
            let runs = still.clone().map(|run| ("", &run.material));
            let meshes = still.flat_map(|run| run.meshes.iter().map(|(mesh, material)| (mesh.as_str(), material)));
            for (mesh, material) in runs.chain(meshes) {
                total = total.wrapping_add(hash_of(|hasher| {
                    let error = self.renderer.material_placements.get(material).map(|placement| *placement == Placement::Error);
                    (model_ref, model.stamp, mesh, material, error, self.renderer.shaders.instance_texture(material)).hash(hasher);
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
        let shadows = &self.renderer.shadows;
        // Drawn from the sun - bound where the camera goes; and the light
        // without the maps being drawn into.
        render_pass.set_bind_group(1, &cascade.bind_group, &[]);
        render_pass.set_bind_group(3, &self.renderer.light.rendering_data.unshadowed_bind_group, &[]);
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
                        let Some(placement) = self.renderer.material_placements.get(key) else { continue };
                        let error = *placement == Placement::Error;
                        if !error && !self.renderer.shaders.settings(key).is_none_or(|settings| settings.casts_shadows) {
                            continue;
                        }
                        // Its texture - the material's own, else the mesh's.
                        let own_texture = self.renderer.shaders.instance_texture(key).and_then(|path| self.assets.textures.get(path)).filter(|_| !error);
                        let texture = own_texture.map_or(&model_data.model.materials[mesh.material].bind_group, |texture| &texture.bind_group);
                        let (pipeline, group0) = match self.renderer.shaders.shadow_pipeline(key).filter(|_| !error) {
                            Some(pipeline) => {
                                let group0 = if self.renderer.shaders.has_group0(key) {
                                    let Some(group0) = self.renderer.shaders.group0(key, model_ref, mesh.material) else { continue };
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

    // Particles and trails (see ParticleRenderer) - after everything solid
    // and see-through, so they blend over all of it. The update (compute)
    // pass runs first, then the scene's depth - everything drawn so far - is
    // snapshotted for their soft fading (any pass before reading the depth is
    // done with its own copy by then).
    fn render_particle_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if !self.particles.has_work() || !self.scene_manager.cameras().is_some_and(|c| c.has_active_camera()) {
            return;
        }
        self.particles.simulate(encoder);
        self.renderer.depth_render.snapshot_depth(encoder);

        let view = &self.renderer.blur.scene_color.view;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Particle Render Pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: depth_attachment(&self.renderer.depth_render.texture.view, wgpu::LoadOp::Load),
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        self.particles.draw(&mut render_pass, &self.renderer.camera_resources.bind_group);
    }

    // Physics debug lines and UI/text share this pass since they're both drawn on top,
    // without a depth buffer, gated on there being UI geometry to draw at all.
    // `which` splits the main layer from the always-on-top one (see UiPass).
    // `frame` is the texture behind `view`, when it's the screen: with an
    // always-on-top layer to draw (a modal), what's been drawn so far - world
    // and HUD - is copied and blurred first, so that layer's blur shows the
    // HUD behind it instead of painting the bare world over it.
    fn render_ui_pass(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, which: UiPass, frame: Option<&wgpu::Texture>) {
        // The gizmos, under the UI - at the first UI step only (see
        // rendering::gizmos::renderer). `frame` is there when `view` is the
        // screen, whose depth can hide them.
        self.render_gizmos(encoder, view, frame.is_some());
        // The debug lines and faces are drawn here too - with no UI, still.
        let debug_drawing = !self.renderer.lines.is_empty() || !self.physics.lines().is_empty() || !self.physics.faces().is_empty();
        if self.ui.ui_rendering.num_indices == 0 && self.ui.image_draws.is_empty() && !debug_drawing {
            return;
        }
        // ui_rendering.uses_blur is only the on-top layer's by now (see
        // App::prepare_ui_content) - no blurred node there, nothing to copy.
        let has_on_top = self.ui.ui_rendering.num_indices > self.ui.ui_rendering.main_index_count;
        let on_top_blurs = has_on_top && self.ui.ui_rendering.uses_blur;
        let Some(frame) = frame.filter(|_| which != UiPass::Main && on_top_blurs) else {
            self.draw_ui_layers(encoder, view, which, which != UiPass::Main, false);
            return;
        };
        if which == UiPass::All {
            self.draw_ui_layers(encoder, view, UiPass::Main, true, false);
        }
        let captured = self.renderer.blur.blur_backdrop(encoder, frame);
        if !captured {
            // Can't copy the screen - the scene's blur, as before.
            self.renderer.blur.blur_scene(encoder);
        }
        self.draw_ui_layers(encoder, view, UiPass::OnTop, which == UiPass::OnTop, captured);
    }

    /// One render pass of the UI's `which` layer(s) - with the physics debug
    /// lines under it when `lines`, and the on-top layer's blur sampling
    /// BlurRender::backdrop when `on_top_backdrop`.
    fn draw_ui_layers(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, which: UiPass, lines: bool, on_top_backdrop: bool) {
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("UI Render Pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });

        // The game's lines (and the physics debug view's), under the UI.
        if lines {
            let Renderer { line_renderer, face_renderer, lines, device, queue, light, camera_resources, .. } = &mut self.renderer;
            // Only what's on is in them (see PhysicsWorld::draw_colliders).
            let physics: &Lines = self.physics.lines();
            face_renderer.draw(device, queue, &mut render_pass, &light.rendering_data.bind_group, &camera_resources.bind_group, self.physics.faces());
            line_renderer.draw(device, queue, &mut render_pass, &light.rendering_data.bind_group, &camera_resources.bind_group, &[lines, physics]);
        }

        // Main-pass quads, then main-pass text, THEN always_on_top's quads and
        // text (see UiRendering::main_index_count / TextRendering::
        // text_renderer_on_top's own doc comments) - text is a wholly separate
        // draw pass from these quads (glyphon, not the Ui shaders below), so
        // without this split every node's text ended up in one shared final
        // pass with no z-order relative to a quad drawn after it: a modal's
        // opaque background quad could correctly land above a panel behind it,
        // while that same panel's *text* still rendered on top of the modal
        // regardless, since all text - modal's and panel's alike - drew after
        // all quads unconditionally.
        let main_index_count = self.ui.ui_rendering.main_index_count;
        if which != UiPass::OnTop && main_index_count > 0 {
            self.draw_ui_boxes(&mut render_pass, 0, main_index_count, false);
        }

        // One draw call per distinct image - see Ui::build_image_draws. Not
        // itself split into a main/on-top pair (nothing always_on_top uses
        // Image content today), so it renders as one batch here, same relative
        // position (after the main pass's quads, before the on-top pass) it
        // always has.
        if which != UiPass::OnTop && !self.ui.image_draws.is_empty() {
            render_pass.set_vertex_buffer(0, self.ui.image_vertex_buffer.slice(..));
            render_pass.set_index_buffer(self.ui.image_index_buffer.slice(..), wgpu::IndexFormat::Uint16);
            for draw in &self.ui.image_draws {
                let material = self.renderer.overlay_materials.get(&draw.material).and_then(|key| self.renderer.shaders.overlay(key, Overlay::UiImage));
                if let (Some(image), Some((pipeline, material))) = (self.assets.images.get(&draw.path), material) {
                    render_pass.set_pipeline(pipeline);
                    render_pass.set_bind_group(0, material, &[]);
                    render_pass.set_bind_group(1, &self.renderer.camera_resources.bind_group, &[]);
                    render_pass.set_bind_group(2, &image.bind_group, &[]);
                    render_pass.set_bind_group(3, &self.renderer.light.rendering_data.bind_group, &[]);
                    render_pass.draw_indexed(draw.indices.clone(), draw.base_vertex, 0..1);
                }
            }
        }

        // Render text (text renderer handles empty content gracefully)
        if which != UiPass::OnTop {
            self.ui.text.text_renderer.render(&self.ui.text.text_atlas, &self.renderer.glyphon.viewport, &mut render_pass).unwrap();
        }

        if which != UiPass::Main && self.ui.ui_rendering.num_indices > main_index_count {
            self.draw_ui_boxes(&mut render_pass, main_index_count, self.ui.ui_rendering.num_indices, on_top_backdrop);
        }

        if which != UiPass::Main {
            self.ui.text.text_renderer_on_top.render(&self.ui.text.text_atlas, &self.renderer.glyphon.viewport, &mut render_pass).unwrap();
        }
    }

    /// Draws the UI's boxes `from..to` (indices), one draw call for each run
    /// of the same material (see UiRendering::runs). `backdrop`: blurred
    /// boxes sample BlurRender::backdrop instead of the bare world.
    fn draw_ui_boxes(&self, render_pass: &mut wgpu::RenderPass<'_>, from: u32, to: u32, backdrop: bool) {
        render_pass.set_vertex_buffer(0, self.ui.ui_rendering.vertex_buffer.slice(..));
        render_pass.set_index_buffer(self.ui.ui_rendering.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        render_pass.set_bind_group(1, &self.renderer.camera_resources.bind_group, &[]);
        let blur = if backdrop { &self.ui.blur_bind_group_on_top } else { &self.ui.blur_bind_group };
        render_pass.set_bind_group(2, blur, &[]);
        render_pass.set_bind_group(3, &self.renderer.light.rendering_data.bind_group, &[]);
        for (range, key) in self.ui.ui_rendering.runs_between(from, to) {
            let Some((pipeline, material)) = self.renderer.overlay_materials.get(key).and_then(|key| self.renderer.shaders.overlay(key, Overlay::UiBox)) else { continue };
            render_pass.set_pipeline(pipeline);
            render_pass.set_bind_group(0, material, &[]);
            render_pass.draw_indexed(range, 0, 0..1);
        }
    }

    /// Draws this frame's plan (`App::frame_plan` - the scene's) - see
    /// engine::rendering::frame.
    pub(crate) fn render_scene_passes(&mut self, encoder: &mut wgpu::CommandEncoder, screen_texture: &wgpu::Texture, view: &wgpu::TextureView) {
        let mut plan = std::mem::take(&mut self.renderer.frame_plan);
        self.run_frame_plan(&mut plan, encoder, screen_texture, view);
        self.renderer.frame_plan = plan;
    }

    /// Runs `plan`'s steps in order, onto `screen` (or the target a step
    /// switched to). A step naming something that doesn't exist is skipped,
    /// and said once.
    fn run_frame_plan(&mut self, plan: &mut FramePlan, encoder: &mut wgpu::CommandEncoder, screen_texture: &wgpu::Texture, screen: &wgpu::TextureView) {
        // The image the steps draw into - the screen, or a named target's (a
        // fresh view, so it can be borrowed while `self` is in use).
        let mut target: Option<wgpu::TextureView> = None;
        let mut missing = Vec::new();
        let preparing = crate::tooling::profile::scope("rec materials + draw list");
        let fullscreen_ready = {
            let _timed = crate::tooling::profile::scope("place materials");
            self.place_materials(plan)
        };
        {
            let _timed = crate::tooling::profile::scope("draw list");
            self.update_draw_list(plan);
        }
        drop(preparing);
        let culling = crate::tooling::profile::scope("rec culling");
        // What the camera sees of every model, for the scene passes' draws
        // (see render_pipeline::culling).
        if let (Some(list), true) = (&self.renderer.draw_list, self.scene_manager.cameras().is_some_and(|c| c.has_active_camera())) {
            let view_proj = nalgebra::Matrix4::from(self.renderer.camera_resources.uniform.view_proj);
            let drawn = &self.assets.models.drawn;
            let timestamps = self.renderer.gpu_timer.compute_passes(crate::tooling::gpu_timer::Span::Cull);
            if !self.renderer.culling.run(&self.renderer.queue, encoder, view_proj, &list.culls, |model_ref| drawn.get(model_ref).map(|model| model.model.radius()), timestamps) {
                self.renderer.gpu_timer.unmark(crate::tooling::gpu_timer::Span::Cull);
            }
        }
        self.renderer.gpu_timer.mark(encoder, || "culling".to_owned());
        drop(culling);
        let shadows = crate::tooling::profile::scope("rec shadows");
        // The sun's shadow map, before anything reads it - once the
        // materials are placed, which says which meshes cast.
        self.render_shadow_pass(encoder);
        self.renderer.gpu_timer.mark(encoder, || "shadows".to_owned());
        drop(shadows);
        // The scene blurred for the UI's frosted panels - once, before the
        // first UI step, once the world's drawn. Only when something reads
        // it: a blurred main-layer node, or a Fullscreen shader reading
        // "blurred" (last frame's, so it's kept up every frame).
        let fullscreen_reads_blur = plan.steps.iter().any(|step| matches!(step, FrameStep::Fullscreen { shader }
            if fullscreen_ready.contains(shader) && self.renderer.shaders.settings(shader).is_some_and(|settings| settings.inputs.iter().any(|input| input == "blurred"))));
        let mut blurred = false;
        // Whether a scene pass has something to draw this frame - one that
        // doesn't is skipped (starting and ending a render pass costs
        // something on every backend even when empty), and so is a depth copy
        // no pass after it needs. "opaque" always runs: it clears the frame
        // and draws the sky.
        let has_camera = self.scene_manager.cameras().is_some_and(|c| c.has_active_camera());
        let list = self.renderer.draw_list.as_ref().filter(|_| has_camera);
        let draws: Vec<bool> = plan.steps.iter().map(|step| matches!(step, FrameStep::Scene { pass } if list.is_some_and(|list| list.bundle(pass).is_some()))).collect();
        let last_depth_reader = plan.steps.iter().rposition(|step| matches!(step, FrameStep::Scene { pass } if pass != "opaque" && list.is_some_and(|list| list.reads_depth(pass))));
        // The debug views go over the world once it's all drawn - after its
        // last scene pass.
        let last_scene = plan.steps.iter().rposition(|step| matches!(step, FrameStep::Scene { .. }));
        for (index, step) in plan.steps.iter().enumerate() {
            if Some(index) == last_scene.map(|last| last + 1) {
                self.draw_debug_views(encoder);
            }
            let view = target.as_ref().unwrap_or(screen);
            let _timed = crate::tooling::profile::named_scope(|| format!("rec {}", step.name()));
            match step {
                FrameStep::Scene { pass } => match pass.as_str() {
                    "opaque" => self.render_opaque_pass(encoder),
                    _ if !draws[index] => {}
                    "transparent" => self.render_transparent_pass(encoder),
                    _ => self.render_scene_pass(encoder, pass),
                },
                // Before the passes that read it - copy_texture_to_texture
                // isn't valid mid-pass. Only when a scene pass after it draws
                // something that reads it (`reads: [Depth]`) - a full-screen
                // copy isn't free.
                FrameStep::CopyDepth => {
                    if last_depth_reader.is_some_and(|reader| reader > index) {
                        self.renderer.depth_render.snapshot_depth(encoder);
                    }
                }
                FrameStep::Particles => self.render_particle_pass(encoder),
                FrameStep::Nodes3D => self.render_nodes_3d(encoder, view, target.is_some()),
                FrameStep::Nodes2D => self.render_nodes_2d(encoder, view),
                FrameStep::Target { name, clear } => match self.renderer.targets.get(name) {
                    Some(image) => {
                        let view = image.texture.create_view(&wgpu::TextureViewDescriptor::default());
                        if *clear {
                            self.clear_target(encoder, &view);
                        }
                        target = Some(view);
                    }
                    None => missing.push(format!("target \"{name}\" doesn't exist (see Renderer::add_target)")),
                },
                FrameStep::EndTarget => target = None,
                FrameStep::Lines { set } => {
                    if !self.draw_line_set(encoder, view, set) {
                        missing.push(format!("line set \"{set}\" doesn't exist"));
                    }
                }
                FrameStep::Text { set } => {
                    if !self.draw_text_set(encoder, view, set) {
                        missing.push(format!("text set \"{set}\" doesn't exist"));
                    }
                }
                FrameStep::Ui { layer } => {
                    // The always-on-top layer blurs the screen as drawn so
                    // far - not while drawing into another target, where it
                    // falls back to the scene's blur.
                    let frame = if target.is_none() { Some(screen_texture) } else { None };
                    let rendering = &self.ui.ui_rendering;
                    let needs_blur = fullscreen_reads_blur
                        || (*layer != UiPass::OnTop && rendering.main_uses_blur)
                        || (*layer != UiPass::Main && rendering.uses_blur && frame.is_none());
                    if needs_blur && !blurred {
                        self.renderer.blur.blur_scene(encoder);
                        blurred = true;
                    }
                    self.render_ui_pass(encoder, view, *layer, frame);
                }
                // A shader over the whole target - or, if it can't be used,
                // the scene plain (engine/blit; why is said once).
                FrameStep::Fullscreen { shader } => {
                    let key = if fullscreen_ready.contains(shader) { shader.as_str() } else { BLIT };
                    self.draw_fullscreen(encoder, view, key);
                }
                FrameStep::Custom { run, .. } => run(self, encoder, view),
            }
            self.renderer.gpu_timer.mark(encoder, || step.name());
        }
        if last_scene == Some(plan.steps.len() - 1) {
            self.draw_debug_views(encoder);
        }
        for what in missing {
            plan.report(what);
        }
    }

    /// The debug views that are on (see `Renderer::debug`), over the world
    /// drawn so far: its models' edges, then - in place of the world - its
    /// depth.
    fn draw_debug_views(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Renderer { debug, wireframe, device, blur, depth_render, camera_resources, shadows, config, .. } = &mut self.renderer;
        if debug.wireframe && self.scene_manager.cameras().is_some_and(|cameras| cameras.has_active_camera()) {
            wireframe.draw(device, encoder, &blur.scene_color.view, &depth_render.texture.view, &camera_resources.bind_group, &self.assets.models.drawn);
        }
        if debug.depth {
            depth_render.render(&blur.scene_color.view, encoder);
        }
        if debug.shadows && shadows.active {
            shadows.draw_debug(encoder, &blur.scene_color.view, [config.width, config.height]);
        }
    }

    /// Draws the line set `set` into `view`, over what's there - false if
    /// there's no such set. Nothing when it's empty.
    fn draw_line_set(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, set: &str) -> bool {
        let camera_position = self.scene_manager.cameras().map(|c| c.active().camera.position()).unwrap_or_else(nalgebra::Point3::origin);
        let screen = [self.window.pixel_size.width as f32, self.window.pixel_size.height as f32];
        let Some(lines) = self.renderer.render_sets.get_lines_mut(set) else { return false };
        if lines.is_empty() {
            return true;
        }
        let key = RenderSets::lines_key(set, lines);
        let Some(material) = self.renderer.overlay_materials.get(&key).and_then(|key| self.renderer.shaders.overlay(key, Overlay::Lines)) else { return true };
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Line set pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        lines.draw(
            &self.renderer.device,
            &self.renderer.queue,
            &mut render_pass,
            material,
            &self.renderer.camera_resources.bind_group,
            &self.renderer.light.rendering_data.bind_group,
            [camera_position.x, camera_position.y, camera_position.z],
            screen,
        );
        true
    }

    /// Draws the SDF text set `set` into `view`, over what's there - false
    /// if there's no such set. Nothing when it's empty.
    fn draw_text_set(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, set: &str) -> bool {
        let camera_position = self.scene_manager.cameras().map(|c| c.active().camera.position()).unwrap_or_else(nalgebra::Point3::origin);
        let screen = [self.window.pixel_size.width as f32, self.window.pixel_size.height as f32];
        let Some(text) = self.renderer.render_sets.get_text_mut(set) else { return false };
        if text.is_empty() {
            return true;
        }
        let key = RenderSets::text_key(set, text);
        let Some(material) = self.renderer.overlay_materials.get(&key).and_then(|key| self.renderer.shaders.overlay(key, Overlay::Text)) else { return true };
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Text set pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        text.draw(
            &self.renderer.device,
            &self.renderer.queue,
            &mut render_pass,
            material,
            &self.renderer.camera_resources.bind_group,
            &self.renderer.light.rendering_data.bind_group,
            [camera_position.x, camera_position.y, camera_position.z],
            screen,
        );
        true
    }

    /// Clears one of the game's targets (see Renderer::add_target) to
    /// transparent, before this frame's steps draw into it.
    fn clear_target(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Target clear"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT))],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
    }
}

/// Which slice of the UI a step draws: all of it, the main pass (everything
/// under the lowest blocking layer - see `App::prepare_ui_content`), or the
/// on-top pass (with the physics debug lines) - so a frame plan can put something between them,
/// like the play scene's G-force effects over its HUD but under its menus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UiPass {
    All,
    Main,
    OnTop,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material_hash(material: &Material) -> u64 {
        hash_of(|hasher| hash_material(material, hasher))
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

    #[test]
    fn a_plan_step_hashes_by_what_it_is_and_names() {
        let step_hash = |step: &FrameStep| hash_of(|hasher| hash_step(step, hasher));
        let water = FrameStep::Scene { pass: "water".into() };
        assert_eq!(step_hash(&water), step_hash(&FrameStep::Scene { pass: "water".into() }));
        assert_ne!(step_hash(&water), step_hash(&FrameStep::Scene { pass: "lava".into() }));
        assert_ne!(step_hash(&FrameStep::Particles), step_hash(&FrameStep::Nodes2D));
        assert_ne!(step_hash(&FrameStep::Target { name: "hud".into(), clear: true }), step_hash(&FrameStep::Target { name: "hud".into(), clear: false }));
    }
}

/// `material`'s params with the floating origin's offset added, for a
/// shader whose pattern is fixed in the world (`Material::world_period`,
/// and engine/tiled in the world): where the scene's (0, 0, 0) is in the
/// world, modulo the period - None (its own params as they are) for any
/// other material, or while that offset is zero.
fn origin_params(material: &crate::scene_manager::node::properties::Material, origin: &crate::world_origin::WorldOrigin) -> Option<std::collections::BTreeMap<String, crate::rendering::shader_library::ParamValue>> {
    // engine/tiled's period is its tile size, in the world - read from its
    // params, so a tiled material from a data file, or one whose tile size
    // is changed while it's drawn (`Material::set`), is right too.
    let period = if material.shader == crate::rendering::shader_library::TILED {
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
