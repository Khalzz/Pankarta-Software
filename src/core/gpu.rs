//! The GPU (`Gpu`, on `app.gpu`), and small helpers for it that any system
//! can use.

use wgpu::{Buffer, Device, DeviceDescriptor, InstanceDescriptor, Limits, Queue, RenderPipeline, Surface, SurfaceConfiguration, TextureUsages};

use crate::core::graphics_backend::GraphicsBackend;
use crate::core::window::Window;

/// The GPU and the window's surface (`app.gpu`): the device and queue
/// everything is drawn with, and the surface's settings (size, format,
/// vsync). See docs/engine_structure.md.
pub struct Gpu {
  // 'static: create_surface_unsafe doesn't actually borrow the window (it
  // copies the raw window/display handles out), so there's no real lifetime
  // to track here.
  pub surface: Surface<'static>,
  pub device: Device,
  pub queue: Queue,
  pub config: SurfaceConfiguration,
  /// The graphics API it's drawing with - see `backend`.
  backend: GraphicsBackend,
  /// What this GPU can and can't do beyond the basics.
  pub(crate) downlevel: wgpu::DownlevelFlags,
}

impl Gpu {
  /// The graphics API it's drawing with - the one asked for, or what `Auto`
  /// picked (never `Auto` itself).
  pub fn backend(&self) -> GraphicsBackend {
    self.backend
  }

  /// The GPU on `backend` (see GraphicsBackend), drawing to `window` - an
  /// error, not a crash, when this machine can't draw with it.
  pub async fn new(window: &Window, backend: GraphicsBackend) -> Result<Gpu, String> {
    // Auto on Windows: DirectX 12 first, the rest only if it fails
    // (docs/graphics_backend.md).
    if cfg!(windows) && backend == GraphicsBackend::Auto {
      match Box::pin(Self::new(window, GraphicsBackend::Dx12)).await {
        Ok(gpu) => return Ok(gpu),
        Err(error) => log::warn!("DirectX 12 failed, letting wgpu pick: {error}"),
      }
    }
    // wgpu validates every call in debug builds (release builds never do);
    // the WGPU_VALIDATION / WGPU_DEBUG environment variables ("0" or "1")
    // override that either way. Measure speed in release: debug builds of
    // wgpu itself are slower, DX12's much more than Vulkan's.
    let flags = wgpu::InstanceFlags::default().with_env();
    let instance = wgpu::Instance::new(&InstanceDescriptor { backends: backend.wgpu_backends(), flags, ..Default::default() });
    let surface = unsafe {
        let target = wgpu::SurfaceTargetUnsafe::from_window(window.sdl_window()).map_err(|error| error.to_string())?;
        instance.create_surface_unsafe(target).map_err(|error| format!("couldn't draw to the window with {backend}: {error}"))?
    };

    let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        ..Default::default()
    }).await.map_err(|error| format!("no GPU can draw with {backend} here: {error}"))?;
    let info = adapter.get_info();
    let backend = GraphicsBackend::from_wgpu(info.backend);
    log::info!("drawing with {backend} on {} (driver: {} {})", info.name, info.driver, info.driver_info);

    let (device, queue) = adapter.request_device(
        &DeviceDescriptor {
            label: None,
            // Timestamps where there are, for the engine log's GPU times
            // (see tooling::gpu_timer).
            required_features: adapter.features() & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
            // Images as big as this GPU draws, for captures (see frame::capture).
            required_limits: Limits { max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d, ..Limits::default() },
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        },
    ).await.map_err(|error| format!("the GPU couldn't start on {backend}: {error}"))?;

    // Surface settings
    let surface_caps = surface.get_capabilities(&adapter);
    let surface_format = surface_caps.formats;

    let config = wgpu::SurfaceConfiguration {
        // COPY_SRC where the screen allows it: the always-on-top UI (a modal)
        // blurs a copy of the frame drawn so far, HUD included - see
        // BlurRender::blur_backdrop. Without it, it blurs only the world.
        usage: TextureUsages::RENDER_ATTACHMENT | (surface_caps.usages & TextureUsages::COPY_SRC),
        format: surface_format[0],
        // Real backing pixels, not the window's points - on a HiDPI/Retina
        // display those differ (see Window::pixel_size's own doc comment), and
        // the GPU surface needs the real pixel count to actually render at
        // native display resolution instead of being upscaled.
        width: window.pixel_size.width,
        height: window.pixel_size.height,
        // Vsync on by default - see set_vsync.
        present_mode: Self::present_mode(true),
        // Explicitly Opaque rather than surface_caps.alpha_modes[0] (whatever the
        // driver happens to report first) - the window should never be
        // alpha-composited against the desktop behind it. Every frame's alpha
        // channel already ends up 1.0 by the time it reaches the swapchain, but
        // leaving the *declared* mode to chance still lets Windows' compositor
        // treat this surface as alpha-aware for its own purposes - the likely
        // cause of the Alt-Tab/taskbar live thumbnail blinking. Opaque is
        // virtually always supported for a desktop swapchain, but fall back to
        // whatever's first if it somehow isn't.
        alpha_mode: if surface_caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            surface_caps.alpha_modes[0]
        },
        view_formats: vec![],
        // 1 meant the CPU couldn't start a new frame until the GPU had
        // actually finished presenting the last one - get_current_texture()
        // was blocking on that every frame (~2.5ms/frame). 3 lets the CPU
        // queue further ahead instead of stalling there, for a few extra ms of
        // input latency - a standard tradeoff.
        desired_maximum_frame_latency: 3,
    };

    surface.configure(&device, &config);
    log::info!("surface: {}x{}, {:?}, {:?} of {:?}", config.width, config.height, config.format, config.present_mode, surface_caps.present_modes);

    let downlevel = adapter.get_downlevel_capabilities().flags;
    Ok(Gpu { surface, device, queue, config, backend, downlevel })
  }

  /// Vsync on: frames wait for the screen's refresh (no tearing, no GPU
  /// running flat out on a menu). Off: as many frames as the GPU can make -
  /// for measuring real throughput, or a player who wants it. On by default;
  /// can change while the game runs.
  pub fn set_vsync(&mut self, vsync: bool) {
    let present_mode = Self::present_mode(vsync);
    if self.config.present_mode != present_mode {
      log::info!("present mode: {present_mode:?}");
      self.config.present_mode = present_mode;
      self.surface.configure(&self.device, &self.config);
    }
  }

  pub fn vsync(&self) -> bool {
    self.config.present_mode == Self::present_mode(true)
  }

  /// The surface's present mode for vsync on or off - wgpu's Auto modes
  /// pick the best one this GPU supports (Fifo/FifoRelaxed on; Mailbox, which
  /// doesn't tear, or Immediate off), so either works on every GPU.
  fn present_mode(vsync: bool) -> wgpu::PresentMode {
    if vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync }
  }

  /// The surface at the window's new size, in pixels.
  pub(crate) fn resize(&mut self, width: u32, height: u32) {
    self.config.width = width;
    self.config.height = height;
    self.surface.configure(&self.device, &self.config);
  }
}


