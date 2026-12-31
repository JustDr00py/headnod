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

/// Every setting that is a number, named as in `Synth`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SynthSetting {
    Detune,
    Sub,
    Noise,
    Cutoff,
    Resonance,
    Sweep,
    SweepDecay,
    Attack,
    Decay,
    Sustain,
    Release,
}

impl SynthSetting {
    pub const ALL: [Self; 11] = [
        Self::Detune, Self::Sub, Self::Noise, Self::Cutoff, Self::Resonance, Self::Sweep, Self::SweepDecay,
        Self::Attack, Self::Decay, Self::Sustain, Self::Release,
    ];

    /// Lowest value, highest value, and whether equal ratios are equally far apart.
    pub fn limits(self) -> (f32, f32, bool) {
        match self {
            Self::Detune => (0.0, 50.0, false),
            Self::Sub | Self::Noise | Self::Resonance | Self::Sustain => (0.0, 1.0, false),
            Self::Cutoff => (40.0, 18_000.0, true),
            Self::Sweep => (0.0, 6.0, false),
            Self::SweepDecay | Self::Decay => (0.005, 4.0, true),
            Self::Attack => (0.001, 4.0, true),
            Self::Release => (0.005, 6.0, true),
        }
    }
}

impl Synth {
    fn setting(&mut self, s: SynthSetting) -> &mut f32 {
        match s {
            SynthSetting::Detune => &mut self.detune,
            SynthSetting::Sub => &mut self.sub,
            SynthSetting::Noise => &mut self.noise,
            SynthSetting::Cutoff => &mut self.cutoff,
            SynthSetting::Resonance => &mut self.resonance,
            SynthSetting::Sweep => &mut self.sweep,
            SynthSetting::SweepDecay => &mut self.sweep_decay,
            SynthSetting::Attack => &mut self.attack,
            SynthSetting::Decay => &mut self.decay,
            SynthSetting::Sustain => &mut self.sustain,
            SynthSetting::Release => &mut self.release,
        }
    }
    pub fn get(mut self, s: SynthSetting) -> f32 {
        *self.setting(s)
    }
    pub fn set(&mut self, s: SynthSetting, value: f32) {
        *self.setting(s) = value;
    }

    pub(crate) fn check(&self) -> Result<(), EditError> {
        for s in SynthSetting::ALL {
            let (min, max, _) = s.limits();
            crate::command::check(self.get(s), min, max, "synth setting")?;
        }
        Ok(())
    }
}
