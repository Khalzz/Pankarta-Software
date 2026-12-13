//! What each scene pass draws, worked out once and kept: every mesh the pass
//! has to draw, recorded into a render bundle that's run again each frame
//! until something about it changes (see `App::update_draw_list`). Where
//! things are isn't part of it - that's in the instance buffers, written
//! every frame - and neither is which of them the camera sees: the draws are
//! indirect, their instance counts filled in by the frustum culling each
//! frame (see render_pipeline::culling).

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::app::App;
use crate::rendering::frame::{FramePlan, FrameStep};
use crate::rendering::instance_management::InstanceRaw;
use crate::rendering::models::textures::Texture;
use crate::rendering::render_pipeline::culling::{ArgList, ModelCull, CULL_FROM};
use crate::rendering::render_pipeline::render_pass::{material_runs, run_mesh_material};
use crate::rendering::shader_library::{Blend, Cull, PipelineKey, Placement};

const INSTANCE_SIZE: u64 = std::mem::size_of::<InstanceRaw>() as u64;

/// What one pass's bundle holds - see `record_pass`.
#[derive(Default)]
struct BundleCount<'a> {
    models: std::collections::HashSet<&'a str>,
    draws: u32,
    pipelines: u32,
    group0: u32,
    group2: u32,
    buffers: u32,
}

/// Every scene pass's draws - `Renderer::draw_list`.
pub(crate) struct DrawList {
    made_from: MadeFrom,
    passes: HashMap<String, PassDraws>,
    /// The culling of each model with enough instances for it (see
    /// CULL_FROM), by its key - what its draws read. The others are drawn
    /// straight from their instance buffers.
    pub(crate) culls: HashMap<String, ModelCull>,
}

/// What a draw list is recorded from - the same, and it's still right.
#[derive(PartialEq)]
struct MadeFrom {
    /// The material setup it's after (see App::place_materials) - a new one
    /// for any change to the frame plan, the shaders, which models there are
    /// or their materials.
    setup: u64,
    /// Which instances each model draws with each material, and which of its
    /// meshes are shown - as one number.
    models: u64,
    camera: wgpu::BindGroup,
    light: wgpu::BindGroup,
    transparent_light: wgpu::BindGroup,
}

/// One scene pass's draws - only there if it has any.
struct PassDraws {
    bundle: wgpu::RenderBundle,
    reads_depth: bool,
}

impl DrawList {
    /// The draws of the scene pass `pass` - None: it has none.
    pub fn bundle(&self, pass: &str) -> Option<&wgpu::RenderBundle> {
        self.passes.get(pass).map(|draws| &draws.bundle)
    }

    /// Whether anything the scene pass `pass` draws reads the depth so far
    /// (see ShaderLibrary::reads_depth).
    pub fn reads_depth(&self, pass: &str) -> bool {
        self.passes.get(pass).is_some_and(|draws| draws.reads_depth)
    }
}

impl App {
    /// Records the draws of `plan`'s scene passes again if anything they're
    /// made from changed - once the materials are placed. Anything added to
    /// what `record_pass` reads has to be in `MadeFrom` too.
    pub(crate) fn update_draw_list(&mut self, plan: &FramePlan) {
        let light = &self.renderer.light.rendering_data;
        let made_from = MadeFrom {
            setup: self.renderer.material_setup,
            models: self.drawn_models_key(),
            camera: self.renderer.camera_resources.bind_group.clone(),
            light: light.bind_group.clone(),
            // See-through meshes unshadowed, unless shadows fall on them
            // (Shadows::on_transparent).
            transparent_light: if self.renderer.shadows().on_transparent { &light.bind_group } else { &light.no_shadows_bind_group }.clone(),
        };
        if self.renderer.draw_list.as_ref().is_some_and(|list| list.made_from == made_from) {
            return;
        }
        let device = &self.renderer.device;
        let mut culls: HashMap<String, ModelCull> = self.drawn_models()
            .filter(|(_, model)| model.instance_count >= CULL_FROM)
            .map(|(model_ref, model)| (model_ref.clone(), ModelCull::new(device, model)))
            .collect();
        let mut args: HashMap<String, ArgList> = HashMap::new();
        let mut passes = HashMap::new();
        for step in &plan.steps {
            let FrameStep::Scene { pass } = step else { continue };
            if !passes.contains_key(pass) {
                if let Some(draws) = self.record_pass(pass, &made_from, &culls, &mut args) {
                    passes.insert(pass.clone(), draws);
                }
            }
        }
        for (model_ref, cull) in culls.iter_mut() {
            let Some(model) = self.assets.models.drawn.get(model_ref) else { continue };
            cull.finish(&self.renderer.device, &self.renderer.queue, &self.renderer.culling, &model.instance_buffer, args.remove(model_ref).unwrap_or_default());
        }
        self.renderer.draw_list = Some(DrawList { made_from, passes, culls });
        self.renderer.frame_log.draw_lists += 1;
    }

