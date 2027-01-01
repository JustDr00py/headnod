use crate::moves::{self, Performance};
use dsp::instrument::Instrument;
use engine::device::{self, Output};
use engine::external::{Externals, plain};
use engine::midi::{self, Midi, MidiNote};
use engine::record::{Input, Side, skip_frames};
use engine::{Arrival, Look, Controller, Plan, Rack, Scene, Seen, Trouble};
use model::{Audio, BAR, Command, Content, Edit, External, History, Id, Layout, MAX_SONG, MAX_TAKES, Made, MidiKnob, Note, PPQ, Part, Project, STEP, SampleRef, Stretched, Takes, Target, recorded_length, recorded_start, until_heard};
use project::{Bank, Recording, Unsaved, Version};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// Frames of sound worked out at a time. Fewer means less delay, and less time to finish them.
const BUFFERS: std::ops::RangeInclusive<u32> = 32..=4096;

/// The sound settings, which are kept between runs.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    /// The output's id, or `None` for whichever one the system uses.
    pub output: Option<String>,
    pub buffer: u32,
}

impl Default for Sound {
    fn default() -> Self {
        Self { output: None, buffer: 256 }
    }
}

impl Sound {
    /// Settings that cannot be read are as good as none.
    pub fn load(path: &Path) -> Self {
        let sound = std::fs::read(path).ok().and_then(|t| serde_json::from_slice::<Self>(&t).ok()).unwrap_or_default();
        Self { buffer: sound.buffer.clamp(*BUFFERS.start(), *BUFFERS.end()), ..sound }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self)?)
    }

    pub fn open(&self, silent: bool) -> Result<(Controller, Output), String> {
        device::open(self.output.as_deref(), self.buffer, if silent { 0.0 } else { 1.0 }).map_err(|e| e.to_string())
    }
}

/// What to put back once the sound is open again.
pub struct Paused {
    position: f64,
    pub input: Option<(String, Side)>,
}

/// Pads on screen, and the most that a controller can be set up for.
pub const PADS: usize = 16;
/// The note that most controllers send for their first pad.
const FIRST_PAD: u8 = 36;

/// What the user chose for MIDI devices, by name.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Devices {
    /// Those whose keys and knobs are ignored.
    off: BTreeSet<String>,
    /// Those that follow the tempo.
    clock: BTreeSet<String>,
    #[serde(skip)]
    file: Option<PathBuf>,
}

/// A MIDI device that is connected.
#[derive(Serialize)]
pub struct Device {
    name: String,
    /// Whether it has keys, pads or knobs, and whether it can be played.
    sends: bool,
    plays: bool,
    on: bool,
    clock: bool,
    /// What was done on it last, and how much so far.
    last: Option<(u64, Done)>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Done {
    Note { channel: u8, pitch: u8 },
    Control { channel: u8, number: u8, value: f32 },
    Bend { value: f32 },
}

/// What can hold a note down.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    /// A pitch, from the computer keyboard.
    Typed(u8),
    /// A MIDI channel and note.
    Midi(u8, u8),
    /// The pad of this channel.
    Pad(Id),
}

/// Drum pads. Each plays one row of the beat.
#[derive(Default)]
struct Pads {
    open: bool,
    /// The channels they play. The first rows of the beat if they were never shown.
    rows: Vec<Id>,
    /// The MIDI channel and note of each pad on the user's controller, if it was set up.
    keys: Vec<(u8, u8)>,
    /// Those hit so far while setting it up.
    learning: Option<Vec<(u8, u8)>>,
    file: Option<PathBuf>,
}

impl Pads {
    /// The pad that a MIDI note belongs to.
    fn place(&self, key: (u8, u8)) -> Option<usize> {
        if !self.keys.is_empty() {
            return self.keys.iter().position(|k| *k == key);
        }
        let at = key.1.checked_sub(FIRST_PAD)? as usize;
        (self.open && at < PADS).then_some(at)
    }
}

/// A sound that has to be stretched again.
pub struct Stretch {
    sound: SampleRef,
    pub edit: Edit,
    pub original: Arc<dsp::Sample>,
}

/// Where a sound is used.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    Layer { channel: Id, layer: usize },
    Clip(Id),
}

/// How a controller is set up.
#[derive(Serialize)]
struct PadSetup {
    /// Pads it is set up for, or 0 if it was not set up.
    known: usize,
    /// Pads hit so far while setting it up.
    learning: Option<usize>,
}

/// A recorded note that has not sounded by itself yet.
struct Waiting {
    until: Instant,
    pattern: Id,
    channel: Id,
    note: Note,
}

/// A key being held down.
struct Held {
    channel: Id,
    pitch: u8,
    pattern: Id,
    velocity: f32,
    since: Instant,
    /// Where it was pressed, if it is being recorded.
    position: Option<f64>,
}

/// Audio being recorded.
struct Taking {
    /// Different for each recording of this run.
    id: u64,
    start: u32,
    /// The user's timing correction in seconds.
    nudge: f64,
    /// Length of the loop being recorded over, in ticks and seconds.
    pass: Option<(u32, f64)>,
    /// The clip that a part is being recorded for, and from which tick to which.
    punch: Option<Punch>,
}

type Punch = (Id, u32, u32);

pub struct Session {
    pub history: History,
    pub output: Option<(Controller, Output)>,
    pub sound: Sound,
    /// Benchmarks make no sound.
    pub silent: bool,
    pub path: Option<PathBuf>,
    audio_error: Option<String>,
    bank: Bank,
    pub rack: Rack,
    /// Instruments that were loaded only to hear them.
    heard: HashSet<String>,
    pattern: Id,
    /// Whether the song plays, rather than the current pattern.
    pub song: bool,
    /// The channel that keyboards play.
    focus: Option<Id>,
    held: HashMap<Key, Held>,
    /// The sustain pedal, and the keys that only it still holds.
    pedal: bool,
    kept: HashSet<Key>,
    /// A keyboard's pitch and mod wheels.
    wheels: (f32, f32),
    /// The control that the next knob is linked to.
    linking: Option<Target>,
    /// Where knobs are now, for those that turned since the last time and those before.
    turned: HashMap<MidiKnob, f32>,
    knobs: HashMap<MidiKnob, f32>,
    last_turn: Option<Instant>,
    /// The control that a knob moved last.
    last_turned: Option<(Target, Instant)>,
    /// Whether a control was moved for the first time in this pass, which the engine has to know.
    fresh: bool,
    /// Controls that were moved, while that is being recorded, and where the song was last.
    performance: Option<(Performance, f64)>,
    /// Synthesizers outside, once the app is ready to look for them, the rows that they play, and those that are connected.
    externals: Option<Externals>,
    devices: Devices,
    /// What was done last on each device, and how much so far.
    done: HashMap<String, (u64, Done)>,
    outside: HashMap<Id, External>,
    pub synths: Vec<String>,
    waiting: Vec<Waiting>,
    pads: Pads,
    /// Channels played since the interface last asked.
    struck: Vec<Id>,
    /// Parts of samples that were heard last.
    pieces: Vec<Arc<dsp::Sample>>,
    recording: bool,
    /// The open audio input and its id, which is empty for the default one.
    pub input: Option<(String, Input)>,
    taking: Option<Taking>,
    /// The mixer track that the input is heard through, or 0 for none. `None` if it is not heard.
    hear: Option<Id>,
    /// The part of the song that repeats, in ticks.
    cycle: Option<(u32, u32)>,
    metronome: bool,
    /// Whether recorded notes snap to steps.
    tidy: bool,
    pub keyboards: Vec<String>,
    saved: Project,
    /// Work left by runs that ended unexpectedly.
    unsaved: Vec<(u32, Unsaved)>,
    /// Why unsaved work is not being stored, if it is not.
    pub unprotected: Option<String>,
    /// Why the project named on the command line did not open.
    not_opened: Option<String>,
    /// Lets the UI ignore a reply that arrives after a newer one.
    revision: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    project: Project,
    pattern: Id,
    song: bool,
    focus: Option<Id>,
    recording: bool,
    taking: Option<u32>,
    /// The part being recorded again.
    punch: Option<(u32, u32)>,
    cycle: Option<(u32, u32)>,
    input: Option<String>,
    hear: Option<Id>,
    metronome: bool,
    tidy: bool,
    keyboards: Vec<String>,
    /// What the system calls the MIDI outputs that are connected.
    synths: Vec<String>,
    /// The control that the next knob is linked to.
    linking: Option<Target>,
    pads: PadSetup,
    can_undo: bool,
    can_redo: bool,
    dirty: bool,
    sound: Sound,
    path: Option<PathBuf>,
    missing: Vec<String>,
    /// Plugins that are not playing, by the channel or effect that uses them.
    plugins: BTreeMap<Id, Trouble>,
    /// Those that have a window of their own.
    windows: Vec<Id>,
    audio_error: Option<String>,
    warning: Option<String>,
    unsaved: usize,
    revision: u64,
}

/// Work that can be recovered.
#[derive(Serialize)]
pub struct Found {
    id: u32,
    time: u64,
    path: Option<PathBuf>,
    project: Project,
    /// Seconds of a recording that was in progress.
    recording: Option<f64>,
}

/// Whether a knob moves a control that is at `at`. A knob that is somewhere else has to be turned past it first, so that
/// nothing jumps.
fn takes_over(at: f32, before: Option<f32>, now: f32) -> bool {
    (now - at).abs() < 0.03 || before.is_some_and(|b| (b - at).abs() < 0.01 || (b < at) != (now < at))
}

/// Ticks that a sample was most likely played for, if a small change of speed makes it fit whole bars.
fn guess_fit(seconds: f64, tempo: f64) -> Option<u32> {
    let bars = seconds * tempo / 240.0;
    let nearest = bars.log2().round().exp2();
    // Up to about two semitones either way.
    ((1.0..=32.0).contains(&nearest) && (0.88..=1.14).contains(&(bars / nearest))).then_some(nearest as u32 * BAR)
}

