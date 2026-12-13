# Instanced models with moving parts (proposal)

Status: **built** (2026-12-13): steps 1, 2 and 3, steps 4 and 5 along the way, and step 6's measurements (in [performance.md](performance.md)). See the "what was built" sections at the end.

## The problem

A model file loaded once is shared by every node that uses it: each node is one instance (one entry in the model's instance buffer), and each of the model's meshes is drawn once for all of them. That stops as soon as a node moves, turns, scales or hides one of its file's meshes (`Model::mesh_mut`: control surfaces, landing gear, missile fins). From then on the node gets **its own copy** of the model (`Model::check_own_copy`, `render_bridge::apply_file_meshes`) and keeps it.

The reason is where a mesh's place inside its model is kept: in that mesh's own uniform (bind group 2, `MeshUniform`), which every instance of the model reads. Two jets with their ailerons at different angles can't read the same one, so each gets its own model, with its own uniforms.

In Project Skies' play scene (measured 2026-12-13, DX12, RX 7800 XT) this is most of the opaque pass:

| Model | Copies | Draws |
|---|---|---|
| F-16 (78 meshes) | 5, one per jet | 390 |
| AIM-9 (13 meshes) | one per missile | 13 each |
| Everything else | | ~150 |

The opaque pass's render bundle holds 738 draws and about 1650 commands. wgpu replays every command of a bundle on the CPU each frame, so recording that pass costs 0.22 ms of a 1.7 ms frame. And it grows with every aircraft: 20 jets would be 1560 draws for the F-16s alone.

## The idea

Keep **one copy per file**, and move "where each part is" out of the mesh's uniform into a buffer with **one entry per part per pose**:

- Every node whose parts are where the file put them uses **pose 0**, the file's own.
- A node that has moved a part gets **a pose slot of its own** in that buffer, which holds its parts' places. It's only written when one of them changes.
- Each instance says which pose it uses (a number in its instance data).
- The vertex shader reads its part's place from `poses[pose * mesh_count + mesh]` instead of from the mesh's uniform.

Then every mesh is drawn **once for all instances** again: 5 jets, 50 jets or 500, the F-16 costs 78 draws (more only where materials differ; see below).

For the game, nothing changes: `Model::mesh_mut`, `part_mut`, animation tracks and hiding parts work as they do now.

## What changes in the engine

### 1. The GPU data

- **Pose buffer, one per shared model:** a storage buffer of `mat4x4<f32>`, `mesh_count` of them per pose slot. Slot 0 is the file's pose, written at load. Grown (doubled) when it's full, like instance buffers.
- **`InstanceRaw` gets `pose: u32`** (0 for most instances). It's 104 bytes now and becomes 108 (or 112, padded). The culling compute shader copies instances as raw floats, so its `INSTANCE_FLOATS` (26) changes with it.
- **Bind group 2 stays one per mesh**, but on the shared model, so it's set once per mesh for all instances. It keeps the mesh's bounds and glow, and gains the mesh's number and the model's mesh count. The pose buffer is bound there too.
- `MeshUniform::matrix` stays, holding the file's pose. A shader that doesn't know about poses still draws every unposed node right (see "Raw shaders" below).

### 2. The shaders

`transform.model_matrix` is read in three engine shaders, and each changes to read the pose:

- `standard_template.wgsl`: every Surface shader, so every game shader made from the template follows on its own.
- `shadow_depth.wgsl`: the shadow pass.
- `debug/wireframe.wgsl`: the wireframe view.

### 3. The CPU side

- **No more own copies.** `render_bridge` stops moving a node to its own copy. Instead, a node with changed meshes is given a pose slot in its model (kept until it despawns, as its own copy is kept now).
- **Writing poses:** each frame, for each node with a slot, its meshes' places are written into its slot, only the slots that changed, through the staging belt (like instance data).
- **Hiding a part on one node** writes a zero-size matrix for it in that node's slot: its triangles all land on one point and draw nothing. The vertex shader still runs for them, which is cheap. (Hiding meshes for every node using the file, `Model::hide_meshes`, keeps its shared "hide:" variant: those meshes aren't drawn at all.)

### 4. Materials per part

Today a model's mesh materials (`ModelDataInstance::mesh_materials`, from `Material::meshes` / `set_part_material`) belong to the whole model, which works because each posed node has its own model. Shared, they become per instance:

