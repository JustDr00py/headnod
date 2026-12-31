use crate::plan::{BLOCK, Plan, pitch_ratio};
use dsp::{Frame, Sample, SynthVoice};
use model::{Id, Synth};
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

const VOICES: usize = 128;
/// Mixer tracks past this many play but have no meter.
const METERS: usize = 256;
const QUEUE: usize = 64;
/// Frames between updates of automated controls.
const AUTOMATION_BLOCK: usize = 64;
/// Fade for a voice that is cut short.
const FADE_SECONDS: f32 = 0.004;
/// How long a previewed synth note is held.
const PREVIEW_SECONDS: f64 = 0.4;
const GLIDE_SECONDS: f32 = 0.005;

enum Message {
    Plan(Box<Plan>),
    Play,
    Stop,
    Seek(f64),
    Preview(Source, u8),
    NoteOn { channel: Id, pitch: u8, velocity: f32 },
    NoteOff { channel: Id, pitch: u8 },
}

/// What the UI reads while audio runs.
#[derive(Default)]
pub struct Status {
    position: AtomicU64,
    playing: AtomicBool,
    peaks: [AtomicU32; 2],
    /// One per mixer track, in order.
    tracks: Vec<AtomicU32>,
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

impl Status {
    /// Highest level of each of the first `count` mixer tracks since the last call.
    pub fn take_track_peaks(&self, count: usize) -> Vec<f32> {
        self.tracks.iter().take(count).map(|p| f32::from_bits(p.swap(0, Relaxed))).collect()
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
    /// Starts a note on a channel, held until `note_off`.
    pub fn note_on(&mut self, channel: Id, pitch: u8, velocity: f32) -> Result<(), Stalled> {
        self.send(Message::NoteOn { channel, pitch, velocity })
    }
    pub fn note_off(&mut self, channel: Id, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::NoteOff { channel, pitch })
    }
    /// Plays a sample once at a MIDI pitch, through the master volume only. The caller must keep it alive.
    pub fn preview(&mut self, sample: Arc<Sample>, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::Preview(Source::Sample(sample), pitch))
    }
    /// Plays a short synth note.
    pub fn preview_synth(&mut self, synth: Synth, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::Preview(Source::Synth(synth), pitch))
    }
}

/// What a channel plays.
pub(crate) enum Source {
    Sample(Arc<Sample>),
    Synth(Synth),
}

enum Sound {
    Sample { sample: Arc<Sample>, position: f64, step: f64 },
    Synth { voice: SynthVoice, settings: Synth },
}

struct Voice {
    sound: Sound,
    pitch: u8,
    /// `None` for previews.
    channel: Option<Id>,
    /// Output frames until the written note ends. A synth then releases; a sample may ring on.
    hold: f64,
    elapsed: f64,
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
    /// Where playback last jumped to; audio clips fade in from there.
    entered: f64,
    /// Position and level of audio clips fading out where playback was before a jump.
    leaving: Option<(f64, f32)>,
    /// A replaced plan with audio clips still fading out: its position and level.
    retiring: Option<(Box<Plan>, f64, f32)>,
}

pub fn new(rate: u32) -> (Controller, Renderer) {
    let (messages, messages_rx) = RingBuffer::new(QUEUE);
    let (garbage, garbage_rx) = RingBuffer::new(QUEUE);
    let status = Arc::new(Status { tracks: (0..METERS).map(|_| AtomicU32::new(0)).collect(), ..Status::default() });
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
        entered: -1.0,
        leaving: None,
        retiring: None,
    };
    (Controller { messages, garbage: garbage_rx, status }, renderer)
}

