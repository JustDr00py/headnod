//! A window for a plugin's own controls, in the plugin's process.
//!
//! Plugins on Linux draw into a window of the X Window System that the host gives them. On a
//! Wayland desktop, that goes through its X11 layer. They have no loop of their own, so the host also
//! tells them when time has passed or data has arrived.
use crate::runner::Format;
use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

x11rb::atom_manager! {
    Atoms: AtomsCookie { WM_PROTOCOLS, WM_DELETE_WINDOW, _NET_WM_NAME, UTF8_STRING, _NET_WM_PID, _NET_ACTIVE_WINDOW, }
}

type Failure = Box<dyn std::error::Error>;

/// The size that the plugin asked for, or 0. It may ask on any thread.
static WANTED: AtomicU64 = AtomicU64::new(0);
static CLOSED: AtomicBool = AtomicBool::new(false);

/// A plugin's own controls. Dropping it takes them away.
pub trait Face {
    /// Whether they go inside a window of ours, instead of one that the plugin makes.
    fn inside(&self) -> bool;
    fn create(&mut self) -> bool;
    fn scale(&mut self, scale: f64);
    fn resizable(&self) -> bool;
    fn size(&self) -> Option<(u32, u32)>;
    /// Puts them into our window.
    fn attach(&mut self, x11: u32) -> bool;
    /// Names the plugin's own window.
    fn title(&mut self, _: &str) {}
    fn show(&mut self) -> bool {
        true
    }
    /// The user made the window this big.
    fn resize(&mut self, size: (u32, u32));
    /// The window got the size that the plugin asked for.
    fn granted(&mut self, _: (u32, u32)) {}
}

/// Asks for another size. May come from any thread.
pub fn want(w: u32, h: u32) {
    WANTED.store((w as u64) << 32 | h as u64, Relaxed);
}
/// The plugin is done with its window.
pub fn close() {
    CLOSED.store(true, Relaxed);
}

pub struct Window {
    // Goes before the window that holds it.
    face: Box<dyn Face>,
    /// Missing if the plugin makes its own window.
    frame: Option<Frame>,
}

struct Frame {
    x: RustConnection,
    root: u32,
    id: u32,
    atoms: Atoms,
    size: (u32, u32),
    resizable: bool,
}

/// How much bigger than usual things are drawn on this screen.
fn scale(x: &RustConnection) -> f64 {
    let resources = x11rb::resource_manager::new_from_default(x);
    let dpi: Option<f64> = resources.ok().and_then(|r| r.get_value("Xft.dpi", "").ok().flatten());
    dpi.map_or(1.0, |d| d / 96.0).clamp(1.0, 4.0)
}

impl Frame {
    fn new(title: &str) -> Result<Self, Failure> {
        let (x, screen) = x11rb::connect(None)?;
        let screen = &x.setup().roots[screen];
        let (root, black, visual) = (screen.root, screen.black_pixel, screen.root_visual);
        let atoms = Atoms::new(&x)?.reply()?;
        let id = x.generate_id()?;
        let look = CreateWindowAux::new().background_pixel(black).event_mask(EventMask::STRUCTURE_NOTIFY);
        x.create_window(x11rb::COPY_DEPTH_FROM_PARENT, id, root, 0, 0, 400, 300, 0, WindowClass::INPUT_OUTPUT, visual, &look)?;
        x.change_property32(PropMode::REPLACE, id, atoms.WM_PROTOCOLS, AtomEnum::ATOM, &[atoms.WM_DELETE_WINDOW])?;
        x.change_property32(PropMode::REPLACE, id, atoms._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()])?;
        x.change_property8(PropMode::REPLACE, id, atoms._NET_WM_NAME, atoms.UTF8_STRING, title.as_bytes())?;
        x.change_property8(PropMode::REPLACE, id, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes())?;
        x.change_property8(PropMode::REPLACE, id, AtomEnum::WM_CLASS, AtomEnum::STRING, b"headnod-plugin\0Headnod\0")?;
        // The plugin has a connection of its own, which has to find the window there.
        x.sync()?;
        Ok(Self { x, root, id, atoms, size: (400, 300), resizable: false })
    }

    fn resize(&mut self, (w, h): (u32, u32)) -> Result<(), Failure> {
        self.size = (w, h);
        let mut hints = WmSizeHints::new();
        if !self.resizable {
            (hints.min_size, hints.max_size) = (Some((w as i32, h as i32)), Some((w as i32, h as i32)));
        }
        hints.set_normal_hints(&self.x, self.id)?;
        self.x.configure_window(self.id, &ConfigureWindowAux::new().width(w).height(h))?;
        self.x.flush()?;
        Ok(())
    }

    /// Puts the window before all others.
    fn raise(&self) -> Result<(), Failure> {
        let ask = ClientMessageEvent::new(32, self.id, self.atoms._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
        self.x.map_window(self.id)?;
        self.x.send_event(false, self.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ask)?;
        self.x.flush()?;
        Ok(())
    }
}

/// A size that a window can have.
fn sane((w, h): (u32, u32)) -> (u32, u32) {
    (w.clamp(16, 16_000), h.clamp(16, 16_000))
}

