use crate::project::Id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most settings any effect has.
pub const MAX_PARAMS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectKind {
    Eq,
    Filter,
    Compressor,
    Drive,
    Lofi,
    Delay,
    Reverb,
    Limiter,
}

/// One effect in a track's chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: Id,
    pub kind: EffectKind,
    pub on: bool,
    /// Settings by name. Any that are absent have their default value.
    #[serde(default)]
    pub values: BTreeMap<String, f32>,
    /// Compressor only: the track whose level is followed, instead of its own.
    #[serde(default)]
    pub key: Option<Id>,
}

/// Describes a setting to both the engine and the interface.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Param {
    pub name: &'static str,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    /// Whether equal ratios are equally far apart on a knob.
    pub log: bool,
    pub default: f32,
    pub unit: &'static str,
    /// Named values to choose from, for settings that are not a knob.
    pub options: &'static [(f32, &'static str)],
}

const fn knob(name: &'static str, label: &'static str, (min, max, default): (f32, f32, f32), unit: &'static str) -> Param {
    Param { name, label, min, max, log: false, default, unit, options: &[] }
}
const fn log(name: &'static str, label: &'static str, range: (f32, f32, f32), unit: &'static str) -> Param {
    Param { log: true, ..knob(name, label, range, unit) }
}
const fn choice(name: &'static str, label: &'static str, range: (f32, f32, f32), options: &'static [(f32, &'static str)]) -> Param {
    Param { options, ..knob(name, label, range, "") }
}
const fn mix(default: f32) -> Param {
    knob("mix", "Mix", (0.0, 1.0, default), "percent")
}

// The engine reads settings by their place in these lists.
const EQ: &[Param] = &[
    knob("low", "Low", (-18.0, 18.0, 0.0), "dB"), log("low_freq", "Low at", (40.0, 400.0, 100.0), "Hz"),
    knob("mid", "Mid", (-18.0, 18.0, 0.0), "dB"), log("mid_freq", "Mid at", (200.0, 8000.0, 800.0), "Hz"),
    knob("high", "High", (-18.0, 18.0, 0.0), "dB"), log("high_freq", "High at", (2000.0, 16000.0, 7000.0), "Hz"),
];
const FILTER: &[Param] = &[
    choice("type", "Keep", (0.0, 1.0, 0.0), &[(0.0, "Lows"), (1.0, "Highs")]),
    log("cutoff", "Cutoff", (30.0, 18000.0, 1200.0), "Hz"), knob("resonance", "Reso", (0.0, 1.0, 0.1), "percent"),
];
const COMPRESSOR: &[Param] = &[
    knob("threshold", "Thresh", (-60.0, 0.0, -18.0), "dB"), log("ratio", "Ratio", (1.0, 20.0, 4.0), "ratio"),
    log("attack", "Attack", (0.0001, 0.2, 0.01), "s"), log("release", "Release", (0.01, 2.0, 0.12), "s"),
    knob("gain", "Gain", (0.0, 24.0, 0.0), "dB"), mix(1.0),
];
const DRIVE: &[Param] =
    &[knob("amount", "Drive", (0.0, 36.0, 9.0), "dB"), log("tone", "Tone", (800.0, 18000.0, 9000.0), "Hz"), mix(1.0)];
const LOFI: &[Param] =
    &[knob("bits", "Bits", (4.0, 16.0, 12.0), "bits"), log("rate", "Rate", (3000.0, 48000.0, 26000.0), "Hz"), mix(1.0)];
const DELAY: &[Param] = &[
    choice("time", "Time", (1.0, 16.0, 3.0), &[
        (1.0, "1/16"), (2.0, "1/8"), (3.0, "1/8 dotted"), (4.0, "1/4"), (6.0, "1/4 dotted"), (8.0, "1/2"), (16.0, "1 bar"),
    ]),
    knob("feedback", "Repeats", (0.0, 0.95, 0.35), "percent"), log("tone", "Tone", (500.0, 18000.0, 4000.0), "Hz"),
    knob("width", "Width", (0.0, 1.0, 0.5), "percent"), mix(0.2),
];
const REVERB: &[Param] = &[
    log("decay", "Decay", (0.2, 8.0, 1.4), "s"), knob("predelay", "Gap", (0.0, 0.1, 0.01), "s"),
    log("tone", "Tone", (800.0, 16000.0, 5000.0), "Hz"), log("low_cut", "Low cut", (20.0, 800.0, 200.0), "Hz"), mix(0.2),
];
const LIMITER: &[Param] = &[
    knob("gain", "Gain", (0.0, 24.0, 0.0), "dB"), knob("ceiling", "Ceiling", (-12.0, 0.0, -0.5), "dB"),
    log("release", "Release", (0.01, 1.0, 0.1), "s"),
];

impl EffectKind {
    pub const ALL: [Self; 8] =
        [Self::Eq, Self::Filter, Self::Compressor, Self::Drive, Self::Lofi, Self::Delay, Self::Reverb, Self::Limiter];

    pub fn label(self) -> &'static str {
        match self {
            Self::Eq => "EQ",
            Self::Filter => "Filter",
            Self::Compressor => "Compressor",
            Self::Drive => "Drive",
            Self::Lofi => "Lo-fi",
            Self::Delay => "Delay",
            Self::Reverb => "Reverb",
            Self::Limiter => "Limiter",
        }
    }
    pub fn params(self) -> &'static [Param] {
        match self {
            Self::Eq => EQ,
            Self::Filter => FILTER,
            Self::Compressor => COMPRESSOR,
            Self::Drive => DRIVE,
            Self::Lofi => LOFI,
            Self::Delay => DELAY,
            Self::Reverb => REVERB,
            Self::Limiter => LIMITER,
        }
    }
    pub fn param(self, name: &str) -> Option<&'static Param> {
        self.params().iter().find(|p| p.name == name)
    }
}

impl Effect {
    pub(crate) fn new(id: Id, kind: EffectKind) -> Self {
        // Defaults are written out, so changing one later cannot change old projects.
        let values = kind.params().iter().map(|p| (p.name.into(), p.default)).collect();
        Self { id, kind, on: true, values, key: None }
    }
    pub fn get(&self, p: &Param) -> f32 {
        self.values.get(p.name).copied().unwrap_or(p.default).clamp(p.min, p.max)
    }
}
