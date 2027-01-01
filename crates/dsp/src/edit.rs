//! Changes a sound: cuts, turns around, stretches, tunes and fades it.
use crate::{Frame, Sample, chop};
use model::Edit;
use signalsmith_stretch_rust::{Config, Stretcher};

/// Seconds of a hit that stay as they were, and that it takes to go over to what was stretched.
const ATTACK: f64 = 0.02;
const BLEND: f64 = 0.02;
/// Seconds in which a hit gives way to the next.
const GAP: f64 = 0.003;
/// Hits less clear than this do not count.
const CLEAR: f32 = 0.05;

/// Most seconds that an edited sound may last.
pub const LONGEST: f64 = 1200.0;

/// How much longer a part has to get to last some ticks at a tempo, as far as that is possible.
pub fn length_for(ticks: f64, edit: &Edit, sample: &Sample, tempo: f64) -> f64 {
    let end = sample.frames.len() as f64 / sample.rate.max(1) as f64;
    let part = (edit.to.unwrap_or(end).min(end) - edit.from).max(1e-3);
    let length = ticks * 60.0 / (tempo * model::PPQ as f64) / part;
    // Rounding is no reason to work on a sound.
    if (length - 1.0).abs() < 1e-5 { 1.0 } else { length.min(LONGEST / part).clamp(0.25, 4.0) }
}

/// Renders several at once, on a few threads so that the sound that is playing is not disturbed.
pub fn render_all(work: &[(std::sync::Arc<Sample>, Edit)]) -> Vec<Sample> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 6);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, Sample)> = std::thread::scope(|s| {
        let hands: Vec<_> = (0..threads.min(work.len())).map(|_| s.spawn(|| {
            let mut made = vec![];
            loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((sample, edit)) = work.get(at) else { break };
                made.push((at, render(sample, edit)));
            }
            made
        })).collect();
        hands.into_iter().flat_map(|h| h.join().expect("rendering does not fail")).collect()
    });
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

pub fn render(sample: &Sample, edit: &Edit) -> Sample {
    let rate = sample.rate as f64;
    let end = sample.frames.len() as f64 / rate;
    let mut out = chop::piece(sample, edit.from, edit.to.unwrap_or(end));
    if edit.reverse {
        out.frames.reverse();
    }
    let speed = 2f64.powf(edit.tune as f64 / 12.0);
    if edit.length != 1.0 || edit.tune != 0.0 {
        out = if edit.smooth { smooth(&out, edit.length, speed) } else { beats(&out, edit.length, speed) };
    }
    let frames = out.frames.len();
    let fade = |seconds: f64| ((seconds * rate) as usize).min(frames);
    let (rise, fall) = (fade(edit.fade_in), fade(edit.fade_out));
    for (i, f) in out.frames[..rise].iter_mut().enumerate() {
        *f = f.map(|x| x * i as f32 / rise as f32);
    }
    for (i, f) in out.frames.iter_mut().rev().take(fall).enumerate() {
        *f = f.map(|x| x * i as f32 / fall as f32);
    }
    out
}

/// Stretches all of it alike, which suits voices and chords.
fn smooth(sample: &Sample, length: f64, speed: f64) -> Sample {
    let wanted = (sample.frames.len() as f64 * length).round() as usize;
    if sample.frames.is_empty() {
        return sample.clone();
    }
    let mut s = Stretcher::new(Config::from_default_preset(2, sample.rate));
    // Without a limit, high sounds would turn harsh.
    s.set_transpose_factor(speed as f32, 8000.0 / sample.rate as f32);
    let (ahead, behind) = (s.input_latency(), s.output_latency());
    let side = |c: usize| -> Vec<f32> { sample.frames.iter().map(|f| f[c]).chain(std::iter::repeat_n(0.0, ahead + (behind as f64 / length) as usize + 1)).collect() };
    let input = [side(0), side(1)];
    s.seek_with_rate(&[&input[0][..ahead], &input[1][..ahead]], 1.0 / length);
    let mut out = [vec![0.0; wanted + behind], vec![0.0; wanted + behind]];
    // In steps, so that rounding does not add up.
    let step = s.interval_samples();
    let mut at = 0;
    while at < wanted + behind {
        let next = (at + step).min(wanted + behind);
        let from = |x: usize| (ahead + (x as f64 / length) as usize).min(input[0].len());
        let (a, b) = (from(at), from(next));
        let [left, right] = &mut out;
        s.process(&[&input[0][a..b], &input[1][a..b]], &mut [&mut left[at..next], &mut right[at..next]]);
        at = next;
    }
    Sample { rate: sample.rate, frames: (behind..wanted + behind).map(|i| [out[0][i], out[1][i]]).collect() }
}

