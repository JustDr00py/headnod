//! Plays synthesizers outside the computer through MIDI, in time with what is heard.
use crate::record::now;
use model::{External, Id};
use rtrb::{Consumer, Producer};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// Something for a row's synthesizer to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Order {
    /// When, on the clock that the recorder shares, or 0 for at once.
    pub at: i64,
    pub row: Id,
    pub act: Act,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// Each note has a number, so that the end of an earlier one cannot stop a later one.
    On { note: u64, pitch: u8, velocity: f32 },
    Off { note: u64, pitch: u8 },
    /// From -1 to 1.
    Bend(f32),
    /// From 0 to 1.
    Wheel(f32),
    /// The song starts from its beginning, for everything that follows the tempo. The row does not matter for these.
    Start,
    /// The song starts elsewhere, by its number of steps.
    Continue(u16),
    Stop,
    /// One of 24 in a beat.
    Clock,
}

/// The audio thread's side.
pub(crate) struct Desk {
    orders: Producer<Order>,
    /// When the frame 0 of the current block is heard.
    pub start: i64,
    /// Nanoseconds in a frame.
    pub frame: f64,
    /// Whether someone is playing right now, who should not have to wait.
    pub live: bool,
}

impl Desk {
    pub fn new(orders: Producer<Order>, rate: u32) -> Self {
        Self { orders, start: 0, frame: 1e9 / rate as f64, live: false }
    }

    pub fn send(&mut self, frame: usize, row: Id, act: Act) {
        let at = if self.live { 0 } else { self.start + (frame as f64 * self.frame) as i64 };
        // Only fills up while nobody listens.
        let _ = self.orders.push(Order { at, row, act });
    }
}

/// What the system calls a connection, without the numbers that change each time it is plugged in.
pub fn plain(label: &str) -> &str {
    match label.rsplit_once(' ') {
        Some((name, end)) if end.split(':').count() == 2 && end.split(':').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) => name,
        _ => label,
    }
}

/// Decides what is sent when. `send` gets a connection's name and a MIDI message.
#[derive(Default)]
struct Player {
    rows: HashMap<Id, External>,
    /// In the order of time, and of arrival.
    queue: BTreeMap<(i64, u64), Order>,
    count: u64,
    /// Connections that follow the tempo, and whether they run.
    clocks: HashSet<String>,
    running: bool,
    /// The note that sounds on each key, and where.
    sounding: HashMap<(Id, u8), (u64, External)>,
}

impl Player {
    fn add(&mut self, order: Order) {
        self.count += 1;
        self.queue.insert((order.at, self.count), order);
    }

    fn next(&self) -> Option<i64> {
        self.queue.keys().next().map(|k| k.0)
    }

    fn play(&mut self, time: i64, send: &mut impl FnMut(&str, &[u8])) {
        while self.next().is_some_and(|at| at <= time) {
            let Some((_, Order { row, act, .. })) = self.queue.pop_first() else { return };
            if let Act::Start | Act::Continue(_) | Act::Stop | Act::Clock = act {
                self.tell(act, send);
                continue;
            }
            let Some(to) = self.rows.get(&row).cloned() else { continue };
            match act {
                Act::On { note, pitch, velocity } => {
                    self.end(row, pitch, None, send);
                    send(&to.port, &[0x90 | to.channel, pitch & 127, (velocity * 127.0).round().clamp(1.0, 127.0) as u8]);
                    self.sounding.insert((row, pitch), (note, to));
                }
                Act::Off { note, pitch } => self.end(row, pitch, Some(note), send),
                Act::Bend(amount) => {
                    // There is one step less above the middle than below.
                    let value = (8192.0 + amount.clamp(-1.0, 1.0) * if amount < 0.0 { 8192.0 } else { 8191.0 }).round() as u16;
                    send(&to.port, &[0xE0 | to.channel, (value & 127) as u8, (value >> 7) as u8]);
                }
                Act::Wheel(amount) => send(&to.port, &[0xB0 | to.channel, 1, (amount.clamp(0.0, 1.0) * 127.0).round() as u8]),
                Act::Start | Act::Continue(_) | Act::Stop | Act::Clock => {}
            }
        }
    }

