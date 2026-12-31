//! The other end: a process that runs one plugin.
use crate::shared::{Block, EVENTS, Event, FRAMES, Kind, Memory, pass, wait};
use crate::{Answer, Description, Info, MEMORY, Request, SOCKET, Setting, receive, send};
use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
use crate::window::{self, Window};
use clap_sys::ext::{audio_ports::*, gui::*, latency::*, log::*, note_ports::*, params::*, posix_fd_support::*, state::*, thread_check::*, timer_support::*};
use clap_sys::factory::plugin_factory::*;
use clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;
use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::plugin_features::CLAP_PLUGIN_FEATURE_INSTRUMENT;
use clap_sys::process::{CLAP_PROCESS_ERROR, clap_process};
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::{CLAP_VERSION, clap_version_is_compatible};
use std::ffi::{CStr, CString, c_char, c_void};
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::*};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

// There is only one plugin in the process, so what it asks of the host can be global.
static CALLBACK: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD: AtomicI32 = AtomicI32::new(0);
static AUDIO_THREAD: AtomicI32 = AtomicI32::new(0);

/// How often the main thread looks after the plugin's wishes.
const REST: i32 = 10;

fn thread() -> i32 {
    // SAFETY: always succeeds.
    unsafe { libc::gettid() }
}

pub fn run() -> ! {
    MAIN_THREAD.store(thread(), Relaxed);
    crate::guard::ready();
    // SAFETY: the app opened both for this process, and nothing else uses them.
    let mut socket = unsafe { UnixStream::from_raw_fd(SOCKET) };
    let Ok(memory) = Memory::map(MEMORY) else { std::process::exit(1) };
    let memory = Arc::new(memory);
    // A thread that stopped working would look like a slow plugin.
    std::panic::set_hook(Box::new(|p| {
        eprintln!("the plugin's host failed: {p}");
        std::process::abort();
    }));
    let app = parent();
    // The main thread may be stuck inside the plugin when the app ends.
    std::thread::spawn(move || {
        while parent() == app {
            std::thread::sleep(Duration::from_secs(1));
        }
        std::process::exit(0);
    });
    let mut plugin: Option<Loaded> = None;
    loop {
        if let Some(p) = &mut plugin {
            p.look_after();
        }
        let mut from = window::sources();
        let own = from.len();
        let more = [Some(SOCKET), plugin.as_ref().and_then(|p| p.window.as_ref()?.descriptor())];
        from.extend(more.into_iter().flatten().map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }));
        let rest = window::due().map_or(REST, |d| REST.min(d.as_micros().div_ceil(1000) as i32));
        // SAFETY: valid entries.
        let ready = unsafe { libc::poll(from.as_mut_ptr(), from.len() as _, rest) };
        if let Some(p) = &plugin {
            window::tell(p.plugin, p.timers, p.fds, &from[..own]);
        }
        if ready <= 0 || from[own].revents == 0 {
            continue;
        }
        let Ok((request, bytes)) = receive::<Request>(&mut socket) else { break };
        // What the plugin asked for meanwhile, such as another delay, is part of the answer.
        if let Some(p) = &mut plugin {
            p.look_after();
        }
        let mut out = vec![];
        let answer = answer(&mut plugin, &memory, request, &bytes, &mut out).unwrap_or_else(Answer::Refused);
        if send(&mut socket, &answer, &out).is_err() {
            break;
        }
    }
    drop(plugin);
    // Leaves out what plugins do when a program ends, which often fails and matters to nobody.
    // SAFETY: ends the process.
    unsafe { libc::_exit(0) }
}

fn parent() -> i32 {
    // SAFETY: always succeeds.
    unsafe { libc::getppid() }
}

fn answer(plugin: &mut Option<Loaded>, memory: &Arc<Memory>, request: Request, bytes: &[u8], out: &mut Vec<u8>) -> Result<Answer, String> {
    match request {
        Request::Scan { file } => return Ok(Answer::Found(Factory::load(&file)?.descriptions())),
        Request::Open { file, id, rate } => {
            let loaded = plugin.insert(Loaded::open(&file, &id, rate, memory.clone())?);
            return Ok(Answer::Opened(loaded.info()));
        }
        _ => {}
    }
    let p = plugin.as_mut().ok_or("no plugin is open")?;
    match request {
        Request::Settings { read } => Ok(Answer::Settings(p.settings(&read))),
        Request::Text { id, value } => Ok(Answer::Text(p.text(id, value))),
        Request::Save => p.save(out).map(|()| Answer::State),
        Request::Load => p.load(bytes).map(|()| Answer::State),
        Request::Window { title } => p.show(title).map(|()| Answer::State),
        Request::Scan { .. } | Request::Open { .. } => Err("already answered".into()),
    }
}

