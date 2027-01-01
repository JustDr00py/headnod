//! Controls that are moved while the song is being recorded.

use model::{Automation, Command, EffectKind, Id, MAX_SONG, Moves, PPQ, Point, Project, STEP, SynthSetting, Target};

/// Ticks without a change after which a control counts as having rested.
const REST: f64 = PPQ as f64 / 8.0;
/// Ticks that a control takes to leave where it rested.
const LEAVE: f64 = 20.0;
/// How far recorded points may be from what was played, from 0 to 1.
const CLOSE: f32 = 0.004;
/// More points than this are never needed, and a project holds 10,000 for each clip.
const MOST: usize = 5_000;

/// Points that are thinned out together.
const SECTION: usize = 256;

/// One control, during one pass over the song.
struct Move {
    target: Target,
    /// Where it was.
    before: f32,
    path: Vec<(f64, f32)>,
}

/// What has been moved since recording started, or since the song jumped somewhere else.
#[derive(Default)]
pub struct Performance {
    moves: Vec<Move>,
}

impl Performance {
    pub fn is_empty(&self) -> bool {
        self.moves.is_empty()
    }

    pub fn position(&self, target: &Target) -> Option<f32> {
        self.moves.iter().find(|m| m.target.is(target)).and_then(|m| m.path.last()).map(|p| p.1)
    }

    /// Notes that a control is moved. Returns whether it is the first time.
    pub fn add(&mut self, target: Target, before: f32, tick: f64, position: f32) -> bool {
        let position = position.clamp(0.0, 1.0);
        match self.moves.iter_mut().find(|m| m.target.is(&target)) {
            Some(m) => {
                m.path.push((tick, position));
                false
            }
            None => {
                self.moves.push(Move { target, before, path: vec![(tick, position)] });
                true
            }
        }
    }

    /// The project with its controls where they are now.
    pub fn show(&self, p: &mut Project) {
        for m in &self.moves {
            if let Some((_, position)) = m.path.last() {
                // Wheels have no setting, and something else may be gone by now.
                let _ = p.apply(&Command::TurnControl { target: m.target.clone(), position: *position });
            }
        }
    }

    /// The same for playing it, where earlier automation must not move them.
    pub fn play(&self, p: &mut Project) {
        self.show(p);
        for m in &self.moves {
            let wheel = matches!(m.target, Target::Bend { .. } | Target::Wheel { .. });
            // The wheels of the keyboard are heard already.
            let still = if wheel { p.control_position(&m.target) } else { self.position(&m.target) };
            for a in p.song.clips.iter_mut().filter_map(|c| c.content.automation_mut()).filter(|a| a.target.is(&m.target)) {
                a.points = still.iter().map(|value| Point { tick: 0, value: *value }).collect();
            }
        }
    }

    /// The edit that keeps all of this.
    pub fn keep(self, p: &Project) -> Option<Command> {
        let moves: Vec<_> = self.moves.into_iter().filter(|m| p.control(&m.target).is_some()).filter_map(Move::finish).collect();
        (!moves.is_empty()).then_some(Command::AddMoves { moves })
    }
}

impl Move {
    fn finish(self) -> Option<Moves> {
        let (first, last) = (self.path.first()?.0.max(0.0), self.path.last()?.0.max(0.0));
        let start = first as u32 / STEP * STEP;
        let end = (last as u32 + 1).div_ceil(STEP) * STEP;
        if end > MAX_SONG {
            return None;
        }
        let mut path: Vec<(u32, f32)> = vec![(0, self.before)];
        let mut before = (start as f64, self.before);
        for (tick, value) in self.path {
            if tick - before.0 > if path.len() == 1 { LEAVE } else { REST } {
                path.push(((tick - LEAVE) as u32 - start, before.1));
            }
            let at = (tick.max(before.0) as u32) - start;
            match path.last_mut() {
                Some(p) if p.0 >= at => p.1 = value,
                _ => path.push((at, value)),
            }
            before = (tick.max(before.0), value);
        }
        let mut close = CLOSE;
        let mut points = thin(&path, close);
        while points.len() > MOST {
            close *= 2.0;
            points = thin(&path, close);
        }
        let points = points.into_iter().map(|(tick, value)| Point { tick, value }).collect();
        Some(Moves { start, length: end - start, automation: Automation { target: self.target, points } })
    }
}

