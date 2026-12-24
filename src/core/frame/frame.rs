//! `Frame` (`app.frame`): what a frame draws (its plan), the images the
//! plan's steps draw into and read, and how long frames take. See
//! docs/engine_structure.md.

use std::collections::{HashMap, HashSet};

use wgpu::{Device, SurfaceConfiguration};

use crate::core::frame::blur::{offscreen_texture, BlurRender};
use crate::core::frame::camera::CameraSlot;
use crate::core::frame::depth::DepthRender;
use crate::core::frame::light::LightSlot;
use crate::core::frame::plan::FramePlan;
use crate::core::gpu::Gpu;
use crate::core::shader_library::{Placement, ShaderLibrary, BUILTIN_SCREEN_INPUTS};
use crate::core::texture::Texture;
use crate::core::tooling::engine_log::{FrameLog, FrameStats};
use crate::core::tooling::gpu_timer::GpuTimer;

pub struct Frame {
  /// What a frame draws, in order (see core::frame::plan) - the active
  /// scene's, set in its start; back to `default_plan` on a scene change.
  pub plan: FramePlan,
  pub default_plan: FramePlan,
  /// The depth buffer the world is drawn with.
  pub depth_texture: Texture,
  /// The depth view and the copy of the depth shaders read (water's foam,
  /// particles' soft edges) - see core::frame::depth.
  pub depth: DepthRender,
  /// The world drawn this frame, and blurred - see core::frame::blur.
  pub blur: BlurRender,
  /// This frame's view, read by everything drawn in the world - see
  /// core::frame::camera.
  pub camera: CameraSlot,
  /// This frame's light, read by everything lit - see core::frame::light.
  pub light: LightSlot,
  /// The game's own images to draw into - see `add_target`.
  pub(crate) targets: HashMap<String, Texture>,
  /// The targets of a size of their own (see `add_sized_target`), by name -
  /// kept at it when the window's resized.
  pub(crate) sized: HashMap<String, (u32, u32)>,
  /// Where each material in use is drawn this frame (worked out at the start
  /// of the frame plan).
  pub material_placements: HashMap<String, Placement>,
  /// What each 2D material in use (the UI's, the line and text sets') is
  /// drawn with this frame - itself, or its flashing magenta stand-in (see
  /// ShaderLibrary::prepare_overlay).
  pub overlay_materials: HashMap<String, String>,
  /// The fingerprint of what the last full material setup read, and the
  /// Fullscreen steps it got ready - see App::place_materials.
  pub(crate) placed: Option<(u64, HashSet<String>)>,
  /// How many full material setups there have been - which one this is.
  pub(crate) material_setup: u64,
  /// Some passes' GPU times, for the engine log - see tooling::gpu_timer.
  pub(crate) gpu_timer: GpuTimer,
  /// What the engine log says about the frames - see tooling::engine_log.
  pub(crate) log: FrameLog,
  /// Whether the images shaders read were rebuilt since the shader library
  /// last got them - see `hand_to_shaders`.
  images_changed: bool,
  device: Device,
  screen: SurfaceConfiguration,
}

impl Frame {
  /// `light`: the light slot, bound to the environment's shadow maps.
  pub(crate) fn new(gpu: &Gpu, camera: CameraSlot, light: LightSlot) -> Self {
    let Gpu { device, queue, config, .. } = gpu;
    Self {
      plan: FramePlan::engine_default(),
      default_plan: FramePlan::engine_default(),
      depth_texture: Texture::create_depth_texture(device, config, "depth_texture"),
      depth: DepthRender::new(device, config),
      blur: BlurRender::new(device, config),
      camera,
      light,
      targets: HashMap::new(),
      sized: HashMap::new(),
      material_placements: HashMap::new(),
      overlay_materials: HashMap::new(),
      placed: None,
      material_setup: 0,
      gpu_timer: GpuTimer::new(device, queue),
      log: Default::default(),
      images_changed: true,
      device: device.clone(),
      screen: config.clone(),
    }
  }

  /// Every image at the surface's new size - after `gpu` was resized.
  pub(crate) fn resize(&mut self, gpu: &Gpu) {
    self.screen = gpu.config.clone();
    let (width, height) = (self.screen.width, self.screen.height);
    self.depth.resize(&self.device, &self.screen);
    self.depth_texture = Texture::create_depth_texture(&self.device, &self.screen, "depth_texture");
    self.blur.resize(&self.device, &self.screen);
    for (name, target) in self.targets.iter_mut().filter(|(name, _)| !self.sized.contains_key(*name)) {
      *target = offscreen_texture(&self.device, width.max(1), height.max(1), self.screen.format, name);
    }
    self.images_changed = true;
  }

