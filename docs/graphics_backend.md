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
