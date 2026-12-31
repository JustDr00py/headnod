//! The other end: a process that runs one plugin, whichever format it has.
use crate::shared::{Block, FRAMES, Memory, pass, wait};
use crate::window::{self, Face, Window};
use crate::{Answer, Description, Info, MEMORY, Request, SOCKET, Setting, clap, receive, send, vst};
use std::ffi::{CStr, c_char};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::*};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

// There is only one plugin in the process, so what it asks of the host can be global.

/// Whether it wants to be stopped and started again.
pub static RESTART: AtomicBool = AtomicBool::new(false);
/// Whether it has to describe its settings, the first time or again.
pub static DESCRIBE: AtomicBool = AtomicBool::new(true);
/// Whether something changed that the host did not ask for.
pub static TOUCHED: AtomicBool = AtomicBool::new(false);
/// Whether the host changed a setting since the last call of `dirty`.
pub static SENT: AtomicBool = AtomicBool::new(false);
/// Settings whose value may have changed since it was last read.
static MOVED: Mutex<Vec<u32>> = Mutex::new(vec![]);
const MOST_MOVED: usize = 4096;
static MAIN_THREAD: AtomicI32 = AtomicI32::new(0);
static AUDIO_THREAD: AtomicI32 = AtomicI32::new(0);

/// How long after opening a window or reading a state a plugin may say that things changed, although
/// nobody touched it.
const UNSETTLED: Duration = Duration::from_millis(500);
/// How often the main thread looks after the plugin's wishes.
const REST: i32 = 10;

/// Never waits or allocates, because the audio thread calls it.
pub fn moved(id: u32) {
    match MOVED.try_lock() {
        Ok(m) if m.contains(&id) => {}
        Ok(mut m) if m.len() < m.capacity() => m.push(id),
        _ => DESCRIBE.store(true, Relaxed),
    }
}

/// The settings to read again: those in `read` and those that moved.
pub fn stale(read: &[u32]) -> Vec<u32> {
    let mut read = read.to_vec();
    let mut moved = MOVED.lock().unwrap_or_else(|e| e.into_inner());
    read.extend_from_slice(&moved);
    moved.clear();
    moved.reserve(MOST_MOVED);
    read
}

/// The plugin says that it has something new to save.
pub fn dirty() {
    // Some plugins also say this about what the host does, such as during automation.
    if !SENT.swap(false, Relaxed) {
        TOUCHED.store(true, Relaxed);
    }
}

fn thread() -> i32 {
    // SAFETY: always succeeds.
    unsafe { libc::gettid() }
}
pub fn on_main_thread() -> bool {
    thread() == MAIN_THREAD.load(Relaxed)
}
pub fn on_audio_thread() -> bool {
    thread() == AUDIO_THREAD.load(Relaxed)
}

/// Text from a plugin, which may be missing or not quite text.
pub fn text(at: *const c_char) -> String {
    // SAFETY: plugins give null or text that ends in a zero.
    if at.is_null() { String::new() } else { unsafe { CStr::from_ptr(at) }.to_string_lossy().trim().into() }
}

/// Text from a field of a fixed size.
pub fn field(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).trim().into()
}

/// Why a library could not be loaded.
pub fn reason(e: &libloading::Error, file: &Path) -> String {
    // The reason is one level down.
    let why = std::error::Error::source(e).map_or_else(|| e.to_string(), |s| s.to_string());
    format!("it could not be loaded: {}", why.trim_start_matches(&format!("{}: ", file.display())))
}

