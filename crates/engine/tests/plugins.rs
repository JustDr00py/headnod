//! Plays real plugins, each in its own process, which is this program started again.
use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use dsp::{Sample, Sounds};
use engine::{Controller, Plan, Rack, Renderer, Scene, Trouble, render_offline};
use model::{BAR, Clip, Command, Content, Note, Point, Project, STEP, Target};
use plugins::Catalogue;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const RATE: u32 = 48_000;
/// Frames in a step at 120 BPM.
const FRAMES: usize = 6000;

type Test = (&'static str, fn(&Arc<Catalogue>));
const TESTS: &[Test] = &[
    ("instruments play their notes in time", instruments_play_their_notes_in_time),
    ("effects follow their settings, automation and bypass", effects_follow_their_settings),
    ("live playback takes new settings and never allocates", live_playback_takes_new_settings),
    ("changes in a window reach the project and can be undone", windows_change_the_project),
    ("a crash is noticed and the plugin can be opened again", a_crash_is_noticed),
    ("an export says which plugin does not work", exports_say_what_is_wrong),
];

fn main() {
    plugins::host_if_asked();
    let catalogue = Arc::new(find_plugins());
    let wanted: Vec<_> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    for (name, test) in TESTS.iter().filter(|(name, _)| wanted.is_empty() || wanted.iter().any(|w| name.contains(w.as_str()))) {
        println!("test {name} ...");
        test(&catalogue);
    }
    println!("test result: ok. {} passed; 0 failed", TESTS.len());
}

fn program() -> PathBuf {
    std::env::current_exe().unwrap()
}

fn find_plugins() -> Catalogue {
    // Tests are in `deps`, next to `examples`.
    let file = program().ancestors().nth(2).unwrap().join("examples/libtest_plugin.so");
    if !file.exists() {
        let built = std::process::Command::new(env!("CARGO")).args(["build", "-p", "plugins", "--example", "test_plugin"]).status().unwrap();
        assert!(built.success() && file.exists(), "the test plugin was not built at {}", file.display());
    }
    // Plugins end in `.clap`, and stay in place while the tests run.
    let folder = file.with_file_name("clap");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(&file, folder.join("test.clap")).unwrap();
    let c = Catalogue::default().update(&program(), &[folder], false);
    assert!(c.file("test.tone").is_some(), "{c:?}");
    c
}

fn apply(p: &mut Project, commands: &[Command]) {
    commands.iter().for_each(|c| p.apply(c).unwrap());
}

fn tone(p: &mut Project) -> u64 {
    apply(p, &[Command::AddPluginChannel { id: "test.tone".into(), name: "Tone".into() }]);
    p.channels.last().unwrap().id
}

fn effect(p: &mut Project, track: Option<u64>, id: &str) -> u64 {
    apply(p, &[Command::AddPluginEffect { track, id: id.into(), name: id.into() }]);
    p.next_id - 1
}

fn note(start: u32, length: u32, pitch: u8) -> Note {
    Note { start, length, pitch, velocity: 0.5 }
}

fn plan(p: &Project, scene: Scene, rack: &Rack) -> Plan {
    Plan::compile(p, scene, |_: &str| None).unwrap().with_plugins(p, rack)
}

fn render(p: &Project, scene: Scene, catalogue: &Arc<Catalogue>) -> Vec<f32> {
    let rack = Rack::for_export(program(), catalogue.clone(), p, RATE, nothing).unwrap();
    let out = render_offline(plan(p, scene, &rack), RATE, 1);
    assert!(!rack.failed());
    out.iter().map(|f| f[0]).collect()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, x| m.max(x.abs()))
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.004, "{a} is not {b}");
}

fn instruments_play_their_notes_in_time(catalogue: &Arc<Catalogue>) {
    let mut p = Project::default();
    let channel = tone(&mut p);
    let track = p.channels[0].track.unwrap();
    // The second note starts exactly when the first ends, on the same key.
    let notes = vec![note(STEP, STEP, 69), note(2 * STEP, STEP, 69), note(8 * STEP, STEP / 2, 57)];
    apply(&mut p, &[Command::SetNotes { pattern: 1, channel, notes }, Command::SetMasterGain { gain: 1.0 }, Command::SetChannelGain { channel, gain: 1.0 }]);
    let out = render(&p, Scene::Pattern(1), catalogue);
    let loud = |from: usize, to: usize| peak(&out[from..to]);
    assert_eq!(loud(0, FRAMES), 0.0);
    // A sine of 440 Hz at the note's velocity, which starts at 0.
    for i in 0..2000 {
        near(out[FRAMES + i], 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin());
    }
    near(loud(2 * FRAMES, 3 * FRAMES), 0.5);
    assert_eq!(loud(3 * FRAMES, 8 * FRAMES), 0.0);
    near(loud(8 * FRAMES, 8 * FRAMES + FRAMES / 2), 0.5);
    assert_eq!(loud(8 * FRAMES + FRAMES / 2, 16 * FRAMES), 0.0);
    // It goes through its track like any other sound.
    apply(&mut p, &[Command::SetTrackGain { track, gain: 0.5 }]);
    near(peak(&render(&p, Scene::Pattern(1), catalogue)[FRAMES..2 * FRAMES]), 0.25);
    apply(&mut p, &[Command::SetChannelMuted { channel, muted: true }]);
    assert_eq!(peak(&render(&p, Scene::Pattern(1), catalogue)), 0.0);
}

