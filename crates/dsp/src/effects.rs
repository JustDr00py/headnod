//! Track effects. None of them adds latency, so tracks always stay in time with each other.
use crate::Frame;
use model::EffectKind;
use std::f32::consts::{LN_2, PI, TAU};

/// Longest echo, in frames. Everything here is allocated when an effect is made, never while it runs.
const DELAY_FRAMES: usize = 1 << 19;
const GAP_FRAMES: usize = 1 << 15;
const LINE: usize = 1 << 15;
const DIFFUSER: usize = 1 << 12;
/// Lengths that share no common factor, so echoes do not pile up into a ringing tone.
const LINES_MS: [f32; 8] = [29.7, 37.1, 41.1, 43.7, 53.3, 61.1, 71.9, 83.3];
const DIFFUSERS_MS: [[f32; 4]; 2] = [[4.77, 3.6, 12.73, 9.31], [4.91, 3.73, 12.41, 9.59]];

pub struct Context<'a> {
    pub rate: f32,
    /// Seconds per 16th note.
    pub step: f32,
    /// The signal a compressor follows instead of its own.
    pub key: Option<&'a [Frame]>,
}

/// The running state of one effect.
pub struct EffectUnit(State);

enum State {
    Eq([[Memory; 2]; 3]),
    Filter([[f32; 2]; 2]),
    Compressor { reduction: f32 },
    Drive { last: [f32; 2], tone: Frame },
    Lofi { held: Frame, phase: f32 },
    Delay { line: Vec<Frame>, at: usize, time: f32, tone: Frame },
    Reverb(Box<Reverb>),
    Limiter { gain: f32 },
}

type Memory = [f64; 2];

struct Reverb {
    at: usize,
    gap: Vec<Frame>,
    diffusers: [[Vec<f32>; 4]; 2],
    lines: [Vec<f32>; 8],
    damp: [f32; 8],
    low: Frame,
}

/// Memory whose every page has been written. The system only provides a page when it is first
/// touched, which is too slow to leave for the audio thread.
fn ready<T: Copy>(silence: T, length: usize) -> Vec<T> {
    let mut v = vec![silence; length];
    v.iter_mut().step_by(256).for_each(|x| *x = std::hint::black_box(silence));
    v
}

/// Rounds values too small to hear down to zero; tiny floats are very slow to calculate with.
fn flush(x: f32) -> f32 {
    if x.abs() < 1e-15 { 0.0 } else { x }
}

fn gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Coefficient of a one-pole low-pass filter.
fn smooth(hz: f32, rate: f32) -> f32 {
    1.0 - (-TAU * hz.min(rate * 0.49) / rate).exp()
}

/// Leaves the dry signal alone up to half way, then fades it out.
fn blend(dry: f32, wet: f32, mix: f32) -> f32 {
    dry * (2.0 - 2.0 * mix).min(1.0) + wet * (2.0 * mix).min(1.0)
}

#[derive(Clone, Copy)]
enum Band {
    LowShelf,
    Peak,
    HighShelf,
}

/// Biquad coefficients from Robert Bristow-Johnson's audio EQ cookbook.
fn band(kind: Band, hz: f32, db: f32, rate: f32) -> [f64; 5] {
    let a = 10f64.powf(db as f64 / 40.0);
    let w = std::f64::consts::TAU * (hz.min(rate * 0.45) / rate) as f64;
    let (cos, alpha) = (w.cos(), w.sin() / (2.0 * if matches!(kind, Band::Peak) { 0.9 } else { std::f64::consts::FRAC_1_SQRT_2 }));
    let r = 2.0 * a.sqrt() * alpha;
    let (b, a) = match kind {
        Band::Peak => ([1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a]),
        Band::LowShelf | Band::HighShelf => {
            // A high shelf is a low shelf with the frequency axis mirrored.
            let s = if matches!(kind, Band::LowShelf) { 1.0 } else { -1.0 };
            let (p, m) = (a + 1.0, a - 1.0);
            (
                [a * (p - s * m * cos + r), s * 2.0 * a * (m - s * p * cos), a * (p - s * m * cos - r)],
                [p + s * m * cos + r, -s * 2.0 * (m + s * p * cos), p + s * m * cos - r],
            )
        }
    };
    [b[0] / a[0], b[1] / a[0], b[2] / a[0], a[1] / a[0], a[2] / a[0]]
}

/// The integral of tanh, used to saturate without aliasing.
fn log_cosh(x: f32) -> f32 {
    x.abs() + (-2.0 * x.abs()).exp().ln_1p() - LN_2
}

