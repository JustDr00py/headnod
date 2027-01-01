use crate::delay::Delay;
use crate::external::{Act, Desk};
use crate::plugin::{Pace, PlanPlugin, Rack};
use crate::pool::Each;
use crate::renderer::{Helpers, Source};
use crate::spectrum::Tap;
use dsp::instrument::Instrument;
use dsp::{Context, EffectUnit, Frame, Sample, Sounds, pan_gains};
use model::{Automation, Content, EQ_BAND, Effect, EffectKind, Id, MAX_LAYERS, MAX_PARAMS, PPQ, Project, ROOT_PITCH, STEP, Synth, SynthSetting, Target};
use std::sync::Arc;

/// Most frames mixed in one pass; larger device buffers are split.
pub(crate) const BLOCK: usize = 512;

/// Playback speed that makes a sample sound at `pitch`.
pub(crate) fn pitch_ratio(pitch: u8) -> f64 {
    2f64.powf((pitch as f64 - ROOT_PITCH as f64) / 12.0)
}

/// One of the samples a note plays.
#[derive(Clone)]
pub struct LayerSound {
    pub(crate) sample: Arc<Sample>,
    pub(crate) gain: f32,
    /// Speed, on top of the note's own.
    pub(crate) ratio: f32,
    pub(crate) delay: f32,
}

/// Has a fixed size so that the audio thread can copy it without allocating.
pub type Layers = [Option<LayerSound>; MAX_LAYERS];

/// The samples a channel plays, without muted ones and those that `find` does not have.
pub fn layers(channel: &model::Channel, find: &impl Sounds) -> Layers {
    let mut out = Layers::default();
    for (o, (r, shape)) in out.iter_mut().zip(channel.samples().filter(|(_, shape)| !shape.muted)) {
        *o = find.sample(&r.hash).map(|sample| LayerSound { sample, gain: shape.gain, ratio: 2f32.powf(shape.tune / 12.0), delay: shape.delay });
    }
    out
}

/// What to play.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scene {
    /// One pattern, looped.
    Pattern(Id),
    /// The whole arrangement.
    Song,
}

/// Everything the audio thread needs to play a scene, compiled from a project.
///
/// Built and freed on the control thread. It owns its mix buffers so the audio thread never allocates.
pub struct Plan {
    /// Ticks per second.
    pub(crate) speed: f64,
    pub(crate) length: f64,
    /// Whether it is one pattern, which repeats.
    pub(crate) loops: bool,
    pub(crate) events: Vec<Event>,
    pub(crate) channels: Vec<PlanChannel>,
    /// Bus 0 is master; the rest are mixer tracks.
    pub(crate) buses: Vec<Bus>,
    pub(crate) clips: Vec<PlanClip>,
    automation: Vec<Automated>,
    /// Untouched copies of tracks that compressors follow: the bus, and its latest block.
    keys: Vec<(usize, Vec<Frame>)>,
    /// Frames between working something out and hearing it, because of plugins that delay sound.
    pub(crate) late: usize,
    /// Holds back what is added at the very end, by `late`.
    pub(crate) after: Delay,
}

/// Frames between updates of an effect's settings.
const EFFECT_BLOCK: usize = 64;

struct PlanEffect {
    id: Id,
    kind: EffectKind,
    unit: EffectUnit,
    now: [f32; MAX_PARAMS],
    target: [f32; MAX_PARAMS],
    /// Glides between bypassed (0) and on (1).
    level: f32,
    on: bool,
    /// Index into `Plan::keys`.
    key: Option<usize>,
    /// Keeps that one together with the sound here.
    key_line: Delay,
    plugin: Option<PlanPlugin>,
    /// The sound without the plugin, as late as the plugin makes it.
    dry: Delay,
    /// How late sound arrives here.
    arrives: usize,
}

impl PlanEffect {
    /// One that is off does not delay anything.
    fn late(&self) -> usize {
        self.plugin.as_ref().filter(|_| self.on).map_or(0, |p| p.late)
    }

    fn process(&mut self, buffer: &mut [Frame], keys: &[(usize, Vec<Frame>)], rate: f32, step: f32, listen: Option<usize>, pace: Pace) {
        if self.level == 0.0 && !self.on {
            return;
        }
        if self.kind == EffectKind::Plugin {
            if let Some(p) = &self.plugin {
                let mut dry = [[0.0; 2]; BLOCK];
                dry[..buffer.len()].copy_from_slice(buffer);
                self.dry.process(&mut dry[..buffer.len()], rate);
                p.process(buffer, pace.before(self.arrives, rate as f64));
                self.blend(buffer, &dry, rate);
            }
            return;
        }
        let mut follow = [[0.0; 2]; BLOCK];
        let key = self.key.map(|i| {
            let follow = &mut follow[..buffer.len()];
            follow.copy_from_slice(&keys[i].1[..buffer.len()]);
            self.key_line.process(follow, rate);
            &*follow
        });
        for (i, chunk) in buffer.chunks_mut(EFFECT_BLOCK).enumerate() {
            let glide = 1.0 - (-(chunk.len() as f32) / (0.01 * rate)).exp();
            for (i, (now, target)) in self.now.iter_mut().zip(self.target).enumerate() {
                // An EQ fades between its types by itself.
                let jumps = self.kind == EffectKind::Eq && matches!(i % EQ_BAND, 0 | 1 | 5);
                *now += (target - *now) * if jumps { 1.0 } else { glide };
            }
            let mut dry = [[0.0; 2]; EFFECT_BLOCK];
            dry[..chunk.len()].copy_from_slice(chunk);
            let key = key.map(|k| &k[i * EFFECT_BLOCK..i * EFFECT_BLOCK + chunk.len()]);
            self.unit.process(chunk, &self.now, &Context { rate, step, key, listen });
            self.blend(chunk, &dry, rate);
        }
    }

