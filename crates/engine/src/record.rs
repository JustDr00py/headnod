//! Records from a microphone or line input, lined up with what was heard while it played.
use crate::monitor::Monitor;
use crate::renderer::Status;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, StreamConfig};
use dsp::{Frame, Sample};
use rtrb::RingBuffer;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The longest take, to keep a forgotten recording from filling the memory.
const MAX_SECONDS: usize = 30 * 60;
/// Timing measurements to take the middle one of.
const MEASURES: usize = 100;

/// Nanoseconds on a clock that the input and output threads share.
pub(crate) fn now() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as i64
}

fn nanos(frames: u64, rate: u32) -> i64 {
    (frames as f64 / rate as f64 * 1e9) as i64
}

pub struct InputInfo {
    pub id: String,
    pub name: String,
}

/// PulseAudio, which PipeWire also speaks, can open any input. ALSA only reaches the default one.
pub(crate) fn host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    if let Ok(h) = cpal::host_from_id(cpal::HostId::PulseAudio) {
        return h;
    }
    cpal::default_host()
}

/// Everything that can be recorded, including what the computer itself is playing.
pub fn inputs() -> Vec<InputInfo> {
    let info = |d: cpal::Device| Some(InputInfo { id: d.id().ok()?.to_string(), name: d.description().ok()?.name().to_string() });
    host().input_devices().map_or(vec![], |all| all.filter_map(info).collect())
}

/// Which sides of the input to use. One side on its own is recorded in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Both,
    Left,
    Right,
}

#[derive(Default)]
struct Shared {
    peaks: [AtomicU32; 2],
    side: AtomicU8,
    /// When the first frame ever received was captured, on the shared clock.
    zero: AtomicI64,
    failed: AtomicBool,
    lost: AtomicBool,
}

/// A recording in progress.
struct Take {
    frames: Vec<Frame>,
    /// How many frames were received before it.
    first: u64,
    output: Arc<Status>,
    /// When frame 0 was captured, and when frame 0 of the output was heard, measured repeatedly.
    captured: Vec<i64>,
    heard: Vec<i64>,
}

impl Take {
    /// How many frames come before the start of the take, less than zero if some are missing. `None`
    /// until playback has started.
    fn skip(&self, rate: u32, output_rate: u32, nudge: f64) -> Option<i64> {
        let start = self.output.take_start()?;
        let heard = middle(&self.heard)? + nanos(start, output_rate);
        let after = (heard - middle(&self.captured)?) as f64 / 1e9 - nudge;
        Some((after * rate as f64).round() as i64 - self.first as i64)
    }
}

