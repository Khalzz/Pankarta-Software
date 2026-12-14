//! Line joints side by side: the same shapes drawn as `Line::path`s, the top row with square ends (the default:
//! each segment is its own rectangle, stretched half its width past its ends so neighbours overlap), the bottom
//! row `.rounded()` (each end a half circle, so the segments meet in exactly the same round shape at any angle).
//!
//! Left to right: a 40-segment circle (how the game's HUD draws its rings), a diamond, a box, a zigzag with sharp
//! turns, and a star that turns slowly so every joint angle goes by. Each shape is drawn at three widths, the
//! thickest on the outside, so the corners poking out of the square row are easy to see.
//!
//! Space / R: switch every shape between square and round ends at once, to compare in place.

use std::f32::consts::{PI, TAU};

use nalgebra::Vector2;
use pankarta_software::core::app::App;
use pankarta_software::input::source::{InputSource, Key};
use pankarta_software::scene_manager::behavior::Behavior;
use pankarta_software::scene_manager::node::Node;
use pankarta_software::scene_manager::node::properties::{Line, Transform2D};
use pankarta_software::scene_manager::scene::{Scene, SceneBehaviour};
use pankarta_software::scene_manager::scene_access::SceneAccess;
use pankarta_software::common::color::Color;

const COLUMNS: [f32; 5] = [130.0, 340.0, 550.0, 760.0, 970.0]; // where each shape's centre is across
const ROWS: [f32; 2] = [200.0, 480.0]; // the square row and the round row
const SIZE: f32 = 80.0; // a shape's radius
const WIDTHS: [(f32, f32, &str); 3] = [(24.0, 1.0, "#3B82F6"), (10.0, 0.82, "#FFD166"), (2.0, 0.64, "#FFFFFF")];

// A shape's outline, round its centre, `radius` out
fn outline(shape: usize, radius: f32, turn: f32) -> (Vec<Vector2<f32>>, bool) {
    let around = |count: usize, offset: f32, reach: &dyn Fn(usize) -> f32| -> Vec<Vector2<f32>> {
        (0..count)
            .map(|index| {
                let angle = offset + TAU * index as f32 / count as f32;
                Vector2::new(angle.cos(), angle.sin()) * reach(index)
            })
            .collect()
    };
    match shape {
        0 => (around(40, 0.0, &|_| radius), true),
        1 => (around(4, PI / 2.0, &|_| radius), true),
        2 => (around(4, PI / 4.0, &|_| radius), true),
        3 => {
            let points = (0..7)
                .map(|index| Vector2::new(-radius + index as f32 * radius / 3.0, if index % 2 == 0 { radius * 0.5 } else { -radius * 0.5 }))
                .collect();
            (points, false)
        }
        _ => (around(10, turn, &|index| if index % 2 == 0 { radius } else { radius * 0.45 }), true),
    }
}

fn line(shape: usize, scale: f32, width: f32, color: &'static str, rounded: bool, turn: f32) -> Line {
    let (points, closed) = outline(shape, SIZE * scale, turn);
    let mut line = Line::path(points).width(width).color(Color::Hex(color));
    if closed {
        line = line.closed();
    }
    if rounded {
        line = line.rounded();
    }
    line
}

struct LineJoints;

impl SceneBehaviour for LineJoints {
    fn on_spawn(&mut self, scene: &mut Scene, app: &mut App) {
        for (row, &y) in ROWS.iter().enumerate() {
            let rounded = row == 1;
            for (shape, &x) in COLUMNS.iter().enumerate() {
                for (layer, &(width, scale, color)) in WIDTHS.iter().enumerate() {
                    let node = Node::new(format!("shape-{row}-{shape}-{layer}"))
                        .with_property(Transform2D { position: Vector2::new(x, y), z_index: layer as i32, ..Default::default() })
                        .with_property(line(shape, scale, width, color, rounded, 0.0))
                        .with_behavior(Joints { shape, scale, width, color, rounded, turn: 0.0 });
                    scene.spawn_node(app, node).unwrap();
                }
            }
        }
    }
}

// Keeps a shape's line: the star turning, and Space / R switching its ends
struct Joints {
    shape: usize,
    scale: f32,
    width: f32,
    color: &'static str,
    rounded: bool,
    turn: f32,
}

impl Behavior for Joints {
    fn update(&mut self, node: &mut Node, _scene: &mut SceneAccess, app: &mut App) {
        let switch = app.input.is_just_pressed(InputSource::key(Key::Space)) || app.input.is_just_pressed(InputSource::key(Key::R));
        if switch {
            self.rounded = !self.rounded;
        }
        let star = self.shape == 4;
        if star {
            self.turn += 0.15 * app.time.delta_time;
        }
        if star || switch {
            if let Some(line) = node.get_property_mut::<Line>() {
                *line = self::line(self.shape, self.scale, self.width, self.color, self.rounded, self.turn);
            }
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
    app.window.set_title("Line joints: square ends (top) and round ends (bottom)");
    app.scene_manager.create_scene("main", |_scene, _app| LineJoints);
    app.scene_manager.open_scene("main");
    app.run();
}
