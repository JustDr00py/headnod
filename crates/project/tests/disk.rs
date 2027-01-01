use model::{Command, Project, SampleRef};
use project::*;
use std::path::Path;

fn kit_project(bank: &mut Bank) -> Project {
    let mut p = Project::default();
    for (name, s) in dsp::kit::starter() {
        p.apply(&Command::AddChannel { name: name.into(), sample: Some(bank.add(name, s)) }).unwrap();
    }
    p.apply(&Command::SetTempo { bpm: 101.45148609388707 }).unwrap();
    p
}

#[test]
fn round_trip_is_exact() {
    let dir = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let mut p = kit_project(&mut bank);
    let sample = bank.add("Top", dsp::Sample { rate: 44_100, frames: vec![[0.25, -0.5]; 9] });
    p.apply(&model::Command::AddLayer { channel: p.channels[0].id, sample }).unwrap();
    save(dir.path(), &p, &bank).unwrap();
    let mut fresh = Bank::default();
    let (loaded, missing) = load(dir.path(), &mut fresh).unwrap();
    assert_eq!(loaded, p);
    assert!(missing.is_empty());
    for (r, _) in p.channels.iter().flat_map(|c| c.samples()) {
        assert!(bank.get(&r.hash).is_some());
        assert_eq!(fresh.get(&r.hash), bank.get(&r.hash));
    }
}

#[test]
fn a_missing_sample_is_reported_and_the_rest_loads() {
    let dir = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let p = kit_project(&mut bank);
    save(dir.path(), &p, &bank).unwrap();
    let gone = p.channels[0].sample.as_ref().unwrap();
    std::fs::remove_file(dir.path().join(format!("samples/{}.wav", gone.hash))).unwrap();
    let (loaded, missing) = load(dir.path(), &mut Bank::default()).unwrap();
    assert_eq!((loaded, missing), (p, vec!["Kick".to_string()]));
}

#[test]
fn unsafe_and_newer_projects_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let mut p = kit_project(&mut bank);
    let write = |p: &Project| std::fs::write(dir.path().join("project.json"), serde_json::to_vec(p).unwrap()).unwrap();
    p.channels[0].sample.as_mut().unwrap().hash = "../../secret".into();
    write(&p);
    assert!(matches!(load(dir.path(), &mut bank), Err(Error::BadReference)));
    p.format_version = 99;
    write(&p);
    assert!(matches!(load(dir.path(), &mut bank), Err(Error::TooNew(99))));
}

#[test]
fn a_project_with_a_missing_sample_can_still_be_saved() {
    let dir = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let p = kit_project(&mut bank);
    // Nothing is in this bank, as if every file had been lost.
    save(dir.path(), &p, &Bank::default()).unwrap();
    let (loaded, missing) = load(dir.path(), &mut Bank::default()).unwrap();
    assert_eq!((loaded, missing.len()), (p.clone(), p.channels.len()));
}

#[test]
fn unsaved_work_is_found_after_a_crash_and_only_then() {
    let root = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let p = kit_project(&mut bank);
    let (mut run, found) = Recovery::start(root.path()).unwrap();
    assert!(found.is_empty());
    run.keep(&p, Some(Path::new("/music/Beat")), &bank).unwrap();
    // Another window opened meanwhile must not take work that is still in use.
    let (other, found) = Recovery::start(root.path()).unwrap();
    assert!(found.is_empty());
    other.finish().unwrap();
    // Dropping without finishing is what a crash leaves behind.
    drop(run);
    let (run, mut found) = Recovery::start(root.path()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((&found[0].project, found[0].path.as_deref()), (&p, Some(Path::new("/music/Beat"))));
    // Only one window is offered it.
    let (third, others) = Recovery::start(root.path()).unwrap();
    assert!(others.is_empty());
    third.finish().unwrap();
    let mut fresh = Bank::default();
    let work = found.remove(0);
    work.load(&mut fresh).unwrap();
    for r in p.channels.iter().filter_map(|c| c.sample.as_ref()) {
        assert_eq!(fresh.get(&r.hash), bank.get(&r.hash));
    }
    work.delete().unwrap();
    run.finish().unwrap();
    assert!(Recovery::start(root.path()).unwrap().1.is_empty());
}

#[test]
fn saved_work_is_not_offered_after_a_crash() {
    let root = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let p = kit_project(&mut bank);
    let (mut run, _) = Recovery::start(root.path()).unwrap();
    run.keep(&p, None, &bank).unwrap();
    run.clear().unwrap();
    drop(run);
    assert!(Recovery::start(root.path()).unwrap().1.is_empty());
}

#[test]
fn unreadable_unsaved_work_is_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("7/unsaved.json");
    std::fs::create_dir(root.path().join("7")).unwrap();
    std::fs::write(&file, "half a fi").unwrap();
    assert!(Recovery::start(root.path()).unwrap().1.is_empty());
    assert!(file.exists());
}

