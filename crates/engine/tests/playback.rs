use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use dsp::{Frame, Sample};
use engine::{external, Plan, Scene, new, render_offline};
use model::{Command::*, *};
use std::sync::Arc;

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const RATE: u32 = 48_000;

/// One channel at unity gain whose sample is a single-frame click.
fn clicks(steps: &[u32]) -> Project {
    let mut p = Project::default();
    p.apply(&AddChannel { name: "Click".into(), sample: Some(SampleRef { hash: "x".into(), name: "x".into(), made: None }) }).unwrap();
    let channel = p.channels[0].id;
    p.apply(&SetChannelGain { channel, gain: 1.0 }).unwrap();
    p.apply(&SetMasterGain { gain: 1.0 }).unwrap();
    for &step in steps {
        p.apply(&SetStep { pattern: 1, channel, step, velocity: Some(1.0) }).unwrap();
    }
    p
}

fn sample(frames: usize) -> Arc<Sample> {
    Arc::new(Sample { rate: RATE, frames: vec![[1.0; 2]; frames] })
}

fn plan(p: &Project, s: &Arc<Sample>) -> Plan {
    Plan::compile(p, Scene::Pattern(1), |_: &str| Some(s.clone())).unwrap()
}

fn onsets(out: &[Frame]) -> Vec<usize> {
    out.iter().enumerate().filter(|(_, f)| f[0] > 0.5).map(|(i, _)| i).collect()
}

#[test]
fn notes_land_on_the_exact_frame_across_loops() {
    // At 120 BPM a step is 6,000 frames, so a 16-step loop is 96,000.
    let out = render_offline(plan(&clicks(&[0, 1, 4, 15]), &sample(1)), RATE, 2);
    let first = [0, 6000, 24000, 90000];
    let expected: Vec<_> = first.iter().copied().chain(first.iter().map(|x| x + 96000)).collect();
    assert_eq!(onsets(&out), expected);
}

#[test]
fn timing_does_not_depend_on_buffer_size() {
    let mut p = clicks(&[0, 3, 7, 10]);
    p.apply(&SetTempo { bpm: 137.3 }).unwrap();
    let s = sample(1);
    let render = |size: usize| {
        let (mut c, mut r) = new(RATE);
        c.set_plan(plan(&p, &s)).unwrap();
        c.play().unwrap();
        let mut out = vec![[0.0; 2]; RATE as usize * 10];
        out.chunks_mut(size).for_each(|b| r.process(b));
        onsets(&out)
    };
    let reference = render(4096);
    assert!(reference.len() > 20);
    for size in [1, 61, 256, 1000] {
        assert_eq!(render(size), reference, "buffer of {size}");
    }
}

#[test]
fn swing_delays_only_odd_steps() {
    let mut p = clicks(&[0, 1, 2]);
    p.apply(&SetSwing { amount: 0.5 }).unwrap();
    assert_eq!(onsets(&render_offline(plan(&p, &sample(1)), RATE, 1)), [0, 7500, 12000]);
}

#[test]
fn swapping_plans_while_playing_neither_drops_nor_repeats_notes() {
    let (p, s) = (clicks(&[0, 2, 4, 6, 8, 10, 12, 14]), sample(1));
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&p, &s)).unwrap();
    c.play().unwrap();
    let mut out = vec![[0.0; 2]; 96_000];
    for b in out.chunks_mut(250) {
        r.process(b);
        c.set_plan(plan(&p, &s)).unwrap();
    }
    assert_eq!(onsets(&out), (0..8).map(|i| i * 12_000).collect::<Vec<_>>());
}

#[test]
fn mute_and_solo_silence_the_right_tracks() {
    let mut p = clicks(&[0]);
    let track = p.mixer.tracks[0].id;
    p.apply(&SetTrackMuted { track, muted: true }).unwrap();
    assert!(onsets(&render_offline(plan(&p, &sample(1)), RATE, 1)).is_empty());
    p.apply(&SetTrackMuted { track, muted: false }).unwrap();
    p.apply(&AddChannel { name: "Other".into(), sample: None }).unwrap();
    let other = p.mixer.tracks[1].id;
    p.apply(&SetTrackSolo { track: other, solo: true }).unwrap();
    assert!(onsets(&render_offline(plan(&p, &sample(1)), RATE, 1)).is_empty());
}

#[test]
fn chords_and_overlaps_ring_together_but_finished_notes_are_cut() {
    let mut p = clicks(&[]);
    let channel = p.channels[0].id;
    let note = |start, length, pitch| Note { start, length, pitch, velocity: 0.1, nudge: 0, roll: 1 };
    // A chord lasting two steps, a note inside it, then one after it ends.
    let notes = vec![note(0, 480, 60), note(0, 480, 64), note(0, 480, 67), note(240, 240, 72), note(480, 240, 65)];
    p.apply(&SetNotes { pattern: 1, channel, notes }).unwrap();
    let out = render_offline(plan(&p, &sample(90_000)), RATE, 1);
    let sounding = |frame: usize| (out[frame][0] / 0.1).round();
    assert_eq!([sounding(3000), sounding(9000), sounding(15_000)], [3.0, 4.0, 1.0]);
}

fn synth_project(notes: Vec<Note>) -> Project {
    let mut p = Project::default();
    let synth = Synth { attack: 0.001, sustain: 1.0, release: 0.05, ..Synth::default() };
    p.apply(&AddSynth { name: "Synth".into(), synth }).unwrap();
    let channel = p.channels[0].id;
    p.apply(&SetNotes { pattern: 1, channel, notes }).unwrap();
    p
}

#[test]
fn synth_notes_last_as_long_as_they_are_written() {
    let note = |start, length| Note { start, length, pitch: 60, velocity: 1.0, nudge: 0, roll: 1 };
    // One step, then four steps, with silence between.
    let p = synth_project(vec![note(0, 240), note(960, 960)]);
    let out = render_offline(plan(&p, &sample(1)), RATE, 1);
    let loud = |from: usize, to: usize| out[from..to].iter().any(|f| f[0].abs() > 0.05);
    assert!(loud(3000, 6000) && !loud(9000, 23_000));
    assert!(loud(45_000, 48_000) && !loud(52_000, 90_000));
}

#[test]
fn live_notes_sound_until_released_even_when_stopped() {
    let p = synth_project(vec![]);
    let channel = p.channels[0].id;
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&p, &sample(1))).unwrap();
    let mut out = vec![[0.0; 2]; 48_000];
    let mut loud = |r: &mut engine::Renderer| {
        assert_no_alloc(|| r.process(&mut out));
        out[24_000..].iter().any(|f| f[0].abs() > 0.02)
    };
    c.note_on(channel, 60, 1.0).unwrap();
    assert!(loud(&mut r) && loud(&mut r));
    c.note_off(channel, 60).unwrap();
    assert!(!loud(&mut r));
}

#[test]
fn a_full_synth_chord_never_allocates() {
    let notes = (0..64).map(|i| Note { start: i * 30, length: 3000, pitch: 30 + i as u8, velocity: 0.5, nudge: 0, roll: 1 }).collect();
    let p = synth_project(notes);
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&p, &sample(1))).unwrap();
    c.play().unwrap();
    let mut out = vec![[0.0; 2]; 256];
    for i in 0..1000 {
        if i % 100 == 0 {
            c.preview_synth(Synth::default(), 72).unwrap();
        }
        assert_no_alloc(|| r.process(&mut out));
        assert!(out.iter().flatten().all(|x| x.is_finite()));
    }
}

#[test]
fn previews_follow_pitch_and_master_volume() {
    let s = sample(1000);
    let heard = |gain: f32, pitch: u8| {
        let mut p = clicks(&[]);
        p.apply(&SetMasterGain { gain }).unwrap();
        let (mut c, mut r) = new(RATE);
        c.set_plan(plan(&p, &s)).unwrap();
        c.preview(s.clone(), pitch).unwrap();
        let mut out = vec![[0.0; 2]; 4000];
        r.process(&mut out);
        onsets(&out).len()
    };
    assert_eq!([heard(1.0, 60), heard(1.0, 72), heard(0.0, 60)], [1000, 500, 0]);
}

#[test]
fn audio_thread_never_allocates() {
    let (p, s) = (clicks(&(0..16).collect::<Vec<_>>()), sample(20_000));
    let mut shorter = p.clone();
    shorter.apply(&SetPatternSteps { pattern: 1, steps: 3 }).unwrap();
    let (mut c, mut r) = new(RATE);
    let mut out = vec![[0.0; 2]; 256];
    c.play().unwrap();
    for i in 0..2000 {
        match i % 50 {
            0 => c.set_plan(plan(&p, &s)).unwrap(),
            10 => c.preview(s.clone(), 67).unwrap(),
            20 => c.set_plan(plan(&shorter, &s)).unwrap(),
            30 => c.seek(5000.0).unwrap(),
            40 => { c.stop().unwrap(); c.play().unwrap() }
            _ => {}
        }
        assert_no_alloc(|| r.process(&mut out));
        assert!(out.iter().flatten().all(|x| x.is_finite()));
    }
}

