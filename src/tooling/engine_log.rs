//! The engine log - what the engine says in the console when asked to with
//! the `PANKARTA_LOG` environment variable (`warn`, `info` or `debug`). See
//! docs/engine_log.md.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use log::{Level, LevelFilter, Log, Metadata, Record};

/// The environment variable that turns it on.
pub const VARIABLE: &str = "PANKARTA_LOG";

/// How often one place in the code can repeat its warning.
const REPEAT_EVERY: Duration = Duration::from_secs(1);

/// Starts it, if `PANKARTA_LOG` asks for it - the first time only. A logger
/// the game installed before making its `App` stays, and gets the engine's
/// messages instead.
pub(crate) fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let Ok(text) = std::env::var(VARIABLE) else { return };
        let Ok(level) = LevelFilter::from_str(text.trim()) else {
            eprintln!("{VARIABLE}: \"{text}\" isn't a level - use off, error, warn, info or debug");
            return;
        };
        if level == LevelFilter::Off {
            return;
        }
        let logger = EngineLog { level, started: Instant::now(), repeats: Mutex::default() };
        if log::set_boxed_logger(Box::new(logger)).is_ok() {
            log::set_max_level(level);
        }
    });
}

struct EngineLog {
    level: LevelFilter,
    started: Instant,
    /// When each place that warns last did, and how many it's held since.
    repeats: Mutex<HashMap<(String, u32), (Instant, u32)>>,
}

impl EngineLog {
    /// Whether a warning from `place` is said now - with how many were held
    /// back since the last one - or held back too (None).
    fn repeat(&self, place: (String, u32), now: Instant) -> Option<u32> {
        let mut repeats = self.repeats.lock().ok()?;
        match repeats.get_mut(&place) {
            Some((last, held)) if now.duration_since(*last) < REPEAT_EVERY => {
                *held += 1;
                None
            }
            Some((last, held)) => {
                *last = now;
                Some(std::mem::take(held))
            }
            None => {
                repeats.insert(place, (now, 0));
                Some(0)
            }
        }
    }
}

impl Log for EngineLog {
    /// The engine's own messages at the level asked for; the libraries'
    /// (wgpu's) only from `warn` up - below that they'd bury everything else.
    fn enabled(&self, metadata: &Metadata) -> bool {
        let engine = metadata.target().split("::").next() == Some(env!("CARGO_CRATE_NAME"));
        metadata.level() <= if engine { self.level } else { self.level.min(LevelFilter::Warn) }
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let mut held = 0;
        if record.level() == Level::Warn {
            let place = (record.file().unwrap_or(record.target()).to_owned(), record.line().unwrap_or(0));
            match self.repeat(place, Instant::now()) {
                Some(since) => held = since,
                None => return,
            }
        }
        let more = if held > 0 { format!(" (and {held} more since the last one)") } else { String::new() };
        let seconds = self.started.elapsed().as_secs_f32();
        let level = record.level().as_str().to_lowercase();
        let target = record.target().split("::").next().unwrap_or_default();
        eprintln!("[{seconds:9.3}s {level:5} {target}] {}{more}", record.args());
    }

    fn flush(&self) {}
}

/// What the engine did since its last line in the log, and how long frames
/// usually take - `Renderer::frame_log`.
#[derive(Default)]
pub(crate) struct FrameLog {
    /// Maps of the still shadow casters drawn again.
    pub still_maps: u32,
    /// Shadow maps the still casters' were put back into.
    pub restored_maps: u32,
    /// Times every material was set up, and single materials whose values
    /// were written.
    pub setups: u32,
    pub values: u32,
    /// Times the scene passes' draws were recorded again.
    pub draw_lists: u32,
    /// Frames not drawn because the window's surface was out of date.
    pub outdated: u32,
    /// CPU time spent in the engine's heavier per-frame systems.
    pub cpu: CpuTimes,
    /// GPU time of the timed passes (see tooling::gpu_timer), summed over
    /// the frames measured, and how many those were - per pass.
    gpu: [f64; crate::tooling::gpu_timer::SPANS],
    gpu_frames: [u32; crate::tooling::gpu_timer::SPANS],
    frames: u32,
    slow: u32,
    gpu_steps: Vec<(String, f64)>,
    gpu_step_frames: u32,
    last_frame: Option<Instant>,
    last_line: Option<Instant>,
    /// A frame's usual time (s), and how many it's worked out from.
    usual: f32,
    measured: u32,
}

/// CPU time summed over the frames since the log's last line - see
/// `FrameLog::cpu`.
#[derive(Default)]
pub(crate) struct CpuTimes {
    /// Nodes onto their renderer instances (render_bridge::sync_instances).
    pub sync_instances: Duration,
    /// Every model's instance buffer written (App::write_instance_buffers).
    pub instance_buffers: Duration,
    /// Spawning, trails and the particle frame (App::update_particles).
    pub particles: Duration,
    /// The UI's boxes and text laid out and written (App::prepare_ui_content).
    pub ui: Duration,
}

impl FrameLog {
    /// A measured frame's GPU times, per pass (see tooling::gpu_timer).
    /// A measured frame's GPU time between one mark and the next (see
    /// GpuTimer::mark).
    pub fn add_gpu_steps(&mut self, steps: Vec<(String, f64)>) {
        if steps.is_empty() {
            return;
        }
        self.gpu_step_frames += 1;
        for (name, time) in steps {
            match self.gpu_steps.iter_mut().find(|(step, _)| *step == name) {
                Some((_, total)) => *total += time,
                None => self.gpu_steps.push((name, time)),
            }
        }
    }

