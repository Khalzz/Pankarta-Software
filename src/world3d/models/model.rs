use std::{collections::HashMap, mem, sync::atomic::{AtomicBool, Ordering}};


use gltf::material::AlphaMode;
use nalgebra::Vector3;
use wgpu::{BindGroupLayoutDescriptor, Device};

use crate::scene_manager::node::properties::Transform3D;

use crate::core::texture::Texture;

pub trait Vertex {
    fn desc() -> wgpu::VertexBufferLayout<'static>;
}

#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ModelVertex {
    pub position: [f32; 3],
    pub tex_coords: [f32; 2],
    pub normal: [f32; 3],
}

impl Vertex for ModelVertex {
    fn desc() -> wgpu::VertexBufferLayout<'static> {
        // Vertex buffer layout with normalized coordinates
        wgpu::VertexBufferLayout {
            array_stride: mem::size_of::<ModelVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                // Position attribute
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                // Texture coordinates attribute
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 3]>() as wgpu::BufferAddress,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                // Normal attribute
                wgpu::VertexAttribute {
                    offset: mem::size_of::<[f32; 5]>() as wgpu::BufferAddress,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x3,
                },
            ],
        }
    }
}

#[derive(Clone)]
pub struct Material {
    pub name: String,
    pub diffuse_texture: Texture,
    pub bind_group: wgpu::BindGroup,
    /// The light it gives off by itself, whatever lights it - this map
    /// (sRGB, plain white if it has none) times `emissive` (linear, 0 for
    /// none - can go past 1): glTF's emissiveTexture and emissiveFactor
    /// (times KHR_materials_emissive_strength). Each of its meshes carries
    /// a copy (see `Emissive`).
    pub(crate) emissive_texture: Texture,
    pub(crate) emissive: [f32; 3],
}

/// A mesh's material's glow (see `Material::emissive_texture`) - in its bind
/// group 2, next to its transform, so it's there whichever shader draws the
/// mesh (see standard_template.wgsl's `emissive`).
#[derive(Clone)]
pub(crate) struct Emissive {
    pub(crate) texture: Texture,
    pub(crate) color: [f32; 3],
}

/// Whether vertex shaders read a mesh's place from its model's pose buffer
/// (see `PartSlot`) - set once by the renderer from the adapter's
/// `VERTEX_STORAGE`. Without it they read it from the mesh's uniform, as
/// before (see docs/instanced_parts.md).
static PARTS_IN_STORAGE: AtomicBool = AtomicBool::new(true);

pub(crate) fn set_parts_in_storage(on: bool) {
    PARTS_IN_STORAGE.store(on, Ordering::Relaxed);
}

pub(crate) fn parts_in_storage() -> bool {
    PARTS_IN_STORAGE.load(Ordering::Relaxed)
}

/// Where an engine shader that draws models declares `part_matrix` (see
/// `with_part_poses`).
pub(crate) const PART_POSES_MARKER: &str = "//#part_poses";

/// `source` with `part_matrix(pose)` - a mesh's place in its model for an
/// instance's pose - read from the pose buffer, or from the mesh's uniform
/// where vertex shaders can't read storage buffers.
pub(crate) fn with_part_poses(source: &str) -> String {
    part_poses_in(source, parts_in_storage())
}

/// `with_part_poses`, for either way.
pub(crate) fn part_poses_in(source: &str, storage: bool) -> String {
    let declaration = if storage {
        "@group(2) @binding(3)\nvar<storage, read> part_poses: array<mat4x4<f32>>;\n\nfn part_matrix(pose: f32) -> mat4x4<f32> {\n    return part_poses[u32(pose) * transform.part.y + transform.part.x];\n}"
    } else {
        "fn part_matrix(pose: f32) -> mat4x4<f32> {\n    return transform.model_matrix;\n}"
    };
    source.replace(PART_POSES_MARKER, declaration)
}

