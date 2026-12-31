//! Plays CLAP and VST3 plugins. Each runs in a process of its own, so that one that crashes or hangs cannot
//! take the app with it. Sound passes through shared memory without any delay.
mod catalogue;
mod clap;
#[cfg(target_os = "linux")]
pub mod guard;
mod runner;
mod shared;
mod vst;
mod window;

pub use catalogue::{Catalogue, Scanned, folders};
pub use shared::{Event, FRAMES, Kind, Moment};
/// Waiting for other threads and processes, without locks.
pub mod turn {
    pub use crate::shared::{wait, wake};
}

use serde::{Deserialize, Serialize};
use shared::{EVENTS, Memory, pass, wait};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering::*;
use std::time::{Duration, Instant};

/// Starts a program as the host of a plugin.
pub const HOST_ARGUMENT: &str = "--host-plugin";
/// Descriptors that the host finds open.
const SOCKET: RawFd = 3;
const MEMORY: RawFd = 4;
/// A plugin that takes longer to answer counts as hung. Big ones load many samples first.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long to look for an answer without sleeping.
const SPIN: Duration = Duration::from_micros(200);
/// Largest saved state.
const MOST_STATE: u32 = 256 << 20;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the plugin could not be started: {0}")]
    Start(#[from] std::io::Error),
    #[error("the plugin crashed")]
    Crashed,
    #[error("the plugin stopped responding")]
    Hung,
    #[error("{0}")]
    Refused(String),
}

/// A plugin that a file offers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Description {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    /// Plays notes, rather than changing sound.
    pub instrument: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub id: u32,
    pub name: String,
    /// Where it belongs, such as `Filter/Envelope`.
    pub group: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub value: f64,
    /// Whole numbers only.
    pub stepped: bool,
    pub automatable: bool,
}

impl Setting {
    /// The nearest value that the plugin accepts.
    pub fn clean(&self, value: f64) -> f64 {
        let value = if self.stepped { value.round() } else { value };
        if value.is_nan() { self.value } else { value.clamp(self.min, self.max) }
    }
}

/// A plugin as it is once loaded.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub description: Description,
    pub settings: Vec<Setting>,
    /// Whether it takes notes, and sound.
    pub notes: bool,
    pub sound: bool,
    /// Whether it can show controls of its own in a window.
    pub window: bool,
}

#[derive(Debug, Serialize, Deserialize)]
enum Request {
    Scan { file: PathBuf },
    Open { file: PathBuf, id: String, rate: u32 },
    Settings { read: Vec<u32> },
    Text { id: u32, value: f64 },
    Save,
    Load,
    /// Shows the plugin's window under a title, or closes it.
    Window { title: Option<String> },
}

#[derive(Debug, Serialize, Deserialize)]
enum Answer {
    Found(Vec<Description>),
    Opened(Info),
    Settings(Vec<Setting>),
    Text(String),
    /// The state follows, or it is done.
    State,
    Refused(String),
}

/// A message is its length, the length of the bytes that come with it, itself, and those bytes.
fn send(to: &mut impl Write, message: &impl Serialize, bytes: &[u8]) -> std::io::Result<()> {
    let text = serde_json::to_vec(message)?;
    let mut all = Vec::with_capacity(8 + text.len() + bytes.len());
    all.extend((text.len() as u32).to_le_bytes());
    all.extend((bytes.len() as u32).to_le_bytes());
    all.extend(text);
    all.extend(bytes);
    to.write_all(&all)
}

fn receive<T: for<'a> Deserialize<'a>>(from: &mut impl Read) -> std::io::Result<(T, Vec<u8>)> {
    let mut lengths = [[0; 4]; 2];
    from.read_exact(lengths.as_flattened_mut())?;
    let [text, bytes] = lengths.map(u32::from_le_bytes);
    if text > MOST_STATE || bytes > MOST_STATE {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let read = |from: &mut dyn Read, n: u32| {
        let mut data = vec![];
        from.take(n as u64).read_to_end(&mut data)?;
        if data.len() == n as usize { Ok(data) } else { Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)) }
    };
    Ok((serde_json::from_slice(&read(from, text)?)?, read(from, bytes)?))
}

/// Runs a plugin and never returns, if this process was started for that. Call it first in `main`.
pub fn host_if_asked() {
    if std::env::args_os().nth(1).is_some_and(|a| a == HOST_ARGUMENT) {
        runner::run();
    }
}

/// The process of a plugin.
struct Host {
    child: Child,
    socket: UnixStream,
    /// It crashed or hung. The system may take a while to clear up what is left of it.
    failed: bool,
}

