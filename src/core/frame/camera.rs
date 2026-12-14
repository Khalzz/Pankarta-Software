//! The camera slot (`app.frame.camera`): the view everything 3D is drawn
//! from this frame. world3d fills it from the active scene camera; every
//! system that draws in the world binds it. See docs/engine_structure.md, and
//! docs/camera_relative.md for the spaces it uses.

use nalgebra::{Matrix4, Vector3};
use wgpu::{util::DeviceExt, BindGroup, BindGroupLayout, Buffer, Device, Queue};

/// What shaders read as `camera`. `view_proj` is camera-relative: the camera
/// sits at the origin, so a position in the scene's local space has
/// `position` taken off it before `view_proj` (model instances are placed in
/// local space - see docs/camera_relative.md).
#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    view_position: [f32; 4],
    // Near and far planes - what a shader turns a depth into a distance with
    // (see standard_template.wgsl's linear_depth).
    near: f32,
    far: f32,
    // 1 for an orthographic lens, 0 for a perspective one.
    orthographic: f32,
    // WGSL rounds the struct up to a multiple of 16 bytes.
    _padding: f32,
    // Which way the camera looks (unit length, w unused).
    forward: [f32; 4],
    // Where the camera is in the scene's local space (w unused).
    position: [f32; 4],
}

impl CameraUniform {
    /// A view: its projection times view matrix (camera at the origin), its
    /// near and far planes, whether it's orthographic, which way it looks and
    /// where it is (the scene's local space).
    pub fn new(view_proj: Matrix4<f32>, near: f32, far: f32, orthographic: bool, forward: Vector3<f32>, position: Vector3<f32>) -> Self {
        Self {
            view_proj: view_proj.into(),
            view_position: [0.0, 0.0, 0.0, 1.0],
            near,
            far,
            orthographic: if orthographic { 1.0 } else { 0.0 },
            _padding: 0.0,
            forward: [forward.x, forward.y, forward.z, 0.0],
            position: [position.x, position.y, position.z, 1.0],
        }
    }

    pub fn view_proj(&self) -> Matrix4<f32> {
        Matrix4::from(self.view_proj)
    }

    pub fn position(&self) -> Vector3<f32> {
        Vector3::new(self.position[0], self.position[1], self.position[2])
    }
}

pub struct CameraSlot {
    uniform: CameraUniform,
    buffer: Buffer,
    pub bind_group_layout: BindGroupLayout,
    pub bind_group: BindGroup,
}

impl CameraSlot {
    pub(crate) fn new(device: &Device) -> Self {
        // Until the first frame: from then on the active camera's own.
        let uniform = CameraUniform::new(Matrix4::identity(), 0.1, 4_000_000.0, false, Vector3::z(), Vector3::zeros());
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Camera Buffer"),
            contents: bytemuck::cast_slice(&[uniform]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera_bind_group_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera_bind_group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        Self { uniform, buffer, bind_group_layout, bind_group }
    }

    /// This frame's view, uploaded.
    pub fn set(&mut self, queue: &Queue, uniform: CameraUniform) {
        self.uniform = uniform;
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&[uniform]));
    }

    /// The view last set: projection times view, camera at the origin.
    pub fn view_proj(&self) -> Matrix4<f32> {
        self.uniform.view_proj()
    }

    /// The view last set, from the scene's local space: `view_proj` with the
    /// camera's position taken off first.
    pub fn local_view_proj(&self) -> Matrix4<f32> {
        self.uniform.view_proj() * nalgebra::Translation3::from(-self.uniform.position()).to_homogeneous()
    }
}
