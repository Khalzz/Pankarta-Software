//! Running the frame plan: each step in order, onto the screen or a target
//! the plan switched to - every system's own drawing called for its steps
//! (see core::frame::plan).

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::core::app::App;
use crate::core::frame::{FramePlan, FrameStep};
use crate::core::gpu::color_attachment;
use crate::core::shader_library::BLIT;
use crate::ui::render::pass::UiPass;

/// What `hashing` writes into a fresh hasher, as one number.
pub(crate) fn hash_of(hashing: impl FnOnce(&mut DefaultHasher)) -> u64 {
    let mut hasher = DefaultHasher::new();
    hashing(&mut hasher);
    hasher.finish()
}

/// What `step` is - its kind and what it names - into `hasher`.
pub(crate) fn hash_step(step: &FrameStep, hasher: &mut DefaultHasher) {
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

impl App {
    /// Draws this frame's plan (`App::frame_plan` - the scene's) - see
    /// engine::core::frame.
    pub(crate) fn render_scene_passes(&mut self, encoder: &mut wgpu::CommandEncoder, screen_texture: &wgpu::Texture, view: &wgpu::TextureView) {
        let mut plan = std::mem::take(&mut self.frame.plan);
        self.run_frame_plan(&mut plan, encoder, screen_texture, view);
        self.frame.plan = plan;
    }

    /// Runs `plan`'s steps in order, onto `screen` (or the target a step
    /// switched to). A step naming something that doesn't exist is skipped,
    /// and said once.
    fn run_frame_plan(&mut self, plan: &mut FramePlan, encoder: &mut wgpu::CommandEncoder, screen_texture: &wgpu::Texture, screen: &wgpu::TextureView) {
        // The image the steps draw into - the screen, or a named target's (a
        // fresh view, so it can be borrowed while `self` is in use).
        let mut target: Option<wgpu::TextureView> = None;
        // A target with a size of its own (see Frame::add_sized_target): what
        // screen-space sets drawn into it measure their pixels in.
        let mut sized: Option<(u32, u32)> = None;
        let mut missing = Vec::new();
        let fullscreen_ready = self.prepare_world_3d(plan, encoder);
        // The scene blurred for the UI's frosted panels - once, before the
        // first UI step, once the world's drawn. Only when something reads
        // it: a blurred main-layer node, or a Fullscreen shader reading
        // "blurred" (last frame's, so it's kept up every frame).
        let fullscreen_reads_blur = plan.steps.iter().any(|step| matches!(step, FrameStep::Fullscreen { shader }
            if fullscreen_ready.contains(shader) && self.shaders.settings(shader).is_some_and(|settings| settings.inputs.iter().any(|input| input == "blurred"))));
        let mut blurred = false;
        // Whether a scene pass has something to draw this frame - one that
        // doesn't is skipped (starting and ending a render pass costs
        // something on every backend even when empty), and so is a depth copy
        // no pass after it needs. "opaque" always runs: it clears the frame
        // and draws the sky.
        let has_camera = self.scene_manager.cameras().is_some_and(|c| c.has_active_camera());
        let list = self.world3d.draw_list.as_ref().filter(|_| has_camera);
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
            let _timed = crate::core::tooling::profile::named_scope(|| format!("rec {}", step.name()));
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
                        self.frame.depth.snapshot_depth(encoder);
                    }
                }
                FrameStep::Particles => self.render_particle_pass(encoder),
                FrameStep::Nodes3D => self.render_nodes_3d(encoder, view, target.is_some()),
                FrameStep::Nodes2D => self.render_nodes_2d(encoder, view),
                FrameStep::Target { name, clear } => match self.frame.targets.get(name) {
                    Some(image) => {
                        let view = image.texture.create_view(&wgpu::TextureViewDescriptor::default());
                        if *clear {
                            self.clear_target(encoder, &view);
                        }
                        target = Some(view);
                        sized = self.frame.sized.get(name).copied();
                    }
                    None => missing.push(format!("target \"{name}\" doesn't exist (see Frame::add_target)")),
                },
                FrameStep::EndTarget => {
                    target = None;
                    sized = None;
                }
                FrameStep::Lines { set } => {
                    if !self.draw_line_set(encoder, view, set, sized) {
                        missing.push(format!("line set \"{set}\" doesn't exist"));
                    }
                }
                FrameStep::Text { set } => {
                    if !self.draw_text_set(encoder, view, set, sized) {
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
                        self.frame.blur.blur_scene(encoder);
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
            self.frame.gpu_timer.mark(encoder, || step.name());
        }
        if last_scene == Some(plan.steps.len() - 1) {
            self.draw_debug_views(encoder);
        }
        for what in missing {
            plan.report(what);
        }
    }

    /// Runs the Fullscreen material `key` (see ShaderLibrary::prepare_fullscreen)
    /// over all of `view`.
    pub(crate) fn draw_fullscreen(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, key: &str) {
        let Some((pipeline, bind_group)) = self.shaders.fullscreen(key) else { return };
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Fullscreen pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.set_bind_group(1, &self.frame.light.rendering_data.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Clears one of the game's targets (see Frame::add_target) to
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

#[cfg(test)]
mod tests {
    use super::*;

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
