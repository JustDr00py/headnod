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
        (id.clone(), " ?[a-z]{0,45}").prop_map(|(pattern, name)| Command::RenamePattern { pattern, name }),
        (id.clone(), " ?[a-z]{0,45}").prop_map(|(channel, name)| Command::RenameChannel { channel, name }),
        (id.clone(), " ?[a-z]{0,45}").prop_map(|(track, name)| Command::RenameTrack { track, name }),
        (0usize..8, id.clone(), 0u32..9000, 0u32..9000).prop_map(|(lane, pattern, start, length)| Command::AddClip { lane, pattern, start, length }),
        id.clone().prop_map(|clip| Command::MakeUnique { clip }),
        id.clone().prop_map(|clip| Command::RemoveClip { clip }),
        id.clone().prop_map(|track| Command::AddEffect { track: Some(track), kind: EffectKind::Filter }),
        id.clone().prop_map(|effect| Command::RemoveEffect { effect }),
        Just(Command::AddShared { name: "Room".into(), kind: EffectKind::Reverb }),
        id.clone().prop_map(|track| Command::RemoveShared { track }),
        (id.clone(), id.clone(), 0.0f32..1.2).prop_map(|(track, to, amount)| Command::SetSend { track, to, amount }),
        (id.clone(), any::<bool>()).prop_map(|(effect, later)| Command::MoveEffect { effect, later }),
        id.clone().prop_map(|clip| Command::RepeatClip { clip }),
        (id.clone(), 0u32..9000).prop_map(|(clip, at)| Command::SplitClip { clip, at }),
        (0u32..9000, 0u32..9000).prop_map(|(start, length)| audio(start, length, None)),
        (id.clone(), 0u32..9000).prop_map(|(track, start)| {
            Command::AddAutomation { target: Target::TrackGain { track }, lane: None, start, length: BAR }
        }),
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
    let Content::Pattern(copy) = p.song.clips[1].content else { panic!() };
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

fn audio(start: u32, length: u32, fit: Option<u32>) -> Command {
    let sample = SampleRef { hash: "a".into(), name: "Loop".into(), made: None };
    Command::AddAudio { name: "Loop".into(), sample, seconds: 4.0, fit, lane: None, start, length, track: None }
}

fn sound(c: &Clip) -> Audio {
    match &c.content {
        Content::Audio(a) => a.clone(),
        _ => panic!("not audio"),
    }
}

#[test]
fn audio_shares_one_track_and_leaves_with_its_last_clip() {
    let mut p = Project::default();
    p.apply(&audio(0, BAR, Some(BAR))).unwrap();
    p.apply(&audio(0, BAR, Some(BAR))).unwrap();
    assert_eq!((p.channels.len(), p.mixer.tracks.len()), (1, 1));
    assert_eq!(p.song.clips.iter().map(|c| c.lane).collect::<Vec<_>>(), [0, 1]);
    let track = p.mixer.tracks[0].id;
    p.apply(&Command::AddAutomation { target: Target::TrackGain { track }, lane: None, start: 0, length: BAR }).unwrap();
    for _ in 0..2 {
        p.apply(&Command::RemoveClip { clip: p.song.clips[0].id }).unwrap();
    }
    assert!(p.channels.is_empty() && p.mixer.tracks.is_empty() && p.song.clips.is_empty());
}

#[test]
fn a_split_continues_where_the_first_half_stops() {
    let mut p = Project::default();
    // Four seconds of audio over one bar, repeated twice: the cut lands half a bar into the repeat.
    p.apply(&audio(BAR, BAR * 2, Some(BAR))).unwrap();
    p.apply(&Command::SplitClip { clip: p.song.clips[0].id, at: BAR * 2 + BAR / 2 }).unwrap();
    let c = &p.song.clips;
    assert_eq!([(c[0].start, c[0].length), (c[1].start, c[1].length)], [(BAR, BAR * 3 / 2), (BAR * 5 / 2, BAR / 2)]);
    assert!((sound(&c[1]).offset - 2.0).abs() < 1e-9);
    // At 120 BPM a bar lasts two seconds.
    let mut p = Project::default();
    p.apply(&audio(0, BAR * 2, None)).unwrap();
    p.apply(&Command::SplitClip { clip: p.song.clips[0].id, at: BAR }).unwrap();
    assert!((sound(&p.song.clips[1]).offset - 2.0).abs() < 1e-9);
}

#[test]
fn failed_audio_edits_change_nothing() {
    let mut p = Project::default();
    p.apply(&audio(0, BAR, None)).unwrap();
    let before = p.clone();
    p.apply(&audio(MAX_SONG, BAR, None)).unwrap_err();
    p.apply(&Command::SplitClip { clip: p.song.clips[0].id, at: 1 }).unwrap_err();
    let mut clip = p.song.clips[0].clone();
    clip.content = Content::Audio(Audio { offset: f64::NAN, ..sound(&clip) });
    p.apply(&Command::SetClip { clip }).unwrap_err();
    assert_eq!(p, before);
}

