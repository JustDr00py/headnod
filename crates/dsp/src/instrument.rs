//! Sampled instruments: many recordings, each for some keys and velocities. Voices never allocate.
use crate::{Frame, Sample, pan_gains};
use std::collections::BTreeMap;
use std::f32::consts::{PI, SQRT_2};
use std::sync::Arc;

/// Quieter than this (-80 dB), a released note has ended.
const SILENT: f32 = 1e-4;
/// Shortest attack and release, so that neither clicks.
const SHORTEST: f32 = 0.003;

/// When a region repeats its loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Looping {
    Never,
    Always,
    WhileHeld,
}

/// Times in seconds, and the level held after the decay from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Envelope {
    pub delay: f32,
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FilterKind {
    Low1,
    High1,
    Low2,
    High2,
    Band2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    pub kind: FilterKind,
    pub cutoff: f32,
    /// Decibels.
    pub resonance: f32,
    /// How far the cutoff moves with velocity, and with each key above 60, in cents.
    pub by_velocity: f32,
    pub by_key: f32,
}

/// One recording and when and how it plays. Ranges include both ends.
#[derive(Clone, Debug)]
pub struct Region {
    pub sample: Arc<Sample>,
    pub keys: (u8, u8),
    pub velocities: (u8, u8),
    /// Plays when a random number from 0 to 1 is at least the first and below the second.
    pub random: (f32, f32),
    /// Length of a round of notes, and this region's place in it, counted from 0.
    pub round: (u32, u32),
    pub gain: f32,
    pub pan: f32,
    /// 1 is the recorded stereo, 0 is mono.
    pub width: f32,
    /// How much velocity changes the level, from -1 to 1.
    pub by_velocity: f32,
    /// Level at each velocity, in place of the usual curve.
    pub curve: Option<Box<[f32; 128]>>,
    /// Velocities over which it fades in, then out.
    pub fade_in: (u8, u8),
    pub fade_out: (u8, u8),
    /// The key at which the recording plays at its own pitch.
    pub center: f32,
    /// Cents for each key.
    pub by_key: f32,
    /// Cents.
    pub tune: f32,
    /// Seconds after the note.
    pub delay: f32,
    /// Frames to play from and up to.
    pub from: usize,
    pub to: usize,
    pub looping: Looping,
    pub repeat: (usize, usize),
    /// Plays to its end however short the note is.
    pub one_shot: bool,
    pub envelope: Envelope,
    /// Added to `envelope` at full velocity, and less below.
    pub envelope_by_velocity: Envelope,
    pub filter: Option<Filter>,
    /// A note in a group ends sounding regions whose `ended_by` is that group. 0 is no group.
    pub group: i64,
    pub ended_by: i64,
    /// Whether that cuts it off at once, instead of letting it fade as if released.
    pub cut: bool,
}

#[derive(Default, Debug)]
pub struct Instrument {
    regions: Vec<Region>,
    by_key: Vec<Vec<u32>>,
    /// Names for keys, such as the drums of a kit.
    pub labels: BTreeMap<u8, String>,
    /// What its file asks for that is not supported, in plain words.
    pub skipped: Vec<String>,
}

impl Instrument {
    pub fn new(regions: Vec<Region>, labels: BTreeMap<u8, String>, skipped: Vec<String>) -> Self {
        let on = |key: u8| (0..).zip(&regions).filter(|(_, r)| (r.keys.0..=r.keys.1).contains(&key)).map(|(i, _)| i).collect();
        let by_key = (0..128).map(on).collect();
        Self { regions, by_key, labels, skipped }
    }

    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// Keys that make a sound.
    pub fn keys(&self) -> impl Iterator<Item = u8> {
        (0u8..).zip(&self.by_key).filter(|(_, r)| !r.is_empty()).map(|(k, _)| k)
    }

    /// The key for plain steps: a kick in most drum kits, or as near middle C as there is.
    pub fn usual_key(&self) -> u8 {
        let shots = self.regions.iter().filter(|r| r.one_shot).count();
        let goal = if shots * 2 > self.regions.len() { 36 } else { 60 };
        self.keys().min_by_key(|k| k.abs_diff(goal)).unwrap_or(60)
    }