- Instances are already sorted into runs by material. The run's key becomes the base material **plus its mesh materials**, so nodes with the same materials share a run, and each run draws every mesh once.
- A material with its own values (`.param(..)`) is a material instance of that node alone (`shader@node`), so a node with one on a part gets a run of its own. In Project Skies that's the player's jet (its cockpit lamps and gear handle): it costs its own 78 draws. The other jets still share theirs.
- Later, if needed: draw per mesh rather than per run, so only the parts with per-node materials are drawn separately.

### 5. Shadows

The shadow pass keeps still casters in maps that are redrawn only when something in them changes. Today "a model with a mesh being animated" makes that whole model moving, which is per node, since each posed node has its own model. Shared, it has to be **per pose slot**: an instance is still when its node holds still and its slot hasn't changed for 0.2 s (`Held`, as now). Instances on pose 0 never have moving parts.

### 6. Culling

Unchanged: each instance's bounding sphere is the model's radius times its scale. A part moved outside the file's bounds (a deployed probe) can be culled a little early, as it can today.

## OpenGL and other limits

Reading a storage buffer in a vertex shader needs `DownlevelFlags::VERTEX_STORAGE`. DirectX 12, Vulkan and Metal always have it. wgpu's OpenGL backend has it with desktop OpenGL 4.3+, but not on OpenGL ES / WebGL.

Where it's missing, the engine keeps **today's own-copy path**: the renderer checks the flag at startup and picks one. That means both paths stay in the code. The alternative, a uniform array of at most 1024 matrices (64 KB), works everywhere but needs models split into chunks. I'd keep the existing path as the fallback; it's already tested.

## Raw shaders

A `Raw` shader declares its own bind groups, so it doesn't get the change from the template. Project Skies has one: `assets/shaders/ocean.wgsl` reads `transform.model_matrix`. Because that field keeps the file's pose, the ocean (which never moves parts) keeps working unchanged. A Raw shader drawing a model with moved parts would show it in the file's pose until it reads the pose buffer too. That gets a note in the shader docs.

## What it costs and saves

