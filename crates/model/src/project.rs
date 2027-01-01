use crate::command::{EditError, check};
use crate::{Effect, Plugin, Song, Synth, Target};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FORMAT_VERSION: u32 = 5;
/// Ticks per quarter note.
pub const PPQ: u32 = 960;
/// Ticks per sequencer step (a 16th note).
pub const STEP: u32 = PPQ / 4;
/// The pitch at which a sample plays at its recorded speed.
pub const ROOT_PITCH: u8 = 60;
pub const MAX_STEPS: u32 = 1024;

/// Unique within a project; shared by channels, patterns and mixer tracks.
pub type Id = u64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub format_version: u32,
    pub name: String,
    pub tempo: f64,
    /// 0 is straight; 1 delays every second step by half a step.
    pub swing: f32,
    pub channels: Vec<Channel>,
    pub patterns: Vec<Pattern>,
    #[serde(default)]
    pub song: Song,
    pub mixer: Mixer,
    /// Knobs of a MIDI controller that move controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub knobs: Vec<Link>,
    pub next_id: Id,
}

/// A knob, fader or wheel of a MIDI controller, by its MIDI channel from 0 to 15 and its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MidiKnob {
    pub channel: u8,
    pub number: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub knob: MidiKnob,
    pub target: Target,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub id: Id,
    pub name: String,
    pub sample: Option<SampleRef>,
    #[serde(default)]
    pub shape: Shape,
    /// More samples that play along with `sample` on every note.
    #[serde(default)]
    pub layers: Vec<Layer>,
    /// Plays instead of the sample when present.
    #[serde(default)]
    pub synth: Option<Synth>,
    /// Plays instead of the sample and synth when present.
    #[serde(default)]
    pub instrument: Option<Instrument>,
    /// Plays instead of everything else when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<Plugin>,
    /// Plays a synthesizer outside the computer instead of everything else when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<External>,
    pub gain: f32,
    pub pan: f32,
    pub muted: bool,
    /// Used in place of the project's, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swing: Option<f32>,
    /// Holds audio for clips in the song, so it is not offered in patterns.
    #[serde(default)]
    pub timeline: bool,
    /// Channels of one group stop each other, as the pieces of a chopped loop do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<Id>,
    /// Mixer track this channel plays through. `None` goes straight to master.
    pub track: Option<Id>,
}

/// Most pieces a loop is chopped into.
pub const MAX_PIECES: usize = 32;

/// Where the pieces of a loop go in a pattern so that it plays as before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub pattern: Id,
    /// Ticks that the whole loop lasts.
    pub length: u32,
    /// Where each piece starts.
    pub starts: Vec<u32>,
}

/// A sampled instrument. It can be far bigger than a project, so it stays where it is on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instrument {
    pub path: String,
    pub name: String,
    /// The key that steps play.
    pub key: u8,
}

/// A synthesizer that is connected to the computer and plays what it gets as MIDI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct External {
    /// What the system calls its MIDI connection.
    pub port: String,
    /// The MIDI channel that it listens to, from 0 to 15.
    pub channel: u8,
    /// The sound to choose on it, from 0 to 127, or `None` to leave that to its own buttons.
    #[serde(default)]
    pub preset: Option<u8>,
}

/// Most samples one channel plays at once, including its own.
pub const MAX_LAYERS: usize = 6;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub sample: SampleRef,
    pub shape: Shape,
}

/// How one of a channel's samples plays.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub gain: f32,
    /// Semitones.
    pub tune: f32,
    /// Seconds after the note. Negative skips the start of the sample instead.
    pub delay: f32,
    pub muted: bool,
}

impl Default for Shape {
    fn default() -> Self {
        Self { gain: 1.0, tune: 0.0, delay: 0.0, muted: false }
    }
}

impl Shape {
    pub(crate) fn check(&self) -> Result<Self, EditError> {
        check(self.gain, 0.0, 2.0, "gain")?;
        check(self.tune, -24.0, 24.0, "tuning")?;
        check(self.delay, -0.1, 0.1, "start")?;
        Ok(*self)
    }
}

impl External {
    pub(crate) fn check(&self) -> Result<(), EditError> {
        let known = !self.port.is_empty() && self.port.len() <= 200;
        if known && self.channel < 16 && self.preset.is_none_or(|p| p < 128) { Ok(()) } else { Err(EditError::Range("synthesizer")) }
    }
}

impl Channel {
    /// The pitch that a step plays.
    pub fn step_pitch(&self) -> u8 {
        self.instrument.as_ref().map_or(ROOT_PITCH, |i| i.key)
    }

    /// Every sample it plays, its own first.
    pub fn samples(&self) -> impl Iterator<Item = (&SampleRef, &Shape)> {
        self.sample.iter().map(|s| (s, &self.shape)).chain(self.layers.iter().map(|l| (&l.sample, &l.shape)))
    }
}

/// How a sound was changed. Times are in seconds of the original.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub from: f64,
    /// `None` for its end.
    pub to: Option<f64>,
    pub reverse: bool,
    /// How much longer it gets, without changing its pitch.
    pub length: f64,
    /// Semitones that it is tuned by, without changing its length.
    pub tune: f32,
    /// Whether to stretch all of it alike, for voices and chords. Otherwise its hits stay crisp.
    pub smooth: bool,
    /// Seconds of the result.
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Edit {
    pub fn check(&self) -> Result<(), EditError> {
        // Comparisons with NaN are false.
        let to = self.to.unwrap_or(f64::MAX);
        let fine = self.from >= 0.0 && to >= self.from + 0.005 && (0.25..=4.0).contains(&self.length) && (-24.0..=24.0).contains(&self.tune);
        let fades = [self.fade_in, self.fade_out].iter().all(|f| (0.0..=600.0).contains(f));
        if fine && fades { Ok(()) } else { Err(EditError::Range("edit")) }
    }
}