#[test]
fn songs_play_clips_in_place_repeat_them_and_skip_muted_lanes() {
    let mut p = clicks(&[0, 8]);
    // Half a bar in, one and a half patterns long; and another on a lane that gets muted.
    p.apply(&AddClip { lane: 0, pattern: 1, start: BAR / 2, length: BAR * 3 / 2 }).unwrap();
    p.apply(&AddClip { lane: 1, pattern: 1, start: BAR / 4, length: BAR }).unwrap();
    p.apply(&SetLaneMuted { lane: 1, muted: true }).unwrap();
    let s = sample(1);
    let song = Plan::compile(&p, Scene::Song, |_: &str| Some(s.clone())).unwrap();
    let out = render_offline(song, RATE, 1);
    assert_eq!(onsets(&out), [48_000, 96_000, 144_000]);
    assert!(out.len() >= 192_000, "the song lasts two whole bars");
}

#[test]
fn track_meters_follow_their_own_track() {
    let mut p = clicks(&[0]);
    p.apply(&AddChannel { name: "Quiet".into(), sample: None }).unwrap();
    p.apply(&SetTrackGain { track: p.mixer.tracks[0].id, gain: 0.5 }).unwrap();
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&p, &sample(100))).unwrap();
    c.play().unwrap();
    r.process(&mut vec![[0.0; 2]; 4000]);
    let peaks = c.status.take_track_peaks(2);
    assert!((peaks[0] - 0.5).abs() < 0.01 && peaks[1] == 0.0, "{peaks:?}");
    assert_eq!(c.status.take_track_peaks(2), [0.0, 0.0]);
}

/// A project whose only sound is an audio clip, with everything at unity gain.
fn audio(start: u32, length: u32, seconds: f64, fit: Option<u32>) -> Project {
    let mut p = Project::default();
    let sample = SampleRef { hash: "x".into(), name: "x".into(), made: None };
    p.apply(&AddAudio { name: "Loop".into(), sample, seconds, fit, lane: None, start, length, track: None }).unwrap();
    p.apply(&SetChannelGain { channel: p.channels[0].id, gain: 1.0 }).unwrap();
    p.apply(&SetMasterGain { gain: 1.0 }).unwrap();
    p
}

fn song(p: &Project, s: &Arc<Sample>) -> Plan {
    Plan::compile(p, Scene::Song, |_: &str| Some(s.clone())).unwrap()
}

/// Rises from 0 to 1, so the level tells which part of the sample is playing.
fn ramp(frames: usize) -> Arc<Sample> {
    Arc::new(Sample { rate: RATE, frames: (0..frames).map(|i| [i as f32 / frames as f32; 2]).collect() })
}

/// Adds a master volume clip that goes from one control position to another.
fn fade(p: &mut Project, start: u32, from: f32, to: f32) {
    p.apply(&AddAutomation { target: Target::Master, lane: None, start, length: BAR }).unwrap();
    let mut clip = p.song.clips.last().unwrap().clone();
    let Content::Automation(a) = &mut clip.content else { panic!() };
    (a.points[0].value, a.points[1].value) = (from, to);
    p.apply(&SetClip { clip }).unwrap();
}

#[test]
fn audio_clips_start_on_the_exact_frame_and_play_at_recorded_speed() {
    // At 120 BPM a bar is 96,000 frames.
    let s = ramp(48_000);
    let out = render_offline(song(&audio(BAR, BAR, 1.0, None), &s), RATE, 1);
    assert!(out[..96_000].iter().all(|f| f[0] == 0.0));
    for i in [1, 1000, 47_000] {
        assert!((out[96_000 + i][0] - s.frames[i][0]).abs() < 1e-4, "{i}");
    }
    assert!(out[96_000 + 48_010..].iter().all(|f| f[0].abs() < 1e-4));
}

#[test]
fn fitted_audio_changes_speed_and_repeats() {
    // One second made to last a bar, which is two seconds, then repeated.
    let out = render_offline(song(&audio(0, BAR * 2, 1.0, Some(BAR)), &ramp(48_000)), RATE, 1);
    for (at, level) in [(24_000, 0.25), (72_000, 0.75), (96_000 + 24_000, 0.25)] {
        assert!((out[at][0] - level).abs() < 1e-3, "{at}: {}", out[at][0]);
    }
}

#[test]
fn seeking_into_a_clip_plays_the_right_part_of_it() {
    let (mut c, mut r) = new(RATE);
    c.set_plan(song(&audio(0, BAR, 2.0, None), &ramp(96_000))).unwrap();
    c.seek(BAR as f64 / 2.0).unwrap();
    c.play().unwrap();
    let mut out = vec![[0.0; 2]; 2000];
    r.process(&mut out);
    assert!(out[0][0] < 0.01, "fades in, so it does not click");
    assert!((out[1000][0] - 49_000.0 / 96_000.0).abs() < 1e-3);
}

#[test]
fn splitting_a_clip_does_not_change_the_sound() {
    let mut p = audio(0, BAR * 2, 1.7, Some(BAR));
    let s = Arc::new(Sample { rate: RATE, frames: (0..81_600).map(|i| [(i as f32 * 0.05).sin(); 2]).collect() });
    let whole = render_offline(song(&p, &s), RATE, 1);
    p.apply(&SplitClip { clip: p.song.clips[0].id, at: BAR + STEP }).unwrap();
    let split = render_offline(song(&p, &s), RATE, 1);
    let worst = whole.iter().zip(&split).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-3, "{worst}");
}

#[test]
fn stopping_seeking_muting_and_deleting_audio_do_not_click() {
    let p = audio(0, BAR, 2.0, None);
    let s = sample(96_000);
    // A click is a big jump between neighbouring frames.
    let act = |f: &dyn Fn(&mut engine::Controller)| {
        let (mut c, mut r) = new(RATE);
        c.set_plan(song(&p, &s)).unwrap();
        c.play().unwrap();
        let mut out = vec![[0.0; 2]; 4000];
        r.process(&mut out[..2000]);
        f(&mut c);
        out[2000..].chunks_mut(256).for_each(|b| r.process(b));
        let jump = out[1000..].windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        (jump, out[3999][0])
    };
    let mut muted = p.clone();
    muted.apply(&SetLaneMuted { lane: 0, muted: true }).unwrap();
    let mut gone = p.clone();
    gone.apply(&RemoveClip { clip: p.song.clips[0].id }).unwrap();
    let results = [
        ("stop", act(&|c| c.stop().unwrap()), 0.0),
        ("seek", act(&|c| c.seek(BAR as f64 / 2.0).unwrap()), 1.0),
        ("mute", act(&|c| c.set_plan(song(&muted, &s)).unwrap()), 0.0),
        ("delete", act(&|c| c.set_plan(song(&gone, &s)).unwrap()), 0.0),
        ("same", act(&|c| c.set_plan(song(&p, &s)).unwrap()), 1.0),
        ("pattern", act(&|c| c.set_plan(plan(&p, &s)).unwrap()), 0.0),
    ];
    for (name, (jump, end), wanted) in results {
        assert!(jump < 0.02, "{name} jumps by {jump}");
        assert!((end - wanted).abs() < 1e-3, "{name} ends at {end}");
    }
}

#[test]
fn automation_moves_a_control_then_leaves_it_there() {
    let mut p = audio(0, BAR * 4, 8.0, None);
    fade(&mut p, BAR, 0.0, 0.5);
    let out = render_offline(song(&p, &sample(384_000)), RATE, 1);
    // Half of the fader's travel is a gain of 0.75. Before the clip, the fader's own setting holds.
    for (at, level) in [(48_000, 1.0), (96_000 + 48_000, 0.375), (192_000 + 48_000, 0.75)] {
        assert!((out[at][0] - level).abs() < 0.01, "{at}: {}", out[at][0]);
    }
}

#[test]
fn a_song_can_fade_in_from_silence() {
    let mut p = audio(0, BAR, 2.0, None);
    fade(&mut p, 0, 0.0, 0.5);
    let out = render_offline(song(&p, &sample(96_000)), RATE, 1);
    assert!(out[..100].iter().all(|f| f[0] < 0.01), "{}", out[0][0]);
}

#[test]
fn audio_and_automation_never_allocate_while_playing() {
    let mut p = audio(0, BAR, 2.0, Some(BAR));
    p.apply(&AddAutomation { target: Target::TrackPan { track: p.mixer.tracks[0].id }, lane: None, start: 0, length: BAR }).unwrap();
    let s = ramp(96_000);
    let (mut c, mut r) = new(RATE);
    let mut out = vec![[0.0; 2]; 256];
    c.play().unwrap();
    for i in 0..40 {
        c.set_plan(if i % 3 == 0 { plan(&p, &s) } else { song(&p, &s) }).unwrap();
        c.seek((i * 90) as f64).unwrap();
        assert_no_alloc(|| r.process(&mut out));
        assert_no_alloc(|| r.process(&mut out));
    }
}