#[test]
fn automation_is_linear_between_points_and_flat_outside_them() {
    let point = |tick, value| Point { tick, value };
    let a = Automation { target: Target::Master, points: vec![point(100, 0.0), point(200, 1.0)] };
    assert_eq!([0.0, 100.0, 150.0, 200.0, 900.0].map(|t| a.value_at(t)), [0.0, 0.0, 0.5, 1.0, 1.0]);
    let cutoff = Target::Synth { channel: 1, setting: SynthSetting::Cutoff };
    for v in [40.0, 1200.0, 18_000.0] {
        assert!((cutoff.from_position(cutoff.to_position(v)) / v - 1.0).abs() < 1e-3);
    }
}

#[test]
fn clips_read_back_the_same_and_older_files_still_load() {
    let old: Clip = serde_json::from_str(r#"{"id":5,"lane":0,"pattern":1,"start":0,"length":3840}"#).unwrap();
    assert_eq!(old.content, Content::Pattern(1));
    let mut p = Project::default();
    p.apply(&audio(0, BAR, Some(BAR))).unwrap();
    p.apply(&Command::AddAutomation { target: Target::Master, lane: None, start: 0, length: BAR }).unwrap();
    let text = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p);
}

#[test]
fn effects_are_checked_reordered_and_cleaned_up() {
    let mut p = Project::default();
    for name in ["Kick", "Bass"] {
        p.apply(&Command::AddChannel { name: name.into(), sample: None }).unwrap();
    }
    let [kick, bass] = [0, 1].map(|i| p.mixer.tracks[i].id);
    for kind in [EffectKind::Compressor, EffectKind::Filter] {
        p.apply(&Command::AddEffect { track: Some(bass), kind }).unwrap();
    }
    let [comp, filter] = [0, 1].map(|i| p.mixer.tracks[1].effects[i].id);
    p.apply(&Command::SetEffectKey { effect: comp, track: Some(kick) }).unwrap();
    let set = |name: &str, value| Command::SetEffect { effect: filter, name: name.into(), value };
    p.apply(&set("cutoff", 500.0)).unwrap();
    for bad in [set("cutoff", f32::NAN), set("cutoff", 1e6), set("nothing", 0.0)] {
        p.apply(&bad).unwrap_err();
    }
    let target = Target::Effect { effect: filter, kind: EffectKind::Filter, name: "cutoff".into() };
    assert_eq!(p.control(&target), Some(500.0));
    p.apply(&Command::AddAutomation { target, lane: None, start: 0, length: BAR }).unwrap();
    p.apply(&Command::MoveEffect { effect: filter, later: false }).unwrap();
    assert_eq!(p.mixer.tracks[1].effects.iter().map(|e| e.id).collect::<Vec<_>>(), [filter, comp]);
    let text = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p);
    p.apply(&Command::RemoveEffect { effect: filter }).unwrap();
    assert!(p.song.clips.is_empty());
    p.apply(&Command::RemoveChannel { channel: p.channels[0].id }).unwrap();
    assert_eq!(p.effect(comp).unwrap().key, None);
}

#[test]
fn replacing_the_whole_project_is_one_undo_step() {
    let mut h = History::new(Project::default());
    let before = h.project().clone();
    let after = Project { tempo: 70.0, ..Project::default() };
    h.replace(after.clone());
    assert_eq!(h.project(), &after);
    assert!(h.undo());
    assert_eq!(h.project(), &before);
    assert!(h.redo());
    assert_eq!(h.project(), &after);
}

#[test]
fn shared_effects_are_fed_by_plain_tracks_only() {
    let mut p = Project::default();
    p.apply(&Command::AddChannel { name: "Snare".into(), sample: None }).unwrap();
    let snare = p.mixer.tracks[0].id;
    for (name, kind) in [("Room", EffectKind::Reverb), ("Echo", EffectKind::Delay)] {
        p.apply(&Command::AddShared { name: name.into(), kind }).unwrap();
    }
    let [room, echo] = [1, 2].map(|i| p.mixer.tracks[i].id);
    // Only the reverb is added, because the track is heard directly as well.
    assert_eq!(p.mixer.tracks[1].effects[0].values["mix"], 1.0);
    let send = |track, to, amount| Command::SetSend { track, to, amount };
    p.apply(&send(snare, room, 0.4)).unwrap();
    for bad in [send(room, echo, 0.4), send(room, room, 0.4), send(snare, snare, 0.4), send(snare, room, f32::NAN), send(snare, 99, 0.1)] {
        p.apply(&bad).unwrap_err();
    }
    p.apply(&Command::RouteChannel { channel: p.channels[0].id, track: Some(room) }).unwrap_err();
    p.apply(&Command::RemoveShared { track: snare }).unwrap_err();
    p.apply(&Command::AddAutomation { target: Target::TrackSend { track: snare, to: room }, lane: None, start: 0, length: BAR }).unwrap();
    let text = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p);
    p.apply(&Command::RemoveShared { track: room }).unwrap();
    assert!(p.mixer.tracks[0].sends.is_empty() && p.song.clips.is_empty());
}

/// Three four-second takes of two bars at 120 BPM, the last of them cut short, playing the second.
fn takes() -> Project {
    let mut p = Project::default();
    let sample = SampleRef { hash: "t".into(), name: "Recording 1".into(), made: None };
    p.apply(&Command::AddTakes {
        name: "Recording 1".into(), sample, seconds: 10.0, take_seconds: 4.0, count: 3, take: 1, start: BAR, length: 2 * BAR, track: None,
    }).unwrap();
    p
}