#[test]
fn versions_return_the_project_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let first = kit_project(&mut bank);
    let mut second = first.clone();
    second.apply(&Command::RemoveChannel { channel: first.channels[0].id }).unwrap();
    for (p, name) in [(&first, None), (&first, None), (&second, Some("No kick"))] {
        save(dir.path(), p, &bank).unwrap();
        add_version(dir.path(), p, name).unwrap();
    }
    let list = versions(dir.path()).unwrap();
    // Saving twice without changes makes one version.
    assert_eq!(list.iter().map(|v| v.name.as_deref()).collect::<Vec<_>>(), [Some("No kick"), None]);
    let mut fresh = Bank::default();
    assert_eq!(load_version(dir.path(), &list[1].id, &mut fresh).unwrap(), first);
    assert!(fresh.get(&first.channels[0].sample.as_ref().unwrap().hash).is_some());
    assert!(matches!(load_version(dir.path(), "../project", &mut fresh), Err(Error::BadReference)));
}

#[test]
fn a_recording_in_progress_survives_a_crash() {
    let root = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let p = kit_project(&mut bank);
    let about = |skip| Recording { rate: 1000, skip, start: 3840, pass: Some((7680, 4.0)), punch: Some((7, 3840, 7680)) };
    let sound = |from: usize, to: usize| (from..to).map(|i| [i as f32, -(i as f32)]).collect::<Vec<_>>();
    let (mut run, _) = Recovery::start(root.path()).unwrap();
    run.keep(&p, None, &bank).unwrap();
    // One that ended, which the next one replaces even if nobody said that it had ended.
    run.keep_recording(1, &about(0), &sound(0, 900)).unwrap();
    assert_eq!((run.recorded(1), run.recorded(2)), (900, 0));
    run.keep_recording(2, &about(5), &sound(0, 300)).unwrap();
    // The timing gets more exact as the recording goes on.
    run.keep_recording(2, &about(100), &sound(300, 600)).unwrap();
    drop(run);
    // The crash cut the last frame in half.
    let file = std::fs::read_dir(root.path()).unwrap().flatten().map(|e| e.path().join("recording.raw")).find(|p| p.exists()).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    std::fs::write(&file, &bytes[..bytes.len() - 3]).unwrap();
    let (_run, mut found) = Recovery::start(root.path()).unwrap();
    let work = found.remove(0);
    assert_eq!((work.recording.clone(), work.recorded_seconds()), (Some(about(100)), Some(0.499)));
    assert_eq!(work.sound().unwrap(), sound(0, 599));
}

#[test]
fn a_finished_recording_is_not_offered_again() {
    let root = tempfile::tempdir().unwrap();
    let mut bank = Bank::default();
    let p = kit_project(&mut bank);
    let (mut run, _) = Recovery::start(root.path()).unwrap();
    run.keep(&p, None, &bank).unwrap();
    run.keep_recording(1, &Recording { rate: 1000, skip: 0, start: 0, pass: None, punch: None }, &[[0.5; 2]; 100]).unwrap();
    run.end_recording().unwrap();
    drop(run);
    let (_run, found) = Recovery::start(root.path()).unwrap();
    assert_eq!((found.len(), found[0].recording.is_none()), (1, true));
}

