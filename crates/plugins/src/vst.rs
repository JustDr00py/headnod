//! Plugins in the VST3 format.
//!
//! One consists of two objects that do not know each other: a component, which makes the sound, and a
//! controller, which has the settings and the window. The host carries values between them.
//! Settings go from 0 to 1 there. Those with steps are whole numbers here.
#![allow(non_upper_case_globals)]
use crate::runner::{self, Channels, DESCRIBE, Format, Player, RESTART, SENT, TOUCHED, field, moved};
use crate::shared::{Block, EVENTS, FRAMES, Kind};
use crate::window::{self, Face};
use crate::{Description, Info, Setting};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::time::Duration;
use vst3::Steinberg::Linux::*;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};

/// Sets these ids apart from those of CLAP plugins.
const PREFIX: &str = "vst3:";
/// What a saved state begins with. The size of the component's part follows, that, and the controller's.
const MARK: &[u8; 8] = b"HNVST3\x01\0";

const AUDIO: MediaType = MediaTypes_::kAudio as MediaType;
const NOTES: MediaType = MediaTypes_::kEvent as MediaType;
const INPUT: BusDirection = BusDirections_::kInput as BusDirection;
const OUTPUT: BusDirection = BusDirections_::kOutput as BusDirection;

/// Settings that the user turned in the plugin's window, on their way to the audio thread.
static EDITS: Mutex<Vec<(u32, f64)>> = Mutex::new(vec![]);
/// Settings that changed on the audio thread, on their way to the controller.
static HEARD: Mutex<Vec<(u32, f64)>> = Mutex::new(vec![]);
const MOST_WAITING: usize = 4096;
/// The settings' names, steps or number changed.
static RENAMED: AtomicBool = AtomicBool::new(false);

/// Keeps the newest value of each setting. False if there is no room.
fn put(list: &mut Vec<(u32, f64)>, id: u32, value: f64) -> bool {
    let known = list.iter_mut().find(|x| x.0 == id).map(|x| x.1 = value).is_some();
    let room = known || list.len() < list.capacity();
    if room && !known {
        list.push((id, value));
    }
    room
}

/// Text from a field of a fixed size.
fn wide(chars: &[TChar]) -> String {
    let end = chars.iter().position(|c| *c == 0).unwrap_or(chars.len());
    String::from_utf16_lossy(&chars[..end]).trim().into()
}

fn id_of(cid: &TUID) -> String {
    cid.iter().fold(PREFIX.to_string(), |s, b| format!("{s}{:02X}", *b as u8))
}

/// The library within a plugin, which is a folder.
pub fn library(file: &Path) -> Result<PathBuf, String> {
    if file.is_file() {
        return Ok(file.into());
    }
    let folder = file.join(format!("Contents/{}-linux", std::env::consts::ARCH));
    let usual = folder.join(file.file_stem().unwrap_or_default()).with_added_extension("so");
    if usual.is_file() {
        return Ok(usual);
    }
    let any = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "so"));
    any.ok_or_else(|| "it was not made for this kind of computer".into())
}

fn factory(file: &Path) -> Result<ComPtr<IPluginFactory>, String> {
    let file = library(file)?;
    // SAFETY: loading a library runs its code, which is what this process is for. It is never unloaded,
    // so everything in it stays valid. The functions have the types that belong to their names.
    unsafe {
        use libloading::os::unix::Library;
        let handle = Library::new(&file).map_err(|e| runner::reason(&e, &file))?.into_raw();
        let library = Box::leak(Box::new(Library::from_raw(handle)));
        let start = library.get::<unsafe extern "C" fn(*mut c_void) -> bool>(b"ModuleEntry\0").map_err(|_| "it is not a VST3 plugin")?;
        if !start(handle) {
            return Err("it could not start".into());
        }
        let get = library.get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0").map_err(|_| "it is not a VST3 plugin")?;
        ComPtr::from_raw(get()).ok_or_else(|| "the file has no plugins".into())
    }
}

/// The plugins of a factory, with their numbers there.
fn classes(factory: &ComPtr<IPluginFactory>) -> Vec<(TUID, Description)> {
    let newer = factory.cast::<IPluginFactory2>();
    // SAFETY: valid objects, which fill the zeroed places.
    unsafe {
        let mut maker: PFactoryInfo = std::mem::zeroed();
        factory.getFactoryInfo(&mut maker);
        (0..factory.countClasses().clamp(0, 10_000)).filter_map(|i| {
            let mut c: PClassInfo2 = std::mem::zeroed();
            if newer.as_ref().is_none_or(|f| f.getClassInfo2(i, &mut c) != kResultOk) {
                let mut old: PClassInfo = std::mem::zeroed();
                if factory.getClassInfo(i, &mut old) != kResultOk {
                    return None;
                }
                (c.cid, c.category, c.name) = (old.cid, old.category, old.name);
            }
            // The others are controllers and such.
            if field(&c.category) != "Audio Module Class" {
                return None;
            }
            let vendor = Some(field(&c.vendor)).filter(|v| !v.is_empty()).unwrap_or_else(|| field(&maker.vendor));
            let instrument = field(&c.subCategories).split('|').any(|s| s == "Instrument");
            Some((c.cid, Description { id: id_of(&c.cid), name: field(&c.name), vendor, version: field(&c.version), instrument }))
        }).collect()
    }
}

pub fn scan(file: &Path) -> Result<Vec<Description>, String> {
    let found: Vec<_> = classes(&factory(file)?).into_iter().map(|(_, d)| d).collect();
    if found.is_empty() { Err("the file has no plugins".into()) } else { Ok(found) }
}

/// Makes an object of a class.
fn create<I: Interface>(factory: &ComPtr<IPluginFactory>, cid: &TUID) -> Option<ComPtr<I>> {
    let mut made = null_mut();
    // SAFETY: the factory gives an object of the kind that was asked for, which is then ours.
    unsafe {
        let ok = factory.createInstance(cid.as_ptr(), I::IID.as_ptr().cast(), &mut made) == kResultOk;
        ComPtr::from_raw(made.cast::<I>()).filter(|_| ok)
    }
}

