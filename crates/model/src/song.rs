use crate::project::{Id, PPQ, Project, STEP};
use serde::{Deserialize, Serialize};

pub const BAR: u32 = PPQ * 4;
/// The latest a clip may end: 1,000 bars.
pub const MAX_SONG: u32 = BAR * 1000;
pub const MAX_LANES: usize = 64;

/// Patterns laid out in time. Lanes only organize clips; any lane can hold any pattern.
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

/// Plays a pattern, repeating it if the clip is longer. Clips of one pattern share its notes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub lane: usize,
    pub pattern: Id,
    pub start: u32,
    pub length: u32,
}

impl Lane {
    pub(crate) fn numbered(n: usize) -> Self {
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
}

impl Project {
    pub(crate) fn clip_fits(&self, c: &Clip) -> bool {
        c.lane < self.song.lanes.len()
            && self.pattern(c.pattern).is_some()
            && c.length >= STEP
            && c.start.checked_add(c.length).is_some_and(|end| end <= MAX_SONG)
    }
}
