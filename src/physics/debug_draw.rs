//! Drawing the physics debug view - the lines and faces `draw_gizmos` put
//! together this frame, with renderers of physics' own (see
//! docs/engine_structure.md: each system draws its own debug view).

use crate::gizmos::lines::{FaceRenderer, LineRenderer};
use crate::physics::PhysicsWorld;

/// The physics debug view's own line and face renderers. Its own because a
/// `LineRenderer` keeps one buffer: two draws with one in the same pass
/// would leave both showing the second's lines.
pub(crate) struct DebugDraw {
    lines: LineRenderer,
    faces: FaceRenderer,
}

/// What drawing the debug view needs from the frame.
pub(crate) struct DebugTarget<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub color_format: wgpu::TextureFormat,
    pub light_layout: &'a wgpu::BindGroupLayout,
    pub camera_layout: &'a wgpu::BindGroupLayout,
    pub light: &'a wgpu::BindGroup,
    pub camera: &'a wgpu::BindGroup,
}

impl PhysicsWorld {
    /// Whether there's anything of the debug view to draw this frame.
    pub(crate) fn has_debug_drawing(&self) -> bool {
        !self.lines().is_empty() || !self.faces().is_empty()
    }

    /// Draws this frame's debug lines and faces into `render_pass` - its
    /// renderers made the first time there's something to draw.
    pub(crate) fn draw_debug(&mut self, target: &DebugTarget, render_pass: &mut wgpu::RenderPass<'_>) {
        if !self.has_debug_drawing() {
            return;
        }
        let draw = self.debug_draw.get_or_insert_with(|| DebugDraw {
            lines: LineRenderer::new(target.device, target.color_format, target.light_layout, target.camera_layout),
            faces: FaceRenderer::new(target.device, target.color_format, target.light_layout, target.camera_layout),
        });
        draw.faces.draw(target.device, target.queue, render_pass, target.light, target.camera, &self.faces);
        draw.lines.draw(target.device, target.queue, render_pass, target.light, target.camera, &[&self.lines]);
    }
}
