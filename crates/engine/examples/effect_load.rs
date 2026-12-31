//! Measures the processor time of each effect on a stereo signal, as a share of one core at 48 kHz.
use dsp::{Context, EffectUnit};
use model::{EffectKind, MAX_PARAMS};
use std::time::Instant;

fn main() {
    const SECONDS: usize = 20;
    for kind in EffectKind::ALL {
        let mut p = [0.0; MAX_PARAMS];
        p.iter_mut().zip(kind.params()).for_each(|(v, d)| *v = d.default);
        let mut unit = EffectUnit::new(kind);
        let mut buffer: Vec<_> = (0..48_000 * SECONDS).map(|i| [(i as f32 * 0.03).sin(); 2]).collect();
        let start = Instant::now();
        for b in buffer.chunks_mut(64) {
            unit.process(b, &p, &Context { rate: 48_000.0, step: 0.166, key: None, listen: None });
        }
        println!("{:<11}{:.2}%", kind.label(), start.elapsed().as_secs_f64() / SECONDS as f64 * 100.0);
    }
}
