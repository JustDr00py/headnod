//! Threads that help the audio thread with the parts of a block that do not depend on each other.
//!
//! Handing out work neither allocates nor locks. Whoever hands it out does its share and then waits,
//! so nothing goes on after [`Pool::run`] returns.
use crate::device::priority;
use plugins::turn::{wait, wake};
use std::cell::UnsafeCell;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::time::{Duration, Instant};

/// How long to look out for more work, or for its end, before sleeping. Waking takes about this long.
const LINGER: Duration = Duration::from_micros(30);
/// Most helpers of one pool.
const MOST: usize = 7;

type Work<'a> = dyn Fn(usize) + Sync + 'a;

struct Shared {
    /// What to do, valid while parts of it are open.
    work: UnsafeCell<*const Work<'static>>,
    /// Which work this is, how many parts it has, and the next one that nobody took: 32, 16 and 16 bits.
    open: AtomicU64,
    /// Changes with each work. Helpers sleep on it.
    round: AtomicU32,
    /// Parts that are not done yet.
    left: AtomicU32,
    waiting: AtomicBool,
    stop: AtomicBool,
    /// The helpers' numbers, or 0 for those that do not run.
    threads: [AtomicU32; MOST],
    /// Nanoseconds that all threads together spent on parts since this was last read.
    spent: AtomicU64,
}

// SAFETY: `work` is only written while no part is open, and read after taking an open one.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    /// Does open parts until there are none.
    fn help(&self) {
        let mut open = self.open.load(Acquire);
        loop {
            let (count, next) = (open >> 16 & 0xffff, open & 0xffff);
            if next >= count {
                return;
            }
            if let Err(now) = self.open.compare_exchange_weak(open, open + 1, AcqRel, Acquire) {
                open = now;
                continue;
            }
            // Even if the work fails, nobody must wait for it forever.
            let _done = Done(self);
            let start = Instant::now();
            // SAFETY: this part is ours and not done, so `run` has not returned.
            unsafe { (**self.work.get())(next as usize) };
            self.spent.fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
            open = self.open.load(Acquire);
        }
    }

    fn serve(&self, place: usize) {
        self.threads[place].store(priority::current_thread() as u32, Release);
        while !self.stop.load(Relaxed) {
            let round = self.round.load(Acquire);
            self.help();
            let start = Instant::now();
            while self.round.load(Acquire) == round && start.elapsed() < LINGER {
                std::hint::spin_loop();
            }
            wait(&self.round, round, Duration::from_secs(1));
        }
    }
}

struct Done<'a>(&'a Shared);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        // In this order, so that either this sees the other waiting, or that sees this done.
        if self.0.left.fetch_sub(1, SeqCst) == 1 && self.0.waiting.load(SeqCst) {
            wake(&self.0.left, 1);
        }
    }
}

/// Looks into a pool from elsewhere, to give its threads their priority.
#[derive(Clone)]
pub(crate) struct Threads(Arc<Shared>);

impl Threads {
    /// The numbers of the helpers.
    pub fn numbers(&self) -> impl Iterator<Item = u64> {
        self.0.threads.iter().map(|t| t.load(Acquire) as u64).filter(|t| *t != 0)
    }
}

pub(crate) struct Pool {
    shared: Arc<Shared>,
    helpers: usize,
}

impl Pool {
    pub fn new(helpers: usize) -> Self {
        fn nothing(_: usize) {}
        let helpers = helpers.min(MOST);
        let shared = Arc::new(Shared {
            work: UnsafeCell::new(&nothing as &'static Work<'static>), open: AtomicU64::new(0), round: AtomicU32::new(0), left: AtomicU32::new(0),
            waiting: AtomicBool::new(false), stop: AtomicBool::new(false), threads: [const { AtomicU32::new(0) }; MOST], spent: AtomicU64::new(0),
        });
        for place in 0..helpers {
            let s = shared.clone();
            // Without a helper, the others do its part.
            if std::thread::Builder::new().name("mix".into()).spawn(move || s.serve(place)).is_ok() {
                while shared.threads[place].load(Acquire) == 0 {
                    std::thread::yield_now();
                }
            }
        }
        Self { shared, helpers }
    }

