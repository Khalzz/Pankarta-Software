//! The Vulkan stutter, and nothing else - no engine. This is the case from
//! `zz_blink_min.rs` that stuttered (`MIN_SCENE=1 MIN_MARK=1`), with its
//! switches taken out:
//!
//! 1. An orange triangle is drawn into an off-screen image (with a depth
//!    buffer and a uniform written every frame), the way the engine draws
//!    its scene.
//! 2. That image is copied onto the window by a full-screen triangle, the
//!    way engine/blit does.
//! 3. A small blue triangle is drawn straight onto the window, after the
//!    copy, turning with the orange one.
//!
//! Each frame turns them by the same small step, so a frame shown twice or
//! out of order is a visible hitch. If both triangles jump back together,
//! the window is showing an old frame (presentation). If only the orange
//! one does, the copy read an old image.
//!
//! Vulkan, vsync on (wgpu's AutoVsync), 800x600 - like the engine's window:
//!
//!     cargo run --release --example blink_repro
//!     cargo run --release --example blink_repro -- dx12     (for comparison)
//!     cargo run --release --example blink_repro -- direct   (orange one drawn onto the window, no copy)
//!
//! See docs/graphics_backend.md.

/// How far the triangles turn each frame (radians).
const STEP: f32 = 0.01;
const BACKGROUND: wgpu::Color = wgpu::Color { r: 0.25, g: 0.45, b: 0.7, a: 1.0 };

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dx12 = args.iter().any(|arg| arg == "dx12");
    let direct = args.iter().any(|arg| arg == "direct");

    let sdl = sdl2::init().unwrap();
    let video = sdl.video().unwrap();
    let mut window = video.window("blink_repro", 800, 600).vulkan().resizable().position_centered().build().unwrap();
    let mut events = sdl.event_pump().unwrap();

    let backends = if dx12 { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor { backends, flags: wgpu::InstanceFlags::empty(), ..Default::default() });
    let surface = unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::from_window(&window).unwrap()).unwrap() };
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        ..Default::default()
    }))
    .unwrap();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
    let caps = surface.get_capabilities(&adapter);
    let (width, height) = window.size();
    let mut config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format: caps.formats[0],
        width,
        height,
        present_mode: wgpu::PresentMode::AutoVsync,
        alpha_mode: wgpu::CompositeAlphaMode::Opaque,
        view_formats: vec![],
        desired_maximum_frame_latency: 3,
    };
    surface.configure(&device, &config);
    let info = adapter.get_info();
    let title = format!("blink_repro | {:?} | {} | {}", info.backend, info.name, if direct { "direct" } else { "offscreen + copy" });
    println!("{title}");
    window.set_title(&title).unwrap();

    let mut scene = Scene::new(&device, config.format, config.width, config.height);
    let mut angle = 0.0f32;

    'running: loop {
        for event in events.poll_iter() {
            match event {
                sdl2::event::Event::Quit { .. } => break 'running,
                sdl2::event::Event::Window { win_event: sdl2::event::WindowEvent::SizeChanged(w, h), .. } => {
                    config.width = w.max(1) as u32;
                    config.height = h.max(1) as u32;
                    surface.configure(&device, &config);
                    scene = Scene::new(&device, config.format, config.width, config.height);
                }
                _ => {}
            }
        }
        let frame = match surface.get_current_texture() {
            Ok(frame) => frame,
            Err(error) => {
                eprintln!("frame skipped: {error}");
                surface.configure(&device, &config);
                continue;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        angle += STEP;
        queue.write_buffer(&scene.uniform, 0, &as_bytes(&[angle, 0.0, 0.0, 0.0]));
        if direct {
            scene.draw_triangle(&mut encoder, &view);
            scene.draw_mark(&mut encoder, &view);
        } else {
            scene.draw_triangle(&mut encoder, &scene.color);
            scene.copy_and_mark(&mut encoder, &view);
        }
        queue.submit([encoder.finish()]);
        frame.present();
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
}

fn as_bytes(values: &[f32; 4]) -> [u8; 16] {
    let mut bytes = [0; 16];
    for (chunk, value) in bytes.chunks_exact_mut(4).zip(values) {
        chunk.copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

const SHADER: &str = r#"
@group(0) @binding(0) var<uniform> turn: vec4<f32>;
@vertex fn vs_triangle(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let a = turn.x + f32(i) * 2.0944;
    return vec4<f32>(cos(a) * 0.6, sin(a) * 0.6, 0.5, 1.0);
}
@fragment fn fs_triangle() -> @location(0) vec4<f32> { return vec4<f32>(0.9, 0.6, 0.2, 1.0); }
@vertex fn vs_mark(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let a = turn.x + f32(i) * 2.0944;
    return vec4<f32>(cos(a) * 0.25, sin(a) * 0.25, 0.5, 1.0);
}
@fragment fn fs_mark() -> @location(0) vec4<f32> { return vec4<f32>(0.1, 0.2, 0.9, 1.0); }

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;
struct Out { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_copy(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}
@fragment fn fs_copy(in: Out) -> @location(0) vec4<f32> { return textureSample(image, image_sampler, in.uv); }
"#;

/// The off-screen image and its depth, the angle's uniform, and the three
/// pipelines: the orange triangle, the copy onto the window, the blue mark.
struct Scene {
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    uniform: wgpu::Buffer,
    triangle: wgpu::RenderPipeline,
    triangle_group: wgpu::BindGroup,
    copy: wgpu::RenderPipeline,
    copy_group: wgpu::BindGroup,
    mark: wgpu::RenderPipeline,
    mark_group: wgpu::BindGroup,
}

impl Scene {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let texture = |format, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] })
                .create_view(&Default::default())
        };
        let color = texture(format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        let depth = texture(wgpu::TextureFormat::Depth32Float, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let target = [Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })];
        let pipeline = |vertex: &str, fragment: &str, depth: Option<wgpu::DepthStencilState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState { module: &module, entry_point: Some(vertex), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(fragment), targets: &target, compilation_options: Default::default() }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let triangle = pipeline("vs_triangle", "fs_triangle", Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::GreaterEqual,
            stencil: Default::default(),
            bias: Default::default(),
        }));
        let copy = pipeline("vs_copy", "fs_copy", None);
        let mark = pipeline("vs_mark", "fs_mark", None);
        let uniform_group = |pipeline: &wgpu::RenderPipeline| {
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] })
        };
        let triangle_group = uniform_group(&triangle);
        let mark_group = uniform_group(&mark);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let copy_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &copy.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&color) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        Self { color, depth, uniform, triangle, triangle_group, copy, copy_group, mark, mark_group }
    }

    /// The orange triangle into `target`, cleared first, with depth.
    fn draw_triangle(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(BACKGROUND), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.triangle);
        pass.set_bind_group(0, &self.triangle_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The off-screen image copied onto the window, then the blue mark on top.
    fn copy_and_mark(&self, encoder: &mut wgpu::CommandEncoder, screen: &wgpu::TextureView) {
        let mut pass = Self::screen_pass(encoder, screen);
        pass.set_pipeline(&self.copy);
        pass.set_bind_group(0, &self.copy_group, &[]);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&self.mark);
        pass.set_bind_group(0, &self.mark_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// "direct" mode: the blue mark over what's on the window already.
    fn draw_mark(&self, encoder: &mut wgpu::CommandEncoder, screen: &wgpu::TextureView) {
        let mut pass = Self::screen_pass(encoder, screen);
        pass.set_pipeline(&self.mark);
        pass.set_bind_group(0, &self.mark_group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn screen_pass<'e>(encoder: &'e mut wgpu::CommandEncoder, screen: &wgpu::TextureView) -> wgpu::RenderPass<'e> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("screen"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: screen, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        })
    }
}
