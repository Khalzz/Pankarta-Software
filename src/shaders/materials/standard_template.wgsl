// The template every Surface shader is built from (see core::
// shader_library): the engine's inputs, the vertex and fragment work, and
// two hooks the shader fills in - pasted where the HOOKS line is. A hook it
// leaves out gets the default: `vertex` changes nothing, `fragment` returns
// the lit color. "engine/standard" is this with both defaults.
//
// Inputs (the model pipelines' bind groups - there are only four):
//   0 - the mesh's texture   1 - the camera
//   2 - the mesh's transform 3 - the light (it carries the time too, and
//       and its glow               the sun's shadow map)

struct CameraUniform {
    view_proj: mat4x4<f32>,
    view_pos: vec4<f32>,
    near: f32,
    far: f32,
    // 1: an orthographic lens (see CameraLens::orthographic), 0: perspective.
    orthographic: f32,
    _padding: f32,
    // Which way the camera looks (xyz, unit length).
    forward: vec4<f32>,
    // Where the camera is in the scene's local space - what a model's
    // position has taken off it to be camera-relative.
    position: vec4<f32>,
};

struct Transform {
    model_matrix: mat4x4<f32>,
    // The lowest corner of the mesh's geometry, in its model (see
    // MeshUniform).
    bounds_min: vec4<f32>,
    // Its material's emissive factor (rgb, linear) - see `emissive`.
    emissive: vec4<f32>,
    // Its entry in its model's pose buffer (x), and how many entries one
    // pose has (y) - see `part_matrix`.
    part: vec4<u32>,
};

struct Light {
    position: vec3<f32>,
    color: vec3<f32>,
    time: f32,
    camera_position: vec3<f32>,
    ambient: vec3<f32>,
    // How much of `ambient` reaches a surface facing straight down (see
    // Environment::set_ambient_ground).
    ambient_ground: f32,
    // Where a camera-relative position falls in each cascade's shadow map;
    // (x) how many cascades there are this frame (0: no shadows), (y) a
    // texel in a map's 0..1 coordinates, (z) how soft the edges are, in
    // texels, (w) the least they fade over, in meters (Shadows::blur).
    shadow_view_proj: array<mat4x4<f32>, 6>,
    shadow_params: vec4<f32>,
    // (x) 1: tint by cascade (DebugViews::shadow_cascades), (y) 1: the
    // scattered filter (ShadowFilter::Scattered).
    shadow_debug: vec4<f32>,
    // Each cascade's (x) texel in the world (m), and (y) how far from the
    // camera (m) it's read - a sphere around it, so where one hands over to
    // the next is a circle.
    shadow_cascades: array<vec4<f32>, 6>,
}

@group(0) @binding(0)
var t_diffuse: texture_2d<f32>;
@group(0) @binding(1)
var s_diffuse: sampler;

@group(1) @binding(0)
var<uniform> camera: CameraUniform;

@group(2) @binding(0)
var<uniform> transform: Transform;
// The mesh's emissive map (plain white if its material has none) - times
// `transform.emissive`, the light it gives off by itself (see `emissive`).
@group(2) @binding(1)
var t_emissive: texture_2d<f32>;
@group(2) @binding(2)
var s_emissive: sampler;

@group(3) @binding(0)
var<uniform> light: Light;
@group(3) @binding(1)
var shadow_map: texture_depth_2d_array;
@group(3) @binding(2)
var shadow_sampler: sampler_comparison;

// What every hook can read, as `engine`.
struct Engine {
    // Seconds, counting up (back to 0 every 10000 s).
    time: f32,
    // The camera's true position in the world - every position a hook gets
    // is relative to it (add it back for the true world position).
    camera_position: vec3<f32>,
    // Which way the sun is, and its light's color.
    sun_direction: vec3<f32>,
    sun_color: vec3<f32>,
    // The light from the whole sky, falling on every surface whichever
    // way it faces.
    ambient_color: vec3<f32>,
    // The camera's near and far planes - what `linear_depth` uses.
    near: f32,
    far: f32,
    // Which way the camera looks (unit length), and whether its lens is
    // orthographic - every pixel seen from that same way, not from a point
    // (see `view_direction`).
    camera_forward: vec3<f32>,
    orthographic: bool,
}
var<private> engine: Engine;

