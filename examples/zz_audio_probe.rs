//! Audio check: lists the output devices, says which one is the default (the one the game plays on), and plays a
//! 1-second beep there through the engine's own audio - if this is heard, the game's sound path works on it.
//!     cargo run --release --example zz_audio_probe
use pankarta_software::audio::{Audio, Tone};
use rodio::cpal::traits::{DeviceTrait, HostTrait};

fn main() {
    let host = rodio::cpal::default_host();
    let default = host.default_output_device().and_then(|device| device.name().ok());
    println!("Default output (the game plays here): {}", default.as_deref().unwrap_or("NONE"));
    for device in host.output_devices().into_iter().flatten() {
        println!("  device: {}", device.name().unwrap_or_default());
    }
    let mut audio = Audio::new();
    let id = audio.play_tone(Tone::steady(880.0).volume(0.3)).id();
    println!("Beeping 1 s... playing: {}", audio.is_playing(id));
    std::thread::sleep(std::time::Duration::from_secs(1));
}