fn wav(path: &Path, frames: &[f32]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    project::write_wav(path, &dsp::Sample { rate: 48_000, frames: frames.iter().map(|x| [*x; 2]).collect() }).unwrap();
}

#[test]
fn sfz_files_are_understood() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    wav(&at("Samples/Close Mic/c4 soft.wav"), &[0.5; 100]);
    wav(&at("Samples/loud.wav"), &[1.0; 100]);
    std::fs::write(at("part.sfzh"), "<region> sample=LOUD.wav key=$LOW lovel=100 // the same folder\n").unwrap();
    // Backslashes, other capitals, spaces, comments, defines, inheritance and note names.
    let text = r#"<control> default_path=samples\ set_cc20=127 label_key36=Kick note_offset=0
#define $LOW 36
#define $LOWER 24 #define $V 99
/* a comment
   <region> sample=nothing.wav */
<global> ampeg_release=0.5 volume=-6 tune=-10
<group> lokey=c4 hikey=c5 pitch_keycenter=c4 pan=-100
<region> sample=Close Mic\c4 soft.wav hivel=$V volume=0 loop_mode=loop_continuous loop_start=10 loop_end=19
<region> sample=loud.wav key=c#5 amplitude_oncc20=50 seq_length=2 seq_position=2 cutoff=500 lfo1_freq=3
<region> sample=loud.wav key=1 amplitude_oncc21=50
<region> sample=loud.wav key=2 locc21=64
<region> sample=loud.wav key=3 trigger=release
<region> sample=gone.wav key=4
<group> key=$LOWER off_by=3 group=2 loop_mode=one_shot
<region> sample=loud.wav end=49 offset=10 transpose=1
#include "part.sfzh"
"#;
    std::fs::write(at("Test.sfz"), text).unwrap();
    let i = project::read_instrument(&at("Test.sfz")).unwrap();
    let r = i.regions();
    assert_eq!(r.iter().map(|r| r.keys).collect::<Vec<_>>(), [(60, 72), (73, 73), (24, 24), (36, 36)]);
    let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} instead of {b}");
    assert_eq!((r[0].center, r[0].velocities, r[0].pan, r[0].tune, r[0].repeat), (60.0, (0, 99), -1.0, -10.0, (10, 20)));
    near(r[0].gain, 1.0);
    near(r[0].envelope.release, 0.5);
    near(r[1].gain, 0.5 * 10f32.powf(-6.0 / 20.0));
    assert_eq!((r[1].center, r[1].round, r[1].filter.unwrap().cutoff), (60.0, (2, 1), 500.0));
    assert_eq!((r[2].from, r[2].to, r[2].one_shot, r[2].tune, r[2].center), (10, 50, true, 90.0, 24.0));
    assert_eq!((r[2].group, r[2].ended_by, r[2].cut), (2, 3, true));
    assert_eq!((r[3].velocities, r[3].one_shot), ((100, 127), true));
    assert_eq!(i.labels[&36], "Kick");
    assert_eq!(i.skipped, ["recordings that are missing or damaged", "sounds of keys being let go", "vibrato and tremolo"]);

    // Broken files say why, and never run on.
    for (text, why) in [
        ("#include \"Loop.sfz\"", "include each other"),
        ("#include \"none.sfz\"", "missing"),
        ("hello <", "nothing"),
        ("<region> sample=gone.wav", "missing"),
    ] {
        std::fs::write(at("Loop.sfz"), text).unwrap();
        let e = project::read_instrument(&at("Loop.sfz")).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
    }
}