/// Shorter recordings are slips of the mouse.
fn long_enough(s: &dsp::Sample) -> bool {
    s.frames.len() as u32 > s.rate / 20
}

/// The take to play at first, which is the last whole one, and how many there are. A last pass that
/// was stopped within a beat does not count.
fn count_takes(seconds: f64, take_seconds: f64, beat: f64) -> (u32, u32) {
    // Stopping exactly at the end may lose a few milliseconds of the last pass.
    let whole = ((seconds + 0.02) / take_seconds) as u32;
    let more = seconds - whole as f64 * take_seconds > beat;
    let count = (whole + more as u32).clamp(1, MAX_TAKES);
    (whole.clamp(1, count) - 1, count)
}

/// Sound kept on both sides of each version of a part, so that neighbours can fade into each other.
const MARGIN: f64 = 0.02;

/// Every version of a stretch of a clip one after another, then the new one, which is used as far as it
/// goes. The stretch starts `at` seconds into the clip, and the new sound starts `lead` seconds before
/// it. Returns `None` if the new sound does not reach it.
fn add_version(old: &dsp::Sample, audio: &Audio, at: f64, length: f64, new: &dsp::Sample, lead: f64) -> Option<(dsp::Sample, f64, Takes)> {
    let rate = new.rate as f64;
    let margin = (MARGIN * rate).round() / rate;
    let got = (new.frames.len() as f64 / rate - lead).min(length);
    let count = audio.takes.as_ref().map_or(1, |t| t.count) + 1;
    if got < 0.05 || count > MAX_TAKES {
        return None;
    }
    let each = ((length + 2.0 * margin) * rate).round() as usize;
    let seconds = each as f64 / rate;
    // Where the stretch starts in the old sample, before its takes are counted.
    let from = audio.offset + at - margin;
    let mut frames = Vec::with_capacity(each * count as usize);
    let mut copy = |s: &dsp::Sample, from: f64, until: f64| {
        let mut first = from * s.rate as f64;
        if s.rate == new.rate {
            // Whole frames need no working out.
            first = first.round();
        }
        let step = s.rate as f64 / rate;
        frames.extend((0..each).map(|i| {
            let position = first + i as f64 * step;
            if position < 0.0 || position >= until * s.rate as f64 { [0.0; 2] } else { s.read(position) }
        }));
    };
    for take in 0..count - 1 {
        let (before, until) = audio.takes.as_ref().map_or((0.0, f64::INFINITY), |t| {
            (take as f64 * t.seconds, (take + 1) as f64 * t.seconds + margin)
        });
        copy(old, before + from, until);
    }
    copy(new, lead - margin, f64::INFINITY);
    let sample = dsp::Sample { rate: new.rate, frames };

    let whole = vec![Part { from: 0.0, take: 0 }];
    let used = audio.takes.as_ref().map_or(whole, |t| t.parts.clone());
    let mut parts = vec![Part { from: 0.0, take: count - 1 }];
    if got < length - 1e-3 {
        // It stopped early, so the old sound carries on from there.
        let end = margin + got;
        let now = used.iter().rev().find(|p| p.from - from <= end).or(used.first())?;
        parts.push(Part { from: end, take: now.take });
        parts.extend(used.iter().map(|p| Part { from: p.from - from, take: p.take }).filter(|p| p.from > end && p.from < seconds));
    }
    Some((sample, margin, Takes { seconds, count, parts }))
}

fn file_name(path: &Path) -> String {
    path.file_stem().map_or("Sample".into(), |n| n.to_string_lossy().into_owned())
}

impl Session {
    /// Also returns the plugins that finish opening, which belong into `plugin_arrived`.
    pub fn new(silent: bool, demo: bool, sound: Sound) -> Result<(Self, Receiver<Arrival>), String> {
        let (rack, arrivals) = Rack::new(std::env::current_exe().map_err(|e| e.to_string())?);
        // Without a sound card the app still opens, so projects can be viewed and edited.
        let (output, audio_error) = match sound.open(silent) {
            Ok(o) => (Some(o), None),
            // The choice is kept for when it is plugged in again.
            Err(e) if sound.output.is_some() => match (Sound { output: None, ..sound.clone() }).open(silent) {
                Ok(o) => (Some(o), Some(format!("The chosen sound output could not be used, so sound goes to the system's default one: {e}."))),
                Err(e) => (None, Some(format!("No sound: {e}"))),
            },
            Err(e) => (None, Some(format!("No sound: {e}"))),
        };
        let mut s = Self {
            history: History::default(), output, sound, silent, path: None, audio_error, bank: Bank::default(), rack, heard: HashSet::new(), pattern: 1,
            song: false, focus: None, held: HashMap::new(), pedal: false, kept: HashSet::new(), wheels: (0.0, 0.0), linking: None, turned: HashMap::new(), knobs: HashMap::new(), last_turn: None, last_turned: None, fresh: false, performance: None, externals: None, devices: Devices::default(), done: HashMap::new(), outside: HashMap::new(), synths: vec![], waiting: vec![], pads: Pads::default(), struck: vec![], pieces: vec![], recording: false, input: None, taking: None, hear: None, cycle: None, metronome: false,
            tidy: true, keyboards: vec![],
            saved: Project::default(), unsaved: vec![], unprotected: None, not_opened: None, revision: 0,
        };
        s.reset(demo)?;
        Ok((s, arrivals))
    }

    pub fn audio(&mut self) -> Result<&mut Controller, String> {
        self.output.as_mut().map(|(c, _)| c).ok_or_else(|| "No audio device is available.".into())
    }

    /// Whether closing now would lose something.
    pub fn dirty(&self) -> bool {
        self.taking.is_some() || self.changed()
    }

    fn changed(&self) -> bool {
        *self.history.project() != self.saved || self.performance.as_ref().is_some_and(|(p, _)| !p.is_empty())
    }

    /// Refuses things that would spoil a recording.
    fn not_taking(&self) -> Result<(), String> {
        if self.taking.is_some() { Err("Stop recording first.".into()) } else { Ok(()) }
    }

    pub fn view(&mut self) -> View {
        self.revision += 1;
        let refs = self.history.project().channels.iter().flat_map(|c| c.samples()).map(|(r, _)| r);
        let lost = self.history.project().channels.iter().filter_map(|c| c.instrument.as_ref()).filter(|i| self.bank.instrument(&i.path).is_none());
        let states = self.history.project().plugins().filter(|(_, p)| p.state.as_ref().is_some_and(|s| !self.bank.has_state(s)));
        let states = states.map(|(_, p)| format!("settings of {}", p.name));
        let missing = refs.filter(|r| self.bank.get(&r.hash).is_none()).map(|r| r.name.clone()).chain(lost.map(|i| i.name.clone())).chain(states).collect();
        View {
            project: self.shown(),
            pattern: self.pattern,
            song: self.song,
            focus: self.focus,
            recording: self.recording || self.performance.is_some(),
            taking: self.taking.as_ref().map(|t| t.start),
            punch: self.taking.as_ref().and_then(|t| t.punch).map(|(_, from, to)| (from, to)),
            cycle: self.cycle,
            input: self.input.as_ref().map(|i| i.0.clone()),
            hear: self.hear,
            metronome: self.metronome,
            tidy: self.tidy,
            keyboards: self.keyboards.iter().filter(|k| !self.devices.off.contains(plain(k))).cloned().collect(),
            synths: self.synths.clone(),
            linking: self.linking.clone(),
            pads: PadSetup { known: self.pads.keys.len(), learning: self.pads.learning.as_ref().map(Vec::len) },
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
            dirty: self.changed(),
            sound: self.sound.clone(),
            path: self.path.clone(),
            missing,
            plugins: self.rack.trouble(),
            windows: self.rack.windows(),
            audio_error: self.audio_error.clone(),
            warning: self.unprotected.clone().or(self.not_opened.clone()),
            unsaved: self.unsaved.len(),
            revision: self.revision,
        }
    }

    /// Sends the current project to the audio engine.
    fn refresh(&mut self) -> Result<View, String> {
        for i in self.history.project().channels.iter().filter_map(|c| c.instrument.as_ref()) {
            self.heard.remove(&i.path);
        }
        let outside: HashMap<_, _> = self.history.project().channels.iter().filter_map(|c| Some((c.id, c.external.clone()?))).collect();
        if outside != self.outside {
            self.outside = outside;
            if let Some(e) = &self.externals {
                e.set(self.outside.clone(), self.clocks());
            }
        }
        let rate = self.rate();
        let p = self.history.project();
        self.rack.sync(p, rate, &self.bank);
        // The part being recorded again is silent meanwhile.
        let mut without = None;
        if let Some((clip, from, to)) = self.taking.as_ref().and_then(|t| t.punch) {
            let mut p = p.clone();
            without = p.cut_out(clip, from, to).is_ok().then_some(p);
        }
        if let Some((moved, _)) = self.performance.as_ref().filter(|(m, _)| !m.is_empty()) {
            let mut p = p.clone();
            moved.play(&mut p);
            without = Some(p);
        }
        if p.pattern(self.pattern).is_none() {
            self.pattern = p.patterns.first().map_or(1, |p| p.id);
        }
        if self.focus.is_none_or(|id| p.channel(id).is_none()) {
            self.focus = p.channels.iter().find(|c| c.synth.is_some()).or(p.channels.iter().find(|c| !c.timeline)).map(|c| c.id);
        }
        // The engine does the same when a track is gone.
        self.hear = self.hear.map(|t| if p.track(t).is_some_and(|t| !t.shared) { t } else { 0 });
        let scene = if self.song { Scene::Song } else { Scene::Pattern(self.pattern) };
        let p = without.as_ref().unwrap_or(p);
        if let (Some(plan), Some((c, _))) = (Plan::compile(p, scene, &self.bank), &mut self.output) {
            c.set_plan(plan.with_plugins(p, &self.rack)).map_err(|e| e.to_string())?;
        }
        Ok(self.view())
    }

