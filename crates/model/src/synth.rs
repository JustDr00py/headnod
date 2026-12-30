use crate::EditError;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Wave {
    Sine,
    Triangle,
    Saw,
    Square,
}

/// Settings of the built-in subtractive synth. Times are in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Synth {
    pub wave: Wave,
    /// Spread between the two oscillators, in cents.
    pub detune: f32,
    /// Level of a sine one octave down.
    pub sub: f32,
    pub noise: f32,
    /// Hz.
    pub cutoff: f32,
    pub resonance: f32,
    /// How far each note opens the filter, in octaves.
    pub sweep: f32,
    pub sweep_decay: f32,
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

impl Default for Synth {
    fn default() -> Self {
        Self {
            wave: Wave::Saw, detune: 8.0, sub: 0.3, noise: 0.0, cutoff: 1200.0, resonance: 0.2, sweep: 1.5,
            sweep_decay: 0.25, attack: 0.005, decay: 0.3, sustain: 0.6, release: 0.2,
        }
    }
}

impl Synth {
    pub(crate) fn check(&self) -> Result<(), EditError> {
        let limits = [
            (self.detune, 0.0, 50.0, "detune"), (self.sub, 0.0, 1.0, "sub"), (self.noise, 0.0, 1.0, "noise"),
            (self.cutoff, 40.0, 18_000.0, "cutoff"), (self.resonance, 0.0, 1.0, "resonance"),
            (self.sweep, 0.0, 6.0, "sweep"), (self.sweep_decay, 0.005, 4.0, "sweep decay"),
            (self.attack, 0.001, 4.0, "attack"), (self.decay, 0.005, 4.0, "decay"),
            (self.sustain, 0.0, 1.0, "sustain"), (self.release, 0.005, 6.0, "release"),
        ];
        for (value, min, max, name) in limits {
            crate::command::check(value, min, max, name)?;
        }
        Ok(())
    }
}