  /// The images shaders read, to `shaders`, when they were rebuilt (a bind
  /// group is tied to the texture view it was made with): the depth copy,
  /// and what Fullscreen shaders read by name.
  pub(crate) fn hand_to_shaders(&mut self, shaders: &mut ShaderLibrary) {
    if !std::mem::take(&mut self.images_changed) {
      return;
    }
    shaders.set_depth_copy(self.depth.foam_depth_copy.view.clone(), self.depth.foam_depth_copy.sampler.clone());
    shaders.set_screen_inputs(self.screen_inputs());
  }

  /// The images Fullscreen shaders read, by name - the world drawn this
  /// frame ("scene"), the world blurred ("blurred"), and every one of the
  /// game's own targets (see `add_target`).
  fn screen_inputs(&self) -> Vec<(&str, wgpu::TextureView, wgpu::Sampler)> {
    let mut inputs = vec![
      ("scene", self.blur.scene_color.view.clone(), self.blur.scene_color.sampler.clone()),
      ("blurred", self.blur.blurred_view.clone(), self.blur.sampler.clone()),
    ];
    inputs.extend(self.targets.iter().map(|(name, target)| (name.as_str(), target.view.clone(), target.sampler.clone())));
    inputs
  }

  /// An image of the game's own, `name`d, the size of the screen - drawn
  /// into by the frame plan's steps between `.target(name, clear)` and
  /// `.end_target()`, and read by a Fullscreen shader that has `name` in its
  /// `inputs` (a HUD drawn apart, then blended over the world). Kept for the
  /// app's life, through every scene. "scene" and "blurred" are the
  /// engine's own images, and can't be taken.
  pub fn add_target(&mut self, name: &str) {
    if BUILTIN_SCREEN_INPUTS.contains(&name) {
      eprintln!("add_target: \"{name}\" is one of the engine's own images ({}) - pick another name", BUILTIN_SCREEN_INPUTS.join(", "));
      return;
    }
    if self.targets.contains_key(name) {
      return;
    }
    let target = offscreen_texture(&self.device, self.screen.width.max(1), self.screen.height.max(1), self.screen.format, name);
    self.targets.insert(name.to_owned(), target);
    self.images_changed = true;
  }

  /// `add_target`, at `width` x `height` pixels instead of the screen's
  /// size, kept at it when the window's resized - a picture for a screen in
  /// the world (see App::add_display_target), the same sharpness however big
  /// the window. A target of that name already there is left as it is.
  pub fn add_sized_target(&mut self, name: &str, width: u32, height: u32) {
    if BUILTIN_SCREEN_INPUTS.contains(&name) {
      eprintln!("add_sized_target: \"{name}\" is one of the engine's own images ({}) - pick another name", BUILTIN_SCREEN_INPUTS.join(", "));
      return;
    }
    if self.targets.contains_key(name) {
      return;
    }
    let target = offscreen_texture(&self.device, width.max(1), height.max(1), self.screen.format, name);
    self.targets.insert(name.to_owned(), target);
    self.sized.insert(name.to_owned(), (width.max(1), height.max(1)));
    self.images_changed = true;
  }

  /// The image of the target `name`, if there is one.
  pub(crate) fn target(&self, name: &str) -> Option<&Texture> {
    self.targets.get(name)
  }

  /// How big the target `name` is in pixels (the screen's size, unless it
  /// was added with one of its own).
  pub fn target_size(&self, name: &str) -> Option<(u32, u32)> {
    self.targets.contains_key(name).then(|| self.sized.get(name).copied().unwrap_or((self.screen.width.max(1), self.screen.height.max(1))))
  }

  /// Whether the game added a target `name` (see `add_target`).
  pub fn has_target(&self, name: &str) -> bool {
    self.targets.contains_key(name)
  }

  /// The last second's frames, measured - only while measuring is on (see
  /// tooling::profile::set_enabled), and from a second after it's turned on.
  pub fn stats(&self) -> Option<&FrameStats> {
    self.log.latest.as_ref()
  }
}
