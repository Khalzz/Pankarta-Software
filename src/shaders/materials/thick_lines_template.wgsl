// The template every Lines shader is built from (see core::
// shader_library): thick lines - one instance per segment, widened to a fixed
// width in pixels on screen (see engine::visuals::thick_lines). Each
// instance draws 6 vertices: a quad from `start` to `end`, `width` pixels
// across. The `fragment` hook, pasted where the HOOKS line is, gets each
// pixel's color. Group 0 is the material's own, 1 the camera, 2 the lines'
// (below), 3 the light.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    view_pos: vec4<f32>,
};

struct LineUniform {
    // The camera's world position - instances are in world space, the
    // camera's view_proj expects positions relative to the camera.
    camera_position: vec4<f32>,
    // Screen size in pixels (x, y).
    screen: vec4<f32>,
    // x: how many of `mask`'s edges are used - 0, no mask. y: 1 when the
    // lines are in screen pixels (from the top left), not the world. z: 1 when
    // the widths are world units, not pixels. w: the least width then, in pixels.
    mask_info: vec4<f32>,
    // A convex outline on screen to draw inside: each edge (a, b, c) keeps a
    // pixel (x, y) while a*x + b*y + c >= 0.
    mask: array<vec4<f32>, 32>,
};

@group(2) @binding(0)
var<uniform> lines: LineUniform;

@group(1) @binding(0)
var<uniform> camera: CameraUniform;

struct LineInstance {
    // The point before `start` and after `end`: where the line turns a
    // corner there, the neighbouring segment's far end.
    @location(0) prev: vec3<f32>,
    @location(1) start: vec3<f32>,
    @location(2) end: vec3<f32>,
    @location(3) next: vec3<f32>,
    @location(4) color: vec4<f32>,
    @location(5) width: f32,
    // What's at `start` (x) and `end` (y): a CAP_ where the line stops, a
    // JOIN_ where it turns a corner (see engine::visuals::thick_lines).
    @location(6) ends: vec2<u32>,
};

const CAP_SQUARE: u32 = 0u;
const CAP_ROUND: u32 = 1u;
const JOIN_MITER: u32 = 2u;
const JOIN_BEVEL: u32 = 3u;
const JOIN_ROUND: u32 = 4u;
// A miter whose point is further than this many widths from its inner
// corner is beveled instead: cos(half the turn) under 1 / 4.
const MITER_MIN_COS: f32 = 0.25;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    // The points before, at the start of, at the end of and after this
    // segment, on the target in pixels from its top left - where fs_main's
    // pixel is, so neighbouring segments agree exactly on who draws what.
    @location(1) @interpolate(flat) prev_start: vec4<f32>,
    @location(2) @interpolate(flat) end_next: vec4<f32>,
    @location(3) @interpolate(flat) ends: vec2<u32>,
    @location(4) @interpolate(flat) half_width: f32,
};

// Moves `a` along to `b` until it's in front of the camera (clip w > NEAR) -
// a segment running behind the camera is cut where it crosses, not flipped.
const NEAR: f32 = 0.01;
// And cut where it leaves a band round the screen this many times its half
// size: a point just in front of the camera but far off to the side lands
// millions of pixels away, where a float can't tell one pixel from the next -
// the line breaks up into dashes. Past the band nothing's on screen anyway.
const GUARD: f32 = 4.0;

// How far inside each of the planes that keep a clip-space point drawable
// `p` is (+ inside): in front of the camera, and inside the guard band.
fn inside_of(p: vec4<f32>) -> array<f32, 5> {
    return array<f32, 5>(p.w - NEAR, GUARD * p.w - p.x, GUARD * p.w + p.x, GUARD * p.w - p.y, GUARD * p.w + p.y);
}