pub struct Vst {
    description: Description,
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    /// The controller is an object of its own, rather than another side of the component.
    separate: bool,
    /// Its settings when it last described them.
    described: Vec<Setting>,
    /// Their units, such as `dB`.
    units: HashMap<u32, String>,
    rate: u32,
    notes: bool,
    sound: bool,
    // The plugin may use these for as long as it exists.
    _host: ComWrapper<Host>,
    _factory: ComPtr<IPluginFactory>,
}

/// How many steps a setting has, or 0.
fn steps(s: &Setting) -> f64 {
    if s.stepped { s.max } else { 0.0 }
}
/// From 0 to 1, as the plugin wants it.
fn part(value: f64, steps: f64) -> f64 {
    if steps > 0.0 { (value / steps).clamp(0.0, 1.0) } else { value.clamp(0.0, 1.0) }
}
/// And back.
fn whole(part: f64, steps: f64) -> f64 {
    if steps > 0.0 { (part * (steps + 1.0)).floor().clamp(0.0, steps) } else { part.clamp(0.0, 1.0) }
}

impl Vst {
    pub fn open(file: &Path, id: &str, rate: u32) -> Result<Self, String> {
        let factory = factory(file)?;
        let (cid, description) = classes(&factory).into_iter().find(|(_, d)| d.id == id).ok_or("the file does not have this plugin")?;
        for waiting in [&EDITS, &HEARD] {
            waiting.lock().unwrap_or_else(|e| e.into_inner()).reserve(MOST_WAITING);
        }
        let host = ComWrapper::new(Host);
        let context = host.as_com_ref::<IHostApplication>().ok_or("the host is not complete")?.as_ptr().cast::<FUnknown>();
        // SAFETY, for this whole file: the objects are valid for as long as they are held, and are used in
        // the order and on the threads that VST3 asks for. Whatever they are given outlives the call, or is
        // counted by them.
        unsafe {
            if let Some(f) = factory.cast::<IPluginFactory3>() {
                f.setHostContext(context);
            }
            let component = create::<IComponent>(&factory, &cid).ok_or("it could not be made")?;
            if component.initialize(context) != kResultOk {
                return Err("it could not start".into());
            }
            let processor = component.cast::<IAudioProcessor>().ok_or("it makes no sound")?;
            let mut controller = component.cast::<IEditController>();
            let separate = controller.is_none();
            if separate {
                let mut cid: TUID = [0; 16];
                if component.getControllerClassId(&mut cid) == kResultOk {
                    controller = create::<IEditController>(&factory, &cid).filter(|c| c.initialize(context) == kResultOk);
                }
            }
            let me = Self {
                description, component, processor, controller, separate, described: vec![], units: HashMap::new(), rate, notes: false, sound: false, _host: host, _factory: factory,
            };
            if let Some(c) = &me.controller {
                let handler = ComWrapper::new(Handler);
                if let Some(h) = handler.as_com_ref::<IComponentHandler>() {
                    c.setComponentHandler(h.as_ptr());
                }
                if let Some((a, b)) = me.ends() {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                }
                // It starts with the component's settings.
                let state = Stream::new(vec![]);
                if me.component.getState(state.pointer()) == kResultOk {
                    state.at.set(0);
                    c.setComponentState(state.pointer());
                }
            }
            Ok(me)
        }
    }