fn add_effect(p: &mut Project, track: Option<usize>, kind: EffectKind, values: &[(&str, f32)]) -> Id {
    p.apply(&AddEffect { track: track.map(|i| p.mixer.tracks[i].id), kind }).unwrap();
    let effect = p.next_id - 1;
    for (name, value) in values {
        p.apply(&SetEffect { effect, name: name.to_string(), value: *value }).unwrap();
    }
    effect
}

#[test]
fn effects_apply_to_their_track_or_the_whole_mix() {
    for track in [Some(0), None] {
        let mut p = audio(0, BAR, 2.0, None);
        let e = add_effect(&mut p, track, EffectKind::Limiter, &[("ceiling", -12.0)]);
        let s = sample(96_000);
        assert!((render_offline(song(&p, &s), RATE, 1)[50_000][0] - 0.2512).abs() < 1e-3);
        p.apply(&SetEffectOn { effect: e, on: false }).unwrap();
        assert!((render_offline(song(&p, &s), RATE, 1)[50_000][0] - 1.0).abs() < 1e-3);
    }
}

#[test]
fn a_compressor_follows_another_track_even_when_that_track_is_muted() {
    let mut p = clicks(&[0]);
    p.apply(&AddChannel { name: "Pad".into(), sample: Some(SampleRef { hash: "x".into(), name: "x".into(), made: None }) }).unwrap();
    let pad = p.channels[1].id;
    p.apply(&SetChannelGain { channel: pad, gain: 0.05 }).unwrap();
    p.apply(&SetStep { pattern: 1, channel: pad, step: 0, velocity: Some(1.0) }).unwrap();
    let kick = p.mixer.tracks[0].id;
    p.apply(&SetTrackMuted { track: kick, muted: true }).unwrap();
    let e = add_effect(&mut p, Some(1), EffectKind::Compressor, &[("threshold", -20.0), ("ratio", 20.0)]);
    let level = |p: &Project| render_offline(plan(p, &sample(48_000)), RATE, 1)[40_000][0];
    assert!((level(&p) - 0.05).abs() < 1e-3);
    p.apply(&SetEffectKey { effect: e, track: Some(kick) }).unwrap();
    assert!(level(&p) < 0.01);
}

#[test]
fn exports_include_the_whole_echo_and_stop_after_it() {
    let mut p = clicks(&[15]);
    add_effect(&mut p, Some(0), EffectKind::Delay, &[("time", 16.0), ("feedback", 0.5), ("mix", 0.5)]);
    let out = render_offline(plan(&p, &sample(100)), RATE, 1);
    // One bar of 2 s, then echoes 2 s apart that halve until they pass -100 dB.
    assert!(out.len() > 96_000 * 10 && out.len() < 96_000 * 17, "{}", out.len());
    assert!(out.last().unwrap()[0].abs() > 0.0 || out.last().unwrap()[1].abs() > 0.0);
}

#[test]
fn an_echo_carries_on_through_an_edit() {
    let mut p = clicks(&[0]);
    add_effect(&mut p, Some(0), EffectKind::Delay, &[("time", 4.0), ("mix", 0.5), ("width", 0.0)]);
    let s = sample(100);
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&p, &s)).unwrap();
    c.play().unwrap();
    let mut out = vec![[0.0; 2]; 30_000];
    r.process(&mut out[..10_000]);
    p.apply(&SetTrackPan { track: p.mixer.tracks[0].id, pan: 0.1 }).unwrap();
    c.set_plan(plan(&p, &s)).unwrap();
    assert_no_alloc(|| r.process(&mut out[10_000..]));
    // A beat at 120 BPM is 24,000 frames.
    assert!(out[24_050][0].abs() > 0.3, "{}", out[24_050][0]);
}

#[test]
fn effect_settings_can_be_automated() {
    let mut p = audio(0, BAR, 2.0, None);
    let effect = add_effect(&mut p, None, EffectKind::Limiter, &[("release", 0.01)]);
    let target = Target::Effect { effect, kind: EffectKind::Limiter, name: "ceiling".into() };
    p.apply(&AddAutomation { target, lane: None, start: 0, length: BAR }).unwrap();
    let mut clip = p.song.clips[1].clone();
    let Content::Automation(a) = &mut clip.content else { panic!() };
    (a.points[0].value, a.points[1].value) = (0.0, 1.0);
    p.apply(&SetClip { clip }).unwrap();
    let out = render_offline(song(&p, &sample(96_000)), RATE, 1);
    // Halfway from -12 dB to 0 dB.
    assert!((out[100][0] - 0.2512).abs() < 0.01 && (out[48_000][0] - 0.501).abs() < 0.01, "{} {}", out[100][0], out[48_000][0]);
}

#[test]
fn a_full_chain_never_allocates_while_playing() {
    let mut p = audio(0, BAR, 2.0, Some(BAR));
    for kind in EffectKind::ALL {
        add_effect(&mut p, Some(0), kind, &[]);
        add_effect(&mut p, None, kind, &[]);
    }
    let s = ramp(96_000);
    let (mut c, mut r) = new(RATE);
    let mut out = vec![[0.0; 2]; 256];
    c.play().unwrap();
    for _ in 0..5 {
        c.set_plan(song(&p, &s)).unwrap();
        assert_no_alloc(|| r.process(&mut out));
        assert_no_alloc(|| r.process(&mut out));
    }
    assert!(out.iter().flatten().all(|x| x.is_finite()));
}

/// Two tracks, of which only the first feeds a shared echo half a second later.
fn shared_echo() -> (Project, Id, Id) {
    let mut p = clicks(&[0]);
    p.apply(&AddChannel { name: "Other".into(), sample: p.channels[0].sample.clone() }).unwrap();
    let other = p.channels[1].id;
    p.apply(&SetChannelGain { channel: other, gain: 1.0 }).unwrap();
    p.apply(&SetStep { pattern: 1, channel: other, step: 8, velocity: Some(1.0) }).unwrap();
    p.apply(&AddShared { name: "Echo".into(), kind: EffectKind::Delay }).unwrap();
    let (first, echo) = (p.mixer.tracks[0].id, p.mixer.tracks[2].id);
    p.apply(&SetSend { track: first, to: echo, amount: 0.5 }).unwrap();
    (p, first, echo)
}

/// Loudness from the first click, its echo, and the second click.
fn heard(p: &Project) -> [f32; 3] {
    let out = render_offline(plan(p, &sample(1)), RATE, 1);
    let sum = |from: usize, to: usize| out.get(from..to.min(out.len())).unwrap_or(&[]).iter().map(|f| f[0].abs()).sum::<f32>();
    [sum(0, 100), sum(100, 48_000), sum(48_000, 48_100)]
}

#[test]
fn a_shared_effect_hears_only_the_tracks_that_feed_it() {
    let (mut p, first, echo) = shared_echo();
    let [a, wet, b] = heard(&p);
    assert!((a - 1.0).abs() < 1e-4 && wet > 0.1 && b > 0.99, "{a} {wet} {b}");
    // The amount scales the echo and nothing else.
    p.apply(&SetSend { track: first, to: echo, amount: 0.25 }).unwrap();
    let [a, half, _] = heard(&p);
    assert!((a - 1.0).abs() < 1e-4 && (half / wet - 0.5).abs() < 0.01, "{half} {wet}");
    // Turning the track down turns its echo down too.
    p.apply(&SetTrackGain { track: first, gain: 0.5 }).unwrap();
    assert!((heard(&p)[1] / wet - 0.25).abs() < 0.01);
}

#[test]
fn soloing_works_with_shared_effects() {
    let (p, first, echo) = shared_echo();
    let [_, wet, _] = heard(&p);
    let solo = |track| {
        let mut p = p.clone();
        p.apply(&SetTrackSolo { track, solo: true }).unwrap();
        heard(&p)
    };
    // A soloed track keeps its echo.
    let [a, e, b] = solo(first);
    assert!(a > 0.99 && (e - wet).abs() < 1e-3 && b < 0.2, "{a} {e} {b}");
    // A soloed echo is heard without what feeds it.
    let [a, e, _] = solo(echo);
    assert!(a < 1e-6 && (e - wet).abs() < 1e-3, "{a} {e}");
}

#[test]
fn sends_can_be_automated_and_never_allocate() {
    let (mut p, first, echo) = shared_echo();
    p.apply(&SetSend { track: first, to: echo, amount: 0.0 }).unwrap();
    p.apply(&AddClip { lane: 0, pattern: 1, start: 0, length: BAR }).unwrap();
    let song = |p: &Project| Plan::compile(p, Scene::Song, |_: &str| Some(sample(1))).unwrap();
    let loudest = |p: &Project| render_offline(song(p), RATE, 1)[100..40_000].iter().fold(0.0f32, |m, f| m.max(f[0].abs()));
    assert!(loudest(&p) < 1e-6);
    p.apply(&AddAutomation { target: Target::TrackSend { track: first, to: echo }, lane: None, start: 0, length: BAR }).unwrap();
    if let Some(Clip { content: Content::Automation(a), .. }) = p.song.clips.last_mut() {
        a.points.iter_mut().for_each(|q| q.value = 1.0);
    }
    assert!(loudest(&p) > 0.05);
    let (mut c, mut r) = new(RATE);
    c.set_plan(song(&p)).unwrap();
    c.play().unwrap();
    let mut out = vec![[0.0; 2]; 256];
    for i in 0..200 {
        if i == 100 {
            c.set_plan(song(&p)).unwrap();
        }
        assert_no_alloc(|| r.process(&mut out));
    }
}

