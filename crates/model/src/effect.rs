use crate::project::{Id, Project};
use crate::song::{Content, Target};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most settings any effect has.
pub const MAX_PARAMS: usize = EQ_BANDS * EQ_BAND;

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
    /// One made by others, which `Effect::plugin` names.
    Plugin,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<Plugin>,
}

/// A CLAP or VST3 plugin. Its file is not named, because that is somewhere else on every computer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plugin {
    /// Its own id, such as `org.example.reverb`.
    pub id: String,
    pub name: String,
    /// Settings that were changed, by the number that the plugin gives them.
    #[serde(default)]
    pub values: BTreeMap<u32, f64>,
    /// The hash of everything the plugin saved after a change in its own window. `values` changed later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

impl Plugin {
    pub(crate) fn new(id: &str, name: &str) -> Self {
        Self { id: id.into(), name: name.into(), ..Self::default() }
    }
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
/// Settings of each EQ band, in this order: on, type, frequency, gain, Q and slope.
pub const EQ_BAND: usize = 6;
pub const EQ_BANDS: usize = 8;

macro_rules! eq {
    ($($n:literal: $on:literal $kind:literal $hz:literal $q:literal),*) => { &[$(
        choice(concat!("on", $n), concat!("Band ", $n), (0.0, 1.0, $on), &[(0.0, "Off"), (1.0, "On")]),
        choice(concat!("type", $n), concat!("Band ", $n, " type"), (0.0, 5.0, $kind), &[
            (0.0, "Bell"), (1.0, "Low shelf"), (2.0, "High shelf"), (3.0, "Low cut"), (4.0, "High cut"), (5.0, "Notch"),
        ]),
        log(concat!("freq", $n), concat!("Band ", $n, " freq"), (20.0, 20_000.0, $hz), "Hz"),
        knob(concat!("gain", $n), concat!("Band ", $n, " gain"), (-24.0, 24.0, 0.0), "dB"),
        log(concat!("q", $n), concat!("Band ", $n, " Q"), (0.2, 12.0, $q), "Q"),
        choice(concat!("slope", $n), concat!("Band ", $n, " slope"), (1.0, 4.0, 1.0), &[(1.0, "12 dB"), (2.0, "24 dB"), (4.0, "48 dB")]),
    )*] };
}
const EQ: &[Param] = eq![
    1: 1.0 1.0 100.0 0.70710677, 2: 1.0 0.0 800.0 0.9, 3: 1.0 2.0 7000.0 0.70710677, 4: 0.0 0.0 250.0 0.9,
    5: 0.0 0.0 2000.0 0.9, 6: 0.0 0.0 4000.0 0.9, 7: 0.0 0.0 500.0 0.9, 8: 0.0 0.0 12_000.0 0.9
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
    /// The built-in ones.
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
            Self::Plugin => "Plugin",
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
            // Only the plugin itself knows them.
            Self::Plugin => &[],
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
        Self { id, kind, on: true, values, key: None, plugin: None }
    }
    pub fn get(&self, p: &Param) -> f32 {
        self.values.get(p.name).copied().unwrap_or(p.default).clamp(p.min, p.max)
    }
}

/// Rewrites the EQs of a project from format 1, which had three bands with a narrower range each.
/// They sound the same afterwards, automation included.
pub(crate) fn widen_eqs(p: &mut Project) {
    let old = [
        ("low", "gain1", knob("", "", (-18.0, 18.0, 0.0), "")), ("low_freq", "freq1", log("", "", (40.0, 400.0, 100.0), "")),
        ("mid", "gain2", knob("", "", (-18.0, 18.0, 0.0), "")), ("mid_freq", "freq2", log("", "", (200.0, 8000.0, 800.0), "")),
        ("high", "gain3", knob("", "", (-18.0, 18.0, 0.0), "")), ("high_freq", "freq3", log("", "", (2000.0, 16_000.0, 7000.0), "")),
    ];
    for e in p.mixer.effects.iter_mut().chain(p.mixer.tracks.iter_mut().flat_map(|t| &mut t.effects)).filter(|e| e.kind == EffectKind::Eq) {
        let before = std::mem::replace(&mut e.values, Effect::new(e.id, EffectKind::Eq).values);
        for (from, to, range) in &old {
            e.values.insert(to.to_string(), before.get(*from).copied().unwrap_or(range.default).clamp(range.min, range.max));
        }
    }
    for c in &mut p.song.clips {
        let Content::Automation(a) = &mut c.content else { continue };
        let Target::Effect { kind: EffectKind::Eq, name, .. } = &mut a.target else { continue };
        let Some((_, to, range)) = old.iter().find(|o| o.0 == name) else { continue };
        *name = to.to_string();
        // Both ranges are even in the same way, so lines between the points stay where they were.
        for point in &mut a.points {
            let x = point.value;
            let value = if range.log { range.min * (range.max / range.min).powf(x) } else { range.min + x * (range.max - range.min) };
            point.value = a.target.to_position(value);
        }
    }
}