fn engine_values() -> Engine {
    return Engine(light.time, light.camera_position, normalize(light.position), light.color, light.ambient, camera.near, camera.far, camera.forward.xyz, camera.orthographic > 0.5);
}

// How far from the camera (world units) a raw depth is - one read from the
// depth so far (`reads: [Depth]`), or a point's own (its clip-space z / w).
// Depths here are reversed: 1 at the near plane, 0 at the far one.
fn linear_depth(raw: f32) -> f32 {
    if (camera.orthographic > 0.5) {
        // An orthographic lens spreads depth evenly from near to far.
        return camera.near + (1.0 - raw) * (camera.far - camera.near);
    }
    let z = 1.0 - 2.0 * raw;
    return 2.0 * camera.near * camera.far / (camera.far + camera.near - z * (camera.far - camera.near));
}

// The way a point (camera-relative, like every hook's `position`) is seen
// from: from the camera toward it (unit length). With an orthographic lens
// every point is seen the same way - the way the camera looks. Turned
// around (`-view_direction(p)`) it's toward the camera: for reflections,
// glints and fresnel.
fn view_direction(position: vec3<f32>) -> vec3<f32> {
    if (camera.orthographic > 0.5) {
        return camera.forward.xyz;
    }
    return normalize(position);
}

// The `vertex` hook's vertex: where it is (relative to the camera), its
// normal and its texture coordinates.
struct VertexIn {
    position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
}

// The `fragment` hook's pixel.
struct FragmentIn {
    // Where it is: relative to the camera, and in the scene. The scene's
    // numbers are the floating origin's (see WorldOrigin): they jump by
    // whole kilometers when it moves, so a pattern fixed in the world
    // (tiles, noise, waves) adds `params.origin_offset` - see
    // `Material::world_period`.
    position: vec3<f32>,
    world_position: vec3<f32>,
    // The surface's normal (unit length), facing the side that's seen.
    normal: vec3<f32>,
    uv: vec2<f32>,
    // The mesh's own texture here, and the color engine/standard draws -
    // lit by the sun, fogged far away.
    base_color: vec4<f32>,
    lit_color: vec4<f32>,
    front_facing: bool,
    // Where it is on its object, and the way its surface faces there - in
    // the object's own space, scaled like it: a point 1 m up a cube scaled
    // to 4 m tall is at y = 1 - turning or moving the object changes
    // neither.
    local_position: vec3<f32>,
    local_normal: vec3<f32>,
    // The lowest corner of the mesh's geometry, in the same space as
    // `local_position` - `local_position - local_bounds_min` measures from it
    // (0 at that corner, the mesh's size at the opposite one).
    local_bounds_min: vec3<f32>,
    // The light falling here (the sun and the ambient light) - times a
    // color, that color lit the way `lit_color` is (before far fog).
    lighting: vec3<f32>,
    // How much of the sun reaches here: 1 in full sun, 0 in shadow (or
    // facing away from it) - in between at a shadow's soft edge. 1 without
    // shadows, or on a node they don't fall on (Model::receives_shadows).
    shadow: f32,
    // The light the surface gives off by itself (linear, can pass 1) - its
    // glTF material's emissive map times its emissive factor, 0 for none.
    // Added to `lit_color` after the lighting, so it shows in the dark and
    // in shadow alike; a shader working out its own color adds it the same
    // way (`f.lighting * color + f.emissive`).
    emissive: vec3<f32>,
}

// Where a point the sun's view `clip` puts falls in its map (0..1).
fn shadow_uv(clip: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5);
}

