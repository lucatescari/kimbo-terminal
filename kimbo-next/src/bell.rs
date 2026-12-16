//! The terminal bell (BEL, 0x07): what a pane's bell does besides the
//! tab badge ([`crate::tabs`]).
//!
//! - Flash on bell (`bell_visual`, on by default): the pane's terminal area
//!   is tinted `fg` at 8 % for [`FLASH`]; another bell restarts it.
//! - Play sound on bell (`bell_sound`, off by default): one short beep,
//!   at most one per [`SOUND_GAP`] however many bells arrive. The beep is
//!   today's WebAudio tone rendered to a WAV ([`beep_wav`]) and handed to
//!   AppKit ([`crate::platform::play_wav`]), which plays it without
//!   blocking.
//!
//! Only the app ([`crate::run`]) turns the speaker on ([`enable_sound`]):
//! tests count the beeps ([`sounds_played`]) and play nothing.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{App, Global};

/// How long a bell tints its pane.
pub const FLASH: Duration = Duration::from_millis(140);
/// Bells closer than this beep once.
pub const SOUND_GAP: Duration = Duration::from_millis(100);
/// The flash's tint: `fg` at this alpha.
pub const FLASH_ALPHA: f32 = 0.08;

const RATE: u32 = 44_100;
const TONE_HZ: f64 = 880.0;
const LENGTH_S: f64 = 0.08;
const START_GAIN: f64 = 0.04;
const END_GAIN: f64 = 0.0001;

/// The beep: mono 16-bit PCM at 44100 Hz, an 880 Hz sine for 80 ms whose
/// gain ramps exponentially from 0.04 to 0.0001 (today's oscillator and
/// `exponentialRampToValueAtTime`).
pub fn beep_wav() -> Vec<u8> {
    let n = (f64::from(RATE) * LENGTH_S).round() as u32;
    let mut pcm = Vec::with_capacity(n as usize * 2);
    for i in 0..n {
        let t = f64::from(i) / f64::from(RATE);
        let gain = START_GAIN * (END_GAIN / START_GAIN).powf(t / LENGTH_S);
        let v = (std::f64::consts::TAU * TONE_HZ * t).sin() * gain * f64::from(i16::MAX);
        pcm.extend_from_slice(&(v.round() as i16).to_le_bytes());
    }
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes per second
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

static BEEP: LazyLock<Vec<u8>> = LazyLock::new(beep_wav);

/// The app's bell sound: beeps so far, the last one, and whether the
/// speaker is on.
#[derive(Default)]
struct BellSound {
    played: u64,
    last: Option<Instant>,
    speaker: bool,
}

impl Global for BellSound {}

/// Lets beeps reach the speaker. Only [`crate::run`] calls this.
pub fn enable_sound(cx: &mut App) {
    cx.default_global::<BellSound>().speaker = true;
}

/// Beeps the app made (heard or, in tests, only counted).
pub fn sounds_played(cx: &App) -> u64 {
    cx.try_global::<BellSound>().map_or(0, |s| s.played)
}

/// One beep for a bell, unless one went out less than [`SOUND_GAP`] ago.
/// The caller checked `bell_sound`.
pub(crate) fn beep(cx: &mut App) {
    let now = cx.background_executor().now();
    let state = cx.default_global::<BellSound>();
    if state
        .last
        .is_some_and(|last| now.saturating_duration_since(last) < SOUND_GAP)
    {
        return;
    }
    state.last = Some(now);
    state.played += 1;
    if state.speaker {
        crate::platform::play_wav(BEEP.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16_at(b: &[u8], i: usize) -> u16 {
        u16::from_le_bytes([b[i], b[i + 1]])
    }

    fn u32_at(b: &[u8], i: usize) -> u32 {
        u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
    }

    #[test]
    fn beep_is_880hz_80ms() {
        let wav = beep_wav();
        assert!(wav.len() > 44, "no WAV at all");
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u16_at(&wav, 20), 1, "PCM");
        assert_eq!(u16_at(&wav, 22), 1, "mono");
        assert_eq!(u32_at(&wav, 24), 44_100, "rate");
        assert_eq!(u16_at(&wav, 34), 16, "bits");
        assert_eq!(&wav[36..40], b"data");
        let len = u32_at(&wav, 40) as usize;
        assert_eq!(wav.len(), 44 + len);
        let samples: Vec<i16> = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect();
        assert_eq!(samples.len(), 3528, "80 ms at 44100 Hz");

        // Sign changes, zeros skipped: two per cycle.
        let mut crossings = 0;
        let mut sign = 0i32;
        for &s in &samples {
            let now = i32::from(s).signum();
            if now != 0 {
                if sign != 0 && now != sign {
                    crossings += 1;
                }
                sign = now;
            }
        }
        let per_s = f64::from(crossings) / 0.08;
        assert!(
            (per_s - 1760.0).abs() <= 1760.0 * 0.02,
            "{per_s} crossings per second"
        );

        let max = f64::from(i16::MAX);
        let quarter = (44_100.0 / 880.0 / 4.0) as usize;
        let first_peak = samples[..quarter * 2]
            .iter()
            .map(|s| f64::from(s.unsigned_abs()))
            .fold(0.0, f64::max);
        assert!(
            (first_peak - 0.04 * max).abs() <= 0.04 * max * 0.05,
            "first peak {first_peak}"
        );
        assert!(
            samples[samples.len() - 100..]
                .iter()
                .all(|s| f64::from(s.unsigned_abs()) < 0.001 * max),
            "the tail is not quiet"
        );
    }

    #[gpui::test]
    fn beeps_are_counted_and_spaced(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            beep(cx);
            beep(cx);
            assert_eq!(sounds_played(cx), 1);
        });
        cx.executor().advance_clock(SOUND_GAP);
        cx.update(|cx| {
            beep(cx);
            assert_eq!(sounds_played(cx), 2);
        });
    }
}