    /// Tells everything that follows the tempo.
    fn tell(&mut self, act: Act, send: &mut impl FnMut(&str, &[u8])) {
        for port in &self.clocks {
            match act {
                Act::Start => send(port, &[0xFA]),
                Act::Continue(steps) => {
                    let steps = steps.min(16_383);
                    send(port, &[0xF2, (steps & 127) as u8, (steps >> 7) as u8]);
                    send(port, &[0xFB]);
                }
                Act::Stop => send(port, &[0xFC]),
                _ => send(port, &[0xF8]),
            }
        }
        match act {
            Act::Start | Act::Continue(_) => self.running = true,
            Act::Stop => self.running = false,
            _ => {}
        }
    }

    fn set_clocks(&mut self, clocks: HashSet<String>, send: &mut impl FnMut(&str, &[u8])) {
        // One that no longer follows would play on by itself.
        self.clocks.difference(&clocks).filter(|_| self.running).for_each(|port| send(port, &[0xFC]));
        self.clocks = clocks;
    }

    /// Ends the note on a key, if it is still the same one.
    fn end(&mut self, row: Id, pitch: u8, note: Option<u64>, send: &mut impl FnMut(&str, &[u8])) {
        if self.sounding.get(&(row, pitch)).is_some_and(|(n, _)| note.is_none_or(|note| note == *n))
            && let Some((_, at)) = self.sounding.remove(&(row, pitch))
        {
            send(&at.port, &[0x80 | at.channel, pitch & 127, 0]);
        }
    }

    fn set(&mut self, rows: HashMap<Id, External>, send: &mut impl FnMut(&str, &[u8])) {
        let old = std::mem::replace(&mut self.rows, rows);
        let moved: Vec<_> = self.sounding.iter().filter(|((row, _), (_, at))| self.rows.get(row).is_none_or(|to| (&to.port, to.channel) != (&at.port, at.channel))).map(|(k, _)| *k).collect();
        moved.into_iter().for_each(|(row, pitch)| self.end(row, pitch, None, send));
        self.rows.iter().filter(|(row, to)| old.get(row) != Some(to)).for_each(|(_, to)| choose(to, send));
    }

    /// Stops everything at once.
    fn silence(&mut self, send: &mut impl FnMut(&str, &[u8])) {
        self.queue.clear();
        for ((_, pitch), (_, at)) in self.sounding.drain() {
            send(&at.port, &[0x80 | at.channel, pitch & 127, 0]);
        }
        if self.running {
            self.tell(Act::Stop, send);
        }
    }
}

/// Chooses a row's sound on the synthesizer.
fn choose(to: &External, send: &mut impl FnMut(&str, &[u8])) {
    if let Some(preset) = to.preset {
        send(&to.port, &[0xC0 | to.channel, preset & 127]);
    }
}

enum Message {
    Orders(Consumer<Order>),
    Rows(HashMap<Id, External>, HashSet<String>),
    Open(String, midir::MidiOutputConnection),
    Gone(String),
    Silence(Sender<()>),
}

/// The synthesizers that are connected to the computer.
pub struct Externals {
    player: Sender<Message>,
    wanted: Sender<HashSet<String>>,
}

impl Externals {
    /// Keeps looking for them in the background. `changed` receives their names when they change.
    pub fn start(name: &'static str, changed: impl Fn(Vec<String>) + Send + 'static) -> Self {
        let (player, messages) = channel();
        let (wanted, wishes) = channel();
        std::thread::spawn(move || run(&messages));
        let to = player.clone();
        std::thread::spawn(move || look(name, &wishes, &to, changed));
        Self { player, wanted }
    }

    /// Plays what an engine asks for, in place of the one before.
    pub fn follow(&self, orders: Consumer<Order>) {
        let _ = self.player.send(Message::Orders(orders));
    }

    /// What rows play, and the connections that follow the tempo.
    pub fn set(&self, rows: HashMap<Id, External>, clocks: HashSet<String>) {
        // The player hears of it first, so that it can still say goodbye.
        let wanted = rows.values().map(|r| r.port.clone()).chain(clocks.iter().cloned()).collect();
        let _ = self.player.send(Message::Rows(rows, clocks));
        let _ = self.wanted.send(wanted);
    }

    /// Ends all notes, and waits until that is done.
    pub fn silence(&self) {
        let (done, wait) = channel();
        let _ = self.player.send(Message::Silence(done));
        let _ = wait.recv_timeout(Duration::from_millis(200));
    }
}

type Ports = HashMap<String, midir::MidiOutputConnection>;