impl Window {
    pub fn open(mut face: Box<dyn Face>, title: &str) -> Result<Self, String> {
        CLOSED.store(false, Relaxed);
        WANTED.store(0, Relaxed);
        let mut frame = if face.inside() { Some(Frame::new(title).map_err(|e| format!("There is no screen that plugins can use. ({e})"))?) } else { None };
        if !face.create() {
            return Err("The plugin could not make its window.".into());
        }
        if let Some(f) = &mut frame {
            f.resizable = face.resizable();
            let scale = scale(&f.x);
            if scale > 1.0 {
                face.scale(scale);
            }
        }
        // From here on, dropping this tidies up.
        let mut me = Self { face, frame };
        let failed = || "The plugin could not show its window.".to_string();
        if let Some(f) = &mut me.frame {
            if let Some(size) = me.face.size() {
                f.resize(sane(size)).map_err(|e| e.to_string())?;
            }
            f.x.map_window(f.id).map_err(|e| e.to_string())?;
            f.x.sync().map_err(|e| e.to_string())?;
            if !me.face.attach(f.id) {
                return Err(failed());
            }
        } else {
            me.face.title(title);
        }
        // Some that live in our window say no here, although they are visible.
        if !me.face.show() && me.frame.is_none() {
            return Err(failed());
        }
        Ok(me)
    }

    pub fn raise(&mut self) {
        match &self.frame {
            Some(f) => drop(f.raise()),
            None => drop(self.face.show()),
        }
    }

    /// Something to wait for, next to the plugin's own.
    pub fn descriptor(&self) -> Option<i32> {
        self.frame.as_ref().map(|f| f.x.stream().as_raw_fd())
    }

    /// Does what the user and the plugin want with the window. False once it is closed.
    pub fn look_after(&mut self) -> bool {
        if CLOSED.swap(false, Relaxed) {
            return false;
        }
        let Some(f) = &mut self.frame else { return true };
        let wanted = WANTED.swap(0, Relaxed);
        if wanted != 0 {
            let size = sane(((wanted >> 32) as u32, wanted as u32));
            if f.resize(size).is_err() {
                return false;
            }
            self.face.granted(size);
        }
        let mut size = f.size;
        loop {
            match f.x.poll_for_event() {
                Ok(Some(Event::ConfigureNotify(e))) if e.window == f.id => size = (e.width as u32, e.height as u32),
                Ok(Some(Event::ClientMessage(e))) if e.window == f.id && e.data.as_data32()[0] == f.atoms.WM_DELETE_WINDOW => return false,
                Ok(Some(Event::DestroyNotify(e))) if e.window == f.id => return false,
                Ok(Some(_)) => {}
                Ok(None) => break,
                // The screen is gone.
                Err(_) => return false,
            }
        }
        if size != f.size && f.resizable {
            f.size = size;
            self.face.resize(size);
        }
        true
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.x.destroy_window(self.id);
        let _ = self.x.sync();
    }
}

// What the plugin may ask for.

struct Timer {
    id: u32,
    every: Duration,
    next: Instant,
}

thread_local! {
    // Plugins only register these on the main thread. Nothing is borrowed while a plugin runs,
    // because it may register more.
    static TIMERS: RefCell<Vec<Timer>> = const { RefCell::new(vec![]) };
    static SOURCES: RefCell<Vec<(i32, u32)>> = const { RefCell::new(vec![]) };
    static LAST: Cell<u32> = const { Cell::new(0) };
}

/// When the next timer is due.
pub fn due() -> Option<Duration> {
    TIMERS.with_borrow(|t| t.iter().map(|t| t.next).min()).map(|t| t.saturating_duration_since(Instant::now()))
}

/// What the plugin can wait for.
pub const READ: u32 = 1;
const WRITE: u32 = 2;
const ERROR: u32 = 4;

/// Has the plugin told again and again, until `cancel`.
pub fn every(time: Duration) -> u32 {
    let id = LAST.get() + 1;
    LAST.set(id);
    let every = time.max(Duration::from_millis(5));
    TIMERS.with_borrow_mut(|t| t.push(Timer { id, every, next: Instant::now() + every }));
    id
}
pub fn cancel(id: u32) -> bool {
    TIMERS.with_borrow_mut(|t| t.extract_if(.., |t| t.id == id).count() > 0)
}
/// Has the plugin told when a descriptor is ready for what `flags` say, until `forget`.
pub fn watch(fd: i32, flags: u32) {
    forget(fd);
    SOURCES.with_borrow_mut(|s| s.push((fd, flags)));
}
pub fn forget(fd: i32) -> bool {
    SOURCES.with_borrow_mut(|s| s.extract_if(.., |s| s.0 == fd).count() > 0)
}

/// What the plugin wants to know about, ready for the system.
pub fn sources() -> Vec<libc::pollfd> {
    let events = |f: u32| if f & READ != 0 { libc::POLLIN } else { 0 } | if f & WRITE != 0 { libc::POLLOUT } else { 0 };
    SOURCES.with_borrow(|s| s.iter().map(|(fd, f)| libc::pollfd { fd: *fd, events: events(*f), revents: 0 }).collect())
}

/// Tells the plugin which of its timers are due and which of its sources have something.
pub fn tell(plugin: &dyn Format, ready: &[libc::pollfd]) {
    let now = Instant::now();
    let due: Vec<u32> = TIMERS.with_borrow_mut(|t| t.iter_mut().filter(|t| t.next <= now).map(|t| {
        t.next = now + t.every;
        t.id
    }).collect());
    for id in due {
        // One before it may have ended this one.
        if TIMERS.with_borrow(|t| t.iter().any(|t| t.id == id)) {
            plugin.on_timer(id);
        }
    }
    for p in ready.iter().filter(|p| p.revents != 0) {
        let flags = if p.revents & libc::POLLIN != 0 { READ } else { 0 } | if p.revents & libc::POLLOUT != 0 { WRITE } else { 0 }
            | if p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 { ERROR } else { 0 };
        if SOURCES.with_borrow(|s| s.iter().any(|s| s.0 == p.fd)) {
            plugin.on_source(p.fd, flags);
        }
    }
}
