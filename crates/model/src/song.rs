use crate::command::EditError;
use crate::effect::EffectKind;
use crate::project::{Id, PPQ, Project, SampleRef, STEP};
use crate::synth::SynthSetting;
use serde::{Deserialize, Serialize};

pub const BAR: u32 = PPQ * 4;
/// The latest a clip may end: 1,000 bars.
pub const MAX_SONG: u32 = BAR * 1000;
const MAX_LANES: usize = 64;
const MAX_POINTS: usize = 10_000;
pub const MAX_TAKES: u32 = 1000;
/// Loudest value automation can reach, matching the mixer's faders.
const MAX_GAIN: f32 = 1.5;

/// Clips laid out in time. Lanes only organize clips; any lane can hold any clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub lanes: Vec<Lane>,
    pub clips: Vec<Clip>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lane {
    pub name: String,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub lane: usize,
    pub start: u32,
    pub length: u32,
    #[serde(flatten)]
    pub content: Content,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Content {
    /// Plays a pattern, repeating it if the clip is longer. Clips of one pattern share its notes.
    Pattern(Id),
    Audio(Audio),
    Automation(Automation),
}

/// Plays the sample of a timeline channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Audio {
    pub channel: Id,
    /// Length of the whole sample at its recorded speed.
    pub seconds: f64,
    /// Where in the sample, or in its takes, the clip starts, in seconds of the sample.
    pub offset: f64,
    /// Ticks the whole sample is sped up or slowed down to last, as a sampler does, so pitch
    /// follows. It then repeats to fill the clip. `None` plays once at recorded speed.
    pub fit: Option<u32>,
    /// Present if the sample was recorded in a loop. It then cannot be fitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takes: Option<Takes>,
}

/// Several takes of the same music, one after another in one sample, and which one is heard when.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Takes {
    /// How long each take is. The last may have been cut short.
    pub seconds: f64,
    pub count: u32,
    /// Sorted by start; the first starts at 0. Each lasts until the next.
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// Seconds from the start of the take.
    pub from: f64,
    pub take: u32,
}

/// A stretch of a sample at a place in the song, in ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    /// Where in the sample it starts, in seconds.
    pub from: f64,
}

impl Takes {
    /// Times closer than this count as the same.
    const CLOSE: f64 = 1e-3;

    fn valid(&self, audio: &Audio) -> bool {
        // Comparisons with NaN are false.
        self.seconds > 0.0
            && self.seconds.is_finite()
            && (1..=MAX_TAKES).contains(&self.count)
            && (self.count - 1) as f64 * self.seconds < audio.seconds
            && audio.offset <= self.seconds
            && audio.fit.is_none()
            && self.parts.first().is_some_and(|p| p.from == 0.0)
            && self.parts.windows(2).all(|p| p[0].from < p[1].from)
            && self.parts.iter().all(|p| p.from <= self.seconds && p.take < self.count)
    }

    /// Uses a take between two times, leaving the rest as it was.
    fn put(&mut self, take: u32, from: f64, to: f64) {
        let old = std::mem::take(&mut self.parts);
        let after = old.iter().rev().find(|p| p.from <= to + Self::CLOSE).map(|p| p.take);
        let mut parts: Vec<_> = old.iter().copied().filter(|p| p.from < from - Self::CLOSE).collect();
        parts.push(Part { from: if parts.is_empty() { 0.0 } else { from }, take });
        if let Some(take) = after.filter(|_| to < self.seconds - Self::CLOSE) {
            parts.push(Part { from: to, take });
            parts.extend(old.iter().filter(|p| p.from > to + Self::CLOSE));
        }
        parts.dedup_by_key(|p| p.take);
        self.parts = parts;
    }
}

/// Moves a control over time. Between points the value changes in a straight line, and after the
/// clip the control stays where it was left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    pub target: Target,
    /// Sorted by tick. Ticks count from the start of the clip.
    pub points: Vec<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub tick: u32,
    /// Position of the control, from 0 (lowest) to 1 (highest).
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Target {
    Master,
    TrackGain { track: Id },
    TrackPan { track: Id },
    TrackSend { track: Id, to: Id },
    Synth { channel: Id, setting: SynthSetting },
    Effect { effect: Id, kind: EffectKind, name: String },
    /// The pitch wheel of a sound, from -1 to 1.
    Bend { channel: Id },
    /// Its mod wheel.
    Wheel { channel: Id },
    /// A plugin's setting, with what the plugin says about it, which the project cannot know.
    Plugin { owner: Id, setting: u32, name: String, min: f32, max: f32, default: f32 },
}

