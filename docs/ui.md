# UI nodes: reading and changing them

A game's UI is a tree of `UiNode`s inside a `UiLayer`. You build it with the
chained builders (`UiNode::container().set_size(..).set_child(..)`). Once it's
built, you change it through methods, because a node's fields aren't public.

## Reaching a node

```rust
let layer = node.get_property_mut::<UiLayer>()?;
layer.label_mut("hud/speed")?.set_text("320 kt");
layer.get_mut("menu/apply")?.set_active(false);
```

`as_label_mut` / `as_image_mut` / `as_container_mut` give a node's content. A
container's children are reached with `children_mut()` or `child_mut(id)`, and
replaced with `set_children(..)`.

## Reading

| Method | What it gives |
|---|---|
| `is_active()`, `is_hovered()`, `is_pressed()`, `is_enabled()` | Its state |
| `rect()` | Where it was drawn last frame |
| `position()`, `width()`, `height()` | Its own position and size |
| `style()` | Its resting style |
| `as_label()`, `as_image()`, `as_container()` | Its content, read-only |

## Changing

| Method | What it changes |
|---|---|
| `set_active`, `move_to`, `set_width`, `set_height`, `anchor_children` | Layout |
| `update_style(\|style\| ..)`, `set_alpha`, `set_enabled` | Look. A new font size also changes layout. |
| `set_toggle_value`, `set_dropdown_selected` | A widget's value |
| `Label::set_text`, `Label::set_font` | The text |
| `ImageNode::set_path` | The image |
| `Container::set_children` | The children |

## Change tracking

Each of those methods records that something changed, but only when the value
is really different. Calling `set_text` with the text a label already has, or
`update_style` with the same style, records nothing, so a game can set its HUD
every frame for free.

Nodes keep two flags (`Changes`): **layout** for size, place, children, text and
shown or hidden, and **look** for colors, style and a widget's value. Labels,
images and containers keep their own flag, because they're reached and changed
directly. `UiNode::take_changes` gathers and clears every flag in a tree.

The layer update will use this to lay out and rebuild a layer only when
something in it changed. Until then, the flags are kept but nothing reads them
outside the tests.

## The engine's own layers

The engine's own UI is made of ordinary `UiLayer`s that `app.ui` keeps itself:

- **A dropdown's open list** is a layer at `Ui::LIST_Z` that blocks input, so
  nothing under it can be clicked while it's open.
- **Each toast** is a layer at `Ui::TOAST_Z`, above everything, and it doesn't
  block input.

They're drawn and clicked together with the scene's layers, ordered by z index.
At the same z index, a scene layer goes under an engine one. The second text
pass (`UiPass::OnTop`) starts at the lowest layer that blocks input, or at the
first engine layer, whichever comes first. A scene switch removes them along
with the scene's.
