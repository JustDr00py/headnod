use crate::external::{Act, Desk, Order};
use crate::monitor::Monitor;
use crate::spectrum::{self, Analyzer, Spectra, Tap, Watch};
use crate::plugin::{PATIENCE, Pace, Unit};
use crate::pool::{Each, Pool};
use crate::plan::{BLOCK, LayerSound, Layers, Plan, Smooth, pitch_ratio};
use dsp::instrument::{Instrument, InstrumentVoice};
use dsp::{Frame, Sample, SynthVoice, pan_gains};
use model::{BAR, CHANNEL_GAIN, Id, PPQ, STEP, Synth};
use plugins::Moment;
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const VOICES: usize = 128;
/// Mixer tracks past this many play but have no meter.
const METERS: usize = 256;
const QUEUE: usize = 64;
/// Room for what synthesizers outside should play.
const ORDERS: usize = 1024;
/// The vibrato of the mod wheel, in semitones and per second.
const VIBRATO: (f64, f64) = (0.5, 5.5);
/// Semitones that the pitch wheel bends by.
const BEND: f64 = 2.0;
/// Frames between updates of automated controls.
const AUTOMATION_BLOCK: usize = 64;
/// The same with plugins, which cost more the more often they are called.
const PLUGIN_BLOCK: usize = 256;
/// Helpers join in when a block needs this much of its time, and stay away again below the second.
/// With less to do, waking them would take longer than it saves.
const WORTH: [f64; 2] = [0.12, 0.06];
/// Fade for a voice that is cut short.
const FADE_SECONDS: f32 = 0.004;
/// How long a previewed synth note is held.
const PREVIEW_SECONDS: f64 = 0.4;
/// Fade in for a sample that does not play from its start.
const RISE_SECONDS: f64 = 0.001;
const GLIDE_SECONDS: f32 = 0.005;

enum Message {
    Plan(Box<Plan>),
    Play,
    Stop,
    Seek(f64),
    Record { tick: f64, beats: u32 },
    Metronome(bool),
    /// Whether something outside follows the tempo.
    Clock(bool),
    Loop(Option<(f64, f64)>),
    Preview(Source, u8),
    NoteOn { channel: Id, pitch: u8, velocity: f32 },
    NoteOff { channel: Id, pitch: u8 },
    /// A short note on a channel.
    Tap { channel: Id, pitch: u8 },
    /// A keyboard's pitch and mod wheels.
    Wheels { channel: Id, bend: f32, wheel: f32 },
    Input(Option<Box<Monitor>>),
    Hear(Option<Id>),
    Watch(Option<Watch>),
}

/// What the control thread frees.
enum Garbage {
    Plan { _plan: Box<Plan> },
    Input { _input: Box<Monitor> },
}

/// What the UI reads while audio runs.
#[derive(Default)]
pub struct Status {
    position: AtomicU64,
    playing: AtomicBool,
    peaks: [AtomicU32; 2],
    /// One per mixer track, in order.
    tracks: Vec<AtomicU32>,
    /// When the first frame of all was heard, in nanoseconds on the recorder's clock.
    pub(crate) heard: AtomicI64,
    /// One more than the frame at which the current take began to play, or 0 before that.
    take: AtomicU64,
    /// Nanoseconds between a sound at the open input and hearing it, or 0 if it is not heard.
    delay: AtomicI64,
}

impl Status {
    pub fn position_ticks(&self) -> f64 {
        f64::from_bits(self.position.load(Relaxed))
    }
    pub fn playing(&self) -> bool {
        self.playing.load(Relaxed)
    }
    pub(crate) fn take_start(&self) -> Option<u64> {
        self.take.load(Relaxed).checked_sub(1)
    }
    /// Seconds between a sound at the open input and hearing it back.
    pub fn delay(&self) -> Option<f64> {
        Some(self.delay.load(Relaxed) as f64 / 1e9).filter(|d| *d > 0.0)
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
    garbage: Consumer<Garbage>,
    watching: Option<Watch>,
    analyzer: Analyzer,
    orders: Option<Consumer<Order>>,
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
    /// Plays from `tick` after counting in some beats, and carries on past the end instead of looping.
    pub fn record(&mut self, tick: f64, beats: u32) -> Result<(), Stalled> {
        self.status.take.store(0, Relaxed);
        self.send(Message::Record { tick, beats })
    }
    /// Repeats a stretch of ticks once playback reaches it.
    pub fn set_loop(&mut self, ticks: Option<(f64, f64)>) -> Result<(), Stalled> {
        self.send(Message::Loop(ticks.filter(|(from, to)| from < to)))
    }
    /// Clicks on every beat while playing.
    pub fn clock(&mut self, on: bool) -> Result<(), Stalled> {
        self.send(Message::Clock(on))
    }

    pub fn metronome(&mut self, on: bool) -> Result<(), Stalled> {
        self.send(Message::Metronome(on))
    }
    /// Starts a note on a channel, held until `note_off`.
    pub fn note_on(&mut self, channel: Id, pitch: u8, velocity: f32) -> Result<(), Stalled> {
        self.send(Message::NoteOn { channel, pitch, velocity })
    }
    /// Moves the wheels for a channel: pitch from -1 to 1, and vibrato from 0 to 1. Those of the channel before return.
    pub fn wheels(&mut self, channel: Id, bend: f32, wheel: f32) -> Result<(), Stalled> {
        self.send(Message::Wheels { channel, bend, wheel })
    }
    /// What synthesizers outside should play. It can only be taken once.
    pub fn take_orders(&mut self) -> Option<Consumer<Order>> {
        self.orders.take()
    }
    /// Changes the input that can be heard.
    pub fn set_input(&mut self, monitor: Option<Monitor>) -> Result<(), Stalled> {
        self.send(Message::Input(monitor.map(Box::new)))
    }
    /// Plays the input through a mixer track, or through none if `track` is 0.
    pub fn hear(&mut self, track: Option<Id>) -> Result<(), Stalled> {
        self.send(Message::Hear(track))
    }
    /// Picks the EQ to look into. Call it before every `spectra`; it does nothing if nothing changed.
    pub fn watch(&mut self, watch: Option<Watch>) -> Result<(), Stalled> {
        if watch == self.watching {
            return Ok(());
        }
        let same = |w: &Option<Watch>| w.map(|w| (w.effect, w.other));
        if same(&watch) != same(&self.watching) {
            self.analyzer.clear();
        }
        self.send(Message::Watch(watch))?;
        self.watching = watch;
        Ok(())
    }
    /// What went through the watched EQ in the last moments.
    pub fn spectra(&mut self) -> Spectra {
        self.analyzer.read()
    }
    pub fn note_off(&mut self, channel: Id, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::NoteOff { channel, pitch })
    }
    /// Plays a short note on a channel.
    pub fn tap(&mut self, channel: Id, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::Tap { channel, pitch })
    }
    /// Plays a sample once at a MIDI pitch, through the master volume only. The caller must keep it alive.
    pub fn preview(&mut self, sample: Arc<Sample>, pitch: u8) -> Result<(), Stalled> {
        let mut layers = Layers::default();
        layers[0] = Some(LayerSound { sample, gain: 1.0, ratio: 1.0, delay: 0.0 });
        self.preview_layers(layers, pitch)
    }
    pub fn preview_instrument(&mut self, instrument: Arc<Instrument>, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::Preview(Source::Instrument(instrument, 0), pitch))
    }
    /// Plays a channel's layers together, as a note would. The same rule as for `preview` applies.
    pub fn preview_layers(&mut self, layers: Layers, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::Preview(Source::Samples(layers), pitch))
    }
    /// Plays a short synth note.
    pub fn preview_synth(&mut self, synth: Synth, pitch: u8) -> Result<(), Stalled> {
        self.send(Message::Preview(Source::Synth(synth), pitch))
    }
}

