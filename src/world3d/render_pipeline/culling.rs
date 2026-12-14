//! Frustum culling for the scene passes, on the GPU. Every frame a compute
//! pass tests each instance against the camera's frustum and packs the ones
//! it can see into a second buffer, a part per material run; the scene
//! passes draw from that with indirect draws whose instance counts the GPU
//! fills in. The draw list's bundles stay recorded however the camera moves
//! (see render_pipeline::draw_list). Shadows still draw every caster, from
//! the instance buffer itself: something off screen can cast a shadow on
//! screen. See docs/performance.md.

use std::collections::HashMap;
use std::ops::Range;

use nalgebra::Matrix4;
use wgpu::util::DeviceExt;

use crate::world3d::instance_management::{InstanceRaw, ModelDataInstance};
use crate::world3d::render_pipeline::render_pass::material_runs;

#[repr(C)]
#[derive(Copy, Clone, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuFrustum {
    planes: [[f32; 4]; 6],
    count: [u32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuParams {
    instance_count: u32,
    run_count: u32,
    arg_count: u32,
    radius: f32,
}

/// One indirect indexed draw, as the GPU reads it.
#[repr(C)]
#[derive(Copy, Clone, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct DrawArgs {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
}

const ARGS_SIZE: u64 = std::mem::size_of::<DrawArgs>() as u64;
const INSTANCE_SIZE: u64 = std::mem::size_of::<InstanceRaw>() as u64;
const WORKGROUP_SIZE: u32 = 64;

/// The fewest instances a model's culled for. Culling costs the CPU about
/// the same for every model (a write, a clear and two dispatches), whatever
/// its instance count - with only a few, drawing them all is far cheaper.
pub(crate) const CULL_FROM: u32 = 64;

/// The culling passes' pipelines and the frustum - `World3D::culling`.
pub struct Culling {
    layout: wgpu::BindGroupLayout,
    cull_pipeline: wgpu::ComputePipeline,
    count_pipeline: wgpu::ComputePipeline,
    frustum: wgpu::Buffer,
    /// Off: everything counts as seen (see `World3D::set_frustum_culling`).
    pub(crate) enabled: bool,
}

/// One model's draws in the draw list, culled: its material runs, the
/// buffer its seen instances are packed into, and its draws' arguments.
pub(crate) struct ModelCull {
    /// Its material runs, in the order the draw list records them.
    pub runs: Vec<(String, Range<u32>)>,
    visible: wgpu::Buffer,
    pub args: wgpu::Buffer,
    counts: wgpu::Buffer,
    params: wgpu::Buffer,
    /// Made once its draws are recorded (see `finish`).
    bind_group: Option<wgpu::BindGroup>,
    arg_capacity: usize,
    instance_count: u32,
    arg_count: u32,
}

/// The draws recorded for a model so far - see `ModelCull::add_draw`.
#[derive(Default)]
pub(crate) struct ArgList {
    args: Vec<DrawArgs>,
    runs: Vec<u32>,
}