// One read of cascade `cascade`'s map at `uv` + `offset`: 1 lit, 0 shadowed
// (blended over the 2x2 texels around it). The depth compared is the
// surface's own there - `depth` at `uv`, tilted along the surface by
// `tilt` (depth per map unit) - so a slope isn't taken for what's in its
// way; at most `max_tilt` either way, for a surface the sun sees edge-on.
fn shadow_read(uv: vec2<f32>, offset: vec2<f32>, depth: f32, tilt: vec2<f32>, max_tilt: f32, cascade: i32) -> f32 {
    let along = clamp(dot(tilt, offset), -max_tilt, max_tilt);
    return textureSampleCompareLevel(shadow_map, shadow_sampler, uv + offset, cascade, depth + along);
}

// The widest an edge fades either way, in a map's texels - the widest
// filter (see shadow_filter). A `blur` wider than this in a cascade's
// texels is read from a coarser cascade instead (see too_fine).
const MAX_SPREAD_TEXELS: f32 = 3.0;

// One of shadow_filter's reads: at `texels` (map texels) from `corner`
// (map units from `uv`).
fn filter_read(uv: vec2<f32>, corner: vec2<f32>, texels: vec2<f32>, depth: f32, tilt: vec2<f32>, max_tilt: f32, cascade: i32) -> f32 {
    return shadow_read(uv, corner + texels * light.shadow_params.y, depth, tilt, max_tilt, cascade);
}

// Cascade `cascade`'s map filtered around `uv` (see shadow_read for the
// rest): a weighted grid of reads, each already blending its 2x2 texels -
// a smooth tent-like fade over an edge, the same at every pixel, no noise.
// `size` is the grid it adds up to in texels: 1 (one read - hard, the
// texels' steps show), 3, 5 or 7 - 4, 9 or 16 reads, fading over about 3,
// 5 and 6 texels. The weights and offsets are Castano's "optimized PCF"
// (The Witness), worked out per axis from where `uv` falls in its texel.
// Written out read by read, with no arrays: a GPU keeps an array indexed
// by a loop in slow memory, and that cost more than the reads themselves.
fn shadow_filter(uv: vec2<f32>, depth: f32, tilt: vec2<f32>, max_tilt: f32, cascade: i32, size: i32) -> f32 {
    if (size <= 1) {
        return shadow_read(uv, vec2<f32>(0.0), depth, tilt, max_tilt, cascade);
    }
    let texel_uv = light.shadow_params.y;
    let p = uv / texel_uv;
    let base = floor(p + 0.5);
    let s = p + 0.5 - base;
    // From `uv` to the texel corner the offsets are from (map units).
    let c = (base - 0.5) * texel_uv - uv;
    if (size == 3) {
        let w0 = 3.0 - 2.0 * s;
        let w1 = 1.0 + 2.0 * s;
        let o0 = (2.0 - s) / w0 - 1.0;
        let o1 = s / w1 + 1.0;
        let row0 = w0.x * filter_read(uv, c, vec2<f32>(o0.x, o0.y), depth, tilt, max_tilt, cascade)
            + w1.x * filter_read(uv, c, vec2<f32>(o1.x, o0.y), depth, tilt, max_tilt, cascade);
        let row1 = w0.x * filter_read(uv, c, vec2<f32>(o0.x, o1.y), depth, tilt, max_tilt, cascade)
            + w1.x * filter_read(uv, c, vec2<f32>(o1.x, o1.y), depth, tilt, max_tilt, cascade);
        // Each axis's weights add up to 4.
        return (w0.y * row0 + w1.y * row1) / 16.0;
    }
    if (size == 5) {
        let w0 = 4.0 - 3.0 * s;
        let w1 = vec2<f32>(7.0);
        let w2 = 1.0 + 3.0 * s;
        let o0 = (3.0 - 2.0 * s) / w0 - 2.0;
        let o1 = (3.0 + s) / w1;
        let o2 = s / w2 + 2.0;
        var lit = 0.0;
        for (var j = 0; j < 3; j++) {
            let oy = select(select(o2.y, o1.y, j == 1), o0.y, j == 0);
            let wy = select(select(w2.y, w1.y, j == 1), w0.y, j == 0);
            let row = w0.x * filter_read(uv, c, vec2<f32>(o0.x, oy), depth, tilt, max_tilt, cascade)
                + w1.x * filter_read(uv, c, vec2<f32>(o1.x, oy), depth, tilt, max_tilt, cascade)
                + w2.x * filter_read(uv, c, vec2<f32>(o2.x, oy), depth, tilt, max_tilt, cascade);
            lit += wy * row;
        }
        // Each axis's weights add up to 12.
        return lit / 144.0;
    }
    let w0 = 5.0 * s - 6.0;
    let w1 = 11.0 * s - 28.0;
    let w2 = -(11.0 * s + 17.0);
    let w3 = -(5.0 * s + 1.0);
    let o0 = (4.0 * s - 5.0) / w0 - 3.0;
    let o1 = (4.0 * s - 16.0) / w1 - 1.0;
    let o2 = -(7.0 * s + 5.0) / w2 + 1.0;
    let o3 = -s / w3 + 3.0;
    var lit = 0.0;
    for (var j = 0; j < 4; j++) {
        let oy = select(select(select(o3.y, o2.y, j == 2), o1.y, j == 1), o0.y, j == 0);
        let wy = select(select(select(w3.y, w2.y, j == 2), w1.y, j == 1), w0.y, j == 0);
        let row = w0.x * filter_read(uv, c, vec2<f32>(o0.x, oy), depth, tilt, max_tilt, cascade)
            + w1.x * filter_read(uv, c, vec2<f32>(o1.x, oy), depth, tilt, max_tilt, cascade)
            + w2.x * filter_read(uv, c, vec2<f32>(o2.x, oy), depth, tilt, max_tilt, cascade)
            + w3.x * filter_read(uv, c, vec2<f32>(o3.x, oy), depth, tilt, max_tilt, cascade);
        lit += wy * row;
    }
    // Each axis's weights add up to -52.
    return lit / 2704.0;
}