impl Renderer {
    /// Fills `out`. Real-time safe.
    pub fn process(&mut self, out: &mut [Frame]) {
        // A plan is only accepted when there is room to hand back the old one and one still fading.
        while self.garbage.slots() > 1 {
            match self.messages.pop() {
                Ok(m) => self.handle(m),
                Err(_) => break,
            }
        }
        let automated = self.playing && self.plan.as_ref().is_some_and(|p| p.automated());
        for chunk in out.chunks_mut(if automated { AUTOMATION_BLOCK } else { BLOCK }) {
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
                if let Some(mut old) = self.plan.take() {
                    plan.inherit(&mut old, self.playing.then_some(self.position));
                    self.discard();
                    if self.playing && !old.clips.is_empty() {
                        self.retiring = Some((old, self.position, 1.0));
                    } else {
                        let _ = self.garbage.push(old);
                    }
                }
                if self.position >= plan.length {
                    self.position %= plan.length;
                    self.played = self.position;
                }
                self.cursor = plan.events.partition_point(|e| e.tick <= self.played);
                self.plan = Some(plan);
            }
            Message::Play => {
                if let Some(p) = self.plan.as_mut().filter(|p| !self.playing && p.automated()) {
                    p.automate(Some(self.position));
                    p.settle();
                }
                self.playing = true;
            }
            Message::Stop => {
                self.jump(0.0);
                self.playing = false;
                self.release_all();
            }
            Message::Seek(tick) => {
                self.jump(self.plan.as_ref().map_or(0.0, |p| tick % p.length));
                self.release_all();
            }
            Message::NoteOn { channel, pitch, velocity } => {
                let source = self.plan.as_ref().and_then(|p| p.channels.iter().find(|c| c.id == channel)?.source());
                if let Some(source) = source {
                    self.release_finished(channel, pitch);
                    self.start(source, Some(channel), pitch, velocity, f64::INFINITY);
                }
            }
            Message::NoteOff { channel, pitch } => {
                let held = |v: &&mut Voice| v.channel == Some(channel) && v.pitch == pitch && v.hold == f64::INFINITY;
                for v in self.voices.iter_mut().flatten().filter(held) {
                    v.hold = v.elapsed;
                }
            }
            Message::Preview(source, pitch) => {
                for v in self.voices.iter_mut().flatten().filter(|v| v.channel.is_none()) {
                    v.releasing = true;
                }
                self.start(source, None, pitch, 0.8, PREVIEW_SECONDS * self.rate);
            }
        }
    }

    /// Hands a faded plan back to the control thread, which frees it.
    fn discard(&mut self) {
        if let Some((plan, ..)) = self.retiring.take() {
            let _ = self.garbage.push(plan);
        }
    }

    fn jump(&mut self, tick: f64) {
        if self.playing {
            self.leaving = Some((self.position, 1.0));
        }
        self.entered = tick;
        self.position = tick;
        self.played = -1.0;
        self.cursor = self.plan.as_ref().map_or(0, |p| p.events.partition_point(|e| e.tick < tick));
    }

    /// Cuts a channel's earlier notes when a new one starts, except those written to overlap it
    /// and synth notes, which have a release of their own. A repeated pitch always restarts.
    fn release_finished(&mut self, channel: Id, pitch: u8) {
        for v in self.voices.iter_mut().flatten().filter(|v| v.channel == Some(channel)) {
            // Two frames of slack, because note times are rounded to whole frames.
            let ended = matches!(v.sound, Sound::Sample { .. }) && v.elapsed + 2.0 >= v.hold;
            v.releasing |= ended || v.pitch == pitch;
        }
    }

    fn release_all(&mut self) {
        self.voices.iter_mut().flatten().for_each(|v| v.releasing = true);
    }

    fn start(&mut self, source: Source, channel: Option<Id>, pitch: u8, velocity: f32, hold: f64) {
        // Use a free slot, or steal the oldest voice.
        let slot = (0..VOICES).min_by_key(|&i| self.voices[i].as_ref().map_or(0, |v| v.age)).unwrap_or(0);
        self.started += 1;
        let sound = match source {
            Source::Sample(sample) => {
                let step = sample.rate as f64 / self.rate * pitch_ratio(pitch);
                Sound::Sample { sample, position: 0.0, step }
            }
            Source::Synth(settings) => {
                Sound::Synth { voice: SynthVoice::new(pitch, self.rate as f32, self.started as u32), settings }
            }
        };
        self.voices[slot] = Some(Voice {
            sound, pitch, channel, hold, elapsed: 0.0, velocity, level: 1.0, releasing: false, age: self.started,
        });
    }

    fn block(&mut self, out: &mut [Frame]) {
        let frames = out.len();
        self.preview[..frames].fill([0.0; 2]);
        let glide = 1.0 - (-(frames as f32) / (GLIDE_SECONDS * self.rate as f32)).exp();
        if let Some(plan) = &mut self.plan {
            if plan.automated() {
                plan.automate(self.playing.then_some(self.position));
            }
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
            if let Some(plan) = self.plan.as_mut().filter(|_| self.playing) {
                let tick = self.position - n as f64 * plan.speed / self.rate;
                let edge = Edge::Playing { entered: self.entered };
                mix_clips(plan, at..at + n, frames, tick, self.rate, edge);
            }
            at += n;
        }
        self.mix_leaving(frames);

        out.copy_from_slice(&self.preview[..frames]);
        if let Some(plan) = &mut self.plan {
            plan.save_keys(frames);
            for bus in 1..plan.buses.len() {
                plan.run_effects(bus, frames, self.rate);
            }
            let (master, tracks) = plan.buses.split_at_mut(1);
            let master = &mut master[0];
            for (index, t) in tracks.iter_mut().enumerate() {
                let mut peak = 0.0f32;
                for (i, (m, x)) in master.buffer.iter_mut().zip(&t.buffer[..frames]).enumerate() {
                    let g = t.gain.at(i as f32 / frames as f32);
                    let y = [x[0] * g[0], x[1] * g[1]];
                    m[0] += y[0];
                    m[1] += y[1];
                    peak = peak.max(y[0].abs()).max(y[1].abs());
                }
                if let Some(p) = self.status.tracks.get(index) {
                    p.fetch_max(peak.to_bits(), Relaxed);
                }
                t.gain.now = t.gain.next;
            }
            plan.run_effects(0, frames, self.rate);
            let master = &mut plan.buses[0];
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
            self.entered = -1.0;
        }
        while let Some((id, source, velocity, pitch, length)) = self.plan.as_ref().and_then(|p| {
            let e = p.events.get(self.cursor).filter(|e| e.tick <= self.position + tolerance)?;
            let c = &p.channels[e.channel];
            Some((c.id, c.source(), e.velocity, e.pitch, e.length))
        }) {
            self.cursor += 1;
            if let Some(source) = source {
                self.release_finished(id, pitch);
                self.start(source, Some(id), pitch, velocity, length / per_frame);
            }
        }
        self.played = self.position + tolerance;
        let next = self.plan.as_ref().and_then(|p| p.events.get(self.cursor)).map_or(length, |e| e.tick);
        let n = (((next - self.position) / per_frame - 1e-4).ceil() as usize).clamp(1, limit);
        self.position += n as f64 * per_frame;
        n
    }

    /// Fades out audio clips that a jump or an edit cut off.
    fn mix_leaving(&mut self, frames: usize) {
        let fall = frames as f32 / (FADE_SECONDS * self.rate as f32);
        if let (Some((tick, level)), Some(plan)) = (&mut self.leaving, &mut self.plan) {
            mix_clips(plan, 0..frames, frames, *tick, self.rate, Edge::Leaving { level: *level });
            *tick += frames as f64 * plan.speed / self.rate;
            *level -= fall;
            if *level <= 0.0 {
                self.leaving = None;
            }
        }
        let Some((plan, tick, level)) = &mut self.retiring else { return };
        for b in &mut plan.buses {
            b.buffer[..frames].fill([0.0; 2]);
        }
        mix_clips(plan, 0..frames, frames, *tick, self.rate, Edge::Leaving { level: *level });
        for (index, b) in plan.buses.iter().enumerate() {
            // The master volume is applied to previews later.
            let gain = if index == 0 { [1.0; 2] } else { b.gain.now };
            for (o, x) in self.preview.iter_mut().zip(&b.buffer[..frames]) {
                o[0] += x[0] * gain[0];
                o[1] += x[1] * gain[1];
            }
        }
        *tick += frames as f64 * plan.speed / self.rate;
        *level -= fall;
        if *level <= 0.0 && self.garbage.slots() > 0 {
            self.discard();
        }
    }

    fn mix_voices(&mut self, from: usize, to: usize, frames: usize) {
        let fade = 1.0 / (FADE_SECONDS * self.rate as f32);
        for slot in &mut self.voices {
            let Some(v) = slot else { continue };
            let route = v.channel.map(|id| {
                self.plan.as_ref().and_then(|p| p.channels.iter().find(|c| c.id == id)).map(|c| (c.bus, c.gain, c.synth))
            });
            let (buffer, gain) = match (route, &mut self.plan) {
                (None, _) => (&mut self.preview, None),
                (Some(Some((bus, gain, synth))), Some(plan)) => {
                    // Follow the controls while the note sounds.
                    if let (Sound::Synth { settings, .. }, Some(s)) = (&mut v.sound, synth) {
                        *settings = s;
                    }
                    (&mut plan.buses[bus].buffer, Some(gain))
                }
                // Its channel was deleted.
                _ => {
                    *slot = None;
                    continue;
                }
            };
            for (i, o) in buffer[from..to].iter_mut().enumerate() {
                let x = match &mut v.sound {
                    Sound::Sample { sample, position, step } => {
                        let x = sample.read(*position);
                        *position += *step;
                        x
                    }
                    Sound::Synth { voice, settings } => {
                        if v.elapsed >= v.hold {
                            voice.release();
                        }
                        [voice.next(settings); 2]
                    }
                };
                v.elapsed += 1.0;
                let g = gain.map_or([1.0; 2], |g| g.at((from + i) as f32 / frames as f32));
                let k = v.velocity * v.level;
                o[0] += x[0] * g[0] * k;
                o[1] += x[1] * g[1] * k;
                if v.releasing {
                    v.level = (v.level - fade).max(0.0);
                }
            }
            let ended = match &v.sound {
                Sound::Sample { sample, position, .. } => *position >= sample.frames.len() as f64,
                Sound::Synth { voice, .. } => voice.finished(),
            };
            if v.level == 0.0 || ended {
                *slot = None;
            }
        }
    }
}

