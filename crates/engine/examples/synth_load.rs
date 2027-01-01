//! Times 32 held synth notes, to show how much of one core they need.
use model::{Command::*, *};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut p = Project::default();
    p.apply(&AddSynth { name: "Load".into(), synth: Synth { sustain: 1.0, noise: 0.1, ..Synth::default() } })?;
    let notes = (0..32).map(|i| Note { start: 0, length: 3840, pitch: 36 + i, velocity: 0.1, nudge: 0, roll: 1 }).collect();
    p.apply(&SetNotes { pattern: 1, channel: p.channels[0].id, notes })?;
    let plan = engine::Plan::compile(&p, engine::Scene::Pattern(1), |_: &str| None).ok_or("no pattern")?;
    let begin = std::time::Instant::now();
    let seconds = engine::render_offline(plan, 48_000, 8).len() as f64 / 48_000.0;
    println!("32 notes use {:.1}% of one core", begin.elapsed().as_secs_f64() / seconds * 100.0);
    Ok(())
}
