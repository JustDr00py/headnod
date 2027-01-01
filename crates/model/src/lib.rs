//! Project data and the commands that edit it. No audio or UI code lives here.
mod command;
mod effect;
mod history;
mod project;
mod record;
mod song;
mod synth;

pub use command::{CHANNEL_GAIN, Command, EditError, Stretched};
pub use effect::{EQ_BAND, EQ_BANDS, Effect, EffectKind, MAX_PARAMS, Param, Plugin};
pub use history::History;
pub use project::*;
pub use record::{recorded_length, recorded_start, until_heard};
pub use song::{Audio, Automation, BAR, Clip, Content, Lane, MAX_SONG, MAX_TAKES, Moves, Part, Piece, Point, Song, Takes, Target};
pub use synth::{Synth, SynthSetting, Wave};
