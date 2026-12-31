//! Keeps the plugins of a project running, and plays them.
use crate::device::priority;
use dsp::Frame;
use model::{Id, Project};
use plugins::{Catalogue, Event, FRAMES, Kind, Line, Moment, Outcome, Plugin, Setting};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// An export waits this long for a plugin, because nobody hears it meanwhile.
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);
/// One that works on the same block for this long will not finish it.
const HUNG: Duration = Duration::from_secs(4);
/// Most attempts at giving a plugin its settings.
const ROUNDS: usize = 8;
/// Room for events that settings leave to notes.
const RESERVED: usize = 128;
/// Below this, about -120 dB, an instrument counts as silent.
const SILENCE: f32 = 1e-6;

/// A running plugin, as the plans see it. The caller must keep it alive while a renderer may use it,
/// or the audio thread would be the one to free it.
pub struct Unit {
    pub settings: Vec<Setting>,
    /// Only the audio thread takes this once the plugin plays, so it never has to wait.
    live: Mutex<Live>,
    missed: AtomicU32,
}

struct Live {
    line: Line,
    /// The values that the plugin has now, in the order of `settings`.
    sent: Vec<f64>,
    /// Frames since an instrument last made a sound.
    quiet: usize,
}

impl Unit {
    fn new(line: Line, settings: Vec<Setting>) -> Self {
        let sent = settings.iter().map(|s| s.value).collect();
        Self { settings, live: Mutex::new(Live { line, sent, quiet: 0 }), missed: AtomicU32::new(0) }
    }

    /// The value of every setting in a project.
    fn values(&self, plugin: &model::Plugin) -> Vec<f64> {
        self.settings.iter().map(|s| plugin.values.get(&s.id).map_or(s.value, |v| s.clean(*v))).collect()
    }

    pub(crate) fn note_on(&self, at: usize, pitch: u8, velocity: f32) {
        self.send(Event { at: at as u32, kind: Kind::NoteOn, id: pitch as u32, value: velocity as f64 });
    }
    pub(crate) fn note_off(&self, at: usize, pitch: u8) {
        self.send(Event { at: at as u32, kind: Kind::NoteOff, id: pitch as u32, value: 0.0 });
    }
    fn send(&self, event: Event) {
        if let Ok(mut live) = self.live.try_lock() {
            live.line.send(event);
        }
    }

    /// How often it was too slow, or stopped working.
    pub fn missed(&self) -> u32 {
        self.missed.load(Relaxed)
    }
}

impl Live {
    fn set(&mut self, settings: &[Setting], values: &[f64]) {
        if self.line.lost() {
            // Settings may be among what was lost, so all of them are sent again.
            self.sent.fill(f64::NAN);
            return;
        }
        // While it is busy, only the values it ends up with matter.
        if !self.line.ready() {
            return;
        }
        for ((sent, value), s) in self.sent.iter_mut().zip(values).zip(settings) {
            if sent != value {
                if self.line.room() <= RESERVED {
                    // The rest follow with the next block.
                    return;
                }
                self.line.send(Event { at: 0, kind: Kind::Set, id: s.id, value: *value });
                *sent = *value;
            }
        }
    }
}

/// A plugin in a plan, with the settings it should have.
pub(crate) struct PlanPlugin {
    pub unit: Arc<Unit>,
    pub values: Vec<f64>,
}

/// When a block plays, and how long its plugins may take.
#[derive(Clone, Copy)]
pub(crate) struct Pace {
    pub moment: Moment,
    pub most: Duration,
}

impl PlanPlugin {
    fn new(unit: Arc<Unit>, plugin: &model::Plugin) -> Self {
        Self { values: unit.values(plugin), unit }
    }

    pub fn process(&self, buffer: &mut [Frame], pace: Pace) {
        let Ok(mut live) = self.unit.live.try_lock() else { return };
        live.set(&self.unit.settings, &self.values);
        live.line.process(buffer, pace.moment, pace.most);
        self.unit.missed.store(live.line.missed(), Relaxed);
    }

    /// Fills `out` with the notes of an instrument. Returns false if it has nothing to say.
    pub fn play(&self, out: &mut [Frame], pace: Pace, rate: f64) -> bool {
        {
            let Ok(mut live) = self.unit.live.try_lock() else { return false };
            // A silent one is left alone, so that many of them cost nothing. The wait is for slow starts.
            if !live.line.waiting() && live.sent == self.values && live.quiet as f64 > rate * 10.0 {
                return false;
            }
            live.quiet += out.len();
        }
        self.process(out, pace);
        if out.iter().flatten().any(|x| x.abs() > SILENCE)
            && let Ok(mut live) = self.unit.live.try_lock()
        {
            live.quiet = 0;
        }
        true
    }
}

/// A plugin that is not playing, and why.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "why")]
pub enum Trouble {
    Opening,
    /// Not on this computer.
    Missing,
    Failed(String),
}

type Opened = Result<(Plugin, Arc<Unit>), String>;

enum State {
    Ready { plugin: Arc<Mutex<Plugin>>, unit: Arc<Unit>, raised: u32, busy: Option<(u32, Instant)> },
    Not(Trouble),
}