/// A plugin of some format, on the main thread.
pub trait Format {
    /// Its settings, only those in `stale` or changed ones being read again.
    fn settings(&mut self, read: &[u32]) -> Vec<Setting>;
    fn info(&mut self) -> Info;
    fn text(&self, id: u32, value: f64) -> String;
    fn save(&self, out: &mut Vec<u8>) -> Result<(), String>;
    /// Reads what `save` wrote, which is not empty.
    fn load(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// Gets ready to play. Returns the plugin's delay in frames, and what the audio thread needs.
    fn start(&mut self) -> Result<(u32, Box<dyn Player>), String>;
    /// Undoes `start`, after the audio thread has ended.
    fn stop(&mut self);
    /// Its own controls, not shown yet.
    fn face(&self) -> Result<Box<dyn Face>, String>;
    /// Does what the plugin or the audio thread left for the main thread.
    fn look_after(&mut self) {}
    /// One of the plugin's timers is due.
    fn on_timer(&self, id: u32);
    /// Something the plugin waits for is ready. `flags` are those of `window::watch`.
    fn on_source(&self, fd: i32, flags: u32);
}

/// The part of a plugin that makes sound. It stays on the audio thread.
pub trait Player: Send {
    /// Whether it can play.
    fn begin(&mut self) -> bool;
    /// `time` counts the frames before this block.
    fn process(&mut self, block: &mut Block, time: i64);
    fn end(&mut self);
}

/// Room for all of a plugin's inputs or outputs, of which only the main one is used.
pub struct Channels {
    /// Where each channel of each input or output is.
    pub places: Vec<Vec<*mut f32>>,
    sound: Vec<Vec<f32>>,
    main: Option<usize>,
}

impl Channels {
    pub fn new(counts: &[u32], main: Option<usize>) -> Self {
        let mut sound: Vec<_> = (0..counts.iter().sum()).map(|_| vec![0.0f32; FRAMES]).collect();
        let mut each = sound.iter_mut().map(|s| s.as_mut_ptr());
        let places = counts.iter().map(|n| each.by_ref().take(*n as usize).collect()).collect();
        Self { places, sound, main }
    }
    fn main(&self) -> &[*mut f32] {
        self.main.map_or(&[], |i| &self.places[i])
    }
    pub fn clear(&mut self, n: usize) {
        self.sound.iter_mut().for_each(|s| s[..n].fill(0.0));
    }
    /// Hands the sound of a block to the plugin.
    ///
    /// # Safety
    /// The plugin must not be running.
    pub unsafe fn give(&mut self, block: &Block) {
        let ([left, right], n) = (&block.audio, block.frames);
        // SAFETY: every channel has room for `FRAMES`.
        unsafe {
            match *self.main() {
                [] => {}
                [one] => (0..n).for_each(|i| *one.add(i) = (left[i] + right[i]) / 2.0),
                [l, r, ..] => {
                    std::ptr::copy_nonoverlapping(left.as_ptr(), l, n);
                    std::ptr::copy_nonoverlapping(right.as_ptr(), r, n);
                }
            }
        }
    }
    /// Puts what the plugin made in a block.
    ///
    /// # Safety
    /// As for `give`.
    pub unsafe fn take(&self, block: &mut Block) {
        let n = block.frames;
        let [left, right] = &mut block.audio;
        // SAFETY: as in `give`.
        unsafe {
            let (l, r) = match *self.main() {
                [] => return,
                [one] => (one, one),
                [l, r, ..] => (l, r),
            };
            std::ptr::copy_nonoverlapping(l, left.as_mut_ptr(), n);
            std::ptr::copy_nonoverlapping(r, right.as_mut_ptr(), n);
        }
    }
}

pub fn run() -> ! {
    MAIN_THREAD.store(thread(), Relaxed);
    crate::guard::ready();
    // SAFETY: the app opened both for this process, and nothing else uses them.
    let mut socket = unsafe { UnixStream::from_raw_fd(SOCKET) };
    let Ok(memory) = Memory::map(MEMORY) else { std::process::exit(1) };
    let memory = Arc::new(memory);
    // A thread that stopped working would look like a slow plugin.
    std::panic::set_hook(Box::new(|p| {
        eprintln!("the plugin's host failed: {p}");
        std::process::abort();
    }));
    let app = parent();
    // The main thread may be stuck inside the plugin when the app ends.
    std::thread::spawn(move || {
        while parent() == app {
            std::thread::sleep(Duration::from_secs(1));
        }
        std::process::exit(0);
    });
    let mut plugin: Option<Loaded> = None;
    loop {
        if let Some(p) = &mut plugin {
            p.look_after();
        }
        let mut from = window::sources();
        let own = from.len();
        let more = [Some(SOCKET), plugin.as_ref().and_then(|p| p.window.as_ref()?.descriptor())];
        from.extend(more.into_iter().flatten().map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }));
        let rest = window::due().map_or(REST, |d| REST.min(d.as_micros().div_ceil(1000) as i32));
        // SAFETY: valid entries.
        let ready = unsafe { libc::poll(from.as_mut_ptr(), from.len() as _, rest) };
        if let Some(p) = &plugin {
            window::tell(&*p.format, &from[..own]);
        }
        if ready <= 0 || from[own].revents == 0 {
            continue;
        }
        let Ok((request, bytes)) = receive::<Request>(&mut socket) else { break };
        // What the plugin asked for meanwhile, such as another delay, is part of the answer.
        if let Some(p) = &mut plugin {
            p.look_after();
        }
        let mut out = vec![];
        let answer = answer(&mut plugin, &memory, request, &bytes, &mut out).unwrap_or_else(Answer::Refused);
        if send(&mut socket, &answer, &out).is_err() {
            break;
        }
    }
    drop(plugin);
    // Leaves out what plugins do when a program ends, which often fails and matters to nobody.
    // SAFETY: ends the process.
    unsafe { libc::_exit(0) }
}

fn parent() -> i32 {
    // SAFETY: always succeeds.
    unsafe { libc::getppid() }
}