fn parts(p: &Project, clip: usize) -> Vec<(f64, u32)> {
    sound(&p.song.clips[clip]).takes.unwrap().parts.iter().map(|p| (p.from, p.take)).collect()
}

#[test]
fn the_best_parts_of_takes_can_be_put_together() {
    let mut p = takes();
    let clip = p.song.clips[0].id;
    let mut pick = |take, from, to| {
        p.apply(&Command::UseTake { clip, take, from: BAR + from, to: BAR + to }).unwrap();
        parts(&p, 0)
    };
    assert_eq!(pick(0, BAR / 2, BAR), [(0.0, 1), (1.0, 0), (2.0, 1)]);
    assert_eq!(pick(2, BAR, 9 * BAR), [(0.0, 1), (1.0, 0), (2.0, 2)]);
    // Across a join, then up to one: no part is left that plays the same take as the one before it.
    assert_eq!(pick(2, BAR / 4, BAR), [(0.0, 1), (0.5, 2)]);
    assert_eq!(pick(0, 0, BAR / 4), [(0.0, 0), (0.5, 2)]);
    assert_eq!(pick(1, 0, 2 * BAR), [(0.0, 1)]);
    for (take, from, to) in [(3, 0, BAR), (0, BAR, BAR), (0, 0, BAR / 2)] {
        let command = Command::UseTake { clip, take, from, to };
        assert!(p.apply(&command).is_err(), "{command:?}");
    }
}

#[test]
fn a_clip_plays_the_chosen_takes_one_after_another() {
    let mut p = takes();
    let clip = p.song.clips[0].id;
    p.apply(&Command::UseTake { clip, take: 2, from: 2 * BAR, to: 3 * BAR }).unwrap();
    let pieces = |p: &Project, i: usize| {
        let c = &p.song.clips[i];
        sound(c).pieces(c.start, c.length, p.tempo).iter().map(|q| (q.start / BAR as f64, q.end / BAR as f64, q.from)).collect::<Vec<_>>()
    };
    assert_eq!(pieces(&p, 0), [(1.0, 2.0, 4.0), (2.0, 3.0, 10.0)]);
    // Splitting keeps what each half plays, and the halves can then choose takes of their own.
    p.apply(&Command::SplitClip { clip, at: BAR * 3 / 2 }).unwrap();
    assert_eq!(pieces(&p, 0), [(1.0, 1.5, 4.0)]);
    assert_eq!(pieces(&p, 1), [(1.5, 2.0, 5.0), (2.0, 3.0, 10.0)]);
    p.apply(&Command::UseTake { clip: p.song.clips[1].id, take: 0, from: BAR * 3 / 2, to: 2 * BAR }).unwrap();
    assert_eq!(pieces(&p, 0), [(1.0, 1.5, 4.0)]);
    assert_eq!(pieces(&p, 1), [(1.5, 2.0, 1.0), (2.0, 3.0, 10.0)]);
    // A longer clip is silent after its take instead of running on into the next one.
    let mut long = p.song.clips[1].clone();
    long.length = 4 * BAR;
    p.apply(&Command::SetClip { clip: long }).unwrap();
    assert!(pieces(&p, 1)[1].1 < 3.001);
}

#[test]
fn broken_takes_are_refused_and_good_ones_survive_saving() {
    let p = takes();
    let text = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p);
    let change = |f: &dyn Fn(&mut Audio)| {
        let mut clip = p.song.clips[0].clone();
        if let Content::Audio(a) = &mut clip.content {
            f(a);
        }
        p.clone().apply(&Command::SetClip { clip })
    };
    assert!(change(&|_| {}).is_ok());
    assert!(change(&|a| a.fit = Some(BAR)).is_err());
    assert!(change(&|a| a.offset = 5.0).is_err());
    for f in [
        (|t: &mut Takes| t.seconds = f64::NAN) as fn(&mut Takes),
        |t| t.count = 4,
        |t| t.count = 0,
        |t| t.parts.clear(),
        |t| t.parts[0].take = 3,
        |t| t.parts[0].from = 1.0,
        |t| t.parts.push(Part { from: 0.0, take: 1 }),
        |t| t.parts.push(Part { from: f64::NAN, take: 1 }),
    ] {
        assert!(change(&|a| f(a.takes.as_mut().unwrap())).is_err());
    }
}

#[test]
fn recordings_can_share_a_track() {
    let mut p = Project::default();
    let add = |p: &mut Project, hash: &str, track| {
        let sample = SampleRef { hash: hash.into(), name: hash.into(), made: None };
        p.apply(&Command::AddAudio { name: hash.into(), sample, seconds: 2.0, fit: None, lane: None, start: 0, length: BAR, track }).unwrap();
    };
    add(&mut p, "a", None);
    let track = p.mixer.tracks[0].id;
    add(&mut p, "b", Some(track));
    // One that is gone is as good as none.
    add(&mut p, "c", Some(999));
    assert_eq!(p.mixer.tracks.len(), 2);
    assert_eq!(p.channels.iter().map(|c| c.track == Some(track)).collect::<Vec<_>>(), [true, true, false]);
    p.apply(&Command::RemoveClip { clip: p.song.clips[0].id }).unwrap();
    assert_eq!(p.mixer.tracks[0].id, track, "still used by the second");
    p.apply(&Command::RemoveClip { clip: p.song.clips[0].id }).unwrap();
    assert!(p.track(track).is_none());
}

