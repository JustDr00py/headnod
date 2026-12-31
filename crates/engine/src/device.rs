//! Connects a `Renderer` to the system's audio output.
use crate::record::now;
use crate::renderer::{Controller, new};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, StreamConfig};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Health {
    pub xruns: AtomicU32,
    pub callbacks: AtomicU64,
    /// Longest callback, as a percentage of the time available for it.
    pub worst_load: AtomicU32,
    pub largest_buffer: AtomicU32,
    /// The system refused to raise the audio thread's priority, so dropouts are more likely.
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

/// Opens the default output in stereo. `volume` scales the final signal; 0 is a silent test.
pub fn open(buffer: u32, volume: f32) -> Result<(Controller, Output), Box<dyn std::error::Error>> {
    let device = host().default_output_device().ok_or("no audio output device found")?;
    let rate = device.default_output_config()?.sample_rate();
    let config = StreamConfig { channels: 2, sample_rate: rate, buffer_size: BufferSize::Fixed(buffer) };
    let (controller, mut renderer) = new(rate);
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
    let h = health.clone();
    // Asking can block, so neither the audio thread nor the caller does it.
    std::thread::spawn(move || {
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(10));
            let id = thread.load(Relaxed);
            if id != 0 {
                h.low_priority.store(priority::raise(id).is_err(), Relaxed);
                return;
            }
        }
        h.low_priority.store(true, Relaxed);
    });
    Ok((controller, Output { _stream: stream, rate, health }))
}

/// Raises the audio thread's priority through RealtimeKit.
///
/// This asks for a high nice level, not real-time scheduling. PipeWire's ALSA layer can hold a
/// thread up, and a real-time thread that overruns its limit gets the whole process killed.
#[cfg(target_os = "linux")]
mod priority {
    use std::time::Duration;

    const NICE: i32 = -15;

    pub fn current_thread() -> u64 {
        // SAFETY: gettid has no preconditions and cannot fail.
        unsafe { libc::gettid() as u64 }
    }

    pub fn raise(thread: u64) -> Result<(), dbus::Error> {
        let bus = dbus::blocking::Connection::new_system()?;
        let name = "org.freedesktop.RealtimeKit1";
        let kit = bus.with_proxy(name, "/org/freedesktop/RealtimeKit1", Duration::from_secs(2));
        kit.method_call(name, "MakeThreadHighPriority", (thread, NICE))
    }
}

#[cfg(not(target_os = "linux"))]
mod priority {
    pub fn current_thread() -> u64 {
        1
    }
    pub fn raise(_: u64) -> Result<(), ()> {
        Err(())
    }
}