    /// Where the two objects talk to each other.
    fn ends(&self) -> Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)> {
        let controller = self.controller.as_ref().filter(|_| self.separate)?;
        Some((self.component.cast()?, controller.cast()?))
    }

    /// Sizes of the plugin's inputs or outputs, and which is the main one.
    fn buses(&self, direction: BusDirection) -> (Vec<u32>, Option<usize>) {
        unsafe {
            let buses: Vec<_> = (0..self.component.getBusCount(AUDIO, direction).clamp(0, 64)).map(|i| {
                let mut info: BusInfo = std::mem::zeroed();
                let known = self.component.getBusInfo(AUDIO, direction, i, &mut info) == kResultOk;
                if known { (info.channelCount.clamp(0, 64) as u32, info.busType == BusTypes_::kMain as BusType) } else { (0, false) }
            }).collect();
            let main = buses.iter().position(|b| b.1 && b.0 > 0).or(buses.iter().position(|b| b.0 > 0));
            (buses.iter().map(|b| b.0).collect(), main)
        }
    }

    /// Asks for stereo where the sound goes in and out. The plugin may have its own idea.
    fn arrange(&self) {
        let wanted = |direction| {
            let (counts, main) = self.buses(direction);
            (0..counts.len()).map(|i| {
                let mut now: SpeakerArrangement = 0;
                unsafe { self.processor.getBusArrangement(direction, i as i32, &mut now) };
                if Some(i) == main { SpeakerArr::kStereo } else { now }
            }).collect::<Vec<_>>()
        };
        let (mut inputs, mut outputs) = (wanted(INPUT), wanted(OUTPUT));
        unsafe { self.processor.setBusArrangements(inputs.as_mut_ptr(), inputs.len() as i32, outputs.as_mut_ptr(), outputs.len() as i32) };
    }

    /// Names of the groups that settings belong to, with those around them.
    fn groups(&self) -> HashMap<i32, String> {
        let Some(units) = self.controller.as_ref().and_then(|c| c.cast::<IUnitInfo>()) else { return HashMap::new() };
        let all: HashMap<i32, (i32, String)> = unsafe {
            (0..units.getUnitCount().clamp(0, 10_000)).filter_map(|i| {
                let mut info: UnitInfo = std::mem::zeroed();
                (units.getUnitInfo(i, &mut info) == kResultOk).then(|| (info.id, (info.parentUnitId, wide(&info.name))))
            }).collect()
        };
        all.keys().map(|id| {
            let (mut path, mut at) = (vec![], *id);
            // The outermost one is the plugin itself. A circle must not go on forever.
            while at != kRootUnitId && path.len() < 16 && let Some((parent, name)) = all.get(&at) {
                path.insert(0, name.as_str());
                at = *parent;
            }
            (*id, path.join("/"))
        }).collect()
    }

    /// The settings that the pitch and mod wheels stand for.
    fn wheels(&self) -> [Option<u32>; 2] {
        let map = self.controller.as_ref().and_then(|c| c.cast::<IMidiMapping>());
        [ControllerNumbers_::kPitchBend, ControllerNumbers_::kCtrlModWheel].map(|n| {
            let mut id = 0;
            map.as_ref().filter(|m| unsafe { m.getMidiControllerAssignment(0, 0, n as i16, &mut id) } == kResultOk).map(|_| id)
        })
    }

    /// Settings that only stand for MIDI controllers. Some plugins have thousands.
    fn controllers(&self) -> HashSet<u32> {
        let Some(map) = self.controller.as_ref().and_then(|c| c.cast::<IMidiMapping>()) else { return HashSet::new() };
        (0..16).flat_map(|channel| (0..ControllerNumbers_::kCountCtrlNumber as i16).map(move |n| (channel, n))).filter_map(|(channel, n)| {
            let mut id = 0;
            (unsafe { map.getMidiControllerAssignment(0, channel, n, &mut id) } == kResultOk).then_some(id)
        }).collect()
    }

    fn describe(&mut self) {
        let Some(c) = self.controller.clone() else { return };
        let (groups, midi) = (self.groups(), self.controllers());
        self.units.clear();
        self.described = (0..unsafe { c.getParameterCount() }.clamp(0, 100_000)).filter_map(|i| {
            let mut info: ParameterInfo = unsafe { std::mem::zeroed() };
            if unsafe { c.getParameterInfo(i, &mut info) } != kResultOk {
                return None;
            }
            let is = |flag| info.flags & flag != 0;
            let automatable = is(ParameterInfo_::ParameterFlags_::kCanAutomate);
            if is(ParameterInfo_::ParameterFlags_::kIsReadOnly) || is(ParameterInfo_::ParameterFlags_::kIsHidden) || (!automatable && midi.contains(&info.id)) {
                return None;
            }
            let units = wide(&info.units);
            if !units.is_empty() {
                self.units.insert(info.id, units);
            }
            let steps = info.stepCount.max(0) as f64;
            let now = unsafe { c.getParamNormalized(info.id) };
            let default = if info.defaultNormalizedValue.is_finite() { info.defaultNormalizedValue } else { 0.0 };
            Some(Setting {
                id: info.id, name: wide(&info.title), group: groups.get(&info.unitId).cloned().unwrap_or_default(), min: 0.0, max: if steps > 0.0 { steps } else { 1.0 },
                default: whole(default, steps), value: whole(if now.is_finite() { now } else { default }, steps), stepped: steps > 0.0, automatable,
            })
        }).collect();
    }
}

impl Format for Vst {
    fn settings(&mut self, read: &[u32]) -> Vec<Setting> {
        let read = runner::stale(read);
        if DESCRIBE.swap(false, Relaxed) {
            self.describe();
        } else if let Some(c) = &self.controller {
            for s in self.described.iter_mut().filter(|s| read.contains(&s.id)) {
                let now = unsafe { c.getParamNormalized(s.id) };
                if now.is_finite() {
                    s.value = whole(now, steps(s));
                }
            }
        }
        self.described.clone()
    }

    fn info(&mut self) -> Info {
        // Whether there is a window is only known once it is made, which would take some plugins long.
        Info { description: self.description.clone(), settings: self.settings(&[]), notes: self.notes, sound: self.sound, window: self.controller.is_some() }
    }

    fn text(&self, id: u32, value: f64) -> String {
        let steps = self.described.iter().find(|s| s.id == id).map_or(0.0, steps);
        let mut out: String128 = [0; 128];
        let known = self.controller.as_ref().is_some_and(|c| unsafe { c.getParamStringByValue(id, part(value, steps), &mut out) } == kResultOk);
        let text = wide(&out);
        if !known || text.is_empty() {
            return format!("{value:.2}");
        }
        match self.units.get(&id) {
            Some(u) if !text.ends_with(u.as_str()) => format!("{text} {u}"),
            _ => text,
        }
    }

    fn save(&self, out: &mut Vec<u8>) -> Result<(), String> {
        let (component, controller) = (Stream::new(vec![]), Stream::new(vec![]));
        // One that cannot has nothing to remember.
        if !matches!(unsafe { self.component.getState(component.pointer()) }, kResultOk | kNotImplemented) {
            return Err("the plugin could not save its settings".into());
        }
        if let Some(c) = &self.controller && unsafe { c.getState(controller.pointer()) } != kResultOk {
            controller.data.borrow_mut().clear();
        }
        let (component, controller) = (component.data.borrow(), controller.data.borrow());
        out.extend_from_slice(MARK);
        out.extend_from_slice(&(component.len() as u32).to_le_bytes());
        out.extend_from_slice(&component);
        out.extend_from_slice(&controller);
        Ok(())
    }