/// Text from a plugin, which may be missing or not quite text.
fn text(at: *const c_char) -> String {
    // SAFETY: plugins give null or text that ends in a zero.
    if at.is_null() { String::new() } else { unsafe { CStr::from_ptr(at) }.to_string_lossy().trim().into() }
}

/// Text from a field of a fixed size.
fn field(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).trim().into()
}

struct Factory(*const clap_plugin_factory);

impl Factory {
    fn load(file: &Path) -> Result<Self, String> {
        let path = CString::new(file.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        // SAFETY: loading a library runs its code, which is what this process is for. It is never
        // unloaded, so everything in it stays valid.
        unsafe {
            let library = Box::leak(Box::new(libloading::Library::new(file).map_err(|e| {
                // The reason is one level down.
                let why = std::error::Error::source(&e).map_or_else(|| e.to_string(), |s| s.to_string());
                format!("it could not be loaded: {}", why.trim_start_matches(&format!("{}: ", file.display())))
            })?));
            let entry = *library.get::<*const clap_plugin_entry>(b"clap_entry\0").map_err(|_| "it is not a CLAP plugin")?;
            let entry = entry.as_ref().ok_or("it is not a CLAP plugin")?;
            if !clap_version_is_compatible(entry.clap_version) {
                return Err("it was made for an early version of CLAP".into());
            }
            if !entry.init.is_some_and(|f| f(path.as_ptr())) {
                return Err("it could not start".into());
            }
            let factory = entry.get_factory.map_or(null(), |f| f(CLAP_PLUGIN_FACTORY_ID.as_ptr())).cast::<clap_plugin_factory>();
            if factory.is_null() { Err("the file has no plugins".into()) } else { Ok(Self(factory)) }
        }
    }

    fn descriptions(&self) -> Vec<Description> {
        // SAFETY: the factory is valid, and the places asked for exist.
        unsafe {
            let count = (*self.0).get_plugin_count.map_or(0, |f| f(self.0)).min(10_000);
            (0..count).filter_map(|i| (*self.0).get_plugin_descriptor.and_then(|f| f(self.0, i).as_ref())).map(describe).collect()
        }
    }
}

fn describe(d: &clap_plugin_descriptor) -> Description {
    let mut instrument = false;
    let mut at = d.features;
    // SAFETY: a list of texts that ends in null.
    unsafe {
        while !at.is_null() && !(*at).is_null() {
            instrument |= CStr::from_ptr(*at) == CLAP_PLUGIN_FEATURE_INSTRUMENT;
            at = at.add(1);
        }
    }
    Description { id: text(d.id), name: text(d.name), vendor: text(d.vendor), version: text(d.version), instrument }
}

/// A plugin that is running.
struct Loaded {
    plugin: *const clap_plugin,
    params: Option<&'static clap_plugin_params>,
    /// Its settings when it last described them, because some plugins take seconds to do that.
    described: Vec<Setting>,
    state: Option<&'static clap_plugin_state>,
    rate: u32,
    memory: Arc<Memory>,
    audio: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
    notes: bool,
    sound: bool,
    gui: Option<&'static clap_plugin_gui>,
    timers: Option<&'static clap_plugin_timer_support>,
    fds: Option<&'static clap_plugin_posix_fd_support>,
    window: Option<Window>,
    /// When it last opened its window or got a state.
    changed: Instant,
}

/// What the audio thread needs.
struct Audio {
    plugin: *const clap_plugin,
    memory: Arc<Memory>,
    stop: Arc<AtomicBool>,
    inputs: Ports,
    outputs: Ports,
    /// Whether notes are sent as MIDI, because the plugin knows nothing else.
    midi: bool,
}

// SAFETY: CLAP allows exactly this: one thread for sound, while the main thread does the rest.
unsafe impl Send for Audio {}

/// Buffers for all of a plugin's inputs or outputs, of which only the main one is used.
struct Ports {
    buffers: Vec<clap_audio_buffer>,
    channels: Vec<Vec<*mut f32>>,
    sound: Vec<Vec<f32>>,
    main: Option<usize>,
}

impl Ports {
    fn new(counts: &[u32], main: Option<usize>) -> Self {
        let mut sound: Vec<_> = (0..counts.iter().sum()).map(|_| vec![0.0f32; FRAMES]).collect();
        let mut each = sound.iter_mut().map(|s| s.as_mut_ptr());
        let mut channels: Vec<Vec<_>> = counts.iter().map(|n| each.by_ref().take(*n as usize).collect()).collect();
        let buffers = channels.iter_mut().map(|c| clap_audio_buffer {
            data32: c.as_mut_ptr(), data64: null_mut(), channel_count: c.len() as u32, latency: 0, constant_mask: 0,
        }).collect();
        Self { buffers, channels, sound, main }
    }
    fn main(&self) -> &[*mut f32] {
        self.main.map_or(&[], |i| &self.channels[i])
    }
}

macro_rules! extension {
    ($plugin:expr, $id:expr, $kind:ty) => {
        // SAFETY: the extension has the type that belongs to its name, for as long as the plugin exists.
        unsafe { (*$plugin).get_extension.and_then(|f| f($plugin, $id.as_ptr()).cast::<$kind>().as_ref()) }
    };
}

impl Loaded {
    fn open(file: &Path, id: &str, rate: u32, memory: Arc<Memory>) -> Result<Self, String> {
        let factory = Factory::load(file)?;
        let name = CString::new(id).map_err(|e| e.to_string())?;
        // SAFETY: the factory is valid, and the host lives forever.
        let plugin = unsafe { (*factory.0).create_plugin.map_or(null(), |f| f(factory.0, &raw const HOST, name.as_ptr())) };
        if plugin.is_null() {
            return Err("the file does not have this plugin".into());
        }
        // SAFETY: just created.
        if !unsafe { (*plugin).init.is_some_and(|f| f(plugin)) } {
            return Err("it could not start".into());
        }
        let mut p = Self {
            plugin, rate, memory, audio: None, notes: false, sound: false, described: vec![],
            params: extension!(plugin, CLAP_EXT_PARAMS, clap_plugin_params), state: extension!(plugin, CLAP_EXT_STATE, clap_plugin_state),
            gui: extension!(plugin, CLAP_EXT_GUI, clap_plugin_gui).filter(|g| window::possible(plugin, g)), window: None, changed: Instant::now(),
            timers: extension!(plugin, CLAP_EXT_TIMER_SUPPORT, clap_plugin_timer_support), fds: extension!(plugin, CLAP_EXT_POSIX_FD_SUPPORT, clap_plugin_posix_fd_support),
        };
        p.start()?;
        Ok(p)
    }

