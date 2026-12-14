//! Where a frame's CPU time goes: named sections, summed over each second and
//! printed with the engine log's `debug` lines. The engine marks its own, and
//! a game can mark its code the same way:
//!
//!     let _timed = pankarta_software::core::tooling::profile::scope("aircraft");
//!
//! The section lasts until the value's dropped. Sections may sit inside one
//! another, so they don't add up to the frame. Nothing is measured unless the
//! log is at `debug`, or the game turned measuring on (`set_enabled`) to show
//! the times itself (`Renderer::frame_stats`).

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static SECTIONS: Mutex<Vec<(Cow<'static, str>, Duration)>> = Mutex::new(Vec::new());

/// Measuring turned on by the game - see `set_enabled`.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Measures the frame's sections and the GPU's steps whatever the log says,
/// for the game to show them: `Renderer::frame_stats` then gives the last
/// second's. Measuring costs a little, so it's off until asked for.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether the frame is being measured - asked with `set_enabled`, or the log
/// at `debug`.
pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed) || log::log_enabled!(log::Level::Debug)
}

/// How many frames after a scene switch are written out one by one.
const TRACED_FRAMES: u32 = 5;
/// The shortest section a traced frame names.
const TRACED_FROM: Duration = Duration::from_millis(1);

/// The frame being traced (1 is the one the scene switched in), 0 when none
/// is, and when it started.
static TRACED: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));

/// A scene just switched: from here each of the next frames says how long it
/// took, and every section of it that was long enough to matter.
pub(crate) fn trace_switch(scene: &str) {
    if !log::log_enabled!(log::Level::Debug) {
        return;
    }
    let Ok(mut traced) = TRACED.lock() else { return };
    *traced = (1, Some(Instant::now()));
    log::debug!("[switch] to \"{scene}\"");
}

/// A frame ended, after its present. `updated`: whether the scene ran its
/// update in it.
pub(crate) fn trace_frame_end(updated: bool) {
    let Ok(mut traced) = TRACED.lock() else { return };
    let (frame, Some(started)) = *traced else { return };
    log::debug!(
        "[switch] frame {frame} done: {:.1} ms, scene {}",
        started.elapsed().as_secs_f64() * 1000.0,
        if updated { "updated" } else { "NOT updated" },
    );
    *traced = if frame < TRACED_FRAMES { (frame + 1, Some(Instant::now())) } else { (0, None) };
}

pub struct Scope(Option<(Cow<'static, str>, Instant)>);

pub fn scope(name: &'static str) -> Scope {
    Scope(is_enabled().then(|| (name.into(), Instant::now())))
}

/// Like `scope`, for a name that's made up as it goes - only asked for when
/// there's measuring to do.
pub(crate) fn named_scope(name: impl FnOnce() -> String) -> Scope {
    Scope(is_enabled().then(|| (name().into(), Instant::now())))
}

impl Drop for Scope {
    fn drop(&mut self) {
        let Some((name, started)) = self.0.take() else { return };
        let took = started.elapsed();
        if took >= TRACED_FROM {
            let frame = TRACED.lock().map_or(0, |traced| traced.0);
            if frame > 0 {
                log::debug!("[switch] frame {frame}:   {:.1} ms  {name}", took.as_secs_f64() * 1000.0);
            }
        }
        let Ok(mut sections) = SECTIONS.lock() else { return };
        match sections.iter_mut().find(|(section, _)| *section == name) {
            Some((_, total)) => *total += took,
            None => sections.push((name, took)),
        }
    }
}

/// What's been summed since the last call, in ms per frame over `frames`,
/// in the order the sections first ran.
pub(crate) fn take(frames: u32) -> Vec<(String, f64)> {
    let Ok(mut sections) = SECTIONS.lock() else { return Vec::new() };
    let per_frame = |time: Duration| time.as_secs_f64() * 1000.0 / frames.max(1) as f64;
    sections.drain(..).map(|(name, time)| (name.into_owned(), per_frame(time))).collect()
}
