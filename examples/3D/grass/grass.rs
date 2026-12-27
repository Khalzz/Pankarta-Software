//! A painterly meadow - soft bright grass on rolling hills, with flowers,
//! rocks and a tree - to try a game shader on: grass.wgsl and grass.ron
//! (both reloaded when saved while this runs).
//!
//! Moves like the walking example - its `Player` (../walking/player.rs) and
//! controls (../walking/input.ron): WASD to walk, the mouse to look, Space to
//! jump, Shift to run, Ctrl to crouch, F for a free camera, the scroll wheel
//! to zoom. Escape frees the mouse, a click takes it back.
//!
//! One patch of blades is built here as a mesh (`app.assets.add_mesh`) and
//! drawn by a grid of nodes, each turned differently to hide the repetition.

use pankarta_software::asset_manager::ModelVertex;
use pankarta_software::prelude::*;
use pankarta_software::nalgebra::Point3;
use pankarta_software::ui::ui_node::UiNode;
use pankarta_software::ui::ui_transform::SizeValue;
use pankarta_software::ui::widgets::text;
use pankarta_software::ui::TextStyle;

#[path = "../walking/player.rs"]
mod player;
use player::Player;

/// A patch's side (m), and how many blades are on it.
const PATCH_SIZE: f32 = 4.0;
const BLADES_PER_PATCH: usize = 800;
const FLOWERS_PER_PATCH: usize = 5;
/// Patches along each side of the field.
const PATCHES: i32 = 22;
/// The ground's side (m) and cells along it - well past the grass.
const GROUND_SIZE: f32 = 500.0;
const GROUND_CELLS: u32 = 250;

/// The ground's height at `x`, `z` - grass.wgsl's `hill`.
fn hill(x: f32, z: f32) -> f32 {
    0.9 * (x * 0.07).sin() * (z * 0.055).cos() + 0.5 * ((x + z) * 0.041 + 1.7).sin()
}

/// A flat grid, which grass.wgsl raises into the hills (uv.x below 0: the
/// ground).
fn ground_grid() -> (Vec<ModelVertex>, Vec<u32>) {
    let side = GROUND_CELLS + 1;
    let at = |i: u32| (i as f32 / GROUND_CELLS as f32 - 0.5) * GROUND_SIZE;
    let vertices = (0..side * side)
        .map(|i| ModelVertex { position: [at(i % side), 0.0, at(i / side)], tex_coords: [-1.0, 0.0], normal: [0.0, 1.0, 0.0] })
        .collect();
    let indices = (0..GROUND_CELLS * GROUND_CELLS)
        .flat_map(|cell| {
            let a = cell / GROUND_CELLS * side + cell % GROUND_CELLS;
            [a, a + side, a + 1, a + 1, a + side, a + side + 1]
        })
        .collect();
    (vertices, indices)
}

/// One patch of blades: each a tapered strip of two segments, standing at a
/// random place, turned and leaning its own way. A vertex's uv is its
/// blade's random number and how far up the blade it is (see grass.wgsl).
fn grass_patch() -> (Vec<ModelVertex>, Vec<u32>) {
    let mut vertices = Vec::with_capacity(BLADES_PER_PATCH * 5 + FLOWERS_PER_PATCH * 4);
    let mut indices = Vec::with_capacity(BLADES_PER_PATCH * 18);
    let random = |low: f32, high: f32| low + rand::random::<f32>() * (high - low);

    for _ in 0..BLADES_PER_PATCH {
        let root = Vector3::new(random(-0.5, 0.5), 0.0, random(-0.5, 0.5)) * PATCH_SIZE;
        let turn = random(0.0, std::f32::consts::TAU);
        let side = Vector3::new(turn.cos(), 0.0, turn.sin());
        let lean = Vector3::new(-turn.sin(), 0.0, turn.cos()) * random(0.02, 0.2);
        let height = random(0.28, 0.55);
        let half_width = random(0.025, 0.042);
        let blade = rand::random::<f32>();

        let start = vertices.len() as u32;
        // Lit as if facing up: the whole field shades evenly, like a lawn.
        let mut vertex = |position: Vector3<f32>, up: f32| {
            vertices.push(ModelVertex { position: position.into(), tex_coords: [blade, up], normal: [0.0, 1.0, 0.0] });
        };
        vertex(root - side * half_width, 0.0);
        vertex(root + side * half_width, 0.0);
        let middle = root + lean * 0.35 + Vector3::y() * height * 0.55;
        vertex(middle - side * half_width * 0.7, 0.55);
        vertex(middle + side * half_width * 0.7, 0.55);
        vertex(root + lean + Vector3::y() * height, 1.0);

        for [a, b, c] in [[0, 1, 3], [0, 3, 2], [2, 3, 4]] {
            // Both windings, so it's seen from either side.
            indices.extend([start + a, start + b, start + c, start + a, start + c, start + b]);
        }
    }

    // Little flowers: a flat diamond held just over the grass.
    for _ in 0..FLOWERS_PER_PATCH {
        let center = Vector3::new(random(-0.5, 0.5) * PATCH_SIZE, random(0.35, 0.5), random(-0.5, 0.5) * PATCH_SIZE);
        let size = random(0.035, 0.055);
        let kind = if rand::random::<f32>() < 0.7 { 2.0 } else { 3.0 } + rand::random::<f32>() * 0.9;
        let start = vertices.len() as u32;
        for corner in [Vector3::x(), Vector3::z(), -Vector3::x(), -Vector3::z()] {
            vertices.push(ModelVertex { position: (center + corner * size).into(), tex_coords: [kind, 0.9], normal: [0.0, 1.0, 0.0] });
        }
        for index in [0, 2, 1, 0, 3, 2] {
            indices.push(start + index);
        }
    }
    (vertices, indices)
}