/// A model's pose buffer: one matrix per mesh per pose, pose 0 being the
/// file's own (see docs/instanced_parts.md) - room for `entries` matrices.
/// At least one - wgpu won't make an empty buffer.
pub(crate) fn pose_buffer(device: &Device, entries: u32, label: &str) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(&format!("{label} poses")),
        size: (entries.max(1) as usize * mem::size_of::<[[f32; 4]; 4]>()) as wgpu::BufferAddress,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Which entry of its model's pose buffer a mesh is, and how many the model
/// has (one pose's worth).
#[derive(Clone)]
pub(crate) struct PartSlot {
    pub(crate) poses: wgpu::Buffer,
    pub(crate) index: u32,
    pub(crate) count: u32,
}

impl PartSlot {
    /// Writes `transform` as this part's place in pose 0.
    pub(crate) fn write(&self, queue: &wgpu::Queue, transform: &Transform3D) {
        let matrix: [[f32; 4]; 4] = transform.matrix().into();
        queue.write_buffer(&self.poses, self.index as u64 * mem::size_of::<[[f32; 4]; 4]>() as u64, bytemuck::cast_slice(&[matrix]));
    }
}

/// A mesh's bind group 2 (see `Mesh::create_bind_group_layout`): its
/// transform buffer, its emissive map and its model's pose buffer.
pub(crate) fn mesh_bind_group(device: &Device, layout: &wgpu::BindGroupLayout, transform_buffer: &wgpu::Buffer, part: &PartSlot, emissive: &Texture, label: &str) -> wgpu::BindGroup {
    let mut entries = vec![
        wgpu::BindGroupEntry { binding: 0, resource: transform_buffer.as_entire_binding() },
        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&emissive.view) },
        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&emissive.sampler) },
    ];
    if parts_in_storage() {
        entries.push(wgpu::BindGroupEntry { binding: 3, resource: part.poses.as_entire_binding() });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &entries })
}

pub struct Mesh {
    pub name: String,
    /// Where its indices start in its model's index buffer (see
    /// `Model::index_buffer`), and how many there are.
    pub first_index: u32,
    pub num_elements: u32,
    /// Where its vertices start in its model's vertex buffer - its indices
    /// count from its own first vertex, so this is added to them when it's
    /// drawn.
    pub base_vertex: i32,
    pub material: usize,
    pub transform_buffer: wgpu::Buffer,
    pub transform_bind_group: wgpu::BindGroup,
    pub transform: Transform3D,
    pub base_transform: Transform3D,
    pub parent_transform: Option<Transform3D>,
    pub alpha_mode: AlphaMode,
    /// Draw this mesh with backface culling OFF. Set at load from
    /// `asset_manager::gltf::DoubleSided` (declared per model at registration). The
    /// glTF `doubleSided` material flag is deliberately NOT used.
    pub double_sided: bool,
    /// The geometry's own box (min, max), in the mesh's local space - before
    /// its transform. Lets code that moves a mesh work from where its shape
    /// actually is, whether or not its origin sits on it (an exporter often
    /// leaves the origin at the model's, with the geometry baked off to the
    /// side - see `local_center`).
    pub local_bounds: ([f32; 3], [f32; 3]),
    /// `false` leaves it out of every pass - its shadow too. Set from a
    /// node's `ModelMesh::visible` on the node's own copy (see
    /// `properties::Model::mesh_mut`).
    pub visible: bool,
    /// Its material's glow (see `Emissive`).
    pub(crate) emissive: Emissive,
    /// Its entry in its model's pose buffer.
    pub(crate) part: PartSlot,
}

/// The object a mesh key belongs to: the key without the `#primN` an object
/// with several materials loads its later ones with (see
/// `Model::meshes_named_mut`).
pub(crate) fn object_name(key: &str) -> &str {
    key.split("#prim").next().unwrap_or(key)
}