fn send(ports: &mut Ports, port: &str, bytes: &[u8]) {
    if let Some(c) = ports.get_mut(port) {
        // One that was just unplugged is noticed elsewhere.
        let _ = c.send(bytes);
    }
}

fn run(messages: &Receiver<Message>) {
    let mut player = Player::default();
    let mut orders: Option<Consumer<Order>> = None;
    let mut ports: Ports = HashMap::new();
    let (process, thread) = (std::process::id() as u64, crate::device::priority::current_thread());
    let mut raised = false;
    loop {
        // Checking often costs little, and the audio thread must not have to wake anyone.
        let wait = if player.rows.is_empty() && player.clocks.is_empty() { Duration::from_millis(200) } else { Duration::from_millis(1) };
        let wait = player.next().map_or(wait, |at| wait.min(Duration::from_nanos((at - now()).max(0) as u64)));
        let message = match messages.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if let Some(Message::Open(name, port)) = message {
            ports.insert(name.clone(), port);
            player.rows.values().filter(|r| r.port == name).for_each(|r| choose(r, &mut |port, bytes| send(&mut ports, port, bytes)));
            continue;
        }
        if let Some(Message::Gone(name)) = message {
            ports.remove(&name);
            continue;
        }
        let mut send = |port: &str, bytes: &[u8]| send(&mut ports, port, bytes);
        match message {
            Some(Message::Orders(new)) => {
                player.silence(&mut send);
                orders = Some(new);
            }
            Some(Message::Rows(rows, clocks)) => {
                if !(raised || rows.is_empty() && clocks.is_empty()) {
                    raised = true;
                    // Notes would be a little less even without it.
                    let _ = crate::device::priority::high(process, thread);
                }
                player.set_clocks(clocks, &mut send);
                player.set(rows, &mut send);
            }
            Some(Message::Silence(done)) => {
                player.silence(&mut send);
                let _ = done.send(());
            }
            _ => {}
        }
        if let Some(new) = &mut orders {
            while let Ok(order) = new.pop() {
                player.add(order);
            }
        }
        player.play(now(), &mut send);
        // Its last notes would sound forever.
        if orders.as_ref().is_some_and(|o| o.is_abandoned() && o.is_empty()) {
            orders = None;
            player.silence(&mut send);
        }
    }
}

/// How often to look for synthesizers that were plugged in.
const LOOK: Duration = Duration::from_secs(2);

