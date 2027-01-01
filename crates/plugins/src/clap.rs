//! Plugins in the CLAP format.
use crate::runner::{self, Channels, DESCRIBE, Format, Player, RESTART, SENT, TOUCHED, field, moved, text};
use crate::shared::{Block, EVENTS, Event, FRAMES, Kind};
use crate::window::{self, Face};
use crate::{Description, Info, Setting};
use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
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
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::time::Duration;

static CALLBACK: AtomicBool = AtomicBool::new(false);

pub fn scan(file: &Path) -> Result<Vec<Description>, String> {
    Ok(Factory::load(file)?.descriptions())
}

struct Factory(*const clap_plugin_factory);

impl Factory {
    fn load(file: &Path) -> Result<Self, String> {
        let path = CString::new(file.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        // SAFETY: loading a library runs its code, which is what this process is for. It is never
        // unloaded, so everything in it stays valid.
        unsafe {
            let library = Box::leak(Box::new(libloading::Library::new(file).map_err(|e| runner::reason(&e, file))?));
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

pub struct Clap {
    plugin: *const clap_plugin,
    params: Option<&'static clap_plugin_params>,
    /// Its settings when it last described them, because some plugins take seconds to do that.
    described: Vec<Setting>,
    state: Option<&'static clap_plugin_state>,
    rate: u32,
    notes: bool,
    sound: bool,
    gui: Option<&'static clap_plugin_gui>,
    timers: Option<&'static clap_plugin_timer_support>,
    fds: Option<&'static clap_plugin_posix_fd_support>,
}

/// What the audio thread needs.
struct Audio {
    plugin: *const clap_plugin,
    inputs: (Channels, Vec<clap_audio_buffer>),
    outputs: (Channels, Vec<clap_audio_buffer>),
    /// Whether notes are sent as MIDI, because the plugin knows nothing else.
    midi: bool,
    /// Whether it reads MIDI at all, which is how the wheels move.
    wheels: bool,
    events: Vec<Raw>,
}

// SAFETY: CLAP allows exactly this: one thread for sound, while the main thread does the rest.
unsafe impl Send for Audio {}

fn buffers((counts, main): (Vec<u32>, Option<usize>)) -> (Channels, Vec<clap_audio_buffer>) {
    let mut channels = Channels::new(&counts, main);
    let buffers = channels.places.iter_mut().map(|c| clap_audio_buffer {
        data32: c.as_mut_ptr(), data64: null_mut(), channel_count: c.len() as u32, latency: 0, constant_mask: 0,
    }).collect();
    (channels, buffers)
}

macro_rules! extension {
    ($plugin:expr, $id:expr, $kind:ty) => {
        // SAFETY: the extension has the type that belongs to its name, for as long as the plugin exists.
        unsafe { (*$plugin).get_extension.and_then(|f| f($plugin, $id.as_ptr()).cast::<$kind>().as_ref()) }
    };
}

impl Clap {
    pub fn open(file: &Path, id: &str, rate: u32) -> Result<Self, String> {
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
        Ok(Self {
            plugin, rate, notes: false, sound: false, described: vec![],
            params: extension!(plugin, CLAP_EXT_PARAMS, clap_plugin_params), state: extension!(plugin, CLAP_EXT_STATE, clap_plugin_state),
            gui: extension!(plugin, CLAP_EXT_GUI, clap_plugin_gui).filter(|g| supported(plugin, g, false) || supported(plugin, g, true)),
            timers: extension!(plugin, CLAP_EXT_TIMER_SUPPORT, clap_plugin_timer_support), fds: extension!(plugin, CLAP_EXT_POSIX_FD_SUPPORT, clap_plugin_posix_fd_support),
        })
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
}

impl Format for Clap {
    fn start(&mut self) -> Result<(u32, Box<dyn Player>), String> {
        let (inputs, outputs) = (self.ports(true), self.ports(false));
        self.sound = inputs.1.is_some();
        let (mut midi, mut wheels) = (false, false);
        if let Some(ext) = extension!(self.plugin, CLAP_EXT_NOTE_PORTS, clap_plugin_note_ports) {
            // SAFETY: as in `ports`.
            unsafe {
                self.notes = ext.count.is_some_and(|f| f(self.plugin, true) > 0);
                let mut info: clap_note_port_info = std::mem::zeroed();
                let known = self.notes && ext.get.is_some_and(|f| f(self.plugin, 0, true, &mut info));
                midi = known && info.supported_dialects & CLAP_NOTE_DIALECT_CLAP == 0;
                wheels = known && info.supported_dialects & CLAP_NOTE_DIALECT_MIDI != 0;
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
        let latency = latency.map_or(0, |f| unsafe { f(self.plugin) });
        Ok((latency, Box::new(Audio { plugin: self.plugin, midi, wheels: wheels || midi, inputs: buffers(inputs), outputs: buffers(outputs), events: Vec::with_capacity(EVENTS) })))
    }

    fn stop(&mut self) {
        // SAFETY: active, and its audio thread has ended.
        unsafe {
            if let Some(f) = (*self.plugin).deactivate {
                f(self.plugin);
            }
        }
    }

    fn face(&self) -> Result<Box<dyn Face>, String> {
        Ok(Box::new(Gui { plugin: self.plugin, gui: self.gui.ok_or("This plugin has no window of its own.")?, made: false }))
    }

    fn look_after(&mut self) {
        if CALLBACK.swap(false, AcqRel) {
            // SAFETY: this is the main thread.
            unsafe {
                if let Some(f) = (*self.plugin).on_main_thread {
                    f(self.plugin);
                }
            }
        }
    }

    fn on_timer(&self, id: u32) {
        if let Some(f) = self.timers.and_then(|t| t.on_timer) {
            // SAFETY: valid plugin, on the main thread.
            unsafe { f(self.plugin, id) };
        }
    }

    fn on_source(&self, fd: i32, flags: u32) {
        if let Some(f) = self.fds.and_then(|t| t.on_fd) {
            // SAFETY: as above.
            unsafe { f(self.plugin, fd, flags) };
        }
    }

    fn info(&mut self) -> Info {
        // SAFETY: a plugin's description stays valid, and is required.
        let description = unsafe { (*self.plugin).desc.as_ref() }.map_or_else(Description::default, describe);
        Info { description, settings: self.settings(&[]), notes: self.notes, sound: self.sound, window: self.gui.is_some() }
    }

    // Always reading all values would take some plugins seconds.
    fn settings(&mut self, read: &[u32]) -> Vec<Setting> {
        let read = runner::stale(read);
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
        let Some(load) = self.state.and_then(|s| s.load) else { return Ok(()) };
        let mut left = bytes;
        let stream = clap_istream { ctx: (&raw mut left).cast(), read: Some(read) };
        // SAFETY: the stream outlives the call.
        if unsafe { load(self.plugin, &stream) } { Ok(()) } else { Err("the plugin could not read its settings".into()) }
    }
}

impl Drop for Clap {
    fn drop(&mut self) {
        // SAFETY: not active, and never used again.
        unsafe {
            if let Some(f) = (*self.plugin).destroy {
                f(self.plugin);
            }
        }
    }
}

/// The plugin's window. SAFETY, for all of its calls: the plugin is valid, this is the main thread,
/// and they come in the order that CLAP asks for.
struct Gui {
    plugin: *const clap_plugin,
    gui: &'static clap_plugin_gui,
    made: bool,
}

/// Whether the plugin can show its controls inside a window of ours, or in one of its own.
fn supported(plugin: *const clap_plugin, gui: &clap_plugin_gui, own: bool) -> bool {
    gui.is_api_supported.is_some_and(|f| unsafe { f(plugin, CLAP_WINDOW_API_X11.as_ptr(), own) })
}

impl Face for Gui {
    fn inside(&self) -> bool {
        supported(self.plugin, self.gui, false)
    }
    fn create(&mut self) -> bool {
        self.made = self.gui.create.is_some_and(|f| unsafe { f(self.plugin, CLAP_WINDOW_API_X11.as_ptr(), !self.inside()) });
        self.made
    }
    fn scale(&mut self, scale: f64) {
        if let Some(f) = self.gui.set_scale {
            unsafe { f(self.plugin, scale) };
        }
    }
    fn resizable(&self) -> bool {
        self.gui.can_resize.is_some_and(|f| unsafe { f(self.plugin) })
    }
    fn size(&self) -> Option<(u32, u32)> {
        let (mut w, mut h) = (0, 0);
        self.gui.get_size.is_some_and(|f| unsafe { f(self.plugin, &mut w, &mut h) }).then_some((w, h))
    }
    fn attach(&mut self, x11: u32) -> bool {
        let parent = clap_window { api: CLAP_WINDOW_API_X11.as_ptr(), specific: clap_window_handle { x11: x11 as _ } };
        self.gui.set_parent.is_some_and(|f| unsafe { f(self.plugin, &parent) })
    }
    fn title(&mut self, title: &str) {
        if let (Some(f), Ok(title)) = (self.gui.suggest_title, CString::new(title)) {
            unsafe { f(self.plugin, title.as_ptr()) };
        }
    }
    fn show(&mut self) -> bool {
        self.gui.show.is_some_and(|f| unsafe { f(self.plugin) })
    }
    fn resize(&mut self, (mut w, mut h): (u32, u32)) {
        unsafe {
            if self.gui.adjust_size.is_none_or(|f| f(self.plugin, &mut w, &mut h)) && let Some(f) = self.gui.set_size {
                f(self.plugin, w, h);
            }
        }
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        if self.made {
            unsafe {
                if let Some(f) = self.gui.hide {
                    f(self.plugin);
                }
                if let Some(f) = self.gui.destroy {
                    f(self.plugin);
                }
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
    expression: clap_event_note_expression,
}

impl Raw {
    /// `midi` is for plugins that only read MIDI, and `wheels` for those that also do.
    fn new(e: &Event, frames: usize, midi: bool, wheels: bool) -> Self {
        let header = |size: usize, type_| clap_event_header {
            size: size as u32, time: e.at.min(frames.saturating_sub(1) as u32), space_id: CLAP_CORE_EVENT_SPACE_ID, type_, flags: 0,
        };
        let key = e.id.min(127);
        match e.kind {
            Kind::Set => Self { param: clap_event_param_value {
                header: header(size_of::<clap_event_param_value>(), CLAP_EVENT_PARAM_VALUE), param_id: e.id, cookie: null_mut(),
                note_id: -1, port_index: -1, channel: -1, key: -1, value: e.value,
            } },
            // Plugins that do not read MIDI may still let their notes be tuned.
            Kind::Bend | Kind::Wheel if !wheels => {
                let (expression_id, value) = if e.kind == Kind::Bend { (CLAP_NOTE_EXPRESSION_TUNING, e.value * 2.0) } else { (CLAP_NOTE_EXPRESSION_VIBRATO, e.value) };
                Self { expression: clap_event_note_expression {
                    header: header(size_of::<clap_event_note_expression>(), CLAP_EVENT_NOTE_EXPRESSION), expression_id, note_id: -1, port_index: 0, channel: 0, key: -1, value,
                } }
            }
            kind if midi || matches!(kind, Kind::Bend | Kind::Wheel) => {
                let data = match kind {
                    Kind::Bend => {
                        let value = (8192.0 + e.value.clamp(-1.0, 1.0) * if e.value < 0.0 { 8192.0 } else { 8191.0 }).round() as u16;
                        [0xe0, (value & 127) as u8, (value >> 7) as u8]
                    }
                    Kind::Wheel => [0xb0, 1, (e.value.clamp(0.0, 1.0) * 127.0).round() as u8],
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

impl Player for Audio {
    fn begin(&mut self) -> bool {
        // SAFETY: active, and this is the audio thread.
        unsafe { (*self.plugin).start_processing.is_none_or(|f| f(self.plugin)) }
    }

    fn end(&mut self) {
        // SAFETY: as above.
        unsafe {
            if let Some(f) = (*self.plugin).stop_processing {
                f(self.plugin);
            }
        }
    }

    fn process(&mut self, block: &mut Block, time: i64) {
        let (n, events) = (block.frames, &mut self.events);
        events.clear();
        for e in block.events[..block.count.min(EVENTS)].iter().filter(|e| e.kind == Kind::Set) {
            SENT.store(true, Relaxed);
            moved(e.id);
        }
        events.extend(block.events[..block.count.min(EVENTS)].iter().map(|e| Raw::new(e, n, self.midi, self.wheels)));
        // Nothing the plugin wrote last time may come back in.
        self.inputs.0.clear(n);
        self.outputs.0.clear(n);
        // SAFETY: the plugin is not running now.
        unsafe { self.inputs.0.give(block) };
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
            audio_inputs: self.inputs.1.as_ptr(), audio_outputs: self.outputs.1.as_mut_ptr(),
            audio_inputs_count: self.inputs.1.len() as u32, audio_outputs_count: self.outputs.1.len() as u32,
            in_events: &input, out_events: &output,
        };
        // SAFETY: everything in `process` is valid during the call, on the audio thread of a plugin
        // that has started.
        let status = unsafe { (*self.plugin).process.map_or(CLAP_PROCESS_ERROR, |f| f(self.plugin, &process)) };
        // What it made is not to be used after an error, so the sound stays as it was.
        if status != CLAP_PROCESS_ERROR {
            // SAFETY: as above.
            unsafe { self.outputs.0.take(block) };
        }
    }
}

// What the plugin may ask of the host. All of it is found through these fixed tables.

const VERSION: &CStr = match CStr::from_bytes_with_nul(concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes()) {
    Ok(v) => v,
    Err(_) => panic!(),
};
static HOST: clap_host = clap_host {
    clap_version: CLAP_VERSION, host_data: null_mut(), name: c"Headnod".as_ptr(), vendor: c"Headnod".as_ptr(), url: c"".as_ptr(), version: VERSION.as_ptr(),
    get_extension: Some(get_extension), request_restart: Some(request_restart), request_process: Some(nothing), request_callback: Some(request_callback),
};
static LOG: clap_host_log = clap_host_log { log: Some(log) };
static THREADS: clap_host_thread_check = clap_host_thread_check { is_main_thread: Some(is_main), is_audio_thread: Some(is_audio) };
unsafe extern "C" fn rescan(_: *const clap_host, flags: u32) {
    if flags & (CLAP_PARAM_RESCAN_VALUES | CLAP_PARAM_RESCAN_INFO | CLAP_PARAM_RESCAN_ALL) != 0 {
        DESCRIBE.store(true, Relaxed);
        TOUCHED.store(true, Relaxed);
    }
}
unsafe extern "C" fn dirty(_: *const clap_host) {
    runner::dirty();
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
        (CLAP_EXT_GUI, (&raw const GUI).cast()), (CLAP_EXT_TIMER_SUPPORT, (&raw const TIMER).cast()), (CLAP_EXT_POSIX_FD_SUPPORT, (&raw const FD).cast()),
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
    runner::on_main_thread()
}
unsafe extern "C" fn is_audio(_: *const clap_host) -> bool {
    runner::on_audio_thread()
}
unsafe extern "C" fn log(_: *const clap_host, severity: i32, message: *const c_char) {
    // Writing may wait, so only what matters is worth it.
    if severity >= CLAP_LOG_WARNING {
        eprintln!("plugin: {}", text(message));
    }
}

static GUI: clap_host_gui = clap_host_gui {
    resize_hints_changed: Some(nothing), request_resize: Some(resize), request_show: Some(never), request_hide: Some(hide), closed: Some(closed),
};
static TIMER: clap_host_timer_support = clap_host_timer_support { register_timer: Some(add_timer), unregister_timer: Some(remove_timer) };
static FD: clap_host_posix_fd_support = clap_host_posix_fd_support { register_fd: Some(add_fd), modify_fd: Some(change_fd), unregister_fd: Some(remove_fd) };

unsafe extern "C" fn never(_: *const clap_host) -> bool {
    false
}
unsafe extern "C" fn resize(_: *const clap_host, w: u32, h: u32) -> bool {
    window::want(w, h);
    true
}
unsafe extern "C" fn hide(_: *const clap_host) -> bool {
    window::close();
    true
}
unsafe extern "C" fn closed(_: *const clap_host, _: bool) {
    window::close();
}
unsafe extern "C" fn add_timer(_: *const clap_host, period: u32, id: *mut u32) -> bool {
    // SAFETY: the plugin gives a place for the answer.
    unsafe { *id = window::every(Duration::from_millis(period as u64)) };
    true
}
unsafe extern "C" fn remove_timer(_: *const clap_host, id: u32) -> bool {
    window::cancel(id)
}
unsafe extern "C" fn add_fd(_: *const clap_host, fd: i32, flags: u32) -> bool {
    window::watch(fd, flags);
    true
}
unsafe extern "C" fn change_fd(_: *const clap_host, fd: i32, flags: u32) -> bool {
    let known = window::forget(fd);
    if known {
        window::watch(fd, flags);
    }
    known
}
unsafe extern "C" fn remove_fd(_: *const clap_host, fd: i32) -> bool {
    window::forget(fd)
}
