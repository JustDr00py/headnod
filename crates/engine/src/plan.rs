use crate::renderer::Source;
use dsp::{Frame, Sample, pan_gains};
use model::{Automation, Content, Id, PPQ, Project, ROOT_PITCH, STEP, Synth, SynthSetting, Target};
use std::sync::Arc;

/// Most frames mixed in one pass; larger device buffers are split.
pub(crate) const BLOCK: usize = 512;

/// Playback speed that makes a sample sound at `pitch`.
pub(crate) fn pitch_ratio(pitch: u8) -> f64 {
    2f64.powf((pitch as f64 - ROOT_PITCH as f64) / 12.0)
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
    pub(crate) events: Vec<Event>,
    pub(crate) channels: Vec<PlanChannel>,
    /// Bus 0 is master; the rest are mixer tracks.
    pub(crate) buses: Vec<Bus>,
    pub(crate) clips: Vec<PlanClip>,
    automation: Vec<Automated>,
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
}

#[derive(Clone, Copy)]
enum Control {
    Volume(usize),
    Pan(usize),
    Synth(usize, SynthSetting),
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
    pub channel: usize,
    pub velocity: f32,
    /// Note length in ticks.
    pub length: f64,
    pub pitch: u8,
}

pub(crate) struct PlanChannel {
    pub id: Id,
    pub sample: Option<Arc<Sample>>,
    pub synth: Option<Synth>,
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
}

impl Bus {
    fn new(id: Id, volume: f32, pan: Option<f32>, on: bool) -> Self {
        let mut b = Self { id, gain: Smooth::new([0.0; 2]), buffer: vec![[0.0; 2]; BLOCK], volume, pan, on };
        b.aim();
        b.gain = Smooth::new(b.gain.target);
        b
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
    pub fn source(&self) -> Option<Source> {
        match self.synth {
            Some(s) => Some(Source::Synth(s)),
            None => self.sample.clone().map(Source::Sample),
        }
    }
}

impl Plan {
    /// `find` looks up decoded audio by content hash. Returns `None` if the pattern does not exist.
    ///
    /// The caller must keep every sample alive while the renderer may use it, or the audio thread
    /// would be the one to free it.
    pub fn compile(project: &Project, scene: Scene, find: impl Fn(&str) -> Option<Arc<Sample>>) -> Option<Self> {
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
        buses.extend(project.mixer.tracks.iter().map(|t| Bus::new(t.id, t.gain, Some(t.pan), !t.muted && (!solo || t.solo))));

        let channels: Vec<_> = project.channels.iter().map(|c| {
            let track = c.track.and_then(|id| project.mixer.tracks.iter().position(|t| t.id == id));
            let on = !c.muted && (!solo || track.is_some());
            PlanChannel {
                id: c.id,
                sample: c.sample.as_ref().and_then(|s| find(&s.hash)),
                synth: c.synth,
                bus: track.map_or(0, |i| i + 1),
                gain: Smooth::new(pan_gains(if on { c.gain } else { 0.0 }, c.pan)),
            }
        }).collect();

        let mut events = vec![];
        for (pattern, clip_start, clip_length) in clips {
            let Some(pattern) = project.pattern(pattern) else { continue };
            let (repeat, end) = (pattern.steps * STEP, clip_start + clip_length);
            for (channel, c) in channels.iter().enumerate() {
                for n in pattern.notes.get(&c.id).into_iter().flatten().filter(|n| n.start < repeat) {
                    let late = if n.start / STEP % 2 == 1 { project.swing as f64 * STEP as f64 / 2.0 } else { 0.0 };
                    for start in (clip_start + n.start..end).step_by(repeat as usize) {
                        // Swing must not push a note past the end of its clip, where it might never play.
                        let tick = (start as f64 + late).min(end as f64 - 1.0);
                        // A pattern on its own may ring over the loop point; a clip ends where it is drawn.
                        let room = if matches!(scene, Scene::Song) { end as f64 - tick } else { f64::INFINITY };
                        let length = (n.length as f64).min(room);
                        events.push(Event { tick, channel, velocity: n.velocity, length, pitch: n.pitch });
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
        Some(Self { speed, length: length as f64, events, channels, buses, clips, automation })
    }

    pub(crate) fn automated(&self) -> bool {
        !self.automation.is_empty()
    }

    /// Moves automated controls to where they belong at a song position, or back to their own
    /// settings when `None`.
    pub(crate) fn automate(&mut self, tick: Option<f64>) {
        for a in &self.automation {
            let v = tick.map_or(a.base, |t| a.value(t));
            match a.control {
                Control::Volume(i) => self.buses[i].volume = v,
                Control::Pan(i) => self.buses[i].pan = Some(v),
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
    }

    /// Skips the glide to the current settings, for a fade that has to start from silence.
    pub(crate) fn settle(&mut self) {
        for b in &mut self.buses {
            b.gain.now = b.gain.target;
        }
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
        for b in &mut self.buses {
            if let Some(o) = old.buses.iter().find(|o| o.id == b.id) {
                b.gain.now = o.gain.now;
            }
        }
        for c in &mut self.channels {
            if let Some(o) = old.channels.iter().find(|o| o.id == c.id) {
                c.gain.now = o.gain.now;
            }
        }
    }
}

fn audio_clips(project: &Project, channels: &[PlanChannel], lane_on: impl Fn(&model::Clip) -> bool) -> Vec<PlanClip> {
    let mut clips: Vec<_> = project.song.clips.iter().filter_map(|c| {
        let Content::Audio(a) = &c.content else { return None };
        let channel = channels.iter().position(|p| p.id == a.channel)?;
        let sample = channels[channel].sample.clone().filter(|s| !s.frames.is_empty())?;
        let (rate, frames) = (sample.rate as f64, sample.frames.len() as f64);
        let step = match a.fit {
            Some(ticks) => frames / ticks as f64,
            None => a.rate(project.tempo) * rate,
        };
        let level = if lane_on(c) { 1.0 } else { 0.0 };
        Some(PlanClip {
            id: c.id, channel, sample, start: c.start as f64, end: (c.start + c.length) as f64, from: a.offset * rate, step,
            looped: a.fit.is_some(), joined: [false; 2], level, target: level,
        })
    }).collect();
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
    clips
}

fn automation(project: &Project, channels: &[PlanChannel], buses: &[Bus], lane_on: impl Fn(&model::Clip) -> bool) -> Vec<Automated> {
    let mut out: Vec<Automated> = vec![];
    for c in project.song.clips.iter().filter(|c| lane_on(c)) {
        let Content::Automation(a) = &c.content else { continue };
        let bus = |id: Id| buses.iter().position(|b| b.id == id);
        let control = match a.target {
            Target::Master => Some(Control::Volume(0)),
            Target::TrackGain { track } => bus(track).map(Control::Volume),
            Target::TrackPan { track } => bus(track).map(Control::Pan),
            Target::Synth { channel, setting } => channels.iter().position(|c| c.id == channel).map(|i| Control::Synth(i, setting)),
        };
        let (Some(control), Some(base)) = (control, project.control(&a.target)) else { continue };
        let clip = (c.start as f64, c.length as f64, a.clone());
        match out.iter_mut().find(|o| o.target == a.target) {
            Some(o) => o.clips.push(clip),
            None => out.push(Automated { target: a.target, control, base, clips: vec![clip] }),
        }
    }
    for a in &mut out {
        a.clips.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    out
}