fn effects_follow_their_settings(catalogue: &Arc<Catalogue>) {
    let mut p = Project::default();
    let channel = tone(&mut p);
    let track = p.channels[0].track;
    let owner = effect(&mut p, track, "test.volume");
    let notes = vec![note(0, 16 * STEP, 69)];
    apply(&mut p, &[Command::SetNotes { pattern: 1, channel, notes }, Command::SetMasterGain { gain: 1.0 }, Command::SetChannelGain { channel, gain: 1.0 }]);
    let level = |p: &Project| peak(&render(p, Scene::Pattern(1), catalogue)[..FRAMES]);
    near(level(&p), 0.5);
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 7, value: 0.5 }]);
    near(level(&p), 0.25);
    // Values it does not allow come as near as they can.
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 7, value: 9.0 }]);
    near(level(&p), 1.0);
    apply(&mut p, &[Command::SetEffectOn { effect: owner, on: false }]);
    near(level(&p), 0.5);

    // Its settings come back as they were, although changing one of them resets the other.
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 3, value: 0.75 }]);
    let rack = Rack::for_export(program(), catalogue.clone(), &p, RATE, nothing).unwrap();
    let values: Vec<_> = rack.plugin(owner).unwrap().lock().unwrap().settings(&[3, 7]).unwrap().iter().map(|s| (s.id, s.value)).collect();
    assert_eq!(values, [(3, 0.75), (7, 2.0)]);

    // A clip moves it from its lowest to its highest value over a bar.
    let target = Target::Plugin { owner, setting: 7, name: "Level".into(), min: 0.0, max: 2.0, default: 1.0 };
    apply(&mut p, &[
        Command::SetEffectOn { effect: owner, on: true }, Command::SetPluginValue { owner, setting: 7, value: 1.0 },
        Command::AddClip { lane: 0, pattern: 1, start: 0, length: BAR },
        Command::AddAutomation { target: target.clone(), lane: None, start: 0, length: BAR },
    ]);
    let clip = p.song.clips.last().unwrap().clone();
    let Content::Automation(mut a) = clip.content.clone() else { panic!("{clip:?}") };
    near(a.points[0].value, 0.5);
    a.points = vec![Point { tick: 0, value: 0.0 }, Point { tick: BAR, value: 1.0 }];
    apply(&mut p, &[Command::SetClip { clip: Clip { content: Content::Automation(a), ..clip } }]);
    let out = render(&p, Scene::Song, catalogue);
    for quarter in 1..4 {
        let at = quarter * 4 * FRAMES;
        let got = peak(&out[at - 120..at + 120]);
        assert!((got - quarter as f32 * 0.25).abs() < 0.01, "{got} after {quarter} beats");
    }
    // Removing the effect takes its automation along.
    apply(&mut p, &[Command::RemoveEffect { effect: owner }]);
    assert_eq!(p.song.clips.len(), 1);
}

/// Playback as in the app, but driven by hand.
struct Live {
    rack: Rack,
    arrivals: Receiver<engine::Arrival>,
    control: Controller,
    renderer: Renderer,
    states: States,
}

/// What plugins saved, by a name that this test gives it.
#[derive(Default)]
struct States(HashMap<String, Arc<[u8]>>);

impl Sounds for &States {
    fn sample(&self, _: &str) -> Option<Arc<Sample>> {
        None
    }
    fn state(&self, name: &str) -> Option<Arc<[u8]>> {
        self.0.get(name).cloned()
    }
}

fn nothing(_: &str) -> Option<Arc<Sample>> {
    None
}