/// What a channel plays.
pub(crate) enum Source {
    Samples(Layers),
    Synth(Synth),
    /// With the number of earlier notes on the same key.
    Instrument(Arc<Instrument>, u32),
    Plugin(Arc<Unit>),
    /// How loud it is played.
    External(f32),
}

enum Sound {
    /// Silent while `position` is negative. `cut` means its start was skipped.
    Sample { sample: Arc<Sample>, position: f64, step: f64, cut: bool },
    Synth { voice: SynthVoice, settings: Synth },
    Instrument(InstrumentVoice),
    /// Only remembers to end the note. The plugin makes the sound.
    Plugin(Arc<Unit>),
    /// The same for a synthesizer outside, with the note's number.
    External(u64),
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
    /// What the wheels multiply its pitch by.
    bend: f64,
    level: f32,
    releasing: bool,
    age: u64,
}

/// The threads that share the work, if there are any and it is worth it.
pub(crate) struct Helpers {
    pool: Option<Pool>,
    pub on: bool,
    /// Time that shared work took by the clock.
    shared: Duration,
}

impl Helpers {
    pub fn run(&mut self, count: usize, work: &(dyn Fn(usize) + Sync)) {
        match self.pool.as_mut().filter(|_| self.on && count > 1) {
            Some(pool) => {
                let start = Instant::now();
                pool.run(count, work);
                self.shared += start.elapsed();
            }
            None => (0..count).for_each(work),
        }
    }

    /// Decides about the next block. `took` is how long this one did, and `most` how long it may.
    fn learn(&mut self, took: Duration, most: Duration) {
        let Some(pool) = &self.pool else { return };
        // As if one thread had done everything.
        let alone = (took + pool.spent()).saturating_sub(std::mem::take(&mut self.shared));
        self.on = alone.as_secs_f64() > most.as_secs_f64() * WORTH[self.on as usize];
    }
}

pub struct Renderer {
    helpers: Helpers,
    rate: f64,
    plan: Option<Box<Plan>>,
    voices: [Option<Voice>; VOICES],
    preview: Vec<Frame>,
    messages: Consumer<Message>,
    garbage: Producer<Garbage>,
    status: Arc<Status>,
    playing: bool,
    position: f64,
    /// Events up to and including this tick have been played in the current loop.
    played: f64,
    cursor: usize,
    started: u64,
    /// Chooses between an instrument's sounds. It always begins the same, so exports repeat exactly.
    random: u32,
    /// Frames since playback last started, stopped or jumped, and where it was just before if it played.
    /// For a while after that, plugins that delay sound still work on what came before.
    since: usize,
    before: Option<f64>,
    /// Where playback last jumped to; audio clips fade in from there.
    entered: f64,
    /// Whether it has jumped since notes were last played.
    fresh: bool,
    /// Position and level of audio clips fading out where playback was before a jump.
    leaving: Option<(f64, f32)>,
    /// A replaced plan with audio clips still fading out: its position and level.
    retiring: Option<(Box<Plan>, f64, f32)>,
    /// Frames rendered since the start.
    rendered: u64,
    /// Playing on past the end, for a recording.
    endless: bool,
    /// Frames left before a recording starts.
    count_in: usize,
    metronome: bool,
    /// Whether something outside follows the tempo, and where it should be now if it runs.
    clock: bool,
    clocked: Option<f64>,
    /// Pulses before this tick are left out.
    pulse_from: f64,
    click: Click,
    /// The stretch that repeats, and whether playback is in it or on its way there.
    cycle: Option<(f64, f64)>,
    looping: bool,
    /// The open input, the track it is wanted on, and room for a block of it.
    input: Option<Box<Monitor>>,
    hear: Option<Id>,
    heard: Vec<Frame>,
    /// Frames still to render in this callback.
    due: usize,
    tap: Tap,
    desk: Desk,
    /// When frame 0 is heard, evened out over time.
    heard_at: f64,
    /// The channel that the wheels move, the pitch wheel, and the mod wheel.
    wheels: (Id, f32, f32),
    /// Where in the block the transport is.
    frame: usize,
    /// How long plugins may take, or `None` for as long as they need.
    patience: Option<Duration>,
}

