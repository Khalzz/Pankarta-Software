# Meshes and models: what changed

3D objects are now one of two node properties:

- **`Mesh`**: one piece of geometry with one material. A cube, a sphere, a plane, a mesh you built.
- **`Model`**: a 3D object made of named **parts**. They come from a file (`.glb`/`.gltf`), from meshes you give it, or both. Parts can be added, removed, moved and hidden while the game runs.

They replace `Model::new(ModelSource::...)` plus a separate `Material` on the node.

The example is `examples/3D/meshes_and_models.rs`. Run it with `cargo run --example meshes_and_models`.

---

## 1. `Mesh`

```rust
Node::new("crate")
    .with_property(Transform3D { position: Vector3::new(0.0, 0.5, 0.0), ..Default::default() })
    .with_property(Mesh::cube().material(Material::standard().texture("textures/crate.png")))
```

### Shapes

| Call | Shape |
|---|---|
| `Mesh::cube()` | 1 × 1 × 1 |
| `Mesh::plane(subdivisions)` | 1 × 1 across X and Z, facing up. `subdivisions` adds vertices for shaders that move them (waves). |
| `Mesh::sphere(radius)` | |
| `Mesh::cylinder(radius, height)` | Standing along Y, smooth and round |
| `Mesh::cylinder_shape(radius, height, vertices)` | Standing along Y, with `vertices` flat sides - like Blender's cylinder (Radius, Depth, Vertices). `Collider::from_mesh` collides with exactly it (see [colliders.md](colliders.md)) |
| `Mesh::profile_shape(vertices).ring(height, radius)...` | Turned around Y through its rings, bottom to top, with `vertices` flat sides - cones, buckets, vases, bottles, pillars. See below |
| `Mesh::capsule(radius, height)` | Standing along Y, `height` from tip to tip |
| `Mesh::custom(name)` | A mesh you added with `app.assets.add_mesh(name, vertices, indices)` |

Sphere and cylinder share one loaded unit shape that's scaled to size, and so does each vertex count of `cylinder_shape`. Each `profile_shape` gets its own geometry, so its leaning sides are lit right. Each capsule size gets its own geometry, because scaling a capsule would squash its round ends.

### Profile shapes

`Mesh::profile_shape(vertices)` is like a Blender cylinder with loop cuts, each loop moved up or down and scaled. Each `.ring(height, radius)` adds the next ring above the last:

```rust
// A traffic cone: a thin base plate, a step in, then up to a point.
Mesh::profile_shape(16).ring(0.0, 0.4).ring(0.05, 0.4).ring(0.05, 0.3).ring(0.8, 0.0)

// A cone like Blender's (Radius 1 = 1, Radius 2 = 0.5, Depth 2): just two rings.
Mesh::profile_shape(32).ring(0.0, 1.0).ring(2.0, 0.5)

// A vase: wide base, narrow waist, flared lip.
Mesh::profile_shape(24).ring(0.0, 0.2).ring(0.1, 0.3).ring(0.45, 0.32).ring(0.8, 0.12).ring(1.0, 0.18)
```

### Bending and flattening a profile

Two more settings change the ring added just before them:
- **`.offset(x, z)`** moves the ring's middle off the Y axis. Rings moved further and further one way **bend** the shape that way.
- **`.stretch(x, z)`** makes the ring an **oval**: `x` times as wide along X, `z` times along Z. `1.0, 1.0` is round.

```rust
// A jet's nose: drooping to its tip, flatter than it's wide near its base.
// Built along Y, then laid forward with the node's rotation (-90° around X,
// which turns its local Z up, so a negative z offset droops).
Mesh::profile_shape(24)
    .ring(0.0, 0.6).stretch(1.0, 0.85)
    .ring(0.8, 0.48).offset(0.0, -0.03).stretch(1.0, 0.85)
    .ring(1.6, 0.3).offset(0.0, -0.12).stretch(1.0, 0.95)
    .ring(2.2, 0.0).offset(0.0, -0.3)
```

A ring with neither is round and on the axis. Each face is lit as it actually faces, so bent and oval bands shade correctly.

### Profile details

- **Heights are from the node.** They aren't centered, so a profile starting at 0 stands on its node's position.
- **A radius of 0 is a point.** Two rings at the same height make a flat step.
- **Ends:** the first and last rings get flat caps, unless they're points.
- **At least 2 rings.** With fewer, the mesh isn't loaded and the error says why.
- **Faces:** each band between two rings is flat-sided, lit as it leans.
- **Colliding:** `Collider::from_own_mesh` works with it. A profile dented in, like the vase's waist, is filled in by `ConvexHull`; use `ConvexDecomposition` to keep the dent on a moving body, or `Trimesh` on a static one.

