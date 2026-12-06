// Blink hunt, kept with zz_stick_test.rs: the smallest SDL2 + wgpu program,
// no engine at all. The same window as the engine's (SDL2, Vulkan flag,
// resizable) and the same surface setup, cleared to one sky-blue every frame.
// If this blinks, the blink is SDL2 + wgpu, not the engine.
// Env vars: BACKEND=dx12 (default Vulkan), PRESENT=fifo|relaxed|immediate.
// The engine's own setup, one difference at a time (MIN_ALL=1: all of them):
// MIN_HIDDEN=1 made hidden and shown after the surface is set up, with
// allow_highdpi and SDL_VIDEO_MINIMIZE_ON_FOCUS_LOSS=0; MIN_COPY=1 the
// surface's images copyable too; MIN_FLAGS=1 wgpu's default instance flags
// (validation in debug builds).
// MIN_SCENE=1: like the engine's frame - a triangle drawn into an off-screen
// image (with depth, a uniform written every frame), then that image copied
// onto the window by a full-screen triangle ("opaque" then "blit").
// MIN_DIRECT=1 (with MIN_SCENE): the triangle drawn straight onto the window
// instead - no off-screen image, no copy.
// MIN_LATE=1 (with MIN_SCENE): the off-screen drawing submitted first, and
// only then the window's next image asked for, copied onto and shown.
// MIN_MARK=1 (with MIN_SCENE): after the copy, a small blue triangle drawn
// straight onto the window, turning with the orange one. If only the orange
// one jumps back, the copy read an old off-screen image; if both jump back
// together, the window showed an old frame.

fn main() {
    let all = std::env::var("MIN_ALL").is_ok();
    let on = |name: &str| all || std::env::var(name).is_ok();
    let (hidden, copy, flags) = (on("MIN_HIDDEN"), on("MIN_COPY"), on("MIN_FLAGS"));
    println!("blink_min: hidden {hidden}, copy {copy}, flags {flags}");
    if hidden {
        std::env::set_var("SDL_VIDEO_MINIMIZE_ON_FOCUS_LOSS", "0");
    }
    let sdl = sdl2::init().unwrap();
    let video = sdl.video().unwrap();
    let mut builder = video.window("blink_min", 800, 600);
    builder.vulkan().resizable().position_centered();
    if hidden {
        builder.allow_highdpi().hidden();
    }
    let mut window = builder.build().unwrap();
    let mut events = sdl.event_pump().unwrap();

    let backends = if std::env::var("BACKEND").as_deref() == Ok("dx12") { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor { backends, flags: if flags { wgpu::InstanceFlags::default().with_env() } else { wgpu::InstanceFlags::empty() }, ..Default::default() });
    let surface = unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::from_window(&window).unwrap()).unwrap() };
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        ..Default::default()
    }))
    .unwrap();
    let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
    let caps = surface.get_capabilities(&adapter);
    let present_mode = match std::env::var("PRESENT").as_deref() {
        Ok("fifo") => wgpu::PresentMode::Fifo,
        Ok("relaxed") => wgpu::PresentMode::FifoRelaxed,
        Ok("immediate") => wgpu::PresentMode::Immediate,
        _ => wgpu::PresentMode::AutoVsync,
    };
    let (width, height) = window.size();
    let mut config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | if copy { caps.usages & wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() },
        format: caps.formats[0],
        width,
        height,
        present_mode,
        alpha_mode: wgpu::CompositeAlphaMode::Opaque,
        view_formats: vec![],
        desired_maximum_frame_latency: 3,
    };
    surface.configure(&device, &config);
    if hidden {
        window.show();
    }
    println!("blink_min: {:?}, {:?}, {:?}", adapter.get_info().backend, config.format, config.present_mode);
    let scene = std::env::var("MIN_SCENE").is_ok().then(|| Scene::new(&device, config.format, config.width, config.height));
    println!("blink_min: scene {}, late {}, mark {}", scene.is_some(), std::env::var("MIN_LATE").is_ok(), std::env::var("MIN_MARK").is_ok());
    let mut time = 0.0f32;

    'running: loop {
        for event in events.poll_iter() {
            match event {
                sdl2::event::Event::Quit { .. } => break 'running,
                sdl2::event::Event::Window { win_event: sdl2::event::WindowEvent::SizeChanged(w, h), .. } => {
                    config.width = w.max(1) as u32;
                    config.height = h.max(1) as u32;
                    surface.configure(&device, &config);
                }
                _ => {}
            }
        }
        let late = scene.is_some() && std::env::var("MIN_LATE").is_ok();
        if late {
            time += 0.01;
            let mut encoder = device.create_command_encoder(&Default::default());
            scene.as_ref().unwrap().draw_scene(&queue, &mut encoder, None, time);
            queue.submit([encoder.finish()]);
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
        if let (Some(scene), true) = (&scene, late) {
            scene.blit(&mut encoder, &view);
        } else if let Some(scene) = &scene {
            time += 0.01;
            scene.draw(&queue, &mut encoder, &view, time);
        } else {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.25, g: 0.45, b: 0.7, a: 1.0 }), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        }
        queue.submit([encoder.finish()]);
        frame.present();
    }
}

