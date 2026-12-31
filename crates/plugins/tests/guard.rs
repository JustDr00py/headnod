//! In a file of its own, because it changes the whole process.
#![cfg(target_os = "linux")]
use plugins::guard;
use std::time::{Duration, Instant};

/// Needs RealtimeKit, so it is only run on purpose: `cargo test -p plugins --test guard -- --ignored`.
#[test]
#[ignore]
fn a_thread_that_never_rests_is_calmed_instead_of_the_program_ending() {
    guard::ready();
    guard::limit(std::process::id() as i32).unwrap();
    let policy = || unsafe { libc::sched_getscheduler(0) } & !libc::SCHED_RESET_ON_FORK;
    std::thread::spawn(move || {
        let id = unsafe { libc::gettid() };
        assert!(guard::watch(id));
        let done = std::process::Command::new("busctl").args(["--system", "call", "org.freedesktop.RealtimeKit1", "/org/freedesktop/RealtimeKit1",
            "org.freedesktop.RealtimeKit1", "MakeThreadRealtimeWithPID", "ttu"]).args([std::process::id().to_string(), id.to_string(), "10".into()]).status().unwrap();
        assert!(done.success());
        assert_eq!(policy(), libc::SCHED_RR);
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            std::hint::spin_loop();
        }
        assert_eq!(policy(), libc::SCHED_OTHER);
    }).join().unwrap();
    assert!(guard::calmed() && !guard::calmed());
}
