//! Pictures of the scene at any size, whatever the window's - a photo mode,
//! a banner, a thumbnail:
//!
//!     let photo = app.capture(Capture::new(3840, 2160, "photos/banner.png"));
//!     // ...on a later frame:
//!     match photo.result() { None => {} /* not yet */ Some(Ok(path)) => {} Some(Err(why)) => {} }
//!
//! The next frame is drawn a second time, into an image of the picture's
//! size: the scene's frame plan (or the capture's own) without its UI steps.
//! Nothing moves between the two. It's drawn `smoothing` times bigger each
//! way and shrunk down, which is what smooths the edges (the engine has no
//! other anti-aliasing).
//!
//! The picture shows the biggest area of its shape that fits in the middle
//! of the window's view (see `Capture::frame_in`) - wider than the window,
//! what's above and below is cut off - so what's framed on screen is what
//! comes out.
//!
//! The scene's `after_cameras` runs again for it, with no time passing, so
//! what a game works out from the camera and `window.pixel_size` there fits
//! the picture.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use nalgebra::Vector3;

use crate::core::app::{App, Size};
use crate::core::frame::{FramePlan, FrameStep};

/// The most pixels drawn at once, smoothing included: each takes some 30
/// bytes across the images a frame is drawn with.
const MAX_PIXELS: u64 = 8192 * 8192;
/// The most read back from the GPU at once, in bytes.
const READ_AT_ONCE: u64 = 64 << 20;

/// A picture to take - see the module doc.
pub struct Capture {
    pub width: u32,
    pub height: u32,
    /// How many times bigger each way it's drawn before it's shrunk: 1 for
    /// none, 2 or 4 for smooth edges. Lowered if this GPU can't draw that big.
    pub smoothing: u32,
    /// Where the PNG goes - its folder is made if it isn't there.
    pub path: PathBuf,
    /// What's drawn - None: the scene's own plan.
    pub plan: Option<FramePlan>,
}

impl Capture {
    pub fn new(width: u32, height: u32, path: impl Into<PathBuf>) -> Self {
        Self { width, height, smoothing: 2, path: path.into(), plan: None }
    }

    pub fn smoothing(mut self, smoothing: u32) -> Self {
        self.smoothing = smoothing;
        self
    }

    pub fn plan(mut self, plan: FramePlan) -> Self {
        self.plan = Some(plan);
        self
    }

    /// The part of a `view` (width, height) a `picture` of that shape shows:
    /// its width and height, in the view's units - in the view's middle.
    pub fn frame_in(picture: (f32, f32), view: (f32, f32)) -> (f32, f32) {
        let shape = picture.0 / picture.1;
        if shape > view.0 / view.1 {
            (view.0, view.0 / shape)
        } else {
            (view.1 * shape, view.1)
        }
    }
}

type Outcome = Result<PathBuf, String>;

/// A picture asked for (see `App::capture`): how it went, once it has.
pub struct CaptureResult(Arc<Mutex<Option<Outcome>>>);

impl CaptureResult {
    /// Where it was saved or why it wasn't - None while it isn't done, and
    /// after it's been told once.
    pub fn result(&self) -> Option<Outcome> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take()
    }
}

/// The pictures asked for and not drawn yet, and the ones being saved.
#[derive(Default)]
pub(crate) struct Captures {
    waiting: Vec<(Capture, Arc<Mutex<Option<Outcome>>>)>,
    saving: Vec<JoinHandle<()>>,
}

impl Captures {
    /// Waits for the pictures still being saved - before the app is gone.
    pub(crate) fn finish(&mut self) {
        for saving in self.saving.drain(..) {
            let _ = saving.join();
        }
    }
}

/// The most of `smoothing` a picture can be drawn with, on a GPU whose images
/// are up to `max_side` - None when it's too big even without.
fn fitting_smoothing(width: u32, height: u32, smoothing: u32, max_side: u32) -> Option<u32> {
    (1..=smoothing.max(1)).rev().find(|by| {
        let (width, height) = (width as u64 * *by as u64, height as u64 * *by as u64);
        width.max(height) <= max_side as u64 && width * height <= MAX_PIXELS
    })
}