/// What the player walks on: the hills as triangles, the same grid the
/// ground is drawn with.
fn ground_collider() -> ColliderBuilder {
    let (vertices, indices) = ground_grid();
    let points = vertices.iter().map(|vertex| {
        let [x, _, z] = vertex.position;
        Point3::new(x, hill(x, z), z)
    }).collect();
    let triangles = indices.chunks_exact(3).map(|triangle| [triangle[0], triangle[1], triangle[2]]).collect();
    ColliderBuilder::trimesh(points, triangles).expect("the ground grid makes a triangle mesh")
}

/// A node standing on the ground at `x`, `z`, its middle `up` above it.
fn on_hill(id: String, x: f32, z: f32, up: f32, mesh: Mesh) -> Node {
    Node::new(id)
        .with_property(Transform3D { position: Vector3::new(x, hill(x, z) + up, z), ..Default::default() })
        .with_property(mesh)
        // Solid, and with no body it stays put.
        .with_property(Colliders::new().add(Collider::from_own_mesh(ModelShape::ConvexHull)))
}

/// A ball of `color`, stretched to `scale` - for rocks and leaves.
fn blob(color: &'static str, scale: Vector3<f32>) -> Mesh {
    Mesh::sphere(1.0)
        .transform(Transform3D { scale, ..Default::default() })
        .material(Material::standard().color(Color::Hex(color)))
}

struct GrassScene;

