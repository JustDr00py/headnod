use crate::plan::{BLOCK, Plan, pitch_ratio};
use dsp::{Frame, Sample};
use model::Id;
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

const VOICES: usize = 128;
const QUEUE: usize = 64;
/// Fade for a voice that is cut short.
const FADE_SECONDS: f32 = 0.004;
const GLIDE_SECONDS: f32 = 0.005;

enum Message {
    Plan(Box<Plan>),
    Play,
    Stop,
    Seek(f64),
    Preview(Arc<Sample>, f64),
}

/// What the UI reads while audio runs.
#[derive(Default)]
pub struct Status {
    position: AtomicU64,
    playing: AtomicBool,
    peaks: [AtomicU32; 2],
}

impl Status {
    pub fn position_ticks(&self) -> f64 {
        f64::from_bits(self.position.load(Relaxed))
    }
    pub fn playing(&self) -> bool {
        self.playing.load(Relaxed)
    }
    /// Highest output level per side since the last call.
    pub fn take_peaks(&self) -> Frame {
        std::array::from_fn(|s| f32::from_bits(self.peaks[s].swap(0, Relaxed)))
    }
}

/// The control-thread side.
pub struct Controller {
    messages: Producer<Message>,
    garbage: Consumer<Box<Plan>>,
    pub status: Arc<Status>,
}

/// Returned when the audio thread has stopped reading messages.
#[derive(Debug, thiserror::Error)]
#[error("the audio engine is not responding")]
pub struct Stalled;

impl Controller {
    fn send(&mut self, m: Message) -> Result<(), Stalled> {
        while self.garbage.pop().is_ok() {}
        self.messages.push(m).map_err(|PushError::Full(_)| Stalled)
    }
    pub fn set_plan(&mut self, plan: Plan) -> Result<(), Stalled> {
        self.send(Message::Plan(Box::new(plan)))
    }
    pub fn play(&mut self) -> Result<(), Stalled> {
        self.send(Message::Play)
    }
    /// Stops and returns to the start.
    pub fn stop(&mut self) -> Result<(), Stalled> {
        self.send(Message::Stop)
    }
    pub fn seek(&mut self, tick: f64) -> Result<(), Stalled> {
        self.send(Message::Seek(if tick.is_finite() { tick.max(0.0) } else { 0.0 }))
    }
    /// Plays a sample once at a MIDI pitch, through the master volume only. The caller must keep it alive.
    pub fn preview(&mut self, sample: Arc<Sample>, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::Preview(sample, pitch_ratio(pitch)))
    }
}

struct Voice {
    sample: Arc<Sample>,
    /// `None` for previews.
    channel: Option<Id>,
    position: f64,
    step: f64,
    /// Output frames until the written note ends. The sample may ring on until the next note.
    hold: f64,
    velocity: f32,
    level: f32,
    releasing: bool,
    age: u64,
}

pub struct Renderer {
    rate: f64,
    plan: Option<Box<Plan>>,
    voices: [Option<Voice>; VOICES],
    preview: Vec<Frame>,
    messages: Consumer<Message>,
    garbage: Producer<Box<Plan>>,
    status: Arc<Status>,
    playing: bool,
    position: f64,
    /// Events up to and including this tick have been played in the current loop.
    played: f64,
    cursor: usize,
    started: u64,
}

pub fn new(rate: u32) -> (Controller, Renderer) {
    let (messages, messages_rx) = RingBuffer::new(QUEUE);
    let (garbage, garbage_rx) = RingBuffer::new(QUEUE);
    let status = Arc::new(Status::default());
    let renderer = Renderer {
        rate: rate as f64,
        plan: None,
        voices: std::array::from_fn(|_| None),
        preview: vec![[0.0; 2]; BLOCK],
        messages: messages_rx,
        garbage,
        status: status.clone(),
        playing: false,
        position: 0.0,
        played: -1.0,
        cursor: 0,
        started: 0,
    };
    (Controller { messages, garbage: garbage_rx, status }, renderer)
}

