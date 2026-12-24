//! A fixed stress scene for comparing the engine's performance before and
//! after a change. Nothing to press: it runs on its own and quits.
//!
//! - 4000 models (cubes, spheres, cylinders) put up as the scene loads.
//! - 2000 more spawned in one frame at 3 s, and despawned at 6 s - each timed.
//! - 6 particle emitters and 2 trails running the whole time.
//! - From 8 s to 13 s, the frame time is measured with the whole grid in
//!   view; then the camera moves in close, where most of it is off screen,
//!   and it's measured again from 14 s to 19 s. Then it quits.
//!
//! Vsync is off, so the frame time is what the engine really takes. Run it in
//! release, with the engine log on for the per-system CPU times and some
//! passes' GPU times:
//!
//! ```powershell
//! $env:PANKARTA_LOG = "debug"; cargo run --release --example perf_bench
//! ```
//!
//! With `BENCH_NO_CULLING` set (to anything), frustum culling is off - to
//! see what it saves.
//!
//! The lines it prints start with `[bench]`. See docs/performance.md.

use std::time::Instant;

use pankarta_software::particles::{Emitter, Facing, Forces, ParticleEffect, TrailEffect};
use pankarta_software::prelude::*;
use pankarta_software::ui::ui_node::UiNode;
use pankarta_software::ui::ui_transform::SizeValue;
use pankarta_software::ui::widgets::text;
use pankarta_software::ui::TextStyle;

/// Models put up as the scene loads.
const STATIC_MODELS: usize = 4000;
/// Models spawned in one frame, then despawned.
const BURST_MODELS: usize = 2000;
const BURST_AT: f64 = 3.0;
const DESPAWN_AT: f64 = 6.0;
/// The windows the frame time is measured over (seconds since the start),
/// and what each is - the camera moves in close between them.
const PHASES: [(&str, f64, f64); 2] = [("whole grid in view", 8.0, 13.0), ("close-up, most of it off screen", 14.0, 19.0)];
const CLOSE_UP_AT: f64 = 13.0;

/// Spins its node around Y - its trails' children sweep circles.
struct Spinner;

impl Behavior for Spinner {
    fn update(&mut self, node: &mut Node, _scene: &mut SceneAccess, app: &mut App) {
        if let Some(transform) = node.get_property_mut::<Transform3D>() {
            transform.rotation = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), 3.0 * app.time.delta_time) * transform.rotation;
        }
    }
}

/// The `index`th model, on a grid around the origin - the three kinds
/// taking turns, so there are three models with many instances each.
fn model_node(id: String, index: usize, height: f32) -> Node {
    let columns = 80;
    let x = (index % columns) as f32 * 2.5 - columns as f32 * 1.25;
    let z = (index / columns) as f32 * 2.5 - 60.0;
    let mesh = match index % 3 {
        0 => Mesh::cube(),
        1 => Mesh::sphere(0.6),
        _ => Mesh::cylinder(0.5, 1.4),
    };
    Node::new(id)
        .with_property(Transform3D { position: Vector3::new(x, height, z), ..Default::default() })
        .with_property(mesh)
}

fn emitter(x: f32) -> Node {
    let mut transform = Transform3D::facing(Vector3::y());
    transform.position = Vector3::new(x, 1.0, 0.0);
    let effect = ParticleEffect::new()
        .rate(1500.0)
        .lifetime(1.2, 1.6)
        .cone(25.0)
        .speed(8.0, 12.0)
        .forces(Forces { gravity: 1.0, drag: 0.2, wind: 0.5, turbulence: 1.0 })
        .facing(Facing::Velocity { stretch: 0.03 })
        .size_over_life(0.15, 0.05)
        .color_over_life([1.0, 0.7, 0.3, 1.0], [1.0, 0.2, 0.0, 0.0])
        .additive()
        .max_particles(3000);
    Node::new(format!("emitter_{x}")).with_property(transform).with_property(Emitter::particles(effect))
}

fn trail(id: &str, x: f32, color: [f32; 3]) -> Node {
    let [r, g, b] = color;
    Node::new(id)
        .with_property(Transform3D { position: Vector3::new(x, 0.0, 0.0), ..Default::default() })
        .with_property(Emitter::trail(TrailEffect::new()
            .lifetime(2.0)
            .segment_spacing(0.1)
            .width_over_life(0.6, 0.0)
            .color_over_life([r, g, b, 1.0], [r, g, b, 0.0])
            .additive()
            .unlit()))
}

struct Bench {
    /// The scene's first frame - the times above count from it.
    started: Option<Instant>,
    burst_done: bool,
    despawn_done: bool,
    close_up: bool,
    /// Frames counted, and the time they started from, in each phase.
    measured: [Option<(u32, Instant)>; 2],
    /// The frame rate on screen - its text only set when it changes (once a
    /// second), so the label costs next to nothing.
    shown_fps: f32,
}