    /// See `MadeFrom::models`.
    fn drawn_models_key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for (_, model) in self.drawn_models() {
            (model.stamp, model.instance_count, model.shown_meshes).hash(&mut hasher);
            for (_, instances) in &model.material_ranges {
                instances.hash(&mut hasher);
            }
            for meshes in &model.run_meshes {
                meshes.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// Records every model's meshes whose material is placed in the scene
    /// pass `pass` (see `place_materials`): like engine/standard - solid
    /// meshes in "opaque", see-through ones in "transparent" -, all of them
    /// in the pass its shader names, or (with engine/error) in "opaque". A
    /// mesh's material is its run's own for it (`run_meshes`), else the
    /// run's.
    ///
    /// A model in `culls` draws each material run's seen instances, with the
    /// arguments added to the model's list in `args`; any other draws every
    /// instance of the run.
    fn record_pass(&self, pass: &str, made_from: &MadeFrom, culls: &HashMap<String, ModelCull>, args: &mut HashMap<String, ArgList>) -> Option<PassDraws> {
        let mut encoder = self.renderer.device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: Some(pass),
            color_formats: &[Some(self.renderer.config.format)],
            depth_stencil: Some(wgpu::RenderBundleDepthStencil { format: Texture::DEPTH_FORMAT, depth_read_only: false, stencil_read_only: true }),
            sample_count: 1,
            multiview: None,
        });
        // The same for every mesh this pass - set once. (wgpu keeps them bound
        // across pipeline changes, rebinding them itself where a pipeline's
        // layout needs it.)
        encoder.set_bind_group(1, &made_from.camera, &[]);
        encoder.set_bind_group(3, if pass == "transparent" { &made_from.transparent_light } else { &made_from.light }, &[]);
        // What's bound now - set again only when a mesh needs another.
        let mut bound_pipeline: Option<&wgpu::RenderPipeline> = None;
        let mut bound_group0: Option<&wgpu::BindGroup> = None;
        let (mut draws, mut reads_depth) = (false, false);
        // What the bundle holds, for the engine log: wgpu replays every one
        // of these on the CPU each frame it runs.
        let mut count = BundleCount::default();
        for (model_ref, model_data) in self.drawn_models() {
            let cull = culls.get(model_ref);
            let mut model_args = cull.map(|_| args.entry(model_ref.clone()).or_default());
            // Every mesh of the model draws from these - once per model, if
            // any does - and each run from its own seen instances.
            let mut buffers_set = false;
            let mut bound_instances: Option<std::ops::Range<u32>> = None;
            let runs: Vec<_> = material_runs(model_data).filter(|(_, instances, _)| !instances.is_empty()).collect();
            // Runs of one material sit next to each other in the instance
            // buffer (sorted by material, then mesh materials): a mesh drawn
            // with the same material in neighbouring runs is one draw over
            // all of them - only the meshes with materials of their own are
            // drawn run by run. Not for a culled model: its draw arguments
            // are per run.
            let mut group_start = 0;
            while group_start < runs.len() {
                let material = runs[group_start].0;
                let mut group_end = group_start + 1;
                while cull.is_none() && group_end < runs.len() && runs[group_end].0 == material {
                    group_end += 1;
                }
                let group = group_start..group_end;
                group_start = group_end;
                for list in ["opaque", "transparent"] {
                    let Some(meshes) = model_data.model.mesh_lists.get(list) else { continue };
                    for (mesh_key, mesh) in meshes.iter().filter(|(_, mesh)| mesh.visible) {
                        let mut span = group.start;
                        while span < group.end {
                            let key = run_mesh_material(runs[span].2, mesh_key, material);
                            let mut span_end = span + 1;
                            while span_end < group.end && run_mesh_material(runs[span_end].2, mesh_key, material) == key {
                                span_end += 1;
                            }
                            let run = span;
                            let instances = runs[span].1.start..runs[span_end - 1].1.end;
                            span = span_end;
                            let Some(placement) = self.renderer.material_placements.get(key) else { continue };
                            let Some((single, double, shell)) = self.mesh_pipelines(key, placement, pass, list) else { continue };
                            let Some(single) = self.renderer.shaders.pipeline(key, placement, single) else { continue };
                            let double = double.and_then(|pipeline| self.renderer.shaders.pipeline(key, placement, pipeline));
                            let shell = shell.and_then(|pipeline| self.renderer.shaders.pipeline(key, placement, pipeline));
                            let error = *placement == Placement::Error;
                            // Its own bind group 0 (params, textures), or the
                            // mesh's (just its texture).
                            let own_texture = self.renderer.shaders.instance_texture(key).and_then(|path| self.assets.textures.get(path));
                            let group0 = if !error && self.renderer.shaders.has_group0(key) {
                                let Some(group0) = self.renderer.shaders.group0(key, model_ref, mesh.material) else { continue };
                                group0
                            } else if let (false, Some(texture)) = (error, own_texture) {
                                &texture.bind_group
                            } else {
                                &model_data.model.materials[mesh.material].bind_group
                            };
                            if !buffers_set {
                                encoder.set_vertex_buffer(0, model_data.model.vertex_buffer.slice(..));
                                encoder.set_index_buffer(model_data.model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                                buffers_set = true;
                                count.buffers += 2;
                            }
                            if bound_instances.as_ref() != Some(&instances) {
                                count.buffers += 1;
                                encoder.set_vertex_buffer(1, match cull {
                                    Some(cull) => cull.run_instances(run),
                                    None => model_data.instance_buffer.slice(instances.start as u64 * INSTANCE_SIZE..instances.end as u64 * INSTANCE_SIZE),
                                });
                                bound_instances = Some(instances.clone());
                            }
                            if bound_group0 != Some(group0) {
                                encoder.set_bind_group(0, group0, &[]);
                                bound_group0 = Some(group0);
                                count.group0 += 1;
                            }
                            encoder.set_bind_group(2, &mesh.transform_bind_group, &[]);
                            count.group2 += 1;
                            count.models.insert(model_ref.as_str());
                            let mut draw = |pipeline| {
                                if bound_pipeline != Some(pipeline) {
                                    encoder.set_pipeline(pipeline);
                                    bound_pipeline = Some(pipeline);
                                    count.pipelines += 1;
                                }
                                count.draws += 1;
                                let indices = mesh.first_index..mesh.first_index + mesh.num_elements;
                                match (cull, model_args.as_deref_mut()) {
                                    (Some(cull), Some(model_args)) => {
                                        if let Some(offset) = cull.add_draw(model_args, run, indices, mesh.base_vertex) {
                                            encoder.draw_indexed_indirect(&cull.args, offset);
                                        }
                                    }
                                    _ => encoder.draw_indexed(indices, mesh.base_vertex, 0..instances.len() as u32),
                                }
                            };
                            match (mesh.double_sided, shell, double) {
                                // A see-through shell: its far side, then its near.
                                (true, Some(shell), _) => {
                                    draw(shell);
                                    draw(single);
                                }
                                (true, None, Some(double)) => draw(double),
                                _ => draw(single),
                            }
                            draws = true;
                            reads_depth |= !error && self.renderer.shaders.reads_depth(key);
                        }
                    }
                }
            }
        }
        if draws {
            log::debug!(
                "draw list \"{pass}\": {} models, {} draws, {} pipeline changes, {} mesh texture/params groups, {} mesh transform groups, {} buffer changes",
                count.models.len(), count.draws, count.pipelines, count.group0, count.group2, count.buffers,
            );
        }
        draws.then(|| PassDraws { bundle: encoder.finish(&wgpu::RenderBundleDescriptor { label: Some(pass) }), reads_depth })
    }

    /// Which pipelines the material `key`, placed like `placement`, draws a
    /// mesh of the list `list` with in the pass `pass` - single-sided,
    /// double-sided, and a double-sided see-through shell's far side - or
    /// None when it doesn't draw it here.
    fn mesh_pipelines(&self, key: &str, placement: &Placement, pass: &str, list: &str) -> Option<(PipelineKey, Option<PipelineKey>, Option<PipelineKey>)> {
        let pipeline = |cull, depth_write, blend| PipelineKey { cull, depth_write, blend };
        match (placement, pass, list) {
            (Placement::ByMesh, "opaque", "opaque") => Some((pipeline(Cull::Back, true, Blend::Alpha), Some(pipeline(Cull::None, true, Blend::Alpha)), None)),
            (Placement::ByMesh, "transparent", "transparent") => Some((pipeline(Cull::Back, false, Blend::Alpha), None, Some(pipeline(Cull::Front, false, Blend::Alpha)))),
            (Placement::Pass(own), _, _) if own == pass => {
                let settings = self.renderer.shaders.settings(key)?;
                Some((pipeline(settings.cull, settings.depth_write, settings.blend()), Some(pipeline(Cull::None, settings.depth_write, settings.blend())), None))
            }
            (Placement::Error, "opaque", _) => Some((pipeline(Cull::Back, true, Blend::None), Some(pipeline(Cull::None, true, Blend::None)), None)),
            _ => None,
        }
    }
}
