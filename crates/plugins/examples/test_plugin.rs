//! Plugins for the tests: a volume, a tone that notes play, and one that fails in several ways.
use clap_sys::{entry::*, events::*, ext::{audio_ports::*, gui::*, latency::*, note_ports::*, params::*, state::*, timer_support::*}, factory::plugin_factory::*, host::*, plugin::*, process::*, stream::*, version::*};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Volume,
    Tone,
    Trouble,
}

struct Plugin {
    sort: Sort,
    host: *const clap_host,
    clap: clap_plugin,
    /// The first setting: volume, or what goes wrong.
    value: AtomicU64,
    /// The second setting, which goes back to 0 whenever the first changes. It does nothing else.
    other: AtomicU64,
    /// Another start gives this delay.
    late: AtomicBool,
    /// The sound of that delay.
    line: Vec<[f32; 2]>,
    at: usize,
    rate: f64,
    key: Option<(i16, f64)>,
    tuning: f64,
    phase: f64,
}

struct Shared<T>(T);
// SAFETY: these never change.
unsafe impl<T> Sync for Shared<T> {}

static EFFECT: Shared<[*const c_char; 2]> = Shared([c"audio-effect".as_ptr(), null()]);
static INSTRUMENT: Shared<[*const c_char; 2]> = Shared([c"instrument".as_ptr(), null()]);
const fn descriptor(id: &'static CStr, name: &'static CStr, features: *const *const c_char) -> clap_plugin_descriptor {
    let none = c"".as_ptr();
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION, id: id.as_ptr(), name: name.as_ptr(), vendor: c"Headnod".as_ptr(), url: none, manual_url: none, support_url: none, version: c"1.0".as_ptr(),
        description: none, features,
    }
}
static LIST: [clap_plugin_descriptor; 3] = [
    descriptor(c"test.volume", c"Test volume", (&raw const EFFECT).cast()),
    descriptor(c"test.tone", c"Test tone", (&raw const INSTRUMENT).cast()),
    descriptor(c"test.trouble", c"Test trouble", (&raw const EFFECT).cast()),
];

// SAFETY, for all of this file: the host keeps to the rules of CLAP, and `plugin_data` is a `Plugin`.
#[allow(clippy::mut_from_ref)]
unsafe fn this<'a>(p: *const clap_plugin) -> &'a mut Plugin {
    unsafe { &mut *(*p).plugin_data.cast() }
}

impl Plugin {
    fn value(&self) -> f64 {
        f64::from_bits(self.value.load(Relaxed))
    }
    unsafe fn read(&mut self, e: *const clap_event_header) {
        unsafe {
            match (*e).type_ {
                CLAP_EVENT_PARAM_VALUE => {
                    let e = &*e.cast::<clap_event_param_value>();
                    if e.param_id == 7 {
                        self.value.store(e.value.to_bits(), Relaxed);
                        self.other.store(0, Relaxed);
                    } else {
                        self.other.store(e.value.to_bits(), Relaxed);
                    }
                }
                CLAP_EVENT_NOTE_ON => self.key = Some(((*e.cast::<clap_event_note>()).key, (*e.cast::<clap_event_note>()).velocity)),
                CLAP_EVENT_NOTE_EXPRESSION if (*e.cast::<clap_event_note_expression>()).expression_id == CLAP_NOTE_EXPRESSION_TUNING => self.tuning = (*e.cast::<clap_event_note_expression>()).value,
                CLAP_EVENT_NOTE_OFF | CLAP_EVENT_NOTE_CHOKE => self.key = None,
                _ => {}
            }
        }
    }
}