#[test]
fn replacing_a_sound_keeps_everything_else() {
    let mut p = Project::default();
    p.apply(&Command::AddSynth { name: "Bass".into(), synth: Default::default() }).unwrap();
    let (id, track) = (p.channels[0].id, p.mixer.tracks[0].id);
    let pattern = p.patterns[0].id;
    for c in [
        Command::SetStep { pattern, channel: id, step: 3, velocity: Some(0.7) },
        Command::SetChannelGain { channel: id, gain: 0.4 },
        Command::AddEffect { track: Some(track), kind: EffectKind::Reverb },
        Command::AddAutomation { target: Target::Synth { channel: id, setting: SynthSetting::Cutoff }, lane: None, start: 0, length: BAR },
    ] {
        p.apply(&c).unwrap();
    }
    let mut h = History::new(p.clone());
    let sample = SampleRef { hash: "a".into(), name: "Dusty".into(), made: None };
    h.apply(Command::ReplaceSound { channel: id, name: "Dusty".into(), sample: sample.clone() }, false).unwrap();
    let new = h.project();
    assert_eq!((&new.channels[0].name, &new.channels[0].sample, new.channels[0].synth), (&"Dusty".to_string(), &Some(sample.clone()), None));
    assert_eq!((new.channels[0].gain, new.mixer.tracks[0].name.as_str(), new.mixer.tracks[0].effects.len()), (0.4, "Dusty", 1));
    assert_eq!(new.patterns, p.patterns);
    assert!(new.song.clips.is_empty(), "there is no cutoff left to automate");
    h.undo();
    assert_eq!(*h.project(), p);

    // A shared track, or one with its own name, keeps it.
    p.apply(&Command::AddChannel { name: "Snare".into(), sample: None }).unwrap();
    p.apply(&Command::RouteChannel { channel: p.channels[1].id, track: Some(track) }).unwrap();
    p.apply(&Command::ReplaceSound { channel: id, name: "Other".into(), sample: sample.clone() }).unwrap();
    assert_eq!(p.track(track).unwrap().name, "Bass");
    assert!(p.apply(&Command::ReplaceSound { channel: 999, name: "x".into(), sample }).is_err());
}

#[test]
fn sounds_can_be_layered() {
    let mut p = Project::default();
    let sample = |s: &str| SampleRef { hash: s.into(), name: s.into(), made: None };
    p.apply(&Command::AddChannel { name: "Kick".into(), sample: Some(sample("deep")) }).unwrap();
    let channel = p.channels[0].id;
    let names = |p: &Project| p.channels[0].samples().map(|(s, _)| s.name.clone()).collect::<Vec<_>>();
    assert!(p.apply(&Command::RemoveLayer { channel, layer: 0 }).is_err(), "a row keeps its only sound");
    p.apply(&Command::AddLayer { channel, sample: sample("click") }).unwrap();
    p.apply(&Command::AddLayer { channel, sample: sample("air") }).unwrap();
    let shape = Shape { gain: 0.5, tune: 3.0, delay: 0.01, muted: false };
    p.apply(&Command::SetLayer { channel, layer: 1, shape }).unwrap();
    assert_eq!(p.channels[0].layers[0].shape, shape);
    for bad in [Shape { gain: 3.0, ..shape }, Shape { tune: f32::NAN, ..shape }, Shape { delay: 1.0, ..shape }] {
        assert!(p.apply(&Command::SetLayer { channel, layer: 1, shape: bad }).is_err());
    }
    assert!(p.apply(&Command::SetLayer { channel, layer: 3, shape }).is_err());
    assert!(p.apply(&Command::RemoveLayer { channel, layer: 3 }).is_err());

    // Without the first, the next takes its place, with its own settings.
    p.apply(&Command::RemoveLayer { channel, layer: 0 }).unwrap();
    assert_eq!((names(&p), p.channels[0].shape), (vec!["click".into(), "air".into()], shape));
    p.apply(&Command::RemoveLayer { channel, layer: 1 }).unwrap();
    assert_eq!(names(&p), ["click"]);

    for _ in 1..MAX_LAYERS {
        p.apply(&Command::AddLayer { channel, sample: sample("more") }).unwrap();
    }
    assert!(p.apply(&Command::AddLayer { channel, sample: sample("more") }).is_err());
    p.apply(&Command::ReplaceSound { channel, name: "New".into(), sample: sample("new") }).unwrap();
    assert_eq!((names(&p), p.channels[0].shape), (vec!["new".into()], Shape::default()));

    // Synths have no samples to stack on.
    p.apply(&Command::AddSynth { name: "Bass".into(), synth: Default::default() }).unwrap();
    assert!(p.apply(&Command::AddLayer { channel: p.channels[1].id, sample: sample("x") }).is_err());

    // Projects from before layers still load.
    let mut old = serde_json::to_value(&p).unwrap();
    for c in old["channels"].as_array_mut().unwrap() {
        c.as_object_mut().unwrap().retain(|k, _| k != "shape" && k != "layers");
    }
    assert_eq!(serde_json::from_value::<Project>(old).unwrap(), p);
}