/// How audio clips start and stop within a stretch of output.
#[derive(Clone, Copy)]
enum Edge {
    Playing { entered: f64 },
    /// Falling to silence from `level`.
    Leaving { level: f32 },
}

/// Mixes the audio clips heard from `tick` on into `range` of the block.
fn mix_clips(plan: &mut Plan, range: std::ops::Range<usize>, frames: usize, tick: f64, rate: f64, edge: Edge) {
    let per_frame = plan.speed / rate;
    let fade = 1.0 / (FADE_SECONDS * rate as f32);
    for c in &mut plan.clips {
        // The first output frame at or after a tick, with the same tolerance that notes have.
        let index = |t: f64| ((t - tick) / per_frame - 1e-4).ceil().clamp(0.0, range.len() as f64) as usize;
        let (first, last) = (index(c.start), index(c.end));
        if first >= last || (c.level == 0.0 && c.target == 0.0) {
            continue;
        }
        let channel = &plan.channels[c.channel];
        let buffer = &mut plan.buses[channel.bus].buffer[range.clone()];
        let step = c.step * per_frame;
        let mut position = c.frame_at(tick + first as f64 * per_frame);
        let length = c.sample.frames.len() as f64;
        // A clip that starts with its sample keeps its attack; one that starts partway needs a fade.
        let from = match edge {
            Edge::Playing { entered } if entered > c.start => Some(entered),
            Edge::Playing { .. } if c.from > 0.0 && !c.joined[0] => Some(c.start),
            _ => None,
        };
        for (i, o) in buffer.iter_mut().enumerate().take(last).skip(first) {
            let now = tick + i as f64 * per_frame;
            let since = |t: f64| ((now - t) / per_frame) as f32 * fade;
            let mut k = c.level;
            if let Some(from) = from {
                k *= since(from).clamp(0.0, 1.0);
            }
            if !c.joined[1] {
                k *= (-since(c.end)).clamp(0.0, 1.0);
            }
            if let Edge::Leaving { level } = edge {
                k *= (level - i as f32 * fade).max(0.0);
            } else if c.level != c.target {
                c.level += (c.target - c.level).clamp(-fade, fade);
            }
            let x = if c.looped { c.sample.read_looped(position) } else { c.sample.read(position) };
            let g = channel.gain.at((range.start + i) as f32 / frames as f32);
            o[0] += x[0] * g[0] * k;
            o[1] += x[1] * g[1] * k;
            position += step;
            if c.looped && position >= length {
                position %= length;
            }
        }
    }
}