unsafe extern "C" fn process(p: *const clap_plugin, process: *const clap_process) -> clap_process_status {
    let (me, process) = unsafe { (this(p), &*process) };
    unsafe {
        let events = &*process.in_events;
        let count = events.size.unwrap()(events);
        let mut next = 0;
        let output = std::slice::from_raw_parts((*process.audio_outputs).data32, 2);
        for i in 0..process.frames_count as usize {
            while next < count && (*events.get.unwrap()(events, next)).time as usize <= i {
                me.read(events.get.unwrap()(events, next));
                next += 1;
            }
            for (side, out) in output.iter().enumerate() {
                let input = || *(*(*process.audio_inputs).data32.add(side)).add(i);
                *out.add(i) = match me.sort {
                    Sort::Volume => input() * me.value() as f32,
                    Sort::Tone => me.key.map_or(0.0, |(_, v)| ((me.phase * std::f64::consts::TAU).sin() * v) as f32),
                    Sort::Trouble if me.value() == 3.0 => f32::NAN,
                    Sort::Trouble => input(),
                };
            }
            if me.late.load(Relaxed) {
                for (side, out) in output.iter().enumerate() {
                    std::ptr::swap((*out).add(i), &mut me.line[me.at][side]);
                }
                me.at = (me.at + 1) % me.line.len();
            }
            if let Some((key, _)) = me.key {
                me.phase = (me.phase + 440.0 * 2f64.powf((key as f64 + me.tuning - 69.0) / 12.0) / me.rate).fract();
            }
        }
        // The other setting makes the tone late.
        if me.sort == Sort::Tone && me.other.load(Relaxed) == 1f64.to_bits() && !me.late.swap(true, Relaxed) {
            (*me.host).request_restart.unwrap()(me.host);
        }
        if me.sort == Sort::Trouble {
            match me.value() as i32 {
                1 => std::process::abort(),
                2 => std::thread::sleep(std::time::Duration::from_millis(300)),
                4 => return CLAP_PROCESS_ERROR,
                6 => loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                },
                // Works hard, but not too long.
                7 => std::thread::sleep(std::time::Duration::from_millis(1)),
                // Asks to start again, with a delay.
                5 if !me.late.swap(true, Relaxed) => (*me.host).request_restart.unwrap()(me.host),
                _ => {}
            }
        }
    }
    CLAP_PROCESS_CONTINUE
}

unsafe extern "C" fn yes(_: *const clap_plugin) -> bool {
    true
}
unsafe extern "C" fn nothing(_: *const clap_plugin) {}
unsafe extern "C" fn activate(p: *const clap_plugin, rate: f64, _: u32, _: u32) -> bool {
    unsafe { this(p) }.rate = rate;
    true
}
unsafe extern "C" fn destroy(p: *const clap_plugin) {
    drop(unsafe { Box::from_raw((*p).plugin_data.cast::<Plugin>()) });
}

unsafe extern "C" fn port_count(p: *const clap_plugin, input: bool) -> u32 {
    (!input || unsafe { this(p) }.sort != Sort::Tone) as u32
}
unsafe extern "C" fn port(_: *const clap_plugin, _: u32, _: bool, info: *mut clap_audio_port_info) -> bool {
    unsafe { ((*info).flags, (*info).channel_count, (*info).port_type) = (CLAP_AUDIO_PORT_IS_MAIN, 2, CLAP_PORT_STEREO.as_ptr()) };
    true
}
unsafe extern "C" fn note_count(p: *const clap_plugin, input: bool) -> u32 {
    (input && unsafe { this(p) }.sort == Sort::Tone) as u32
}
unsafe extern "C" fn note_port(_: *const clap_plugin, _: u32, _: bool, info: *mut clap_note_port_info) -> bool {
    unsafe { ((*info).supported_dialects, (*info).preferred_dialect) = (CLAP_NOTE_DIALECT_CLAP, CLAP_NOTE_DIALECT_CLAP) };
    true
}
unsafe extern "C" fn latency(p: *const clap_plugin) -> u32 {
    if unsafe { this(p) }.late.load(Relaxed) { 480 } else { 0 }
}