impl Host {
    fn start(program: &Path) -> Result<(Self, Memory), Error> {
        let (socket, theirs) = UnixStream::pair()?;
        socket.set_read_timeout(Some(PATIENCE))?;
        socket.set_write_timeout(Some(PATIENCE))?;
        let (memory, file) = Memory::create()?;
        let mut command = Command::new(program);
        command.arg(HOST_ARGUMENT).stdin(Stdio::null()).stdout(Stdio::null());
        let (a, b) = (theirs.as_raw_fd(), file.as_raw_fd());
        // SAFETY: only makes system calls that are allowed between fork and exec. Copying them out of
        // the way first keeps one from replacing the other. The final copies stay open.
        unsafe {
            command.pre_exec(move || {
                let high = [a, b].map(|fd| libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10));
                if high.iter().any(|fd| *fd < 0) || libc::dup2(high[0], SOCKET) < 0 || libc::dup2(high[1], MEMORY) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok((Self { child: command.spawn()?, socket, failed: false }, memory))
    }

    fn ask(&mut self, request: &Request, bytes: &[u8]) -> Result<(Answer, Vec<u8>), Error> {
        let answer = send(&mut self.socket, request, bytes).and_then(|()| receive(&mut self.socket));
        match answer {
            Ok((Answer::Refused(why), _)) => Err(Error::Refused(why)),
            Ok(answer) => Ok(answer),
            Err(e) => {
                // Whatever it says later would answer the wrong question.
                let _ = self.child.kill();
                self.failed = true;
                Err(if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) { Error::Hung } else { Error::Crashed })
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // It ends by itself when the socket closes, but a hung one would not.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
        let end = Instant::now() + Duration::from_millis(500);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What a file offers. `program` is one that calls `host_if_asked`.
pub fn scan(program: &Path, file: &Path) -> Result<Vec<Description>, Error> {
    let (mut host, _memory) = Host::start(program)?;
    match host.ask(&Request::Scan { file: file.into() }, &[])?.0 {
        Answer::Found(found) => Ok(found),
        _ => Err(Error::Crashed),
    }
}

/// A running plugin, for everything but sound. Dropping it ends its process.
pub struct Plugin {
    host: Host,
    pub info: Info,
    memory: Arc<Memory>,
}

impl Plugin {
    /// Also returns the end that the audio thread uses.
    pub fn open(program: &Path, file: &Path, id: &str, rate: u32) -> Result<(Self, Line), Error> {
        let (mut host, memory) = Host::start(program)?;
        let Answer::Opened(info) = host.ask(&Request::Open { file: file.into(), id: id.into(), rate }, &[])?.0 else { return Err(Error::Crashed) };
        let memory = Arc::new(memory);
        let line = Line { memory: memory.clone(), sent: 0, waiting: [Event::NONE; EVENTS], count: 0, lost: false, missed: 0 };
        Ok((Self { host, info, memory }, line))
    }

    /// False once it has crashed.
    pub fn alive(&mut self) -> bool {
        !self.host.failed && matches!(self.host.child.try_wait(), Ok(None))
    }

    /// The process and thread that make its sound, so that they can be put ahead of others. The
    /// thread is 0 before it starts, and changes if the plugin starts again.
    pub fn thread(&self) -> (u32, u32) {
        (self.host.child.id(), self.memory.thread.load(Relaxed))
    }

    /// The block it is working on, if any.
    pub fn busy(&self) -> Option<u32> {
        let asked = self.memory.asked.load(Relaxed);
        (self.memory.answered.load(Acquire) != asked).then_some(asked)
    }

    /// Frames that it delays sound by.
    pub fn latency(&self) -> u32 {
        self.memory.latency.load(Relaxed)
    }

    /// Its settings with their values now.
    ///
    /// Values are those of the last time it was asked, except for the settings in `read`, and unless
    /// the plugin has said that others changed.
    pub fn settings(&mut self, read: &[u32]) -> Result<Vec<Setting>, Error> {
        match self.host.ask(&Request::Settings { read: read.into() }, &[])?.0 {
            Answer::Settings(s) => Ok(s),
            _ => Err(Error::Crashed),
        }
    }

    /// How the plugin writes a value, such as `-6.0 dB`.
    pub fn text(&mut self, id: u32, value: f64) -> Result<String, Error> {
        match self.host.ask(&Request::Text { id, value }, &[])?.0 {
            Answer::Text(t) => Ok(t),
            _ => Err(Error::Crashed),
        }
    }

    /// Everything it needs to sound the same again.
    pub fn save(&mut self) -> Result<Vec<u8>, Error> {
        Ok(self.host.ask(&Request::Save, &[])?.1)
    }

    /// Shows the plugin's own window, or brings it to the front.
    pub fn show(&mut self, title: &str) -> Result<(), Error> {
        self.host.ask(&Request::Window { title: Some(title.into()) }, &[]).map(|_| ())
    }

    pub fn hide(&mut self) -> Result<(), Error> {
        self.host.ask(&Request::Window { title: None }, &[]).map(|_| ())
    }

    /// What can be known about its window at any time, even while it is busy.
    pub fn marks(&self) -> Marks {
        Marks(self.memory.clone())
    }

    pub fn load(&mut self, state: &[u8]) -> Result<(), Error> {
        self.host.ask(&Request::Load, state).map(|_| ())
    }
}

/// What came of handing a block to a plugin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// It was not ready in time, so the sound is unchanged.
    Late,
}

/// The audio thread's end of a plugin. It never allocates, and waits no longer than it is told to.
pub struct Line {
    memory: Arc<Memory>,
    sent: u32,
    /// Events that wait for the plugin to be ready.
    waiting: [Event; EVENTS],
    count: usize,
    /// There were too many of them, so notes may be stuck.
    lost: bool,
    missed: u32,
}

/// What the user does with a plugin's window.
#[derive(Clone)]
pub struct Marks(Arc<Memory>);

impl Marks {
    /// Whether the window is open. The user may close it at any time.
    pub fn shown(&self) -> bool {
        self.0.window.load(Relaxed) != 0
    }

    /// Frames that the plugin delays sound by. It may change at any time.
    pub fn latency(&self) -> u32 {
        self.0.latency.load(Relaxed)
    }

    /// Grows when the user changes something there, such as a setting or a preset.
    pub fn touched(&self) -> u32 {
        self.0.touched.load(Relaxed)
    }
}

impl Line {
    /// Whether the plugin's window is open. Then it has to keep running, even in silence, to follow
    /// what happens there.
    pub fn shown(&self) -> bool {
        self.memory.window.load(Relaxed) != 0
    }

    /// Whether the plugin is done with the last block, so that it could take another now.
    pub fn ready(&self) -> bool {
        self.memory.answered.load(Acquire) == self.sent
    }
    /// How many more events can be sent before the next block.
    pub fn room(&self) -> usize {
        if self.lost { 0 } else { EVENTS - self.count }
    }
    /// Whether events were lost. The next block then ends every note, and other events are gone too.
    pub fn lost(&self) -> bool {
        self.lost
    }
    /// Whether any events wait for the next block.
    pub fn waiting(&self) -> bool {
        self.lost || self.count > 0
    }
    /// How often the plugin stopped being ready in time.
    pub fn missed(&self) -> u32 {
        self.missed
    }

    /// Sends an event along with the next block.
    pub fn send(&mut self, event: Event) {
        match self.waiting.get_mut(self.count) {
            Some(e) => {
                *e = event;
                self.count += 1;
            }
            None => self.lost = true,
        }
    }

    /// Runs up to `FRAMES` frames through the plugin.
    pub fn process(&mut self, audio: &mut [[f32; 2]], moment: Moment, most: Duration) -> Outcome {
        assert!(audio.len() <= FRAMES);
        // Still busy with an earlier block, or gone. Waiting again each time would stop all other sound.
        if !self.ready() {
            // These are late by now, so they are due at once.
            self.waiting[..self.count].iter_mut().for_each(|e| e.at = 0);
            return Outcome::Late;
        }
        let m = &self.memory;
        // SAFETY: it has answered, so the block is ours until `pass`.
        let block = unsafe { m.block() };
        if std::mem::take(&mut self.lost) {
            self.waiting[0] = Event::NONE;
            self.count = 1;
        }
        // Insertion keeps events of the same frame in order and, unlike the library's sorting, needs no memory.
        for i in 1..self.count {
            let mut j = i;
            while j > 0 && self.waiting[j - 1].at > self.waiting[j].at {
                self.waiting.swap(j - 1, j);
                j -= 1;
            }
        }
        (block.frames, block.moment, block.count) = (audio.len(), moment, self.count);
        block.events[..self.count].copy_from_slice(&self.waiting[..self.count]);
        self.count = 0;
        let [left, right] = &mut block.audio;
        for ((x, l), r) in audio.iter().zip(left).zip(right) {
            (*l, *r) = (x[0], x[1]);
        }
        let before = self.sent;
        self.sent = self.sent.wrapping_add(1);
        pass(&m.asked, self.sent);
        // Most answers come at once, sooner than this thread could fall asleep and wake again.
        let start = Instant::now();
        while m.answered.load(Acquire) == before && start.elapsed() < SPIN.min(most) {
            std::hint::spin_loop();
        }
        if !wait(&m.answered, before, most.saturating_sub(start.elapsed())) {
            self.missed = self.missed.saturating_add(1);
            return Outcome::Late;
        }
        // SAFETY: it has answered.
        let [left, right] = &unsafe { m.block() }.audio;
        for ((x, l), r) in audio.iter_mut().zip(left).zip(right) {
            // One bad number would stay in every echo after it.
            *x = [*l, *r].map(|x| if x.is_finite() { x.clamp(-64.0, 64.0) } else { 0.0 });
        }
        Outcome::Done
    }
}
