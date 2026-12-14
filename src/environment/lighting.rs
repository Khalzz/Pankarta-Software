//! Lighting each frame: the environment's sky built again when it changed,
//! and the light slot (`app.frame.light`) filled from the active scene's sun,
//! the ambient light and the shadow maps.

use nalgebra::Vector3;

use crate::core::app::App;
use crate::environment::shadows::ShadowFilter;
use crate::environment::sky::{prepare_sky, PreparedSky};
use crate::scene_manager::node::properties::{Light, LightKind};

impl App {
    /// The sky drawn now (see `Environment::set_sky`).
    pub(crate) fn current_sky(&self) -> &PreparedSky {
        &self.environment.prepared_sky
    }

    /// The active scene's sun: toward it (normalized), the light it gives,
    /// and whether it casts shadows - from its first node with a directional
    /// `Light` and a `Transform3D`, which shines along the node's -Z. None:
    /// no sun.
    fn sun(&self) -> Option<(Vector3<f32>, [f32; 3], bool)> {
        let content = self.scene_manager.content()?;
        content.nodes.iter().find_map(|node| {
            let light = node.get_property::<Light>().filter(|light| light.kind == LightKind::Directional)?;
            let transform = node.transform_3d()?;
            let toward = transform.rotation * Vector3::z();
            Some((toward, light.radiance(), light.shadows))
        })
    }

    /// Builds the environment again when it changed - unless a scene's
    /// assets are loading, which builds it with them - and fills the light
    /// buffer and the sky's sun disc from the active scene's sun.
    pub(crate) fn update_lighting(&mut self, camera_position: Vector3<f32>) {
        if self.environment.sky() != &self.environment.prepared_from && !self.scene_manager.is_switching() {
            let _timed = crate::core::tooling::profile::scope("build environment (sky)");
            let environment = self.environment.sky().clone();
            self.environment.prepared_sky = prepare_sky(&self.gpu.device, &self.gpu.queue, &self.renderer.camera_resources.bind_group_layout, &self.gpu.config, environment.clone());
            self.environment.prepared_from = environment;
        }
        // New shadow maps when the settings need others (see
        // Environment::set_shadows) - and the light slot bound to them.
        let settings = self.environment.shadows();
        if self.environment.shadows.needs_resize(&settings) {
            self.environment.shadows.resize(&self.gpu.device, &settings);
            self.frame.light.rebind_shadow_map(&self.gpu.device, &self.environment.shadows.map);
        }

        // The sun is infinitely far away - its direction is placed that far
        // along in the shaders' camera-relative space, so it's one fixed
        // direction for every surface on screen. The sky's sun disc follows
        // the same direction, so disc, lighting and glint all agree. No sun:
        // no sunlight, no disc - only the ambient light.
        const SUN_DISTANCE: f32 = 1.0e9;
        let finding = crate::core::tooling::profile::scope("lighting: find sun");
        let sun = self.sun();
        drop(finding);
        if let Some((toward, radiance, _)) = sun {
            let light_position = toward * SUN_DISTANCE;
            self.frame.light.uniform.position = [light_position.x, light_position.y, light_position.z];
            self.frame.light.uniform.color = radiance;
        } else {
            self.frame.light.uniform.color = [0.0; 3];
        }

        // The sun's shadows - only with a camera to see them (the shadow map
        // follows it). Without, the shaders treat everything as sunlit.
        let has_camera = self.scene_manager.cameras().is_some_and(|cameras| cameras.has_active_camera());
        // A camera at no real place (not a number, or past any world) has no
        // maps to fit around it - fitting them would divide by nothing - so
        // no shadows until it's somewhere again.
        const MAX_CAMERA: f32 = 1.0e8;
        let placed = camera_position.iter().all(|value| value.is_finite() && value.abs() < MAX_CAMERA);
        if has_camera && !placed {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("shadows: the active camera is at {camera_position:?} - no shadows while it's there (said once)");
            }
        }
        let has_camera = has_camera && placed;
        let shadowing = sun.filter(|(_, _, shadows)| *shadows && has_camera && self.environment.shadows().enabled);
        self.environment.shadows.active = shadowing.is_some();
        let cascades_scope = crate::core::tooling::profile::scope("lighting: shadow cascades");
        if let Some((toward, _, _)) = shadowing {
            let settings = self.environment.shadows();
            let fit = self.environment.shadows.update(&self.gpu.queue, toward, camera_position, &settings);
            let cascades = self.environment.shadows.cascades.len() as f32;
            let resolution = self.environment.shadows.resolution() as f32;
            self.frame.light.uniform.shadow_view_proj = fit.view_proj;
            self.frame.light.uniform.shadow_cascades = std::array::from_fn(|index| [fit.texel[index], fit.radius[index], 0.0, 0.0]);
            self.frame.light.uniform.shadow_params = [cascades, 1.0 / resolution, settings.softness, settings.blur.max(0.0)];
        } else {
            self.frame.light.uniform.shadow_params[0] = 0.0;
        }
        drop(cascades_scope);
        let _writing = crate::core::tooling::profile::scope("lighting: write buffers");
        self.frame.light.uniform.shadow_debug[0] = if self.environment.debug.shadow_cascades { 1.0 } else { 0.0 };
        self.frame.light.uniform.shadow_debug[1] = if self.environment.shadows().filter == ShadowFilter::Scattered { 1.0 } else { 0.0 };
        self.frame.light.uniform.ambient = self.environment.ambient_light();
        self.frame.light.uniform.ambient_ground = self.environment.ambient_ground();
        self.frame.light.uniform.time = self.time.shader_time();
        self.frame.light.uniform.camera_position = camera_position.into();
        self.gpu.queue.write_buffer(&self.frame.light.rendering_data.buffer, 0, bytemuck::cast_slice(&[self.frame.light.uniform]));
        // The same light, unshadowed - for see-through meshes when shadows
        // don't fall on them (Shadows::on_transparent).
        if !self.environment.shadows().on_transparent {
            let mut unshadowed = self.frame.light.uniform;
            unshadowed.shadow_params[0] = 0.0;
            self.gpu.queue.write_buffer(&self.frame.light.rendering_data.no_shadows_buffer, 0, bytemuck::cast_slice(&[unshadowed]));
        }
        let queue = self.gpu.queue.clone();
        if let Some(skybox) = self.environment.prepared_sky.skybox.as_mut() {
            skybox.set_sun(&queue, sun.map(|(toward, _, _)| toward));
        }
    }
}
