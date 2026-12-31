//! Keeps the plugins of a project running, and plays them.
use crate::delay::MOST;
use crate::device::priority;
use dsp::{Frame, Sounds};
use model::{Command, Content, Id, Project, Target};
use plugins::{Catalogue, Event, FRAMES, Kind, Line, Marks, Moment, Outcome, Plugin, Setting};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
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
/// Most states to remember for undo, for each plugin.
const REMEMBERED: usize = 50;
/// Time for a plugin to take in a state while it plays.
const SETTLING: Duration = Duration::from_millis(100);
/// Below this, about -120 dB, an instrument counts as silent.
const SILENCE: f32 = 1e-6;

/// A running plugin, as the plans see it. The caller must keep it alive while a renderer may use it,
/// or the audio thread would be the one to free it.
pub struct Unit {
    /// Each with the value that it has unless the project says otherwise.
    pub settings: Vec<Setting>,
    /// The values that the plugin had when this was made, and the how manieth of the same plugin this is.
    /// They tell the audio thread what changed without it.
    start: Vec<f64>,
    turn: u32,
    core: Arc<Core>,
}

/// What stays the same when a running plugin gets new settings from elsewhere.
struct Core {
    /// Only the audio thread takes this once the plugin plays, so it never has to wait.
    live: Mutex<Live>,
    missed: AtomicU32,
    /// Whether it has to run even in silence.
    awake: AtomicBool,
}

struct Live {
    line: Line,
    /// The `turn` of the unit that `sent` belongs to.
    turn: u32,
    /// The values that the plugin has now, in the order of `settings`.
    sent: Vec<f64>,
    /// Frames since an instrument last made a sound.
    quiet: usize,
}

impl Unit {
    fn new(line: Line, settings: Vec<Setting>) -> Self {
        let start: Vec<_> = settings.iter().map(|s| s.value).collect();
        let live = Mutex::new(Live { line, turn: 0, sent: start.clone(), quiet: 0 });
        Self { settings, start, turn: 0, core: Arc::new(Core { live, missed: AtomicU32::new(0), awake: AtomicBool::new(false) }) }
    }

    /// The same plugin after its values became those of `now`. Settings that the project does not
    /// mention have those of `settings`.
    fn next(&self, now: &[Setting], settings: Vec<Setting>) -> Self {
        Self { settings, start: now.iter().map(|s| s.value).collect(), turn: self.turn + 1, core: self.core.clone() }
    }

