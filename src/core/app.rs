use std::collections::HashMap;

use rustc_hash::{FxHashMap, FxHasher};
use std::env;
use std::hash::{DefaultHasher, Hash, Hasher};

use nalgebra::Vector3;
use sdl2::EventPump;

use crate::asset_manager::AssetManager;
use crate::audio::audio::{Audio, Sound};
use crate::core::timing::Timing;
use crate::input::input::Input;
use crate::particles::Emitter;
use crate::particles::renderer::{EmitterSource, ParticleFrameInfo, ParticleRenderer};
use crate::physics::PhysicsWorld;
use crate::core::tooling::egui_overlay::DebugUi;
use crate::gizmos::Gizmos;
use crate::core::graphics_backend::GraphicsBackend;
use crate::rendering::enviroment::environment::PreparedEnvironment;
use crate::rendering::instance_management::{InstanceRaw, MeshMaterials, PoseSlot, ShadowRun};
use crate::rendering::render_pipeline::shadow_renderer::{hash_floats, Held, ShadowFilter};
use crate::rendering::renderer::Renderer;
use crate::core::gpu::Gpu;
use crate::core::frame::Frame;
use crate::core::shader_library::ShaderLibrary;
use crate::ui::ui::Ui;
use crate::scene_manager::node::properties::{Light, LightKind};
use crate::scene_manager::scene_access::SceneChanges;
use crate::scene_manager::manager::SceneManager;
use crate::scene_manager::scene::{FrameContext, Scene};
use crate::core::window::Window;
use crate::world_origin::WorldOrigin;
use crate::scene_manager::node::properties::OriginAnchor;

#[derive(Clone)]
pub struct AppState {
    pub is_running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32
}

/*
    # App

    The engine: one window, the systems that run for as long as the app does,
    and the scene currently open. Set it up, then hand control to `run`:

        let mut app = App::new().await?;
        app.window.set_title("My Game");
        app.physics.set_gravity(Vector3::new(0.0, -9.81, 0.0));
        app.input.load_bindings("settings/input.ron")?;
        app.scene_manager.create_scene("level", Level::new);
        app.scene_manager.open_scene("level");
        app.run();

    - window: title, size, window mode, screen, mouse lock.
    - assets: the assets folder - models are named by their path in it.
    - gpu: the GPU device and queue, and the window's surface (size,
      format, vsync - see Gpu).
    - renderer: the 3D world and how it's drawn - and what's drawn behind
      everything (set_environment).
    - scene_manager: the scenes, and the one open now.
    - physics: the open scene's physics world, and the gravity and timestep
      every scene runs with (see PhysicsWorld).
    - particles: every node's particles and trails, and the wind and sea
      they move in (see ParticleRenderer).
    - gizmos: lines, icons and text drawn over the world for debugging, in
      channels switched on and off together (see Gizmos).
    - origin: the floating origin - where the open scene's (0, 0, 0) is in
      the world, moved along to keep positions precise far out (see
      WorldOrigin).

    Each system's settings are its own, and global: set once, they hold for
    every scene until they're set again. The sun is a node (see Light).
    - ui, audio, time (delta time, time scale), debug_ui (the game's egui
      debug windows).
    - input: keys, mouse, controllers - and the game's bindings (see
      Input: load_bindings, set_user_bindings_path).
*/
pub struct App {
    pub window: Window,
    pub gpu: Gpu,
    /// Every shader and material, by key - see core::shader_library.
    pub shaders: ShaderLibrary,
    /// What a frame draws, and the images it draws into - see core::frame.
    pub frame: Frame,
    pub renderer: Renderer,
    pub assets: AssetManager,
    pub scene_manager: SceneManager,
    pub ui: Ui,
    pub audio: Audio,
    pub time: Timing,
    pub debug_ui: DebugUi,
    pub physics: PhysicsWorld,
    pub input: Input,
    pub particles: ParticleRenderer,
    pub gizmos: Gizmos,
    pub origin: WorldOrigin,
    pub should_quit: bool,
    event_pump: Option<EventPump>,
}

impl App {
    pub async fn new() -> Result<App, String> {
        Self::new_with_backend(GraphicsBackend::Auto).await
    }

