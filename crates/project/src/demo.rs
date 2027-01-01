use crate::{Bank, Error as Unreadable, audio::decode};
use dsp::Sample;
use model::{BAR, Clip, Command, Content, EditError, EffectKind, Note, Project, ROOT_PITCH, STEP, Target};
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

/// An original two-bar boom bap groove using the starter kit.
pub fn demo(bank: &mut Bank) -> Result<Project, Box<dyn Error>> {
    let mut p = Project::default();
    p.apply(&Command::SetProjectName { name: "Boom bap demo".into() })?;
    p.apply(&Command::SetTempo { bpm: 90.0 })?;
    p.apply(&Command::SetMasterGain { gain: 0.68 })?;
    p.apply(&Command::SetSwing { amount: 0.35 })?;
    for (name, sample) in kit() {
        p.apply(&Command::AddChannel { name: name.into(), sample: Some(bank.add(name, sample)) })?;
    }
    p.apply(&Command::SetPatternSteps { pattern: 1, steps: 32 })?;
    let id = |p: &Project, name: &str| p.channels.iter().find(|c| c.name == name).map(|c| c.id).ok_or("missing kit sound");
    // One digit per step: velocity from 1 to 9.
    let rows = [
        ("Kick", "9......5..8.....9..4...6..8....."),
        ("Snare", "....9..2....9.......9..2.2..9..3"),
        ("Closed hat", "7.5.7.5.7.5.7.4.7.5.735.7.5.7..."),
        ("Open hat", "..............................6."),
        ("Shaker", "..3...3...3...3...3...3...3...3."),
        ("Vinyl", "9..............................."),
    ];
    for (name, row) in rows {
        let channel = id(&p, name)?;
        for (step, c) in row.chars().enumerate() {
            if let Some(v) = c.to_digit(10) {
                p.apply(&Command::SetStep { pattern: 1, channel, step: step as u32, velocity: Some(v as f32 / 9.0) })?;
            }
        }
    }
    // (step, semitones from the root, velocity)
    let bass = [(0, 0, 0.9), (7, 0, 0.6), (10, 3, 0.8), (14, -2, 0.7), (16, -4, 0.9), (23, -4, 0.6), (26, -5, 0.85), (30, -2, 0.6)];
    let keys = [(0, 0, 0.8), (11, 0, 0.45), (16, -4, 0.8), (26, -5, 0.6)];
    for (name, line) in [("Bass", &bass[..]), ("Keys", &keys[..])] {
        let notes = line.iter().map(|&(step, semitones, velocity)| Note {
            start: step * STEP, length: 2 * STEP, pitch: (ROOT_PITCH as i32 + semitones) as u8, velocity, nudge: 0, roll: 1
        }).collect();
        p.apply(&Command::SetNotes { pattern: 1, channel: id(&p, name)?, notes })?;
    }
    for (name, gain, pan) in [
        ("Kick", 1.05, 0.0), ("Snare", 0.64, 0.0), ("Closed hat", 0.32, 0.15), ("Open hat", 0.28, 0.15),
        ("Shaker", 0.25, -0.35), ("Bass", 0.5, 0.0), ("Keys", 0.3, -0.1), ("Vinyl", 0.15, 0.0),
    ] {
        let channel = id(&p, name)?;
        p.apply(&Command::SetChannelGain { channel, gain })?;
        p.apply(&Command::SetChannelPan { channel, pan })?;
    }
    // Dusty keys, bass that makes way for the kick, and gentle glue on the mix.
    type Setup = (Option<&'static str>, EffectKind, &'static [(&'static str, f32)]);
    let effects: [Setup; 6] = [
        (Some("Keys"), EffectKind::Lofi, &[]),
        (Some("Keys"), EffectKind::Filter, &[("cutoff", 2600.0)]),
        (Some("Keys"), EffectKind::Delay, &[("mix", 0.12), ("tone", 2000.0)]),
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
    for (name, amount) in [("Snare", 0.12), ("Closed hat", 0.04), ("Keys", 0.1)] {
        p.apply(&Command::SetSend { track: track(&p, name)?, to: room, amount })?;
    }
    // A short song: a drumless intro, the full beat, then the intro again.
    p.apply(&Command::DuplicatePattern { pattern: 1 })?;
    let intro = p.patterns[1].id;
    p.patterns[1].name = "Intro".into();
    for name in ["Kick", "Snare", "Closed hat", "Open hat", "Bass"] {
        p.apply(&Command::SetNotes { pattern: intro, channel: id(&p, name)?, notes: vec![] })?;
    }
    for (lane, pattern, start, bars) in [(0, intro, 0, 2), (1, 1, 2, 8), (0, intro, 10, 2)] {
        p.apply(&Command::AddClip { lane, pattern, start: start * BAR, length: bars * BAR })?;
    }
    // Fade out over the last two bars.
    p.apply(&Command::AddAutomation { target: Target::Master, lane: Some(2), start: 10 * BAR, length: 2 * BAR })?;
    if let Some(Clip { content: Content::Automation(a), .. }) = p.song.clips.last_mut() {
        a.points[1].value = 0.0;
    }
    Ok(p)
}