    /// Fades between the sound with and without the effect after it was turned on or off.
    fn blend(&mut self, wet: &mut [Frame], dry: &[Frame], rate: f32) {
        let goal = if self.on { 1.0 } else { 0.0 };
        if self.level == goal && goal == 1.0 {
            return;
        }
        let change = 1.0 / (0.01 * rate);
        for (x, dry) in wet.iter_mut().zip(dry) {
            self.level += (goal - self.level).clamp(-change, change);
            *x = std::array::from_fn(|s| dry[s] + (x[s] - dry[s]) * self.level);
        }
    }
}

/// Audio on the timeline. What it plays depends only on the song position, so seeking into the
/// middle of a clip needs nothing special.
pub(crate) struct PlanClip {
    id: Id,
    pub channel: usize,
    pub sample: Arc<Sample>,
    pub start: f64,
    pub end: f64,
    /// Sample frame heard at `start`.
    pub from: f64,
    /// Sample frames per tick.
    pub step: f64,
    pub looped: bool,
    /// Whether the audio carries straight on from, or into, a neighbouring clip.
    pub joined: [bool; 2],
    /// Whether the next piece takes over at the end, so this one fades out under it.
    pub handover: bool,
    /// Glides to `target`, so muting a lane does not click.
    pub level: f32,
    pub target: f32,
}

impl PlanClip {
    pub fn frame_at(&self, tick: f64) -> f64 {
        let frame = self.from + (tick - self.start).max(0.0) * self.step;
        if self.looped { frame % self.sample.frames.len() as f64 } else { frame }
    }
    fn sounds_like(&self, o: &Self) -> bool {
        (self.id, self.start, self.from, self.step, self.looped) == (o.id, o.start, o.from, o.step, o.looped)
            && Arc::ptr_eq(&self.sample, &o.sample)
    }
    fn covers(&self, tick: f64) -> bool {
        self.start < tick && tick < self.end
    }
}

/// A control moved by clips, in order of their start.
struct Automated {
    target: Target,
    control: Control,
    /// The control's own setting, used before the first clip and while stopped.
    base: f32,
    clips: Vec<(f64, f64, Automation)>,
    /// How late the sound is that it acts on.
    late: usize,
}

#[derive(Clone, Copy)]
enum Control {
    Volume(usize),
    Pan(usize),
    /// Bus, and place in its list of sends.
    Send(usize, usize),
    Synth(usize, SynthSetting),
    Bend(usize),
    Wheel(usize),
    /// Bus, place in its chain, and setting.
    Effect(usize, usize, usize),
    /// Who has the plugin, and the setting's place in its list. That is `NOWHERE` until the plugin runs.
    Plugin(Owner, usize),
}

const NOWHERE: usize = usize::MAX;

#[derive(Clone, Copy)]
enum Owner {
    Channel(usize),
    /// Bus, and place in its chain.
    Effect(usize, usize),
}

impl Automated {
    fn value(&self, tick: f64) -> f32 {
        match self.clips.iter().rfind(|(start, ..)| *start <= tick) {
            Some((start, length, a)) => self.target.from_position(a.value_at((tick - start).min(*length))),
            None => self.base,
        }
    }
}

pub(crate) struct Event {
    pub tick: f64,
    /// Where it is written, which is later if it plays early.
    pub written: f64,
    pub channel: usize,
    pub velocity: f32,
    /// Note length in ticks.
    pub length: f64,
    pub pitch: u8,
}

pub(crate) struct PlanChannel {
    pub id: Id,
    /// Channels of one group stop each other.
    pub group: Option<Id>,
    /// For audio clips, which play the sample as it is.
    pub sample: Option<Arc<Sample>>,
    pub layers: Layers,
    pub synth: Option<Synth>,
    pub instrument: Option<Arc<Instrument>>,
    plugin: Option<PlanPlugin>,
    /// Whether a plugin should play it, even if that is not running.
    plugged: bool,
    /// How loud a synthesizer outside is played, or `None` if this is not one. Muting has to stop its notes, because
    /// its sound does not come through here.
    external: Option<f32>,
    /// Where automation has its pitch and mod wheels.
    wheels: (f32, f32),
    /// Where they are, together with those of the keyboard.
    pub turned: (f32, f32),
    /// How often each key of the instrument has played, for sounds that take turns.
    turns: Vec<u32>,
    /// Keeps a plugin's sound together with the rest of its track.
    line: Delay,
    pub bus: usize,
    pub gain: Smooth,
}

pub(crate) struct Bus {
    pub id: Id,
    pub gain: Smooth,
    pub buffer: Vec<Frame>,
    volume: f32,
    /// `None` for master, which has no pan.
    pan: Option<f32>,
    on: bool,
    effects: Vec<PlanEffect>,
    /// Fed by other tracks, so it is mixed after them.
    pub shared: bool,
    /// Whether master hears the track itself. Off when only a shared effect is soloed.
    pub direct: Smooth,
    /// One for every shared track.
    sends: Vec<PlanSend>,
    /// Keep the track together with slower ones: what plays on it, what master hears of it, and what
    /// it sends.
    input: Delay,
    output: Delay,
    sending: Delay,
    /// Channels whose plugin plays on it.
    players: Vec<usize>,
    /// What master and the shared tracks get of the current block, and its highest level.
    out: Vec<Frame>,
    sent: Vec<Frame>,
    pub peak: f32,
}