    fn load(&mut self, bytes: &[u8]) -> Result<(), String> {
        let wrong = "the plugin could not read its settings";
        let rest = bytes.strip_prefix(MARK).ok_or(wrong)?;
        let (size, rest) = rest.split_first_chunk().ok_or(wrong)?;
        let (component, controller) = rest.split_at_checked(u32::from_le_bytes(*size) as usize).ok_or(wrong)?;
        // What is still on its way belongs to the time before.
        for waiting in [&EDITS, &HEARD] {
            waiting.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        let ok = |result| matches!(result, kResultOk | kNotImplemented);
        unsafe {
            if !component.is_empty() && !ok(self.component.setState(Stream::new(component.into()).pointer())) {
                return Err(wrong.into());
            }
            if let Some(c) = &self.controller {
                if !component.is_empty() {
                    c.setComponentState(Stream::new(component.into()).pointer());
                }
                if !controller.is_empty() {
                    c.setState(Stream::new(controller.into()).pointer());
                }
            }
        }
        Ok(())
    }

    fn start(&mut self) -> Result<(u32, Box<dyn Player>), String> {
        self.arrange();
        let (inputs, outputs) = (self.buses(INPUT), self.buses(OUTPUT));
        if outputs.1.is_none() {
            return Err("it makes no sound".into());
        }
        self.sound = inputs.1.is_some();
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime as i32, symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32, maxSamplesPerBlock: FRAMES as i32, sampleRate: self.rate as f64,
        };
        let latency = unsafe {
            self.notes = self.component.getBusCount(NOTES, INPUT) > 0;
            if !matches!(self.processor.setupProcessing(&mut setup), kResultOk | kNotImplemented) {
                return Err("it does not work with these sound settings".into());
            }
            for (direction, (counts, main)) in [(INPUT, &inputs), (OUTPUT, &outputs)] {
                for i in 0..counts.len() {
                    self.component.activateBus(AUDIO, direction, i as i32, (Some(i) == *main) as TBool);
                }
            }
            if self.notes {
                self.component.activateBus(NOTES, INPUT, 0, 1);
            }
            if !matches!(self.component.setActive(1), kResultOk | kNotImplemented) {
                return Err("it does not work with these sound settings".into());
            }
            self.processor.getLatencySamples()
        };
        // Only now do the two objects know everything about each other.
        if DESCRIBE.swap(false, Relaxed) {
            self.describe();
        }
        // Some say that their delay changed whenever they start, which would never end.
        RESTART.store(false, Relaxed);
        let steps = self.described.iter().filter(|s| s.stepped).map(|s| (s.id, s.max)).collect();
        Ok((latency, Box::new(Audio::new(self.processor.clone(), self.rate, self.notes, self.wheels(), steps, inputs, outputs))))
    }

    fn stop(&mut self) {
        unsafe { self.component.setActive(0) };
    }

    fn face(&self) -> Result<Box<dyn Face>, String> {
        let view = self.controller.as_ref().and_then(|c| unsafe { ComPtr::from_raw(c.createView(ViewType::kEditor)) });
        let view = view.ok_or("This plugin has no window of its own.")?;
        if unsafe { view.isPlatformTypeSupported(kPlatformTypeX11EmbedWindowID) } != kResultOk {
            return Err("This plugin's window does not work on Linux.".into());
        }
        Ok(Box::new(View { view, frame: ComWrapper::new(Frame), attached: false }))
    }

    fn look_after(&mut self) {
        // Not held while the plugin runs, because the audio thread needs it.
        let heard: Vec<_> = {
            let mut heard = HEARD.lock().unwrap_or_else(|e| e.into_inner());
            if heard.is_empty() { vec![] } else { std::mem::replace(&mut *heard, Vec::with_capacity(MOST_WAITING)) }
        };
        if let Some(c) = &self.controller {
            for (id, value) in heard {
                unsafe { c.setParamNormalized(id, value) };
            }
        }
        if RENAMED.swap(false, Relaxed) {
            let steps = |all: &[Setting]| all.iter().filter(|s| s.stepped).map(|s| (s.id, s.max)).collect::<Vec<_>>();
            let before = steps(&self.described);
            self.describe();
            // The audio thread has to know these.
            if steps(&self.described) != before {
                RESTART.store(true, Relaxed);
            }
        }
    }

    fn on_timer(&self, id: u32) {
        let who = TIMERS.with_borrow(|t| t.iter().find(|t| t.0 == id).map(|t| t.1.clone()));
        if let Some(who) = who {
            unsafe { who.onTimer() };
        }
    }

    fn on_source(&self, fd: i32, _: u32) {
        let who: Vec<_> = SOURCES.with_borrow(|s| s.iter().filter(|s| s.0 == fd).map(|s| s.1.clone()).collect());
        for who in who {
            unsafe { who.onFDIsSet(fd) };
        }
    }
}

impl Drop for Vst {
    fn drop(&mut self) {
        unsafe {
            if let Some((a, b)) = self.ends() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = &self.controller {
                c.setComponentHandler(null_mut());
                if self.separate {
                    c.terminate();
                }
            }
            self.component.terminate();
        }
    }
}

/// What the audio thread needs.
struct Audio {
    processor: ComPtr<IAudioProcessor>,
    rate: f64,
    notes: bool,
    /// Settings with steps, and how many, by their number.
    steps: Vec<(u32, f64)>,
    inputs: (Channels, Vec<AudioBusBuffers>),
    outputs: (Channels, Vec<AudioBusBuffers>),
    changes: ComWrapper<Changes>,
    /// What the plugin changes itself.
    results: ComWrapper<Changes>,
    events: ComWrapper<Events>,
    /// Whatever it plays itself goes nowhere.
    sink: ComWrapper<Events>,
    /// Keys that are down, because VST3 cannot end all notes at once.
    held: [bool; 128],
    /// The settings that the pitch and mod wheels stand for.
    wheels: [Option<u32>; 2],
    /// For the controller, until there is a chance to pass it on.
    heard: Vec<(u32, f64)>,
    edits: Vec<(u32, f64)>,
}

// SAFETY: VST3 allows exactly this: one thread for sound, while the main thread does the rest. The lists
// are only used by the plugin while it processes.
unsafe impl Send for Audio {}

