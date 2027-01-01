//! Measures how loud a song sounds, and brings it to a loudness.
use crate::{Frame, Sample};
use ebur128::{EbuR128, Mode};

/// The highest peak of a song that was brought to a loudness, -1 dB. Players and MP3 files need this much room.
pub const CEILING: f32 = 0.891;
/// Seconds that the limiter looks ahead, and in which it lets go.
const AHEAD: f64 = 0.004;
const RELEASE: f64 = 0.12;
/// Points between two frames where peaks are looked for, and how many frames they are worked out from.
const BETWEEN: usize = 4;
const REACH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// In LUFS, as EBU R 128 defines it. Minus infinity for silence.
    pub lufs: f64,
    /// The highest level, also between the frames.
    pub peak: f32,
}

pub fn measure(sample: &Sample) -> Loudness {
    // Only fails for rates and channel numbers that a song cannot have.
    let mut meter = EbuR128::new(2, sample.rate, Mode::I | Mode::TRUE_PEAK).expect("a stereo meter");
    meter.add_frames_f32(sample.frames.as_flattened()).expect("whole frames");
    let peak = (0..2).filter_map(|c| meter.true_peak(c).ok()).fold(0.0, f64::max) as f32;
    Loudness { lufs: meter.loudness_global().unwrap_or(f64::NEG_INFINITY), peak }
}

/// What was done to reach a loudness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matched {
    pub now: Loudness,
    /// dB that the song was turned up by.
    pub gain: f32,
    /// Most dB that a peak was turned down by.
    pub softened: f32,
}

/// Brings a song to a loudness. Unless `soften`, peaks are left alone, and the song stays quieter if they need room.
pub fn match_to(sample: &mut Sample, target: f64, soften: bool) -> Matched {
    let was = measure(sample);
    if !was.lufs.is_finite() {
        return Matched { now: was, gain: 0.0, softened: 0.0 };
    }
    let mut gain = 10f32.powf(((target - was.lufs) / 20.0) as f32);
    if !soften {
        gain = gain.min(CEILING / was.peak);
    }
    let original = std::mem::take(&mut sample.frames);
    let mut done = (Sample { rate: sample.rate, frames: vec![] }, was, 1.0);
    // Softening takes away some loudness, which more gain makes up for.
    for _ in 0..8 {
        let mut out = Sample { rate: sample.rate, frames: original.iter().map(|f| f.map(|x| x * gain)).collect() };
        let least = if was.peak * gain > CEILING * 1.001 { limit(&mut out) } else { 1.0 };
        let now = measure(&out);
        done = (out, now, least);
        let missing = target - now.lufs;
        if !soften || missing < 0.1 {
            break;
        }
        gain *= 10f32.powf((missing / 20.0) as f32);
    }
    let (mut out, mut now, least) = done;
    if now.peak > CEILING {
        let trim = CEILING / now.peak;
        out.frames.iter_mut().for_each(|f| *f = f.map(|x| x * trim));
        now = Loudness { lufs: now.lufs + 20.0 * trim.log10() as f64, peak: CEILING };
    }
    sample.frames = out.frames;
    Matched { now, gain: 20.0 * gain.log10(), softened: -20.0 * least.log10() }
}

/// Turns peaks down to the ceiling without a click. Returns the lowest gain that took.
fn limit(sample: &mut Sample) -> f32 {
    let ahead = (AHEAD * sample.rate as f64) as usize;
    let need: Vec<f32> = peaks(&sample.frames).into_iter().map(|p| (CEILING / p.max(1e-9)).min(1.0)).collect();
    // The lowest gain that is needed anywhere near, which then recovers slowly.
    let release = 1.0 - (-1.0 / (RELEASE * sample.rate as f64)).exp() as f32;
    let mut near = std::collections::VecDeque::new();
    let mut held = Vec::with_capacity(need.len() + ahead);
    let mut level = 1.0f32;
    for i in 0..need.len() + ahead {
        if i < need.len() {
            while near.back().is_some_and(|&b: &usize| need[b] >= need[i]) {
                near.pop_back();
            }
            near.push_back(i);
        }
        while near.front().is_some_and(|&f| f + 2 * ahead < i) {
            near.pop_front();
        }
        level = (level + (1.0 - level) * release).min(near.front().map_or(1.0, |&f| need[f]));
        // `held[k]` covers the frames from k - ahead to k + ahead.
        if i >= ahead {
            held.push(level);
        }
    }
    // The mean of what covers a frame is never above what that frame needs. The ends go on as they are.
    let last = held.len().saturating_sub(1);
    let at = |k: isize| held.get(k.clamp(0, last as isize) as usize).map_or(1.0, |&g| g as f64);
    let ahead = ahead as isize;
    let mut sum: f64 = (-ahead..=ahead).map(at).sum();
    let mut least = 1.0f32;
    for (i, f) in sample.frames.iter_mut().enumerate() {
        let g = (sum / (2 * ahead + 1) as f64) as f32;
        least = least.min(g);
        *f = f.map(|x| x * g);
        sum += at(i as isize + ahead + 1) - at(i as isize - ahead);
    }
    least
}