### Settings

| Call / field | What it does |
|---|---|
| `.transform(Transform3D)` | Where it sits relative to its node (or its model): position, rotation, scale. Use `scale` to size a cube or a plane. |
| `.material(Material)` | How it looks. Without one: engine/standard, plain white. |
| `.casts_shadows(bool)`, `.receives_shadows(bool)` | On by default. |
| `visible` (field) | `false` hides it. |

---

## 2. `Model`

### From a file

```rust
Node::new("jet").with_property(Model::file("models/f16.glb"))
```

### From meshes

```rust
Node::new("tank").with_property(Model::new()
    .material(Material::standard().color(UiColor::Hex("#4D7C4A")))
    .part("body",   Mesh::cube().transform(Transform3D { scale: Vector3::new(3.0, 1.0, 4.5), ..Default::default() }))
    .part("turret", Mesh::cylinder(1.0, 0.7).transform(Transform3D { position: Vector3::y() * 1.45, ..Default::default() })))
```

### Both

A file model can also get parts of its own, like the red pod under the F-16 in the example:

```rust
Model::file("models/f16.glb").part("pod", Mesh::sphere(0.05))
```

### Placement

- `Model::transform(..)` places the **whole model** relative to its node. It replaces the old `.scaled(15.0)` / `.with_scale(..)`: write `.transform(Transform3D { scale: Vector3::new(15.0, 15.0, 15.0), ..Default::default() })`.
- A part's own `transform` places it **inside the model**: moved, turned and scaled along with the model.

### Materials

You can set them per part or for the whole model:

| Call | Applies to |
|---|---|
| `Model::material(m)` | Every part without its own material, and the file's meshes |
| `Mesh::material(m)` on a part | That part. It wins over the model's. |
| `Model::part_material("name", m)` | One part by name: one you added, or a **mesh inside the file** (its name in the glTF) |

### While the game runs

From a behaviour:

```rust
let model = node.get_property_mut::<Model>().unwrap();
model.part_mut("turret").unwrap().transform.rotation = aim;     // move or turn a part
model.part_mut("barrel").unwrap().visible = false;              // hide it
model.add_part("antenna", Mesh::cylinder(0.05, 2.0));           // add one (replaces one with the same name)
model.remove_part("antenna");                                    // take it off
model.set_part_material("body", Material::standard().color(UiColor::Hex("#F00")));
```

The engine notices on the next frame and puts parts on the renderer or takes them off. A part whose geometry nothing has loaded yet is loaded on the spot, which can cause a small hitch. To load it with the scene instead, name it beforehand with `scene.will_use(Mesh::cylinder(0.05, 2.0))` (or `will_use(Model::file(..))`).

Other calls: `get_part(name)`, `parts()` (the parts you added, in order), `file_path()`.

### The file's own meshes

A file model's meshes (by their name in the glTF) can be moved, turned, scaled and hidden **per node**:

```rust
let model = node.get_property_mut::<Model>().unwrap();
model.mesh_mut("left_aleron").unwrap().rotate_from_original(UnitQuaternion::from_axis_angle(&Vector3::x_axis(), 0.3));
model.mesh_mut("Afterburner").unwrap().visible = false;
for mesh in model.meshes() { println!("{}", mesh.name()); }
```

- `mesh_mut(name)` / `mesh(name)` / `meshes_mut()` / `meshes()` return `ModelMesh`es: `transform` (where it sits in the model, starting where the file put it) and `visible` are public; `name()`, `original_transform()`, `local_bounds()`, `rotate_from_original(rotation)` and `reset()` help.
- They're empty until the file is loaded: from when the node is spawned (for nodes spawned in `on_spawn`, once the scene has loaded - so use them from a behaviour's `update`).
- A node shares the one loaded copy of its file with every other node using it, even once its meshes change: from then on it gets a **pose of its own** in that copy, a set of its meshes' places the vertex shader reads instead of the file's (a hidden mesh is shrunk to nothing there). So nothing else moves with it, and it's still drawn together with the others. See docs/instanced_parts.md.
- A node with changed meshes gets its own light copy of the file instead (see `Model::share`: its own mesh transforms, the same geometry and textures, its own instance buffer) when a pose can't show it: when it shows a mesh `hide_meshes` hid, or on a GPU whose vertex shaders can't read storage buffers (some OpenGL).
- Materials on a file's meshes (`part_material`, `Material::meshes`) are the node's, not the file's: nodes with the same material and the same mesh materials are drawn together, and a node whose mesh materials differ (or have values of their own, `.param(..)`) is drawn in a run of its own, every mesh of the file once more.
- An object with several materials is one `ModelMesh` (all its `#primN` pieces move together).

### Glowing parts (emissive)