impl Audio {
    /// Seconds of the sample that pass per tick.
    pub fn rate(&self, tempo: f64) -> f64 {
        match self.fit {
            Some(ticks) => self.seconds / ticks as f64,
            None => 60.0 / (tempo * PPQ as f64),
        }
    }

    /// The stretches of the sample that a clip plays.
    pub fn pieces(&self, start: u32, length: u32, tempo: f64) -> Vec<Piece> {
        let (start, end) = (start as f64, (start + length) as f64);
        let Some(takes) = &self.takes else { return vec![Piece { start, end, from: self.offset }] };
        let tick = |seconds: f64| start + (seconds - self.offset) / self.rate(tempo);
        let until = takes.parts.iter().skip(1).map(|p| p.from).chain([takes.seconds]);
        takes.parts.iter().zip(until).filter_map(|(p, until)| {
            let from = p.from.max(self.offset);
            let piece = Piece { start: tick(from), end: tick(until), from: p.take as f64 * takes.seconds + from };
            // The end of a take that fills its clip must not miss it by a rounding error.
            let piece = Piece { end: if piece.end > end - 0.5 { end.min(piece.end + 0.5) } else { piece.end }, ..piece };
            (piece.start < piece.end).then_some(piece)
        }).collect()
    }
}

/// What one control did while it was recorded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moves {
    pub start: u32,
    pub length: u32,
    pub automation: Automation,
}

impl Automation {
    pub fn value_at(&self, tick: f64) -> f32 {
        let next = self.points.partition_point(|p| p.tick as f64 <= tick);
        match (next.checked_sub(1).and_then(|i| self.points.get(i)), self.points.get(next)) {
            (Some(a), Some(b)) => {
                let t = (tick - a.tick as f64) / (b.tick - a.tick) as f64;
                a.value + (b.value - a.value) * t as f32
            }
            (Some(p), None) | (None, Some(p)) => p.value,
            (None, None) => 0.0,
        }
    }
}

impl Target {
    /// Lowest value, highest value, and whether equal ratios are equally far apart.
    fn limits(&self) -> (f32, f32, bool) {
        match self {
            Target::Master | Target::TrackGain { .. } => (0.0, MAX_GAIN, false),
            Target::TrackPan { .. } | Target::Bend { .. } => (-1.0, 1.0, false),
            Target::TrackSend { .. } | Target::Wheel { .. } => (0.0, 1.0, false),
            Target::Synth { setting, .. } => setting.limits(),
            Target::Effect { kind, name, .. } => kind.param(name).map_or((0.0, 1.0, false), |p| (p.min, p.max, p.log)),
            Target::Plugin { min, max, .. } => (*min, *max, false),
        }
    }
    /// Converts a control position from 0 to 1 into the control's own unit.
    pub fn from_position(&self, x: f32) -> f32 {
        let (min, max, log) = self.limits();
        let v = if log { min * (max / min).powf(x) } else { min + x * (max - min) };
        v.clamp(min, max)
    }
    pub fn to_position(&self, value: f32) -> f32 {
        let (min, max, log) = self.limits();
        let x = if log { (value / min).ln() / (max / min).ln() } else { (value - min) / (max - min) };
        x.clamp(0.0, 1.0)
    }
}

impl Target {
    /// Whether both are the same control, whatever a plugin says about it now.
    pub fn is(&self, other: &Target) -> bool {
        match (self, other) {
            (Target::Plugin { owner: a, setting: x, .. }, Target::Plugin { owner: b, setting: y, .. }) => (a, x) == (b, y),
            _ => self == other,
        }
    }
}

impl Content {
    pub fn automation_mut(&mut self) -> Option<&mut Automation> {
        match self {
            Content::Automation(a) => Some(a),
            _ => None,
        }
    }
}

impl Lane {
    fn numbered(n: usize) -> Self {
        Self { name: format!("Lane {n}"), muted: false }
    }
}

