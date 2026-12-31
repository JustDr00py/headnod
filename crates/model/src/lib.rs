//! Project data and the commands that edit it. No audio or UI code lives here.
mod command;
mod history;
mod project;
mod record;
mod synth;

pub use command::{Command, EditError};
pub use history::History;
pub use project::*;
pub use record::{recorded_length, recorded_start};
pub use synth::{Synth, Wave};