/// An open input. It is only listened to while this exists.
pub struct Input {
    _stream: cpal::Stream,
    shared: Arc<Shared>,
    take: Arc<Mutex<Option<Take>>>,
    open: Arc<AtomicBool>,
    rate: u32,
    monitor: Option<Monitor>,
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Input {
    /// Opens an input by the id from [`inputs`], or the system's default one.
    pub fn open(id: Option<&str>, rate: u32, buffer: u32) -> Result<Self, Box<dyn std::error::Error>> {
        let host = host();
        let device = match id {
            Some(id) => host.device_by_id(&id.parse()?),
            None => host.default_input_device(),
        };
        let device = device.ok_or("That input is not connected.")?;
        let config = StreamConfig { channels: 2, sample_rate: rate, buffer_size: BufferSize::Fixed(buffer) };
        let shared = Arc::new(Shared::default());
        let (mut to_worker, mut from_input) = RingBuffer::<Frame>::new(rate as usize * 2);
        let (mut to_output, monitor) = Monitor::new(rate);
        let heard_zero = monitor.zero.clone();
        let mut offered = 0u64;
        now();
        let (s, errors) = (shared.clone(), shared.clone());
        let mut received = 0u64;
        let stream = device.build_input_stream(
            config,
            move |data: &[f32], info: &cpal::InputCallbackInfo| {
                let time = info.timestamp();
                let late = time.callback.saturating_duration_since(time.capture).as_nanos() as i64;
                let captured = now() - late;
                s.zero.store(captured - nanos(received, rate), Relaxed);
                heard_zero.store(captured - nanos(offered, rate), Relaxed);
                let side = s.side.load(Relaxed);
                let mut peak = [0.0f32; 2];
                for f in data.as_chunks::<2>().0 {
                    let f = f.map(|x| if x.is_finite() { x } else { 0.0 });
                    let f = match side { 1 => [f[0]; 2], 2 => [f[1]; 2], _ => f };
                    peak = [peak[0].max(f[0].abs()), peak[1].max(f[1].abs())];
                    if to_worker.push(f).is_ok() { received += 1 } else { s.lost.store(true, Relaxed) }
                    // Fills up only while the output is stuck.
                    offered += to_output.push(f).is_ok() as u64;
                }
                for (shared, p) in s.peaks.iter().zip(peak) {
                    shared.fetch_max(p.to_bits(), Relaxed);
                }
            },
            move |e| {
                match e.kind() {
                    cpal::ErrorKind::Xrun => errors.lost.store(true, Relaxed),
                    _ => errors.failed.store(true, Relaxed),
                }
            },
            None,
        )?;
        stream.play()?;
        let take: Arc<Mutex<Option<Take>>> = Arc::default();
        let open = Arc::new(AtomicBool::new(true));
        let (t, o, s) = (take.clone(), open.clone(), shared.clone());
        // Growing the take allocates, so the input's own thread must not do it.
        std::thread::spawn(move || {
            let mut passed = 0;
            while o.load(Relaxed) {
                {
                    let mut take = guard(&t);
                    let waiting = from_input.slots();
                    if let Some(take) = take.as_mut() {
                        if take.frames.is_empty() {
                            take.first = passed;
                        }
                        let room = (rate as usize * MAX_SECONDS).saturating_sub(take.frames.len());
                        if let Ok(chunk) = from_input.read_chunk(waiting) {
                            // Everything must be taken out, even what there is no room for.
                            for (i, f) in chunk.into_iter().enumerate() {
                                if i < room {
                                    take.frames.push(f);
                                }
                            }
                        }
                        if waiting > 0 && take.captured.len() < MEASURES {
                            take.captured.push(s.zero.load(Relaxed));
                            take.heard.push(take.output.heard.load(Relaxed));
                        }
                    } else if let Ok(chunk) = from_input.read_chunk(waiting) {
                        chunk.commit_all();
                    }
                    passed += waiting as u64;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Ok(Self { _stream: stream, shared, take, open, rate, monitor: Some(monitor) })
    }

    /// What the output needs to play this input. Can be taken once.
    pub fn take_monitor(&mut self) -> Option<Monitor> {
        self.monitor.take()
    }

    pub fn set_side(&self, side: Side) {
        self.shared.side.store(side as u8, Relaxed);
    }

    pub fn side(&self) -> Side {
        match self.shared.side.load(Relaxed) { 1 => Side::Left, 2 => Side::Right, _ => Side::Both }
    }

    /// Highest level per side since the last call.
    pub fn take_peaks(&self) -> Frame {
        std::array::from_fn(|s| f32::from_bits(self.shared.peaks[s].swap(0, Relaxed)))
    }

    /// Whether the input stopped working, for example because it was unplugged.
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Relaxed)
    }

    /// Whether part of the sound was lost since the take began.
    pub fn lost(&self) -> bool {
        self.shared.lost.load(Relaxed)
    }

    /// Starts keeping what comes in. Call this before the playback that it belongs to.
    pub fn start(&self, output: Arc<Status>) {
        self.shared.lost.store(false, Relaxed);
        *guard(&self.take) = Some(Take { frames: vec![], first: 0, output, captured: vec![], heard: vec![] });
    }

    /// Forgets the take.
    pub fn cancel(&self) {
        *guard(&self.take) = None;
    }

    /// Ends the take. The result begins with the sound made when frame `start` of the output was
    /// heard, moved later by `nudge` seconds. `None` if playback never got that far.
    pub fn finish(&self, output_rate: u32, nudge: f64) -> Option<Sample> {
        let take = guard(&self.take).take()?;
        let skip = take.skip(self.rate, output_rate, nudge)?;
        Some(Sample { rate: self.rate, frames: skip_frames(take.frames, skip) })
    }

    /// Copies what the unfinished take has gained since its frame `from`, to store it. Also returns
    /// what [`skip_frames`] needs to line up the whole.
    pub fn copy(&self, from: usize, output_rate: u32, nudge: f64) -> Option<(Vec<Frame>, i64)> {
        let take = guard(&self.take);
        let take = take.as_ref()?;
        let skip = take.skip(self.rate, output_rate, nudge)?;
        Some((take.frames.get(from..)?.to_vec(), skip))
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.open.store(false, Relaxed);
    }
}

fn middle(all: &[i64]) -> Option<i64> {
    let mut all = all.to_vec();
    all.sort_unstable();
    all.get(all.len() / 2).copied()
}

/// Drops the first frames, or adds silence in front if `skip` is negative.
pub fn skip_frames(mut frames: Vec<Frame>, skip: i64) -> Vec<Frame> {
    let n = skip.unsigned_abs() as usize;
    if skip >= 0 {
        frames.drain(..n.min(frames.len()));
    } else {
        frames.splice(..0, std::iter::repeat_n([0.0; 2], n));
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_skipped_or_silence_is_added() {
        let f = |x: &[f32]| x.iter().map(|x| [*x; 2]).collect::<Vec<_>>();
        assert_eq!(skip_frames(f(&[1.0, 2.0, 3.0]), 2), f(&[3.0]));
        assert_eq!(skip_frames(f(&[1.0]), 9), f(&[]));
        assert_eq!(skip_frames(f(&[1.0]), -2), f(&[0.0, 0.0, 1.0]));
    }

    #[test]
    fn one_odd_measurement_does_not_matter() {
        assert_eq!(middle(&[5, 1_000_000, 4]), Some(5));
        assert_eq!(middle(&[]), None);
    }
}