/// The metronome's sound. It is added after the master volume, so it is heard but never exported.
struct Click {
    /// Beats in the current block: their frame, and whether they start a bar.
    due: [Option<(usize, bool)>; 4],
    age: f32,
    pitch: f32,
}

impl Click {
    fn add(&mut self, frame: usize, bar: bool) {
        if let Some(slot) = self.due.iter_mut().find(|d| d.is_none()) {
            *slot = Some((frame, bar));
        }
    }
    fn mix(&mut self, out: &mut [Frame], rate: f32) {
        let due = std::mem::take(&mut self.due);
        if self.age > 0.1 && due[0].is_none() {
            return;
        }
        for (i, o) in out.iter_mut().enumerate() {
            if let Some((_, bar)) = due.iter().flatten().find(|d| d.0 == i) {
                (self.age, self.pitch) = (0.0, if *bar { 1600.0 } else { 1000.0 });
            }
            let x = 0.35 * (std::f32::consts::TAU * self.pitch * self.age).sin() * (-self.age / 0.012).exp();
            o[0] += x;
            o[1] += x;
            self.age += 1.0 / rate;
        }
    }
}

pub fn new(rate: u32) -> (Controller, Renderer) {
    let (messages, messages_rx) = RingBuffer::new(QUEUE);
    let (garbage, garbage_rx) = RingBuffer::new(QUEUE);
    let (tap, analyzer) = spectrum::new(rate);
    let (orders, orders_rx) = RingBuffer::new(ORDERS);
    let status = Arc::new(Status { tracks: (0..METERS).map(|_| AtomicU32::new(0)).collect(), ..Status::default() });
    let renderer = Renderer {
        helpers: Helpers { pool: None, on: false, shared: Duration::ZERO },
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
        random: 0x9E37_79B9,
        since: 0,
        before: None,
        entered: 0.0,
        fresh: true,
        leaving: None,
        retiring: None,
        rendered: 0,
        endless: false,
        count_in: 0,
        metronome: false,
        clock: false,
        clocked: None,
        pulse_from: 0.0,
        click: Click { due: [None; 4], age: 1.0, pitch: 0.0 },
        cycle: None,
        looping: false,
        input: None,
        hear: None,
        heard: vec![[0.0; 2]; BLOCK],
        due: 0,
        tap,
        desk: Desk::new(orders, rate),
        heard_at: 0.0,
        wheels: (0, 0.0, 0.0),
        frame: 0,
        patience: Some(Duration::ZERO),
    };
    (Controller { messages, garbage: garbage_rx, watching: None, analyzer, orders: Some(orders_rx), status }, renderer)
}

impl Renderer {
    /// Has other threads help with large songs. Returns them, so that they can get their priority.
    pub(crate) fn share(&mut self, helpers: usize) -> Option<crate::pool::Threads> {
        self.helpers.pool = (helpers > 0).then(|| Pool::new(helpers));
        self.helpers.pool.as_ref().map(Pool::threads)
    }

    /// The same for tests: always, even when it is not worth it.
    pub fn share_always(&mut self, helpers: usize) {
        self.share(helpers);
        self.patience = None;
        self.helpers.on = true;
    }

    /// Fills `out`. Real-time safe.
    pub fn process(&mut self, out: &mut [Frame]) {
        let start = Instant::now();
        self.process_all(out);
        // Without a time limit, all help is welcome.
        if self.patience.is_some() {
            self.helpers.learn(start.elapsed(), Duration::from_secs_f64(out.len() as f64 / self.rate));
        }
    }

    fn process_all(&mut self, out: &mut [Frame]) {
        // A plan is only accepted when there is room to hand back the old one and one still fading.
        while self.garbage.slots() > 1 {
            match self.messages.pop() {
                Ok(m) => self.handle(m),
                Err(_) => break,
            }
        }
        // The system's times wander a little, which notes should not.
        let heard = self.status.heard.load(Relaxed) as f64;
        self.heard_at += (heard - self.heard_at) * if (heard - self.heard_at).abs() > 2e7 { 1.0 } else { 0.05 };
        let automated = self.playing && self.plan.as_ref().is_some_and(|p| p.automated());
        let most = if !automated { BLOCK } else if self.plan.as_ref().is_some_and(|p| p.has_plugins()) { PLUGIN_BLOCK } else { AUTOMATION_BLOCK };
        // Half of the time that there is for all of it. A block can be far shorter than that, where a loop ends.
        self.patience = self.patience.map(|_| Duration::from_secs_f64(out.len() as f64 / self.rate / 2.0));
        let mut at = 0;
        while at < out.len() {
            let mut n = (out.len() - at).min(most);
            if self.count_in > 0 {
                // End a block exactly where the recording starts.
                n = n.min(self.count_in);
                self.count(n);
            }
            if let (Some((_, end)), Some(plan)) = (self.cycle.filter(|_| self.looping && self.playing), &self.plan) {
                // End a block exactly where the loop goes back.
                let left = ((end - self.position) * self.rate / plan.speed - 1e-4).ceil();
                n = n.min((left as usize).max(1));
            }
            self.due = out.len() - at;
            self.block(&mut out[at..at + n]);
            at += n;
            self.rendered += n as u64;
            if self.count_in > 0 {
                self.count_in -= n;
                if self.count_in == 0 {
                    self.start_take();
                }
            }
        }
        let peak = out.iter().fold([0.0f32; 2], |p, f| [p[0].max(f[0].abs()), p[1].max(f[1].abs())]);
        for (shared, p) in self.status.peaks.iter().zip(peak) {
            // Non-negative floats order the same as their bits.
            shared.fetch_max(p.to_bits(), Relaxed);
        }
        // What is heard now, rather than what is worked out.
        let late = self.plan.as_ref().map_or(0, |p| p.late);
        let start = self.position - self.since as f64 * self.per_frame();
        let position = if self.playing { self.position_before(late).unwrap_or(start) } else { self.position };
        self.status.position.store(position.to_bits(), Relaxed);
        self.status.playing.store(self.playing || self.count_in > 0, Relaxed);
    }