    // Creates a window with a backend allowing the user to define the backend in particular it wants to use
    pub async fn new_with_backend(backend: GraphicsBackend) -> Result<App, String> {
        crate::core::tooling::engine_log::start();
        env::set_var("SDL_VIDEO_MINIMIZE_ON_FOCUS_LOSS", "0");
        let sdl = sdl2::init()?;
        let window = Window::new(sdl.video()?)?;
        let input = Input::new(sdl.game_controller()?, sdl.joystick()?);
        let event_pump = sdl.event_pump()?;

        GraphicsBackend::available();

        let gpu = Gpu::new(&window, backend).await?;
        let renderer = Renderer::new(&gpu);
        let mut shaders = renderer.shader_library(&gpu);
        let mut frame = Frame::new(&gpu);
        frame.hand_to_shaders(&mut shaders);
        let particles = ParticleRenderer::new(&gpu.device, &gpu.queue, gpu.config.format, &renderer.camera_resources.bind_group_layout, &frame.depth.foam_depth_copy.view);

        Ui::add_shaders(&mut shaders);
        let ui = Ui::new(
            &gpu.device,
            &gpu.queue,
            &gpu.config,
            &renderer.glyphon.cache,
            &frame.blur,
            shaders.overlay_layout(crate::core::shader_library::Overlay::UiBox),
        );
        let assets = AssetManager::new(shaders.overlay_layout(crate::core::shader_library::Overlay::UiImage).clone(), crate::core::texture::Texture::create_bind_group_layout(&gpu.device));
        let debug_ui = DebugUi::new(&gpu.device, gpu.config.format);

        Ok(App {
            window,
            gpu,
            shaders,
            frame,
            renderer,
            assets,
            scene_manager: SceneManager::new(),
            ui,
            audio: Audio::new(),
            time: Timing::new(),
            debug_ui,
            physics: PhysicsWorld::new(),
            input,
            particles,
            gizmos: Gizmos::new(),
            origin: WorldOrigin::new(),
            should_quit: false,
            event_pump: Some(event_pump),
        })
    }

    fn sync_window_size(&mut self) {
        let (width, height) = self.window.sdl_window().drawable_size();
        if width != self.gpu.config.width || height != self.gpu.config.height {
            self.resize();
        } else if self.ui.update_scale(self.window.size.width, self.window.size.height) {
            // The UI's scaling changed (app.ui.scaling / scale), the window didn't.
            self.ui.relayout();
        }
    }

    pub(crate) fn resize(&mut self) {
        self.window.refresh_size();
        // Real backing pixels (see Window::pixel_size) - these size actual GPU
        // render targets/aspect ratio, which have to match the surface's real
        // resolution, not the window's points size. UI layout/hit-testing
        // stays on window.size (points) - see that field's own doc comment.
        let width = self.window.pixel_size.width;
        let height = self.window.pixel_size.height;
        // Minimized - a 0-sized surface can't be configured. Restoring it
        // changes the size again, which lands back here.
        if width == 0 || height == 0 {
            return;
        }
        log::info!("drawing at {width}x{height}, {:?}", self.window.window_mode());

        self.gpu.resize(width, height);
        self.frame.resize(&self.gpu);
        self.frame.hand_to_shaders(&mut self.shaders);
        self.renderer.resize(&self.gpu);
        // The depth copy particles fade against was just rebuilt.
        self.particles.rebuild_depth_bind_group(&self.gpu.device, &self.frame.depth.foam_depth_copy.view);
        if let Some(cameras) = self.scene_manager.cameras_mut() {
            cameras.resize(width, height);
        }
        for scene in self.scene_manager.waiting_scenes_mut() {
            scene.cameras.resize(width, height);
        }
        self.ui.resize_blur_binding(&self.gpu.device, &self.gpu.queue, &self.frame.blur, width, height);

        // The UI's scale follows the window's size (see UiScaling), and its
        // layout the new room.
        self.ui.update_scale(self.window.size.width, self.window.size.height);
        self.ui.relayout();
    }