impl Bench {
    fn new(scene: &mut Scene, app: &mut App) -> Self {
        app.environment.set_sky(Sky::Procedural { sun: true, colors: SkyColors::default() });

        let mut nodes = vec![
            Node::new("ground")
                .with_property(Transform3D::default())
                .with_property(Mesh::plane(0).transform(Transform3D { scale: Vector3::new(400.0, 1.0, 400.0), ..Default::default() })),
            Node::new("sun")
                .with_property(Transform3D::facing(Vector3::new(-0.3, -1.0, -0.2)))
                .with_property(Light::directional([1.0, 1.0, 1.0])),
            Node::new("focus").with_property(Transform3D::default()),
            Node::new("camera")
                .with_property(Transform3D { position: Vector3::new(0.0, 70.0, -110.0), ..Default::default() })
                .with_property(CameraLens::new(70.0))
                .with_property(LookAt { target: "focus".into() }),
            Node::new("spinner")
                .with_property(Transform3D { position: Vector3::new(0.0, 8.0, 0.0), ..Default::default() })
                .with_behavior(Spinner)
                .with_child(trail("left", -6.0, [0.3, 0.8, 1.0]))
                .with_child(trail("right", 6.0, [1.0, 0.5, 0.2])),
        ];
        nodes.extend((0..6).map(|index| emitter(index as f32 * 12.0 - 30.0)));
        nodes.extend((0..STATIC_MODELS).map(|index| model_node(format!("static_{index}"), index, 0.5)));
        for node in nodes {
            if let Err(error) = scene.spawn_node(app, node) {
                eprintln!("{error}");
            }
        }

        // The frame rate, top left.
        let framerate = text("- fps", &TextStyle::default())
            .set_padding((10.0, 10.0))
            .set_size(SizeValue::Pixels(300.0), SizeValue::Fit);
        if let Err(error) = scene.spawn_node(app, Node::new("hud").with_property(UiLayer::new(UiNode::container().set_child("framerate", framerate)))) {
            eprintln!("{error}");
        }

        Self { shown_fps: -1.0, started: None, burst_done: false, despawn_done: false, close_up: false, measured: [None; 2] }
    }
}

impl SceneBehaviour for Bench {
    fn update(&mut self, scene: &mut Scene, app: &mut App, _ctx: &mut FrameContext) {
        let now = self.started.get_or_insert_with(Instant::now).elapsed().as_secs_f64();

        let fps = app.time.fps().round();
        if fps != self.shown_fps {
            self.shown_fps = fps;
            if let Some(label) = scene.get_node_mut("hud").and_then(|node| node.get_property_mut::<UiLayer>()).and_then(|ui| ui.label_mut("framerate")) {
                let ms = if fps > 0.0 { 1000.0 / fps } else { 0.0 };
                label.set_text(format!("{fps} fps ({ms:.2} ms)"));
            }
        }

        if !self.burst_done && now >= BURST_AT {
            self.burst_done = true;
            let started = Instant::now();
            for index in 0..BURST_MODELS {
                if let Err(error) = scene.spawn_node(app, model_node(format!("burst_{index}"), index, 3.0)) {
                    eprintln!("{error}");
                }
            }
            println!("[bench] spawned {BURST_MODELS} models in one frame: {:.2} ms", started.elapsed().as_secs_f64() * 1000.0);
        }

        if !self.despawn_done && now >= DESPAWN_AT {
            self.despawn_done = true;
            let started = Instant::now();
            for index in 0..BURST_MODELS {
                scene.despawn_node(app, &format!("burst_{index}"));
            }
            println!("[bench] despawned {BURST_MODELS} models in one frame: {:.2} ms", started.elapsed().as_secs_f64() * 1000.0);
        }

        if !self.close_up && now >= CLOSE_UP_AT {
            self.close_up = true;
            // Low over one corner, looking down at a few models.
            for (id, position) in [("camera", Vector3::new(-90.0, 6.0, -56.0)), ("focus", Vector3::new(-88.0, 0.0, -51.0))] {
                if let Some(transform) = scene.get_node_mut(id).and_then(|node| node.get_property_mut::<Transform3D>()) {
                    transform.position = position;
                }
            }
        }

        for (phase, (name, from, until)) in PHASES.iter().enumerate() {
            if now < *from || (now >= *until && self.measured[phase].is_none()) {
                continue;
            }
            let Some((frames, started)) = self.measured[phase].as_mut() else {
                // The phase's first frame - counted from here.
                self.measured[phase] = Some((0, Instant::now()));
                continue;
            };
            if now >= *until {
                let seconds = started.elapsed().as_secs_f64();
                println!(
                    "[bench] steady state, {name} ({STATIC_MODELS} models, 6 emitters, 2 trails): {:.3} ms/frame average, {:.0} fps, over {frames} frames",
                    seconds * 1000.0 / *frames as f64,
                    *frames as f64 / seconds,
                );
                self.measured[phase] = None;
                if phase == PHASES.len() - 1 {
                    app.should_quit = true;
                }
                continue;
            }
            *frames += 1;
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

    app.window.set_title("Performance bench");
    app.gpu.set_vsync(false);
    if std::env::var_os("BENCH_NO_CULLING").is_some() {
        app.world3d.set_frustum_culling(false);
        println!("[bench] frustum culling off");
    }

    app.scene_manager.create_scene("main", Bench::new);
    app.scene_manager.open_scene("main");
    app.run();
}
