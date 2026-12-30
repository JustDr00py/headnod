//! Audio building blocks with no I/O.
pub mod kit;
mod synth;

pub use synth::SynthVoice;

use std::f32::consts::FRAC_PI_4;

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
        let i = position as usize;
        let t = (position - i as f64) as f32;
        let at = |k: usize| self.frames.get(k).copied().unwrap_or([0.0; 2]);
        if t == 0.0 {
            return at(i);
        }
        let (a, b, c, d) = (if i == 0 { [0.0; 2] } else { at(i - 1) }, at(i), at(i + 1), at(i + 2));
        std::array::from_fn(|s| {
            let c1 = 0.5 * (c[s] - a[s]);
            let c2 = a[s] - 2.5 * b[s] + 2.0 * c[s] - 0.5 * d[s];
            let c3 = 0.5 * (d[s] - a[s]) + 1.5 * (b[s] - c[s]);
            ((c3 * t + c2) * t + c1) * t + b[s]
        })
    }
}

/// Equal-power pan, unity at centre. `pan` runs from -1 (left) to 1 (right).
pub fn pan_gains(gain: f32, pan: f32) -> Frame {
    let angle = (pan + 1.0) * FRAC_PI_4;
    let k = gain * std::f32::consts::SQRT_2;
    [k * angle.cos(), k * angle.sin()]
}
