//! Memory that the app and a plugin's process both see, through which sound passes.
use std::cell::UnsafeCell;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::time::Duration;

/// Most frames in one go.
pub const FRAMES: usize = 512;
/// Most events in one go.
pub const EVENTS: usize = 256;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Ends every note at once.
    Silence = 0,
    /// `id` is the key, and `value` how hard it is hit.
    NoteOn,
    NoteOff,
    /// `id` is the setting.
    Set,
    /// The pitch wheel, from -1 to 1.
    Bend,
    /// The mod wheel, from 0 to 1.
    Wheel,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Event {
    /// Frame within the block.
    pub at: u32,
    pub kind: Kind,
    pub id: u32,
    pub value: f64,
}

impl Event {
    pub const NONE: Self = Self { at: 0, kind: Kind::Silence, id: 0, value: 0.0 };
}

/// Where the song is.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub playing: bool,
    pub tempo: f64,
    /// Quarter notes since the start.
    pub beats: f64,
}

#[repr(C)]
pub struct Block {
    pub frames: usize,
    pub moment: Moment,
    pub count: usize,
    pub events: [Event; EVENTS],
    /// Goes in, and comes back changed.
    pub audio: [[f32; FRAMES]; 2],
}

/// Whoever is next to write owns the block: the app while `asked == answered`, or else the plugin.
#[repr(C)]
pub struct Shared {
    pub asked: AtomicU32,
    pub answered: AtomicU32,
    /// Frames that the plugin delays sound by.
    pub latency: AtomicU32,
    /// The thread that makes the sound, or 0.
    pub thread: AtomicU32,
    /// 1 while the plugin's own window is open.
    pub window: AtomicU32,
    /// Counts what the user changed in that window.
    pub touched: AtomicU32,
    block: UnsafeCell<Block>,
}

pub struct Memory(*mut Shared);

// SAFETY: the block is only reached through `block`, whose callers take turns.
unsafe impl Send for Memory {}
unsafe impl Sync for Memory {}

impl std::ops::Deref for Memory {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        // SAFETY: mapped for as long as this exists, and zeroes are valid atomics.
        unsafe { &*self.0 }
    }
}

impl Memory {
    pub fn create() -> std::io::Result<(Self, OwnedFd)> {
        // SAFETY: plain system calls; the new descriptor belongs to nobody else.
        unsafe {
            let fd = libc::memfd_create(c"headnod-plugin".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            if libc::ftruncate(fd.as_raw_fd(), size_of::<Shared>() as i64) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok((Self::map(fd.as_raw_fd())?, fd))
        }
    }

    pub fn map(fd: RawFd) -> std::io::Result<Self> {
        // SAFETY: a new mapping. Loading it now keeps the audio thread from waiting for it later.
        let at = unsafe {
            libc::mmap(std::ptr::null_mut(), size_of::<Shared>(), libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED | libc::MAP_POPULATE, fd, 0)
        };
        if at == libc::MAP_FAILED { Err(std::io::Error::last_os_error()) } else { Ok(Self(at.cast())) }
    }

    /// # Safety
    /// Only for the side whose turn it is, and only until it passes the turn on.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn block(&self) -> &mut Block {
        unsafe { &mut *self.block.get() }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: mapped in `map` with this size.
        unsafe { libc::munmap(self.0.cast(), size_of::<Shared>()) };
    }
}

/// Changes a number that another process may be waiting for.
pub fn pass(number: &AtomicU32, to: u32) {
    number.store(to, Release);
    wake(number, 1);
}

/// Wakes some of those that wait for a number.
pub fn wake(number: &AtomicU32, most: usize) {
    if most > 0 {
        // SAFETY: the address is valid, and waking does not touch memory.
        unsafe { libc::syscall(libc::SYS_futex, number.as_ptr(), libc::FUTEX_WAKE, most as libc::c_int) };
    }
}

/// Waits until a number is no longer `old`. False if that takes too long.
pub fn wait(number: &AtomicU32, old: u32, most: Duration) -> bool {
    let end = std::time::Instant::now() + most;
    loop {
        if number.load(Acquire) != old {
            return true;
        }
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        let left = libc::timespec { tv_sec: left.as_secs() as _, tv_nsec: left.subsec_nanos() as _ };
        // SAFETY: both pointers are valid during the call, which returns at once if the number changed.
        unsafe { libc::syscall(libc::SYS_futex, number.as_ptr(), libc::FUTEX_WAIT, old, &left) };
    }
}