/// Stretches what is between the hits, and leaves their attacks as they were.
fn beats(sample: &Sample, length: f64, speed: f64) -> Sample {
    let rate = sample.rate as f64;
    let end = sample.frames.len();
    let mut starts: Vec<usize> = chop::hits(sample).into_iter().filter(|h| h.1 >= CLEAR).map(|h| (h.0 * rate).round() as usize).filter(|&s| s < end).collect();
    if starts.first().is_none_or(|&s| s > 0) {
        starts.insert(0, 0);
    }
    let gap = (GAP * rate) as usize;
    let mut frames: Vec<Frame> = vec![[0.0; 2]; (end as f64 * length).round() as usize];
    for (i, &from) in starts.iter().enumerate() {
        let to = starts.get(i + 1).copied().unwrap_or(end);
        let at = (from as f64 * length).round() as usize;
        let part = Sample { rate: sample.rate, frames: sample.frames[from..to].to_vec() };
        let body = smooth(&part, length, speed);
        let attack = |k: usize| -> (Frame, f32) {
            let t = k as f64 / rate;
            let level = (1.0 - (t - ATTACK) / BLEND).clamp(0.0, 1.0) as f32;
            (if level > 0.0 { part.read(k as f64 * speed) } else { [0.0; 2] }, level)
        };
        let many = body.frames.len();
        for (k, b) in body.frames.iter().enumerate() {
            let (a, level) = attack(k);
            let last = if i + 1 < starts.len() { ((many - k) as f32 / gap as f32).min(1.0) } else { 1.0 };
            if let Some(o) = frames.get_mut(at + k) {
                *o = [0, 1].map(|c| (a[c] * level + b[c] * (1.0 - level)) * last);
            }
        }
    }
    Sample { rate: sample.rate, frames }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const RATE: u32 = 48_000;
    fn tone(hertz: f32, seconds: f32) -> Sample {
        Sample { rate: RATE, frames: (0..(seconds * RATE as f32) as usize).map(|i| [0.5 * (i as f32 * hertz * TAU / RATE as f32).sin(); 2]).collect() }
    }
    /// A bar of kicks and hats at 90 BPM, and where they are.
    fn drums() -> (Sample, Vec<f64>) {
        let mut frames = vec![[0.0; 2]; RATE as usize * 8 / 3];
        let times: Vec<f64> = (0..8).map(|i| 0.01 + i as f64 / 3.0).collect();
        let mut noise = 1u32;
        for (i, t) in times.iter().enumerate() {
            for (k, f) in frames[(t * RATE as f64) as usize..].iter_mut().take(RATE as usize / 4).enumerate() {
                let s = k as f32 / RATE as f32;
                noise ^= noise << 13; noise ^= noise >> 17; noise ^= noise << 5;
                let x = if i % 2 == 0 { 0.8 * (-s * 14.0).exp() * (TAU * (55.0 * s + 2.0 * (1.0 - (-s * 60.0).exp()))).cos() }
                    else { 0.4 * (-s * 40.0).exp() * (noise as f32 / u32::MAX as f32 * 2.0 - 1.0) };
                *f = f.map(|y| y + x);
            }
        }
        (Sample { rate: RATE, frames }, times)
    }
    fn crossings(s: &[Frame]) -> f32 {
        s.windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count() as f32 / (s.len() as f32 / RATE as f32)
    }
    fn level(s: &[Frame]) -> f32 { (s.iter().map(|f| f[0] * f[0]).sum::<f32>() / s.len().max(1) as f32).sqrt() }
    fn edit(length: f64, tune: f32, smooth: bool) -> Edit { Edit { length, tune, smooth, ..Edit::default() } }

    #[test]
    fn pitch_and_length_change_apart_from_each_other() {
        for smooth in [true, false] {
            for (length, tune) in [(0.7, 0.0), (1.3, 0.0), (2.0, 0.0), (1.0, 3.0), (1.0, -5.0), (1.2, -2.0)] {
                let out = render(&tone(440.0, 1.0), &edit(length, tune, smooth)).frames;
                assert_eq!(out.len(), (48_000.0 * length).round() as usize);
                let middle = &out[out.len() / 4..out.len() * 3 / 4];
                let (heard, wanted) = (crossings(middle), 440.0 * 2f32.powf(tune / 12.0));
                assert!((heard - wanted).abs() < 4.0, "{heard} Hz instead of {wanted}");
                // No wobble either.
                assert!(middle.chunks(960).all(|c| (level(c) - 0.354).abs() < 0.03), "{length} {tune}");
            }
        }
    }

    #[test]
    fn hits_stay_crisp_and_in_time() {
        let (sample, times) = drums();
        let peak = |f: &[Frame]| f.iter().map(|f| f[0].abs()).fold(0.0, f32::max);
        for (length, tune) in [(0.7, 0.0), (1.3, 0.0), (2.0, 0.0), (1.0, 3.0), (1.2, -2.0)] {
            let out = render(&sample, &edit(length, tune, false)).frames;
            for (i, t) in times.iter().enumerate() {
                let (at, from) = ((t * length * RATE as f64) as usize, (t * RATE as f64) as usize);
                let sharp = peak(&out[at.saturating_sub(96)..at + 240]) / peak(&sample.frames[from..from + 240]);
                assert!((0.8..1.25).contains(&sharp), "hit {i} is {sharp} times as sharp at {length} {tune}");
                // Nothing of it is heard ahead of time.
                assert!(i == 0 || level(&out[at - 480..at - 120]) < 0.02, "hit {i} smears at {length} {tune}");
            }
        }
    }

    #[test]
    fn many_are_rendered_in_order_to_last_their_ticks() {
        let sample = std::sync::Arc::new(drums().0);
        let ticks = |i: usize| 240.0 * (i + 1) as f64;
        let work: Vec<_> = (0..8).map(|i| {
            let part = Edit { from: i as f64 / 3.0, to: Some((i + 1) as f64 / 3.0), ..Edit::default() };
            (sample.clone(), Edit { length: length_for(ticks(i), &part, &sample, 120.0), ..part })
        }).collect();
        for (i, s) in render_all(&work).iter().enumerate() {
            // A tick is 25 frames. The longest would be six times as long, which is too much.
            let wanted = (ticks(i) * 25.0).min(4.0 * 16_000.0);
            assert!((s.frames.len() as f64 - wanted).abs() <= 4.0, "{i}: {}", s.frames.len());
        }
        assert_eq!(length_for(3840.0, &Edit::default(), &sample, 90.0), 1.0);
        assert_eq!(length_for(3840.0, &Edit::default(), &sample, 400.0), 0.25);
    }

    #[test]
    fn cuts_turns_and_fades() {
        let ramp = Sample { rate: 1000, frames: (0..1000).map(|i| [i as f32 / 1000.0; 2]).collect() };
        assert_eq!(render(&ramp, &Edit::default()), ramp);
        let out = render(&ramp, &Edit { from: 0.2, to: Some(0.6), reverse: true, fade_in: 0.1, fade_out: 9.0, ..Edit::default() }).frames;
        assert_eq!(out.len(), 400);
        assert_eq!(out[0], [0.0; 2]);
        // It started at 0.6, and the long fade lasts all of it.
        assert!((out[200][0] - 0.4 * 0.5).abs() < 0.01, "{:?}", out[200]);
        let nothing = Sample { rate: 1000, frames: vec![] };
        for smooth in [true, false] {
            assert_eq!(render(&nothing, &edit(2.0, 1.0, smooth)).frames.len(), 0);
            // Far shorter than what is worked on at a time.
            assert_eq!(render(&Sample { rate: 48_000, frames: vec![[0.5; 2]; 10] }, &edit(2.0, 1.0, smooth)).frames.len(), 20);
        }
    }
}