#[test]
fn a_project_finds_its_instrument_again() {
    let dir = tempfile::tempdir().unwrap();
    let sfz = dir.path().join("Kit.sfz");
    wav(&dir.path().join("hit.wav"), &[1.0; 10]);
    std::fs::write(&sfz, "<region> sample=hit.wav key=36").unwrap();
    let mut p = Project::default();
    let instrument = model::Instrument { path: sfz.to_string_lossy().into(), name: "Kit".into(), key: 36 };
    p.apply(&model::Command::AddInstrument { instrument }).unwrap();
    let place = dir.path().join("Beat");
    save(&place, &p, &Bank::default()).unwrap();
    let mut bank = Bank::default();
    assert_eq!(load(&place, &mut bank).unwrap(), (p.clone(), vec![]));
    assert!(bank.instrument(&sfz.to_string_lossy()).is_some());
    std::fs::remove_file(&sfz).unwrap();
    assert_eq!(load(&place, &mut Bank::default()).unwrap(), (p, vec!["Kit".to_string()]));
}

#[test]
fn flac_files_are_read() {
    let s = read_audio(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tone.flac")).unwrap();
    assert_eq!((s.rate, s.frames.len()), (44_100, 2205));
    // A 441 Hz sine at half volume, so its first peak is 25 frames in.
    assert!((s.frames[25][0] - 0.5).abs() < 0.01 && (s.frames[75][1] + 0.5).abs() < 0.01);
}

#[test]
fn library_instruments_are_found_wherever_the_library_is() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("kit")).unwrap();
    wav(&dir.path().join("kit/hit.wav"), &[1.0; 10]);
    std::fs::write(dir.path().join("kit/Kit.sfz"), "<region> sample=hit.wav key=36").unwrap();
    project::set_library(dir.path().into());
    // Plain sounds in the library are found as well.
    let hit = dsp::Sample { rate: 48_000, frames: vec![[0.5, 0.5]; 9] };
    write_wav(&dir.path().join("hit.wav"), &hit).unwrap();
    assert_eq!(read_audio(Path::new("library:/hit.wav")).unwrap(), hit);
    assert_eq!(project::read_instrument(Path::new("library:/kit/Kit.sfz")).unwrap().usual_key(), 36);
    assert!(project::read_instrument(Path::new("library:/other/Kit.sfz")).is_err());
}

#[test]
fn built_in_sounds_are_clean() {
    let names = built_in();
    assert_eq!(names.len(), 20);
    for name in &names {
        let s = read_audio(Path::new(&format!("library:/built-in/{name}"))).unwrap();
        let peak = |f: &[[f32; 2]]| f.as_flattened().iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((0.3..1.0).contains(&peak(&s.frames)), "{name}");
        // Neither a click at the end nor a late start.
        assert!(peak(&s.frames[s.frames.len() - 2..]) < 0.002, "{name}");
        assert!(name.starts_with("Synth") || peak(&s.frames[..s.rate as usize / 200]) > 0.1 * peak(&s.frames), "{name}");
    }
    assert!(read_audio(Path::new("library:/built-in/Nothing")).is_err());
    // New projects use the recordings, not the stand-ins.
    let mut bank = Bank::default();
    let p = starter(&mut bank).unwrap();
    let kick = bank.get(&p.channels[0].sample.as_ref().unwrap().hash).unwrap();
    assert_eq!(*kick, read_audio(Path::new("library:/built-in/Kick")).unwrap());
}