A file's materials can give off light of their own: the glTF `emissiveTexture` times `emissiveFactor` (and times `KHR_materials_emissive_strength`, which Blender writes when Emission Strength is above 1). This is added after the lighting, so the part shows the same in the sun, in shadow and at night. Use it for screens, HUD glass, indicator lamps, position lights and exhaust.

- In Blender, connect the Principled BSDF's **Emission Color** (a texture or a color) and set **Emission Strength** above 0. A material with an emissive factor of 0 (Blender's default) doesn't glow.
- engine/standard, engine/colored and engine/tiled add it on their own. Your own shader gets it as `f.emissive` and adds it like this: `f.lighting * color + f.emissive`. `f.lit_color` already includes it.
- Generated meshes (`Mesh::cube()` and the others) don't glow.
- Nothing makes it bloom: a glow brighter than white clips to white.

### File-only settings (unchanged)

`.double_sided(DoubleSidedMeshes::..)` and `.variant(name)` work as before, on the file's meshes.

---

## 3. Color

Color lives in the material:

```rust
Mesh::sphere(0.6).material(Material::standard().color(UiColor::Hex("#3B82F6")))
Mesh::cube().material(Material::standard().texture("textures/grid.png").color(UiColor::Hex("#FFD166")))   // tints the texture
```

- On engine/standard, `.color(..)` switches the material to a new built-in shader, **engine/colored** (standard with the texture multiplied by the color).
- On `.tiled(..)` materials, it tints the tiled texture. engine/tiled has a new `color` parameter, white by default, so existing tiled materials look the same.
- On your own shader, it sets a `color` parameter, which your shader needs to declare as `color: vec4<f32>` in its `Params`.

The hex color is converted to linear, so it matches what the same hex looks like in the UI.

---

## 4. Behaviour changes worth knowing

- **A `Material` put directly on a node isn't used any more.** Give it to the `Mesh` or `Model` with `.material(..)`. The engine prints a warning when a node still has one.
- **One node can be several drawn instances.** A file model is drawn under the node's id. Each added part is drawn under `"node#part"`. This is internal, but it shows up in shader material keys.
- **Physics colliders read from a model file** (`Collider::from_model`) are placed and scaled as the node draws the model: by the node's scale and the model's `transform`. See [colliders.md](colliders.md).
- **Not done yet:** a `Mesh` that is one single mesh taken out of a file (e.g. only the F-16's wing). For now, use the whole file as a `Model` and change its meshes' materials with `part_material`, and move or hide them with `mesh_mut` (see "The file's own meshes").

---

## 5. What was removed

| Removed | Use instead |
|---|---|
| `Model::new(ModelSource::Cube)` | `Mesh::cube()` |
| `Model::new(ModelSource::Plane { subdivisions })` | `Mesh::plane(subdivisions)` |
| `Model::new(ModelSource::file(path))` | `Model::file(path)` |
| `Model::new(ModelSource::mesh(name))` | `Mesh::custom(name)` |
| `.scaled(s)`, `.with_scale(v)`, `model.scale`, `render_scale` | `.transform(Transform3D { scale, .. })` |
| `Material` as a node property | `Mesh::material` / `Model::material` / `part_material` |
| `ModelSource` in the public API | It's engine-internal now |
| `scene.will_use(ModelSource)` | `scene.will_use(Mesh::..)` or `scene.will_use(Model::..)` |

All examples were moved over.

---

## 6. Where the code is

- `src/scene_manager/node/properties/mesh.rs`: `Mesh`, `MeshShape`.
- `src/scene_manager/node/properties/model.rs`: `Model`.
- `src/scene_manager/render_bridge.rs`: `draws(node)`, the list of instances a node draws. Spawning, the per-frame sync (adding and removing parts), material setup, scene loading and colliders all read that one list.
- `src/asset_manager/primitives.rs`: sphere, cylinder, `cylinder_shape`, `profile_shape` and capsule geometry.
- `src/shaders/materials/colored.wgsl`: engine/colored. `tiled.wgsl` has the new `color` parameter.

---

## 7. Checked

- All 66 lib tests pass, including new ones: a part placed inside its model, a model drawing its file and each visible part (a hidden one skipped), a part falling back to the model's material, and a sphere being the unit sphere scaled.
- Every example builds and runs for 6 seconds without panicking. The one exception is walking on OpenGL, which still hits the existing `shadow_debug` shader crash. On the default backend, walking runs, and a screenshot shows its tiled cubes, the F-16 and the aim line.
- In `meshes_and_models`, a screenshot shows the five colored shapes, the tank with its turret, barrel and antenna, and the F-16 with its red pod.
- Not checked on screen: the antenna appearing and disappearing every second (only one frame was captured, with it on), and the turret turning.
