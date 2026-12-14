//! The particles' own step of the frame (`FrameStep::Particles`).

use crate::core::app::App;
use crate::core::gpu::{color_attachment, depth_attachment};

impl App {
    // Particles and trails (see ParticleRenderer) - after everything solid
    // and see-through, so they blend over all of it. The update (compute)
    // pass runs first, then the scene's depth - everything drawn so far - is
    // snapshotted for their soft fading (any pass before reading the depth is
    // done with its own copy by then).
    pub(crate) fn render_particle_pass(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if !self.particles.has_work() || !self.scene_manager.cameras().is_some_and(|c| c.has_active_camera()) {
            return;
        }
        self.particles.simulate(encoder);
        self.frame.depth.snapshot_depth(encoder);

        let view = &self.frame.blur.scene_color.view;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Particle Render Pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: depth_attachment(&self.frame.depth.texture.view, wgpu::LoadOp::Load),
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        self.particles.draw(&mut render_pass, &self.renderer.camera_resources.bind_group);
    }
}
