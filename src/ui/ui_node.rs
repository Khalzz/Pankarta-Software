use glyphon::{cosmic_text::Align, Color as GlyphonColor, FontSystem, SwashCache, TextArea};
use nalgebra::vector;
use crate::app::{App, Size};
use crate::input::input::Input;
use crate::scene_manager::node::Node;
use crate::scene_manager::scene_access::SceneAccess;
use crate::ui::render::batch::UiRendering;
use crate::scene_manager::node::properties::Material;
use crate::rendering::vertex::{ImageVertex, VertexUi};
use crate::utils::lerps::lerp;
use crate::window::CursorIcon;
use crate::ui::widgets::text_input::TextInputState;
use crate::ui::widgets::toggle::ToggleState;
use crate::ui::widgets::dropdown::DropdownState;
use crate::common::color::{lerp_rgba, Color};
use super::fill::Fill;
use crate::common::fonts::{Font, DEFAULT_FONT_SIZE};
use super::components::label::{Label, min_height_for_font_size};
use super::text_style::TextStyle;
use super::components::container::{Container, Scrollbar};
use super::components::image::ImageNode;
use super::ui_transform::{Anchor, BorderEdges, ChildAnchor, Orientation, Padding, PositionValue, Rect, SizeValue, UiTransform};

/// What runs when a node is clicked - see `UiNode::on_click`.
pub(crate) enum ClickHandler {
    /// The engine's own (a toggle flipping, a dropdown opening its list) -
    /// only needs the app, so it also works in the engine's own UI.
    Engine(Box<dyn FnMut(&mut App)>),
    /// A game's: gets the node whose `UiLayer` was clicked, the rest of its
    /// scene and the app - like a behavior.
    Node(Box<dyn FnMut(&mut Node, &mut SceneAccess, &mut App)>),
}

pub enum UiNodeContent {
    Text(Label),
    Container(Container),
    Image(ImageNode),
}

// Resolved background+border+radius for a single frame's quad - not stored on
// UiNode, just built fresh from the merged Style each frame (see
// node_content_preparation). background_color/border_color are the actual `Fill`
// (not pre-flattened to a handful of colors) so compute_vertices has everything
// it needs to subdivide the quad for a multi-stop gradient (see
// Fill::axis_split) - a Fill::Solid still renders as a single plain quad.
struct Visibility {
    pub background_color: Fill,
    pub border_color: Fill,
    pub corner_radius: f32,
    pub border_width: f32,
    pub border_edges: BorderEdges,
    pub background_blur: f32,
}

impl Visibility {
    pub fn new(background_color: Fill, border_color: Fill, corner_radius: f32, border_width: f32, border_edges: BorderEdges, background_blur: f32) -> Self {
        Self { background_color, border_color, corner_radius, border_width, border_edges, background_blur }
    }
}

/// Every stylable property any content type has, one field each, independently
/// optional so a node only has to state what it actually wants to override. Used
/// in two roles: a node's own style (`UiNode.style`), and a hover override layered
/// on top of the resting style (see `UiNode::on_hover`). Deliberately doesn't
/// cascade from a container to its children - each component (a `button()`, a
/// panel, ...) is expected to fully describe its own look via its own `.set_X(...)`
/// calls, not depend on ambient style inherited from wherever it happens to be
/// placed. A field that doesn't apply to a node's content type is simply inert,
/// same as `.set_background_color`/`.set_border_color` already being no-ops where
/// they don't apply.
#[derive(Clone, Default, PartialEq)]
pub struct Style {
    pub background_color: Option<Fill>,
    pub border_color: Option<Fill>,
    /// In pixels - universal, same as `border_color`. Unset falls back to `2.0` (the
    /// old hardcoded shader default), not `0.0` - so existing `.set_border_color(...)`
    /// callers that never set a width keep the border they already had.
    pub border_width: Option<f32>,
    /// Which sides actually draw a border - universal, same as `border_color`.
    /// Unset falls back to `BorderEdges::ALL` (every side) - see its own doc
    /// comment.
    pub border_edges: Option<BorderEdges>,
    /// Corner rounding radius, in pixels - universal, same as background/border
    /// (works on a container's own box or a label's own box, per
    /// `.set_corner_radius(...)`).
    pub corner_radius: Option<f32>,
    /// Text only.
    pub text_color: Option<Color>,
    /// Text only - re-shapes the label's buffer, see `Label::apply_style`.
    pub font_size: Option<f32>,
    /// Text only.
    pub align: Option<Align>,
    /// Image only.
    pub alpha: Option<f32>,
    /// Backdrop blur radius in pixels - CSS `backdrop-filter: blur()`, universal
    /// same as `background_color` itself. `0.0` (unset) is off, exactly like before
    /// this existed. See `UiNode::set_background_blur` for the full picture,
    /// including how this combines with `background_color`'s own alpha.
    pub background_blur: Option<f32>,
}

impl Style {
    /// Fields this doesn't set fall back to `fallback`'s - every field participates.
    /// Used for layering a hover override on top of a node's resting style (see
    /// `node_content_preparation`), where overriding a child's own background/border
    /// is exactly the point (e.g. highlighting a button on hover).
    fn or(&self, fallback: &Style) -> Style {
        Style {
            background_color: self.background_color.clone().or_else(|| fallback.background_color.clone()),
            border_color: self.border_color.clone().or_else(|| fallback.border_color.clone()),
            border_width: self.border_width.or(fallback.border_width),
            border_edges: self.border_edges.or(fallback.border_edges),
            corner_radius: self.corner_radius.or(fallback.corner_radius),
            text_color: self.text_color.or(fallback.text_color),
            font_size: self.font_size.or(fallback.font_size),
            align: self.align.or(fallback.align),
            alpha: self.alpha.or(fallback.alpha),
            background_blur: self.background_blur.or(fallback.background_blur),
        }
    }

    /// Fills in every field's hard default (opaque white text, transparent
    /// background, no rounding, `DEFAULT_FONT_SIZE`, fully opaque) - the concrete
    /// numbers `.set_transition(...)` actually interpolates between, since you can't
    /// lerp toward `None`. `align` isn't included - it's not meaningfully
    /// interpolable (there's no "halfway between Left and Center"), so it always
    /// snaps instantly, see `node_content_preparation`.
    // Mirrors the subset of UiNode's own style setters that are pure Style field
    // writes (no self.transform/font_system involvement, unlike UiNode::
    // set_font_size/set_padding) - lets .on_hover(...)/.on_press(...)/
    // UiNode::update_style take a closure over this same builder instead of a
    // `Style { field: Some(x), ..Default::default() }` literal, so a hover/press
    // override reads exactly like a node's own base-style chain.

    pub fn set_background_color(mut self, color: impl Into<Fill>) -> Self {
        self.background_color = Some(color.into());
        self
    }

    pub fn set_border_color(mut self, color: impl Into<Fill>) -> Self {
        self.border_color = Some(color.into());
        self
    }

    pub fn set_border_width(mut self, width: f32) -> Self {
        self.border_width = Some(width);
        self
    }

    pub fn set_border_edges(mut self, edges: BorderEdges) -> Self {
        self.border_edges = Some(edges);
        self
    }

    pub fn set_corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = Some(radius);
        self
    }

    pub fn set_text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    // Simpler than UiNode::set_font_size - just the field, no box remeasuring
    // (remeasuring on a hover/press change would be janky anyway; the initial
    // "grow to fit this font size" logic only makes sense for a node's resting
    // style, set once at build time).
    pub fn set_font_size(mut self, size: f32) -> Self {
        self.font_size = Some(size);
        self
    }

    pub fn set_align(mut self, align: Align) -> Self {
        self.align = Some(align);
        self
    }

    pub fn set_alpha(mut self, alpha: f32) -> Self {
        self.alpha = Some(alpha);
        self
    }

    pub fn set_background_blur(mut self, radius_px: f32) -> Self {
        self.background_blur = Some(radius_px);
        self
    }

    fn resolve_concrete(&self) -> ResolvedStyle {
        let background_color = self.background_color.clone().unwrap_or(Fill::Solid(Color::TRANSPARENT));
        ResolvedStyle {
            // Falls back to the background color, not a hardcoded transparent - the
            // shader (see ui_template.wgsl) always paints a border-width band along
            // the edge in border_color, so a hardcoded transparent default carves a
            // literal hairline of see-through out of every box that has a
            // background but never explicitly set its own border color - subtle on
            // a straight edge, very visible tracing a rounded corner.
            border_color: self.border_color.clone().unwrap_or_else(|| background_color.clone()),
            background_color,
            border_width: self.border_width.unwrap_or(2.0),
            corner_radius: self.corner_radius.unwrap_or(0.0),
            text_color: self.text_color.unwrap_or(Color::WHITE).into(),
            font_size: self.font_size.unwrap_or(DEFAULT_FONT_SIZE),
            alpha: self.alpha.unwrap_or(1.0),
            background_blur: self.background_blur.unwrap_or(0.0),
        }
    }
}

fn lerp_corners(from: [[f32; 4]; 4], to: [[f32; 4]; 4], t: f32) -> [[f32; 4]; 4] {
    std::array::from_fn(|i| lerp_rgba(from[i], to[i], t))
}

// Solid<->Solid lerps as a single color, same as always. Anything involving a
// gradient (on either side - two different gradients, or a gradient and a
// solid) falls back to lerping the 4 corner colors independently instead (see
// Fill::corner_colors/Fill::Corners) - there's no single obviously "correct"
// in-between *gradient* for two arbitrary stop lists (different counts,
// different positions), but 4 corners always exist for any Fill, so that's
// what actually animates smoothly frame to frame. This does mean a >2-stop
// gradient's exact per-stop subdivision (see Fill::axis_split) is only exact
// once a transition has fully settled onto it, not mid-transition - a
// deliberate tradeoff, not a bug: the alternative (snapping the shape instantly
// while only the color lerped) is exactly what looked wrong for the sidebar
// hover accent earlier, just for a background fill instead of a border.
fn lerp_fill(from: &Fill, to: &Fill, t: f32) -> Fill {
    match (from, to) {
        (Fill::Solid(a), Fill::Solid(b)) => Fill::Solid(Color::from(lerp_rgba((*a).into(), (*b).into(), t))),
        _ => Fill::Corners(lerp_corners(from.corner_colors(), to.corner_colors(), t)),
    }
}

/// Every animatable `Style` field, resolved to a concrete value (no `Option`s left)
/// - what `.set_transition(...)` actually interpolates frame to frame, see
/// `ResolvedStyle::lerp`/`node_content_preparation`. `text_color` is kept as
/// normalized `[f32; 4]` (not `glyphon::Color`) purely so it can share `lerp_rgba`
/// with a `Fill::Solid`'s own lerp instead of needing its own u8-channel lerp.
#[derive(Clone)]
struct ResolvedStyle {
    background_color: Fill,
    border_color: Fill,
    border_width: f32,
    corner_radius: f32,
    text_color: [f32; 4],
    font_size: f32,
    alpha: f32,
    background_blur: f32,
}

impl ResolvedStyle {
    fn lerp(&self, target: &ResolvedStyle, t: f32) -> ResolvedStyle {
        ResolvedStyle {
            background_color: lerp_fill(&self.background_color, &target.background_color, t),
            border_color: lerp_fill(&self.border_color, &target.border_color, t),
            border_width: lerp(self.border_width, target.border_width, t),
            corner_radius: lerp(self.corner_radius, target.corner_radius, t),
            text_color: lerp_rgba(self.text_color, target.text_color, t),
            font_size: lerp(self.font_size, target.font_size, t),
            alpha: lerp(self.alpha, target.alpha, t),
            background_blur: lerp(self.background_blur, target.background_blur, t),
        }
    }

    fn text_color(&self) -> GlyphonColor {
        GlyphonColor::rgba(
            (self.text_color[0] * 255.0) as u8,
            (self.text_color[1] * 255.0) as u8,
            (self.text_color[2] * 255.0) as u8,
            (self.text_color[3] * 255.0) as u8,
        )
    }
}

