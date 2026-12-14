# Engine log

What the engine says in the console about itself: the GPU it draws with, frames it had to skip, slow frames, and how much shadow and material work it does. It's off until the `PANKARTA_LOG` environment variable asks for it, and it works in any game made with the engine, with no code in the game.

```powershell
# PowerShell - stays set until the terminal closes, or: Remove-Item Env:PANKARTA_LOG
$env:PANKARTA_LOG = "warn"; cargo run
```

```sh
# macOS, Linux, Git Bash
PANKARTA_LOG=warn cargo run
```

It's a variable and not an argument because a game's arguments are its own.

---

## 1. Levels

Each level also shows the ones above it.

| Level | Shows |
|---|---|
| `error` | Errors from the libraries (wgpu and the graphics driver) |
| `warn` | Frames skipped because the window's surface was out of date, slow frames, and the libraries' warnings |
| `info` | The GPU, driver and graphics API, the surface, the present mode, the window mode and every resize |
| `debug` | One line a second with what the engine did (see below) |

- Each line starts with the seconds since the app was made, to match it with something seen on screen.
- A frame is **slow** when it takes over 3 times the usual and over 25 ms. Loading a scene shows up as one.
- A warning from the same place is shown at most once a second. The next one says how many were held back.
- Libraries only show from `warn` up, whatever the level.
- The engine's other messages (a shader that doesn't build, a missing file) are always shown, log or not.

The messages go through the [`log`](https://docs.rs/log) crate. A game that installs its own logger before `App::new` gets them there, and `PANKARTA_LOG` does nothing.

## 2. The `debug` line

```
622 fps | shadow maps: 0 still ones redrawn, 1246 restored | materials: 0 full setups, 623 value writes | draw lists: 0 recorded | frames: 0 slow, 0 skipped (surface out of date)
```

| Count | Meaning | When it's too high |
|---|---|---|
| still ones redrawn | Maps of the still shadow casters drawn again | Should be near 0 while the camera and the sun hold still. Each one draws every still caster in it |
| restored | Shadow maps put back together because something moving is in them | Normal: one per map with something moving in it, per frame |
| full setups | Times every material was set up | Should be 0 except when nodes, materials or shaders come and go |
| value writes | Materials whose params changed | Normal: one per material animated from code, per frame |
| draw lists recorded | Times the list of what to draw was made again | Should be 0 except when something in section 3 changes |

Each time a draw list is recorded, a `debug` line per scene pass says what its render bundle holds:

```
draw list "opaque": 32 models, 738 draws, 56 pipeline changes, 693 mesh texture/params groups, 738 mesh transform groups, 166 buffer changes
```

wgpu doesn't hand render bundles to the GPU as they are: it replays every command in them on the CPU, each frame the pass runs. So the CPU cost of a scene pass grows with these counts (about 0.13 µs per command on an RX 7800 XT with DX12), even though the bundle itself is only recorded again when something changes.

A second `debug` line says how long the heavier per-frame systems take on the CPU, averaged per frame:

```
cpu ms/frame: frame 3.713 | sync instances 1.516 | instance buffers 1.218 | particles 0.076 | ui 0.144
```

| Time | What it covers |
|---|---|
| frame | The whole frame, CPU and waiting included (1000 / fps) |
| sync instances | Nodes onto their renderer instances, and parts added or removed |
| instance buffers | Every model's instances written to the GPU, and the shadow runs worked out |
| particles | Spawning, trails and the particle frame (the simulation itself is on the GPU) |
| ui | The UI's layers updated, and what changed laid out, painted and sent (see [ui_rendering.md](ui_rendering.md)) |

A third line, when the GPU has timestamp queries, says how long some passes take on the GPU:

```
gpu ms/frame (sampled): cull 0.016 | opaque 0.181
```

| Time | What it covers |
|---|---|
| cull | The frustum culling's two compute passes |
| opaque | The scene's opaque pass: the sky and every solid mesh |

It's a sample: while one frame's times are read back, the next frames aren't measured. Nothing waits for them, so measuring doesn't slow the frame.

See [performance.md](performance.md) for the benchmark that uses it.

### In the game, without the log

A game can show the same numbers itself, for a performance overlay or a settings menu. Turn measuring on, then read the last second's averages once a second has passed:

```rust
pankarta_software::core::tooling::profile::set_enabled(true);

// Any frame after that:
if let Some(stats) = app.renderer.frame_stats() {
    // stats.fps, stats.frame_ms
    // stats.cpu_systems:  the "cpu ms/frame" line
    // stats.cpu_sections: the "cpu sections" line - every profile::scope, the game's too
    // stats.gpu_steps:    the "gpu steps" line - "culling", "shadows", then one per frame plan step
    // stats.still_shadow_maps, restored_shadow_maps, draw_lists, slow_frames: counts over the second
}
```

All times are ms per frame. `frame_stats` is `None` while measuring is off, and for the first second after it's turned on. Measuring costs a little CPU time (a clock read per section), so it's off until asked for. The walking example's settings menu (Tab) shows them.

## 3. What makes the engine redo work

**Shadow maps.** Casters holding still are drawn into maps that are kept between frames, and only what moves is drawn each frame over them. The still maps are drawn again when:

- a caster starts or stops moving, appears or goes, or gets another material or texture;
- the sun turns;
- the camera goes far enough for a map's box to move, so a fast plane does redraw them.

A caster counts as still once it, and the meshes on it, have held for 0.2 s. These always count as moving:

- a model with a mesh being animated (all of that model, not the rest of the scene);
- anything whose shader moves vertices.

**Materials.** Changing a param's value (`material.set("speed", 2.0)`) only writes that material's values, so doing it every frame is fine. Changing the shader, the texture, or going from no params to some sets every material up again.

**Draw lists.** What each scene pass draws is recorded once (a wgpu render bundle) and run again every frame. Moving, turning or animating things doesn't record it again. These do:

- a node, model or part appearing, going or being shown or hidden (`ModelMesh::visible`);
- a full material setup (above), or the frame plan changing;
- a window resize, or new shadow settings.

A blinking light made by hiding and showing a mesh records everything twice a blink. Animate one of its material's params instead.