#[test]
fn old_eqs_sound_the_same() {
    // As format 1 stored it: three bands, each with its own range.
    let mut p = Project::default();
    p.apply(&Command::AddEffect { track: None, kind: model::EffectKind::Eq }).unwrap();
    let effect = p.mixer.effects[0].id;
    let target = |name: &str| model::Target::Effect { effect, kind: model::EffectKind::Eq, name: name.into() };
    for name in ["gain2", "freq1"] {
        p.apply(&Command::AddAutomation { target: target(name), lane: None, start: 0, length: 3840 }).unwrap();
    }
    let mut json = serde_json::to_value(&p).unwrap();
    json["format_version"] = 1.into();
    json["mixer"]["effects"][0]["values"] = serde_json::json!({ "low": 6.0, "low_freq": 200.0, "mid": -3.0, "mid_freq": 1500.0, "high": 0.0 });
    for (i, name) in ["mid", "low_freq"].into_iter().enumerate() {
        let a = &mut json["song"]["clips"][i]["automation"];
        a["target"]["name"] = name.into();
        a["points"][0]["value"] = 0.0.into();
        a["points"][1]["value"] = 1.0.into();
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("project.json"), json.to_string()).unwrap();
    let (new, _) = load(dir.path(), &mut Bank::default()).unwrap();
    let v = &new.mixer.effects[0].values;
    let get = |n: &str| v[n];
    assert_eq!([get("gain1"), get("freq1"), get("gain2"), get("freq2"), get("gain3"), get("freq3")], [6.0, 200.0, -3.0, 1500.0, 0.0, 7000.0]);
    assert_eq!((v.len(), new.format_version), (48, model::FORMAT_VERSION));
    for (clip, name, ends) in [(0, "gain2", [-18.0, 18.0]), (1, "freq1", [40.0, 400.0])] {
        let model::Content::Automation(a) = &new.song.clips[clip].content else { panic!() };
        assert_eq!(a.target, target(name));
        for (point, wanted) in a.points.iter().zip(ends) {
            assert!((a.target.from_position(point.value) - wanted).abs() < 0.001 * wanted.abs(), "{name} is {}", a.target.from_position(point.value));
        }
    }
}

/// A SoundFont with a two-key instrument in bank 0, program 5, and a drum kit made from the same sound.
fn soundfont() -> Vec<u8> {
    let name = |n: &str, size: usize| { let mut b = n.as_bytes().to_vec(); b.resize(size, 0); b };
    let words = |w: &[i32]| w.iter().flat_map(|w| (*w as u16).to_le_bytes()).collect::<Vec<u8>>();
    let part = |id: &str, data: Vec<u8>| [id.as_bytes(), &(data.len() as u32).to_le_bytes(), &data].concat();
    let list = |id: &str, parts: Vec<Vec<u8>>| part("LIST", [id.as_bytes(), &parts.concat()].concat());
    // 100 frames of half volume, then 100 of silence, then the 46 that the format wants after a sound.
    let sound: Vec<u8> = (0..246).flat_map(|i| (if i < 100 { 16_384i16 } else { 0 }).to_le_bytes()).collect();
    let preset = |n, program, bank, bag| [name(n, 20), words(&[program, bank, bag, 0, 0, 0, 0, 0, 0])].concat();
    let sample = |n, start: u32, end: u32| [
        name(n, 20), [start, end, start + 10, start + 90, 24_000].iter().flat_map(|x| x.to_le_bytes()).collect(), vec![62, 256u32.wrapping_sub(7) as u8], words(&[0, 1]),
    ].concat();
    let range = |a: i32, b: i32| a | b << 8;
    let presets = [preset("Kit", 0, 128, 1), preset("Soft Keys", 5, 0, 0), preset("EOP", 0, 0, 2)].concat();
    // The first is listed after the second, so its zones have to be put in order by their own numbers.
    let presets = [&presets[38..76], &presets[..38], &presets[76..]].concat();
    let instrument_settings = words(&[
        // For all zones: a release of one second, and quieter by 10 dB as it is played.
        38, 0, 48, 250,
        // Low keys, looped, on the left, an octave down.
        43, range(0, 60), 17, -500, 54, 1, 51, -12, 53, 0,
        // High keys: another root, a fixed volume, a filter that opens, a class, and starting later.
        43, range(61, 127), 58, 70, 8, 6900, 11, 2400, 7, -600, 29, 500, 57, 3, 0, 20, 53, 0,
        // Both instruments' last zone has a sound that is not there.
        53, 9,
    ]);
    let settings = list("pdta", vec![
        part("phdr", presets),
        part("pbag", words(&[0, 0, 2, 0, 3, 0])),
        part("pmod", vec![0; 10]),
        part("pgen", words(&[52, 25, 41, 0, 41, 0, 0, 0])),
        part("inst", [name("I", 20), words(&[0]), name("EOI", 20), words(&[4])].concat()),
        part("ibag", words(&[0, 0, 2, 0, 7, 0, 16, 1, 17, 1])),
        // Soft notes are duller.
        part("imod", [words(&[0x102, 8, -2400, 0, 0]), vec![0; 10]].concat()),
        part("igen", [instrument_settings, words(&[0, 0])].concat()),
        part("shdr", [sample("Tone", 0, 200), sample("EOS", 0, 0)].concat()),
    ]);
    let body = [b"sfbk".to_vec(), list("INFO", vec![part("ifil", words(&[2, 1]))]), list("sdta", vec![part("smpl", sound)]), settings].concat();
    part("RIFF", body)
}