/// # Model
/// A 3D model is defined by meshes, the "mesh_list" is for definition of different mesh types, for example separation of opaque and transparent ones.
pub struct Model {
    pub mesh_lists: HashMap<String, HashMap<String, Mesh>>,
    pub materials: Vec<Material>,
    /// Every mesh's vertices, one after another - one buffer for the whole
    /// model, so it's bound once to draw all of its meshes instead of once
    /// per mesh (see `Mesh::base_vertex`). Each mesh is still drawn on its
    /// own, with its own transform - only where its geometry lives is shared.
    pub vertex_buffer: wgpu::Buffer,
    /// Every mesh's indices, the same way (see `Mesh::first_index`).
    pub index_buffer: wgpu::Buffer,
    /// Where each of its meshes is, per pose (see `PartSlot`): pose 0 the
    /// file's, the others nodes' own (see `ensure_poses`).
    pub(crate) poses: wgpu::Buffer,
    /// How many meshes one pose has.
    pub(crate) part_count: u32,
    /// How many poses `poses` has room for.
    pub(crate) pose_capacity: u32,
}

impl Model {
    /// About how far from its origin its geometry reaches, at its own size -
    /// every mesh where its transform puts it.
    pub fn radius(&self) -> f32 {
        self.mesh_lists.values().flat_map(|meshes| meshes.values()).map(|mesh| {
            let (low, high) = mesh.local_bounds;
            let corner = Vector3::from(low).abs().sup(&Vector3::from(high).abs()).norm();
            // Under a parent, a mesh is turned about the parent's position -
            // at most that far again from where it'd be without.
            let (offset, scale) = match &mesh.parent_transform {
                Some(parent) => (2.0 * parent.position.norm() + mesh.transform.position.norm(), parent.scale),
                None => (mesh.transform.position.norm(), mesh.transform.scale),
            };
            offset + corner * scale.abs().max()
        }).fold(0.0, f32::max)
    }

    /// Every mesh of the object named `name` in list `list` ("opaque" /
    /// "transparent") - ALL of its materials. An object with several
    /// materials loads as one mesh per material: the first keyed by its
    /// plain name, the rest as "<name>#prim1", "#prim2"... (see
    /// asset_manager::gltf::traverse_node). Anything animating an object by name has
    /// to move all of them, or its materials drift apart.
    pub fn meshes_named_mut<'a>(&'a mut self, list: &str, name: &'a str) -> impl Iterator<Item = &'a mut Mesh> + 'a {
        let prefix = format!("{name}#prim");
        self.mesh_lists.get_mut(list).into_iter().flat_map(move |meshes| {
            let prefix = prefix.clone();
            meshes.iter_mut().filter(move |(key, _)| key.as_str() == name || key.starts_with(&prefix)).map(|(_, mesh)| mesh)
        })
    }

    /// A copy whose meshes move on their own - each with its own transform
    /// (buffer and bind group, 64 bytes) - but that shares everything else
    /// with this one: vertices, indices, textures, materials (wgpu's handles
    /// are reference-counted, so nothing's uploaded again). For giving each
    /// aircraft its own control surfaces, gear and afterburner without a
    /// whole second load of its model - see `Model::variant`.
    pub fn share(&self, device: &Device, queue: &wgpu::Queue) -> Model {
        let layout = Mesh::create_bind_group_layout(device);
        let poses = pose_buffer(device, self.part_count, "shared model");
        let mesh_lists = self.mesh_lists.iter()
            .map(|(list, meshes)| (list.clone(), meshes.iter().map(|(key, mesh)| (key.clone(), mesh.share(device, queue, &layout, &poses))).collect()))
            .collect();
        Model { mesh_lists, materials: self.materials.clone(), vertex_buffer: self.vertex_buffer.clone(), index_buffer: self.index_buffer.clone(), poses, part_count: self.part_count, pose_capacity: 1 }
    }

    /// Room in its pose buffer for `poses` poses - made again, twice as big
    /// as needed so it isn't every time, if there isn't. Then every mesh's
    /// bind group is made again with it, and pose 0 written again; the
    /// other poses are lost (their writer writes them again). Whether it
    /// was made again.
    pub(crate) fn ensure_poses(&mut self, device: &Device, queue: &wgpu::Queue, poses: u32) -> bool {
        if poses <= self.pose_capacity {
            return false;
        }
        let capacity = poses.next_power_of_two();
        self.poses = pose_buffer(device, self.part_count * capacity, "model");
        self.pose_capacity = capacity;
        let layout = Mesh::create_bind_group_layout(device);
        for mesh in self.mesh_lists.values_mut().flat_map(|meshes| meshes.values_mut()) {
            mesh.part.poses = self.poses.clone();
            mesh.transform_bind_group = mesh_bind_group(device, &layout, &mesh.transform_buffer, &mesh.part, &mesh.emissive.texture, "mesh transform bind group");
            mesh.part.write(queue, &mesh.transform);
        }
        true
    }

    /// Writes pose `pose` - one matrix per mesh, by `PartSlot::index`.
    pub(crate) fn write_pose(&self, queue: &wgpu::Queue, pose: u32, matrices: &[[[f32; 4]; 4]]) {
        let offset = (pose * self.part_count) as u64 * mem::size_of::<[[f32; 4]; 4]>() as u64;
        queue.write_buffer(&self.poses, offset, bytemuck::cast_slice(matrices));
    }
}