impl Audio {
    fn new(processor: ComPtr<IAudioProcessor>, rate: u32, notes: bool, wheels: [Option<u32>; 2], mut steps: Vec<(u32, f64)>, inputs: (Vec<u32>, Option<usize>), outputs: (Vec<u32>, Option<usize>)) -> Self {
        let buffers = |(counts, main): (Vec<u32>, Option<usize>)| {
            let mut channels = Channels::new(&counts, main);
            let buffers = channels.places.iter_mut().map(|c| AudioBusBuffers {
                numChannels: c.len() as i32, silenceFlags: 0, __field0: AudioBusBuffers__type0 { channelBuffers32: c.as_mut_ptr() },
            }).collect();
            (channels, buffers)
        };
        steps.sort_by_key(|s| s.0);
        Self {
            processor, rate: rate as f64, notes, steps, inputs: buffers(inputs), outputs: buffers(outputs), changes: Changes::new(), results: Changes::new(),
            events: Events::new(EVENTS + 128), sink: Events::new(0), held: [false; 128], wheels, heard: Vec::with_capacity(MOST_WAITING), edits: Vec::with_capacity(MOST_WAITING),
        }
    }

    fn note(&mut self, at: i32, key: usize, velocity: Option<f64>) {
        if !self.notes {
            return;
        }
        self.held[key] = velocity.is_some();
        let (kind, field) = match velocity {
            Some(v) => (Event_::EventTypes_::kNoteOnEvent, Event__type0 { noteOn: NoteOnEvent { channel: 0, pitch: key as i16, tuning: 0.0, velocity: v as f32, length: 0, noteId: -1 } }),
            None => (Event_::EventTypes_::kNoteOffEvent, Event__type0 { noteOff: NoteOffEvent { channel: 0, pitch: key as i16, velocity: 0.0, noteId: -1, tuning: 0.0 } }),
        };
        self.events.add(Event { busIndex: 0, sampleOffset: at, ppqPosition: 0.0, flags: 0, r#type: kind as u16, __field0: field });
    }

    fn set(&mut self, at: i32, id: u32, value: f64) {
        if let Some(q) = self.changes.queue(id) {
            q.add(at, value);
        }
    }
}

impl Player for Audio {
    fn begin(&mut self) -> bool {
        matches!(unsafe { self.processor.setProcessing(1) }, kResultOk | kNotImplemented | kResultFalse)
    }

    fn end(&mut self) {
        unsafe { self.processor.setProcessing(0) };
    }

    fn process(&mut self, block: &mut Block, time: i64) {
        let n = block.frames;
        for list in [&self.changes, &self.results] {
            list.used.set(0);
        }
        self.events.list.borrow_mut().clear();
        if let Ok(mut edits) = EDITS.try_lock() {
            std::mem::swap(&mut *edits, &mut self.edits);
        }
        for i in 0..self.edits.len() {
            let (id, value) = self.edits[i];
            self.set(0, id, value);
        }
        self.edits.clear();
        for i in 0..block.count.min(EVENTS) {
            let e = block.events[i];
            let (at, key) = (e.at.min(n.saturating_sub(1) as u32) as i32, e.id.min(127) as usize);
            match e.kind {
                Kind::Set => {
                    let steps = self.steps.binary_search_by_key(&e.id, |s| s.0).map_or(0.0, |i| self.steps[i].1);
                    let value = part(e.value, steps);
                    self.set(at, e.id, value);
                    SENT.store(true, Relaxed);
                    moved(e.id);
                    put(&mut self.heard, e.id, value);
                }
                Kind::Bend | Kind::Wheel => {
                    let (id, value) = if e.kind == Kind::Bend { (self.wheels[0], (e.value + 1.0) / 2.0) } else { (self.wheels[1], e.value) };
                    if let Some(id) = id {
                        self.set(at, id, value.clamp(0.0, 1.0));
                    }
                }
                Kind::NoteOn => self.note(at, key, Some(e.value)),
                Kind::NoteOff => self.note(at, key, None),
                Kind::Silence => (0..128).for_each(|key| if self.held[key] { self.note(at, key, None) }),
            }
        }
        // Nothing the plugin wrote last time may come back in.
        self.inputs.0.clear(n);
        self.outputs.0.clear(n);
        for b in self.inputs.1.iter_mut().chain(&mut self.outputs.1) {
            b.silenceFlags = 0;
        }
        // SAFETY: the plugin is not running now.
        unsafe { self.inputs.0.give(block) };
        let moment = block.moment;
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        {
            use ProcessContext_::StatesAndFlags_::*;
            context.state = kTempoValid | kTimeSigValid | kProjectTimeMusicValid | kBarPositionValid | kContTimeValid | if moment.playing { kPlaying } else { 0 };
        }
        context.sampleRate = self.rate;
        context.continousTimeSamples = time;
        context.projectTimeSamples = (moment.beats * 60.0 / moment.tempo.max(1.0) * self.rate) as i64;
        context.projectTimeMusic = moment.beats;
        context.barPositionMusic = (moment.beats / 4.0).floor() * 4.0;
        (context.tempo, context.timeSigNumerator, context.timeSigDenominator) = (moment.tempo, 4, 4);
        let mut data = ProcessData {
            processMode: ProcessModes_::kRealtime as i32, symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32, numSamples: n as i32,
            numInputs: self.inputs.1.len() as i32, numOutputs: self.outputs.1.len() as i32, inputs: self.inputs.1.as_mut_ptr(), outputs: self.outputs.1.as_mut_ptr(),
            inputParameterChanges: self.changes.pointer(), outputParameterChanges: self.results.pointer(),
            inputEvents: self.events.pointer(), outputEvents: self.sink.pointer(), processContext: &mut context,
        };
        let result = unsafe { self.processor.process(&mut data) };
        // What it made is not to be used after an error, so the sound stays as it was.
        if matches!(result, kResultOk | kResultFalse) {
            // SAFETY: as above.
            unsafe { self.outputs.0.take(block) };
        }
        for q in &self.results.queues[..self.results.used.get()] {
            if let Some((_, value)) = q.points.borrow().last() {
                moved(q.id.get());
                put(&mut self.heard, q.id.get(), *value);
            }
        }
        // The main thread only holds this for a moment, but never wait for it.
        if !self.heard.is_empty() && let Ok(mut heard) = HEARD.try_lock() {
            self.heard.retain(|(id, value)| !put(&mut heard, *id, *value));
        }
    }
}

/// Values of settings over the length of a block.
struct Changes {
    queues: Vec<ComWrapper<Queue>>,
    used: Cell<usize>,
}

struct Queue {
    id: Cell<u32>,
    points: RefCell<Vec<(i32, f64)>>,
}

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}
impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl Changes {
    fn new() -> ComWrapper<Self> {
        let queue = |_| ComWrapper::new(Queue { id: Cell::new(0), points: RefCell::new(Vec::with_capacity(EVENTS)) });
        ComWrapper::new(Self { queues: (0..EVENTS).map(queue).collect(), used: Cell::new(0) })
    }
    fn place(&self, id: u32) -> Option<usize> {
        let used = self.used.get();
        if let Some(i) = self.queues[..used].iter().position(|q| q.id.get() == id) {
            return Some(i);
        }
        let new = self.queues.get(used)?;
        new.id.set(id);
        new.points.borrow_mut().clear();
        self.used.set(used + 1);
        Some(used)
    }
    fn queue(&self, id: u32) -> Option<&ComWrapper<Queue>> {
        self.place(id).map(|i| &self.queues[i])
    }
}

impl Queue {
    /// Keeps the points in order. Returns the place of the new one.
    fn add(&self, at: i32, value: f64) -> Option<usize> {
        let mut points = self.points.borrow_mut();
        let i = points.partition_point(|p| p.0 < at);
        if points.get(i).is_some_and(|p| p.0 == at) {
            points[i].1 = value;
        } else if points.len() < points.capacity() {
            points.insert(i, (at, value));
        } else {
            return None;
        }
        Some(i)
    }
}

/// A pointer for the plugin, which does not count as holding the object.
trait Lend<I> {
    fn pointer(&self) -> *mut I;
}
macro_rules! lend {
    ($($class:ty: $interface:ty),*) => {$(
        impl Lend<$interface> for ComWrapper<$class> {
            fn pointer(&self) -> *mut $interface {
                self.as_com_ref::<$interface>().map_or(null_mut(), |r| r.as_ptr())
            }
        }
    )*};
}
lend!(Changes: IParameterChanges, Queue: IParamValueQueue, Events: IEventList, Stream: IBStream, Attributes: IAttributeList, Frame: IPlugFrame);

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> i32 {
        self.used.get() as i32
    }
    unsafe fn getParameterData(&self, index: i32) -> *mut IParamValueQueue {
        self.queues[..self.used.get()].get(index as usize).map_or(null_mut(), Lend::pointer)
    }
    unsafe fn addParameterData(&self, id: *const ParamID, index: *mut i32) -> *mut IParamValueQueue {
        let Some(i) = self.place(unsafe { *id }) else { return null_mut() };
        unsafe { give(index, i as i32) };
        self.queues[i].pointer()
    }
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }
    unsafe fn getPointCount(&self) -> i32 {
        self.points.borrow().len() as i32
    }
    unsafe fn getPoint(&self, index: i32, at: *mut i32, value: *mut ParamValue) -> tresult {
        let Some(p) = self.points.borrow().get(index as usize).copied() else { return kInvalidArgument };
        unsafe {
            give(at, p.0);
            give(value, p.1);
        }
        kResultOk
    }
    unsafe fn addPoint(&self, at: i32, value: ParamValue, index: *mut i32) -> tresult {
        let Some(i) = self.add(at, value) else { return kOutOfMemory };
        unsafe { give(index, i as i32) };
        kResultOk
    }
}