    /// Ticks in a frame.
    fn per_frame(&self) -> f64 {
        self.plan.as_ref().map_or(0.0, |p| p.speed / self.rate)
    }

    /// Where the song was some frames ago, or `None` if it did not play.
    fn position_before(&self, frames: usize) -> Option<f64> {
        self.position_before_at(frames, self.per_frame())
    }

    fn position_before_at(&self, frames: usize, per_frame: f64) -> Option<f64> {
        let left = frames.saturating_sub(self.since);
        let from = if left > 0 { self.before } else { self.playing.then_some(self.position) };
        from.map(|p| p - if left > 0 { left } else { frames } as f64 * per_frame)
    }

    /// Call before playback starts, stops or jumps.
    fn leave(&mut self) {
        self.before = self.playing.then_some(self.position);
        self.since = 0;
    }

    fn frames_per_beat(&self) -> f64 {
        self.plan.as_ref().map_or(self.rate, |p| PPQ as f64 / p.speed * self.rate)
    }

    /// Adds the count-in's clicks for the next `n` frames.
    fn count(&mut self, n: usize) {
        let beat = self.frames_per_beat();
        // Beats are counted back from the end, where the recording starts.
        let last = ((self.count_in as f64 / beat) + 1e-6).floor() as i64;
        for left in (1..=last).rev() {
            let frame = (self.count_in as f64 - left as f64 * beat).round().max(0.0) as usize;
            if frame >= n {
                break;
            }
            self.click.add(frame, left % (BAR / PPQ) as i64 == 0);
        }
    }

    fn start_take(&mut self) {
        self.start_playing();
        let late = self.plan.as_ref().map_or(0, |p| p.late);
        self.status.take.store(self.rendered + late as u64 + 1, Relaxed);
    }

    fn start_playing(&mut self) {
        if !self.playing {
            self.leave();
        }
        if let Some(p) = self.plan.as_mut().filter(|p| !self.playing && p.automated()) {
            // Whatever is late has had silence until now, so it can be where it is going to start.
            p.automate(|_| Some(self.position));
            p.settle();
        }
        self.playing = true;
    }

    /// Sends 24 pulses a beat to what follows the tempo, for `n` frames that began at `tick`.
    fn tell_time(&mut self, tick: f64, from: usize, n: usize) {
        const PULSE: f64 = PPQ as f64 / 24.0;
        let per_frame = self.per_frame();
        if per_frame <= 0.0 {
            return;
        }
        // Going back by whole bars, as loops do, keeps the beat, so nobody has to know.
        let off = self.clocked.map(|c| (tick - c) / BAR as f64);
        if off.is_none_or(|bars| (bars - bars.round()).abs() * BAR as f64 > 1.0) {
            if off.is_some() {
                self.desk.send(from, 0, Act::Stop);
            }
            let step = (tick / STEP as f64 - 1e-6).ceil().max(0.0);
            let act = if step == 0.0 { Act::Start } else { Act::Continue(step.min(u16::MAX as f64) as u16) };
            self.desk.send(from, 0, act);
            // They count from that step on, so pulses begin there.
            self.pulse_from = step * STEP as f64;
        } else if tick < self.pulse_from - STEP as f64 {
            self.pulse_from = 0.0;
        }
        let mut next = (tick / PULSE - 0.999 * per_frame / PULSE).floor() + 1.0;
        loop {
            let frame = ((next * PULSE - tick) / per_frame - 1e-3).ceil().max(0.0) as usize;
            if frame >= n {
                break;
            }
            if next * PULSE >= self.pulse_from - 1e-6 {
                self.desk.send(from + frame, 0, Act::Clock);
            }
            next += 1.0;
        }
        self.clocked = Some(tick + n as f64 * per_frame);
    }