#[test]
fn soundfonts_are_understood() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Set.SF2");
    let whole = soundfont();
    std::fs::write(&file, &whole).unwrap();
    let programs = project::programs(&file).unwrap();
    assert_eq!(programs.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect::<Vec<_>>(), [("000-005", "Soft Keys"), ("128-000", "Kit")]);
    assert_eq!(project::instrument_path(&file).unwrap(), Some(file.join("000-005")));
    assert_eq!(project::soundfont(&file.join("000-005")), Some(file.clone()));

    let i = project::read_instrument(&file.join("000-005")).unwrap();
    let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3 * b.abs().max(1.0), "{a} instead of {b}");
    let [low, high] = i.regions() else { panic!("{} regions", i.regions().len()) };
    assert_eq!((i.name.as_deref(), i.usual_key(), low.sample.rate, low.sample.frames.len()), (Some("Soft Keys"), 60, 24_000, 200));
    near(low.sample.frames[50][1], 0.5);
    // The preset adds 25 cents, and the recording is 7 flat.
    assert_eq!((low.keys, low.center, low.tune, low.pan, low.repeat), ((0, 60), 62.0, -1200.0 + 25.0 - 7.0, -1.0, (10, 90)));
    assert_eq!((low.looping, high.looping), (dsp::instrument::Looping::Always, dsp::instrument::Looping::Never));
    near(low.gain, 10f32.powf(-0.5) * std::f32::consts::FRAC_1_SQRT_2);
    near(low.envelope.release, 0.695);
    assert_eq!((high.keys, high.center, high.from, high.to, high.group, high.ended_by), ((61, 127), 70.0, 20, 200, 3, 3));
    let f = high.filter.unwrap();
    near(f.cutoff, 110.0);
    near(f.by_velocity, 2400.0);
    near(f.sweep.unwrap().envelope.sustain, 0.5);
    let b = high.bend.unwrap();
    assert_eq!((b.cents, b.envelope, low.bend), (-600.0, f.sweep.unwrap().envelope, None));
    assert_eq!(i.skipped, Vec::<String>::new());

    // One that was only heard is forgotten, but not while it plays.
    let mut bank = Bank::default();
    bank.add_instrument("a", i);
    let playing = bank.instrument("a");
    assert!(!bank.forget_instrument("a") && bank.instrument("a").is_some());
    drop(playing);
    assert!(bank.forget_instrument("a") && bank.instrument("a").is_none());

    let kit = project::read_instrument(&file.join("128-000")).unwrap();
    assert_eq!((kit.usual_key(), kit.labels[&38].as_str()), (36, "Snare"));
    assert!(project::read_instrument(&file.join("000-006")).unwrap_err().to_string().contains("does not have"));

    // Damage anywhere is an error or a missing sound, never a crash.
    for cut in (0..whole.len()).step_by(7) {
        std::fs::write(&file, &whole[..cut]).unwrap();
        let _ = project::read_instrument(&file);
    }
    for at in 0..whole.len() {
        let mut bad = whole.clone();
        bad[at] ^= 0xff;
        std::fs::write(&file, &bad).unwrap();
        let _ = project::read_instrument(&file.join("000-005"));
    }
}