pub struct UiNode {
    pub(crate) transform: UiTransform,
    pub(crate) style: Style,
    pub(crate) content: UiNodeContent,
    // When false, this node - and everything under it, recursively - renders
    // nothing, is skipped entirely by its parent's layout (takes up no space, same
    // as CSS `display: none` rather than `visibility: hidden`), and can't be
    // hovered/clicked. See `.active(...)`/`set_active`/`node_content_preparation`.
    pub(crate) is_active: bool,
    // Inset between this node's own box edges and its content - for a Container,
    // between its edges and its children (see node_content_preparation); for
    // Text/Image, between its edges and the rendered text/image itself, growing
    // transform.width/height to make room (see apply_padding).
    pub(crate) padding: Padding,
    pub(crate) hover: Option<Style>,
    // Style overrides applied while the mouse is held down over this node - CSS's
    // `:active` (distinct from `:hover`, which alone doesn't imply the button is
    // being pressed). Layers on top of hover (see node_content_preparation) rather
    // than replacing it, so a press can override just e.g. border_color while
    // hover's background/text_color stay in effect underneath.
    pub(crate) press: Option<Style>,
    // Whether it takes input - see `set_enabled`. True by default.
    enabled: bool,
    // Style overrides applied while it's disabled (or an ancestor is) - set
    // by `.on_disabled(...)`, layered over everything else like press is.
    pub(crate) disabled_style: Option<Style>,
    // Set by `.set_enter(...)` - the style the first frame eases from (with a
    // transition) instead of snapping straight to the real one.
    enter: Option<Style>,
    // Set by `.set_transition(...)` - how long, in ms, style changes (hover in/out,
    // or a runtime change like set_alpha) take to visually settle instead of
    // applying instantly. `None` (the default) means instant, same as before this
    // existed.
    transition_ms: Option<f32>,
    // The style actually being rendered this frame - equals the resolved target
    // instantly when there's no transition_ms, otherwise eases toward it a little
    // more each frame (see node_content_preparation). `None` until the first frame
    // this node renders, at which point it snaps to the target once (nothing to
    // transition *from* yet) and stays `Some` from then on.
    current_style: Option<ResolvedStyle>,
    // Which edges a hover/press border is *currently* drawing along, held across
    // frames while it fades back out - `None` whenever there's no such fade in
    // progress (including a node that was never hovered at all - see below).
    // border_edges isn't part of ResolvedStyle (it's not a numeric value there's
    // any meaningful "halfway" for, see BorderEdges' own doc comment), but the
    // border's *color* still fades in/out smoothly via the ordinary transition
    // above (this codebase's transition model is an asymptotic ease that never
    // cleanly "finishes" - see set_transition's own doc comment), so snapping
    // edges straight to the resting value the instant a hover/press ends would
    // flash the wrong shape while that still-fading color is visible.
    //
    // Deliberately `Option`, not a bare `BorderEdges` defaulting to `ALL` - a
    // node whose *resting* style already has a visible border (e.g. a sidebar
    // tab styled as "selected" via a direct `.style.border_color` write, before
    // it's ever been hovered at all - see main_menu::ui::show_settings_tab) has
    // no hover-driven fade in progress on its very first frame, so there's
    // nothing to hold - reading the resting style directly is correct there,
    // and a bare-default field can't tell that case apart from "really is
    // fading out from BorderEdges::ALL", which showed up as the very first
    // selected sidebar tab flashing a full 4-side border before ever being
    // hovered. See node_content_preparation for how this is actually updated.
    border_edges_hold: Option<BorderEdges>,
    // Recomputed every frame in node_content_preparation from the current mouse
    // position - exposed read-only in case callers want to react to it too, not
    // wired up here beyond driving the hover style.
    pub(crate) is_hovered: bool,
    // Recomputed every frame alongside is_hovered - true for as long as the mouse
    // button stays down over this node (unlike is_clicked, which is only true the
    // one frame it goes down) - exposed read-only, drives the press style.
    pub(crate) is_pressed: bool,
    // Callback registered via `.on_click(...)` - fired after the drawing
    // pass worked out what was clicked (see `clicked_paths`/`App::
    // fire_ui_click_handlers`), since firing it needs the app and the scene,
    // which that pass doesn't have. Boxed since each node's closure has its
    // own capture, `FnMut` (not `FnOnce`) since it can fire many times over
    // the node's life.
    on_click: Option<ClickHandler>,
    // Recomputed every frame alongside is_hovered - true only on the exact frame the
    // click happened (see node_content_preparation), so take_click_handlers firing
    // every frame regardless still only calls on_click once per actual click.
    is_clicked: bool,
    // The mouse cursor shown while the mouse is over this node - set by
    // `.set_cursor(...)`. None: whatever's under it decides (the arrow if
    // nothing does). Not passed down - a child over it with its own wins.
    pub(crate) cursor: Option<CursorIcon>,
    // Set on a `widgets::text_input` box - what's typed in it, its caret and
    // focus. Updated every frame in node_content_preparation.
    text_input: Option<Box<TextInputState>>,
    // Set on a `widgets::toggle` - whether it's on. Its look follows it every
    // frame in node_content_preparation.
    toggle: Option<ToggleState>,
    // Set on a `widgets::dropdown` - its options and which is selected.
    dropdown: Option<DropdownState>,
    // Set by `.set_size(...)`/`.set_position(...)`, consumed by `resolve(...)` -
    // deferred rather than resolved immediately so a node can be built as a plain
    // value (no closure) before its parent's size is known; `resolve` walks the
    // tree top-down once the whole thing is assembled. `None` means that call was
    // never made - `resolve` then leaves whatever the constructor (`label`/`image`)
    // already set directly untouched.
    pending_size: Option<(SizeValue, SizeValue)>,
    pending_position: Option<(PositionValue, PositionValue)>,
    // What its own box (or image) is drawn with - a Ui shader (see
    // engine::rendering::shader_library). None: engine/ui. Not passed down -
    // each child draws with its own. See `set_material`.
    material: Option<Material>,
    // What changed since the UI last looked (see `take_changes`).
    changes: Changes,
}

/// What changed in a node, or in a whole tree, since the UI last looked -
/// set by the node's setters only when a value really changes (see
/// docs/ui.md).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    /// Its size, place, children, text, or whether it's shown.
    pub(crate) layout: bool,
    /// How it looks: colors, style, alpha, a widget's value.
    pub(crate) look: bool,
}

impl Changes {
    #[cfg_attr(not(test), allow(dead_code))] // read by the layer update, see docs/ui.md
    fn merge(&mut self, other: Changes) {
        self.layout |= other.layout;
        self.look |= other.look;
    }
}

fn point_in_rect(x: f32, y: f32, rect: &Rect) -> bool {
    x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
}

/// In the stacking flow. A child that called `.set_position(...)` is placed
/// on its own (see the container layout loop) and must not add to its
/// parent's size or push its siblings down.
fn in_flow(node: &UiNode) -> bool {
    node.is_active && node.pending_position.is_none()
}

impl UiNode {
    /// Fills in every field every constructor (`label`/`image`/`container`)
    /// needs identically, so they only have to state what's actually
    /// different about them (`transform`/`style`/`content`) instead of
    /// repeating this struct literal three times.
    fn base(transform: UiTransform, style: Style, content: UiNodeContent) -> Self {
        Self {
            transform,
            style,
            content,
            is_active: true,
            padding: Padding::default(),
            hover: None,
            press: None,
            enabled: true,
            disabled_style: None,
            transition_ms: None,
            enter: None,
            current_style: None,
            border_edges_hold: None,
            is_hovered: false,
            is_pressed: false,
            on_click: None,
            is_clicked: false,
            cursor: None,
            text_input: None,
            toggle: None,
            dropdown: None,
            pending_size: None,
            pending_position: None,
            material: None,
            changes: Changes::default(),
        }
    }

    pub(crate) fn mark_layout(&mut self) {
        self.changes.layout = true;
    }

    pub(crate) fn mark_look(&mut self) {
        self.changes.look = true;
    }

    /// What changed in this tree - this node, its content and everything
    /// under it - since the last call, which clears it.
    #[cfg_attr(not(test), allow(dead_code))] // read by the layer update, see docs/ui.md
    pub(crate) fn take_changes(&mut self) -> Changes {
        let mut changes = std::mem::take(&mut self.changes);
        match &mut self.content {
            UiNodeContent::Text(label) => changes.layout |= label.take_changed(),
            UiNodeContent::Image(image) => changes.look |= image.take_changed(),
            UiNodeContent::Container(container) => {
                changes.layout |= container.take_changed();
                for (_, child) in &mut container.children {
                    changes.merge(child.take_changes());
                }
            }
        }
        changes
    }

    /// Whether it's shown - see `set_active`.
    pub fn is_active(&self) -> bool {
        self.is_active
    }

    /// Whether the mouse is over it (only for a node with `.on_hover(...)`).
    pub fn is_hovered(&self) -> bool {
        self.is_hovered
    }

    /// Whether the left button is held down over it (only for a node with
    /// `.on_press(...)`).
    pub fn is_pressed(&self) -> bool {
        self.is_pressed
    }

    /// Where it was drawn last frame, in UI units.
    pub fn rect(&self) -> Rect {
        self.transform.rect
    }

    /// Its position (see `move_to`).
    pub fn position(&self) -> (f32, f32) {
        (self.transform.x, self.transform.y)
    }

    pub fn width(&self) -> f32 {
        self.transform.width
    }

    pub fn height(&self) -> f32 {
        self.transform.height
    }

    /// Its resting style - change it with `update_style`.
    pub fn style(&self) -> &Style {
        &self.style
    }

    /// Sets its width, in UI units.
    pub fn set_width(&mut self, width: f32) {
        if width != self.transform.width {
            self.transform.width = width;
            self.transform.apply_transformation();
            self.mark_layout();
        }
    }

    /// Sets its height, in UI units.
    pub fn set_height(&mut self, height: f32) {
        if height != self.transform.height {
            self.transform.height = height;
            self.transform.apply_transformation();
            self.mark_layout();
        }
    }

    /// Where its children sit, on a node that's already built - see
    /// `.set_child_anchor(...)`.
    pub fn anchor_children(&mut self, horizontal: Anchor, vertical: Anchor) {
        let anchor = ChildAnchor { horizontal, vertical };
        if anchor != self.transform.child_anchor {
            self.transform.child_anchor = anchor;
            self.mark_layout();
        }
    }

    pub fn as_label(&self) -> Option<&Label> {
        match &self.content {
            UiNodeContent::Text(label) => Some(label),
            _ => None,
        }
    }

    pub fn as_image(&self) -> Option<&ImageNode> {
        match &self.content {
            UiNodeContent::Image(image) => Some(image),
            _ => None,
        }
    }

    pub fn as_container(&self) -> Option<&Container> {
        match &self.content {
            UiNodeContent::Container(container) => Some(container),
            _ => None,
        }
    }

    pub fn as_label_mut(&mut self) -> Option<&mut Label> {
        match &mut self.content {
            UiNodeContent::Text(label) => Some(label),
            _ => None,
        }
    }

    pub fn as_image_mut(&mut self) -> Option<&mut ImageNode> {
        match &mut self.content {
            UiNodeContent::Image(image) => Some(image),
            _ => None,
        }
    }

    pub fn as_container_mut(&mut self) -> Option<&mut Container> {
        match &mut self.content {
            UiNodeContent::Container(container) => Some(container),
            _ => None,
        }
    }

    /// Fades this node's own content (text alpha or image tint alpha) - has no
    /// effect on containers, which don't have a single color of their own - for
    /// fading elements in/out (a menu's text, say). Text
    /// bakes the alpha straight into `style.text_color`'s alpha channel (keeping its
    /// RGB) since text has no separate alpha channel of its own to blend with;
    /// images use `style.alpha` directly, resolved at render time same as hover.
    pub fn set_alpha(&mut self, alpha: f32) {
        let before = self.style.clone();
        match &mut self.content {
            UiNodeContent::Text(_) => {
                let base = self.style.text_color.unwrap_or(Color::WHITE);
                self.style.text_color = Some(base.with_alpha(alpha));
            }
            UiNodeContent::Image(_) => self.style.alpha = Some(alpha.clamp(0.0, 1.0)),
            UiNodeContent::Container(_) => {}
        }
        if self.style != before {
            self.mark_look();
        }
    }

    /// Moves this node to an absolute screen position, recomputing its rect. Only
    /// meaningful for top-level nodes (children get repositioned by their parent
    /// container every frame anyway) - for sliding elements in.
    /// Named distinctly from `.set_position(...)` (the richer, deferred
    /// `PositionValue` builder) on purpose - this is an immediate, raw-pixel runtime
    /// mutator meant for a node you already have a `&mut` to (e.g. via
    /// `UiLayer::get_mut`), not a construction-time builder call.
    pub fn move_to(&mut self, x: f32, y: f32) {
        if (x, y) != (self.transform.x, self.transform.y) {
            self.transform.x = x;
            self.transform.y = y;
            self.transform.apply_transformation();
            self.mark_layout();
        }
    }