- **Saves:** draws scale with how many different models (and materials) are on screen, not with how many aircraft. Project Skies' play scene now: about 390 + 13 × missiles draws become about 78 (other jets) + 78 (player's jet) + 13, which is roughly a third of the opaque bundle's commands, ~0.1 ms a frame. With more aircraft the saving grows with each one.
- **Also saves:** memory (no per-node copies of every mesh's uniforms and bind groups), and the time to make those copies when a part first moves.
- **Costs:** a slightly bigger instance (+4 bytes), a pose lookup per vertex, the zero-size trick for parts hidden on one node, and two paths to keep (shared poses, and own copies for OpenGL ES).

## Steps

Each step leaves the engine working, so it can be tested and committed on its own:

1. **Pose buffer and the `pose` instance field**, read by the template, shadow and wireframe shaders, and carried by culling, with every instance on pose 0. Nothing should look different: compare screenshots and the shadows.
2. **Pose slots instead of own copies** for moved and hidden parts. Test: control surfaces, gear, the canopy, missiles on pylons and launched.
3. **Mesh materials per instance** (runs keyed by base + mesh materials). Test: cockpit lamps and the gear handle on the player's jet, other jets unaffected.
4. **Shadows per pose slot.** Test: a jet moving its surfaces while parked, the shadow maps' redraw counts in the engine log.
5. **OpenGL fallback**: detect `VERTEX_STORAGE`, otherwise own copies. Test: the triangle and Project Skies with `SKIES_BACKEND=opengl`.
6. **Measure** with Project Skies' play scene and `perf_bench`, record the results in docs/performance.md, and update docs/meshes_and_models.md.

## Step 1: what was built

Nothing draws differently yet: every instance is on pose 0, and pose 0 holds exactly what each mesh's uniform holds.

- **Pose buffer.** Each model has one (`model::pose_buffer`), with one `mat4x4` per mesh. A loaded file counts its meshes first (`gltf::count_parts`, one per primitive), then each mesh takes the next entry as it's made (`ModelGeometry::add_part`). A mesh keeps its entry as `Mesh::part` (`PartSlot`: the buffer, its index, the model's mesh count). `Mesh::update_transform` writes the entry along with the uniform, so own copies (`Model::share`, which gets its own pose buffer) keep working as before.
- **`MeshUniform` gains `part`** (`vec4<u32>`: index, count, 0, 0) after `emissive`, so it's 112 bytes. A shader whose `Transform` struct stops earlier still binds it fine.
- **Bind group 2 gains binding 3**, the model's pose buffer, read by vertex shaders.
- **`InstanceRaw` gains `pose`** at location 13 (108 bytes). It's an `f32`, not a `u32`: the culling shader copies instances as floats, and a small integer's bits read as a float are a denormal, which a GPU may flush to zero. `frustum_cull.wgsl`'s `INSTANCE_FLOATS` is 27.
- **Shaders.** The template, `shadow_depth.wgsl`, `debug/wireframe.wgsl` and `materials/error.wgsl` mark where `part_matrix(pose)` goes with `//#part_poses`, and the engine fills it in (`model::with_part_poses`): from the pose buffer (`part_poses[pose * count + index]`), or, where storage buffers can't be read in vertex shaders, from `transform.model_matrix`. The test `mesh_places_read_either_way` checks all four both ways.
- **OpenGL / no `VERTEX_STORAGE`** (from step 5, done now so step 1 can't break those): the renderer checks the flag right after making the device, logs at info level when it's missing, and then binding 3 isn't in the layout and shaders read the uniform. Until step 2 that's all it needs, since the uniform still holds every mesh's place.

Checked: `cargo test` (124 pass), the triangle on DirectX 12, Vulkan and OpenGL (on this machine OpenGL has `VERTEX_STORAGE`, so it reads the pose buffer too), `shadows`, `meshes_and_models` (the turret's own copy), `model_viewer`, and Project Skies' play scene, from the cockpit and on the forced fallback path. No new wgpu warnings.

**Raw shaders** aren't filled in (the marker is only replaced in the engine's own shaders). One that wants posed parts (from step 2 on) adds the `part` field to its `Transform`, `@location(13) pose: f32` to its instance input and `@group(2) @binding(3) var<storage, read> part_poses: array<mat4x4<f32>>;`, and reads `part_poses[u32(instance.pose) * transform.part.y + transform.part.x]` where it used `transform.model_matrix`. That only works where the pose buffer is bound (not without `VERTEX_STORAGE`). One that doesn't keeps drawing the file's pose.

## Step 2: what was built

Nodes whose file meshes changed (`Model::mesh_mut`) now stay on the file's shared copy, each in a pose of its own.

- **When a node gets a pose** (`properties::Model::check_own_copy`): once one of its meshes has moved, turned, scaled or been hidden. That's sticky, as the own copy was. It gets an **own copy** instead (sticky too) when a pose can't show it:
  - its file's meshes have materials of their own (`part_material`). Those are still the model's rather than the instance's, so on the shared copy they'd go onto every jet. That's step 3. In Project Skies, the player's jet (cockpit lamps, gear handle) stays on its own copy for now.
  - it shows a mesh that its file's copy hides (`hide_meshes`): the shared copy doesn't draw that mesh at all.
  - the GPU can't read the pose buffer in vertex shaders (`parts_in_storage`, see step 1). That's the step 5 fallback.
- **Pose slots** (`ModelDataInstance::pose_slots`, by instance id): taken the first time the node's pose is written and given back when its instance goes (`unregister_instance`). Freed numbers are reused, so they stay compact.
- **Writing** (`render_bridge::write_own_pose`, every frame from `apply_file_meshes`): one matrix per mesh, from the node's `ModelMesh` (a hidden one is all zeros, so its triangles collapse to a point). It's compared with what was written last and only sent when it changed.
- **Growing** (`Model::ensure_poses`): the pose buffer is made again at twice the size when a slot doesn't fit. Every mesh's bind group is made again with it, the model's `stamp` changes so the draw lists are recorded again, and every slot is written again.
- **Drawing** (`App::write_instance_buffers`): each instance's `pose` is its slot's number, 0 without one.
- **Shadows** (step 4, done here): an instance with a pose is a still caster only while its pose has held still for 0.2 s too (`PoseSlot::held`), and its pose is part of the still casters' hash. So a jet moving its surfaces while parked redraws, and one holding still is kept like any other.

Measured in Project Skies' play scene (DX12, RX 7800 XT, cockpit view, no vsync), against the engine before step 1:

| | Before | Step 2 |
|---|---|---|
| Opaque bundle | 32 models, 738 draws | 17 models, 543 draws |
| Recording the opaque pass | 0.23 ms | 0.20 ms |
| CPU frame | 1.43 ms | 1.34 ms |
| fps | ~700 | ~745 |

The rest of the F-16 draws are mostly the own copies kept for mesh materials, which step 3 removes.

## Step 3: what was built

A file's mesh materials now belong to each instance instead of to the model, so a node with them stays on the shared copy too.

- **Each instance carries its mesh materials** (`InstanceData::mesh_materials`: mesh name and material instance, sorted by name), worked out from its node's material every frame (`Draw::mesh_material_keys`). A mesh material with values of its own is that node's alone (`shader@node/mesh`); one without is shared (`shader`).
- **Runs are keyed by both.** `App::write_instance_buffers` sorts a model's instances by material, then mesh materials, then shadows. Each run is one material and one set of mesh materials (`ModelDataInstance::run_meshes`, in step with `material_ranges`; `ShadowRun::meshes`). The draw lists, the shadow pass, the bind groups 0 made ready and the still casters' hash read a mesh's material from its run (`render_pass::run_mesh_material`). The model-wide `ModelDataInstance::mesh_materials` is gone.
- **No own copy for mesh materials** (`properties::Model::check_own_copy`): own copies are left for meshes `hide_meshes` hid and for GPUs without `VERTEX_STORAGE`.
- A shader that moves vertices in the shadow pass makes an instance a moving caster when it's that instance's material or one of its mesh materials (before, any node's mesh material on the model counted for all of them).

Measured as for step 2:

| | Before step 1 | Step 2 | Step 3 |
|---|---|---|---|
| Opaque bundle | 32 models, 738 draws | 17 models, 543 draws | 11 models, 543 draws |
| Recording the opaque pass | 0.23 ms | 0.20 ms | 0.185 ms |
| fps | ~700 | ~745 | ~840 |

The draws didn't go down, because in Project Skies **every** aircraft sets its cockpit lamps and gear handle with values of its own (`lamps::place`, `GearHandle`, from `Aircraft`'s update for every jet, not just the player's). So each jet is a run of its own and still draws all 78 meshes; they're drawn from the shared copy now instead of each from its own. What saved time is fewer models: fewer vertex/index buffer changes and no own copies' uniforms and bind groups.

Both ways to bring the draws down were then done:

- **One draw per mesh across runs** (`DrawList::record_pass`): runs of one material sit next to each other in the instance buffer (sorted by material, then mesh materials), so for each mesh, neighbouring runs that draw it with the same material are one draw over all their instances. Only the meshes whose material differs from run to run are drawn run by run. A model culled on the GPU still draws run by run (its draw arguments are per run). The shadow pass still draws run by run too: its runs are also split into still and moving casters, so runs of one material aren't always next to each other there.
- **In Project Skies,** only the player's jet gets its cockpit lamps and gear-handle light (`Avionics::place(model, lit)`); the others still move the handle, but get no light materials. So the other jets share one run.

| | Step 3 | Per mesh + lights on the player's jet only |
|---|---|---|
| Opaque bundle | 11 models, 543 draws | 11 models, 211 draws |
| Recording the opaque pass | 0.185 ms | 0.070 ms |

(The fps of those runs aren't comparable: in them the player's jet was at full throttle from the start, from input outside the test, so every shadow map was being redrawn.)

## Step 6: measured

The results are in [performance.md](performance.md) ("Instanced models with moving parts"). In short, in Project Skies' play scene, with the same game code on both engines: 690 opaque draws became 169, recording the opaque pass went from 0.145 ms to 0.066 ms, and the frame rate rose by about 7%. The GPU does the same work. The benchmark (no moving parts) shows no cost.

Measuring found two things, both fixed:

- **Shadow runs of a shared model spanned every jet.** With one model for all of them, a jet's shadow run was the sphere around all jets of a material, so each was drawn into every cascade, and the shadow pass took twice as long on the GPU. `App::write_instance_buffers` now splits a shadow run of up to 16 instances into one per instance, as they were with copies of their own. Bigger runs (many instances of one model, as before all this) stay whole.
- **The pose lookup ran for every instance**, also on models without any pose of their own. Now only models with poses are looked in.