#[test]
fn steps_follow_the_key_of_an_instrument() {
    let mut p = Project::default();
    let pattern = p.patterns[0].id;
    p.apply(&Command::AddChannel { name: "Kick".into(), sample: Some(SampleRef { hash: "a".into(), name: "a".into(), made: None }) }).unwrap();
    let channel = p.channels[0].id;
    let step = |p: &mut Project, step| p.apply(&Command::SetStep { pattern, channel, step, velocity: Some(0.5) }).unwrap();
    let pitches = |p: &Project| p.patterns[0].notes[&channel].iter().map(|n| n.pitch).collect::<Vec<_>>();
    step(&mut p, 0);
    let kit = |key| Instrument { path: "/kit.sfz".into(), name: "Kit".into(), key };
    p.apply(&Command::SetInstrument { channel, instrument: kit(36) }).unwrap();
    step(&mut p, 1);
    assert_eq!(pitches(&p), [36, 36], "old steps still make a sound");
    let c = &p.channels[0];
    assert_eq!((c.name.as_str(), &c.sample, p.mixer.tracks[0].name.as_str()), ("Kit", &None, "Kit"));

    // Notes on other keys, and a name the user chose, stay.
    p.apply(&Command::RenameChannel { channel, name: "Mine".into() }).unwrap();
    let mut notes = p.patterns[0].notes[&channel].clone();
    notes[1].pitch = 50;
    p.apply(&Command::SetNotes { pattern, channel, notes }).unwrap();
    p.apply(&Command::SetInstrument { channel, instrument: kit(38) }).unwrap();
    assert_eq!((pitches(&p), p.channels[0].name.as_str()), (vec![38, 50], "Mine"));
    assert!(p.apply(&Command::SetInstrument { channel, instrument: kit(200) }).is_err());
    assert!(p.apply(&Command::AddLayer { channel, sample: SampleRef { hash: "b".into(), name: "b".into(), made: None } }).is_err());

    p.apply(&Command::ReplaceSound { channel, name: "Snare".into(), sample: SampleRef { hash: "b".into(), name: "b".into(), made: None } }).unwrap();
    assert_eq!((pitches(&p), &p.channels[0].instrument), (vec![60, 50], &None));
    p.apply(&Command::AddInstrument { instrument: kit(36) }).unwrap();
    assert_eq!(p.channels[1].step_pitch(), 36);
}

#[test]
fn a_part_of_a_clip_can_be_replaced() {
    let mut p = takes();
    let old = p.channels[0].clone();
    p.apply(&Command::SetChannelGain { channel: old.id, gain: 0.4 }).unwrap();
    let clip = p.song.clips[0].id;
    let punch = |clip, from, to| Command::PunchIn {
        clip, from, to, name: "part".into(), sample: SampleRef { hash: "p".into(), name: "part".into(), made: None }, seconds: 5.0, offset: 0.02,
        takes: Takes { seconds: 1.04, count: 4, parts: vec![Part { from: 0.0, take: 3 }] },
    };
    let before = p.clone();
    for (from, to) in [(0, 2 * BAR), (2 * BAR, 4 * BAR), (2 * BAR, 2 * BAR), (2 * BAR, BAR)] {
        assert!(p.apply(&punch(clip, from, to)).is_err());
        assert_eq!(p, before);
    }
    p.apply(&punch(clip, BAR + BAR / 2, 2 * BAR)).unwrap();
    let mut spans: Vec<_> = p.song.clips.iter().map(|c| (c.start, c.length, sound(c).channel == old.id, c.lane)).collect();
    spans.sort();
    assert_eq!(spans, [(BAR, BAR / 2, true, 0), (BAR + BAR / 2, BAR / 2, false, 0), (2 * BAR, BAR, true, 0)]);
    let new = p.channels.iter().find(|c| c.id != old.id).unwrap();
    assert_eq!((new.gain, new.track, p.mixer.tracks.len()), (0.4, old.track, before.mixer.tracks.len()));
    // It is the newest clip, so the app can find it.
    let newest = p.song.clips.iter().max_by_key(|c| c.id).unwrap().clone();
    assert_eq!(newest.start, BAR + BAR / 2);
    // Replacing all of a clip keeps its mixer track.
    let mut p = before;
    p.apply(&punch(clip, BAR, 3 * BAR)).unwrap();
    assert_eq!((p.song.clips.len(), p.channels.len(), p.channels[0].track), (1, 1, old.track));
    assert!(p.mixer.tracks.iter().any(|t| Some(t.id) == old.track));
}

