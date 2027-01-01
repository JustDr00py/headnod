use crate::{Bank, Error as Unreadable, audio::decode};
use dsp::Sample;
use model::{BAR, Clip, Command, Content, EditError, EffectKind, Note, Project, ROOT_PITCH, STEP, Synth, Target, Wave};
use std::error::Error;

/// Recorded sounds that come with the app. `assets/kit/README.md` says where they are from.
const RECORDED: [(&str, &[u8]); 10] = [
    ("Kick", include_bytes!("../../../assets/kit/Kick.flac")),
    ("Snare", include_bytes!("../../../assets/kit/Snare.flac")),
    ("Soft snare", include_bytes!("../../../assets/kit/Soft snare.flac")),
    ("Clap", include_bytes!("../../../assets/kit/Clap.flac")),
    ("Snap", include_bytes!("../../../assets/kit/Snap.flac")),
    ("Closed hat", include_bytes!("../../../assets/kit/Closed hat.flac")),
    ("Open hat", include_bytes!("../../../assets/kit/Open hat.flac")),
    ("Rim", include_bytes!("../../../assets/kit/Rim.flac")),
    ("Low tom", include_bytes!("../../../assets/kit/Low tom.flac")),
    ("High tom", include_bytes!("../../../assets/kit/High tom.flac")),
];

/// The folder of the Sound Library that is part of the app.
pub const BUILT_IN: &str = "built-in";
const SYNTH: &str = "Synth ";

/// The names of all built-in sounds: the recorded ones, then the synthesized ones.
pub fn built_in() -> Vec<String> {
    let synths = dsp::kit::starter().into_iter().map(|(name, _)| format!("{SYNTH}{}", name.to_lowercase()));
    RECORDED.iter().map(|(name, _)| name.to_string()).chain(synths).collect()
}

/// Reads a sound by a name from `built_in`.
pub(crate) fn read_built_in(name: &str) -> Result<Sample, Unreadable> {
    if let Some((_, data)) = RECORDED.iter().find(|(n, _)| *n == name) {
        return decode(Box::new(std::io::Cursor::new(*data)), "flac");
    }
    let synth = name.strip_prefix(SYNTH).and_then(|s| dsp::kit::starter().into_iter().find(|(n, _)| n.eq_ignore_ascii_case(s)));
    synth.map(|(_, sample)| sample).ok_or_else(|| Unreadable::Decode(format!("there is no built-in sound called {name}")))
}

/// The starter kit: recorded where there is a recording, and synthesized otherwise.
fn kit() -> impl Iterator<Item = (&'static str, Sample)> {
    dsp::kit::starter().into_iter().map(|(name, synth)| (name, read_built_in(name).unwrap_or(synth)))
}

/// An empty pattern with the starter kit loaded.
pub fn starter(bank: &mut Bank) -> Result<Project, EditError> {
    let mut p = Project::default();
    p.apply(&Command::SetTempo { bpm: 90.0 })?;
    for (name, sample) in kit() {
        p.apply(&Command::AddChannel { name: name.into(), sample: Some(bank.add(name, sample)) })?;
    }
    Ok(p)
}

