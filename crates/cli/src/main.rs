use engine::{Plan, Rack, Scene, device, render_offline};
use project::Bank;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

const USAGE: &str = "usage:
  cli demo <project-folder>             create a demo beat
  cli render <project-folder> <out.wav> render the song, or the first pattern four times
  cli check-instrument <file.sfz> [out.wav] load an instrument, and play each of its keys
  cli check-soundfont <file.sf2>           load every instrument in a SoundFont
  cli check-plugins <folder>            find the plugins in a folder, and play each of them
  cli library <folder> <pack>...        download packs of the Sound Library into a folder
  cli check-load [tracks] [buffer]                silently play a big song for 10 seconds
  cli check-audio [seconds] [buffer] [output] list outputs, and silently test playback
  cli check-recording <input> [seconds] measure how well a recording of the output lines up
  cli check-delay <input> <buffer> [output] play an input back for five seconds";

/// Plays a second of a low note through a plugin, as it is and with its settings moved.
fn check_plugin(program: &Path, found: &std::sync::Arc<plugins::Catalogue>, d: &plugins::Description) -> Result<String, Box<dyn Error>> {
    use model::{Command, Note, STEP};
    let mut p = model::Project::default();
    let (id, name) = (d.id.clone(), d.name.clone());
    p.apply(&if d.instrument { Command::AddPluginChannel { id: id.clone(), name: name.clone() } } else { Command::AddSynth { name: "Synth".into(), synth: Default::default() } })?;
    let (channel, track) = (p.channels[0].id, p.channels[0].track);
    p.apply(&Command::SetNotes { pattern: 1, channel, notes: vec![Note { start: 0, length: 8 * STEP, pitch: 48, velocity: 0.8, nudge: 0, roll: 1 }] })?;
    let render = |p: &model::Project, bank: &Bank| -> Result<(Vec<dsp::Frame>, Rack), Box<dyn Error>> {
        let rack = Rack::for_export(program.into(), found.clone(), p, 48_000, bank)?;
        let plan = Plan::compile(p, Scene::Pattern(1), |_: &str| None).ok_or("no pattern")?.with_plugins(p, &rack);
        let frames = render_offline(plan, 48_000, 1);
        if rack.failed() { Err("it stopped working while it played".into()) } else { Ok((frames, rack)) }
    };
    let plain = if d.instrument { vec![] } else { render(&p, &Bank::default())?.0 };
    if !d.instrument {
        p.apply(&Command::AddPluginEffect { track, id, name })?;
    }
    let owner = p.plugins().next().ok_or("no plugin")?.0;
    let started = std::time::Instant::now();
    let (before, rack) = render(&p, &Bank::default())?;
    let took = started.elapsed().as_secs_f32();
    let (settings, delay) = {
        let plugin = rack.plugin(owner).ok_or("not running")?;
        let plugin = plugin.lock().map_err(|e| e.to_string())?;
        (plugin.info.settings.clone(), plugin.latency())
    };
    for s in settings.iter().filter(|s| s.automatable) {
        p.apply(&Command::SetPluginValue { owner, setting: s.id, value: s.clean(s.value + (s.max - s.value) * 0.4) })?;
    }
    let (after, rack) = render(&p, &Bank::default())?;
    // It has to have the values it was given, apart from rounding.
    let plugin = rack.plugin(owner).ok_or("not running")?;
    let wanted = p.plugin(owner).ok_or("no plugin")?;
    let now = plugin.lock().map_err(|e| e.to_string())?.settings(&wanted.values.keys().copied().collect::<Vec<_>>())?;
    let kept = now.iter().filter(|s| wanted.values.get(&s.id).is_some_and(|v| (v - s.value).abs() <= (s.max - s.min) * 0.02)).count();
    // The same again from nothing but its state.
    let mut bank = Bank::default();
    let state = plugin.lock().map_err(|e| e.to_string())?.save()?;
    let size = state.len();
    let state = (size > 0).then(|| bank.add_state(state.into()));
    let mut q = p.clone();
    q.apply(&Command::SetPluginState { owner, state, values: Default::default() })?;
    let (_, rack) = render(&q, &bank)?;
    let ids: Vec<u32> = settings.iter().map(|s| s.id).collect();
    let reopened = rack.plugin(owner).ok_or("not running")?;
    let other = reopened.lock().map_err(|e| e.to_string())?.settings(&ids)?;
    let exact = Some(reopened.lock().map_err(|e| e.to_string())?.save()?).filter(|s| !s.is_empty()) == plugin.lock().map_err(|e| e.to_string())?.save().ok();
    let all = plugin.lock().map_err(|e| e.to_string())?.settings(&ids)?;
    let alike = all.iter().zip(&other).filter(|(a, b)| a.id == b.id && (a.value - b.value).abs() <= (a.max - a.min) * 0.02).count();
    let peak = |x: &[dsp::Frame]| x.as_flattened().iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let same = |a: &[dsp::Frame], b: &[dsp::Frame]| a.iter().zip(b).all(|(a, b)| a == b);
    Ok(format!("{} settings, {delay} frames late, level {:.2} then {:.2}, changes the sound: {}, settings heard: {}, kept {kept} of {}, the same from its state of {size} bytes: {alike}, which it saves again exactly: {exact}, {took:.1} s for {:.1} s",
        settings.len(), peak(&before), peak(&after), !same(&plain, &before) || d.instrument, !same(&before, &after), wanted.values.len(), before.len() as f32 / 48_000.0))
}

