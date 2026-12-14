use nalgebra::{Matrix3, Vector3};
use wgpu::{Buffer, Device};

use crate::{world3d::{models::model::Model, render_pipeline::shadow_casting::Held}, scene_manager::node::properties::Transform3D};

/// A node drawn with a model (see scene_manager::render_bridge).
pub struct InstanceData {
    /// Where it's drawn - its node's Transform3D with its mesh's or part's
    /// own placed inside (see render_bridge::place).
    pub transform: Transform3D,
    pub model_ref: String,
    /// The node it's drawn for - a model's parts are several instances of one
    /// node.
    pub node: String,
    /// The shader it's drawn with (its mesh's or model's `Material`) - see
    /// engine::core::shader_library.
    pub material: String,
    /// Its file's meshes drawn with materials of their own (see
    /// `Material::meshes`): by mesh name, each one's material instance.
    /// Instances with the same `material` and these share a run.
    pub mesh_materials: MeshMaterials,
    /// Its mesh's or model's `casts_shadows` and `receives_shadows`.
    pub casts_shadows: bool,
    pub receives_shadows: bool,
}

/// Meshes drawn with materials of their own: (mesh name, material instance),
/// sorted by mesh name - see `InstanceData::mesh_materials`.
pub type MeshMaterials = std::sync::Arc<[(String, String)]>;

/// The material instance `meshes` give the mesh `mesh` (its name), if any.
pub fn mesh_material<'a>(meshes: &'a [(String, String)], mesh: &str) -> Option<&'a str> {
    meshes.binary_search_by(|(name, _)| name.as_str().cmp(mesh)).ok().map(|index| meshes[index].1.as_str())
}

pub struct ModelDataInstance {
    pub model: Model,
    pub instance_buffer: Buffer,
    pub instance_count: u32,
    /// Which of this frame's instances (in the buffer, in order) each
    /// material draws - they're written sorted by material, so each is one
    /// run (see App::run). Empty until the first frame's written.
    pub material_ranges: Vec<(String, std::ops::Range<u32>)>,
    /// Each of those runs' mesh materials (see `InstanceData::mesh_materials`),
    /// in the same order: a run is one material and one set of these.
    pub run_meshes: Vec<MeshMaterials>,
    /// The runs of them that cast shadows - each run one material, either
    /// all holding still or all moving (see
    /// App::write_instance_buffers).
    pub shadow_runs: Vec<ShadowRun>,
    /// Which entry this is - a new one for every one made (see `new_stamp`),
    /// so one put in place of another under the same name (a node spawned
    /// with a model already drawn) reads as a change (see
    /// App::place_materials).
    pub stamp: u64,
    /// Which of its meshes are shown, as one number - set every frame (see
    /// App::write_instance_buffers).
    pub shown_meshes: u64,
    /// The poses of the instances with meshes of their own (see
    /// docs/instanced_parts.md), by instance id - every other one is on
    /// pose 0.
    pub(crate) pose_slots: std::collections::HashMap<String, PoseSlot>,
    /// Poses given back, for the next instance to take.
    pub(crate) free_poses: Vec<u32>,
    /// The keys of its instances (in the scene's `renderizable_instances`).
    pub(crate) instance_ids: rustc_hash::FxHashSet<String>,
    /// Whether an instance of it was put on, taken off or changed since its
    /// instances were last written - see docs/change_tracking.md.
    pub(crate) instances_changed: bool,
    /// What its instances last worked out to - kept while nothing they're
    /// worked out from changes (see App::write_instance_buffers).
    pub(crate) written: Option<WrittenInstances>,
}

/// What a model's instances were last worked out from, besides the
/// instances themselves - see `ModelDataInstance::written`.
pub(crate) struct WrittenInstances {
    /// The shader library's build then (which shaders move vertices in the
    /// shadow pass).
    pub(crate) shaders: u64,
    /// Its meshes' places, and whether they held still.
    pub(crate) meshes: Option<(u64, bool)>,
    /// When the first of its moving instances (or its meshes) counts as
    /// still if nothing changes - worked out again then.
    pub(crate) still_due: Option<std::time::Instant>,
    /// Its still casters, as their part of `ShadowCasting::still_casters`.
    pub(crate) still_casters: u64,
}

/// An instance's own pose in its model's pose buffer (see
/// `Model::write_pose`).
pub(crate) struct PoseSlot {
    pub(crate) pose: u32,
    /// What it holds, as last written - only written again when it changes.
    pub(crate) written: Vec<[[f32; 4]; 4]>,
    /// That, as a hash, held since it last changed - whether the instance's
    /// meshes are holding still, for the shadows (see App::write_instance_buffers).
    pub(crate) held: Held<u64>,
}

impl ModelDataInstance {
    /// A model put on the renderer: no instances yet.
    pub(crate) fn new(model: Model, instance_buffer: Buffer) -> Self {
        Self {
            model,
            instance_buffer,
            instance_count: 0,
            material_ranges: Vec::new(),
            run_meshes: Vec::new(),
            shadow_runs: Vec::new(),
            stamp: Self::new_stamp(),
            shown_meshes: 0,
            pose_slots: Default::default(),
            free_poses: Vec::new(),
            instance_ids: Default::default(),
            instances_changed: true,
            written: None,
        }
    }

