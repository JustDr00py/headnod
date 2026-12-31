//! Connects a `Renderer` to the system's audio output.
use crate::record::{self, now};
use crate::pool::Threads;
use crate::renderer::{Controller, cores, new};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, StreamConfig};
use std::sync::{Arc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Health {
    pub xruns: AtomicU32,
    pub callbacks: AtomicU64,
    /// Longest callback, as a percentage of the time available for it.
    pub worst_load: AtomicU32,
    pub largest_buffer: AtomicU32,
    /// The audio thread comes before all ordinary programs.
    pub realtime: AtomicBool,
    /// How often that was given up for a while, because the thread worked without a rest.
    pub calmed: AtomicU32,
    /// The system refused to raise the audio thread's priority at all, so dropouts are more likely.
    pub low_priority: AtomicBool,
    pub other_errors: AtomicU32,
}

/// Audio stops when this is dropped.
pub struct Output {
    _stream: cpal::Stream,
    pub rate: u32,
    pub health: Arc<Health>,
}

fn host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    if let Ok(h) = cpal::host_from_id(cpal::HostId::Alsa) {
        return h;
    }
    cpal::default_host()
}

/// Marks an output that is reached through PipeWire. Its name there follows.
const PIPEWIRE: &str = "pipewire:";

pub struct OutputInfo {
    pub id: String,
    pub name: String,
}

fn find(host: &cpal::Host, name: &str) -> Option<cpal::Device> {
    host.output_devices().ok()?.find(|d| d.id().is_ok_and(|i| i.id() == name))
}

/// PipeWire's ALSA layer, if it works. It can be set up without PipeWire running.
fn pipewire(host: &cpal::Host) -> Option<cpal::Device> {
    find(host, "pipewire").filter(|d| d.default_output_config().is_ok())
}

/// Everything that sound can be sent to.
///
/// With PipeWire, sound goes through its ALSA layer, which has the least delay and reports dropouts.
/// That layer cannot list the outputs, but the PulseAudio one can.
pub fn outputs() -> Vec<OutputInfo> {
    let alsa = host();
    let pipewire = pipewire(&alsa).is_some();
    let info = |d: cpal::Device| {
        let id = d.id().ok()?;
        let id = if pipewire { format!("{PIPEWIRE}{}", id.id()) } else { id.to_string() };
        Some(OutputInfo { id, name: d.description().ok()?.name().to_string() })
    };
    let host = if pipewire { record::host() } else { alsa };
    host.output_devices().map_or(vec![], |all| all.filter_map(info).collect())
}

/// Opens an output in stereo, by the id from [`outputs`], or the system's default one. `volume` scales
/// the final signal; 0 is a silent test.
pub fn open(id: Option<&str>, buffer: u32, volume: f32) -> Result<(Controller, Output), Box<dyn std::error::Error>> {
    let host = host();
    let node = id.and_then(|i| i.strip_prefix(PIPEWIRE));
    let device = match (id, node) {
        // Otherwise the sound would go to the default output instead.
        (Some(id), Some(_)) if !outputs().iter().any(|o| o.id == id) => None,
        (_, Some(_)) => pipewire(&host),
        (Some(id), None) => host.device_by_id(&id.parse()?),
        // In a Flatpak, ALSA's own default is PulseAudio, which has more delay.
        (None, None) => pipewire(&host).or_else(|| host.default_output_device()),
    };
    let device = device.ok_or("that output is not connected")?;
    let _route = node.map(route::to).transpose()?;
    let rate = device.default_output_config()?.sample_rate();
    let config = StreamConfig { channels: 2, sample_rate: rate, buffer_size: BufferSize::Fixed(buffer) };
    let (controller, mut renderer) = new(rate);
    // The other half is for plugins, the interface and the system.
    let helpers = renderer.share((cores() / 2).clamp(1, MOST_THREADS) - 1);
    let health = Arc::new(Health::default());
    let (h, errors) = (health.clone(), health.clone());
    let thread = Arc::new(AtomicU64::new(0));
    let announce = thread.clone();
    let status = controller.status.clone();
    now();
    let mut played = 0u64;
    let stream = device.build_output_stream(
        config,
        move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
            let begin = Instant::now();
            let time = info.timestamp();
            let delay = time.playback.saturating_duration_since(time.callback).as_nanos() as i64;
            status.heard.store(now() + delay - (played as f64 / rate as f64 * 1e9) as i64, Relaxed);
            if announce.load(Relaxed) == 0 {
                announce.store(priority::current_thread(), Relaxed);
            }
            let (frames, _) = data.as_chunks_mut::<2>();
            renderer.process(frames);
            played += frames.len() as u64;
            for x in frames.as_flattened_mut() {
                *x = (*x * volume).clamp(-1.0, 1.0);
            }
            let budget = frames.len() as f64 / rate as f64;
            h.worst_load.fetch_max((begin.elapsed().as_secs_f64() / budget * 100.0) as u32, Relaxed);
            h.largest_buffer.fetch_max(frames.len() as u32, Relaxed);
            h.callbacks.fetch_add(1, Relaxed);
        },
        move |e| {
            match e.kind() {
                ErrorKind::Xrun => drop(errors.xruns.fetch_add(1, Relaxed)),
                _ => drop(errors.other_errors.fetch_add(1, Relaxed)),
            }
        },
        None,
    )?;
    stream.play()?;
    let h = Arc::downgrade(&health);
    // Asking can block, so neither the audio thread nor the caller does it.
    std::thread::spawn(move || look_after(&h, &thread, helpers.as_ref()));
    Ok((controller, Output { _stream: stream, rate, health }))
}

/// Most threads that mix at the same time.
const MOST_THREADS: usize = 4;

