//! An equalizer with eight bands of any type, and the curve it draws.
use crate::Frame;
use model::{EQ_BAND, EQ_BANDS, MAX_PARAMS};
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

type Memory = [f64; 2];
/// b0, b1, b2, a1 and a2 of a filter.
type Coefficients = [f64; 5];
type Settings = [f32; MAX_PARAMS];

/// Frames worked on at a time.
const BLOCK: usize = 64;
/// Time to fade a band in or out, so that switching it does not click.
const FADE_SECONDS: f32 = 0.005;
const STAGES: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Shape {
    #[default]
    Bell,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
    Notch,
}

/// What a band does, apart from where and how much. Changing it needs a fade.
#[derive(Clone, Copy, Default, PartialEq)]
struct Kind {
    shape: Shape,
    /// Filters in a row; each makes a cut 12 dB per octave steeper.
    stages: usize,
}

#[derive(Clone, Copy)]
struct Band {
    on: bool,
    kind: Kind,
    hz: f32,
    db: f32,
    q: f32,
}

impl Band {
    fn new(p: &Settings, i: usize) -> Self {
        let p = &p[i * EQ_BAND..][..EQ_BAND];
        let shape = match p[1].round() as i32 {
            1 => Shape::LowShelf,
            2 => Shape::HighShelf,
            3 => Shape::LowCut,
            4 => Shape::HighCut,
            5 => Shape::Notch,
            _ => Shape::Bell,
        };
        let cut = matches!(shape, Shape::LowCut | Shape::HighCut);
        let stages = if cut { (p[5].round() as usize).clamp(1, STAGES) } else { 1 };
        Self { on: p[0] > 0.5, kind: Kind { shape, stages }, hz: p[2], db: p[3], q: p[4] }
    }

    fn filters(&self, kind: Kind, rate: f32) -> [Coefficients; STAGES] {
        std::array::from_fn(|i| {
            let mut q = self.q as f64;
            if kind.stages > 1 {
                // Butterworth: the stages have different Q, and together are flat up to the corner.
                // The band's own Q adds a bump there, through the sharpest stage.
                let flat = 0.5 / ((2 * i + 1) as f64 * PI / (4 * kind.stages) as f64).cos();
                q = if i + 1 == kind.stages { flat * q / FRAC_1_SQRT_2 } else { flat };
            }
            filter(kind.shape, self.hz, self.db, q, rate)
        })
    }
}

fn angle(hz: f32, rate: f32) -> f64 {
    TAU * (hz.min(rate * 0.45) / rate) as f64
}

