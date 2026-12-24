use glyphon::{cosmic_text::Align, Color as GlyphonColor, FontSystem, TextArea};
use nalgebra::vector;
use crate::core::app::{App, Size};
use crate::scene_manager::node::Node;
use crate::scene_manager::scene_access::SceneAccess;
use crate::ui::frame::UiFrame;
use crate::ui::render::batch::LayerBatch;
use crate::scene_manager::node::properties::Material;
use crate::ui::render::vertex::{ImageVertex, VertexUi};
use crate::utils::lerps::lerp;
use crate::core::window::CursorIcon;
use crate::ui::widgets::text_input::TextInputState;
use crate::ui::widgets::toggle::ToggleState;
use crate::ui::widgets::dropdown::DropdownState;
use crate::common::color::{lerp_rgba, Color};
use super::fill::Fill;
use crate::common::fonts::{Font, DEFAULT_FONT_SIZE};
use super::components::label::{Label, TextPlacement, min_height_for_font_size};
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

// Resolved background+border+radius for one box - not stored on UiNode,
// built from its current style each time it's painted (see `paint`).
// background_color/border_color are the actual `Fill`
// (not pre-flattened to a handful of colors) so push_quad has everything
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
    /// `restyle`), where overriding a child's own background/border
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
    /// snaps instantly, see `restyle`.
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
    // Always as the four corner colors, which hold their channels as floats: a `Fill::Solid` holds whole 0-255
    // steps, so each frame's small step was cut down to the step below and an approach upward stalled a few
    // dozen levels short of its target - then jumped the rest of the way when it counted as stuck.
    Fill::Corners(lerp_corners(from.corner_colors(), to.corner_colors(), t))
}

/// Every animatable `Style` field, resolved to a concrete value (no `Option`s left)
/// - what `.set_transition(...)` actually interpolates frame to frame, see
/// `ResolvedStyle::lerp`/`restyle`. `text_color` is kept as
/// normalized `[f32; 4]` (not `glyphon::Color`) purely so it can share `lerp_rgba`
/// with a `Fill::Solid`'s own lerp instead of needing its own u8-channel lerp.
#[derive(Clone, PartialEq)]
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

    /// Near enough `target` to be drawn as it - see `UiNode::restyle`.
    fn close_to(&self, target: &ResolvedStyle) -> bool {
        // Under a UI unit's twentieth, and under one 8-bit color step.
        let near = |a: f32, b: f32| (a - b).abs() < 0.05;
        let colors_near = |a: [[f32; 4]; 4], b: [[f32; 4]; 4]| a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 1.0 / 255.0);
        colors_near(self.background_color.corner_colors(), target.background_color.corner_colors())
            && colors_near(self.border_color.corner_colors(), target.border_color.corner_colors())
            && colors_near([self.text_color; 4], [target.text_color; 4])
            && near(self.border_width, target.border_width)
            && near(self.corner_radius, target.corner_radius)
            && near(self.font_size, target.font_size)
            && (self.alpha - target.alpha).abs() < 1.0 / 255.0
            && near(self.background_blur, target.background_blur)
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
    // hovered/clicked. See `.active(...)`/`set_active`/`input`.
    pub(crate) is_active: bool,
    // Inset between this node's own box edges and its content - for a Container,
    // between its edges and its children (see UiNode::layout); for
    // Text/Image, between its edges and the rendered text/image itself, growing
    // transform.width/height to make room (see apply_padding).
    pub(crate) padding: Padding,
    pub(crate) hover: Option<Style>,
    // Style overrides applied while the mouse is held down over this node - CSS's
    // `:active` (distinct from `:hover`, which alone doesn't imply the button is
    // being pressed). Layers on top of hover (see UiNode::restyle) rather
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
    // more each frame (see restyle). `None` until the first frame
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
    // hovered. See UiNode::restyle for how this is actually updated.
    border_edges_hold: Option<BorderEdges>,
    // Recomputed every frame in UiNode::input from the current mouse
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
    // click happened (see UiNode::input), so take_click_handlers firing
    // every frame regardless still only calls on_click once per actual click.
    is_clicked: bool,
    // The mouse cursor shown while the mouse is over this node - set by
    // `.set_cursor(...)`. None: whatever's under it decides (the arrow if
    // nothing does). Not passed down - a child over it with its own wins.
    pub(crate) cursor: Option<CursorIcon>,
    // Set on a `widgets::text_input` box - what's typed in it, its caret and
    // focus. Updated every frame in UiNode::input.
    text_input: Option<Box<TextInputState>>,
    // Set on a `widgets::toggle` - whether it's on. Its look follows it every
    // frame in UiNode::input.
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
    // engine::core::shader_library). None: engine/ui. Not passed down -
    // each child draws with its own. See `set_material`.
    material: Option<Material>,
    // What changed since the UI last looked (see `take_changes`).
    changes: Changes,
    // Whether it's disabled now, its own setting or an ancestor's - kept by
    // `input`, so a change of it is noticed.
    disabled_now: bool,
    // Its style is still easing toward its target (see `restyle`).
    moving: bool,
    // The edges its border is drawn along now, and its text's alignment -
    // from `restyle`.
    edges: BorderEdges,
    align: Align,
    // The clip in effect for it - its nearest clipping ancestor's content
    // rect, from `layout`. None: not clipped.
    clip: Option<Rect>,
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
    /// A container's children were replaced - paths may lead elsewhere now.
    pub(crate) structure: bool,
}

impl Changes {
    fn merge(&mut self, other: Changes) {
        self.layout |= other.layout;
        self.look |= other.look;
        self.structure |= other.structure;
    }
}

/// How far one notch of the mouse wheel scrolls, in UI units.
const SCROLL_SPEED: f32 = 60.0;
/// About how long a scroll takes to settle (see `UiNode::animate`).
const SCROLL_SMOOTH_MS: f32 = 150.0;
/// Between a scrollable's content and its scrollbar.
const SCROLLBAR_GAP: f32 = 4.0;

fn point_in_rect(x: f32, y: f32, rect: &Rect) -> bool {
    x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
}