#[test]
fn a_recording_counts_in_then_plays_past_the_end() {
    // Two bars of song at 120 BPM would loop after 192,000 frames.
    let mut p = clicks(&[0]);
    p.apply(&AddClip { lane: 0, pattern: 1, start: 0, length: 2 * BAR }).unwrap();
    let s = sample(1);
    for size in [256, 777] {
        let (mut c, mut r) = new(RATE);
        c.set_plan(Plan::compile(&p, Scene::Song, |_: &str| Some(s.clone())).unwrap()).unwrap();
        c.record(BAR as f64, 4).unwrap();
        let mut out = vec![[0.0; 2]; 96_000 * 4];
        out.chunks_mut(size).for_each(|b| assert_no_alloc(|| r.process(b)));
        // The count-in is quieter than the sample, which plays once: at the start of the second bar.
        assert_eq!(onsets(&out), [96_000], "buffers of {size}");
        for beat in 0..4 {
            let at = beat * 24_000;
            assert!(out[at + 1][0] != 0.0 && (at < 1 || out[at - 1][0].abs() < 1e-4), "beat {beat}");
        }
        assert!(out[96_100..].iter().all(|f| f[0].abs() < 1e-3));
        assert_eq!(c.status.position_ticks().round(), 4.0 * BAR as f64);
        c.stop().unwrap();
        r.process(&mut out[..size]);
        assert_eq!((c.status.playing(), c.status.position_ticks()), (false, 0.0));
    }
}

#[test]
fn the_metronome_clicks_on_each_beat() {
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&clicks(&[]), &sample(1))).unwrap();
    c.metronome(true).unwrap();
    c.play().unwrap();
    let mut out = vec![[0.0; 2]; 200_000];
    out.chunks_mut(500).for_each(|b| r.process(b));
    let starts: Vec<_> = (1..out.len()).filter(|&i| out[i][0].abs() > 0.02 && out[i.saturating_sub(4_000)..i].iter().all(|f| f[0].abs() < 0.02)).collect();
    let beats: Vec<_> = starts.iter().map(|i| (i + 100) / 24_000 * 24_000).collect();
    assert_eq!(beats, (0..9).map(|i| i * 24_000).collect::<Vec<_>>());
    assert!(starts.iter().zip(beats).all(|(a, b)| a - b < 5));
}

#[test]
fn the_playhead_can_rest_past_the_end_but_plays_from_the_start() {
    let (mut c, mut r) = new(RATE);
    let s = sample(1);
    c.set_plan(plan(&clicks(&[0]), &s)).unwrap();
    c.seek(40.0 * BAR as f64).unwrap();
    let mut out = vec![[0.0; 2]; 500];
    r.process(&mut out);
    c.set_plan(plan(&clicks(&[0]), &s)).unwrap();
    r.process(&mut out);
    assert_eq!(c.status.position_ticks(), 40.0 * BAR as f64);
    c.play().unwrap();
    r.process(&mut out);
    assert_eq!(onsets(&out), [0]);
    c.seek(40.0 * BAR as f64).unwrap();
    r.process(&mut out);
    assert!(c.status.position_ticks() < BAR as f64);
}

#[test]
fn a_loop_repeats_exactly_at_any_buffer_size() {
    // Notes on the first and third step of each of eight bars. Only the second and third bar repeat.
    let mut p = clicks(&[0, 2]);
    p.apply(&AddClip { lane: 0, pattern: 1, start: 0, length: 8 * BAR }).unwrap();
    for bpm in [120.0, 137.3] {
        p.apply(&SetTempo { bpm }).unwrap();
        let bar = 240.0 / bpm * RATE as f64;
        for size in [256, 1000] {
            let (mut c, mut r) = new(RATE);
            c.set_plan(song(&p, &sample(1))).unwrap();
            c.set_loop(Some((BAR as f64, 3.0 * BAR as f64))).unwrap();
            c.play().unwrap();
            let mut out = vec![[0.0; 2]; (bar * 9.0) as usize];
            out.chunks_mut(size).for_each(|b| assert_no_alloc(|| r.process(b)));
            let at = onsets(&out);
            assert_eq!(at.len(), 18, "{at:?}");
            for (i, at) in at.iter().enumerate() {
                let wanted = (i / 2) as f64 * bar + (i % 2) as f64 * bar / 8.0;
                assert!((*at as f64 - wanted).abs() <= 1.0, "{bpm} BPM, note {i} at {at}, not {wanted}");
            }
            // The ninth bar played is the third of the song.
            assert!((2.9..=3.0).contains(&(c.status.position_ticks() / BAR as f64)), "{}", c.status.position_ticks());
            c.stop().unwrap();
            r.process(&mut out[..size]);
            assert_eq!(c.status.position_ticks(), BAR as f64);
        }
    }
}

#[test]
fn a_loop_can_lie_past_the_end_and_be_recorded_over() {
    let (mut c, mut r) = new(RATE);
    let p = clicks(&[]);
    c.set_plan(song(&p, &sample(1))).unwrap();
    c.set_loop(Some((10.0 * BAR as f64, 11.0 * BAR as f64))).unwrap();
    c.record(10.0 * BAR as f64, 4).unwrap();
    // A bar of count-in and then two and a half passes.
    let mut out = vec![[0.0; 2]; 96_000 * 7 / 2];
    out.chunks_mut(256).for_each(|b| r.process(b));
    assert_eq!(c.status.position_ticks().round(), 10.5 * BAR as f64);
    // An edit does not move the playhead out of the loop.
    c.set_plan(song(&p, &sample(1))).unwrap();
    r.process(&mut out[..256]);
    assert!(c.status.position_ticks() > 10.5 * BAR as f64);
}

#[test]
fn the_metronome_never_skips_or_doubles_a_beat() {
    for bpm in [84.0, 97.3, 151.7] {
        let mut p = clicks(&[]);
        p.apply(&AddClip { lane: 0, pattern: 1, start: 0, length: 4 * BAR }).unwrap();
        p.apply(&SetTempo { bpm }).unwrap();
        let beat = 60.0 / bpm * RATE as f64;
        let (mut c, mut r) = new(RATE);
        c.set_plan(song(&p, &sample(1))).unwrap();
        c.set_loop(Some((0.0, 2.0 * BAR as f64))).unwrap();
        c.metronome(true).unwrap();
        c.play().unwrap();
        let mut out = vec![[0.0; 2]; (beat * 63.5) as usize];
        out.chunks_mut(256).for_each(|b| r.process(b));
        let mut starts: Vec<usize> = vec![];
        for i in (0..out.len()).filter(|&i| out[i][0].abs() > 0.02) {
            if starts.last().is_none_or(|s| i > s + 5_000) {
                starts.push(i);
            }
        }
        assert_eq!(starts.len(), 64, "{bpm} BPM");
        assert!(starts.iter().enumerate().all(|(i, s)| (*s as f64 - i as f64 * beat).abs() < 6.0), "{bpm} BPM");
    }
}

#[test]
fn parts_of_takes_join_without_a_dip_or_a_click() {
    // Three two-second takes, each at its own level.
    let levels = [0.2f32, 0.6, 1.0];
    let s = Arc::new(Sample { rate: RATE, frames: (0..288_000).map(|i| [levels[i / 96_000]; 2]).collect() });
    let mut p = Project::default();
    let sample = SampleRef { hash: "x".into(), name: "x".into(), made: None };
    p.apply(&AddTakes { name: "x".into(), sample, seconds: 6.0, take_seconds: 2.0, count: 3, take: 1, start: 0, length: BAR, track: None }).unwrap();
    p.apply(&SetChannelGain { channel: p.channels[0].id, gain: 1.0 }).unwrap();
    p.apply(&SetMasterGain { gain: 1.0 }).unwrap();
    let clip = p.song.clips[0].id;
    p.apply(&UseTake { clip, take: 2, from: BAR / 4, to: BAR / 2 }).unwrap();
    p.apply(&UseTake { clip, take: 0, from: BAR * 3 / 4, to: BAR }).unwrap();
    let out = render_offline(song(&p, &s), RATE, 1);
    for (at, level) in [(12_000, 0.6), (36_000, 1.0), (60_000, 0.6), (84_000, 0.2)] {
        assert!((out[at][0] - level).abs() < 1e-3, "{at}: {}", out[at][0]);
    }
    let jump = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.01, "clicks by {jump}");
    // While one take gives way to the next, the level stays between the two.
    assert!(out[23_000..25_000].iter().all(|f| f[0] > 0.599), "dips");
    assert!(out[47_000..49_000].iter().all(|f| f[0] > 0.599), "dips");
}

