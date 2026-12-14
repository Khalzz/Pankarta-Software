# Graphics backend

`GraphicsBackend::Auto` (what `App::new` uses) picks **DirectX 12 on
Windows**. If DirectX 12 can't start, it falls back to letting wgpu choose
from everything this machine has. On other platforms, `Auto` is wgpu's own
pick (Vulkan on Linux, Metal on macOS). Vulkan stays available on Windows
with `App::new_with_backend(GraphicsBackend::Vulkan)`.

## Why

On Windows with wgpu's Vulkan backend (seen on an RX 7800 XT, AMD driver
26.11.2, Windows 11 build 26300), the window sometimes shows an older,
already finished frame: in the engine the canvas flashes black, and
moving things jump back for a moment. DirectX 12 on the same machine with
the same code is smooth.

What was ruled out:

- **The engine:** `examples/zz_blink_min.rs` (SDL2 + wgpu, no engine) shows it.
- **The windowing library:** it shows up with SDL2 2.30, with SDL2 2.32, and
  with winit.
- **Frame settings:** every present mode, frame latency 1 to 3, the surface
  format, and acquiring the window image after the off-screen work is
  submitted. None of these change it.
- **Overlays:** it still happens with every implicit Vulkan layer disabled.
- **Content:** a test that draws directly onto the window right after the
  copy jumps back together with the copied image, so the window is showing
  an old frame. The copy is not reading stale content.
- **The driver alone:** vkcube is smooth. It shows up only when a frame
  draws into an off-screen image and then copies it to the window, which
  is what the engine does every frame.

So the cause is wgpu's Vulkan presentation, the AMD Vulkan driver, or the
two together. It can't be fixed from the engine.

## Reproductions

- `examples/zz_stick_test.rs`: the engine. The canvas blinks on Vulkan.
  Set `BACKEND=vulkan` to run it on Vulkan now that `Auto` means DirectX 12.
- `examples/zz_blink_min.rs`: no engine. With `MIN_SCENE=1 MIN_MARK=1`
  both triangles jump back on Vulkan.
- `examples/backends/blink_repro.rs`: the same case as `zz_blink_min`
  with `MIN_SCENE=1 MIN_MARK=1`, alone, with no switches to set. Vulkan
  and vsync by default; `-- dx12` and `-- direct` (no off-screen image)
  to compare.

## OpenGL

`App::new_with_backend(GraphicsBackend::OpenGl)` used to fail while the
renderer was starting. wgpu's OpenGL backend is a "downlevel" one, and two
things the shadow renderer did aren't supported there. Both are handled
now.

### No depth bias clamp

The shadow pass pushes faces back by a slope bias, so a surface doesn't
shadow itself in stripes. It caps that push with `SHADOW_BIAS_CLAMP`:
without the cap, a face the sun sees almost edge-on goes back so far that
it stops casting, and light leaks in a bright band around nearby shadows.
OpenGL can't clamp a depth bias (`DownlevelFlags::DEPTH_BIAS_CLAMP`), and
asking for one is a validation error.

The renderer checks the adapter for that flag at startup and picks the
bias with `shadow_casting::shadow_bias`:

- **Clamp supported** (DirectX 12, Vulkan, Metal): the same bias as before,
  `constant: 1, slope_scale: SHADOW_SLOPE_TEXELS (0.5), clamp: SHADOW_BIAS_CLAMP`.
- **No clamp** (OpenGL): `constant: 1` only, with no slope bias. An
  unclamped slope bias would bring back the light leaks, so it's dropped
  completely. The shader's own offsets still do most of the work, but
  steep surfaces may show some shadow acne on OpenGL that the other
  backends don't.

The same bias goes to the shadow renderer's pipelines and, through
`ShaderLibrary::shadow_bias`, to the shadow pipelines of game shaders with
a `vertex()` hook. When the clamp is missing, the engine log says
"this GPU can't clamp a depth bias".

### No `textureLoad` from depth textures

The shadow debug view (`environment/shaders/shadow_maps.wgsl`) and the pass that
puts the still casters' map back (`environment/shaders/shadow_restore.wgsl`)
read the shadow map with `textureLoad`. On a `texture_depth_2d_array`, wgpu
can't translate that to GLSL. Both now declare the map as
`texture_2d_array<f32>` and read `.x`. Their bind group layout binds it as
`TextureSampleType::Float { filterable: false }`, which a `Depth32Float`
view allows. This works the same on every backend.

The standard material template still declares its `shadow_map` as a depth
texture. That's fine because it samples it with a comparison sampler, which
OpenGL supports.

### Testing the backends

`examples/backends/triangle.rs` is the smallest engine scene: one textured
triangle spinning on black, unlit, with vsync off. It's the engine's
version of a bare SDL2 + wgpu triangle, for comparing the three backends:

    cargo run --example triangle -- dx12
    cargo run --example triangle -- vulkan
    cargo run --example triangle -- opengl

The window title and the console show the backend wgpu ended up with and
the frame rate.