/// In the stacking flow. A child that called `.set_position(...)` is placed
/// on its own (see the container layout loop) and must not add to its
/// parent's size or push its siblings down.
fn in_flow(node: &UiNode) -> bool {
    node.is_active && node.pending_position.is_none()
}

/// A box color's channels decoded from sRGB to linear light (alpha as it is) - see `LayerBatch::srgb`.
fn decode_srgb(color: [f32; 4]) -> [f32; 4] {
    let [r, g, b, a] = color;
    let linear = crate::visuals::sdf_text::srgb_to_linear;
    [linear(r), linear(g), linear(b), a]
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
            disabled_now: false,
            moving: false,
            edges: BorderEdges::ALL,
            align: Align::Left,
            clip: None,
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
    pub(crate) fn take_changes(&mut self) -> Changes {
        let mut changes = std::mem::take(&mut self.changes);
        match &mut self.content {
            UiNodeContent::Text(label) => changes.layout |= label.take_changed(),
            UiNodeContent::Image(image) => changes.look |= image.take_changed(),
            UiNodeContent::Container(container) => {
                if container.take_changed() {
                    changes.layout = true;
                    changes.structure = true;
                }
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

    /// Scrolls this scrollable container so its child `key` is at the top (as far as it can go: the content's
    /// end stops it), at once, not eased - done at the next layout, when where each child is is known. For a
    /// list that opens on the entry that matters. No-op on a container that isn't scrollable, or without that child.
    pub fn scroll_to_child(&mut self, key: &str) {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.scroll_to_child = Some(key.to_owned());
        }
        self.mark_layout();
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
    /// meaningful for top-level nodes (children are placed by their parent
    /// container each time it's laid out) - for sliding elements in.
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
    /// inactive (see `input`). Resets `is_hovered`/the internal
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
    /// and Image branches of `layout`. Takes `transform`/`padding`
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
    /// first. The layout pass (`layout`) sizes a container
    /// before laying out its children, so on its own it reads their sizes
    /// from the frame before - a freshly built tree (a modal just opened)
    /// would then grow into its size one nesting level per frame, sliding
    /// as it does when centered. Run on every top-level node right before
    /// it (see UiLayer::update).
    pub(crate) fn measure_fit(&mut self) {
        if !self.is_active {
            return;
        }
        let UiNodeContent::Container(container) = &mut self.content else { return };
        for (_, child) in &mut container.children {
            child.measure_fit();
        }
        let height_cap = container.max_height;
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
            let height = natural_height + self.padding.top + self.padding.bottom;
            self.transform.height = height_cap.map_or(height, |max| height.min(max));
        }
    }

    // ── The frame's phases (see docs/ui.md) ──

    /// Input: hover, press and click from the mouse over where each node was
    /// last laid out, the cursor asked for, the wheel on a scrollable, and a
    /// widget's own input (a toggle's value, a dropdown's choice, typing). A
    /// change it sees is marked like a setter's, so the layer is drawn again.
    /// `hit_testable` is false under a layer that blocks input: nothing there
    /// is hovered or clicked. `ancestor_disabled`: a node above is disabled
    /// (see `set_enabled`), so this one is too.
    pub(crate) fn input(&mut self, frame: &mut UiFrame, fonts: &mut FontSystem, hit_testable: bool, ancestor_disabled: bool) {
        if !self.is_active {
            self.is_hovered = false;
            self.is_pressed = false;
            self.is_clicked = false;
            return;
        }

        let disabled = ancestor_disabled || !self.enabled;
        if disabled != self.disabled_now {
            self.disabled_now = disabled;
            self.mark_look();
        }
        let hit_testable = hit_testable && !disabled;

        if let Some(toggle) = &self.toggle {
            if toggle.sync(&mut self.transform.child_anchor.horizontal, &mut self.style.background_color, &mut self.content) {
                self.mark_layout();
                self.mark_look();
            }
        }

        // Outside the clip it isn't drawn, so it can't be hovered there.
        let (mouse_x, mouse_y) = frame.mouse;
        let mouse_over = hit_testable
            && point_in_rect(mouse_x, mouse_y, &self.transform.rect)
            && self.clip.map_or(true, |clip| point_in_rect(mouse_x, mouse_y, &clip));
        let hovered = self.hover.is_some() && mouse_over;
        // The left mouse button itself, not a game action - the UI works
        // whatever bindings the game loads.
        let pressed = self.press.is_some() && mouse_over && frame.input.mouse_left_button_down();
        if (hovered, pressed) != (self.is_hovered, self.is_pressed) {
            self.is_hovered = hovered;
            self.is_pressed = pressed;
            self.mark_look();
        }
        self.is_clicked = mouse_over && frame.input.mouse_left_button_just_pressed();
        // Parents go before their children and lower layers before higher
        // ones, so the last node to set it is the one drawn on top.
        if mouse_over && self.cursor.is_some() {
            frame.cursor = self.cursor;
        }

        if let Some(dropdown) = &self.dropdown {
            dropdown.sync(&mut self.content, fonts, &self.transform.rect);
        }

        if let Some(text_input) = self.text_input.as_deref_mut() {
            if disabled {
                text_input.focused = false;
            }
            let was_focused = text_input.focused;
            let text_left = self.transform.rect.left + self.padding.left;
            let text_room = self.transform.width - self.padding.left - self.padding.right;
            text_input.update(&mut self.content, fonts, frame.input, self.is_clicked, frame.delta_time, mouse_x - text_left, text_room);
            if text_input.focused {
                frame.typing = true;
            }
            // Typing, the caret's blink and the selection move its children
            // directly - drawn again every frame it has focus.
            if text_input.focused || was_focused {
                self.mark_layout();
                self.mark_look();
            }
        }

        let UiNodeContent::Container(container) = &mut self.content else { return };
        if container.scrollable && mouse_over {
            let wheel = frame.input.mouse_scroll_y();
            if wheel != 0.0 {
                // `animate` eases the content to it.
                container.scroll_target = (container.scroll_target - wheel * SCROLL_SPEED).clamp(0.0, container.max_scroll);
            }
        }
        for (_, child) in &mut container.children {
            child.input(frame, fonts, hit_testable, disabled);
        }
    }

    /// Animate: the style it's drawn with this frame, eased toward its target
    /// with `.set_transition(...)`, and a scrollable's content eased toward
    /// where it was scrolled to. Only nodes whose look changed or that are
    /// still easing do any work.
    pub(crate) fn animate(&mut self, delta_time: f32) {
        if !self.is_active {
            return;
        }
        if self.changes.look || self.moving || self.current_style.is_none() {
            self.restyle(delta_time);
        }
        let mut scrolled = false;
        if let UiNodeContent::Container(container) = &mut self.content {
            if container.scroll_offset != container.scroll_target {
                let t = (delta_time / (SCROLL_SMOOTH_MS / 1000.0)).min(1.0);
                let next = lerp(container.scroll_offset, container.scroll_target, t);
                container.scroll_offset = if (next - container.scroll_target).abs() < 0.05 { container.scroll_target } else { next };
                scrolled = true;
            }
            for (_, child) in &mut container.children {
                child.animate(delta_time);
            }
        }
        if scrolled {
            self.mark_layout();
        }
    }

    /// Works out the style it's drawn with now - see `animate`.
    fn restyle(&mut self, delta_time: f32) {
        // Hover's fields over the resting style, press's over that, then the
        // disabled look and a text input's focus look - built fresh, so
        // leaving hover goes straight back to the untouched resting style.
        let mut style = match (&self.hover, self.is_hovered) {
            (Some(hover), true) => hover.or(&self.style),
            _ => self.style.clone(),
        };
        if let (Some(press), true) = (&self.press, self.is_pressed) {
            style = press.or(&style);
        }
        if let (Some(disabled), true) = (&self.disabled_style, self.disabled_now) {
            style = disabled.or(&style);
        }
        if let Some(text_input) = self.text_input.as_deref().filter(|input| input.focused) {
            style = text_input.focus.or(&style);
        }

        let target = style.resolve_concrete();
        // The first frame starts from the enter style, if there is one - see
        // `set_enter`.
        let previous = self.current_style.take();
        let from = previous.clone().or_else(|| self.enter.as_ref().map(|enter| enter.or(&style).resolve_concrete()));
        let current = match (from, self.transition_ms) {
            (Some(from), Some(ms)) if ms > 0.0 => {
                // A frame that took long (a menu's first blur, a load) moves it no further than a slow one would,
                // instead of jumping most of the way at once
                let t = (delta_time.min(1.0 / 30.0) / (ms / 1000.0)).min(1.0);
                let next = from.lerp(&target, t);
                // Close enough, or stuck (a color in whole steps that a small
                // step rounds back to): it stops - an ease like this never
                // quite arrives on its own.
                if next.close_to(&target) || (t > 0.0 && next == from) { target.clone() } else { next }
            }
            _ => target.clone(),
        };
        self.moving = current != target;

        // Which edges the border is drawn along. They can't be eased, so
        // while a hover or press border fades out they stay what they were
        // (held), instead of snapping to the resting edges under a border
        // that's still visible. A resting border that was never hovered has
        // nothing held and uses its own edges.
        self.edges = if self.is_hovered || self.is_pressed {
            let edges = style.border_edges.unwrap_or_default();
            self.border_edges_hold = Some(edges);
            edges
        } else if let Some(held) = self.border_edges_hold.filter(|_| current.border_color.corner_colors()[0][3] > 0.01) {
            held
        } else {
            self.border_edges_hold = None;
            style.border_edges.unwrap_or_default()
        };
        // Not eased - there's no halfway between two alignments.
        let align = style.align.unwrap_or(Align::Left);
        let aligned = align != self.align;
        self.align = align;

        // A new font size or alignment shapes the text again (see `layout`).
        if aligned || previous.as_ref().map_or(true, |previous| previous.font_size != current.font_size) {
            self.mark_layout();
        }
        self.mark_look();
        self.current_style = Some(current);
    }

    /// Layout: places and sizes every node under this one from its parent's
    /// place, padding, gap and anchors - a container's children stacked along
    /// its orientation, Grow children sharing what's left, Fit containers
    /// sized to their children, a scrollable's content moved by its scroll.
    /// `clip` is the clip in effect here, from the nearest ancestor that clips.
    /// Only run when something changed its layout (see `UiLayer::update`).
    pub(crate) fn layout(&mut self, fonts: &mut FontSystem, clip: Option<Rect>) {
        if !self.is_active {
            return;
        }
        self.clip = clip;

        match &mut self.content {
            UiNodeContent::Text(label) => {
                // The text sits inside the padding (see apply_padding).
                let inner_rect = Self::inner_rect(&self.transform, &self.padding);
                label.buffer.set_size(fonts, Some(inner_rect.right - inner_rect.left), Some(inner_rect.bottom - inner_rect.top));
                let font_size = self.current_style.as_ref().map_or(DEFAULT_FONT_SIZE, |style| style.font_size);
                label.apply_style(fonts, font_size, self.align);
            }
            UiNodeContent::Image(_) => {}
            UiNodeContent::Container(container) => {
                let auto_width = self.transform.width == 0.0 || self.transform.fit.horizontal;
                let auto_height = self.transform.height == 0.0 || self.transform.fit.vertical;
                let direction = self.transform.direction;
                // Inactive children take no space and no gap (CSS `display:
                // none`); positioned ones are placed on their own, over the flow.
                let flow_count = container.children.iter().filter(|(_, c)| in_flow(c)).count();
                let gaps = container.gap * (flow_count.saturating_sub(1) as f32);
                let main_size = |c: &UiNode| match direction {
                    Orientation::Vertical => c.transform.height,
                    Orientation::Horizontal => c.transform.width,
                };

                // Auto width: from the children, grown away from the edge it's
                // anchored to (sum along the main axis, the widest across).
                if auto_width {
                    let natural_width = match direction {
                        Orientation::Horizontal => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.width).sum::<f32>() + gaps,
                        Orientation::Vertical => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.width).fold(0.0f32, f32::max),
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

                // Text that wraps (a label with a `Fit` height): its height from the lines its width makes of it - known
                // before the container works its own height out from its children
                {
                    let content_w = (self.transform.width - self.padding.left - self.padding.right).max(0.0);
                    let horizontal = matches!(direction, Orientation::Horizontal);
                    let grows = |c: &UiNode| in_flow(c) && c.is_active && c.transform.grow.horizontal;
                    let grow_count = if horizontal { container.children.iter().filter(|(_, c)| grows(c)).count() } else { 0 };
                    let fixed: f32 = if horizontal { container.children.iter().filter(|(_, c)| in_flow(c) && c.is_active && !grows(c)).map(|(_, c)| c.transform.width).sum() } else { 0.0 };
                    let grow_width = if grow_count > 0 { (content_w - fixed - gaps).max(0.0) / grow_count as f32 } else { 0.0 };
                    for (_, child) in &mut container.children {
                        if !child.is_active || !in_flow(child) {
                            continue;
                        }
                        let width = match (child.transform.grow.horizontal, horizontal) {
                            (true, true) => grow_width,
                            (true, false) => content_w,
                            _ => child.transform.width,
                        };
                        let child_grows = child.transform.grow.horizontal;
                        let (padding, align) = (child.padding, child.align);
                        let font_size = child.current_style.as_ref().map_or(DEFAULT_FONT_SIZE, |style| style.font_size);
                        if let UiNodeContent::Text(label) = &mut child.content {
                            if label.fit_height {
                                // A label growing to its text in a container that's only as wide as its children (a button in a
                                // `Fit` column) is as long as the text: that's where the container's width comes from
                                label.wraps = !(auto_width && child_grows);
                                let height = label.wrapped_height(fonts, (width - padding.left - padding.right).max(1.0), font_size, align) + padding.top + padding.bottom;
                                if height != child.transform.height {
                                    child.transform.height = height;
                                    child.transform.apply_transformation();
                                }
                            }
                        }
                    }
                }

                // An End/Center-anchored auto height is known before the
                // children are placed, so they're placed in the final box. A
                // Start one grows down from where they end up (below).
                if auto_height && self.transform.self_anchor.vertical != Anchor::Start {
                    let natural_height = match direction {
                        Orientation::Vertical => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.height).sum::<f32>() + gaps,
                        Orientation::Horizontal => container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.height).fold(0.0f32, f32::max),
                    };
                    let new_height = natural_height + self.padding.top + self.padding.bottom;
                    let new_height = container.max_height.map_or(new_height, |max| new_height.min(max));
                    self.transform.height = new_height;
                    if self.transform.self_anchor.vertical == Anchor::End {
                        self.transform.rect.top = self.transform.rect.bottom - new_height;
                    } else {
                        let center_y = (self.transform.rect.top + self.transform.rect.bottom) / 2.0;
                        self.transform.rect.top = center_y - new_height / 2.0;
                        self.transform.rect.bottom = center_y + new_height / 2.0;
                    }
                }

                let parent_rect = self.transform.rect;
                let child_anchor = self.transform.child_anchor;
                let padding = self.padding;
                let gap = container.gap;
                let content_left = parent_rect.left + padding.left;
                let content_top = parent_rect.top + padding.top;
                let content_right = parent_rect.right - padding.right;
                let content_bottom = parent_rect.bottom - padding.bottom;
                let content_w = content_right - content_left;
                let content_h = content_bottom - content_top;

                // Grow children (SizeValue::Grow) share the main-axis room the
                // others and the gaps leave - CSS's flex-grow: 1.
                let is_grow = |c: &UiNode| match direction {
                    Orientation::Vertical => c.transform.grow.vertical,
                    Orientation::Horizontal => c.transform.grow.horizontal,
                };
                let grow_count = container.children.iter().filter(|(_, c)| in_flow(c) && is_grow(c)).count();
                if grow_count > 0 {
                    let fixed_main: f32 = container.children.iter().filter(|(_, c)| in_flow(c) && !is_grow(c)).map(|(_, c)| main_size(c)).sum();
                    let content_main = match direction {
                        Orientation::Vertical => content_h,
                        Orientation::Horizontal => content_w,
                    };
                    let grow_size = (content_main - fixed_main - gaps).max(0.0) / grow_count as f32;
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

                // A scrollable that overflows draws its scrollbar at the right
                // of its content (see `paint`) - its children get the room left
                // of the bar, so nothing sits behind it.
                let overflows = container.scrollable
                    && matches!(direction, Orientation::Vertical)
                    && container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| c.transform.height).sum::<f32>() + gaps > content_h;
                let bar_room = if overflows { container.scrollbar.width + SCROLLBAR_GAP } else { 0.0 };
                let child_right = (content_right - bar_room).max(content_left);
                let child_w = child_right - content_left;
                let child_rect = Rect { top: content_top, left: content_left, bottom: content_bottom, right: child_right };

                // Cross-axis Grow - stretched to the container's other axis
                // (CSS align-items: stretch), against its size now.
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

                let total_children_main: f32 = container.children.iter().filter(|(_, c)| in_flow(c)).map(|(_, c)| main_size(c)).sum::<f32>() + gaps;

                // How far it can scroll (Vertical only) - the content that
                // doesn't fit. Scrolled past it (content got shorter), it eases
                // back (see `animate`).
                container.max_scroll = if container.scrollable && matches!(direction, Orientation::Vertical) { (total_children_main - content_h).max(0.0) } else { 0.0 };
                container.content_length = total_children_main;
                // Asked to bring a child to the top (see `scroll_to_child`): now its place is known
                if let (Some(key), Orientation::Vertical) = (container.scroll_to_child.take(), direction) {
                    let mut at: f32 = 0.0;
                    for (name, child) in &container.children {
                        if !in_flow(child) {
                            continue;
                        }
                        if *name == key {
                            container.scroll_target = at.clamp(0.0, container.max_scroll);
                            container.scroll_offset = container.scroll_target;
                            break;
                        }
                        at += main_size(child) + container.gap;
                    }
                }
                container.scroll_target = container.scroll_target.clamp(0.0, container.max_scroll);
                let scroll_offset = container.scroll_offset;

                // A scrollable (or clipping) container clips its children to its
                // content; any other passes its own clip on, so it reaches nodes
                // nested deep inside.
                let child_clip = if container.scrollable || container.clip_children { Some(child_rect) } else { clip };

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
                let mut cross_height = 0.0f32;

                for (_, child) in &mut container.children {
                    if !child.is_active {
                        continue;
                    }
                    if let Some((x, y)) = child.pending_position {
                        // Placed on its own (`.set_position(...)`) in the content
                        // rect - out of the flow, over later siblings.
                        child.transform.resolve_position_in_rect(x, y, &child_rect);
                    } else {
                        match direction {
                            Orientation::Vertical => {
                                child.transform.y = cursor - scroll_offset;
                                cursor += child.transform.height + gap;
                                end_extent = child.transform.y + child.transform.height;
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
                                child.transform.y = match child_anchor.vertical {
                                    Anchor::Start => content_top,
                                    Anchor::Center => content_top + (content_h - child.transform.height) / 2.0,
                                    Anchor::End => content_bottom - child.transform.height,
                                };
                            }
                        }
                        child.transform.apply_transformation();
                    }
                    child.layout(fonts, child_clip);
                    if in_flow(child) {
                        cross_height = cross_height.max(child.transform.height);
                    }
                }

                // A Start-anchored auto height grows down to where the children
                // ended up (Vertical), or to the tallest one (Horizontal).
                // No taller than its max height, if it has one (where its children
                // would end unscrolled, against it).
                if auto_height && self.transform.self_anchor.vertical == Anchor::Start {
                    let bottom = match direction {
                        Orientation::Vertical => end_extent + scroll_offset + padding.bottom,
                        Orientation::Horizontal => content_top + cross_height + padding.bottom,
                    };
                    let height = bottom - self.transform.rect.top;
                    let height = container.max_height.map_or(height, |max| height.min(max));
                    self.transform.rect.bottom = self.transform.rect.top + height;
                    self.transform.height = height;
                }
            }
        }
    }

    /// Every active node's rect in this tree, hashed - `UiLayer::update` lays
    /// out until it stops changing.
    pub(crate) fn hash_rects(&self, hasher: &mut impl std::hash::Hasher) {
        if !self.is_active {
            return;
        }
        let rect = self.transform.rect;
        for value in [rect.left, rect.top, rect.right, rect.bottom] {
            hasher.write_u32(value.to_bits());
        }
        if let UiNodeContent::Container(container) = &self.content {
            for (_, child) in &container.children {
                child.hash_rects(hasher);
            }
        }
    }

    /// Paint: this node's box, its image or where its text goes, then its
    /// children's - into its layer's batch, where they're kept until the
    /// layer changes again. `ancestor_hover_text` is a color a hovered
    /// ancestor asks every label under it to draw in (its own `.on_hover`
    /// text color), so a row lights up as a whole.
    pub(crate) fn paint(&mut self, batch: &mut LayerBatch, size: &Size, dpi_scale: f32, ancestor_hover_text: Option<Color>) {
        if !self.is_active {
            return;
        }
        let Some(current) = &self.current_style else { return };

        let mut visibility = Visibility::new(current.background_color.clone(), current.border_color.clone(), current.corner_radius, current.border_width, self.edges, current.background_blur);
        if current.background_blur > 0.0 {
            batch.uses_blur = true;
        }
        // A triangle (negative corner radius) takes its hover color from the
        // square around it, which passes that color down as text color.
        if current.corner_radius < 0.0 {
            if let Some(color) = ancestor_hover_text {
                visibility.background_color = Fill::Solid(color);
                visibility.border_color = Fill::Solid(color);
            }
        }
        let clip = Self::clip_rect_array(self.clip.as_ref());

        match &mut self.content {
            UiNodeContent::Text(label) => {
                batch.use_material(self.material.as_ref());
                Self::push_quad(batch, &self.transform, &visibility, size, dpi_scale, clip);
                let color = ancestor_hover_text.map(GlyphonColor::from).unwrap_or_else(|| current.text_color());
                label.placed = Some(TextPlacement { rect: Self::inner_rect(&self.transform, &self.padding), color, clip: self.clip });
            }
            UiNodeContent::Image(image) => {
                // Inside the padding, batched by image (see Ui::build_image_draws).
                let inner_rect = Self::inner_rect(&self.transform, &self.padding);
                // Cut to its scrollable ancestor (see `clip`) here, as the image pass has no clip of its own
                if let Some(vertices) = Self::compute_image_vertices(&inner_rect, self.clip.as_ref(), size, current.alpha, image.quarter_turns) {
                    batch.push_image(self.material.as_ref(), &image.path, image.behind, vertices);
                }
            }
            UiNodeContent::Container(container) => {
                batch.use_material(self.material.as_ref());
                Self::push_quad(batch, &self.transform, &visibility, size, dpi_scale, clip);

                // A container with its own hover text color passes it down only
                // while it's hovered, and doesn't pass a parent's through while
                // resting - so the arrow square in a row keeps its triangle's
                // color until the square itself is hovered.
                let own_hover_text = self.hover.as_ref().and_then(|style| style.text_color);
                let child_hover_text = match (self.is_hovered, own_hover_text) {
                    (true, own) => own.or(ancestor_hover_text),
                    (false, Some(_)) => None,
                    (false, None) => ancestor_hover_text,
                };
                for (_, child) in &mut container.children {
                    child.paint(batch, size, dpi_scale, child_hover_text);
                }

                // The scrollbar: a track and a thumb sized to the share of the
                // content in view. Not clipped - it's not part of the content.
                if container.scrollable && container.max_scroll > 0.0 {
                    let content_top = self.transform.rect.top + self.padding.top;
                    let content_right = self.transform.rect.right - self.padding.right;
                    let content_h = self.transform.rect.bottom - self.padding.bottom - content_top;
                    let scrollbar = container.scrollbar;
                    let bar_left = content_right - scrollbar.width;
                    let bar = |top: f32, height: f32, color: Color| {
                        let transform = UiTransform::new(bar_left, top, height, scrollbar.width);
                        let visibility = Visibility::new(Fill::Solid(color), Fill::Solid(Color::TRANSPARENT), scrollbar.width / 2.0, 0.0, BorderEdges::ALL, 0.0);
                        (transform, visibility)
                    };
                    let thumb_height = (content_h * content_h / container.content_length).max(24.0).min(content_h);
                    let thumb_top = content_top + (content_h - thumb_height) * (container.scroll_offset / container.max_scroll);
                    batch.use_material(None);
                    for (transform, visibility) in [bar(content_top, content_h, scrollbar.track), bar(thumb_top, thumb_height, scrollbar.thumb)] {
                        Self::push_quad(batch, &transform, &visibility, size, dpi_scale, Self::NO_CLIP);
                    }
                }
            }
        }
    }

    /// Debug only (`Ui::debug_bounds`): an outline at every node's rect, over
    /// the layer - unclipped, to show where scrolled-out nodes really are.
    pub(crate) fn paint_bounds(&self, batch: &mut LayerBatch, size: &Size, dpi_scale: f32) {
        if !self.is_active {
            return;
        }
        let outline = Visibility::new(Fill::Solid(Color::TRANSPARENT), Fill::Solid(Color::Rgb(255, 0, 0)), 0.0, 2.0, BorderEdges::ALL, 0.0);
        batch.use_material(None);
        Self::push_quad(batch, &self.transform, &outline, size, dpi_scale, Self::NO_CLIP);
        if let UiNodeContent::Container(container) = &self.content {
            for (_, child) in &container.children {
                child.paint_bounds(batch, size, dpi_scale);
            }
        }
    }

    /// The text of every label in this tree, where `paint` last put it, in
    /// drawing order.
    pub(crate) fn text_areas<'a>(&'a self, dpi_scale: f32, out: &mut Vec<TextArea<'a>>) {
        if !self.is_active {
            return;
        }
        match &self.content {
            UiNodeContent::Text(label) => {
                if let Some(placed) = &label.placed {
                    out.push(label.text_area(&placed.rect, dpi_scale, placed.color, placed.clip.as_ref()));
                }
            }
            UiNodeContent::Container(container) => {
                for (_, child) in &container.children {
                    child.text_areas(dpi_scale, out);
                }
            }
            UiNodeContent::Image(_) => {}
        }
    }

    /// The child positions leading to the node at `path` - see
    /// `UiLayer::get_mut`.
    pub(crate) fn route_to(&self, path: &str) -> Option<Vec<u16>> {
        let mut route = Vec::new();
        let mut node = self;
        for key in path.split('/').filter(|key| !key.is_empty()) {
            let UiNodeContent::Container(container) = &node.content else { return None };
            let index = container.children.iter().position(|(id, _)| id == key)?;
            route.push(index as u16);
            node = &container.children[index].1;
        }
        Some(route)
    }

    /// The node `route` leads to, if it still leads to `path` there (each
    /// step's id checked) - see `UiLayer::get_mut`.
    pub(crate) fn follow(&self, route: &[u16], path: &str) -> Option<&UiNode> {
        let mut node = self;
        let mut keys = path.split('/').filter(|key| !key.is_empty());
        for &index in route {
            let UiNodeContent::Container(container) = &node.content else { return None };
            let (id, child) = container.children.get(index as usize)?;
            if Some(id.as_str()) != keys.next() {
                return None;
            }
            node = child;
        }
        keys.next().is_none().then_some(node)
    }

    /// `follow`, to change it - only call with a route `follow` accepted.
    pub(crate) fn follow_mut(&mut self, route: &[u16]) -> Option<&mut UiNode> {
        let mut node = self;
        for &index in route {
            let UiNodeContent::Container(container) = &mut node.content else { return None };
            node = &mut container.children.get_mut(index as usize)?.1;
        }
        Some(node)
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

    /// The image's quad over `rect`, cut down to `clip` (the part of the
    /// texture each cut corner shows found the same way) - None when nothing of
    /// it is left inside.
    fn compute_image_vertices(rect: &Rect, clip: Option<&Rect>, screen_size: &Size, alpha: f32, quarter_turns: u8) -> Option<[ImageVertex; 4]> {
        let cut = match clip {
            Some(clip) => Rect { top: rect.top.max(clip.top), left: rect.left.max(clip.left), bottom: rect.bottom.min(clip.bottom), right: rect.right.min(clip.right) },
            None => Rect { top: rect.top, left: rect.left, bottom: rect.bottom, right: rect.right },
        };
        if cut.right <= cut.left || cut.bottom <= cut.top {
            return None;
        }
        let top = 1.0 - (cut.top / (screen_size.height as f32 / 2.0));
        let left = (cut.left / (screen_size.width as f32 / 2.0)) - 1.0;
        let bottom = 1.0 - (cut.bottom / (screen_size.height as f32 / 2.0));
        let right = (cut.right / (screen_size.width as f32 / 2.0)) - 1.0;

        // Texture corners in the same TL, BL, BR, TR order as the quad's own
        // corners below. Rotating the image one quarter turn clockwise means
        // each screen corner shows the texture corner one step further round
        // (screen TL shows texture BL, ...), hence the offset index.
        const CORNER_UVS: [[f32; 2]; 4] = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        let uv = |corner: usize| CORNER_UVS[(corner + quarter_turns as usize) % 4];
        // A point of the cut quad: how far across and down the whole image it is, blended from the four corners
        let (width, height) = ((rect.right - rect.left).max(f32::EPSILON), (rect.bottom - rect.top).max(f32::EPSILON));
        let at = |x: f32, y: f32| {
            let (fx, fy) = ((x - rect.left) / width, (y - rect.top) / height);
            let weights = [(1.0 - fx) * (1.0 - fy), (1.0 - fx) * fy, fx * fy, fx * (1.0 - fy)];
            let mut blended = [0.0; 2];
            for (corner, weight) in weights.iter().enumerate() {
                blended[0] += uv(corner)[0] * weight;
                blended[1] += uv(corner)[1] * weight;
            }
            blended
        };

        Some([
            ImageVertex { position: vector![left, top, 0.0].into(), uv: at(cut.left, cut.top), alpha },
            ImageVertex { position: vector![left, bottom, 0.0].into(), uv: at(cut.left, cut.bottom), alpha },
            ImageVertex { position: vector![right, bottom, 0.0].into(), uv: at(cut.right, cut.bottom), alpha },
            ImageVertex { position: vector![right, top, 0.0].into(), uv: at(cut.right, cut.top), alpha },
        ])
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
    /// hand-rolled shared-index scheme. Written straight into `batch`.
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

    fn push_quad(batch: &mut LayerBatch, transform: &UiTransform, visibility: &Visibility, screen_size: &Size, dpi_scale: f32, clip: [f32; 4]) {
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
        let quad = |batch: &mut LayerBatch, left: f32, top: f32, right: f32, bottom: f32, bg: [[f32; 4]; 4], bd: [[f32; 4]; 4]| {
            let base = batch.vertices.len() as u16;
            // What the shader writes, for the screen to encode (see LayerBatch::srgb)
            let (bg, bd) = if batch.srgb { (bg.map(decode_srgb), bd.map(decode_srgb)) } else { (bg, bd) };
            batch.vertices.extend_from_slice(&[
                VertexUi { position: vector![ndc_x(left), ndc_y(top), 0.0].into(), color: bg[0], rect, border_color: bd[0], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
                VertexUi { position: vector![ndc_x(left), ndc_y(bottom), 0.0].into(), color: bg[1], rect, border_color: bd[1], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
                VertexUi { position: vector![ndc_x(right), ndc_y(bottom), 0.0].into(), color: bg[2], rect, border_color: bd[2], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
                VertexUi { position: vector![ndc_x(right), ndc_y(top), 0.0].into(), color: bg[3], rect, border_color: bd[3], corner_radius, border_width, background_blur, border_edges, clip_rect: clip },
            ]);
            batch.indices.extend_from_slice(&[base, 1 + base, 2 + base, base, 2 + base, 3 + base]);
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
            return quad(batch, box_rect.left, box_rect.top, box_rect.right, box_rect.bottom, bg, bd);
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

            if direction.is_horizontal() {
                quad(batch, lo_edge, box_rect.top, hi_edge, box_rect.bottom, bg, bd);
            } else {
                quad(batch, box_rect.left, lo_edge, box_rect.right, hi_edge, bg, bd);
            }
        }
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

    /// Draws this image under the UI's boxes. A pass draws all of its boxes, then all of its images, then its
    /// text - so an image is always over every box, a fade or a panel meant to cover it included. A background
    /// picture calls this, and the boxes laid over it (a gradient, a veil) then show. Boxes under it stop
    /// showing, too: it hides what's behind it (in the page, or another layer) but for the world. No-op on
    /// other node types.
    pub fn behind_boxes(mut self) -> Self {
        if let UiNodeContent::Image(image) = &mut self.content {
            image.behind = true;
        }
        self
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
    /// fill it in, then put it in a `UiLayer`. No RON file needed - the
    /// layout pass (`layout`) doesn't care whether a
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
    /// until the layout pass runs - use `SizeValue::Pixels` there for now.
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
    /// the UI system laying a `UiLayer` out (again after a resize or
    /// `UiLayer::relayout`) - not the same thing as the layout pass (`layout`),
    /// which places children within their container's padding/gap/orientation
    /// whenever the layer changed.
    pub fn resolve(&mut self, parent_width: f32, parent_height: f32) {
        if let Some((width, height)) = self.pending_size {
            // SizeValue::Fit resolves to 0.0 on the assumption that a later pass
            // fills in the real value from children (see UiNode::layout's
            // auto_width/auto_height) - true for containers, but Text/Image nodes
            // have no such pass. Requesting Fit on one of those isn't meaningful
            // (there are no children to size to), but silently collapsing to a
            // 0-sized, invisible node is a footgun - keep whatever size the
            // constructor already measured/set instead.
            let is_container = matches!(self.content, UiNodeContent::Container(_));
            let width = if !is_container && matches!(width, SizeValue::Fit) { SizeValue::Pixels(self.transform.width) } else { width };
            // A label's `Fit` height wraps its text at its width and grows with its lines (see `Label::fit_height`)
            // - only with a width to wrap at: a `Fit` one is as long as the text, on one line
            if let (UiNodeContent::Text(label), SizeValue::Fit, false) = (&mut self.content, height, matches!(width, SizeValue::Fit)) {
                if !label.fit_height {
                    label.fit_height = true;
                    // Inside its padding: the text's own height, centred in the box inside the padding (see
                    // `Label::vertical_positioning_in_rect`) - the padding's added back as it's laid out
                    label.single_height = (self.transform.height - self.padding.top - self.padding.bottom).max(0.0);
                }
            }
            let height = if !is_container && matches!(height, SizeValue::Fit) { SizeValue::Pixels(self.transform.height) } else { height };
            self.transform.resolve_size(width, height, parent_width, parent_height);
        }
        if let Some((x, y)) = self.pending_position {
            self.transform.resolve_position(x, y, parent_width, parent_height);
        } else {
            // resolve_position is what syncs `rect` (the actual field layout and
            // rendering read - see UiNode::layout/compute_vertices) from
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
            // content_w/content_h the layout pass uses (see
            // UiNode::layout) for the exact same reason: a child sized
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
    /// `Style`, applied by `restyle` while it's hovered) - works on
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
    /// - CSS's `:active`, applied by `restyle` while it's pressed,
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

    /// Mutates this node's hover style in place - the runtime counterpart of `.on_hover(...)`, as
    /// `update_style` is of the resting style. Starts the closure from the hover style it has now (an empty
    /// one if it has none), so it changes just what it sets: a selected row can keep its hover from
    /// overriding its selected look, and give it back when it's not selected any more.
    pub fn update_hover_style(&mut self, build: impl FnOnce(Style) -> Style) {
        let before = self.hover.clone();
        let hover = build(self.hover.take().unwrap_or_default());
        if before.as_ref() != Some(&hover) {
            self.mark_look();
        }
        self.hover = Some(hover);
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
    /// (see engine::core::shader_library), engine/ui otherwise. Its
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

    /// Puts `value` in this text input, the caret at its end and nothing
    /// selected (shown from its next input pass) - no-op if it isn't one.
    pub fn set_input_value(&mut self, value: &str) {
        if let Some(input) = self.text_input.as_deref_mut() {
            input.set_value(value);
            self.mark_look();
        }
    }

    /// Whether this text input has focus (is being typed into) - false if it
    /// isn't one.
    pub fn is_input_focused(&self) -> bool {
        self.text_input.as_ref().is_some_and(|input| input.focused)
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
    /// `layout`) - its own size already comes from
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
    /// `layout`'s Container branch for the actual
    /// scroll/clip/scrollbar logic. No-op if this node isn't a container.
    pub fn set_scrollable(mut self, scrollable: bool) -> Self {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.scrollable = scrollable;
        }
        self
    }

    /// The tallest this container grows to with a `Fit` height, in UI units -
    /// past it, a scrollable one (see `set_scrollable`) scrolls through the
    /// rest, so a card is as tall as what's in it up to where it'd run off
    /// the screen. No-op if this node isn't a container.
    pub fn set_max_height(mut self, max: f32) -> Self {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.max_height = Some(max);
        }
        self
    }

    /// How far this scrollable container is scrolled, in UI units (0.0 for
    /// one that isn't) - to put it back where it was in a rebuilt tree (see
    /// `set_scroll_offset`).
    pub fn scroll_offset(&self) -> f32 {
        match &self.content {
            UiNodeContent::Container(container) => container.scroll_target,
            _ => 0.0,
        }
    }

    /// Scrolls this scrollable container to `offset` at once, kept within
    /// what it can scroll at its next layout. No-op if this node isn't a
    /// container.
    pub fn set_scroll_offset(&mut self, offset: f32) {
        if let UiNodeContent::Container(container) = &mut self.content {
            container.scroll_offset = offset.max(0.0);
            container.scroll_target = offset.max(0.0);
        }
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
        assert_eq!(node.take_changes(), Changes { layout: false, look: true, structure: false });

        node.set_width(40.0);
        assert_eq!(node.take_changes(), Changes { layout: true, look: false, structure: false });

        let label = node.as_container_mut().unwrap().child_mut("label").unwrap().as_label_mut().unwrap();
        label.set_text_with(&mut fonts(), "a");
        assert_eq!(node.take_changes(), Changes::default());
        let label = node.as_container_mut().unwrap().child_mut("label").unwrap().as_label_mut().unwrap();
        label.set_text_with(&mut fonts(), "b");
        assert!(node.take_changes().layout, "a child's text counts for the tree");

        node.as_container_mut().unwrap().set_children(Vec::new());
        assert_eq!(node.take_changes(), Changes { layout: true, look: false, structure: true });
    }

    #[test]
    fn a_transition_settles() {
        let mut node = UiNode::container().set_transition(100.0);
        node.animate(0.016);
        node.take_changes();
        assert!(!node.moving, "the first frame snaps to its style");

        node.update_style(|style| style.set_background_color(Color::WHITE));
        node.animate(0.016);
        assert!(node.moving);
        let mut frames = 0;
        while node.moving {
            node.animate(0.016);
            frames += 1;
            assert!(frames < 200, "it never settled");
        }
        assert!(node.take_changes().look);
        node.animate(0.016);
        assert_eq!(node.take_changes(), Changes::default(), "settled, it does nothing");
        assert!(node.current_style.as_ref().unwrap().background_color == Fill::Solid(Color::WHITE));
    }

    #[test]
    fn painting_twice_gives_the_same_batch() {
        let mut fonts = fonts();
        let mut node = UiNode::container()
            .set_padding(4.0)
            .set_background_color(Color::WHITE)
            .set_child("a", UiNode::label_with(&mut fonts, "a", None, None))
            .set_child("b", UiNode::container().set_size(SizeValue::Pixels(10.0), SizeValue::Pixels(10.0)));
        node.resolve(800.0, 600.0);
        node.animate(0.016);
        node.measure_fit();
        node.layout(&mut fonts, None);
        let size = Size { width: 800, height: 600 };
        let mut first = LayerBatch::default();
        node.paint(&mut first, &size, 1.0, None);
        let mut second = LayerBatch::default();
        node.paint(&mut second, &size, 1.0, None);
        assert_eq!(first.indices, second.indices);
        assert!(!first.vertices.is_empty());
        assert_eq!(bytemuck::cast_slice::<_, u8>(&first.vertices), bytemuck::cast_slice::<_, u8>(&second.vertices));
        assert_eq!(first.runs.len(), 1, "one material, one run");
    }

    #[test]
    fn a_material_is_kept_once_and_runs_join() {
        let custom = || UiNode::container().set_size(SizeValue::Pixels(4.0), SizeValue::Pixels(4.0)).set_material(Material::shader("custom"));
        let mut node = UiNode::container().set_child("a", custom()).set_child("b", custom());
        node.resolve(100.0, 100.0);
        node.animate(0.016);
        node.measure_fit();
        node.layout(&mut fonts(), None);
        let mut batch = LayerBatch::default();
        node.paint(&mut batch, &Size { width: 100, height: 100 }, 1.0, None);
        assert_eq!(batch.materials.len(), 2, "engine/ui and custom");
        assert_eq!(batch.runs, vec![(0, 0), (6, 1)], "the two custom boxes share a run");
        assert_eq!(batch.indices.len(), 18);
    }

    #[test]
    fn get_mut_remembers_the_way_and_follows_changes() {
        let mut fonts = fonts();
        let mut layer = crate::ui::layer::UiLayer::new(UiNode::container()
            .set_child("panel", UiNode::container()
                .set_child("a", UiNode::label_with(&mut fonts, "a", None, None))
                .set_child("b", UiNode::label_with(&mut fonts, "b", None, None))));
        assert_eq!(layer.label_mut("panel/b").unwrap().text(), "b");
        assert_eq!(layer.label_mut("panel/b").unwrap().text(), "b", "found again by its remembered way");

        // "b" moves to the front - the remembered way leads to "a" now.
        let panel = layer.container_mut("panel").unwrap();
        let mut children = std::mem::take(&mut panel.children);
        children.reverse();
        panel.set_children(children);
        assert_eq!(layer.label_mut("panel/b").unwrap().text(), "b");
        assert_eq!(layer.get("panel/a").and_then(UiNode::as_label).unwrap().text(), "a");
        assert!(layer.get_mut("panel/c").is_none());
        assert!(layer.get_mut("").is_some(), "the root");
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