struct Slot {
    /// The plugin's own id.
    id: String,
    /// Tells apart attempts to open it.
    ticket: u64,
    state: State,
}

/// A plugin that finished opening, or could not.
pub struct Arrival {
    owner: Id,
    ticket: u64,
    opened: Opened,
}

/// The plugins of one project, by the channel or effect that uses them.
pub struct Rack {
    /// A program that calls `plugins::host_if_asked`.
    program: PathBuf,
    catalogue: Arc<Catalogue>,
    /// Whether the catalogue is known. Until then, nothing counts as missing.
    looked: bool,
    slots: HashMap<Id, Slot>,
    /// Ones no longer needed, which a renderer may still hold.
    leaving: Vec<Arc<Unit>>,
    tickets: u64,
    rate: u32,
    arrivals: Sender<Arrival>,
}

/// Opens a plugin with its settings from a project already in place.
fn open(program: &Path, file: &Path, wanted: &model::Plugin, rate: u32) -> Opened {
    let (mut plugin, mut line) = Plugin::open(program, file, &wanted.id, rate).map_err(|e| e.to_string())?;
    let mut settings = plugin.info.settings.clone();
    // Changing one setting may reset others, such as the type of an effect does. So whatever is not
    // right afterwards is sent again, until that makes no difference: some plugins round values.
    let read: Vec<u32> = wanted.values.keys().copied().collect();
    let mut last = vec![];
    for _ in 0..ROUNDS {
        let now = plugin.settings(&read).map_err(|e| e.to_string())?;
        let wrong: Vec<_> = now.iter().filter_map(|s| {
            let value = s.clean(*wanted.values.get(&s.id)?);
            ((value - s.value).abs() > (s.max - s.min) * 1e-6).then_some((s.id, value, s.value))
        }).collect();
        if wrong == last {
            break;
        }
        // It takes them along with sound, of which nobody hears this. The rest is time to get there,
        // because some plugins move slowly to a new value.
        for some in wrong.chunks(RESERVED) {
            some.iter().for_each(|(id, value, _)| line.send(Event { at: 0, kind: Kind::Set, id: *id, value: *value }));
            silence(&mut line, 1)?;
        }
        silence(&mut line, rate as usize / 20 / FRAMES + 1)?;
        last = wrong;
    }
    // Settings that the project does not mention may have changed with the others. What they are now
    // is what they are meant to be.
    for (s, now) in settings.iter_mut().zip(plugin.settings(&[]).map_err(|e| e.to_string())?) {
        if !wanted.values.contains_key(&s.id) && s.id == now.id {
            s.value = now.value;
        }
    }
    let unit = Unit::new(line, settings.clone());
    if let Ok(mut live) = unit.live.lock() {
        live.sent = unit.values(wanted);
    }
    plugin.info.settings = settings;
    Ok((plugin, Arc::new(unit)))
}

/// Runs a plugin for some blocks that nobody hears.
fn silence(line: &mut Line, blocks: usize) -> Result<(), String> {
    let moment = Moment { playing: false, tempo: 120.0, beats: 0.0 };
    for _ in 0..blocks {
        if line.process(&mut [[0.0; 2]; FRAMES], moment, PATIENCE) != Outcome::Done {
            return Err("it stopped working while it was given its settings".into());
        }
    }
    Ok(())
}

impl Rack {
    /// Plugins open on other threads, because that can take long. Pass what the receiver gets to
    /// `arrived`.
    pub fn new(program: PathBuf) -> (Self, Receiver<Arrival>) {
        let (arrivals, receiver) = channel();
        let rack = Self { program, catalogue: Arc::default(), looked: false, slots: HashMap::new(), leaving: vec![], tickets: 0, rate: 0, arrivals };
        (rack, receiver)
    }

    /// Opens every plugin of a project for an export, or says which one does not work.
    pub fn for_export(program: PathBuf, catalogue: Arc<Catalogue>, project: &Project, rate: u32) -> Result<Self, String> {
        let (mut rack, arrivals) = Self::new(program);
        rack.set_catalogue(catalogue);
        rack.sync(project, rate);
        while rack.slots.values().any(|s| matches!(s.state, State::Not(Trouble::Opening))) {
            rack.arrived(arrivals.recv().map_err(|e| e.to_string())?);
        }
        for (owner, p) in project.plugins() {
            match rack.trouble().remove(&owner) {
                None => {}
                Some(Trouble::Failed(why)) => return Err(format!("{} does not work: {why}.", p.name)),
                Some(_) => return Err(format!("{} is not on this computer. Remove it or install it first.", p.name)),
            }
        }
        Ok(rack)
    }

    /// Whether a plugin failed while it played.
    pub fn failed(&self) -> bool {
        self.units().any(|u| u.missed() > 0)
    }

    pub fn catalogue(&self) -> Arc<Catalogue> {
        self.catalogue.clone()
    }

    /// Says which plugins there are. Ones that were missing may open after the next `sync`.
    pub fn set_catalogue(&mut self, catalogue: Arc<Catalogue>) {
        self.catalogue = catalogue;
        self.looked = true;
        self.slots.retain(|_, s| !matches!(s.state, State::Not(Trouble::Missing)));
    }