/// Makes `buffer` (`usage`, written to) at least `needed` bytes - a new one,
/// twice as big at least, only when it's too small; otherwise kept as it is.
pub(crate) fn grow_buffer(buffer: &mut Buffer, device: &Device, needed: u64, usage: wgpu::BufferUsages) {
    if needed <= buffer.size() {
        return;
    }
    *buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: needed.max(buffer.size() * 2),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
}


pub fn create_render_pipeline(device: &wgpu::Device, layout: &wgpu::PipelineLayout, color_format: wgpu::TextureFormat, depth_format: Option<wgpu::TextureFormat>, vertex_layouts: &[wgpu::VertexBufferLayout], shader: wgpu::ShaderModuleDescriptor, cull_mode: Option<wgpu::Face>, depth_write_enabled: bool) -> RenderPipeline {
    let shader = device.create_shader_module(shader);

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Render Pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: vertex_layouts,
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode,
            // Setting this to anything other than Fill requires Features::NON_FILL_POLYGON_MODE
            polygon_mode: wgpu::PolygonMode::Fill,
            // Requires Features::DEPTH_CLIP_CONTROL
            unclipped_depth: false,
            // Requires Features::CONSERVATIVE_RASTERIZATION
            conservative: false,
        },
        depth_stencil: depth_format.map(|format| wgpu::DepthStencilState {
            format,
            // Transparent geometry passes `false` here - it still TESTS depth
            // (opaque geometry in front still occludes it) but doesn't WRITE
            // it, so transparent faces don't occlude each other and every one
            // gets to blend. (Draw order between them is still unsorted -
            // that's a separate, bigger fix.)
            depth_write_enabled,
            // Reversed-Z: near = 1.0, far = 0.0, so "closer" means "greater".
            depth_compare: wgpu::CompareFunction::Greater,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: 1,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview: None,
        cache: None,
    })
}

pub fn create_line_render_pipeline(device: &wgpu::Device, layout: &wgpu::PipelineLayout, color_format: wgpu::TextureFormat, depth_format: Option<wgpu::TextureFormat>, vertex_layouts: &[wgpu::VertexBufferLayout], shader: wgpu::ShaderModuleDescriptor,) -> RenderPipeline {
    let shader = device.create_shader_module(shader);

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Render Pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: vertex_layouts,
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),

        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::LineList,
            ..Default::default()
        },
        depth_stencil: depth_format.map(|format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: true,
            // Reversed-Z: near = 1.0, far = 0.0, so "closer" means "greater".
            depth_compare: wgpu::CompareFunction::Greater,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: 1,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview: None,
        cache: None,
    })
}

/// A corner of a quad covering the screen, with where it is in a texture -
/// for passes drawn over the whole of an image (the blur, the depth view).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct QuadVertex {
    pub position: [f32; 3],
    pub tex_coords: [f32; 2],
}

impl QuadVertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2];

    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<QuadVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// A color target for a render pass, loaded with `load`, kept.
pub(crate) fn color_attachment(view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        resolve_target: None,
        ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
    })
}

/// A depth target for a render pass, loaded with `load`, kept.
pub(crate) fn depth_attachment(view: &wgpu::TextureView, load: wgpu::LoadOp<f32>) -> Option<wgpu::RenderPassDepthStencilAttachment<'_>> {
    Some(wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Store }),
        stencil_ops: None,
    })
}