impl EffectUnit {
    pub fn new(kind: EffectKind) -> Self {
        Self(match kind {
            EffectKind::Eq => State::Eq(Default::default()),
            EffectKind::Filter => State::Filter(Default::default()),
            EffectKind::Compressor => State::Compressor { reduction: 0.0 },
            EffectKind::Drive => State::Drive { last: [0.0; 2], tone: [0.0; 2] },
            EffectKind::Lofi => State::Lofi { held: [0.0; 2], phase: 1.0 },
            EffectKind::Delay => State::Delay { line: ready([0.0; 2], DELAY_FRAMES), at: 0, time: 0.0, tone: [0.0; 2] },
            EffectKind::Reverb => State::Reverb(Box::new(Reverb {
                at: 0,
                gap: ready([0.0; 2], GAP_FRAMES),
                diffusers: std::array::from_fn(|_| std::array::from_fn(|_| ready(0.0, DIFFUSER))),
                lines: std::array::from_fn(|_| ready(0.0, LINE)),
                damp: [0.0; 8],
                low: [0.0; 2],
            })),
            EffectKind::Limiter => State::Limiter { gain: 1.0 },
        })
    }

    /// Processes `buffer` with settings `p`, in the order the effect's kind lists them. Real-time safe.
    pub fn process(&mut self, buffer: &mut [Frame], p: &[f32; model::MAX_PARAMS], c: &Context) {
        let rate = c.rate;
        match &mut self.0 {
            State::Eq(memory) => {
                let bands = [(Band::LowShelf, p[1], p[0]), (Band::Peak, p[3], p[2]), (Band::HighShelf, p[5], p[4])];
                for ((kind, hz, db), memory) in bands.into_iter().zip(memory) {
                    let [b0, b1, b2, a1, a2] = band(kind, hz, db, rate);
                    for frame in buffer.iter_mut() {
                        for (x, z) in frame.iter_mut().zip(memory.iter_mut()) {
                            let i = *x as f64;
                            let y = b0 * i + z[0];
                            // The small offset keeps silence from decaying into very slow tiny numbers.
                            z[0] = b1 * i - a1 * y + z[1] + 1e-20;
                            z[1] = b2 * i - a2 * y;
                            *x = y as f32;
                        }
                    }
                }
            }
            State::Filter(memory) => {
                let g = (PI * p[1].min(rate * 0.45) / rate).tan();
                let k = 1.9 - 1.8 * p[2];
                let a1 = 1.0 / (1.0 + g * (g + k));
                for frame in buffer {
                    for (x, z) in frame.iter_mut().zip(memory.iter_mut()) {
                        let v3 = *x - z[1];
                        let v1 = a1 * z[0] + g * a1 * v3;
                        let v2 = z[1] + g * a1 * z[0] + g * g * a1 * v3;
                        *z = [flush(2.0 * v1 - z[0]), flush(2.0 * v2 - z[1])];
                        let high = *x - k * v1 - v2;
                        *x = v2 + (high - v2) * p[0];
                    }
                }
            }
            State::Compressor { reduction } => {
                let speed = |seconds: f32| 1.0 - (-1.0 / (seconds * rate)).exp();
                let (attack, release, makeup, slope) = (speed(p[2]), speed(p[3]), gain(p[4]), 1.0 - 1.0 / p[1]);
                for (i, frame) in buffer.iter_mut().enumerate() {
                    let heard = c.key.map_or(*frame, |k| k[i]);
                    let level = 20.0 * heard[0].abs().max(heard[1].abs()).max(1e-6).log10();
                    // A 6 dB soft knee around the threshold.
                    let over = level - p[0];
                    let over = if over <= -3.0 { 0.0 } else if over < 3.0 { (over + 3.0).powi(2) / 12.0 } else { over };
                    let wanted = over * slope;
                    *reduction = flush(*reduction + (wanted - *reduction) * if wanted > *reduction { attack } else { release });
                    let g = gain(-*reduction) * makeup;
                    for x in frame {
                        *x += (*x * g - *x) * p[5];
                    }
                }
            }
            State::Drive { last, tone } => {
                let (push, lowpass) = (gain(p[0]), smooth(p[1], rate));
                // Keeps a medium-loud signal about as loud as it was.
                let level = 0.5 / (0.5 * push).tanh();
                for frame in buffer {
                    for s in 0..2 {
                        let x = frame[s] * push;
                        let d = x - last[s];
                        let y = if d.abs() < 1e-2 { (0.5 * (x + last[s])).tanh() } else { (log_cosh(x) - log_cosh(last[s])) / d };
                        last[s] = x;
                        tone[s] = flush(tone[s] + (y * level - tone[s]) * lowpass);
                        frame[s] += (tone[s] - frame[s]) * p[2];
                    }
                }
            }
            State::Lofi { held, phase } => {
                let steps = 2f32.powf(p[0] - 1.0);
                for frame in buffer {
                    *phase += p[1] / rate;
                    if *phase >= 1.0 {
                        *phase = phase.fract();
                        *held = frame.map(|x| (x * steps).round() / steps);
                    }
                    for (x, h) in frame.iter_mut().zip(held.iter()) {
                        *x += (*h - *x) * p[2];
                    }
                }
            }
            State::Delay { line, at, time, tone } => {
                let wanted = (p[0] * c.step * rate).clamp(1.0, (DELAY_FRAMES - 4) as f32);
                if *time == 0.0 {
                    *time = wanted;
                }
                let (lowpass, drift) = (smooth(p[2], rate), 1.0 - (-1.0 / (0.08 * rate)).exp());
                for frame in buffer {
                    // Moving the read point gradually bends pitch like tape, instead of clicking.
                    *time += (wanted - *time) * drift;
                    if (wanted - *time).abs() < 0.01 {
                        *time = wanted;
                    }
                    let back = *time as usize;
                    let t = *time - back as f32;
                    let get = |n: usize| line[at.wrapping_sub(n) & (DELAY_FRAMES - 1)];
                    let (a, b) = (get(back), get(back + 1));
                    for s in 0..2 {
                        let x = a[s] + (b[s] - a[s]) * t;
                        tone[s] = flush(tone[s] + (x - tone[s]) * lowpass);
                    }
                    let mono = 0.5 * (frame[0] + frame[1]);
                    // At full width the first echo is on the left and each repeat changes sides.
                    let w = p[3];
                    let input = [frame[0] + (mono * 1.4 - frame[0]) * w, frame[1] * (1.0 - w)];
                    let turned = [tone[0] + (tone[1] - tone[0]) * w, tone[1] + (tone[0] - tone[1]) * w];
                    line[*at] = std::array::from_fn(|s| input[s] + turned[s] * p[1]);
                    *at = (*at + 1) & (DELAY_FRAMES - 1);
                    *frame = std::array::from_fn(|s| blend(frame[s], tone[s], p[4]));
                }
            }
            State::Reverb(r) => r.process(buffer, p, rate),
            State::Limiter { gain: g } => {
                let (push, ceiling, release) = (gain(p[0]), gain(p[1]), 1.0 - (-1.0 / (p[2] * rate)).exp());
                for frame in buffer {
                    let peak = push * frame[0].abs().max(frame[1].abs());
                    let wanted = if peak > ceiling { ceiling / peak } else { 1.0 };
                    *g = if wanted < *g { wanted } else { *g + (wanted - *g) * release };
                    *frame = frame.map(|x| (x * push * *g).clamp(-ceiling, ceiling));
                }
            }
        }
    }
}