impl App {
    /// Takes a picture of the scene as the next frame drawn shows it - see
    /// core::frame::capture. It's saved in the background.
    pub fn capture(&mut self, capture: Capture) -> CaptureResult {
        let outcome = Arc::new(Mutex::new(None));
        self.captures.waiting.push((capture, outcome.clone()));
        CaptureResult(outcome)
    }

    /// The smoothing a picture this size gets when `smoothing` is asked for:
    /// that, or the most this GPU can draw it with - None when it's too big
    /// even without any.
    pub fn capture_smoothing(&self, width: u32, height: u32, smoothing: u32) -> Option<u32> {
        fitting_smoothing(width, height, smoothing, self.gpu.device.limits().max_texture_dimension_2d)
    }

    /// Draws the pictures asked for - after the frame itself.
    pub(crate) fn run_captures(&mut self) {
        self.captures.saving.retain(|saving| !saving.is_finished());
        for (mut capture, outcome) in std::mem::take(&mut self.captures.waiting) {
            let tell = move |result: Outcome| *outcome.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result);
            match self.draw_capture(&mut capture) {
                Ok((pixels, smoothing)) => {
                    let saving = std::thread::spawn(move || {
                        let rgb = shrink(&pixels, capture.width, capture.height, smoothing);
                        tell(save(&rgb, capture.width, capture.height, &capture.path));
                    });
                    self.captures.saving.push(saving);
                }
                Err(why) => tell(Err(why)),
            }
        }
    }

    /// `capture` drawn and read back: its RGBA pixels, `smoothing` times its
    /// size each way, and that smoothing.
    fn draw_capture(&mut self, capture: &mut Capture) -> Result<(Vec<u8>, u32), String> {
        if capture.width == 0 || capture.height == 0 {
            return Err("a picture needs a width and a height".to_owned());
        }
        let format = self.gpu.config.format;
        let swapped = match format.remove_srgb_suffix() {
            wgpu::TextureFormat::Bgra8Unorm => true,
            wgpu::TextureFormat::Rgba8Unorm => false,
            other => return Err(format!("the screen's format, {other:?}, can't be saved")),
        };
        let smoothing = self
            .capture_smoothing(capture.width, capture.height, capture.smoothing)
            .ok_or_else(|| format!("{}x{} is too big to draw", capture.width, capture.height))?;
        if self.window.pixel_size.width == 0 || self.window.pixel_size.height == 0 {
            return Err("the window is minimized".to_owned());
        }
        if !self.scene_manager.cameras().is_some_and(|cameras| cameras.has_active_camera()) {
            return Err("there's no camera to take it with".to_owned());
        }
        let (width, height) = (capture.width * smoothing, capture.height * smoothing);
        log::info!("capture: {}x{}, drawn at {width}x{height}", capture.width, capture.height);

        // Everything a frame is drawn with, at the picture's size - the
        // surface aside, which stays the window's.
        let window = self.window.pixel_size;
        self.set_drawn_size(Size { width, height });
        let (_, shown) = Capture::frame_in((width as f32, height as f32), (window.width as f32, window.height as f32));
        let lens = self.crop_lens(shown / window.height as f32);
        let times = (self.time.delta_time, self.time.unscaled_delta_time);
        (self.time.delta_time, self.time.unscaled_delta_time) = (0.0, 0.0);
        if let Some(mut scene) = self.scene_manager.active_scene.take() {
            scene.run_after_cameras(self);
            self.scene_manager.active_scene = Some(scene);
        }
        // The plan may have been changed there: taken after.
        let mut plan = capture.plan.take().unwrap_or_else(|| self.frame.plan.clone());
        plan.steps.retain(|step| !matches!(step, FrameStep::Ui { .. }));
        let texture = self.draw_offscreen(plan, width, height);
        (self.time.delta_time, self.time.unscaled_delta_time) = times;

        // And back to the window's
        self.set_drawn_size(window);
        self.restore_lens(lens);
        self.place_view();
        if let Some(mut scene) = self.scene_manager.active_scene.take() {
            let times = std::mem::take(&mut self.time.delta_time);
            scene.run_after_cameras(self);
            self.time.delta_time = times;
            self.scene_manager.active_scene = Some(scene);
        }

        let mut pixels = self.read_back(&texture)?;
        if swapped {
            pixels.chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
        }
        Ok((pixels, smoothing))
    }

    /// Sizes every image a frame is drawn with and every camera's shape, but
    /// not the window or its surface.
    fn set_drawn_size(&mut self, size: Size) {
        self.window.pixel_size = size;
        (self.gpu.config.width, self.gpu.config.height) = (size.width, size.height);
        self.frame.resize(&self.gpu);
        self.frame.hand_to_shaders(&mut self.shaders);
        self.particles.rebuild_depth_bind_group(&self.gpu.device, &self.frame.depth.foam_depth_copy.view);
        self.ui.resize_blur_binding(&self.gpu.device, &self.gpu.queue, &self.frame.blur, size.width, size.height);
        if let Some(cameras) = self.scene_manager.cameras_mut() {
            cameras.resize(size.width, size.height);
        }
    }

    /// The active camera seeing only the middle `share` of its view's height
    /// - what its lens was, for `restore_lens`.
    fn crop_lens(&mut self, share: f32) -> Option<(f32, Option<f32>)> {
        let projection = self.scene_manager.cameras_mut()?.active_projection_mut()?;
        let lens = (projection.fovy, projection.orthographic);
        projection.fovy = cropped_fovy(projection.fovy, share);
        projection.orthographic = projection.orthographic.map(|half_height| half_height * share);
        Some(lens)
    }

    fn restore_lens(&mut self, lens: Option<(f32, Option<f32>)>) {
        let projection = self.scene_manager.cameras_mut().and_then(|cameras| cameras.active_projection_mut());
        if let (Some((fovy, orthographic)), Some(projection)) = (lens, projection) {
            projection.fovy = fovy;
            projection.orthographic = orthographic;
        }
    }

    /// The active camera into what's drawn from it: the camera slot, the
    /// shadows, the instances and the particles.
    fn place_view(&mut self) {
        let camera_position = self.scene_manager.cameras().map(|cameras| cameras.active().camera.position().coords).unwrap_or_else(Vector3::zeros);
        self.write_instance_buffers(camera_position);
        self.update_lighting(camera_position);
        if let Some(cameras) = self.scene_manager.cameras() {
            self.frame.camera.set(&self.gpu.queue, cameras.active().uniform());
        }
    }

    fn draw_offscreen(&mut self, plan: FramePlan, width: u32, height: u32) -> wgpu::Texture {
        self.place_view();
        self.update_particles();
        self.prepare_node_visuals();
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Capture"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.gpu.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Capture") });
        self.upload_instances(&mut encoder);
        let own_plan = std::mem::replace(&mut self.frame.plan, plan);
        self.render_scene_passes(&mut encoder, &texture, &view);
        self.frame.plan = own_plan;
        self.gpu.queue.submit(std::iter::once(encoder.finish()));
        self.world3d.instance_belt.recall();
        texture
    }

    /// `texture`'s pixels, 4 bytes each, row after row - waiting for the GPU.
    fn read_back(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, String> {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let (width, height) = (texture.width(), texture.height());
        let row = width as usize * 4;
        let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let rows_at_once = ((READ_AT_ONCE / padded as u64) as u32).clamp(1, height);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Capture readback"),
            size: padded as u64 * rows_at_once as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut pixels = Vec::with_capacity(row * height as usize);
        for top in (0..height).step_by(rows_at_once as usize) {
            let rows = rows_at_once.min(height - top);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Capture readback") });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: top, z: 0 }, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded as u32), rows_per_image: Some(rows) },
                },
                wgpu::Extent3d { width, height: rows, depth_or_array_layers: 1 },
            );
            queue.submit(std::iter::once(encoder.finish()));
            let slice = buffer.slice(..padded as u64 * rows as u64);
            let (mapped, waiting) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = mapped.send(result);
            });
            device.poll(wgpu::PollType::Wait).map_err(|error| format!("the GPU didn't finish it: {error}"))?;
            waiting.recv().map_err(|error| error.to_string())?.map_err(|error| format!("it couldn't be read back: {error}"))?;
            for line in slice.get_mapped_range().chunks_exact(padded) {
                pixels.extend_from_slice(&line[..row]);
            }
            buffer.unmap();
        }
        Ok(pixels)
    }
}

