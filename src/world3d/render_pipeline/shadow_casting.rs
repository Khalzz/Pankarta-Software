//! The shadow pass's casting side: the pipelines models are drawn into the
//! sun's shadow maps with, and which casters held still this frame. The maps
//! themselves, and where each cascade's box is, are the environment's (see
//! environment::shadows).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::core::texture::Texture;
use crate::world3d::instance_management::InstanceRaw;
use crate::world3d::models::model::{ModelVertex, Vertex};

/// What models cast shadows with, and which of them held still.
pub(crate) struct ShadowCasting {
    /// What most meshes cast with: depth only - and one whose texture cuts
    /// its shape out (alpha mode Mask) with what's see-through left out.
    pub(crate) depth_pipeline: wgpu::RenderPipeline,
    pub(crate) cutout_pipeline: wgpu::RenderPipeline,
    /// The casters that held still this frame (which, where, what they're
    /// drawn with) - their maps are drawn again when it changes (see
    /// App::write_instance_buffers).
    pub(crate) still_casters: u64,
    /// Every drawn node's pose (position, rotation, scale), and every drawn
    /// model's meshes' places on it as one number, last frame - what tells a
    /// still caster from a moving one.
    pub(crate) poses: rustc_hash::FxHashMap<String, Held<[f32; 10]>>,
    pub(crate) meshes: HashMap<String, Held<u64>>,
}

impl ShadowCasting {
    /// `model_layout` is the model pipelines' (the mesh's texture, the
    /// camera, the mesh's transform, the light) - the shadow pass is bound
    /// the same way. `bias`: see `shadow_bias`.
    pub(crate) fn new(device: &wgpu::Device, model_layout: &wgpu::PipelineLayout, bias: wgpu::DepthBiasState) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow_depth"),
            source: wgpu::ShaderSource::Wgsl(crate::world3d::models::model::with_part_poses(include_str!("../../shaders/materials/shadow_depth.wgsl")).into()),
        });
        Self {
            depth_pipeline: create_shadow_pipeline(device, "shadow_depth", model_layout, &module, None, bias),
            cutout_pipeline: create_shadow_pipeline(device, "shadow_cutout", model_layout, &module, Some("fs_cutout"), bias),
            still_casters: 0,
            meshes: HashMap::new(),
            poses: Default::default(),
        }
    }
}

/// How long something has to hold still to be drawn with the still casters.
/// More than a frame: what's moved by a fixed step holds still for the frames
/// between two steps, and every change of sides draws the still maps again.
const STILL_AFTER: Duration = Duration::from_millis(200);

/// A value, and since when it's been the same.
pub(crate) struct Held<T> {
    pub value: T,
    since: Instant,
}

impl<T: PartialEq> Held<T> {
    /// `value` this frame, after `last` the frame before.
    pub fn next(last: Option<&Self>, value: T, now: Instant) -> Self {
        let since = last.filter(|last| last.value == value).map_or(now, |last| last.since);
        Self { value, since }
    }

    /// `next`, in place.
    pub fn update(&mut self, value: T, now: Instant) {
        if self.value != value {
            self.value = value;
            self.since = now;
        }
    }

    pub fn is_still(&self, now: Instant) -> bool {
        now.duration_since(self.since) >= STILL_AFTER
    }

    /// When it counts as still, if it stays the same.
    pub fn still_at(&self) -> Instant {
        self.since + STILL_AFTER
    }
}

/// The most the slope bias pushes a face back - see create_shadow_pipeline.
const SHADOW_BIAS_CLAMP: f32 = 0.00005;

/// How far the slope bias pushes a face back, in texels of its own map along
/// its slope. Half a texel: what a texel's depth (taken at its centre) can be
/// off from the surface at any point in it. The rest is the reading shader's
/// (standard_template.wgsl's cascade_shadow): it lifts the point a texel's
/// slope toward the sun for the 2x2 texels each read blends, and compares
/// every read further out at the surface's own depth there.
///
/// It was 2 - so every surface was pushed 3 texels' slope in all, twice what
/// it needs. In a fine map that's well under a millimeter and didn't show; in
/// a coarse one (~2.5 mm texels, a cockpit at 2048 read past its first map)
/// it's a centimeter or two on a sloped face, the size of a cockpit's bezels,
/// rails and edges - their shadows smudged or went.
const SHADOW_SLOPE_TEXELS: f32 = 0.5;

/// A shadow pass pipeline: drawn with `layout` (the model pipelines'), from
/// `module`'s `vs_main`, and `fragment` if any (none: depth only). Both
/// sides of every face: a double-sided mesh casts like it's drawn, and a
/// single-sided one seen from behind by the sun (a plane's underside) still
/// casts. The slope bias pushes faces the sun sees edge-on back a little, so
/// they don't shadow themselves in stripes (the shader's own offsets do the
/// rest) - but never more than SHADOW_BIAS_CLAMP: unclamped, a face the sun
/// sees nearly edge-on (a box's side under a high sun) goes back so far it
/// stops casting, and light leaks in a bright band around the shadows of
/// what's close to the surface it falls on. `bias` is `shadow_bias`'s.
pub(crate) fn create_shadow_pipeline(device: &wgpu::Device, label: &str, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule, fragment: Option<&str>, bias: wgpu::DepthBiasState) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState { module, entry_point: Some("vs_main"), buffers: &[ModelVertex::desc(), InstanceRaw::desc()], compilation_options: Default::default() },
        fragment: fragment.map(|entry_point| wgpu::FragmentState { module, entry_point: Some(entry_point), targets: &[], compilation_options: Default::default() }),
        primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: Texture::DEPTH_FORMAT,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias,
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

/// The shadow pass's depth bias on a GPU that can (`can_clamp`) or can't
/// clamp it (wgpu's OpenGL backend - see docs/graphics_backend.md). Where it
/// can't, there's no slope bias at all: unclamped it leaks light (see
/// create_shadow_pipeline), so only the constant part stays.
pub(crate) fn shadow_bias(can_clamp: bool) -> wgpu::DepthBiasState {
    if can_clamp {
        // The clamp is in depth (0..1 across the map's box, which runs
        // CASTER_REACH and RECEIVER_REACH plus the box's own size along
        // the sun - 210 to ~610 m): about 1 to 3 cm.
        wgpu::DepthBiasState { constant: 1, slope_scale: SHADOW_SLOPE_TEXELS, clamp: SHADOW_BIAS_CLAMP }
    } else {
        wgpu::DepthBiasState { constant: 1, slope_scale: 0.0, clamp: 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caster_moved_by_a_fixed_step_is_never_still_between_steps() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut held = Held::next(None, 0, start);
        for ms in (0..1000).step_by(3) {
            held = Held::next(Some(&held), ms / 16, at(ms));
            assert!(!held.is_still(at(ms)));
        }
        held = Held::next(Some(&held), 999, at(1000));
        held = Held::next(Some(&held), 999, at(1100));
        assert!(!held.is_still(at(1100)));
        held = Held::next(Some(&held), 999, at(1200));
        assert!(held.is_still(at(1200)));
    }
}