fn answer(plugin: &mut Option<Loaded>, memory: &Arc<Memory>, request: Request, bytes: &[u8], out: &mut Vec<u8>) -> Result<Answer, String> {
    match request {
        Request::Scan { file } => return Ok(Answer::Found(scan(&file)?)),
        Request::Open { file, id, rate } => {
            let loaded = plugin.insert(Loaded::open(&file, &id, rate, memory.clone())?);
            return Ok(Answer::Opened(loaded.format.info()));
        }
        _ => {}
    }
    let p = plugin.as_mut().ok_or("no plugin is open")?;
    match request {
        Request::Settings { read } => Ok(Answer::Settings(p.format.settings(&read))),
        Request::Text { id, value } => Ok(Answer::Text(p.format.text(id, value))),
        Request::Save => p.format.save(out).map(|()| Answer::State),
        Request::Load => p.load(bytes).map(|()| Answer::State),
        Request::Window { title } => p.show(title).map(|()| Answer::State),
        Request::Scan { .. } | Request::Open { .. } => Err("already answered".into()),
    }
}

fn is_vst(file: &Path) -> bool {
    file.extension().is_some_and(|e| e == "vst3")
}

fn scan(file: &Path) -> Result<Vec<Description>, String> {
    if is_vst(file) { vst::scan(file) } else { clap::scan(file) }
}

/// A plugin that is running.
struct Loaded {
    format: Box<dyn Format>,
    memory: Arc<Memory>,
    audio: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
    window: Option<Window>,
    /// When it last opened its window or got a state.
    changed: Instant,
}

impl Loaded {
    fn open(file: &Path, id: &str, rate: u32, memory: Arc<Memory>) -> Result<Self, String> {
        let format: Box<dyn Format> = if is_vst(file) { Box::new(vst::Vst::open(file, id, rate)?) } else { Box::new(clap::Clap::open(file, id, rate)?) };
        let mut p = Self { format, memory, audio: None, window: None, changed: Instant::now() };
        p.start()?;
        Ok(p)
    }

    fn start(&mut self) -> Result<(), String> {
        let (latency, mut player) = self.format.start()?;
        self.memory.latency.store(latency, Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        let (memory, end) = (self.memory.clone(), stop.clone());
        self.audio = Some((std::thread::spawn(move || play(&mut *player, &memory, &end)), stop));
        Ok(())
    }

    fn stop(&mut self) {
        if let Some((thread, stop)) = self.audio.take() {
            stop.store(true, Relaxed);
            let _ = thread.join();
            self.format.stop();
        }
    }

    fn load(&mut self, bytes: &[u8]) -> Result<(), String> {
        if !bytes.is_empty() {
            self.format.load(bytes)?;
            DESCRIBE.store(true, Relaxed);
            self.changed = Instant::now();
        }
        Ok(())
    }

    /// Opens the plugin's window, or closes it if there is no title for it.
    fn show(&mut self, title: Option<String>) -> Result<(), String> {
        match (&mut self.window, title) {
            (_, None) => self.window = None,
            (Some(w), _) => w.raise(),
            (None, Some(title)) => {
                self.window = Some(Window::open(self.format.face()?, &title)?);
                self.changed = Instant::now();
            }
        }
        self.memory.window.store(self.window.is_some() as u32, Relaxed);
        Ok(())
    }

    /// Does what the plugin asked for.
    fn look_after(&mut self) {
        if let Some(w) = &mut self.window {
            // Only what happens while the window is open is the user's doing, apart from what the plugin
            // does to itself when it opens one or gets a state.
            if TOUCHED.swap(false, Relaxed) && self.changed.elapsed() > UNSETTLED {
                self.memory.touched.fetch_add(1, Relaxed);
            }
            if !w.look_after() {
                self.window = None;
                self.memory.window.store(0, Relaxed);
            }
        }
        self.format.look_after();
        if RESTART.swap(false, AcqRel) {
            self.stop();
            if let Err(e) = self.start() {
                eprintln!("the plugin did not start again: {e}");
                std::process::exit(1);
            }
        }
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        // The plugin itself goes last.
        self.window = None;
        self.stop();
    }
}

/// The audio thread, until `stop` is set.
fn play(player: &mut dyn Player, memory: &Memory, stop: &AtomicBool) {
    AUDIO_THREAD.store(thread(), Relaxed);
    // The app makes it real-time once it knows its number.
    crate::guard::watch(thread());
    memory.thread.store(thread() as u32, Relaxed);
    let started = player.begin();
    let mut seen = memory.answered.load(Relaxed);
    let mut time = 0;
    while !stop.load(Relaxed) {
        if !wait(&memory.asked, seen, Duration::from_millis(50)) {
            continue;
        }
        seen = memory.asked.load(Acquire);
        // SAFETY: it was passed to us, until the answer.
        let block = unsafe { memory.block() };
        block.frames = block.frames.min(FRAMES);
        if started {
            player.process(block, time);
        }
        time += block.frames as i64;
        pass(&memory.answered, seen);
    }
    if started {
        player.end();
    }
    AUDIO_THREAD.store(0, Relaxed);
    memory.thread.store(0, Relaxed);
}