#[test]
fn plugins_are_edited_saved_and_cleaned_up() {
    use Command::*;
    let mut h = History::new(Project::default());
    let plugin = |id: &str| AddPluginChannel { id: id.into(), name: "Keys".into() };
    h.apply(plugin("org.keys"), false).unwrap();
    let channel = h.project().channels[0].id;
    let track = h.project().channels[0].track;
    h.apply(AddPluginEffect { track, id: "org.echo".into(), name: "Echo".into() }, false).unwrap();
    let effect = h.project().mixer.tracks[0].effects[0].id;
    for (owner, value) in [(channel, 0.25), (effect, 1e9)] {
        h.apply(SetPluginValue { owner, setting: 4_000_000_000, value }, false).unwrap();
    }
    let p = h.project().clone();
    assert_eq!(p.plugins().map(|(o, p)| (o, p.id.as_str(), p.values[&4_000_000_000])).collect::<Vec<_>>(), [(channel, "org.keys", 0.25), (effect, "org.echo", 1e9)]);
    let text = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p);
    // Commands are stored too.
    let command = SetPluginValue { owner: effect, setting: 7, value: -0.5 };
    assert_eq!(serde_json::from_str::<Command>(&serde_json::to_string(&command).unwrap()).unwrap(), command);

    assert!(h.apply(SetPluginValue { owner: channel, setting: 1, value: f64::NAN }, false).is_err());
    assert!(h.apply(SetPluginValue { owner: 999, setting: 1, value: 0.0 }, false).is_err());
    assert!(h.apply(AddPluginEffect { track: Some(999), id: "x".into(), name: "x".into() }, false).is_err());
    assert_eq!(*h.project(), p);

    // Another sound takes its place, and nothing moves its old settings any more.
    let target = Target::Plugin { owner: channel, setting: 1, name: "Tone".into(), min: 0.0, max: 1.0, default: 0.5 };
    let automate = AddAutomation { target: target.clone(), lane: None, start: 0, length: BAR };
    h.apply(automate.clone(), false).unwrap();
    assert_eq!(h.project().control(&target), Some(0.5));
    h.apply(SetPluginChannel { channel, id: "org.bells".into(), name: "Bells".into() }, false).unwrap();
    assert_eq!((h.project().song.clips.len(), h.project().channels[0].name.as_str(), h.project().mixer.tracks[0].name.as_str()), (0, "Bells", "Bells"));
    assert!(h.project().plugin(channel).unwrap().values.is_empty());
    h.apply(automate, false).unwrap();
    h.apply(ReplaceSound { channel, name: "Kick".into(), sample: SampleRef { hash: "k".into(), name: "k".into(), made: None } }, false).unwrap();
    assert_eq!((h.project().song.clips.len(), h.project().plugin(channel)), (0, None));
    h.undo();
    assert_eq!(h.project().plugin(channel).unwrap().id, "org.bells");
}

#[test]
fn patterns_can_be_renamed() {
    let mut p = Project::default();
    p.apply(&Command::RenamePattern { pattern: 1, name: " Verse ".into() }).unwrap();
    assert_eq!(p.patterns[0].name, "Verse");
    for name in ["  ".to_string(), "x".repeat(41)] {
        assert!(p.apply(&Command::RenamePattern { pattern: 1, name }).is_err());
    }
    assert!(p.apply(&Command::RenamePattern { pattern: 99, name: "Hook".into() }).is_err());
    assert_eq!(p.patterns[0].name, "Verse");
}

#[test]
fn a_track_follows_its_row_until_it_has_its_own_name() {
    let mut p = Project::default();
    p.apply(&Command::AddChannel { name: "Kick".into(), sample: None }).unwrap();
    let (channel, track) = (p.channels[0].id, p.channels[0].track.unwrap());
    let names = |p: &Project| (p.channels[0].name.clone(), p.mixer.tracks[0].name.clone());
    p.apply(&Command::RenameChannel { channel, name: " Boom ".into() }).unwrap();
    assert_eq!(names(&p), ("Boom".into(), "Boom".into()));
    p.apply(&Command::RenameTrack { track, name: "Low end".into() }).unwrap();
    p.apply(&Command::RenameChannel { channel, name: "Thud".into() }).unwrap();
    assert_eq!(names(&p), ("Thud".into(), "Low end".into()));
    for name in [String::new(), "x".repeat(41)] {
        assert!(p.apply(&Command::RenameChannel { channel, name: name.clone() }).is_err());
        assert!(p.apply(&Command::RenameTrack { track, name }).is_err());
    }
    assert_eq!(names(&p), ("Thud".into(), "Low end".into()));
}

#[test]
fn pieces_share_a_track_and_fill_the_pattern() {
    let mut p = Project::default();
    p.apply(&Command::AddChannel { name: "Break".into(), sample: None }).unwrap();
    let source = p.channels[0].id;
    let pieces: Vec<_> = (1..=3).map(|i| SampleRef { hash: i.to_string(), name: format!("Break {i}"), made: None }).collect();
    let add = |pieces: &[SampleRef], length, starts: &[u32]| Command::AddPieces {
        name: "Break".into(), pieces: pieces.to_vec(), layout: Some(Layout { pattern: 1, length, starts: starts.to_vec() }), mute: Some(source),
    };
    let before = p.clone();
    for bad in [add(&[], 960, &[]), add(&pieces, 960, &[0, 480]), add(&pieces, 960, &[0, 480, 480]), add(&pieces, 960, &[0, 480, 960]), add(&pieces, 999_999, &[0, 1, 2])] {
        assert!(p.apply(&bad).is_err());
        assert_eq!(p, before, "nothing may change");
    }
    p.apply(&add(&pieces, 1920, &[0, 500, 960])).unwrap();
    assert_eq!((p.channels.len(), p.mixer.tracks.len(), p.channels[0].muted), (4, 2, true));
    assert!(p.channels[1..].iter().all(|c| c.group == p.channels[1].group && c.track == p.channels[1].track));
    let second: Vec<_> = p.patterns[0].notes[&p.channels[2].id].iter().map(|n| (n.start, n.length)).collect();
    assert_eq!(second, [(500, 460), (2420, 460)], "a half-bar loop plays twice in a bar");
    p.apply(&add(&pieces, 7680, &[0, 500, 960])).unwrap();
    assert_eq!(p.patterns[0].steps, 32, "a longer loop makes room");
    let group = p.channels[1].group.unwrap();
    p.apply(&Command::RemovePieces { group }).unwrap();
    assert_eq!((p.channels.len(), p.mixer.tracks.len()), (4, 2));
    assert!(p.apply(&Command::RemovePieces { group }).is_err());
}

