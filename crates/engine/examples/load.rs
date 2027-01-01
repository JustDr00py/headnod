//! Measures how much of its time a big song needs, with and without threads that share the work.
use engine::{Plan, Scene, new};
use model::{Command, EffectKind, Note, Project};
use std::time::Instant;

fn main() {
    const BLOCKS: usize = 1500;
    const FRAMES: usize = 128;
    for tracks in [2, 8, 24, 48] {
        let mut p = Project::default();
        for _ in 0..tracks {
            p.apply(&Command::AddSynth { name: "Synth".into(), synth: Default::default() }).unwrap();
            let (channel, track) = p.channels.last().map(|c| (c.id, c.track)).unwrap();
            let notes = (0..4).map(|i| Note { start: 0, length: 3840, pitch: 48 + i * 4, velocity: 0.3, nudge: 0, roll: 1 }).collect();
            p.apply(&Command::SetNotes { pattern: 1, channel, notes }).unwrap();
            for kind in [EffectKind::Eq, EffectKind::Compressor, EffectKind::Reverb, EffectKind::Drive] {
                p.apply(&Command::AddEffect { track, kind }).unwrap();
            }
        }
        print!("{tracks:>3} tracks:");
        for helpers in [0, 1, 3] {
            let (mut control, mut renderer) = new(48_000);
            if helpers > 0 {
                renderer.share_always(helpers);
            }
            control.set_plan(Plan::compile(&p, Scene::Pattern(1), |_: &str| None).unwrap()).unwrap();
            control.play().unwrap();
            let mut out = [[0.0; 2]; FRAMES];
            let start = Instant::now();
            (0..BLOCKS).for_each(|_| renderer.process(&mut out));
            let load = start.elapsed().as_secs_f64() / ((BLOCKS * FRAMES) as f64 / 48_000.0) * 100.0;
            print!("  {} threads {load:.1}%", helpers + 1);
        }
        println!();
    }
}
