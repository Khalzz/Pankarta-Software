//! The `UiNodeContent::Text` payload - deliberately thin, since color/font_size/
//! alignment/alpha all live on the owning `UiNode`'s `Style` instead (see
//! `UiNode.style`/`.hover`), resolved fresh every relevant frame in
//! `node_content_preparation`. That's what lets a hover override apply uniformly to
//! every content type without `Label` needing its own copy/restore logic.
//!
//! Text is shaped with the engine's one font system (see
//! `common::fonts`), so nothing here needs one passed in:
//! - `set_text(text)` - changes the displayed text in place (a no-op if it's
//!   unchanged); `get_text_width` reads back the shaped result.
//! - `set_font(font)` - which typeface/weight to shape with (see `Font`);
//!   unlike size/color it lives here, since it's rarely changed and never
//!   hover-driven.
//!
//! The `_with` variants take the font system explicitly - for the UI's own
//! drawing pass, which already holds it.

use glyphon::{cosmic_text::Align, Buffer, Color, FontSystem, Metrics, Shaping, TextArea, TextBounds};

use crate::common::fonts::{natural_line_width, Font, DEFAULT_FONT_SIZE, LINE_HEIGHT_RATIO};
use crate::ui::ui_transform::Rect;

// Deliberately more generous than LINE_HEIGHT_RATIO - purely clip headroom for
// min_height_for_font_size (below), doesn't touch the actual rendered line
// spacing (see apply_style). A box sized to exactly one line's rendered height
// leaves zero margin, and descenders (e.g. the "j" in "Project") sit close
// enough to the bottom of that nominal line box that they still got clipped by
// this label's own TextBounds (see `bounds` below, which is exactly this box) -
// a bare 1:1 fit isn't actually safe in practice.
const MIN_HEIGHT_RATIO: f32 = 1.5;
// Auto-height fallback for a single line of text - generous enough for
// DEFAULT_FONT_SIZE without clipping. A larger custom font_size needs more than
// this flat value gives, which is what min_height_for_font_size (below) is for
// - see UiNode::set_font_size, the only place that reads it.
const AUTO_HEIGHT: f32 = 28.0;

// A box shorter than one line at `font_size` clips text instead of showing it -
// this label's own box doubles as its TextBounds clip rect (see `bounds` below),
// so a box sized for DEFAULT_FONT_SIZE (e.g. the AUTO_HEIGHT default) no longer
// fits once a larger font_size is set. UiNode::set_font_size grows the box up to
// this if it's currently smaller, rather than leaving it to clip silently.
pub fn min_height_for_font_size(font_size: f32) -> f32 {
    font_size * MIN_HEIGHT_RATIO
}

#[derive(Debug)]
pub struct TextWidth {
    pub width: f32,
    pub buffer_width: f32,
}

pub struct Label {
    pub(crate) buffer: Buffer,
    text: String,
    font: Font,
    /// Its width was measured from its text (no width given) - so a later
    /// font or size change measures it again, smaller as well as bigger (see
    /// UiNode::set_font_size). A width given stays, only ever growing.
    pub(crate) auto_width: bool,
    // Its text or font changed since the UI last looked (see
    // `UiNode::take_changes`).
    changed: bool,
}

impl Label {
    /// Resolves a label's box size, auto-measuring whichever dimension the caller
    /// left as `None`. Width is measured from the text's own natural (unwrapped)
    /// layout; height just falls back to `AUTO_HEIGHT` (see its doc comment for why
    /// auto height doesn't attempt to support multi-line text).
    pub(crate) fn measure_or(font_system: &mut FontSystem, text: &str, width: Option<f32>, height: Option<f32>) -> (f32, f32) {
        let resolved_height = height.unwrap_or(AUTO_HEIGHT);
        let resolved_width = match width {
            Some(w) => w,
            None => natural_line_width(font_system, text, DEFAULT_FONT_SIZE, Font::default()),
        };
        (resolved_width, resolved_height)
    }

    /// Builds the buffer at `DEFAULT_FONT_SIZE` with no particular alignment set -
    /// `node_content_preparation` calls `apply_style` before this label is ever
    /// rendered, so the real font size/alignment (from the owning UiNode's resolved
    /// Style) takes over before anyone sees this initial state.
    pub(crate) fn new(font_system: &mut FontSystem, text: &str, width: f32, height: f32) -> Self {
        let mut buffer = Buffer::new(font_system, Metrics::new(DEFAULT_FONT_SIZE, DEFAULT_FONT_SIZE * LINE_HEIGHT_RATIO));

        buffer.set_size(font_system, Some(width), Some(height));
        buffer.set_text(font_system, text, &Font::default().attrs(), Shaping::Advanced);
        buffer.set_wrap(font_system, glyphon::Wrap::None);
        buffer.shape_until_scroll(font_system, true);

        Self { buffer, text: text.to_owned(), font: Font::default(), auto_width: false, changed: true }
    }

    /// The text shown.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The typeface/weight it's shaped with.
    pub fn font(&self) -> Font {
        self.font
    }

    /// Switches the typeface/weight and re-shapes the current text with it.
    pub fn set_font(&mut self, font: Font) {
        self.set_font_with(&mut crate::common::fonts::font_system(), font);
    }

    /// `set_font`, with the font system already in hand.
    pub(crate) fn set_font_with(&mut self, font_system: &mut FontSystem, font: Font) {
        if font != self.font {
            self.changed = true;
            self.font = font;
            self.buffer.set_text(font_system, &self.text, &font.attrs(), Shaping::Advanced);
            self.buffer.shape_until_scroll(font_system, true);
        }
    }