/// The field of view (degrees) of the middle `share` of what `fovy` sees.
fn cropped_fovy(fovy: f32, share: f32) -> f32 {
    (((fovy.to_radians() / 2.0).tan() * share).atan() * 2.0).to_degrees()
}

/// `pixels` (RGBA, sRGB, `by` times `width` x `height`) shrunk to that size,
/// as RGB: each pixel the average light of the `by` x `by` it covers.
fn shrink(pixels: &[u8], width: u32, height: u32, by: u32) -> Vec<u8> {
    let (width, height, by) = (width as usize, height as usize, by as usize);
    if by == 1 {
        return pixels.chunks_exact(4).flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect();
    }
    let light: [f32; 256] = std::array::from_fn(|value| {
        let value = value as f32 / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    });
    // Back to sRGB through a table: fine enough that no step of 255 is missed
    const STEPS: usize = 1 << 16;
    let encoded: Vec<u8> = (0..=STEPS)
        .map(|step| {
            let light = step as f32 / STEPS as f32;
            let value = if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 };
            (value * 255.0).round() as u8
        })
        .collect();
    let row = width * by * 4;
    let share = STEPS as f32 / (by * by) as f32;
    let mut rgb = Vec::with_capacity(width * height * 3);
    let mut sums = vec![[0.0f32; 3]; width];
    for rows in pixels.chunks_exact(row * by) {
        sums.fill([0.0; 3]);
        for line in rows.chunks_exact(row) {
            for (sum, covered) in sums.iter_mut().zip(line.chunks_exact(by * 4)) {
                for pixel in covered.chunks_exact(4) {
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += light[*value as usize];
                    }
                }
            }
        }
        rgb.extend(sums.iter().flatten().map(|sum| encoded[((sum * share).round() as usize).min(STEPS)]));
    }
    rgb
}

