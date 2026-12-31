use plugins::{Catalogue, Error, Event, FRAMES, Kind, Line, Moment, Outcome, Plugin};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HOST: &str = env!("CARGO_BIN_EXE_plugin-host");
const STOPPED: Moment = Moment { playing: false, tempo: 90.0, beats: 0.0 };
/// Long enough for a busy computer.
const ENOUGH: Duration = Duration::from_secs(5);

fn file() -> PathBuf {
    Path::new(HOST).with_file_name("examples").join("libtest_plugin.so")
}

fn open(id: &str) -> (Plugin, Line) {
    Plugin::open(Path::new(HOST), &file(), id, 48_000).unwrap()
}

fn set(value: f64) -> Event {
    Event { at: 0, kind: Kind::Set, id: 7, value }
}

#[test]
fn files_are_found_and_say_what_they_offer() {
    let dir = std::env::temp_dir().join(format!("plugins-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maker")).unwrap();
    std::fs::copy(file(), dir.join("maker/Test.clap")).unwrap();
    std::fs::write(dir.join("Broken.clap"), "not a plugin").unwrap();
    std::fs::write(dir.join("notes.txt"), "").unwrap();
    let folders = [dir.clone(), dir.join("maker"), dir.join("none")];
    let c = Catalogue::default().update(Path::new(HOST), &folders, false);
    assert_eq!(c.files.iter().map(|f| (f.path.file_name().unwrap().to_str().unwrap(), f.problem.is_some())).collect::<Vec<_>>(), [("Broken.clap", true), ("Test.clap", false)]);
    assert_eq!(c.plugins().map(|(_, d)| (d.name.as_str(), d.instrument)).collect::<Vec<_>>(), [("Test volume", false), ("Test tone", true), ("Test trouble", false)]);
    assert_eq!(c.file("test.tone"), Some(c.files[1].path.as_path()));
    assert_eq!(c.file("test.none"), None);
    // What is known is not looked into again, even without a program that could.
    assert_eq!(c.update(Path::new("/none"), &folders, false), c);
    let again = c.update(Path::new("/none"), &folders, true);
    assert_ne!(again.files[0].problem, c.files[0].problem);
    assert_eq!(again.files[1], c.files[1]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn effects_change_sound_without_delay_and_keep_their_settings() {
    let (mut p, mut line) = open("test.volume");
    assert_eq!((p.info.sound, p.info.notes, p.latency()), (true, false, 0));
    let s = &p.info.settings[1];
    assert_eq!((s.id, s.name.as_str(), s.min, s.max, s.value, s.stepped, s.automatable), (7, "Level", 0.0, 2.0, 1.0, false, true));
    assert_eq!(p.text(7, 0.5).unwrap(), "50%");
    // A change in the middle of a block is heard there.
    line.send(Event { at: 100, ..set(0.5) });
    let mut audio: Vec<_> = (0..FRAMES).map(|i| [i as f32 / 512.0, -0.25]).collect();
    let before = audio.clone();
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    for (i, (x, b)) in audio.iter().zip(&before).enumerate() {
        let gain = if i < 100 { 1.0 } else { 0.5 };
        assert_eq!(*x, b.map(|b| b * gain), "frame {i}");
    }
    assert_eq!(p.settings(&[3, 7]).unwrap()[1].value, 0.5);
    let state = p.save().unwrap();
    let (mut q, _) = open("test.volume");
    q.load(&state).unwrap();
    assert_eq!(q.settings(&[3, 7]).unwrap()[1].value, 0.5);
    assert!(matches!(q.load(&[1]), Err(Error::Refused(_))));
    assert!(q.alive());
}

#[test]
fn instruments_play_notes_on_the_exact_frame() {
    let (p, mut line) = open("test.tone");
    assert_eq!((p.info.sound, p.info.notes, p.info.description.instrument), (false, true, true));
    // They may be sent in any order.
    line.send(Event { at: 440, kind: Kind::NoteOff, id: 69, value: 0.0 });
    line.send(Event { at: 40, kind: Kind::NoteOn, id: 69, value: 0.5 });
    let mut audio = [[0.0; 2]; 480];
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    for (i, x) in audio.iter().enumerate() {
        let want = if (40..440).contains(&i) { (std::f32::consts::TAU * 440.0 * (i - 40) as f32 / 48_000.0).sin() * 0.5 } else { 0.0 };
        assert!((x[0] - want).abs() < 1e-3, "frame {i}: {} instead of {want}", x[0]);
    }
    // Too many events for one block end every note, so that none is stuck.
    for i in 0..400 {
        line.send(Event { at: 0, kind: Kind::NoteOn, id: i % 128, value: 1.0 });
    }
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    assert!(audio.iter().all(|x| x[0] == 0.0));
}

#[test]
fn a_plugin_that_fails_only_costs_one_wait() {
    let most = Duration::from_millis(5);
    let mut audio = [[0.5; 2]; 256];
    // Neither an error nor numbers that are none get through.
    let (mut p, mut line) = open("test.trouble");
    for (fault, sound) in [(3.0, 0.0), (4.0, 0.5), (0.0, 0.5)] {
        audio.fill([0.5; 2]);
        line.send(set(fault));
        assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
        assert_eq!(audio[9], [sound; 2]);
    }
    // One that hangs is waited for once, and heard again afterwards.
    line.send(set(2.0));
    let start = Instant::now();
    assert_eq!(line.process(&mut audio, STOPPED, most), Outcome::Late);
    line.send(set(0.0));
    for _ in 0..100 {
        assert_eq!(line.process(&mut audio, STOPPED, most), Outcome::Late);
    }
    assert!(start.elapsed() < Duration::from_millis(100), "{:?}", start.elapsed());
    assert_eq!(audio[9], [0.5; 2]);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    // It may start again by itself, with a new delay.
    line.send(set(5.0));
    line.process(&mut audio, STOPPED, ENOUGH);
    let end = Instant::now() + ENOUGH;
    while p.latency() == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(p.latency(), 480);
    line.send(set(0.0));
    audio.fill([0.5; 2]);
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    assert_eq!(audio[9], [0.0; 2]);
    audio.fill([0.5; 2]);
    // And one that crashes takes nothing with it.
    line.send(set(1.0));
    let start = Instant::now();
    for _ in 0..100 {
        assert_eq!(line.process(&mut audio, STOPPED, most), Outcome::Late);
    }
    assert!(start.elapsed() < Duration::from_millis(100), "{:?}", start.elapsed());
    assert_eq!(audio[9], [0.5; 2]);
    assert!(matches!(p.save(), Err(Error::Crashed)));
    assert!(!p.alive());
}

/// Not a check, because it depends on the computer: `cargo test --release -p plugins -- --ignored --nocapture`.
#[test]
#[ignore]
fn how_long_a_block_takes() {
    let mut all: Vec<_> = (0..8).map(|_| open("test.volume")).collect();
    let mut audio = [[0.5; 2]; 256];
    let block = Duration::from_secs_f64(256.0 / 48_000.0);
    let mut times = vec![];
    let mut late = 0;
    for _ in 0..2000 {
        let start = Instant::now();
        for (_, line) in &mut all {
            late += (line.process(&mut audio, STOPPED, block / 2) == Outcome::Late) as u32;
        }
        times.push(start.elapsed());
        std::thread::sleep(block.saturating_sub(start.elapsed()));
    }
    times.sort();
    let at = |part: f64| times[(part * (times.len() - 1) as f64) as usize].as_secs_f64() * 1e6;
    println!("8 plugins in a row, of a {:.0} us block: median {:.0} us, 99% {:.0} us, most {:.0} us, late {late}", block.as_secs_f64() * 1e6, at(0.5), at(0.99), at(1.0));
}

/// Needs a screen, and opens a small window on it for a moment.
#[test]
fn what_happens_in_its_window_is_noticed() {
    if std::env::var_os("DISPLAY").is_none() {
        return;
    }
    assert!(!open("test.tone").0.info.window);
    let (mut p, _line) = open("test.volume");
    assert!(p.info.window && !p.marks().shown());
    p.show("Test").unwrap();
    assert!(p.marks().shown());
    // The plugin turns its own level soon after it opens.
    let end = Instant::now() + ENOUGH;
    while p.marks().touched() == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!((p.marks().touched(), p.settings(&[7]).unwrap()[1].value), (1, 0.25));
    let state = p.save().unwrap();
    p.show("Test").unwrap();
    p.hide().unwrap();
    assert!(!p.marks().shown() && p.alive());
    // A state brings its values back, without counting as something the user did.
    let (mut other, _line) = open("test.volume");
    other.load(&state).unwrap();
    assert_eq!((other.settings(&[]).unwrap()[1].value, other.marks().touched()), (0.25, 0));
}

/// The ids of the volume and the tone.
const VST: [&str; 3] = ["vst3:484541444E4F445445535431564F4C55", "vst3:484541444E4F445445535431544F4E45", "vst3:484541444E4F44544553543157484545"];

/// A VST3 plugin is a folder.
fn bundle() -> PathBuf {
    static MADE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    MADE.get_or_init(|| {
        let bundle = Path::new(HOST).with_file_name("vst3").join("Test.vst3");
        let folder = bundle.join(format!("Contents/{}-linux", std::env::consts::ARCH));
        std::fs::create_dir_all(&folder).unwrap();
        // Another run may be using the old one, so it is replaced and not overwritten.
        let new = folder.join(format!("{}.new", std::process::id()));
        std::fs::copy(file().with_file_name("libtest_vst.so"), &new).unwrap();
        std::fs::rename(new, folder.join("Test.so")).unwrap();
        bundle
    }).clone()
}

fn open_vst(i: usize) -> (Plugin, Line) {
    Plugin::open(Path::new(HOST), &bundle(), VST[i], 48_000).unwrap()
}

#[test]
fn vst3_plugins_are_found_in_their_folders() {
    let dir = std::env::temp_dir().join(format!("vst3-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("Windows.vst3/Contents/x86_64-win")).unwrap();
    let c = Catalogue::default().update(Path::new(HOST), &[dir.clone(), bundle().parent().unwrap().into()], false);
    std::fs::remove_dir_all(dir).unwrap();
    let other = c.files.iter().find(|f| f.path.ends_with("Windows.vst3")).unwrap();
    assert_eq!(other.problem.as_deref(), Some("it was not made for this kind of computer"));
    let found: Vec<_> = c.plugins().map(|(_, d)| (d.id.as_str(), d.name.as_str(), d.vendor.as_str(), d.version.as_str(), d.instrument)).collect();
    assert_eq!(found, [(VST[0], "Test volume", "Headnod", "1.0", false), (VST[1], "Test tone", "Headnod", "1.0", true), (VST[2], "Test wheels", "Headnod", "1.0", true)]);
}

#[test]
fn vst3_effects_follow_their_settings() {
    let (mut p, mut line) = open_vst(0);
    assert_eq!((p.info.sound, p.info.notes, p.latency()), (true, false, 0));
    let s: Vec<_> = p.info.settings.iter().map(|s| (s.id, s.name.as_str(), s.group.as_str(), s.max, s.value, s.stepped, s.automatable)).collect();
    // The meter and the wheel are not for the user. The third shows that messages arrive.
    assert_eq!(s, [(3, "Mode", "Sound/Extra", 3.0, 0.0, true, true), (7, "Level", "", 1.0, 1.0, false, true), (5, "Told", "", 1.0, 0.5, false, false)]);
    assert_eq!((p.text(7, 0.5).unwrap().as_str(), p.text(3, 2.0).unwrap().as_str()), ("50 %", "step 2"));
    line.send(Event { at: 100, ..set(0.5) });
    line.send(Event { at: 300, ..set(0.25) });
    let mut audio: Vec<_> = (0..FRAMES).map(|i| [i as f32 / 512.0, -0.25]).collect();
    let before = audio.clone();
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    for (i, (x, b)) in audio.iter().zip(&before).enumerate() {
        let gain = if i < 100 { 1.0 } else if i < 300 { 0.5 } else { 0.25 };
        assert_eq!(*x, b.map(|b| b * gain), "frame {i}");
    }
    // The object with the settings knows as well.
    assert_eq!(p.settings(&[]).unwrap()[1].value, 0.25);
    line.send(Event { at: 0, kind: Kind::Set, id: 3, value: 2.0 });
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    let state = p.save().unwrap();
    let (mut q, _) = open_vst(0);
    q.load(&state).unwrap();
    assert_eq!(q.settings(&[]).unwrap().iter().map(|s| s.value).collect::<Vec<_>>(), [2.0, 0.25, 0.5]);
    assert_eq!(q.save().unwrap(), state);
    assert!(matches!(q.load(&[1]), Err(Error::Refused(_))) && matches!(q.load(&state[..14]), Err(Error::Refused(_))) && q.alive());
    // Its last mode is late.
    line.send(Event { at: 0, kind: Kind::Set, id: 3, value: 3.0 });
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    p.settings(&[]).unwrap();
    assert_eq!(p.latency(), 480);
    let mut audio = [[1.0; 2]; FRAMES];
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    assert_eq!((audio[479], audio[480]), ([0.0; 2], [0.25; 2]));
}

#[test]
fn vst3_instruments_play_notes_on_the_exact_frame() {
    let (p, mut line) = open_vst(1);
    assert_eq!((p.info.sound, p.info.notes, p.info.window, p.info.settings.len()), (false, true, false, 0));
    line.send(Event { at: 440, kind: Kind::NoteOff, id: 69, value: 0.0 });
    line.send(Event { at: 40, kind: Kind::NoteOn, id: 69, value: 0.5 });
    let mut audio = [[0.0; 2]; 480];
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    for (i, x) in audio.iter().enumerate() {
        let want = if (40..440).contains(&i) { (std::f32::consts::TAU * 440.0 * (i - 40) as f32 / 48_000.0).sin() * 0.5 } else { 0.0 };
        assert!((x[0] - want).abs() < 1e-3, "frame {i}: {} instead of {want}", x[0]);
    }
    // Ending all notes ends those that are down.
    line.send(Event { at: 0, kind: Kind::NoteOn, id: 60, value: 1.0 });
    line.process(&mut audio, STOPPED, ENOUGH);
    assert!(audio.iter().any(|x| x[0] > 0.9));
    line.send(Event { at: 0, kind: Kind::Silence, id: 0, value: 0.0 });
    line.process(&mut audio, STOPPED, ENOUGH);
    assert!(audio.iter().all(|x| x[0] == 0.0));
}

/// Needs a screen, like the one for CLAP.
#[test]
fn what_happens_in_a_vst3_window_is_noticed_and_heard() {
    if std::env::var_os("DISPLAY").is_none() {
        return;
    }
    let (mut p, mut line) = open_vst(0);
    for _ in 0..2 {
        p.show("Test").unwrap();
        assert!(p.marks().shown());
        p.hide().unwrap();
        assert!(!p.marks().shown());
    }
    p.show("Test").unwrap();
    let end = Instant::now() + ENOUGH;
    while p.marks().touched() == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!((p.marks().touched(), p.settings(&[]).unwrap()[1].value), (1, 0.25));
    let mut audio = [[1.0; 2]; 64];
    assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
    assert_eq!(audio[63], [0.25; 2]);
    p.hide().unwrap();
    assert!(p.alive() && !p.marks().shown());
}

#[test]
fn the_pitch_wheel_reaches_plugins_of_both_kinds() {
    for (_plugin, mut line) in [open("test.tone"), open_vst(2)] {
        line.send(Event { at: 0, kind: Kind::NoteOn, id: 69, value: 1.0 });
        for (bend, hertz) in [(0.0, 440.0), (1.0, 440.0 * 2f64.powf(2.0 / 12.0)), (-1.0, 440.0 * 2f64.powf(-2.0 / 12.0))] {
            line.send(Event { at: 0, kind: Kind::Bend, id: 0, value: bend });
            line.send(Event { at: 0, kind: Kind::Wheel, id: 0, value: 0.0 });
            let mut all = vec![];
            while all.len() < 48_000 {
                let mut audio = [[0.0; 2]; 480];
                assert_eq!(line.process(&mut audio, STOPPED, ENOUGH), Outcome::Done);
                all.extend(audio.map(|x| x[0]));
            }
            let rises = all.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64;
            assert!((rises - hertz).abs() < 2.0, "{rises} instead of {hertz}");
        }
    }
}
