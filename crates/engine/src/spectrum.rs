//! Shows what goes through an EQ. The audio thread only copies sound out; the rest happens when asked.
use crate::plan::BLOCK;
use dsp::Frame;
use model::Id;
use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;
use std::f32::consts::TAU;

/// Sound that one picture is made from. Longer separates low notes better, but follows more slowly.
const WINDOW: usize = 8192;
const POINTS: usize = 200;
/// Nothing below this is shown.
const FLOOR: f32 = -120.0;

/// An EQ to look into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Watch {
    pub effect: Id,
    /// A band to hear on its own.
    pub band: Option<usize>,
    /// Another track to show with it.
    pub other: Option<Id>,
}

/// Levels in dB at each of `points`.
#[derive(Clone, Debug, Serialize)]
pub struct Spectra {
    pub before: Vec<f32>,
    pub after: Vec<f32>,
    pub other: Vec<f32>,
}

/// The frequencies that spectra and curves are worked out at, from 20 Hz to 20 kHz.
pub fn points() -> Vec<f32> {
    (0..POINTS).map(|i| 20.0 * 1000f32.powf(i as f32 / (POINTS - 1) as f32)).collect()
}

/// The audio thread's side.
pub(crate) struct Tap {
    pub watch: Option<Watch>,
    frames: Vec<[f32; 3]>,
    out: Producer<[f32; 3]>,
}

impl Tap {
    pub fn other(&self) -> Option<Id> {
        self.watch.and_then(|w| w.other)
    }
    pub fn keep(&mut self, place: usize, sound: &[Frame]) {
        for (f, x) in self.frames.iter_mut().zip(sound) {
            f[place] = (x[0] + x[1]) * 0.5;
        }
    }
    pub fn send(&mut self, frames: usize) {
        if self.watch.is_none() {
            return;
        }
        for f in &mut self.frames[..frames] {
            // Nobody may be reading, so a full queue is fine.
            let _ = self.out.push(std::mem::take(f));
        }
    }
}

pub(crate) struct Analyzer {
    sound: Consumer<[f32; 3]>,
    /// The last moments, as a ring that `at` points into.
    recent: Vec<[f32; 3]>,
    at: usize,
    rate: f32,
}

pub(crate) fn new(rate: u32) -> (Tap, Analyzer) {
    let (out, sound) = RingBuffer::new(1 << 15);
    (Tap { watch: None, frames: vec![[0.0; 3]; BLOCK], out }, Analyzer { sound, recent: vec![[0.0; 3]; WINDOW], at: 0, rate: rate as f32 })
}

impl Analyzer {
    pub fn clear(&mut self) {
        while self.sound.pop().is_ok() {}
        self.recent.fill([0.0; 3]);
    }

    pub fn read(&mut self) -> Spectra {
        while let Ok(f) = self.sound.pop() {
            self.recent[self.at] = f;
            self.at = (self.at + 1) % WINDOW;
        }
        let [before, after, other] = std::array::from_fn(|place| {
            let sound = (0..WINDOW).map(|i| self.recent[(self.at + i) % WINDOW][place]);
            levels(sound, self.rate)
        });
        Spectra { before, after, other }
    }
}

/// The level at each point, where a sine wave at full volume is 0 dB.
fn levels(sound: impl Iterator<Item = f32>, rate: f32) -> Vec<f32> {
    // A Hann window, which halves the total.
    let mut x: Vec<[f32; 2]> = sound.enumerate().map(|(i, s)| [s * (0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos()), 0.0]).collect();
    if x.iter().all(|x| x[0] == 0.0) {
        return vec![FLOOR; POINTS];
    }
    transform(&mut x);
    let size: Vec<f32> = x[..=WINDOW / 2].iter().map(|c| c[0].hypot(c[1]) * 4.0 / WINDOW as f32).collect();
    let last = size.len() - 1;
    let half = 1000f32.powf(0.5 / (POINTS - 1) as f32);
    points().iter().map(|hz| {
        let bin = |hz: f32| (hz * WINDOW as f32 / rate).min(last as f32);
        let (from, to) = (bin(hz / half), bin(hz * half));
        let level = if to - from < 1.0 {
            let (b, i) = (bin(*hz), (bin(*hz) as usize).min(last - 1));
            size[i] + (size[i + 1] - size[i]) * (b - i as f32)
        } else {
            // High up, a point stands for many bins, and shows the loudest.
            size[from.ceil() as usize..=to as usize].iter().fold(0.0f32, |m, x| m.max(*x))
        };
        (20.0 * level.max(1e-9).log10()).max(FLOOR)
    }).collect()
}

/// A fast Fourier transform, in place. The length must be a power of two.
fn transform(x: &mut [[f32; 2]]) {
    let n = x.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            x.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= n {
        let turns: Vec<[f32; 2]> = (0..size / 2).map(|k| (-TAU * k as f32 / size as f32).sin_cos()).map(|(s, c)| [c, s]).collect();
        for group in x.chunks_mut(size) {
            let (low, high) = group.split_at_mut(size / 2);
            for ((a, b), t) in low.iter_mut().zip(high).zip(&turns) {
                let turned = [b[0] * t[0] - b[1] * t[1], b[0] * t[1] + b[1] * t[0]];
                *b = [a[0] - turned[0], a[1] - turned[1]];
                *a = [a[0] + turned[0], a[1] + turned[1]];
            }
        }
        size *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_shows_at_its_pitch_and_level() {
        for hz in [55.0, 440.0, 9000.0] {
            let sine = (0..WINDOW).map(|i| 0.5 * (TAU * hz * i as f32 / 48_000.0).sin());
            let l = levels(sine, 48_000.0);
            let top = (0..POINTS).max_by(|a, b| l[*a].total_cmp(&l[*b])).unwrap();
            assert!((points()[top] / hz).ln().abs() < 0.06, "{hz} shows at {}", points()[top]);
            assert!((l[top] + 6.0).abs() < 1.6, "{hz} shows {} dB", l[top]);
            let far = points().iter().zip(&l).filter(|(p, _)| (**p / hz).ln().abs() > 1.0).fold(FLOOR, |m, (_, l)| m.max(*l));
            assert!(far < -60.0, "{hz} leaks {far} dB");
        }
        assert!(levels((0..WINDOW).map(|_| 0.0), 48_000.0).iter().all(|l| *l == FLOOR));
    }
}
