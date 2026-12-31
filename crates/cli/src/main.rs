use engine::{Plan, Scene, device, render_offline};
use project::Bank;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

const USAGE: &str = "usage:
  cli demo <project-folder>             create a demo beat
  cli render <project-folder> <out.wav> render the song, or the first pattern four times
  cli check-audio [seconds] [buffer] [output] list outputs, and silently test playback
  cli check-recording <input> [seconds] measure how well a recording of the output lines up
  cli check-delay <input> <buffer> [output] play an input back for five seconds";

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut bank = Bank::default();
    match args[..] {
        ["demo", dir] => {
            if Path::new(dir).join("project.json").exists() {
                return Err("that folder already contains a project".into());
            }
            let p = project::demo(&mut bank)?;
            project::save(Path::new(dir), &p, &bank)?;
        }
        ["render", dir, out] => {
            let (p, missing) = project::load(Path::new(dir), &mut bank)?;
            for name in missing {
                eprintln!("warning: the audio for \"{name}\" is missing");
            }
            let first = p.patterns.first().ok_or("no pattern")?.id;
            let (scene, loops) = if p.song.clips.is_empty() { (Scene::Pattern(first), 4) } else { (Scene::Song, 1) };
            let plan = Plan::compile(&p, scene, |h| bank.get(h)).ok_or("no pattern")?;
            let frames = render_offline(plan, 48_000, loops);
            let peak = frames.as_flattened().iter().fold(0.0f32, |m, x| m.max(x.abs()));
            println!("{:.2} s, peak {:.1} dBFS", frames.len() as f32 / 48_000.0, 20.0 * peak.log10());
            project::write_wav(Path::new(out), &dsp::Sample { rate: 48_000, frames })?;
        }
        ["check-audio", ref rest @ ..] => {
            let seconds = rest.first().map_or(Ok(10), |s| s.parse())?;
            let buffer = rest.get(1).map_or(Ok(256), |s| s.parse())?;
            for o in device::outputs() {
                println!("output {}: {}", o.id, o.name);
            }
            let p = project::demo(&mut bank)?;
            let (mut control, output) = device::open(rest.get(2).copied(), buffer, 0.0)?;
            control.set_plan(Plan::compile(&p, Scene::Pattern(1), |h| bank.get(h)).ok_or("no pattern")?)?;
            control.play()?;
            std::thread::sleep(Duration::from_secs(seconds));
            let h = &output.health;
            if h.low_priority.load(Relaxed) {
                println!("warning: high audio priority was refused");
            }
            println!(
                "{} Hz, {} callbacks of up to {} frames, {} xruns, {} other errors, worst load {}%",
                output.rate, h.callbacks.load(Relaxed), h.largest_buffer.load(Relaxed),
                h.xruns.load(Relaxed), h.other_errors.load(Relaxed), h.worst_load.load(Relaxed)
            );
        }
        ["check-recording", input, ref rest @ ..] => {
            let seconds: u64 = rest.first().map_or(Ok(4), |s| s.parse())?;
            for i in engine::record::inputs() {
                println!("input {}: {}", i.id, i.name);
            }
            let id = engine::record::inputs().into_iter().find(|i| i.id.ends_with(input)).ok_or("no such input")?.id;
            let mut p = model::Project::default();
            p.apply(&model::Command::SetTempo { bpm: 120.0 })?;
            let (mut control, output) = device::open(None, 256, 1.0)?;
            control.set_plan(Plan::compile(&p, Scene::Song, |_| None).ok_or("no plan")?)?;
            control.metronome(true)?;
            let input = engine::record::Input::open(Some(&id), output.rate, 256)?;
            for run in 1..=3 {
                input.start(control.status.clone());
                control.record(0.0, 4)?;
                std::thread::sleep(Duration::from_secs(seconds + 2));
                let take = input.finish(output.rate, 0.0).ok_or("nothing was recorded")?;
                control.stop()?;
                // The clicks should be exactly half a second apart, starting at once.
                let beat = take.rate as usize / 2;
                let late: Vec<String> = (0..seconds as usize * 2 - 1).map(|i| {
                    let from = (i * beat).saturating_sub(beat / 4);
                    let click = take.frames[from..].iter().take(beat).position(|f| f[0].abs() > 0.02);
                    click.map_or("none".into(), |c| format!("{:.2}", ((from + c) as f64 - (i * beat) as f64) / take.rate as f64 * 1e3))
                }).collect();
                println!("take {run}: {:.2} s, lost sound: {}, clicks late by {} ms", take.frames.len() as f64 / take.rate as f64, input.lost(), late.join(" "));
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        ["check-delay", input, buffer, ref rest @ ..] => {
            let id = engine::record::inputs().into_iter().find(|i| i.id.ends_with(input)).ok_or("no such input")?.id;
            let (mut control, output) = device::open(rest.first().copied(), buffer.parse()?, 1.0)?;
            let mut input = engine::record::Input::open(Some(&id), output.rate, buffer.parse()?)?;
            control.set_input(input.take_monitor())?;
            control.hear(Some(0))?;
            let shown: Vec<String> = (0..10).map(|_| {
                std::thread::sleep(Duration::from_millis(500));
                format!("{:.1}", control.status.delay().unwrap_or(0.0) * 1e3)
            }).collect();
            let h = &output.health;
            println!("shown {} ms, {} callbacks of up to {} frames, {} xruns, worst load {}%", shown.join(" "),
                h.callbacks.load(Relaxed), h.largest_buffer.load(Relaxed), h.xruns.load(Relaxed), h.worst_load.load(Relaxed));
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