    /// Sizes of the plugin's inputs or outputs, and which is the main one.
    fn ports(&self, input: bool) -> (Vec<u32>, Option<usize>) {
        let Some(ext) = extension!(self.plugin, CLAP_EXT_AUDIO_PORTS, clap_plugin_audio_ports) else { return (vec![], None) };
        // SAFETY: valid extension; the plugin fills the zeroed place.
        unsafe {
            let count = ext.count.map_or(0, |f| f(self.plugin, input)).min(64);
            let ports: Vec<_> = (0..count).map(|i| {
                let mut info: clap_audio_port_info = std::mem::zeroed();
                let known = ext.get.is_some_and(|f| f(self.plugin, i, input, &mut info));
                if known { (info.channel_count.min(64), info.flags & CLAP_AUDIO_PORT_IS_MAIN != 0) } else { (0, false) }
            }).collect();
            let main = ports.iter().position(|p| p.1 && p.0 > 0).or(ports.iter().position(|p| p.0 > 0));
            (ports.iter().map(|p| p.0).collect(), main)
        }
    }

    fn start(&mut self) -> Result<(), String> {
        let (inputs, outputs) = (self.ports(true), self.ports(false));
        self.sound = inputs.1.is_some();
        let mut midi = false;
        if let Some(ext) = extension!(self.plugin, CLAP_EXT_NOTE_PORTS, clap_plugin_note_ports) {
            // SAFETY: as in `ports`.
            unsafe {
                self.notes = ext.count.is_some_and(|f| f(self.plugin, true) > 0);
                let mut info: clap_note_port_info = std::mem::zeroed();
                midi = self.notes && ext.get.is_some_and(|f| f(self.plugin, 0, true, &mut info)) && info.supported_dialects & CLAP_NOTE_DIALECT_CLAP == 0;
            }
        }
        if outputs.1.is_none() {
            return Err("it makes no sound".into());
        }
        // SAFETY: initialized and not active.
        if !unsafe { (*self.plugin).activate.is_some_and(|f| f(self.plugin, self.rate as f64, 1, FRAMES as u32)) } {
            return Err("it does not work with these sound settings".into());
        }
        let latency = extension!(self.plugin, CLAP_EXT_LATENCY, clap_plugin_latency).and_then(|e| e.get);
        // SAFETY: allowed on the main thread while active.
        self.memory.latency.store(latency.map_or(0, |f| unsafe { f(self.plugin) }), Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        let audio = Audio {
            plugin: self.plugin, memory: self.memory.clone(), stop: stop.clone(), midi,
            inputs: Ports::new(&inputs.0, inputs.1), outputs: Ports::new(&outputs.0, outputs.1),
        };
        self.audio = Some((std::thread::spawn(move || audio.run()), stop));
        Ok(())
    }

    fn stop(&mut self) {
        if let Some((thread, stop)) = self.audio.take() {
            stop.store(true, Relaxed);
            let _ = thread.join();
            // SAFETY: active, and its audio thread has ended.
            unsafe {
                if let Some(f) = (*self.plugin).deactivate {
                    f(self.plugin);
                }
            }
        }
    }

    /// Opens the plugin's window, or closes it if there is no title for it.
    fn show(&mut self, title: Option<String>) -> Result<(), String> {
        match (&self.window, title) {
            (_, None) => self.window = None,
            (Some(w), _) => w.raise(),
            (None, Some(title)) => {
                self.window = Some(Window::open(self.plugin, self.gui.ok_or("This plugin has no window of its own.")?, &title)?);
                self.changed = Instant::now();
            }
        }
        self.memory.window.store(self.window.is_some() as u32, Relaxed);
        Ok(())
    }

    /// Does what the plugin asked for.
    fn look_after(&mut self) {
        if let Some(w) = &mut self.window {
            // Only what happens while the window is open is the user's doing, apart from what the plugin
            // does to itself when it opens one or gets a state.
            if TOUCHED.swap(false, Relaxed) && self.changed.elapsed() > UNSETTLED {
                self.memory.touched.fetch_add(1, Relaxed);
            }
            if !w.look_after() {
                self.window = None;
                self.memory.window.store(0, Relaxed);
            }
        }
        if CALLBACK.swap(false, AcqRel) {
            // SAFETY: this is the main thread.
            unsafe {
                if let Some(f) = (*self.plugin).on_main_thread {
                    f(self.plugin);
                }
            }
        }
        if RESTART.swap(false, AcqRel) {
            self.stop();
            if let Err(e) = self.start() {
                eprintln!("the plugin did not start again: {e}");
                std::process::exit(1);
            }
        }
    }

    fn info(&mut self) -> Info {
        // SAFETY: a plugin's description stays valid, and is required.
        let description = unsafe { (*self.plugin).desc.as_ref() }.map_or_else(Description::default, describe);
        Info { description, settings: self.settings(&[]), notes: self.notes, sound: self.sound, window: self.gui.is_some() }
    }

    /// Its settings. The values are read again for those in `read` or known to have moved, and for all if
    /// the plugin has said that something changed. Always reading all would take some plugins seconds.
    fn settings(&mut self, read: &[u32]) -> Vec<Setting> {
        let mut read = read.to_vec();
        {
            let mut moved = MOVED.lock().unwrap_or_else(|e| e.into_inner());
            read.extend_from_slice(&moved);
            moved.clear();
            moved.reserve(MOST_MOVED);
        }
        if DESCRIBE.swap(false, Relaxed) {
            self.described = self.describe();
        } else if let Some(get) = self.params.and_then(|e| e.get_value) {
            for s in self.described.iter_mut().filter(|s| read.contains(&s.id)) {
                let mut value = s.value;
                // SAFETY: valid extension on the main thread.
                if unsafe { get(self.plugin, s.id, &mut value) } && value.is_finite() {
                    s.value = value;
                }
            }
        }
        self.described.clone()
    }

    fn describe(&self) -> Vec<Setting> {
        let Some(ext) = self.params else { return vec![] };
        // SAFETY: valid extension on the main thread.
        unsafe {
            let count = ext.count.map_or(0, |f| f(self.plugin)).min(100_000);
            (0..count).filter_map(|i| {
                let mut info: clap_param_info = std::mem::zeroed();
                let shown = ext.get_info.is_some_and(|f| f(self.plugin, i, &mut info)) && info.flags & (CLAP_PARAM_IS_HIDDEN | CLAP_PARAM_IS_READONLY) == 0;
                let sensible = [info.min_value, info.max_value, info.default_value].iter().all(|x| x.is_finite()) && info.min_value < info.max_value;
                if !shown || !sensible {
                    return None;
                }
                let mut value = info.default_value;
                if !ext.get_value.is_some_and(|f| f(self.plugin, info.id, &mut value)) || !value.is_finite() {
                    value = info.default_value;
                }
                let stepped = info.flags & CLAP_PARAM_IS_STEPPED != 0;
                Some(Setting {
                    id: info.id, name: field(&info.name), group: field(&info.module), min: info.min_value, max: info.max_value, default: info.default_value, value,
                    stepped, automatable: info.flags & CLAP_PARAM_IS_AUTOMATABLE != 0,
                })
            }).collect()
        }
    }

    fn text(&self, id: u32, value: f64) -> String {
        let mut out = [0; 256];
        // SAFETY: valid extension; the plugin is told how much room there is.
        let known = unsafe { self.params.and_then(|e| e.value_to_text).is_some_and(|f| f(self.plugin, id, value, out.as_mut_ptr(), out.len() as u32 - 1)) };
        if known { field(&out) } else { format!("{value:.2}") }
    }

    fn save(&self, out: &mut Vec<u8>) -> Result<(), String> {
        unsafe extern "C" fn write(stream: *const clap_ostream, from: *const c_void, size: u64) -> i64 {
            // SAFETY: `ctx` is the list below, and the plugin says how much it has.
            unsafe { (*(*stream).ctx.cast::<Vec<u8>>()).extend_from_slice(std::slice::from_raw_parts(from.cast(), size as usize)) };
            size as i64
        }
        // One without this has nothing to remember.
        let Some(save) = self.state.and_then(|s| s.save) else { return Ok(()) };
        let stream = clap_ostream { ctx: (&raw mut *out).cast(), write: Some(write) };
        // SAFETY: the stream outlives the call.
        if unsafe { save(self.plugin, &stream) } { Ok(()) } else { Err("the plugin could not save its settings".into()) }
    }

    fn load(&mut self, bytes: &[u8]) -> Result<(), String> {
        unsafe extern "C" fn read(stream: *const clap_istream, to: *mut c_void, size: u64) -> i64 {
            // SAFETY: `ctx` is the rest of the bytes below, and the plugin has this much room.
            unsafe {
                let left = &mut *(*stream).ctx.cast::<&[u8]>();
                let n = left.len().min(size as usize);
                std::ptr::copy_nonoverlapping(left.as_ptr(), to.cast(), n);
                *left = &left[n..];
                n as i64
            }
        }
        let Some(load) = self.state.and_then(|s| s.load).filter(|_| !bytes.is_empty()) else { return Ok(()) };
        let mut left = bytes;
        let stream = clap_istream { ctx: (&raw mut left).cast(), read: Some(read) };
        // SAFETY: the stream outlives the call.
        if unsafe { load(self.plugin, &stream) } {
            DESCRIBE.store(true, Relaxed);
            self.changed = Instant::now();
            Ok(())
        } else { Err("the plugin could not read its settings".into()) }
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        self.window = None;
        self.stop();
        // SAFETY: not active, and never used again.
        unsafe {
            if let Some(f) = (*self.plugin).destroy {
                f(self.plugin);
            }
        }
    }
}

/// An event in the form that plugins read.
#[repr(C)]
#[derive(Clone, Copy)]
union Raw {
    header: clap_event_header,
    note: clap_event_note,
    param: clap_event_param_value,
    midi: clap_event_midi,
}

impl Raw {
    fn new(e: &Event, frames: usize, midi: bool) -> Self {
        let header = |size: usize, type_| clap_event_header {
            size: size as u32, time: e.at.min(frames.saturating_sub(1) as u32), space_id: CLAP_CORE_EVENT_SPACE_ID, type_, flags: 0,
        };
        let key = e.id.min(127);
        match e.kind {
            Kind::Set => Self { param: clap_event_param_value {
                header: header(size_of::<clap_event_param_value>(), CLAP_EVENT_PARAM_VALUE), param_id: e.id, cookie: null_mut(),
                note_id: -1, port_index: -1, channel: -1, key: -1, value: e.value,
            } },
            kind if midi => {
                let data = match kind {
                    Kind::NoteOn => [0x90, key as u8, (e.value * 127.0).round().clamp(1.0, 127.0) as u8],
                    Kind::NoteOff => [0x80, key as u8, 0],
                    // All sound off.
                    _ => [0xb0, 120, 0],
                };
                Self { midi: clap_event_midi { header: header(size_of::<clap_event_midi>(), CLAP_EVENT_MIDI), port_index: 0, data } }
            }
            kind => {
                let (type_, key) = match kind {
                    Kind::NoteOn => (CLAP_EVENT_NOTE_ON, key as i16),
                    Kind::NoteOff => (CLAP_EVENT_NOTE_OFF, key as i16),
                    _ => (CLAP_EVENT_NOTE_CHOKE, -1),
                };
                let everywhere = if key < 0 { -1 } else { 0 };
                Self { note: clap_event_note { header: header(size_of::<clap_event_note>(), type_), note_id: -1, port_index: everywhere, channel: everywhere, key, velocity: e.value } }
            }
        }
    }
}

unsafe extern "C" fn event_count(list: *const clap_input_events) -> u32 {
    // SAFETY: `ctx` is the list made in `process`.
    unsafe { &*(*list).ctx.cast::<Vec<Raw>>() }.len() as u32
}

unsafe extern "C" fn event_at(list: *const clap_input_events, i: u32) -> *const clap_event_header {
    // SAFETY: as above, and every event begins with its header.
    unsafe { &*(*list).ctx.cast::<Vec<Raw>>() }.get(i as usize).map_or(null(), |e| (&raw const *e).cast())
}

unsafe extern "C" fn take_event(_: *const clap_output_events, event: *const clap_event_header) -> bool {
    // SAFETY: the plugin gives a valid event. Settings only move by themselves if someone turns them.
    let kind = unsafe { event.as_ref() }.filter(|e| e.space_id == CLAP_CORE_EVENT_SPACE_ID).map(|e| e.type_);
    if matches!(kind, Some(CLAP_EVENT_PARAM_VALUE | CLAP_EVENT_PARAM_GESTURE_END)) {
        TOUCHED.store(true, Relaxed);
    }
    if kind == Some(CLAP_EVENT_PARAM_VALUE) {
        // SAFETY: that is what this type means.
        moved(unsafe { (*event.cast::<clap_event_param_value>()).param_id });
    }
    true
}

impl Audio {
    fn run(mut self) {
        AUDIO_THREAD.store(thread(), Relaxed);
        // The app makes it real-time once it knows its number.
        crate::guard::watch(thread());
        self.memory.thread.store(thread() as u32, Relaxed);
        // SAFETY: active, and this is the audio thread.
        let started = unsafe { (*self.plugin).start_processing.is_none_or(|f| f(self.plugin)) };
        let mut events = Vec::with_capacity(EVENTS);
        let memory = self.memory.clone();
        let mut seen = memory.answered.load(Relaxed);
        let mut time = 0;
        while !self.stop.load(Relaxed) {
            if !wait(&memory.asked, seen, Duration::from_millis(50)) {
                continue;
            }
            seen = memory.asked.load(Acquire);
            // SAFETY: it was passed to us, until the answer.
            let block = unsafe { memory.block() };
            block.frames = block.frames.min(FRAMES);
            if started {
                self.process(block, &mut events, time);
            }
            time += block.frames as i64;
            pass(&memory.answered, seen);
        }
        // SAFETY: as above.
        unsafe {
            if let Some(f) = (*self.plugin).stop_processing.filter(|_| started) {
                f(self.plugin);
            }
        }
        AUDIO_THREAD.store(0, Relaxed);
        self.memory.thread.store(0, Relaxed);
    }