/// What all tracks need to know about the current block.
struct Work {
    frames: usize,
    rate: f64,
    /// Frames in a step.
    step: f32,
    pace: Pace,
}

struct PlanSend {
    to: usize,
    id: Id,
    gain: Smooth,
}

impl Bus {
    fn new(id: Id, volume: f32, pan: Option<f32>, on: bool) -> Self {
        let mut b = Self { id, gain: Smooth::new([0.0; 2]), buffer: vec![[0.0; 2]; BLOCK], volume, pan, on, effects: vec![], shared: false, direct: Smooth::new([1.0; 2]), sends: vec![], input: Delay::default(), output: Delay::default(), sending: Delay::default(), players: vec![], out: vec![[0.0; 2]; BLOCK], sent: vec![[0.0; 2]; BLOCK], peak: 0.0 };
        b.aim();
        b.gain = Smooth::new(b.gain.target);
        b
    }
    /// Holds back what the track plays until its plugin instruments catch up, and adds those.
    ///
    /// # Safety
    /// Nobody else may use the channels among `players` meanwhile.
    unsafe fn enter(&mut self, channels: &Each<PlanChannel>, w: &Work) {
        let frames = w.frames;
        self.input.process(&mut self.buffer[..frames], w.rate as f32);
        for i in &self.players {
            // SAFETY: up to the caller.
            let c = unsafe { channels.at(*i) };
            let Some(p) = &c.plugin else { continue };
            let mut sound = [[0.0; 2]; BLOCK];
            let plays = p.play(&mut sound[..frames], w.pace, w.rate);
            c.line.process(&mut sound[..frames], w.rate as f32);
            if plays || c.line.holds() {
                for (i, (o, x)) in self.buffer.iter_mut().zip(&sound[..frames]).enumerate() {
                    let g = c.gain.at(i as f32 / frames as f32);
                    o[0] += x[0] * g[0];
                    o[1] += x[1] * g[1];
                }
            }
        }
    }

    fn run_effects(&mut self, keys: &[(usize, Vec<Frame>)], mut tap: Option<&mut Tap>, w: &Work) {
        let buffer = &mut self.buffer[..w.frames];
        for e in &mut self.effects {
            let watch = tap.as_ref().and_then(|t| t.watch).filter(|x| x.effect == e.id);
            let mut keep = |place, sound: &[Frame]| {
                if let Some(t) = tap.as_mut().filter(|_| watch.is_some()) {
                    t.keep(place, sound);
                }
            };
            keep(0, buffer);
            e.process(buffer, keys, w.rate as f32, w.step, watch.and_then(|w| w.band), w.pace);
            keep(1, buffer);
        }
    }

    /// Applies the track's volume, and gets ready what others hear of it.
    fn leave(&mut self, w: &Work) {
        let frames = w.frames;
        self.peak = 0.0;
        for (i, x) in self.buffer[..frames].iter_mut().enumerate() {
            let g = self.gain.at(i as f32 / frames as f32);
            *x = [x[0] * g[0], x[1] * g[1]];
            self.peak = self.peak.max(x[0].abs()).max(x[1].abs());
        }
        for (copy, line) in [(&mut self.out, &mut self.output), (&mut self.sent, &mut self.sending)] {
            copy[..frames].copy_from_slice(&self.buffer[..frames]);
            line.process(&mut copy[..frames], w.rate as f32);
        }
    }

    /// Every gain, for gliding.
    fn gains(&mut self) -> impl Iterator<Item = &mut Smooth> {
        [&mut self.gain, &mut self.direct].into_iter().chain(self.sends.iter_mut().map(|s| &mut s.gain))
    }
    pub fn prepare(&mut self, amount: f32) {
        self.gains().for_each(|g| g.prepare(amount));
    }
    fn aim(&mut self) {
        let volume = if self.on { self.volume } else { 0.0 };
        self.gain.target = self.pan.map_or([volume; 2], |pan| pan_gains(volume, pan));
    }
}

/// A stereo gain that glides to its target, so moving a control does not click.
#[derive(Clone, Copy)]
pub(crate) struct Smooth {
    pub now: Frame,
    pub next: Frame,
    pub target: Frame,
}

impl Smooth {
    fn new(target: Frame) -> Self {
        Self { now: target, next: target, target }
    }
    pub fn prepare(&mut self, amount: f32) {
        self.next = std::array::from_fn(|s| self.now[s] + (self.target[s] - self.now[s]) * amount);
    }
    #[inline]
    pub fn at(&self, t: f32) -> Frame {
        std::array::from_fn(|s| self.now[s] + (self.next[s] - self.now[s]) * t)
    }
}

impl PlanChannel {
    /// What the next note on a key plays.
    pub fn source(&mut self, pitch: u8) -> Option<Source> {
        if let Some(gain) = self.external {
            return (gain > 0.0).then_some(Source::External(gain));
        }
        if self.plugged {
            return self.plugin.as_ref().map(|p| Source::Plugin(p.unit.clone()));
        }
        if let Some(i) = &self.instrument {
            let turn = self.turns.get_mut(pitch as usize)?;
            let round = *turn;
            *turn = turn.wrapping_add(1);
            return Some(Source::Instrument(i.clone(), round));
        }
        match self.synth {
            Some(s) => Some(Source::Synth(s)),
            None => self.layers.iter().any(Option::is_some).then(|| Source::Samples(self.layers.clone())),
        }
    }
}

