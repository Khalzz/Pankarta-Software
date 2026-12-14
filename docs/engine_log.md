# Engine log

What the engine says in the console about itself, system by system: the GPU it draws with, scenes opening and nodes spawning, sensors detecting things, assets and shaders loading, the floating origin moving, slow frames, and how much shadow and material work it does. It's off until the `PANKARTA_LOG` environment variable asks for it, and it works in any game made with the engine, with no code in the game.

```powershell
# PowerShell - stays set until the terminal closes, or: Remove-Item Env:PANKARTA_LOG
$env:PANKARTA_LOG = "warn"; cargo run
$env:PANKARTA_LOG = "warn,physics=debug,scene=trace"; cargo run
```

```sh
# macOS, Linux, Git Bash
PANKARTA_LOG="warn,physics=debug" cargo run
```

It's a variable and not an argument because a game's arguments are its own. A game can set its own from its code, before making its `App`. It's used when the variable isn't set, so the variable can still change it for one run:

```rust
pankarta_software::core::tooling::engine_log::set_filter("warn,physics=debug");
```

---

## 1. Levels and systems

`PANKARTA_LOG` is a list separated by commas:

- A level on its own is for every engine system. Without one, it's `warn`.
- `system=level` sets one system's level, over the general one.

So `physics=debug` shows the sensors and keeps everything else at `warn`, and `debug,perf=warn` shows everything but the once-a-second numbers.

| Level | Shows |
|---|---|
| `error` | Errors from the libraries (wgpu and the graphics driver) |
| `warn` | Frames skipped because the window's surface was out of date, slow frames, and the libraries' warnings |
| `info` | Setup and things that happen rarely: the GPU, the surface, resizes, controllers, scene loading times |
| `debug` | Events: scenes opening, sensors, assets and shaders loading, the origin moving, and one line a second of numbers (see section 2) |
| `trace` | Events that can come many at a time: every node spawned or despawned, every sound played, every key |

Each level also shows the ones above it.

| System | What it says |
|---|---|
| `scene` | `debug`: a scene opening or preloading, a camera selected. `info`: how long loading a scene took, and its slowest parts. `trace`: every node spawned or despawned, and every part of loading a scene |
| `physics` | `debug`: a sensor detecting a node, or losing it (`sensor "gate": "player" entered`) - what the sensor's behaviors get as `on_sensor_enter` / `on_sensor_exit` |
| `assets` | `debug`: every model (with how long it took), texture and sound loaded while a scene runs. What a scene loads before it opens is in `scene`'s loading lines |
| `shaders` | `debug`: every shader built, with how long it took. `info`: a shader's file changed and it's built again |
| `origin` | `debug`: the floating origin moving everything, and where local (0, 0, 0) is then |
| `audio` | `trace`: every sound played |
| `input` | `info`: controllers and joysticks connected and disconnected. `trace`: every key pressed and released |
| `perf` | `warn`: slow frames. `debug`: the once-a-second numbers (section 2) and the frames after a scene switch |
| `gpu`, `app`, `window`, `world3d`, `frame`, `ui`, `particles`... | Each of the engine's other systems, by its folder's name: the GPU and surface (`info`), draw lists recorded (`world3d`, `debug`) |

Another crate's messages are named by that crate (`wgpu_core`, `wgpu_hal`, `naga`). They only show from `warn` up, whatever the general level, because below that they'd bury everything else. Name one to see more, for example `wgpu_core=info`.

- Each line starts with the seconds since the app was made, to match it with something seen on screen, then the level and the system.
- A frame is **slow** when it takes over 3 times the usual and over 25 ms. Loading a scene shows up as one.
- A warning from the same place is shown at most once a second. The next one says how many were held back.
- The engine's other messages (a shader that doesn't build, a missing file) are always shown, log or not.

### The game's own messages

A game logs with the [`log`](https://docs.rs/log) crate, and its messages go through the same filter. They're named by the game's crate (`project_skies`), or by a target the game gives them, which works as a system of its own:

```rust
log::debug!(target: "missiles", "{id} locked on {target}");
log::trace!(target: "triggers", "{} entered the hangar", other);
```

```powershell
$env:PANKARTA_LOG = "warn,missiles=debug,triggers=trace"; cargo run
```

Like other crates', they only show from `warn` up unless named.

### Showing the log in the game

The log keeps its last 500 lines for the game to show, in a debug panel or a console:

```rust
use pankarta_software::core::tooling::engine_log;

for line in engine_log::recent() {          // oldest first
    // line.seconds, line.level, line.system ("physics", "scene", "missiles"...), line.text
}
engine_log::written();        // lines shown since the start: it moving on means new ones
engine_log::clear_recent();   // forget them
```

It only holds what the log shows, so the log has to be on (`PANKARTA_LOG` or `set_filter`). The walking example's settings menu (Tab) has a Log panel built this way: newest first, narrowed to one system, with Clear and Copy all.

The messages go through the `log` crate. A game that installs its own logger before `App::new` gets them there, and `PANKARTA_LOG`, `set_filter` and `recent` do nothing.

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
if let Some(stats) = app.frame.stats() {
    // stats.fps, stats.frame_ms
    // stats.cpu_systems:  the "cpu ms/frame" line
    // stats.cpu_sections: the "cpu sections" line - every profile::scope, the game's too
    // stats.gpu_steps:    the "gpu steps" line - "culling", "shadows", then one per frame plan step
    // stats.still_shadow_maps, restored_shadow_maps, draw_lists, slow_frames: counts over the second
}
```

All times are ms per frame. `app.frame.stats()` is `None` while measuring is off, and for the first second after it's turned on. Measuring costs a little CPU time (a clock read per section), so it's off until asked for. The walking example's settings menu (Tab) shows them.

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
