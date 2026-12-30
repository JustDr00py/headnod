//! Connects a `Renderer` to the system's audio output.
use crate::renderer::{Controller, new};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, StreamConfig};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

#[derive(Default)]
pub struct Health {
    pub xruns: AtomicU32,
    pub callbacks: AtomicU64,
    /// Longest callback, as a percentage of the time available for it.
    pub worst_load: AtomicU32,
    pub largest_buffer: AtomicU32,
    pub other_errors: AtomicU32,
}

/// Audio stops when this is dropped.
pub struct Output {
    _stream: cpal::Stream,
    pub rate: u32,
    pub health: Arc<Health>,
}

/// Opens the default output in stereo. `volume` scales the final signal; 0 is a silent test.
pub fn open(buffer: u32, volume: f32) -> Result<(Controller, Output), Box<dyn std::error::Error>> {
    let device = cpal::default_host().default_output_device().ok_or("no audio output device found")?;
    let rate = device.default_output_config()?.sample_rate();
    let config = StreamConfig { channels: 2, sample_rate: rate, buffer_size: BufferSize::Fixed(buffer) };
    let (controller, mut renderer) = new(rate);
    let health = Arc::new(Health::default());
    let (h, errors) = (health.clone(), health.clone());
    let stream = device.build_output_stream(
        config,
        move |data: &mut [f32], _: &_| {
            let begin = Instant::now();
            let (frames, _) = data.as_chunks_mut::<2>();
            renderer.process(frames);
            for x in frames.as_flattened_mut() {
                *x = (*x * volume).clamp(-1.0, 1.0);
            }
            let budget = frames.len() as f64 / rate as f64;
            h.worst_load.fetch_max((begin.elapsed().as_secs_f64() / budget * 100.0) as u32, Relaxed);
            h.largest_buffer.fetch_max(frames.len() as u32, Relaxed);
            h.callbacks.fetch_add(1, Relaxed);
        },
        move |e| {
            let counter = if e.kind() == ErrorKind::Xrun { &errors.xruns } else { &errors.other_errors };
            counter.fetch_add(1, Relaxed);
        },
        None,
    )?;
    stream.play()?;
    Ok((controller, Output { _stream: stream, rate, health }))
}