impl Renderer {
    /// Fills `out`. Real-time safe.
    pub fn process(&mut self, out: &mut [Frame]) {
        // A plan is only accepted when there is room to hand the old one back.
        while self.garbage.slots() > 0 {
            match self.messages.pop() {
                Ok(m) => self.handle(m),
                Err(_) => break,
            }
        }
        for chunk in out.chunks_mut(BLOCK) {
            self.block(chunk);
        }
        let peak = out.iter().fold([0.0f32; 2], |p, f| [p[0].max(f[0].abs()), p[1].max(f[1].abs())]);
        for (shared, p) in self.status.peaks.iter().zip(peak) {
            // Non-negative floats order the same as their bits.
            shared.fetch_max(p.to_bits(), Relaxed);
        }
        self.status.position.store(self.position.to_bits(), Relaxed);
        self.status.playing.store(self.playing, Relaxed);
    }

    fn handle(&mut self, m: Message) {
        match m {
            Message::Plan(mut plan) => {
                if let Some(old) = self.plan.take() {
                    plan.inherit(&old);
                    let _ = self.garbage.push(old);
                }
                if self.position >= plan.length {
                    self.position %= plan.length;
                    self.played = self.position;
                }
                self.cursor = plan.events.partition_point(|e| e.tick <= self.played);
                self.plan = Some(plan);
            }
            Message::Play => self.playing = true,
            Message::Stop => {
                self.playing = false;
                self.jump(0.0);
                self.release_all();
            }
            Message::Seek(tick) => {
                self.jump(self.plan.as_ref().map_or(0.0, |p| tick % p.length));
                self.release_all();
            }
            Message::Preview(sample, ratio) => {
                self.release_finished(None, ratio);
                self.start(sample, None, 1.0, ratio, 0.0);
            }
        }
    }

    fn jump(&mut self, tick: f64) {
        self.position = tick;
        self.played = -1.0;
        self.cursor = self.plan.as_ref().map_or(0, |p| p.events.partition_point(|e| e.tick < tick));
    }

    /// Cuts a channel's earlier notes when a new one starts, except those written to overlap it.
    fn release_finished(&mut self, channel: Option<Id>, ratio: f64) {
        for v in self.voices.iter_mut().flatten().filter(|v| v.channel == channel) {
            let step = v.sample.rate as f64 / self.rate * ratio;
            // Two frames of slack, because note times are rounded to whole frames.
            v.releasing |= v.position / v.step + 2.0 >= v.hold || v.step == step;
        }
    }

    fn release_all(&mut self) {
        self.voices.iter_mut().flatten().for_each(|v| v.releasing = true);
    }

    fn start(&mut self, sample: Arc<Sample>, channel: Option<Id>, velocity: f32, ratio: f64, hold: f64) {
        let step = sample.rate as f64 / self.rate * ratio;
        // Use a free slot, or steal the oldest voice.
        let slot = (0..VOICES).min_by_key(|&i| self.voices[i].as_ref().map_or(0, |v| v.age)).unwrap_or(0);
        self.started += 1;
        self.voices[slot] = Some(Voice {
            sample, channel, position: 0.0, step, hold, velocity, level: 1.0, releasing: false, age: self.started,
        });
    }

    fn block(&mut self, out: &mut [Frame]) {
        let frames = out.len();
        self.preview[..frames].fill([0.0; 2]);
        let glide = 1.0 - (-(frames as f32) / (GLIDE_SECONDS * self.rate as f32)).exp();
        if let Some(plan) = &mut self.plan {
            for b in &mut plan.buses {
                b.buffer[..frames].fill([0.0; 2]);
                b.gain.prepare(glide);
            }
            for c in &mut plan.channels {
                c.gain.prepare(glide);
            }
        }

        let mut at = 0;
        while at < frames {
            let n = self.advance(frames - at);
            self.mix_voices(at, at + n, frames);
            at += n;
        }

        out.copy_from_slice(&self.preview[..frames]);
        if let Some(plan) = &mut self.plan {
            let (master, tracks) = plan.buses.split_at_mut(1);
            let master = &mut master[0];
            for t in tracks {
                for (i, (m, x)) in master.buffer.iter_mut().zip(&t.buffer[..frames]).enumerate() {
                    let g = t.gain.at(i as f32 / frames as f32);
                    m[0] += x[0] * g[0];
                    m[1] += x[1] * g[1];
                }
                t.gain.now = t.gain.next;
            }
            for (i, (o, x)) in out.iter_mut().zip(&master.buffer).enumerate() {
                let g = master.gain.at(i as f32 / frames as f32);
                o[0] = (o[0] + x[0]) * g[0];
                o[1] = (o[1] + x[1]) * g[1];
            }
            master.gain.now = master.gain.next;
            for c in &mut plan.channels {
                c.gain.now = c.gain.next;
            }
        }
    }