// The part of a -> b (from x to y, 0 at a and 1 at b) inside every one of
// `inside_of`'s planes - x > y: none of it.
fn clip_range(a: vec4<f32>, b: vec4<f32>) -> vec2<f32> {
    var da = inside_of(a);
    var db = inside_of(b);
    var range = vec2<f32>(0.0, 1.0);
    for (var i = 0u; i < 5u; i = i + 1u) {
        if (da[i] < 0.0 && db[i] < 0.0) {
            return vec2<f32>(1.0, 0.0);
        }
        if (da[i] < 0.0) {
            range.x = max(range.x, da[i] / (da[i] - db[i]));
        } else if (db[i] < 0.0) {
            range.y = min(range.y, da[i] / (da[i] - db[i]));
        }
    }
    return range;
}

// `far`, brought to at most `limit` pixels from `corner` along the same way -
// a neighbour's far point, kept where a float still has pixels to spare.
fn bounded(corner: vec2<f32>, far: vec2<f32>, limit: f32) -> vec2<f32> {
    let d = far - corner;
    let l = length(d);
    if (l <= limit) {
        return far;
    }
    return corner + d / l * limit;
}

fn clip_of(point: vec3<f32>) -> vec4<f32> {
    if (lines.mask_info.y > 0.5) {
        // Screen pixels straight to clip space.
        return vec4<f32>(point.x / lines.screen.x * 2.0 - 1.0, 1.0 - point.y / lines.screen.y * 2.0, 0.5, 1.0);
    }
    return camera.view_proj * vec4<f32>(point - lines.camera_position.xyz, 1.0);
}

// Where a clip-space point lands on the target, in pixels from its top left.
fn pixel_of(clip: vec4<f32>) -> vec2<f32> {
    let ndc = clip.xy / clip.w;
    return vec2<f32>((ndc.x * 0.5 + 0.5) * lines.screen.x, (0.5 - ndc.y * 0.5) * lines.screen.y);
}

fn direction_of(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    let d = b - a;
    let l = length(d);
    if (l < 1e-4) {
        return vec2<f32>(1.0, 0.0);
    }
    return d / l;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32, line: LineInstance) -> VertexOutput {
    var output: VertexOutput;
    output.color = line.color;

    let start = clip_of(line.start);
    let end = clip_of(line.end);
    var ends = line.ends;
    let range = clip_range(start, end);
    if (range.x > range.y) {
        // All behind the camera, or all far off the screen - nothing to draw.
        output.position = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        return output;
    }
    // An end cut at the camera or the guard band isn't its neighbour's point
    // any more: it's drawn as a square end there (off the screen, if it's the
    // band).
    let a = mix(start, end, range.x);
    let b = mix(start, end, range.y);
    if (range.x > 0.0) {
        ends.x = CAP_SQUARE;
    }
    if (range.y < 1.0) {
        ends.y = CAP_SQUARE;
    }
    let pixel_a = pixel_of(a);
    let pixel_b = pixel_of(b);
    // The farthest a neighbour's point is put from its corner (pixels)
    let limit = GUARD * max(lines.screen.x, lines.screen.y);
    var pixel_prev = pixel_a;
    var pixel_next = pixel_b;
    if (ends.x >= JOIN_MITER) {
        let prev = clip_of(line.prev);
        if (prev.w < NEAR) {
            ends.x = CAP_SQUARE;
        } else {
            pixel_prev = bounded(pixel_a, pixel_of(prev), limit);
        }
    }
    if (ends.y >= JOIN_MITER) {
        let next = clip_of(line.next);
        if (next.w < NEAR) {
            ends.y = CAP_SQUARE;
        } else {
            pixel_next = bounded(pixel_b, pixel_of(next), limit);
        }
    }

    let direction = direction_of(pixel_a, pixel_b);
    let across = vec2<f32>(-direction.y, direction.x);
    var width = line.width;
    if (lines.mask_info.z > 0.5 && lines.mask_info.y < 0.5) {
        // World units: as many pixels as that is at the line's distance.
        // The lens's own vertical scale: the length of the matrix's y row, which the camera's turning doesn't change
        // (its [1][1] alone does - it mixes the lens with where the camera looks).
        let focal = length(vec3<f32>(camera.view_proj[0][1], camera.view_proj[1][1], camera.view_proj[2][1]));
        // Its distance from the camera, not its depth: turning the camera must not change a line's width.
        let distance = max(length(0.5 * (line.start + line.end) - lines.camera_position.xyz), NEAR);
        width = line.width * 0.5 * lines.screen.y * focal / distance;
        width = max(width, lines.mask_info.w);
    }
    let half_width = width * 0.5;
    // Half the width either side, and a pixel more for the soft edge.
    let reach = half_width + 1.0;

    // How far past each end the quad goes: a cap's half width (and the
    // pixel); at a corner, the start draws nothing past its point (the
    // segment before draws the join) - a pixel more, as a margin - and the
    // end reaches the miter's point.
    var before = reach;
    if (ends.x >= JOIN_MITER) {
        before = 1.0;
    }
    var after = reach;
    if (ends.y == JOIN_MITER) {
        let turned = direction_of(pixel_b, pixel_next);
        let cos_half = length(direction + turned) * 0.5;
        if (cos_half >= MITER_MIN_COS) {
            after = max(reach, half_width * sqrt(max(1.0 - cos_half * cos_half, 0.0)) / cos_half + 1.0);
        }
    }

    // Two triangles: corners (end, side) - end 0 = start, 1 = end.
    var at_ends = array<f32, 6>(0.0, 1.0, 0.0, 0.0, 1.0, 1.0);
    var sides = array<f32, 6>(-1.0, -1.0, 1.0, 1.0, -1.0, 1.0);
    let at_end = at_ends[vertex_index] > 0.5;
    let side = sides[vertex_index];

    var base = a;
    var corner = pixel_a - direction * before;
    if (at_end) {
        base = b;
        corner = pixel_b + direction * after;
    }
    corner += across * side * reach;
    let ndc = vec2<f32>(corner.x / lines.screen.x * 2.0 - 1.0, 1.0 - corner.y / lines.screen.y * 2.0);
    output.position = vec4<f32>(ndc * base.w, base.z, base.w);
    output.prev_start = vec4<f32>(pixel_prev, pixel_a);
    output.end_next = vec4<f32>(pixel_b, pixel_next);
    output.ends = ends;
    output.half_width = half_width;
    return output;
}