    /// Calls `play` with each region that a note starts. `round` counts the key's earlier notes.
    pub fn each_region(&self, pitch: u8, velocity: f32, round: u32, random: f32, mut play: impl FnMut(usize)) {
        let v = midi(velocity).round() as u8;
        for &i in self.by_key.get(pitch as usize).into_iter().flatten() {
            let r = &self.regions[i as usize];
            if (r.velocities.0..=r.velocities.1).contains(&v) && r.random.0 <= random && random < r.random.1 && round % r.round.0.max(1) == r.round.1 {
                play(i as usize);
            }
        }
    }
}

/// Velocity from 0 to 1 as MIDI counts it. 0 would end a note, so the quietest is 1.
fn midi(velocity: f32) -> f32 {
    (velocity * 127.0).clamp(1.0, 127.0)
}

/// Rises from 0 to 1 across a range, keeping the power even where two regions cross.
fn fade(v: f32, (from, to): (u8, u8)) -> f32 {
    let (from, to) = (from as f32, to as f32);
    if v >= to { 1.0 } else if v <= from { 0.0 } else { ((v - from) / (to - from)).sqrt() }
}

impl Region {
    fn level(&self, velocity: f32) -> f32 {
        let v = midi(velocity);
        let curve = match &self.curve {
            Some(c) => {
                let i = v as usize;
                c[i] + (c[(i + 1).min(127)] - c[i]) * v.fract()
            }
            None => (v / 127.0).powi(2),
        };
        let loudness = if self.by_velocity >= 0.0 { 1.0 - self.by_velocity * (1.0 - curve) } else { 1.0 + self.by_velocity * curve };
        let out = if self.fade_out.1 >= 127 && self.fade_out.0 >= 127 { 1.0 } else { fade(127.0 - v, (127 - self.fade_out.1, 127 - self.fade_out.0)) };
        self.gain * loudness * fade(v, self.fade_in) * out
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// Before the region starts.
    Waiting,
    Delay,
    Attack,
    Hold,
    Decay,
    Release,
    Done,
}

pub struct InstrumentVoice {
    instrument: Arc<Instrument>,
    region: usize,
    position: f64,
    step: f64,
    gain: Frame,
    held: bool,
    stage: Stage,
    level: f32,
    /// Frames left of a stage that just waits.
    left: f32,
    /// Times in frames.
    envelope: Envelope,
    /// Multipliers for each frame.
    falls: [f32; 2],
    filter: Option<(FilterKind, [f32; 4])>,
    memory: [Frame; 2],
}

impl InstrumentVoice {
    pub fn new(instrument: Arc<Instrument>, region: usize, pitch: u8, velocity: f32, rate: f32) -> Self {
        let r = &instrument.regions[region];
        let cents = (pitch as f32 - r.center) * r.by_key + r.tune;
        let step = r.sample.rate as f64 / rate as f64 * 2f64.powf(cents as f64 / 1200.0);
        let v = midi(velocity) / 127.0;
        let (e, by) = (r.envelope, r.envelope_by_velocity);
        let frames = |base: f32, by: f32, least: f32| (base + by * v).max(least) * rate;
        let envelope = Envelope {
            delay: frames(e.delay, by.delay, 0.0),
            attack: frames(e.attack, by.attack, 0.0),
            hold: frames(e.hold, by.hold, 0.0),
            decay: frames(e.decay, by.decay, SHORTEST),
            sustain: (e.sustain + by.sustain * v).clamp(0.0, 1.0),
            release: frames(e.release, by.release, SHORTEST),
        };
        // Skipping the start of a recording would click without a short rise.
        let envelope = Envelope { attack: if r.from > 0 { envelope.attack.max(0.001 * rate) } else { envelope.attack }, ..envelope };
        let filter = r.filter.and_then(|f| {
            let cutoff = f.cutoff * 2f32.powf((f.by_velocity * v + f.by_key * (pitch as f32 - 60.0)) / 1200.0);
            let top = 0.45 * rate;
            if cutoff >= top && matches!(f.kind, FilterKind::Low1 | FilterKind::Low2) {
                return None;
            }
            let g = (PI * cutoff.clamp(20.0, top) / rate).tan();
            let k = SQRT_2 * 10f32.powf(-f.resonance / 20.0);
            let a = 1.0 / (1.0 + g * (g + k));
            Some((f.kind, match f.kind {
                FilterKind::Low1 | FilterKind::High1 => [g / (1.0 + g), 0.0, 0.0, 0.0],
                _ => [a, g * a, g * g * a, k],
            }))
        });
        let fall = |frames: f32| (-8.0 / frames).exp();
        Self {
            position: r.from as f64,
            step,
            gain: pan_gains(r.level(velocity), r.pan),
            held: true,
            stage: Stage::Waiting,
            level: 0.0,
            left: r.delay * rate,
            falls: [fall(envelope.decay), fall(envelope.release)],
            envelope,
            filter,
            memory: [[0.0; 2]; 2],
            instrument,
            region,
        }
    }

