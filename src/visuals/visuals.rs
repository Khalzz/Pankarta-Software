//! `Visuals` (`app.visuals`): what nodes draw besides their models - 2D
//! shapes, text and lines (see visuals::node_visuals) - and the game's named
//! line and text sets (see visuals::render_sets).

use crate::core::gpu::Gpu;
use crate::visuals::node_visuals::NodeVisuals;
use crate::visuals::render_sets::RenderSets;
use crate::visuals::shapes_2d::Shapes2D;

pub struct Visuals {
    /// 2D nodes' shapes, refilled each frame (see App::prepare_node_visuals).
    pub shapes_2d: Shapes2D,
    /// Nodes' text and lines, refilled each frame (see visuals::node_visuals).
    pub(crate) node_visuals: NodeVisuals,
    /// The line and text sets the frame plan's steps draw - the active
    /// scene's, registered in its start, dropped on a scene change (see
    /// visuals::render_sets).
    pub render_sets: RenderSets,
}

impl Visuals {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        Self {
            shapes_2d: Shapes2D::new(&gpu.device, gpu.config.format),
            node_visuals: Default::default(),
            render_sets: Default::default(),
        }
    }
}
