//! Listens to every connected MIDI keyboard, including ones plugged in later.
use crate::external::plain;
use midir::{Ignore, MidiInput, MidiInputConnection};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MidiNote {
    /// 0 to 15. Controllers often use one for their keys and another for their pads.
    pub channel: u8,
    pub pitch: u8,
    /// `None` when the key is let go.
    pub velocity: Option<f32>,
}

/// Something done on a keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Midi {
    Note(MidiNote),
    /// The pitch wheel, from -1 to 1.
    Bend(f32),
    /// A knob, pedal or the mod wheel, from 0 to 1. The number tells which.
    Control { channel: u8, number: u8, value: f32 },
}

/// The control numbers that mean the same on every keyboard.
pub const WHEEL: u8 = 1;
pub const PEDAL: u8 = 64;

/// Reads one message. `None` for those that nothing is done with.
pub fn parse(bytes: &[u8]) -> Option<Midi> {
    let &[status, a, b] = bytes else { return None };
    let (channel, a, b) = (status & 0x0F, a & 127, b & 127);
    // By convention, a note-on with no velocity is a note-off.
    let note = |velocity| Some(Midi::Note(MidiNote { channel, pitch: a, velocity }));
    match status & 0xF0 {
        0x90 if b > 0 => note(Some(b as f32 / 127.0)),
        0x80 | 0x90 => note(None),
        0xB0 => Some(Midi::Control { channel, number: a, value: b as f32 / 127.0 }),
        0xE0 => {
            let value = (b as i32 * 128 + a as i32 - 8192) as f32;
            Some(Midi::Bend(value / if value < 0.0 { 8192.0 } else { 8191.0 }))
        }
        _ => None,
    }
}

/// Starts listening in the background. `heard` gets the keyboard's name too. `changed` receives the keyboard names when they change.
pub fn listen(name: &'static str, heard: impl Fn(&str, Midi) + Send + Sync + 'static, changed: impl Fn(Vec<String>) + Send + 'static) {
    let heard = Arc::new(heard);
    std::thread::spawn(move || {
        let mut open: HashMap<String, (String, MidiInputConnection<()>)> = HashMap::new();
        loop {
            if let Ok(scan) = MidiInput::new(name) {
                let ports: Vec<_> = scan
                    .ports()
                    .into_iter()
                    .filter_map(|p| Some((p.id(), scan.port_name(&p).ok()?, p)))
                    // Neither the system's loopback port nor our own connections are instruments.
                    .filter(|(_, label, _)| !label.starts_with("Midi Through") && !label.starts_with(&format!("{name}:")))
                    .collect();
                let before = open.len();
                open.retain(|id, _| ports.iter().any(|(p, _, _)| p == id));
                let mut different = open.len() != before;
                for (id, label, port) in ports {
                    if open.contains_key(&id) {
                        continue;
                    }
                    let Ok(mut input) = MidiInput::new(name) else { continue };
                    input.ignore(Ignore::All);
                    let (heard, from) = (heard.clone(), plain(&label).to_string());
                    let handler = move |_, bytes: &[u8], _: &mut ()| {
                        if let Some(m) = parse(bytes) {
                            heard(&from, m);
                        }
                    };
                    if let Ok(c) = input.connect(&port, "keys", handler, ()) {
                        open.insert(id, (label, c));
                        different = true;
                    }
                }
                if different {
                    let mut names: Vec<_> = open.values().map(|(n, _)| n.clone()).collect();
                    names.sort();
                    changed(names);
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_read() {
        let note = |channel, velocity| Some(Midi::Note(MidiNote { channel, pitch: 60, velocity }));
        assert_eq!(parse(&[0x93, 60, 127]), note(3, Some(1.0)));
        assert_eq!(parse(&[0x90, 60, 0]), note(0, None));
        assert_eq!(parse(&[0x80, 60, 64]), note(0, None));
        assert_eq!(parse(&[0xB2, PEDAL, 127]), Some(Midi::Control { channel: 2, number: PEDAL, value: 1.0 }));
        assert_eq!([[0, 0], [0, 64], [127, 127]].map(|[a, b]| parse(&[0xE0, a, b])), [-1.0, 0.0, 1.0].map(|x| Some(Midi::Bend(x))));
        assert_eq!(parse(&[0xF8]), None);
    }

    /// Needs a system MIDI sequencer, so it does not run in CI: `cargo test -p engine -- --ignored`.
    #[test]
    #[ignore]
    fn hears_a_keyboard_plugged_in_later() {
        use midir::os::unix::VirtualOutput;
        use std::sync::mpsc::channel;
        let (notes_tx, notes) = channel();
        let (names_tx, names) = channel();
        listen("Listener test", move |_, n| notes_tx.send(n).unwrap(), move |n| names_tx.send(n).unwrap());
        std::thread::sleep(Duration::from_millis(300));
        let mut keys = midir::MidiOutput::new("Virtual keys").unwrap().create_virtual("Virtual keys").unwrap();
        while !names.recv_timeout(Duration::from_secs(5)).unwrap().iter().any(|n| n.contains("Virtual keys")) {}
        keys.send(&[0x90, 64, 127]).unwrap();
        keys.send(&[0x80, 64, 0]).unwrap();
        let next = || notes.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!([next(), next()], [Some(1.0), None].map(|velocity| Midi::Note(MidiNote { channel: 0, pitch: 64, velocity })));
        keys.close();
        while names.recv_timeout(Duration::from_secs(5)).unwrap().iter().any(|n| n.contains("Virtual keys")) {}
    }
}