impl Default for Edit {
    fn default() -> Self {
        Self { from: 0.0, to: None, reverse: false, length: 1.0, tune: 0.0, smooth: false, fade_in: 0.0, fade_out: 0.0 }
    }
}

/// Points at audio by content hash, so moving a source file never breaks a project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SampleRef {
    pub hash: String,
    pub name: String,
    /// How it was made from another sound, so that it can be changed again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Box<Made>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Made {
    /// The hash of the original.
    pub from: String,
    pub edit: Edit,
    /// Ticks that it lasts at any tempo. Its length is worked out again when the tempo changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticks: Option<f64>,
}

impl SampleRef {
    /// The hashes of all audio that it needs: what is heard, and what that was made from.
    pub fn files(&self) -> impl Iterator<Item = &String> {
        [&self.hash].into_iter().chain(self.made.iter().map(|m| &m.from))
    }

    pub(crate) fn check(&self) -> Result<(), EditError> {
        let Some(m) = &self.made else { return Ok(()) };
        if m.ticks.is_some_and(|t| !(1.0..=1e9).contains(&t)) {
            return Err(EditError::Range("length"));
        }
        m.edit.check()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub id: Id,
    pub name: String,
    pub steps: u32,
    /// Notes per channel, sorted by start then pitch.
    pub notes: BTreeMap<Id, Vec<Note>>,
}

/// Sequencer steps and piano-roll notes are the same thing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub start: u32,
    pub length: u32,
    pub pitch: u8,
    pub velocity: f32,
    /// Ticks that it plays after where it is written, or before if negative.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub nudge: i32,
    /// How many hits its length is divided into.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub roll: u8,
}

/// Most ticks that a note is moved by, which is half a step.
pub const MAX_NUDGE: i32 = STEP as i32 / 2;
pub const MAX_ROLL: u8 = 8;

fn is_zero(x: &i32) -> bool {
    *x == 0
}
fn one() -> u8 {
    1
}
fn is_one(x: &u8) -> bool {
    *x == 1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mixer {
    pub master_gain: f32,
    pub tracks: Vec<Track>,
    /// Applied to the whole mix, before the master volume.
    #[serde(default)]
    pub effects: Vec<Effect>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    pub name: String,
    pub gain: f32,
    pub pan: f32,
    pub muted: bool,
    pub solo: bool,
    /// Applied in order, before the track's volume and pan.
    #[serde(default)]
    pub effects: Vec<Effect>,
    /// Holds effects that other tracks feed, instead of a sound of its own.
    #[serde(default)]
    pub shared: bool,
    /// How much of this track goes to each shared one, after its volume and pan. Never zero.
    #[serde(default)]
    pub sends: BTreeMap<Id, f32>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            name: "Untitled".into(),
            tempo: 120.0,
            swing: 0.0,
            channels: vec![],
            patterns: vec![Pattern { id: 1, name: "Pattern 1".into(), steps: 16, notes: BTreeMap::new() }],
            song: Song::default(),
            mixer: Mixer { master_gain: 0.8, tracks: vec![], effects: vec![] },
            knobs: vec![],
            next_id: 2,
        }
    }
}

impl Project {
    /// Brings a project that an older version saved up to date.
    pub fn upgrade(&mut self) {
        if self.format_version < 2 {
            crate::effect::widen_eqs(self);
        }
        self.format_version = FORMAT_VERSION;
    }
    pub fn channel(&self, id: Id) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }
    pub fn track(&self, id: Id) -> Option<&Track> {
        self.mixer.tracks.iter().find(|t| t.id == id)
    }
    /// Every effect chain, master first.
    pub fn chains(&self) -> impl Iterator<Item = &Vec<Effect>> {
        std::iter::once(&self.mixer.effects).chain(self.mixer.tracks.iter().map(|t| &t.effects))
    }
    pub(crate) fn chains_mut(&mut self) -> impl Iterator<Item = &mut Vec<Effect>> {
        std::iter::once(&mut self.mixer.effects).chain(self.mixer.tracks.iter_mut().map(|t| &mut t.effects))
    }
    pub fn effect(&self, id: Id) -> Option<&Effect> {
        self.chains().flatten().find(|e| e.id == id)
    }
    /// Every plugin, with the channel or effect that it belongs to.
    pub fn plugins(&self) -> impl Iterator<Item = (Id, &Plugin)> {
        let effects = self.chains().flatten().filter_map(|e| Some((e.id, e.plugin.as_ref()?)));
        self.channels.iter().filter_map(|c| Some((c.id, c.plugin.as_ref()?))).chain(effects)
    }
    pub fn plugin(&self, owner: Id) -> Option<&Plugin> {
        self.plugins().find(|(id, _)| *id == owner).map(|(_, p)| p)
    }
    pub fn pattern(&self, id: Id) -> Option<&Pattern> {
        self.patterns.iter().find(|p| p.id == id)
    }
}
