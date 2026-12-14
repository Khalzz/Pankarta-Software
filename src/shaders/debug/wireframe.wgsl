// The wireframe debug view (see world3d::debug_views) - a mesh's edges,
// read straight from its model's own vertex and index buffers. Drawn as a
// line list of two points an edge, three edges a triangle: the vertex's
// number says which triangle, which edge and which end, and the index
// buffer which of the model's vertices that is.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    view_pos: vec4<f32>,
    near: f32,
    far: f32,
    orthographic: f32,
    _padding: f32,
    forward: vec4<f32>,
    // The camera's position in the scene's local space.
    position: vec4<f32>,
};

struct Transform {
    model_matrix: mat4x4<f32>,
    bounds_min: vec4<f32>,
    emissive: vec4<f32>,
    // Its entry in its model's pose buffer (x), and how many entries one
    // pose has (y) - see `part_matrix`.
    part: vec4<u32>,
};

// A model's vertices, as plain numbers - ModelVertex: position (3),
// texture coordinates (2), normal (3).
@group(0) @binding(0)
var<storage, read> vertices: array<f32>;
@group(0) @binding(1)
var<storage, read> indices: array<u32>;
// The mesh's first vertex in `vertices` - its indices count from there.
@group(0) @binding(2)
var<uniform> base_vertex: vec4<i32>;

@group(1) @binding(0)
var<uniform> camera: CameraUniform;

@group(2) @binding(0)
var<uniform> transform: Transform;

const FLOATS_PER_VERTEX: u32 = 8u;
const COLOR: vec4<f32> = vec4<f32>(0.2, 1.0, 0.4, 1.0);

struct InstanceInput {
    @location(5) model_matrix_0: vec4<f32>,
    @location(6) model_matrix_1: vec4<f32>,
    @location(7) model_matrix_2: vec4<f32>,
    @location(8) model_matrix_3: vec4<f32>,

    // Which of its model's poses it's drawn in (see `part_matrix`).
    @location(13) pose: f32,
};

//#part_poses

@vertex
fn vs_main(@builtin(vertex_index) number: u32, instance: InstanceInput) -> @builtin(position) vec4<f32> {
    let triangle = number / 6u;
    let edge = (number % 6u) / 2u;
    let corner = (edge + number % 2u) % 3u;
    let vertex = u32(i32(indices[triangle * 3u + corner]) + base_vertex.x) * FLOATS_PER_VERTEX;
    let position = vec3<f32>(vertices[vertex], vertices[vertex + 1u], vertices[vertex + 2u]);

    let model_matrix = mat4x4<f32>(instance.model_matrix_0, instance.model_matrix_1, instance.model_matrix_2, instance.model_matrix_3);
    let placed = model_matrix * part_matrix(instance.pose) * vec4<f32>(position, 1.0);
    var clip = camera.view_proj * vec4<f32>(placed.xyz - camera.position.xyz, 1.0);
    // A hair nearer than the surface it lies on (reversed-Z: nearer is
    // greater), so the surface doesn't hide it.
    clip.z = clip.z * 1.0005;
    return clip;
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return COLOR;
}
