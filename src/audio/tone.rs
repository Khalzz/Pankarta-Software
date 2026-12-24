//! Generated tones: sound made from numbers, not read from a file - a beep, a
//! pulsing warning, a warble. Started with `app.audio.play_tone(tone)` and
//! changed while it plays with `app.audio.set_tone(id, tone)` (no restart, no
//! click), stopped like any sound:
//!
//!     let alarm = app.audio.play_tone(Tone::steady(1000.0).pulsing(8.0, 0.5)).id();
//!     app.audio.set_tone(alarm, Tone::warble(900.0, 1500.0, 10.0));
//!     app.audio.stop(alarm);
//!
//! A tone plays until it's stopped. What it is:
//! - `pitch`: two frequencies (Hz) it alternates between `alternate_hz` times
//!   a second - the same twice for one steady pitch, two for a warble;
//! - `pulse_hz` and `duty`: it sounds the first `duty` (0..1) of each pulse,
//!   then is silent - `duty` 1 never stops;
//! - `wave`: a sine (soft) or a square (buzzy);
//! - `volume`: 1 full, 0 silent - a tone at 0 still runs, ready to be heard
//!   again with the next `set_tone`.
//! Each pulse fades in and out over `EDGE` seconds, so nothing clicks.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::Source;

/// The tones' sample rate (Hz).
pub const SAMPLE_RATE: u32 = 44_100;
/// How long a pulse takes to fade in and out (s) - no click at its edges.
const EDGE: f32 = 0.003;
/// How many samples go between reading the tone's settings again: a change is
/// heard within this many (about 6 ms).
const BLOCK: usize = 256;
/// How loud a tone at volume 1 is, of the most a sample can be - room for
/// several at once.
const HEADROOM: f32 = 0.5;

/// A tone's wave shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Square,
}

/// What a tone sounds like (see the module doc).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tone {
    pub pitch: (f32, f32),
    pub alternate_hz: f32,
    pub pulse_hz: f32,
    pub duty: f32,
    pub wave: Wave,
    pub volume: f32,
}

impl Tone {
    /// One pitch, sounding all the time.
    pub fn steady(hz: f32) -> Tone {
        Tone { pitch: (hz, hz), alternate_hz: 0.0, pulse_hz: 0.0, duty: 1.0, wave: Wave::Sine, volume: 1.0 }
    }

    /// Two pitches, `rate` times a second each way.
    pub fn warble(low: f32, high: f32, rate: f32) -> Tone {
        Tone { pitch: (low, high), alternate_hz: rate, ..Tone::steady(low) }
    }

    /// Sounding the first `duty` of each of `hz` pulses a second.
    pub fn pulsing(self, hz: f32, duty: f32) -> Tone {
        Tone { pulse_hz: hz, duty, ..self }
    }

    pub fn wave(self, wave: Wave) -> Tone {
        Tone { wave, ..self }
    }

    pub fn volume(self, volume: f32) -> Tone {
        Tone { volume, ..self }
    }

    /// Silent: the same tone at volume 0.
    pub fn silent() -> Tone {
        Tone::steady(440.0).volume(0.0)
    }
}

/// A tone's settings as the game changes them and the sound reads them.
pub(crate) type SharedTone = Arc<Mutex<Tone>>;

/// The samples of a tone, without end, reading its settings as it goes.
pub(crate) struct ToneSource {
    shared: SharedTone,
    /// Its settings as last read, and how many samples until the next read.
    tone: Tone,
    until_read: usize,
    /// Seconds it's played, where its wave is (0..1 of a cycle), and how loud
    /// it is now (it slides toward its volume, so a change doesn't click).
    time: f64,
    phase: f32,
    level: f32,
}

impl ToneSource {
    pub(crate) fn new(shared: SharedTone) -> ToneSource {
        let tone = *shared.lock().unwrap();
        ToneSource { shared, tone, until_read: 0, time: 0.0, phase: 0.0, level: 0.0 }
    }