/// Runs a future to its end on this thread (no async runtime needed here).
fn pollster_block<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
}

const SHADER: &str = r#"
@group(0) @binding(0) var<uniform> turn: vec4<f32>;
@vertex fn vs_tri(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let a = turn.x + f32(i) * 2.0944;
    return vec4<f32>(cos(a) * 0.6, sin(a) * 0.6, 0.5, 1.0);
}
@fragment fn fs_tri() -> @location(0) vec4<f32> { return vec4<f32>(0.9, 0.6, 0.2, 1.0); }
@vertex fn vs_mark(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let a = turn.x + f32(i) * 2.0944;
    return vec4<f32>(cos(a) * 0.25, sin(a) * 0.25, 0.5, 1.0);
}
@fragment fn fs_mark() -> @location(0) vec4<f32> { return vec4<f32>(0.1, 0.2, 0.9, 1.0); }

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;
struct Out { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_blit(@builtin(vertex_index) i: u32) -> Out {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}
@fragment fn fs_blit(in: Out) -> @location(0) vec4<f32> { return textureSample(image, image_sampler, in.uv); }
"#;

/// The engine's frame in miniature - see MIN_SCENE.
struct Scene {
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    uniform: wgpu::Buffer,
    draw: wgpu::RenderPipeline,
    draw_group: wgpu::BindGroup,
    blit: wgpu::RenderPipeline,
    blit_group: wgpu::BindGroup,
    mark: wgpu::RenderPipeline,
    mark_group: wgpu::BindGroup,
}

impl Scene {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let texture = |format, usage| device.create_texture(&wgpu::TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] }).create_view(&Default::default());
        let color = texture(format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        let depth = texture(wgpu::TextureFormat::Depth32Float, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let target = [Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })];
        let draw = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_tri"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_tri"), targets: &target, compilation_options: Default::default() }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: true, depth_compare: wgpu::CompareFunction::GreaterEqual, stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let blit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_blit"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_blit"), targets: &target, compilation_options: Default::default() }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let draw_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &draw.get_bind_group_layout(0), entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let blit_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &blit.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&color) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) }],
        });
        let mark = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_mark"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_mark"), targets: &target, compilation_options: Default::default() }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let mark_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &mark.get_bind_group_layout(0), entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] });
        Self { color, depth, uniform, draw, draw_group, blit, blit_group, mark, mark_group }
    }

    fn draw(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, screen: &wgpu::TextureView, time: f32) {
        let direct = std::env::var("MIN_DIRECT").is_ok();
        self.draw_scene(queue, encoder, direct.then_some(screen), time);
        if !direct {
            self.blit(encoder, screen);
        }
    }

    /// The triangle into the off-screen image - or onto `screen`, if given.
    fn draw_scene(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, screen: Option<&wgpu::TextureView>, time: f32) {
        queue.write_buffer(&self.uniform, 0, bytemuck_f32(&[time, 0.0, 0.0, 0.0]));
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("opaque"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: screen.unwrap_or(&self.color), resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.25, g: 0.45, b: 0.7, a: 1.0 }), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.draw);
            pass.set_bind_group(0, &self.draw_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// The off-screen image copied onto `screen`.
    fn blit(&self, encoder: &mut wgpu::CommandEncoder, screen: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("blit"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: screen, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.blit);
        pass.set_bind_group(0, &self.blit_group, &[]);
        pass.draw(0..3, 0..1);
        if std::env::var("MIN_MARK").is_ok() {
            pass.set_pipeline(&self.mark);
            pass.set_bind_group(0, &self.mark_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

fn bytemuck_f32(values: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(values.as_ptr() as *const u8, std::mem::size_of_val(values)) }
}
