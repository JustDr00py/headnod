use model::{Command, Project};
use project::*;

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
    let p = kit_project(&mut bank);
    save(dir.path(), &p, &bank).unwrap();
    let mut fresh = Bank::default();
    let (loaded, missing) = load(dir.path(), &mut fresh).unwrap();
    assert_eq!(loaded, p);
    assert!(missing.is_empty());
    for r in p.channels.iter().filter_map(|c| c.sample.as_ref()) {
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