#[test]
fn what_plugins_saved_travels_with_the_project() {
    let dir = std::env::temp_dir().join(format!("states-{}", std::process::id()));
    let mut bank = Bank::default();
    let mut p = Project::default();
    p.apply(&Command::AddPluginChannel { id: "test.synth".into(), name: "Synth".into() }).unwrap();
    let owner = p.channels[0].id;
    let hash = bank.add_state((*b"a preset").into());
    p.apply(&Command::SetPluginState { owner, state: Some(hash.clone()), values: [(3, 0.5)].into() }).unwrap();
    project::save(&dir, &p, &bank).unwrap();
    let mut other = Bank::default();
    assert_eq!(project::load(&dir, &mut other).unwrap(), (p.clone(), vec![]));
    assert_eq!(dsp::Sounds::state(&&other, &hash).as_deref(), Some(&b"a preset"[..]));
    // One that was damaged is left out, and named.
    std::fs::write(dir.join(format!("plugins/{hash}.state")), "something else").unwrap();
    let mut other = Bank::default();
    assert_eq!(project::load(&dir, &mut other).unwrap().1, ["settings of Synth"]);
    assert!(!other.has_state(&hash));
    // Hashes are file names, which must stay inside the folder.
    p.apply(&Command::SetPluginState { owner, state: Some("../../secret".into()), values: Default::default() }).unwrap();
    project::save(&dir, &p, &bank).unwrap();
    assert!(project::load(&dir, &mut other).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_original_of_a_changed_sound_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let sound = |x: f32| dsp::Sample { rate: 48_000, frames: vec![[x; 2]; 100] };
    let mut bank = Bank::default();
    let original = bank.add("Loop", sound(0.1));
    let changed = bank.add("Loop", sound(0.2));
    let made = Some(Box::new(model::Made { from: original.hash.clone(), edit: model::Edit { reverse: true, ..model::Edit::default() }, ticks: None }));
    let mut p = Project::default();
    p.apply(&model::Command::AddChannel { name: "Loop".into(), sample: Some(SampleRef { made, ..changed.clone() }) }).unwrap();
    let path = dir.path().join("song");
    save(&path, &p, &bank).unwrap();
    let mut read = Bank::default();
    let (opened, missing) = load(&path, &mut read).unwrap();
    assert_eq!((opened, missing.len()), (p, 0));
    assert!(read.get(&original.hash).is_some() && read.get(&changed.hash).is_some());
}

#[test]
fn compressed_files_hold_the_song() {
    let dir = tempfile::tempdir().unwrap();
    let frames = (0..96_000).map(|i| { let t = i as f32 / 48_000.0 * std::f32::consts::TAU; [0.6 * (t * 220.0).sin(), 0.4 * (t * 331.0).sin()] }).collect();
    let song = dsp::Sample { rate: 48_000, frames };
    let (wav, flac, mp3) = (dir.path().join("a.wav"), dir.path().join("a.flac"), dir.path().join("a.mp3"));
    export_wav(&wav, &song).unwrap();
    export_flac(&flac, &song, &Tags::default()).unwrap();
    export_mp3(&mp3, &song, &Tags::default()).unwrap();
    let (a, b) = (read_audio(&wav).unwrap(), read_audio(&flac).unwrap());
    assert_eq!((a.rate, a.frames.len()), (b.rate, b.frames.len()));
    assert!(a.frames.iter().zip(&b.frames).all(|(a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) < 1e-6), "FLAC loses nothing");
    let size = |p: &Path| std::fs::metadata(p).unwrap().len();
    assert!(size(&flac) < size(&wav) * 3 / 4);
    // Two seconds of 320 kbit/s.
    assert!((70_000..95_000).contains(&size(&mp3)), "{}", size(&mp3));
    let c = read_audio(&mp3).unwrap();
    assert!((96_000..100_000).contains(&c.frames.len()), "{}", c.frames.len());
    // MP3 starts a little late. Where it fits best, it sounds the same.
    let apart = |late: usize| (20_000..40_000).map(|i| (c.frames[i + late][0] - song.frames[i][0]).powi(2)).sum::<f32>() / 20_000.0;
    let best = (0..2400).map(apart).fold(f32::MAX, f32::min);
    assert!(best.sqrt() < 0.01, "{}", best.sqrt());
}

#[test]
fn loud_noise_does_not_blow_up_a_flac() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = 1u32;
    let mut noise = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as f32 / u32::MAX as f32 * 2.0 - 1.0 };
    // From full level to silence, with a last block that is short.
    let frames = (0..50_001).map(|i| { let level = (1.0 - i as f32 / 45_000.0).max(0.0).powi(3); [noise() * level, noise() * level] }).collect();
    let song = dsp::Sample { rate: 48_000, frames };
    let (wav, flac) = (dir.path().join("a.wav"), dir.path().join("a.flac"));
    export_wav(&wav, &song).unwrap();
    export_flac(&flac, &song, &Tags::default()).unwrap();
    assert!(std::fs::metadata(&flac).unwrap().len() < std::fs::metadata(&wav).unwrap().len());
    assert!(read_audio(&wav).unwrap() == read_audio(&flac).unwrap(), "FLAC loses nothing");
}