/// Leaves out points that are close to the line between others.
fn thin(path: &[(u32, f32)], close: f32) -> Vec<(u32, f32)> {
    let mut keep = vec![false; path.len()];
    // In short sections, because a long and busy path as a whole would take seconds.
    let end = path.len() - 1;
    let mut parts: Vec<_> = (0..=end).step_by(SECTION).map(|a| (a, (a + SECTION).min(end))).collect();
    while let Some((a, b)) = parts.pop() {
        (keep[a], keep[b]) = (true, true);
        let (from, to) = (path[a], path[b]);
        let off = |i: &usize| {
            let t = (path[*i].0 - from.0) as f32 / (to.0 - from.0).max(1) as f32;
            (path[*i].1 - from.1 - (to.1 - from.1) * t).abs()
        };
        if let Some(far) = (a + 1..b).max_by(|x, y| off(x).total_cmp(&off(y))).filter(|i| off(i) > close) {
            parts.extend([(a, far), (far, b)]);
        }
    }
    path.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// The controls that an edit moves, and where to. `setting` describes one of a plugin's.
pub fn moved(command: &Command, p: &Project, setting: impl Fn(Id, u32) -> Option<Target>) -> Vec<(Target, f32)> {
    let at = |target: Target, value: f32| {
        let position = target.to_position(value);
        vec![(target, position)]
    };
    let effect = |effect: Id, name: &str, value: f32| {
        let kind: Option<EffectKind> = p.effect(effect).map(|e| e.kind);
        // Switches and choices are not for automation.
        match kind.filter(|k| k.param(name).is_some_and(|p| p.options.is_empty())) {
            Some(kind) => at(Target::Effect { effect, kind, name: name.into() }, value),
            None => vec![],
        }
    };
    match command {
        Command::TurnControl { target, position } => vec![(target.clone(), *position)],
        Command::SetMasterGain { gain } => at(Target::Master, *gain),
        Command::SetTrackGain { track, gain } => at(Target::TrackGain { track: *track }, *gain),
        Command::SetTrackPan { track, pan } => at(Target::TrackPan { track: *track }, *pan),
        Command::SetSend { track, to, amount } => at(Target::TrackSend { track: *track, to: *to }, *amount),
        Command::SetEffect { effect: id, name, value } => effect(*id, name, *value),
        Command::SetEffectValues { effect: id, values } => {
            let all: Vec<_> = values.iter().map(|(name, value)| effect(*id, name, *value)).collect();
            // One of them that cannot be recorded makes this an ordinary edit.
            if all.iter().any(Vec::is_empty) { vec![] } else { all.concat() }
        }
        Command::SetPluginValue { owner, setting: id, value } => setting(*owner, *id).map_or(vec![], |t| at(t, *value as f32)),
        Command::SetSynth { channel, synth } => match p.channel(*channel).and_then(|c| c.synth) {
            Some(old) if old.wave == synth.wave => {
                let changed = SynthSetting::ALL.into_iter().filter(|s| old.get(*s) != synth.get(*s));
                changed.flat_map(|setting| at(Target::Synth { channel: *channel, setting }, synth.get(setting))).collect()
            }
            _ => vec![],
        },
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(path: impl IntoIterator<Item = (f64, f32)>, before: f32) -> Moves {
        let mut p = Performance::default();
        for (tick, value) in path {
            p.add(Target::Master, before, tick, value);
        }
        let Some(Command::AddMoves { mut moves }) = p.keep(&Project::default()) else { panic!("nothing was recorded") };
        moves.remove(0)
    }

    #[test]
    fn a_turn_becomes_a_few_points() {
        // Up in a straight line, a rest, and back down at once.
        let up = (0..200).map(|i| (1000.0 + i as f64 * 10.0, i as f32 / 200.0));
        let m = recorded(up.chain([(8000.0, 0.1)]), 0.5);
        assert_eq!((m.start, m.length), (960, 8160 - 960));
        let at = |tick: f64| m.automation.value_at(tick - m.start as f64);
        assert!(m.automation.points.len() <= 8, "{:?}", m.automation.points);
        for (tick, value) in [(960.0, 0.5), (975.0, 0.5), (1500.0, 0.25), (2900.0, 0.95), (5000.0, 0.995), (7900.0, 0.995), (8000.0, 0.1)] {
            assert!((at(tick) - value).abs() < 0.01, "{tick}: {} instead of {value}", at(tick));
        }
    }

    #[test]
    fn a_long_and_busy_one_still_fits() {
        let start = std::time::Instant::now();
        let m = recorded((0..60_000).map(|i| (i as f64 * 20.0, if i % 2 == 0 { 0.0 } else { 1.0 })), 0.0);
        assert!(m.automation.points.len() <= MOST);
        assert!(start.elapsed().as_secs() < 2, "it took {:?}", start.elapsed());
        let mut p = Project::default();
        p.apply(&Command::AddMoves { moves: vec![m, recorded([(3.0, 0.5), (3.0, 0.6), (2.0, 0.7)], 0.0)] }).unwrap();
    }
}
