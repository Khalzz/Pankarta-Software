use wgpu::{BindGroupLayout, Device, Queue, SurfaceConfiguration};

use crate::asset_manager::load_asset_binary;
use crate::environment::skybox::SkyboxRender;
use crate::core::texture::Texture;
use crate::common::color::Color;

/// The clear color of `Sky::default()`.
pub const DEFAULT_CLEAR_COLOR: Color = Color::Rgb(89, 124, 149);

/// `color` as the GPU clears to it: made linear first when the screen
/// stores sRGB (`srgb_target`), so it comes out as the color it names - the
/// same way UI and 2D colors are.
pub(crate) fn clear_color(color: Color, srgb_target: bool) -> wgpu::Color {
    let [r, g, b, a] = color.to_rgba_f32();
    let channel = |value: f32| f64::from(if srgb_target { crate::visuals::sdf_text::srgb_to_linear(value) } else { value });
    wgpu::Color { r: channel(r), g: channel(g), b: channel(b), a: f64::from(a) }
}

/// Each face of a skybox cubemap, in +X, -X, +Y, -Y, +Z, -Z order - paths
/// relative to the assets folder (see `AssetFolder::set_root`).
#[derive(Debug, Clone, PartialEq)]
pub struct SkyboxFaces {
    pub px: String,
    pub nx: String,
    pub py: String,
    pub ny: String,
    pub pz: String,
    pub nz: String,
}

/// What's drawn behind everything - `app.environment.set_sky`. One for
/// every scene, until it's set again.
#[derive(Debug, Clone, PartialEq)]
pub enum Sky {
    /// A plain color - nothing drawn, the screen just cleared to it.
    Color(Color),
    Skybox(SkyboxFaces),
    /// Procedural clear-day "sea sky" - a computed atmospheric gradient with a
    /// sun disc and glow, no cubemap needed. See `sky.wgsl` /
    /// `SkyboxRender::new_procedural`. `sun`: whether the sun's disc and glow
    /// are drawn in it - pointing the way the lighting comes from - or it's
    /// just the sky. `colors`: its palette (`SkyColors::default()` is the
    /// clear-day one).
    Procedural { sun: bool, colors: SkyColors },
}

/// The procedural sky's palette, linear RGB - see `Sky::Procedural` and
/// sky.wgsl. Change it for another time of day or weather; the default is
/// the clear-day sea sky.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyColors {
    /// Straight up.
    pub zenith: [f32; 3],
    /// Low in the sky, where the gradient from the zenith ends.
    pub horizon: [f32; 3],
    /// The band right on the horizon line - brighter than the sea below it,
    /// which is what makes the horizon read as a line.
    pub haze: [f32; 3],
    /// Below the horizon: what the sea turns far out. A game drawing its own
    /// sea should fade it to the same color, or the two won't meet.
    pub sea_horizon: [f32; 3],
    /// The sun's disc and glow (added on top of the sky).
    pub sun: [f32; 3],
}

impl SkyColors {
    /// Based on clear-day sea photos: a deep blue overhead brightening to a
    /// pale blue near the horizon, a pale blue-white haze band right on it,
    /// and an open-ocean blue sea that's darker than the sky just above -
    /// that contrast IS the horizon line.
    pub const CLEAR_DAY: SkyColors = SkyColors {
        zenith: [0.014, 0.147, 0.430],
        horizon: [0.342, 0.587, 0.711],
        haze: [0.448, 0.604, 0.711],
        sea_horizon: [0.147, 0.296, 0.477],
        sun: [1.0, 0.95, 0.85],
    };
}

impl Default for SkyColors {
    fn default() -> Self {
        SkyColors::CLEAR_DAY
    }
}

impl Default for Sky {
    fn default() -> Self {
        Sky::Color(DEFAULT_CLEAR_COLOR)
    }
}

/// An `Sky` built and ready to draw - its skybox's textures loaded
/// (see `prepare_sky`).
pub struct PreparedSky {
    pub skybox: Option<SkyboxRender>,
    pub clear_color: wgpu::Color,
}

/// Loads a skybox cubemap from 6 face image files inside the assets folder,
/// in +X, -X, +Y, -Y, +Z, -Z order.
pub fn load_texture_cube(file_names: [&str; 6], device: &wgpu::Device, queue: &wgpu::Queue) -> anyhow::Result<Texture> {
    let mut face_bytes: Vec<Vec<u8>> = Vec::with_capacity(6);
    for file_name in file_names {
        face_bytes.push(load_asset_binary(file_name)?);
    }
    let face_slices: [&[u8]; 6] = std::array::from_fn(|i| face_bytes[i].as_slice());
    Texture::from_cube_bytes(face_slices, device, queue, "skybox_cube_texture")
}

/// Builds `environment` so it can be drawn (a skybox's textures loaded) -
/// no `&mut App`, so it can run on a scene's loading thread (Device/Queue are
/// cheap, Arc-backed clones). `camera_bind_group_layout` is the one piece
/// `SkyboxRender::new` needs out of the camera's resources.
pub fn prepare_sky(device: &Device, queue: &Queue, camera_bind_group_layout: &BindGroupLayout, config: &SurfaceConfiguration, environment: Sky) -> PreparedSky {
    let srgb = config.format.is_srgb();
    let default_clear = clear_color(DEFAULT_CLEAR_COLOR, srgb);
    match environment {
        Sky::Color(color) => PreparedSky { skybox: None, clear_color: clear_color(color, srgb) },
        Sky::Procedural { sun, colors } => PreparedSky {
            skybox: Some(SkyboxRender::new_procedural(device, config, camera_bind_group_layout, sun, &colors)),
            clear_color: default_clear,
        },
        Sky::Skybox(faces) => {
            let texture = load_texture_cube(
                [&faces.px, &faces.nx, &faces.py, &faces.ny, &faces.pz, &faces.nz],
                device,
                queue,
            );

            match texture {
                Ok(texture) => PreparedSky {
                    skybox: Some(SkyboxRender::new(device, config, camera_bind_group_layout, texture)),
                    clear_color: default_clear,
                },
                Err(err) => {
                    eprintln!("Skybox faces couldn't be loaded, falling back to clear color: {err}");
                    PreparedSky { skybox: None, clear_color: default_clear }
                }
            }
        }
    }
}