impl Plan {
    /// `find` looks up decoded audio. Returns `None` if the pattern does not exist.
    ///
    /// The caller must keep every sample alive while the renderer may use it, or the audio thread
    /// would be the one to free it.
    pub fn compile(project: &Project, scene: Scene, find: impl Sounds) -> Option<Self> {
        let lane_on = |c: &model::Clip| project.song.lanes.get(c.lane).is_some_and(|l| !l.muted);
        // Every scene is a list of clips; playing a pattern is a song with one clip.
        let (clips, length) = match scene {
            Scene::Pattern(id) => {
                let length = project.pattern(id)?.steps * STEP;
                (vec![(id, 0, length)], length)
            }
            Scene::Song => {
                let pattern = |c: &model::Clip| match c.content {
                    Content::Pattern(id) if lane_on(c) => Some((id, c.start, c.length)),
                    _ => None,
                };
                (project.song.clips.iter().filter_map(pattern).collect(), project.song.length())
            }
        };
        let solo = project.mixer.tracks.iter().any(|t| t.solo);
        let mut buses = vec![Bus::new(0, project.mixer.master_gain, None, true)];
        // Soloing a track keeps the shared effects it feeds. Soloing a shared effect keeps its feeds,
        // but not their direct sound.
        let soloed = |shared| project.mixer.tracks.iter().any(|t| t.solo && t.shared == shared);
        let solos = [soloed(false), soloed(true)];
        let shared: Vec<_> = project.mixer.tracks.iter().enumerate().filter(|(_, t)| t.shared).map(|(i, t)| (i + 1, t.id)).collect();
        buses.extend(project.mixer.tracks.iter().map(|t| {
            let mut b = Bus::new(t.id, t.gain, Some(t.pan), !t.muted && (!solos[t.shared as usize] || t.solo));
            b.shared = t.shared;
            if !t.shared {
                b.direct = Smooth::new([if solos[1] && !solos[0] { 0.0 } else { 1.0 }; 2]);
                let amount = |id: &Id| t.sends.get(id).copied().unwrap_or(0.0);
                b.sends = shared.iter().map(|(to, id)| PlanSend { to: *to, id: *id, gain: Smooth::new([amount(id); 2]) }).collect();
            }
            b
        }));

        let mut keys: Vec<(usize, Vec<Frame>)> = vec![];
        for (bus, chain) in project.chains().enumerate() {
            buses[bus].effects = chain.iter().map(|e| plan_effect(project, e, &mut keys)).collect();
        }

        let channels: Vec<_> = project.channels.iter().map(|c| {
            let track = c.track.and_then(|id| project.mixer.tracks.iter().position(|t| t.id == id));
            let on = !c.muted && (!solo || track.is_some());
            PlanChannel {
                id: c.id,
                group: c.group,
                sample: c.sample.as_ref().and_then(|s| find.sample(&s.hash)),
                layers: layers(c, &find),
                synth: c.synth,
                instrument: c.instrument.as_ref().and_then(|i| find.instrument(&i.path)),
                plugin: None,
                plugged: c.plugin.is_some(),
                external: c.external.as_ref().map(|_| if on && track.is_none_or(|i| buses[i + 1].on) { c.gain / model::CHANNEL_GAIN } else { 0.0 }),
                wheels: (0.0, 0.0),
                turned: (0.0, 0.0),
                turns: if c.instrument.is_some() { vec![0; 128] } else { vec![] },
                line: Delay::default(),
                bus: track.map_or(0, |i| i + 1),
                gain: Smooth::new(pan_gains(if on { c.gain } else { 0.0 }, c.pan)),
            }
        }).collect();

        let swings: Vec<_> = project.channels.iter().map(|c| c.swing.unwrap_or(project.swing) as f64).collect();
        let loops = matches!(scene, Scene::Pattern(_));
        let mut events = vec![];
        for (pattern, clip_start, clip_length) in clips {
            let Some(pattern) = project.pattern(pattern) else { continue };
            let (repeat, end) = (pattern.steps * STEP, clip_start + clip_length);
            for (channel, c) in channels.iter().enumerate() {
                let notes = pattern.notes.get(&c.id).map_or(&[][..], |n| n);
                let notes = &notes[..notes.partition_point(|n| n.start < repeat)];
                let swing = swings[channel];
                let late = |n: &model::Note| n.nudge as f64 + if n.start / STEP % 2 == 1 { swing * STEP as f64 / 2.0 } else { 0.0 };
                for n in notes {
                    // A note that is written to end before the next one still does if either is moved.
                    let until = n.start + n.length;
                    let next = notes.get(notes.partition_point(|m| m.start < until)).map(|m| (m, m.start));
                    let next = next.or(notes.first().map(|m| (m, m.start + repeat)).filter(|m| m.1 >= until));
                    let gap = next.filter(|(m, _)| (n.nudge, m.nudge) != (0, 0)).map_or(f64::INFINITY, |(m, at)| (at - n.start) as f64 + late(m) - late(n));
                    let lasts = (n.length as f64).min(gap.max(1.0));
                    for start in (clip_start + n.start..end).step_by(repeat as usize) {
                        for hit in 0..n.roll {
                            let after = n.length as f64 * hit as f64 / n.roll as f64;
                            let written = start as f64 + after;
                            if written >= end as f64 || after >= lasts {
                                break;
                            }
                            // Nothing may be pushed past the end of its clip, where it might never play.
                            let tick = (written + late(n)).min(end as f64 - 1.0);
                            // A pattern on its own may ring over the loop point; a clip ends where it is drawn.
                            let room = if matches!(scene, Scene::Song) { end as f64 - tick } else { f64::INFINITY };
                            let length = (n.length as f64 / n.roll as f64).min(lasts - after).min(room);
                            let event = Event { tick, written, channel, velocity: n.velocity, length, pitch: n.pitch };
                            if tick < 0.0 && loops {
                                // The next time round, it comes before the loop starts over.
                                events.push(Event { tick: tick + end as f64, written: end as f64, ..event });
                            }
                            events.push(event);
                        }
                    }
                }
            }
        }
        events.sort_by(|a, b| a.tick.total_cmp(&b.tick));
        let (clips, automation) = match scene {
            Scene::Song => (audio_clips(project, &channels, lane_on), automation(project, &channels, &buses, lane_on)),
            Scene::Pattern(_) => (vec![], vec![]),
        };
        let speed = PPQ as f64 * project.tempo / 60.0;
        Some(Self { speed, length: length as f64, loops, events, channels, buses, clips, automation, keys, late: 0, after: Delay::default() })
    }

