use dsp::instrument::Instrument;
use engine::device::{self, Output};
use engine::record::{Input, Side, skip_frames};
use engine::{Controller, Plan, Scene};
use model::{BAR, Command, History, Id, MAX_SONG, MAX_TAKES, Note, PPQ, Project, STEP, recorded_length, recorded_start};
use project::{Bank, Recording, Unsaved, Version};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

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

/// A key being held down.
struct Held {
    channel: Id,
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
}

pub struct Session {
    pub history: History,
    pub output: Option<(Controller, Output)>,
    pub sound: Sound,
    /// Benchmarks make no sound.
    pub silent: bool,
    pub path: Option<PathBuf>,
    audio_error: Option<String>,
    bank: Bank,
    pattern: Id,
    /// Whether the song plays, rather than the current pattern.
    pub song: bool,
    /// The channel that keyboards play.
    focus: Option<Id>,
    held: HashMap<u8, Held>,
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
    cycle: Option<(u32, u32)>,
    input: Option<String>,
    hear: Option<Id>,
    metronome: bool,
    tidy: bool,
    keyboards: Vec<String>,
    can_undo: bool,
    can_redo: bool,
    dirty: bool,
    sound: Sound,
    path: Option<PathBuf>,
    missing: Vec<String>,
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

fn file_name(path: &Path) -> String {
    path.file_stem().map_or("Sample".into(), |n| n.to_string_lossy().into_owned())
}

impl Session {
    pub fn new(silent: bool, demo: bool, sound: Sound) -> Result<Self, String> {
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
            history: History::default(), output, sound, silent, path: None, audio_error, bank: Bank::default(), pattern: 1,
            song: false, focus: None, held: HashMap::new(), recording: false, input: None, taking: None, hear: None, cycle: None, metronome: false,
            tidy: true, keyboards: vec![],
            saved: Project::default(), unsaved: vec![], unprotected: None, not_opened: None, revision: 0,
        };
        s.reset(demo)?;
        Ok(s)
    }

    pub fn audio(&mut self) -> Result<&mut Controller, String> {
        self.output.as_mut().map(|(c, _)| c).ok_or_else(|| "No audio device is available.".into())
    }

    /// Whether closing now would lose something.
    pub fn dirty(&self) -> bool {
        self.taking.is_some() || self.changed()
    }

    fn changed(&self) -> bool {
        *self.history.project() != self.saved
    }

    /// Refuses things that would spoil a recording.
    fn not_taking(&self) -> Result<(), String> {
        if self.taking.is_some() { Err("Stop recording first.".into()) } else { Ok(()) }
    }

    pub fn view(&mut self) -> View {
        self.revision += 1;
        let refs = self.history.project().channels.iter().flat_map(|c| c.samples()).map(|(r, _)| r);
        let lost = self.history.project().channels.iter().filter_map(|c| c.instrument.as_ref()).filter(|i| self.bank.instrument(&i.path).is_none());
        let missing = refs.filter(|r| self.bank.get(&r.hash).is_none()).map(|r| r.name.clone()).chain(lost.map(|i| i.name.clone())).collect();
        View {
            project: self.history.project().clone(),
            pattern: self.pattern,
            song: self.song,
            focus: self.focus,
            recording: self.recording,
            taking: self.taking.as_ref().map(|t| t.start),
            cycle: self.cycle,
            input: self.input.as_ref().map(|i| i.0.clone()),
            hear: self.hear,
            metronome: self.metronome,
            tidy: self.tidy,
            keyboards: self.keyboards.clone(),
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
            dirty: self.changed(),
            sound: self.sound.clone(),
            path: self.path.clone(),
            missing,
            audio_error: self.audio_error.clone(),
            warning: self.unprotected.clone().or(self.not_opened.clone()),
            unsaved: self.unsaved.len(),
            revision: self.revision,
        }
    }

    /// Sends the current project to the audio engine.
    fn refresh(&mut self) -> Result<View, String> {
        let p = self.history.project();
        if p.pattern(self.pattern).is_none() {
            self.pattern = p.patterns.first().map_or(1, |p| p.id);
        }
        if self.focus.is_none_or(|id| p.channel(id).is_none()) {
            self.focus = p.channels.iter().find(|c| c.synth.is_some()).or(p.channels.iter().find(|c| !c.timeline)).map(|c| c.id);
        }
        // The engine does the same when a track is gone.
        self.hear = self.hear.map(|t| if p.track(t).is_some_and(|t| !t.shared) { t } else { 0 });
        let scene = if self.song { Scene::Song } else { Scene::Pattern(self.pattern) };
        if let (Some(plan), Some((c, _))) = (Plan::compile(p, scene, &self.bank), &mut self.output) {
            c.set_plan(plan).map_err(|e| e.to_string())?;
        }
        Ok(self.view())
    }

    pub fn edit(&mut self, command: Command, gesture: bool) -> Result<View, String> {
        if matches!(command, Command::SetTempo { .. }) {
            self.not_taking()?;
        }
        self.history.apply(command, gesture).map_err(|e| e.to_string())?;
        self.refresh()
    }

