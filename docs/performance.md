# Performance

How to measure the engine, and what was measured.

## The benchmark

`examples/3D/perf_bench.rs` is a fixed stress scene that runs on its own and quits after about 15 s:

- 4000 models (cubes, spheres, cylinders) put up as the scene loads;
- 2000 more spawned in one frame at 3 s, and despawned at 6 s, each timed;
- 6 particle emitters and 2 trails running the whole time;
- the frame time measured from 8 s to 13 s with the whole grid in view, then from 14 s to 19 s with the camera close in, most of the grid off screen.

Vsync is off, so the frame rate is what the engine really manages. The frame rate is shown on screen.

```powershell
$env:PANKARTA_LOG = "debug"; cargo run --release --example perf_bench
```

Its own lines start with `[bench]`. With `PANKARTA_LOG=debug`, the engine also prints the CPU time of its heavier systems every second (see [engine_log.md](engine_log.md)).

### Comparing before and after a change

Run it, put the change aside (`git stash push -- <files>`), run it again, then bring the change back (`git stash pop`). Always use `--release`, and keep the window the same size.

With `BENCH_NO_CULLING` set, frustum culling is off.

### GPU time

With `PANKARTA_LOG=debug`, the engine log also gives the GPU time of the culling and the opaque pass (see [engine_log.md](engine_log.md)). For every other pass, use PIX for Windows on the DX12 backend: a timing capture lists every pass by its label ("Particle Update Pass", the shadow passes, the scene passes).

## Results

Same machine, release build, the benchmark above.

### Instanced models with moving parts (2026-12-13)

A model file's meshes are drawn once for every node using it, even when the nodes move, hide or recolour their meshes differently (see [instanced_parts.md](instanced_parts.md)). Before, each such node had its own copy of the model, drawn on its own.

**Project Skies' play scene**, 1920x1080, DX12, vsync off. Both builds are the same game code (a snapshot of the working copy), so only the engine differs. Medians of three alternating runs each:

| | Before | After |
|---|---|---|
| Opaque pass | 31 models, 690 draws | 10 models, 169 draws |
| Recording the opaque pass (CPU) | 0.145 ms | 0.066 ms |
| CPU frame | 1.65–1.99 ms | 1.50–1.56 ms |
| fps | 580–610 | 645–672 |
| Shadow pass (GPU) | 0.41 ms | 0.41 ms |
| Opaque pass (GPU) | 0.18 ms | 0.18 ms |

The GPU does the same work: reading each part's place from the pose buffer instead of a uniform costs nothing measurable.

**The benchmark** (no models with moving parts, so this checks for costs, not savings). Two alternating runs each:

| | Before | After |
|---|---|---|
| Steady frame, whole grid | 3.10–3.13 ms | 3.12–3.14 ms |
| Steady frame, close-up | 3.01–3.05 ms | 3.03–3.06 ms |
| Spawning 2000 models | 13.8–14.0 ms | 14.1–14.3 ms |
| inst gather | 0.41–0.42 ms | 0.42–0.43 ms |
| inst runs | 0.067 ms | 0.077 ms |

Two costs were found by measuring and fixed before these numbers:

- **Looking up every instance's pose** (`inst gather` went from 0.42 ms to 0.49 ms with 4000 instances): only models that have any instance in a pose of its own are looked in now.
- **Shadows on the GPU doubled** in Project Skies (0.41 ms to 0.85 ms): the jets, now one model, were one shadow run, and its sphere around jets kilometres apart put every jet into every cascade. A shadow run of up to 16 instances is now split into one per instance, as each was with its own copy. A bigger one stays whole. (Splitting those too, after sorting them by position, cost 0.55 ms a frame in the benchmark's sort.)

### Shadow cascades (2026-12-13)

Measured in Project Skies' play scene (1920x1080, vsync off), not the benchmark. Each shadow cascade's view from the sun was its own uniform buffer, written with its own `queue.write_buffer` every frame. Its matrix is camera-relative, so it changes on every frame the camera moves and can't be skipped. Now all cascades share one buffer, each at its own aligned offset (`SunViews` in environment/shadows.rs), written once a frame:

| | Before | After |
|---|---|---|
| lighting: shadow cascades | 0.038 ms | 0.013 ms |
| lighting (all of it) | 0.047 ms | 0.023 ms |

The lighting section now has sub-sections in the profiler: finding the sun (0.000 ms), the shadow cascades, and writing the light buffers (0.009 ms, two writes).

### Instances and the particle pass (2026-12-10)

`sync_instances` checking every instance for every node, adding an instance rebuilding its model's whole buffer, and the particle update pass running over the whole pool:

| | Before | After |
|---|---|---|
| Steady frame (4000 models) | 66.9 ms (15 fps) | 3.7 ms (269 fps) |
| sync instances, 4000 models | 63.6 ms | 1.5 ms |
| sync instances, 6000 models | 145.5 ms | 2.2 ms |
| Spawning 2000 models in one frame | 196 ms | 13 ms |
| Despawning 2000 models in one frame | 90 ms | 63 ms |
| Particles (CPU side) | 0.14 ms | 0.08 ms |

- `sync_instances` now records which nodes it looked at and what they draw, and removes what's gone in one pass at the end.
- A model's instance buffer has spare room. A new instance is written into the next free slot, and the buffer is only rebuilt, twice as big, when it's full.
- The particle update pass stops at the last slot any emitter uses, not at the end of the 262,144-slot pool. That saving is on the GPU, so it shows in PIX, not here.

### Despawning (2026-12-10)

Despawning a node looked at every node in the scene to find its children, and at every instance to find its own:

| | Before | After |
|---|---|---|
| Despawning 2000 models in one frame (6000 in the scene) | 63 ms | 1.8 ms |

- `SceneNodes` keeps an index of each node's children. It's kept in step as nodes are added and removed, and rebuilt the next time it's needed after any node's `Parent` may have changed: `set_property`, `remove_property` and `get_property_mut` for `Parent` bump a counter (`node::parent_generation`).
- `SceneContent::instances_of` lists each node's renderer instances. `render_bridge`'s register and unregister keep it.

### Instance buffers (2026-12-10)

`App::write_instance_buffers` built a new map of every instance's pose each frame (a `String` cloned per instance), asked each instance whether its shader moves vertices, and hashed the still shadow casters with SipHash:

| | Before | After |
|---|---|---|
| instance buffers, 4000 models | 1.21 ms | 0.52 ms |
| Steady frame | 3.7 ms | 3.0 ms |

- The poses are updated in place. A leftover (its instance gone) is found by there being more poses than instances.
- Whether a material or a model moves vertices is asked once per frame, not per instance.
- The per-frame maps and the still casters' hash use `rustc_hash`'s Fx hasher.

### Trails on the GPU (2026-12-10)

Trail ribbons were built on the CPU every frame: each point's side, width and color, every corner, and an index buffer. Now the CPU only lays and ages the points, and uploads 32 bytes per point. The trail shader builds the ribbon in its vertex stage, and draws without an index buffer:

- A segment (a point and the next older one) is two triangles, four for a ridge. The vertex shader works out which point and which corner each vertex is.
- A gap in the trail is a segment whose point isn't joined to the next. Its vertices all land on one spot, so it draws nothing.
- Width and color over life are 8 samples, as for particles. A curve with more keys is followed a little less closely than before.
- A ridge's jitter comes from the GPU's `sin`, which differs from the CPU's for large inputs. The ridges jitter as much as before, in a different pattern.

| | Before | After |
|---|---|---|
| particles (CPU), 6 emitters and 2 trails | 0.077 ms | 0.059 ms |

The saving grows with the number of trail points. The benchmark only has two short trails.

### Frustum culling (2026-12-10)

The scene passes drew every instance, seen or not. Now a compute pass culls them on the GPU each frame (see `rendering::render_pipeline::culling`):

1. Each instance's bounding sphere (the model's `radius` times its largest scale) is tested against the camera's frustum planes.
2. The ones seen are copied, packed together, into their material run's part of a second buffer.
3. A second pass writes each run's count into the instance count of its indirect draws.

The draw list's bundles record `draw_indexed_indirect` once and stay recorded however the camera moves. Shadows still draw every caster from the unculled buffer, since something off screen can cast a shadow on screen. So do the wireframe debug view and the shadow runs.

GPU time of the opaque pass:

| | Culling off | Culling on |
|---|---|---|
| Whole grid in view | 0.177 ms | 0.180 ms |
| Close-up, most of the grid off screen | 0.184 ms | 0.053 ms |

- The culling itself takes 0.016 ms for 4000 instances.
- These primitives are cheap for the GPU. With real models, the saving grows with their triangle count.
- A shader that moves vertices far past its mesh's bounds can be culled while part of it is still on screen.
- Only models with 64 instances or more are culled (`culling::CULL_FROM`). Culling costs the CPU about the same for every model, so with many models of a few instances each it cost far more than it saved (0.37 ms of a 1.9 ms frame in one game). The others draw every instance directly.
- `app.world3d.set_frustum_culling(false)` turns it off.