    /// Lets the plugins of `project`, from which this was compiled, play. Without this, or before they
    /// have opened, instruments are silent and effects leave the sound alone.
    pub fn with_plugins(mut self, project: &Project, rack: &Rack) -> Self {
        for (channel, c) in self.channels.iter_mut().zip(&project.channels) {
            channel.plugin = c.plugin.as_ref().and_then(|p| rack.plan(c.id, p));
        }
        for (bus, chain) in self.buses.iter_mut().zip(project.chains()) {
            for (effect, e) in bus.effects.iter_mut().zip(chain) {
                effect.plugin = e.plugin.as_ref().and_then(|p| rack.plan(e.id, p));
            }
        }
        for (i, c) in self.channels.iter().enumerate().filter(|(_, c)| c.plugin.is_some()) {
            self.buses[c.bus].players.push(i);
        }
        let mut automation = std::mem::take(&mut self.automation);
        for a in &mut automation {
            if let (Control::Plugin(owner, place), Target::Plugin { setting, .. }) = (&mut a.control, &a.target)
                && let Some(p) = self.plugin(*owner)
            {
                *place = p.unit.settings.iter().position(|s| s.id == *setting).unwrap_or(NOWHERE);
            }
        }
        self.automation = automation;
        self.compensate();
        self
    }

    /// Delays everything by as much as the slowest plugins make necessary, so that it all stays together.
    fn compensate(&mut self) {
        // When sound is ready to enter the effects of each track. First, its instruments have to be there.
        let mut enters = vec![0; self.buses.len()];
        for c in &self.channels {
            enters[c.bus] = enters[c.bus].max(c.plugin.as_ref().map_or(0, |p| p.late));
        }
        let before = |b: &Bus, i: usize| b.effects[..i].iter().map(PlanEffect::late).sum::<usize>();
        // A compressor has to wait for the track it follows.
        let wait = |enters: &mut [usize]| {
            for _ in 0..self.buses.len() {
                let old = enters.to_vec();
                for (bus, b) in self.buses.iter().enumerate() {
                    for (i, key) in b.effects.iter().enumerate().filter_map(|(i, e)| Some((i, e.key?))) {
                        enters[bus] = enters[bus].max(enters[self.keys[key].0].saturating_sub(before(b, i)));
                    }
                }
                if old == enters {
                    break;
                }
            }
        };
        wait(&mut enters);
        let leaves = |enters: &[usize], shared: bool| {
            self.buses.iter().zip(enters).skip(1).filter(|(b, _)| b.shared == shared).map(|(b, at)| at + before(b, b.effects.len())).max().unwrap_or(0)
        };
        // Shared tracks wait for all others, and master for everything.
        let sent = leaves(&enters, false);
        for (at, _) in enters.iter_mut().zip(&self.buses).skip(1).filter(|(_, b)| b.shared) {
            *at = sent.max(*at);
        }
        wait(&mut enters);
        let sent = sent.max(leaves(&enters, false));
        enters[0] = enters[0].max(sent).max(leaves(&enters, true));

        let mut exits = vec![];
        for (bus, b) in self.buses.iter_mut().enumerate() {
            let mut at = enters[bus];
            b.input = Delay::new(at);
            for e in &mut b.effects {
                e.arrives = at;
                e.dry = Delay::new(e.late());
                // The keys are kept as they enter their own effects.
                e.key_line = Delay::new(e.key.map_or(0, |k| at.saturating_sub(enters[self.keys[k].0])));
                at += e.late();
            }
            exits.push(at);
        }
        let shared = self.buses.iter().position(|b| b.shared).map(|i| enters[i]);
        for (bus, b) in self.buses.iter_mut().enumerate().skip(1) {
            b.output = Delay::new(enters[0] - exits[bus]);
            b.sending = Delay::new(shared.filter(|_| !b.shared).map_or(0, |s| s.saturating_sub(exits[bus])));
        }
        for c in &mut self.channels {
            c.line = Delay::new(enters[c.bus] - c.plugin.as_ref().map_or(0, |p| p.late));
        }
        self.late = exits[0];
        self.after = Delay::new(self.late);
        for a in &mut self.automation {
            a.late = match a.control {
                Control::Volume(i) | Control::Pan(i) | Control::Send(i, _) => exits[i],
                Control::Effect(bus, i, _) | Control::Plugin(Owner::Effect(bus, i), _) => self.buses[bus].effects[i].arrives,
                Control::Synth(..) | Control::Bend(_) | Control::Wheel(_) | Control::Plugin(Owner::Channel(_), _) => 0,
            };
        }
    }

