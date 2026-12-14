# How the engine is laid out

The engine is being reorganized into three layers. `core` and `common` are in
place, and the UI is the first system moved into its own folder. The UI still
imports `rendering` and `input` directly, because those haven't become systems
of their own yet.

## core: what runs the engine

The app and its loop, the window, the GPU, the frame plan, the shader library,
time, logging and profiling. Without these nothing starts or draws a frame.

| Where | What |
|---|---|
| `app.rs` | `App`: creating everything, the loop, and the order each frame runs in. |
| `window/` | The window, its mode, the display and the mouse cursor. |
| `gpu.rs`, `graphics_backend.rs` | `Gpu` (`app.gpu`: the device, queue, surface and its settings, vsync, `backend()`), GPU helpers (`grow_buffer`, pipelines), and which graphics API is used. |
| `frame.rs` | The frame plan: what a frame draws, in order. |
| `shader_library.rs` | Every shader and material, compiled and kept by key. |
| `timing.rs` | `app.time`. |
| `tooling/` | The engine log, profiling, the GPU timer, the debug console and the egui overlay. |

A game reaches them as `pankarta_software::core::...`, for example
`core::app::App` (also in the prelude) and `core::window::WindowMode`.

`Renderer` (`app.renderer`) is the 3D world, not core. It still holds a few
things that are core's (the shader library, the frame plan, the GPU timer and
frame log) and the UI's glyphon cache, until they move out. It keeps handles to
the GPU's device and queue for its own methods (`set_shadows`, `add_target`);
everything else uses `app.gpu`.

## common: plain shared types

Types every system uses, with no per-frame work of their own:

- `common::color::Color`: how a color is given anywhere (UI, lines, materials,
  gizmos). It used to be `ui::color::UiColor`.
- `common::fonts`: the engine's single font system, `Font`, `DEFAULT_FONT_SIZE`
  and `text_width`. UI labels, `Text` nodes and gizmo text all shape with it.

`common` stays small. Anything here that gets an update or a draw is really a
system.

## Systems

ui, physics, particles, audio, input, assets, scene, gizmos, visuals. Each one
holds everything about itself, including how it is drawn and its debug view.

| Where | What |
|---|---|
| `gizmos/` | `app.gizmos` (shapes, icons, text in the world for one frame or a while), plus `lines.rs`: `Lines`/`Faces` and the renderers that draw them. Its shaders are in `gizmos/shaders/`. |
| `visuals/` | Drawing things that aren't 3D models: `Shape2D`, thick lines, SDF text, node visuals and render sets. Its shader is in `visuals/shaders/`. |
| `physics/` | Bodies, colliders, the world. `app.physics.debug` says which physics gizmos are on, and `debug_draw.rs` draws them with physics' own line and face renderers. |
| `rendering/` | The 3D world (`app.renderer`): cameras, lights, models, the render pipeline and its debug views (wireframe, depth, shadow cascades, in `app.renderer.debug`). |

Physics has its own line and face renderers, not the ones in `Renderer`, because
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