// A number in 0..1 that changes from pixel to pixel at `pixel` (screen
// pixels) with no pattern the eye picks up - Jimenez's interleaved gradient
// noise. The same at a pixel every frame: without TAA to average them, noise
// that changes every frame shows as flicker.
fn pixel_noise(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
}

// Cascade `cascade`'s map filtered around `uv` (see shadow_read for the
// rest) with reads scattered over a disk `radius` texels across: a Vogel
// spiral turned a different way at each pixel (`pixel`, see pixel_noise).
// Where a grid's reads give every pixel along an edge the same steps (the
// texels' staircase, smoothed), these give each pixel its own, so the steps
// turn into fine grain. `count` reads.
fn shadow_scattered(uv: vec2<f32>, depth: f32, tilt: vec2<f32>, max_tilt: f32, cascade: i32, radius: f32, count: i32, pixel: vec2<f32>) -> f32 {
    let turn = pixel_noise(pixel) * 6.2831853;
    let reach = radius * light.shadow_params.y;
    var lit = 0.0;
    for (var i = 0; i < count; i++) {
        let angle = f32(i) * 2.3999632 + turn;
        let out = sqrt((f32(i) + 0.5) / f32(count)) * reach;
        lit += shadow_read(uv, vec2<f32>(cos(angle), sin(angle)) * out, depth, tilt, max_tilt, cascade);
    }
    return lit / f32(count);
}