    /// Moves the wheels of all sounds to where automation and the keyboard have them, and tells what plays them.
    pub(crate) fn turn_wheels(&mut self, (moved, bend, wheel): (Id, f32, f32), desk: &mut Desk) {
        for c in &mut self.channels {
            let (mut auto, by_hand) = (c.wheels, if c.id == moved { (bend, wheel) } else { (0.0, 0.0) });
            if c.external.is_some() {
                // A cable carries only so many steps.
                auto = ((auto.0 * 128.0).round() / 128.0, (auto.1 * 128.0).round() / 128.0);
            }
            let now = ((auto.0 + by_hand.0).clamp(-1.0, 1.0), (auto.1 + by_hand.1).clamp(0.0, 1.0));
            let before = std::mem::replace(&mut c.turned, now);
            if now == before {
                continue;
            }
            if let Some(p) = &c.plugin {
                p.unit.wheels(now.0, now.1);
            }
            if c.external.is_some() {
                if now.0 != before.0 {
                    desk.send(0, c.id, Act::Bend(now.0));
                }
                if now.1 != before.1 {
                    desk.send(0, c.id, Act::Wheel(now.1));
                }
            }
        }
    }

    fn plugin(&mut self, owner: Owner) -> Option<&mut PlanPlugin> {
        match owner {
            Owner::Channel(i) => self.channels[i].plugin.as_mut(),
            Owner::Effect(bus, i) => self.buses[bus].effects[i].plugin.as_mut(),
        }
    }

    pub(crate) fn has_plugins(&self) -> bool {
        self.channels.iter().any(|c| c.plugin.is_some()) || self.buses.iter().any(|b| b.effects.iter().any(|e| e.plugin.is_some()))
    }

    pub(crate) fn automated(&self) -> bool {
        !self.automation.is_empty()
    }

    /// Moves automated controls to where they belong. `tick` gives the song position some frames ago, or
    /// `None` if nothing played then, which moves them back to their own settings.
    pub(crate) fn automate(&mut self, tick: impl Fn(usize) -> Option<f64>) {
        // Put back below. Moving a list allocates nothing.
        let automation = std::mem::take(&mut self.automation);
        for a in &automation {
            let v = tick(a.late).map_or(a.base, |t| a.value(t));
            match a.control {
                Control::Volume(i) => self.buses[i].volume = v,
                Control::Pan(i) => self.buses[i].pan = Some(v),
                Control::Bend(i) => self.channels[i].wheels.0 = v,
                Control::Wheel(i) => self.channels[i].wheels.1 = v,
                Control::Send(bus, i) => self.buses[bus].sends[i].gain.target = [v; 2],
                Control::Effect(bus, i, param) => self.buses[bus].effects[i].target[param] = v,
                Control::Plugin(owner, place) => {
                    if let Some(p) = self.plugin(owner)
                        && let (Some(value), Some(s)) = (p.values.get_mut(place), p.unit.settings.get(place))
                    {
                        *value = s.clean(v as f64);
                    }
                }
                Control::Synth(i, setting) => {
                    if let Some(s) = &mut self.channels[i].synth {
                        s.set(setting, v);
                    }
                }
            }
            if let Control::Volume(i) | Control::Pan(i) = a.control {
                self.buses[i].aim();
            }
        }
        self.automation = automation;
    }

    /// Skips the glide to the current settings, for a fade that has to start from silence.
    pub(crate) fn settle(&mut self) {
        for b in &mut self.buses {
            b.gains().for_each(|g| g.now = g.target);
            for e in &mut b.effects {
                e.now = e.target;
            }
        }
    }

    /// Mixes all tracks into master, and runs its effects. Tracks do not depend on each other until
    /// they are added up, which always happens in the same order. So the result is exactly the same
    /// however many threads help.
    pub(crate) fn mix(&mut self, frames: usize, rate: f64, tap: &mut Tap, pace: Pace, helpers: &mut Helpers) {
        let step = (STEP as f64 / self.speed) as f32;
        let work = Work { frames, rate, step, pace };
        {
            let Self { buses, channels, .. } = self;
            let (list, channels) = (Each::new(buses), Each::new(channels));
            // SAFETY: every bus is one part, and every channel plays on one bus.
            helpers.run(list.len(), &|i| unsafe { list.at(i).enter(&channels, &work) });
        }
        // Compressors follow tracks as they are before any effect changes them.
        for (bus, copy) in &mut self.keys {
            copy[..frames].copy_from_slice(&self.buses[*bus].buffer[..frames]);
        }
        for shared in [false, true] {
            let (keys, watch) = (&self.keys, tap.watch);
            {
                let watched = |b: &Bus| b.effects.iter().any(|e| watch.is_some_and(|w| w.effect == e.id));
                let watched = self.buses.iter().position(watched);
                let (list, tap) = (Each::new(&mut self.buses), Each::new(std::slice::from_mut(tap)));
                helpers.run(list.len(), &|i| {
                    // SAFETY: every bus is one part, and only one of them is watched.
                    let (b, tap) = unsafe { (list.at(i), (watched == Some(i)).then(|| tap.at(0))) };
                    if i != 0 && b.shared == shared {
                        b.run_effects(keys, tap, &work);
                        b.leave(&work);
                    }
                });
            }
            for bus in 1..self.buses.len() {
                if self.buses[bus].shared == shared {
                    self.add(bus, frames);
                }
            }
        }
        self.buses[0].run_effects(&self.keys, Some(tap), &work);
    }