    fn process(&mut self, block: &mut Block, events: &mut Vec<Raw>, time: i64) {
        let n = block.frames;
        events.clear();
        for e in block.events[..block.count.min(EVENTS)].iter().filter(|e| e.kind == Kind::Set) {
            SENT.store(true, Relaxed);
            moved(e.id);
        }
        events.extend(block.events[..block.count.min(EVENTS)].iter().map(|e| Raw::new(e, n, self.midi)));
        // Nothing the plugin wrote last time may come back in.
        self.inputs.sound.iter_mut().chain(&mut self.outputs.sound).for_each(|s| s[..n].fill(0.0));
        let [left, right] = &mut block.audio;
        // SAFETY: every channel has room for `FRAMES`, and the plugin is not running now.
        unsafe {
            match *self.inputs.main() {
                [] => {}
                [one] => (0..n).for_each(|i| *one.add(i) = (left[i] + right[i]) / 2.0),
                [l, r, ..] => {
                    std::ptr::copy_nonoverlapping(left.as_ptr(), l, n);
                    std::ptr::copy_nonoverlapping(right.as_ptr(), r, n);
                }
            }
        }
        let moment = block.moment;
        let beats = (moment.beats * CLAP_BEATTIME_FACTOR as f64) as i64;
        let bar = (moment.beats / 4.0).floor();
        let transport = clap_event_transport {
            header: clap_event_header { size: size_of::<clap_event_transport>() as u32, time: 0, space_id: CLAP_CORE_EVENT_SPACE_ID, type_: CLAP_EVENT_TRANSPORT, flags: 0 },
            flags: CLAP_TRANSPORT_HAS_TEMPO | CLAP_TRANSPORT_HAS_BEATS_TIMELINE | CLAP_TRANSPORT_HAS_TIME_SIGNATURE | if moment.playing { CLAP_TRANSPORT_IS_PLAYING } else { 0 },
            song_pos_beats: beats, song_pos_seconds: 0, tempo: moment.tempo, tempo_inc: 0.0, loop_start_beats: 0, loop_end_beats: 0, loop_start_seconds: 0, loop_end_seconds: 0,
            bar_start: (bar * 4.0 * CLAP_BEATTIME_FACTOR as f64) as i64, bar_number: bar as i32, tsig_num: 4, tsig_denom: 4,
        };
        let input = clap_input_events { ctx: (&raw mut *events).cast(), size: Some(event_count), get: Some(event_at) };
        let output = clap_output_events { ctx: null_mut(), try_push: Some(take_event) };
        let process = clap_process {
            steady_time: time, frames_count: n as u32, transport: &transport,
            audio_inputs: self.inputs.buffers.as_ptr(), audio_outputs: self.outputs.buffers.as_mut_ptr(),
            audio_inputs_count: self.inputs.buffers.len() as u32, audio_outputs_count: self.outputs.buffers.len() as u32,
            in_events: &input, out_events: &output,
        };
        // SAFETY: everything in `process` is valid during the call, on the audio thread of a plugin
        // that has started.
        let status = unsafe { (*self.plugin).process.map_or(CLAP_PROCESS_ERROR, |f| f(self.plugin, &process)) };
        // What it made is not to be used after an error, so the sound stays as it was.
        if status == CLAP_PROCESS_ERROR {
            return;
        }
        // SAFETY: as for the inputs.
        unsafe {
            let (l, r) = match *self.outputs.main() {
                [] => return,
                [one] => (one, one),
                [l, r, ..] => (l, r),
            };
            std::ptr::copy_nonoverlapping(l, left.as_mut_ptr(), n);
            std::ptr::copy_nonoverlapping(r, right.as_mut_ptr(), n);
        }
    }
}

// What the plugin may ask of the host. All of it is found through these fixed tables.

static HOST: clap_host = clap_host {
    clap_version: CLAP_VERSION, host_data: null_mut(), name: c"Headnod".as_ptr(), vendor: c"Headnod".as_ptr(), url: c"".as_ptr(), version: c"0.1.0".as_ptr(),
    get_extension: Some(get_extension), request_restart: Some(request_restart), request_process: Some(nothing), request_callback: Some(request_callback),
};
static LOG: clap_host_log = clap_host_log { log: Some(log) };
static THREADS: clap_host_thread_check = clap_host_thread_check { is_main_thread: Some(is_main), is_audio_thread: Some(is_audio) };
/// Whether the plugin has to describe its settings, the first time or again.
static DESCRIBE: AtomicBool = AtomicBool::new(true);
unsafe extern "C" fn rescan(_: *const clap_host, flags: u32) {
    if flags & (CLAP_PARAM_RESCAN_VALUES | CLAP_PARAM_RESCAN_INFO | CLAP_PARAM_RESCAN_ALL) != 0 {
        DESCRIBE.store(true, Relaxed);
        TOUCHED.store(true, Relaxed);
    }
}
/// How long after opening a window or reading a state a plugin may say that things changed, although
/// nobody touched it.
const UNSETTLED: Duration = Duration::from_millis(500);
/// Whether something changed that the host did not ask for.
static TOUCHED: AtomicBool = AtomicBool::new(false);
/// Whether the host changed a setting since the last call of `dirty`.
static SENT: AtomicBool = AtomicBool::new(false);
unsafe extern "C" fn dirty(_: *const clap_host) {
    // Some plugins also say this about what the host does, such as during automation.
    if !SENT.swap(false, Relaxed) {
        TOUCHED.store(true, Relaxed);
    }
}
/// Settings whose value may have changed since it was last read.
static MOVED: Mutex<Vec<u32>> = Mutex::new(vec![]);
const MOST_MOVED: usize = 4096;
/// Never waits or allocates, because the audio thread calls it.
fn moved(id: u32) {
    match MOVED.try_lock() {
        Ok(m) if m.contains(&id) => {}
        Ok(mut m) if m.len() < m.capacity() => m.push(id),
        _ => DESCRIBE.store(true, Relaxed),
    }
}
static PARAMS: clap_host_params = clap_host_params { rescan: Some(rescan), clear: Some(clear), request_flush: Some(nothing) };
static STATE: clap_host_state = clap_host_state { mark_dirty: Some(dirty) };
// CLAP only lets the delay change while the plugin is stopped, and it is read again on every start.
static LATENCY: clap_host_latency = clap_host_latency { changed: Some(nothing) };
static AUDIO_PORTS: clap_host_audio_ports = clap_host_audio_ports { is_rescan_flag_supported: Some(no), rescan: Some(ignore) };
static NOTE_PORTS: clap_host_note_ports = clap_host_note_ports { supported_dialects: Some(dialects), rescan: Some(ignore) };

unsafe extern "C" fn get_extension(_: *const clap_host, id: *const c_char) -> *const c_void {
    if id.is_null() {
        return null();
    }
    // SAFETY: plugins ask with a text.
    let id = unsafe { CStr::from_ptr(id) };
    let known: [(&CStr, *const c_void); 10] = [
        (CLAP_EXT_LOG, (&raw const LOG).cast()), (CLAP_EXT_THREAD_CHECK, (&raw const THREADS).cast()), (CLAP_EXT_PARAMS, (&raw const PARAMS).cast()),
        (CLAP_EXT_STATE, (&raw const STATE).cast()), (CLAP_EXT_LATENCY, (&raw const LATENCY).cast()),
        (CLAP_EXT_AUDIO_PORTS, (&raw const AUDIO_PORTS).cast()), (CLAP_EXT_NOTE_PORTS, (&raw const NOTE_PORTS).cast()),
        (CLAP_EXT_GUI, (&raw const window::GUI).cast()), (CLAP_EXT_TIMER_SUPPORT, (&raw const window::TIMER).cast()), (CLAP_EXT_POSIX_FD_SUPPORT, (&raw const window::FD).cast()),
    ];
    known.iter().find(|(name, _)| *name == id).map_or(null(), |(_, at)| *at)
}
unsafe extern "C" fn nothing(_: *const clap_host) {}
unsafe extern "C" fn ignore(_: *const clap_host, _: u32) {}
unsafe extern "C" fn clear(_: *const clap_host, _: u32, _: u32) {}
unsafe extern "C" fn no(_: *const clap_host, _: u32) -> bool {
    false
}
unsafe extern "C" fn dialects(_: *const clap_host) -> u32 {
    CLAP_NOTE_DIALECT_CLAP | CLAP_NOTE_DIALECT_MIDI
}
unsafe extern "C" fn request_restart(_: *const clap_host) {
    RESTART.store(true, Release);
}
unsafe extern "C" fn request_callback(_: *const clap_host) {
    CALLBACK.store(true, Release);
}
unsafe extern "C" fn is_main(_: *const clap_host) -> bool {
    thread() == MAIN_THREAD.load(Relaxed)
}
unsafe extern "C" fn is_audio(_: *const clap_host) -> bool {
    thread() == AUDIO_THREAD.load(Relaxed)
}
unsafe extern "C" fn log(_: *const clap_host, severity: i32, message: *const c_char) {
    // Writing may wait, so only what matters is worth it.
    if severity >= CLAP_LOG_WARNING {
        eprintln!("plugin: {}", text(message));
    }
}
