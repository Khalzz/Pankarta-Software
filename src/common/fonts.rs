//! The engine's fonts: one font system that every piece of text is shaped
//! with (UI labels, 3D/2D `Text`, gizmo text), `Font` to pick a typeface,
//! and `text_width` to measure a line.
//!
//! The `_with` variants take the font system explicitly - for code that
//! already holds it (the UI's drawing pass).

use std::sync::{LazyLock, Mutex, MutexGuard, TryLockError};

use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight};

/// The size text is drawn at when nothing sets one.
pub const DEFAULT_FONT_SIZE: f32 = 20.0;
/// A line's height, as a multiple of the font size.
pub(crate) const LINE_HEIGHT_RATIO: f32 = 1.2;

/// The fonts every piece of text is shaped with - one for the whole
/// engine, so building UI (`text("Hi", ..)`, `label.set_text(..)`) needs
/// nothing passed in. The engine's own fonts are loaded the first time it's
/// used.
static FONT_SYSTEM: LazyLock<Mutex<FontSystem>> = LazyLock::new(|| {
    let mut font_system = FontSystem::new();
    font_system.db_mut().load_font_data(include_bytes!("../../assets/fonts/Inter-Thin.ttf").to_vec());
    // Regular weight of the same family, for labels that ask for it by
    // name (`Font { family: Some("Inter"), .. }`) - loading it doesn't
    // change what the default sans-serif labels resolve to.
    font_system.db_mut().load_font_data(include_bytes!("../../assets/fonts/Inter-Regular.ttf").to_vec());
    Mutex::new(font_system)
});

/// The shared font system (see `FONT_SYSTEM`), for as long as the guard
/// lives. Taken once per call that shapes text - never while it's already
/// held (the UI's drawing pass holds it, and hands it down instead): that
/// would wait on itself forever, so it panics saying so.
pub(crate) fn font_system() -> MutexGuard<'static, FontSystem> {
    match FONT_SYSTEM.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => panic!("the font system is already in use - text was changed from inside the UI's own drawing pass"),
    }
}

const BASE_FONT: Family = Family::SansSerif;

/// Which typeface a label shapes its text with. The default - the generic
/// sans-serif family at regular weight - is what every label used before
/// this existed (on Windows that resolves to Segoe UI). A named `family` must
/// be loaded into the `FontSystem` (see `Ui::new`), or it falls back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub family: Option<&'static str>,
    pub weight: Weight,
}

impl Default for Font {
    fn default() -> Self {
        Self { family: None, weight: Weight::NORMAL }
    }
}

impl Font {
    pub(crate) fn attrs(&self) -> Attrs<'static> {
        let family = match self.family {
            Some(name) => Family::Name(name),
            None => BASE_FONT,
        };
        Attrs::new().family(family).weight(self.weight)
    }
}
// Shared by `measure_or` (always measures at DEFAULT_FONT_SIZE) and
// `Label::natural_width_at` (measures at whatever font_size is passed in) - a
// scratch buffer, discarded after reading back its shaped, unwrapped line width,
// so this never disturbs the caller's own buffer/shaping state. Width is left
// unbounded (`None`) rather than passed through from the real box - wrapping is
// off (`Wrap::None`) regardless, but an unbounded width is what actually reports
// the text's true natural size instead of whatever the (possibly wrong, that's
// the point of calling this) current box width would clip it to.
/// How wide `text` is on one line at `font_size` in `font` (px) - for
/// sizing something to fit it.
pub fn text_width(text: &str, font_size: f32, font: Font) -> f32 {
    natural_line_width(&mut font_system(), text, font_size, font)
}

/// `text_width`, with the font system already in hand.
pub(crate) fn text_width_with(font_system: &mut FontSystem, text: &str, font_size: f32, font: Font) -> f32 {
    natural_line_width(font_system, text, font_size, font)
}

pub(crate) fn natural_line_width(font_system: &mut FontSystem, text: &str, font_size: f32, font: Font) -> f32 {
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, font_size * LINE_HEIGHT_RATIO));
    buffer.set_size(font_system, None, Some(font_size * LINE_HEIGHT_RATIO));
    buffer.set_text(font_system, text, &font.attrs(), Shaping::Advanced);
    buffer.set_wrap(font_system, glyphon::Wrap::None);
    buffer.shape_until_scroll(font_system, true);
    buffer.layout_runs().fold(0.0f32, |w, run| run.line_w.max(w))
}