    /// Takes in a plugin that has opened. Returns whether anything changed.
    pub fn plugin_arrived(&mut self, a: Arrival) -> bool {
        self.rack.arrived(a) && self.refresh_quietly()
    }

    /// Looks for plugins that crashed. Returns whether anything changed.
    pub fn watch_plugins(&mut self) -> bool {
        self.rack.watch() && self.refresh_quietly()
    }

    /// Puts what the user did in a plugin's window into the project. Returns whether that was anything new.
    pub fn plugin_seen(&mut self, seen: Seen) -> bool {
        let hash = (!seen.state.is_empty()).then(|| self.bank.add_state(seen.state.clone()));
        let Some(command) = self.rack.seen(self.history.project(), seen, hash) else { return false };
        if let Err(e) = self.history.apply(command, false) {
            eprintln!("a change in a plugin's window was not kept: {e}");
        }
        self.refresh_quietly()
    }

    pub fn plugins_to_ask(&mut self, all: bool) -> Vec<Look> {
        self.rack.changes(self.history.project(), all)
    }

    /// What to call a plugin's window.
    pub fn plugin_title(&self, owner: Id) -> String {
        let p = self.history.project();
        let track = || p.mixer.tracks.iter().find(|t| t.effects.iter().any(|e| e.id == owner)).map(|t| t.name.as_str());
        let place = p.channel(owner).map(|c| c.name.as_str()).or_else(track).unwrap_or("Master");
        let name = p.plugin(owner).map_or("Plugin", |p| p.name.as_str());
        if place == name { name.into() } else { format!("{place} · {name}") }
    }

    /// Says which plugins are on this computer, so that the project can use them.
    pub fn found_plugins(&mut self, found: Arc<plugins::Catalogue>) {
        self.rack.set_catalogue(found);
        self.refresh_quietly();
    }

    /// Opens a plugin again after it failed.
    pub fn restart_plugin(&mut self, owner: Id) -> Result<View, String> {
        self.rack.close(owner);
        self.refresh()
    }

    /// For changes that nobody asked for.
    fn refresh_quietly(&mut self) -> bool {
        if let Err(e) = self.refresh() {
            eprintln!("the change of plugins cannot be heard: {e}");
        }
        true
    }

    /// How often a plugin was not ready in time.
    pub fn late_plugins(&self) -> u32 {
        self.rack.units().map(|u| u.missed()).sum()
    }

    pub fn edit(&mut self, command: Command, gesture: bool) -> Result<View, String> {
        if matches!(command, Command::SetTempo { .. } | Command::Retime { .. }) {
            self.not_taking()?;
        }
        if self.performance.is_some() {
            let shown = self.shown();
            let moved = moves::moved(&command, &shown, |owner, setting| self.plugin_setting(owner, setting));
            if !moved.is_empty() && self.perform(moved)? {
                return self.refresh();
            }
        }
        self.history.apply(command, gesture).map_err(|e| e.to_string())?;
        self.refresh()
    }

    /// The project as it looks now, with controls where a recording has them.
    fn shown(&self) -> Project {
        let mut p = self.history.project().clone();
        if let Some((moved, _)) = &self.performance {
            moved.show(&mut p);
        }
        p
    }

    fn plugin_setting(&self, owner: Id, setting: u32) -> Option<Target> {
        let unit = self.rack.unit(owner)?;
        let s = unit.settings.iter().find(|s| s.id == setting && s.automatable)?;
        Some(Target::Plugin { owner, setting, name: s.name.clone(), min: s.min as f32, max: s.max as f32, default: s.value as f32 })
    }

    /// Records everything that is moved while the song plays, from here on.
    pub fn record_moves(&mut self) -> Result<View, String> {
        self.not_taking()?;
        self.set_song(true)?;
        self.release_keys()?;
        self.keep_moves()?;
        self.history.end_gesture();
        let audio = self.audio()?;
        audio.play().map_err(|e| e.to_string())?;
        let at = audio.status.position_ticks();
        self.performance = Some((Performance::default(), at));
        Ok(self.view())
    }

    /// Notes where controls are moved to. Returns whether that is recorded, which it only is while the song plays.
    fn perform(&mut self, moved: Vec<(Target, f32)>) -> Result<bool, String> {
        let Some(status) = self.output.as_ref().map(|(c, _)| c.status.clone()).filter(|s| s.playing()) else { return Ok(false) };
        self.follow_song()?;
        let tick = status.position_ticks();
        let project = self.history.project();
        let Some((performance, _)) = &mut self.performance else { return Ok(false) };
        let mut first = false;
        for (target, position) in moved {
            let Some(before) = project.position_at(&target, tick) else { continue };
            first |= performance.add(target, before, tick, position);
        }
        // Wheels are heard without this, but what moved them before has to stop.
        self.fresh |= first;
        Ok(true)
    }

    /// Puts what was recorded into the project when the song has jumped, so that it is heard the next time around.
    fn follow_song(&mut self) -> Result<bool, String> {
        let Some(status) = self.output.as_ref().map(|(c, _)| c.status.clone()) else { return Ok(false) };
        let Some((_, last)) = &mut self.performance else { return Ok(false) };
        let (now, before) = (status.position_ticks(), *last);
        *last = now;
        // It wanders a little as it is evened out.
        let jumped = now < before - STEP as f64 / 2.0 || now > before + (2 * BAR) as f64;
        if jumped { self.write_moves() } else { Ok(false) }
    }

    fn write_moves(&mut self) -> Result<bool, String> {
        let Some((performance, _)) = &mut self.performance else { return Ok(false) };
        let Some(command) = std::mem::take(performance).keep(self.history.project()) else { return Ok(false) };
        self.history.apply(command, false).map_err(|e| format!("The movements could not be added: {e}"))?;
        self.refresh()?;
        Ok(true)
    }

    /// Ends recording movements, and keeps them. Returns whether there were any.
    pub fn keep_moves(&mut self) -> Result<bool, String> {
        let kept = self.write_moves();
        self.performance = None;
        kept
    }

    pub fn step_history(&mut self, back: bool) -> Result<View, String> {
        // It could change the tempo.
        self.not_taking()?;
        self.keep_moves()?;
        if back { self.history.undo() } else { self.history.redo() };
        self.refresh()
    }

    /// Switches between playing the song and one pattern, from the start.
    pub fn set_song(&mut self, song: bool) -> Result<View, String> {
        if self.song == song {
            return Ok(self.view());
        }
        self.not_taking()?;
        self.record(false)?;
        self.song = song;
        self.refresh()?;
        self.send_loop()?;
        self.seek(self.cycle.filter(|_| song).map_or(0.0, |c| c.0 as f64))?;
        Ok(self.view())
    }

    /// Tells the audio engine what to repeat. A pattern repeats as a whole.
    fn send_loop(&mut self) -> Result<(), String> {
        let cycle = self.cycle.filter(|_| self.song).map(|(a, b)| (a as f64, b as f64));
        self.output.as_mut().map_or(Ok(()), |(c, _)| c.set_loop(cycle)).map_err(|e| e.to_string())
    }

    /// Chooses a part of the song to repeat, and goes to its start unless playing.
    pub fn set_loop(&mut self, range: Option<(u32, u32)>) -> Result<View, String> {
        self.not_taking()?;
        if range.is_some_and(|(a, b)| b > MAX_SONG || b < a.saturating_add(PPQ)) {
            return Err("A loop has to be at least one beat long.".into());
        }
        self.cycle = range;
        self.send_loop()?;
        let playing = self.output.as_ref().is_some_and(|(c, _)| c.status.playing());
        if let (Some((start, _)), true, false) = (range, self.song, playing) {
            self.seek(start as f64)?;
        }
        Ok(self.view())
    }

    pub fn seek(&mut self, tick: f64) -> Result<(), String> {
        self.not_taking()?;
        self.output.as_mut().map_or(Ok(()), |(c, _)| c.seek(tick)).map_err(|e| e.to_string())
    }

    pub fn select(&mut self, pattern: Id) -> Result<View, String> {
        self.pattern = pattern;
        self.refresh()
    }

    pub fn set_focus(&mut self, channel: Id) -> View {
        if self.history.project().channel(channel).is_some() {
            self.focus = Some(channel);
            // They stay where they are on the keyboard.
            if self.wheels != (0.0, 0.0) {
                self.turn_wheels();
            }
        }
        self.view()
    }

    /// Plays the selected sound from the computer keyboard. Returns whether the project changed, as all of these do.
    pub fn type_key(&mut self, pitch: u8, down: bool) -> Result<bool, String> {
        match self.focus {
            Some(channel) if down => self.press(Key::Typed(pitch), channel, pitch, 0.8, None),
            _ => self.let_go(Key::Typed(pitch)),
        }
    }

    /// Hits the pad of a channel, or lets go of it.
    pub fn hit_pad(&mut self, channel: Id, velocity: Option<f32>) -> Result<bool, String> {
        match (velocity, self.history.project().channel(channel)) {
            (Some(v), Some(c)) => {
                let pitch = c.step_pitch();
                self.press(Key::Pad(channel), channel, pitch, v.clamp(0.0, 1.0), None)
            }
            _ => self.let_go(Key::Pad(channel)),
        }
    }