impl ModelCull {
    pub fn new(device: &wgpu::Device, model: &ModelDataInstance) -> Self {
        let runs: Vec<(String, Range<u32>)> = material_runs(model)
            .filter(|(_, instances, _)| !instances.is_empty())
            .map(|(material, instances, _)| (material.to_owned(), instances))
            .collect();
        let meshes: usize = model.model.mesh_lists.values().map(|meshes| meshes.len()).sum();
        // A mesh draws once or twice (a see-through shell's two sides) per run.
        let arg_capacity = (runs.len() * meshes * 2).max(1);
        let storage = |label: &str, size: u64, usage: wgpu::BufferUsages| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size.max(16),
            usage: wgpu::BufferUsages::STORAGE | usage,
            mapped_at_creation: false,
        });
        Self {
            visible: storage("culled_instances", model.instance_count as u64 * INSTANCE_SIZE, wgpu::BufferUsages::VERTEX),
            args: storage("culled_draw_args", arg_capacity as u64 * ARGS_SIZE, wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST),
            counts: storage("culled_run_counts", runs.len() as u64 * 4, wgpu::BufferUsages::COPY_DST),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cull_params"),
                size: std::mem::size_of::<GpuParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            bind_group: None,
            arg_capacity,
            instance_count: model.instance_count,
            arg_count: 0,
            runs,
        }
    }

    /// Run `run`'s seen instances, to bind as the instance vertex buffer.
    pub fn run_instances(&self, run: usize) -> wgpu::BufferSlice<'_> {
        let instances = &self.runs[run].1;
        self.visible.slice(instances.start as u64 * INSTANCE_SIZE..instances.end as u64 * INSTANCE_SIZE)
    }

    /// A draw of `indices` (from `base_vertex`) for every seen instance of
    /// run `run` - where its arguments go in `args`, for
    /// `draw_indexed_indirect`. None if there's no room (it isn't drawn).
    pub fn add_draw(&self, list: &mut ArgList, run: usize, indices: Range<u32>, base_vertex: i32) -> Option<u64> {
        if list.args.len() >= self.arg_capacity {
            return None;
        }
        list.args.push(DrawArgs { index_count: indices.end - indices.start, instance_count: 0, first_index: indices.start, base_vertex, first_instance: 0 });
        list.runs.push(run as u32);
        Some((list.args.len() as u64 - 1) * ARGS_SIZE)
    }

    /// Its draws recorded: their arguments and what the culling passes read,
    /// to the GPU.
    pub fn finish(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, culling: &Culling, instance_buffer: &wgpu::Buffer, list: ArgList) {
        self.arg_count = list.args.len() as u32;
        if !list.args.is_empty() {
            queue.write_buffer(&self.args, 0, bytemuck::cast_slice(&list.args));
        }
        let runs: Vec<[u32; 2]> = self.runs.iter().map(|(_, instances)| [instances.start, instances.end]).collect();
        let init = |label: &str, contents: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: if contents.is_empty() { &[0; 16] } else { contents },
            usage: wgpu::BufferUsages::STORAGE,
        });
        let runs = init("cull_runs", bytemuck::cast_slice(&runs));
        let arg_runs = init("cull_arg_runs", bytemuck::cast_slice(&list.runs));
        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cull_bind_group"),
            layout: &culling.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: culling.frustum.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: instance_buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.visible.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: runs.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: self.counts.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: self.args.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: arg_runs.as_entire_binding() },
            ],
        }));
    }
}

