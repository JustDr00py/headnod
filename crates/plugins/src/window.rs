//! A window for a plugin's own controls, in the plugin's process.
//!
//! Plugins on Linux draw into a window of the X Window System that the host gives them. On a
//! Wayland desktop, that goes through its X11 layer. They have no loop of their own, so the host also
//! tells them when time has passed or data has arrived.
use clap_sys::ext::{gui::*, posix_fd_support::*, timer_support::*};
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use std::cell::{Cell, RefCell};
use std::ffi::CString;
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

pub struct Window {
    plugin: *const clap_plugin,
    gui: &'static clap_plugin_gui,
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

/// Whether the plugin has controls of its own to show.
pub fn possible(plugin: *const clap_plugin, gui: &clap_plugin_gui) -> bool {
    // SAFETY: valid plugin, on the main thread.
    gui.is_api_supported.is_some_and(|f| unsafe { f(plugin, CLAP_WINDOW_API_X11.as_ptr(), false) || f(plugin, CLAP_WINDOW_API_X11.as_ptr(), true) })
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
    pub fn open(plugin: *const clap_plugin, gui: &'static clap_plugin_gui, title: &str) -> Result<Self, String> {
        CLOSED.store(false, Relaxed);
        WANTED.store(0, Relaxed);
        let api = CLAP_WINDOW_API_X11.as_ptr();
        // SAFETY, for all calls of the plugin: it is valid, this is the main thread, and they come in
        // the order that CLAP asks for.
        let inside = gui.is_api_supported.is_some_and(|f| unsafe { f(plugin, api, false) });
        let mut frame = if inside { Some(Frame::new(title).map_err(|e| format!("There is no screen that plugins can use. ({e})"))?) } else { None };
        if !gui.create.is_some_and(|f| unsafe { f(plugin, api, !inside) }) {
            return Err("The plugin could not make its window.".into());
        }
        // From here on, dropping this tidies up.
        if let Some(f) = &mut frame {
            f.resizable = gui.can_resize.is_some_and(|c| unsafe { c(plugin) });
            let scale = scale(&f.x);
            if let Some(set) = gui.set_scale.filter(|_| scale > 1.0) {
                unsafe { set(plugin, scale) };
            }
        }
        let mut me = Self { plugin, gui, frame };
        let failed = || "The plugin could not show its window.".to_string();
        if let Some(f) = &mut me.frame {
            let (mut w, mut h) = f.size;
            if gui.get_size.is_some_and(|g| unsafe { g(plugin, &mut w, &mut h) }) {
                f.resize(sane((w, h))).map_err(|e| e.to_string())?;
            }
            f.x.map_window(f.id).map_err(|e| e.to_string())?;
            f.x.sync().map_err(|e| e.to_string())?;
            let parent = clap_window { api, specific: clap_window_handle { x11: f.id as _ } };
            if !gui.set_parent.is_some_and(|s| unsafe { s(plugin, &parent) }) {
                return Err(failed());
            }
        } else if let (Some(suggest), Ok(title)) = (gui.suggest_title, CString::new(title)) {
            unsafe { suggest(plugin, title.as_ptr()) };
        }
        // Some that live in our window say no here, although they are visible.
        let shown = gui.show.is_some_and(|s| unsafe { s(plugin) });
        if !shown && me.frame.is_none() {
            return Err(failed());
        }
        Ok(me)
    }

    pub fn raise(&self) {
        match &self.frame {
            Some(f) => drop(f.raise()),
            // SAFETY: as in `open`.
            None => drop(self.gui.show.map(|s| unsafe { s(self.plugin) })),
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
        if wanted != 0 && f.resize(sane(((wanted >> 32) as u32, wanted as u32))).is_err() {
            return false;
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
            let (mut w, mut h) = size;
            // SAFETY: as in `open`.
            unsafe {
                if self.gui.adjust_size.is_none_or(|a| a(self.plugin, &mut w, &mut h)) && let Some(set) = self.gui.set_size {
                    set(self.plugin, w, h);
                }
            }
        }
        true
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: as in `open`. The plugin's part goes before the window that holds it.
        unsafe {
            if let Some(f) = self.gui.hide {
                f(self.plugin);
            }
            if let Some(f) = self.gui.destroy {
                f(self.plugin);
            }
        }
        if let Some(f) = &self.frame {
            let _ = f.x.destroy_window(f.id);
            let _ = f.x.sync();
        }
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

/// What the plugin wants to know about, ready for the system.
pub fn sources() -> Vec<libc::pollfd> {
    let events = |f: u32| if f & CLAP_POSIX_FD_READ != 0 { libc::POLLIN } else { 0 } | if f & CLAP_POSIX_FD_WRITE != 0 { libc::POLLOUT } else { 0 };
    SOURCES.with_borrow(|s| s.iter().map(|(fd, f)| libc::pollfd { fd: *fd, events: events(*f), revents: 0 }).collect())
}

/// Tells the plugin which of its timers are due and which of its sources have something.
pub fn tell(plugin: *const clap_plugin, timers: Option<&clap_plugin_timer_support>, fds: Option<&clap_plugin_posix_fd_support>, ready: &[libc::pollfd]) {
    let now = Instant::now();
    let due: Vec<u32> = TIMERS.with_borrow_mut(|t| t.iter_mut().filter(|t| t.next <= now).map(|t| {
        t.next = now + t.every;
        t.id
    }).collect());
    for id in due {
        // One before it may have ended this one.
        if TIMERS.with_borrow(|t| t.iter().any(|t| t.id == id)) && let Some(f) = timers.and_then(|t| t.on_timer) {
            // SAFETY: valid plugin, on the main thread.
            unsafe { f(plugin, id) };
        }
    }
    for p in ready.iter().filter(|p| p.revents != 0) {
        let flags = if p.revents & libc::POLLIN != 0 { CLAP_POSIX_FD_READ } else { 0 } | if p.revents & libc::POLLOUT != 0 { CLAP_POSIX_FD_WRITE } else { 0 }
            | if p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 { CLAP_POSIX_FD_ERROR } else { 0 };
        if SOURCES.with_borrow(|s| s.iter().any(|s| s.0 == p.fd)) && let Some(f) = fds.and_then(|t| t.on_fd) {
            // SAFETY: as above.
            unsafe { f(plugin, p.fd, flags) };
        }
    }
}

pub static GUI: clap_host_gui = clap_host_gui {
    resize_hints_changed: Some(nothing), request_resize: Some(resize), request_show: Some(no), request_hide: Some(hide), closed: Some(closed),
};
pub static TIMER: clap_host_timer_support = clap_host_timer_support { register_timer: Some(add_timer), unregister_timer: Some(remove_timer) };
pub static FD: clap_host_posix_fd_support = clap_host_posix_fd_support { register_fd: Some(add_fd), modify_fd: Some(change_fd), unregister_fd: Some(remove_fd) };

unsafe extern "C" fn nothing(_: *const clap_host) {}
unsafe extern "C" fn no(_: *const clap_host) -> bool {
    false
}
unsafe extern "C" fn resize(_: *const clap_host, w: u32, h: u32) -> bool {
    WANTED.store((w as u64) << 32 | h as u64, Relaxed);
    true
}
unsafe extern "C" fn hide(_: *const clap_host) -> bool {
    CLOSED.store(true, Relaxed);
    true
}
unsafe extern "C" fn closed(_: *const clap_host, _: bool) {
    CLOSED.store(true, Relaxed);
}
unsafe extern "C" fn add_timer(_: *const clap_host, period: u32, id: *mut u32) -> bool {
    let new = LAST.get() + 1;
    LAST.set(new);
    let every = Duration::from_millis(period.max(5) as u64);
    TIMERS.with_borrow_mut(|t| t.push(Timer { id: new, every, next: Instant::now() + every }));
    // SAFETY: the plugin gives a place for the answer.
    unsafe { *id = new };
    true
}
unsafe extern "C" fn remove_timer(_: *const clap_host, id: u32) -> bool {
    TIMERS.with_borrow_mut(|t| t.extract_if(.., |t| t.id == id).count() > 0)
}
unsafe extern "C" fn add_fd(_: *const clap_host, fd: i32, flags: u32) -> bool {
    SOURCES.with_borrow_mut(|s| {
        s.retain(|s| s.0 != fd);
        s.push((fd, flags));
    });
    true
}
unsafe extern "C" fn change_fd(_: *const clap_host, fd: i32, flags: u32) -> bool {
    SOURCES.with_borrow_mut(|s| s.iter_mut().find(|s| s.0 == fd).map(|s| s.1 = flags).is_some())
}
unsafe extern "C" fn remove_fd(_: *const clap_host, fd: i32) -> bool {
    SOURCES.with_borrow_mut(|s| s.extract_if(.., |s| s.0 == fd).count() > 0)
}
