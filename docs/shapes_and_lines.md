# Lines and 2D shapes: what changed

A `Line` now has a **start and an end**, both chosen by you, instead of always starting at its node and pointing at something. `Shape2D` and 2D `Text` are placed on their node with a normal `Transform2D`, instead of the old `Offset2D`.

The example is `examples/3D/text_and_lines.rs`. Run it with `cargo run --example text_and_lines`.

---

## 1. Lines

### Making one

There's one constructor for both 2D and 3D. The kind of vector you pass decides which it is:

```rust
Line::new(Vector3::zeros(), Vector3::z() * 14.0)        // a 3D line
Line::new(Vector2::zeros(), Vector2::new(60.0, 0.0))    // a 2D line
Line::new(Vector2::zeros(), Vector3::z())               // doesn't compile: both points must be the same kind
```

### Where the points are

By default both points are **local to the line's node**: they move, turn and scale with it. Since the node follows its parent (the usual child rules), a line on a child node with no transform starts right at the parent.

| Call | Start | End |
|---|---|---|
| `Line::new(a, b)` | local | local |
| `.end_in_world()` | local | a world position |
| `.start_in_world()` | a world position | local |
| `.world()` | a world position | a world position |

"World" means a place in the 3D world for a 3D line, and a place on the 2D plane for a 2D line.

Each point has its own space (`LineSpace::Local` / `LineSpace::World`). Read it with `space(index)` and change it with `set_space(index, space)`.

### Moving the points

A behaviour moves them with `set_start` and `set_end`, using the same kind of vector the line was made with:

```rust
// a line from the drone to the tower, kept on the tower every frame
Node::new("tether")
    .with_property(Line::new(Vector3::zeros(), Vector3::zeros()).end_in_world())
    .with_behavior(Tether { target: "tower" })

impl Behavior for Tether {
    fn update(&mut self, node: &mut Node, scene: &mut SceneAccess, _app: &mut App) {
        let Some(tower) = scene.get_node(self.target).and_then(|n| n.transform_3d()).map(|t| t.position) else { return };
        node.get_property_mut::<Line>().unwrap().set_end(tower);
    }
}
```

`start()`, `end()` and `is_2d()` read them back.

**Mixing kinds:** `set_end` with a `Vector3` on a 2D line, or the other way round, is ignored, and a warning is printed once. A line made with 2D points on a 3D node, or the other way round, is still drawn, and a warning is printed once for that node.

### Settings

| Call | What it does |
|---|---|
| `.width(px)` | Thickness in pixels, the same however far away. 2 by default. |
| `.color(UiColor)` | White by default. |
| `.always_on_top()` | 3D: seen through what's in front of it. |
| `.z_index(i32)` | 2D: added to its node's z index (see section 2). |
| `.upright()` | Its local points move with the node but don't turn with it. |

### Polylines: more than two points

A line can go through any number of points. It's one `Line` on one node, drawn as **one continuous stroke**: each corner gets a proper join, and every pixel is drawn exactly once. So a see-through line looks the same all along, at its corners too.

```rust
Line::path([a, b, c, d])                    // a to b to c to d
Line::new(a, b).point(c).point(d)           // the same thing, built up
Line::path(points).closed()                 // and back from the last point to the first: a ring
```

`closed()` only adds the closing segment when there are 3 points or more. A line with fewer than 2 points draws nothing.

Points added with `.point(p)`, `push_point` or `insert_point` start local. `.world()`, `.start_in_world()` and `.end_in_world()` act on the points the line has *when you call them*, so call them after adding your points.

A behaviour can change the path every frame:

| Call | What it does |
|---|---|
| `set_point(i, p)` | Moves point `i`. `set_start` / `set_end` move the first and last. |
| `push_point(p)`, `insert_point(i, p)`, `remove_point(i)` | Adds or removes one point. |
| `set_points(iter)` | Replaces all the points. Each one keeps the space and join of the point it replaces, and extra ones copy the old last point. |
| `point_count()`, `point_at(i)`, `start()`, `end()` | Reads them back. |

### Joins (corners) and caps (ends)

A **join** is how the line turns a corner. A **cap** is how an open line starts and ends. A closed line has no caps: every point is a corner.

| `LineJoin` | Looks like |
|---|---|
| `Miter` (default) | Both edges carried on until they meet in a sharp point. If the point would be more than 4 line widths from the inner corner (a turn sharper than about 29°), it's beveled instead, so it can't shoot off. |
| `Bevel` | The outer corner cut flat. |
| `Round` | The outer corner rounded. |