    pub fn threads(&self) -> Threads {
        Threads(self.shared.clone())
    }

    /// Calls `work` once for every number below `count`, in any order and on any thread. Real-time safe
    /// if `work` is.
    pub fn run(&mut self, count: usize, work: &Work<'_>) {
        let s = &*self.shared;
        assert!(count < 0xffff);
        if count == 0 {
            return;
        }
        // SAFETY: only the lifetime changes. All parts are done before this returns, and none are open now.
        unsafe { *s.work.get() = std::mem::transmute::<*const Work<'_>, *const Work<'static>>(work) };
        s.left.store(count as u32, Relaxed);
        let round = s.round.load(Relaxed).wrapping_add(1);
        s.open.store((round as u64) << 32 | (count as u64) << 16, Release);
        s.round.store(round, Release);
        wake(&s.round, self.helpers.min(count - 1));
        // Waits even if the work fails here, because others may still use it.
        let _end = End(s);
        s.help();
    }

    /// Time that parts took since the last call, on all threads together.
    pub fn spent(&self) -> Duration {
        Duration::from_nanos(self.shared.spent.swap(0, Relaxed))
    }
}

struct End<'a>(&'a Shared);

impl Drop for End<'_> {
    fn drop(&mut self) {
        let (s, start) = (self.0, Instant::now());
        while s.left.load(Acquire) != 0 && start.elapsed() < LINGER {
            std::hint::spin_loop();
        }
        s.waiting.store(true, SeqCst);
        loop {
            match s.left.load(SeqCst) {
                0 => break,
                left => drop(wait(&s.left, left, Duration::from_millis(100))),
            }
        }
        s.waiting.store(false, Relaxed);
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        self.shared.round.fetch_add(1, Release);
        wake(&self.shared.round, self.helpers);
    }
}

/// Lets several threads change different entries of a list.
pub(crate) struct Each<'a, T> {
    first: *mut T,
    len: usize,
    list: PhantomData<&'a mut [T]>,
}

// SAFETY: `at` hands out what it may only hand out once.
unsafe impl<T: Send> Sync for Each<'_, T> {}

impl<'a, T> Each<'a, T> {
    pub fn new(list: &'a mut [T]) -> Self {
        Self { first: list.as_mut_ptr(), len: list.len(), list: PhantomData }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// # Safety
    /// No entry may be asked for again while the first reference to it is used.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn at(&self, i: usize) -> &mut T {
        assert!(i < self.len);
        // SAFETY: within the list, which is borrowed for as long as this exists.
        unsafe { &mut *self.first.add(i) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_is_done_once() {
        for helpers in [0, 1, 3, 7] {
            let mut pool = Pool::new(helpers);
            for round in 0..20_000usize {
                let count = round % 23;
                let mut list = [0usize; 23];
                let each = Each::new(&mut list);
                // SAFETY: every part has its own entry.
                pool.run(count, &|i| *unsafe { each.at(i) } += round + i);
                for (i, x) in list.iter().enumerate() {
                    assert_eq!(*x, if i < count { round + i } else { 0 });
                }
                if round % 1000 == 0 {
                    // Long enough for the helpers to fall asleep.
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    #[test]
    fn slow_parts_are_waited_for_and_shared() {
        let mut pool = Pool::new(3);
        let start = Instant::now();
        pool.run(4, &|_| std::thread::sleep(Duration::from_millis(50)));
        assert!(start.elapsed() >= Duration::from_millis(50) && start.elapsed() < Duration::from_millis(150), "{:?}", start.elapsed());
        assert!(pool.spent() >= Duration::from_millis(200));
    }
}
