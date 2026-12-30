use crate::project::*;
use crate::synth::Synth;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Every edit to a project. Serializable, so the same type serves the UI and the autosave journal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Command {
    SetProjectName { name: String },
    SetTempo { bpm: f64 },
    SetSwing { amount: f32 },
    SetMasterGain { gain: f32 },
    /// Also creates a mixer track for the channel and routes to it.
    AddChannel { name: String, sample: Option<SampleRef> },
    /// Adds a synth channel, with its own mixer track.
    AddSynth { name: String, synth: Synth },
    SetSynth { channel: Id, synth: Synth },
    /// Also removes its mixer track if nothing else uses it.
    RemoveChannel { channel: Id },
    RenameChannel { channel: Id, name: String },
    SetChannelSample { channel: Id, sample: Option<SampleRef> },
    SetChannelGain { channel: Id, gain: f32 },
    SetChannelPan { channel: Id, pan: f32 },
    SetChannelMuted { channel: Id, muted: bool },
    RouteChannel { channel: Id, track: Option<Id> },
    SetTrackGain { track: Id, gain: f32 },
    SetTrackPan { track: Id, pan: f32 },
    SetTrackMuted { track: Id, muted: bool },
    SetTrackSolo { track: Id, solo: bool },
    AddPattern { name: String },
    /// Copies a pattern so it can be changed without affecting the original.
    DuplicatePattern { pattern: Id },
    RemovePattern { pattern: Id },
    SetPatternSteps { pattern: Id, steps: u32 },
    /// Sets one sequencer step, or clears it when `velocity` is `None`.
    SetStep { pattern: Id, channel: Id, step: u32, velocity: Option<f32> },
    /// Replaces all of a channel's notes in a pattern.
    SetNotes { pattern: Id, channel: Id, notes: Vec<Note> },
}