    /// Something done on the keyboard called `from`.
    pub fn midi(&mut self, from: &str, message: Midi) -> Result<bool, String> {
        let done = match message {
            Midi::Note(MidiNote { velocity: None, .. }) => None,
            Midi::Note(n) => Some(Done::Note { channel: n.channel, pitch: n.pitch }),
            Midi::Bend(value) => Some(Done::Bend { value }),
            Midi::Control { channel, number, value } => Some(Done::Control { channel, number, value }),
        };
        if let Some(done) = done {
            let count = self.done.get(from).map_or(0, |d| d.0);
            self.done.insert(from.into(), (count + 1, done));
        }
        if self.devices.off.contains(from) {
            return Ok(false);
        }
        match message {
            Midi::Note(note) => return self.midi_note(from, note),
            Midi::Bend(amount) => {
                self.wheels.0 = amount;
                return self.wheel_turned(|channel| Target::Bend { channel }, amount);
            }
            Midi::Control { channel, number, value } if number != midi::PEDAL && (self.linking.is_some() || self.link(MidiKnob { channel, number }).is_some()) => {
                self.turned.insert(MidiKnob { channel, number }, value);
            }
            Midi::Control { number: midi::WHEEL, value, .. } => {
                self.wheels.1 = value;
                return self.wheel_turned(|channel| Target::Wheel { channel }, value);
            }
            Midi::Control { number: midi::PEDAL, value, .. } => {
                self.pedal = value >= 0.5;
                if !self.pedal {
                    return self.lift_pedal();
                }
            }
            Midi::Control { .. } => {}
        }
        Ok(false)
    }

    fn link(&self, knob: MidiKnob) -> Option<&Target> {
        self.history.project().knobs.iter().find(|l| l.knob == knob).map(|l| &l.target)
    }

    /// The next knob that turns is linked to a control. `None` cancels that.
    pub fn link_knob(&mut self, target: Option<Target>) -> View {
        self.linking = target;
        self.view()
    }

