

use crate::rendering::debug_views::{DebugViews, WireframeRenderer};
use crate::rendering::camera::handler::CameraResources;
use crate::core::frame::light::LightSlot;
use crate::rendering::render_pipeline::shadow_casting::{shadow_bias, ShadowCasting};
use crate::core::gpu::Gpu;
use crate::rendering::models::model::Mesh;
use crate::core::texture::Texture;
use crate::core::shader_library::ShaderLibrary;

/**
 * # Renderer
 *
 * The 3D world and how it's drawn (`app.renderer`): the camera buffer,
 * culling, instances, what casts shadows, the draw list and its debug views.
 * The GPU is `app.gpu`, the frame's images `app.frame`, the light and shadows
 * `app.environment`.
 * What a scene draws (its nodes, cameras) lives on the scene itself.
 */
/// The `color` parameter's default for the built-in materials that have one.
const WHITE_BY_DEFAULT: &str = "(params: { \"color\": (1.0, 1.0, 1.0, 1.0) })";

pub struct Renderer {

  /// The active camera's GPU buffer and bind group - filled from whichever
  /// camera the active scene has selected, every frame.
  pub camera_resources: CameraResources,
  /// What models cast shadows with, and which held still - see
  /// render_pipeline::shadow_casting.
  pub(crate) shadow_casting: ShadowCasting,
  /// What the scene passes draw - see render_pipeline::draw_list.
  pub(crate) draw_list: Option<crate::rendering::render_pipeline::draw_list::DrawList>,
  /// Frustum culling for the scene passes - see render_pipeline::culling.
  pub(crate) culling: crate::rendering::render_pipeline::culling::Culling,
  /// This frame's instance data, per model buffer, uploaded through
  /// `instance_belt` at the start of the frame's commands (see App::render).
  pub(crate) instance_uploads: Vec<(wgpu::Buffer, Vec<crate::rendering::instance_management::InstanceRaw>)>,
  /// Staging memory for those uploads, used again every frame - a
  /// `queue.write_buffer` per model makes a new staging buffer each time.
  pub(crate) instance_belt: wgpu::util::StagingBelt,
  /// The engine's debug views - see rendering::debug_views.
  pub debug: DebugViews,
  pub(crate) wireframe: WireframeRenderer,
  /// The shadow bias this GPU can do - see render_pipeline::shadow_casting::shadow_bias.
  pub(crate) shadow_bias: wgpu::DepthBiasState,
}

impl Renderer {
  /// The renderer for `gpu`.
  pub fn new(gpu: &Gpu) -> Renderer {
    let Gpu { device, config, .. } = gpu;
    let backend = gpu.backend();
    // Mesh places from the pose buffer where vertex shaders can read storage
    // buffers - see docs/instanced_parts.md. Before any mesh layout is made.
    let parts_in_storage = gpu.downlevel.contains(wgpu::DownlevelFlags::VERTEX_STORAGE);
    if !parts_in_storage {
        log::info!("vertex shaders can't read storage buffers here ({backend}) - meshes are placed from their uniforms");
    }
    crate::rendering::models::model::set_parts_in_storage(parts_in_storage);


    let camera_resources = CameraResources::new(&device, &config);
    // The shadow pass is bound like the models are (see below).
    let model_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Shadow pipeline layout"),
        bind_group_layouts: &[&Texture::create_bind_group_layout(&device), &camera_resources.bind_group_layout, &Mesh::create_bind_group_layout(&device), &LightSlot::create_bind_group_layout(&device)],
        push_constant_ranges: &[],
    });
    // OpenGL can't clamp a depth bias - see docs/graphics_backend.md.
    let can_clamp_bias = gpu.downlevel.contains(wgpu::DownlevelFlags::DEPTH_BIAS_CLAMP);
    if !can_clamp_bias {
        log::info!("this GPU can't clamp a depth bias ({backend}) - shadows without a slope bias");
    }
    let shadow_bias = shadow_bias(can_clamp_bias);
    let shadow_casting = ShadowCasting::new(&device, &model_layout, shadow_bias);

    let wireframe = WireframeRenderer::new(&device, config.format, &camera_resources.bind_group_layout);


    let culling = crate::rendering::render_pipeline::culling::Culling::new(&device);

    Renderer {
      camera_resources,
      shadow_casting,
      draw_list: None,
      culling,
      instance_uploads: Vec::new(),
      instance_belt: wgpu::util::StagingBelt::new(64 * 1024),
      debug: DebugViews::default(),
      wireframe,
      shadow_bias,
    }
  }

  /// The shader library every model is drawn from (see core::shader_library):
  /// built when first used, with these bind groups - the mesh's texture, the
  /// camera, the mesh's transform, the light - and the world's own materials.
  pub(crate) fn shader_library(&self, gpu: &Gpu) -> ShaderLibrary {
    let device = &gpu.device;
    let mut shaders = ShaderLibrary::new(
        device.clone(),
        gpu.queue.clone(),
        gpu.config.format,
        [
            Texture::create_bind_group_layout(device),
            self.camera_resources.bind_group_layout.clone(),
            Mesh::create_bind_group_layout(device),
            LightSlot::create_bind_group_layout(device),
        ],
    );
    shaders.shadow_bias = self.shadow_bias;
    shaders.add(crate::core::shader_library::TILED, include_str!("../shaders/materials/tiled.wgsl"), Some(WHITE_BY_DEFAULT));
    shaders.add(crate::core::shader_library::COLORED, include_str!("../shaders/materials/colored.wgsl"), Some(WHITE_BY_DEFAULT));
    shaders
  }

  /// Frustum culling on: the scene passes skip what the camera can't see
  /// (shadows still come from everything). On by default; off is for
  /// measuring what it saves.
  pub fn set_frustum_culling(&mut self, on: bool) {
    self.culling.enabled = on;
  }

  pub fn frustum_culling(&self) -> bool {
    self.culling.enabled
  }

  // Everything here is sized off the surface - called from App::resize,
  // after `gpu` was resized.
  pub(crate) fn resize(&mut self, gpu: &Gpu) {
    self.camera_resources.resize(gpu.config.width, gpu.config.height);
  }
}
