// The grass example's meadow - a Surface shader's hooks (see
// engine::core::shader_library), settings in grass.ron. It draws both the
// blades and the ground under them, so the two share their hills and colors.
//
// The meshes (grass.rs) say what each vertex is in its uv. x: below 0, the
// ground; 0 to 1, a blade (its random number); 2 and up, a flower's head
// (white, or from 3 yellow). y: how far up it is (0 root, 1 tip).

struct Params {
    root: vec4<f32>,
    tip: vec4<f32>,
    // What the distance fades to.
    haze: vec4<f32>,
    // Which way the wind blows (x, z).
    wind_direction: vec2<f32>,
    // How far a tip is pushed (m), and how fast the gusts travel (m/s).
    wind_strength: f32,
    wind_speed: f32,
}

// Where the blades shrink into the ground, in meters from the camera.
const FADE_START: f32 = 30.0;
const FADE_END: f32 = 42.0;

// The ground's height at `p` (world x, z) - grass.rs's `hill`.
fn hill(p: vec2<f32>) -> f32 {
    return 0.9 * sin(p.x * 0.07) * cos(p.y * 0.055) + 0.5 * sin((p.x + p.y) * 0.041 + 1.7);
}

fn hill_normal(p: vec2<f32>) -> vec3<f32> {
    let dx = hill(p + vec2<f32>(0.5, 0.0)) - hill(p - vec2<f32>(0.5, 0.0));
    let dz = hill(p + vec2<f32>(0.0, 0.5)) - hill(p - vec2<f32>(0.0, 0.5));
    return normalize(vec3<f32>(-dx, 1.0, -dz));
}

// How hard the wind blows at `p` (world x, z) now: broad gusts rolling
// downwind, with smaller ripples across them. About 0 to 1.
fn gust(p: vec2<f32>) -> f32 {
    let direction = normalize(params.wind_direction);
    let along = dot(p, direction) - engine.time * params.wind_speed;
    let across = dot(p, vec2<f32>(-direction.y, direction.x));
    let broad = sin(along * 0.28 + sin(across * 0.14) * 2.0);
    let ripple = sin(along * 1.1 + across * 0.7);
    return clamp(0.5 + 0.4 * broad + 0.1 * ripple, 0.0, 1.0);
}

fn vertex(v: VertexIn) -> VertexIn {
    var moved = v;
    let world = v.position + engine.camera_position;
    moved.normal = hill_normal(world.xz);
    if (v.uv.x < 0.0) {
        moved.position.y += hill(world.xz);
        return moved;
    }
    // Patches sit at height 0, so a vertex's own height is its height above
    // the ground. Far off it shrinks to nothing, leaving the ground.
    let fade = 1.0 - smoothstep(FADE_START, FADE_END, length(v.position.xz));
    let above = world.y * fade;

    // The root stays put, the tip moves the most.
    let height = v.uv.y * v.uv.y;
    // Each blade trembles on its own on top of the gusts.
    let flutter = sin(engine.time * (4.0 + fract(v.uv.x) * 3.0) + v.uv.x * 40.0) * 0.1;
    let bend = (gust(world.xz) + flutter) * params.wind_strength * height * fade;
    let direction = normalize(params.wind_direction);
    moved.position.x += direction.x * bend;
    moved.position.z += direction.y * bend;
    // Bent over, it reaches less high.
    moved.position.y = hill(world.xz) + above - bend * bend * 0.8 - (1.0 - fade) * 0.05 - engine.camera_position.y;
    return moved;
}

fn fragment(f: FragmentIn) -> vec4<f32> {
    let world = f.world_position.xz;
    var height = f.uv.y;
    var color: vec3<f32>;
    if (f.uv.x >= 2.0) {
        color = select(vec3<f32>(0.85, 0.88, 0.80), vec3<f32>(0.95, 0.65, 0.04), f.uv.x >= 3.0);
    } else {
        // The ground is the color of a blade's lower part, so the two melt
        // into one soft carpet.
        let ground = f.uv.x < 0.0;
        height = select(height, 0.3, ground);
        color = mix(params.root.rgb, params.tip.rgb, height);
        if (!ground) {
            color *= 0.92 + 0.16 * f.uv.x;
        }
        // Wide, soft patches of yellower and deeper green.
        let patches = sin(world.x * 0.11 + sin(world.y * 0.07) * 2.0) * sin(world.y * 0.13);
        color *= mix(vec3<f32>(0.85, 0.95, 1.05), vec3<f32>(1.25, 1.08, 0.75), patches * 0.5 + 0.5);
        // The gusts show as bright bands running over the field.
        let sheen = smoothstep(0.6, 0.95, gust(world)) * smoothstep(0.2, 1.0, height);
        color += params.tip.rgb * sheen * 0.45;
    }

    // Painted light: two flat tones with a soft step between them.
    let facing = smoothstep(0.45, 0.75, dot(f.normal, engine.sun_direction));
    // The shadow is read as on flat ground, not taken from `f.shadow`: that
    // one goes by each triangle's own face, and an upright blade's is edge-on
    // or away from the sun - whole blades would turn dark or lit at random.
    let sun = sun_shadow(f.position, f.normal, vec2<f32>(0.0)) * mix(0.65, 1.0, facing);
    var lit = color * (engine.ambient_color + engine.sun_color * sun * 0.85);

    // Sun through the tips, seen looking toward it.
    let toward_sun = max(dot(view_direction(f.position), engine.sun_direction), 0.0);
    lit += color * engine.sun_color * pow(toward_sun, 4.0) * height * sun * 0.6;

    let far = smoothstep(25.0, 230.0, length(f.position));
    return vec4<f32>(mix(lit, params.haze.rgb, far * 0.85), 1.0);
}
