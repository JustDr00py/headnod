//! Real-time playback. `Renderer` runs on the audio thread and never allocates, locks or frees.
pub mod device;
pub mod midi;
mod plan;
pub mod record;
mod renderer;

pub use plan::{Plan, Scene};
pub use renderer::{Controller, Renderer, Status, new, render_offline};