impl Default for Song {
    fn default() -> Self {
        Self { lanes: (1..=6).map(Lane::numbered).collect(), clips: vec![] }
    }
}

impl Song {
    /// The end of the last clip, rounded up to a whole bar.
    pub fn length(&self) -> u32 {
        self.clips.iter().map(|c| c.start + c.length).max().unwrap_or(0).div_ceil(BAR).max(1) * BAR
    }

    /// The first lane with room, or one past the end if all are taken.
    fn free_lane(&self, start: u32, length: u32) -> usize {
        let end = start.saturating_add(length);
        let taken = |lane| self.clips.iter().any(|c| c.lane == lane && c.start < end && start < c.start + c.length);
        (0..self.lanes.len()).find(|&i| !taken(i)).unwrap_or(self.lanes.len())
    }

    pub(crate) fn add_lane(&mut self) -> Result<(), EditError> {
        if self.lanes.len() >= MAX_LANES {
            return Err(EditError::Range("number of lanes"));
        }
        self.lanes.push(Lane::numbered(self.lanes.len() + 1));
        Ok(())
    }
}

impl Project {
    /// The current value of a control, or `None` if it does not exist.
    pub fn control(&self, target: &Target) -> Option<f32> {
        let track = |id: &Id| self.track(*id);
        match target {
            Target::Master => Some(self.mixer.master_gain),
            Target::TrackGain { track: id } => track(id).map(|t| t.gain),
            Target::TrackPan { track: id } => track(id).map(|t| t.pan),
            Target::TrackSend { track: id, to } => {
                track(to).filter(|t| t.shared)?;
                track(id).filter(|t| !t.shared).map(|t| t.sends.get(to).copied().unwrap_or(0.0))
            }
            Target::Bend { channel } | Target::Wheel { channel } => self.channel(*channel).filter(|c| !c.timeline).map(|_| 0.0),
            Target::Synth { channel, setting } => Some(self.channel(*channel)?.synth?.get(*setting)),
            Target::Effect { effect, kind, name } => {
                let e = self.effect(*effect).filter(|e| e.kind == *kind)?;
                Some(e.get(kind.param(name)?))
            }
            Target::Plugin { owner, setting, min, max, default, .. } => {
                let sensible = min.is_finite() && max.is_finite() && min < max && (min..=max).contains(&default);
                let p = self.plugin(*owner).filter(|_| sensible)?;
                Some(p.values.get(setting).map_or(*default, |v| *v as f32).clamp(*min, *max))
            }
        }
    }

    /// Where a control is, from 0 to 1.
    pub fn control_position(&self, target: &Target) -> Option<f32> {
        self.control(target).map(|v| target.to_position(v))
    }

    /// Where a control is while the song plays, from 0 to 1.
    pub fn position_at(&self, target: &Target, tick: f64) -> Option<f32> {
        let heard = |c: &&Clip| c.start as f64 <= tick && self.song.lanes.get(c.lane).is_some_and(|l| !l.muted);
        let clips = self.song.clips.iter().filter(heard).filter_map(|c| match &c.content {
            Content::Automation(a) if a.target.is(target) => Some((c, a)),
            _ => None,
        });
        match clips.max_by_key(|(c, _)| c.start) {
            Some((c, a)) => Some(a.value_at((tick - c.start as f64).min(c.length as f64))),
            None => self.control_position(target),
        }
    }