impl Live {
    fn new(p: &Project, catalogue: &Arc<Catalogue>) -> Self {
        let (mut rack, arrivals) = Rack::new(program());
        rack.set_catalogue(catalogue.clone());
        let (control, renderer) = engine::new(RATE);
        let mut live = Self { rack, arrivals, control, renderer, states: States::default() };
        live.sync(p);
        live.control.play().unwrap();
        live
    }
    fn sync(&mut self, p: &Project) {
        self.rack.sync(p, RATE, &self.states);
        while self.rack.trouble().values().any(|t| *t == Trouble::Opening) {
            self.arrive();
        }
        self.control.set_plan(plan(p, Scene::Pattern(1), &self.rack)).unwrap();
    }
    fn arrive(&mut self) {
        let a = self.arrivals.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(self.rack.arrived(a));
    }
    /// The loudest of some blocks. They are played in time, because plugins only get part of that.
    fn listen(&mut self, blocks: usize) -> f32 {
        let mut most = 0.0f32;
        for _ in 0..blocks {
            let mut out = [[0.0; 2]; 512];
            let start = Instant::now();
            assert_no_alloc(|| self.renderer.process(&mut out));
            most = most.max(peak(out.as_flattened()));
            std::thread::sleep(Duration::from_millis(10).saturating_sub(start.elapsed()));
        }
        most
    }
}

fn live_playback_takes_new_settings(catalogue: &Arc<Catalogue>) {
    let mut p = Project::default();
    let channel = tone(&mut p);
    let track = p.channels[0].track;
    let owner = effect(&mut p, track, "test.volume");
    apply(&mut p, &[Command::SetNotes { pattern: 1, channel, notes: vec![note(0, 16 * STEP, 69)] }, Command::SetMasterGain { gain: 1.0 }, Command::SetChannelGain { channel, gain: 1.0 }]);
    let mut live = Live::new(&p, catalogue);
    near(live.listen(10), 0.5);
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 7, value: 0.2 }]);
    live.sync(&p);
    live.listen(2);
    near(live.listen(5), 0.1);
    // As after undoing it, when the project does not mention the setting any more.
    p.mixer.tracks[0].effects[0].plugin.as_mut().unwrap().values.clear();
    live.sync(&p);
    live.listen(2);
    near(live.listen(5), 0.5);
    // Stopping ends the notes, and keys can still be played.
    live.control.stop().unwrap();
    live.listen(2);
    assert_eq!(live.listen(3), 0.0);
    live.control.note_on(channel, 60, 0.8).unwrap();
    near(live.listen(5), 0.8);
    live.control.note_off(channel, 60).unwrap();
    live.listen(1);
    assert_eq!(live.listen(3), 0.0);
    live.control.tap(channel, 60).unwrap();
    near(live.listen(5), 0.8);
    live.listen(40);
    assert_eq!(live.listen(3), 0.0);
    // One whose channel is gone falls silent.
    live.control.note_on(channel, 60, 0.8).unwrap();
    live.listen(2);
    apply(&mut p, &[Command::RemoveChannel { channel }]);
    live.sync(&p);
    assert_eq!(live.listen(3), 0.0);
    assert_eq!(live.rack.units().count(), 0);
}

/// Needs a screen, on which a small window opens for a moment.
fn windows_change_the_project(catalogue: &Arc<Catalogue>) {
    if std::env::var_os("DISPLAY").is_none() {
        return println!("skipped, because there is no screen");
    }
    let mut p = Project::default();
    let channel = tone(&mut p);
    let track = p.channels[0].track;
    let owner = effect(&mut p, track, "test.volume");
    apply(&mut p, &[Command::SetNotes { pattern: 1, channel, notes: vec![note(0, 16 * STEP, 69)] }, Command::SetMasterGain { gain: 1.0 }, Command::SetChannelGain { channel, gain: 1.0 }]);
    let set = |value| Command::SetPluginValue { owner, setting: 7, value };
    let mut live = Live::new(&p, catalogue);
    let fresh = p.clone();
    apply(&mut p, &[set(0.8)]);
    live.sync(&p);
    live.listen(2);
    near(live.listen(5), 0.4);
    let plugin = live.rack.plugin(owner).unwrap();
    let before = plugin.lock().unwrap().save().unwrap();
    live.rack.remember(owner, p.plugin(owner).unwrap().clone(), before.into());
    assert!(!live.rack.in_use());
    plugin.lock().unwrap().show("Test").unwrap();
    assert!(live.rack.in_use());
    // The plugin turns its level to a quarter, and nothing turns it back.
    assert!(live.rack.changes(&p, false).is_empty());
    live.listen(150);
    near(live.listen(5), 0.125);
    let old = p.clone();
    // It counts once it was left alone for a while.
    assert!(live.rack.changes(&p, false).is_empty());
    let look = live.rack.changes(&p, false).pop().unwrap().ask().unwrap();
    live.states.0.insert("quarter".into(), look.state.clone());
    let edit = live.rack.seen(&p, look, Some("quarter".into())).unwrap();
    assert_eq!(edit, Command::SetPluginState { owner, state: Some("quarter".into()), values: Default::default() });
    apply(&mut p, &[edit]);
    live.sync(&p);
    near(live.listen(5), 0.125);
    // Nothing is left to do, not even when all are asked.
    assert!(live.rack.changes(&p, false).is_empty());
    let look = live.rack.changes(&p, true).pop().unwrap().ask().unwrap();
    assert_eq!(live.rack.seen(&p, look, Some("quarter".into())), None);
    // Undo and redo change the running plugin, whose window stays open.
    let new = p.clone();
    let level = |live: &mut Live, p: &Project| {
        live.sync(p);
        live.arrive();
        live.sync(p);
        live.listen(2);
        live.listen(5)
    };
    near(level(&mut live, &old), 0.4);
    near(level(&mut live, &new), 0.125);
    near(level(&mut live, &old), 0.4);
    // Settings from before the window have not become part of the plugin.
    live.sync(&fresh);
    live.listen(2);
    near(live.listen(5), 0.5);
    near(level(&mut live, &new), 0.125);
    assert!(live.rack.in_use() && Arc::ptr_eq(&plugin, &live.rack.plugin(owner).unwrap()));
    // Later changes in the app go on top of the state.
    apply(&mut p, &[set(1.0)]);
    live.sync(&p);
    live.listen(2);
    near(live.listen(5), 0.5);
    plugin.lock().unwrap().hide().unwrap();
    assert!(!live.rack.in_use());
    // An export and the next start begin with the state.
    let export = |p: &Project| peak(render_offline(plan(p, Scene::Pattern(1), &Rack::for_export(program(), catalogue.clone(), p, RATE, &live.states).unwrap()), RATE, 1).as_flattened());
    near(export(&new), 0.125);
    near(export(&p), 0.5);
}

