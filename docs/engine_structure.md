# How the engine is laid out

The engine is being reorganized into three layers. `core` and `common` are in
place, and the UI is the first system moved into its own folder. The UI still
imports `world3d` and `input` directly, because those haven't become systems
of their own yet.

## core: what runs the engine

The app and its loop, the window, the GPU, the frame plan, the shader library,
time, logging and profiling. Without these nothing starts or draws a frame.

| Where | What |
|---|---|
| `app.rs` | `App`: creating everything, the loop, and the order each frame runs in. |
| `window/` | The window, its mode, the display and the mouse cursor. |
| `gpu.rs`, `graphics_backend.rs` | `Gpu` (`app.gpu`: the device, queue, surface and its settings, vsync, `backend()`), GPU helpers (`grow_buffer`, pipelines), and which graphics API is used. |
| `frame/` | `app.frame`: the frame plan (`plan.rs`, what a frame draws, in order), the images its steps draw into and read (the depth buffer, `depth.rs`'s depth copy and view, `blur.rs`'s world image and blur, the game's own targets from `add_target`), the camera and light slots (`camera.rs`, `light.rs`), the GPU timer and the frame log (`app.frame.stats()`). `capture.rs` draws a frame at any size into a PNG (`app.capture`). `run.rs` runs the plan's steps, calling each system's own drawing for its step. |
| `shader_library.rs` | `app.shaders`: every shader and material, compiled and kept by key. `app.frame` hands it the images shaders read when they're rebuilt. |
| `texture.rs` | `Texture`, the GPU image type every system uses. |
| `timing.rs` | `app.time`. |
| `tooling/` | The engine log, profiling, the GPU timer, the debug console and the egui overlay. |

A game reaches them as `pankarta_software::core::...`, for example
`core::app::App` (also in the prelude) and `core::window::WindowMode`.

### Slots

Some GPU data is read by many systems: the light (models, particles, water)
and the camera (everything drawn in the world). Core owns these as slots in
`core/frame/`, one system fills each, and the rest only read it, so no system
reads another. The light slot (`app.frame.light`) is filled by the environment
every frame. The camera slot (`app.frame.camera`: its uniform, buffer, bind
group and layout) is filled by `world3d` from the active scene camera, every
frame; everything drawn in the world binds it.

The shader library builds model pipelines, but the shadow pipeline it makes
for a shader whose `vertex()` hook moves it comes from `world3d`, handed in at
startup (`ShaderLibrary::shadow_pipeline`), so core doesn't import it.

## common: plain shared types

Types every system uses, with no per-frame work of their own:

- `common::color::Color`: how a color is given anywhere (UI, lines, materials,
  gizmos). It used to be `ui::color::UiColor`.
- `common::fonts`: the engine's single font system, `Font`, `DEFAULT_FONT_SIZE`
  and `text_width`. UI labels, `Text` nodes and gizmo text all shape with it.

`common` stays small. Anything here that gets an update or a draw is really a
system.

## Systems

ui, physics, particles, audio, input, assets, scene, gizmos, visuals,
environment, world3d. Each one
holds everything about itself, including how it is drawn and its debug view.

| Where | What |
|---|---|
| `gizmos/` | `app.gizmos` (shapes, icons, text in the world for one frame or a while), the game's own lines for this frame (`app.gizmos.lines`), and what draws them. `lines.rs`: `Lines`/`Faces` and the renderers that draw them, which physics' debug view uses too. Its shaders are in `gizmos/shaders/`. |
| `visuals/` | `app.visuals`: drawing things that aren't 3D models - `Shape2D`, thick lines, SDF text, node visuals and the line and text sets (`app.visuals.render_sets`). Its shader is in `visuals/shaders/`. Splits into `canvas` and `world3d` later. |
| `physics/` | Bodies, colliders, the world. `app.physics.debug` says which physics gizmos are on, and `debug_draw.rs` draws them with physics' own line and face renderers. |
| `environment/` | `app.environment`: the sky (`Sky`, `set_sky`; `sky.rs`, `skybox.rs`), the ambient light, the sun's shadow maps and cascades (`shadows.rs`, `set_shadows`) and their debug views (`app.environment.debug`). `lighting.rs` fills the light slot each frame from the scene's sun (a directional `Light` node). |
| `world3d/` | `app.world3d` (`World3D`): cameras (`SceneCameras`, `CameraInstance`, with `world_to_screen` and `screen_ray`), models, instances, culling, the render pipeline, what casts shadows (`shadow_casting.rs`: the casting pipelines and which casters held still) and its debug views (wireframe, depth, in `app.world3d.debug`). It fills the camera slot. |

Physics has its own line and face renderers, not the gizmos' ones, because
a `LineRenderer` keeps one vertex buffer: two draws with the same one in one pass
would both show the second's lines. The UI pass still calls
`PhysicsWorld::draw_debug`, since that's the one pass drawn on top with no depth.

## The UI system (`src/ui/`)

Everything about the UI lives here:

| Where | What |
|---|---|
| `ui.rs` | `Ui` (`app.ui`): the engine's own UI, GPU buffers, blur bindings, scale. It also registers the UI's shaders. |
| `frame.rs` | The UI's part of each frame (`App::prepare_ui_content`: every layer's update, then sending what changed; the cursor; running clicks), as `impl App` for now. |
| `layer.rs` | `UiLayer`, the property that puts a UI tree on a scene node. Its `update` runs the four phases (see [ui_rendering.md](ui_rendering.md)). |
| `ui_node.rs`, `ui_transform.rs`, `fill.rs`, `text_style.rs` | The nodes, their layout, gradients and text styles. |
| `components/`, `widgets/` | Labels, containers and images, plus the ready-made controls. |
| `render/` | `batch.rs` (each layer's boxes, and all of them put together), `text.rs` (glyphon and the text key), `pass.rs` (drawing, `UiPass`). |
| `shaders/` | The icon shaders. |

The two UI material templates (`ui_template.wgsl`, `ui_image_template.wgsl`)
are still in `src/shaders/materials/`. The shader library compiles every UI
material from them, so they move once systems can hand their templates to the
library.

## The rule

Dependencies only point down: a system uses `common` and `core`, and `common`
uses `core`. A system never imports another system. If deleting system X would
break system Y, then Y depends on X, and that is only allowed when X is `core` or
`common`.

There are two deliberate exceptions:

- The scene manager connects nodes to the systems, through its bridges.
- Gizmos may serve as a debug-drawing service that other systems use.