    /// Adds a finished track to master and to the shared tracks it feeds.
    fn add(&mut self, bus: usize, frames: usize) {
        // Taking a list out leaves an empty one behind, which allocates nothing.
        let (out, sent) = (std::mem::take(&mut self.buses[bus].out), std::mem::take(&mut self.buses[bus].sent));
        let sends = std::mem::take(&mut self.buses[bus].sends);
        let direct = self.buses[bus].direct;
        for (i, (x, m)) in out[..frames].iter().zip(&mut self.buses[0].buffer).enumerate() {
            let d = direct.at(i as f32 / frames as f32);
            m[0] += x[0] * d[0];
            m[1] += x[1] * d[1];
        }
        for s in sends.iter().filter(|s| s.gain.now[0].max(s.gain.next[0]) > 1e-6) {
            for (i, (x, o)) in sent[..frames].iter().zip(&mut self.buses[s.to].buffer).enumerate() {
                let g = s.gain.at(i as f32 / frames as f32);
                o[0] += x[0] * g[0];
                o[1] += x[1] * g[1];
            }
        }
        let b = &mut self.buses[bus];
        (b.out, b.sent, b.sends) = (out, sent, sends);
        b.gains().for_each(|g| g.now = g.next);
    }

    /// Whether sound may go on after the last note.
    pub(crate) fn rings_on(&self) -> bool {
        self.channels.iter().any(|c| c.plugin.is_some()) || self.buses.iter().any(|b| b.effects.iter().any(|e| e.on))
    }

    /// Continues gain glides from the plan being replaced. While playing at `tick`, clips that
    /// appear under the playhead fade in, and those left in `old` with a level are to fade out.
    pub(crate) fn inherit(&mut self, old: &mut Plan, tick: Option<f64>) {
        if let Some(tick) = tick {
            for c in self.clips.iter_mut().filter(|c| c.covers(tick)) {
                c.level = 0.0;
                if let Some(o) = old.clips.iter_mut().find(|o| o.sounds_like(c)) {
                    c.level = std::mem::take(&mut o.level);
                    o.target = 0.0;
                }
            }
        }
        self.after.inherit(&mut old.after);
        for (i, c) in self.channels.iter_mut().enumerate() {
            // Something new does not know yet where they are.
            if let Some(o) = old.channels.iter().find(|o| (o.id, o.plugin.is_some(), o.external.is_some()) == (c.id, c.plugin.is_some(), c.external.is_some())) {
                c.turned = o.turned;
                // Until automation runs next, for those that it still moves.
                for a in &self.automation {
                    match a.control {
                        Control::Bend(at) if at == i => c.wheels.0 = o.wheels.0,
                        Control::Wheel(at) if at == i => c.wheels.1 = o.wheels.1,
                        _ => {}
                    }
                }
            }
        }
        // Echoes and tails carry on through an edit. Swapping leaves the unused state to be freed with `old`.
        for e in self.buses.iter_mut().flat_map(|b| &mut b.effects) {
            if let Some(o) = old.buses.iter_mut().flat_map(|b| &mut b.effects).find(|o| (o.id, o.kind) == (e.id, e.kind)) {
                std::mem::swap(&mut e.unit, &mut o.unit);
                (e.now, e.level) = (o.now, o.level);
                e.dry.inherit(&mut o.dry);
                e.key_line.inherit(&mut o.key_line);
            }
        }
        for b in &mut self.buses {
            if let Some(o) = old.buses.iter_mut().find(|o| o.id == b.id) {
                b.input.inherit(&mut o.input);
                b.output.inherit(&mut o.output);
                b.sending.inherit(&mut o.sending);
                b.gain.now = o.gain.now;
                b.direct.now = o.direct.now;
                for s in &mut b.sends {
                    s.gain.now = o.sends.iter().find(|o| o.id == s.id).map_or([0.0; 2], |o| o.gain.now);
                }
            }
        }
        for c in &mut self.channels {
            if let Some(o) = old.channels.iter_mut().find(|o| o.id == c.id) {
                c.gain.now = o.gain.now;
                c.line.inherit(&mut o.line);
                if c.turns.len() == o.turns.len() {
                    std::mem::swap(&mut c.turns, &mut o.turns);
                }
            }
        }
    }
}