fn a_crash_is_noticed(catalogue: &Arc<Catalogue>) {
    let mut p = Project::default();
    let channel = tone(&mut p);
    let track = p.channels[0].track;
    let owner = effect(&mut p, track, "test.trouble");
    apply(&mut p, &[Command::SetNotes { pattern: 1, channel, notes: vec![note(0, 16 * STEP, 69)] }, Command::SetMasterGain { gain: 1.0 }, Command::SetChannelGain { channel, gain: 1.0 }]);
    let mut live = Live::new(&p, catalogue);
    near(live.listen(5), 0.5);
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 7, value: 1.0 }]);
    live.sync(&p);
    // Everything else plays on, without the effect.
    near(live.listen(10), 0.5);
    let end = Instant::now() + Duration::from_secs(20);
    while !live.rack.watch() {
        assert!(Instant::now() < end, "the crash went unnoticed");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(live.rack.trouble().into_iter().collect::<Vec<_>>(), [(owner, Trouble::Failed("it crashed".into()))]);
    // It stays off until asked for.
    live.sync(&p);
    assert_eq!(live.rack.trouble().len(), 1);
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 7, value: 0.0 }]);
    live.rack.close(owner);
    live.sync(&p);
    assert_eq!(live.rack.trouble().len(), 0);
    near(live.listen(5), 0.5);
    // One that never answers is ended as well.
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 7, value: 6.0 }]);
    live.sync(&p);
    near(live.listen(5), 0.5);
    let end = Instant::now() + Duration::from_secs(20);
    while !live.rack.watch() {
        assert!(Instant::now() < end, "the hang went unnoticed");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(live.rack.trouble().get(&owner), Some(&Trouble::Failed("it stopped responding".into())));
}

fn exports_say_what_is_wrong(catalogue: &Arc<Catalogue>) {
    let error = |p: &Project| Rack::for_export(program(), catalogue.clone(), p, RATE, nothing).err().unwrap();
    let mut p = Project::default();
    effect(&mut p, None, "test.none");
    assert!(error(&p).contains("test.none is not on this computer"));
    // One that crashes on the settings it is given.
    let mut p = Project::default();
    let owner = effect(&mut p, None, "test.trouble");
    apply(&mut p, &[Command::SetPluginValue { owner, setting: 7, value: 1.0 }]);
    assert!(error(&p).contains("test.trouble does not work"));
    // And one that crashes halfway, which must not look like a finished export.
    let mut p = Project::default();
    let owner = effect(&mut p, None, "test.trouble");
    let target = Target::Plugin { owner, setting: 7, name: "Fault".into(), min: 0.0, max: 9.0, default: 0.0 };
    apply(&mut p, &[Command::AddAutomation { target, lane: None, start: 0, length: BAR }]);
    let clip = p.song.clips[0].clone();
    let Content::Automation(mut a) = clip.content.clone() else { panic!("{clip:?}") };
    a.points = vec![Point { tick: BAR / 2, value: 0.0 }, Point { tick: BAR / 2 + 1, value: 1.0 / 9.0 }];
    apply(&mut p, &[Command::SetClip { clip: Clip { content: Content::Automation(a), ..clip } }]);
    let rack = Rack::for_export(program(), catalogue.clone(), &p, RATE, nothing).unwrap();
    render_offline(plan(&p, Scene::Song, &rack), RATE, 1);
    assert!(rack.failed());
}
