use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use dsp::{Frame, Sample};
use engine::{Plan, Scene, new, render_offline};
use model::{Command::*, *};
use std::sync::Arc;

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const RATE: u32 = 48_000;

/// One channel at unity gain whose sample is a single-frame click.
fn clicks(steps: &[u32]) -> Project {
    let mut p = Project::default();
    p.apply(&AddChannel { name: "Click".into(), sample: Some(SampleRef { hash: "x".into(), name: "x".into() }) }).unwrap();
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
    Plan::compile(p, Scene::Pattern(1), |_| Some(s.clone())).unwrap()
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
    let note = |start, length, pitch| Note { start, length, pitch, velocity: 0.1 };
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
    let note = |start, length| Note { start, length, pitch: 60, velocity: 1.0 };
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
    let notes = (0..64).map(|i| Note { start: i * 30, length: 3000, pitch: 30 + i as u8, velocity: 0.5 }).collect();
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
    let song = Plan::compile(&p, Scene::Song, |_| Some(s.clone())).unwrap();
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