    /// Moves the controls whose knobs turned. They send a lot, so this is done for many messages at a time.
    pub fn turn_knobs(&mut self) -> Result<bool, String> {
        let mut changed = false;
        for (knob, now) in std::mem::take(&mut self.turned) {
            let before = self.knobs.insert(knob, now);
            if let Some(target) = self.linking.take() {
                self.edit(Command::LinkKnob { knob, target }, false)?;
                changed = true;
                continue;
            }
            let Some(target) = self.link(knob).cloned() else { continue };
            let Some(at) = self.position_now(&target) else { continue };
            // One that is being turned keeps hold of its control when a recording starts over.
            let holds = self.performance.is_some() && self.last_turned.as_ref().is_some_and(|(t, when)| t.is(&target) && when.elapsed() < Duration::from_secs(1));
            if !(holds || takes_over(at, before, now)) || at == now {
                continue;
            }
            self.last_turned = Some((target.clone(), Instant::now()));
            // Turning it again later is another step for undo.
            if self.last_turn.replace(Instant::now()).is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                self.history.end_gesture();
            }
            self.edit(Command::TurnControl { target, position: now }, true)?;
            changed = true;
        }
        Ok(changed)
    }

    /// Where a control is now, from 0 to 1.
    fn position_now(&self, target: &Target) -> Option<f32> {
        let project = self.history.project();
        let Some((moved, _)) = &self.performance else { return project.control_position(target) };
        let tick = self.output.as_ref().map_or(0.0, |(c, _)| c.status.position_ticks());
        moved.position(target).or_else(|| project.position_at(target, tick))
    }

    /// Moves the wheels for the selected sound, and records `target` if anything is. Returns whether the project changed.
    fn wheel_turned(&mut self, target: impl Fn(Id) -> Target, value: f32) -> Result<bool, String> {
        self.turn_wheels();
        let Some(channel) = self.focus.filter(|_| self.performance.is_some()) else { return Ok(false) };
        let target = target(channel);
        let position = target.to_position(value);
        self.perform(vec![(target, position)])?;
        if std::mem::take(&mut self.fresh) {
            self.refresh()?;
        }
        Ok(false)
    }

    fn turn_wheels(&mut self) {
        let (bend, wheel) = self.wheels;
        if let (Some(id), Some((c, _))) = (self.focus, &mut self.output) {
            // They move often, so one step that gets lost does not matter.
            let _ = c.wheels(id, bend, wheel);
        }
    }

    /// Ends the notes that only the pedal held.
    fn lift_pedal(&mut self) -> Result<bool, String> {
        let mut changed = false;
        for key in std::mem::take(&mut self.kept) {
            changed |= self.let_go(key)?;
        }
        Ok(changed)
    }

    /// Tells the engine's side of synthesizers outside what plays them.
    pub fn use_externals(&mut self, externals: Externals) {
        if let Some(orders) = self.output.as_mut().and_then(|(c, _)| c.take_orders()) {
            externals.follow(orders);
        }
        let _ = self.send_clock();
        externals.set(self.outside.clone(), self.clocks());
        self.externals = Some(externals);
    }

    /// Ends all notes on synthesizers outside, which would go on without the app.
    pub fn silence_externals(&self) {
        if let Some(e) = &self.externals {
            e.silence();
        }
    }

    fn midi_note(&mut self, from: &str, MidiNote { channel, pitch, velocity }: MidiNote) -> Result<bool, String> {
        let key = Key::Midi(channel, pitch);
        let Some(velocity) = velocity else {
            if self.pedal && self.held.contains_key(&key) {
                self.kept.insert(key);
                return Ok(false);
            }
            return self.let_go(key);
        };
        let mut learned = false;
        let pad = if let Some(hit) = &mut self.pads.learning {
            learned = !hit.contains(&(channel, pitch));
            if learned {
                hit.push((channel, pitch));
            }
            let at = hit.iter().position(|k| *k == (channel, pitch));
            if hit.len() == PADS {
                self.finish_pads(true)?;
            }
            at
        } else {
            self.pads.place((channel, pitch))
        };
        let project = self.history.project();
        let row = pad.and_then(|p| match &self.pads.rows[..] {
            [] => project.channels.iter().filter(|c| !c.timeline).nth(p),
            rows => rows.get(p).and_then(|id| project.channel(*id)),
        });
        let row = row.map(|c| (c.id, c.step_pitch()));
        let changed = match (row, self.focus) {
            (Some((id, pitch)), _) => self.press(key, id, pitch, velocity, Some(from))?,
            // Keys that only might be pads still play the selected sound where there is no row.
            (None, Some(id)) if !learned && (pad.is_none() || self.pads.keys.is_empty()) => self.press(key, id, pitch, velocity, Some(from))?,
            _ => false,
        };
        Ok(changed || learned)
    }

    /// Tells which channels the pads on screen play. A controller that was set up keeps playing them once they are hidden.
    pub fn show_pads(&mut self, rows: Option<Vec<Id>>) -> Result<View, String> {
        self.pads.open = rows.is_some();
        match rows {
            Some(rows) => self.pads.rows = rows,
            None => self.pads.learning = None,
        }
        self.release_keys()
    }

    pub fn load_devices(&mut self, file: Option<PathBuf>) {
        let known = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|t| serde_json::from_slice(&t).ok());
        self.devices = Devices { file, ..known.unwrap_or_default() };
    }

    fn clocks(&self) -> HashSet<String> {
        self.devices.clock.iter().cloned().collect()
    }

    /// Everything that is connected, by name.
    pub fn midi_devices(&self) -> Vec<Device> {
        let keys: BTreeSet<_> = self.keyboards.iter().map(|k| plain(k)).collect();
        let synths: BTreeSet<_> = self.synths.iter().map(String::as_str).collect();
        keys.union(&synths).map(|name| Device {
            name: name.to_string(),
            sends: keys.contains(name),
            plays: synths.contains(name),
            on: !self.devices.off.contains(*name),
            clock: self.devices.clock.contains(*name),
            last: self.done.get(*name).copied(),
        }).collect()
    }

    /// Chooses whether a device's keys and knobs do anything, and whether it follows the tempo.
    pub fn set_midi_device(&mut self, name: String, on: bool, clock: bool) -> Result<View, String> {
        let choose = |list: &mut BTreeSet<String>, yes: bool| if yes { list.insert(name.clone()) } else { list.remove(&name) };
        if choose(&mut self.devices.off, !on) && !on {
            // Nothing would let go of its keys and wheels any more.
            self.pedal = false;
            self.release_keys()?;
            self.wheels = (0.0, 0.0);
            self.turn_wheels();
        }
        choose(&mut self.devices.clock, clock);
        self.send_clock()?;
        if let Some(e) = &self.externals {
            e.set(self.outside.clone(), self.clocks());
        }
        if let Some(file) = &self.devices.file {
            let text = serde_json::to_vec(&self.devices).map_err(|e| e.to_string())?;
            std::fs::write(file, text).map_err(|e| format!("This works now, but it could not be kept: {e}"))?;
        }
        Ok(self.view())
    }

    fn send_clock(&mut self) -> Result<(), String> {
        let on = !self.devices.clock.is_empty();
        self.output.as_mut().map_or(Ok(()), |(c, _)| c.clock(on)).map_err(|e| e.to_string())
    }

    pub fn load_pads(&mut self, file: Option<PathBuf>) {
        let known = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|t| serde_json::from_slice::<Vec<(u8, u8)>>(&t).ok());
        self.pads.keys = known.unwrap_or_default().into_iter().take(PADS).collect();
        self.pads.file = file;
    }

    /// The next notes from a controller tell which pads it has.
    pub fn learn_pads(&mut self) -> View {
        self.pads.learning = Some(vec![]);
        self.view()
    }

    /// Ends setting up a controller, keeping what was hit or leaving it as it was.
    pub fn finish_pads(&mut self, keep: bool) -> Result<View, String> {
        match self.pads.learning.take().filter(|_| keep) {
            Some(keys) => self.set_pads(keys),
            None => Ok(self.view()),
        }
    }

    /// No keys means the notes that most controllers send.
    pub fn set_pads(&mut self, keys: Vec<(u8, u8)>) -> Result<View, String> {
        self.pads.keys = keys;
        if let Some(file) = &self.pads.file {
            let text = serde_json::to_vec(&self.pads.keys).map_err(|e| e.to_string())?;
            std::fs::write(file, text).map_err(|e| format!("The controller works now, but its set-up could not be kept: {e}"))?;
        }
        Ok(self.view())
    }

    /// Channels played since the last call.
    pub fn take_struck(&mut self) -> Vec<Id> {
        std::mem::take(&mut self.struck)
    }

    /// `from` is the MIDI keyboard that it was played on, if any.
    fn press(&mut self, key: Key, channel: Id, pitch: u8, velocity: f32, from: Option<&str>) -> Result<bool, String> {
        self.kept.remove(&key);
        // Something else may already hold this note.
        let same = self.held.iter().filter(|(k, h)| **k == key || (h.channel, h.pitch) == (channel, pitch)).map(|(k, _)| *k).collect::<Vec<_>>();
        let mut changed = false;
        for k in same {
            changed |= self.let_go(k)?;
        }
        // A synthesizer with keys has already played its own notes.
        let sounds = from.is_some() && self.outside.get(&channel).map(|e| e.port.as_str()) == from;
        if !sounds {
            self.audio()?.note_on(channel, pitch, velocity).map_err(|e| e.to_string())?;
        }
        if !self.struck.contains(&channel) {
            self.struck.push(channel);
        }
        let playing = self.output.as_ref().map(|(c, _)| c.status.clone()).filter(|s| self.recording && s.playing());
        let position = playing.map(|s| s.position_ticks());
        self.held.insert(key, Held { channel, pitch, pattern: self.pattern, velocity, since: Instant::now(), position });
        Ok(changed)
    }

    /// Returns whether this added a recorded note.
    fn let_go(&mut self, key: Key) -> Result<bool, String> {
        let Some(held) = self.held.remove(&key) else { return Ok(false) };
        self.audio()?.note_off(held.channel, held.pitch).map_err(|e| e.to_string())?;
        let project = self.history.project();
        let (Some(position), Some(pattern)) = (held.position, project.pattern(held.pattern)) else { return Ok(false) };
        let (limit, snap) = (pattern.steps * STEP, self.tidy.then_some(STEP));
        let swing = project.channel(held.channel).and_then(|c| c.swing).unwrap_or(project.swing);
        let speed = project.tempo / 60.0 * PPQ as f64;
        let ticks = held.since.elapsed().as_secs_f64() * speed;
        let note = Note {
            start: recorded_start(position, swing, snap, limit),
            length: recorded_length(ticks, snap, limit),
            pitch: held.pitch,
            velocity: held.velocity, nudge: 0, roll: 1
        };
        let wait = until_heard(position, note.start, swing, limit);
        // A little longer, because sound is worked out ahead of time in blocks.
        let until = if wait > 0.0 { held.since + Duration::from_secs_f64(wait / speed + 0.05) } else { held.since };
        self.waiting.push(Waiting { until, pattern: held.pattern, channel: held.channel, note });
        self.settle(false)
    }

    /// Adds recorded notes to the project once they have sounded, or all of them now.
    pub fn settle(&mut self, all: bool) -> Result<bool, String> {
        let mut changed = self.follow_song()?;
        let now = Instant::now();
        let (ready, waiting) = std::mem::take(&mut self.waiting).into_iter().partition::<Vec<_>, _>(|w| all || w.until <= now);
        self.waiting = waiting;
        for Waiting { pattern, channel, note, .. } in ready {
            let project = self.history.project();
            // Undoing or deleting the channel meanwhile leaves nowhere to put it.
            let (Some(p), Some(_)) = (project.pattern(pattern), project.channel(channel)) else { continue };
            let mut notes = p.notes.get(&channel).cloned().unwrap_or_default();
            notes.retain(|n| (n.start, n.pitch) != (note.start, note.pitch));
            notes.push(note);
            // As one gesture, a whole take is undone at once.
            self.edit(Command::SetNotes { pattern, channel, notes }, true)?;
            changed = true;
        }
        Ok(changed)
    }

    pub fn release_keys(&mut self) -> Result<View, String> {
        self.kept.clear();
        for key in self.held.keys().copied().collect::<Vec<_>>() {
            self.let_go(key)?;
        }
        self.settle(true)?;
        Ok(self.view())
    }

    /// Arms recording and starts playback, or ends the take and leaves playback running.
    pub fn record(&mut self, on: bool) -> Result<View, String> {
        self.release_keys()?;
        self.keep_moves()?;
        self.history.end_gesture();
        if on {
            self.not_taking()?;
            // Notes are recorded into a pattern, so that is what has to play.
            self.set_song(false)?;
            self.audio()?.play().map_err(|e| e.to_string())?;
        }
        self.recording = on;
        Ok(self.view())
    }

    pub fn set_tidy(&mut self, tidy: bool) -> View {
        self.tidy = tidy;
        self.view()
    }

    pub fn stop(&mut self) -> Result<View, String> {
        self.record(false)?;
        self.audio()?.stop().map_err(|e| e.to_string())?;
        match self.taking.take() {
            Some(taking) => self.finish_take(taking),
            None => Ok(self.view()),
        }
    }

    /// Closes the sound so that it can be opened with other settings.
    pub fn close_sound(&mut self) -> Result<Paused, String> {
        self.not_taking()?;
        self.release_keys()?;
        self.recording = false;
        let position = self.output.as_ref().map_or(0.0, |(c, _)| c.status.position_ticks());
        self.output = None;
        self.hear = None;
        Ok(Paused { position, input: self.input.take().map(|(id, i)| (id, i.side())) })
    }

    /// Continues with newly opened sound, stopped where it was before.
    pub fn use_sound(&mut self, output: Option<(Controller, Output)>, sound: Sound, paused: &Paused) -> Result<View, String> {
        self.audio_error = output.is_none().then(|| "No sound: the output could not be opened. Choose another in Sound settings.".into());
        self.output = output;
        if let (Some(e), Some(orders)) = (&self.externals, self.output.as_mut().and_then(|(c, _)| c.take_orders())) {
            e.follow(orders);
        }
        self.sound = sound;
        self.refresh()?;
        self.send_loop()?;
        if self.output.is_some() {
            self.set_metronome(self.metronome)?;
            self.send_clock()?;
        }
        self.seek(paused.position)?;
        Ok(self.view())
    }

    /// The rate that recordings should have, to match playback.
    pub fn rate(&self) -> u32 {
        self.output.as_ref().map_or(48_000, |(_, o)| o.rate)
    }

    pub fn set_input(&mut self, input: Option<(String, Input)>) -> Result<View, String> {
        self.not_taking()?;
        self.input = input;
        let monitor = self.input.as_mut().and_then(|(_, i)| i.take_monitor());
        if let Ok(a) = self.audio() {
            a.set_input(monitor).map_err(|e| e.to_string())?;
        }
        // Never carried over, because the new input may be next to a speaker.
        self.set_hear(None)
    }

    /// Plays the input back through a mixer track, or through none if `track` is 0.
    pub fn set_hear(&mut self, track: Option<Id>) -> Result<View, String> {
        if track.is_some() && self.input.as_ref().is_some_and(|(id, _)| id.ends_with(".monitor")) {
            return Err("This computer is already playing that sound. Playing it again would build up into a howl.".into());
        }
        self.hear = track.filter(|_| self.input.is_some());
        let hear = self.hear;
        if let Ok(a) = self.audio() {
            a.hear(hear).map_err(|e| e.to_string())?;
        }
        Ok(self.view())
    }

    pub fn set_metronome(&mut self, on: bool) -> Result<View, String> {
        self.audio()?.metronome(on).map_err(|e| e.to_string())?;
        self.metronome = on;
        Ok(self.view())
    }

    /// Records the open input into the song, from the start of the bar at the playhead. With a loop
    /// set, it records that over and over, and each pass is a take.
    pub fn record_audio(&mut self, count_in: bool, nudge: f64) -> Result<View, String> {
        self.not_taking()?;
        self.set_song(true)?;
        self.release_keys()?;
        self.keep_moves()?;
        let status = self.audio()?.status.clone();
        let start = self.cycle.map_or((status.position_ticks() / BAR as f64) as u32 * BAR, |c| c.0);
        if start >= MAX_SONG {
            return Err("There is no room for a recording that late in the song.".into());
        }
        let (_, input) = self.input.as_ref().ok_or("Choose an audio input first.")?;
        input.start(status);
        self.audio()?.record(start as f64, if count_in { BAR / PPQ } else { 0 }).map_err(|e| e.to_string())?;
        let beat = 60.0 / self.history.project().tempo;
        let pass = self.cycle.map(|(a, b)| (b - a, (b - a) as f64 / PPQ as f64 * beat));
        self.taking = Some(Taking { id: self.revision, start, nudge: if nudge.is_finite() { nudge.clamp(-0.5, 0.5) } else { 0.0 }, pass, punch: None });
        Ok(self.view())
    }

    /// Records a part of an audio clip again. The song plays from a bar before, with that part silent.
    pub fn punch_in(&mut self, clip: Id, from: u32, to: u32, nudge: f64) -> Result<View, String> {
        self.not_taking()?;
        let p = self.history.project();
        let c = p.song.clips.iter().find(|c| c.id == clip).ok_or("That clip is gone.")?;
        let Content::Audio(audio) = &c.content else { return Err("Only audio clips can be recorded again.".into()) };
        if audio.fit.is_some() {
            return Err("Set the clip to its original speed first.".into());
        }
        let (start, end) = (c.start, c.start + c.length);
        let (mut from, mut to) = (from.max(start), to.min(end));
        if to < from.saturating_add(STEP) {
            return Err("Mark a part of the clip first: drag along the bar numbers above it.".into());
        }
        // Leave no slivers.
        if from < start + STEP { from = start }
        if to + STEP > end { to = end }
        self.set_song(true)?;
        self.release_keys()?;
        self.keep_moves()?;
        let status = self.audio()?.status.clone();
        let (_, input) = self.input.as_ref().ok_or("Choose an audio input first.")?;
        input.start(status);
        let start = from.saturating_sub(BAR);
        // At the start of the song there is nothing to lead in with, so clicks do.
        let beats = if from < BAR { BAR / PPQ } else { 0 };
        let nudge = if nudge.is_finite() { nudge.clamp(-0.5, 0.5) } else { 0.0 };
        self.taking = Some(Taking { id: self.revision, start, nudge, pass: None, punch: Some((clip, from, to)) });
        let view = self.refresh()?;
        let audio = self.audio()?;
        // The marked part is usually a loop, which must not repeat now.
        audio.set_loop(None).and_then(|()| audio.record(start as f64, beats)).map_err(|e| e.to_string())?;
        Ok(view)
    }

    /// Puts a finished recording on the first lane with room.
    fn finish_take(&mut self, Taking { start, nudge, pass, punch, .. }: Taking) -> Result<View, String> {
        if punch.is_some() {
            self.refresh()?;
            self.send_loop()?;
        }
        // Back to where it began, ready to be heard.
        self.seek(start as f64)?;
        let rate = self.rate();
        let Some((_, input)) = &self.input else { return Ok(self.view()) };
        let lost = input.lost();
        // Stopped during the count-in, or at once.
        let Some(sample) = input.finish(rate, nudge).filter(long_enough) else { return Ok(self.view()) };
        if sample.frames.iter().flatten().all(|x| x.abs() < 1e-4) {
            return Err("The recording was silent, so it was not added. Check the input, and that it is not muted.".into());
        }
        match punch {
            Some(punch) => self.place_punch(sample, start, punch)?,
            None => self.place_recording(sample, start, pass)?,
        };
        if lost {
            return Err("The recording was added, but the computer was too busy and part of the sound may be missing.".into());
        }
        Ok(self.view())
    }

    /// Adds a new version of a part of a clip to the ones it has, and uses it.
    fn place_punch(&mut self, new: dsp::Sample, start: u32, (clip, from, to): Punch) -> Result<View, String> {
        let p = self.history.project();
        let rate = 60.0 / (p.tempo * PPQ as f64);
        let c = p.song.clips.iter().find(|c| c.id == clip && c.start <= from && to <= c.start + c.length);
        let audio = c.and_then(|c| match &c.content { Content::Audio(a) if a.fit.is_none() => Some((a.clone(), c.start)), _ => None });
        let old = audio.and_then(|(a, at)| {
            let channel = p.channel(a.channel)?;
            Some((self.bank.get(&channel.sample.as_ref()?.hash)?, a, at, channel.name.clone()))
        });
        let Some((old, audio, at, name)) = old else {
            // The clip was changed meanwhile. Keep what was recorded all the same.
            return self.place_recording(new, start, None);
        };
        let lead = (from - start) as f64 * rate;
        let Some((sample, offset, takes)) = add_version(&old, &audio, (from - at) as f64 * rate, (to - from) as f64 * rate, &new, lead) else {
            return Ok(self.view());
        };
        let seconds = sample.frames.len() as f64 / sample.rate as f64;
        let name = if name.ends_with(" part") { name } else { format!("{name} part") };
        let sample = self.bank.add(&name, sample);
        self.edit(Command::PunchIn { clip, from, to, name, sample, seconds, offset, takes }, false)
    }

    fn place_recording(&mut self, sample: dsp::Sample, start: u32, pass: Option<(u32, f64)>) -> Result<View, String> {
        let takes = self.history.project().channels.iter().filter_map(|c| c.name.strip_prefix("Recording ")?.parse::<u32>().ok());
        let name = format!("Recording {}", takes.max().unwrap_or(0) + 1);
        // Where it was heard, so that it sounds the same.
        let track = self.hear.filter(|t| *t != 0);
        match pass {
            Some((length, take_seconds)) => {
                let seconds = sample.frames.len() as f64 / sample.rate as f64;
                let (take, count) = count_takes(seconds, take_seconds, 60.0 / self.history.project().tempo);
                let sample = self.bank.add(&name, sample);
                self.edit(Command::AddTakes { name, sample, seconds, take_seconds, count, take, start, length, track }, false)
            }
            None => self.place_audio(name, sample, false, None, start, track),
        }
    }

    /// Whether audio is being recorded.
    pub fn taking(&self) -> bool {
        self.taking.is_some()
    }

    /// Copies what an unfinished recording has gained since `stored` was last asked, which says how
    /// many frames of a recording are already stored.
    pub fn recording(&self, stored: impl Fn(u64) -> usize) -> Option<(u64, Recording, Vec<dsp::Frame>)> {
        let (t, (_, input)) = (self.taking.as_ref()?, self.input.as_ref()?);
        let (frames, skip) = input.copy(stored(t.id), self.rate(), t.nudge)?;
        Some((t.id, Recording { rate: input.rate(), skip, start: t.start, pass: t.pass, punch: t.punch }, frames))
    }

    /// Plays a channel, or just one of its layers, even if that is muted.
    pub fn preview_channel(&mut self, channel: Id, pitch: u8, layer: Option<usize>) -> Result<(), String> {
        let mut channel = self.history.project().channel(channel).cloned().ok_or("That sound is gone.")?;
        if channel.plugin.is_some() {
            return match self.rack.trouble().get(&channel.id) {
                None => self.audio()?.tap(channel.id, pitch).map_err(|e| e.to_string()),
                Some(Trouble::Opening) => Err(format!("{} is still opening.", channel.name)),
                Some(_) => Err(format!("{} is not working.", channel.name)),
            };
        }
        if let Some(e) = &channel.external {
            if !self.synths.contains(&e.port) {
                return Err(format!("{} is not connected.", e.port));
            }
            return self.audio()?.tap(channel.id, pitch).map_err(|e| e.to_string());
        }
        if let Some(i) = &channel.instrument {
            let i = self.bank.instrument(&i.path).ok_or("This instrument's files are missing.")?;
            return self.audio()?.preview_instrument(i, pitch).map_err(|e| e.to_string());
        }
        if let Some(s) = channel.synth {
            return self.audio()?.preview_synth(s, pitch).map_err(|e| e.to_string());
        }
        if let Some(layer) = layer {
            channel.shape.muted = layer != 0;
            for (i, l) in channel.layers.iter_mut().enumerate() {
                l.shape.muted = layer != i + 1;
            }
        }
        if channel.samples().all(|(r, _)| self.bank.get(&r.hash).is_none()) {
            return Err("This channel has no sound loaded.".into());
        }
        let layers = engine::layers(&channel, &&self.bank);
        self.audio()?.preview_layers(layers, pitch).map_err(|e| e.to_string())
    }

    pub fn preview(&mut self, path: &Path, sample: dsp::Sample) -> Result<(), String> {
        let r = self.bank.add(&file_name(path), sample);
        let sample = self.bank.get(&r.hash).ok_or("sample was not stored")?;
        self.audio()?.preview(sample, model::ROOT_PITCH).map_err(|e| e.to_string())
    }

    pub fn add_sample(&mut self, path: &Path, sample: dsp::Sample) -> Result<View, String> {
        let name = file_name(path);
        let sample = Some(self.bank.add(&name, sample));
        self.edit(Command::AddChannel { name, sample }, false)
    }

    /// Plays a part of a sample, in seconds.
    pub fn hear_piece(&mut self, hash: &str, from: f64, to: f64) -> Result<(), String> {
        let sample = self.bank.get(hash).ok_or("This sound's file is missing.")?;
        self.hear(dsp::chop::piece(&sample, from, to))
    }

    /// The sounds that have to be stretched again to last as long as they should at a tempo.
    pub fn to_stretch(&self, bpm: f64) -> Result<Vec<Stretch>, String> {
        self.not_taking()?;
        if !(20.0..=400.0).contains(&bpm) {
            return Err(model::EditError::Range("tempo").to_string());
        }
        let mut all: Vec<Stretch> = vec![];
        for (sound, _) in self.history.project().channels.iter().flat_map(|c| c.samples()) {
            let Some(made) = &sound.made else { continue };
            let (Some(ticks), Some(original)) = (made.ticks, self.bank.get(&made.from)) else { continue };
            let length = dsp::edit::length_for(ticks, &made.edit, &original, bpm);
            if (length - made.edit.length).abs() > 1e-5 && !all.iter().any(|s| s.sound == *sound) {
                all.push(Stretch { sound: sound.clone(), edit: Edit { length, ..made.edit.clone() }, original });
            }
        }
        Ok(all)
    }

    /// Changes the tempo, and the sounds with it. Gives the work back if the project needs other ones by now.
    pub fn retime(&mut self, bpm: f64, work: &[Stretch], made: &mut Vec<dsp::Sample>) -> Result<Option<View>, String> {
        let now = self.to_stretch(bpm)?;
        if now.len() != work.len() || now.iter().zip(work).any(|(a, b)| a.sound != b.sound || a.edit != b.edit) {
            return Ok(None);
        }
        let sounds = now.into_iter().zip(made.drain(..)).map(|(s, sample)| {
            let seconds = sample.frames.len() as f64 / sample.rate.max(1) as f64;
            let made = s.sound.made.clone().map(|m| Box::new(Made { edit: s.edit, ..*m }));
            let to = SampleRef { made, ..self.bank.add(&s.sound.name, sample) };
            Stretched { from: s.sound, to, seconds }
        }).collect();
        self.edit(Command::Retime { bpm, sounds }, false).map(Some)
    }

    /// Puts a changed sound where the one before was. `from` is the hash of the original.
    pub fn edit_sound(&mut self, place: Place, from: String, name: &str, edit: Edit, ticks: Option<f64>, sound: Option<dsp::Sample>) -> Result<View, String> {
        self.not_taking()?;
        let original = self.bank.get(&from).ok_or("This sound's file is missing.")?;
        let seconds = |s: &dsp::Sample| s.frames.len() as f64 / s.rate.max(1) as f64;
        // Without any changes it is the original again.
        let (seconds, sample) = match sound {
            Some(s) if s.frames.is_empty() => return Err("Nothing would be left of this sound.".into()),
            Some(s) => {
                let seconds = seconds(&s);
                let made = Some(Box::new(Made { from, edit, ticks }));
                (seconds, SampleRef { made, ..self.bank.add(name, s) })
            }
            None => (seconds(&original), SampleRef { hash: from, name: name.into(), made: None }),
        };
        match place {
            Place::Layer { channel, layer } => self.edit(Command::EditSound { channel, layer, sample }, false),
            Place::Clip(clip) => {
                let fit = ticks.map(|t| t.round() as u32);
                let old = self.history.project().song.clips.iter().find(|c| c.id == clip).ok_or("That clip is gone.")?;
                let ticks = seconds * self.history.project().tempo / 60.0 * PPQ as f64;
                let whole = fit.unwrap_or(((ticks / STEP as f64 - 1e-3).ceil().max(1.0) as u32).saturating_mul(STEP));
                // A loop that was drawn out keeps its length.
                let looped = fit.is_some() && matches!(&old.content, Content::Audio(a) if a.fit.is_some_and(|f| old.length > f));
                let length = if looped { old.length.max(whole) } else { whole }.min(MAX_SONG.saturating_sub(old.start));
                self.edit(Command::EditClip { clip, sample, seconds, fit, length }, false)
            }
        }
    }

    pub fn hear(&mut self, sample: dsp::Sample) -> Result<(), String> {
        let piece = Arc::new(sample);
        // Kept for a while, because the audio thread must not be the one to free them.
        self.pieces.push(piece.clone());
        if self.pieces.len() > 16 {
            self.pieces.remove(0);
        }
        self.audio()?.preview(piece, model::ROOT_PITCH).map_err(|e| e.to_string())
    }

    /// How to make the pieces between cuts, in seconds, so that the whole loop lasts some bars at any tempo.
    pub fn following_pieces(&self, hash: &str, cuts: &[f64], bars: u32) -> Result<Vec<(Arc<dsp::Sample>, Made)>, String> {
        let sample = self.bank.get(hash).ok_or("This sound's file is missing.")?;
        let whole = sample.frames.len() as f64 / sample.rate.max(1) as f64;
        let tempo = self.history.project().tempo;
        cuts.iter().enumerate().map(|(i, &from)| {
            let to = cuts.get(i + 1).copied();
            let ticks = (to.unwrap_or(whole) - from) / whole * (bars * BAR) as f64;
            let part = Edit { from, to, ..Edit::default() };
            let edit = Edit { length: dsp::edit::length_for(ticks, &part, &sample, tempo), ..part };
            edit.check().map_err(|_| "These cuts are too close together.")?;
            Ok((sample.clone(), Made { from: hash.into(), edit, ticks: Some(ticks) }))
        }).collect()
    }

    /// Makes a row of each piece between cuts, in seconds. With `bars`, lays them out in the current pattern as a loop of that length.
    /// `made` has the pieces if they were already rendered.
    pub fn chop(&mut self, hash: &str, name: &str, cuts: &[f64], bars: Option<u32>, mute: Option<Id>, made: Option<Vec<(dsp::Sample, Made)>>) -> Result<View, String> {
        let sample = self.bank.get(hash).ok_or("This sound's file is missing.")?;
        let whole = sample.frames.len() as f64 / sample.rate as f64;
        if cuts.is_empty() || cuts.len() > model::MAX_PIECES || !cuts.is_sorted_by(|a, b| a + 0.01 <= *b) || cuts[0] < 0.0 || cuts[cuts.len() - 1] >= whole {
            return Err("These cuts are too close together.".into());
        }
        let ends = cuts[1..].iter().copied().chain([whole]);
        let pieces = match made {
            Some(made) => made.into_iter().enumerate().map(|(i, (s, m))| SampleRef { made: Some(Box::new(m)), ..self.bank.add(&format!("{name} {}", i + 1), s) }).collect(),
            None => cuts.iter().zip(ends).enumerate().map(|(i, (from, to))| self.bank.add(&format!("{name} {}", i + 1), dsp::chop::piece(&sample, *from, to))).collect(),
        };
        let layout = bars.map(|bars| {
            let length = bars * BAR;
            Layout { pattern: self.pattern, length, starts: cuts.iter().map(|c| (c / whole * length as f64) as u32).collect() }
        });
        self.edit(Command::AddPieces { name: name.into(), pieces, mute: mute.filter(|_| layout.is_some()), layout }, false)
    }

    pub fn instrument(&self, path: &Path) -> Option<Arc<Instrument>> {
        self.bank.instrument(&path.to_string_lossy())
    }

    /// Instruments that were only heard make room for it.
    pub fn keep_instrument(&mut self, path: &Path, instrument: Instrument) {
        let bank = &mut self.bank;
        self.heard.retain(|p| !bank.forget_instrument(p));
        self.bank.add_instrument(&path.to_string_lossy(), instrument);
    }

    /// Plays an instrument that is already loaded, on `channel` or a new one.
    pub fn use_instrument(&mut self, path: &Path, channel: Option<Id>) -> Result<View, String> {
        self.release_keys()?;
        let loaded = self.instrument(path).ok_or("That instrument is not loaded.")?;
        let name = loaded.name.clone().or_else(|| library::program_name(&path.to_string_lossy()).map(Into::into)).unwrap_or_else(|| file_name(path));
        let instrument = model::Instrument { path: path.to_string_lossy().into_owned(), name, key: loaded.usual_key() };
        self.edit(match channel {
            Some(channel) => Command::SetInstrument { channel, instrument },
            None => Command::AddInstrument { instrument },
        }, false)
    }

    /// Whether the project plays something whose path starts like this.
    pub fn plays_from(&self, start: &str) -> bool {
        self.history.project().channels.iter().filter_map(|c| c.instrument.as_ref()).any(|i| i.path.starts_with(start))
    }

    /// The instruments that the project needs from a place, and that are not loaded.
    pub fn lost_from(&self, start: &str) -> Vec<PathBuf> {
        let used = self.history.project().channels.iter().filter_map(|c| c.instrument.as_ref());
        used.filter(|i| i.path.starts_with(start) && self.bank.instrument(&i.path).is_none()).map(|i| PathBuf::from(&i.path)).collect()
    }

    /// Lets the project play instruments that were loaded after it was opened.
    pub fn found_instruments(&mut self) {
        if let Err(e) = self.refresh() {
            eprintln!("the found instruments cannot be heard: {e}");
        }
    }

    /// What goes through an EQ, or `None` to stop looking.
    pub fn spectra(&mut self, watch: Option<engine::Watch>) -> Result<Option<engine::Spectra>, String> {
        let Ok(c) = self.audio() else { return Ok(None) };
        c.watch(watch).map_err(|e| e.to_string())?;
        Ok(watch.map(|_| c.spectra()))
    }

    /// `fresh` says that it was loaded only for this.
    pub fn hear_instrument(&mut self, path: &Path, fresh: bool) -> Result<(), String> {
        if fresh {
            self.heard.insert(path.to_string_lossy().into_owned());
        }
        let i = self.instrument(path).ok_or("That instrument is not loaded.")?;
        let key = i.usual_key();
        self.audio()?.preview_instrument(i, key).map_err(|e| e.to_string())
    }

    /// Changes what a channel plays to a file.
    pub fn replace_sound(&mut self, channel: Id, path: &Path, sample: dsp::Sample) -> Result<View, String> {
        // A key held down would otherwise keep the old sound going.
        self.release_keys()?;
        let name = file_name(path);
        let sample = self.bank.add(&name, sample);
        self.edit(Command::ReplaceSound { channel, name, sample }, false)
    }

    /// Stacks a file on what a channel already plays.
    pub fn add_layer(&mut self, channel: Id, path: &Path, sample: dsp::Sample) -> Result<View, String> {
        let sample = self.bank.add(&file_name(path), sample);
        self.edit(Command::AddLayer { channel, sample }, false)
    }

    /// Puts a file on the timeline, fitted to the tempo if it is close to a whole number of bars.
    pub fn add_audio(&mut self, path: &Path, sample: dsp::Sample, lane: Option<usize>, start: u32) -> Result<View, String> {
        if sample.frames.is_empty() {
            return Err("That file has no sound in it.".into());
        }
        self.place_audio(file_name(path), sample, true, lane, start, None)
    }

    fn place_audio(&mut self, name: String, sample: dsp::Sample, may_fit: bool, lane: Option<usize>, start: u32, track: Option<Id>) -> Result<View, String> {
        let seconds = sample.frames.len() as f64 / sample.rate.max(1) as f64;
        let tempo = self.history.project().tempo;
        let fit = guess_fit(seconds, tempo).filter(|_| may_fit);
        let steps = (seconds * tempo / 60.0 * PPQ as f64 / STEP as f64).ceil().max(1.0) as u32;
        let length = fit.unwrap_or(steps.saturating_mul(STEP)).min(MAX_SONG.saturating_sub(start));
        let sample = self.bank.add(&name, sample);
        self.edit(Command::AddAudio { name, sample, seconds, fit, lane, start, length, track }, false)
    }

    /// Copies what an export needs.
    pub fn export(&self) -> crate::export::Job {
        let project = self.history.project().clone();
        crate::export::Job { project, bank: self.bank.clone(), pattern: self.pattern, plugins: self.rack.catalogue() }
    }

    pub fn sample(&self, hash: &str) -> Option<Arc<dsp::Sample>> {
        self.bank.get(hash)
    }

    fn replace(&mut self, project: Project, path: Option<PathBuf>) -> Result<View, String> {
        self.held.clear();
        self.waiting.clear();
        self.performance = None;
        self.recording = false;
        if self.taking.take().is_some()
            && let Some((_, input)) = &self.input
        {
            input.cancel();
        }
        self.song = false;
        self.cycle = None;
        self.send_loop()?;
        self.focus = None;
        if let Ok(a) = self.audio() {
            a.stop().map_err(|e| e.to_string())?;
        }
        self.pattern = project.patterns.first().map_or(1, |p| p.id);
        self.saved = project.clone();
        self.history = History::new(project);
        self.path = path;
        self.not_opened = None;
        self.refresh()
    }

    pub fn reset(&mut self, demo: bool) -> Result<View, String> {
        let p = if demo {
            project::demo(&mut self.bank).map_err(|e| e.to_string())?
        } else {
            project::starter(&mut self.bank).map_err(|e| e.to_string())?
        };
        self.replace(p, None)
    }

    pub fn open(&mut self, path: PathBuf) -> Result<View, String> {
        if !path.join("project.json").exists() {
            return Err("That folder is not a project: it has no project.json.".into());
        }
        let (p, _) = project::load(&path, &mut self.bank).map_err(|e| e.to_string())?;
        self.replace(p, Some(path))
    }

    /// Opens the project named on the command line, or explains why not.
    pub fn open_first(&mut self, path: PathBuf) {
        let name = path.display().to_string();
        if let Err(e) = self.open(path) {
            self.not_opened = Some(format!("{name} was not opened. {e}"));
        }
    }

    /// Saves, and keeps this state as a version.
    pub fn save(&mut self, path: PathBuf, name: Option<&str>) -> Result<View, String> {
        self.write_moves()?;
        let project = self.history.project();
        project::save(&path, project, &self.bank).map_err(|e| e.to_string())?;
        let version = project::add_version(&path, project, name);
        self.saved = project.clone();
        self.path = Some(path);
        version.map_err(|e| format!("The project was saved, but no version was kept: {e}"))?;
        Ok(self.view())
    }

    pub fn save_version(&mut self, name: &str) -> Result<View, String> {
        let path = self.path.clone().ok_or("Save the project first.")?;
        self.save(path, Some(name))
    }

    pub fn versions(&self) -> Result<Vec<Version>, String> {
        self.path.as_deref().map_or(Ok(vec![]), project::versions).map_err(|e| e.to_string())
    }

    /// Goes back to a version, as an edit that can be undone.
    pub fn restore_version(&mut self, id: &str) -> Result<View, String> {
        self.not_taking()?;
        let path = self.path.clone().ok_or("Save the project first.")?;
        let project = project::load_version(&path, id, &mut self.bank).map_err(|e| e.to_string())?;
        self.record(false)?;
        self.history.replace(project);
        self.refresh()
    }

    pub fn set_unsaved(&mut self, found: Vec<Unsaved>) {
        self.unsaved = (0..).zip(found).collect();
    }

    pub fn unsaved(&self) -> Vec<Found> {
        let found = |(id, u): &(u32, Unsaved)| Found { id: *id, time: u.time, path: u.path.clone(), project: u.project.clone(), recording: u.recorded_seconds() };
        self.unsaved.iter().map(found).collect()
    }

    /// Removes one piece of found work from the list, leaving its files alone.
    pub fn take_unsaved(&mut self, id: u32) -> Result<Unsaved, String> {
        let at = self.unsaved.iter().position(|u| u.0 == id).ok_or("That work is no longer available.")?;
        Ok(self.unsaved.remove(at).1)
    }

    /// Opens found work with its changes still unsaved. The caller deletes it once it is stored again.
    pub fn recover(&mut self, id: u32) -> Result<Unsaved, String> {
        let at = self.unsaved.iter().position(|u| u.0 == id).ok_or("That work is no longer available.")?;
        let work = &self.unsaved[at].1;
        work.load(&mut self.bank).map_err(|e| e.to_string())?;
        // If the saved project is gone or damaged, saving asks for a new place.
        let saved = work.path.clone().and_then(|p| Some((project::load(&p, &mut self.bank).ok()?.0, p)));
        let (saved, path) = saved.map_or((Project::default(), None), |(s, p)| (s, Some(p)));
        self.replace(work.project.clone(), path)?;
        self.saved = saved;
        let work = &self.unsaved[at].1;
        if let Some(r) = work.recording.clone() {
            let failed = |e: String| format!("The project is back, but not the recording that was in progress. {e}");
            let frames = skip_frames(work.sound().map_err(|e| failed(e.to_string()))?, r.skip);
            let sample = dsp::Sample { rate: r.rate, frames };
            if long_enough(&sample) {
                match r.punch {
                    Some(punch) => self.place_punch(sample, r.start, punch),
                    None => self.place_recording(sample, r.start, r.pass),
                }.map_err(failed)?;
            }
        }
        self.take_unsaved(id)
    }

    /// Copies what is needed to store unsaved changes, if there are any.
    pub fn unsaved_changes(&self) -> Option<(Project, Option<PathBuf>, Bank)> {
        self.dirty().then(|| (self.history.project().clone(), self.path.clone(), self.bank.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_settings_survive_a_restart_and_damage() {
        let folder = std::env::temp_dir().join(format!("sound-settings-{}", std::process::id()));
        let file = folder.join("sound.json");
        assert_eq!(Sound::load(&file), Sound::default());
        let sound = Sound { output: Some("pipewire:headphones".into()), buffer: 64 };
        sound.save(&file).unwrap();
        assert_eq!(Sound::load(&file), sound);
        for (text, expected) in [("{\"buffer\": 0}", 32), ("{\"buffer\": 99999999}", 4096), ("{\"buf", 256), ("{}", 256)] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(Sound::load(&file), Sound { output: None, buffer: expected }, "{text}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn knobs_take_over_without_a_jump() {
        assert!(!takes_over(0.5, None, 0.9) && !takes_over(0.5, Some(0.9), 0.8));
        assert!(takes_over(0.5, Some(0.9), 0.4) && takes_over(0.5, Some(0.1), 0.6), "turned past it");
        assert!(takes_over(0.5, None, 0.52), "already there");
        assert!(takes_over(0.5, Some(0.5), 0.9), "it moved it last, however fast it turns");
    }

    #[test]
    fn passes_are_counted_as_takes() {
        assert_eq!(count_takes(8.5, 4.0, 0.6), (1, 2));
        assert_eq!(count_takes(9.0, 4.0, 0.6), (1, 3));
        assert_eq!(count_takes(7.99, 4.0, 0.6), (1, 2));
        assert_eq!(count_takes(2.0, 4.0, 0.6), (0, 1));
        assert_eq!(count_takes(0.1, 4.0, 0.6), (0, 1));
    }

    #[test]
    fn a_part_recorded_again_keeps_the_old_versions() {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // Ten seconds whose value is the time, at a lower rate than the new sound.
        let old = dsp::Sample { rate: 500, frames: (0..5000).map(|i| [i as f32 / 500.0; 2]).collect() };
        let audio = Audio { channel: 1, seconds: 10.0, offset: 1.0, fit: None, takes: None };
        // The part is from 3 to 5 seconds of the old sound. The new one starts a second before it.
        let new = |seconds: usize| dsp::Sample { rate: 1000, frames: (0..seconds * 1000).map(|i| [100.0 + i as f32 / 1000.0; 2]).collect() };
        let (s, offset, t) = add_version(&old, &audio, 2.0, 2.0, &new(4), 1.0).unwrap();
        assert_eq!((offset, t.seconds, t.count, t.parts.clone()), (0.02, 2.04, 2, vec![Part { from: 0.0, take: 1 }]));
        assert_eq!((s.rate, s.frames.len()), (1000, 4080));
        assert!(near(s.frames[20][0], 3.0) && near(s.frames[1020][0], 4.0) && near(s.frames[2040 + 20][0], 101.0));

        // Again, stopping halfway: the version used before carries on.
        let again = Audio { channel: 1, seconds: 4.08, offset, fit: None, takes: Some(t) };
        let (s, offset, t) = add_version(&s, &again, 0.0, 2.0, &new(2), 1.0).unwrap();
        assert_eq!((offset, t.seconds, t.count), (0.02, 2.04, 3));
        assert_eq!(t.parts.iter().map(|p| p.take).collect::<Vec<_>>(), [2, 1]);
        assert!((t.parts[1].from - 1.02).abs() < 1e-9);
        assert!([(20, 3.0), (2060, 101.0), (4100, 101.0), (5000, 101.9)].iter().all(|(i, x)| near(s.frames[*i][0], *x)));

        // Stopped before it began.
        assert!(add_version(&old, &audio, 2.0, 2.0, &new(1), 1.0).is_none());
    }

    #[test]
    fn loops_near_the_tempo_are_fitted_and_other_sounds_are_not() {
        // Two bars at 90 BPM last 5.33 seconds.
        assert_eq!(guess_fit(5.33, 90.0), Some(2 * BAR));
        // Two bars played at 95 BPM.
        assert_eq!(guess_fit(480.0 / 95.0, 90.0), Some(2 * BAR));
        assert_eq!(guess_fit(4.0, 90.0), None);
        assert_eq!(guess_fit(0.3, 90.0), None);
        assert_eq!(guess_fit(0.0, 90.0), None);
    }
}
