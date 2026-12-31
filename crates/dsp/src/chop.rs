//! Finds the hits in a loop and cuts it into pieces.
use crate::{Frame, Sample};

/// Seconds between the places looked at.
const HOP: f64 = 0.005;
/// Hits are at least this many places apart, which is 50 ms.
const APART: usize = 10;

/// Where something is struck, in seconds, and how clearly, from 0 to about 1.
///
/// Low, middle and high sounds are followed separately, so that a kick under a ringing hi-hat still counts.
pub fn hits(sample: &Sample) -> Vec<(f64, f32)> {
    let hop = (sample.rate as f64 * HOP) as usize;
    if hop == 0 || sample.frames.len() < hop * 4 {
        return vec![];
    }
    let smooth = |hertz: f32| 1.0 - (-std::f32::consts::TAU * hertz / sample.rate as f32).exp();
    let (a, b) = (smooth(200.0), smooth(2500.0));
    let (mut low, mut dull) = (0.0, 0.0);
    let levels: Vec<[f32; 3]> = sample.frames.chunks(hop).map(|part| {
        let mut sums = [0.0f32; 3];
        for f in part {
            let x = (f[0] + f[1]) / 2.0;
            low += a * (x - low);
            dull += b * (x - dull);
            for (sum, x) in sums.iter_mut().zip([low, dull - low, x - dull]) {
                *sum += x * x;
            }
        }
        sums.map(|s| (s / part.len() as f32).sqrt())
    }).collect();
    let most = levels.iter().fold([0.0f32; 3], |m, l| [0, 1, 2].map(|i| m[i].max(l[i])));
    let loudest = most.into_iter().fold(0.0, f32::max);
    if loudest < 1e-5 {
        return vec![];
    }
    // A band that is hardly there must not count as much as the others.
    let weight = most.map(|m| if m > 0.0 { (m / loudest).sqrt() / m } else { 0.0 });
    let total: f32 = most.map(|m| (m / loudest).sqrt()).iter().sum();
    let clear: Vec<f32> = (0..levels.len()).map(|i| {
        let before = |b: usize| (1..=3).filter_map(|k| Some(levels[i.checked_sub(k)?][b])).fold(0.0, f32::max);
        [0, 1, 2].map(|b| (levels[i][b] - before(b)).max(0.0) * weight[b]).iter().sum::<f32>() / total
    }).collect();
    (0..clear.len())
        .filter(|&i| {
            let near = &clear[i.saturating_sub(APART)..(i + APART + 1).min(clear.len())];
            // The first of equals.
            clear[i] > 0.02 && near.iter().all(|c| *c <= clear[i]) && !clear[i.saturating_sub(APART)..i].contains(&clear[i])
        })
        .map(|i| (start_of(sample, i * hop, hop) as f64 / sample.rate as f64, clear[i]))
        .collect()
}

/// The frame just before a hit that starts around `at`.
fn start_of(sample: &Sample, at: usize, hop: usize) -> usize {
    let loud = |from: usize, to: usize| sample.frames[from.min(sample.frames.len())..to.min(sample.frames.len())].iter().map(level).fold(0.0, f32::max);
    let from = at.saturating_sub(hop);
    let enough = (loud(from.saturating_sub(4 * hop), from) * 1.2).max(loud(from, at + 2 * hop) * 0.1);
    let found = (from..(at + hop).min(sample.frames.len())).find(|&i| level(&sample.frames[i]) > enough).unwrap_or(at);
    found.saturating_sub(sample.rate as usize / 1000)
}

fn level(f: &Frame) -> f32 {
    f[0].abs().max(f[1].abs())
}

/// The sound from one second to another. Short fades keep its ends from clicking.
pub fn piece(sample: &Sample, from: f64, to: f64) -> Sample {
    let at = |s: f64| ((s.max(0.0) * sample.rate as f64).round() as usize).min(sample.frames.len());
    let (from, to) = (at(from), at(to));
    let mut frames = sample.frames[from.min(to)..to].to_vec();
    let fade = |ms: f64| ((sample.rate as f64 * ms / 1000.0) as usize).min(frames.len() / 2);
    let (rise, fall) = (if from > 0 { fade(1.0) } else { 0 }, if to < sample.frames.len() { fade(4.0) } else { 0 });
    for (i, f) in frames[..rise].iter_mut().enumerate() {
        *f = f.map(|x| x * i as f32 / rise as f32);
    }
    for (i, f) in frames.iter_mut().rev().take(fall).enumerate() {
        *f = f.map(|x| x * i as f32 / fall as f32);
    }
    Sample { rate: sample.rate, frames }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two seconds with a decaying tone at each time.
    fn strike(at: &[(f64, f32, f32)]) -> Sample {
        let rate = 48000;
        let mut frames = vec![[0.0; 2]; rate * 2];
        for &(time, hertz, level) in at {
            for (i, f) in frames[(time * rate as f64) as usize..].iter_mut().enumerate() {
                let t = i as f32 / rate as f32;
                let x = level * (-t * 9.0).exp() * (std::f32::consts::TAU * hertz * t).cos();
                *f = f.map(|y| y + x);
            }
        }
        Sample { rate: rate as u32, frames }
    }

    #[test]
    fn every_hit_is_found_just_before_it_starts() {
        let times = [0.25, 0.5, 0.62, 1.0, 1.5];
        let sample = strike(&[(0.25, 60.0, 0.8), (0.5, 6000.0, 0.5), (0.62, 60.0, 0.5), (1.0, 900.0, 0.7), (1.5, 6000.0, 0.3)]);
        let mut found = hits(&sample);
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut clearest: Vec<_> = found.iter().take(times.len()).map(|h| h.0).collect();
        clearest.sort_by(f64::total_cmp);
        for (found, time) in clearest.iter().zip(times) {
            assert!((0.0..0.006).contains(&(time - found)), "{found} for {time}");
        }
    }

    #[test]
    fn silence_and_tiny_sounds_have_no_hits() {
        assert!(hits(&strike(&[])).is_empty());
        assert!(hits(&Sample { rate: 48000, frames: vec![[1.0; 2]; 9] }).is_empty());
    }

    #[test]
    fn pieces_add_up_and_end_quietly() {
        let whole = Sample { rate: 1000, frames: vec![[1.0; 2]; 1000] };
        let (a, b) = (piece(&whole, 0.0, 0.4), piece(&whole, 0.4, 9.0));
        assert_eq!((a.frames.len(), b.frames.len()), (400, 600));
        assert_eq!((a.frames[0], a.frames[399], b.frames[0], b.frames[599]), ([1.0; 2], [0.0; 2], [0.0; 2], [1.0; 2]));
        assert!(piece(&whole, 0.5, 0.5).frames.is_empty() && piece(&whole, 2.0, 3.0).frames.is_empty());
    }
}
