# UI rendering: what runs every frame and what doesn't

Each visible layer, from the scene's and the engine's own (a dropdown's list,
toasts), goes through four phases each frame (`UiLayer::update`). Only the first
two always run:

| Phase | Runs | What it does |
|---|---|---|
| **input** (`UiNode::input`) | Every frame | Hover, press and click, from the mouse over where each node was last laid out. Also the cursor a node asks for, the wheel on a scrollable, and a widget's own input (a toggle's value, a dropdown's choice, typing). |
| **animate** (`UiNode::animate`) | Every frame, but only nodes whose look changed or that are still easing do work | The style a node is drawn with, eased by `.set_transition(...)`, and a scrollable's content eased to where it was scrolled. |
| **layout** (`UiNode::layout`) | Only when something in the layer changed its size, place, text, children or whether it's shown | Places and sizes every node. A container is placed before its children, so a layer is laid out until no rect moves, at most 4 times. |
| **paint** (`UiNode::paint`) | Only when the layer was laid out, or something in it changed its look | The layer's boxes, images and where its text goes, into the layer's own batch (`LayerBatch`). The batch is kept until the next paint. |

A change is noticed in two ways. A setter records it (see [ui.md](ui.md)), and
so does input when a hover, press, focus or widget value changes. A transition
that hasn't settled, or a scroll still easing, records a change each frame until
it arrives. A transition counts as arrived when it's within one 8-bit color step
of its target.

A layer is also painted again when the window's size, the UI's scale or the
display's pixel density changes, when `Ui::debug_bounds` is switched, and when
`app.ui.has_changed` is set.

### Inside a paint

Boxes are written straight into the batch's vertex and index lists, with no
list made per box. A batch keeps each material once (`LayerBatch::materials`),
and its runs and image quads refer to a material by its place there. A
material's key string is built only the first time a paint meets that
material. Putting the batches together maps each layer's places to places in one
shared list (`UiRendering::materials`). That list is what the renderer makes
shader instances from.

## Sending it to the GPU

Each painting gets a new number (`LayerBatch::version`). The UI keeps the numbers
it sent last, in drawing order (`Ui::drawn`). When they match this frame's, nothing
else happens: the GPU buffers, the prepared text and the image draws from before
are drawn again.

When they differ, every visible layer's batch is put together in order
(`UiRendering::compose`) and written to the GPU. The text and the image draws are
rebuilt too:

- **The text.** glyphon's `prepare` goes over every glyph of every label. It looks
  each one up in the atlas and builds its quad, then uploads them all. The text
  areas are hashed by `text_areas_key`, which covers each buffer's text, font,
  size, wrap, alignment and scroll, plus where the area is drawn, its clip and its
  color. Each of the two text renderers (main and on top) remembers the key it was
  last prepared with (`TextRendering::prepared`). With the same key, its `prepare`
  is skipped. So a button changing color doesn't prepare the text again.
- The two renderers are keyed separately. A HUD whose numbers change every frame
  is in the main renderer, and it doesn't make a menu over it, in the on-top
  renderer, prepare again.

## What it costs

- **Nothing changes:** input and animate walk the visible layers' nodes.
  Neither builds anything. The frame's one allocation is the list of visible
  layers. Their ids are borrowed, not copied.
- **A HUD label changes every frame:** that layer is laid out and painted, then
  every layer is put together and sent. The other layers aren't laid out or
  painted.
- **A hover:** the layer is painted for about a second, while the transition
  settles. It isn't laid out, unless the hover changes a font size.

## Seeing it

With profiling on, see [engine_log.md](engine_log.md). The CPU "ui" time is split
into:

- `ui: update`: every layer's input and animate, plus layout and paint where
  something changed.
- `ui: upload`: putting the batches together and writing them. It's 0 when
  nothing changed.
- `ui: text`: hashing the text areas, plus glyphon's `prepare` when they changed.
  It's 0 when nothing changed.

## Limits

- The atlas is never trimmed, so a skipped `prepare` can't leave a glyph pointing
  at an evicted spot. If trimming is ever added, it has to clear
  `TextRendering::prepared`, so both renderers prepare again.
- A change made without a setter isn't seen. Node fields aren't public, so this
  only applies inside the engine. A widget that writes a child's field directly
  (the toggle's knob, the text input's text color) marks that child itself.
- A layer is painted as a whole. One label changing paints its entire layer
  again, but only that layer.
