//! Real-time playback. `Renderer` runs on the audio thread and never allocates, locks or frees.
mod delay;
pub mod device;
pub mod external;
pub mod midi;
mod monitor;
mod plan;
mod plugin;
mod pool;
pub mod record;
mod renderer;
mod spectrum;

pub use monitor::Monitor;
pub use plugin::{Arrival, Look, Rack, Seen, Trouble, Unit};
pub use plan::{Layers, Plan, Scene, layers};
pub use spectrum::{Spectra, Watch, points};
pub use renderer::{Controller, Renderer, Status, cores, new, render_offline, render_offline_with};