    /// Instance `instance`'s pose - a new one if it has none.
    pub(crate) fn pose_slot(&mut self, instance: &str) -> &mut PoseSlot {
        if !self.pose_slots.contains_key(instance) {
            let pose = self.free_poses.pop().unwrap_or(self.pose_slots.len() as u32 + 1);
            let slot = PoseSlot { pose, written: Vec::new(), held: Held::next(None, 0, std::time::Instant::now()) };
            self.pose_slots.insert(instance.to_owned(), slot);
        }
        self.pose_slots.get_mut(instance).expect("just put in")
    }

    /// Gives instance `instance`'s pose back, if it had one.
    pub(crate) fn release_pose_slot(&mut self, instance: &str) {
        if let Some(slot) = self.pose_slots.remove(instance) {
            self.free_poses.push(slot.pose);
        }
    }

    /// A stamp no entry has had before - see `stamp`.
    pub fn new_stamp() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
}

/// Instances of one model, one material, that cast shadows - all held still
/// or all moving - and the sphere they're all in, for leaving them out of a
/// cascade they can't fall in (see Cascade::sees).
pub struct ShadowRun {
    pub material: String,
    pub meshes: MeshMaterials,
    pub instances: std::ops::Range<u32>,
    pub still: bool,
    /// Camera-relative, like the cascades - `local_center` with this frame's
    /// camera taken off.
    pub center: Vector3<f32>,
    /// In the scene's local space.
    pub local_center: Vector3<f32>,
    pub radius: f32,
}

// Quaternions are not very usable in wgpu, so we save the raw instance here directly
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct InstanceRaw {
    pub(crate) model: [[f32; 4]; 4],
    pub(crate) normal: [[f32; 3]; 3],
    /// 1 if shadows fall on it, 0 if not (`Model::receives_shadows`).
    pub(crate) receives_shadows: f32,
    /// Which of its model's poses it's drawn in - 0, the file's own (see
    /// docs/instanced_parts.md). A float, as the culling shader copies
    /// instances as floats.
    pub(crate) pose: f32,
}

impl InstanceRaw {
    /// `transform`'s, in the scene's local space: the shaders take the
    /// camera's position off it (see docs/camera_relative.md), so an
    /// instance that doesn't move keeps the same numbers while the camera
    /// does.
    pub fn from_transform(transform: &Transform3D) -> Self {
        InstanceRaw {
            model: transform.matrix().into(),
            normal: Matrix3::from(transform.rotation).into(),
            receives_shadows: 1.0,
            pose: 0.0,
        }
    }

    // Create a vertex buffer layout for InstanceRaw
    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        use std::mem;
        wgpu::VertexBufferLayout {
            array_stride: mem::size_of::<InstanceRaw>() as wgpu::BufferAddress, // Instance raw means shader will change per instance
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                // Define each vec4 in a mat4
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 4]>() as wgpu::BufferAddress,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 8]>() as wgpu::BufferAddress,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 12]>() as wgpu::BufferAddress,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // Rotation for illumination normals
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 16]>() as wgpu::BufferAddress,
                    shader_location: 9,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 19]>() as wgpu::BufferAddress,
                    shader_location: 10,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 22]>() as wgpu::BufferAddress,
                    shader_location: 11,
                    format: wgpu::VertexFormat::Float32x3,
                },
                // Whether shadows fall on it.
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 25]>() as wgpu::BufferAddress,
                    shader_location: 12,
                    format: wgpu::VertexFormat::Float32,
                },
                // Which pose it's drawn in.
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 26]>() as wgpu::BufferAddress,
                    shader_location: 13,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        }
    }
}

/// One instance buffer with room for `capacity` instances (at least one, and
/// at least `instances`), starting with `instances`.
pub fn create_instance_buffer(instances: &[&Transform3D], capacity: usize, device: &Device) -> Buffer {
    let raw_instances: Vec<InstanceRaw> = instances.iter()
    .map(|transform| InstanceRaw::from_transform(transform))
    .collect();
    let capacity = capacity.max(raw_instances.len()).max(1);

    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Instance Buffer"),
        size: (capacity * std::mem::size_of::<InstanceRaw>()) as u64,
        // Storage too: the frustum culling reads it (see
        // render_pipeline::culling).
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::STORAGE,
        mapped_at_creation: true,
    });
    let bytes: &[u8] = bytemuck::cast_slice(&raw_instances);
    buffer.slice(..).get_mapped_range_mut()[..bytes.len()].copy_from_slice(bytes);
    buffer.unmap();
    buffer
}

/// How many instances `buffer` has room for.
pub fn instance_capacity(buffer: &Buffer) -> u32 {
    (buffer.size() / std::mem::size_of::<InstanceRaw>() as u64) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mesh_material_is_found_by_mesh_name() {
        let meshes: MeshMaterials = vec![("canopy".to_owned(), "glass".to_owned()), ("lamps".to_owned(), "lamp@jet/lamps".to_owned())].into();
        assert_eq!(mesh_material(&meshes, "lamps"), Some("lamp@jet/lamps"));
        assert_eq!(mesh_material(&meshes, "rudder"), None);
    }
}
