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