// How much of the sun reaches `position` (camera-relative) on a surface
// facing `normal` in cascade `cascade`'s map - 1 lit, 0 shadowed: what the
// sun sees there is compared with how far the point is from it, at a few
// texels around (softer edges the farther apart) - or -1: not in its map.
// `normal` is the triangle's own (flat) one, not the smoothed normal it's
// lit with: the depth compared follows the actual surface, and on low-poly
// geometry a smoothed normal strays from it enough to shade itself.
// `pixel`: the screen pixel, for the scattered filter.
fn cascade_shadow(position: vec3<f32>, normal: vec3<f32>, cascade: i32, pixel: vec2<f32>) -> f32 {
    let view_proj = light.shadow_view_proj[cascade];
    let texel_world = light.shadow_cascades[cascade].x;
    let texel_uv = light.shadow_params.y;
    // How far either way the edge fades, in this map's texels: `softness`,
    // or `blur` meters if that's wider - at most MAX_SPREAD_TEXELS. Which
    // filter that takes, and how far out its reads go (in texels).
    let spread_texels = min(max(light.shadow_params.z, light.shadow_params.w / texel_world), MAX_SPREAD_TEXELS);
    var size = 7;
    if (spread_texels < 0.5) {
        size = 1;
    } else if (spread_texels <= 1.5) {
        size = 3;
    } else if (spread_texels <= 2.5) {
        size = 5;
    }
    let reach_world = f32(size / 2 + 1) * texel_world;
    // Far enough inside the map that every texel read is in it.
    let margin = f32(size / 2 + 2) * texel_uv;

    // Kept from shading itself (acne - stripes, rings and speckles where the
    // map's depth and the surface's swap back and forth), without moving it
    // past what's right over it (that leaks light around shadows' edges):
    // - lifted off the surface by 1.5 texels, never less than 3 mm (on a
    //   fine map, a texel is less than how far smooth normals stray from a
    //   low-poly surface), and toward the sun by a texel per how edge-on it
    //   is (each read's own 2x2 texels);
    // - each read around the point compares the surface's depth where that
    //   read lands, not the point's (see shadow_read): the tilt of its plane
    //   as the sun sees it, from two steps along the surface.
    let sun = normalize(light.position);
    let facing = clamp(dot(normal, sun), 0.05, 1.0);
    let slope = min(sqrt(1.0 - facing * facing) / facing, 4.0);
    let lifted = position + normal * max(texel_world * 1.5, 0.003) + sun * texel_world * slope;
    let clip = view_proj * vec4<f32>(lifted, 1.0);
    let uv = shadow_uv(clip);
    if (any(uv < vec2<f32>(margin)) || any(uv > vec2<f32>(1.0 - margin)) || clip.z > 1.0) {
        return -1.0;
    }

    // Two steps along the surface (any two at right angles), and where each
    // moves it in the map and in depth - the plane's tilt solves
    // depth = tilt . uv for both.
    let other = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(normal.y) > 0.9);
    let along_a = normalize(cross(normal, other));
    let along_b = cross(normal, along_a);
    let clip_a = view_proj * vec4<f32>(lifted + along_a, 1.0);
    let clip_b = view_proj * vec4<f32>(lifted + along_b, 1.0);
    let step_a = vec3<f32>(shadow_uv(clip_a) - uv, clip_a.z - clip.z);
    let step_b = vec3<f32>(shadow_uv(clip_b) - uv, clip_b.z - clip.z);
    let determinant = step_a.x * step_b.y - step_a.y * step_b.x;
    var tilt = vec2<f32>(0.0);
    if (abs(determinant) > 1e-12) {
        tilt = vec2<f32>(step_a.z * step_b.y - step_b.z * step_a.y, step_b.z * step_a.x - step_a.z * step_b.x) / determinant;
    }
    // A slope of at most 4 (as `slope`) out to the farthest read: how much
    // depth that is, from a step toward the sun.
    let depth_per_meter = abs((view_proj * vec4<f32>(lifted + sun, 1.0)).z - clip.z);
    let max_tilt = depth_per_meter * reach_world * 4.0;
    // Past the map's far side (away from the sun) nothing was drawn - a read
    // compared deeper than that is taken for shadow. So the point has to be
    // in by more than any read's depth strays from it.
    if (clip.z + max_tilt >= 1.0) {
        return -1.0;
    }
    if (light.shadow_debug.y > 0.5 && size > 1) {
        // About as many reads, and as wide a fade, as the grid of that size.
        return shadow_scattered(uv, clip.z, tilt, max_tilt, cascade, f32(size) * 0.5, 4 + size * 2 - 2, pixel);
    }
    return shadow_filter(uv, clip.z, tilt, max_tilt, cascade, size);
}

