// Draws trails - ribbons built here, in the vertex shader, from the points
// ParticleRenderer lays and ages on the CPU (camera-relative), see
// engine::particles::renderer. Frame must match particles_update.wgsl;
// Point and Trail must match its GpuTrailPoint and GpuTrail.

struct Frame {
    camera_right: vec4<f32>,
    camera_up: vec4<f32>,
    camera_forward: vec4<f32>,
    camera_delta: vec4<f32>,
    wind: vec4<f32>,
    sun_direction: vec4<f32>,
    sun_color: vec4<f32>,
    gravity: vec4<f32>,
    ambient: vec4<f32>,
};

struct CameraUniform {
    view_proj: mat4x4<f32>,
    view_pos: vec4<f32>,
};

struct Point {
    // camera-relative
    position: vec3<f32>,
    age: f32,
    intensity: f32,
    // counts up point by point along the trail (sticks to the points)
    serial: f32,
    // 1 if joined to the next (older) point
    joined: u32,
    _padding: u32,
};

struct Trail {
    // width over life, 8 samples
    width: array<vec4<f32>, 2>,
    // color over life, 8 samples
    color: array<vec4<f32>, 8>,
    // lifetime, brightness, uv offset, soft fade distance (m)
    look: vec4<f32>,
    // lit, intensity scales size, intensity scales alpha, unused
    flags: vec4<f32>,
    // first point, point count, facing (0 camera, 1 upright, 2 ridge), unused
    range: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> frame: Frame;
@group(0) @binding(1)
var<storage, read> points: array<Point>;
@group(0) @binding(2)
var<storage, read> trails: array<Trail>;

// A ridge trail's base, as a fraction of its width (see TrailFacing::Ridge).
const RIDGE_BASE: f32 = 0.7;

@group(1) @binding(0)
var<uniform> camera: CameraUniform;

@group(2) @binding(0)
var t_scene_depth: texture_2d<f32>;

@group(3) @binding(0)
var t_sprite: texture_2d<f32>;
@group(3) @binding(1)
var s_sprite: sampler;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // linear rgb (brightness applied) + alpha
    @location(1) color: vec4<f32>,
    // lit (0/1), soft fade distance (m), shape (0 camera-facing wisp,
    // 1 upright curtain, 2 low-poly ridge), distance along the trail in points
    // (sticks to them)
    @location(2) params: vec4<f32>,
    // camera-relative
    @location(3) world_position: vec3<f32>,
};

// `v` made one long - `fallback` if it's too short to have a direction.
fn direction_or(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let length = length(v);
    if (length > 1e-6) {
        return v / length;
    }
    return fallback;
}

// Random 0..1 from a number, the same every time - the ridge's jitter per
// point.
fn point_hash(x: f32) -> f32 {
    let s = sin(x * 127.1) * 43758.547;
    return abs(s - trunc(s));
}

fn sample_width(trail: u32, t: f32) -> f32 {
    let x = clamp(t, 0.0, 1.0) * 7.0;
    let i = min(u32(x), 6u);
    let a = trails[trail].width[i / 4u][i % 4u];
    let b = trails[trail].width[(i + 1u) / 4u][(i + 1u) % 4u];
    return mix(a, b, x - f32(i));
}

fn sample_color(trail: u32, t: f32) -> vec4<f32> {
    let x = clamp(t, 0.0, 1.0) * 7.0;
    let i = min(u32(x), 6u);
    return mix(trails[trail].color[i], trails[trail].color[i + 1u], x - f32(i));
}

// Each segment (a point and the next older one, if they're joined) is two
// triangles - four for a ridge. Which of the two points each vertex is on,
// and which of that point's corners (2 across a ribbon, 3 across a ridge).
@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) trail: u32) -> VertexOutput {
    var out: VertexOutput;
    let range = trails[trail].range;
    let facing = range.z;
    let per_segment = select(6u, 12u, facing == 2u);
    let segment = range.x + vertex / per_segment;
    if (points[segment].joined == 0u) {
        // Not joined - a gap: every vertex at one spot draws nothing.
        out.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return out;
    }
    var steps = array<u32, 12>(0u, 0u, 1u, 0u, 1u, 1u, 0u, 0u, 1u, 0u, 1u, 1u);
    var ribbon_corners = array<u32, 6>(0u, 1u, 0u, 1u, 1u, 0u);
    var ridge_corners = array<u32, 12>(0u, 1u, 0u, 1u, 1u, 0u, 1u, 2u, 1u, 2u, 2u, 1u);
    let k = vertex % per_segment;
    let index = segment + steps[k];
    let corner = select(ribbon_corners[k % 6u], ridge_corners[k], facing == 2u);
    let p = points[index];

    // Along the trail: from its older neighbor to its newer one, within its
    // run of joined points.
    let camera_right = frame.camera_right.xyz;
    var newer = p.position;
    if (index > range.x && points[index - 1u].joined != 0u) {
        newer = points[index - 1u].position;
    }
    var older = p.position;
    if (p.joined != 0u) {
        older = points[index + 1u].position;
    }
    let tangent = direction_or(newer - older, camera_right);
    let to_camera = direction_or(-p.position, vec3<f32>(0.0, 1.0, 0.0));
    let side = direction_or(cross(tangent, to_camera), camera_right);

    let look = trails[trail].look;
    let flags = trails[trail].flags;
    let t = clamp(p.age / max(look.x, 1e-3), 0.0, 1.0);
    var width = sample_width(trail, t);
    if (flags.y > 0.5) {
        width *= p.intensity;
    }
    var color = sample_color(trail, t);
    if (flags.z > 0.5) {
        color.a *= p.intensity;
    }

    var position = p.position;
    var v = 0.0;
    let up = vec3<f32>(0.0, 1.0, 0.0);
    if (facing == 0u) {
        // Across the trail, facing the camera.
        v = f32(corner);
        position += side * (width * 0.5 * (v * 2.0 - 1.0));
    } else if (facing == 1u) {
        // Standing on the point, `width` tall.
        v = f32(corner);
        position += up * (width * v);
    } else {
        // A triangular cross-section: two base corners on the ground either
        // side and a peak `width` up - its height and lean jittered per point.
        let across = direction_or(cross(up, tangent), camera_right);
        let half_base = width * RIDGE_BASE * 0.5;
        if (corner == 0u) {
            position -= across * half_base;
        } else if (corner == 1u) {
            let height = width * (0.75 + 0.5 * point_hash(p.serial));
            let lean = (point_hash(p.serial + 91.0) - 0.5) * half_base;
            position += up * height + across * lean;
            v = 1.0;
        } else {
            position += across * half_base;
        }
    }

    out.clip_position = camera.view_proj * vec4<f32>(position, 1.0);
    out.uv = vec2<f32>(t + look.z, v);
    out.color = vec4<f32>(color.rgb * look.y, color.a);
    out.params = vec4<f32>(flags.x, look.w, f32(facing), p.serial);
    out.world_position = position;
    return out;
}