    /// Adds recorded movements, in place of what moved the control there before.
    pub(crate) fn put_moves(&mut self, m: &Moves) -> Result<(), EditError> {
        let (start, end) = (m.start, m.start.saturating_add(m.length));
        let content = Content::Automation(m.automation.clone());
        if !self.span_fits(m.start, m.length) || !self.content_fits(&content) {
            return Err(EditError::Range("movements"));
        }
        let mut lane = None;
        let mut clips = vec![];
        for c in std::mem::take(&mut self.song.clips) {
            let (from, to) = (c.start, c.start + c.length);
            let a = match &c.content {
                Content::Automation(a) if a.target.is(&m.automation.target) && from < end && start < to && !self.song.lanes[c.lane].muted => a.clone(),
                _ => {
                    clips.push(c);
                    continue;
                }
            };
            lane = lane.or(Some(c.lane));
            // Leave no slivers.
            if start >= from + STEP {
                let length = start - from;
                let mut points: Vec<_> = a.points.iter().copied().filter(|p| p.tick < length).collect();
                points.push(Point { tick: length, value: a.value_at(length as f64) });
                clips.push(Clip { length, content: Content::Automation(Automation { points, ..a.clone() }), ..c.clone() });
            }
            if to >= end + STEP {
                let skip = end - from;
                let mut points = vec![Point { tick: 0, value: a.value_at(skip as f64) }];
                points.extend(a.points.iter().filter(|p| p.tick > skip).map(|p| Point { tick: p.tick - skip, ..*p }));
                clips.push(Clip { id: self.next_id, start: end, length: to - end, content: Content::Automation(Automation { points, ..a }), ..c });
                self.next_id += 1;
            }
        }
        self.song.clips = clips;
        let free = |i: &usize| !self.song.lanes[*i].muted && !self.song.clips.iter().any(|c| c.lane == *i && c.start < end && start < c.start + c.length);
        let lane = lane.filter(free).or_else(|| (0..self.song.lanes.len()).find(free));
        if lane.is_none() {
            self.song.add_lane()?;
        }
        self.place(Some(lane.unwrap_or(self.song.lanes.len() - 1)), start, m.length, content)
    }

    pub(crate) fn clip_fits(&self, c: &Clip) -> bool {
        c.lane < self.song.lanes.len() && self.span_fits(c.start, c.length) && self.content_fits(&c.content)
    }

    fn span_fits(&self, start: u32, length: u32) -> bool {
        length >= STEP && start.checked_add(length).is_some_and(|end| end <= MAX_SONG)
    }

    fn content_fits(&self, content: &Content) -> bool {
        match content {
            Content::Pattern(id) => self.pattern(*id).is_some(),
            // Comparisons with NaN are false, so it can never reach the audio engine.
            Content::Audio(a) => {
                self.channel(a.channel).is_some_and(|c| c.timeline)
                    && a.seconds > 0.0
                    && a.seconds.is_finite()
                    && (0.0..=a.seconds).contains(&a.offset)
                    && a.fit.is_none_or(|t| (STEP..=MAX_SONG).contains(&t))
                    && a.takes.as_ref().is_none_or(|t| t.valid(a))
            }
            Content::Automation(a) => {
                self.control(&a.target).is_some()
                    && (1..=MAX_POINTS).contains(&a.points.len())
                    && a.points.iter().all(|p| (0.0..=1.0).contains(&p.value) && p.tick <= MAX_SONG)
                    && a.points.windows(2).all(|p| p[0].tick < p[1].tick)
            }
        }
    }

    /// Adds a clip. If `lane` is `None` it goes on the first lane with room, or on a new one.
    pub(crate) fn place(&mut self, lane: Option<usize>, start: u32, length: u32, content: Content) -> Result<(), EditError> {
        if !self.span_fits(start, length) || !self.content_fits(&content) || lane.is_some_and(|l| l >= self.song.lanes.len()) {
            return Err(EditError::Range("clip"));
        }
        let lane = lane.unwrap_or_else(|| self.song.free_lane(start, length));
        if lane == self.song.lanes.len() {
            self.song.add_lane()?;
        }
        self.song.clips.push(Clip { id: self.next_id, lane, start, length, content });
        self.next_id += 1;
        Ok(())
    }

    /// The timeline channel that plays a sample, made if this is its first clip.
    pub(crate) fn timeline_channel(&mut self, name: &str, sample: &SampleRef, track: Option<Id>) -> Id {
        let same = |c: &&crate::Channel| c.timeline && c.sample.as_ref().is_some_and(|s| s.hash == sample.hash && s.made == sample.made);
        if let Some(c) = self.channels.iter().find(same) {
            return c.id;
        }
        let id = self.add_channel(name, Some(sample.clone()), None);
        if let Some(c) = self.channels.iter_mut().find(|c| c.id == id) {
            c.timeline = true;
            if let Some(shared) = track.filter(|t| self.mixer.tracks.iter().any(|m| m.id == *t && !m.shared)) {
                // Its own track is not needed.
                let own = c.track.replace(shared);
                self.mixer.tracks.retain(|t| Some(t.id) != own);
            }
        }
        id
    }