// Whether cascade `cascade`'s texels are too fine for `blur` (more than
// MAX_SPREAD_TEXELS of them) while a coarser one is left - which then reads
// it instead: as smooth, with no more reads (detail finer than the blur is
// smeared out anyway).
fn too_fine(cascade: i32, cascades: i32) -> bool {
    return cascade + 1 < cascades && light.shadow_params.w > MAX_SPREAD_TEXELS * light.shadow_cascades[cascade].x;
}

// Where, out of a cascade's radius, it starts handing over to the next one
// (or, the last, fading out) - the band both are read in.
const HANDOVER: f32 = 0.85;

// The first cascade read at `distance` from the camera: the smallest whose
// sphere it's in (and fine enough for `blur` - see too_fine) - `cascades`
// past the last.
fn first_cascade(distance: f32, cascades: i32) -> i32 {
    var cascade = 0;
    while (cascade < cascades && (distance >= light.shadow_cascades[cascade].y || too_fine(cascade, cascades))) {
        cascade++;
    }
    return cascade;
}

// How much of the sun reaches `position` (camera-relative) on a surface
// facing `normal` - 1 lit, 0 shadowed. Cascades are spheres around the
// camera, the nearest the sharpest: a pixel reads the one its distance
// falls in - one map, so one filter - and, toward that sphere's edge, the
// next one too, blended so where one hands over is a soft circle, not a
// line. The last one fades into full sun at its edge (`Shadows::distance`).
// `normal`: the triangle's own (flat) normal - see cascade_shadow; `pixel`
// the screen pixel.
fn sun_shadow(position: vec3<f32>, normal: vec3<f32>, pixel: vec2<f32>) -> f32 {
    let cascades = i32(light.shadow_params.x);
    let distance = length(position);
    for (var cascade = first_cascade(distance, cascades); cascade < cascades; cascade++) {
        let here = cascade_shadow(position, normal, cascade, pixel);
        // Not in its map after all (far along the sun): the next one.
        if (here < 0.0) {
            continue;
        }
        let blend = smoothstep(HANDOVER, 1.0, distance / light.shadow_cascades[cascade].y);
        if (blend == 0.0) {
            return here;
        }
        // The next one out - or, after the last, full sun.
        var next = 1.0;
        if (cascade + 1 < cascades) {
            let out = cascade_shadow(position, normal, cascade + 1, pixel);
            next = select(out, 1.0, out < 0.0);
        }
        return mix(here, next, blend);
    }
    return 1.0;
}

// DebugViews::shadow_cascades: the color of the cascade `position` reads
// its shadow from (red, green, blue, yellow, cyan, magenta - nearest
// first), blended into
// the next one's where sun_shadow blends them; white past the last.
fn cascade_tint(position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    var colors = array<vec3<f32>, 6>(
        vec3<f32>(1.0, 0.25, 0.25), vec3<f32>(0.25, 1.0, 0.25), vec3<f32>(0.3, 0.45, 1.0), vec3<f32>(1.0, 0.9, 0.2),
        vec3<f32>(0.2, 0.95, 1.0), vec3<f32>(1.0, 0.35, 1.0),
    );
    let cascades = i32(light.shadow_params.x);
    let distance = length(position);
    let cascade = first_cascade(distance, cascades);
    if (cascade >= cascades) {
        return vec3<f32>(1.0);
    }
    var next = vec3<f32>(1.0);
    if (cascade + 1 < cascades) {
        next = colors[cascade + 1];
    }
    return mix(colors[cascade], next, smoothstep(HANDOVER, 1.0, distance / light.shadow_cascades[cascade].y));
}