/// Fills a place that a plugin may have left out.
unsafe fn give<T>(place: *mut T, value: T) {
    if !place.is_null() {
        unsafe { place.write(value) };
    }
}

struct Events {
    list: RefCell<Vec<Event>>,
}
impl Class for Events {
    type Interfaces = (IEventList,);
}
impl Events {
    fn new(room: usize) -> ComWrapper<Self> {
        ComWrapper::new(Self { list: RefCell::new(Vec::with_capacity(room)) })
    }
    fn add(&self, e: Event) {
        let mut list = self.list.borrow_mut();
        if list.len() < list.capacity() {
            list.push(e);
        }
    }
}
impl IEventListTrait for Events {
    unsafe fn getEventCount(&self) -> i32 {
        self.list.borrow().len() as i32
    }
    unsafe fn getEvent(&self, index: i32, e: *mut Event) -> tresult {
        let Some(found) = self.list.borrow().get(index as usize).copied() else { return kInvalidArgument };
        unsafe { give(e, found) };
        kResultOk
    }
    unsafe fn addEvent(&self, _: *mut Event) -> tresult {
        kResultOk
    }
}

/// Bytes that a plugin reads or writes.
struct Stream {
    data: RefCell<Vec<u8>>,
    at: Cell<usize>,
}
impl Class for Stream {
    type Interfaces = (IBStream,);
}
impl Stream {
    fn new(data: Vec<u8>) -> ComWrapper<Self> {
        ComWrapper::new(Self { data: RefCell::new(data), at: Cell::new(0) })
    }
}
impl IBStreamTrait for Stream {
    unsafe fn read(&self, to: *mut c_void, size: i32, done: *mut i32) -> tresult {
        let data = self.data.borrow();
        let left = data.get(self.at.get()..).unwrap_or_default();
        let n = left.len().min(size.max(0) as usize);
        unsafe {
            std::ptr::copy_nonoverlapping(left.as_ptr(), to.cast(), n);
            give(done, n as i32);
        }
        self.at.set(self.at.get() + n);
        kResultOk
    }
    unsafe fn write(&self, from: *mut c_void, size: i32, done: *mut i32) -> tresult {
        let (mut data, at, n) = (self.data.borrow_mut(), self.at.get(), size.max(0) as usize);
        if at + n > crate::MOST_STATE as usize {
            return kOutOfMemory;
        }
        if data.len() < at + n {
            data.resize(at + n, 0);
        }
        unsafe {
            std::ptr::copy_nonoverlapping(from.cast(), data[at..].as_mut_ptr(), n);
            give(done, n as i32);
        }
        self.at.set(at + n);
        kResultOk
    }
    unsafe fn seek(&self, to: i64, mode: i32, result: *mut i64) -> tresult {
        let from = match mode as u32 {
            m if m == IBStream_::IStreamSeekMode_::kIBSeekSet => 0,
            m if m == IBStream_::IStreamSeekMode_::kIBSeekCur => self.at.get(),
            m if m == IBStream_::IStreamSeekMode_::kIBSeekEnd => self.data.borrow().len(),
            _ => return kInvalidArgument,
        };
        let Some(at) = (from as i64).checked_add(to).filter(|at| (0..=crate::MOST_STATE as i64).contains(at)) else { return kInvalidArgument };
        self.at.set(at as usize);
        unsafe { give(result, at) };
        kResultOk
    }
    unsafe fn tell(&self, at: *mut i64) -> tresult {
        unsafe { give(at, self.at.get() as i64) };
        kResultOk
    }
}