#[test]
fn an_input_is_heard_through_its_track() {
    let mut p = clicks(&[]);
    let track = p.mixer.tracks[0].id;
    p.apply(&SetTrackGain { track, gain: 0.5 }).unwrap();
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&p, &sample(1))).unwrap();
    let (mut mic, monitor) = engine::Monitor::new(RATE);
    c.set_input(Some(monitor)).unwrap();
    let mut listen = |c: &mut engine::Controller, track| {
        c.hear(track).unwrap();
        let mut out = vec![[0.0; 2]; 256];
        for _ in 0..8 {
            (0..256).for_each(|_| mic.push([0.5; 2]).unwrap());
            assert_no_alloc(|| r.process(&mut out));
        }
        (out[255][0], c.status.take_track_peaks(1)[0], c.status.delay().is_some())
    };
    assert_eq!(listen(&mut c, None), (0.0, 0.0, false));
    // As loud as a recording: a new channel's volume, times the track's.
    let (out, peak, delay) = listen(&mut c, Some(track));
    assert!((out - 0.5 * CHANNEL_GAIN * 0.5).abs() < 1e-3 && (peak - out).abs() < 1e-3 && delay, "{out} {peak}");
    let (out, ..) = listen(&mut c, Some(0));
    assert!((out - 0.5 * CHANNEL_GAIN).abs() < 1e-3, "{out}");
    // A deleted track does not silence it.
    assert!(listen(&mut c, Some(999)).0 > 0.3);
    c.set_input(None).unwrap();
    assert_eq!(listen(&mut c, Some(0)).0, 0.0);
}

#[test]
fn layers_play_together_with_their_own_settings() {
    let mut p = clicks(&[0, 4]);
    let channel = p.channels[0].id;
    for hash in ["ramp", "ramp", "ramp"] {
        p.apply(&AddLayer { channel, sample: SampleRef { hash: hash.into(), name: hash.into(), made: None } }).unwrap();
    }
    let shape = Shape::default();
    let set = |p: &mut Project, layer, shape| p.apply(&SetLayer { channel, layer, shape }).unwrap();
    // 480 frames late, an octave up, and one that is muted.
    set(&mut p, 1, Shape { gain: 0.5, delay: 0.01, ..shape });
    set(&mut p, 2, Shape { gain: 0.25, tune: 12.0, delay: 0.02, ..shape });
    set(&mut p, 3, Shape { muted: true, ..shape });
    let ramp = Arc::new(Sample { rate: RATE, frames: (0..200).map(|i| [i as f32 / 200.0; 2]).collect() });
    let compile = |p: &Project| Plan::compile(p, Scene::Pattern(1), |h: &str| Some(if h == "x" { sample(1) } else { ramp.clone() })).unwrap();
    let out = render_offline(compile(&p), RATE, 1);
    let near = |i: usize, want: f32| assert!((out[i][0] - want).abs() < 1e-4, "frame {i}: {} instead of {want}", out[i][0]);
    for start in [0, 24000] {
        near(start, 1.0);
        near(start + 1, 0.0);
        near(start + 479, 0.0);
        near(start + 480 + 100, 0.25);
        near(start + 480 + 200, 0.0);
        near(start + 960 + 50, 0.125);
        near(start + 960 + 100, 0.0);
    }

    // An early layer starts partway in, without a click.
    set(&mut p, 1, Shape { delay: -0.002, ..shape });
    set(&mut p, 2, Shape { muted: true, ..shape });
    set(&mut p, 0, Shape { muted: true, ..shape });
    let out = render_offline(compile(&p), RATE, 1);
    assert_eq!(out[0][0], 0.0);
    assert!((out[60][0] - 156.0 / 200.0).abs() < 1e-4);
    assert!(out.windows(2).take(100).all(|w| (w[1][0] - w[0][0]).abs() < 0.03));

    // Everything muted is silent, and starting six layers live does not allocate.
    set(&mut p, 1, Shape { muted: true, ..shape });
    assert!(render_offline(compile(&p), RATE, 1).iter().all(|f| f[0] == 0.0));
    for layer in 0..4 {
        set(&mut p, layer, shape);
    }
    let (mut c, mut r) = new(RATE);
    c.set_plan(compile(&p)).unwrap();
    c.play().unwrap();
    c.preview_layers(engine::layers(&p.channels[0], &|_: &str| Some(ramp.clone())), 60).unwrap();
    let mut out = vec![[0.0; 2]; RATE as usize];
    assert_no_alloc(|| out.chunks_mut(256).for_each(|b| r.process(b)));
    assert!(out[100][0] > 1.4);
}

mod instruments {
    use super::*;
    use dsp::Sounds;
    use dsp::instrument::{Envelope, Instrument, Looping, Region};

    fn region(level: f32, frames: usize) -> Region {
        Region {
            sample: Arc::new(Sample { rate: RATE, frames: vec![[level; 2]; frames] }),
            keys: (60, 60), velocities: (0, 127), random: (0.0, 2.0), round: (1, 0), gain: 1.0, pan: 0.0, width: 1.0, by_velocity: 0.0,
            curve: None, fade_in: (0, 0), fade_out: (127, 127), center: 60.0, by_key: 100.0, tune: 0.0, delay: 0.0, from: 0, to: frames,
            looping: Looping::Never, repeat: (0, frames), one_shot: false, envelope: Envelope { sustain: 1.0, release: 0.01, ..Default::default() },
            envelope_by_velocity: Envelope::default(), filter: None, bend: None, vibrato: Default::default(), group: 0, ended_by: 0, cut: true,
        }
    }

    struct Only(Arc<Instrument>);
    impl Sounds for Only {
        fn sample(&self, _: &str) -> Option<Arc<Sample>> {
            None
        }
        fn instrument(&self, _: &str) -> Option<Arc<Instrument>> {
            Some(self.0.clone())
        }
    }

    /// Notes are start step, length in steps, pitch and velocity.
    fn project(notes: &[(u32, u32, u8, f32)]) -> Project {
        let mut p = Project::default();
        p.apply(&AddInstrument { instrument: model::Instrument { path: "x".into(), name: "x".into(), key: 60 } }).unwrap();
        let channel = p.channels[0].id;
        p.apply(&SetChannelGain { channel, gain: 1.0 }).unwrap();
        p.apply(&SetMasterGain { gain: 1.0 }).unwrap();
        let notes = notes.iter().map(|n| Note { start: n.0 * STEP, length: n.1 * STEP, pitch: n.2, velocity: n.3, nudge: 0, roll: 1 }).collect();
        p.apply(&SetNotes { pattern: 1, channel, notes }).unwrap();
        p
    }

    fn render(p: &Project, regions: Vec<Region>) -> Vec<Frame> {
        let i = Only(Arc::new(Instrument::new(regions, Default::default(), vec![])));
        render_offline(Plan::compile(p, Scene::Pattern(1), i).unwrap(), RATE, 1)
    }

    #[test]
    fn velocity_and_turns_choose_the_recording() {
        let notes = project(&[(0, 1, 60, 0.3), (2, 1, 60, 1.0), (4, 1, 60, 1.0), (6, 1, 61, 1.0)]);
        let regions = vec![
            Region { velocities: (0, 80), ..region(0.1, 1000) },
            Region { velocities: (81, 127), round: (2, 0), ..region(0.2, 1000) },
            Region { velocities: (81, 127), round: (2, 1), ..region(0.4, 1000) },
        ];
        let out = render(&notes, regions);
        let at = |step: usize| (out[step * 6000 + 500][0] * 100.0).round() / 100.0;
        // The second loud note is the third on its key, so its turn is the first again.
        assert_eq!([at(0), at(2), at(4), at(6)], [0.1, 0.4, 0.2, 0.0]);
    }

    #[test]
    fn notes_last_as_long_as_they_should() {
        let looped = Region { looping: Looping::Always, repeat: (0, 100), ..region(0.5, 100) };
        let out = render(&project(&[(0, 2, 60, 1.0)]), vec![looped]);
        assert!((out[11_900][0] - 0.5).abs() < 1e-3, "a loop lasts while the note does");
        assert!(out[12_000 + 600][0].abs() < 1e-2, "then it fades");
        let shot = Region { one_shot: true, ..region(0.5, 20_000) };
        let out = render(&project(&[(0, 1, 60, 1.0)]), vec![shot]);
        assert!((out[19_990][0] - 0.5).abs() < 1e-3, "one-shots ignore the note's end");
        assert_eq!(out[20_001][0], 0.0);
    }

    #[test]
    fn a_closed_hat_stops_an_open_one() {
        let open = Region { keys: (46, 46), one_shot: true, ended_by: 1, ..region(0.5, 40_000) };
        let closed = Region { keys: (42, 42), one_shot: true, group: 1, ..region(0.1, 100) };
        let notes = project(&[(0, 1, 46, 1.0), (2, 1, 42, 1.0)]);
        let out = render(&notes, vec![open.clone(), closed.clone()]);
        assert!(out[11_990][0] > 0.49 && out[12_400][0] == 0.0);
        let out = render(&notes, vec![Region { ended_by: 0, ..open }, closed]);
        assert!(out[12_400][0] > 0.49);
    }