//@HOOKS

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) tex_coords: vec2<f32>,
    @location(2) normal: vec3<f32>,
}

struct InstanceInput {
    @location(5) model_matrix_0: vec4<f32>,
    @location(6) model_matrix_1: vec4<f32>,
    @location(7) model_matrix_2: vec4<f32>,
    @location(8) model_matrix_3: vec4<f32>,

    // Lighting rotation
    @location(9) normal_matrix_0: vec3<f32>,
    @location(10) normal_matrix_1: vec3<f32>,
    @location(11) normal_matrix_2: vec3<f32>,

    // 1 if shadows fall on it, 0 if not (its node's Model::receives_shadows).
    @location(12) receives_shadows: f32,

    // Which of its model's poses it's drawn in (see `part_matrix`).
    @location(13) pose: f32,
};

// Where the mesh is in its model, in the instance's pose (the engine fills
// this in - see docs/instanced_parts.md).
//#part_poses

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) tex_coords: vec2<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) world_position: vec3<f32>,
    @location(3) view_depth: f32, // Used for fog calculation
    @location(4) local_position: vec3<f32>,
    @location(5) local_normal: vec3<f32>,
    @location(6) local_bounds_min: vec3<f32>,
    @location(7) receives_shadows: f32,
};

@vertex
fn vs_main(model: VertexInput, instance: InstanceInput) -> VertexOutput {
    engine = engine_values();
    let model_matrix = mat4x4<f32>(
        instance.model_matrix_0,
        instance.model_matrix_1,
        instance.model_matrix_2,
        instance.model_matrix_3,
    );

    let normal_matrix = mat3x3<f32>(
        instance.normal_matrix_0,
        instance.normal_matrix_1,
        instance.normal_matrix_2,
    );

    // Placed in the scene's local space, then made camera-relative - what
    // everything after this works in.
    let part = part_matrix(instance.pose);
    let placed = model_matrix * part * vec4<f32>(model.position, 1.0);
    let world_position = vec4<f32>(placed.xyz - camera.position.xyz, 1.0);
    // The normal goes through the mesh's own turn and size in its model too.
    // By the cofactor matrix, not `part` itself: under a size that differs per
    // axis the latter tilts normals off their surface. Its sign is put back
    // for a mirrored part.
    let x = part[0].xyz;
    let y = part[1].xyz;
    let z = part[2].xyz;
    let cofactor = mat3x3<f32>(cross(y, z), cross(z, x), cross(x, y));
    let mirrored = select(1.0, -1.0, dot(x, cross(y, z)) < 0.0);
    let turned = normalize(cofactor * model.normal) * mirrored;
    let v = vertex(VertexIn(world_position.xyz, normal_matrix * turned, model.tex_coords));

    var out: VertexOutput;
    out.tex_coords = v.uv;
    out.world_normal = v.normal;
    out.world_position = v.position;
    out.clip_position = camera.view_proj * vec4<f32>(v.position, 1.0);

    // How far away it is, for fog: from the camera - or, with an
    // orthographic lens, along the way it looks (its position isn't where
    // the view starts from).
    out.view_depth = length(camera.view_pos.xyz - out.world_position);
    if (camera.orthographic > 0.5) {
        out.view_depth = max(dot(out.world_position, camera.forward.xyz), 0.0);
    }

    // Back into the object's own (scaled) space: the instance's matrix is
    // place x turn x size, and `normal_matrix` its turn alone - so undoing
    // the place and the turn leaves the size in. The place is in the
    // scene's local space, `v.position` camera-relative: the camera comes
    // off the place first.
    let unturn = transpose(normal_matrix);
    let place = model_matrix[3].xyz - camera.position.xyz;
    out.local_position = unturn * (v.position - place);
    out.local_normal = unturn * v.normal;
    // The corner sized like the object: its size is the length of each of
    // its matrix's first three columns.
    let size = vec3<f32>(length(model_matrix[0].xyz), length(model_matrix[1].xyz), length(model_matrix[2].xyz));
    out.local_bounds_min = size * transform.bounds_min.xyz;
    out.receives_shadows = instance.receives_shadows;

    return out;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    engine = engine_values();
    let object_color: vec4<f32> = textureSample(t_diffuse, s_diffuse, in.tex_coords);

    // For double-sided meshes (backface culling off) the back face is
    // rasterized with the same interpolated normal as the front - flip it so
    // it's lit as the surface it actually is. Single-sided meshes only ever
    // hit the front face, so this is a no-op for them.
    var normal = normalize(in.world_normal);
    if (!front_facing) {
        normal = -normal;
    }
    // The triangle's own flat normal (from how the position changes across
    // neighbouring pixels - here, before any branch, where that's defined),
    // turned to the side `normal` is on - what the shadow is read with (see
    // cascade_shadow). The smoothed one, if it's degenerate.
    let face_cross = cross(dpdx(in.world_position), dpdy(in.world_position));
    var face_normal = normal;
    if (dot(face_cross, face_cross) > 1e-20) {
        face_normal = normalize(face_cross);
        if (dot(face_normal, normal) < 0.0) {
            face_normal = -face_normal;
        }
    }

    let light_dir = normalize(light.position - in.world_position);

    let diffuse_strength = max(dot(normal, light_dir), 0.0);
    var shadow = 1.0;
    if (in.receives_shadows > 0.5) {
        // Facing away from the sun it doesn't reach - no map to read.
        shadow = 0.0;
        if (diffuse_strength > 0.0) {
            shadow = sun_shadow(in.world_position, face_normal, in.clip_position.xy);
            // A face the sun barely grazes fades into shadow: there the map
            // can't tell the face from what's over it (a zigzag of light and
            // shadow - acne), and it gets little sun anyway.
            if (light.shadow_params.x > 0.5) {
                shadow *= smoothstep(0.0, 0.2, dot(face_normal, normalize(light.position)));
            }
        }
    }
    let diffuse_color = light.color * diffuse_strength * shadow;

    // The sky is brighter than the ground: a surface gets all the ambient
    // light facing up, `ambient_ground` of it facing down, blended between.
    // Undersides and downward faces - under a dashboard, in a footwell -
    // read darker than tops instead of all the same flat grey.
    let ambient = light.ambient * mix(light.ambient_ground, 1.0, normal.y * 0.5 + 0.5);
    var lighting = ambient + diffuse_color;
    // DebugViews::shadow_cascades - in the light every hook gets, so a
    // game's shader (engine/tiled too) shows it like engine/standard.
    if (light.shadow_debug.x > 0.5 && in.receives_shadows > 0.5 && light.shadow_params.x > 0.5) {
        lighting *= cascade_tint(in.world_position, face_normal);
    }
    // What it gives off by itself - after the lighting, so the sun, the
    // shadows and the ambient light don't change it.
    let emissive = textureSample(t_emissive, s_emissive, in.tex_coords).rgb * transform.emissive.rgb;
    let result = lighting * object_color.xyz + emissive;

    // Long-distance atmospheric haze - same start/end as water.wgsl's fog,
    // fading toward the clear-day sky's horizon haze (SkyColors::CLEAR_DAY's
    // haze - it doesn't follow a sky with other colors), since distant
    // objects are seen against the sky.
    let fog_start = 80000.0;
    let fog_end = 1400000.0;
    let fog_factor = smoothstep(fog_start, fog_end, in.view_depth);
    let fogged_color = mix(result, vec3<f32>(0.448, 0.604, 0.711), fog_factor);
    let lit = vec4<f32>(fogged_color, object_color.a);

    return fragment(FragmentIn(in.world_position, in.world_position + engine.camera_position, normal, in.tex_coords, object_color, lit, front_facing, in.local_position, normalize(in.local_normal), in.local_bounds_min, lighting, shadow, emissive));
}
