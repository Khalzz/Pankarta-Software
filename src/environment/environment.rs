//! The environment (`app.environment`): the light and what's around the
//! world - the sky drawn behind everything, the ambient light, the sun's
//! shadows - for every scene, until it's set again. The sun itself is a node
//! (a directional `Light`). Every frame it fills the light slot
//! (`app.frame.light`) that everything lit reads (see environment::lighting).

use crate::core::gpu::Gpu;
use crate::environment::shadows::{ShadowRender, Shadows};
use crate::environment::sky::{prepare_sky, PreparedSky, Sky};

/// The environment's debug views, each off by default:
///
///     app.environment.debug.shadows = true;         // the sun's shadow maps, nearest first, bottom left
///     app.environment.debug.shadow_cascades = true; // tints what each map shades: red, green, blue, yellow, cyan, magenta - nearest first
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EnvironmentDebug {
    pub shadows: bool,
    /// Every pixel that gets shadows tinted by the map (cascade) it reads
    /// them from - red the nearest, then green, blue, yellow; blended where
    /// one hands over to the next, untinted past the last.
    pub shadow_cascades: bool,
}

/// See the module doc.
pub struct Environment {
    /// What's drawn behind everything - see `set_sky`.
    sky: Sky,
    /// `sky` built and ready to draw - or, for a moment after it changed,
    /// the one before it - and the `Sky` it was built from.
    pub(crate) prepared_sky: PreparedSky,
    pub(crate) prepared_from: Sky,
    /// See `set_ambient_light`.
    ambient_light: [f32; 3],
    /// See `set_ambient_ground`.
    ambient_ground: f32,
    /// See `set_shadows`.
    shadow_settings: Shadows,
    /// The sun's shadow maps, and where each cascade's box is - see
    /// environment::shadows.
    pub(crate) shadows: ShadowRender,
    /// See `EnvironmentDebug`.
    pub debug: EnvironmentDebug,
}

impl Environment {
    /// `camera_layout`: what a cascade's view from the sun and the sky are
    /// bound as - the camera's.
    pub(crate) fn new(gpu: &Gpu, camera_layout: &wgpu::BindGroupLayout) -> Self {
        let sky = Sky::default();
        let shadow_settings = Shadows::default();
        Self {
            prepared_sky: prepare_sky(&gpu.device, &gpu.queue, camera_layout, &gpu.config, sky.clone()),
            prepared_from: sky.clone(),
            sky,
            ambient_light: [0.25, 0.25, 0.3],
            ambient_ground: 0.45,
            shadows: ShadowRender::new(&gpu.device, &shadow_settings, camera_layout, gpu.config.format),
            shadow_settings,
            debug: EnvironmentDebug::default(),
        }
    }

    /// What's drawn behind everything.
    pub fn sky(&self) -> &Sky {
        &self.sky
    }

    /// Sets what's drawn behind everything - a color, a skybox, the
    /// procedural sky - for every scene, until it's set again. Set from a
    /// scene's constructor, a skybox's textures load with the scene's assets,
    /// in the background; set while a scene runs, they're read on the
    /// spot.
    pub fn set_sky(&mut self, sky: Sky) {
        self.sky = sky;
    }

    /// The light from the whole sky - see `set_ambient_light`.
    pub fn ambient_light(&self) -> [f32; 3] {
        self.ambient_light
    }

    /// Sets the light from the whole sky (linear RGB) - falling on every
    /// surface whichever way it faces, sun or no sun: what keeps a surface
    /// turned away from the sun, or a scene without one, from going black.
    /// Black for a truly dark scene. For every scene, until it's set again;
    /// a soft blue-grey (0.25, 0.25, 0.3) by default.
    pub fn set_ambient_light(&mut self, color: [f32; 3]) {
        self.ambient_light = color;
    }

    /// How much of the ambient light reaches a surface facing straight down -
    /// see `set_ambient_ground`.
    pub fn ambient_ground(&self) -> f32 {
        self.ambient_ground
    }

    /// How much of the ambient light (`set_ambient_light`) reaches a surface
    /// facing straight down, 0 to 1 - one facing up gets all of it, and
    /// between them it blends with the way the surface faces. The sky is
    /// brighter than the ground, so undersides, floors under overhangs and
    /// downward faces in a cockpit read darker than tops. 1 is the old flat
    /// ambient (the same whichever way a surface faces); 0.45 by default.
    pub fn set_ambient_ground(&mut self, ground: f32) {
        self.ambient_ground = ground.clamp(0.0, 1.0);
    }

    /// How shadows look, and whether there are any - see `set_shadows`.
    pub fn shadows(&self) -> Shadows {
        self.shadow_settings
    }

    /// Sets how every shadow looks - whether there are any at all, how far
    /// from the camera they're drawn, in how many maps (cascades), each map's
    /// resolution, how soft their edges are - for every scene, until it's set
    /// again. With them on, a light casts them if it says so (`Light::shadows`,
    /// on by default). New maps, if they need them, are made at the start of
    /// the next frame.
    pub fn set_shadows(&mut self, shadows: Shadows) {
        self.shadow_settings = shadows;
    }
}