    /// Adds clicks for the beats in `n` frames that began at `tick`.
    fn click_beats(&mut self, tick: f64, from: usize, n: usize) {
        let beat = self.frames_per_beat();
        let at = tick / PPQ as f64;
        // A beat belongs to the first frame at or after it, which may be the first one here even if
        // the beat itself was just before.
        let mut next = (at - 0.999 / beat).floor() + 1.0;
        loop {
            let frame = ((next - at) * beat - 1e-3).ceil().max(0.0) as usize;
            if frame >= n {
                return;
            }
            self.click.add(from + frame, next as i64 % (BAR / PPQ) as i64 == 0);
            next += 1.0;
        }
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
                        let _ = self.garbage.push(Garbage::Plan { _plan: old });
                    }
                }
                if self.playing && self.position >= plan.length && !self.endless && !self.looping {
                    self.leave();
                    self.position %= plan.length;
                    self.played = self.position;
                }
                self.cursor = plan.events.partition_point(|e| e.tick <= self.played);
                self.plan = Some(plan);
            }
            Message::Play if self.playing || self.count_in > 0 => {}
            Message::Play => {
                // The playhead can rest past the end, to record there, but there is nothing to play.
                if self.plan.as_ref().is_some_and(|p| self.position >= p.length && !self.looping) {
                    self.jump(0.0);
                }
                self.start_playing();
            }
            Message::Metronome(on) => self.metronome = on,
            Message::Clock(on) => self.clock = on,
            Message::Hear(track) => self.hear = track,
            Message::Watch(watch) => self.tap.watch = watch,
            Message::Input(monitor) => {
                if let Some(old) = std::mem::replace(&mut self.input, monitor) {
                    let _ = self.garbage.push(Garbage::Input { _input: old });
                }
            }
            Message::Loop(cycle) => {
                self.cycle = cycle;
                self.looping = cycle.is_some_and(|c| self.position < c.1);
            }
            Message::Record { tick, beats } => {
                self.jump(tick);
                self.playing = false;
                self.release_all();
                self.endless = true;
                self.count_in = (beats as f64 * self.frames_per_beat()).round() as usize;
                if self.count_in == 0 {
                    self.start_take();
                }
            }
            Message::Stop => {
                self.endless = false;
                self.count_in = 0;
                self.jump(self.cycle.map_or(0.0, |c| c.0));
                self.playing = false;
                self.release_all();
            }
            Message::Seek(tick) => {
                let inside = self.cycle.is_some_and(|c| (c.0..c.1).contains(&tick));
                self.jump(self.plan.as_ref().map_or(0.0, |p| if self.playing && !inside { tick % p.length } else { tick }));
                self.release_all();
            }
            Message::NoteOn { channel, pitch, velocity } => {
                let source = self.plan.as_mut().and_then(|p| p.channels.iter_mut().find(|c| c.id == channel)?.source(pitch));
                if let Some(source) = source {
                    self.desk.live = true;
                    self.release_finished(channel, pitch);
                    self.start(source, Some(channel), pitch, velocity, f64::INFINITY);
                    self.desk.live = false;
                }
            }
            Message::Wheels { channel, bend, wheel } => {
                self.wheels = (channel, bend, wheel);
                self.desk.live = true;
                self.turn_wheels();
                self.desk.live = false;
            }
            Message::NoteOff { channel, pitch } => {
                let held = |v: &&mut Voice| v.channel == Some(channel) && v.pitch == pitch && v.hold == f64::INFINITY;
                for v in self.voices.iter_mut().flatten().filter(held) {
                    v.hold = v.elapsed;
                }
            }
            Message::Tap { channel, pitch } => {
                let source = self.plan.as_mut().and_then(|p| p.channels.iter_mut().find(|c| c.id == channel)?.source(pitch));
                if let Some(source) = source {
                    self.desk.live = true;
                    self.release_finished(channel, pitch);
                    self.start(source, Some(channel), pitch, 0.8, PREVIEW_SECONDS * self.rate);
                    self.desk.live = false;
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
            let _ = self.garbage.push(Garbage::Plan { _plan: plan });
        }
    }

    fn jump(&mut self, tick: f64) {
        if self.playing {
            self.leaving = Some((self.position, 1.0));
        }
        self.leave();
        self.entered = tick;
        self.fresh = true;
        self.position = tick;
        self.looping = self.cycle.is_some_and(|c| tick < c.1);
        self.played = -1.0;
        self.cursor = self.plan.as_ref().map_or(0, |p| p.events.partition_point(|e| e.tick < tick));
    }

    /// Cuts a channel's earlier notes when a new one starts, except those written to overlap it
    /// and synth notes, which have a release of their own. A repeated pitch always restarts.
    /// Also stops the other channels of its group.
    fn release_finished(&mut self, channel: Id, pitch: u8) {
        for slot in &mut self.voices {
            // A plugin has to hear the end of a note before the same one starts again.
            let Some(v) = slot.as_ref().filter(|v| v.channel == Some(channel) && v.pitch == pitch) else { continue };
            if v.end_elsewhere(self.frame, &mut self.desk) {
                *slot = None;
            }
        }
        let channels = self.plan.as_ref().map_or(&[][..], |p| &p.channels);
        let group = |id: Id| channels.iter().find(|c| c.id == id)?.group;
        if let Some(own) = group(channel) {
            for v in self.voices.iter_mut().flatten().filter(|v| v.channel.is_some_and(|c| c != channel && group(c) == Some(own))) {
                v.releasing = true;
            }
        }
        for v in self.voices.iter_mut().flatten().filter(|v| v.channel == Some(channel)) {
            // An instrument's notes fade by their own release time, and its one-shots ring on.
            if let Sound::Instrument(voice) = &mut v.sound {
                if v.pitch == pitch {
                    voice.release();
                }
                continue;
            }
            // Two frames of slack, because note times are rounded to whole frames.
            let ended = matches!(v.sound, Sound::Sample { .. }) && v.elapsed + 2.0 >= v.hold;
            v.releasing |= ended || v.pitch == pitch;
        }
    }

    fn release_all(&mut self) {
        self.voices.iter_mut().flatten().for_each(|v| v.releasing = true);
    }

    fn start(&mut self, source: Source, channel: Option<Id>, pitch: u8, velocity: f32, hold: f64) {
        match source {
            Source::Synth(settings) => {
                let voice = SynthVoice::new(pitch, self.rate as f32, self.started as u32 + 1);
                self.start_voice(Sound::Synth { voice, settings }, channel, pitch, velocity, hold);
            }
            Source::Plugin(unit) => {
                unit.note_on(self.frame, pitch, velocity);
                self.start_voice(Sound::Plugin(unit), channel, pitch, 1.0, hold);
            }
            Source::External(gain) => {
                let note = self.started + 1;
                if let Some(row) = channel {
                    self.desk.send(self.frame, row, Act::On { note, pitch, velocity: (velocity * gain).min(1.0) });
                }
                self.start_voice(Sound::External(note), channel, pitch, 1.0, hold);
            }
            Source::Instrument(instrument, round) => {
                self.random ^= self.random << 13;
                self.random ^= self.random >> 17;
                self.random ^= self.random << 5;
                let random = (self.random >> 8) as f32 / (1 << 24) as f32;
                let before = self.started;
                instrument.each_region(pitch, velocity, round, random, |region| {
                    let voice = InstrumentVoice::new(instrument.clone(), region, pitch, velocity, self.rate as f32);
                    let group = voice.region().group;
                    // A closed hi-hat stops an open one. Sounds of the same note leave each other alone.
                    for v in self.voices.iter_mut().flatten().filter(|v| group != 0 && v.channel == channel && v.age <= before) {
                        if let Sound::Instrument(old) = &mut v.sound
                            && old.region().ended_by == group
                        {
                            if old.region().cut { v.releasing = true } else { old.end() }
                        }
                    }
                    self.start_voice(Sound::Instrument(voice), channel, pitch, 1.0, hold);
                });
            }
            Source::Samples(layers) => {
                for LayerSound { sample, gain, ratio, delay } in layers.into_iter().flatten() {
                    let step = sample.rate as f64 / self.rate * pitch_ratio(pitch) * ratio as f64;
                    let position = -(delay as f64 * self.rate).round() * step;
                    let sound = Sound::Sample { sample, position, step, cut: delay < 0.0 };
                    self.start_voice(sound, channel, pitch, velocity * gain, hold);
                }
            }
        }
    }

    fn start_voice(&mut self, sound: Sound, channel: Option<Id>, pitch: u8, velocity: f32, hold: f64) {
        // Use a free slot, or steal the oldest voice.
        let slot = (0..VOICES).min_by_key(|&i| self.voices[i].as_ref().map_or(0, |v| v.age)).unwrap_or(0);
        self.started += 1;
        let turned = self.plan.as_ref().zip(channel).and_then(|(p, id)| p.channels.iter().find(|c| c.id == id)).map_or((0.0, 0.0), |c| c.turned);
        let bend = wheel_bend(turned, 0.0);
        let old = self.voices[slot].replace(Voice {
            sound, pitch, channel, hold, elapsed: 0.0, velocity, bend, level: 1.0, releasing: false, age: self.started,
        });
        if let Some(old) = old {
            old.end_elsewhere(self.frame, &mut self.desk);
        }
    }

    fn turn_wheels(&mut self) {
        if let Some(plan) = &mut self.plan {
            plan.turn_wheels(self.wheels, &mut self.desk);
        }
    }

    fn block(&mut self, out: &mut [Frame]) {
        let frames = out.len();
        let start = self.position;
        let playing = self.playing;
        self.preview[..frames].fill([0.0; 2]);
        let late = self.plan.as_ref().map_or(0, |p| p.late);
        self.desk.start = (self.heard_at + (self.rendered + late as u64) as f64 / self.rate * 1e9) as i64;
        let glide = 1.0 - (-(frames as f32) / (GLIDE_SECONDS * self.rate as f32)).exp();
        if let Some(mut plan) = self.plan.take() {
            if plan.automated() {
                // Nothing before the start was heard, so controls wait there.
                let first = self.playing.then(|| self.position - self.since as f64 * plan.speed / self.rate).filter(|_| self.before.is_none());
                let per_frame = plan.speed / self.rate;
                plan.automate(|late| self.position_before_at(late, per_frame).or(first));
            }
            self.plan = Some(plan);
        }
        self.turn_wheels();
        if let Some(plan) = &mut self.plan {
            for b in &mut plan.buses {
                b.buffer[..frames].fill([0.0; 2]);
                b.prepare(glide);
            }
            for c in &mut plan.channels {
                c.gain.prepare(glide);
            }
        }

        if self.clocked.is_some() && !(self.playing && self.clock) {
            self.clocked = None;
            self.desk.send(0, 0, Act::Stop);
        }
        let mut at = 0;
        while at < frames {
            self.frame = at;
            let n = self.advance(frames - at);
            self.mix_voices(at, at + n, frames);
            if let Some(plan) = self.plan.as_mut().filter(|_| self.playing) {
                let tick = self.position - n as f64 * plan.speed / self.rate;
                let edge = Edge::Playing { entered: self.entered };
                mix_clips(plan, at..at + n, frames, tick, self.rate, edge);
                if self.metronome {
                    self.click_beats(tick, at, n);
                }
                if self.clock {
                    self.tell_time(tick, at, n);
                }
            }
            at += n;
        }
        self.frame = 0;
        self.mix_leaving(frames);
        self.mix_input(frames);

        out.copy_from_slice(&self.preview[..frames]);
        if let Some(plan) = &mut self.plan {
            let moment = Moment { playing, tempo: plan.speed * 60.0 / PPQ as f64, beats: start / PPQ as f64 };
            let pace = Pace { moment, most: self.patience.unwrap_or(PATIENCE) };
            plan.mix(frames, self.rate, &mut self.tap, pace, &mut self.helpers);
            for (b, p) in plan.buses[1..].iter().zip(&self.status.tracks) {
                p.fetch_max(b.peak.to_bits(), Relaxed);
            }
            if let Some(b) = self.tap.other().and_then(|id| plan.buses.iter().skip(1).find(|b| b.id == id)) {
                self.tap.keep(2, &b.buffer[..frames]);
            }
            self.tap.send(frames);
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
        match self.plan.as_mut().filter(|p| p.after.holds()) {
            Some(plan) => {
                let mut clicks = [[0.0; 2]; BLOCK];
                self.click.mix(&mut clicks[..frames], self.rate as f32);
                plan.after.process(&mut clicks[..frames], self.rate as f32);
                for (o, x) in out.iter_mut().zip(&clicks) {
                    *o = [o[0] + x[0], o[1] + x[1]];
                }
            }
            None => self.click.mix(out, self.rate as f32),
        }
    }

    /// Adds the open input to its track, as loud as a recording of it would be.
    fn mix_input(&mut self, frames: usize) {
        let track = self.input.as_mut().and_then(|m| m.read(&mut self.heard[..frames], self.due, self.hear));
        let played = self.status.heard.load(Relaxed) + ((self.rendered + frames as u64) as f64 / self.rate * 1e9) as i64;
        let captured = self.input.as_ref().and_then(|m| m.captured());
        // Through a track, it is as late as everything else.
        let late = self.plan.as_ref().filter(|p| track.is_some_and(|t| p.buses.iter().skip(1).any(|b| b.id == t))).map_or(0, |p| p.late);
        let late = (late as f64 / self.rate * 1e9) as i64;
        self.status.delay.store(captured.map_or(0, |c| (played + late - c).max(1)), Relaxed);
        let Some(track) = track else { return };
        let bus = self.plan.as_mut().and_then(|p| p.buses.iter_mut().skip(1).find(|b| b.id == track));
        let to = bus.map_or(&mut self.preview, |b| &mut b.buffer);
        let gain = pan_gains(CHANNEL_GAIN, 0.0);
        for (o, x) in to.iter_mut().zip(&self.heard[..frames]) {
            o[0] += x[0] * gain[0];
            o[1] += x[1] * gain[1];
        }
    }

    fn fire(&mut self, event: usize, per_frame: f64) {
        let Some(p) = &mut self.plan else { return };
        let e = &p.events[event];
        let (pitch, velocity, length) = (e.pitch, e.velocity, e.length);
        let c = &mut p.channels[e.channel];
        let id = c.id;
        if let Some(source) = c.source(pitch) {
            self.release_finished(id, pitch);
            self.start(source, Some(id), pitch, velocity, length / per_frame);
        }
    }

    /// Plays events due now, then moves the transport to the next event, loop point or `limit`.
    fn advance(&mut self, limit: usize) -> usize {
        if !self.playing {
            self.since = self.since.saturating_add(limit);
            return limit;
        }
        let Some(plan) = &self.plan else { return limit };
        let (length, per_frame) = (plan.length, plan.speed / self.rate);
        // Tolerance keeps rounding from moving a note by a frame.
        let tolerance = per_frame * 1e-4;
        let endless = self.endless || self.looping;
        if let Some((start, end)) = self.cycle.filter(|c| self.looping && self.position + tolerance >= c.1) {
            let over = (self.position - end).max(0.0);
            self.jump(start);
            self.position += over;
        } else if self.position + tolerance >= length && !endless {
            self.leave();
            self.position = (self.position - length).max(0.0);
            self.played = -1.0;
            // What a pattern plays ahead of its start has just been heard.
            self.cursor = self.plan.as_ref().map_or(0, |p| p.events.partition_point(|e| p.loops && e.tick < 0.0));
            self.entered = -1.0;
            self.looping = self.cycle.is_some();
        }
        if std::mem::take(&mut self.fresh) {
            let (from, events) = (self.entered, self.plan.as_ref().map_or(&[][..], |p| &p.events));
            self.cursor = events.partition_point(|e| e.tick < from);
            // Notes that belong here but play a little early would be missed.
            for i in events.partition_point(|e| e.tick < from - model::STEP as f64)..self.cursor {
                if self.plan.as_ref().is_some_and(|p| p.events[i].written + tolerance >= from) {
                    self.fire(i, per_frame);
                }
            }
        }
        // Those of the bar after a loop are not part of it.
        let until = self.cycle.filter(|_| self.looping).map_or(f64::INFINITY, |c| c.1 - tolerance);
        while let Some(e) = self.plan.as_ref().and_then(|p| p.events.get(self.cursor)).filter(|e| e.tick <= self.position + tolerance) {
            let inside = e.written < until;
            self.cursor += 1;
            if inside {
                self.fire(self.cursor - 1, per_frame);
            }
        }
        self.played = self.position + tolerance;
        let next = self.plan.as_ref().and_then(|p| p.events.get(self.cursor)).map_or(if endless { f64::INFINITY } else { length }, |e| e.tick);
        let n = (((next - self.position) / per_frame - 1e-4).ceil() as usize).clamp(1, limit);
        self.position += n as f64 * per_frame;
        self.since = self.since.saturating_add(n);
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
            let gain = if index == 0 { [1.0; 2] } else { std::array::from_fn(|s| b.gain.now[s] * b.direct.now[s]) };
            // What is held back has to fade where it is held back.
            let out = match &mut self.plan {
                Some(p) if p.late > 0 => &mut p.buses[0].buffer,
                _ => &mut self.preview,
            };
            for (o, x) in out.iter_mut().zip(&b.buffer[..frames]) {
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
        let stretch = Stretch { from, to, frames, rate: self.rate };
        // Where each voice goes: a bus and a channel. Those with neither are done here.
        let mut routes = [NOWHERE; VOICES];
        for (slot, route) in self.voices.iter_mut().zip(&mut routes) {
            let Some(v) = slot else { continue };
            let channel = v.channel.map(|id| self.plan.as_ref().and_then(|p| p.channels.iter().position(|c| c.id == id)));
            match (&v.sound, channel) {
                (Sound::Plugin(_) | Sound::External(_), channel) => {
                    let there = channel.flatten().is_some();
                    let left = if v.releasing || !there { 0 } else { (v.hold - v.elapsed).ceil().max(0.0) as usize };
                    if left < to - from {
                        v.end_elsewhere(from + left, &mut self.desk);
                        *slot = None;
                    } else {
                        v.elapsed += (to - from) as f64;
                    }
                }
                (_, None) => {
                    if v.mix(&mut self.preview, None, &stretch, 1.0) {
                        *slot = None;
                    }
                }
                (_, Some(Some(channel))) => *route = channel,
                // Its channel was deleted.
                (_, Some(None)) => *slot = None,
            }
        }
        let Some(plan) = &mut self.plan else { return };
        let channels = &plan.channels;
        let rate = self.rate;
        let (voices, buses) = (Each::new(&mut self.voices), Each::new(&mut plan.buses));
        let work = |bus: usize| {
            for (i, channel) in routes.iter().enumerate().filter(|(_, c)| **c != NOWHERE) {
                let c = &channels[*channel];
                if c.bus != bus {
                    continue;
                }
                // SAFETY: a voice belongs to one bus, and each bus is one part.
                let (slot, b) = unsafe { (voices.at(i), buses.at(bus)) };
                let Some(v) = slot else { continue };
                // Follow the controls while the note sounds.
                if let (Sound::Synth { settings, .. }, Some(s)) = (&mut v.sound, c.synth) {
                    *settings = s;
                }
                let bend = wheel_bend(c.turned, (v.elapsed + (to - from) as f64) / rate);
                if v.mix(&mut b.buffer, Some(c.gain), &stretch, bend) {
                    *slot = None;
                }
            }
        };
        // Between notes that nearly coincide there is little to do.
        if to - from >= WIDE && routes.iter().filter(|c| **c != NOWHERE).nth(1).is_some() {
            self.helpers.run(buses.len(), &work);
        } else {
            (0..buses.len()).for_each(work);
        }
    }
}

const NOWHERE: usize = usize::MAX;
/// Fewest frames worth sharing out.
const WIDE: usize = 32;

/// A part of the current block.
struct Stretch {
    from: usize,
    to: usize,
    frames: usize,
    rate: f64,
}

/// What the wheels multiply the pitch of a voice by, some seconds after it started.
fn wheel_bend((bend, wheel): (f32, f32), seconds: f64) -> f64 {
    if (bend, wheel) == (0.0, 0.0) {
        return 1.0;
    }
    let vibrato = VIBRATO.0 * wheel as f64 * (std::f64::consts::TAU * VIBRATO.1 * seconds).sin();
    2f64.powf((BEND * bend as f64 + vibrato) / 12.0)
}

impl Voice {
    /// Ends the note where something else makes its sound. Returns whether that is so.
    fn end_elsewhere(&self, frame: usize, desk: &mut Desk) -> bool {
        match (&self.sound, self.channel) {
            (Sound::Plugin(unit), _) => unit.note_off(frame, self.pitch),
            (Sound::External(note), Some(row)) => desk.send(frame, row, Act::Off { note: *note, pitch: self.pitch }),
            (Sound::External(_), None) => {}
            _ => return false,
        }
        true
    }

    /// Adds the voice to a block, and returns whether it has ended. Its pitch glides to `bend`.
    fn mix(&mut self, buffer: &mut [Frame], gain: Option<Smooth>, part: &Stretch, bend: f64) -> bool {
        let glide = (bend - self.bend) / (part.to - part.from) as f64;
        let fade = 1.0 / (FADE_SECONDS * part.rate as f32);
        let mut released = false;
        for (i, o) in buffer[part.from..part.to].iter_mut().enumerate() {
            self.bend += glide;
            let x = match &mut self.sound {
                Sound::Sample { sample, position, step, cut } => {
                    // Slack for rounding, which must not make a delayed sample a frame late.
                    let mut x = if *position < -1e-6 { [0.0; 2] } else { sample.read(position.max(0.0)) };
                    if *cut {
                        let rise = (self.elapsed / (RISE_SECONDS * part.rate)).min(1.0) as f32;
                        x = x.map(|x| x * rise);
                    }
                    *position += *step * self.bend;
                    x
                }
                Sound::Synth { voice, settings } => {
                    if self.elapsed >= self.hold {
                        voice.release();
                    }
                    voice.bend = self.bend as f32;
                    [voice.next(settings); 2]
                }
                Sound::Plugin(_) | Sound::External(_) => [0.0; 2],
                Sound::Instrument(voice) => {
                    if self.elapsed >= self.hold && !released {
                        voice.release();
                        released = true;
                    }
                    voice.wheel = self.bend;
                    voice.sound()
                }
            };
            self.elapsed += 1.0;
            let g = gain.map_or([1.0; 2], |g| g.at((part.from + i) as f32 / part.frames as f32));
            let k = self.velocity * self.level;
            o[0] += x[0] * g[0] * k;
            o[1] += x[1] * g[1] * k;
            if self.releasing {
                self.level = (self.level - fade).max(0.0);
            }
        }
        self.bend = bend;
        let ended = match &self.sound {
            Sound::Sample { sample, position, .. } => *position >= sample.frames.len() as f64,
            Sound::Synth { voice, .. } => voice.finished(),
            Sound::Instrument(voice) => voice.finished(),
            Sound::Plugin(_) | Sound::External(_) => false,
        };
        self.level == 0.0 || ended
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
        let (first, last) = (index(c.start), index(if c.handover { c.end + FADE_SECONDS as f64 * plan.speed } else { c.end }));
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
            if c.handover {
                k *= (1.0 - since(c.end)).clamp(0.0, 1.0);
            } else if !c.joined[1] {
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
    render_offline_with(plan, rate, loops, cores() - 1)
}

/// How many threads can really run at the same time.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// The same with a number of threads that help. It does not change the result.
pub fn render_offline_with(plan: Plan, rate: u32, loops: u32, helpers: usize) -> Vec<Frame> {
    /// Below this, about -100 dB, a tail counts as silent.
    const SILENCE: f32 = 1e-5;
    let body = (plan.length * loops as f64 / plan.speed * rate as f64).round() as usize;
    // Echoes can be far apart, so wait before deciding that a tail has ended.
    let wait = if plan.rings_on() { rate as usize * 3 } else { 0 };
    let (mut control, mut renderer) = new(rate);
    renderer.share_always(helpers);
    // A new queue always has room for two messages.
    let _ = control.set_plan(plan);
    let _ = control.play();
    let mut out = vec![[0.0; 2]; body];
    renderer.process(&mut out);
    renderer.leave();
    renderer.playing = false;
    // Plugins that delay sound make all of it late, which the file should not be.
    let late = renderer.plan.as_ref().map_or(0, |p| p.late);
    let mut rest = vec![[0.0; 2]; late];
    renderer.process(&mut rest);
    out.drain(..late.min(body));
    out.extend_from_slice(&rest[late - late.min(body)..]);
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
