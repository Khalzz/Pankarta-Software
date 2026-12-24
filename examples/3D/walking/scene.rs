use nalgebra::Vector3;
use pankarta_software::common::fonts::Font;
use pankarta_software::core::frame::FramePlan;
use pankarta_software::prelude::*;
use pankarta_software::ui::ui_node::UiNode;
use pankarta_software::ui::ui_transform::SizeValue;
use pankarta_software::ui::widgets::text;
use pankarta_software::ui::TextStyle;
use pankarta_software::visuals::sdf_text::TextFrame;
use pankarta_software::visuals::thick_lines::LineInstance;

use crate::player::Player;
use crate::sensor_gallery::{sensor_gallery, SENSORS};
use crate::settings_menu::{menu_node, toggle_menu, update_menu};
use crate::sign::sign_glass;

/// The shadow settings 1-7 each step through on their own (see Shadows),
/// to compare - the engine's default first. The example starts on
/// BEST_SHADOWS.
pub const SHADOW_RESOLUTIONS: [u32; 3] = [1024, 2048, 4096];
pub const SHADOW_SOFTNESS: [f32; 3] = [1.0, 2.0, 3.0];
/// Meters.
pub const SHADOW_BLUR: [f32; 3] = [0.0, 0.015, 0.05];
/// Meters.
pub const SHADOW_DISTANCE: [f32; 3] = [40.0, 100.0, 300.0];
pub const SHADOW_CASCADES: [u32; 3] = [4, 2, 6];
/// Meters.
pub const SHADOW_NEAR: [f32; 3] = [1.5, 0.5, 5.0];

pub const SHADOW_FILTERS: [ShadowFilter; 2] = [ShadowFilter::Grid, ShadowFilter::Scattered];

/// Which value of each shadow setting is in use - in the order of the keys
/// 1 to 7 (see the SHADOW_ lists).
pub struct ShadowChoice(pub [usize; 7]);

/// The best-looking shadows of these: 4096 texels, a 1.5 cm blur, softness 2
/// and the nearest map 0.5 m. A texel is under 6 mm out to about 9 m and
/// about 24 mm past it, always faded over at least 2 texels, so the steps
/// stay hidden. See docs/shadow_quality.md.
const BEST_SHADOWS: ShadowChoice = ShadowChoice([2, 1, 1, 0, 0, 1, 0]);

impl ShadowChoice {
    /// Which of the SHADOW_ lists' values `shadows` has - the first of each
    /// where it has none of them.
    pub fn of(shadows: &Shadows) -> Self {
        fn index<T: PartialEq>(list: &[T], value: T) -> usize {
            list.iter().position(|item| *item == value).unwrap_or(0)
        }
        ShadowChoice([
            index(&SHADOW_RESOLUTIONS, shadows.resolution),
            index(&SHADOW_SOFTNESS, shadows.softness),
            index(&SHADOW_BLUR, shadows.blur),
            index(&SHADOW_DISTANCE, shadows.distance),
            index(&SHADOW_CASCADES, shadows.cascades),
            index(&SHADOW_NEAR, shadows.near),
            index(&SHADOW_FILTERS, shadows.filter),
        ])
    }

    pub fn shadows(&self, base: Shadows) -> Shadows {
        let [resolution, softness, blur, distance, cascades, near, filter] = self.0;
        Shadows {
            resolution: SHADOW_RESOLUTIONS[resolution],
            softness: SHADOW_SOFTNESS[softness],
            blur: SHADOW_BLUR[blur],
            distance: SHADOW_DISTANCE[distance],
            cascades: SHADOW_CASCADES[cascades],
            near: SHADOW_NEAR[near],
            filter: SHADOW_FILTERS[filter],
            ..base
        }
    }

    fn text(&self) -> String {
        let [resolution, softness, blur, distance, cascades, near, filter] = self.0;
        format!(
            "shadows - 1: resolution {}   2: softness {}   3: blur {} m   4: distance {} m   5: maps {}   6: nearest map {} m   7: filter {:?}",
            SHADOW_RESOLUTIONS[resolution], SHADOW_SOFTNESS[softness], SHADOW_BLUR[blur],
            SHADOW_DISTANCE[distance], SHADOW_CASCADES[cascades], SHADOW_NEAR[near], SHADOW_FILTERS[filter],
        )
    }
}