    /// Plays events due now, then moves the transport to the next event, loop point or `limit`.
    fn advance(&mut self, limit: usize) -> usize {
        if !self.playing {
            return limit;
        }
        let Some(plan) = &self.plan else { return limit };
        let (length, per_frame) = (plan.length, plan.speed / self.rate);
        // Tolerance keeps rounding from moving a note by a frame.
        let tolerance = per_frame * 1e-4;
        if self.position + tolerance >= length {
            self.position = (self.position - length).max(0.0);
            self.played = -1.0;
            self.cursor = 0;
        }
        while let Some((id, sample, velocity, ratio, length)) = self.plan.as_ref().and_then(|p| {
            let e = p.events.get(self.cursor).filter(|e| e.tick <= self.position + tolerance)?;
            let c = &p.channels[e.channel];
            Some((c.id, c.sample.clone(), e.velocity, e.ratio, e.length))
        }) {
            self.cursor += 1;
            if let Some(sample) = sample {
                self.release_finished(Some(id), ratio);
                self.start(sample, Some(id), velocity, ratio, length / per_frame);
            }
        }
        self.played = self.position + tolerance;
        let next = self.plan.as_ref().and_then(|p| p.events.get(self.cursor)).map_or(length, |e| e.tick);
        let n = (((next - self.position) / per_frame - 1e-4).ceil() as usize).clamp(1, limit);
        self.position += n as f64 * per_frame;
        n
    }

    fn mix_voices(&mut self, from: usize, to: usize, frames: usize) {
        let fade = 1.0 / (FADE_SECONDS * self.rate as f32);
        for slot in &mut self.voices {
            let Some(v) = slot else { continue };
            let route = v.channel.map(|id| {
                self.plan.as_ref().and_then(|p| p.channels.iter().find(|c| c.id == id)).map(|c| (c.bus, c.gain))
            });
            let (buffer, gain) = match (route, &mut self.plan) {
                (None, _) => (&mut self.preview, None),
                (Some(Some((bus, gain))), Some(plan)) => (&mut plan.buses[bus].buffer, Some(gain)),
                // Its channel was deleted.
                _ => {
                    *slot = None;
                    continue;
                }
            };
            for (i, o) in buffer[from..to].iter_mut().enumerate() {
                let x = v.sample.read(v.position);
                let g = gain.map_or([1.0; 2], |g| g.at((from + i) as f32 / frames as f32));
                let k = v.velocity * v.level;
                o[0] += x[0] * g[0] * k;
                o[1] += x[1] * g[1] * k;
                v.position += v.step;
                if v.releasing {
                    v.level = (v.level - fade).max(0.0);
                }
            }
            if v.level == 0.0 || v.position >= v.sample.frames.len() as f64 {
                *slot = None;
            }
        }
    }
}

/// Renders `loops` repeats plus the ring-out of the last notes, using the live playback code.
pub fn render_offline(plan: Plan, rate: u32, loops: u32) -> Vec<Frame> {
    let body = (plan.length * loops as f64 / plan.speed * rate as f64).round() as usize;
    let (mut control, mut renderer) = new(rate);
    // A new queue always has room for two messages.
    let _ = control.set_plan(plan);
    let _ = control.play();
    let mut out = vec![[0.0; 2]; body];
    renderer.process(&mut out);
    renderer.playing = false;
    let mut tail = [[0.0; 2]; BLOCK];
    while renderer.voices.iter().any(Option::is_some) {
        renderer.process(&mut tail);
        out.extend_from_slice(&tail);
    }
    out
}