    /// How loud the pulse is now, 0..1: its sounding part, faded at its edges.
    fn gate(tone: &Tone, time: f64) -> f32 {
        if tone.duty >= 1.0 || tone.pulse_hz <= 0.0 {
            return 1.0;
        }
        let period = 1.0 / tone.pulse_hz as f64;
        let into = (time % period) as f32;
        let on = tone.duty.max(0.0) * period as f32;
        if into >= on {
            return 0.0;
        }
        let edge = EDGE.min(on / 2.0).max(1e-6);
        (into / edge).min((on - into) / edge).min(1.0)
    }
}

impl Iterator for ToneSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.until_read == 0 {
            if let Ok(tone) = self.shared.lock() {
                self.tone = *tone;
            }
            self.until_read = BLOCK;
        }
        self.until_read -= 1;
        let tone = self.tone;
        let dt = 1.0 / SAMPLE_RATE as f32;

        // Which of its two pitches: the first half of each alternation the low
        let high = tone.alternate_hz > 0.0 && (self.time * tone.alternate_hz as f64 * 2.0) as u64 % 2 == 1;
        let hz = if high { tone.pitch.1 } else { tone.pitch.0 };
        self.phase = (self.phase + hz.max(0.0) * dt).fract();
        let wave = match tone.wave {
            Wave::Sine => (self.phase * std::f32::consts::TAU).sin(),
            Wave::Square => if self.phase < 0.5 { 1.0 } else { -1.0 },
        };
        // Toward its volume over an edge's time, not at once
        let target = tone.volume.clamp(0.0, 1.0);
        let step = dt / EDGE;
        self.level += (target - self.level).clamp(-step, step);
        let sample = wave * self.level * Self::gate(&tone, self.time) * HEADROOM;
        self.time += dt as f64;
        Some(sample)
    }
}

impl Source for ToneSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        1
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(tone: Tone, seconds: f32) -> Vec<f32> {
        let source = ToneSource::new(Arc::new(Mutex::new(tone)));
        source.take((seconds * SAMPLE_RATE as f32) as usize).collect()
    }

    /// How many times the wave crosses zero upward in `samples`.
    fn rises(samples: &[f32]) -> usize {
        samples.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count()
    }

    #[test]
    fn a_steady_tone_is_its_pitch() {
        let sound = samples(Tone::steady(1000.0), 1.0);
        let cycles = rises(&sound);
        assert!((cycles as i32 - 1000).abs() <= 2, "{cycles} cycles in a second");
        assert!(sound.iter().all(|sample| sample.abs() <= HEADROOM + 1e-6));
    }

    #[test]
    fn a_pulsing_tone_is_silent_between_its_pulses() {
        // 10 pulses a second, each sounding for its first quarter
        let sound = samples(Tone::steady(1000.0).pulsing(10.0, 0.25), 0.1);
        let sounding = |from: f32, to: f32| {
            let range = (from * SAMPLE_RATE as f32) as usize..(to * SAMPLE_RATE as f32) as usize;
            sound[range].iter().fold(0.0f32, |loudest, sample| loudest.max(sample.abs()))
        };
        assert!(sounding(0.005, 0.02) > HEADROOM * 0.5, "the pulse sounds");
        assert_eq!(sounding(0.03, 0.099), 0.0, "then it's silent");
    }

    #[test]
    fn a_warble_goes_between_its_two_pitches() {
        let sound = samples(Tone::warble(500.0, 1500.0, 2.0), 0.5);
        // Two a second each way: the first quarter second low, the next high
        let low = rises(&sound[..SAMPLE_RATE as usize / 4]);
        let high = rises(&sound[SAMPLE_RATE as usize / 4..]);
        assert!((low as i32 - 125).abs() <= 2 && (high as i32 - 375).abs() <= 2, "{low} then {high}");
    }

    #[test]
    fn a_change_is_heard_while_it_plays() {
        let shared = Arc::new(Mutex::new(Tone::silent()));
        let mut source = ToneSource::new(shared.clone());
        let first: Vec<f32> = source.by_ref().take(SAMPLE_RATE as usize / 10).collect();
        assert!(first.iter().all(|sample| *sample == 0.0), "silent");
        *shared.lock().unwrap() = Tone::steady(800.0);
        let after: Vec<f32> = source.take(SAMPLE_RATE as usize / 10).collect();
        assert!(after.iter().any(|sample| sample.abs() > HEADROOM * 0.5), "heard once changed");
    }
}
