//! Audio building blocks with no I/O.
mod effects;
pub mod chop;
pub mod edit;
pub mod loud;
pub mod eq;
pub mod instrument;
pub mod kit;
mod synth;

pub use effects::{Context, EffectUnit};
pub use synth::SynthVoice;

use instrument::Instrument;
use std::f32::consts::FRAC_PI_4;
use std::sync::Arc;

pub type Frame = [f32; 2];

/// Decoded audio held in memory.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub rate: u32,
    pub frames: Vec<Frame>,
}

impl Sample {
    /// Reads between frames with cubic Hermite interpolation; silent outside the sample.
    #[inline]
    pub fn read(&self, position: f64) -> Frame {
        interpolate(position, |k| usize::try_from(k).ok().and_then(|k| self.frames.get(k)).copied().unwrap_or([0.0; 2]))
    }

    /// Like `read`, but the sample repeats without a gap where it starts again.
    #[inline]
    pub fn read_looped(&self, position: f64) -> Frame {
        let n = self.frames.len() as i64;
        if n == 0 {
            return [0.0; 2];
        }
        interpolate(position, |k| self.frames[k.rem_euclid(n) as usize])
    }
}

#[inline]
fn interpolate(position: f64, at: impl Fn(i64) -> Frame) -> Frame {
    let i = position as i64;
    let t = (position - i as f64) as f32;
    if t == 0.0 {
        return at(i);
    }
    let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
    std::array::from_fn(|s| {
        let c1 = 0.5 * (c[s] - a[s]);
        let c2 = a[s] - 2.5 * b[s] + 2.0 * c[s] - 0.5 * d[s];
        let c3 = 0.5 * (d[s] - a[s]) + 1.5 * (b[s] - c[s]);
        ((c3 * t + c2) * t + c1) * t + b[s]
    })
}

/// Finds decoded sounds for playing.
pub trait Sounds {
    /// A sample by its content hash.
    fn sample(&self, hash: &str) -> Option<Arc<Sample>>;
    /// An instrument by its path.
    fn instrument(&self, _path: &str) -> Option<Arc<Instrument>> {
        None
    }
    /// What a plugin saved, by its content hash.
    fn state(&self, _hash: &str) -> Option<Arc<[u8]>> {
        None
    }
}

impl<F: Fn(&str) -> Option<Arc<Sample>>> Sounds for F {
    fn sample(&self, hash: &str) -> Option<Arc<Sample>> {
        self(hash)
    }
}

/// Equal-power pan, unity at centre. `pan` runs from -1 (left) to 1 (right).
pub fn pan_gains(gain: f32, pan: f32) -> Frame {
    let angle = (pan + 1.0) * FRAC_PI_4;
    let k = gain * std::f32::consts::SQRT_2;
    [k * angle.cos(), k * angle.sin()]
}
