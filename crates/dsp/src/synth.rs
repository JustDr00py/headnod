//! One voice of the built-in subtractive synth: two detuned oscillators, a sub, noise, a resonant
//! low-pass filter and two envelopes. Never allocates.
use model::{Synth, Wave};
use std::f32::consts::{PI, TAU};

/// The filter follows its envelope in steps of this many frames.
const CONTROL: u32 = 16;
/// Quieter than this (-80 dB), a released note has ended.
const SILENT: f32 = 1e-4;

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Attack,
    Decay,
    Release,
}

pub struct SynthVoice {
    rate: f32,
    frequency: f32,
    /// Multiplies the pitch.
    pub bend: f32,
    phases: [f32; 3],
    noise: u32,
    level: f32,
    stage: Stage,
    sweep: f32,
    clock: u32,
    /// Filter memory and coefficients.
    memory: [f32; 2],
    filter: [f32; 3],
}

/// Smooths the jump in a saw or square so it does not alias (PolyBLEP).
fn corner(phase: f32, step: f32) -> f32 {
    if phase < step {
        let t = phase / step;
        2.0 * t - t * t - 1.0
    } else if phase > 1.0 - step {
        let t = (phase - 1.0) / step;
        t * t + 2.0 * t + 1.0
    } else {
        0.0
    }
}

fn oscillator(wave: Wave, phase: f32, step: f32) -> f32 {
    match wave {
        Wave::Sine => (phase * TAU).sin(),
        Wave::Triangle => 1.0 - 4.0 * ((phase + 0.25).fract() - 0.5).abs(),
        Wave::Saw => 2.0 * phase - 1.0 - corner(phase, step),
        Wave::Square => {
            let half = (phase + 0.5).fract();
            (if phase < 0.5 { 1.0 } else { -1.0 }) + corner(phase, step) - corner(half, step)
        }
    }
}

impl SynthVoice {
    /// `seed` varies the noise between notes.
    pub fn new(pitch: u8, rate: f32, seed: u32) -> Self {
        Self {
            rate,
            frequency: 440.0 * 2f32.powf((pitch as f32 - 69.0) / 12.0),
            bend: 1.0,
            // Starting apart keeps the two oscillators from spiking together.
            phases: [0.0, 0.37, 0.0],
            noise: seed.wrapping_mul(0x9E37_79B9) | 1,
            level: 0.0,
            stage: Stage::Attack,
            sweep: 1.0,
            clock: 0,
            memory: [0.0; 2],
            filter: [0.0; 3],
        }
    }

    pub fn release(&mut self) {
        self.stage = Stage::Release;
    }

    pub fn finished(&self) -> bool {
        self.stage == Stage::Release && self.level < SILENT
    }

    /// Per-frame multiplier that falls by 60 dB in `seconds`.
    fn fall(&self, seconds: f32) -> f32 {
        (-6.9 / (seconds * self.rate)).exp()
    }