/// What the plugin's objects send each other.
struct Message {
    id: RefCell<CString>,
    attributes: ComWrapper<Attributes>,
}
impl Class for Message {
    type Interfaces = (IMessage,);
}
impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.borrow().as_ptr()
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        if !id.is_null() {
            self.id.replace(unsafe { CStr::from_ptr(id) }.into());
        }
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes.pointer()
    }
}

enum Attribute {
    Int(i64),
    Float(f64),
    Text(Vec<TChar>),
    Bytes(Box<[u8]>),
}

#[derive(Default)]
struct Attributes(RefCell<HashMap<CString, Attribute>>);
impl Class for Attributes {
    type Interfaces = (IAttributeList,);
}
impl Attributes {
    unsafe fn put(&self, id: IAttrID, value: Attribute) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.0.borrow_mut().insert(unsafe { CStr::from_ptr(id) }.into(), value);
        kResultOk
    }
    /// Passes on a value if it is there and of the right kind.
    unsafe fn get(&self, id: IAttrID, take: impl FnOnce(&Attribute) -> bool) -> tresult {
        let found = !id.is_null() && self.0.borrow().get(unsafe { CStr::from_ptr(id) }).is_some_and(take);
        if found { kResultOk } else { kResultFalse }
    }
}
impl IAttributeListTrait for Attributes {
    unsafe fn setInt(&self, id: IAttrID, value: i64) -> tresult {
        unsafe { self.put(id, Attribute::Int(value)) }
    }
    unsafe fn getInt(&self, id: IAttrID, to: *mut i64) -> tresult {
        unsafe { self.get(id, |a| matches!(a, Attribute::Int(x) if { give(to, *x); true })) }
    }
    unsafe fn setFloat(&self, id: IAttrID, value: f64) -> tresult {
        unsafe { self.put(id, Attribute::Float(value)) }
    }
    unsafe fn getFloat(&self, id: IAttrID, to: *mut f64) -> tresult {
        unsafe { self.get(id, |a| matches!(a, Attribute::Float(x) if { give(to, *x); true })) }
    }
    unsafe fn setString(&self, id: IAttrID, text: *const TChar) -> tresult {
        if text.is_null() {
            return kInvalidArgument;
        }
        unsafe {
            let size = (0..).take_while(|i| *text.add(*i) != 0).count();
            self.put(id, Attribute::Text(std::slice::from_raw_parts(text, size).into()))
        }
    }
    unsafe fn getString(&self, id: IAttrID, to: *mut TChar, bytes: u32) -> tresult {
        let room = bytes as usize / size_of::<TChar>();
        unsafe {
            self.get(id, |a| {
                let Attribute::Text(t) = a else { return false };
                let n = t.len().min(room.saturating_sub(1));
                if room > 0 {
                    std::ptr::copy_nonoverlapping(t.as_ptr(), to, n);
                    to.add(n).write(0);
                }
                room > 0
            })
        }
    }
    unsafe fn setBinary(&self, id: IAttrID, data: *const c_void, size: u32) -> tresult {
        if data.is_null() && size > 0 {
            return kInvalidArgument;
        }
        let bytes = if size == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) } };
        unsafe { self.put(id, Attribute::Bytes(bytes.into())) }
    }
    unsafe fn getBinary(&self, id: IAttrID, data: *mut *const c_void, size: *mut u32) -> tresult {
        // The bytes stay where they are until the value is replaced or the list goes.
        unsafe {
            self.get(id, |a| matches!(a, Attribute::Bytes(b) if {
                give(data, b.as_ptr().cast());
                give(size, b.len() as u32);
                true
            }))
        }
    }
}

// What the plugin may ask of the host.

struct Host;
impl Class for Host {
    type Interfaces = (IHostApplication, IRunLoop);
}
impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        let mut out: String128 = [0; 128];
        out.iter_mut().zip("Headnod".encode_utf16()).for_each(|(o, c)| *o = c as TChar);
        unsafe { give(name, out) };
        kResultOk
    }
    unsafe fn createInstance(&self, class: *mut TUID, _: *mut TUID, to: *mut *mut c_void) -> tresult {
        let is = |iid: &[u8; 16]| unsafe { *class.cast::<[u8; 16]>() == *iid };
        let made = if is(&IMessage::IID) {
            let message = Message { id: RefCell::default(), attributes: ComWrapper::new(Attributes::default()) };
            ComWrapper::new(message).to_com_ptr::<IMessage>().map(|p| p.into_raw().cast())
        } else if is(&IAttributeList::IID) {
            ComWrapper::new(Attributes::default()).to_com_ptr::<IAttributeList>().map(|p| p.into_raw().cast())
        } else {
            None
        };
        let result = if made.is_some() { kResultOk } else { kNoInterface };
        unsafe { give(to, made.unwrap_or(null_mut())) };
        result
    }
}