// A negative `far` is an orthographic lens's (see ParticleRenderer's
// camera_up.w): its depth is spread evenly from near to far.
fn linearize_depth(raw: f32, near: f32, far: f32) -> f32 {
    if (far < 0.0) {
        return near + (1.0 - raw) * (-far - near);
    }
    let depth = 1.0 - raw;
    let z_ndc = depth * 2.0 - 1.0;
    return (2.0 * near * far) / (far + near - z_ndc * (far - near));
}

fn hash(x: f32) -> f32 {
    return fract(sin(x * 127.1) * 43758.5453);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Each triangle's own flat normal, from how its surface changes across
    // the screen - before any branching (derivatives need uniform control
    // flow). Used by the low-poly ridge.
    let face_normal = normalize(cross(dpdx(in.world_position), dpdy(in.world_position)));

    let texel = textureSampleLevel(t_sprite, s_sprite, in.uv, 0.0);
    var rgb = in.color.rgb * texel.rgb;
    var alpha = in.color.a * texel.a;
    let shape = in.params.z;
    if (shape > 1.5) {
        // Low-poly ridge: solid, fading into the water at its base and a
        // little toward its peak - the facets do the rest.
        let v = in.uv.y;
        alpha *= smoothstep(0.0, 0.08, v) * (1.0 - 0.35 * v);
    } else if (shape > 0.5) {
        // Upright curtain (spray): solid from the water up, with a jagged,
        // low-poly top edge - straight lines between a random height per
        // step along it (params.w counts along the trail, stuck to its
        // points, so the pattern moves with them) - and uneven streaks.
        let v = in.uv.y;
        let along = in.params.w * 3.0;
        let step = floor(along);
        let top = mix(0.45 + 0.55 * hash(step), 0.45 + 0.55 * hash(step + 1.0), fract(along));
        let body = 1.0 - smoothstep(top - 0.04, top, v);
        let streaks = 0.6 + 0.4 * hash(step + 37.0);
        let into_water = smoothstep(0.0, 0.05, v);
        alpha *= body * streaks * into_water * (1.0 - 0.5 * v);
    } else {
        // Soft toward its edges, so it reads as a wisp, not a flat strip.
        let across = abs(in.uv.y * 2.0 - 1.0);
        alpha *= 1.0 - across * across;
    }

    if (in.params.x > 0.5) {
        if (shape > 1.5) {
            // Flat-shaded per face - turned toward the camera (both sides of
            // a face are seen), lit by how squarely it faces the sun.
            let to_camera = normalize(-in.world_position);
            let normal = select(-face_normal, face_normal, dot(face_normal, to_camera) > 0.0);
            let diffuse = max(dot(normal, frame.sun_direction.xyz), 0.0);
            rgb *= frame.ambient.rgb + frame.sun_color.rgb * diffuse * 1.1;
        } else {
            // A thin wisp - lit mostly by the sky, brighter the higher the sun.
            rgb *= frame.ambient.rgb + frame.sun_color.rgb * (0.4 + 0.6 * max(frame.sun_direction.y, 0.0));
        }
    }

    let soft_distance = in.params.y;
    if (soft_distance > 0.0) {
        let near = frame.camera_right.w;
        let far = frame.camera_up.w;
        let scene_raw = textureLoad(t_scene_depth, vec2<i32>(in.clip_position.xy), 0).x;
        let gap = linearize_depth(scene_raw, near, far) - linearize_depth(in.clip_position.z, near, far);
        alpha *= clamp(gap / soft_distance, 0.0, 1.0);
    }
    return vec4<f32>(rgb * alpha, alpha);
}