    /// The environment drawn now (see `Renderer::set_environment`).
    pub(crate) fn current_environment(&self) -> &PreparedEnvironment {
        &self.renderer.prepared_environment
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
    fn update_lighting(&mut self, camera_position: Vector3<f32>) {
        if self.renderer.environment() != &self.renderer.prepared_from && !self.scene_manager.is_switching() {
            let _timed = crate::core::tooling::profile::scope("build environment (sky)");
            let environment = self.renderer.environment().clone();
            self.renderer.prepared_environment = self.renderer.prepare_environment(environment.clone());
            self.renderer.prepared_from = environment;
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
            self.renderer.light.uniform.position = [light_position.x, light_position.y, light_position.z];
            self.renderer.light.uniform.color = radiance;
        } else {
            self.renderer.light.uniform.color = [0.0; 3];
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
        let shadowing = sun.filter(|(_, _, shadows)| *shadows && has_camera && self.renderer.shadows().enabled);
        self.renderer.shadows.active = shadowing.is_some();
        let cascades_scope = crate::core::tooling::profile::scope("lighting: shadow cascades");
        if let Some((toward, _, _)) = shadowing {
            let settings = self.renderer.shadows();
            let fit = self.renderer.shadows.update(&self.gpu.queue, toward, camera_position, &settings);
            let cascades = self.renderer.shadows.cascades.len() as f32;
            let resolution = self.renderer.shadows.resolution() as f32;
            self.renderer.light.uniform.shadow_view_proj = fit.view_proj;
            self.renderer.light.uniform.shadow_cascades = std::array::from_fn(|index| [fit.texel[index], fit.radius[index], 0.0, 0.0]);
            self.renderer.light.uniform.shadow_params = [cascades, 1.0 / resolution, settings.softness, settings.blur.max(0.0)];
        } else {
            self.renderer.light.uniform.shadow_params[0] = 0.0;
        }
        drop(cascades_scope);
        let _writing = crate::core::tooling::profile::scope("lighting: write buffers");
        self.renderer.light.uniform.shadow_debug[0] = if self.renderer.debug.shadow_cascades { 1.0 } else { 0.0 };
        self.renderer.light.uniform.shadow_debug[1] = if self.renderer.shadows().filter == ShadowFilter::Scattered { 1.0 } else { 0.0 };
        self.renderer.light.uniform.ambient = self.renderer.ambient_light();
        self.renderer.light.uniform.ambient_ground = self.renderer.ambient_ground();
        self.renderer.light.uniform.time = self.time.shader_time();
        self.renderer.light.uniform.camera_position = camera_position.into();
        self.gpu.queue.write_buffer(&self.renderer.light.rendering_data.buffer, 0, bytemuck::cast_slice(&[self.renderer.light.uniform]));
        // The same light, unshadowed - for see-through meshes when shadows
        // don't fall on them (Shadows::on_transparent).
        if !self.renderer.shadows().on_transparent {
            let mut unshadowed = self.renderer.light.uniform;
            unshadowed.shadow_params[0] = 0.0;
            self.gpu.queue.write_buffer(&self.renderer.light.rendering_data.no_shadows_buffer, 0, bytemuck::cast_slice(&[unshadowed]));
        }
        let queue = self.gpu.queue.clone();
        if let Some(skybox) = self.renderer.prepared_environment.skybox.as_mut() {
            skybox.set_sun(&queue, sun.map(|(toward, _, _)| toward));
        }
    }

    /// Feeds every node's `Emitter` (at wherever the node is being
    /// drawn this frame) to the particle renderer - see ParticleRenderer::
    /// update. Once per frame, after the camera has moved.
    fn update_particles(&mut self) {
        let Some(cameras) = self.scene_manager.cameras() else { return };
        if !cameras.has_active_camera() {
            return;
        }
        let active = cameras.active();
        let camera_position = active.camera.position().coords;
        let light = &self.renderer.light.uniform;
        let frame = ParticleFrameInfo {
            camera_position,
            camera_view: active.camera.calc_matrix(),
            near: active.projection.znear,
            far: active.projection.zfar(),
            orthographic: active.projection.is_orthographic(),
            delta_time: self.time.delta_time,
            gravity: self.physics.gravity(),
            sun_direction: Vector3::from(light.position),
            sun_color: Vector3::from(light.color),
            ambient: Vector3::from(light.ambient),
            origin_y: self.origin.origin().y,
        };

        let Some(content) = self.scene_manager.content() else { return };
        let sources = content.nodes.iter().filter_map(|node| {
            let emitter = node.get_property::<Emitter>()?;
            // Where the node is being drawn - its render instance if it has
            // one (moved by physics), otherwise its own Transform3D.
            let (position, rotation) = content.renderizable_instances.get(&node.id)
                .map(|instance| (instance.transform.position, instance.transform.rotation))
                .or_else(|| node.transform_3d().map(|transform| (transform.position, transform.rotation)))?;
            Some(EmitterSource { node_id: &node.id, emitter, position, rotation })
        });
        self.particles.update(&self.gpu.device, &self.gpu.queue, &frame, sources);
    }

    /// Plays the sound file `path` (inside the assets folder) - read the
    /// first time, then kept (see `SoundCache`). Set it up by chaining - see
    /// engine::audio::audio. Nothing plays when the file can't be read (said
    /// once) or there's no audio device.
    pub fn play_sound(&mut self, path: &str) -> Sound<'_> {
        match self.assets.sounds.load_for_playing(path) {
            Some(clip) => self.audio.play(clip),
            None => self.audio.nothing(),
        }
    }

    /// Registers a line set for the frame plan's `Lines` steps - see
    /// engine::visuals::render_sets. `screen_space`: in screen pixels, not
    /// the world.
    pub fn add_line_set(&mut self, name: &str, screen_space: bool) {
        let mut lines = crate::visuals::thick_lines::ThickLines::new(&self.gpu.device, self.shaders.overlay_layout(crate::core::shader_library::Overlay::Lines));
        lines.screen_space = screen_space;
        self.renderer.render_sets.insert_lines(name, lines);
    }

    /// Registers an SDF text set for the frame plan's `Text` steps (see
    /// `add_line_set`).
    pub fn add_text_set(&mut self, name: &str, screen_space: bool) {
        let mut text = crate::visuals::sdf_text::SdfText::new(&self.gpu.device, self.gpu.config.format, self.shaders.overlay_layout(crate::core::shader_library::Overlay::Text));
        text.screen_space = screen_space;
        self.renderer.render_sets.insert_text(name, text);
    }

    pub(crate) fn render(&mut self) -> Result<(), wgpu::SurfaceError> {
        let ui_height = self.ui.size().1;
        crate::ui::widgets::toast::update_toasts(&mut self.ui, self.time.unscaled_delta_time, ui_height);
        let started = std::time::Instant::now();
        self.prepare_ui_content();
        self.frame.log.cpu.ui += started.elapsed();
        self.prepare_node_visuals();
        self.prepare_gizmos();
        self.apply_cursor();
        self.fire_ui_click_handlers();
        // The images shaders read, if a resize or a new target rebuilt them.
        self.frame.hand_to_shaders(&mut self.shaders);

        // WGPU - getting the screen's next image can wait on the GPU or vsync.
        let output = {
            let _timed = crate::core::tooling::profile::scope("wait for screen");
            self.gpu.surface.get_current_texture()?
        };

        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Render Encoder"),
        });
        if let Some(times) = self.frame.gpu_timer.begin_frame(&self.gpu.device) {
            self.frame.log.add_gpu(times);
        }

