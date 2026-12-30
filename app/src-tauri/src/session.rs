use engine::device::{self, Output};
use engine::{Controller, Plan};
use model::{Command, History, Id, Project};
use project::Bank;
use serde::Serialize;
use std::path::{Path, PathBuf};

const BUFFER: u32 = 256;

pub struct Session {
    pub history: History,
    pub output: Option<(Controller, Output)>,
    pub path: Option<PathBuf>,
    audio_error: Option<String>,
    bank: Bank,
    pattern: Id,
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
        if let (Some(plan), Some((c, _))) = (Plan::compile(p, self.pattern, |h| self.bank.get(h)), &mut self.output) {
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

    pub fn select(&mut self, pattern: Id) -> Result<View, String> {
        self.pattern = pattern;
        self.refresh()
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