    pub fn step_history(&mut self, back: bool) -> Result<View, String> {
        // It could change the tempo.
        self.not_taking()?;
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
        }
        self.view()
    }

    pub fn note_on(&mut self, pitch: u8, velocity: f32) -> Result<(), String> {
        let Some(channel) = self.focus else { return Ok(()) };
        // A second keyboard may press a key that is already down.
        self.note_off(pitch)?;
        self.audio()?.note_on(channel, pitch, velocity).map_err(|e| e.to_string())?;
        let playing = self.output.as_ref().map(|(c, _)| c.status.clone()).filter(|s| self.recording && s.playing());
        let position = playing.map(|s| s.position_ticks());
        self.held.insert(pitch, Held { channel, pattern: self.pattern, velocity, since: Instant::now(), position });
        Ok(())
    }

    /// Returns whether this added a recorded note.
    pub fn note_off(&mut self, pitch: u8) -> Result<bool, String> {
        let Some(held) = self.held.remove(&pitch) else { return Ok(false) };
        self.audio()?.note_off(held.channel, pitch).map_err(|e| e.to_string())?;
        let project = self.history.project();
        let (Some(position), Some(pattern)) = (held.position, project.pattern(held.pattern)) else { return Ok(false) };
        // Undoing or deleting the channel mid-note leaves nowhere to put it.
        if project.channel(held.channel).is_none() {
            return Ok(false);
        }
        let (limit, snap) = (pattern.steps * STEP, self.tidy.then_some(STEP));
        let ticks = held.since.elapsed().as_secs_f64() * project.tempo / 60.0 * PPQ as f64;
        let note = Note {
            start: recorded_start(position, project.swing, snap, limit),
            length: recorded_length(ticks, snap, limit),
            pitch,
            velocity: held.velocity,
        };
        let mut notes = pattern.notes.get(&held.channel).cloned().unwrap_or_default();
        notes.retain(|n| (n.start, n.pitch) != (note.start, note.pitch));
        notes.push(note);
        // As one gesture, a whole take is undone at once.
        self.edit(Command::SetNotes { pattern: held.pattern, channel: held.channel, notes }, true)?;
        Ok(true)
    }

    pub fn release_keys(&mut self) -> Result<View, String> {
        for pitch in self.held.keys().copied().collect::<Vec<_>>() {
            self.note_off(pitch)?;
        }
        Ok(self.view())
    }

    /// Arms recording and starts playback, or ends the take and leaves playback running.
    pub fn record(&mut self, on: bool) -> Result<View, String> {
        self.release_keys()?;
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
        self.sound = sound;
        self.refresh()?;
        self.send_loop()?;
        if self.output.is_some() {
            self.set_metronome(self.metronome)?;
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
        self.taking = Some(Taking { id: self.revision, start, nudge: if nudge.is_finite() { nudge.clamp(-0.5, 0.5) } else { 0.0 }, pass });
        Ok(self.view())
    }

    /// Puts a finished recording on the first lane with room.
    fn finish_take(&mut self, Taking { start, nudge, pass, .. }: Taking) -> Result<View, String> {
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
        self.place_recording(sample, start, pass)?;
        if lost {
            return Err("The recording was added, but the computer was too busy and part of the sound may be missing.".into());
        }
        Ok(self.view())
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
        Some((t.id, Recording { rate: input.rate(), skip, start: t.start, pass: t.pass }, frames))
    }

    /// Plays a channel, or just one of its layers, even if that is muted.
    pub fn preview_channel(&mut self, channel: Id, pitch: u8, layer: Option<usize>) -> Result<(), String> {
        let mut channel = self.history.project().channel(channel).cloned().ok_or("That sound is gone.")?;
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

    pub fn instrument(&self, path: &Path) -> Option<Arc<Instrument>> {
        self.bank.instrument(&path.to_string_lossy())
    }

    pub fn keep_instrument(&mut self, path: &Path, instrument: Instrument) {
        self.bank.add_instrument(&path.to_string_lossy(), instrument);
    }

    /// Plays an instrument that is already loaded, on `channel` or a new one.
    pub fn use_instrument(&mut self, path: &Path, channel: Option<Id>) -> Result<View, String> {
        self.release_keys()?;
        let key = self.instrument(path).ok_or("That instrument is not loaded.")?.usual_key();
        let instrument = model::Instrument { path: path.to_string_lossy().into_owned(), name: library::program_name(&path.to_string_lossy()).map_or_else(|| file_name(path), Into::into), key };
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

    pub fn hear_instrument(&mut self, path: &Path) -> Result<(), String> {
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
        crate::export::Job { project, bank: self.bank.clone(), pattern: self.pattern }
    }

    pub fn sample(&self, hash: &str) -> Option<Arc<dsp::Sample>> {
        self.bank.get(hash)
    }

    fn replace(&mut self, project: Project, path: Option<PathBuf>) -> Result<View, String> {
        self.held.clear();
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
                self.place_recording(sample, r.start, r.pass).map_err(failed)?;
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
    fn passes_are_counted_as_takes() {
        assert_eq!(count_takes(8.5, 4.0, 0.6), (1, 2));
        assert_eq!(count_takes(9.0, 4.0, 0.6), (1, 3));
        assert_eq!(count_takes(7.99, 4.0, 0.6), (1, 2));
        assert_eq!(count_takes(2.0, 4.0, 0.6), (0, 1));
        assert_eq!(count_takes(0.1, 4.0, 0.6), (0, 1));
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
