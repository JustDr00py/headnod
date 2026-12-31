use engine::device::{self, Output};
use engine::{Controller, Plan, Scene};
use model::{Command, History, Id, Note, PPQ, Project, STEP, recorded_length, recorded_start};
use project::Bank;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

const BUFFER: u32 = 256;

/// A key being held down.
struct Held {
    channel: Id,
    pattern: Id,
    velocity: f32,
    since: Instant,
    /// Where it was pressed, if it is being recorded.
    position: Option<f64>,
}

pub struct Session {
    pub history: History,
    pub output: Option<(Controller, Output)>,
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
    /// Whether recorded notes snap to steps.
    tidy: bool,
    pub keyboards: Vec<String>,
    saved: Project,
    missing: Vec<String>,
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
    tidy: bool,
    keyboards: Vec<String>,
    can_undo: bool,
    can_redo: bool,
    dirty: bool,
    path: Option<PathBuf>,
    missing: Vec<String>,
    audio_error: Option<String>,
    revision: u64,
}

fn file_name(path: &Path) -> String {
    path.file_stem().map_or("Sample".into(), |n| n.to_string_lossy().into_owned())
}

impl Session {
    pub fn new(silent: bool, demo: bool) -> Result<Self, String> {
        // Without a sound card the app still opens, so projects can be viewed and edited.
        let (output, audio_error) = match device::open(BUFFER, if silent { 0.0 } else { 1.0 }) {
            Ok(o) => (Some(o), None),
            Err(e) => (None, Some(format!("No sound: {e}"))),
        };
        let mut s = Self {
            history: History::default(), output, path: None, audio_error, bank: Bank::default(), pattern: 1,
            song: false, focus: None, held: HashMap::new(), recording: false, tidy: true, keyboards: vec![],
            saved: Project::default(), missing: vec![], revision: 0,
        };
        s.reset(demo)?;
        Ok(s)
    }

    pub fn audio(&mut self) -> Result<&mut Controller, String> {
        self.output.as_mut().map(|(c, _)| c).ok_or_else(|| "No audio device is available.".into())
    }

    pub fn dirty(&self) -> bool {
        *self.history.project() != self.saved
    }

    pub fn view(&mut self) -> View {
        self.revision += 1;
        View {
            project: self.history.project().clone(),
            pattern: self.pattern,
            song: self.song,
            focus: self.focus,
            recording: self.recording,
            tidy: self.tidy,
            keyboards: self.keyboards.clone(),
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
            dirty: self.dirty(),
            path: self.path.clone(),
            missing: self.missing.clone(),
            audio_error: self.audio_error.clone(),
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
            self.focus = p.channels.iter().find(|c| c.synth.is_some()).or(p.channels.first()).map(|c| c.id);
        }
        let scene = if self.song { Scene::Song } else { Scene::Pattern(self.pattern) };
        if let (Some(plan), Some((c, _))) = (Plan::compile(p, scene, |h| self.bank.get(h)), &mut self.output) {
            c.set_plan(plan).map_err(|e| e.to_string())?;
        }
        Ok(self.view())
    }

    pub fn edit(&mut self, command: Command, gesture: bool) -> Result<View, String> {
        self.history.apply(command, gesture).map_err(|e| e.to_string())?;
        self.refresh()
    }

    pub fn step_history(&mut self, back: bool) -> Result<View, String> {
        if back { self.history.undo() } else { self.history.redo() };
        self.refresh()
    }

    /// Switches between playing the song and one pattern, from the start.
    pub fn set_song(&mut self, song: bool) -> Result<View, String> {
        if self.song == song {
            return Ok(self.view());
        }
        self.record(false)?;
        self.song = song;
        self.refresh()?;
        self.seek(0.0)?;
        Ok(self.view())
    }

    pub fn seek(&mut self, tick: f64) -> Result<(), String> {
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
        Ok(self.view())
    }

    pub fn preview_channel(&mut self, channel: Id, pitch: u8) -> Result<(), String> {
        if let Some(s) = self.history.project().channel(channel).and_then(|c| c.synth) {
            return self.audio()?.preview_synth(s, pitch).map_err(|e| e.to_string());
        }
        let sample = self.history.project().channel(channel).and_then(|c| c.sample.as_ref()).and_then(|r| self.bank.get(&r.hash));
        match sample {
            Some(s) => self.audio()?.preview(s, pitch).map_err(|e| e.to_string()),
            None => Err("This channel has no sound loaded.".into()),
        }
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

    fn replace(&mut self, project: Project, path: Option<PathBuf>, missing: Vec<String>) -> Result<View, String> {
        self.held.clear();
        self.recording = false;
        self.song = false;
        self.focus = None;
        if let Ok(a) = self.audio() {
            a.stop().map_err(|e| e.to_string())?;
        }
        self.pattern = project.patterns.first().map_or(1, |p| p.id);
        self.saved = project.clone();
        self.history = History::new(project);
        (self.path, self.missing) = (path, missing);
        self.refresh()
    }

    pub fn reset(&mut self, demo: bool) -> Result<View, String> {
        let p = if demo {
            project::demo(&mut self.bank).map_err(|e| e.to_string())?
        } else {
            project::starter(&mut self.bank).map_err(|e| e.to_string())?
        };
        self.replace(p, None, vec![])
    }

    pub fn open(&mut self, path: PathBuf) -> Result<View, String> {
        if !path.join("project.json").exists() {
            return Err("That folder is not a project: it has no project.json.".into());
        }
        let (p, missing) = project::load(&path, &mut self.bank).map_err(|e| e.to_string())?;
        self.replace(p, Some(path), missing)
    }

    pub fn save(&mut self, path: PathBuf) -> Result<View, String> {
        project::save(&path, self.history.project(), &self.bank).map_err(|e| e.to_string())?;
        self.saved = self.history.project().clone();
        self.path = Some(path);
        Ok(self.view())
    }
}