/// What a mesh's transform buffer holds (its bind group 2): where the mesh
/// is in its model, the lowest corner of its geometry there, its material's
/// emissive factor and its pose buffer entry - see standard_template.wgsl's
/// `Transform`.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct MeshUniform {
    pub(crate) matrix: [[f32; 4]; 4],
    /// x, y, z - and 0, to fill the vector.
    pub(crate) bounds_min: [f32; 4],
    /// r, g, b (linear) - and 0, to fill the vector.
    pub(crate) emissive: [f32; 4],
    /// Its `PartSlot` index and count - and 0, 0.
    pub(crate) part: [u32; 4],
}

impl MeshUniform {
    /// `transform` (the mesh's in its model), and the lowest corner of
    /// `local_bounds` (its geometry's, in its own space) once `transform` has
    /// put it there - `emissive`, its material's emissive factor, and its
    /// `part`.
    pub(crate) fn new(transform: &Transform3D, local_bounds: ([f32; 3], [f32; 3]), emissive: [f32; 3], part: &PartSlot) -> Self {
        let matrix: [[f32; 4]; 4] = transform.matrix().into();
        let (lo, hi) = local_bounds;
        let mut bounds_min = [f32::MAX; 3];
        for corner in 0..8 {
            let p = [
                if corner & 1 == 0 { lo[0] } else { hi[0] },
                if corner & 2 == 0 { lo[1] } else { hi[1] },
                if corner & 4 == 0 { lo[2] } else { hi[2] },
            ];
            for axis in 0..3 {
                // Column-major: matrix * (p, 1).
                let moved = matrix[0][axis] * p[0] + matrix[1][axis] * p[1] + matrix[2][axis] * p[2] + matrix[3][axis];
                bounds_min[axis] = bounds_min[axis].min(moved);
            }
        }
        Self { matrix, bounds_min: [bounds_min[0], bounds_min[1], bounds_min[2], 0.0], emissive: [emissive[0], emissive[1], emissive[2], 0.0], part: [part.index, part.count, 0, 0] }
    }
}