// The light (group 3) carries the time - what `engine` is filled from.
struct Light {
    position: vec3<f32>,
    color: vec3<f32>,
    time: f32,
    camera_position: vec3<f32>,
    ambient: vec3<f32>,
}

@group(3) @binding(0)
var<uniform> light: Light;

// What the hook can read, as `engine` - see standard_template.wgsl's.
struct Engine {
    time: f32,
    camera_position: vec3<f32>,
    sun_direction: vec3<f32>,
    sun_color: vec3<f32>,
    // The light from the whole sky, falling on every surface whichever
    // way it faces.
    ambient_color: vec3<f32>,
}
var<private> engine: Engine;

fn engine_values() -> Engine {
    return Engine(light.time, light.camera_position, normalize(light.position), light.color, light.ambient);
}

// The `fragment` hook's pixel (see shader_library's module doc):
// - pixel: where it is on the target, in pixels from the top left;
// - color: what the engine draws there - the line's color, its soft edge in
//   its alpha. Returned unchanged, it changes nothing;
// - across: how far from the line's middle, in pixels (- one side, + the
//   other);
// - half_width: half the line's width, in pixels.
struct LineIn {
    pixel: vec2<f32>,
    color: vec4<f32>,
    across: f32,
    half_width: f32,
}

//@HOOKS

// How far along a -> b `pixel` is from a, in pixels.
fn along_of(pixel: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    return dot(pixel - a, direction_of(a, b));
}

// How far `pixel` is from its side of a -> b's middle line, in pixels (-
// one side, + the other).
fn across_of(pixel: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let d = direction_of(a, b);
    return dot(pixel - a, vec2<f32>(-d.y, d.x));
}

// How far `pixel` is from the segment a -> b, in pixels.
fn distance_to(pixel: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let along = along_of(pixel, a, b);
    if (along <= 0.0) {
        return length(pixel - a);
    }
    if (along >= length(b - a)) {
        return length(pixel - b);
    }
    return abs(across_of(pixel, a, b));
}

