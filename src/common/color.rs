//! `Color`: how a color is given anywhere in the engine (UI, lines,
//! materials, gizmos...), and its conversions to what each place needs:
//! `[f32; 4]` for shaders and vertices, `glyphon::Color` for UI text.

use crate::utils::lerps::lerp;
use glyphon::Color as GlyphonColor;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    /// 0..=255 per channel, fully opaque.
    Rgb(u8, u8, u8),
    /// 0..=255 per channel, including alpha.
    Rgba(u8, u8, u8, u8),
    /// `"RRGGBB"` or `"RRGGBBAA"`, with or without a leading `#` - CSS-style hex.
    /// Parsed on every use.
    Hex(&'static str),
}

impl Color {
    pub const TRANSPARENT: Color = Color::Rgba(0, 0, 0, 0);
    pub const WHITE: Color = Color::Rgb(255, 255, 255);
    pub const BLACK: Color = Color::Rgb(0, 0, 0);

    /// The same color with just the alpha channel replaced - e.g. fading text
    /// in/out (see `UiNode::set_alpha`) without losing whatever RGB it already
    /// had, regardless of which variant it was originally specified as.
    pub fn with_alpha(&self, alpha: f32) -> Color {
        let [r, g, b, _] = self.to_rgba_u8();
        Color::Rgba(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// 0..=1 per channel, alpha last - for shaders that take colors
    /// straight (see `SdfText::push`).
    pub fn to_rgba_f32(&self) -> [f32; 4] {
        self.to_rgba_u8().map(|channel| channel as f32 / 255.0)
    }

    fn to_rgba_u8(&self) -> [u8; 4] {
        match *self {
            Color::Rgb(r, g, b) => [r, g, b, 255],
            Color::Rgba(r, g, b, a) => [r, g, b, a],
            Color::Hex(hex) => parse_hex(hex),
        }
    }
}

/// Accepts `"RRGGBB"`/`"RRGGBBAA"`, with or without a leading `#`. Panics on a
/// malformed literal instead of silently falling back to some placeholder color -
/// every call site is a hardcoded string literal (there's no user-facing/RON path
/// into this), so a bad hex string is a typo to fix at the source, not a runtime
/// condition worth handling gracefully.
fn parse_hex(hex: &str) -> [u8; 4] {
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    let channel = |range: std::ops::Range<usize>| {
        let digits = hex.get(range.clone()).unwrap_or_else(|| panic!("invalid hex color {hex:?} (missing digits at {range:?})"));
        u8::from_str_radix(digits, 16).unwrap_or_else(|_| panic!("invalid hex color {hex:?} (bad digits at {range:?})"))
    };
    match hex.len() {
        6 => [channel(0..2), channel(2..4), channel(4..6), 255],
        8 => [channel(0..2), channel(2..4), channel(4..6), channel(6..8)],
        other => panic!("invalid hex color {hex:?} - expected 6 or 8 hex digits, got {other}"),
    }
}

impl From<Color> for [f32; 4] {
    fn from(color: Color) -> Self {
        let [r, g, b, a] = color.to_rgba_u8();
        [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0]
    }
}

impl From<Color> for GlyphonColor {
    fn from(color: Color) -> Self {
        let [r, g, b, a] = color.to_rgba_u8();
        GlyphonColor::rgba(r, g, b, a)
    }
}

/// A color as `[f32; 4]` in the 0.0..=1.0 range - not the usual way to give
/// one in code (use `Color::Rgb`/`Rgba`/`Hex` for that).
impl From<[f32; 4]> for Color {
    fn from([r, g, b, a]: [f32; 4]) -> Self {
        Color::Rgba((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, (a * 255.0) as u8)
    }
}

pub(crate) fn lerp_rgba(from: [f32; 4], to: [f32; 4], t: f32) -> [f32; 4] {
    [lerp(from[0], to[0], t), lerp(from[1], to[1], t), lerp(from[2], to[2], t), lerp(from[3], to[3], t)]
}