impl GrassScene {
    fn new(scene: &mut Scene, app: &mut App) -> Self {
        app.environment.set_sky(Sky::Procedural {
            sun: true,
            colors: SkyColors {
                zenith: [0.030, 0.230, 0.650],
                horizon: [0.400, 0.680, 0.800],
                haze: [0.680, 0.800, 0.780],
                // Below the horizon there's no sea here: the grass's haze.
                sea_horizon: [0.340, 0.560, 0.640],
                sun: [1.0, 0.93, 0.75],
            },
        });
        // Shadow edges faded over a few centimeters, not a hard line.
        app.environment.set_shadows(Shadows { softness: 2.0, blur: 0.06, ..Default::default() });
        // A bright, cool sky light, so shadows stay soft and blue-green.
        app.environment.set_ambient_light([0.38, 0.46, 0.60]);

        let field = PATCH_SIZE * PATCHES as f32;
        let ground = Node::new("ground")
            .with_property(Transform3D::default())
            .with_property(Mesh::custom("meadow_ground").material(Material::shader("grass")))
            .with_property(Colliders::new().add(ground_collider()));

        // It makes the camera itself. It starts back from the rocks and the
        // tree, facing them.
        let (start_x, start_z) = (0.0, -14.0);
        let player = Node::new("player").with_behavior(Player::new(Vector3::new(start_x, hill(start_x, start_z) + 1.5, start_z)));

        let sun = Node::new("sun")
            .with_property(Transform3D::facing(Vector3::new(-0.5, -0.65, -0.3)))
            .with_property(Light::directional([1.0, 0.96, 0.88]));

        let mut nodes = vec![ground, player, sun];

        for x in 0..PATCHES {
            for z in 0..PATCHES {
                let position = Vector3::new((x as f32 + 0.5) * PATCH_SIZE - field / 2.0, 0.0, (z as f32 + 0.5) * PATCH_SIZE - field / 2.0);
                let quarters = rand::random::<u8>() % 4;
                nodes.push(Node::new(format!("grass_{x}_{z}"))
                    .with_property(Transform3D { position, rotation: rotation_from_degrees(Vector3::new(0.0, quarters as f32 * 90.0, 0.0)), ..Default::default() })
                    .with_property(Mesh::custom("grass_patch").material(Material::shader("grass"))));
            }
        }

        // Rocks: squashed balls, part sunk into the ground.
        for (index, (x, z, size)) in [(-3.5, 1.0, 0.9), (-2.4, 1.8, 0.45), (6.0, 4.0, 0.7), (-9.0, -7.0, 1.6), (14.0, -3.0, 1.1)].into_iter().enumerate() {
            nodes.push(on_hill(format!("rock_{index}"), x, z, size * 0.25, blob("#A7A99A", Vector3::new(size, size * 0.65, size * 0.85))));
        }

        // A tree: a trunk and a few balls of leaves.
        let (tree_x, tree_z) = (4.0, -5.0);
        nodes.push(on_hill("trunk".to_owned(), tree_x, tree_z, 1.6, Mesh::cylinder(0.28, 3.2).material(Material::standard().color(Color::Hex("#7A5434")))));
        for (index, (x, y, z, size)) in [(0.0, 4.0, 0.0, 1.8), (-1.3, 3.4, 0.4, 1.2), (1.3, 3.5, -0.3, 1.3), (0.2, 5.3, 0.2, 1.2)].into_iter().enumerate() {
            let mut leaves = on_hill(format!("leaves_{index}"), tree_x + x, tree_z + z, 0.0, blob("#5C9A2E", Vector3::new(size, size * 0.8, size)).receives_shadows(false));
            if let Some(transform) = leaves.get_property_mut::<Transform3D>() {
                transform.position.y = hill(tree_x, tree_z) + y;
            }
            // Out of reach: nothing to bump into.
            leaves.remove_property::<Colliders>();
            nodes.push(leaves);
        }

        for node in nodes {
            if let Err(error) = scene.spawn_node(app, node) {
                eprintln!("{error}");
            }
        }

        // The frame rate, top left.
        let framerate = text("- fps", &TextStyle::default())
            .set_padding((10.0, 10.0))
            .set_size(SizeValue::Pixels(200.0), SizeValue::Fit);
        let hud = Node::new("hud").with_property(UiLayer::new(UiNode::container().set_child("framerate", framerate)));
        if let Err(error) = scene.spawn_node(app, hud) {
            eprintln!("{error}");
        }

        app.window.set_cursor_locked(true);
        Self
    }
}

impl SceneBehaviour for GrassScene {
    fn update(&mut self, scene: &mut Scene, app: &mut App, _ctx: &mut FrameContext) {
        if let Some(label) = scene.get_node_mut("hud").and_then(|node| node.get_property_mut::<UiLayer>()).and_then(|ui| ui.label_mut("framerate")) {
            let fps = app.time.fps().round();
            label.set_text(format!("{fps} fps"));
        }
    }
}

#[tokio::main]
async fn main() {
    let mut app = match App::new().await {
        Ok(app) => app,
        Err(err) => {
            eprintln!("Couldn't create the app: {err}");
            return;
        }
    };
    app.window.set_title("Grass");

    // As in the walking example.
    app.physics.set_gravity(Vector3::new(0.0, -20.0, 0.0));
    if let Err(error) = app.input.load_bindings("examples/3D/walking/input.ron") {
        eprintln!("{error}");
    }

    app.shaders.add_file("grass", concat!(env!("CARGO_MANIFEST_DIR"), "/examples/3D/grass/grass.wgsl"));

    for (name, (vertices, indices)) in [("grass_patch", grass_patch()), ("meadow_ground", ground_grid())] {
        if let Err(error) = app.assets.add_mesh(name, vertices, indices) {
            eprintln!("{error}");
            return;
        }
    }

    app.scene_manager.create_scene("main", GrassScene::new);
    app.scene_manager.open_scene("main");
    app.run();
}