#[test]
fn external_synths_are_rows_like_others() {
    let mut p = Project::default();
    let external = External { port: "FM".into(), channel: 3, preset: None };
    p.apply(&Command::AddExternal { name: "FM".into(), external: external.clone() }).unwrap();
    let channel = p.channels[0].id;
    assert_eq!((p.channels[0].external.as_ref(), p.channels[0].track.is_some()), (Some(&external), true));
    for bad in [External { channel: 16, ..external.clone() }, External { preset: Some(128), ..external.clone() }, External { port: String::new(), ..external.clone() }] {
        assert!(p.apply(&Command::SetExternal { channel, external: bad }).is_err());
    }
    p.apply(&Command::SetExternal { channel, external: External { preset: Some(9), ..external } }).unwrap();
    p.apply(&Command::ReplaceSound { channel, name: "Kick".into(), sample: SampleRef { hash: "x".into(), name: "Kick".into(), made: None } }).unwrap();
    assert_eq!(p.channels[0].external, None);
}

#[test]
fn knobs_move_what_they_are_linked_to() {
    let mut p = Project::default();
    p.apply(&Command::AddSynth { name: "Bass".into(), synth: Synth::default() }).unwrap();
    let (channel, track) = (p.channels[0].id, p.channels[0].track.unwrap());
    p.apply(&Command::AddEffect { track: Some(track), kind: EffectKind::Drive }).unwrap();
    let effect = p.mixer.tracks[0].effects[0].id;
    let name = EffectKind::Drive.params()[0].name.to_string();
    let targets = [
        Target::Master, Target::TrackGain { track }, Target::TrackPan { track }, Target::Effect { effect, kind: EffectKind::Drive, name },
        Target::Synth { channel, setting: SynthSetting::Cutoff },
    ];
    for (number, target) in targets.iter().enumerate() {
        p.apply(&Command::LinkKnob { knob: MidiKnob { channel: 0, number: number as u8 }, target: target.clone() }).unwrap();
        for position in [0.0, 0.3, 1.0] {
            p.apply(&Command::TurnControl { target: target.clone(), position }).unwrap();
            assert!((p.control_position(target).unwrap() - position).abs() < 1e-4, "{target:?}");
        }
        assert!(p.apply(&Command::TurnControl { target: target.clone(), position: f32::NAN }).is_err());
    }
    // A knob moves one control, and a control has one knob.
    p.apply(&Command::LinkKnob { knob: MidiKnob { channel: 0, number: 0 }, target: targets[1].clone() }).unwrap();
    assert_eq!(p.knobs.len(), 4);
    p.apply(&Command::UnlinkKnob { target: targets[1].clone() }).unwrap();
    assert_eq!(p.knobs.len(), 3);
    p.apply(&Command::RemoveChannel { channel }).unwrap();
    assert!(p.knobs.is_empty(), "their controls are gone");
    let gone = Command::LinkKnob { knob: MidiKnob { channel: 0, number: 0 }, target: targets[1].clone() };
    assert!(p.apply(&gone).is_err());
}

#[test]
fn recorded_movements_replace_only_their_part() {
    let mut p = Project::default();
    let point = |tick, value| Point { tick, value };
    let moves = |start, length, points| Command::AddMoves { moves: vec![Moves { start, length, automation: Automation { target: Target::Master, points } }] };
    p.apply(&moves(0, 4 * BAR, vec![point(0, 0.0), point(4 * BAR, 1.0)])).unwrap();
    p.apply(&moves(BAR, BAR, vec![point(0, 0.9)])).unwrap();
    let at = |p: &Project, bars: f64| p.position_at(&Target::Master, bars * BAR as f64).unwrap();
    for (bars, value) in [(0.5, 0.125), (0.99, 0.2475), (1.0, 0.9), (1.9, 0.9), (2.0, 0.5), (3.0, 0.75), (9.0, 1.0)] {
        assert!((at(&p, bars) - value).abs() < 1e-3, "bar {bars}: {} instead of {value}", at(&p, bars));
    }
    let mut spans: Vec<_> = p.song.clips.iter().map(|c| (c.start / BAR, c.length / BAR, c.lane)).collect();
    spans.sort();
    assert_eq!(spans, [(0, 1, 0), (1, 1, 0), (2, 2, 0)]);
    // All of it again leaves one clip.
    p.apply(&moves(0, 4 * BAR, vec![point(0, 0.2)])).unwrap();
    assert_eq!(p.song.clips.len(), 1);
    // Something that is not heard is left alone, and nothing is added where it would not be heard.
    p.song.lanes[0].muted = true;
    p.apply(&moves(0, BAR, vec![point(0, 0.3)])).unwrap();
    assert_eq!((p.song.clips.len(), p.song.clips[1].lane, at(&p, 0.0)), (2, 1, 0.3));
    let before = p.clone();
    assert!(p.apply(&moves(0, BAR, vec![point(0, 2.0)])).is_err() || p == before);
}

