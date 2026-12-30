//! The starter drum kit, synthesized from scratch so it carries no sample licensing.
use crate::Sample;
use std::f32::consts::TAU;

const RATE: u32 = 48_000;

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Fades the last 5 ms so a sample cannot end in a click.
fn fade_out(s: &mut Sample) {
    let fade = (RATE / 200) as usize;
    for (i, f) in s.frames.iter_mut().rev().take(fade).enumerate() {
        *f = f.map(|x| x * i as f32 / fade as f32);
    }
}

/// Renders `f(time, noise)` and normalizes it.
fn make(seconds: f32, peak: f32, seed: u32, mut f: impl FnMut(f32, f32) -> f32) -> Sample {
    let n = (seconds * RATE as f32) as usize;
    let mut noise = Noise(seed);
    let out: Vec<f32> = (0..n).map(|i| f(i as f32 / RATE as f32, noise.next())).collect();
    let max = out.iter().fold(1e-9f32, |m, x| m.max(x.abs()));
    let mut s = Sample { rate: RATE, frames: out.into_iter().map(|x| [x * peak / max; 2]).collect() };
    fade_out(&mut s);
    s
}

fn decay(t: f32, time: f32) -> f32 {
    (-t / time).exp()
}

/// A sine whose pitch falls from `high` to `low`.
fn sweep(t: f32, low: f32, high: f32, time: f32) -> f32 {
    (TAU * (low * t + (high - low) * time * (1.0 - decay(t, time)))).sin()
}

/// One-pole high-pass.
fn high_pass(cutoff: f32) -> impl FnMut(f32) -> f32 {
    let k = 1.0 - (-TAU * cutoff / RATE as f32).exp();
    let mut low = 0.0;
    move |x| {
        low += k * (x - low);
        x - low
    }
}

/// Early-sampler character: drive, a 26 kHz sample-and-hold, 12-bit steps, then a gentle low-pass.
fn dusty(mut s: Sample, drive: f32, cutoff: f32) -> Sample {
    let peak = s.frames.iter().fold(1e-9f32, |m, f| m.max(f[0].abs()));
    let k = 1.0 - (-TAU * cutoff / RATE as f32).exp();
    let (mut held, mut clock, mut low) = (0.0, 1.0, 0.0);
    for f in &mut s.frames {
        clock += 26_000.0 / RATE as f32;
        if clock >= 1.0 {
            clock -= 1.0;
            held = ((f[0] / peak * drive).tanh() / drive.tanh() * 2048.0).round() / 2048.0;
        }
        low += k * (held - low);
        *f = [low * peak; 2];
    }
    fade_out(&mut s);
    s
}

fn hat(seconds: f32, time: f32, seed: u32) -> Sample {
    let (mut a, mut b) = (high_pass(5500.0), high_pass(5500.0));
    let raw = make(seconds, 0.6, seed, move |t, n| {
        let metal: f32 = [3170.0, 4230.0, 5390.0, 6710.0, 8090.0].iter().map(|f| (TAU * f * t).sin().signum()).sum();
        b(a(n + metal * 0.15)) * decay(t, time)
    });
    dusty(raw, 1.2, 9000.0)
}

/// A muted electric-piano chord: C minor 9 at the root pitch.
fn keys(t: f32) -> f32 {
    [130.81, 155.56, 196.0, 233.08, 293.66].iter().map(|f| {
        let bell = (TAU * f * 2.0 * t).sin() * decay(t, 0.15) * 0.9;
        (TAU * f * t + bell).sin()
    }).sum::<f32>() * (t / 0.004).min(1.0) * decay(t, 0.45) * (1.0 + 0.12 * (TAU * 5.0 * t).sin())
}

/// A boom bap kit: heavy kick, cracking snare, dusty top end, plus bass, keys and vinyl noise.
pub fn starter() -> Vec<(&'static str, Sample)> {
    let mut snare = high_pass(900.0);
    let mut clap = high_pass(800.0);
    let mut shaker = high_pass(4500.0);
    let mut hiss = high_pass(2500.0);
    let mut pop = 0.0;
    vec![
        ("Kick", dusty(make(0.45, 0.95, 1, |t, n| {
            sweep(t, 54.0, 190.0, 0.022) * decay(t, 0.12) + n * decay(t, 0.004) * 0.3
        }), 2.2, 5500.0)),
        ("Snare", dusty(make(0.32, 0.9, 2, move |t, n| {
            sweep(t, 196.0, 310.0, 0.012) * decay(t, 0.055)
                + (TAU * 331.0 * t).sin() * decay(t, 0.03) * 0.4
                + snare(n) * (decay(t, 0.018) + decay(t, 0.08) * 0.55)
        }), 2.0, 8500.0)),
        ("Clap", dusty(make(0.3, 0.8, 3, move |t, n| {
            let bursts: f32 = [0.0, 0.011, 0.021].iter().filter(|s| t >= **s).map(|s| decay(t - s, 0.004)).sum();
            let tail = if t > 0.029 { decay(t - 0.029, 0.06) } else { 0.0 };
            clap(n) * (bursts + tail)
        }), 1.5, 7500.0)),
        ("Closed hat", hat(0.08, 0.016, 4)),
        ("Open hat", hat(0.4, 0.1, 5)),
        ("Rim", dusty(make(0.08, 0.7, 7, |t, n| {
            ((TAU * 1720.0 * t).sin() + (TAU * 820.0 * t).sin()) * decay(t, 0.009) + n * decay(t, 0.002) * 0.3
        }), 1.5, 8000.0)),
        ("Shaker", dusty(make(0.16, 0.5, 8, move |t, n| {
            shaker(n) * (t / 0.02).min(1.0) * decay(t, 0.035)
        }), 1.2, 9000.0)),
        // Plays C2 at the root pitch.
        ("Bass", dusty(make(0.9, 0.85, 9, |t, _| {
            let w = TAU * 65.41 * t;
            (w.sin() + 0.3 * (2.0 * w).sin() * decay(t, 0.2) + 0.1 * (3.0 * w).sin() * decay(t, 0.08))
                * (t / 0.005).min(1.0) * decay(t, 0.38)
        }), 1.6, 1800.0)),
        ("Keys", dusty(make(1.4, 0.7, 10, |t, _| keys(t)), 1.3, 2600.0)),
        ("Vinyl", make(6.0, 0.35, 11, move |_, n| {
            // Rare random spikes ring briefly over quiet hiss.
            pop = if n.abs() > 0.9997 { n } else { pop * 0.8 };
            pop + hiss(n) * 0.02
        })),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn kit_is_clean() {
        for (name, s) in super::starter() {
            let peak = s.frames.iter().fold(0.0f32, |m, f| m.max(f[0].abs()));
            assert!(s.frames.iter().all(|f| f[0].is_finite()), "{name}");
            assert!(peak > 0.3 && peak < 1.0, "{name} peaks at {peak}");
            assert!(s.frames.last().unwrap()[0].abs() < 0.001, "{name} ends in a click");
        }
    }
}