impl Reverb {
    fn process(&mut self, buffer: &mut [Frame], p: &[f32; model::MAX_PARAMS], rate: f32) {
        let frames = |ms: f32| (ms * rate / 1000.0) as usize;
        let lengths = LINES_MS.map(|ms| frames(ms).clamp(1, LINE - 1));
        // Each line fades so that the whole tail falls 60 dB in the decay time.
        let fall = lengths.map(|n| 10f32.powf(-3.0 * n as f32 / (p[0] * rate)));
        let gap = frames(p[1] * 1000.0).min(GAP_FRAMES - 1);
        let (damping, low_cut) = (smooth(p[2], rate), smooth(p[3], rate));
        for frame in buffer {
            let at = self.at;
            self.gap[at & (GAP_FRAMES - 1)] = *frame;
            let mut input = self.gap[at.wrapping_sub(gap) & (GAP_FRAMES - 1)];
            for s in 0..2 {
                self.low[s] = flush(self.low[s] + (input[s] - self.low[s]) * low_cut);
                input[s] -= self.low[s];
                for (line, ms) in self.diffusers[s].iter_mut().zip(DIFFUSERS_MS[s]) {
                    let old = line[at.wrapping_sub(frames(ms).clamp(1, DIFFUSER - 1)) & (DIFFUSER - 1)];
                    let new = flush(input[s] + old * 0.65);
                    line[at & (DIFFUSER - 1)] = new;
                    input[s] = old - new * 0.65;
                }
            }
            let mut heard = [0.0; 8];
            for i in 0..8 {
                let x = self.lines[i][at.wrapping_sub(lengths[i]) & (LINE - 1)];
                self.damp[i] = flush(self.damp[i] + (x - self.damp[i]) * damping);
                heard[i] = self.damp[i];
            }
            // Mixing every line into every other without losing energy is what makes the tail dense.
            let kept: [f32; 8] = std::array::from_fn(|i| heard[i] * fall[i]);
            let shared = kept.iter().sum::<f32>() * 0.25;
            for i in 0..8 {
                self.lines[i][at & (LINE - 1)] = input[i % 2] + kept[i] - shared;
            }
            let wet = [heard[0] + heard[2] - heard[4] - heard[6], heard[1] + heard[3] - heard[5] - heard[7]];
            *frame = std::array::from_fn(|s| blend(frame[s], wet[s] * 0.4, p[4]));
            self.at = at.wrapping_add(1);
        }
    }
}
