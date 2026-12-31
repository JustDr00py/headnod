//! A pretend MIDI controller for the app test. Each line it reads, such as `9 36 100`, is a MIDI channel (from 0),
//! a note and how hard it is hit, or 0 to let go. A first number
//! from 128 on is a whole status byte, for other messages.
use midir::os::unix::VirtualOutput;

fn main() {
    let mut out = midir::MidiOutput::new("Test pads").unwrap().create_virtual("Test pads").unwrap();
    for line in std::io::stdin().lines() {
        let n: Vec<u8> = line.unwrap().split_whitespace().map(|n| n.parse().unwrap()).collect();
        out.send(&[if n[0] < 128 { 0x90 | n[0] } else { n[0] }, n[1], n[2]]).unwrap();
    }
}