#[test]
fn files_say_what_the_song_is_called() {
    let dir = tempfile::tempdir().unwrap();
    let song = dsp::Sample { rate: 48_000, frames: (0..9000).map(|i| [(i as f32 / 20.0).sin() * 0.3; 2]).collect() };
    let tags = Tags { title: " Nächte\nin 東京 ".into(), artist: "Björk 🎧".into() };
    let (flac, mp3) = (dir.path().join("a.flac"), dir.path().join("a.mp3"));
    for (path, write) in [(&flac, export_flac as fn(&Path, &dsp::Sample, &Tags) -> Result<(), Error>), (&mp3, export_mp3)] {
        write(path, &song, &Tags::default()).unwrap();
        let plain = (std::fs::read(path).unwrap(), read_audio(path).unwrap());
        write(path, &song, &tags).unwrap();
        assert!(read_audio(path).unwrap() == plain.1, "the sound stays the same");
        assert!(!plain.0.windows(3).any(|w| w == b"ID3"));
        assert!(std::fs::read(path).unwrap().len() > plain.0.len());
    }
    let has = |path: &Path, text: &[u8]| std::fs::read(path).unwrap().windows(text.len()).any(|w| w == text);
    let wide = |text: &str| text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    assert!(has(&flac, "TITLE=Nächte in 東京".as_bytes()) && has(&flac, "ARTIST=Björk 🎧".as_bytes()));
    assert!(has(&mp3, &wide("Nächte in 東京")) && has(&mp3, &wide("Björk 🎧")));
}

#[test]
fn levels_past_the_limit_are_cut_in_every_format() {
    let dir = tempfile::tempdir().unwrap();
    let loud = dsp::Sample { rate: 48_000, frames: vec![[3.0, -3.0]; 9000] };
    for (name, write) in [("a.wav", (|p, s, _| export_wav(p, s)) as fn(&Path, &dsp::Sample, &Tags) -> Result<(), Error>), ("a.flac", export_flac), ("a.mp3", export_mp3)] {
        write(&dir.path().join(name), &loud, &Tags::default()).unwrap();
        let read = read_audio(&dir.path().join(name)).unwrap();
        let peak = read.frames[4000..5000].iter().fold(0.0f32, |m, f| m.max(f[0]));
        assert!((0.0..1.2).contains(&peak), "{name}: {peak}");
    }
}