// A cap's coverage, `past` pixels beyond its point and `across` from the
// middle.
fn cap_coverage(kind: u32, past: f32, across: f32, half_width: f32) -> f32 {
    if (kind == CAP_ROUND) {
        return half_width + 0.5 - length(vec2<f32>(past, across));
    }
    return min(half_width + 0.5 - abs(across), half_width + 0.5 - past);
}

// A join's coverage at the corner `b`, where a -> b turns to b -> next - for
// a pixel past the end of a -> b and before the start of b -> next.
fn join_coverage(kind: u32, pixel: vec2<f32>, a: vec2<f32>, b: vec2<f32>, next: vec2<f32>, half_width: f32) -> f32 {
    if (kind == JOIN_ROUND) {
        return half_width + 0.5 - length(pixel - b);
    }
    // Inside both segments' widths, carried on past the corner: the miter.
    let bands = min(half_width + 0.5 - abs(across_of(pixel, a, b)), half_width + 0.5 - abs(across_of(pixel, b, next)));
    let direction = direction_of(a, b);
    let turned = direction_of(b, next);
    let cos_half = length(direction + turned) * 0.5;
    let outward = direction - turned;
    if ((kind == JOIN_MITER && cos_half >= MITER_MIN_COS) || length(outward) < 1e-4) {
        return bands;
    }
    // Cut flat across the corner, between the two outer edges' ends.
    let bevel = half_width * cos_half + 0.5 - dot(pixel - b, normalize(outward));
    return min(bands, bevel);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    engine = engine_values();
    let pixel = input.position.xy;
    let edges = u32(lines.mask_info.x);
    for (var i = 0u; i < edges; i = i + 1u) {
        let edge = lines.mask[i];
        if (dot(edge.xy, pixel) + edge.z < 0.0) {
            discard;
        }
    }

    // Which part of the line this pixel is in, and whether this segment or
    // a neighbour draws it - so each is drawn once, see
    // docs/shapes_and_lines.md. Before the start: a cap, or the segment
    // before's. Past the end: a cap, the join (where the next segment hasn't
    // started), or the next's. Along it: this one's, unless a neighbour also
    // runs past it and is nearer - the inside of a corner.
    let prev = input.prev_start.xy;
    let a = input.prev_start.zw;
    let b = input.end_next.xy;
    let next = input.end_next.zw;
    let half_width = input.half_width;
    let joined_start = input.ends.x >= JOIN_MITER;
    let joined_end = input.ends.y >= JOIN_MITER;
    let along = along_of(pixel, a, b);
    let segment_length = length(b - a);
    let across = across_of(pixel, a, b);
    var coverage = 0.0;
    if (along < 0.0) {
        if (joined_start) {
            discard;
        }
        coverage = cap_coverage(input.ends.x, -along, across, half_width);
    } else if (along > segment_length) {
        if (joined_end) {
            if (along_of(pixel, b, next) >= 0.0) {
                discard;
            }
            coverage = join_coverage(input.ends.y, pixel, a, b, next, half_width);
        } else {
            coverage = cap_coverage(input.ends.y, along - segment_length, across, half_width);
        }
    } else {
        coverage = half_width + 0.5 - abs(across);
        let own = distance_to(pixel, a, b);
        if (joined_start) {
            let along_prev = along_of(pixel, prev, a);
            if (along_prev >= 0.0 && along_prev <= length(a - prev) && distance_to(pixel, prev, a) <= own) {
                discard;
            }
        }
        if (joined_end) {
            let along_next = along_of(pixel, b, next);
            if (along_next >= 0.0 && along_next <= length(next - b) && distance_to(pixel, b, next) < own) {
                discard;
            }
        }
    }
    coverage = clamp(coverage, 0.0, 1.0);
    return fragment(LineIn(pixel, vec4<f32>(input.color.rgb, input.color.a * coverage), across, half_width));
}