/// Biquad coefficients from Robert Bristow-Johnson's audio EQ cookbook.
fn filter(shape: Shape, hz: f32, db: f32, q: f64, rate: f32) -> Coefficients {
    let a = 10f64.powf(db as f64 / 40.0);
    let (sin, cos) = angle(hz, rate).sin_cos();
    let alpha = sin / (2.0 * q.max(0.01));
    let r = 2.0 * a.sqrt() * alpha;
    let plain = [1.0 + alpha, -2.0 * cos, 1.0 - alpha];
    let (b, a) = match shape {
        Shape::Bell => ([1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a]),
        Shape::LowShelf | Shape::HighShelf => {
            // A high shelf is a low shelf with the frequency axis mirrored.
            let s = if shape == Shape::LowShelf { 1.0 } else { -1.0 };
            let (p, m) = (a + 1.0, a - 1.0);
            (
                [a * (p - s * m * cos + r), s * 2.0 * a * (m - s * p * cos), a * (p - s * m * cos - r)],
                [p + s * m * cos + r, -s * 2.0 * (m + s * p * cos), p + s * m * cos - r],
            )
        }
        Shape::LowCut => ([(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0], plain),
        Shape::HighCut => ([(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0], plain),
        Shape::Notch => ([1.0, -2.0 * cos, 1.0], plain),
    };
    [b[0] / a[0], b[1] / a[0], b[2] / a[0], a[1] / a[0], a[2] / a[0]]
}

/// Lets through only what is around a frequency.
fn window(hz: f32, q: f64, rate: f32) -> Coefficients {
    let (sin, cos) = angle(hz, rate).sin_cos();
    let alpha = sin / (2.0 * q);
    [alpha / (1.0 + alpha), 0.0, -alpha / (1.0 + alpha), -2.0 * cos / (1.0 + alpha), (1.0 - alpha) / (1.0 + alpha)]
}

#[inline]
fn run([b0, b1, b2, a1, a2]: &Coefficients, z: &mut Memory, x: f64) -> f64 {
    let y = b0 * x + z[0];
    // The small offset keeps silence from decaying into very slow tiny numbers.
    z[0] = b1 * x - a1 * y + z[1] + 1e-20;
    z[1] = b2 * x - a2 * y;
    y
}

#[derive(Clone, Copy, Default)]
struct Strip {
    kind: Kind,
    /// How much of the band is heard, from 0 to 1.
    level: f32,
    memory: [[Memory; 2]; STAGES],
}

impl Strip {
    /// Works on a few frames, fading towards `on`. Its kind changes only while it is silent.
    fn process(&mut self, buffer: &mut [Frame], filters: &[Coefficients], on: bool, fade: f32) {
        let goal = if on { 1.0 } else { 0.0 };
        if self.level == 0.0 && !on {
            return;
        }
        for frame in buffer {
            self.level += (goal - self.level).clamp(-fade, fade);
            for (side, x) in frame.iter_mut().enumerate() {
                let y = filters.iter().zip(&mut self.memory).fold(*x as f64, |x, (f, z)| run(f, &mut z[side], x)) as f32;
                *x += (y - *x) * self.level;
            }
        }
    }
}

#[derive(Default)]
pub struct Eq {
    strips: [Strip; EQ_BANDS],
    started: bool,
    /// Plays one band's part of the sound on its own.
    solo: Strip,
    soloed: usize,
}

impl Eq {
    pub fn process(&mut self, buffer: &mut [Frame], p: &Settings, rate: f32, listen: Option<usize>) {
        let fade = 1.0 / (FADE_SECONDS * rate);
        let bands: [Band; EQ_BANDS] = std::array::from_fn(|i| Band::new(p, i));
        if !std::mem::replace(&mut self.started, true) {
            for (s, b) in self.strips.iter_mut().zip(&bands) {
                (s.kind, s.level) = (b.kind, if b.on { 1.0 } else { 0.0 });
            }
        }
        let listen = listen.filter(|&i| i < EQ_BANDS);
        for chunk in buffer.chunks_mut(BLOCK) {
            let mut before = [[0.0; 2]; BLOCK];
            before[..chunk.len()].copy_from_slice(chunk);
            for (s, b) in self.strips.iter_mut().zip(&bands) {
                if s.level == 0.0 {
                    if !b.on {
                        continue;
                    }
                    if s.kind != b.kind {
                        *s = Strip { kind: b.kind, ..Strip::default() };
                    }
                }
                let filters = b.filters(s.kind, rate);
                s.process(chunk, &filters[..s.kind.stages.max(1)], b.on && s.kind == b.kind, fade);
            }
            self.play_solo(chunk, &before, &bands, rate, listen, fade);
        }
    }

    fn play_solo(&mut self, chunk: &mut [Frame], before: &[Frame; BLOCK], bands: &[Band; EQ_BANDS], rate: f32, listen: Option<usize>, fade: f32) {
        if self.solo.level == 0.0 {
            let Some(i) = listen else { return };
            (self.soloed, self.solo) = (i, Strip { kind: bands[i].kind, ..Strip::default() });
        }
        let b = &bands[self.soloed];
        // The part that the band changes: around it for a bell, and beyond it for the others. It is
        // taken from the untouched sound, so what a cut removes can be heard too.
        let filters = match self.solo.kind.shape {
            Shape::Bell | Shape::Notch => [window(b.hz, b.q.max(1.0) as f64, rate); 2],
            Shape::LowShelf | Shape::LowCut => [filter(Shape::HighCut, b.hz, 0.0, FRAC_1_SQRT_2, rate); 2],
            Shape::HighShelf | Shape::HighCut => [filter(Shape::LowCut, b.hz, 0.0, FRAC_1_SQRT_2, rate); 2],
        };
        let mut part = *before;
        let heard = listen == Some(self.soloed) && b.kind == self.solo.kind;
        for (x, part) in chunk.iter_mut().zip(&mut part) {
            self.solo.level += (if heard { 1.0 } else { 0.0 } - self.solo.level).clamp(-fade, fade);
            for (side, (x, part)) in x.iter_mut().zip(part).enumerate() {
                let y = filters.iter().zip(&mut self.solo.memory).fold(*part as f64, |x, (f, z)| run(f, &mut z[side], x)) as f32;
                *x += (y - *x) * self.solo.level;
            }
        }
    }
}

/// How much each frequency is changed, in dB: by all bands together, and by each one that is on.
pub fn response(p: &Settings, rate: f32, frequencies: &[f32]) -> (Vec<f32>, Vec<Option<Vec<f32>>>) {
    let change = |[b0, b1, b2, a1, a2]: &Coefficients, hz: f32| {
        let w = angle(hz, rate);
        let size = |c: [f64; 3]| {
            let (re, im) = (c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos(), c[1] * w.sin() + c[2] * (2.0 * w).sin());
            re * re + im * im
        };
        10.0 * (size([*b0, *b1, *b2]).max(1e-30) / size([1.0, *a1, *a2]).max(1e-30)).log10()
    };
    let bands: Vec<Option<Vec<f32>>> = (0..EQ_BANDS).map(|i| {
        let b = Band::new(p, i);
        let filters = b.filters(b.kind, rate);
        let at = |&hz: &f32| filters[..b.kind.stages].iter().map(|f| change(f, hz)).sum::<f64>().max(-120.0) as f32;
        b.on.then(|| frequencies.iter().map(at).collect())
    }).collect();
    let total = (0..frequencies.len()).map(|i| bands.iter().flatten().map(|b| b[i]).sum()).collect();
    (total, bands)
}