    /// Chainable wrapper over `move_to` for construction-time use, e.g.
    /// `UiNode::label(...).at(x, y).set_text_color(...)`.
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.move_to(x, y);
        self
    }

    /// Shows/hides this node (and, recursively, everything under it) - not rendered,
    /// not hovered/clicked, and skipped entirely by its parent's layout while
    /// inactive (see `node_content_preparation`). Resets `is_hovered`/the internal
    /// click flag when turning inactive, so a node deactivated mid-hover doesn't
    /// keep reporting stale state to anything reading `.is_hovered` directly.
    pub fn set_active(&mut self, active: bool) {
        if active != self.is_active {
            self.mark_layout();
        }
        self.is_active = active;
        if !active {
            self.is_hovered = false;
            self.is_pressed = false;
            self.is_clicked = false;
        }
    }

    /// Chainable wrapper over `set_active` for construction-time use, e.g.
    /// `UiNode::container().active(false)`.
    pub fn active(mut self, active: bool) -> Self {
        self.set_active(active);
        self
    }

    /// Lets this node take input, or not. Disabled, it - and everything
    /// under it - is still drawn and laid out, but isn't hovered, pressed or
    /// clicked (no `on_click`, so a toggle doesn't flip and a dropdown doesn't
    /// open), shows no hover cursor, and a text input in it stops being typed
    /// into. It's drawn with its `.on_disabled(...)` look, if it has one -
    /// every widget sets a faded one.
    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled != self.enabled {
            self.mark_look();
        }
        self.enabled = enabled;
        if !enabled {
            self.is_hovered = false;
            self.is_pressed = false;
            self.is_clicked = false;
        }
    }

    /// Chainable wrapper over `set_enabled`, e.g. `button(...).enabled(false)`.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.set_enabled(enabled);
        self
    }

    /// Whether this node itself takes input (see `set_enabled`) - a disabled
    /// ancestor disables it too, whatever this says.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// The style overrides it's drawn with while disabled (see `set_enabled`)
    /// - itself or an ancestor - layered over its look like `.on_press(...)`.
    /// Same closure shape and merging as `.on_hover(...)`.
    pub fn on_disabled(mut self, build: impl FnOnce(Style) -> Style) -> Self {
        let disabled = build(Style::default());
        self.disabled_style = Some(match self.disabled_style {
            Some(existing) => disabled.or(&existing),
            None => disabled,
        });
        self
    }

    /// A node's own box, inset by `padding` on every side - what the actual content
    /// (label text, an image) renders into, as opposed to `transform.rect` itself
    /// which is the *outer* box the background/border quad fills. Shared by the Text
    /// and Image branches of `node_content_preparation`. Takes `transform`/`padding`
    /// as plain parameters rather than being a `&self` method - the call sites need
    /// it while `self.content` is already mutably borrowed (via `match &mut
    /// self.content`), and a method call borrows all of `self` as far as the borrow
    /// checker is concerned, unlike reading two specific fields directly.
    fn inner_rect(transform: &UiTransform, padding: &Padding) -> Rect {
        Rect {
            top: transform.rect.top + padding.top,
            left: transform.rect.left + padding.left,
            bottom: transform.rect.bottom - padding.bottom,
            right: transform.rect.right - padding.right,
        }
    }

    /// Sizes every Fit container in this tree from its children, deepest
    /// first. The layout pass (`node_content_preparation`) sizes a container
    /// before laying out its children, so on its own it reads their sizes
    /// from the frame before - a freshly built tree (a modal just opened)
    /// would then grow into its size one nesting level per frame, sliding
    /// as it does when centered. Run on every top-level node right before
    /// it (see App::prepare_ui_content).
    pub(crate) fn measure_fit(&mut self) {
        if !self.is_active {
            return;
        }
        let UiNodeContent::Container(container) = &mut self.content else { return };
        for (_, child) in &mut container.children {
            child.measure_fit();
        }
        let flow: Vec<(f32, f32)> = container.children.iter()
            .filter(|(_, c)| in_flow(c))
            .map(|(_, c)| (c.transform.width, c.transform.height))
            .collect();
        let gaps = container.gap * (flow.len().saturating_sub(1) as f32);
        let sum_width = flow.iter().map(|(w, _)| w).sum::<f32>() + gaps;
        let sum_height = flow.iter().map(|(_, h)| h).sum::<f32>() + gaps;
        let max_width = flow.iter().map(|(w, _)| *w).fold(0.0f32, f32::max);
        let max_height = flow.iter().map(|(_, h)| *h).fold(0.0f32, f32::max);
        let (natural_width, natural_height) = match self.transform.direction {
            Orientation::Horizontal => (sum_width, max_height),
            Orientation::Vertical => (max_width, sum_height),
        };
        if self.transform.fit.horizontal {
            self.transform.width = natural_width + self.padding.left + self.padding.right;
        }
        if self.transform.fit.vertical {
            self.transform.height = natural_height + self.padding.top + self.padding.bottom;
        }
    }

    // ── Rendering ──

    /// `hit_testable` is false for everything behind a modal (see
    /// `Ui::always_on_top`/`App::prepare_ui_content`, the only caller that ever
    /// passes false) - a node processed with it false still renders and lays out
    /// completely normally, it just can't be hovered/pressed/clicked, so a modal
    /// visually sitting on top of the rest of the UI also actually blocks input
    /// to it, instead of every node hit-testing independently with no concept of
    /// what's occluding what.
    /// `clip_rect` is the tightest ancestor scroll-clip in effect for this node
    /// (`None` = unclipped) - set by an ancestor `Container` with
    /// `scrollable: true` to its own content rect, see `UiNode::set_scrollable`.
    /// Only ever tightens as it's passed down (see the Container branch below) -
    /// there's no support for a scrollable container nested inside another
    /// scrollable container narrowing this further via intersection, since
    /// nothing in this codebase does that yet.
    /// `ancestor_hover_text` is a color an ancestor asked every descendant to
    /// draw while that ancestor is hovered (its own `.on_hover` text color).
    /// `None` leaves each label on its own color.
    /// `ancestor_disabled`: an ancestor is disabled (see `set_enabled`) - so
    /// this node is too, whatever its own setting.
    pub fn node_content_preparation(&mut self, size: &Size, dpi_scale: f32, ui: &mut UiRendering, input: &Input, font_system: &mut FontSystem, text_cache: &mut SwashCache, delta_time: f32, hit_testable: bool, clip_rect: Option<&Rect>, ancestor_hover_text: Option<Color>, ancestor_disabled: bool) -> Vec<TextArea<'_>> {
        // Inactive nodes render nothing and can't be hovered/clicked - their
        // *parent's* layout loop is what skips giving them any space (this alone
        // wouldn't stop them occupying a stacking slot), see the Container branch
        // below.
        if !self.is_active {
            self.is_hovered = false;
            self.is_pressed = false;
            self.is_clicked = false;
            return Vec::new();
        }

        let mut text_areas: Vec<TextArea> = Vec::new();

        // Disabled (its own setting or an ancestor's - see set_enabled): no
        // hover, press, click or cursor, for it and everything under it - the
        // same as being under a modal - and drawn with its disabled look.
        let disabled = ancestor_disabled || !self.enabled;
        let hit_testable = hit_testable && !disabled;

        // A toggle (see widgets::toggle): its knob's side and its colors for
        // its value, before its style is read below.
        if let Some(toggle) = &self.toggle {
            toggle.sync(&mut self.transform.child_anchor.horizontal, &mut self.style.background_color, &mut self.content);
        }

        // Hover hit-test, redone fresh every frame from the live mouse position and
        // this node's already-resolved rect - naturally stays correct as the node
        // moves/resizes or the mouse moves, no caching/invalidation needed.
        // is_clicked piggybacks on the same hit-test - is_action_just_pressed is
        // itself already edge-triggered (true for exactly the one frame the button
        // goes down), so this only needs "was the mouse over this node this frame",
        // not any click-specific state of its own. Forced false when !hit_testable,
        // regardless of actual mouse position - see this fn's own doc comment.
        // Also forced false outside clip_rect (when Some) - otherwise a node
        // scrolled out of a scrollable ancestor's visible area, but still
        // numerically overlapping the cursor, could phantom-hover/click even
        // though it isn't actually being drawn there (see clip_rect's own doc
        // comment on this fn).
        // In UI units, like every rect here (see Ui::scale_factor).
        let (mouse_x, mouse_y) = ui.mouse(input);
        let mouse_over = hit_testable
            && point_in_rect(mouse_x, mouse_y, &self.transform.rect)
            && clip_rect.map_or(true, |clip| point_in_rect(mouse_x, mouse_y, clip));
        self.is_hovered = self.hover.is_some() && mouse_over;
        // The left mouse button itself, not a game action - the UI works
        // whatever bindings the game loads.
        self.is_pressed = self.press.is_some() && mouse_over && input.mouse_left_button_down();

        // Hover's Some(...) fields win over the resting style, its None fields fall
        // back to it - built fresh every frame (not written back into self.style),
        // so un-hovering next frame just goes back to reading the untouched resting
        // style, no restore/undo bookkeeping needed. Press then layers the same way
        // on top of THAT (not the resting style directly) - a press implies the
        // mouse is also hovering, so whatever hover changed stays in effect unless
        // press explicitly overrides that same field too.
        let hover_applied = if self.is_hovered {
            self.hover.as_ref().unwrap().or(&self.style)
        } else {
            self.style.clone()
        };
        let effective_style = if self.is_pressed {
            self.press.as_ref().unwrap().or(&hover_applied)
        } else {
            hover_applied
        };
        let effective_style = match &self.disabled_style {
            Some(disabled_style) if disabled => disabled_style.or(&effective_style),
            _ => effective_style,
        };
        self.is_clicked = mouse_over && input.mouse_left_button_just_pressed();
        // Parents run before their children and always_on_top nodes last, so
        // the last node to write here is the one drawn on top.
        if mouse_over && self.cursor.is_some() {
            ui.hover_cursor = self.cursor;
        }

        // A dropdown (see widgets::dropdown): its selected option shown, and
        // where it is, for its list to open at.
        if let Some(dropdown) = &self.dropdown {
            dropdown.sync(&mut self.content, font_system, &self.transform.rect);
        }

        // A text input (see widgets::text_input): focus and typing, then its
        // text and caret into its children, and its focus look over its style.
        let effective_style = match self.text_input.as_deref_mut() {
            Some(text_input) => {
                // Disabled while being typed into - it stops there.
                if disabled {
                    text_input.focused = false;
                }
                let text_left = self.transform.rect.left + self.padding.left;
                let text_room = self.transform.width - self.padding.left - self.padding.right;
                text_input.update(&mut self.content, font_system, input, self.is_clicked, delta_time, mouse_x - text_left, text_room);
                if text_input.focused {
                    ui.text_input_focused = true;
                    text_input.focus.or(&effective_style)
                } else {
                    effective_style
                }
            }
            None => effective_style,
        };

        // The target this frame's animatable fields are heading toward (or already
        // at, with no .set_transition(...) set) - see ResolvedStyle/UiNode.current_style.
        let target = effective_style.resolve_concrete();
        // The first frame (nothing drawn yet) starts from the enter style, if
        // there is one - see `set_enter`.
        let previous = self.current_style.take()
            .or_else(|| self.enter.as_ref().map(|enter| enter.or(&effective_style).resolve_concrete()));
        let current = match (previous, self.transition_ms) {
            (Some(current), Some(ms)) if ms > 0.0 => {
                let t = (delta_time / (ms / 1000.0)).min(1.0);
                current.lerp(&target, t)
            }
            _ => target,
        };
        self.current_style = Some(current.clone());

        // border_edges isn't part of ResolvedStyle/ever lerped (there's no
        // meaningful halfway point between e.g. BorderEdges::LEFT and
        // BorderEdges::ALL) - while actively hovered/pressed, it just snaps
        // straight to whatever this frame's effective style says (and records
        // that in border_edges_hold, in case hover ends before the color has
        // caught up). The instant a hover/press ENDS, effective_style reverts to
        // the resting style immediately, while the border's own *color* is
        // still smoothly fading out over the transition above - snapping edges
        // too would flash the resting shape for a color that's still visibly
        // present, so this keeps reusing the held edges for as long as the
        // border still has meaningful alpha. But that hold only ever applies to
        // an actual hover/press fade-out (border_edges_hold is `None` otherwise,
        // including a node that's never been hovered at all) - a resting style
        // whose border is already visible on its own (e.g. a sidebar tab styled
        // as "selected" via a direct .style.border_color write - see
        // main_menu::ui::show_settings_tab) isn't fading out from anything, so
        // it just reads its own resting edges directly, same as if it had
        // already fully settled.
        let border_edges = if self.is_hovered || self.is_pressed {
            let edges = effective_style.border_edges.unwrap_or_default();
            self.border_edges_hold = Some(edges);
            edges
        } else if let Some(held) = self.border_edges_hold {
            if current.border_color.corner_colors()[0][3] > 0.01 {
                held
            } else {
                self.border_edges_hold = None;
                effective_style.border_edges.unwrap_or_default()
            }
        } else {
            effective_style.border_edges.unwrap_or_default()
        };

        // .clone() (not moved) - current.text_color()/font_size/alpha are still
        // read further down, in each UiNodeContent branch below, and a method call
        // like .text_color() needs the whole struct intact, not just its own field.
        let mut effective_visibility = Visibility::new(current.background_color.clone(), current.border_color.clone(), current.corner_radius, current.border_width, border_edges, current.background_blur);
        if current.background_blur > 0.0 {
            ui.uses_blur = true;
        }
        // A triangle (negative corner radius) takes its hover color from the
        // square around it, which passes that color down as text color.
        if current.corner_radius < 0.0 {
            if let Some(color) = ancestor_hover_text {
                effective_visibility.background_color = Fill::Solid(color);
                effective_visibility.border_color = Fill::Solid(color);
            }
        }

        match &mut self.content {
            UiNodeContent::Text(label) => {
                // Background/border quad still fills the whole (already padding-grown,
                // see apply_padding) box - only the text itself renders inset within it.
                let (vertices_slice, indice_slice) = Self::compute_quad(&self.transform, &effective_visibility, size, dpi_scale, ui.num_vertices, Self::clip_rect_array(clip_rect));
                let inner_rect = Self::inner_rect(&self.transform, &self.padding);
                label.buffer.set_size(font_system, Some(inner_rect.right - inner_rect.left), Some(inner_rect.bottom - inner_rect.top));
                // align isn't part of ResolvedStyle/current - not meaningfully
                // interpolable, so it always uses this frame's target directly.
                label.apply_style(font_system, current.font_size, effective_style.align.unwrap_or(Align::Left));

                let text_color = ancestor_hover_text.map(GlyphonColor::from).unwrap_or_else(|| current.text_color());
                ui.use_material(self.material.as_ref());
                ui.vertices.extend_from_slice(&vertices_slice);
                ui.indices.extend_from_slice(&indice_slice);
                ui.num_vertices += vertices_slice.len() as u16;
                ui.num_indices += indice_slice.len() as u32;
                text_areas.push(label.text_area(&inner_rect, dpi_scale, text_color, clip_rect));
            },
            UiNodeContent::Container(container) => {
                let auto_width = self.transform.width == 0.0 || self.transform.fit.horizontal;
                let auto_height = self.transform.height == 0.0 || self.transform.fit.vertical;
                // Inactive children are skipped everywhere below - not measured for
                // Fit-sizing, not counted for gaps, not given a slot in the stacking
                // cursor, and never have node_content_preparation called on them (so
                // they render nothing) - same as CSS `display: none`, not
                // `visibility: hidden` (which would still reserve their space).
                // Positioned children stay out of this count: they paint over
                // the flow, they don't reserve a slot or a gap in it.
                let flow_count = container.children.iter().filter(|(_, c)| in_flow(c)).count();

                // Fit/auto-size width: measure children first, then grow from
                // whichever edge self_anchor didn't pin - an End/Center-anchored axis
                // resolved (see resolve_position) against a 0.0 placeholder size, so
                // growing right from rect.left unconditionally would grow away from
                // the corner the node was actually anchored to.
                if auto_width {
                    // Same Vertical/Horizontal split as auto_height below (sum
                    // along the main axis, max along the cross axis) - children
                    // stack along width for Horizontal, so that's the sum here;
                    // for Vertical they're side by side only in the sense that
                    // each sits at its own cross-axis offset, so the widest one
                    // determines the container's width.
                    let natural_width: f32 = match self.transform.direction {
                        Orientation::Horizontal => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.width).sum::<f32>()
                            + container.gap * (flow_count.saturating_sub(1) as f32),
                        Orientation::Vertical => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.width).fold(0.0f32, |a, b| a.max(b)),
                    };
                    let new_width = natural_width + self.padding.left + self.padding.right;
                    self.transform.width = new_width;
                    match self.transform.self_anchor.horizontal {
                        Anchor::End => self.transform.rect.left = self.transform.rect.right - new_width,
                        Anchor::Center => {
                            let center_x = (self.transform.rect.left + self.transform.rect.right) / 2.0;
                            self.transform.rect.left = center_x - new_width / 2.0;
                            self.transform.rect.right = center_x + new_width / 2.0;
                        }
                        Anchor::Start => self.transform.rect.right = self.transform.rect.left + new_width,
                    }
                }

                // Same idea for an End/Center-anchored height, but it has to happen
                // before children are laid out below (unlike the Start case further
                // down, which sizes from where children actually ended up after
                // layout) - otherwise children would be positioned relative to a
                // rect.top that's about to move, leaving them visually detached from
                // their own container's background this frame.
                if auto_height && self.transform.self_anchor.vertical != Anchor::Start {
                    let direction = &self.transform.direction;
                    let natural_height: f32 = match direction {
                        Orientation::Vertical => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.height).sum::<f32>()
                            + container.gap * (flow_count.saturating_sub(1) as f32),
                        Orientation::Horizontal => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.height).fold(0.0f32, |a, b| a.max(b)),
                    };
                    let new_height = natural_height + self.padding.top + self.padding.bottom;
                    self.transform.height = new_height;
                    match self.transform.self_anchor.vertical {
                        Anchor::End => self.transform.rect.top = self.transform.rect.bottom - new_height,
                        Anchor::Center => {
                            let center_y = (self.transform.rect.top + self.transform.rect.bottom) / 2.0;
                            self.transform.rect.top = center_y - new_height / 2.0;
                            self.transform.rect.bottom = center_y + new_height / 2.0;
                        }
                        Anchor::Start => unreachable!(),
                    }
                }

                // Render container background - clipped by whatever ancestor clip
                // this node itself received (not the clip it's about to establish
                // for its own children below - this is its own box, not theirs).
                let (vertices_slice, indice_slice) = Self::compute_quad(&self.transform, &effective_visibility, size, dpi_scale, ui.num_vertices, Self::clip_rect_array(clip_rect));
                ui.use_material(self.material.as_ref());
                let (cv, ci) = container.ui_node_data_creation(size, &mut ui.vertices, &vertices_slice, &mut ui.indices, &indice_slice);
                ui.num_vertices += cv;
                ui.num_indices += ci;

                // Layout children
                let parent_rect = &self.transform.rect.clone();
                let direction = &self.transform.direction.clone();
                let child_anchor = &self.transform.child_anchor.clone();
                let padding = self.padding;
                let gap = container.gap;

                let content_left = parent_rect.left + padding.left;
                let content_top = parent_rect.top + padding.top;
                let content_right = parent_rect.right - padding.right;
                let content_bottom = parent_rect.bottom - padding.bottom;
                let content_w = content_right - content_left;
                let content_h = content_bottom - content_top;

                // Grow children (see SizeValue::Grow) split whatever main-axis space
                // is left after every other active child's own size and the gaps
                // between ALL active children are subtracted - same idea as CSS
                // flexbox's flex-grow: 1. Has to run before total_children_main
                // below, since that needs every active child's real main-axis size,
                // Grow children included.
                let is_grow = |c: &UiNode| match direction {
                    Orientation::Vertical => c.transform.grow.vertical,
                    Orientation::Horizontal => c.transform.grow.horizontal,
                };
                let grow_count = container.children.iter().filter(|(_, c)| in_flow(c) && is_grow(c)).count();
                if grow_count > 0 {
                    let fixed_main: f32 = container.children.iter()
                        .filter(|(_, c)| in_flow(c) && !is_grow(c))
                        .map(|(_, c)| match direction {
                            Orientation::Vertical => c.transform.height,
                            Orientation::Horizontal => c.transform.width,
                        })
                        .sum();
                    let content_main = match direction {
                        Orientation::Vertical => content_h,
                        Orientation::Horizontal => content_w,
                    };
                    let available = (content_main - fixed_main - gap * (flow_count.saturating_sub(1) as f32)).max(0.0);
                    let grow_size = available / grow_count as f32;
                    for (_, child) in &mut container.children {
                        if child.is_active && is_grow(child) {
                            match direction {
                                Orientation::Vertical => child.transform.height = grow_size,
                                Orientation::Horizontal => child.transform.width = grow_size,
                            }
                            child.transform.apply_transformation();
                        }
                    }
                }

                // A scrollable that overflows draws its scrollbar at the right of
                // its content area (see below) - its children get the area left of
                // the bar, so nothing sits behind it. Heights are final by now
                // (main-axis Grow above), so whether it overflows is known before
                // any child is stretched or placed across.
                const SCROLLBAR_GAP: f32 = 4.0;
                let overflows = container.scrollable
                    && matches!(direction, Orientation::Vertical)
                    && container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.height).sum::<f32>()
                        + gap * (flow_count.saturating_sub(1) as f32) > content_h;
                let bar_room = if overflows { container.scrollbar.width + SCROLLBAR_GAP } else { 0.0 };
                let child_right = (content_right - bar_room).max(content_left);
                let child_w = child_right - content_left;
                let child_rect = Rect { top: content_top, left: content_left, bottom: content_bottom, right: child_right };

                // Cross-axis Grow ("stretch to fill the container's other axis" -
                // CSS flexbox's align-items: stretch equivalent) - unlike main-axis
                // Grow above, this used to only be resolved once, at build time
                // (see resolve_size's Grow case), against whatever the parent's size
                // happened to be then. If the parent is itself Grow/Fit-sized on ITS
                // own parent's main axis, its real size isn't final until that
                // ancestor's own per-frame pre-pass runs - so a cross-axis Grow
                // child resolved once against the parent's earlier, too-generous
                // estimate could end up wider/taller than the parent actually
                // settles to. Reapplying it here, every frame, against this
                // container's real current content_w/content_h keeps it correct
                // regardless of how ancestors resize.
                for (_, child) in &mut container.children {
                    if !in_flow(child) {
                        continue;
                    }
                    match direction {
                        Orientation::Vertical if child.transform.grow.horizontal => {
                            child.transform.width = child_w;
                            child.transform.apply_transformation();
                        }
                        Orientation::Horizontal if child.transform.grow.vertical => {
                            child.transform.height = content_h;
                            child.transform.apply_transformation();
                        }
                        _ => {}
                    }
                }

                // Calculate total children size for centering/end alignment on main axis
                let total_children_main: f32 = container.children.iter()
                    .filter(|(_, c)| in_flow(c))
                    .map(|(_, c)| match direction {
                        Orientation::Vertical => c.transform.height,
                        Orientation::Horizontal => c.transform.width,
                    })
                    .sum::<f32>() + gap * (flow_count.saturating_sub(1) as f32);

                // Scroll (see UiNode::set_scrollable) - Vertical orientation only.
                // max_scroll is how much of total_children_main doesn't fit in
                // content_h; scroll_target is nudged by wheel input while this
                // container itself is hovered (mouse_over, computed once up top -
                // already respects hit_testable/the incoming clip_rect, no need to
                // hit-test again here), then clamped every frame regardless (so
                // content shrinking, e.g. a binding deleted, can't leave it stuck
                // scrolled past the new end). scroll_offset is the actual, lerped
                // value children are laid out against below - same per-frame
                // exponential ease-out as Style transitions (see ResolvedStyle::lerp/
                // this fn's own `t = delta_time / (ms/1000.0)` above), just applied
                // to a plain f32 instead of a whole style.
                const SCROLL_SPEED: f32 = 60.0;
                const SCROLL_SMOOTH_MS: f32 = 150.0;
                let scrollable = container.scrollable;
                let max_scroll = if scrollable && matches!(direction, Orientation::Vertical) {
                    let max_scroll = (total_children_main - content_h).max(0.0);
                    if mouse_over {
                        container.scroll_target -= input.mouse_scroll_y() * SCROLL_SPEED;
                    }
                    container.scroll_target = container.scroll_target.clamp(0.0, max_scroll);
                    let t = (delta_time / (SCROLL_SMOOTH_MS / 1000.0)).min(1.0);
                    container.scroll_offset = lerp(container.scroll_offset, container.scroll_target, t);
                    max_scroll
                } else {
                    0.0
                };
                // Captured now (rather than read again after the children loop
                // below) since that loop's per-child node_content_preparation
                // calls return TextAreas borrowing from inside container.children
                // (see the two-pass take/restore comment in App::prepare_ui_content
                // for the same underlying reason) - those borrows stay alive in
                // `text_areas` for the rest of this match arm, which blocks any
                // further borrow of `container` as a whole (e.g. a method call
                // needing `&self`) afterward, even a read-only one. Plain field
                // reads captured into locals before that point aren't affected.
                let scroll_offset = container.scroll_offset;
                let scrollbar = container.scrollbar;
                // Scrollable containers clip their children to their own content
                // rect (replacing whatever clip this node itself received, not
                // intersecting it - see this fn's own doc comment on clip_rect for
                // why that's fine here); a plain container just passes its own
                // incoming clip straight through, so clipping still reaches deeply
                // nested descendants (e.g. a scrollable list's rows' own nested
                // chip buttons) transparently through non-scrollable wrappers.
                let child_clip_rect: Option<&Rect> = if scrollable || container.clip_children { Some(&child_rect) } else { clip_rect };

                // Cross-axis natural height for a Horizontal container's auto-height
                // Start case below - computed here (before the mutable child loop
                // borrows container.children) since that loop's borrow otherwise
                // outlives this function's return, see the E0502 this avoided.
                let horizontal_cross_natural_height: f32 = container.children.iter()
                    .filter(|(_, c)| in_flow(c))
                    .map(|(_, c)| c.transform.height)
                    .fold(0.0f32, |a, b| a.max(b));

                // Starting cursor on main axis based on child_anchor
                let mut cursor = match direction {
                    Orientation::Vertical => match child_anchor.vertical {
                        Anchor::Start => content_top,
                        Anchor::Center => content_top + (content_h - total_children_main) / 2.0,
                        Anchor::End => content_bottom - total_children_main,
                    },
                    Orientation::Horizontal => match child_anchor.horizontal {
                        Anchor::Start => content_left,
                        Anchor::Center => content_left + (content_w - total_children_main) / 2.0,
                        Anchor::End => content_right - total_children_main,
                    },
                };

                let mut end_extent = cursor;
                // A hovered container can ask every label under it to draw in
                // its hover text color, so one row lights up as a whole. A
                // container that has its own hover text color keeps that for
                // the moment it is actually hovered, and does not pass a
                // parent's color through while it is resting - the arrow
                // square uses this so the row's white doesn't recolor the
                // triangle until the square itself is hovered.
                let child_hover_text = if self.is_hovered {
                    self.hover.as_ref().and_then(|style| style.text_color).or(ancestor_hover_text)
                } else if self.hover.as_ref().and_then(|style| style.text_color).is_some() {
                    None
                } else {
                    ancestor_hover_text
                };

                for (_id, child) in &mut container.children {
                    if !child.is_active {
                        // Never call node_content_preparation on it either - it
                        // renders nothing and takes no space, see the is_active
                        // check at the top of this function.
                        continue;
                    }

                    if let Some((x, y)) = child.pending_position {
                        // This child called its own .set_position(...) - CSS
                        // position:absolute, roughly: it opts out of the
                        // cursor/child_anchor flow-stacking below entirely and
                        // re-resolves its own Start/Center/End-plus-offset position
                        // (see UiTransform::resolve_position_in_rect) against this
                        // container's current content rect every frame instead - a
                        // Fit-sized self-positioned child's real width/height isn't
                        // known until its own layout pass runs below, so (like every
                        // other per-frame measurement in this function) this has to
                        // be recomputed fresh each frame, not resolved once.
                        // Out of the stacking flow entirely (`in_flow`): no cursor
                        // slot, no gap, and not counted in the parent's Fit size,
                        // so it can hang over later siblings. Put it after those
                        // siblings in the child list so it paints on top of them.
                        child.transform.resolve_position_in_rect(x, y, &child_rect);
                    } else {
                        // Position on main axis
                        match direction {
                            Orientation::Vertical => {
                                // scroll_offset is 0.0 unless this container is
                                // scrollable (see above) - unconditionally
                                // subtracting it is a no-op for every other
                                // Vertical container.
                                child.transform.y = cursor - container.scroll_offset;
                                cursor += child.transform.height + gap;
                                end_extent = child.transform.y + child.transform.height;

                                // Cross-axis alignment
                                child.transform.x = match child_anchor.horizontal {
                                    Anchor::Start => content_left,
                                    Anchor::Center => content_left + (child_w - child.transform.width) / 2.0,
                                    Anchor::End => child_right - child.transform.width,
                                };
                            }
                            Orientation::Horizontal => {
                                child.transform.x = cursor;
                                cursor += child.transform.width + gap;
                                end_extent = child.transform.x + child.transform.width;

                                // Cross-axis alignment
                                child.transform.y = match child_anchor.vertical {
                                    Anchor::Start => content_top,
                                    Anchor::Center => content_top + (content_h - child.transform.height) / 2.0,
                                    Anchor::End => content_bottom - child.transform.height,
                                };
                            }
                        }

                        child.transform.apply_transformation();
                    }

                    let child_text_areas = child.node_content_preparation(size, dpi_scale, ui, input, font_system, text_cache, delta_time, hit_testable, child_clip_rect, child_hover_text, disabled);
                    text_areas.extend(child_text_areas);
                }

                // Scrollbar - a track + a proportionally-sized/positioned thumb,
                // built as two more plain quads directly (not real child UiNodes -
                // this is a passive position indicator, not draggable, so no
                // hit-testing/click complexity needed). Unclipped (NO_CLIP) -
                // chrome, always fully visible, not part of the scrolled content.
                // Appends straight into ui.vertices/ui.indices (not via
                // container.ui_node_data_creation, despite it doing the exact same
                // two lines - calling anything needing `&container` as a whole
                // here conflicts with the TextArea borrows the children loop just
                // above left alive in `text_areas`, see scroll_offset's own
                // comment) - and reads scrollable/scroll_offset/max_scroll, all
                // already captured as plain locals before that loop ran, not from
                // `container` directly, for the same reason.
                if scrollable && max_scroll > 0.0 {
                    ui.use_material(None);
                    let bar_width = scrollbar.width;
                    let bar_left = content_right - bar_width;

                    let track_transform = UiTransform::new(bar_left, content_top, content_h, bar_width);
                    let track_visibility = Visibility::new(Fill::Solid(scrollbar.track), Fill::Solid(Color::TRANSPARENT), bar_width / 2.0, 0.0, BorderEdges::ALL, 0.0);
                    let (track_v, track_i) = Self::compute_quad(&track_transform, &track_visibility, size, dpi_scale, ui.num_vertices, Self::NO_CLIP);
                    ui.num_vertices += track_v.len() as u16;
                    ui.num_indices += track_i.len() as u32;
                    ui.vertices.extend(track_v);
                    ui.indices.extend(track_i);

                    // Proportional to the visible fraction of the full content,
                    // floored so it's never a barely-visible sliver when content is
                    // much taller than the viewport.
                    let thumb_height = (content_h * content_h / total_children_main).max(24.0).min(content_h);
                    let thumb_top = content_top + (content_h - thumb_height) * (scroll_offset / max_scroll);
                    let thumb_transform = UiTransform::new(bar_left, thumb_top, thumb_height, bar_width);
                    let thumb_visibility = Visibility::new(Fill::Solid(scrollbar.thumb), Fill::Solid(Color::TRANSPARENT), bar_width / 2.0, 0.0, BorderEdges::ALL, 0.0);
                    let (thumb_v, thumb_i) = Self::compute_quad(&thumb_transform, &thumb_visibility, size, dpi_scale, ui.num_vertices, Self::NO_CLIP);
                    ui.num_vertices += thumb_v.len() as u16;
                    ui.num_indices += thumb_i.len() as u32;
                    ui.vertices.extend(thumb_v);
                    ui.indices.extend(thumb_i);
                }

                // Auto-height for the Start case (grows down from a fixed top, using
                // where children actually ended up post-layout) - End/Center already
                // handled above, before children were positioned. end_extent tracks
                // the main-axis cursor, which only doubles as "total height" when the
                // main axis IS height (Vertical) - for Horizontal it's the stacked
                // *width*, so the cross-axis height still has to come from the
                // children's own heights directly (max, same as auto_width's
                // Horizontal->sum/Vertical->max split above, mirrored here).
                if auto_height && self.transform.self_anchor.vertical == Anchor::Start {
                    let target_bottom = match direction {
                        Orientation::Vertical => end_extent + padding.bottom,
                        Orientation::Horizontal => content_top + horizontal_cross_natural_height + padding.bottom,
                    };
                    self.transform.rect.bottom = target_bottom;
                    self.transform.height = self.transform.rect.bottom - self.transform.rect.top;
                }
            },
            UiNodeContent::Image(image) => {
                // Queued by path (not drawn here) - Ui batches every node sharing the
                // same image into one draw call, see prepare_ui_content/render_ui_pass.
                // The image itself renders inset within the (already padding-grown,
                // see apply_padding) box - same treatment as Text, though there's no
                // background quad behind an Image node today to show through the gap.
                let inner_rect = Self::inner_rect(&self.transform, &self.padding);
                let vertices = Self::compute_image_vertices(&inner_rect, size, current.alpha, image.quarter_turns);
                let material = ui.material_key(self.material.as_ref());
                ui.image_quads.entry((material, image.path.clone())).or_default().extend_from_slice(&vertices);
            },
        }

        text_areas
    }

    /// Debug-only: draws an outline (transparent fill, opaque border - reuses the
    /// same border rendering every node's own border color already gets, see
    /// ui_template.wgsl) at this node's resolved `rect`, recursing into children.
    /// Call after `node_content_preparation` has already run this frame (needs
    /// `self.transform.rect` to be current) - see `App::prepare_ui_content`, gated
    /// behind `Ui::debug_bounds` (no key any more).
    pub fn debug_bounds_preparation(&self, size: &Size, dpi_scale: f32, ui: &mut UiRendering) {
        if !self.is_active {
            return;
        }
        let outline = Visibility::new(Fill::Solid(Color::TRANSPARENT), Fill::Solid(Color::Rgb(255, 0, 0)), 0.0, 2.0, BorderEdges::ALL, 0.0);
        // Deliberately unclipped, even for a node inside a scrollable container -
        // a debug overlay showing exactly where every node's real rect is,
        // including whatever's currently scrolled out of view, is more useful for
        // debugging than a clipped one would be.
        let (vertices_slice, indice_slice) = Self::compute_quad(&self.transform, &outline, size, dpi_scale, ui.num_vertices, Self::NO_CLIP);

        ui.use_material(None);
        ui.num_vertices += vertices_slice.len() as u16;
        ui.num_indices += indice_slice.len() as u32;
        ui.vertices.extend_from_slice(&vertices_slice);
        ui.indices.extend_from_slice(&indice_slice);

        if let UiNodeContent::Container(container) = &self.content {
            for (_, child) in &container.children {
                child.debug_bounds_preparation(size, dpi_scale, ui);
            }
        }
    }

    /// The paths (see `find_mut`) of every node in this tree clicked this
    /// frame that has an `.on_click(...)` - parents before their children, in
    /// drawing order, so the last one is the one drawn on top. `path` is this
    /// node's own; each child's is it plus `/id` ("" for a tree's root, whose
    /// children are then just "id").
    pub(crate) fn clicked_paths(&self, path: &str, out: &mut Vec<String>) {
        if !self.is_active {
            return;
        }
        if self.is_clicked && self.on_click.is_some() {
            out.push(path.to_owned());
        }
        if let UiNodeContent::Container(container) = &self.content {
            for (id, child) in &container.children {
                let child_path = if path.is_empty() { id.clone() } else { format!("{path}/{id}") };
                child.clicked_paths(&child_path, out);
            }
        }
    }

    /// Every dropdown in this tree with an option picked from its list since
    /// it was last asked: its path (see `clicked_paths`), the option, and its
    /// `on_select` - see `App::fire_ui_click_handlers`.
    pub(crate) fn picked_dropdowns(&self, path: &str, out: &mut Vec<(String, usize, crate::ui::widgets::dropdown::OnSelect)>) {
        if let Some((index, on_select)) = self.dropdown.as_ref().and_then(|dropdown| dropdown.take_picked()) {
            out.push((path.to_owned(), index, on_select));
        }
        if let UiNodeContent::Container(container) = &self.content {
            for (id, child) in &container.children {
                let child_path = if path.is_empty() { id.clone() } else { format!("{path}/{id}") };
                child.picked_dropdowns(&child_path, out);
            }
        }
    }

    /// Takes its `.on_click(...)` out, to be run - see `App::fire_ui_click_handlers`.
    pub(crate) fn take_click_handler(&mut self) -> Option<ClickHandler> {
        self.on_click.take()
    }

    /// Puts an `.on_click(...)` taken by `take_click_handler` back, so later
    /// clicks keep working - unless the handler gave the node a new one.
    pub(crate) fn restore_click_handler(&mut self, on_click: ClickHandler) {
        if self.on_click.is_none() {
            self.on_click = Some(on_click);
        }
    }

    /// The node at `path` in this tree - "" is this one, "panel/title" its
    /// child "panel"'s child "title". None if there's no such node.
    pub fn find(&self, path: &str) -> Option<&UiNode> {
        if path.is_empty() {
            return Some(self);
        }
        let (key, rest) = path.split_once('/').unwrap_or((path, ""));
        let UiNodeContent::Container(container) = &self.content else { return None };
        let (_, child) = container.children.iter().find(|(id, _)| id == key)?;
        child.find(rest)
    }

    /// The node at `path` in this tree, to change - see `find`.
    pub fn find_mut(&mut self, path: &str) -> Option<&mut UiNode> {
        if path.is_empty() {
            return Some(self);
        }
        let (key, rest) = path.split_once('/').unwrap_or((path, ""));
        let UiNodeContent::Container(container) = &mut self.content else { return None };
        let (_, child) = container.children.iter_mut().find(|(id, _)| id == key)?;
        child.find_mut(rest)
    }

    /// Every image path this tree draws - for the scene's loading to load
    /// them with its other assets.
    pub(crate) fn collect_image_paths(&self, paths: &mut Vec<String>) {
        match &self.content {
            UiNodeContent::Image(image) => paths.push(image.path.clone()),
            UiNodeContent::Container(container) => {
                for (_, child) in &container.children {
                    child.collect_image_paths(paths);
                }
            }
            UiNodeContent::Text(_) => {}
        }
    }

    // ── Vertex/Index helpers ──

    fn compute_image_vertices(rect: &Rect, screen_size: &Size, alpha: f32, quarter_turns: u8) -> [ImageVertex; 4] {
        let top = 1.0 - (rect.top / (screen_size.height as f32 / 2.0));
        let left = (rect.left / (screen_size.width as f32 / 2.0)) - 1.0;
        let bottom = 1.0 - (rect.bottom / (screen_size.height as f32 / 2.0));
        let right = (rect.right / (screen_size.width as f32 / 2.0)) - 1.0;

        // Texture corners in the same TL, BL, BR, TR order as the quad's own
        // corners below. Rotating the image one quarter turn clockwise means
        // each screen corner shows the texture corner one step further round
        // (screen TL shows texture BL, ...), hence the offset index.
        const CORNER_UVS: [[f32; 2]; 4] = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        let uv = |corner: usize| CORNER_UVS[(corner + quarter_turns as usize) % 4];

        [
            ImageVertex { position: vector![left, top, 0.0].into(), uv: uv(0), alpha },
            ImageVertex { position: vector![left, bottom, 0.0].into(), uv: uv(1), alpha },
            ImageVertex { position: vector![right, bottom, 0.0].into(), uv: uv(2), alpha },
            ImageVertex { position: vector![right, top, 0.0].into(), uv: uv(3), alpha },
        ]
    }

    /// Builds a node's own background/border quad - a single independent
    /// 4-vertex/6-index quad (`TL,BL,BR,TR` order, same winding this always used)
    /// for a `Solid` or 2-stop `Fill::Gradient` (identical to how this rendered
    /// before multi-stop gradients existed), or, for an axis-aligned
    /// `Fill::Gradient` with more stops than 2 corners can represent exactly (see
    /// `Fill::axis_split`), one such quad *per band* (one band per pair of
    /// adjacent stops), each an exact 2-stop-exact blend on its own, side by side.
    /// Deliberately not sharing vertices between adjacent bands (that would need
    /// only 2 extra vertices per split instead of 4, but was tried first and
    /// produced a visible seam at the shared boundary that didn't trace back to
    /// any error in the vertex/winding math on paper - not fully root-caused) -
    /// every band here is instead built by the exact same `quad(...)` closure the
    /// plain single-quad case already uses, just called more than once, which
    /// keeps each one trivially correct by construction rather than relying on a
    /// hand-rolled shared-index scheme. `base` is the index of the first vertex
    /// this call will add, i.e. `ui.num_vertices` at the call site.
    // "No clip" sentinel for VertexUi::clip_rect ([top, left, bottom, right] -
    // same packing as VertexUi::rect) - large enough that no on-screen fragment
    // ever falls outside it, so ui_template.wgsl's clip discard never triggers
    // for the overwhelming majority of nodes that were never inside a
    // scrollable container (see UiNode::set_scrollable). Same "off by default"
    // shape as background_blur's own 0.0 default.
    const NO_CLIP: [f32; 4] = [-1_000_000.0, -1_000_000.0, 1_000_000.0, 1_000_000.0];

    fn clip_rect_array(clip_rect: Option<&Rect>) -> [f32; 4] {
        match clip_rect {
            Some(r) => [r.top, r.left, r.bottom, r.right],
            None => Self::NO_CLIP,
        }
    }

    fn compute_quad(transform: &UiTransform, visibility: &Visibility, screen_size: &Size, dpi_scale: f32, base: u16, clip: [f32; 4]) -> (Vec<VertexUi>, Vec<u16>) {
        let ndc_x = |x: f32| (x / (screen_size.width as f32 / 2.0)) - 1.0;
        let ndc_y = |y: f32| 1.0 - (y / (screen_size.height as f32 / 2.0));

        // The box snapped to whole screen pixels - layout leaves edges wherever
        // text measurements put them (17.6px down...), and a 1px border on an
        // edge between two pixel rows gets split across both at partial
        // strength, so one side looks thinner than the others. Snapped, every
        // side's border covers whole pixels and they all look the same. Only
        // how it's drawn - layout and hit-testing keep the exact rect.
        let snap = |value: f32| (value * dpi_scale).round() / dpi_scale;
        let box_rect = Rect {
            top: snap(transform.rect.top),
            left: snap(transform.rect.left),
            bottom: snap(transform.rect.bottom),
            right: snap(transform.rect.right),
        };

        // Unlike ndc_x/y above (self-contained NDC, resolution-independent), the
        // `rect` VertexUi carries gets compared fragment-by-fragment in
        // ui_template.wgsl against `@builtin(position)`, which WGPU always gives
        // in real backing pixels, never points - so `rect` (and `clip`, same
        // packing) has to already be in that space too, same reasoning as
        // Label::text_area's own dpi_scale doc comment. Left unscaled, every
        // fragment shader distance test on it (sd_rounded_box, border bands, the
        // clip discard) sees a box roughly dpi_scale times smaller than the
        // actual on-screen quad, discarding almost everything outside its
        // top-left corner - the exact "cut into quarters, stuck top-left" bug.
        let rect = [
            box_rect.top * dpi_scale,
            box_rect.left * dpi_scale,
            box_rect.bottom * dpi_scale,
            box_rect.right * dpi_scale,
        ];
        let clip = clip.map(|v| v * dpi_scale);

        let border_edges = visibility.border_edges.to_bits();
        // Same reasoning as `rect`/`clip` above - ui_template.wgsl's SDF (dist)
        // and per-edge border bands compare directly against `@builtin(position)`
        // (real pixels), so corner_radius/border_width (authored in points, same
        // as everything else) have to be converted to that space too, or a
        // "2px border" renders at half its intended on-screen thickness.
        let corner_radius = visibility.corner_radius * dpi_scale;
        // Whole pixels too, for the same reason - a 1.25px border (1px at 125%
        // display scaling) would blur across pixels. Never rounded down to
        // nothing: a border that was asked for stays at least 1px.
        let border_width = match visibility.border_width * dpi_scale {
            width if width > 0.0 => width.round().max(1.0),
            _ => 0.0,
        };
        // Real pixels too - so a blur looks the same size at any display scale.
        let background_blur = visibility.background_blur * dpi_scale;
        let quad = |left: f32, top: f32, right: f32, bottom: f32, bg: [[f32; 4]; 4], bd: [[f32; 4]; 4], base: u16| -> (Vec<VertexUi>, Vec<u16>) {
            let vertices = vec![
                VertexUi { position: vector![ndc_x(left), ndc_y(top), 0.0].into(), color: bg[0], rect, border_color: bd[0], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
                VertexUi { position: vector![ndc_x(left), ndc_y(bottom), 0.0].into(), color: bg[1], rect, border_color: bd[1], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
                VertexUi { position: vector![ndc_x(right), ndc_y(bottom), 0.0].into(), color: bg[2], rect, border_color: bd[2], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
                VertexUi { position: vector![ndc_x(right), ndc_y(top), 0.0].into(), color: bg[3], rect, border_color: bd[3], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
            ];
            let indices = vec![base, 1 + base, 2 + base, base, 2 + base, 3 + base];
            (vertices, indices)
        };

        // Whichever of background/border needs subdividing (see Fill::axis_split)
        // drives the split - in practice only one of the two is ever a >2-stop
        // gradient at a time, so the other (a Solid or plain 2-stop fill) is just
        // sampled at whatever positions the driving one needs (see Fill::sample) -
        // exact for that one too, just riding along on the same bands instead of
        // asking for its own.
        let Some((direction, positions)) = visibility.background_color.axis_split().or_else(|| visibility.border_color.axis_split()) else {
            // Fast path: the plain 4-vertex quad every non-multi-stop-gradient fill
            // (the overwhelming majority of nodes) already rendered as before this
            // feature existed - each corner still gets its own color (see
            // Fill::corner_colors) so a Fill::Gradient's endpoints still reach the
            // GPU, which interpolates the rest across the quad for free (no shader
            // changes needed - see Fill::Gradient's own doc comment); a Fill::Solid
            // just puts the same value in all 4.
            let bg = visibility.background_color.corner_colors();
            let bd = visibility.border_color.corner_colors();
            return quad(box_rect.left, box_rect.top, box_rect.right, box_rect.bottom, bg, bd, base);
        };

        // Where stop `t` actually falls in world/screen space along this box's
        // edge - increasing with `t` for ToRight/ToBottom, decreasing for
        // ToLeft/ToTop (see GradientDirection::is_reversed), since those run their
        // own t=0.0 from the box's right/bottom edge instead of its left/top one.
        let world_edge = |t: f32| -> f32 {
            let a = if direction.is_reversed() { 1.0 - t } else { t };
            if direction.is_horizontal() {
                box_rect.left + (box_rect.right - box_rect.left) * a
            } else {
                box_rect.top + (box_rect.bottom - box_rect.top) * a
            }
        };

        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut next_base = base;
        for pair in positions.windows(2) {
            let (t0, t1) = (pair[0], pair[1]);
            let (e0, e1) = (world_edge(t0), world_edge(t1));
            let (c0_bg, c1_bg) = (visibility.background_color.sample(t0), visibility.background_color.sample(t1));
            let (c0_bd, c1_bd) = (visibility.border_color.sample(t0), visibility.border_color.sample(t1));
            // world_edge can run either increasing or decreasing (see its own
            // comment) - min/max here is what keeps this band's own quad always
            // built low-edge-to-high-edge regardless of which direction the
            // gradient itself runs, matching whichever of c0/c1 actually belongs
            // to the lower edge.
            let (lo_edge, lo_bg, hi_edge, hi_bg, lo_bd, hi_bd) = if e0 <= e1 { (e0, c0_bg, e1, c1_bg, c0_bd, c1_bd) } else { (e1, c1_bg, e0, c0_bg, c1_bd, c0_bd) };

            let (bg, bd) = if direction.is_horizontal() {
                // TL=lo,BL=lo,BR=hi,TR=hi - same as Fill::corner_colors' ToRight shape.
                ([lo_bg, lo_bg, hi_bg, hi_bg], [lo_bd, lo_bd, hi_bd, hi_bd])
            } else {
                // TL=lo,BL=hi,BR=hi,TR=lo - same as Fill::corner_colors' ToBottom shape.
                ([lo_bg, hi_bg, hi_bg, lo_bg], [lo_bd, hi_bd, hi_bd, lo_bd])
            };

            let (band_vertices, band_indices) = if direction.is_horizontal() {
                quad(lo_edge, box_rect.top, hi_edge, box_rect.bottom, bg, bd, next_base)
            } else {
                quad(box_rect.left, lo_edge, box_rect.right, hi_edge, bg, bd, next_base)
            };
            next_base += band_vertices.len() as u16;
            vertices.extend(band_vertices);
            indices.extend(band_indices);
        }

        (vertices, indices)
    }

    /// Create a label node from code, sized to fit `text` unless `width`/`height`
    /// are given explicitly - kept as constructor params (not deferred like
    /// `.set_size(...)`) since the label's `Buffer` needs a real size immediately to
    /// measure/shape its text. Everything else - position, color, font size,
    /// alignment, background, border, hover, click - is set through the builder
    /// chain, e.g. `UiNode::label("Play", None, None).set_text_color(...)`.
    /// `widgets::text` is the usual way to make one.
    pub fn label(text: &str, width: Option<f32>, height: Option<f32>) -> Self {
        Self::label_with(&mut crate::common::fonts::font_system(), text, width, height)
    }

    /// `label`, with the font system already in hand.
    pub(crate) fn label_with(font_system: &mut FontSystem, text: &str, width: Option<f32>, height: Option<f32>) -> Self {
        let auto_width = width.is_none();
        let (width, height) = Label::measure_or(font_system, text, width, height);
        let transform = UiTransform::new(0.0, 0.0, height, width);
        let mut label = Label::new(font_system, text, width, height);
        label.auto_width = auto_width;
        let content = UiNodeContent::Text(label);
        Self::base(transform, Style::default(), content)
    }

    /// Create an image node from code - `width`/`height` are required (unlike
    /// `label`, there's no natural size to auto-measure without a loaded texture).
    /// `path` is inside the assets folder - loaded with the scene when the scene's
    /// UI uses it, otherwise the first frame it's drawn (see ImageCache). Chain
    /// `.at(x, y)` for position.
    pub fn image(path: String, width: f32, height: f32) -> Self {
        let transform = UiTransform::new(0.0, 0.0, height, width);
        let content = UiNodeContent::Image(ImageNode::new(path));
        Self::base(transform, Style::default(), content)
    }

    /// Draws this image node's texture rotated clockwise by `quarter_turns`
    /// quarter turns (see `ImageNode::quarter_turns`). No-op on other node
    /// types.
    pub fn rotate_image(mut self, quarter_turns: u8) -> Self {
        if let UiNodeContent::Image(image) = &mut self.content {
            image.quarter_turns = quarter_turns % 4;
        }
        self
    }

    /// Create an empty container node from code, positioned at the origin and sized
    /// to fit its children (`SizeValue::Fit` on both axes) by default - configure
    /// both through the builder instead of the constructor: `.set_size(...)` then
    /// `.set_position(...)`. Chain `.set_child(...)`/`.set_padding(...)`/etc. to
    /// fill it in, then hand the result to `Ui::add_to_ui`. No RON file needed - the
    /// per-frame layout pass (`node_content_preparation`) doesn't care whether a
    /// node came from RON or code, so containers built this way lay out and render
    /// identically either way.
    pub fn container() -> Self {
        let mut transform = UiTransform::new(0.0, 0.0, 0.0, 0.0);
        transform.fit.horizontal = true;
        transform.fit.vertical = true;
        let content = UiNodeContent::Container(Container::new(0.0, Vec::new()));
        Self::base(transform, Style::default(), content)
    }

    /// Sets this node's size from a richer value than a raw pixel - `Pixels`,
    /// `Percent` (of the parent's size), or `Fit` (size to children, containers
    /// only). Not resolved here - just recorded, since the parent's size usually
    /// isn't known yet at the point a node is being built as a plain value (see
    /// `resolve`, which every node goes through exactly once, top-down, from
    /// the UI system when it lays a `UiLayer` out). `Percent`/`Fit` on a grandchild still resolves against `0.0`
    /// if the immediate parent is itself `Fit`-sized - its real size isn't known
    /// until the per-frame layout pass runs - use `SizeValue::Pixels` there for now.
    pub fn set_size(mut self, width: SizeValue, height: SizeValue) -> Self {
        self.pending_size = Some((width, height));
        self
    }

    /// Sets this node's position from a richer value than a raw pixel offset -
    /// `Percent`, or `Start`/`Center`/`End` (each anchored to that edge/the middle,
    /// plus its own pixel offset - e.g. `End(-10.0)` sits 10px in from the far edge).
    /// Same deferred-to-`resolve` handling as `.set_size(...)` - `Center`/`End`
    /// measure from the size `.set_size(...)` recorded, so call that first if using
    /// both (order between the two calls doesn't matter to `resolve` itself, but
    /// does to what `Center`/`End` measure against).
    pub fn set_position(mut self, x: PositionValue, y: PositionValue) -> Self {
        self.pending_position = Some((x, y));
        self
    }

    /// Resolves this node's pending `.set_size(...)`/`.set_position(...)` (if either
    /// was called) against `parent_width`/`parent_height`, then recurses into
    /// children (containers only) using this node's own just-resolved width/height
    /// as their parent size. Runs exactly once per node, top-down, starting from
    /// the UI system laying a `UiLayer` out (again after a resize) - not the same thing as the per-frame layout pass in
    /// `node_content_preparation`, which repositions children within their
    /// container's padding/gap/orientation every frame regardless.
    pub fn resolve(&mut self, parent_width: f32, parent_height: f32) {
        if let Some((width, height)) = self.pending_size {
            // SizeValue::Fit resolves to 0.0 on the assumption that a later pass
            // fills in the real value from children (see node_content_preparation's
            // auto_width/auto_height) - true for containers, but Text/Image nodes
            // have no such pass. Requesting Fit on one of those isn't meaningful
            // (there are no children to size to), but silently collapsing to a
            // 0-sized, invisible node is a footgun - keep whatever size the
            // constructor already measured/set instead.
            let is_container = matches!(self.content, UiNodeContent::Container(_));
            let width = if !is_container && matches!(width, SizeValue::Fit) { SizeValue::Pixels(self.transform.width) } else { width };
            let height = if !is_container && matches!(height, SizeValue::Fit) { SizeValue::Pixels(self.transform.height) } else { height };
            self.transform.resolve_size(width, height, parent_width, parent_height);
        }
        if let Some((x, y)) = self.pending_position {
            self.transform.resolve_position(x, y, parent_width, parent_height);
        } else {
            // resolve_position is what syncs `rect` (the actual field layout and
            // rendering read - see node_content_preparation/compute_vertices) from
            // x/y/width/height, via apply_transformation - resolve_size above
            // never touches rect itself. A node that never calls .set_position(...)
            // (e.g. a full-screen overlay only ever sized via Grow, relying on
            // x/y's 0,0 default) would otherwise keep rect stuck at its
            // all-zero construction-time default forever, even after resolve_size
            // just gave it a real width/height - every child positioned relative
            // to it then computes against that stale zero-sized rect instead.
            self.transform.apply_transformation();
        }
        if let UiNodeContent::Container(container) = &mut self.content {
            // Children resolve Percent/Grow against this container's *content* box
            // (its own size minus its own padding), not its outer box - the same
            // content_w/content_h every frame's layout pass already uses (see
            // node_content_preparation) for the exact same reason: a child sized
            // against the outer box would size itself out past this container's own
            // padding instead of stopping at it.
            let width = (self.transform.width - self.padding.left - self.padding.right).max(0.0);
            let height = (self.transform.height - self.padding.top - self.padding.bottom).max(0.0);
            for (_, child) in &mut container.children {
                child.resolve(width, height);
            }
        }
    }

    /// Sets the style overrides this node uses while the mouse is over it (see
    /// `Style`, checked fresh every frame in `node_content_preparation`) - works on
    /// any node type, same as `.set_background_color`/`.set_border_color`. Takes a
    /// closure over `Style`'s own builder (see `impl Style`'s `set_*` methods)
    /// rather than a `Style` value directly, so a hover override reads exactly
    /// like a node's own base-style chain: `.on_hover(|s| s.set_background_color(
    /// ...).set_border_color(...))`. Merges with (rather than replacing) any hover
    /// style already set by an earlier `.on_hover(...)` call on this same node -
    /// this call's own fields win where both set something, whatever it leaves
    /// unset falls back to the earlier call's - so a caller building on top of
    /// e.g. `button(...)`'s own hover effect (its background/text color change)
    /// can layer in just what it wants to add (e.g. a border) without needing to
    /// know/repeat the rest.
    pub fn on_hover(mut self, build: impl FnOnce(Style) -> Style) -> Self {
        let hover = build(Style::default());
        self.hover = Some(match self.hover {
            Some(existing) => hover.or(&existing),
            None => hover,
        });
        self
    }

    /// Sets the style overrides this node uses while the mouse is held down over it
    /// - CSS's `:active`, checked fresh every frame in `node_content_preparation`
    /// alongside `.on_hover(...)`, and layered on top of it (a press implies the
    /// mouse is also hovering, so hover's effects stay live underneath - a press
    /// style only needs to state what's *different* about being pressed, e.g. just
    /// `border_color`). Same closure-over-`Style`-builder shape and merge-with-
    /// earlier-calls behavior as `.on_hover(...)` - see its own doc comment.
    pub fn on_press(mut self, build: impl FnOnce(Style) -> Style) -> Self {
        let press = build(Style::default());
        self.press = Some(match self.press {
            Some(existing) => press.or(&existing),
            None => press,
        });
        self
    }

    /// Mutates this node's *resting* style in place, for persistent state that
    /// isn't hover/press (a selected tab's border, a blinking alert, a fading
    /// subtitle) - the runtime equivalent of `.set_background_color(...)` etc. for
    /// a node you already have `&mut` access to via `UiLayer::get_mut(...)`, in
    /// place of reaching directly into `node.style.some_field = Some(x)`. Starts
    /// the closure from this node's *current* style (not `Style::default()`)
    /// since the point is changing specific fields while leaving the rest (e.g.
    /// background) untouched - unlike hover/press, which always layer on top of
    /// the resting style at compute time rather than replacing it.
    pub fn update_style(&mut self, build: impl FnOnce(Style) -> Style) {
        let before = self.style.clone();
        self.style = build(std::mem::take(&mut self.style));
        if self.style != before {
            // A font size changes the text's size too.
            if self.style.font_size != before.font_size {
                self.mark_layout();
            }
            self.mark_look();
        }
    }

    /// Smooths style changes (hover in/out, or a runtime change like `set_alpha`)
    /// over `ms` milliseconds instead of snapping instantly - like Tailwind's
    /// `transition` utility. Approximate rather than a strict linear/eased duration:
    /// each frame moves `delta_time / (ms / 1000)` of the *remaining* gap toward the
    /// target (an exponential ease-out), so `ms` reads as "about how long
    /// this takes to settle" rather than an exact stopwatch duration - but it means
    /// the target can change again mid-transition (e.g. hovering on/off quickly)
    /// with no jank, since there's no fixed start/end snapshot to invalidate.
    /// Covers `background_color`/`border_color`/`text_color`/`font_size`/`alpha` -
    /// `align` always snaps instantly, see `Style::resolve_concrete`.
    pub fn set_transition(mut self, ms: f32) -> Self {
        self.transition_ms = Some(ms);
        self
    }

    /// Where this node's look starts from on the first frame it's drawn - CSS's
    /// `@starting-style`. With `.set_transition(...)` it then eases from there
    /// to its real style, so it fades in instead of popping up:
    /// `.set_transition(200.0).set_enter(|s| s.set_background_color(Color::TRANSPARENT))`.
    /// Fields it leaves unset start at the real style. Without a transition it
    /// does nothing.
    pub fn set_enter(mut self, build: impl FnOnce(Style) -> Style) -> Self {
        self.enter = Some(build(Style::default()));
        self
    }

    /// Draws this node's own box (or image) with `material` - a Ui shader
    /// (see engine::rendering::shader_library), engine/ui otherwise. Its
    /// children keep their own; its text is drawn as before.
    pub fn set_material(mut self, material: Material) -> Self {
        self.material = Some(material);
        self
    }

    /// Runs `f` once on the frame this node is clicked (the left mouse button
    /// pressed while over it - only the node drawn on top takes it). Like a
    /// behavior's hooks, it gets the node whose `UiLayer` this is in (its own
    /// UI: `node.get_property_mut::<UiLayer>()`, its behaviors:
    /// `node.get_behavior_mut::<T>()`), the rest of the scene and the app:
    ///
    ///     button("Play", &style).on_click(|_node, _scene, app| app.scene_manager.open_scene("level_1"))
    ///     button("Close", &style).on_click(|node, scene, _app| scene.despawn(&node.id))
    pub fn on_click(mut self, f: impl FnMut(&mut Node, &mut SceneAccess, &mut App) + 'static) -> Self {
        self.on_click = Some(ClickHandler::Node(Box::new(f)));
        self
    }

    /// An engine widget's own click handler - needs only the app, so it also
    /// works in the engine's own UI (a dropdown's list, a toast).
    pub(crate) fn on_click_engine(mut self, f: impl FnMut(&mut App) + 'static) -> Self {
        self.on_click = Some(ClickHandler::Engine(Box::new(f)));
        self
    }

    /// The mouse cursor shown while the mouse is over this node, e.g.
    /// `.set_cursor(CursorIcon::Text)` - `button(...)` sets `Pointer` (see
    /// `ButtonStyle::cursor`). Change it later through the `cursor` field.
    pub fn set_cursor(mut self, cursor: CursorIcon) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Makes this node a text input - see `widgets::text_input`, which builds
    /// the box and children this expects ("text" and "caret").
    pub(crate) fn with_text_input(mut self, state: TextInputState) -> Self {
        self.text_input = Some(Box::new(state));
        self
    }

    /// What's typed in this text input (see `widgets::text_input`) - None if
    /// it isn't one.
    pub fn input_value(&self) -> Option<&str> {
        self.text_input.as_ref().map(|input| input.value.as_str())
    }

    /// Makes this node a toggle - see `widgets::toggle`, which builds the
    /// track and knob this expects.
    pub(crate) fn with_toggle(mut self, state: ToggleState) -> Self {
        self.toggle = Some(state);
        self
    }

    /// The value its click handler flips - see `UiNode::on_toggle`.
    pub(crate) fn toggle_cell(&self) -> Option<std::rc::Rc<std::cell::Cell<bool>>> {
        self.toggle.as_ref().map(|toggle| std::rc::Rc::clone(&toggle.on))
    }

    /// Whether this toggle (see `widgets::toggle`) is on - None if it isn't one.
    pub fn toggle_value(&self) -> Option<bool> {
        self.toggle.as_ref().map(|toggle| toggle.on.get())
    }

    /// Turns this toggle on or off without running its `on_toggle` - no-op if
    /// it isn't one.
    pub fn set_toggle_value(&mut self, on: bool) {
        if let Some(toggle) = &self.toggle {
            if toggle.on.replace(on) != on {
                self.mark_look();
            }
        }
    }

    /// Makes this node a dropdown - see `widgets::dropdown`, which builds the
    /// box and children this expects.
    pub(crate) fn with_dropdown(mut self, state: DropdownState) -> Self {
        self.dropdown = Some(state);
        self
    }

    pub(crate) fn dropdown_state(&self) -> Option<&DropdownState> {
        self.dropdown.as_ref()
    }

    /// The index of this dropdown's selected option (see `widgets::dropdown`)
    /// - None if it isn't one.
    pub fn dropdown_selected(&self) -> Option<usize> {
        self.dropdown.as_ref().map(|dropdown| dropdown.selected.get())
    }

    /// Selects option `index` of this dropdown without running its
    /// `on_select` - no-op if it isn't one, or there's no such option.
    pub fn set_dropdown_selected(&mut self, index: usize) {
        if let Some(dropdown) = &self.dropdown {
            if index < dropdown.option_count() && dropdown.selected.replace(index) != index {
                self.mark_look();
            }
        }
    }

    /// `.set_position(...)` on a node that's already built - a child placed
    /// on its own (out of the stacking flow), moved within its parent.
    pub(crate) fn set_pending_position(&mut self, x: PositionValue, y: PositionValue) {
        self.pending_position = Some((x, y));
    }

    /// Inserts `child` under `id`, in the order this is called - no-op if this node
    /// isn't a container. Replaces the existing entry in place (same position) if
    /// `id` was already used, same as a map's `insert` would. `id` still matters
    /// even though nothing cascades through it anymore (see `Style`'s doc comment) -
    /// `UiLayer::get_mut`'s `"a/b/c"`-style path lookups depend on every child being
    /// addressable.
    ///
    /// `child` is a plain, already-built `UiNode` - any `.set_size(...)`/
    /// `.set_position(...)` it carries is still just pending at this point (see
    /// `resolve`), so building it doesn't need this container's size to be known yet.
    pub fn set_child(mut self, id: impl Into<String>, child: UiNode) -> Self {
        if let UiNodeContent::Container(container) = &mut self.content {
            let id = id.into();
            match container.children.iter_mut().find(|(existing_id, _)| *existing_id == id) {
                Some(entry) => entry.1 = child,
                None => container.children.push((id, child)),
            }
        }
        self
    }

    /// Works on any node type - inert on content types other than Text.
    pub fn set_text_color(mut self, color: Color) -> Self {
        self.style.text_color = Some(color);
        self
    }

    /// Works on any node type - inert on content types other than Text. Also
    /// grows this node's own box (both height and width) if it's currently too
    /// small to fit one line at `size` without clipping - a label's box is its
    /// own text clip rect (see `Label::min_height_for_font_size`/
    /// `natural_width_at`'s doc comments), and both the default auto-height and
    /// any explicit/auto width were sized for whatever font_size was in effect
    /// before this call (most commonly `DEFAULT_FONT_SIZE`), so a larger `size`
    /// would otherwise clip the text into invisibility instead of actually
    /// growing to fit it - re-measured at `size` with the engine's font system
    /// (an approximation like scaling the old width by `size`/old font_size
    /// would drift from font hinting).
    /// Which typeface/weight a label draws with (see `Font`) - inert on
    /// content types other than Text. Call before `.set_font_size(...)`, so
    /// that one sizes the box for this font's own glyph widths.
    pub fn set_font(mut self, font: Font) -> Self {
        if let UiNodeContent::Text(label) = &mut self.content {
            label.set_font(font);
        }
        self
    }

    pub fn set_font_size(mut self, size: f32) -> Self {
        self.style.font_size = Some(size);
        if let UiNodeContent::Text(label) = &self.content {
            let min_height = min_height_for_font_size(size);
            let min_width = label.natural_width_at(&mut crate::common::fonts::font_system(), size);
            if min_height > self.transform.height {
                self.transform.height = min_height;
            }
            if label.auto_width {
                // Measured from its text - the text's real width at this size
                // (plus any padding already set), smaller or bigger.
                self.transform.width = min_width + self.padding.left + self.padding.right;
            } else if min_width > self.transform.width {
                self.transform.width = min_width;
            }
            self.transform.apply_transformation();
        }
        self
    }

    /// Everything about how this label's text looks at once - font, size,
    /// color, alignment (see `TextStyle`). Inert on content types other than
    /// Text. Like `.set_font_size(...)`, grows the box to fit the text at the
    /// new font and size - call `.set_padding(...)` after it.
    pub fn set_text_style(self, style: &TextStyle) -> Self {
        // Font before size - set_font_size sizes the box for this font's glyphs.
        self.set_font(style.font)
            .set_font_size(style.size)
            .set_text_color(style.color)
            .set_align(style.align)
    }

    /// Works on any node type - inert on content types other than Text.
    pub fn set_align(mut self, align: Align) -> Self {
        self.style.align = Some(align);
        self
    }

    /// Updates this node's padding - works on any node type, unlike most other
    /// container-flavored builders. Accepts any of three shapes (see `Padding`'s
    /// `From` impls): `.set_padding(10.0)` (every side), `.set_padding((10.0, 2.0))`
    /// (`(x, y)` - left+right, top+bottom), or `.set_padding([10.0, 2.0, 4.0, 4.0])`
    /// (`[top, bottom, left, right]`).
    ///
    /// For a Container, only insets its *children* from its own edges (see
    /// `node_content_preparation`) - its own size already comes from
    /// `.set_size(...)`/fitting to those children, so padding doesn't touch it here.
    /// For Text/Image, there's no child to inset, so instead this grows/shrinks
    /// `self.transform`'s own width/height by exactly the delta between the old and
    /// new padding (see `apply_padding`) - e.g. a label auto-measured to fit its
    /// text actually gets visibly bigger once padded, with the content itself then
    /// rendering inset within that bigger box (see `inner_rect`).
    pub fn set_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.apply_padding(padding.into());
        self
    }

    /// The actual padding-applying logic `set_padding` calls into - see its doc
    /// comment. Computing the *delta* between old and new padding (rather than just
    /// adding the new value) is what makes a later `.set_padding(...)` call
    /// overriding an earlier one not double-count the box growth.
    fn apply_padding(&mut self, new_padding: Padding) {
        if !matches!(self.content, UiNodeContent::Container(_)) {
            let dw = (new_padding.left - self.padding.left) + (new_padding.right - self.padding.right);
            let dh = (new_padding.top - self.padding.top) + (new_padding.bottom - self.padding.bottom);
            self.transform.width += dw;
            self.transform.height += dh;
            self.transform.apply_transformation();
        }
        self.padding = new_padding;
    }

    /// Grows this node's width up to at least its own current height, if it's
    /// currently narrower - e.g. a short label like "+" or a single key letter
    /// ("W") would otherwise render as a thin, tall rectangle instead of at
    /// least square. Only ever grows width, never shrinks it and never touches
    /// height - a node whose content already needs more width than its height
    /// (a longer label) is left exactly as wide as that content needs.
    /// Call after `.set_padding(...)`/`.set_font_size(...)` (both already
    /// resolve this node's real width/height immediately, not deferred - see
    /// their own doc comments), since this reads whatever `self.transform`
    /// currently holds rather than any pending/unresolved size.
    pub fn set_min_width_to_height(mut self) -> Self {
        if self.transform.width < self.transform.height {
            self.transform.width = self.transform.height;
            self.transform.apply_transformation();
        }
        self
    }

    /// No-op if this node isn't a container.
    pub fn set_gap(mut self, gap: f32) -> Self {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.gap = gap;
        }
        self
    }

    /// Makes this container clip its children to its own content rect and
    /// scroll (mouse wheel, while hovered) through whatever overflows
    /// vertically, instead of always growing to fit every child - give it a
    /// bounded height (`SizeValue::Grow`/`Pixels`, not `Fit`) for there to be
    /// anything to scroll *within*. See `Container`'s own fields and
    /// `node_content_preparation`'s Container branch for the actual
    /// scroll/clip/scrollbar logic. No-op if this node isn't a container.
    pub fn set_scrollable(mut self, scrollable: bool) -> Self {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.scrollable = scrollable;
        }
        self
    }

    /// How this scrollable container's scrollbar looks (see `Scrollbar`).
    /// No-op if this node isn't a container.
    pub fn set_scrollbar(mut self, scrollbar: Scrollbar) -> Self {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.scrollbar = scrollbar;
        }
        self
    }

    /// Clips this container's children to its own box (inside its padding) -
    /// anything past its edges isn't drawn or hovered. Like CSS
    /// `overflow: hidden`: no scrolling and no scrollbar (see `set_scrollable`
    /// for those). For a box that's smaller than its contents on purpose - a
    /// reveal animation, a fixed-size panel.
    pub fn set_clip_children(mut self, clip: bool) -> Self {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.clip_children = clip;
        }
        self
    }

    /// Sets whether this container stacks its children horizontally or vertically -
    /// like a flex container's `flex-direction`. Only meaningful for containers, but
    /// it's a plain `UiTransform` field so this is harmless to call on any node type.
    pub fn set_orientation(mut self, orientation: Orientation) -> Self {
        self.transform.direction = orientation;
        self
    }

    /// Where this container's cursor-based stacking starts from on each axis -
    /// `Start`/`Center`/`End`, like CSS flexbox's `justify-content`/`align-items`
    /// (main/cross axis respectively, both controlled together here rather than
    /// as two separate properties). Was previously only reachable via the RON
    /// loading path (`UiTransform::with_anchors`) - exposing it here is what
    /// makes a single fixed-size child centered inside a full-screen `Grow`
    /// container (e.g. a modal overlay) possible without also needing per-node
    /// absolute positioning, which this layout model doesn't have.
    pub fn set_child_anchor(mut self, horizontal: Anchor, vertical: Anchor) -> Self {
        self.transform.child_anchor = ChildAnchor { horizontal, vertical };
        self
    }

    /// Works on any node type - `style` isn't container-specific. Takes a plain
    /// `Color` for a flat fill, or a `Fill::Gradient`/`Fill::linear(...)` for a
    /// two-stop gradient across this node's own box - see `Fill`'s own doc comment.
    pub fn set_background_color(mut self, color: impl Into<Fill>) -> Self {
        self.style.background_color = Some(color.into());
        self
    }

    /// Works on any node type - `style` isn't container-specific. Same `Color`-or-
    /// gradient `Fill` as `.set_background_color(...)`.
    pub fn set_border_color(mut self, color: impl Into<Fill>) -> Self {
        self.style.border_color = Some(color.into());
        self
    }

    /// Sets this node's border thickness in pixels - works on any node type, same
    /// as `.set_border_color(...)`. Defaults to `2.0` if never called, matching the
    /// old hardcoded shader value. Animates with `.set_transition(...)` like every
    /// other style field.
    pub fn set_border_width(mut self, width: f32) -> Self {
        self.style.border_width = Some(width);
        self
    }

    /// Restricts this node's border to just the given sides - e.g.
    /// `BorderEdges::LEFT` for a sidebar-style accent bar, commonly paired with
    /// `.on_hover(...)` for a "highlight the left edge on hover" effect. Defaults
    /// to `BorderEdges::ALL` (every side) if never called, matching every border
    /// before this existed. Doesn't animate with `.set_transition(...)` - there's
    /// no meaningful halfway point between e.g. `LEFT` and `ALL`, so like `align`
    /// it always snaps instantly to whichever value is current this frame - see
    /// `BorderEdges`'s own doc comment for the rendering-side tradeoff this makes.
    pub fn set_border_edges(mut self, edges: BorderEdges) -> Self {
        self.style.border_edges = Some(edges);
        self
    }

    /// Rounds this node's own box corners by `radius` pixels - works on any node
    /// type, same as `.set_background_color`/`.set_border_color` (a container's own
    /// box, or a label's/image's). Clamped in the shader to at most half the box's
    /// shorter side, so an oversized radius just caps out at a stadium/circle
    /// instead of producing garbage. Animates with `.set_transition(...)` like every
    /// other style field.
    pub fn set_corner_radius(mut self, radius: f32) -> Self {
        self.style.corner_radius = Some(radius);
        self
    }

    /// Blurs whatever's behind this node's fill (the 3D scene and/or other UI
    /// underneath it) - CSS's `backdrop-filter: blur()`, works on any node type,
    /// same as `.set_background_color`. `radius_px` is the blur radius in pixels,
    /// same units/scale as e.g. Tailwind's `backdrop-blur-*` utilities (`sm`≈4,
    /// `md`≈12, `lg`≈16, `xl`≈24, `2xl`≈40, `3xl`≈64, clamped at
    /// `BlurRender::MAX_BLUR_RADIUS`); `0.0` (the default) is off, behaving
    /// exactly like before this existed. Like Tailwind's own `backdrop-blur` +
    /// `bg-white/30` pattern, this is independent of `.set_background_color(...)`'s
    /// own alpha: the blur radius comes from here, while the *background color's
    /// alpha* controls how much of that blur shows through versus how strongly
    /// the flat color tints it (an opaque background_color fully hides the blur;
    /// a translucent one lets it show through, tinted) - see ui_template.wgsl's
    /// fill_color. Every node crossfades between the same shared, precomputed
    /// full-resolution blur based on its own radius (see BlurRender), rather than
    /// each sampling the live scene independently at an arbitrary radius - the
    /// latter needs either a lot of samples or shows visible ghosting at
    /// anything but a small radius, whereas this stays smooth at every strength.
    /// Animates with `.set_transition(...)` like every other style field.
    pub fn set_background_blur(mut self, radius_px: f32) -> Self {
        self.style.background_blur = Some(radius_px);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::components::image::ImageNode;

    fn fonts() -> FontSystem {
        // Its own font system - the shared one may be in use by another test.
        let mut database = glyphon::fontdb::Database::new();
        database.load_font_data(include_bytes!("../../assets/fonts/Inter-Regular.ttf").to_vec());
        FontSystem::new_with_locale_and_db("en-US".into(), database)
    }

    #[test]
    fn setters_mark_only_real_changes() {
        let mut node = UiNode::container().set_child("label", UiNode::label_with(&mut fonts(), "a", None, None));
        node.take_changes();
        assert_eq!(node.take_changes(), Changes::default());

        node.set_active(true);
        node.move_to(0.0, 0.0);
        node.update_style(|style| style);
        assert_eq!(node.take_changes(), Changes::default(), "same values change nothing");

        node.update_style(|style| style.set_background_color(Color::WHITE));
        assert_eq!(node.take_changes(), Changes { layout: false, look: true });

        node.set_width(40.0);
        assert_eq!(node.take_changes(), Changes { layout: true, look: false });

        let label = node.as_container_mut().unwrap().child_mut("label").unwrap().as_label_mut().unwrap();
        label.set_text_with(&mut fonts(), "a");
        assert_eq!(node.take_changes(), Changes::default());
        let label = node.as_container_mut().unwrap().child_mut("label").unwrap().as_label_mut().unwrap();
        label.set_text_with(&mut fonts(), "b");
        assert!(node.take_changes().layout, "a child's text counts for the tree");

        node.as_container_mut().unwrap().set_children(Vec::new());
        assert!(node.take_changes().layout);
    }

    #[test]
    fn an_image_marks_a_new_path() {
        let mut image = ImageNode::new("a.png".into());
        image.take_changed();
        image.set_path("a.png");
        assert!(!image.take_changed());
        image.set_path("b.png");
        assert!(image.take_changed());
    }
}
