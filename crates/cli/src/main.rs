use engine::{Plan, Scene, device, render_offline};
use project::Bank;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

const USAGE: &str = "usage:
  cli demo <project-folder>             create a demo beat
  cli render <project-folder> <out.wav> render the song, or the first pattern four times
  cli check-audio [seconds]             silently test playback at a 256-frame buffer";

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
            let p = project::demo(&mut bank)?;
            let (mut control, output) = device::open(256, 0.0)?;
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
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