    /// Starts what a project needs, and ends what it does not.
    pub fn sync(&mut self, project: &Project, rate: u32) {
        let changed = std::mem::replace(&mut self.rate, rate) != rate;
        let old: Vec<_> = self.slots.iter().filter(|(id, s)| changed || project.plugin(**id).is_none_or(|p| p.id != s.id)).map(|(id, _)| *id).collect();
        old.into_iter().for_each(|id| self.close(id));
        if !self.looked {
            return;
        }
        for (owner, wanted) in project.plugins() {
            if self.slots.contains_key(&owner) {
                continue;
            }
            self.tickets += 1;
            let ticket = self.tickets;
            let trouble = match self.catalogue.file(&wanted.id) {
                None => Trouble::Missing,
                Some(file) => {
                    let (program, file, wanted, arrivals) = (self.program.clone(), file.to_path_buf(), wanted.clone(), self.arrivals.clone());
                    std::thread::spawn(move || {
                        // Nobody listens any more once the app closes.
                        let _ = arrivals.send(Arrival { owner, ticket, opened: open(&program, &file, &wanted, rate) });
                    });
                    Trouble::Opening
                }
            };
            self.slots.insert(owner, Slot { id: wanted.id.clone(), ticket, state: State::Not(trouble) });
        }
    }

    /// Takes in a plugin that has opened. Returns whether it is still wanted.
    pub fn arrived(&mut self, a: Arrival) -> bool {
        let Some(slot) = self.slots.get_mut(&a.owner).filter(|s| s.ticket == a.ticket) else {
            if let Ok((plugin, _)) = a.opened {
                end(plugin);
            }
            return false;
        };
        slot.state = match a.opened {
            Ok((plugin, unit)) => State::Ready { plugin: Arc::new(Mutex::new(plugin)), unit, raised: 0, busy: None },
            Err(why) => State::Not(Trouble::Failed(why)),
        };
        self.watch();
        true
    }

    /// Looks after the plugins, about every second. Returns whether one has stopped working since
    /// last time.
    pub fn watch(&mut self) -> bool {
        self.leaving.retain(|u| Arc::strong_count(u) > 1);
        let mut crashed = false;
        for slot in self.slots.values_mut() {
            let State::Ready { plugin, unit, raised, busy } = &mut slot.state else { continue };
            // One that is busy answering a question can be looked at next time.
            let Ok(mut p) = plugin.try_lock() else { continue };
            *busy = p.busy().map(|b| busy.filter(|(old, _)| *old == b).unwrap_or((b, Instant::now())));
            let hung = busy.is_some_and(|(_, since)| since.elapsed() > HUNG);
            if p.alive() && !hung {
                let (process, thread) = p.thread();
                if thread != 0 && thread != *raised {
                    *raised = thread;
                    // Asking can block. Without it the plugin still plays, but may be late more often.
                    std::thread::spawn(move || drop(priority::raise(process as u64, thread as u64)));
                }
                continue;
            }
            drop(p);
            self.leaving.push(unit.clone());
            let plugin = plugin.clone();
            std::thread::spawn(move || drop(plugin));
            slot.state = State::Not(Trouble::Failed(if hung { "it stopped responding" } else { "it crashed" }.into()));
            crashed = true;
        }
        crashed
    }

    /// Ends a plugin. The next `sync` opens it again if it is still wanted.
    pub fn close(&mut self, owner: Id) {
        if let Some(Slot { state: State::Ready { plugin, unit, .. }, .. }) = self.slots.remove(&owner) {
            self.leaving.push(unit);
            std::thread::spawn(move || drop(plugin));
        }
    }

    /// Plugins that are not playing.
    pub fn trouble(&self) -> BTreeMap<Id, Trouble> {
        self.slots.iter().filter_map(|(id, s)| match &s.state {
            State::Not(t) => Some((*id, t.clone())),
            State::Ready { .. } => None,
        }).collect()
    }

    /// A running plugin, for asking it something. That can take long, so do it without other locks.
    pub fn plugin(&self, owner: Id) -> Option<Arc<Mutex<Plugin>>> {
        match &self.slots.get(&owner)?.state {
            State::Ready { plugin, .. } => Some(plugin.clone()),
            State::Not(_) => None,
        }
    }

    pub fn units(&self) -> impl Iterator<Item = &Arc<Unit>> {
        self.slots.values().filter_map(|s| match &s.state {
            State::Ready { unit, .. } => Some(unit),
            State::Not(_) => None,
        })
    }

    pub(crate) fn plan(&self, owner: Id, plugin: &model::Plugin) -> Option<PlanPlugin> {
        match &self.slots.get(&owner)?.state {
            State::Ready { unit, .. } => Some(PlanPlugin::new(unit.clone(), plugin)),
            State::Not(_) => None,
        }
    }
}

/// Ends a plugin without waiting for it.
fn end(plugin: Plugin) {
    std::thread::spawn(move || drop(plugin));
}