    #[inline]
    pub fn next(&mut self, s: &Synth) -> f32 {
        if self.clock.is_multiple_of(CONTROL) {
            let cutoff = (s.cutoff * 2f32.powf(s.sweep * self.sweep)).clamp(20.0, self.rate * 0.45);
            let g = (PI * cutoff / self.rate).tan();
            let k = 2.0 - 1.9 * s.resonance;
            let a = 1.0 / (1.0 + g * (g + k));
            self.filter = [a, g * a, g * g * a];
            self.sweep *= self.fall(s.sweep_decay).powi(CONTROL as i32);
        }
        self.clock = self.clock.wrapping_add(1);

        match self.stage {
            Stage::Attack => {
                self.level += 1.0 / (s.attack * self.rate);
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => self.level = s.sustain + (self.level - s.sustain) * self.fall(s.decay),
            Stage::Release => self.level *= self.fall(s.release),
        }

        let spread = 2f32.powf(s.detune / 2400.0);
        let nyquist = 0.45;
        let steps = [self.frequency / spread, self.frequency * spread, self.frequency / 2.0].map(|f| (f * self.bend / self.rate).min(nyquist));
        let mut x = 0.5 * (oscillator(s.wave, self.phases[0], steps[0]) + oscillator(s.wave, self.phases[1], steps[1]));
        x += s.sub * (self.phases[2] * TAU).sin();
        for (p, step) in self.phases.iter_mut().zip(steps) {
            *p = (*p + step).fract();
        }
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        x += s.noise * (self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0);

        // Zero-delay state-variable filter, stable while its cutoff moves.
        let [a1, a2, a3] = self.filter;
        let v3 = x - self.memory[1];
        let v1 = a1 * self.memory[0] + a2 * v3;
        let low = self.memory[1] + a2 * self.memory[0] + a3 * v3;
        self.memory = [2.0 * v1 - self.memory[0], 2.0 * low - self.memory[1]];
        low * self.level * 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn plain(wave: Wave) -> Synth {
        Synth {
            wave, detune: 0.0, sub: 0.0, noise: 0.0, cutoff: 18_000.0, resonance: 0.0, sweep: 0.0, attack: 0.001,
            sustain: 1.0, ..Synth::default()
        }
    }

    fn play(s: &Synth, pitch: u8, frames: usize) -> Vec<f32> {
        let mut v = SynthVoice::new(pitch, RATE, 1);
        (0..frames).map(|_| v.next(s)).collect()
    }

    /// Strength of one frequency over a whole second.
    fn tone(x: &[f32], frequency: f32) -> f32 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, v) in x.iter().enumerate() {
            let a = std::f64::consts::TAU * frequency as f64 * i as f64 / RATE as f64;
            re += *v as f64 * a.cos();
            im += *v as f64 * a.sin();
        }
        (2.0 * re.hypot(im) / x.len() as f64) as f32
    }

    #[test]
    fn every_wave_is_in_tune() {
        for wave in [Wave::Sine, Wave::Triangle, Wave::Saw, Wave::Square] {
            let x = &play(&plain(wave), 69, 50_000)[2000..];
            assert!(tone(x, 440.0) > 10.0 * tone(x, 466.16), "{wave:?}");
            assert!(tone(x, 440.0) > 0.1, "{wave:?}");
        }
    }

    #[test]
    fn high_saws_do_not_alias() {
        // The 9th harmonic of this note folds back to about 10,300 Hz if nothing stops it.
        let x = &play(&plain(Wave::Saw), 108, 50_000)[2000..];
        let f = 4186.01;
        assert!(tone(x, f) > 50.0 * tone(x, 48_000.0 - 9.0 * f));
    }

    #[test]
    fn filter_removes_highs() {
        let mut s = plain(Wave::Sine);
        s.cutoff = 500.0;
        let level = |s: &Synth, pitch| play(s, pitch, 20_000)[10_000..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        // Three octaves above the cutoff, a 12 dB per octave filter removes about 36 dB.
        let drop = 20.0 * (level(&s, 107) / level(&s, 35)).log10();
        assert!((-39.0..-33.0).contains(&drop), "{drop} dB");
    }

    #[test]
    fn envelope_times_are_right() {
        let mut s = plain(Wave::Square);
        (s.attack, s.release) = (0.1, 0.2);
        let mut v = SynthVoice::new(60, RATE, 1);
        let mut frames = 0;
        while v.stage == Stage::Attack {
            v.next(&s);
            frames += 1;
        }
        assert!((4790..=4810).contains(&frames), "attack took {frames}");
        v.release();
        for _ in 0..9600 {
            v.next(&s);
        }
        assert!((0.0008..0.0012).contains(&v.level), "level {}", v.level);
        assert!(!v.finished());
        for _ in 0..9600 {
            v.next(&s);
        }
        assert!(v.finished());
    }

    #[test]
    fn extremes_stay_bounded() {
        for (wave, cutoff, sweep) in [(Wave::Saw, 40.0, 6.0), (Wave::Square, 18_000.0, 6.0), (Wave::Square, 1000.0, 0.0)] {
            let s = Synth { wave, cutoff, sweep, sub: 1.0, noise: 1.0, resonance: 1.0, sweep_decay: 0.005, ..Synth::default() };
            for pitch in [0, 60, 127] {
                assert!(play(&s, pitch, 48_000).iter().all(|x| x.is_finite() && x.abs() < 20.0), "{wave:?} {pitch}");
            }
        }
    }
}
