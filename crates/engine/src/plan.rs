use crate::renderer::Source;
use dsp::{Frame, Sample, pan_gains};
use model::{Clip, Id, PPQ, Project, ROOT_PITCH, STEP, Synth};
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
        // Every scene is a list of clips; playing a pattern is a song with one clip.
        let (clips, length) = match scene {
            Scene::Pattern(id) => {
                let length = project.pattern(id)?.steps * STEP;
                (vec![Clip { id: 0, lane: 0, pattern: id, start: 0, length }], length)
            }
            Scene::Song => {
                let on = |c: &&Clip| project.song.lanes.get(c.lane).is_some_and(|l| !l.muted);
                (project.song.clips.iter().filter(on).copied().collect(), project.song.length())
            }
        };
        let solo = project.mixer.tracks.iter().any(|t| t.solo);
        let bus = |id, gain| Bus { id, gain: Smooth::new(gain), buffer: vec![[0.0; 2]; BLOCK] };

        let mut buses = vec![bus(0, [project.mixer.master_gain; 2])];
        buses.extend(project.mixer.tracks.iter().map(|t| {
            let on = !t.muted && (!solo || t.solo);
            bus(t.id, pan_gains(if on { t.gain } else { 0.0 }, t.pan))
        }));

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
        for clip in clips {
            let Some(pattern) = project.pattern(clip.pattern) else { continue };
            let (repeat, end) = (pattern.steps * STEP, clip.start + clip.length);
            for (channel, c) in channels.iter().enumerate() {
                for n in pattern.notes.get(&c.id).into_iter().flatten().filter(|n| n.start < repeat) {
                    let late = if n.start / STEP % 2 == 1 { project.swing as f64 * STEP as f64 / 2.0 } else { 0.0 };
                    for start in (clip.start + n.start..end).step_by(repeat as usize) {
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
        Some(Self { speed: PPQ as f64 * project.tempo / 60.0, length: length as f64, events, channels, buses })
    }

    /// Continues gain glides from the plan being replaced.
    pub(crate) fn inherit(&mut self, old: &Plan) {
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
