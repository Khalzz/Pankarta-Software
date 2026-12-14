//! The UI's text: two glyphon renderers (the main layers, the on-top
//! ones) over one glyph atlas, and the key that lets a frame skip
//! preparing text that didn't change (see docs/ui_rendering.md).

use glyphon::{SwashCache, TextAtlas, TextRenderer};

pub struct TextRendering {
    pub text_renderer: TextRenderer,
    // A second, independent TextRenderer for the on-top pass (a modal,
    // currently) - glyphon's TextRenderer::prepare() clears and rebuilds its
    // *entire* internal batch on every call (see its own source), so calling it
    // twice in one frame on the SAME renderer would wipe out the first batch
    // rather than layering with it. Two renderers, prepared+rendered as two
    // separate draw calls in the right order (see App::prepare_ui_content /
    // App::render_ui_pass), is what actually lets a modal's own text render
    // above a panel's text instead of every node's text always landing in one
    // shared, unordered-relative-to-quads final pass. Shares text_cache/
    // font_system/text_atlas with the main renderer - those are just glyph
    // rasterization/atlas caches, not per-frame batch state, so there's nothing
    // to duplicate there.
    pub text_renderer_on_top: TextRenderer,
    pub text_cache: SwashCache,
    pub text_atlas: TextAtlas,
    /// The screen's size in pixels, as glyphon reads it - kept up by
    /// `Ui::resize_blur_binding`.
    pub viewport: glyphon::Viewport,
    /// What the atlas and viewport were made from.
    pub(crate) _cache: glyphon::Cache,
    /// What each renderer (main, on top) was last prepared with - see
    /// `text_areas_key`. The same again: its prepare is skipped.
    pub prepared: [Option<u64>; 2],
}
/// Everything glyphon's `prepare` reads from `areas` that can change between
/// frames - each buffer's text, font, size and layout settings, and where and
/// how it's drawn - hashed. Two frames with the same key prepare the same
/// glyphs, so the second one's prepare can be skipped (see docs/ui_rendering.md).
pub(crate) fn text_areas_key(areas: &[glyphon::TextArea]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let float = |hasher: &mut std::collections::hash_map::DefaultHasher, value: f32| value.to_bits().hash(hasher);
    areas.len().hash(&mut hasher);
    for area in areas {
        let buffer = area.buffer;
        let metrics = buffer.metrics();
        float(&mut hasher, metrics.font_size);
        float(&mut hasher, metrics.line_height);
        let (width, height) = buffer.size();
        width.map(f32::to_bits).hash(&mut hasher);
        height.map(f32::to_bits).hash(&mut hasher);
        let scroll = buffer.scroll();
        scroll.line.hash(&mut hasher);
        float(&mut hasher, scroll.vertical);
        float(&mut hasher, scroll.horizontal);
        std::mem::discriminant(&buffer.wrap()).hash(&mut hasher);
        buffer.lines.len().hash(&mut hasher);
        for line in &buffer.lines {
            line.text().hash(&mut hasher);
            line.align().map(|align| std::mem::discriminant(&align)).hash(&mut hasher);
            let attrs = line.attrs_list();
            attrs.defaults().hash(&mut hasher);
            for (range, span) in attrs.spans_iter() {
                range.hash(&mut hasher);
                span.hash(&mut hasher);
            }
        }
        float(&mut hasher, area.left);
        float(&mut hasher, area.top);
        float(&mut hasher, area.scale);
        let bounds = area.bounds;
        (bounds.left, bounds.top, bounds.right, bounds.bottom).hash(&mut hasher);
        area.default_color.0.hash(&mut hasher);
        area.custom_glyphs.len().hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::text_areas_key;
    use glyphon::{Attrs, Buffer, Color, FontSystem, Metrics, Shaping, TextArea, TextBounds};

    fn area(buffer: &Buffer, left: f32) -> TextArea<'_> {
        TextArea { buffer, left, top: 0.0, scale: 1.0, bounds: TextBounds::default(), default_color: Color::rgb(255, 255, 255), custom_glyphs: &[] }
    }

    #[test]
    fn text_areas_key_changes_with_what_is_drawn() {
        // Its own font system, with one font - the UI's is shared by tests running at once.
        let mut database = glyphon::fontdb::Database::new();
        database.load_font_data(include_bytes!("../../../assets/fonts/Inter-Regular.ttf").to_vec());
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(16.0, 20.0));
        buffer.set_text(&mut fonts, "shadows 0.4 ms", &Attrs::new(), Shaping::Advanced);
        let key = text_areas_key(&[area(&buffer, 10.0)]);
        assert_eq!(key, text_areas_key(&[area(&buffer, 10.0)]));
        assert_ne!(key, text_areas_key(&[area(&buffer, 11.0)]));
        assert_ne!(key, text_areas_key(&[]));
        buffer.set_text(&mut fonts, "shadows 0.5 ms", &Attrs::new(), Shaping::Advanced);
        assert_ne!(key, text_areas_key(&[area(&buffer, 10.0)]));
    }
}
