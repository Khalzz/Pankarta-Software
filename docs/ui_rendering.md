# UI rendering: what runs every frame and what doesn't

The UI is laid out every frame. `App::prepare_ui_content` walks every node, works
out its size and place, its hover, press and click, its style transition, and
pushes its boxes and its text. This part can't be skipped. It is where input is
handled, and a game changes nodes through their public fields, so nothing tells
the engine that a node changed.

What follows the layout is skipped when nothing changed:

- **The boxes.** The vertices and indices built this frame are compared with what
  the buffers already hold (`UiRendering::uploaded_vertices` / `uploaded_indices`).
  They are written to the GPU only when they differ.
- **The text.** glyphon's `prepare` goes over every glyph of every label. It looks
  each one up in the atlas and builds its quad, then uploads them all. This frame's
  text areas are hashed by `text_areas_key`, which covers each buffer's text, font,
  size, wrap, alignment and scroll, plus where the area is drawn, its clip and its
  color. Each of the two text renderers (main and on top) remembers the key it was
  last prepared with (`TextRendering::prepared`). With the same key, its `prepare`
  is skipped, and the glyphs it already holds are drawn again.

The two renderers are keyed separately. A HUD whose numbers change every frame is
in the main renderer. It doesn't make a menu over it, which is in the on-top
renderer, prepare again.

## Seeing it

With profiling on, see [engine_log.md](engine_log.md). The CPU "ui" time is split
into:

- `ui: layout and input`: the walk over the nodes, done every frame.
- `ui: upload`: writing the boxes, near 0 when they didn't change.
- `ui: text`: hashing the text areas, plus glyphon's `prepare` when they changed.

## Limits

- The atlas is never trimmed, so a skipped `prepare` can't leave a glyph pointing
  at an evicted spot. If trimming is ever added, it has to clear
  `TextRendering::prepared`, so both renderers prepare again.
- Text drawn from a buffer changed outside `Label` in a way the key doesn't
  cover would not be redrawn. The key covers everything `Label` and the widgets
  change today.