    fn same_settings(&self, others: &[Setting]) -> bool {
        self.settings.iter().map(|s| s.id).eq(others.iter().map(|s| s.id))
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
    /// Moves a keyboard's wheels.
    pub(crate) fn wheels(&self, bend: f32, wheel: f32) {
        self.send(Event { at: 0, kind: Kind::Bend, id: 0, value: bend as f64 });
        self.send(Event { at: 0, kind: Kind::Wheel, id: 0, value: wheel as f64 });
    }
    fn send(&self, event: Event) {
        if let Ok(mut live) = self.core.live.try_lock() {
            live.line.send(event);
        }
    }

    /// How often it was too slow, or stopped working.
    pub fn missed(&self) -> u32 {
        self.core.missed.load(Relaxed)
    }
}

impl Live {
    fn set(&mut self, unit: &Unit, values: &[f64]) {
        if self.turn != unit.turn {
            self.turn = unit.turn;
            self.sent.iter_mut().zip(&unit.start).for_each(|(sent, now)| *sent = *now);
        }
        if self.line.lost() {
            // Settings may be among what was lost, so all of them are sent again.
            self.sent.fill(f64::NAN);
            return;
        }
        // While it is busy, only the values it ends up with matter.
        if !self.line.ready() {
            return;
        }
        for ((sent, value), s) in self.sent.iter_mut().zip(values).zip(&unit.settings) {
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
    /// Frames that it delays sound by.
    pub late: usize,
}

/// When a block plays, and how long its plugins may take.
#[derive(Clone, Copy)]
pub(crate) struct Pace {
    pub moment: Moment,
    pub most: Duration,
}

impl Pace {
    /// For sound that was made some frames ago.
    pub fn before(self, frames: usize, rate: f64) -> Self {
        let beats = self.moment.beats - frames as f64 / rate * self.moment.tempo / 60.0;
        Self { moment: Moment { beats, ..self.moment }, ..self }
    }
}

impl PlanPlugin {
    fn new(ready: &Ready, plugin: &model::Plugin) -> Self {
        Self { values: ready.unit.values(plugin), unit: ready.unit.clone(), late: (ready.marks.latency() as usize).min(MOST) }
    }

    pub fn process(&self, buffer: &mut [Frame], pace: Pace) {
        let Ok(mut live) = self.unit.core.live.try_lock() else { return };
        live.set(&self.unit, &self.values);
        live.line.process(buffer, pace.moment, pace.most);
        self.unit.core.missed.store(live.line.missed(), Relaxed);
    }

    /// Fills `out` with the notes of an instrument. Returns false if it has nothing to say.
    pub fn play(&self, out: &mut [Frame], pace: Pace, rate: f64) -> bool {
        {
            let Ok(mut live) = self.unit.core.live.try_lock() else { return false };
            // A silent one is left alone, so that many of them cost nothing. The wait is for slow starts.
            let awake = live.line.shown() || self.unit.core.awake.load(Relaxed);
            if !awake && !live.line.waiting() && live.sent == self.values && live.quiet as f64 > rate * 10.0 {
                return false;
            }
            live.quiet += out.len();
        }
        self.process(out, pace);
        if out.iter().flatten().any(|x| x.abs() > SILENCE)
            && let Ok(mut live) = self.unit.core.live.try_lock()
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
type State = Arc<[u8]>;

enum Stage {
    Ready(Box<Ready>),
    Not(Trouble),
}

struct Ready {
    plugin: Arc<Mutex<Plugin>>,
    unit: Arc<Unit>,
    marks: Marks,
    /// Whether it has a window of its own.
    window: bool,
    raised: u32,
    busy: Option<(u32, Instant)>,
    /// How much it delayed sound by when last looked at.
    late: u32,
    /// The hash of the state that it has, as in the project.
    state: Option<String>,
    /// Whether it is getting another one.
    loading: bool,
    /// What the user did in its window: how much of it is in the project, and how much was seen last.
    handled: u32,
    seen: u32,
    /// Whole states for what the project said earlier, so that undo need not start it again.
    earlier: Vec<Earlier>,
}

struct Earlier {
    plugin: model::Plugin,
    state: State,
    /// With the values that they have when the project does not mention them.
    settings: Vec<Setting>,
}

impl Ready {
    fn new(plugin: Plugin, unit: Arc<Unit>, state: Option<String>) -> Self {
        let (marks, window) = (plugin.marks(), plugin.info.window);
        Self { window, late: marks.latency(), plugin: Arc::new(Mutex::new(plugin)), unit, marks, raised: 0, busy: None, state, loading: false, handled: 0, seen: 0, earlier: vec![] }
    }

    /// Remembers that the project's words for the plugin mean this state.
    fn remember(&mut self, plugin: model::Plugin, state: State) {
        self.earlier.retain(|e| e.plugin != plugin);
        if self.earlier.len() == REMEMBERED {
            self.earlier.remove(0);
        }
        self.earlier.push(Earlier { plugin, state, settings: self.unit.settings.clone() });
    }

    /// All that the running plugin needs to become what the project says, if that is known. The settings
    /// are missing if they are whatever the state brings.
    fn whole(&self, wanted: &model::Plugin, sounds: &impl Sounds) -> Option<(State, Option<Vec<Setting>>)> {
        let earlier = self.earlier.iter().find(|e| e.plugin == *wanted).map(|e| (e.state.clone(), Some(e.settings.clone())));
        earlier.or_else(|| Some((sounds.state(wanted.state.as_ref().filter(|_| wanted.values.is_empty())?)?, None)))
    }
}

struct Slot {
    /// The plugin's own id.
    id: String,
    /// Tells apart attempts to open it.
    ticket: u64,
    stage: Stage,
}

/// A plugin that finished opening, or could not.
pub struct Arrival {
    owner: Id,
    ticket: u64,
    news: News,
}

enum News {
    /// With the hash of the state it was given.
    Opened(Opened, Option<String>),
    /// It got another state, and has these settings now. The others are what they are without the
    /// project's changes.
    Loaded { now: Result<Vec<Setting>, String>, settings: Option<Vec<Setting>>, state: Option<String> },
}

/// A plugin that the user may have changed in its window. Ask it without other locks.
pub struct Look {
    owner: Id,
    ticket: u64,
    /// What the project said about it.
    wanted: model::Plugin,
    plugin: Arc<Mutex<Plugin>>,
    marks: Marks,
}

/// What the user did to a plugin.
pub struct Seen {
    owner: Id,
    ticket: u64,
    wanted: model::Plugin,
    touched: u32,
    /// Empty if it keeps nothing but its settings.
    pub state: State,
    settings: Vec<Setting>,
}

impl Look {
    pub fn ask(self) -> Option<Seen> {
        let mut plugin = self.plugin.lock().unwrap_or_else(|e| e.into_inner());
        // First, so that whatever happens meanwhile is looked at again.
        let touched = self.marks.touched();
        let state = plugin.save().ok()?.into();
        let settings = plugin.settings(&[]).ok()?;
        Some(Seen { owner: self.owner, ticket: self.ticket, wanted: self.wanted, touched, state, settings })
    }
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
fn open(program: &Path, file: &Path, wanted: &model::Plugin, state: Option<State>, rate: u32) -> Opened {
    let (mut plugin, mut line) = Plugin::open(program, file, &wanted.id, rate).map_err(|e| e.to_string())?;
    if let Some(state) = state {
        // Some take in a part of it only while they play.
        silence(&mut line, 1)?;
        plugin.load(&state).map_err(|e| e.to_string())?;
        silence(&mut line, rate as usize / 10 / FRAMES + 1)?;
        plugin.info.settings = plugin.settings(&[]).map_err(|e| e.to_string())?;
    }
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
    if let Ok(mut live) = unit.core.live.lock() {
        live.sent = unit.values(wanted);
    }
    plugin.info.settings = settings;
    Ok((plugin, Arc::new(unit)))
}

/// Gives a plugin that plays another state. Returns its settings.
fn load(plugin: &Mutex<Plugin>, core: &Core, state: &[u8]) -> Result<Vec<Setting>, String> {
    let mut plugin = plugin.lock().unwrap_or_else(|e| e.into_inner());
    core.awake.store(true, Relaxed);
    let result = plugin.load(state).and_then(|()| {
        std::thread::sleep(SETTLING);
        plugin.settings(&[])
    });
    core.awake.store(false, Relaxed);
    result.map_err(|e| e.to_string())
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
    pub fn for_export(program: PathBuf, catalogue: Arc<Catalogue>, project: &Project, rate: u32, sounds: impl Sounds) -> Result<Self, String> {
        let (mut rack, arrivals) = Self::new(program);
        rack.set_catalogue(catalogue);
        rack.sync(project, rate, sounds);
        while rack.slots.values().any(|s| matches!(s.stage, Stage::Not(Trouble::Opening))) {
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
        self.slots.retain(|_, s| !matches!(s.stage, Stage::Not(Trouble::Missing)));
    }

    /// Starts what a project needs, and ends what it does not.
    pub fn sync(&mut self, project: &Project, rate: u32, sounds: impl Sounds) {
        let changed = std::mem::replace(&mut self.rate, rate) != rate;
        let old: Vec<_> = self.slots.iter().filter(|(id, s)| changed || project.plugin(**id).is_none_or(|p| p.id != s.id)).map(|(id, _)| *id).collect();
        old.into_iter().for_each(|id| self.close(id));
        // Undo and earlier versions may ask for another state.
        let mut again = vec![];
        for (owner, wanted) in project.plugins() {
            let Some(Slot { ticket, stage: Stage::Ready(r), .. }) = self.slots.get_mut(&owner) else { continue };
            if r.loading || r.state == wanted.state {
                continue;
            }
            let Some((state, settings)) = r.whole(wanted, &sounds) else {
                again.push(owner);
                continue;
            };
            r.loading = true;
            let (plugin, core, hash, ticket, arrivals) = (r.plugin.clone(), r.unit.core.clone(), wanted.state.clone(), *ticket, self.arrivals.clone());
            std::thread::spawn(move || {
                let news = News::Loaded { now: load(&plugin, &core, &state), settings, state: hash };
                let _ = arrivals.send(Arrival { owner, ticket, news });
            });
        }
        again.into_iter().for_each(|id| self.close(id));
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
                    let state = wanted.state.as_ref().and_then(|s| sounds.state(s));
                    std::thread::spawn(move || {
                        let news = News::Opened(open(&program, &file, &wanted, state, rate), wanted.state.clone());
                        // Nobody listens any more once the app closes.
                        let _ = arrivals.send(Arrival { owner, ticket, news });
                    });
                    Trouble::Opening
                }
            };
            self.slots.insert(owner, Slot { id: wanted.id.clone(), ticket, stage: Stage::Not(trouble) });
        }
    }

    /// Takes in a plugin that has opened. Returns whether it is still wanted.
    pub fn arrived(&mut self, a: Arrival) -> bool {
        let Some(slot) = self.slots.get_mut(&a.owner).filter(|s| s.ticket == a.ticket) else {
            if let News::Opened(Ok((plugin, _)), _) = a.news {
                end(plugin);
            }
            return false;
        };
        match (a.news, &mut slot.stage) {
            (News::Opened(Ok((plugin, unit)), state), _) => slot.stage = Stage::Ready(Box::new(Ready::new(plugin, unit, state))),
            (News::Opened(Err(why), _), _) => slot.stage = Stage::Not(Trouble::Failed(why)),
            (News::Loaded { now: Ok(now), settings, state }, Stage::Ready(r)) if r.unit.same_settings(&now) => {
                let unit = Arc::new(r.unit.next(&now, settings.unwrap_or_else(|| now.clone())));
                self.leaving.push(std::mem::replace(&mut r.unit, unit));
                (r.state, r.loading) = (state, false);
                (r.handled, r.seen) = (r.marks.touched(), r.marks.touched());
            }
            // The next `sync` starts it again.
            (News::Loaded { .. }, _) => self.close(a.owner),
        }
        self.watch();
        true
    }

    /// Looks after the plugins, about every second. Returns whether one has stopped working or
    /// changed its delay since last time, which needs a new plan.
    pub fn watch(&mut self) -> bool {
        self.leaving.retain(|u| Arc::strong_count(u) > 1);
        let mut changed = false;
        for slot in self.slots.values_mut() {
            let Stage::Ready(ready) = &mut slot.stage else { continue };
            let Ready { plugin, unit, raised, busy, marks, late, .. } = &mut **ready;
            changed |= std::mem::replace(late, marks.latency()) != marks.latency();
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
            slot.stage = Stage::Not(Trouble::Failed(if hung { "it stopped responding" } else { "it crashed" }.into()));
            changed = true;
        }
        changed
    }

    /// Ends a plugin. The next `sync` opens it again if it is still wanted.
    pub fn close(&mut self, owner: Id) {
        if let Some(Slot { stage: Stage::Ready(ready), .. }) = self.slots.remove(&owner) {
            self.leaving.push(ready.unit.clone());
            std::thread::spawn(move || drop(ready));
        }
    }

    /// Plugins that are not playing.
    pub fn trouble(&self) -> BTreeMap<Id, Trouble> {
        self.slots.iter().filter_map(|(id, s)| match &s.stage {
            Stage::Not(t) => Some((*id, t.clone())),
            Stage::Ready(_) => None,
        }).collect()
    }

    /// A running plugin, for asking it something. That can take long, so do it without other locks.
    pub fn plugin(&self, owner: Id) -> Option<Arc<Mutex<Plugin>>> {
        match &self.slots.get(&owner)?.stage {
            Stage::Ready(r) => Some(r.plugin.clone()),
            Stage::Not(_) => None,
        }
    }

    fn ready(&self) -> impl Iterator<Item = (Id, &Ready)> {
        self.slots.iter().filter_map(|(id, s)| match &s.stage {
            Stage::Ready(r) => Some((*id, &**r)),
            Stage::Not(_) => None,
        })
    }

    /// Those that have a window of their own.
    pub fn windows(&self) -> Vec<Id> {
        self.ready().filter(|(_, r)| r.window).map(|(id, _)| id).collect()
    }

    /// Whether the user has a plugin's window open, or left changes there that `changes` did not get to.
    pub fn in_use(&self) -> bool {
        self.ready().any(|(_, r)| r.marks.shown() || r.marks.touched() != r.handled)
    }

    /// Remembers what a plugin was before its window opened, so that undo gets back there.
    pub fn remember(&mut self, owner: Id, plugin: model::Plugin, state: State) {
        if let Some(Slot { stage: Stage::Ready(r), .. }) = self.slots.get_mut(&owner)
            && !r.loading && r.state == plugin.state && !state.is_empty()
        {
            r.remember(plugin, state);
        }
    }

    /// Plugins that the user changed in their windows and then left alone since the last call, so that
    /// turning a knob counts once. With `all`, every one that may have changed.
    pub fn changes(&mut self, project: &Project, all: bool) -> Vec<Look> {
        let mut looks = vec![];
        for (owner, slot) in &mut self.slots {
            let Stage::Ready(r) = &mut slot.stage else { continue };
            let touched = r.marks.touched();
            let still = std::mem::replace(&mut r.seen, touched) == touched;
            let wanted = !r.loading && if all { r.marks.shown() || touched != r.handled } else { still && touched != r.handled };
            if let Some(p) = project.plugin(*owner).filter(|_| wanted) {
                looks.push(Look { owner: *owner, ticket: slot.ticket, wanted: p.clone(), plugin: r.plugin.clone(), marks: r.marks.clone() });
            }
        }
        looks
    }

    /// Takes over what the user did to a plugin. Returns the edit that puts it into the project, if it
    /// is anything new. `hash` belongs to its state, which has to be among the sounds.
    pub fn seen(&mut self, project: &Project, seen: Seen, hash: Option<String>) -> Option<Command> {
        let slot = self.slots.get_mut(&seen.owner).filter(|s| s.ticket == seen.ticket)?;
        let Stage::Ready(r) = &mut slot.stage else { return None };
        // If something else changed it meanwhile, it has to be asked again.
        if r.loading || project.plugin(seen.owner) != Some(&seen.wanted) {
            return None;
        }
        let told = std::mem::replace(&mut r.handled, seen.touched) != seen.touched;
        let (old, now) = (&seen.wanted, seen.settings);
        let known = r.earlier.iter().find(|e| e.plugin == *old);
        if known.is_some_and(|e| e.state == seen.state) || (hash.is_some() && hash == old.state && old.values.is_empty()) {
            return None;
        }
        if !r.unit.same_settings(&now) {
            self.close(seen.owner);
            return Some(Command::SetPluginState { owner: seen.owner, state: hash, values: Default::default() });
        }
        let before = r.unit.values(old);
        let mut any = told;
        let mut values = BTreeMap::new();
        for ((s, was), n) in r.unit.settings.iter().zip(before).zip(&now) {
            // An automated one is somewhere else while the song plays. It belongs where it was.
            let automated = project.song.clips.iter().any(|c| matches!(&c.content,
                Content::Automation(a) if matches!(a.target, Target::Plugin { owner, setting, .. } if (owner, setting) == (seen.owner, s.id))));
            let moved = (n.value - was).abs() > (s.max - s.min) * 1e-6;
            any |= moved && !automated;
            if automated || (hash.is_none() && old.values.contains_key(&s.id) && !moved) {
                values.insert(s.id, was);
            } else if hash.is_none() && moved {
                values.insert(s.id, n.value);
            }
        }
        // Some save something else every time, such as where their window is.
        if !any || (hash.is_none() && values == old.values) {
            return None;
        }
        // Without a state, the values say what differs from how the plugin starts.
        let settings = if hash.is_some() { now.clone() } else { r.unit.settings.clone() };
        let unit = Arc::new(r.unit.next(&now, settings));
        self.leaving.push(std::mem::replace(&mut r.unit, unit));
        r.state = hash.clone();
        if hash.is_some() {
            r.remember(model::Plugin { state: hash.clone(), values: values.clone(), ..old.clone() }, seen.state);
        }
        Some(Command::SetPluginState { owner: seen.owner, state: hash, values })
    }

    pub fn unit(&self, owner: Id) -> Option<&Arc<Unit>> {
        match &self.slots.get(&owner)?.stage {
            Stage::Ready(r) => Some(&r.unit),
            Stage::Not(_) => None,
        }
    }

    pub fn units(&self) -> impl Iterator<Item = &Arc<Unit>> {
        self.slots.values().filter_map(|s| match &s.stage {
            Stage::Ready(r) => Some(&r.unit),
            Stage::Not(_) => None,
        })
    }

    pub(crate) fn plan(&self, owner: Id, plugin: &model::Plugin) -> Option<PlanPlugin> {
        match &self.slots.get(&owner)?.stage {
            Stage::Ready(r) => Some(PlanPlugin::new(r, plugin)),
            Stage::Not(_) => None,
        }
    }
}

/// Ends a plugin without waiting for it.
fn end(plugin: Plugin) {
    std::thread::spawn(move || drop(plugin));
}
