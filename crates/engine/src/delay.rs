//! Holds sound back, so that it stays together with what went through a slow plugin.
use dsp::Frame;

/// Longest delay that is made up for, in frames.
pub(crate) const MOST: usize = 1 << 17;
/// Time to fade from one delay to another.
const FADE_SECONDS: f32 = 0.01;

/// A delay in whole frames. It costs nothing while that is 0.
#[derive(Default)]
pub(crate) struct Delay {
    /// Empty, or a power of two long.
    ring: Vec<Frame>,
    at: usize,
    now: usize,
    /// Fades to this one if it differs from `now`.
    next: usize,
    fade: f32,
}

impl Delay {
    /// Allocates, so this is not for the audio thread.
    pub fn new(frames: usize) -> Self {
        let room = if frames == 0 { 0 } else { (frames + 1).next_power_of_two() };
        Self { ring: vec![[0.0; 2]; room], at: 0, now: frames, next: frames, fade: 0.0 }
    }

    /// Whether sound may be waiting in it.
    pub fn holds(&self) -> bool {
        self.now != 0 || self.next != 0
    }

    pub fn process(&mut self, sound: &mut [Frame], rate: f32) {
        if !self.holds() {
            return;
        }
        let mask = self.ring.len() - 1;
        let step = 1.0 / (FADE_SECONDS * rate);
        for x in sound {
            self.ring[self.at] = *x;
            let back = |n: usize| self.ring[self.at.wrapping_sub(n) & mask];
            *x = back(self.now);
            if self.now != self.next {
                let to = back(self.next);
                *x = std::array::from_fn(|s| x[s] + (to[s] - x[s]) * self.fade);
                self.fade += step;
                if self.fade >= 1.0 {
                    (self.now, self.fade) = (self.next, 0.0);
                }
            }
            self.at = (self.at + 1) & mask;
        }
    }

    /// Goes on with the sound in the delay that this one replaces. Allocates nothing.
    pub fn inherit(&mut self, old: &mut Self) {
        let want = self.next;
        let (now, fade) = if old.next == want {
            (old.now, old.fade)
        } else {
            (if old.fade > 0.5 { old.next } else { old.now }, 0.0)
        };
        if old.holds() {
            if old.ring.len() >= self.ring.len() {
                std::mem::swap(&mut self.ring, &mut old.ring);
                self.at = old.at;
            } else {
                let (mask, old_mask) = (self.ring.len() - 1, old.ring.len() - 1);
                for i in 1..=old.ring.len() {
                    self.ring[self.at.wrapping_sub(i) & mask] = old.ring[old.at.wrapping_sub(i) & old_mask];
                }
            }
        }
        (self.now, self.fade) = (now, fade);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts up from 1.
    fn count(d: &mut Delay, from: usize, n: usize) -> Vec<f32> {
        let mut x: Vec<Frame> = (from..from + n).map(|i| [i as f32; 2]).collect();
        x.chunks_mut(37).for_each(|c| d.process(c, 1000.0));
        x.iter().map(|x| x[0]).collect()
    }

    #[test]
    fn sound_comes_out_later_and_changes_fade() {
        let mut a = Delay::new(100);
        let out = count(&mut a, 1, 300);
        assert!(out[..100].iter().all(|x| *x == 0.0) && out[100] == 1.0 && out[299] == 200.0);
        for (old, new) in [(100, 5), (5, 700), (700, 700), (700, 0), (0, 0), (0, 64)] {
            let mut a = Delay::new(old);
            count(&mut a, 1, 1000);
            let mut b = Delay::new(new);
            b.inherit(&mut a);
            let out = count(&mut b, 1001, 1000);
            // Ten frames at this rate. Nothing jumps on the way.
            assert_eq!(out[0], (1001 - old) as f32, "{old} to {new}");
            assert_eq!(out[999], (2000 - new) as f32, "{old} to {new}");
            if new <= old {
                assert_eq!(out[20], (1021 - new.min(1021)) as f32, "{old} to {new}");
            }
        }
        // One that is replaced halfway still gets there.
        let mut a = Delay::new(50);
        count(&mut a, 1, 500);
        let mut b = Delay::new(0);
        b.inherit(&mut a);
        count(&mut b, 501, 5);
        let mut c = Delay::new(0);
        c.inherit(&mut b);
        assert_eq!(count(&mut c, 506, 100)[99], 605.0);
    }
}