fn look(name: &'static str, wishes: &Receiver<HashSet<String>>, player: &Sender<Message>, changed: impl Fn(Vec<String>)) {
    let (mut wanted, mut open, mut known) = (HashSet::new(), HashSet::new(), vec![]);
    loop {
        if let Ok(scan) = midir::MidiOutput::new(name) {
            let mut there: Vec<_> = scan.ports().into_iter().filter_map(|p| Some((plain(&scan.port_name(&p).ok()?).to_string(), p))).collect();
            // Neither the system's own connections nor ours are synthesizers.
            there.retain(|(label, _)| !["Midi Through", "PipeWire", name].iter().any(|n| label.starts_with(n)));
            there.sort_by(|a, b| a.0.cmp(&b.0));
            there.dedup_by(|a, b| a.0 == b.0);
            open.retain(|label: &String| {
                let stays = there.iter().any(|(l, _)| l == label) && wanted.contains(label);
                if !stays {
                    let _ = player.send(Message::Gone(label.clone()));
                }
                stays
            });
            for (label, port) in &there {
                if wanted.contains(label) && !open.contains(label)
                    && let Ok(out) = midir::MidiOutput::new(name)
                    && let Ok(c) = out.connect(port, "synths")
                {
                    open.insert(label.clone());
                    if player.send(Message::Open(label.clone(), c)).is_err() {
                        return;
                    }
                }
            }
            let names: Vec<_> = there.into_iter().map(|(l, _)| l).collect();
            if names != known {
                known.clone_from(&names);
                changed(names);
            }
        }
        let until = Instant::now() + LOOK;
        match wishes.recv_timeout(until - Instant::now()) {
            Ok(w) => wanted = wishes.try_iter().last().unwrap_or(w),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(channel: u8) -> Player {
        let mut p = Player::default();
        p.set(HashMap::from([(1, External { port: "FM".into(), channel, preset: None })]), &mut |_, _| {});
        p
    }
    fn sent(p: &mut Player, time: i64) -> Vec<Vec<u8>> {
        let mut all = vec![];
        p.play(time, &mut |port, bytes| {
            assert_eq!(port, "FM");
            all.push(bytes.to_vec());
        });
        all
    }

    #[test]
    fn notes_wait_for_their_time_and_live_ones_do_not() {
        let mut p = player(2);
        let on = |note, pitch| Act::On { note, pitch, velocity: 1.0 };
        p.add(Order { at: 500, row: 1, act: on(1, 60) });
        p.add(Order { at: 900, row: 1, act: Act::Off { note: 1, pitch: 60 } });
        p.add(Order { at: 0, row: 1, act: on(2, 64) });
        p.add(Order { at: 0, row: 7, act: on(3, 1) });
        assert_eq!(sent(&mut p, 100), [[0x92, 64, 127]]);
        assert_eq!(sent(&mut p, 499), [[0u8; 3]; 0]);
        assert_eq!(sent(&mut p, 900), [[0x92, 60, 127], [0x82, 60, 0]]);
    }

    #[test]
    fn some_follow_the_tempo() {
        let mut p = Player::default();
        let mut all = vec![];
        let mut send = |port: &str, bytes: &[u8]| all.push((port.to_string(), bytes.to_vec()));
        p.set_clocks(HashSet::from(["Drums".into()]), &mut send);
        for act in [Act::Start, Act::Clock, Act::Stop, Act::Continue(200), Act::Clock] {
            p.add(Order { at: 1, row: 0, act });
        }
        p.play(1, &mut send);
        p.set_clocks(HashSet::new(), &mut send);
        p.silence(&mut send);
        let bytes: Vec<_> = all.into_iter().map(|(port, bytes)| { assert_eq!(port, "Drums"); bytes }).collect();
        assert_eq!(bytes, [vec![0xFA], vec![0xF8], vec![0xFC], vec![0xF2, 72, 1], vec![0xFB], vec![0xF8], vec![0xFC]]);
    }

    #[test]
    fn the_end_of_a_note_does_not_stop_the_next_one() {
        let mut p = player(0);
        p.add(Order { at: 1, row: 1, act: Act::On { note: 1, pitch: 60, velocity: 0.5 } });
        p.add(Order { at: 2, row: 1, act: Act::On { note: 2, pitch: 60, velocity: 0.0 } });
        p.add(Order { at: 3, row: 1, act: Act::Off { note: 1, pitch: 60 } });
        assert_eq!(sent(&mut p, 3), [[0x90, 60, 64], [0x80, 60, 0], [0x90, 60, 1]]);
        p.add(Order { at: 4, row: 1, act: Act::Off { note: 2, pitch: 60 } });
        assert_eq!(sent(&mut p, 4), [[0x80, 60, 0]]);
    }

    #[test]
    fn notes_end_where_they_began_and_presets_are_chosen() {
        let mut p = player(0);
        p.add(Order { at: 0, row: 1, act: Act::On { note: 1, pitch: 60, velocity: 1.0 } });
        sent(&mut p, 1);
        let mut all = vec![];
        let to = External { port: "Other".into(), channel: 5, preset: Some(9) };
        p.set(HashMap::from([(1, to.clone())]), &mut |port, bytes| all.push((port.to_string(), bytes.to_vec())));
        assert_eq!(all, [("FM".to_string(), vec![0x80, 60, 0]), ("Other".to_string(), vec![0xC5, 9])]);
        all.clear();
        p.set(HashMap::from([(1, to)]), &mut |port, bytes| all.push((port.to_string(), bytes.to_vec())));
        assert!(all.is_empty(), "nothing changed");
    }

    #[test]
    fn bends_use_the_whole_range() {
        let mut p = player(0);
        for x in [-1.0, 0.0, 1.0] {
            p.add(Order { at: 0, row: 1, act: Act::Bend(x) });
        }
        assert_eq!(sent(&mut p, 1), [[0xE0, 0, 0], [0xE0, 0, 64], [0xE0, 127, 127]]);
    }

    #[test]
    fn names_lose_the_numbers_that_change() {
        assert_eq!(["FM-1:FM-1 MIDI 1 24:0", "FM-1 1", "A 1:b"].map(plain), ["FM-1:FM-1 MIDI 1", "FM-1 1", "A 1:b"]);
    }
}
