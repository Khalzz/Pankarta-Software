# Change tracking for the 3D world

Each frame the engine turns nodes into model instances (the instance sync), then
writes those instances into the models' GPU buffers. Both steps used to redo
every node and every instance on every frame. Now they redo only what may have
changed, so a scene where most things stand still costs about as much as the
things that move.

perf_bench (4000 still models, release build), before and after:

| | Before | After |
|---|---|---|
| sync instances | 1.50 ms | 0.04 ms |
| instance buffers | 0.49 ms | 0.002 ms |
| place materials | 0.36 ms | 0.007 ms |
| whole frame | 2.95 ms (339 fps) | 0.45 ms (~2100 fps) |

A moving instance still costs what it did before. Only the still ones became
free.

## Nodes: `Node::take_draw_changed`

A node has a flag that says its `Transform3D`, `Model` or `Mesh` may have
changed. Any access that could change one of them sets it: `get_property_mut`,
`transform_3d_mut`, `set_property`, `remove_property`, `with_property`. Reading
with `get_property` or `transform_3d` doesn't set it, and neither does changing
any other property. A new node starts with it set.

`render_bridge::sync_instances` looks only at nodes with the flag set and clears
it. Being handed a property counts as a change even if nothing was written. That
errs on the safe side: such a node is synced again for nothing, but it's never
missed.

The engine's own per-frame writers write only when something changed, so they
don't mark every node on every frame:

- `SceneNodes::resolve_hierarchy` leaves a child alone when its parent didn't
  move.
- The physics writes a body's pose onto its node only when the body moved.

Two things are still checked for every node, because they don't come from a
change to the node:

- A model whose file has just loaded has its meshes read.
- A model whose meshes are posed on their own (`apply_file_meshes`) has its pose
  written.

An instance that fails to register marks its node again, so it's tried again
next frame, as it was before the flag existed.

## Models: `ModelDataInstance::written`

Each drawn model keeps the set of its instances (`instance_ids`), a flag saying
one of them changed (`instances_changed`), and what it worked out last time
(`written`). These set the flag:

- an instance put on, taken off or updated by the sync
- the physics moving one
- `Scene::set_world_transform`, through `SceneContent::moved_models`

`App::write_instance_buffers` reuses a model's last result and skips its upload
when all of these hold:

- No instance of it changed.
- The shader library built nothing since (`ShaderLibrary::generation`). A
  shader that moves vertices changes which instances count as still casters.
- Its meshes' places, and whether they're holding still, are the same.
- No moving instance of it reached the point where it counts as still
  (`WrittenInstances::still_due`). Holding still for `STILL_AFTER` changes an
  instance into a still caster without anything changing on it.
- It has no instances posed on their own. Their meshes move without their
  nodes, so such a model is always worked out again.

A reused model still gets its shadow runs' centers made camera-relative for the
frame (`ShadowRun::local_center`), and its share of the still casters
(`WrittenInstances::still_casters`) is added to the frame's.

This depends on the instances being in the scene's local space, not
camera-relative: see [camera_relative.md](camera_relative.md).

## Materials: `SceneContent::material_prints`

Before each frame's plan runs, `App::place_materials` checks whether anything
about the materials in use changed (a fingerprint of all of them). If nothing
did, it only writes the values (params) that changed. If something did, it sets
every material up again. That fingerprint used to walk every node's draws on
every frame.

Now each node's part of the fingerprint is kept (`material_prints`), along with
their sum. The parts are worked out again only for the nodes that may have
changed:

- the ones `SceneNodes::take_touched` gives (synced because they changed, given
  an instance, or taken out of the scene)
- the ones still marked by `Node::take_draw_changed`, which changed after this
  frame's instance sync

A node that's gone has its part taken off the sum. Only those nodes have their
values written too: a material's values live in its node's `Model` or `Mesh`,
so they can't change without the node being marked.

perf_bench: place materials went from 0.36 ms to 0.007 ms, and the whole frame
from 0.87 ms to about 0.45 ms. Spawning 2000 models in one frame went from
13 ms to 16.6 ms, since each new node's part is worked out as it comes in.