| `LineCap` | Looks like |
|---|---|
| `Square` (default) | Square, half the width past the point. This is what lines always had. |
| `Round` | A half circle around the point. |

| Call | What it does |
|---|---|
| `.join(LineJoin)` | Every corner, including points added later (`join` field). |
| `.join_at(i, LineJoin)` | Only the corner at point `i`. It stays with that point when points are inserted or removed. |
| `set_join(i, Some(..))` / `set_join(i, None)` | From a behaviour: give point `i` its own join, or put it back to the line's. `join_of(i)` reads the one it uses. |
| `.cap(LineCap)` | Both ends. `.start_cap(..)` / `.end_cap(..)` set one (`start_cap` / `end_cap` fields). |
| `.rounded()` | Shorthand for `.join(LineJoin::Round).cap(LineCap::Round)`. |

A circle is a closed path. Rounded, even a few segments look smooth at the corners. With enough segments for its size, it reads as a circle:

```rust
let ring: Vec<Vector2<f32>> = (0..48).map(|i| {
    let angle = i as f32 / 48.0 * std::f32::consts::TAU;
    Vector2::new(angle.cos(), angle.sin()) * 120.0
}).collect();

Node::new("ring")
    .with_property(Transform2D { position: Vector2::new(400.0, 300.0), ..Default::default() })
    .with_property(Line::path(ring).closed().rounded().width(6.0))
```

### How it's drawn

On the GPU, each segment is still one instance, a quad widened on screen. That's how many polyline renderers work. What makes the result one stroke is that each segment knows its neighbours:

- `LineInstance` carries `prev` and `next`, the points before its start and after its end, and `ends: [u32; 2]`. Each end is a `CAP_*` where the line stops, or a `JOIN_*` where it turns a corner.
- The vertex shader projects all four points to the target, in pixels. Both segments at a corner compute that corner's pixel position with the same code from the same world point, so they agree on it exactly. The quad reaches half a width (plus a pixel for the soft edge) past a cap. It reaches nothing past a corner where the segment *starts*, and as far as the miter's point where it *ends*.
- The fragment shader works out which segment owns each pixel, so no pixel is drawn twice:
  - **Before the segment's start:** its cap, or nothing if a corner is there (the previous segment owns it).
  - **Past its end:** its cap. Or, at a corner, the join, but only where the next segment hasn't started yet: the outer wedge of the corner. The segment that *ends* at a corner draws that corner's join.
  - **Along it:** its own, unless a neighbour also runs alongside that pixel and is nearer. That happens on the inside of a corner, where the two widths overlap. The tie goes to the earlier segment.
- The join's shape is computed in that wedge. Miter: inside both segments' widths. Bevel: also cut by the line between the two outer edges' ends. Round: within half a width of the corner point. Caps: a box or a half circle past the end. All of them are anti-aliased like the sides.

If a corner point is behind the camera (3D), the segments there end square at the camera instead of joining. In that case only, they can overlap.

**Still drawn twice:** parts of the line that cross *each other*, like a figure eight, or segments so short that a corner reaches past the next point. Each segment only knows its direct neighbours.

### Drawing your own lines with `ThickLines`

If you fill a `ThickLines` set by hand (`render_sets.lines(..)`), `LineInstance` has new fields. `LineInstance::segment(start, end, color, width)` makes a lone segment with square ends, like the old struct. The walking example's aim line uses it. For a polyline, fill `prev` / `next` and `ends` as described above.
---

## 2. `Shape2D` and 2D `Text`

### Placing them on their node

Both now take a `Transform2D`, relative to their node:

```rust
Shape2D::square(14.0).transform(Transform2D {
    position: Vector2::new(80.0, 0.0),   // moved from the node, turned with it
    rotation: 0.3,                        // added to the node's rotation
    scale: Vector2::new(1.0, 2.0),        // times the node's scale
    z_index: 1,                           // added to the node's z index
})

Text::new("Enemy").transform(Transform2D { position: Vector2::new(0.0, -40.0), ..Default::default() })
```

How it's placed:
- **Position** is moved from the node, turned with the node's rotation, and scaled by the node's scale.
- **Rotation** is added to the node's.
- **Scale** is multiplied by the node's.
- **z index** is added to the node's. `z_index: 1` puts it one step in front of its node's other visuals, and the default `0` keeps it level with them. Before, a visual's z index *replaced* the node's.