    #[test]
    fn filters_and_pitch_follow_the_file() {
        // Alternating samples are the highest pitch there is, which a low-pass removes.
        let mut fast = region(1.0, 4000);
        fast.sample = Arc::new(Sample { rate: RATE, frames: (0..4000).map(|i| [if i % 2 == 0 { 1.0 } else { -1.0 }; 2]).collect() });
        let filter = |kind| Some(dsp::instrument::Filter { kind, cutoff: 1000.0, resonance: 0.0, by_velocity: 0.0, by_key: 0.0, sweep: None });
        use dsp::instrument::FilterKind::*;
        let loudest = |out: &[Frame]| out[1000..3000].iter().fold(0.0f32, |m, x| m.max(x[0].abs()));
        let note = project(&[(0, 1, 60, 1.0)]);
        for (kind, quiet) in [(Low1, true), (Low2, true), (Band2, true), (High1, false), (High2, false)] {
            let level = loudest(&render(&note, vec![Region { filter: filter(kind), ..fast.clone() }]));
            assert_eq!(level < 0.1, quiet, "{kind:?} {level}");
            assert!(level < 1.1);
        }
        // A cutoff that starts far up and falls lets the start through and nothing later.
        let envelope = Envelope { decay: 0.02, release: 0.01, ..Envelope::default() };
        let sweep = Some(dsp::instrument::Sweep { envelope, cents: 6000.0 });
        let falling = dsp::instrument::Filter { sweep, ..filter(Low2).unwrap() };
        let slower = Arc::new(Sample { rate: RATE, frames: (0..4000).map(|i| [if i % 8 < 4 { 1.0 } else { -1.0 }; 2]).collect() });
        let out = render(&note, vec![Region { filter: Some(falling), sample: slower, ..fast.clone() }]);
        let level = |at: usize| out[at..at + 50].iter().fold(0.0f32, |m, x| m.max(x[0].abs()));
        assert!(level(50) > 0.5 && level(1500) < 0.1, "{} {}", level(50), level(1500));
        // An octave up from the envelope, which stays there.
        let envelope = Envelope { sustain: 1.0, ..Envelope::default() };
        let bent = Region { one_shot: true, bend: Some(dsp::instrument::Sweep { envelope, cents: 1200.0 }), ..region(0.5, 4000) };
        let out = render(&note, vec![bent]);
        assert!(out[1990][0] > 0.4 && out[2005][0] == 0.0);
        // Vibrato goes as far down as up, so that a whole turn takes no longer.
        let vibrato = [dsp::instrument::Vibrato { delay: 0.0, hz: RATE as f32 / 2000.0, cents: 100.0 }, Default::default()];
        let out = render(&note, vec![Region { one_shot: true, vibrato, ..region(0.5, 4000) }]);
        let end = out.iter().rposition(|f| f[0] != 0.0).unwrap();
        assert!(end.abs_diff(4000) < 15, "{end}");
        // An octave up lasts half as long.
        let high = Region { keys: (72, 72), one_shot: true, ..region(0.5, 4000) };
        let out = render(&project(&[(0, 1, 72, 1.0)]), vec![high]);
        assert!(out[1990][0] > 0.4 && out[2005][0] == 0.0);
    }

    #[test]
    fn playing_never_allocates_and_repeats_exactly() {
        let notes: Vec<_> = (0..16).map(|i| (i, 1, 60, 0.9)).collect();
        let p = project(&notes);
        let regions: Vec<_> = (0..4).map(|i| Region { random: (i as f32 / 4.0, (i + 1) as f32 / 4.0), one_shot: true, ..region(0.1 * (i + 1) as f32, 30_000) }).collect();
        let first = render(&p, regions.clone());
        assert_eq!(first, render(&p, regions.clone()));
        let heard: std::collections::BTreeSet<_> = (0..16).map(|i| ((first[i * 6000 + 5][0] - if i == 0 { 0.0 } else { first[i * 6000 - 5][0] }) * 100.0).round() as i32).collect();
        assert!(heard.len() > 1, "the choice varies");
        let i = Arc::new(Instrument::new(regions, Default::default(), vec![]));
        let (mut c, mut r) = new(RATE);
        c.set_plan(Plan::compile(&p, Scene::Pattern(1), Only(i.clone())).unwrap()).unwrap();
        c.play().unwrap();
        c.preview_instrument(i, 60).unwrap();
        let mut out = vec![[0.0; 2]; RATE as usize * 2];
        assert_no_alloc(|| out.chunks_mut(256).for_each(|b| r.process(b)));
        assert!(out.iter().all(|f| f[0].is_finite()));
    }
}

#[test]
fn an_eq_can_be_watched_and_heard_without_allocating() {
    let mut p = Project::default();
    p.apply(&Command::AddEffect { track: None, kind: EffectKind::Eq }).unwrap();
    let effect = p.mixer.effects[0].id;
    p.apply(&Command::SetEffectValues { effect, values: [("gain2".to_string(), 12.0), ("freq2".to_string(), 1000.0)].into() }).unwrap();
    let tone = Sample { rate: 48_000, frames: (0..48_000).map(|i| [0.1 * (i as f32 * 1000.0 / 48_000.0 * std::f32::consts::TAU).sin(); 2]).collect() };
    let sample = Arc::new(tone);
    p.apply(&Command::AddChannel { name: "Tone".into(), sample: Some(SampleRef { hash: "tone".into(), name: "Tone".into(), made: None }) }).unwrap();
    let channel = p.channels[0].id;
    p.apply(&Command::SetStep { pattern: 1, channel, step: 0, velocity: Some(1.0) }).unwrap();
    let find = |_: &str| Some(sample.clone());
    let (mut c, mut r) = engine::new(48_000);
    c.set_plan(Plan::compile(&p, Scene::Pattern(1), find).unwrap()).unwrap();
    c.play().unwrap();
    let mut out = [[0.0; 2]; 512];
    let mut look = |band| {
        c.watch(Some(engine::Watch { effect, band, other: Some(p.mixer.tracks[0].id) })).unwrap();
        for _ in 0..30 {
            assert_no_alloc(|| r.process(&mut out));
        }
        let near = |l: &[f32]| engine::points().iter().zip(l).filter(|(hz, _)| (900.0..1100.0).contains(*hz)).fold(-200.0f32, |m, (_, l)| m.max(*l));
        let s = c.spectra();
        [near(&s.before), near(&s.after), near(&s.other)]
    };
    let [before, after, other] = look(None);
    assert!((after - before - 12.0).abs() < 0.2 && before > -40.0, "{before} {after}");
    assert!((other - before).abs() < 0.2, "{other}");
    // Alone, a band plays the untouched sound around it.
    let [before, after, _] = look(Some(1));
    assert!((after - before).abs() < 0.3, "{before} {after}");
}

#[test]
fn a_part_recorded_again_joins_without_a_dip_or_a_click() {
    // The old sound, and a new version of its second beat with a little to spare on both sides.
    let level = |frames, level| Arc::new(Sample { rate: RATE, frames: vec![[level; 2]; frames] });
    let (old, new) = (level(96_000, 0.5), level(2 * 25_920, 0.8));
    let find = |hash: &str| Some(if hash == "old" { old.clone() } else { new.clone() });
    let mut p = Project::default();
    let sample = |hash: &str| SampleRef { hash: hash.into(), name: hash.into(), made: None };
    p.apply(&AddAudio { name: "old".into(), sample: sample("old"), seconds: 2.0, fit: None, lane: None, start: 0, length: BAR, track: None }).unwrap();
    p.apply(&SetChannelGain { channel: p.channels[0].id, gain: 1.0 }).unwrap();
    p.apply(&SetMasterGain { gain: 1.0 }).unwrap();
    let takes = Takes { seconds: 0.54, count: 2, parts: vec![Part { from: 0.0, take: 1 }] };
    p.apply(&PunchIn { clip: p.song.clips[0].id, from: PPQ, to: 2 * PPQ, name: "new".into(), sample: sample("new"), seconds: 1.08, offset: 0.02, takes }).unwrap();
    let out = render_offline(Plan::compile(&p, Scene::Song, find).unwrap(), RATE, 1);
    for (at, level) in [(12_000, 0.5), (36_000, 0.8), (60_000, 0.5)] {
        assert!((out[at][0] - level).abs() < 1e-3, "{at}: {}", out[at][0]);
    }
    let jump = out[..90_000].windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.01, "clicks by {jump}");
    assert!(out[23_000..49_000].iter().all(|f| (0.499..0.801).contains(&f[0])), "dips or bumps");
}