unsafe extern "C" fn count(_: *const clap_plugin) -> u32 {
    2
}
unsafe extern "C" fn setting(p: *const clap_plugin, i: u32, info: *mut clap_param_info) -> bool {
    let trouble = unsafe { this(p) }.sort == Sort::Trouble;
    unsafe {
        // Listed first, so that setting them in order gets it wrong.
        if i == 0 {
            ((*info).id, (*info).max_value) = (3, 1.0);
            for (to, from) in (*info).name.iter_mut().zip(b"Other\0") {
                *to = *from as c_char;
            }
            return true;
        }
        (*info).id = 7;
        (*info).flags = CLAP_PARAM_IS_AUTOMATABLE | if trouble { CLAP_PARAM_IS_STEPPED } else { 0 };
        for (to, from) in (*info).name.iter_mut().zip(if trouble { b"Fault\0" } else { b"Level\0" }) {
            *to = *from as c_char;
        }
        ((*info).min_value, (*info).max_value, (*info).default_value) = if trouble { (0.0, 9.0, 0.0) } else { (0.0, 2.0, 1.0) };
    }
    true
}
unsafe extern "C" fn value(p: *const clap_plugin, id: u32, out: *mut f64) -> bool {
    unsafe { *out = if id == 7 { this(p).value() } else { f64::from_bits(this(p).other.load(Relaxed)) } };
    true
}
unsafe extern "C" fn write_value(_: *const clap_plugin, _: u32, value: f64, out: *mut c_char, room: u32) -> bool {
    let text = format!("{:.0}%\0", value * 100.0);
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr().cast(), out, text.len().min(room as usize)) };
    true
}
unsafe extern "C" fn save(p: *const clap_plugin, stream: *const clap_ostream) -> bool {
    let bytes = unsafe { this(p) }.value().to_le_bytes();
    unsafe { (*stream).write.unwrap()(stream, bytes.as_ptr().cast(), 8) == 8 }
}
unsafe extern "C" fn load(p: *const clap_plugin, stream: *const clap_istream) -> bool {
    let mut bytes = [0; 8];
    let read = unsafe { (*stream).read.unwrap()(stream, bytes.as_mut_ptr().cast(), 8) };
    unsafe { this(p) }.value.store(f64::from_le_bytes(bytes).to_bits(), Relaxed);
    read == 8
}

// The window of the volume stays empty. A while after it opens, the level becomes 25%, as if someone had
// turned it there.
unsafe extern "C" fn has_window(p: *const clap_plugin, api: *const c_char, floating: bool) -> bool {
    unsafe { this(p).sort == Sort::Volume && CStr::from_ptr(api) == CLAP_WINDOW_API_X11 && !floating }
}
unsafe extern "C" fn make_window(_: *const clap_plugin, _: *const c_char, _: bool) -> bool {
    true
}
unsafe extern "C" fn window_size(_: *const clap_plugin, w: *mut u32, h: *mut u32) -> bool {
    unsafe { (*w, *h) = (320, 200) };
    true
}
unsafe extern "C" fn into_window(_: *const clap_plugin, window: *const clap_window) -> bool {
    unsafe { (*window).specific.x11 != 0 }
}
unsafe extern "C" fn show(p: *const clap_plugin) -> bool {
    let mut id = 0;
    unsafe {
        let host = this(p).host;
        let timers = &*(*host).get_extension.unwrap()(host, CLAP_EXT_TIMER_SUPPORT.as_ptr()).cast::<clap_host_timer_support>();
        timers.register_timer.unwrap()(host, 1200, &mut id)
    }
}
unsafe extern "C" fn on_timer(p: *const clap_plugin, id: u32) {
    unsafe {
        let me = this(p);
        let timers = &*(*me.host).get_extension.unwrap()(me.host, CLAP_EXT_TIMER_SUPPORT.as_ptr()).cast::<clap_host_timer_support>();
        timers.unregister_timer.unwrap()(me.host, id);
        me.value.store(0.25f64.to_bits(), Relaxed);
        let state = &*(*me.host).get_extension.unwrap()(me.host, CLAP_EXT_STATE.as_ptr()).cast::<clap_host_state>();
        state.mark_dirty.unwrap()(me.host);
        let params = &*(*me.host).get_extension.unwrap()(me.host, CLAP_EXT_PARAMS.as_ptr()).cast::<clap_host_params>();
        params.rescan.unwrap()(me.host, CLAP_PARAM_RESCAN_VALUES);
    }
}
static GUI: clap_plugin_gui = clap_plugin_gui {
    is_api_supported: Some(has_window), get_preferred_api: None, create: Some(make_window), destroy: Some(nothing), set_scale: None, get_size: Some(window_size), can_resize: None,
    get_resize_hints: None, adjust_size: None, set_size: None, set_parent: Some(into_window), set_transient: None, suggest_title: None, show: Some(show), hide: Some(yes),
};
static TIMERS: clap_plugin_timer_support = clap_plugin_timer_support { on_timer: Some(on_timer) };