/// The PNG written beside `path` first, so a half-written one is never there.
fn save(rgb: &[u8], width: u32, height: u32, path: &Path) -> Outcome {
    let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| failed(&error))?;
    }
    let partial = path.with_extension("part");
    image::save_buffer_with_format(&partial, rgb, width, height, image::ColorType::Rgb8, image::ImageFormat::Png).map_err(|error| failed(&error))?;
    std::fs::rename(&partial, path).map_err(|error| failed(&error))?;
    Ok(path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_is_the_biggest_of_its_shape_in_the_view() {
        assert_eq!(Capture::frame_in((3000.0, 1000.0), (1500.0, 1000.0)), (1500.0, 500.0));
        assert_eq!(Capture::frame_in((1000.0, 1000.0), (1500.0, 1000.0)), (1000.0, 1000.0));
        assert_eq!(Capture::frame_in((3.0, 2.0), (1500.0, 1000.0)), (1500.0, 1000.0));
    }

    #[test]
    fn a_cropped_view_sees_that_share_of_it() {
        assert!((cropped_fovy(60.0, 1.0) - 60.0).abs() < 1e-4);
        // Half of 90 degrees' height: atan(0.5) each way
        assert!((cropped_fovy(90.0, 0.5) - 53.1301).abs() < 1e-3);
    }

    #[test]
    fn smoothing_is_lowered_to_what_fits() {
        assert_eq!(fitting_smoothing(1920, 1080, 4, 16384), Some(4));
        assert_eq!(fitting_smoothing(3840, 2160, 4, 16384), Some(2));
        assert_eq!(fitting_smoothing(3840, 2160, 4, 4096), Some(1));
        assert_eq!(fitting_smoothing(20000, 100, 2, 16384), None);
    }

    #[test]
    fn shrinking_averages_light_not_numbers() {
        // Two black and two white pixels: half the light, which sRGB writes as 188
        let pixels = [[0, 0, 0, 255], [255, 255, 255, 255], [255, 255, 255, 255], [0, 0, 0, 255]].concat();
        assert_eq!(shrink(&pixels, 1, 1, 2), [188, 188, 188]);
        // One color stays as it is, every value of it
        for value in 0..=255u8 {
            assert_eq!(shrink(&[value, value, value, 255].repeat(4), 1, 1, 2), [value; 3]);
        }
        assert_eq!(shrink(&[1, 2, 3, 0], 1, 1, 1), [1, 2, 3]);
    }
}
