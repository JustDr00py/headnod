use model::*;
use proptest::prelude::*;

fn command() -> impl Strategy<Value = Command> {
    let id = 0u64..12;
    prop_oneof![
        (0.0f64..500.0).prop_map(|bpm| Command::SetTempo { bpm }),
        "[a-z]{1,5}".prop_map(|name| Command::AddChannel { name, sample: None }),
        id.clone().prop_map(|channel| Command::RemoveChannel { channel }),
        (id.clone(), -1.0f32..3.0).prop_map(|(channel, gain)| Command::SetChannelGain { channel, gain }),
        (id.clone(), proptest::option::of(id.clone())).prop_map(|(channel, track)| Command::RouteChannel { channel, track }),
        id.clone().prop_map(|pattern| Command::DuplicatePattern { pattern }),
        id.clone().prop_map(|pattern| Command::RemovePattern { pattern }),
        (0usize..8, id.clone(), 0u32..9000, 0u32..9000).prop_map(|(lane, pattern, start, length)| Command::AddClip { lane, pattern, start, length }),
        id.clone().prop_map(|clip| Command::MakeUnique { clip }),
        id.clone().prop_map(|clip| Command::RemoveClip { clip }),
        (id.clone(), id, 0u32..32, proptest::option::of(0.0f32..1.2))
            .prop_map(|(pattern, channel, step, velocity)| Command::SetStep { pattern, channel, step, velocity }),
    ]
}

proptest! {
    #[test]
    fn undo_and_redo_restore_every_state(commands in proptest::collection::vec(command(), 0..60)) {
        let mut h = History::default();
        let mut states = vec![h.project().clone()];
        for c in commands {
            let before = h.project().clone();
            match h.apply(c, false) {
                Ok(()) => states.push(h.project().clone()),
                Err(_) => prop_assert_eq!(h.project(), &before),
            }
        }
        for s in states.iter().rev().skip(1) {
            prop_assert!(h.undo());
            prop_assert_eq!(h.project(), s);
        }
        prop_assert!(!h.undo());
        for s in states.iter().skip(1) {
            prop_assert!(h.redo());
            prop_assert_eq!(h.project(), s);
        }
    }

    #[test]
    fn commands_survive_json(c in command()) {
        let json = serde_json::to_string(&c).unwrap();
        prop_assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), c);
    }
}

#[test]
fn adding_a_sound_routes_it_and_removing_it_cleans_up() {
    let mut p = Project::default();
    p.apply(&Command::AddChannel { name: "Kick".into(), sample: None }).unwrap();
    assert_eq!(p.channels[0].track, Some(p.mixer.tracks[0].id));
    let channel = p.channels[0].id;
    p.apply(&Command::RemoveChannel { channel }).unwrap();
    assert!(p.channels.is_empty() && p.mixer.tracks.is_empty());
}

#[test]
fn a_drag_is_one_undo_step() {
    let mut h = History::default();
    for bpm in [121.0, 122.0, 123.0] {
        h.apply(Command::SetTempo { bpm }, true).unwrap();
    }
    h.end_gesture();
    h.undo();
    assert_eq!(h.project().tempo, 120.0);
}

#[test]
fn nan_is_rejected() {
    assert!(Project::default().apply(&Command::SetTempo { bpm: f64::NAN }).is_err());
    assert!(Project::default().apply(&Command::SetSwing { amount: f32::NAN }).is_err());
}

#[test]
fn synth_settings_are_checked_and_older_files_still_load() {
    let mut p = Project::default();
    p.apply(&Command::AddSynth { name: "Synth".into(), synth: Synth::default() }).unwrap();
    let channel = p.channels[0].id;
    let before = p.clone();
    for bad in [Synth { attack: 0.0, ..Synth::default() }, Synth { cutoff: f32::NAN, ..Synth::default() }] {
        assert!(p.apply(&Command::SetSynth { channel, synth: bad }).is_err());
    }
    assert_eq!(p, before);
    let mut json = serde_json::to_value(&p).unwrap();
    json["channels"][0].as_object_mut().unwrap().remove("synth");
    assert_eq!(serde_json::from_value::<Project>(json).unwrap().channels[0].synth, None);
}

#[test]
fn a_unique_clip_no_longer_shares_notes() {
    let mut p = Project::default();
    p.apply(&Command::AddChannel { name: "Kick".into(), sample: None }).unwrap();
    let channel = p.channels[0].id;
    for start in [0, BAR] {
        p.apply(&Command::AddClip { lane: 0, pattern: 1, start, length: BAR }).unwrap();
    }
    p.apply(&Command::MakeUnique { clip: p.song.clips[1].id }).unwrap();
    let copy = p.song.clips[1].pattern;
    p.apply(&Command::SetStep { pattern: copy, channel, step: 0, velocity: Some(1.0) }).unwrap();
    assert!(p.pattern(1).unwrap().notes.get(&channel).is_none_or(|n| n.is_empty()));
    assert_eq!(p.pattern(copy).unwrap().notes[&channel].len(), 1);
    p.apply(&Command::RemovePattern { pattern: copy }).unwrap();
    assert_eq!(p.song.clips.len(), 1);
}

#[test]
fn copies_get_their_own_names() {
    let mut p = Project::default();
    p.apply(&Command::DuplicatePattern { pattern: 1 }).unwrap();
    p.apply(&Command::DuplicatePattern { pattern: p.patterns[1].id }).unwrap();
    let mut names: Vec<_> = p.patterns.iter().map(|p| p.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Pattern 1", "Pattern 1 · 2", "Pattern 1 · 3"]);
}