/// How long to wait before a thread that worked without a rest is real-time again.
const REST: Duration = Duration::from_secs(10);

/// Gives the audio thread its priority, for as long as the output is open.
fn look_after(health: &Weak<Health>, thread: &AtomicU64, helpers: Option<&Threads>) {
    priority::ready();
    let mut due = Some(Instant::now());
    while let Some(h) = health.upgrade() {
        let id = thread.load(Relaxed);
        if priority::calmed() {
            h.realtime.store(false, Relaxed);
            h.calmed.fetch_add(1, Relaxed);
            due = Some(Instant::now() + REST);
        }
        if id != 0 && due.is_some_and(|d| d <= Instant::now()) {
            due = None;
            // The lesser one stays when the other has to be given up.
            let process = std::process::id() as u64;
            let high = priority::high(process, id).is_ok();
            let realtime = priority::watch(id) && priority::realtime(process, id).is_ok();
            // The audio thread waits for these, so they must not be held up any more than it is.
            for id in helpers.into_iter().flat_map(Threads::numbers) {
                if !(realtime && priority::watch(id) && priority::realtime(process, id).is_ok()) {
                    let _ = priority::high(process, id);
                }
            }
            h.low_priority.store(!high && !realtime, Relaxed);
            h.realtime.store(realtime, Relaxed);
        }
        drop(h);
        std::thread::sleep(Duration::from_millis(if id == 0 { 10 } else { 250 }));
    }
}

/// Tells PipeWire's ALSA layer which output to use. It takes that from ALSA's configuration, so this
/// changes the copy in memory while a stream is opened, and puts it back afterwards.
#[cfg(target_os = "linux")]
mod route {
    use std::ffi::{CStr, CString, c_int};
    use std::sync::{Mutex, MutexGuard};

    static LOCK: Mutex<()> = Mutex::new(());
    const SETTING: &CStr = c"defaults.pipewire.node";
    const ANY: &CStr = c"-1";

    pub struct Route(#[allow(dead_code)] MutexGuard<'static, ()>);

    pub fn to(node: &str) -> Result<Route, Box<dyn std::error::Error>> {
        let node = CString::new(node)?;
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if set(&node) < 0 {
            return Err("the output could not be chosen".into());
        }
        Ok(Route(guard))
    }

    impl Drop for Route {
        fn drop(&mut self) {
            set(ANY);
        }
    }

    fn set(node: &CStr) -> c_int {
        let (mut top, mut entry) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: the pointers are only used after the call that fills them succeeded, `top` is held
        // until `snd_config_unref`, and ALSA copies the string.
        unsafe {
            let mut result = alsa_sys::snd_config_update_ref(&mut top);
            if result >= 0 {
                result = alsa_sys::snd_config_search(top, SETTING.as_ptr(), &mut entry);
                if result >= 0 {
                    result = alsa_sys::snd_config_set_string(entry, node.as_ptr());
                }
                alsa_sys::snd_config_unref(top);
            }
            result
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod route {
    pub fn to(_: &str) -> Result<(), Box<dyn std::error::Error>> {
        Err("this output is not available on this system".into())
    }
}

/// Raises the audio thread's priority through RealtimeKit.
///
/// This asks for a high nice level, not real-time scheduling. PipeWire's ALSA layer can hold a
/// thread up, and a real-time thread that overruns its limit gets the whole process killed.
#[cfg(target_os = "linux")]
pub(crate) mod priority {
    use std::time::Duration;

    use dbus::arg::AppendAll;
    pub use plugins::guard::{calmed, ready};

    type Reply = Result<(), Box<dyn std::error::Error>>;

    const NICE: i32 = -15;
    /// Below PipeWire, which everything depends on.
    const LEVEL: u32 = 10;

    pub fn current_thread() -> u64 {
        // SAFETY: gettid has no preconditions and cannot fail.
        unsafe { libc::gettid() as u64 }
    }

    pub fn watch(thread: u64) -> bool {
        plugins::guard::watch(thread as i32)
    }

    /// Puts a thread before most others. It may belong to another process of the same user.
    pub fn high(process: u64, thread: u64) -> Reply {
        ask("MakeThreadHighPriorityWithPID", (process, thread, NICE))
    }

    /// Puts a thread before all ordinary ones. Its process has to be ready for that.
    pub fn realtime(process: u64, thread: u64) -> Reply {
        plugins::guard::limit(process as i32)?;
        ask("MakeThreadRealtimeWithPID", (process, thread, LEVEL))
    }

    /// The better of the two that the system allows. It allows only a number of requests at a time.
    pub fn raise(process: u64, thread: u64) -> Reply {
        realtime(process, thread).or_else(|_| high(process, thread))
    }

    fn ask(method: &str, what: impl AppendAll) -> Reply {
        // A sandbox numbers threads differently, so there the desktop has to pass the request on.
        if std::path::Path::new("/.flatpak-info").exists() {
            let bus = dbus::blocking::Connection::new_session()?;
            let portal = bus.with_proxy("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", Duration::from_secs(2));
            return Ok(portal.method_call("org.freedesktop.portal.Realtime", method, what)?);
        }
        let bus = dbus::blocking::Connection::new_system()?;
        let name = "org.freedesktop.RealtimeKit1";
        let kit = bus.with_proxy(name, "/org/freedesktop/RealtimeKit1", Duration::from_secs(2));
        Ok(kit.method_call(name, method, what)?)
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) mod priority {
    pub fn current_thread() -> u64 {
        1
    }
    pub fn raise(_: u64, _: u64) -> Result<(), ()> {
        Err(())
    }
    pub use self::raise as high;
    pub use self::raise as realtime;
    pub fn ready() {}
    pub fn watch(_: u64) -> bool {
        false
    }
    pub fn calmed() -> bool {
        false
    }
}