struct Handler;
impl Class for Handler {
    type Interfaces = (IComponentHandler, IComponentHandler2);
}
impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        put(&mut EDITS.lock().unwrap_or_else(|e| e.into_inner()), id, value.clamp(0.0, 1.0));
        moved(id);
        TOUCHED.store(true, Relaxed);
        kResultOk
    }
    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: i32) -> tresult {
        use RestartFlags_::*;
        let is = |f| flags & f != 0;
        if is(kReloadComponent) || is(kIoChanged) || is(kLatencyChanged) {
            RESTART.store(true, Release);
        }
        if is(kParamValuesChanged) || is(kReloadComponent) {
            DESCRIBE.store(true, Relaxed);
            TOUCHED.store(true, Relaxed);
        }
        if is(kParamTitlesChanged) || is(kReloadComponent) {
            RENAMED.store(true, Relaxed);
        }
        kResultOk
    }
}
impl IComponentHandler2Trait for Handler {
    unsafe fn setDirty(&self, state: TBool) -> tresult {
        if state != 0 {
            runner::dirty();
        }
        kResultOk
    }
    unsafe fn requestOpenEditor(&self, _: FIDString) -> tresult {
        kNotImplemented
    }
    unsafe fn startGroupEdit(&self) -> tresult {
        kResultOk
    }
    unsafe fn finishGroupEdit(&self) -> tresult {
        kResultOk
    }
}

thread_local! {
    // Windows only belong to the main thread.
    static TIMERS: RefCell<Vec<(u32, ComPtr<ITimerHandler>)>> = const { RefCell::new(vec![]) };
    static SOURCES: RefCell<Vec<(i32, ComPtr<IEventHandler>)>> = const { RefCell::new(vec![]) };
}

fn register_source(handler: *mut IEventHandler, fd: i32) -> tresult {
    let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
    SOURCES.with_borrow_mut(|s| s.push((fd, handler.to_com_ptr())));
    window::watch(fd, window::READ);
    kResultOk
}
fn unregister_source(handler: *mut IEventHandler) -> tresult {
    // Dropped after the list is free again, because that may run code of the plugin.
    let gone: Vec<_> = SOURCES.with_borrow_mut(|s| s.extract_if(.., |s| s.1.as_ptr() == handler).collect());
    for (fd, _) in &gone {
        if !SOURCES.with_borrow(|s| s.iter().any(|s| s.0 == *fd)) {
            window::forget(*fd);
        }
    }
    if gone.is_empty() { kInvalidArgument } else { kResultOk }
}
fn register_timer(handler: *mut ITimerHandler, every: u64) -> tresult {
    let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
    let id = window::every(Duration::from_millis(every));
    TIMERS.with_borrow_mut(|t| t.push((id, handler.to_com_ptr())));
    kResultOk
}
fn unregister_timer(handler: *mut ITimerHandler) -> tresult {
    let gone: Vec<_> = TIMERS.with_borrow_mut(|t| t.extract_if(.., |t| t.1.as_ptr() == handler).collect());
    for (id, _) in &gone {
        window::cancel(*id);
    }
    if gone.is_empty() { kInvalidArgument } else { kResultOk }
}

// Plugins look for this in either place.
macro_rules! run_loop {
    ($($class:ty),*) => {$(
        impl IRunLoopTrait for $class {
            unsafe fn registerEventHandler(&self, handler: *mut IEventHandler, fd: FileDescriptor) -> tresult {
                register_source(handler, fd)
            }
            unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
                unregister_source(handler)
            }
            unsafe fn registerTimer(&self, handler: *mut ITimerHandler, every: TimerInterval) -> tresult {
                register_timer(handler, every)
            }
            unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
                unregister_timer(handler)
            }
        }
    )*};
}
run_loop!(Host, Frame);

struct Frame;
impl Class for Frame {
    type Interfaces = (IPlugFrame, IRunLoop);
}
impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, _: *mut IPlugView, size: *mut ViewRect) -> tresult {
        let Some(r) = (unsafe { size.as_ref() }) else { return kInvalidArgument };
        window::want((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
        kResultOk
    }
}

struct View {
    view: ComPtr<IPlugView>,
    frame: ComWrapper<Frame>,
    attached: bool,
}

fn area((w, h): (u32, u32)) -> ViewRect {
    ViewRect { left: 0, top: 0, right: w as i32, bottom: h as i32 }
}

impl Face for View {
    fn inside(&self) -> bool {
        true
    }
    fn create(&mut self) -> bool {
        unsafe { self.view.setFrame(self.frame.pointer()) };
        true
    }
    fn scale(&mut self, scale: f64) {
        if let Some(v) = self.view.cast::<IPlugViewContentScaleSupport>() {
            unsafe { v.setContentScaleFactor(scale as f32) };
        }
    }
    fn resizable(&self) -> bool {
        unsafe { self.view.canResize() == kResultOk }
    }
    fn size(&self) -> Option<(u32, u32)> {
        let mut r = area((0, 0));
        let known = unsafe { self.view.getSize(&mut r) } == kResultOk;
        known.then(|| ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)).filter(|(w, h)| *w > 0 && *h > 0)
    }
    fn attach(&mut self, x11: u32) -> bool {
        self.attached = unsafe { self.view.attached(x11 as usize as *mut c_void, kPlatformTypeX11EmbedWindowID) } == kResultOk;
        self.attached
    }
    fn resize(&mut self, size: (u32, u32)) {
        let mut r = area(size);
        unsafe {
            self.view.checkSizeConstraint(&mut r);
            self.view.onSize(&mut r);
        }
    }
    fn granted(&mut self, size: (u32, u32)) {
        unsafe { self.view.onSize(&mut area(size)) };
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            if self.attached {
                self.view.removed();
            }
            self.view.setFrame(null_mut());
        }
    }
}
