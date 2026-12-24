//! Named sets of thick lines and SDF text - what a frame plan's `Lines` and
//! `Text` steps draw (see engine::core::frame).
//!
//! A scene registers the sets it uses when it starts (`App::add_line_set`,
//! `App::add_text_set`), fills them every frame by name, and puts steps for
//! them in its frame plan. They're dropped when the scene ends, so the next
//! one starts with none.

use std::collections::HashMap;

use crate::core::gpu::color_attachment;
use crate::core::shader_library::Overlay;

use super::sdf_text::SdfText;
use super::thick_lines::ThickLines;

#[derive(Default)]
pub struct RenderSets {
    lines: HashMap<String, ThickLines>,
    text: HashMap<String, SdfText>,
}

impl RenderSets {
    pub fn insert_lines(&mut self, name: &str, lines: ThickLines) {
        self.lines.insert(name.to_owned(), lines);
    }

    pub fn insert_text(&mut self, name: &str, text: SdfText) {
        self.text.insert(name.to_owned(), text);
    }

    /// The line set `name`. It has to be registered - a scene only uses the
    /// sets it registered itself, so a missing one is a mistake in the code.
    pub fn lines(&mut self, name: &str) -> &mut ThickLines {
        self.lines.get_mut(name).unwrap_or_else(|| panic!("line set \"{name}\" isn't registered - add it with App::add_line_set when the scene starts"))
    }

    /// The text set `name` (see `lines`).
    pub fn text(&mut self, name: &str) -> &mut SdfText {
        self.text.get_mut(name).unwrap_or_else(|| panic!("text set \"{name}\" isn't registered - add it with App::add_text_set when the scene starts"))
    }

    /// The line set `name`, if there is one.
    pub fn get_lines_mut(&mut self, name: &str) -> Option<&mut ThickLines> {
        self.lines.get_mut(name)
    }

    /// The text set `name`, if there is one.
    pub fn get_text_mut(&mut self, name: &str) -> Option<&mut SdfText> {
        self.text.get_mut(name)
    }

    /// Every line set, by name.
    pub fn all_lines(&self) -> impl Iterator<Item = (&String, &ThickLines)> {
        self.lines.iter()
    }

    /// Every text set, by name.
    pub fn all_text(&self) -> impl Iterator<Item = (&String, &SdfText)> {
        self.text.iter()
    }

    /// The material key of the line set `name` with `lines`' material (see
    /// Material::key).
    pub fn lines_key(name: &str, lines: &ThickLines) -> String {
        lines.material.key(&format!("lines:{name}"))
    }

    /// The material key of the text set `name` with `text`'s material.
    pub fn text_key(name: &str, text: &SdfText) -> String {
        text.material.key(&format!("text:{name}"))
    }

    /// Moves every set's world-space lines and text by `shift`, for the
    /// floating origin (see `WorldOrigin`).
    pub(crate) fn shift_origin(&mut self, device: &wgpu::Device, shift: nalgebra::Vector3<f32>) {
        for lines in self.lines.values_mut() {
            lines.shift_origin(device, shift);
        }
        for text in self.text.values_mut() {
            text.shift_origin(shift);
        }
    }

    /// Drops every set - the scene's ending.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.text.clear();
    }
}

impl crate::core::app::App {
    /// Draws the line set `set` into `view`, over what's there - false if
    /// there's no such set. Nothing when it's empty.
    pub(crate) fn draw_line_set(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, set: &str, size: Option<(u32, u32)>) -> bool {
        let camera_position = self.scene_manager.cameras().map(|c| c.active().camera.position()).unwrap_or_else(nalgebra::Point3::origin);
        // Screen-space ones are in the pixels of what they're drawn into: the window, or a sized target's own
        let screen = size.map_or([self.window.pixel_size.width as f32, self.window.pixel_size.height as f32], |(width, height)| [width as f32, height as f32]);
        let Some(lines) = self.visuals.render_sets.get_lines_mut(set) else { return false };
        if lines.is_empty() {
            return true;
        }
        let key = RenderSets::lines_key(set, lines);
        let Some(material) = self.frame.overlay_materials.get(&key).and_then(|key| self.shaders.overlay(key, Overlay::Lines)) else { return true };
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Line set pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        lines.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut render_pass,
            material,
            &self.frame.camera.bind_group,
            &self.frame.light.rendering_data.bind_group,
            [camera_position.x, camera_position.y, camera_position.z],
            screen,
        );
        true
    }

    /// Draws the SDF text set `set` into `view`, over what's there - false
    /// if there's no such set. Nothing when it's empty.
    pub(crate) fn draw_text_set(&mut self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, set: &str, size: Option<(u32, u32)>) -> bool {
        let camera_position = self.scene_manager.cameras().map(|c| c.active().camera.position()).unwrap_or_else(nalgebra::Point3::origin);
        // Screen-space ones are in the pixels of what they're drawn into: the window, or a sized target's own
        let screen = size.map_or([self.window.pixel_size.width as f32, self.window.pixel_size.height as f32], |(width, height)| [width as f32, height as f32]);
        let Some(text) = self.visuals.render_sets.get_text_mut(set) else { return false };
        if text.is_empty() {
            return true;
        }
        let key = RenderSets::text_key(set, text);
        let Some(material) = self.frame.overlay_materials.get(&key).and_then(|key| self.shaders.overlay(key, Overlay::Text)) else { return true };
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Text set pass"),
            color_attachments: &[color_attachment(view, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        text.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut render_pass,
            material,
            &self.frame.camera.bind_group,
            &self.frame.light.rendering_data.bind_group,
            [camera_position.x, camera_position.y, camera_position.z],
            screen,
        );
        true
    }
}
