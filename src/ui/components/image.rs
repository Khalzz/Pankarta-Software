/// A UI node that displays a loaded texture. Deliberately thin - the actual GPU
/// texture lives in app.assets, cached by path (see ImageCache::get), not here; this
/// just remembers which cached image this node wants drawn each frame. Alpha lives
/// in the owning UiNode's Style instead (see UiNode.style/hover) - same reasoning as Label not storing its
/// own color/font_size.
pub struct ImageNode {
    pub(crate) path: String,
    /// Clockwise quarter turns (0-3) the image is drawn rotated by - a UV
    /// remap, so it costs nothing and stays pixel-exact. The node's own box
    /// isn't rotated: size it for the rotated image (e.g. width/height
    /// swapped for 1 or 3 turns). See `UiNode::rotate_image`.
    pub(crate) quarter_turns: u8,
    /// Drawn before the pass's boxes instead of after them - see `UiNode::behind_boxes`.
    pub(crate) behind: bool,
    // Its image changed since the UI last looked (see `UiNode::take_changes`).
    changed: bool,
}

impl ImageNode {
    pub fn new(path: String) -> Self {
        Self { path, quarter_turns: 0, behind: false, changed: true }
    }

    /// The image it draws, by its path in the assets folder.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Draws another image (loaded the first time it's drawn).
    pub fn set_path(&mut self, path: impl Into<String>) {
        let path = path.into();
        if path != self.path {
            self.path = path;
            self.changed = true;
        }
    }

    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}