    /// Splits an audio clip in two at a tick of the song, without changing how it sounds.
    pub(crate) fn split(&mut self, id: Id, at: u32) -> Result<(), EditError> {
        let first = self.song.clips.iter().find(|c| c.id == id).ok_or(EditError::Missing("clip", id))?;
        let Content::Audio(audio) = first.content.clone() else { return Err(EditError::NotAudio) };
        let (lane, start, end) = (first.lane, first.start, first.start + first.length);
        if at < start + STEP || at.saturating_add(STEP) > end {
            return Err(EditError::Range("split"));
        }
        let played = audio.offset + (at - start) as f64 * audio.rate(self.tempo);
        let offset = if audio.fit.is_some() { played % audio.seconds } else { played.min(audio.takes.as_ref().map_or(audio.seconds, |t| t.seconds)) };
        self.place(Some(lane), at, end - at, Content::Audio(Audio { offset, ..audio }))?;
        if let Some(c) = self.song.clips.iter_mut().find(|c| c.id == id) {
            c.length = at - start;
        }
        Ok(())
    }

    /// Takes a stretch out of an audio clip, leaving what is before and after it. Returns what was there.
    pub fn cut_out(&mut self, id: Id, from: u32, to: u32) -> Result<Clip, EditError> {
        let c = self.song.clips.iter().find(|c| c.id == id).ok_or(EditError::Missing("clip", id))?;
        let (start, end) = (c.start, c.start + c.length);
        if from < start || to > end || to < from.saturating_add(STEP) {
            return Err(EditError::Range("part"));
        }
        if to < end {
            self.split(id, to)?;
        }
        if from > start {
            // The later half becomes the newest clip.
            self.split(id, from)?;
            return self.song.clips.pop().ok_or(EditError::Range("part"));
        }
        let at = self.song.clips.iter().position(|c| c.id == id).ok_or(EditError::Missing("clip", id))?;
        Ok(self.song.clips.remove(at))
    }

    /// Uses one take of a loop recording between two ticks of the song.
    pub(crate) fn use_take(&mut self, id: Id, take: u32, from: u32, to: u32) -> Result<(), EditError> {
        let tempo = self.tempo;
        let c = self.song.clips.iter_mut().find(|c| c.id == id).ok_or(EditError::Missing("clip", id))?;
        let (from, to) = (from.max(c.start), to.min(c.start + c.length));
        let start = c.start;
        let Content::Audio(audio) = &mut c.content else { return Err(EditError::NotAudio) };
        let (offset, rate) = (audio.offset, audio.rate(tempo));
        let time = |tick: u32| offset + (tick - start) as f64 * rate;
        let takes = audio.takes.as_mut().ok_or(EditError::Range("take"))?;
        if take >= takes.count || from >= to || time(from) >= takes.seconds {
            return Err(EditError::Range("take"));
        }
        takes.put(take, time(from), time(to).min(takes.seconds));
        Ok(())
    }

    /// Drops clips whose pattern, sound or control is gone, and timeline sounds with no clips left.
    pub(crate) fn prune(&mut self) {
        self.drop_broken_clips();
        let used = |id: Id| self.song.clips.iter().any(|c| matches!(&c.content, Content::Audio(a) if a.channel == id));
        let unused: Vec<Id> = self.channels.iter().filter(|c| c.timeline && !used(c.id)).map(|c| c.id).collect();
        for id in unused {
            self.remove_channel(id);
        }
        let ids = |shared| -> Vec<Id> { self.mixer.tracks.iter().filter(|t| t.shared == shared).map(|t| t.id).collect() };
        let (tracks, shared) = (ids(false), ids(true));
        for t in &mut self.mixer.tracks {
            t.sends.retain(|to, _| shared.contains(to));
        }
        for e in self.chains_mut().flatten() {
            e.key = e.key.filter(|k| tracks.contains(k));
        }
        // Removing a sound removes its mixer track, which may have been automated.
        self.drop_broken_clips();
        let mut knobs = std::mem::take(&mut self.knobs);
        knobs.retain(|l| self.control(&l.target).is_some());
        self.knobs = knobs;
    }

    fn drop_broken_clips(&mut self) {
        let mut clips = std::mem::take(&mut self.song.clips);
        clips.retain(|c| self.content_fits(&c.content));
        self.song.clips = clips;
    }
}
