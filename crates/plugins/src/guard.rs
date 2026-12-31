//! Lets sound run ahead of everything else without the danger of that.
//!
//! The system ends a program whose real-time thread works for too long without a rest. It sends a
//! signal some time before, and then the thread goes back to ordinary priority instead.
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

/// Microseconds without a rest until the signal, and until the end. RealtimeKit asks for at most this.
const LIMITS: libc::rlimit64 = libc::rlimit64 { rlim_cur: 100_000, rlim_max: 200_000 };
/// What a thread keeps when it goes back. Only the system may take the second part away.
const ORDINARY: i32 = libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK;

/// Threads of this process that may be real-time.
static THREADS: [AtomicI32; 16] = [const { AtomicI32::new(0) }; 16];
static CALMED: AtomicBool = AtomicBool::new(false);

extern "C" fn calm(_: libc::c_int) {
    CALMED.store(true, Relaxed);
    for t in &THREADS {
        let id = t.load(Relaxed);
        if id != 0 {
            // SAFETY: a plain system call, which is allowed here. It fails if the thread is gone.
            // libc's own wrapper is left alone, because what else it does is up to it.
            unsafe {
                let errno = *libc::__errno_location();
                libc::syscall(libc::SYS_sched_setscheduler, id, ORDINARY, &libc::sched_param { sched_priority: 0 });
                *libc::__errno_location() = errno;
            }
        }
    }
}

/// Makes this process ready for the signal. Comes before any of its threads becomes real-time.
pub fn ready() {
    // SAFETY: the handler only does what is allowed in one.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = calm as extern "C" fn(libc::c_int) as usize;
        action.sa_flags = libc::SA_RESTART | libc::SA_ONSTACK;
        libc::sigaction(libc::SIGXCPU, &action, std::ptr::null_mut());
    }
}

/// Has the signal calm a thread of this process. False if there are too many.
pub fn watch(thread: i32) -> bool {
    // Numbers of threads that have ended make room.
    // SAFETY: signal 0 only asks whether the thread exists.
    let gone = |id: i32| id == 0 || id == thread || unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), id, 0) } != 0;
    THREADS.iter().any(|t| {
        let old = t.load(Relaxed);
        gone(old) && t.compare_exchange(old, thread, Relaxed, Relaxed).is_ok()
    })
}

/// Sets how long real-time threads of a process may work. The signal moves the limit, so this is
/// needed every time.
pub fn limit(process: i32) -> std::io::Result<()> {
    // SAFETY: valid pointers.
    match unsafe { libc::prlimit64(process, libc::RLIMIT_RTTIME, &LIMITS, std::ptr::null_mut()) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Whether a thread was calmed since this was last asked.
pub fn calmed() -> bool {
    CALMED.swap(false, Relaxed)
}