#[test]
fn wheels_belong_to_sounds_that_are_played() {
    let mut p = Project::default();
    p.apply(&Command::AddSynth { name: "Lead".into(), synth: Synth::default() }).unwrap();
    let bend = Target::Bend { channel: p.channels[0].id };
    assert_eq!(p.control_position(&bend), Some(0.5));
    p.apply(&Command::AddAutomation { target: bend.clone(), lane: None, start: 0, length: BAR }).unwrap();
    assert!(p.apply(&Command::TurnControl { target: bend, position: 1.0 }).is_err());
    p.apply(&Command::RemoveChannel { channel: p.channels[0].id }).unwrap();
    assert!(p.song.clips.is_empty());
}

#[test]
fn changed_sounds_remember_what_they_were() {
    let mut p = Project::default();
    let plain = |hash: &str| SampleRef { hash: hash.into(), name: "Loop".into(), made: None };
    let made = |hash: &str, edit: Edit| SampleRef { made: Some(Box::new(Made { from: "a".into(), edit, ticks: None })), ..plain(hash) };
    p.apply(&Command::AddChannel { name: "Loop".into(), sample: Some(plain("a")) }).unwrap();
    let channel = p.channels[0].id;
    p.apply(&Command::AddLayer { channel, sample: plain("x") }).unwrap();
    p.apply(&Command::EditSound { channel, layer: 1, sample: made("b", Edit { reverse: true, ..Edit::default() }) }).unwrap();
    assert_eq!(p.channels[0].layers[0].sample.files().collect::<Vec<_>>(), ["b", "a"]);
    for bad in [Edit { length: 9.0, ..Edit::default() }, Edit { from: f64::NAN, ..Edit::default() }, Edit { from: 1.0, to: Some(1.0), ..Edit::default() }] {
        assert!(p.apply(&Command::EditSound { channel, layer: 0, sample: made("c", bad) }).is_err());
    }
    assert!(p.apply(&Command::EditSound { channel, layer: 2, sample: plain("c") }).is_err());

    // Two clips share a sound. Changing one leaves the other, and both stay on one track.
    for start in [0, 4 * BAR] {
        p.apply(&Command::AddAudio { name: "Loop".into(), sample: plain("a"), seconds: 2.0, fit: None, lane: None, start, length: BAR, track: None }).unwrap();
    }
    let (first, tracks) = (p.song.clips[0].id, p.mixer.tracks.len());
    let change = |hash: &str| Command::EditClip { clip: first, sample: made(hash, Edit { length: 1.5, ..Edit::default() }), seconds: 3.0, fit: Some(2 * BAR), length: 2 * BAR };
    p.apply(&change("b")).unwrap();
    let sound = |p: &Project, i: usize| {
        let Content::Audio(a) = &p.song.clips[i].content else { panic!("no audio") };
        (p.channel(a.channel).unwrap().sample.clone().unwrap().hash, a.seconds, a.fit)
    };
    assert_eq!((sound(&p, 0), sound(&p, 1)), (("b".into(), 3.0, Some(2 * BAR)), ("a".into(), 2.0, None)));
    p.apply(&change("c")).unwrap();
    assert_eq!((p.channels.iter().filter(|c| c.timeline).count(), p.mixer.tracks.len()), (2, tracks));
    assert!(p.apply(&Command::EditSound { channel: p.channels[1].id, layer: 0, sample: plain("z") }).is_err());
}

#[test]
fn a_tempo_change_swaps_the_sounds_that_follow_it() {
    let mut h = History::default();
    let sound = |hash: &str, ticks| SampleRef { hash: hash.into(), name: "Loop".into(), made: Some(Box::new(Made { from: "a".into(), edit: Edit::default(), ticks })) };
    let follows = sound("b", Some(BAR as f64));
    h.apply(Command::AddChannel { name: "Loop".into(), sample: Some(follows.clone()) }, false).unwrap();
    // The same audio, but this one does not follow.
    h.apply(Command::AddLayer { channel: h.project().channels[0].id, sample: sound("b", None) }, false).unwrap();
    h.apply(Command::AddAudio { name: "Loop".into(), sample: follows.clone(), seconds: 2.0, fit: Some(BAR), lane: None, start: 0, length: BAR, track: None }, false).unwrap();
    let clip = h.project().song.clips[0].id;
    h.apply(Command::SplitClip { clip, at: BAR / 2 }, false).unwrap();
    let before = h.project().clone();
    let change = |seconds| Command::Retime { bpm: 60.0, sounds: vec![Stretched { from: follows.clone(), to: sound("c", Some(BAR as f64)), seconds }] };
    assert!(h.apply(change(0.0), false).is_err());
    h.apply(change(4.0), false).unwrap();
    let p = h.project();
    let hashes: Vec<_> = p.channels.iter().flat_map(|c| c.samples()).map(|(s, _)| s.hash.as_str()).collect();
    assert_eq!((p.tempo, hashes), (60.0, vec!["c", "b", "c"]));
    let audio: Vec<_> = p.song.clips.iter().map(|c| match &c.content { Content::Audio(a) => (a.seconds, a.offset), _ => panic!("no audio") }).collect();
    assert_eq!(audio, [(4.0, 0.0), (4.0, 2.0)]);
    h.undo();
    assert_eq!(*h.project(), before);
}