impl Mesh {
    /// This mesh with a transform of its own, starting where this one is -
    /// see `Model::share`.
    fn share(&self, device: &Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, poses: &wgpu::Buffer) -> Mesh {
        let transform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Shared mesh transform buffer"),
            size: mem::size_of::<MeshUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let part = PartSlot { poses: poses.clone(), ..self.part.clone() };
        let transform_bind_group = mesh_bind_group(device, layout, &transform_buffer, &part, &self.emissive.texture, "shared mesh transform bind group");
        let mesh = Mesh {
            name: self.name.clone(),
            first_index: self.first_index,
            num_elements: self.num_elements,
            base_vertex: self.base_vertex,
            material: self.material,
            transform_buffer,
            transform_bind_group,
            transform: self.transform,
            base_transform: self.base_transform,
            parent_transform: self.parent_transform,
            alpha_mode: self.alpha_mode,
            double_sided: self.double_sided,
            local_bounds: self.local_bounds,
            visible: self.visible,
            emissive: self.emissive.clone(),
            part,
        };
        mesh.update_transform(queue);
        mesh
    }

    /// The middle of the geometry, in the mesh's local space.
    pub fn local_center(&self) -> Vector3<f32> {
        let (lo, hi) = self.local_bounds;
        Vector3::new((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5)
    }

    /// Half the geometry's height (local Y) - e.g. a wheel's radius.
    pub fn local_half_height(&self) -> f32 {
        let (lo, hi) = self.local_bounds;
        (hi[1] - lo[1]) * 0.5
    }

    /// How far the geometry reaches below its middle, straight down in the
    /// model (not the mesh's own local Y) - under its authored rotation and
    /// scale. A wheel's radius, whichever way its mesh was modelled (e.g.
    /// turned 90° with its axle along local Y).
    pub fn depth_below_center(&self) -> f32 {
        let (lo, hi) = self.local_bounds;
        let base = &self.base_transform;
        let rotation = base.rotation;
        let lowest = (0..8).map(|corner| {
            let local = Vector3::new(
                if corner & 1 == 0 { lo[0] } else { hi[0] },
                if corner & 2 == 0 { lo[1] } else { hi[1] },
                if corner & 4 == 0 { lo[2] } else { hi[2] },
            );
            (rotation * base.scale.component_mul(&local)).y
        }).fold(f32::MAX, f32::min);
        self.center_offset().y - lowest
    }

    /// Where the geometry's middle ends up relative to the mesh's position,
    /// under its authored rotation/scale - add a position to it to get where
    /// the shape's middle is drawn.
    pub fn center_offset(&self) -> Vector3<f32> {
        let base = &self.base_transform;
        base.rotation * base.scale.component_mul(&self.local_center())
    }

    /// Writes `transform` - where it sits in its model - to the GPU, the same
    /// way loading it did (see `MeshUniform::new`): a mesh nobody moved is
    /// drawn exactly as loaded. (`transform` already has a nested mesh's
    /// parent in - see asset_manager::gltf::traverse_node.)
    pub fn update_transform(&self, queue: &wgpu::Queue) {
        queue.write_buffer(&self.transform_buffer, 0, bytemuck::cast_slice(&[MeshUniform::new(&self.transform, self.local_bounds, self.emissive.color, &self.part)]));
        self.part.write(queue, &self.transform);
    }

    pub fn change_transform(&mut self, queue: &wgpu::Queue, transform: Transform3D) {
        if transform.position != self.transform.position || transform.rotation != self.transform.rotation || transform.scale != self.transform.scale {
            self.transform = transform;
            self.update_transform(queue);
        }
    }

     pub fn create_bind_group_layout(device: &Device) -> wgpu::BindGroupLayout {
        // Its model's pose buffer (see `PartSlot`), read by vertex shaders -
        // only where they can read storage buffers.
        let poses = wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let entries = [
            // The transform (and the emissive factor, read by the
            // fragment shader).
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            // The emissive map (see `Emissive`).
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            poses,
        ];
        let count = if parts_in_storage() { entries.len() } else { entries.len() - 1 };
        device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("transform_bind_group_layout"),
            entries: &entries[..count],
        })
    }
}
