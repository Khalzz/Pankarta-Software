// Reproduction scene, kept on purpose (2026-12-06): a thin stick on a console
// close to the camera, to study the cockpit stick's shadow speckle. Running it
// also made the window blink - the blink the user saw while streaming - so
// it's kept as that repro too. Differences from the other examples: vsync on
// (the engine default), the default 800x600 window, nothing moving, no UI.
// Env vars: BLUR (m), SIDES (stick's sides), SUN ("x,y,z"), PRESENT, BACKEND, LATENCY (see main).
use nalgebra::{UnitQuaternion, Vector3};
use pankarta_software::prelude::*;
use pankarta_software::rendering::graphics_backend::GraphicsBackend;
use pankarta_software::ui::color::UiColor;

struct S;
impl S {
    fn new(scene: &mut Scene, app: &mut App) -> Self {
        app.renderer.set_environment(Environment::ProceduralSky { sun: true });
        let blur: f32 = std::env::var("BLUR").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        app.renderer.set_shadows(Shadows { resolution: 4096, softness: 2.0, blur, distance: 40.0, cascades: 4, near: 0.5, ..app.renderer.shadows() });
        let sides: u32 = std::env::var("SIDES").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        let sun = std::env::var("SUN").ok().map(|v| { let p: Vec<f32> = v.split(',').map(|x| x.parse().unwrap()).collect(); Vector3::new(p[0], p[1], p[2]) }).unwrap_or(Vector3::new(-0.5, -0.6, -0.4));
        let nodes = vec![
            Node::new("console").with_property(Transform3D { position: Vector3::new(0.0, 0.5, 0.0), ..Default::default() })
                .with_property(Mesh::cube().transform(Transform3D { scale: Vector3::new(0.6, 0.05, 0.6), ..Default::default() }).material(Material::standard().color(UiColor::Rgb(150, 150, 160)))),
            Node::new("stick").with_property(Transform3D {
                    position: Vector3::new(0.0, 0.6, 0.0),
                    rotation: UnitQuaternion::from_axis_angle(&Vector3::z_axis(), 0.5),
                    ..Default::default()
                })
                .with_property(Mesh::cylinder_shape(0.008, 0.17, sides).material(Material::standard().color(UiColor::Rgb(80, 82, 95)))),
            Node::new("camera").with_property(Transform3D { position: Vector3::new(0.0, 0.85, 0.35), rotation: UnitQuaternion::from_axis_angle(&Vector3::x_axis(), -0.6), ..Default::default() })
                .with_property(CameraLens::new(60.0)),
            Node::new("sun").with_property(Transform3D::facing(sun)).with_property(Light::directional([1.0, 1.0, 1.0])),
        ];
        for n in nodes { scene.spawn_node(app, n).unwrap(); }
        Self
    }
}
impl SceneBehaviour for S {
    fn update(&mut self, _scene: &mut Scene, _app: &mut App, _ctx: &mut FrameContext) {}
}

#[tokio::main]
async fn main() {
    // BACKEND=dx12|vulkan: that graphics API instead of the default (DX12 on Windows).
    let backend = match std::env::var("BACKEND").as_deref() {
        Ok("dx12") => GraphicsBackend::Dx12,
        Ok("vulkan") => GraphicsBackend::Vulkan,
        _ => GraphicsBackend::Auto,
    };
    let mut app = App::new_with_backend(backend).await.unwrap();
    app.window.set_title("stick_test");
    // PRESENT=fifo|relaxed|immediate|mailbox: that present mode instead of
    // the default (AutoVsync) - to find which one blinks.
    // LATENCY=1|2|3: how many frames may queue (the engine uses 3).
    if let Some(latency) = std::env::var("LATENCY").ok().and_then(|v| v.parse().ok()) {
        app.renderer.config.desired_maximum_frame_latency = latency;
        app.renderer.surface.configure(&app.renderer.device, &app.renderer.config);
        eprintln!("frame latency: {latency}");
    }
    if let Ok(mode) = std::env::var("PRESENT") {
        let mode = match mode.as_str() {
            "fifo" => wgpu::PresentMode::Fifo,
            "relaxed" => wgpu::PresentMode::FifoRelaxed,
            "immediate" => wgpu::PresentMode::Immediate,
            "mailbox" => wgpu::PresentMode::Mailbox,
            other => panic!("PRESENT={other}?"),
        };
        app.renderer.config.present_mode = mode;
        app.renderer.surface.configure(&app.renderer.device, &app.renderer.config);
        eprintln!("present mode: {mode:?}");
    }
    app.scene_manager.create_scene("main", S::new);
    app.scene_manager.open_scene("main");
    app.run();
}