#[derive(Debug, Error, PartialEq)]
pub enum EditError {
    #[error("{0} {1} does not exist")]
    Missing(&'static str, Id),
    #[error("{0} is out of range")]
    Range(&'static str),
    #[error("a project needs at least one pattern")]
    LastPattern,
}

pub(crate) fn check(value: f32, min: f32, max: f32, what: &'static str) -> Result<f32, EditError> {
    // NaN fails `contains`, so it can never reach the audio engine.
    if (min..=max).contains(&value) { Ok(value) } else { Err(EditError::Range(what)) }
}

impl Project {
    fn channel_mut(&mut self, id: Id) -> Result<&mut Channel, EditError> {
        self.channels.iter_mut().find(|c| c.id == id).ok_or(EditError::Missing("channel", id))
    }
    fn track_mut(&mut self, id: Id) -> Result<&mut Track, EditError> {
        self.mixer.tracks.iter_mut().find(|t| t.id == id).ok_or(EditError::Missing("track", id))
    }
    fn pattern_mut(&mut self, id: Id) -> Result<&mut Pattern, EditError> {
        self.patterns.iter_mut().find(|p| p.id == id).ok_or(EditError::Missing("pattern", id))
    }
    fn new_id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id - 1
    }

    fn add_channel(&mut self, name: &str, sample: Option<SampleRef>, synth: Option<Synth>) {
        let (id, track) = (self.new_id(), self.new_id());
        self.mixer.tracks.push(Track { id: track, name: name.into(), gain: 1.0, pan: 0.0, muted: false, solo: false });
        self.channels.push(Channel {
            id, name: name.into(), sample, synth, gain: 0.8, pan: 0.0, muted: false, track: Some(track),
        });
    }

    /// Applies one edit. On error the project is unchanged.
    pub fn apply(&mut self, command: &Command) -> Result<(), EditError> {
        use Command::*;
        match command {
            SetProjectName { name } => self.name = name.clone(),
            SetTempo { bpm } => {
                if !(20.0..=400.0).contains(bpm) {
                    return Err(EditError::Range("tempo"));
                }
                self.tempo = *bpm;
            }
            SetSwing { amount } => self.swing = check(*amount, 0.0, 1.0, "swing")?,
            SetMasterGain { gain } => self.mixer.master_gain = check(*gain, 0.0, 2.0, "gain")?,
            AddChannel { name, sample } => self.add_channel(name, sample.clone(), None),
            AddSynth { name, synth } => {
                synth.check()?;
                self.add_channel(name, None, Some(*synth));
            }
            SetSynth { channel, synth } => {
                synth.check()?;
                self.channel_mut(*channel)?.synth = Some(*synth);
            }
            RemoveChannel { channel } => {
                let track = self.channel_mut(*channel)?.track;
                self.channels.retain(|c| c.id != *channel);
                for p in &mut self.patterns {
                    p.notes.remove(channel);
                }
                if !self.channels.iter().any(|c| c.track == track) {
                    self.mixer.tracks.retain(|t| Some(t.id) != track);
                }
            }
            RenameChannel { channel, name } => self.channel_mut(*channel)?.name = name.clone(),
            SetChannelSample { channel, sample } => self.channel_mut(*channel)?.sample = sample.clone(),
            SetChannelGain { channel, gain } => {
                self.channel_mut(*channel)?.gain = check(*gain, 0.0, 2.0, "gain")?
            }
            SetChannelPan { channel, pan } => self.channel_mut(*channel)?.pan = check(*pan, -1.0, 1.0, "pan")?,
            SetChannelMuted { channel, muted } => self.channel_mut(*channel)?.muted = *muted,
            RouteChannel { channel, track } => {
                if let Some(t) = track {
                    self.track_mut(*t)?;
                }
                self.channel_mut(*channel)?.track = *track;
            }
            SetTrackGain { track, gain } => self.track_mut(*track)?.gain = check(*gain, 0.0, 2.0, "gain")?,
            SetTrackPan { track, pan } => self.track_mut(*track)?.pan = check(*pan, -1.0, 1.0, "pan")?,
            SetTrackMuted { track, muted } => self.track_mut(*track)?.muted = *muted,
            SetTrackSolo { track, solo } => self.track_mut(*track)?.solo = *solo,
            AddPattern { name } => {
                let id = self.new_id();
                self.patterns.push(Pattern { id, name: name.clone(), steps: 16, notes: Default::default() });
            }
            DuplicatePattern { pattern } => {
                let mut copy = self.pattern_mut(*pattern)?.clone();
                copy.id = self.new_id();
                copy.name += " copy";
                let at = self.patterns.iter().position(|p| p.id == *pattern).map_or(0, |i| i + 1);
                self.patterns.insert(at, copy);
            }
            RemovePattern { pattern } => {
                self.pattern_mut(*pattern)?;
                if self.patterns.len() == 1 {
                    return Err(EditError::LastPattern);
                }
                self.patterns.retain(|p| p.id != *pattern);
            }
            SetPatternSteps { pattern, steps } => {
                if !(1..=MAX_STEPS).contains(steps) {
                    return Err(EditError::Range("pattern length"));
                }
                // Notes past the end are kept, so shortening then lengthening loses nothing.
                self.pattern_mut(*pattern)?.steps = *steps;
            }
            SetStep { pattern, channel, step, velocity } => {
                self.channel_mut(*channel)?;
                if let Some(v) = velocity {
                    check(*v, 0.0, 1.0, "velocity")?;
                }
                if *step >= MAX_STEPS {
                    return Err(EditError::Range("step"));
                }
                let notes = self.pattern_mut(*pattern)?.notes.entry(*channel).or_default();
                let (from, to) = (step * STEP, (step + 1) * STEP);
                match velocity {
                    None => notes.retain(|n| n.start < from || n.start >= to),
                    Some(v) => {
                        let mut found = false;
                        for n in notes.iter_mut().filter(|n| (from..to).contains(&n.start)) {
                            n.velocity = *v;
                            found = true;
                        }
                        if !found {
                            notes.push(Note { start: from, length: STEP, pitch: ROOT_PITCH, velocity: *v });
                            notes.sort_by_key(|n| (n.start, n.pitch));
                        }
                    }
                }
            }
            SetNotes { pattern, channel, notes } => {
                self.channel_mut(*channel)?;
                for n in notes {
                    check(n.velocity, 0.0, 1.0, "velocity")?;
                    if n.pitch > 127 || n.length == 0 || n.length > MAX_STEPS * STEP || n.start >= MAX_STEPS * STEP {
                        return Err(EditError::Range("note"));
                    }
                }
                let mut sorted = notes.clone();
                sorted.sort_by_key(|n| (n.start, n.pitch));
                self.pattern_mut(*pattern)?.notes.insert(*channel, sorted);
            }
        }
        Ok(())
    }
}
