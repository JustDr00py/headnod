//! A pretend synthesizer with keys, for the app test. It prints every message that it gets, with the seconds since it
//! started, and sends the lines that it reads, such as `144 60 100`, as if they were played on it.
use midir::os::unix::{VirtualInput, VirtualOutput};
use std::io::Write;
use std::time::Instant;

const NAME: &str = "Test synth";

fn main() {
    let start = Instant::now();
    let print = move |_, bytes: &[u8], _: &mut ()| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{:.6} {}", start.elapsed().as_secs_f64(), bytes.iter().map(u8::to_string).collect::<Vec<_>>().join(" "));
        let _ = out.flush();
    };
    let _open = midir::MidiInput::new(NAME).unwrap().create_virtual(NAME, print, ()).unwrap();
    let mut keys = midir::MidiOutput::new(NAME).unwrap().create_virtual(NAME).unwrap();
    for line in std::io::stdin().lines() {
        let bytes: Vec<u8> = line.unwrap().split_whitespace().map(|n| n.parse().unwrap()).collect();
        keys.send(&bytes).unwrap();
    }
}