static PORTS: clap_plugin_audio_ports = clap_plugin_audio_ports { count: Some(port_count), get: Some(port) };
static NOTES: clap_plugin_note_ports = clap_plugin_note_ports { count: Some(note_count), get: Some(note_port) };
static PARAMS: clap_plugin_params = clap_plugin_params { count: Some(count), get_info: Some(setting), get_value: Some(value), value_to_text: Some(write_value), text_to_value: None, flush: None };
static STATE: clap_plugin_state = clap_plugin_state { save: Some(save), load: Some(load) };
static LATENCY: clap_plugin_latency = clap_plugin_latency { get: Some(latency) };

unsafe extern "C" fn extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
    match unsafe { CStr::from_ptr(id) } {
        i if i == CLAP_EXT_AUDIO_PORTS => (&raw const PORTS).cast(),
        i if i == CLAP_EXT_NOTE_PORTS => (&raw const NOTES).cast(),
        i if i == CLAP_EXT_PARAMS => (&raw const PARAMS).cast(),
        i if i == CLAP_EXT_STATE => (&raw const STATE).cast(),
        i if i == CLAP_EXT_LATENCY => (&raw const LATENCY).cast(),
        i if i == CLAP_EXT_GUI => (&raw const GUI).cast(),
        i if i == CLAP_EXT_TIMER_SUPPORT => (&raw const TIMERS).cast(),
        _ => null(),
    }
}

unsafe extern "C" fn plugin_count(_: *const clap_plugin_factory) -> u32 {
    LIST.len() as u32
}
unsafe extern "C" fn plugin_at(_: *const clap_plugin_factory, i: u32) -> *const clap_plugin_descriptor {
    LIST.get(i as usize).map_or(null(), |d| d)
}
unsafe extern "C" fn create(_: *const clap_plugin_factory, host: *const clap_host, id: *const c_char) -> *const clap_plugin {
    let id = unsafe { CStr::from_ptr(id) };
    let Some(i) = LIST.iter().position(|d| unsafe { CStr::from_ptr(d.id) } == id) else { return null() };
    let sort = [Sort::Volume, Sort::Tone, Sort::Trouble][i];
    let clap = clap_plugin {
        desc: &LIST[i], plugin_data: null_mut(), init: Some(yes), destroy: Some(destroy), activate: Some(activate), deactivate: Some(nothing), start_processing: Some(yes),
        stop_processing: Some(nothing), reset: Some(nothing), process: Some(process), get_extension: Some(extension), on_main_thread: Some(nothing),
    };
    let start = if sort == Sort::Trouble { 0.0f64 } else { 1.0 };
    let me = Box::leak(Box::new(Plugin { sort, host, clap, value: AtomicU64::new(start.to_bits()), other: AtomicU64::new(0), late: AtomicBool::new(false), line: vec![[0.0; 2]; 480], at: 0, rate: 48_000.0, key: None, tuning: 0.0, phase: 0.0 }));
    me.clap.plugin_data = (&raw mut *me).cast();
    &me.clap
}

static FACTORY: clap_plugin_factory = clap_plugin_factory { get_plugin_count: Some(plugin_count), get_plugin_descriptor: Some(plugin_at), create_plugin: Some(create) };

unsafe extern "C" fn init(_: *const c_char) -> bool {
    true
}
unsafe extern "C" fn deinit() {}
unsafe extern "C" fn factory(_: *const c_char) -> *const c_void {
    (&raw const FACTORY).cast()
}

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry { clap_version: CLAP_VERSION, init: Some(init), deinit: Some(deinit), get_factory: Some(factory) };