Text on a 3D node ignores this transform. Give it a child node with its own `Transform3D` instead, as before.

### `upright()`

`.upright()` keeps a shape or text level while its node turns. It still moves with the node, and its offset doesn't swing around either. Use it for a name over something that spins:

```rust
Node::new("square")
    .with_property(Shape2D::square(44.0))
    .with_property(Text::new("Stays upright").transform(Transform2D { position: Vector2::new(0.0, -42.0), ..Default::default() }).upright())
```

`Node::follow_position_only()` is still there. It does the same for a whole **child node** (everything on it and its children, in 2D or 3D). `.upright()` is for one visual on a node.

---

## 3. What was removed

| Removed | Use instead |
|---|---|
| `Line::to_node(id)` | A line with `.end_in_world()` and a behaviour that calls `set_end` with the other node's position |
| `Line::to_point(p)`, `to_point_2d(p)` | `Line::new(start, p).end_in_world()`, or `.world()` for both |
| `Line::to_local(p)`, `to_local_2d(p)` | `Line::new(zeros, p)` |
| `LineEnd`, `line.end` field | `space(i)` / `set_space(i, ..)`, `start()` / `end()` / `set_start` / `set_end` |
| `start_space` / `end_space` fields | `space(i)` / `set_space(i, ..)`: every point has its own space now |
| `LineInstance { start, end, color, width }` | `LineInstance::segment(start, end, color, width)`, or the full struct with `prev`, `next`, `ends` |
| `Offset2D` | `Transform2D`, through `.transform(..)` |
| `Shape2D::offset(x, y)`, `rotated(r)`, `z_index(z)` | `.transform(Transform2D { .. })` |
| `Text::offset(x, y)`, `rotated(r)`, `z_index(z)` | `.transform(Transform2D { .. })` |
| `shape.offset`, `text.offset`, `z_index: Option<i32>` fields | `transform: Transform2D`, `upright: bool` |

---

## 4. Where the code is

- `src/scene_manager/node/properties/line.rs`: `Line` (its points, each with a space and an optional join of its own, `closed`, `join`, `start_cap` / `end_cap`), `LineJoin`, `LineCap`, `LinePoint` (the trait that lets `Vector2` and `Vector3` both work), `LineSpace`. `segments()` lists each segment with the points around it.
- `src/rendering/thick_lines.rs`: `LineInstance` with `prev`, `next`, `ends` and the `CAP_*` / `JOIN_*` codes, plus `LineInstance::segment`.
- `src/shaders/materials/thick_lines_template.wgsl`: `vs_main` (projects the four points, sizes the quad) and `fs_main` (which segment owns a pixel, and `cap_coverage` / `join_coverage`).
- `src/rendering/node_visuals.rs`: draws them (`line_segments` makes one instance per segment, with its neighbours, joins and caps), and prints the mixed-kinds warning.

---

## 5. Checked

- All 66 lib tests pass, including new ones for local and world points, a line from its node to a world point, a 2D line scaling and staying upright, a point of the other kind being ignored, and `place_visual`.
- `text_and_lines` runs, and a screenshot shows the drone's tether reaching the tower, the turret's laser, the fixed blue line, the upright label on the circling square with its line to the dot, the small square going around "Spinning", the spinning 2D line, and the bars in z order.
- Polylines: all 120 lib tests pass. The new ones cover segments (open, closed, too few points), each segment's neighbours (open, closed, a lone segment), adding, inserting, removing and moving points while each keeps its own join, falling back to the line's join, `rounded()`, and `set_points` keeping spaces and joins. The engine's shader validation test caught a reserved word (`from`) in the new WGSL, which is fixed.
- A throwaway 2D example (deleted) showed, in a screenshot: miter, bevel and round rows of a zigzag, a 5-point star and a hexagon, with no spikes at any corner. The see-through versions have one even tone everywhere: in the star, 7,460 pixels of the stroke color and only a few dozen anti-aliased edge pixels, so no corner is drawn twice.
- `text_and_lines` still draws its 3D lines (the tether, the laser going into the cube, the blue line always on top) and its 2D lines.
- Not decided yet: HUD lines inside the UI. The plan is thin UI containers, with rotation for UI nodes later if a HUD needs to roll.
