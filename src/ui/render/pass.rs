//! Drawing the UI: one render pass per slice (`UiPass`) - boxes, images,
//! then text, the on-top layers' over the rest.

use crate::core::app::App;
use crate::physics::debug_draw::DebugTarget;
use crate::core::gpu::color_attachment;
use crate::core::shader_library::Overlay;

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

impl App {
    // Physics debug lines and UI/text share this pass since they're both drawn on top,
    // without a depth buffer, gated on there being UI geometry to draw at all.
    // `which` splits the main layer from the on-top pass (see UiPass).
    // `frame` is the texture behind `view`, when it's the screen: with an
    // on-top pass to draw (a modal), what's been drawn so far - world
    // and HUD - is copied and blurred first, so that layer's blur shows the
    // HUD behind it instead of painting the bare world over it.
    pub(crate) fn render_ui_pass(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, which: UiPass, frame: Option<&wgpu::Texture>) {
        // The gizmos, under the UI - at the first UI step only (see
        // gizmos::renderer). `frame` is there when `view` is the
        // screen, whose depth can hide them.
        self.render_gizmos(encoder, view, frame.is_some());
        // The debug lines and faces are drawn here too - with no UI, still.
        let debug_drawing = !self.gizmos.lines.is_empty() || self.physics.has_debug_drawing();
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
        let captured = self.frame.blur.blur_backdrop(encoder, frame);
        if !captured {
            // Can't copy the screen - the scene's blur, as before.
            self.frame.blur.blur_scene(encoder);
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

        // The game's lines, and the physics debug view (drawn by physics -
        // see physics::debug_draw), under the UI.
        if lines {
            let crate::core::gpu::Gpu { device, queue, config, .. } = &self.gpu;
            let light = &self.frame.light;
            let camera_slot = &self.frame.camera;
            let crate::gizmos::Gizmos { line_renderer, lines, .. } = &mut self.gizmos;
            let target = DebugTarget {
                device,
                queue,
                color_format: config.format,
                light_layout: &light.rendering_data.bind_group_layout,
                camera_layout: &camera_slot.bind_group_layout,
                light: &light.rendering_data.bind_group,
                camera: &camera_slot.bind_group,
            };
            self.physics.draw_debug(&target, &mut render_pass);
            if let Some(line_renderer) = line_renderer {
                line_renderer.draw(device, queue, &mut render_pass, &light.rendering_data.bind_group, &camera_slot.bind_group, &[lines]);
            }
        }

        // Main-pass quads, then main-pass text, THEN the on-top pass's quads and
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
        // Pictures asked to be under the boxes (see UiNode::behind_boxes) first
        if which != UiPass::OnTop {
            self.draw_ui_images(&mut render_pass, true);
        }
        if which != UiPass::OnTop && main_index_count > 0 {
            self.draw_ui_boxes(&mut render_pass, 0, main_index_count, false);
        }

        // The rest of the pictures, over the boxes.
        if which != UiPass::OnTop {
            self.draw_ui_images(&mut render_pass, false);
        }

        // Render text (text renderer handles empty content gracefully)
        if which != UiPass::OnTop {
            self.ui.text.text_renderer.render(&self.ui.text.text_atlas, &self.ui.text.viewport, &mut render_pass).unwrap();
        }

        if which != UiPass::Main && self.ui.ui_rendering.num_indices > main_index_count {
            self.draw_ui_boxes(&mut render_pass, main_index_count, self.ui.ui_rendering.num_indices, on_top_backdrop);
        }

        if which != UiPass::Main {
            self.ui.text.text_renderer_on_top.render(&self.ui.text.text_atlas, &self.ui.text.viewport, &mut render_pass).unwrap();
        }
    }

    /// One draw call per distinct image - see Ui::build_image_draws - of the ones drawn behind the boxes
    /// (`behind`, see `UiNode::behind_boxes`) or of the rest. Not itself split into a main/on-top pair (nothing on
    /// top uses Image content today).
    fn draw_ui_images(&self, render_pass: &mut wgpu::RenderPass<'_>, behind: bool) {
        if self.ui.image_draws.iter().all(|draw| draw.behind != behind) {
            return;
        }
        render_pass.set_vertex_buffer(0, self.ui.image_vertex_buffer.slice(..));
        render_pass.set_index_buffer(self.ui.image_index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        for draw in self.ui.image_draws.iter().filter(|draw| draw.behind == behind) {
            let material = self.frame.overlay_materials.get(&draw.material).and_then(|key| self.shaders.overlay(key, Overlay::UiImage));
            if let (Some(image), Some((pipeline, material))) = (self.assets.images.get(&draw.path), material) {
                render_pass.set_pipeline(pipeline);
                render_pass.set_bind_group(0, material, &[]);
                render_pass.set_bind_group(1, &self.frame.camera.bind_group, &[]);
                render_pass.set_bind_group(2, &image.bind_group, &[]);
                render_pass.set_bind_group(3, &self.frame.light.rendering_data.bind_group, &[]);
                render_pass.draw_indexed(draw.indices.clone(), draw.base_vertex, 0..1);
            }
        }
    }

    /// Draws the UI's boxes `from..to` (indices), one draw call for each run
    /// of the same material (see UiRendering::runs). `backdrop`: blurred
    /// boxes sample BlurRender::backdrop instead of the bare world.
    fn draw_ui_boxes(&self, render_pass: &mut wgpu::RenderPass<'_>, from: u32, to: u32, backdrop: bool) {
        render_pass.set_vertex_buffer(0, self.ui.ui_rendering.vertex_buffer.slice(..));
        render_pass.set_index_buffer(self.ui.ui_rendering.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        render_pass.set_bind_group(1, &self.frame.camera.bind_group, &[]);
        let blur = if backdrop { &self.ui.blur_bind_group_on_top } else { &self.ui.blur_bind_group };
        render_pass.set_bind_group(2, blur, &[]);
        render_pass.set_bind_group(3, &self.frame.light.rendering_data.bind_group, &[]);
        for (range, key) in self.ui.ui_rendering.runs_between(from, to) {
            let Some((pipeline, material)) = self.frame.overlay_materials.get(key).and_then(|key| self.shaders.overlay(key, Overlay::UiBox)) else { continue };
            render_pass.set_pipeline(pipeline);
            render_pass.set_bind_group(0, material, &[]);
            render_pass.draw_indexed(range, 0, 0..1);
        }
    }
}
