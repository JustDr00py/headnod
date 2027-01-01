use crate::effect::{Effect, EffectKind, Plugin};
use crate::project::*;
use crate::song::{Audio, Automation, Clip, Content, Moves, Part, Point, Takes, Target};
use crate::synth::Synth;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

/// Letters in a name the user types.
const MOST_NAME: usize = 40;

fn typed(name: &str) -> Result<&str, EditError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MOST_NAME { Err(EditError::Range("name")) } else { Ok(name) }
}

/// A sound that was stretched again, and how long it is now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stretched {
    pub from: SampleRef,
    pub to: SampleRef,
    pub seconds: f64,
}

/// Every edit to a project. Serializable, so the same type serves the UI and the autosave journal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Command {
    SetProjectName { name: String },
    SetTempo { bpm: f64 },
    /// Sets the tempo along with the sounds that were stretched to follow it.
    Retime { bpm: f64, sounds: Vec<Stretched> },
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
    /// Changes what a channel plays, and its name to match. Its notes, level and effects stay.
    ReplaceSound { channel: Id, name: String, sample: SampleRef },
    /// Adds a channel for each piece of a loop. They share a mixer track and stop each other. A loop that is laid out in a
    /// pattern repeats to fill it, and the channel it came from is muted, if there is one.
    AddPieces { name: String, pieces: Vec<SampleRef>, layout: Option<Layout>, mute: Option<Id> },
    RemovePieces { group: Id },
    AddInstrument { instrument: Instrument },
    /// Changes what a channel plays to an instrument, or which key its steps play.
    SetInstrument { channel: Id, instrument: Instrument },
    /// Adds a channel that a plugin plays.
    AddPluginChannel { id: String, name: String },
    /// Lets a knob of a MIDI controller move a control, in place of what either was linked to before.
    LinkKnob { knob: MidiKnob, target: Target },
    UnlinkKnob { target: Target },
    /// Moves a control to a position from 0 to 1.
    TurnControl { target: Target, position: f32 },
    AddExternal { name: String, external: External },
    SetExternal { channel: Id, external: External },
    /// Changes what a channel plays to a plugin.
    SetPluginChannel { channel: Id, id: String, name: String },
    /// Adds a plugin to the end of a track's chain, or to master.
    AddPluginEffect { track: Option<Id>, id: String, name: String },
    /// Changes a setting of the plugin that a channel or effect uses.
    SetPluginValue { owner: Id, setting: u32, value: f64 },
    /// What a plugin became in its own window.
    SetPluginState { owner: Id, state: Option<String>, values: BTreeMap<u32, f64> },
    /// Stacks another sample on a channel.
    AddLayer { channel: Id, sample: SampleRef },
    /// Layer 0 is the channel's own sample.
    SetLayer { channel: Id, layer: usize, shape: Shape },
    /// Puts a changed version of a sound in its place.
    EditSound { channel: Id, layer: usize, sample: SampleRef },
    /// The same for an audio clip. It then plays all of the new sound, once or fitted to some ticks.
    EditClip { clip: Id, sample: SampleRef, seconds: f64, fit: Option<u32>, length: u32 },
    /// Removing layer 0 puts the next one in its place.
    RemoveLayer { channel: Id, layer: usize },
    SetChannelGain { channel: Id, gain: f32 },
    SetChannelPan { channel: Id, pan: f32 },
    SetChannelMuted { channel: Id, muted: bool },
    RouteChannel { channel: Id, track: Option<Id> },
    /// Adds a mixer track with an effect that other tracks can feed.
    AddShared { name: String, kind: EffectKind },
    RemoveShared { track: Id },
    /// Sets how much of a track goes to a shared one.
    SetSend { track: Id, to: Id, amount: f32 },
    SetTrackGain { track: Id, gain: f32 },
    RenameTrack { track: Id, name: String },
    SetTrackPan { track: Id, pan: f32 },
    SetTrackMuted { track: Id, muted: bool },
    SetTrackSolo { track: Id, solo: bool },
    /// Adds an effect to the end of a track's chain, or to master if `track` is `None`.
    AddEffect { track: Option<Id>, kind: EffectKind },
    RemoveEffect { effect: Id },
    SetEffect { effect: Id, name: String, value: f32 },
    /// Several settings of one effect at once.
    SetEffectValues { effect: Id, values: BTreeMap<String, f32> },
    SetEffectOn { effect: Id, on: bool },
    /// Makes a compressor follow another track, or itself if `track` is `None`.
    SetEffectKey { effect: Id, track: Option<Id> },
    /// Swaps an effect with the one before or after it.
    MoveEffect { effect: Id, later: bool },
    AddPattern { name: String },
    /// Copies a pattern so it can be changed without affecting the original.
    DuplicatePattern { pattern: Id },
    RenamePattern { pattern: Id, name: String },
    RemovePattern { pattern: Id },
    SetPatternSteps { pattern: Id, steps: u32 },
    /// Sets one sequencer step, or clears it when `velocity` is `None`.
    SetStep { pattern: Id, channel: Id, step: u32, velocity: Option<f32> },
    /// Sets how the hits of a step are played: ticks late, or early if negative, and how often.
    SetHit { pattern: Id, channel: Id, step: u32, nudge: i32, roll: u8 },
    /// `None` follows the project's swing.
    SetChannelSwing { channel: Id, swing: Option<f32> },
    AddClip { lane: usize, pattern: Id, start: u32, length: u32 },
    /// Puts audio on the timeline with its own mixer track, which clips of the same audio share, or on
    /// `track` if that exists.
    AddAudio { name: String, sample: SampleRef, seconds: f64, fit: Option<u32>, lane: Option<usize>, start: u32, length: u32, #[serde(default)] track: Option<Id> },
    /// Puts a loop recording on the first lane with room, playing one of its takes.
    AddTakes { name: String, sample: SampleRef, seconds: f64, take_seconds: f64, count: u32, take: u32, start: u32, length: u32, #[serde(default)] track: Option<Id> },
    /// Uses one take of a loop recording between two ticks of the song.
    UseTake { clip: Id, take: u32, from: u32, to: u32 },
    /// Adds a flat line at the control's current value.
    /// Puts takes in place of a stretch of an audio clip, on the same track and as loud.
    PunchIn { clip: Id, from: u32, to: u32, name: String, sample: SampleRef, seconds: f64, offset: f64, takes: Takes },
    /// Adds recorded movements of controls, in place of what moved them there before.
    AddMoves { moves: Vec<Moves> },
    AddAutomation { target: Target, lane: Option<usize>, start: u32, length: u32 },
    /// Copies a clip to straight after it.
    RepeatClip { clip: Id },
    /// Cuts an audio clip in two at a tick of the song.
    SplitClip { clip: Id, at: u32 },
    /// Replaces the clip with the same id.
    SetClip { clip: Clip },
    RemoveClip { clip: Id },
    /// Gives a clip its own copy of its pattern, so editing it leaves the other clips alone.
    MakeUnique { clip: Id },
    AddLane,
    SetLaneMuted { lane: usize, muted: bool },
    /// Replaces all of a channel's notes in a pattern.
    SetNotes { pattern: Id, channel: Id, notes: Vec<Note> },
}

/// The volume of a new channel.
pub const CHANNEL_GAIN: f32 = 0.8;
const MAX_EFFECTS: usize = 16;
const MAX_SHARED: usize = 8;

#[derive(Debug, Error, PartialEq)]
pub enum EditError {
    #[error("{0} {1} does not exist")]
    Missing(&'static str, Id),
    #[error("{0} is out of range")]
    Range(&'static str),
    #[error("a project needs at least one pattern")]
    LastPattern,
    #[error("a sound can have at most {} layers", MAX_LAYERS)]
    Layers,
    #[error("only audio clips can be split")]
    NotAudio,
}

fn check_feel(nudge: i32, roll: u8) -> Result<(), EditError> {
    let fine = (-MAX_NUDGE..=MAX_NUDGE).contains(&nudge) && (1..=MAX_ROLL).contains(&roll);
    if fine { Ok(()) } else { Err(EditError::Range("timing")) }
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
    fn effect_mut(&mut self, id: Id) -> Result<&mut Effect, EditError> {
        self.chains_mut().flatten().find(|e| e.id == id).ok_or(EditError::Missing("effect", id))
    }
    fn plugin_mut(&mut self, owner: Id) -> Result<&mut Plugin, EditError> {
        // Asked for twice, because a loan that may be returned lasts for the whole function.
        if self.channels.iter().any(|c| c.id == owner) {
            return self.channel_mut(owner)?.plugin.as_mut().ok_or(EditError::Missing("plugin", owner));
        }
        self.effect_mut(owner)?.plugin.as_mut().ok_or(EditError::Missing("plugin", owner))
    }
    fn new_id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id - 1
    }

    fn clip_mut(&mut self, id: Id) -> Result<&mut Clip, EditError> {
        self.song.clips.iter_mut().find(|c| c.id == id).ok_or(EditError::Missing("clip", id))
    }

    fn copy_pattern(&mut self, pattern: Id) -> Result<Id, EditError> {
        let mut copy = self.pattern_mut(pattern)?.clone();
        copy.id = self.new_id();
        let base = copy.name.split(" · ").next().unwrap_or_default().to_string();
        let name = |n: usize| format!("{base} · {n}");
        // There is always a free number, because there are fewer patterns than candidates.
        copy.name = (2..=self.patterns.len() + 2).map(name).find(|n| self.patterns.iter().all(|p| p.name != *n)).unwrap_or(base.clone());
        let id = copy.id;
        let at = self.patterns.iter().position(|p| p.id == pattern).map_or(0, |i| i + 1);
        self.patterns.insert(at, copy);
        Ok(id)
    }

    pub(crate) fn add_channel(&mut self, name: &str, sample: Option<SampleRef>, synth: Option<Synth>) -> Id {
        let (id, track) = (self.new_id(), self.new_id());
        self.mixer.tracks.push(Track { id: track, name: name.into(), gain: 1.0, pan: 0.0, muted: false, solo: false, ..Track::default() });
        self.push_channel(id, name, sample, synth, track);
        id
    }

    fn push_channel(&mut self, id: Id, name: &str, sample: Option<SampleRef>, synth: Option<Synth>, track: Id) {
        self.channels.push(Channel {
            id, name: name.into(), sample, shape: Shape::default(), layers: vec![], synth, instrument: None, plugin: None, swing: None, external: None, gain: CHANNEL_GAIN, pan: 0.0, muted: false, timeline: false, group: None, track: Some(track),
        });
    }

    /// Follows a sound's new name, unless the user named the track or other sounds use it.
    fn rename_track(&mut self, track: Option<Id>, old: &str, name: &str) {
        if self.channels.iter().filter(|c| c.track == track).count() == 1
            && let Some(t) = self.mixer.tracks.iter_mut().find(|t| Some(t.id) == track && t.name == old)
        {
            t.name = name.into();
        }
    }

    /// Keeps steps sounding when the key they play changes. Other notes stay where they are.
    fn move_steps(&mut self, channel: Id, from: u8, to: u8) {
        if from == to {
            return;
        }
        for notes in self.patterns.iter_mut().filter_map(|p| p.notes.get_mut(&channel)) {
            notes.iter_mut().filter(|n| n.pitch == from).for_each(|n| n.pitch = to);
            notes.sort_by_key(|n| (n.start, n.pitch));
        }
    }

    /// Also removes its mixer track if nothing else uses it.
    pub(crate) fn remove_channel(&mut self, channel: Id) {
        let track = self.channel(channel).and_then(|c| c.track);
        self.channels.retain(|c| c.id != channel);
        for p in &mut self.patterns {
            p.notes.remove(&channel);
        }
        if !self.channels.iter().any(|c| c.track == track) {
            self.mixer.tracks.retain(|t| Some(t.id) != track);
        }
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
            Retime { bpm, sounds } => {
                sounds.iter().try_for_each(|s| s.to.check())?;
                if !sounds.iter().all(|s| s.seconds > 0.0 && s.seconds.is_finite()) {
                    return Err(EditError::Range("length"));
                }
                self.apply(&SetTempo { bpm: *bpm })?;
                for c in &mut self.channels {
                    let id = c.id;
                    for sample in c.sample.iter_mut().chain(c.layers.iter_mut().map(|l| &mut l.sample)) {
                        let Some(new) = sounds.iter().find(|s| s.from == *sample) else { continue };
                        *sample = new.to.clone();
                        for clip in &mut self.song.clips {
                            if let Content::Audio(a) = &mut clip.content && a.channel == id {
                                // A clip that starts later in the sound still does.
                                a.offset *= new.seconds / a.seconds;
                                a.seconds = new.seconds;
                            }
                        }
                    }
                }
            }
            SetSwing { amount } => self.swing = check(*amount, 0.0, 1.0, "swing")?,
            SetMasterGain { gain } => self.mixer.master_gain = check(*gain, 0.0, 2.0, "gain")?,
            AddChannel { name, sample } => {
                self.add_channel(name, sample.clone(), None);
            }
            AddSynth { name, synth } => {
                synth.check()?;
                self.add_channel(name, None, Some(*synth));
            }
            SetSynth { channel, synth } => {
                synth.check()?;
                self.channel_mut(*channel)?.synth = Some(*synth);
            }
            RemoveChannel { channel } => {
                self.channel_mut(*channel)?;
                self.remove_channel(*channel);
                self.prune();
            }
            RenameChannel { channel, name } => {
                let name = typed(name)?;
                let c = self.channel_mut(*channel)?;
                let (old, track) = (std::mem::replace(&mut c.name, name.into()), c.track);
                self.rename_track(track, &old, name);
            }
            SetChannelSample { channel, sample } => self.channel_mut(*channel)?.sample = sample.clone(),
            ReplaceSound { channel, name, sample } => {
                let c = self.channel_mut(*channel)?;
                if c.timeline {
                    return Err(EditError::Range("sound"));
                }
                (c.sample, c.synth, c.shape, c.layers) = (Some(sample.clone()), None, Shape::default(), vec![]);
                let was = c.step_pitch();
                (c.instrument, c.plugin, c.external) = (None, None, None);
                let old = std::mem::replace(&mut c.name, name.clone());
                let track = c.track;
                self.rename_track(track, &old, name);
                self.move_steps(*channel, was, ROOT_PITCH);
                // A synth's settings may have been automated.
                self.prune();
            }
            AddPieces { name, pieces, layout, mute } => {
                pieces.iter().try_for_each(|p| p.check())?;
                if !(1..=MAX_PIECES).contains(&pieces.len()) {
                    return Err(EditError::Range("number of pieces"));
                }
                if let Some(l) = layout {
                    self.pattern_mut(l.pattern)?;
                    let inside = l.starts.last().is_some_and(|s| *s < l.length) && l.starts.is_sorted_by(|a, b| a < b);
                    if l.starts.len() != pieces.len() || !inside || l.length > MAX_STEPS * STEP {
                        return Err(EditError::Range("layout"));
                    }
                }
                if let Some(id) = mute {
                    self.channel_mut(*id)?.muted = true;
                }
                let first = self.add_channel(&pieces[0].name, Some(pieces[0].clone()), None);
                let track = self.mixer.tracks.last_mut().expect("the channel's own");
                track.name = name.clone();
                let track = track.id;
                let mut ids = vec![first];
                for p in &pieces[1..] {
                    let id = self.new_id();
                    self.push_channel(id, &p.name, Some(p.clone()), None, track);
                    ids.push(id);
                }
                self.channels.iter_mut().filter(|c| ids.contains(&c.id)).for_each(|c| c.group = Some(first));
                if let Some(Layout { pattern, length, starts }) = layout {
                    let p = self.pattern_mut(*pattern)?;
                    p.steps = p.steps.max(length.div_ceil(STEP));
                    let end = p.steps * STEP;
                    for (i, id) in ids.iter().enumerate() {
                        let long = starts.get(i + 1).unwrap_or(length) - starts[i];
                        let notes = (starts[i]..end).step_by(*length as usize).map(|start| Note { start, length: long, pitch: ROOT_PITCH, velocity: 0.8, nudge: 0, roll: 1 });
                        p.notes.insert(*id, notes.collect());
                    }
                }
            }
            RemovePieces { group } => {
                let gone: Vec<Id> = self.channels.iter().filter(|c| c.group == Some(*group)).map(|c| c.id).collect();
                if gone.is_empty() {
                    return Err(EditError::Missing("loop", *group));
                }
                gone.into_iter().for_each(|c| self.remove_channel(c));
                self.prune();
            }
            AddInstrument { instrument } => {
                check(instrument.key as f32, 0.0, 127.0, "key")?;
                let id = self.add_channel(&instrument.name, None, None);
                self.channel_mut(id)?.instrument = Some(instrument.clone());
            }
            SetInstrument { channel, instrument } => {
                check(instrument.key as f32, 0.0, 127.0, "key")?;
                let c = self.channel_mut(*channel)?;
                if c.timeline {
                    return Err(EditError::Range("sound"));
                }
                let was = c.step_pitch();
                let same = c.instrument.as_ref().is_some_and(|i| i.path == instrument.path);
                (c.sample, c.synth, c.shape, c.layers) = (None, None, Shape::default(), vec![]);
                (c.instrument, c.plugin, c.external) = (Some(instrument.clone()), None, None);
                if !same {
                    let (old, track) = (std::mem::replace(&mut c.name, instrument.name.clone()), c.track);
                    self.rename_track(track, &old, &instrument.name);
                }
                self.move_steps(*channel, was, instrument.key);
                self.prune();
            }
            AddPluginChannel { id, name } => {
                let channel = self.add_channel(name, None, None);
                self.channel_mut(channel)?.plugin = Some(Plugin::new(id, name));
            }
            LinkKnob { knob, target } => {
                if knob.channel > 15 || knob.number > 127 || self.control(target).is_none() {
                    return Err(EditError::Range("knob"));
                }
                self.knobs.retain(|l| l.knob != *knob && !l.target.is(target));
                self.knobs.push(Link { knob: *knob, target: target.clone() });
            }
            UnlinkKnob { target } => self.knobs.retain(|l| !l.target.is(target)),
            TurnControl { target, position } => {
                self.control(target).ok_or(EditError::Range("control"))?;
                let value = target.from_position(check(*position, 0.0, 1.0, "position")?);
                self.apply(&match target {
                    // These spring back, so they have no setting of their own.
                    Target::Bend { .. } | Target::Wheel { .. } => return Err(EditError::Range("control")),
                    Target::Master => SetMasterGain { gain: value },
                    Target::TrackGain { track } => SetTrackGain { track: *track, gain: value },
                    Target::TrackPan { track } => SetTrackPan { track: *track, pan: value },
                    Target::TrackSend { track, to } => SetSend { track: *track, to: *to, amount: value },
                    Target::Effect { effect, name, .. } => SetEffect { effect: *effect, name: name.clone(), value },
                    Target::Plugin { owner, setting, .. } => SetPluginValue { owner: *owner, setting: *setting, value: value as f64 },
                    Target::Synth { channel, setting } => {
                        let mut synth = self.channel(*channel).and_then(|c| c.synth).ok_or(EditError::Range("control"))?;
                        synth.set(*setting, value);
                        SetSynth { channel: *channel, synth }
                    }
                })?;
            }
            AddExternal { name, external } => {
                external.check()?;
                let channel = self.add_channel(typed(name)?, None, None);
                self.channel_mut(channel)?.external = Some(external.clone());
            }
            SetExternal { channel, external } => {
                external.check()?;
                *self.channel_mut(*channel)?.external.as_mut().ok_or(EditError::Missing("synthesizer", *channel))? = external.clone();
            }
            SetPluginChannel { channel, id, name } => {
                let c = self.channel_mut(*channel)?;
                if c.timeline {
                    return Err(EditError::Range("sound"));
                }
                let was = c.step_pitch();
                (c.sample, c.synth, c.shape, c.layers, c.instrument) = (None, None, Shape::default(), vec![], None);
                c.external = None;
                c.plugin = Some(Plugin::new(id, name));
                let (old, track) = (std::mem::replace(&mut c.name, name.clone()), c.track);
                self.rename_track(track, &old, name);
                self.move_steps(*channel, was, ROOT_PITCH);
                // The settings of what it played before may have been automated.
                self.song.clips.retain(|c| !matches!(&c.content, Content::Automation(a) if matches!(a.target, Target::Plugin { owner, .. } if owner == *channel)));
                self.prune();
            }
            AddPluginEffect { track, id, name } => {
                self.apply(&AddEffect { track: *track, kind: EffectKind::Plugin })?;
                let chain = match track {
                    Some(t) => &mut self.track_mut(*t)?.effects,
                    None => &mut self.mixer.effects,
                };
                if let Some(e) = chain.last_mut() {
                    e.plugin = Some(Plugin::new(id, name));
                }
            }
            SetPluginValue { owner, setting, value } => {
                if !value.is_finite() {
                    return Err(EditError::Range("plugin setting"));
                }
                self.plugin_mut(*owner)?.values.insert(*setting, *value);
            }
            SetPluginState { owner, state, values } => {
                if values.values().any(|v| !v.is_finite()) {
                    return Err(EditError::Range("plugin setting"));
                }
                let p = self.plugin_mut(*owner)?;
                (p.state, p.values) = (state.clone(), values.clone());
            }
            AddLayer { channel, sample } => {
                let c = self.channel_mut(*channel)?;
                if c.timeline || c.synth.is_some() || c.sample.is_none() {
                    return Err(EditError::Range("sound"));
                }
                if c.layers.len() + 1 >= MAX_LAYERS {
                    return Err(EditError::Layers);
                }
                c.layers.push(Layer { sample: sample.clone(), shape: Shape::default() });
            }
            EditSound { channel, layer, sample } => {
                sample.check()?;
                let c = self.channel_mut(*channel)?;
                let old = if *layer == 0 { c.sample.as_mut() } else { c.layers.get_mut(layer - 1).map(|l| &mut l.sample) };
                // Clips know how long the sound of theirs is.
                let old = old.filter(|_| !c.timeline).ok_or(EditError::Range("sound"))?;
                *old = sample.clone();
            }
            EditClip { clip, sample, seconds, fit, length } => {
                sample.check()?;
                let c = self.song.clips.iter().find(|c| c.id == *clip).ok_or(EditError::Missing("clip", *clip))?;
                let Content::Audio(audio) = &c.content else { return Err(EditError::NotAudio) };
                if audio.takes.is_some() {
                    return Err(EditError::Range("takes"));
                }
                let (name, track) = self.channel(audio.channel).map(|c| (c.name.clone(), c.track)).ok_or(EditError::Missing("sound", audio.channel))?;
                // Checked with the old sound first, so that nothing is left behind if it does not fit.
                let audio = Audio { channel: audio.channel, seconds: *seconds, offset: 0.0, fit: *fit, takes: None };
                let mut new = Clip { length: *length, content: Content::Audio(audio.clone()), ..c.clone() };
                if !self.clip_fits(&new) {
                    return Err(EditError::Range("clip"));
                }
                new.content = Content::Audio(Audio { channel: self.timeline_channel(&name, sample, track), ..audio });
                *self.clip_mut(*clip)? = new;
                self.prune();
            }
            SetLayer { channel, layer, shape } => {
                let shape = shape.check()?;
                let c = self.channel_mut(*channel)?;
                let place = match layer {
                    0 => &mut c.shape,
                    n => &mut c.layers.get_mut(n - 1).ok_or(EditError::Range("layer"))?.shape,
                };
                *place = shape;
            }
            RemoveLayer { channel, layer } => {
                let c = self.channel_mut(*channel)?;
                if *layer > c.layers.len() || c.layers.is_empty() {
                    return Err(EditError::Range("layer"));
                }
                let gone = c.layers.remove(layer.saturating_sub(1));
                if *layer == 0 {
                    (c.sample, c.shape) = (Some(gone.sample), gone.shape);
                }
            }
            SetChannelGain { channel, gain } => {
                self.channel_mut(*channel)?.gain = check(*gain, 0.0, 2.0, "gain")?
            }
            SetChannelPan { channel, pan } => self.channel_mut(*channel)?.pan = check(*pan, -1.0, 1.0, "pan")?,
            SetChannelMuted { channel, muted } => self.channel_mut(*channel)?.muted = *muted,
            RouteChannel { channel, track } => {
                if let Some(t) = track
                    && self.track_mut(*t)?.shared
                {
                    return Err(EditError::Range("track"));
                }
                self.channel_mut(*channel)?.track = *track;
            }
            AddShared { name, kind } => {
                if self.mixer.tracks.iter().filter(|t| t.shared).count() >= MAX_SHARED {
                    return Err(EditError::Range("number of shared effects"));
                }
                let id = self.new_id();
                self.mixer.tracks.push(Track { id, name: name.clone(), gain: 1.0, shared: true, ..Track::default() });
                self.apply(&AddEffect { track: Some(id), kind: *kind })?;
            }
            RemoveShared { track } => {
                if !self.track_mut(*track)?.shared {
                    return Err(EditError::Range("track"));
                }
                self.mixer.tracks.retain(|t| t.id != *track);
                self.prune();
            }
            SetSend { track, to, amount } => {
                // Only plain tracks feed shared ones, so sound can never go round in a circle.
                if !self.track_mut(*to)?.shared || self.track_mut(*track)?.shared {
                    return Err(EditError::Range("send"));
                }
                let amount = check(*amount, 0.0, 1.0, "send")?;
                let sends = &mut self.track_mut(*track)?.sends;
                if amount > 0.0 { sends.insert(*to, amount) } else { sends.remove(to) };
            }
            SetTrackGain { track, gain } => self.track_mut(*track)?.gain = check(*gain, 0.0, 2.0, "gain")?,
            RenameTrack { track, name } => self.track_mut(*track)?.name = typed(name)?.into(),
            SetTrackPan { track, pan } => self.track_mut(*track)?.pan = check(*pan, -1.0, 1.0, "pan")?,
            SetTrackMuted { track, muted } => self.track_mut(*track)?.muted = *muted,
            SetTrackSolo { track, solo } => self.track_mut(*track)?.solo = *solo,
            AddEffect { track, kind } => {
                let chain = match track {
                    Some(t) => &self.track_mut(*t)?.effects,
                    None => &self.mixer.effects,
                };
                if chain.len() >= MAX_EFFECTS {
                    return Err(EditError::Range("number of effects"));
                }
                let mut effect = Effect::new(self.new_id(), *kind);
                // The tracks are heard directly as well, so a shared echo should add only the echo.
                if track.and_then(|t| self.track(t)).is_some_and(|t| t.shared) && matches!(kind, EffectKind::Reverb | EffectKind::Delay) {
                    effect.values.insert("mix".into(), 1.0);
                }
                match track {
                    Some(t) => self.track_mut(*t)?.effects.push(effect),
                    None => self.mixer.effects.push(effect),
                }
            }
            RemoveEffect { effect } => {
                self.effect_mut(*effect)?;
                self.chains_mut().for_each(|c| c.retain(|e| e.id != *effect));
                self.prune();
            }
            SetEffect { effect, name, value } => {
                let e = self.effect_mut(*effect)?;
                let p = e.kind.param(name).ok_or(EditError::Range("effect setting"))?;
                e.values.insert(name.clone(), check(*value, p.min, p.max, p.label)?);
            }
            SetEffectValues { effect, values } => {
                for (name, value) in values {
                    self.apply(&SetEffect { effect: *effect, name: name.clone(), value: *value })?;
                }
            }
            SetEffectOn { effect, on } => self.effect_mut(*effect)?.on = *on,
            SetEffectKey { effect, track } => {
                if let Some(t) = track
                    && self.track_mut(*t)?.shared
                {
                    return Err(EditError::Range("track to follow"));
                }
                self.effect_mut(*effect)?.key = *track;
            }
            MoveEffect { effect, later } => {
                self.effect_mut(*effect)?;
                for chain in self.chains_mut() {
                    if let Some(i) = chain.iter().position(|e| e.id == *effect) {
                        let other = if *later { i + 1 } else { i.wrapping_sub(1) };
                        if other < chain.len() {
                            chain.swap(i, other);
                        }
                    }
                }
            }
            AddPattern { name } => {
                let id = self.new_id();
                self.patterns.push(Pattern { id, name: name.clone(), steps: 16, notes: Default::default() });
            }
            DuplicatePattern { pattern } => {
                self.copy_pattern(*pattern)?;
            }
            RenamePattern { pattern, name } => self.pattern_mut(*pattern)?.name = typed(name)?.into(),
            RemovePattern { pattern } => {
                self.pattern_mut(*pattern)?;
                if self.patterns.len() == 1 {
                    return Err(EditError::LastPattern);
                }
                self.patterns.retain(|p| p.id != *pattern);
                self.prune();
            }
            SetPatternSteps { pattern, steps } => {
                if !(1..=MAX_STEPS).contains(steps) {
                    return Err(EditError::Range("pattern length"));
                }
                // Notes past the end are kept, so shortening then lengthening loses nothing.
                self.pattern_mut(*pattern)?.steps = *steps;
            }
            SetStep { pattern, channel, step, velocity } => {
                let pitch = self.channel_mut(*channel)?.step_pitch();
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
                            notes.push(Note { start: from, length: STEP, pitch, velocity: *v, nudge: 0, roll: 1 });
                            notes.sort_by_key(|n| (n.start, n.pitch));
                        }
                    }
                }
            }
            AddClip { lane, pattern, start, length } => {
                self.place(Some(*lane), *start, *length, Content::Pattern(*pattern))?;
            }
            AddAudio { name, sample, seconds, fit, lane, start, length, track } => {
                // The channel is made before the clip can be checked, so work on a copy.
                let mut next = self.clone();
                let channel = next.timeline_channel(name, sample, *track);
                let audio = Audio { channel, seconds: *seconds, offset: 0.0, fit: *fit, takes: None };
                next.place(*lane, *start, *length, Content::Audio(audio))?;
                *self = next;
            }
            AddTakes { name, sample, seconds, take_seconds, count, take, start, length, track } => {
                let mut next = self.clone();
                let channel = next.timeline_channel(name, sample, *track);
                let takes = Takes { seconds: *take_seconds, count: *count, parts: vec![Part { from: 0.0, take: *take }] };
                let audio = Audio { channel, seconds: *seconds, offset: 0.0, fit: None, takes: Some(takes) };
                next.place(None, *start, *length, Content::Audio(audio))?;
                *self = next;
            }
            UseTake { clip, take, from, to } => self.use_take(*clip, *take, *from, *to)?,
            PunchIn { clip, from, to, name, sample, seconds, offset, takes } => {
                let mut next = self.clone();
                let old = next.cut_out(*clip, *from, *to)?;
                let Content::Audio(was) = &old.content else { return Err(EditError::NotAudio) };
                let like = next.channel(was.channel).cloned().ok_or(EditError::Missing("channel", was.channel))?;
                let channel = next.timeline_channel(name, sample, like.track);
                if let Some(c) = next.channels.iter_mut().find(|c| c.id == channel) {
                    (c.shape, c.gain, c.pan, c.muted) = (like.shape, like.gain, like.pan, like.muted);
                }
                let audio = Audio { channel, seconds: *seconds, offset: *offset, fit: None, takes: Some(takes.clone()) };
                next.place(Some(old.lane), old.start, old.length, Content::Audio(audio))?;
                next.prune();
                *self = next;
            }
            AddMoves { moves } => {
                for m in moves {
                    self.put_moves(m)?;
                }
            }
            AddAutomation { target, lane, start, length } => {
                let value = target.to_position(self.control(target).ok_or(EditError::Range("control"))?);
                let points = vec![Point { tick: 0, value }, Point { tick: (*length).max(1), value }];
                self.place(*lane, *start, *length, Content::Automation(Automation { target: target.clone(), points }))?;
            }
            RepeatClip { clip } => {
                let c = self.clip_mut(*clip)?.clone();
                self.place(Some(c.lane), c.start + c.length, c.length, c.content)?;
            }
            SplitClip { clip, at } => self.split(*clip, *at)?,
            SetClip { clip } => {
                if !self.clip_fits(clip) {
                    return Err(EditError::Range("clip"));
                }
                *self.clip_mut(clip.id)? = clip.clone();
                self.prune();
            }
            RemoveClip { clip } => {
                self.clip_mut(*clip)?;
                self.song.clips.retain(|c| c.id != *clip);
                self.prune();
            }
            MakeUnique { clip } => {
                let Content::Pattern(pattern) = self.clip_mut(*clip)?.content else { return Err(EditError::Range("clip")) };
                let copy = self.copy_pattern(pattern)?;
                self.clip_mut(*clip)?.content = Content::Pattern(copy);
            }
            AddLane => self.song.add_lane()?,
            SetLaneMuted { lane, muted } => {
                self.song.lanes.get_mut(*lane).ok_or(EditError::Range("lane"))?.muted = *muted;
            }
            SetHit { pattern, channel, step, nudge, roll } => {
                check_feel(*nudge, *roll)?;
                self.channel_mut(*channel)?;
                let notes = self.pattern_mut(*pattern)?.notes.get_mut(channel);
                for n in notes.into_iter().flatten().filter(|n| n.start / STEP == *step) {
                    (n.nudge, n.roll) = (*nudge, *roll);
                }
            }
            SetChannelSwing { channel, swing } => {
                let swing = swing.map(|s| check(s, 0.0, 1.0, "swing")).transpose()?;
                self.channel_mut(*channel)?.swing = swing;
            }
            SetNotes { pattern, channel, notes } => {
                self.channel_mut(*channel)?;
                for n in notes {
                    check(n.velocity, 0.0, 1.0, "velocity")?;
                    check_feel(n.nudge, n.roll)?;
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