/// Many tracks with synths and samples, effects, a shared echo, and compressors that follow another track.
fn busy_song() -> Project {
    let mut p = clicks(&[0, 3, 4, 8, 11, 12]);
    p.apply(&AddShared { name: "Echo".into(), kind: EffectKind::Delay }).unwrap();
    let echo = p.mixer.tracks.last().unwrap().id;
    let first = p.channels[0].track;
    for i in 0..9 {
        p.apply(&AddSynth { name: format!("Synth {i}"), synth: Synth::default() }).unwrap();
        let (channel, track) = (p.channels.last().unwrap().id, p.channels.last().unwrap().track);
        let notes = (0..8).map(|n| Note { start: n * 2 * STEP + i * 7, length: 3 * STEP, pitch: 40 + (n * 5 + i) as u8, velocity: 0.4, nudge: 0, roll: 1 }).collect();
        p.apply(&SetNotes { pattern: 1, channel, notes }).unwrap();
        let kind = [EffectKind::Reverb, EffectKind::Drive, EffectKind::Compressor][i as usize % 3];
        p.apply(&AddEffect { track, kind }).unwrap();
        if kind == EffectKind::Compressor {
            let effect = p.next_id - 1;
            p.apply(&SetEffectKey { effect, track: first }).unwrap();
        }
        p.apply(&SetSend { track: track.unwrap(), to: echo, amount: 0.1 * i as f32 }).unwrap();
    }
    p.apply(&AddEffect { track: None, kind: EffectKind::Limiter }).unwrap();
    p
}

#[test]
fn any_number_of_threads_gives_exactly_the_same_sound() {
    let (p, s) = (busy_song(), sample(9000));
    let alone = engine::render_offline_with(plan(&p, &s), RATE, 1, 0);
    assert!(alone.iter().any(|f| f[0].abs() > 0.1));
    for helpers in [1, 3, 7] {
        assert!(engine::render_offline_with(plan(&p, &s), RATE, 1, helpers) == alone, "{helpers} helpers");
    }
}

#[test]
fn sharing_the_work_never_allocates() {
    let (p, s) = (busy_song(), sample(9000));
    let (mut c, mut r) = new(RATE);
    r.share_always(3);
    c.set_plan(plan(&p, &s)).unwrap();
    c.play().unwrap();
    let mut out = [[0.0; 2]; 128];
    for i in 0..2000 {
        if i % 100 == 0 {
            c.set_plan(plan(&p, &s)).unwrap();
        }
        assert_no_alloc(|| r.process(&mut out));
    }
}

/// A loop of one bar at 120 BPM, cut unevenly into four pieces.
fn chopped(layout: bool) -> (Project, impl Fn(&str) -> Option<Arc<Sample>>) {
    let frames = (0..96000).map(|i| [0.3 + 0.2 * (i as f32 / 96000.0); 2]).collect();
    let whole = Sample { rate: RATE, frames };
    let cuts = [0.0, 0.5, 0.75, 1.25, 2.0];
    let pieces: Vec<_> = cuts.windows(2).map(|c| Arc::new(dsp::chop::piece(&whole, c[0], c[1]))).collect();
    let whole = Arc::new(whole);
    let mut p = clicks(&[0]);
    let refs = (0..4).map(|i| SampleRef { hash: i.to_string(), name: format!("Loop {}", i + 1), made: None }).collect();
    let layout = layout.then(|| Layout { pattern: 1, length: BAR, starts: vec![0, 960, 1440, 2400] });
    let mute = Some(p.channels[0].id);
    p.apply(&AddPieces { name: "Loop".into(), pieces: refs, layout, mute }).unwrap();
    (p, move |h: &str| if h == "x" { Some(whole.clone()) } else { pieces.get(h.parse::<usize>().ok()?).cloned() })
}

#[test]
fn a_chopped_loop_laid_out_sounds_like_the_loop() {
    let (mut p, find) = chopped(true);
    let chopped = render_offline(Plan::compile(&p, Scene::Pattern(1), &find).unwrap(), RATE, 1);
    let group = p.channels[1].group.unwrap();
    p.apply(&RemovePieces { group }).unwrap();
    assert_eq!((p.channels.len(), p.mixer.tracks.len()), (1, 1));
    let loop_ = p.channels[0].id;
    p.apply(&SetChannelMuted { channel: loop_, muted: false }).unwrap();
    // New rows are quieter than the test's own.
    p.apply(&SetChannelGain { channel: loop_, gain: CHANNEL_GAIN * 0.8 }).unwrap();
    let whole = render_offline(Plan::compile(&p, Scene::Pattern(1), &find).unwrap(), RATE, 1);
    let near = |i: usize| [0usize, 24000, 36000, 60000, 96000].iter().any(|c| c.abs_diff(i) < 250);
    for i in (0..96000).filter(|i| !near(*i)) {
        assert!((chopped[i][0] - whole[i][0]).abs() < 1e-4, "{i}: {} {}", chopped[i][0], whole[i][0]);
    }
}

#[test]
fn pieces_of_a_loop_stop_each_other() {
    let (mut p, find) = chopped(false);
    let ids: Vec<_> = p.channels[1..].iter().map(|c| c.id).collect();
    // The last piece lasts six steps, and the second one three.
    p.apply(&SetStep { pattern: 1, channel: ids[3], step: 0, velocity: Some(1.0) }).unwrap();
    p.apply(&SetStep { pattern: 1, channel: ids[1], step: 1, velocity: Some(1.0) }).unwrap();
    let out = render_offline(Plan::compile(&p, Scene::Pattern(1), &find).unwrap(), RATE, 1);
    assert!(out[5900][0] > 0.1 && out[12000][0] > 0.1);
    assert_eq!(out[20000][0], 0.0, "the longer one must not go on underneath");
}

/// The orders that a synthesizer outside gets, with the frame that each is meant for.
fn orders(p: &Project, act: impl Fn(&mut engine::Controller), blocks: usize) -> Vec<(i64, external::Act)> {
    let (mut c, mut r) = new(RATE);
    let mut orders = c.take_orders().unwrap();
    c.set_plan(plan(p, &sample(1))).unwrap();
    act(&mut c);
    let mut out = vec![[0.0; 2]; 700];
    (0..blocks).for_each(|_| assert_no_alloc(|| r.process(&mut out)));
    std::iter::from_fn(|| orders.pop().ok()).map(|o| ((o.at as f64 * RATE as f64 / 1e9).round() as i64, o.act)).collect()
}

fn external_row() -> (Project, Id) {
    let mut p = clicks(&[]);
    let external = External { port: "FM".into(), channel: 0, preset: None };
    p.apply(&AddExternal { name: "FM".into(), external }).unwrap();
    let id = p.channels[1].id;
    (p, id)
}

#[test]
fn synths_outside_get_notes_for_the_exact_frame() {
    use external::Act::*;
    let (mut p, id) = external_row();
    let note = |start, length, pitch| Note { start, length, pitch, velocity: 0.5, nudge: 0, roll: 1 };
    p.apply(&SetNotes { pattern: 1, channel: id, notes: vec![note(0, 480, 60), note(240, 240, 64), note(960, 240, 60)] }).unwrap();
    let got = orders(&p, |c| c.play().unwrap(), 60);
    let on = |note, pitch| On { note, pitch, velocity: 0.5 };
    let off = |note, pitch| Off { note, pitch };
    assert_eq!(got.iter().map(|o| o.0).collect::<Vec<_>>(), [0, 6000, 12000, 12000, 24000, 30000]);
    let acts: Vec<_> = got.iter().map(|o| o.1).collect();
    assert_eq!(acts, [on(1, 60), on(2, 64), off(1, 60), off(2, 64), on(3, 60), off(3, 60)]);
    let track = p.channels[1].track.unwrap();
    for mute in [SetChannelMuted { channel: id, muted: true }, SetTrackMuted { track, muted: true }, SetTrackSolo { track: p.channels[0].track.unwrap(), solo: true }] {
        let mut p = p.clone();
        p.apply(&mute).unwrap();
        assert!(orders(&p, |c| c.play().unwrap(), 60).is_empty(), "{mute:?}");
    }
}

#[test]
fn synths_outside_do_not_wait_for_what_is_played_live() {
    use external::Act::*;
    let (p, id) = external_row();
    let got = orders(&p, |c| { c.note_on(id, 60, 1.0).unwrap(); c.wheels(id, 0.5, 1.0).unwrap() }, 3);
    assert_eq!(got, [(0, On { note: 1, pitch: 60, velocity: 1.0 }), (0, Bend(0.5)), (0, Wheel(1.0))]);
    // Another row takes over the wheels.
    let got = orders(&p, |c| { c.wheels(id, 0.5, 1.0).unwrap(); c.wheels(1234, 1.0, 0.0).unwrap() }, 3);
    assert_eq!(got[2..], [(0, Bend(0.0)), (0, Wheel(0.0))]);
}

