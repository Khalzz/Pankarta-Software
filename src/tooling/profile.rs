//! Where a frame's CPU time goes: named sections, summed over each second and
//! printed with the engine log's `debug` lines. The engine marks its own, and
//! a game can mark its code the same way:
//!
//!     let _timed = pankarta_software::tooling::profile::scope("aircraft");
//!
//! The section lasts until the value's dropped. Sections may sit inside one
//! another, so they don't add up to the frame. Nothing is measured unless the
//! log is at `debug`.

use std::borrow::Cow;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static SECTIONS: Mutex<Vec<(Cow<'static, str>, Duration)>> = Mutex::new(Vec::new());

pub struct Scope(Option<(Cow<'static, str>, Instant)>);

pub fn scope(name: &'static str) -> Scope {
    Scope(log::log_enabled!(log::Level::Debug).then(|| (name.into(), Instant::now())))
}

/// Like `scope`, for a name that's made up as it goes - only asked for when
/// there's measuring to do.
pub(crate) fn named_scope(name: impl FnOnce() -> String) -> Scope {
    Scope(log::log_enabled!(log::Level::Debug).then(|| (name().into(), Instant::now())))
}

impl Drop for Scope {
    fn drop(&mut self) {
        let Some((name, started)) = self.0.take() else { return };
        let took = started.elapsed();
        let Ok(mut sections) = SECTIONS.lock() else { return };
        match sections.iter_mut().find(|(section, _)| *section == name) {
            Some((_, total)) => *total += took,
            None => sections.push((name, took)),
        }
    }
}

/// What's been summed since the last call, in ms per frame over `frames`.
pub(crate) fn take(frames: u32) -> String {
    let Ok(mut sections) = SECTIONS.lock() else { return String::new() };
    let per_frame = |time: Duration| time.as_secs_f64() * 1000.0 / frames.max(1) as f64;
    let line: Vec<String> = sections.iter().map(|(name, time)| format!("{name} {:.3}", per_frame(*time))).collect();
    sections.clear();
    line.join(" | ")
}
