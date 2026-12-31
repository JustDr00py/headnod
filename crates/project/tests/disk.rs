use model::{Command, Project};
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
    let about = |skip| Recording { rate: 1000, skip, start: 3840, pass: Some((7680, 4.0)) };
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
    run.keep_recording(1, &Recording { rate: 1000, skip: 0, start: 0, pass: None }, &[[0.5; 2]; 100]).unwrap();
    run.end_recording().unwrap();
    drop(run);
    let (_run, found) = Recovery::start(root.path()).unwrap();
    assert_eq!((found.len(), found[0].recording.is_none()), (1, true));
}