#[test]
fn the_pitch_wheel_bends_a_sound_that_plays() {
    let mut p = Project::default();
    p.apply(&AddChannel { name: "Tone".into(), sample: Some(SampleRef { hash: "x".into(), name: "x".into(), made: None }) }).unwrap();
    let id = p.channels[0].id;
    let tone = Arc::new(Sample { rate: RATE, frames: (0..RATE * 3).map(|i| [(i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin(); 2]).collect() });
    let crossings = |wheels: Option<(Id, f32, f32)>| {
        let (mut c, mut r) = new(RATE);
        c.set_plan(plan(&p, &tone)).unwrap();
        c.note_on(id, ROOT_PITCH, 1.0).unwrap();
        let mut out = vec![[0.0; 2]; 480];
        assert_no_alloc(|| r.process(&mut out));
        if let Some((channel, bend, wheel)) = wheels {
            c.wheels(channel, bend, wheel).unwrap();
        }
        let mut out = vec![[0.0; 2]; RATE as usize];
        out.chunks_mut(480).for_each(|b| assert_no_alloc(|| r.process(b)));
        out.windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0).count() as f64
    };
    let expect = |got: f64, hertz: f64| assert!((got - hertz).abs() <= 2.0, "{got} instead of {hertz}");
    expect(crossings(None), 440.0);
    expect(crossings(Some((id, 1.0, 0.0))), 440.0 * 2f64.powf(2.0 / 12.0));
    expect(crossings(Some((id, -1.0, 0.0))), 440.0 * 2f64.powf(-2.0 / 12.0));
    expect(crossings(Some((id + 99, 1.0, 1.0))), 440.0);
    // Vibrato goes up as far as down.
    expect(crossings(Some((id, 0.0, 1.0))), 440.0);
}

#[test]
fn the_song_can_move_the_wheels() {
    use external::Act::*;
    let (mut p, id) = external_row();
    let wheel = |target, points| Moves { start: 0, length: BAR, automation: Automation { target, points } };
    let point = |tick, value| Point { tick, value };
    p.apply(&AddMoves { moves: vec![
        wheel(Target::Bend { channel: id }, vec![point(0, 0.5), point(BAR, 1.0)]),
        wheel(Target::Wheel { channel: id }, vec![point(0, 1.0)]),
    ] }).unwrap();
    let (mut c, mut r) = new(RATE);
    let mut orders = c.take_orders().unwrap();
    let mut play = |c: &mut engine::Controller, p: &Project, act: &dyn Fn(&mut engine::Controller), blocks: usize| {
        c.set_plan(Plan::compile(p, Scene::Song, |_: &str| None::<Arc<Sample>>).unwrap()).unwrap();
        act(c);
        let mut out = vec![[0.0; 2]; 480];
        (0..blocks).for_each(|_| assert_no_alloc(|| r.process(&mut out)));
        std::iter::from_fn(|| orders.pop().ok()).map(|o| o.act).collect::<Vec<_>>()
    };
    let got = play(&mut c, &p, &|c| c.play().unwrap(), 50);
    let bends: Vec<_> = got.iter().filter_map(|a| if let Bend(b) = *a { Some(b) } else { None }).collect();
    assert_eq!(got.iter().filter(|a| matches!(a, Wheel(_))).collect::<Vec<_>>(), [&Wheel(1.0)]);
    assert!(bends.len() > 10 && bends.len() <= 128 && bends.windows(2).all(|w| w[0] < w[1]), "{bends:?}");
    // The keyboard adds to it, and an edit does not send all of it again.
    assert_eq!(play(&mut c, &p, &|c| c.wheels(id, 1.0, 0.0).unwrap(), 1), [Bend(1.0)]);
    // They return when the song stops, or when nothing moves them any more.
    let got = play(&mut c, &p, &|c| { c.wheels(id, 0.0, 0.0).unwrap(); c.stop().unwrap() }, 3);
    assert_eq!(got[got.len() - 2..], [Bend(0.0), Wheel(0.0)]);
    play(&mut c, &p, &|c| c.play().unwrap(), 20);
    p.song.clips.clear();
    assert_eq!(play(&mut c, &p, &|_| (), 2), [Bend(0.0), Wheel(0.0)]);
}

#[test]
fn what_follows_the_tempo_gets_even_pulses() {
    use external::Act::*;
    // At 120 BPM a pulse lasts 1000 frames, and this pattern a bar, 96 pulses.
    let mut p = clicks(&[0]);
    p.apply(&SetTempo { bpm: 120.0 }).unwrap();
    let got = orders(&p, |c| { c.clock(true).unwrap(); c.play().unwrap() }, 300);
    assert_eq!(got[..3], [(0, Start), (0, Clock), (1000, Clock)]);
    // It plays on through the end of the pattern without a hitch.
    assert_eq!(got.len(), 1 + 210);
    assert!(got[1..].iter().enumerate().all(|(i, o)| (o.0 - i as i64 * 1000).abs() <= 1 && o.1 == Clock), "{got:?}");
    // From elsewhere, it starts with the next step.
    let got = orders(&p, |c| { c.clock(true).unwrap(); c.seek(250.0).unwrap(); c.play().unwrap() }, 30);
    assert_eq!(got[0].1, Continue(2));
    assert_eq!((got[1].1, (got[1].0 - (480 - 250) * 25).abs() <= 1), (Clock, true));
    // Without anyone who follows, nothing is said.
    assert_eq!(orders(&p, |c| c.play().unwrap(), 30), []);
    let got = orders(&p, |c| { c.clock(true).unwrap(); c.play().unwrap() }, 1);
    assert_eq!(got.len(), 2);
}

/// Plays for some frames in blocks of 256.
fn listen(r: &mut engine::Renderer, frames: usize) -> Vec<usize> {
    let mut out = vec![[0.0; 2]; frames];
    out.chunks_mut(256).for_each(|b| r.process(b));
    onsets(&out)
}

#[test]
fn hits_play_early_late_and_in_rolls() {
    let mut p = clicks(&[0, 2, 4, 8]);
    let channel = p.channels[0].id;
    // A tick is 25 frames.
    for (step, nudge, roll) in [(2, 20, 1), (4, -20, 1), (8, 0, 3)] {
        p.apply(&SetHit { pattern: 1, channel, step, nudge, roll }).unwrap();
    }
    assert!(p.apply(&SetHit { pattern: 1, channel, step: 0, nudge: 121, roll: 1 }).is_err());
    assert!(p.apply(&SetHit { pattern: 1, channel, step: 0, nudge: 0, roll: 0 }).is_err());
    assert_eq!(onsets(&render_offline(plan(&p, &sample(1)), RATE, 1)), [0, 12_500, 23_500, 48_000, 50_000, 52_000]);
}

#[test]
fn rows_can_swing_on_their_own() {
    let mut p = clicks(&[1]);
    let channel = p.channels[0].id;
    p.apply(&SetSwing { amount: 0.5 }).unwrap();
    p.apply(&SetChannelSwing { channel, swing: Some(0.0) }).unwrap();
    assert_eq!(onsets(&render_offline(plan(&p, &sample(1)), RATE, 1)), [6000]);
    p.apply(&SetChannelSwing { channel, swing: None }).unwrap();
    assert_eq!(onsets(&render_offline(plan(&p, &sample(1)), RATE, 1)), [7500]);
}

#[test]
fn an_early_first_hit_is_neither_lost_nor_doubled() {
    let (mut p, s) = (clicks(&[0, 4]), sample(1));
    let channel = p.channels[0].id;
    p.apply(&SetHit { pattern: 1, channel, step: 0, nudge: -20, roll: 1 }).unwrap();
    let (mut c, mut r) = new(RATE);
    c.set_plan(plan(&p, &s)).unwrap();
    c.play().unwrap();
    // At once when playback starts, and ahead of time whenever it repeats.
    assert_eq!(listen(&mut r, 2 * 96_000), [0, 24_000, 95_500, 120_000, 191_500]);

    p.apply(&AddClip { lane: 0, pattern: 1, start: 0, length: 3 * BAR }).unwrap();
    let song = |p: &Project| Plan::compile(p, Scene::Song, |_: &str| Some(s.clone())).unwrap();
    let (mut c, mut r) = new(RATE);
    c.set_plan(song(&p)).unwrap();
    c.seek(BAR as f64).unwrap();
    // An edit while it is stopped must not bring back what came before.
    r.process(&mut [[0.0; 2]; 256]);
    c.set_plan(song(&p)).unwrap();
    c.play().unwrap();
    assert_eq!(listen(&mut r, 96_000), [0, 24_000, 95_500]);
    // Looping the second bar plays its own first hit, not that of the third.
    let (mut c, mut r) = new(RATE);
    c.set_plan(song(&p)).unwrap();
    c.set_loop(Some((BAR as f64, 2.0 * BAR as f64))).unwrap();
    c.seek(BAR as f64).unwrap();
    c.play().unwrap();
    assert_eq!(listen(&mut r, 2 * 96_000), [0, 24_000, 96_000, 120_000]);
}

#[test]
fn a_moved_hit_still_cuts_the_one_before() {
    let mut p = clicks(&[0, 1]);
    let channel = p.channels[0].id;
    p.apply(&SetHit { pattern: 1, channel, step: 1, nudge: -40, roll: 1 }).unwrap();
    let out = render_offline(plan(&p, &sample(90_000)), RATE, 1);
    assert_eq!([out[3000][0], out[8000][0]].map(|x| x.round()), [1.0, 1.0]);
}