        let steps = self.frame.gpu_timer.begin_marks();
        self.frame.log.add_gpu_steps(steps);
        self.frame.gpu_timer.mark(&mut encoder, || "start".to_owned());
        {
            let _timed = crate::core::tooling::profile::scope("instance upload");
            self.upload_instances(&mut encoder);
        }
        {
            let _timed = crate::core::tooling::profile::scope("record passes");
            self.render_scene_passes(&mut encoder, &output.texture, &view);
        }
        // The game's debug windows, over everything (see DebugUi) - only
        // built on the frames they're up.
        let screen_size_px = [self.gpu.config.width, self.gpu.config.height];
        self.debug_ui.paint(&self.gpu.device, &self.gpu.queue, &mut encoder, &view, screen_size_px);

        let timed = self.frame.gpu_timer.resolve(&mut encoder);
        let marked = self.frame.gpu_timer.resolve_marks(&mut encoder);
        let submitting = crate::core::tooling::profile::scope("submit");
        self.gpu.queue.submit(std::iter::once(encoder.finish()));
        drop(submitting);
        self.renderer.instance_belt.recall();
        if marked {
            self.frame.gpu_timer.after_submit_marks();
        }
        if timed {
            self.frame.gpu_timer.after_submit();
        }
        // Drawn - the game fills it again for the next frame.
        self.renderer.lines.clear();
        {
            let _timed = crate::core::tooling::profile::scope("present");
            output.present();
        }

