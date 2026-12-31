//! Project data and the commands that edit it. No audio or UI code lives here.
mod command;
mod history;
mod project;
mod record;
mod song;
mod synth;

pub use command::{Command, EditError};
pub use history::History;
pub use project::*;
pub use record::{recorded_length, recorded_start};
pub use song::{Audio, Automation, BAR, Clip, Content, Lane, MAX_SONG, Point, Song, Target};
pub use synth::{Synth, SynthSetting, Wave};