    /// This label's own natural (unwrapped) line width if it were shaped at
    /// `font_size` instead of whatever it's currently using - see
    /// `UiNode::set_font_size`, which grows the node's box to at least this
    /// whenever the box is currently narrower (e.g. still sized for whatever
    /// font_size/width it had before, most commonly `DEFAULT_FONT_SIZE`'s natural
    /// width from `measure_or`). Doesn't touch `self.buffer` - see
    /// `natural_line_width`.
    pub(crate) fn natural_width_at(&self, font_system: &mut FontSystem, font_size: f32) -> f32 {
        natural_line_width(font_system, &self.text, font_size, self.font)
    }

    /// Re-shapes this label's buffer at `font_size`/`align` - called fresh every
    /// applicable frame (see `UiNode::node_content_preparation`) from whatever the
    /// owning node's resolved `Style` says this frame (its own, or hover-
    /// overridden), so leaving hover naturally re-shapes back to the resting value
    /// next frame - no restore bookkeeping needed.
    pub(crate) fn apply_style(&mut self, font_system: &mut FontSystem, font_size: f32, align: Align) {
        self.buffer.set_metrics(font_system, Metrics::new(font_size, font_size * LINE_HEIGHT_RATIO));
        self.buffer.lines.iter_mut().for_each(|line| {
            line.set_align(Some(align));
        });
        self.buffer.shape_until_scroll(font_system, true);
    }

    // `dpi_scale` (pixel_size / points size, see Window) - everything
    // else in this codebase (UiTransform/Rect, mouse position, this label's own
    // parent_rect) is in points, but glyphon's Resolution/TextArea coordinate
    // space is real backing pixels (see glyphon::Resolution's own doc comment:
    // "the width/height of the screen in pixels") - left/top/bounds have to be
    // converted to that space here, and `scale` set to the same factor so
    // glyphs actually rasterize at the display's real pixel density instead of
    // just being scaled-up points-resolution glyphs (blurry on a Retina
    // display). Without this, text renders squeezed into whatever fraction of
    // the real screen points-space is of pixel-space (e.g. a quarter of the
    // screen, top-left, at a typical 2x HiDPI scale).
    pub fn text_area(&self, parent_rect: &Rect, dpi_scale: f32, color: Color, clip_rect: Option<&Rect>) -> TextArea<'_> {
        let text_width = self.get_text_width();
        let TextWidth { width, buffer_width } = text_width;

        let text_overlap = if width > buffer_width {
            width - buffer_width
        } else {
            0.0
        };

        TextArea {
            buffer: &self.buffer,
            left: (parent_rect.left - text_overlap) * dpi_scale,
            top: self.vertical_positioning_in_rect(parent_rect) * dpi_scale,
            scale: dpi_scale,
            bounds: self.bounds(parent_rect, clip_rect, dpi_scale),
            default_color: color,
            custom_glyphs: &[],
        }
    }

    pub fn get_text_width(&self) -> TextWidth {
        let width_buffer = self.buffer.size().0.unwrap_or(0.0);

        TextWidth {
            width: self.buffer.layout_runs().fold(0.0, |width, run| run.line_w.max(width)),
            buffer_width: width_buffer,
        }
    }

    // Intersected with clip_rect (this label's tightest scrollable ancestor's
    // own content rect, if any - see UiNode::set_scrollable/
    // node_content_preparation's clip_rect) rather than just this label's own
    // rect - glyphon already clips every glyph to TextBounds on its own, so a
    // scrolled-out label's text needs no shader-side work, unlike the
    // background/border quads (see ui_template.wgsl's clip discard).
    fn bounds(&self, rect: &Rect, clip_rect: Option<&Rect>, dpi_scale: f32) -> TextBounds {
        let left = rect.left.max(clip_rect.map_or(f32::MIN, |c| c.left));
        let top = rect.top.max(clip_rect.map_or(f32::MIN, |c| c.top));
        let right = rect.right.min(clip_rect.map_or(f32::MAX, |c| c.right));
        let bottom = rect.bottom.min(clip_rect.map_or(f32::MAX, |c| c.bottom));
        TextBounds {
            left: (left * dpi_scale) as i32,
            top: (top * dpi_scale) as i32,
            right: (right * dpi_scale) as i32,
            bottom: (bottom * dpi_scale) as i32,
        }
    }

    fn vertical_positioning_in_rect(&self, rect: &Rect) -> f32 {
        (rect.bottom - (rect.bottom - rect.top) / 2.0) - (self.buffer.metrics().line_height / 2.0)
    }

    /// Shows `text` instead - a no-op if it's what's shown already. Its box
    /// stays the size it is (see `UiNode::set_size` for a fixed width that
    /// fits longer text).
    pub fn set_text(&mut self, text: impl AsRef<str>) {
        let text = text.as_ref();
        if text != self.text {
            self.set_text_with(&mut crate::common::fonts::font_system(), text);
        }
    }

    /// Whether its text or font changed since the last call, which clears it.
    #[cfg_attr(not(test), allow(dead_code))] // read by the layer update, see docs/ui.md
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// `set_text`, with the font system already in hand.
    pub(crate) fn set_text_with(&mut self, font_system: &mut FontSystem, text: &str) {
        if text != self.text {
            self.changed = true;
            self.text = text.to_owned();
            self.buffer.set_text(font_system, text, &self.font.attrs(), Shaping::Advanced);
        }
    }
}