/// Renders `loops` repeats plus the ring-out of the last notes and effects, using the live playback code.
pub fn render_offline(plan: Plan, rate: u32, loops: u32) -> Vec<Frame> {
    /// Below this, about -100 dB, a tail counts as silent.
    const SILENCE: f32 = 1e-5;
    let body = (plan.length * loops as f64 / plan.speed * rate as f64).round() as usize;
    // Echoes can be far apart, so wait before deciding that a tail has ended.
    let wait = if plan.has_effects() { rate as usize * 3 } else { 0 };
    let (mut control, mut renderer) = new(rate);
    // A new queue always has room for two messages.
    let _ = control.set_plan(plan);
    let _ = control.play();
    let mut out = vec![[0.0; 2]; body];
    renderer.process(&mut out);
    renderer.playing = false;
    let mut tail = [[0.0; 2]; BLOCK];
    let mut quiet = 0;
    // A tail that never fades is cut off after half a minute.
    while (renderer.voices.iter().any(Option::is_some) || quiet < wait) && out.len() < body + rate as usize * 30 {
        renderer.process(&mut tail);
        out.extend_from_slice(&tail);
        let loud = tail.iter().flatten().any(|x| x.abs() > SILENCE);
        quiet = if loud { 0 } else { quiet + BLOCK };
    }
    if wait > 0 {
        let end = out[body..].iter().rposition(|f| f.iter().any(|x| x.abs() > SILENCE)).map_or(body, |i| body + i + 1);
        out.drain(end..);
    }
    out
}
