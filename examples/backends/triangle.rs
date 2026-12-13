//! One spinning triangle on black, with a multicolor texture - the engine's
//! version of the standalone SDL2 + wgpu "triangle" test, to run the same
//! picture on each graphics API:
//!
//!     cargo run --example triangle -- vulkan
//!     cargo run --example triangle -- opengl
//!     cargo run --example triangle -- dx12
//!
//! No argument: DirectX 12. 1280x720 like the standalone, vsync off, and
//! the window title shows the backend wgpu ended up with and the frame
//! rate.
//!
//! After the backend, `vsync` waits for the screen's refresh:
//!
//!     cargo run --release --example triangle -- vulkan vsync
//!
//! The triangle is a mesh the example adds itself (`add_mesh`), drawn with a
//! small unlit shader (just the texture, no sun), seen by an orthographic
//! camera one unit tall - the same size on screen as the standalone one.

use pankarta_software::asset_manager::ModelVertex;
use pankarta_software::prelude::*;
use pankarta_software::rendering::graphics_backend::GraphicsBackend;

const TEXTURE: &str = "textures/triangle/multicolor.png";

/// Unlit: the mesh's texture as it is.
const UNLIT_WGSL: &str = "fn fragment(f: FragmentIn) -> vec4<f32> { return f.base_color; }";
/// Both sides drawn, no shadow.
const UNLIT_RON: &str = "(cull: None, casts_shadows: false)";

/// The command line's backend: "dx12", "vulkan" or "opengl" (and a few
/// other spellings).
fn backend_from_args() -> Result<GraphicsBackend, String> {
    let Some(arg) = std::env::args().nth(1) else { return Ok(GraphicsBackend::Dx12) };
    if arg == "vsync" {
        return Err("the backend comes first: dx12, vulkan or opengl".to_owned());
    }
    let key = match arg.to_ascii_lowercase().as_str() {
        "d3d12" | "directx" | "directx12" => "dx12",
        "vk" => "vulkan",
        "gl" => "opengl",
        other => return GraphicsBackend::from_key(other).ok_or_else(|| format!("unknown backend '{other}', use: dx12, vulkan or opengl")),
    };
    Ok(GraphicsBackend::from_key(key).expect("a known key"))
}

/// Whether `flag` ("vsync") is among the arguments after the
/// backend.
fn has_flag(flag: &str) -> bool {
    std::env::args().skip(2).any(|arg| arg == flag)
}

/// The triangle's corners (same as the standalone's), texture coordinates
/// spread across the image, facing +z.
fn triangle_mesh() -> (Vec<ModelVertex>, Vec<u32>) {
    let corner = |x: f32, y: f32, u: f32, v: f32| ModelVertex { position: [x, y, 0.0], tex_coords: [u, v], normal: [0.0, 0.0, 1.0] };
    let vertices = vec![
        corner(0.0, 0.7, 0.5, 0.0),
        corner(-0.606, -0.35, 0.0, 1.0),
        corner(0.606, -0.35, 1.0, 1.0),
    ];
    (vertices, vec![0, 1, 2])
}

/// Turns its node around z, one radian a second.
struct Spin;

impl Behavior for Spin {
    fn update(&mut self, node: &mut Node, _scene: &mut SceneAccess, app: &mut App) {
        if let Some(transform) = node.get_property_mut::<Transform3D>() {
            transform.rotation = UnitQuaternion::from_axis_angle(&Vector3::z_axis(), app.time.delta_time) * transform.rotation;
        }
    }
}

/// Puts the backend and frame rate in the title, once a second.
struct TriangleScene {
    since_title: f32,
}

impl TriangleScene {
    fn new(scene: &mut Scene, app: &mut App) -> Self {
        app.renderer.set_environment(Environment::Color(UiColor::Rgb(0, 0, 0)));
        app.renderer.shaders.add("triangle_unlit", UNLIT_WGSL, Some(UNLIT_RON));

        let triangle = Node::new("triangle")
            .with_property(Transform3D::default())
            .with_property(Mesh::custom("triangle").material(Material::shader("triangle_unlit").texture(TEXTURE)))
            .with_behavior(Spin);
        let focus = Node::new("focus").with_property(Transform3D::default());
        let camera = Node::new("camera")
            .with_property(Transform3D { position: Vector3::new(0.0, 0.0, 2.0), ..Default::default() })
            .with_property(CameraLens::orthographic(1.0).far(10.0))
            .with_property(LookAt { target: "focus".into() });

        for node in [triangle, focus, camera] {
            if let Err(error) = scene.spawn_node(app, node) {
                eprintln!("{error}");
            }
        }
        Self { since_title: f32::MAX }
    }
}

impl SceneBehaviour for TriangleScene {
    fn update(&mut self, _scene: &mut Scene, app: &mut App, _ctx: &mut FrameContext) {
        self.since_title += app.time.unscaled_delta_time;
        if self.since_title >= 1.0 {
            self.since_title = 0.0;
            let fps = app.time.fps();
            let vsync = if has_flag("vsync") { " | vsync" } else { "" };
            let title = format!("triangle | {}{vsync} | {fps:.0} FPS ({:.3} ms)", app.renderer.backend(), 1000.0 / fps.max(0.001));
            println!("{title}");
            app.window.set_title(&title);
        }
    }
}

#[tokio::main]
async fn main() {
    let backend = match backend_from_args() {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("{error}");
            return;
        }
    };
    let mut app = match App::new_with_backend(backend).await {
        Ok(app) => app,
        Err(err) => {
            eprintln!("Couldn't start on {backend}: {err}");
            return;
        }
    };
    app.renderer.set_vsync(has_flag("vsync"));
    // The standalone triangle's size, to compare like with like.
    if let Err(error) = app.window.set_size(1280, 720) {
        eprintln!("{error}");
    }

    let (vertices, indices) = triangle_mesh();
    if let Err(error) = app.assets.add_mesh("triangle", vertices, indices) {
        eprintln!("{error}");
        return;
    }

    app.scene_manager.create_scene("main", TriangleScene::new);
    app.scene_manager.open_scene("main");
    app.run();
}