    pub fn region(&self) -> &Region {
        &self.instrument.regions[self.region]
    }

    /// Lets go of the key.
    pub fn release(&mut self) {
        if !self.region().one_shot {
            self.end();
        }
    }

    /// Fades out by its release time, even if it is one that ignores the key.
    pub fn end(&mut self) {
        self.held = false;
        self.stage = match self.stage {
            Stage::Waiting | Stage::Done => Stage::Done,
            _ => Stage::Release,
        };
    }

    pub fn finished(&self) -> bool {
        self.stage == Stage::Done
    }

    /// Moves to the next stage once the current one has waited long enough.
    fn wait(&mut self, next: Stage, frames: f32) {
        self.left -= 1.0;
        if self.left < 0.0 {
            self.stage = next;
            self.left = frames;
        }
    }

    #[inline]
    pub fn sound(&mut self) -> Frame {
        if self.stage == Stage::Waiting {
            self.wait(Stage::Delay, self.envelope.delay);
        }
        if self.stage == Stage::Delay {
            self.wait(Stage::Attack, 0.0);
        }
        match self.stage {
            Stage::Waiting | Stage::Done => return [0.0; 2],
            Stage::Delay => {}
            Stage::Attack => {
                self.level += 1.0 / self.envelope.attack.max(1.0);
                if self.level >= 1.0 {
                    self.level = 1.0;
                    (self.stage, self.left) = (Stage::Hold, self.envelope.hold);
                }
            }
            Stage::Hold => self.wait(Stage::Decay, 0.0),
            Stage::Decay => self.level = (self.level * self.falls[0]).max(self.envelope.sustain),
            Stage::Release => self.level *= self.falls[1],
        }
        let r = &self.instrument.regions[self.region];
        let repeats = match r.looping {
            Looping::Never => false,
            Looping::Always => true,
            Looping::WhileHeld => self.held,
        };
        let (from, to) = (r.repeat.0 as f64, r.repeat.1 as f64);
        if repeats && to > from && self.position >= to {
            self.position = from + (self.position - from) % (to - from);
        }
        let over = self.position >= r.to as f64 && !(repeats && to > from);
        if over || (self.level < SILENT && matches!(self.stage, Stage::Release | Stage::Decay)) {
            self.stage = Stage::Done;
            return [0.0; 2];
        }
        let mut x = r.sample.read(self.position);
        self.position += self.step;
        if r.width != 1.0 {
            let (mid, side) = ((x[0] + x[1]) / 2.0, (x[0] - x[1]) / 2.0 * r.width);
            x = [mid + side, mid - side];
        }
        if let Some((kind, c)) = self.filter {
            for (s, x) in x.iter_mut().enumerate() {
                let [m0, m1] = &mut self.memory;
                *x = match kind {
                    FilterKind::Low1 | FilterKind::High1 => {
                        let v = (*x - m0[s]) * c[0];
                        let low = v + m0[s];
                        m0[s] = low + v;
                        if kind == FilterKind::Low1 { low } else { *x - low }
                    }
                    _ => {
                        let v3 = *x - m1[s];
                        let band = c[0] * m0[s] + c[1] * v3;
                        let low = m1[s] + c[1] * m0[s] + c[2] * v3;
                        m0[s] = 2.0 * band - m0[s];
                        m1[s] = 2.0 * low - m1[s];
                        match kind {
                            FilterKind::Low2 => low,
                            FilterKind::High2 => *x - c[3] * band - low,
                            _ => c[3] * band,
                        }
                    }
                };
            }
        }
        [x[0] * self.gain[0] * self.level, x[1] * self.gain[1] * self.level]
    }
}