/// One digit per step: velocity from 1 to 9.
type Rows = &'static [(&'static str, &'static str)];
/// (step, steps it lasts, semitones from the root, velocity)
type Line = &'static [(u32, u32, i32, f32)];
/// A pattern: its name, its drums and its notes.
type Part = (&'static str, Rows, &'static [(&'static str, Line)]);

/// Two bars each. The parts are in C minor.
const BEAT: Rows = &[
    ("Kick", "9......5..8.....9..4...6..8....."),
    ("Snare", "....9..2....9.......9..2.2..9..3"),
    ("Closed hat", "7.5.7.5.7.5.7.4.7.5.735.7.5.7..."),
    ("Open hat", "..............................6."),
    ("Shaker", "..3...3...3...3...3...3...3...3."),
    ("Vinyl", "9..............................."),
];
/// The same, until a fill leads into the next part.
const FILL: Rows = &[
    ("Kick", "9......5..8.....9..4..8........."),
    ("Snare", "....9..2....9.......9..2..5.7.89"),
    ("Closed hat", "7.5.7.5.7.5.7.4.7.5.735.5......."),
    ("Open hat", "........................6......."),
    ("Shaker", "..3...3...3...3...3...3........."),
    ("Vinyl", "9..............................."),
];
const INTRO: Rows = &[("Shaker", "..3...3...3...3...3...3...3...3."), ("Vinyl", "9...............................")];
const BREAK: Rows = &[
    ("Rim", "....6.......6..3....6.......6..."),
    ("Closed hat", "5...4...5...4...5...4...5...4.4."),
    ("Vinyl", "9..............................."),
];
const BASS: Line = &[(0, 3, 0, 0.9), (7, 1, 0, 0.55), (10, 2, 3, 0.75), (14, 2, -2, 0.7), (16, 3, 5, 0.9), (23, 1, 5, 0.55), (26, 3, -5, 0.85), (30, 2, -2, 0.6)];
const KEYS: Line = &[(0, 6, 0, 0.8), (11, 2, 0, 0.4), (16, 6, -7, 0.75), (26, 5, -5, 0.55)];
/// Asks in the first bar and answers in the second.
const MELODY: Line = &[
    (2, 2, 15, 0.75), (5, 1, 12, 0.6), (6, 3, 10, 0.75), (11, 3, 7, 0.65),
    (18, 2, 12, 0.75), (21, 2, 15, 0.7), (24, 1, 12, 0.6), (26, 5, 10, 0.75),
];

/// An original boom bap song of a minute and a half, using the starter kit and the synth.
pub fn demo(bank: &mut Bank) -> Result<Project, Box<dyn Error>> {
    let mut p = Project::default();
    p.apply(&Command::SetProjectName { name: "Boom bap demo".into() })?;
    p.apply(&Command::SetTempo { bpm: 90.0 })?;
    p.apply(&Command::SetMasterGain { gain: 0.8 })?;
    p.apply(&Command::SetSwing { amount: 0.35 })?;
    for (name, sample) in kit() {
        p.apply(&Command::AddChannel { name: name.into(), sample: Some(bank.add(name, sample)) })?;
    }
    let lead = Synth {
        wave: Wave::Triangle, detune: 9.0, sub: 0.1, noise: 0.03, cutoff: 1400.0, resonance: 0.15, sweep: 1.0,
        sweep_decay: 0.3, attack: 0.012, decay: 0.6, sustain: 0.5, release: 0.3,
    };
    p.apply(&Command::AddSynth { name: "Lead".into(), synth: lead })?;
    let id = |p: &Project, name: &str| p.channels.iter().find(|c| c.name == name).map(|c| c.id).ok_or("missing kit sound");
    let parts: [Part; 5] = [
        ("Beat", BEAT, &[("Bass", BASS), ("Keys", KEYS)]),
        ("Beat with fill", FILL, &[("Bass", BASS), ("Keys", KEYS)]),
        ("Intro", INTRO, &[("Keys", KEYS)]),
        ("Break", BREAK, &[("Bass", BASS), ("Keys", KEYS)]),
        ("Melody", &[], &[("Lead", MELODY)]),
    ];
    let mut patterns = vec![];
    for (i, (name, rows, lines)) in parts.into_iter().enumerate() {
        if i > 0 {
            p.apply(&Command::AddPattern { name: name.into() })?;
        }
        let pattern = p.patterns[i].id;
        patterns.push(pattern);
        p.apply(&Command::RenamePattern { pattern, name: name.into() })?;
        p.apply(&Command::SetPatternSteps { pattern, steps: 32 })?;
        for (name, row) in rows {
            let channel = id(&p, name)?;
            for (step, c) in (0..).zip(row.chars()) {
                let Some(v) = c.to_digit(10) else { continue };
                p.apply(&Command::SetStep { pattern, channel, step, velocity: Some(v as f32 / 9.0) })?;
                // The main snares drag a little behind and the shaker pushes, as a drummer would play it.
                let nudge = match *name {
                    "Snare" if v == 9 => 20,
                    "Shaker" => -12,
                    _ => 0,
                };
                let roll = if *name == "Snare" && step == 30 { 2 } else { 1 };
                if nudge != 0 || roll > 1 {
                    p.apply(&Command::SetHit { pattern, channel, step, nudge, roll })?;
                }
            }
        }
        for (name, line) in lines {
            let notes = line.iter().map(|&(step, steps, semitones, velocity)| Note {
                start: step * STEP, length: steps * STEP, pitch: (ROOT_PITCH as i32 + semitones) as u8, velocity, nudge: 0, roll: 1
            }).collect();
            p.apply(&Command::SetNotes { pattern, channel: id(&p, name)?, notes })?;
        }
    }
    // The hats swing more than the rest.
    p.apply(&Command::SetChannelSwing { channel: id(&p, "Closed hat")?, swing: Some(0.45) })?;
    for (name, gain, pan) in [
        ("Kick", 1.05, 0.0), ("Snare", 0.64, 0.0), ("Closed hat", 0.32, 0.15), ("Open hat", 0.28, 0.15),
        ("Shaker", 0.25, -0.35), ("Bass", 0.42, 0.0), ("Keys", 0.48, -0.1), ("Vinyl", 0.35, 0.0), ("Rim", 0.6, 0.1), ("Lead", 0.75, 0.12),
    ] {
        let channel = id(&p, name)?;
        p.apply(&Command::SetChannelGain { channel, gain })?;
        p.apply(&Command::SetChannelPan { channel, pan })?;
    }
    // Dusty keys, bass that makes way for the kick, and gentle glue on the mix.
    type Setup = (Option<&'static str>, EffectKind, &'static [(&'static str, f32)]);
    let effects: [Setup; 7] = [
        (Some("Keys"), EffectKind::Lofi, &[]),
        (Some("Keys"), EffectKind::Filter, &[("cutoff", 2600.0)]),
        (Some("Keys"), EffectKind::Delay, &[("mix", 0.12), ("tone", 2000.0)]),
        (Some("Lead"), EffectKind::Delay, &[("mix", 0.2), ("tone", 2400.0)]),
        (Some("Bass"), EffectKind::Compressor, &[("threshold", -24.0), ("ratio", 2.5), ("attack", 0.003)]),
        (None, EffectKind::Compressor, &[("threshold", -14.0), ("ratio", 2.0), ("attack", 0.03), ("gain", 1.0)]),
        (None, EffectKind::Limiter, &[]),
    ];
    let track = |p: &Project, name: &str| p.mixer.tracks.iter().find(|t| t.name == name).map(|t| t.id).ok_or("missing kit track");
    for (owner, kind, values) in effects {
        let owner_id = owner.map(|name| track(&p, name)).transpose()?;
        p.apply(&Command::AddEffect { track: owner_id, kind })?;
        let effect = p.next_id - 1;
        for &(name, value) in values {
            p.apply(&Command::SetEffect { effect, name: name.into(), value })?;
        }
        if owner == Some("Bass") {
            let kick = Some(track(&p, "Kick")?);
            p.apply(&Command::SetEffectKey { effect, track: kick })?;
        }
    }
    // One room for the drums and keys to share.
    p.apply(&Command::AddShared { name: "Room".into(), kind: EffectKind::Reverb })?;
    let room = track(&p, "Room")?;
    let reverb = p.next_id - 1;
    p.apply(&Command::SetEffect { effect: reverb, name: "decay".into(), value: 0.7 })?;
    for (name, amount) in [("Snare", 0.12), ("Closed hat", 0.04), ("Keys", 0.1), ("Rim", 0.15), ("Lead", 0.18)] {
        p.apply(&Command::SetSend { track: track(&p, name)?, to: room, amount })?;
    }
    // Intro, verse, hook, break, hook and the intro again. Everything repeats but the fills.
    let &[beat, fill, intro, quiet, melody] = patterns.as_slice() else { return Err("missing pattern".into()) };
    for (lane, pattern, start, bars) in [
        (0, intro, 0, 4), (0, beat, 4, 6), (0, fill, 10, 2), (0, beat, 12, 6), (0, fill, 18, 2), (0, quiet, 20, 4),
        (0, beat, 24, 6), (0, fill, 30, 2), (0, intro, 32, 4), (1, melody, 12, 8), (1, melody, 24, 8),
    ] {
        p.apply(&Command::AddClip { lane, pattern, start: start * BAR, length: bars * BAR })?;
    }
    // Fade out over the last four bars.
    p.apply(&Command::AddAutomation { target: Target::Master, lane: Some(2), start: 32 * BAR, length: 4 * BAR })?;
    if let Some(Clip { content: Content::Automation(a), .. }) = p.song.clips.last_mut() {
        a.points[1].value = 0.0;
    }
    Ok(p)
}