    pub fn add_gpu(&mut self, times: [Option<f64>; crate::tooling::gpu_timer::SPANS]) {
        for (span, time) in times.iter().enumerate() {
            if let Some(time) = time {
                self.gpu[span] += time;
                self.gpu_frames[span] += 1;
            }
        }
    }

    /// Counts the frame that just ended - says so if it was slow, and every
    /// second what the engine did.
    pub fn end_frame(&mut self) {
        if !log::log_enabled!(Level::Warn) {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.last_frame.replace(now) {
            let took = now.duration_since(last).as_secs_f32();
            if self.measure(took) {
                self.slow += 1;
                log::warn!("slow frame: {:.1} ms, usually {:.1} ms", took * 1000.0, self.usual * 1000.0);
            }
        }
        self.frames += 1;
        let since = now.duration_since(*self.last_line.get_or_insert(now)).as_secs_f32();
        if since >= 1.0 {
            log::debug!(
                "{:.0} fps | shadow maps: {} still ones redrawn, {} restored | materials: {} full setups, {} value writes | draw lists: {} recorded | frames: {} slow, {} skipped (surface out of date)",
                self.frames as f32 / since, self.still_maps, self.restored_maps, self.setups, self.values, self.draw_lists, self.slow, self.outdated,
            );
            let per_frame = |time: Duration| time.as_secs_f64() * 1000.0 / self.frames as f64;
            log::debug!(
                "cpu ms/frame: frame {:.3} | sync instances {:.3} | instance buffers {:.3} | particles {:.3} | ui {:.3}",
                since as f64 * 1000.0 / self.frames as f64, per_frame(self.cpu.sync_instances), per_frame(self.cpu.instance_buffers), per_frame(self.cpu.particles), per_frame(self.cpu.ui),
            );
            let sections = crate::tooling::profile::take(self.frames);
            if !sections.is_empty() {
                log::debug!("cpu sections ms/frame: {sections}");
            }
            if !self.gpu_steps.is_empty() && self.gpu_step_frames > 0 {
                let steps: Vec<String> = self.gpu_steps.iter().map(|(name, time)| format!("{name} {:.3}", time / self.gpu_step_frames as f64)).collect();
                log::debug!("gpu steps ms/frame (sampled): {}", steps.join(" | "));
            }
            let gpu: Vec<String> = crate::tooling::gpu_timer::SPAN_NAMES.iter().enumerate()
                .filter(|(span, _)| self.gpu_frames[*span] > 0)
                .map(|(span, name)| format!("{name} {:.3}", self.gpu[span] / self.gpu_frames[span] as f64))
                .collect();
            if !gpu.is_empty() {
                log::debug!("gpu ms/frame (sampled): {}", gpu.join(" | "));
            }
            *self = Self { last_frame: self.last_frame, last_line: Some(now), usual: self.usual, measured: self.measured, ..Self::default() };
        }
    }

    /// Whether a frame that took `took` seconds is a slow one - over three
    /// times the usual, and long enough to see - and it into the usual if not.
    fn measure(&mut self, took: f32) -> bool {
        // The usual isn't known until a few frames in.
        let known = self.measured >= 30;
        if known && took > 0.025 && took > self.usual * 3.0 {
            // A little, so the usual still follows a game that's slower from
            // now on.
            self.usual += (took.min(self.usual * 10.0) - self.usual) * 0.02;
            return true;
        }
        self.measured += 1;
        self.usual += (took - self.usual) / self.measured.min(60) as f32;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logger(level: LevelFilter) -> EngineLog {
        EngineLog { level, started: Instant::now(), repeats: Mutex::default() }
    }

    #[test]
    fn libraries_only_warn() {
        let enabled = |log: &EngineLog, target: &str, level| log.enabled(&Metadata::builder().target(target).level(level).build());
        let debug = logger(LevelFilter::Debug);
        assert!(enabled(&debug, "pankarta_software::app", Level::Debug));
        assert!(enabled(&debug, "wgpu_hal::vulkan", Level::Warn));
        assert!(!enabled(&debug, "wgpu_hal::vulkan", Level::Info));
        assert!(!enabled(&logger(LevelFilter::Error), "wgpu_hal::vulkan", Level::Warn));
    }

    #[test]
    fn a_repeated_warning_is_held_for_a_second_and_counted() {
        let log = logger(LevelFilter::Warn);
        let start = Instant::now();
        let place = || ("app.rs".to_owned(), 1);
        assert_eq!(log.repeat(place(), start), Some(0));
        assert_eq!(log.repeat(place(), start + Duration::from_millis(10)), None);
        assert_eq!(log.repeat(place(), start + Duration::from_millis(20)), None);
        assert_eq!(log.repeat(("app.rs".to_owned(), 2), start), Some(0), "another place");
        assert_eq!(log.repeat(place(), start + Duration::from_millis(1100)), Some(2));
    }

    #[test]
    fn a_frame_is_slow_against_the_usual() {
        let mut log = FrameLog::default();
        assert!(!log.measure(0.5), "the first ones load things");
        for _ in 0..600 {
            log.measure(0.006);
        }
        assert!(!log.measure(0.020), "too short to see");
        assert!(log.measure(0.040));
        // A game that's slower from now on stops being called slow.
        let slow = (0..600).filter(|_| log.measure(0.040)).count();
        assert!(slow < 100, "{slow}");
    }
}