        Ok(())
    }

    /// Shows the window and runs the game until it's closed (or
    /// `should_quit` is set). `scene_manager` is set up by the caller before
    /// this - registering a scene and opening it only take effect here.
    pub fn run(mut self) {
        let mut app_state = AppState { is_running: true };
        let mut event_pump = self.event_pump.take().expect("run consumes the App, so the event pump is still here");

        self.window.show();
        // Whatever was set on the window before run, the renderer follows.
        self.sync_window_size();
        log::info!("running: {}x{}, {:?}", self.gpu.config.width, self.gpu.config.height, self.window.window_mode());

        loop {
            self.time.update();
            // true if the OS/window manager requested a close (SDL2's own
            // Event::Quit - clicking the window's close button, Cmd+Q, etc.)
            let quit_requested = {
                let _timed = crate::core::tooling::profile::scope("input + window events");
                self.input.update(&mut event_pump, self.time.unscaled_delta_time, false)
            };
            if quit_requested {
                app_state.is_running = false;
            }
            self.sync_window_size();

            if !app_state.is_running || self.should_quit {
                self.physics.stop();
                break
            }

            // For the trace of the frames after a switch.
            let mut updated = false;
            // A scene that opens here runs its first update before it's first
            // drawn, like any other: drawn without one it shows as its factory
            // left it, with the last scene's sky.
            if self.scene_manager.requested.is_some() {
                SceneManager::apply_open(&mut self);
            }
            SceneManager::update_loads(&mut self);

            // Tick the active scene - taken out of its slot first so there's no
            // conflicting borrow with the &mut self it needs, put back once done.
            // Its nodes tick right alongside it, in the same taken-out window:
            // the physics steps due (each after every fixed_update), then
            // every update.
            // While another scene is being opened, the active one is
            // frozen: still drawn, not updated.
            let ticked = if self.scene_manager.is_switching() { None } else { self.scene_manager.active_scene.take() };
            if let Some(mut scene) = ticked {
                // The floating origin first, so the whole frame sees
                // the world in the same place.
                self.origin.begin_frame();
                self.update_origin(&mut scene, true);
                {
                    let _timed = crate::core::tooling::profile::scope("physics + fixed updates");
                    self.run_physics(&mut scene);
                }

                let mut ctx = FrameContext {
                    app_state: &mut app_state,
                    event_pump: &mut event_pump,
                };
                let updating = crate::core::tooling::profile::scope("updates");
                scene.run_update(&mut self, &mut ctx);

                let mut changes = SceneChanges::default();
                scene.content.nodes.update(&mut scene.cameras, &mut self, &mut changes);
                // What the behaviors spawned and despawned, now they've all run.
                scene.apply_changes(&mut self, changes);
                // Teleports they asked for, before anything's drawn.
                if self.origin.has_pending() {
                    self.update_origin(&mut scene, false);
                }
                drop(updating);
                // The physics gizmos that are on - after the behaviors,
                // which may have moved a body.
                self.physics.draw_gizmos();

                // The animation's turn, after the behaviors - then the
                // hierarchy (children onto their parents, LookAt nodes
                // turned), and from that every renderer instance and
                // camera node's camera.
                {
                    let _timed = crate::core::tooling::profile::scope("late update + hierarchy");
                    scene.run_late_update(&mut self, &mut ctx);
                    scene.content.nodes.resolve_hierarchy();
                }
                let started = std::time::Instant::now();
                scene.sync_render_instances(&mut self);
                self.frame.log.cpu.sync_instances += started.elapsed();
                scene.sync_cameras();
                {
                    let _timed = crate::core::tooling::profile::scope("after cameras");
                    scene.run_after_cameras(&mut self);
                }

                self.scene_manager.active_scene = Some(scene);
                updated = true;
            }

            // Sounds that got to an `at`, or played to their end, this frame.
            for callback in self.audio.take_due() {
                callback(&mut self);
            }


            let camera_position = self.scene_manager.cameras().map(|c| c.active().camera.position().coords).unwrap_or_else(Vector3::zeros);
            let started = std::time::Instant::now();
            self.write_instance_buffers(camera_position);
            self.frame.log.cpu.instance_buffers += started.elapsed();
            {
                let _timed = crate::core::tooling::profile::scope("lighting");
                self.update_lighting(camera_position);
            }

            if let Some(cameras) = self.scene_manager.cameras() {
                self.renderer.camera_resources.update_buffer(&self.gpu.queue, cameras.active());
            }
            let started = std::time::Instant::now();
            self.update_particles();
            self.frame.log.cpu.particles += started.elapsed();
            // A game shader's file saved: built again (see ShaderLibrary::watch).
            let watching = crate::core::tooling::profile::scope("shader watch");
            // (The depth's near/far buffer isn't written here: it's made
            // with those values, and they never change.)
            self.shaders.watch();
            drop(watching);

            // TEMP: debug_text! messages have nowhere on-screen to render yet
            // - dump to stdout for now so debug_text! is actually visible somewhere.
            let messages = crate::core::tooling::debug_console::drain_messages();
            if crate::core::tooling::debug_console::is_console_visible() {
                for message in messages {
                    println!("{message}");
                }
            }

            self.run_debug_ui();

            let rendered = self.render();
            // This frame's gizmos are drawn (or the frame couldn't be) - the
            // ones without time left come down.
            self.gizmos.end_frame(self.time.delta_time);
            match rendered {
                Ok(_) => {},
                Err(wgpu::SurfaceError::Outdated) => {
                    self.frame.log.outdated += 1;
                    log::warn!("the window's surface is out of date - this frame isn't drawn, and the surface is made again");
                    self.resize()
                }
                Err(wgpu::SurfaceError::Lost) => {
                    eprintln!("Device lost! You need to recreate the device and all resources.");
                    break;
                }
                Err(e) => eprintln!("Error: {}", e),
            }
            self.frame.log.end_frame();
            crate::core::tooling::profile::trace_frame_end(updated);
        }
    }

    /// The physics steps this frame's time calls for - each right after
    /// every node's `fixed_update` (and the scene's), what they spawned and
    /// despawned done in between - then every moving body's node placed
    /// where it's drawn this frame (see `PhysicsWorld::render_poses`).
    /// The floating origin's turn (see WorldOrigin): the teleports asked
    /// for, each moving the origin to where its node goes first - then, at
    /// the start of a frame (`check_anchor`), whether what the origin follows
    /// is far enough out to move the world back.
    fn update_origin(&mut self, scene: &mut Scene, check_anchor: bool) {
        for teleport in self.origin.take_pending() {
            if let Some(shift) = self.origin.shift_to(teleport.world) {
                self.shift_origin(scene, shift);
            }
            let position = self.origin.to_local(teleport.world);
            let Some(mut world) = scene.world_transform(&teleport.node) else {
                eprintln!("origin: no node '{}' to teleport", teleport.node);
                continue;
            };
            world.position = position;
            if let Some(rotation) = teleport.rotation {
                world.rotation = rotation;
            }
            scene.set_world_transform(&teleport.node, world);
            self.physics.teleport(&teleport.node, world.position, world.rotation);
        }
        if check_anchor {
            if let Some(shift) = Self::origin_anchor(scene).and_then(|anchor| self.origin.shift_for(anchor)) {
                self.shift_origin(scene, shift);
            }
        }
    }

    /// Where what the floating origin follows is: the node with an
    /// `OriginAnchor`, or the active camera.
    fn origin_anchor(scene: &Scene) -> Option<Vector3<f32>> {
        scene.content.nodes.iter()
            .find(|node| node.get_property::<OriginAnchor>().is_some())
            .and_then(|node| node.transform_3d())
            .map(|transform| transform.position)
            .or_else(|| scene.cameras.has_active_camera().then(|| scene.cameras.active().camera.position().coords))
    }

    /// Moves the whole world by `shift` - the scene's nodes and cameras, the
    /// physics, particles and world-space line and text sets - notes it on
    /// `origin`, then tells the behaviors (`on_origin_shift`).
    fn shift_origin(&mut self, scene: &mut Scene, shift: Vector3<f32>) {
        scene.shift_origin(shift);
        self.physics.shift_origin(shift);
        self.particles.shift_origin(shift);
        self.gizmos.shift_origin(shift);
        self.renderer.render_sets.shift_origin(&self.gpu.device, shift);
        self.origin.record_shift(shift);
        scene.run_origin_shift(self, shift);
    }

    fn run_physics(&mut self, scene: &mut Scene) {
        let steps = self.physics.steps_due(self.time.delta_time);
        for _ in 0..steps {
            self.input.begin_fixed_step();
            let mut changes = SceneChanges::default();
            scene.content.nodes.fixed_update(&mut scene.cameras, self, &mut changes);
            scene.run_fixed_update(self);
            scene.apply_changes(self, changes);
            self.input.end_fixed_step();
            // Teleports the fixed updates asked for, before the step moves anything.
            if self.origin.has_pending() {
                self.update_origin(scene, false);
            }
            // Kinematic position-based bodies go where their node is.
            let followed: Vec<(String, crate::scene_manager::node::properties::Transform3D)> = self.physics.followers()
                .filter_map(|id| Some((id.to_owned(), scene.world_transform(id)?)))
                .collect();
            for (id, world) in followed {
                self.physics.follow(&id, world.position, world.rotation);
            }
            self.physics.step();
            // What the step's sensors detected, to their behaviors.
            let events = self.physics.sensor_events().to_vec();
            if !events.is_empty() {
                let mut changes = SceneChanges::default();
                scene.content.nodes.sensor_events(&events, &mut scene.cameras, self, &mut changes);
                scene.apply_changes(self, changes);
            }
        }

        // Not onto a node an animation is moving (SceneContent::kinematic) -
        // its body is held still meanwhile.
        for (id, pose) in self.physics.render_poses() {
            if scene.content.kinematic.contains(id) {
                continue;
            }
            let (position, rotation) = (pose.translation.vector, pose.rotation);
            if let Some(renderizable) = scene.content.renderizable_instances.get_mut(id) {
                renderizable.transform.position = position;
                renderizable.transform.rotation = rotation;
            }
            if let Some(transform) = scene.content.nodes.get_mut(id).and_then(|node| node.transform_3d_mut()) {
                transform.position = position;
                transform.rotation = rotation;
            }
        }
    }

    /// This frame's instance data into the models' buffers, ahead of
    /// everything that reads it.
    fn upload_instances(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let renderer = &mut self.renderer;
        for (buffer, raws) in renderer.instance_uploads.drain(..) {
            let bytes: &[u8] = bytemuck::cast_slice(&raws);
            let Some(size) = wgpu::BufferSize::new(bytes.len() as u64) else { continue };
            renderer.instance_belt.write_buffer(encoder, &buffer, 0, size, &self.gpu.device).copy_from_slice(bytes);
        }
        renderer.instance_belt.finish();
    }

    /// Every model's instance buffer from its nodes' poses - grouped by
    /// model, each model's sorted by material, so every material draws one
    /// run of them (ModelDataInstance::material_ranges). Within a material,
    /// the shadow casters holding still (see `Held`) come first,
    /// then the moving ones, then the ones that don't cast - the runs the
    /// shadow pass draws (ModelDataInstance::shadow_runs; see
    /// render_pipeline::shadow_renderer for why the still ones are kept
    /// apart).
    fn write_instance_buffers(&mut self, camera_position: Vector3<f32>) {
        // One instance: its material, what it is to the shadows (0 a still
        // caster, 1 a moving one, 2 none), how it's drawn, where it is
        // (camera-relative) and its biggest scale.
        struct Placed<'a> {
            material: &'a str,
            meshes: &'a MeshMaterials,
            shadows: u8,
            raw: InstanceRaw,
            position: Vector3<f32>,
            size: f32,
        }
        let mut model_instances: FxHashMap<&str, Vec<Placed>> = FxHashMap::default();
        // Updated in place - every instance has its entry, so one left over
        // (its instance gone) makes there more entries than instances.
        let mut poses = std::mem::take(&mut self.renderer.shadows.poses);
        // Whether a material's shader (an instance's, or one of its meshes')
        // moves vertices in the shadow pass - asked once a frame each, not
        // per instance.
        let mut material_moves: FxHashMap<&str, bool> = FxHashMap::default();
        let now = std::time::Instant::now();
        // Every drawn model's meshes' places on it, which an animation moves
        // while its nodes stay where they are.
        let last_meshes = std::mem::take(&mut self.renderer.shadows.meshes);
        // A frame that wasn't drawn left its own.
        self.renderer.instance_uploads.clear();
        let hashing = crate::core::tooling::profile::scope("inst hash meshes");
        let meshes: HashMap<String, Held<u64>> = self.assets.models.drawn.iter()
            .filter(|(_, model)| model.instance_count > 0)
            .map(|(model_ref, model)| {
                let mut hasher = DefaultHasher::new();
                model.stamp.hash(&mut hasher);
                for mesh in model.model.mesh_lists.values().flat_map(|meshes| meshes.values()) {
                    mesh.visible.hash(&mut hasher);
                    for transform in std::iter::once(&mesh.transform).chain(mesh.parent_transform.as_ref()) {
                        hash_floats(transform.position.as_slice(), &mut hasher);
                        hash_floats(transform.rotation.coords.as_slice(), &mut hasher);
                        hash_floats(transform.scale.as_slice(), &mut hasher);
                    }
                }
                (model_ref.clone(), Held::next(last_meshes.get(model_ref), hasher.finish(), now))
            })
            .collect();
        drop(hashing);
        let gathering = crate::core::tooling::profile::scope("inst gather");
        // Which still casters there are, where, drawn with what - summed, so
        // it doesn't matter which order they come in.
        let mut still_casters = 0u64;
        // The models with instances in poses of their own - most have none,
        // and then an instance's isn't looked up.
        let posed: FxHashMap<&str, &HashMap<String, PoseSlot>> = self.assets.models.drawn.iter()
            .filter(|(_, model)| !model.pose_slots.is_empty())
            .map(|(model_ref, model)| (model_ref.as_str(), &model.pose_slots))
            .collect();
        if let Some(content) = self.scene_manager.content() {
            for (id, renderizable) in content.renderizable_instances.iter() {
                let transform = &renderizable.transform;
                let rotation = transform.rotation.coords;
                let pose = [
                    transform.position.x, transform.position.y, transform.position.z,
                    rotation.x, rotation.y, rotation.z, rotation.w,
                    transform.scale.x, transform.scale.y, transform.scale.z,
                ];
                // One whose shader moves its vertices is never still: what it
                // moves them by (the time, its params) can change any frame.
                let pose_still = match poses.get_mut(id) {
                    Some(held) => {
                        held.update(pose, now);
                        held.is_still(now)
                    }
                    None => {
                        poses.insert(id.clone(), Held::next(None, pose, now));
                        false
                    }
                };
                let model_meshes = meshes.get(&renderizable.model_ref);
                let shaders = &self.shaders;
                let moves = std::iter::once(renderizable.material.as_str())
                    .chain(renderizable.mesh_materials.iter().map(|(_, key)| key.as_str()))
                    .any(|key| *material_moves.entry(key).or_insert_with(|| shaders.shadow_pipeline(key).is_some()));
                // Its own pose (see docs/instanced_parts.md), if it has one:
                // its meshes hold still when it does.
                let own_pose = posed.get(renderizable.model_ref.as_str()).and_then(|slots| slots.get(id));
                let still = pose_still
                    && model_meshes.is_none_or(|meshes| meshes.is_still(now))
                    && own_pose.is_none_or(|slot| slot.held.is_still(now))
                    && !moves;
                let shadows = match (renderizable.casts_shadows, still) {
                    (false, _) => 2,
                    (true, true) => 0,
                    (true, false) => 1,
                };
                if shadows == 0 {
                    let mut hasher = FxHasher::default();
                    (id, &renderizable.model_ref, &renderizable.material, &*renderizable.mesh_materials, model_meshes.map(|meshes| meshes.value), own_pose.map(|slot| slot.held.value)).hash(&mut hasher);
                    hash_floats(&pose, &mut hasher);
                    still_casters = still_casters.wrapping_add(hasher.finish());
                }
                let mut raw = InstanceRaw::from_transform(transform, camera_position);
                raw.receives_shadows = if renderizable.receives_shadows { 1.0 } else { 0.0 };
                raw.pose = own_pose.map_or(0.0, |slot| slot.pose as f32);
                model_instances.entry(renderizable.model_ref.as_str()).or_default().push(Placed {
                    material: renderizable.material.as_str(),
                    meshes: &renderizable.mesh_materials,
                    shadows,
                    raw,
                    position: transform.position - camera_position,
                    size: transform.scale.abs().max(),
                });
            }
        }
        if let Some(content) = self.scene_manager.content() {
            if poses.len() != content.renderizable_instances.len() {
                poses.retain(|id, _| content.renderizable_instances.contains_key(id));
            }
        } else {
            poses.clear();
        }
        self.renderer.shadows.poses = poses;
        self.renderer.shadows.meshes = meshes;

        drop(gathering);
        let _grouping = crate::core::tooling::profile::scope("inst runs");
        for (model_ref, model) in self.assets.models.drawn.iter_mut() {
            model.material_ranges.clear();
            model.run_meshes.clear();
            model.shadow_runs.clear();
            let Some(instances) = model_instances.get_mut(model_ref.as_str()) else { continue };
            instances.sort_by(|a, b| a.material.cmp(b.material).then_with(|| a.meshes.cmp(b.meshes)).then(a.shadows.cmp(&b.shadows)));
            let same_run = |a: &Placed, b: &Placed| a.material == b.material && a.meshes == b.meshes;
            let mut start = 0;
            for index in 1..=instances.len() {
                if index == instances.len() || !same_run(&instances[index], &instances[start]) {
                    model.material_ranges.push((instances[start].material.to_owned(), start as u32..index as u32));
                    model.run_meshes.push(instances[start].meshes.clone());
                    start = index;
                }
            }
            let mut shown = DefaultHasher::new();
            for mesh in model.model.mesh_lists.values().flat_map(|meshes| meshes.values()) {
                mesh.visible.hash(&mut shown);
            }
            model.shown_meshes = shown.finish();
            // The shadow runs, each in the sphere around its instances. A
            // run of up to SHADOW_SINGLES instances is split into one per
            // instance: one sphere around jets kilometres apart would put
            // them all into every cascade (see Cascade::sees) - as each was
            // when it had its own copy of the model. A bigger one stays
            // whole, so its draws don't grow with its instances.
            const SHADOW_SINGLES: usize = 16;
            let radius = model.model.radius();
            let mut start = 0;
            for index in 1..=instances.len() {
                let first = &instances[start];
                if index < instances.len() && same_run(&instances[index], first) && instances[index].shadows == first.shadows {
                    continue;
                }
                if first.shadows < 2 {
                    let piece = if index - start <= SHADOW_SINGLES { 1 } else { index - start };
                    for piece_start in (start..index).step_by(piece) {
                        let piece_end = (piece_start + piece).min(index);
                        let run = &instances[piece_start..piece_end];
                        let low = run.iter().fold(run[0].position, |low, placed| low.inf(&placed.position));
                        let high = run.iter().fold(run[0].position, |high, placed| high.sup(&placed.position));
                        let size = run.iter().fold(0.0f32, |size, placed| size.max(placed.size));
                        model.shadow_runs.push(ShadowRun {
                            material: first.material.to_owned(),
                            meshes: first.meshes.clone(),
                            instances: piece_start as u32..piece_end as u32,
                            still: first.shadows == 0,
                            center: (low + high) / 2.0,
                            radius: (high - low).norm() / 2.0 + radius * size,
                        });
                    }
                }
                start = index;
            }
            let raws: Vec<InstanceRaw> = instances.iter().map(|placed| placed.raw).collect();
            if !raws.is_empty() {
                self.renderer.instance_uploads.push((model.instance_buffer.clone(), raws));
            }
        }
        self.renderer.shadows.still_casters = still_casters;
    }

    /// The game's debug windows (see DebugUi): its toggle key, the mouse
    /// freed while they're up, and - while they are - the active scene's
    /// `debug_ui` run to build them - drawn by `render`.
    fn run_debug_ui(&mut self) {
        // The debug windows free the mouse to click them.
        let shown = self.debug_windows_shown();
        if let Some(locked) = self.debug_ui.cursor_lock_change(shown, self.window.is_cursor_locked()) {
            self.window.set_cursor_locked(locked);
        }
        if !self.debug_windows_shown() {
            return;
        }

        let raw_input = self.debug_ui.raw_input(&self.input, [self.window.size.width, self.window.size.height]);
        // egui lays out in points; the window's pixels can be more of them
        // (a HiDPI/Retina display).
        let pixels_per_point = self.window.pixel_size.width as f32 / self.window.size.width.max(1) as f32;
        // A clone (it's shared inside) - the closure below needs &mut self.
        let ctx = self.debug_ui.ctx.clone();
        ctx.set_pixels_per_point(pixels_per_point);
        let mut scene = self.scene_manager.active_scene.take();
        let output = ctx.run(raw_input, |ctx| {
            if let Some(scene) = scene.as_mut() {
                scene.run_debug_ui(self, ctx);
            }
        });
        if let Some(scene) = scene {
            self.scene_manager.active_scene = Some(scene);
        }
        self.debug_ui.set_frame(output);
    }

    /// Whether the game's debug windows (`debug_ui.visible`) are drawn this frame.
    pub(crate) fn debug_windows_shown(&self) -> bool {
        self.debug_ui.visible
    }
}

