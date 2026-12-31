//! Listens to every connected MIDI keyboard, including ones plugged in later.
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

/// Reads note messages and ignores everything else.
pub fn parse(bytes: &[u8]) -> Option<MidiNote> {
    let &[status, pitch, velocity] = bytes else { return None };
    let velocity = match status & 0xF0 {
        // By convention, a note-on with no velocity is a note-off.
        0x90 if velocity > 0 => Some((velocity & 127) as f32 / 127.0),
        0x80 | 0x90 => None,
        _ => return None,
    };
    Some(MidiNote { channel: status & 0x0F, pitch: pitch & 127, velocity })
}

/// Starts listening in the background. `changed` receives the keyboard names when they change.
pub fn listen(name: &'static str, note: impl Fn(MidiNote) + Send + Sync + 'static, changed: impl Fn(Vec<String>) + Send + 'static) {
    let note = Arc::new(note);
    std::thread::spawn(move || {
        let mut open: HashMap<String, (String, MidiInputConnection<()>)> = HashMap::new();
        loop {
            if let Ok(scan) = MidiInput::new(name) {
                let ports: Vec<_> = scan
                    .ports()
                    .into_iter()
                    .filter_map(|p| Some((p.id(), scan.port_name(&p).ok()?, p)))
                    // The system's loopback port is not an instrument.
                    .filter(|(_, label, _)| !label.starts_with("Midi Through"))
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
                    let note = note.clone();
                    let handler = move |_, bytes: &[u8], _: &mut ()| {
                        if let Some(n) = parse(bytes) {
                            note(n);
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
    fn only_notes_are_read() {
        assert_eq!(parse(&[0x93, 60, 127]), Some(MidiNote { channel: 3, pitch: 60, velocity: Some(1.0) }));
        assert_eq!(parse(&[0x90, 60, 0]), Some(MidiNote { channel: 0, pitch: 60, velocity: None }));
        assert_eq!(parse(&[0x80, 60, 64]), Some(MidiNote { channel: 0, pitch: 60, velocity: None }));
        assert_eq!(parse(&[0xB0, 1, 64]), None);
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
        listen("Listener test", move |n| notes_tx.send(n).unwrap(), move |n| names_tx.send(n).unwrap());
        std::thread::sleep(Duration::from_millis(300));
        let mut keys = midir::MidiOutput::new("Virtual keys").unwrap().create_virtual("Virtual keys").unwrap();
        while !names.recv_timeout(Duration::from_secs(5)).unwrap().iter().any(|n| n.contains("Virtual keys")) {}
        keys.send(&[0x90, 64, 127]).unwrap();
        keys.send(&[0x80, 64, 0]).unwrap();
        let next = || notes.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!([next(), next()], [MidiNote { channel: 0, pitch: 64, velocity: Some(1.0) }, MidiNote { channel: 0, pitch: 64, velocity: None }]);
        keys.close();
        while names.recv_timeout(Duration::from_secs(5)).unwrap().iter().any(|n| n.contains("Virtual keys")) {}
    }
}
