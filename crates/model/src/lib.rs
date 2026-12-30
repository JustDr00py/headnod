//! Project data and the commands that edit it. No audio or UI code lives here.
mod command;
mod history;
mod project;
mod synth;

pub use command::{Command, EditError};
pub use history::History;
pub use project::*;
pub use synth::{Synth, Wave};