pub struct WalkingScene {
    /// Which shadow settings are in use - the keys 1 to 7 step them.
    shadows: ShadowChoice,
    /// Which of AMBIENT_GROUND_LEVELS is in use - H cycles them.
    ambient_ground: usize,
}

/// How much of the ambient light reaches a surface facing down (see
/// Environment::set_ambient_ground) - H steps through these to compare: 1 is
/// flat (every way the same), lower darkens undersides and downward faces.
const AMBIENT_GROUND_LEVELS: [(f32, &str); 4] = [
    (1.0, "flat"),
    (0.7, "light"),
    (0.45, "default"),
    (0.25, "strong"),
];
const DEFAULT_AMBIENT_GROUND: usize = 2;

fn physics_debug_text(gizmos: PhysicsGizmos) -> String {
    let on: Vec<&str> = [
        (gizmos.colliders, "colliders"),
        (gizmos.sensors, "sensors"),
        (gizmos.rigidbodies, "bodies"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    format!(
        "F5: physics gizmos ({})",
        if on.is_empty() {
            "off".to_owned()
        } else {
            on.join(", ")
        }
    )
}

fn shadow_debug_text(app: &App) -> String {
    let on_off = |on: bool| if on { "on" } else { "off" };
    format!(
        "F6: shadow cascades tint ({}) - red, green, blue, yellow... nearest first   F7: shadows ({})",
        on_off(app.environment.debug.shadow_cascades),
        on_off(app.environment.shadows().enabled),
    )
}

fn ambient_ground_text(level: usize) -> String {
    let (value, name) = AMBIENT_GROUND_LEVELS[level];
    format!("H: ambient from below ({name}, {value})")
}

const GROUND_TEXTURE: &str = "textures/grid/Dark/texture_01.png";
const CUBE_TEXTURES: [&str; 4] = [
    "textures/grid/Orange/texture_01.png",
    "textures/grid/Green/texture_01.png",
    "textures/grid/Purple/texture_01.png",
    "textures/grid/Red/texture_01.png",
];

const PLAYER_HALF_HEIGHT: f32 = 0.9;

const AIM_LINE: &str = "aim";
const PLANE_NAME: &str = "plane_name";
/// How far over the plane's middle its name floats (m).
const PLANE_NAME_HEIGHT: f32 = 4.0;

/// Colliders and no body: it stays put.
fn static_box(size: Vector3<f32>) -> Colliders {
    Colliders::new().add(ColliderBuilder::cuboid(
        size.x / 2.0,
        size.y / 2.0,
        size.z / 2.0,
    ))
}

impl WalkingScene {
    pub fn new(scene: &mut Scene, app: &mut App) -> Self {
        app.environment.set_sky(Sky::Procedural { sun: true, colors: SkyColors::default() });

        let ground = Node::new("ground")
            .with_property(Transform3D::default())
            .with_property(
                Mesh::plane(0)
                    .transform(Transform3D {
                        scale: Vector3::new(200.0, 1.0, 200.0),
                        ..Default::default()
                    })
                    .material(
                        Material::standard()
                            .texture(GROUND_TEXTURE)
                            .tiled(4.0, TextureSpace::World),
                    ),
            )
            // A thick slab with its top at y 0, not a halfspace: convex
            // hulls (the profile shapes) never settle on Rapier's halfspace -
            // they rock, sink in and wander off (see docs/colliders.md).
            .with_property(
                Colliders::new()
                    .add(ColliderBuilder::cuboid(100.0, 1.0, 100.0).translation(-Vector3::y())),
            );

        // A big static jet to walk on: its exact surface, every mesh of the
        // file merged into one triangle mesh - fine for a body that never
        // moves.
        let f16 = Model::file("models/f16.glb");
        let plane = Node::new("plane")
            .with_property(Transform3D {
                position: Vector3::new(0.0, 2.0, 0.0),
                scale: Vector3::new(14.0, 14.0, 14.0),
                ..Default::default()
            })
            .with_property(Colliders::new().add(Collider::from_model(
                &f16,
                Meshes::all(),
                ModelShape::Trimesh,
            )))
            .with_property(f16);

        // A small jet that falls and can be pushed around: a moving body
        // can't use a triangle mesh, so each of its main parts is its own
        // convex hull (`.each()`) - wings, tail and wheels stay apart instead
        // of being wrapped into one blob. Its afterburner flame isn't drawn.
        let toy_model = Model::file("models/f16.glb").hide_meshes(Meshes::named(["Afterburner"]));
        let toy_parts = Meshes::named([
            "MainBody.001",
            "left_aleron",
            "right_aleron",
            "left_elevator",
            "right_elevator",
            "rudder_0",
            "wheel-f",
            "wheel-lb",
            "wheel-rb",
        ]);
        let toy_jet = Node::new("toy_jet")
            .with_property(Transform3D {
                position: Vector3::new(10.0, 6.0, -12.0),
                rotation: UnitQuaternion::from_axis_angle(&Vector3::y_axis(), 0.6),
                scale: Vector3::new(3.0, 3.0, 3.0),
            })
            // Each of its 9 parts weighs 5 kg: Rapier works out where its
            // center of mass is and how it spins from where they are.
            .with_property(RigidBodyBuilder::dynamic().angular_damping(2.0))
            .with_property(
                Colliders::new().add(
                    Collider::from_model(&toy_model, toy_parts.each(), ModelShape::ConvexHull)
                        .mass(5.0)
                        .friction(0.8),
                ),
            )
            .with_property(toy_model);

        let player = Node::new("player").with_behavior(Player::new(Vector3::new(
            0.0,
            PLAYER_HALF_HEIGHT + 0.5,
            -10.0,
        )));

        let sun = Node::new("sun")
            .with_property(Transform3D::facing(Vector3::new(-0.3, -1.0, -0.2)))
            .with_property(Light::directional([1.0, 1.0, 1.0]).shadows(true));

        // Walk up behind it and look through it.
        let glass = sign_glass("sign_glass", Vector3::new(3.0, 0.0, -6.0), 0.0);

        // A barrel to push around: a 12-sided cylinder, drawn flat-sided like
        // Blender's, and colliding with exactly the mesh it's drawn with.
        let barrel = Node::new("barrel")
            .with_property(Transform3D {
                position: Vector3::new(-2.0, 0.6, -30.0),
                ..Default::default()
            })
            .with_property(
                Mesh::cylinder_shape(0.5, 1.2, 12)
                    .material(Material::standard().color(Color::Rgb(170, 90, 40))),
            )
            .with_property(RigidBodyBuilder::dynamic().angular_damping(1.0))
            .with_property(
                Colliders::new().add(Collider::from_own_mesh(ModelShape::ConvexHull).mass(30.0)),
            );

        // A stool built from parts - a seat and three legs - each part its own
        // convex collider (`.each()`), so you can see under it.
        let leg = |angle: f32| {
            let (sin, cos) = angle.to_radians().sin_cos();
            Mesh::cylinder_shape(0.05, 0.6, 6).transform(Transform3D {
                position: Vector3::new(cos * 0.3, 0.3, sin * 0.3),
                ..Default::default()
            })
        };
        let stool_model = Model::new()
            .part(
                "seat",
                Mesh::cylinder_shape(0.4, 0.08, 16).transform(Transform3D {
                    position: Vector3::new(0.0, 0.64, 0.0),
                    ..Default::default()
                }),
            )
            .part("leg_a", leg(90.0))
            .part("leg_b", leg(210.0))
            .part("leg_c", leg(330.0))
            .material(Material::standard().color(Color::Rgb(200, 170, 120)));
        let stool = Node::new("stool")
            .with_property(Transform3D {
                position: Vector3::new(2.0, 0.0, -30.0),
                ..Default::default()
            })
            .with_property(RigidBodyBuilder::dynamic().angular_damping(1.0))
            .with_property(
                Colliders::new().add(
                    Collider::from_model(
                        &stool_model,
                        Meshes::all().each(),
                        ModelShape::ConvexHull,
                    )
                    .mass(1.5),
                ),
            )
            .with_property(stool_model);

        // Profile shapes: each turned around Y through its rings (height,
        // radius) - like a Blender cylinder with loop cuts moved and scaled.
        // Heights are from the node, so each stands on the ground at y 0.
        let profiled = |id: &str, x: f32, mesh: Mesh, shape: ModelShape, mass: f32| {
            Node::new(id)
                .with_property(Transform3D {
                    position: Vector3::new(x, 0.0, -30.0),
                    ..Default::default()
                })
                .with_property(mesh)
                .with_property(RigidBodyBuilder::dynamic().angular_damping(1.0))
                .with_property(Colliders::new().add(Collider::from_own_mesh(shape).mass(mass)))
        };
        // A thin base plate, a step in, then up to a point.
        let traffic_cone = profiled(
            "traffic_cone",
            -5.0,
            Mesh::profile_shape(16)
                .ring(0.0, 0.4)
                .ring(0.05, 0.4)
                .ring(0.05, 0.3)
                .ring(0.8, 0.0)
                .material(Material::standard().color(Color::Rgb(255, 120, 20))),
            ModelShape::ConvexHull,
            3.0,
        );
        // Wider on top, with a rim.
        let bucket = profiled(
            "bucket",
            5.0,
            Mesh::profile_shape(20)
                .ring(0.0, 0.25)
                .ring(0.55, 0.35)
                .ring(0.6, 0.37)
                .material(Material::standard().color(Color::Rgb(90, 140, 200))),
            ModelShape::ConvexHull,
            2.0,
        );
        // Dented in at the waist - a convex hull would fill the waist, so
        // it's cut into convex pieces that keep it.
        let vase = profiled(
            "vase",
            8.0,
            Mesh::profile_shape(24)
                .ring(0.0, 0.2)
                .ring(0.1, 0.3)
                .ring(0.45, 0.32)
                .ring(0.8, 0.12)
                .ring(1.0, 0.18)
                .material(Material::standard().color(Color::Rgb(170, 90, 160))),
            ModelShape::ConvexDecomposition,
            4.0,
        );
        // A jet's nose, laid forward (its Y toward -Z, its Z up): each
        // ring's offset droops it toward its tip (a negative z is down) and
        // its stretch makes it flatter than it's wide. It bulges everywhere,
        // so its convex hull fits it. Fixed in place.
        let nose = Node::new("nose")
            .with_property(Transform3D {
                position: Vector3::new(11.0, 0.7, -28.0),
                rotation: UnitQuaternion::from_axis_angle(
                    &Vector3::x_axis(),
                    -std::f32::consts::FRAC_PI_2,
                ),
                ..Default::default()
            })
            .with_property(
                Mesh::profile_shape(24)
                    .ring(0.0, 0.6)
                    .stretch(1.0, 0.85)
                    .ring(0.8, 0.48)
                    .offset(0.0, -0.03)
                    .stretch(1.0, 0.85)
                    .ring(1.6, 0.3)
                    .offset(0.0, -0.12)
                    .stretch(1.0, 0.95)
                    .ring(2.2, 0.0)
                    .offset(0.0, -0.3)
                    .material(Material::standard().color(Color::Rgb(150, 155, 165))),
            )
            .with_property(Colliders::new().add(Collider::from_own_mesh(ModelShape::ConvexHull)));

        let mut nodes = vec![
            ground,
            player,
            plane,
            toy_jet,
            barrel,
            stool,
            traffic_cone,
            bucket,
            vase,
            nose,
            sun,
            glass,
        ];
        // Sensors of every shape, outside the cubes - see sensor_gallery.rs.
        nodes.extend(sensor_gallery());

        for index in 0..12 {
            let angle = index as f32 / 12.0 * std::f32::consts::TAU;
            let height = 0.5 + (index % 4) as f32 * 0.75;
            let size = Vector3::new(2.0, height, 2.0);
            nodes.push(
                Node::new(format!("cube_{index}"))
                    .with_property(Transform3D {
                        position: Vector3::new(
                            angle.sin() * 12.0,
                            height / 2.0,
                            angle.cos() * 12.0,
                        ),
                        ..Default::default()
                    })
                    .with_property(
                        Mesh::cube()
                            .transform(Transform3D {
                                scale: size,
                                ..Default::default()
                            })
                            .material(
                                Material::standard()
                                    .texture(CUBE_TEXTURES[index % 4])
                                    .tiled(1.0, TextureSpace::Object),
                            ),
                    )
                    .with_property(static_box(size)),
            );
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
        let hud = Node::new("hud").with_property(UiLayer::new(
            UiNode::container()
                .set_child("framerate", framerate)
                .set_child(
                    "ambient_ground",
                    text(
                        &ambient_ground_text(DEFAULT_AMBIENT_GROUND),
                        &TextStyle::default(),
                    )
                    .set_padding((10.0, 4.0))
                    .set_size(SizeValue::Pixels(500.0), SizeValue::Fit),
                )
                .set_child(
                    "physics_debug",
                    text(
                        &physics_debug_text(app.physics.debug),
                        &TextStyle::default(),
                    )
                    .set_padding((10.0, 4.0))
                    .set_size(SizeValue::Pixels(500.0), SizeValue::Fit),
                )
                .set_child(
                    "shadow_debug",
                    text(&shadow_debug_text(app), &TextStyle::default())
                        .set_padding((10.0, 4.0))
                        .set_size(SizeValue::Pixels(900.0), SizeValue::Fit),
                )
                .set_child(
                    "shadow_settings",
                    text(&BEST_SHADOWS.text(), &TextStyle::default())
                        .set_padding((10.0, 4.0))
                        .set_size(SizeValue::Pixels(1700.0), SizeValue::Fit),
                )
                .set_child(
                    "menu",
                    text(
                        "Tab: settings menu (shadows, frame times)",
                        &TextStyle::default(),
                    )
                    .set_padding((10.0, 4.0))
                    .set_size(SizeValue::Pixels(700.0), SizeValue::Fit),
                )
                .set_child(
                    "free_camera",
                    text(
                        "F: free camera (WASD, Space up, Ctrl down, Shift fast)",
                        &TextStyle::default(),
                    )
                    .set_padding((10.0, 4.0))
                    .set_size(SizeValue::Pixels(700.0), SizeValue::Fit),
                )
                .set_child(
                    "zone",
                    text("", &TextStyle::default())
                        .set_padding((10.0, 4.0))
                        .set_size(SizeValue::Pixels(500.0), SizeValue::Fit),
                ),
        ));
        if let Err(error) = scene.spawn_node(app, hud) {
            eprintln!("{error}");
        }

        // A line from the player to the plane and the plane's name, both in
        // the world - filled every frame in `update`.
        app.add_line_set(AIM_LINE, false);
        app.add_text_set(PLANE_NAME, false);
        // The sign glass is drawn in its own pass, after the solid world it's
        // seen against (see sign_glass.ron).
        app.frame.plan = FramePlan::engine_default()
            .insert_after_scene("opaque", |steps| steps.scene("hud"))
            .lines(AIM_LINE)
            .text(PLANE_NAME);

        app.window.set_cursor_locked(true);
        app.environment
            .set_ambient_ground(AMBIENT_GROUND_LEVELS[DEFAULT_AMBIENT_GROUND].0);
        app.environment
            .set_shadows(BEST_SHADOWS.shadows(app.environment.shadows()));

        // The settings menu (Tab), with the frame times measured from the
        // start - so they're there the first time it's opened.
        pankarta_software::core::tooling::profile::set_enabled(true);
        if let Err(error) = scene.spawn_node(app, menu_node(app, &BEST_SHADOWS)) {
            eprintln!("{error}");
        }
        Self {
            shadows: BEST_SHADOWS,
            ambient_ground: DEFAULT_AMBIENT_GROUND,
        }
    }
}

impl SceneBehaviour for WalkingScene {
    fn update(&mut self, scene: &mut Scene, app: &mut App, _ctx: &mut FrameContext) {
        // The menu may have changed them.
        self.shadows = ShadowChoice::of(&app.environment.shadows());
        if app.input.is_just_pressed(InputSource::key(Key::Tab)) {
            toggle_menu(scene, app);
        }
        if app.input.is_just_pressed(InputSource::key(Key::H)) {
            self.ambient_ground = (self.ambient_ground + 1) % AMBIENT_GROUND_LEVELS.len();
            app.environment
                .set_ambient_ground(AMBIENT_GROUND_LEVELS[self.ambient_ground].0);
        }
        // Every collider (fixed ones dimmer), the sensors (green while
        // something's inside), each body's center of mass and velocity.
        if app.input.is_just_pressed(InputSource::key(Key::F5)) {
            app.physics.debug.toggle_all();
        }
        // Which shadow map shades each pixel - and shadows off, to tell
        // what's a shadow from what's just shading.
        if app.input.is_just_pressed(InputSource::key(Key::F6)) {
            app.environment.debug.shadow_cascades = !app.environment.debug.shadow_cascades;
        }
        if app.input.is_just_pressed(InputSource::key(Key::F7)) {
            let mut shadows = app.environment.shadows();
            shadows.enabled = !shadows.enabled;
            app.environment.set_shadows(shadows);
        }
        let keys = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
        ];
        for (setting, key) in keys.into_iter().enumerate() {
            if app.input.is_just_pressed(InputSource::key(key)) {
                let values = if setting == 6 {
                    SHADOW_FILTERS.len()
                } else {
                    3
                };
                self.shadows.0[setting] = (self.shadows.0[setting] + 1) % values;
                app.environment
                    .set_shadows(self.shadows.shadows(app.environment.shadows()));
            }
        }
        update_menu(scene, app, &self.shadows);
        if let Some(ui) = scene
            .get_node_mut("hud")
            .and_then(|node| node.get_property_mut::<UiLayer>())
        {
            if let Some(label) = ui.label_mut("framerate") {
                let fps = app.time.fps().round();
                label.set_text(format!("{fps} fps"));
            }
            if let Some(label) = ui.label_mut("ambient_ground") {
                label.set_text(ambient_ground_text(self.ambient_ground));
            }
            if let Some(label) = ui.label_mut("physics_debug") {
                label.set_text(physics_debug_text(app.physics.debug));
            }
            if let Some(label) = ui.label_mut("shadow_debug") {
                label.set_text(shadow_debug_text(app));
            }
            if let Some(label) = ui.label_mut("shadow_settings") {
                label.set_text(self.shadows.text());
            }
            if let Some(label) = ui.label_mut("zone") {
                let inside: Vec<&str> = SENSORS
                    .iter()
                    .filter(|(id, _)| app.physics.is_inside(id, "player"))
                    .map(|(_, name)| *name)
                    .collect();
                label.set_text(if inside.is_empty() {
                    String::new()
                } else {
                    format!("Inside: {}", inside.join(", "))
                });
            }
        }

        let transform_of = |id: &str| {
            scene
                .get_node(id)
                .and_then(|node| node.get_property::<Transform3D>())
                .copied()
        };
        let (Some(player), Some(plane), Some(camera)) = (
            transform_of("player"),
            transform_of("plane"),
            transform_of("camera"),
        ) else {
            return;
        };

        let lines = app.visuals.render_sets.lines(AIM_LINE);
        lines.dynamic.clear();
        // World lines and text are drawn after the UI (see the frame plan):
        // not over the open menu.
        if crate::settings_menu::MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
            app.visuals.render_sets.text(PLANE_NAME).clear();
            return;
        }
        lines.dynamic.push(LineInstance::segment(
            player.position.into(),
            plane.position.into(),
            [1.0, 0.0, 0.0, 1.0],
            2.0,
        ));

        // Facing the camera, which looks along its -Z with +Y up - so its
        // right is +X.
        let name = app.visuals.render_sets.text(PLANE_NAME);
        name.clear();
        name.push(
            "F-16",
            Font::default(),
            TextFrame::world(
                plane.position + Vector3::y() * PLANE_NAME_HEIGHT,
                camera.rotation * Vector3::x(),
                camera.rotation * Vector3::y(),
                1.0,
            ),
            [1.0, 1.0, 1.0, 1.0],
        );
    }
}