/// The highest level at and around each frame, also between the frames.
fn peaks(frames: &[Frame]) -> Vec<f32> {
    let kernel: Vec<[f32; 2 * REACH]> = (1..BETWEEN).map(|k| {
        let part = k as f64 / BETWEEN as f64;
        let taps: [f64; 2 * REACH] = std::array::from_fn(|i| {
            let x = (i as f64 - (REACH as f64 - 1.0) - part) * std::f64::consts::PI;
            x.sin() / x * (x / (2.0 * REACH as f64)).cos().powi(2)
        });
        let sum: f64 = taps.iter().sum();
        taps.map(|t| (t / sum) as f32)
    }).collect();
    let mut out: Vec<f32> = frames.iter().map(|f| f[0].abs().max(f[1].abs())).collect();
    for i in 0..frames.len() {
        // Quiet places cannot have a peak between them that matters.
        if out[i].max(out.get(i + 1).copied().unwrap_or(0.0)) < CEILING / 4.0 {
            continue;
        }
        for taps in &kernel {
            let mut sum = [0.0f32; 2];
            for (k, t) in taps.iter().enumerate() {
                if let Some(f) = (i + k + 1).checked_sub(REACH).and_then(|j| frames.get(j)) {
                    sum = [sum[0] + f[0] * t, sum[1] + f[1] * t];
                }
            }
            let peak = sum[0].abs().max(sum[1].abs());
            out[i] = out[i].max(peak);
            if let Some(next) = out.get_mut(i + 1) {
                *next = next.max(peak);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const RATE: u32 = 48_000;
    fn tone(level: f32, seconds: usize) -> Sample {
        Sample { rate: RATE, frames: (0..RATE as usize * seconds).map(|i| [level * (i as f32 * 1000.0 * TAU / RATE as f32).sin(); 2]).collect() }
    }
    /// Quiet chords under loud, short hits, as in a beat.
    fn beat() -> Sample {
        let mut s = tone(0.05, 8);
        for hit in 0..16 {
            for (k, f) in s.frames[hit * RATE as usize / 2..].iter_mut().take(6000).enumerate() {
                let x = 0.7 * (-(k as f32) / 900.0).exp() * (k as f32 * 80.0 * TAU / RATE as f32).cos();
                *f = f.map(|y| y + x);
            }
        }
        s
    }

    #[test]
    fn loudness_is_as_the_standard_says() {
        // A tone of 1 kHz at -20 dBFS on both sides is -20 LUFS.
        let m = measure(&tone(0.1, 5));
        assert!((m.lufs + 20.0).abs() < 0.1, "{m:?}");
        assert!((m.peak - 0.1).abs() < 0.002);
        assert_eq!(measure(&tone(0.0, 2)).lufs, f64::NEG_INFINITY);
    }

    #[test]
    fn a_beat_reaches_its_loudness_without_going_over() {
        for target in [-30.0, -14.0, -11.0, -9.0] {
            let mut s = beat();
            let before = s.frames.len();
            let m = match_to(&mut s, target, true);
            let heard = measure(&s);
            assert_eq!(s.frames.len(), before);
            assert!((heard.lufs - target).abs() < 0.3, "{target}: {m:?}");
            assert!(heard.peak <= CEILING * 1.005, "{target}: {heard:?}");
            assert!((heard.lufs - m.now.lufs).abs() < 0.05);
            assert_eq!(m.softened > 0.5, target > -20.0, "{target}: {m:?}");
        }
    }

    #[test]
    fn without_softening_only_the_volume_changes() {
        let (mut s, was) = (beat(), beat());
        let m = match_to(&mut s, -9.0, false);
        assert!(m.now.lufs < -12.0 && m.softened == 0.0 && (m.now.peak - CEILING).abs() < 0.01, "{m:?}");
        let gain = s.frames[100][0] / was.frames[100][0];
        assert!(s.frames.iter().zip(&was.frames).all(|(a, b)| (a[0] - b[0] * gain).abs() < 1e-4));
    }

    #[test]
    fn silence_and_short_sounds_stay_as_they_are() {
        for mut s in [tone(0.0, 2), Sample { rate: RATE, frames: vec![] }, Sample { rate: RATE, frames: vec![[0.5; 2]; 100] }] {
            let was = s.clone();
            match_to(&mut s, -14.0, true);
            assert_eq!(s, was);
        }
    }
}
