// Frustum culling for the scene passes - see
// world3d::render_pipeline::culling. Two entry points, run in two
// passes one after the other for every model:
//
// - `cull`: each instance's bounding sphere against the camera's frustum.
//   The ones that can be seen are copied, packed together, into their
//   material run's part of `visible` - what the scene passes draw from.
// - `count`: each indirect draw gets how many of its run were copied.

struct Frustum {
    // Each plane's normal points inward; a point is inside it when
    // dot(normal, point) + w >= 0. In the scene's local space, like the
    // instances (see Culling::run).
    planes: array<vec4<f32>, 6>,
    // x: how many of `planes` are used
    count: vec4<u32>,
};

struct Params {
    instance_count: u32,
    run_count: u32,
    arg_count: u32,
    // How far from its origin the model reaches, at its own size.
    radius: f32,
};

struct DrawArgs {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

// InstanceRaw's size in floats: a 4x4 model matrix, a 3x3 normal matrix,
// whether shadows fall on it and its pose.
const INSTANCE_FLOATS: u32 = 27u;

@group(0) @binding(0) var<uniform> frustum: Frustum;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> instances: array<f32>;
@group(0) @binding(3) var<storage, read_write> visible: array<f32>;
// Each material run's instances: x the first, y one past the last.
@group(0) @binding(4) var<storage, read> runs: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> counts: array<atomic<u32>>;
@group(0) @binding(6) var<storage, read_write> args: array<DrawArgs>;
// Which run each draw draws.
@group(0) @binding(7) var<storage, read> arg_runs: array<u32>;

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if (index >= params.instance_count) {
        return;
    }
    let base = index * INSTANCE_FLOATS;
    // The model matrix's columns: x, y and z axes (scaled), then where it is.
    let x_axis = vec3<f32>(instances[base], instances[base + 1u], instances[base + 2u]);
    let y_axis = vec3<f32>(instances[base + 4u], instances[base + 5u], instances[base + 6u]);
    let z_axis = vec3<f32>(instances[base + 8u], instances[base + 9u], instances[base + 10u]);
    let center = vec3<f32>(instances[base + 12u], instances[base + 13u], instances[base + 14u]);
    let radius = params.radius * max(length(x_axis), max(length(y_axis), length(z_axis)));

    for (var plane = 0u; plane < frustum.count.x; plane++) {
        let p = frustum.planes[plane];
        if (dot(p.xyz, center) + p.w < -radius) {
            return;
        }
    }

    var run = 0u;
    for (var k = 0u; k < params.run_count; k++) {
        if (index >= runs[k].x && index < runs[k].y) {
            run = k;
        }
    }
    let slot = atomicAdd(&counts[run], 1u);
    let destination = (runs[run].x + slot) * INSTANCE_FLOATS;
    for (var f = 0u; f < INSTANCE_FLOATS; f++) {
        visible[destination + f] = instances[base + f];
    }
}

@compute @workgroup_size(64)
fn count(@builtin(global_invocation_id) id: vec3<u32>) {
    let arg = id.x;
    if (arg >= params.arg_count) {
        return;
    }
    args[arg].instance_count = atomicLoad(&counts[arg_runs[arg]]);
}
