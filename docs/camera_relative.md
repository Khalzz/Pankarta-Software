# Positions: world, local and camera-relative

Every position in the engine is in one of three spaces. A game works with the
first two; the third exists only while drawing.

| Space | Type | Who uses it |
|---|---|---|
| World | `f64` | Where something really is, for saving, showing or sending. `app.origin.to_world(local)` and `app.origin.to_local(world)` convert; `app.origin.teleport` places something far away precisely. |
| Local | `f32` | What nodes, physics bodies and cameras store. The floating origin (`app.origin`, see `world_origin.rs`) shifts everything back toward (0, 0, 0) when the followed node gets too far, so these numbers stay small. |
| Camera-relative | `f32` | What shaders draw with: the camera at (0, 0, 0). |

## Where the camera is taken off

Model instances (`InstanceRaw`) hold their node's transform in local space. The
camera slot (`app.frame.camera`, `CameraUniform`) carries the camera's local
position as `position`, and every shader that reads an instance takes it off
straight after the model matrix:

```wgsl
let placed = model_matrix * part_matrix(instance.pose) * vec4<f32>(position, 1.0);
let world_position = vec4<f32>(placed.xyz - camera.position.xyz, 1.0);
```

Everything after that line is camera-relative as before: `view_proj`, a
material's `vertex()` and `fragment()` hooks (their `position` is still
camera-relative), the shadow cascades and the fog distance. `view_pos` stays
(0, 0, 0). Anything that compares a camera-relative position with the
instance's own place (`model_matrix[3]`) must take the camera off that place
too: the template does this when it works out `local_position`, the object's
own space that object-space texturing reads.

The shaders that do this are `standard_template.wgsl` (and so every Surface
material, including its shadow pipeline), `shadow_depth.wgsl`, `error.wgsl` and
`wireframe.wgsl`. A game shader that reads the instance matrix itself (Project
Skies' `ocean.wgsl`) must do the same, and declare `position` at the end of its
`CameraUniform`.

The shadow pass binds each cascade's `SunView` where the camera goes. It has the
same layout and carries the same camera position, so the same line works there.

Frustum culling tests the instances in local space instead: its planes come from
`CameraSlot::local_view_proj`, which is `view_proj` with the camera's position
taken off first. The shadow runs' centers (`ShadowRun::center`) are still made
camera-relative on the CPU, because the cascades are.

## Why

Before, the CPU subtracted the camera when it built each instance's matrix. So
every instance's matrix changed on every frame the camera moved, even for things
standing still, and all of them had to be rebuilt and uploaded again. With local
positions, an instance that doesn't move keeps the same bytes, and an upload can
be skipped when nothing changed.

Precision is the same as before. The subtraction is still done in `f32`, now on
the GPU instead of the CPU, and the floating origin keeps both numbers small.