fn main() -> Result<(), Box<dyn Error>> {
    plugins::host_if_asked();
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
            let plan = Plan::compile(&p, scene, &bank).ok_or("no pattern")?;
            let program = std::env::current_exe()?;
            let found = if p.plugins().next().is_some() { plugins::Catalogue::default().update(&program, &plugins::folders(), false) } else { Default::default() };
            let rack = Rack::for_export(program, found.into(), &p, 48_000, &bank)?;
            let frames = render_offline(plan.with_plugins(&p, &rack), 48_000, loops);
            if rack.failed() {
                return Err("a plugin stopped working".into());
            }
            let peak = frames.as_flattened().iter().fold(0.0f32, |m, x| m.max(x.abs()));
            println!("{:.2} s, peak {:.1} dBFS", frames.len() as f32 / 48_000.0, 20.0 * peak.log10());
            project::write_wav(Path::new(out), &dsp::Sample { rate: 48_000, frames })?;
        }
        ["check-plugins", folder] => {
            let program = std::env::current_exe()?;
            let found = std::sync::Arc::new(plugins::Catalogue::default().update(&program, &[folder.into()], false));
            for f in found.files.iter().filter(|f| f.problem.is_some()) {
                println!("{}: FAILED {}", f.path.display(), f.problem.as_deref().unwrap_or_default());
            }
            for (_, d) in found.plugins() {
                match check_plugin(&program, &found, d) {
                    Ok(report) => println!("{} ({}): {report}", d.name, d.id),
                    Err(e) => println!("{} ({}): FAILED {e}", d.name, d.id),
                }
            }
        }
        ["library", folder, ref ids @ ..] => {
            let library = library::Library::new(folder.into());
            for id in ids {
                let pack = library::pack(id).ok_or_else(|| format!("there is no pack called {id}"))?;
                let progress = Default::default();
                library.install(pack, &progress).map_err(|e| format!("{id}: {e}"))?;
                println!("{id}: {} bytes downloaded, {} expected", progress.received(), pack.download);
                for (file, name) in &pack.programs {
                    let i = project::read_instrument(&library.folder(pack).join(file)).map_err(|e| format!("{id}, {name}: {e}"))?;
                    println!("  {name}: {} keys, steps play {}", i.keys().count(), i.usual_key());
                }
            }
        }
        ["check-soundfont", path] => {
            for p in project::programs(Path::new(path))? {
                match project::read_instrument(&Path::new(path).join(&p.id)) {
                    Ok(i) => println!("{} {}: {} regions, {} keys, left out: {}", p.id, p.name, i.regions().len(), i.keys().count(), i.skipped.join(", ")),
                    Err(e) => println!("{} {}: FAILED {e}", p.id, p.name),
                }
            }
        }
        ["check-instrument", path, ref rest @ ..] => {
            let started = std::time::Instant::now();
            let i = project::read_instrument(Path::new(path))?;
            let took = started.elapsed().as_secs_f32();
            let samples: std::collections::HashMap<_, _> = i.regions().iter().map(|r| (std::sync::Arc::as_ptr(&r.sample), r.sample.frames.len())).collect();
            let keys: Vec<u8> = i.keys().collect();
            println!("{} regions, {} recordings, {} MB, loaded in {took:.1} s", i.regions().len(), samples.len(), (samples.values().sum::<usize>() * 8) >> 20);
            println!("{} keys from {:?} to {:?}, steps play {}", keys.len(), keys.first(), keys.last(), i.usual_key());
            println!("left out: {}", i.skipped.join(", "));
            bank.add_instrument(path, i);
            let mut p = model::Project::default();
            p.apply(&model::Command::AddInstrument { instrument: model::Instrument { path: path.into(), name: "x".into(), key: 60 } })?;
            let (channel, pattern) = (p.channels[0].id, p.patterns[0].id);
            p.apply(&model::Command::SetPatternSteps { pattern, steps: 4 * keys.len() as u32 })?;
            let note = |(i, k): (usize, &u8)| model::Note { start: i as u32 * 4 * model::STEP, length: 3 * model::STEP, pitch: *k, velocity: 0.8, nudge: 0, roll: 1 };
            p.apply(&model::Command::SetNotes { pattern, channel, notes: keys.iter().enumerate().map(note).collect() })?;
            let started = std::time::Instant::now();
            let frames = render_offline(Plan::compile(&p, Scene::Pattern(pattern), &bank).ok_or("no pattern")?, 48_000, 1);
            let speed = frames.len() as f32 / 48_000.0 / started.elapsed().as_secs_f32();
            let loudest = |k: usize| frames[k * 24_000..].iter().take(24_000).flatten().fold(0.0f32, |m, x| m.max(x.abs()));
            let levels: Vec<f32> = (0..keys.len()).map(loudest).collect();
            let quiet: Vec<_> = keys.iter().zip(&levels).filter(|(_, l)| **l < 0.001).map(|(k, _)| k).collect();
            println!("loudest {:.2}, silent keys {quiet:?}, rendered {speed:.0} times faster than it plays", levels.iter().fold(0.0f32, |m, x| m.max(*x)));
            if let Some(out) = rest.first() {
                project::write_wav(Path::new(out), &dsp::Sample { rate: 48_000, frames })?;
            }
        }
        ["check-audio", ref rest @ ..] => {
            let seconds = rest.first().map_or(Ok(10), |s| s.parse())?;
            let buffer = rest.get(1).map_or(Ok(256), |s| s.parse())?;
            for o in device::outputs() {
                println!("output {}: {}", o.id, o.name);
            }
            let p = project::demo(&mut bank)?;
            let (mut control, output) = device::open(rest.get(2).copied(), buffer, 0.0)?;
            let before = std::time::Instant::now();
            while !output.health.realtime.load(Relaxed) && before.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(10));
            }
            println!("real-time priority: {}", output.health.realtime.load(Relaxed));
            control.set_plan(Plan::compile(&p, Scene::Pattern(1), &bank).ok_or("no pattern")?)?;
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
        ["check-load", ref rest @ ..] => {
            let tracks = rest.first().map_or(Ok(24), |s| s.parse())?;
            let buffer = rest.get(1).map_or(Ok(128), |s| s.parse())?;
            let mut p = model::Project::default();
            for i in 0..tracks {
                p.apply(&model::Command::AddSynth { name: format!("Synth {i}"), synth: Default::default() })?;
                let (channel, track) = p.channels.last().map(|c| (c.id, c.track)).ok_or("no channel")?;
                let notes = (0..4).map(|n| model::Note { start: 0, length: model::BAR, pitch: 48 + n * 4, velocity: 0.3, nudge: 0, roll: 1 }).collect();
                p.apply(&model::Command::SetNotes { pattern: 1, channel, notes })?;
                for kind in [model::EffectKind::Eq, model::EffectKind::Compressor, model::EffectKind::Reverb, model::EffectKind::Drive] {
                    p.apply(&model::Command::AddEffect { track, kind })?;
                }
            }
            let (mut control, output) = device::open(None, buffer, 0.0)?;
            std::thread::sleep(Duration::from_secs(3));
            let h = &output.health;
            println!("real-time priority: {}", h.realtime.load(Relaxed));
            control.set_plan(Plan::compile(&p, Scene::Pattern(1), &bank).ok_or("no pattern")?)?;
            control.play()?;
            // The start is not what this measures.
            std::thread::sleep(Duration::from_millis(500));
            let (before, _) = (h.xruns.swap(0, Relaxed), h.worst_load.store(0, Relaxed));
            std::thread::sleep(Duration::from_secs(10));
            println!("{tracks} tracks, buffers of {}: {} dropouts and {before} at the start, worst load {}%, gave up priority {} times",
                h.largest_buffer.load(Relaxed), h.xruns.load(Relaxed), h.worst_load.load(Relaxed), h.calmed.load(Relaxed));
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
            control.set_plan(Plan::compile(&p, Scene::Song, |_: &str| None).ok_or("no plan")?)?;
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