fn plan_effect(project: &Project, e: &Effect, keys: &mut Vec<(usize, Vec<Frame>)>) -> PlanEffect {
    let mut target = [0.0; MAX_PARAMS];
    for (t, p) in target.iter_mut().zip(e.kind.params()) {
        *t = e.get(p);
    }
    let followed = e.key.filter(|_| e.kind == EffectKind::Compressor);
    let key = followed.and_then(|id| project.mixer.tracks.iter().position(|t| t.id == id)).map(|i| {
        keys.iter().position(|k| k.0 == i + 1).unwrap_or_else(|| {
            keys.push((i + 1, vec![[0.0; 2]; BLOCK]));
            keys.len() - 1
        })
    });
    let level = if e.on { 1.0 } else { 0.0 };
    PlanEffect { id: e.id, kind: e.kind, unit: EffectUnit::new(e.kind), now: target, target, level, on: e.on, key, key_line: Delay::default(), plugin: None, dry: Delay::default(), arrives: 0 }
}

/// Ticks may be this far apart and still count as the same.
const SAME: f64 = 1e-6;

fn audio_clips(project: &Project, channels: &[PlanChannel], lane_on: impl Fn(&model::Clip) -> bool) -> Vec<PlanClip> {
    let mut clips = vec![];
    for c in &project.song.clips {
        let Content::Audio(a) = &c.content else { continue };
        let Some(channel) = channels.iter().position(|p| p.id == a.channel) else { continue };
        let Some(sample) = channels[channel].sample.clone().filter(|s| !s.frames.is_empty()) else { continue };
        let (rate, frames) = (sample.rate as f64, sample.frames.len() as f64);
        let step = match a.fit {
            Some(ticks) => frames / ticks as f64,
            None => a.rate(project.tempo) * rate,
        };
        let level = if lane_on(c) { 1.0 } else { 0.0 };
        let pieces = a.pieces(c.start, c.length, project.tempo);
        for (i, p) in pieces.iter().enumerate() {
            clips.push(PlanClip {
                id: c.id, channel, sample: sample.clone(), start: p.start, end: p.end, from: p.from * rate, step,
                looped: a.fit.is_some(), joined: [false; 2], handover: i + 1 < pieces.len(), level, target: level,
            });
        }
    }
    clips.sort_by(|a, b| a.start.total_cmp(&b.start));
    for i in 0..clips.len() {
        let c = &clips[i];
        let follows = |n: &PlanClip| {
            n.start == c.end && Arc::ptr_eq(&n.sample, &c.sample) && n.step == c.step && n.target == c.target
                && (n.frame_at(n.start) - c.frame_at(c.end)).abs() < 0.5
        };
        if let Some(n) = (i + 1..clips.len()).find(|&n| !clips[n].joined[0] && follows(&clips[n])) {
            clips[i].joined[1] = true;
            clips[n].joined[0] = true;
        }
    }
    // Different audio that follows at once on the same track fades in as this fades out. One that
    // starts with its sample keeps its attack instead, and there must be sound left to fade.
    for i in 0..clips.len() {
        let c = &clips[i];
        let left = c.sample.frames.len() as f64 - c.frame_at(c.end);
        let follows = |n: &PlanClip| {
            (n.start - c.end).abs() < SAME && n.from > 0.0 && !n.joined[0] && n.target == c.target
                && channels[n.channel].bus == channels[c.channel].bus
        };
        if !c.looped && !c.joined[1] && left > c.sample.rate as f64 * 0.01 && clips[i + 1..].iter().any(follows) {
            clips[i].handover = true;
        }
    }
    clips
}

fn automation(project: &Project, channels: &[PlanChannel], buses: &[Bus], lane_on: impl Fn(&model::Clip) -> bool) -> Vec<Automated> {
    let mut out: Vec<Automated> = vec![];
    for c in project.song.clips.iter().filter(|c| lane_on(c)) {
        let Content::Automation(a) = &c.content else { continue };
        let bus = |id: Id| buses.iter().position(|b| b.id == id);
        let control = match &a.target {
            Target::Master => Some(Control::Volume(0)),
            Target::TrackGain { track } => bus(*track).map(Control::Volume),
            Target::TrackPan { track } => bus(*track).map(Control::Pan),
            Target::TrackSend { track, to } => bus(*track).and_then(|b| Some(Control::Send(b, buses[b].sends.iter().position(|s| s.id == *to)?))),
            Target::Bend { channel } => channels.iter().position(|c| c.id == *channel).map(Control::Bend),
            Target::Wheel { channel } => channels.iter().position(|c| c.id == *channel).map(Control::Wheel),
            Target::Synth { channel, setting } => channels.iter().position(|c| c.id == *channel).map(|i| Control::Synth(i, *setting)),
            Target::Effect { effect, name, .. } => buses.iter().enumerate().find_map(|(bus, b)| {
                let i = b.effects.iter().position(|e| e.id == *effect)?;
                Some(Control::Effect(bus, i, b.effects[i].kind.params().iter().position(|p| p.name == name)?))
            }),
            Target::Plugin { owner, .. } => {
                let effect = || buses.iter().enumerate().find_map(|(bus, b)| Some(Owner::Effect(bus, b.effects.iter().position(|e| e.id == *owner)?)));
                channels.iter().position(|c| c.id == *owner).map(Owner::Channel).or_else(effect).map(|o| Control::Plugin(o, NOWHERE))
            }
        };
        let (Some(control), Some(base)) = (control, project.control(&a.target)) else { continue };
        let clip = (c.start as f64, c.length as f64, a.clone());
        match out.iter_mut().find(|o| o.target == a.target) {
            Some(o) => o.clips.push(clip),
            None => out.push(Automated { target: a.target.clone(), control, base, clips: vec![clip], late: 0 }),
        }
    }
    for a in &mut out {
        a.clips.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    out
}