impl Culling {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let entry = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let write = wgpu::BufferBindingType::Storage { read_only: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cull_layout"),
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::BufferBindingType::Uniform),
                entry(2, read),
                entry(3, write),
                entry(4, read),
                entry(5, write),
                entry(6, write),
                entry(7, read),
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Frustum Cull Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../../shaders/culling/frustum_cull.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cull_pipeline_layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = |entry_point: &str| device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry_point),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some(entry_point),
            compilation_options: Default::default(),
            cache: None,
        });
        let frustum = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cull_frustum"),
            contents: bytemuck::bytes_of(&GpuFrustum::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        Self { cull_pipeline: pipeline("cull"), count_pipeline: pipeline("count"), layout, frustum, enabled: true }
    }

    /// Culls every model in `culls` against what `view_proj` (from the scene's
    /// local space, like the instances) sees - before the scene passes, in `encoder`.
    /// `radius` gives how far a model reaches (its meshes can move).
    /// `timestamps`: the GPU timer's, for the two passes (see
    /// tooling::gpu_timer). Whether it ran them - not with nothing to cull.
    pub(crate) fn run(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, view_proj: Matrix4<f32>, culls: &HashMap<String, ModelCull>, radius: impl Fn(&str) -> Option<f32>, timestamps: Option<(wgpu::ComputePassTimestampWrites, wgpu::ComputePassTimestampWrites)>) -> bool {
        let culls: Vec<&ModelCull> = culls.iter()
            .filter_map(|(model_ref, cull)| {
                let bind_group_made = cull.bind_group.is_some() && cull.arg_count > 0 && cull.instance_count > 0;
                let radius = radius(model_ref).filter(|_| bind_group_made)?;
                let params = GpuParams { instance_count: cull.instance_count, run_count: cull.runs.len() as u32, arg_count: cull.arg_count, radius };
                queue.write_buffer(&cull.params, 0, bytemuck::bytes_of(&params));
                Some(cull)
            })
            .collect();
        if culls.is_empty() {
            return false;
        }
        let frustum = if self.enabled { frustum_planes(&view_proj) } else { GpuFrustum::default() };
        queue.write_buffer(&self.frustum, 0, bytemuck::bytes_of(&frustum));

        for cull in &culls {
            encoder.clear_buffer(&cull.counts, 0, None);
        }
        // Two passes: every count is final before any draw's is read.
        let (first, second) = timestamps.map_or((None, None), |(first, second)| (Some(first), Some(second)));
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("Frustum Cull Pass"), timestamp_writes: first });
            pass.set_pipeline(&self.cull_pipeline);
            for cull in &culls {
                pass.set_bind_group(0, cull.bind_group.as_ref(), &[]);
                pass.dispatch_workgroups(cull.instance_count.div_ceil(WORKGROUP_SIZE), 1, 1);
            }
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("Cull Count Pass"), timestamp_writes: second });
        pass.set_pipeline(&self.count_pipeline);
        for cull in &culls {
            pass.set_bind_group(0, cull.bind_group.as_ref(), &[]);
            pass.dispatch_workgroups(cull.arg_count.div_ceil(WORKGROUP_SIZE), 1, 1);
        }
        true
    }
}

/// The planes bounding what `view_proj` sees (its clip space's x and y in
/// -w..w, depth in 0..w), each facing in and made one long - planes the
/// matrix doesn't really have (an infinite far plane) left out.
fn frustum_planes(view_proj: &Matrix4<f32>) -> GpuFrustum {
    let row = |i: usize| view_proj.row(i).transpose();
    let candidates = [row(3) + row(0), row(3) - row(0), row(3) + row(1), row(3) - row(1), row(2), row(3) - row(2)];
    let mut frustum = GpuFrustum::default();
    let mut count = 0;
    for plane in candidates {
        let length = plane.xyz().norm();
        if length > 1e-6 {
            frustum.planes[count] = (plane / length).into();
            count += 1;
        }
    }
    frustum.count[0] = count as u32;
    frustum
}

#[cfg(test)]
mod tests {
    use nalgebra::{Perspective3, Vector3};

    use super::*;

    fn sees(frustum: &GpuFrustum, center: Vector3<f32>, radius: f32) -> bool {
        frustum.planes[..frustum.count[0] as usize].iter().all(|p| Vector3::new(p[0], p[1], p[2]).dot(&center) + p[3] >= -radius)
    }

    #[test]
    fn a_sphere_is_seen_only_when_it_reaches_into_the_view() {
        // Made like Projection::calc_matrix.
        let to_wgpu = crate::world3d::camera::projection::OPENGL_TO_WGPU_MATRIX;
        let frustum = frustum_planes(&(to_wgpu * Perspective3::new(1.0, 90f32.to_radians(), 0.1, 100.0).to_homogeneous()));
        assert!(sees(&frustum, Vector3::new(0.0, 0.0, -10.0), 1.0), "ahead");
        assert!(!sees(&frustum, Vector3::new(0.0, 0.0, 10.0), 1.0), "behind");
        assert!(!sees(&frustum, Vector3::new(30.0, 0.0, -10.0), 1.0), "far to the right");
        assert!(sees(&frustum, Vector3::new(10.5, 0.0, -10.0), 1.0), "just past the edge, but reaching in");
        assert!(!sees(&frustum, Vector3::new(0.0, 0.0, -150.0), 1.0), "past the far plane");
    }
}
