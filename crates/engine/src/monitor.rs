//! Plays an input back while it is open, with as little delay as the two devices allow.
use dsp::Frame;
use model::Id;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};

/// Frames kept waiting at first, so that small differences in timing do not leave a gap.
const CUSHION: usize = 48;
const MOST: usize = 4096;
/// How long to watch before shortening the wait.
const WATCH_SECONDS: usize = 1;
/// Frames over which one part of the sound blends into another.
const BLEND: usize = 64;

/// The audio thread's side of an open input.
pub struct Monitor {
    input: Consumer<Frame>,
    rate: usize,
    /// When frame 0 was captured, in nanoseconds on the recorder's clock.
    pub(crate) zero: Arc<AtomicI64>,
    /// Frames taken out so far.
    passed: u64,
    /// The mixer track it goes to, or 0 for none.
    to: Option<Id>,
    level: f32,
    running: bool,
    /// Frames to keep waiting. Doubles whenever the sound runs out.
    cushion: usize,
    /// The fewest that were waiting lately, and for how many frames that has been watched.
    least: usize,
    watched: usize,
    /// The last sound before it ran out, and frames left to fade from there to silence.
    last: Frame,
    tail: usize,
}

impl Monitor {
    pub fn new(rate: u32) -> (Producer<Frame>, Self) {
        let (producer, input) = RingBuffer::new(rate as usize / 2);
        let monitor = Self {
            input, rate: rate as usize, zero: Arc::default(), passed: 0, to: None, level: 0.0, running: false,
            cushion: CUSHION, least: usize::MAX, watched: 0, last: [0.0; 2], tail: 0,
        };
        (producer, monitor)
    }

    fn skip(&mut self, frames: usize) {
        if let Ok(chunk) = self.input.read_chunk(frames) {
            chunk.commit_all();
            self.passed += frames as u64;
        }
    }

    /// Fills `out` with sound for the track `wanted`, and returns the track it belongs to, or `None`
    /// if there is nothing to hear. `due` is how many frames are needed before more can arrive.
    pub(crate) fn read(&mut self, out: &mut [Frame], due: usize, wanted: Option<Id>) -> Option<Id> {
        // Fades out before it moves to another track.
        if self.level == 0.0 {
            self.to = wanted;
        }
        if self.to.is_none() {
            self.running = false;
            // Turning it off and on finds the shortest wait again.
            self.cushion = CUSHION;
            self.skip(self.input.slots());
            return None;
        }
        if !self.running {
            let Some(spare) = self.input.slots().checked_sub(due + self.cushion) else {
                out.fill([0.0; 2]);
                return self.fade_tail(out).then_some(self.to).flatten();
            };
            self.skip(spare);
            (self.running, self.least, self.watched) = (true, usize::MAX, 0);
        }
        let waiting = self.input.slots();
        let n = waiting.min(out.len());
        let mut extra = 0;
        if self.watched >= self.rate * WATCH_SECONDS && n >= BLEND && n == out.len() {
            extra = self.least.saturating_sub(self.cushion).min(waiting - n);
            // A small gain is not worth a blend.
            extra = if extra < CUSHION / 2 { 0 } else { extra };
            (self.least, self.watched) = (usize::MAX, 0);
        }
        let Ok(chunk) = self.input.read_chunk(n + extra) else { return None };
        let (a, b) = chunk.as_slices();
        let at = |i: usize| if i < a.len() { a[i] } else { b[i - a.len()] };
        let goal = if wanted == self.to { 1.0 } else { 0.0 };
        let change = 1.0 / (0.004 * self.rate as f32);
        for (i, o) in out[..n].iter_mut().enumerate() {
            self.level += (goal - self.level).clamp(-change, change);
            let t = if extra > 0 { ((i + 1) as f32 / BLEND as f32).min(1.0) } else { 0.0 };
            let (now, later) = (at(i), at(i + extra));
            *o = std::array::from_fn(|s| (now[s] * (1.0 - t) + later[s] * t) * self.level);
        }
        chunk.commit_all();
        self.passed += (n + extra) as u64;
        self.least = self.least.min(waiting - n - extra);
        self.watched += n;
        self.fade_tail(&mut out[..n]);
        if self.tail == 0 || n < out.len() {
            self.last = out[..n].last().copied().unwrap_or(self.last);
        }
        if n < out.len() {
            out[n..].fill([0.0; 2]);
            self.tail = BLEND;
            self.fade_tail(&mut out[n..]);
            self.running = false;
            self.level = 0.0;
            self.cushion = (self.cushion * 2).min(MOST);
        }
        self.to
    }

    /// Adds what is left of a fade after the sound ran out. False if there was nothing.
    fn fade_tail(&mut self, out: &mut [Frame]) -> bool {
        let any = self.tail > 0;
        for o in out.iter_mut().take(self.tail) {
            self.tail -= 1;
            let k = self.tail as f32 / BLEND as f32;
            *o = std::array::from_fn(|s| o[s] + self.last[s] * k);
        }
        any
    }

    /// When the next frame was captured, in nanoseconds, if it is being heard.
    pub(crate) fn captured(&self) -> Option<i64> {
        let since = self.passed as f64 / self.rate as f64 * 1e9;
        (self.running && self.to.is_some()).then(|| self.zero.load(Relaxed) + since as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Input arrives in lumps of `lump` while `take` frames are played at a time. Returns what was
    /// heard and how many frames were waiting at the end.
    fn run(lump: usize, take: usize, seconds: usize, hiccup: Option<usize>) -> (Vec<f32>, usize) {
        let (mut producer, mut monitor) = Monitor::new(48_000);
        let mut sent = 0;
        let mut out = vec![];
        let mut held = 0;
        for played in (0..seconds * 48_000).step_by(take) {
            if hiccup.is_some_and(|h| played / take == h) {
                held = 1200;
            }
            while sent + lump + held <= played {
                for i in sent..sent + lump {
                    // A slow wave, so that a jump in it can be told from the wave itself.
                    let _ = producer.push([(i as f32 * 0.002).sin() * 0.5; 2]);
                }
                sent += lump;
            }
            held = held.saturating_sub(take);
            let mut block = vec![[0.0; 2]; take];
            let heard = monitor.read(&mut block, take, Some(0));
            out.extend(block.iter().map(|f| if heard.is_some() { f[0] } else { 0.0 }));
        }
        (out, monitor.input.slots())
    }

    fn worst_jump(out: &[f32]) -> f32 {
        out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    fn has_gaps(out: &[f32]) -> bool {
        out.windows(200).any(|w| w.iter().all(|x| x.abs() < 1e-3))
    }

    #[test]
    fn sound_passes_without_gaps_whatever_the_buffer_sizes() {
        for (lump, take) in [(256, 256), (128, 256), (256, 128), (480, 256), (1024, 256), (256, 1024)] {
            let (out, waiting) = run(lump, take, 4, None);
            // It may need a moment to find how much to keep waiting.
            assert!(!has_gaps(&out[48_000..]), "{lump}/{take} has gaps");
            assert!(worst_jump(&out) < 0.02, "{lump}/{take} clicks by {}", worst_jump(&out));
            assert!(waiting < 2 * lump.max(take) + 200, "{lump}/{take} keeps {waiting} waiting");
        }
    }

    #[test]
    fn a_hiccup_fades_instead_of_clicking_and_the_delay_recovers() {
        let (out, waiting) = run(256, 256, 6, Some(300));
        assert!(worst_jump(&out) < 0.02, "clicks by {}", worst_jump(&out));
        assert!(!has_gaps(&out[120_000..]));
        assert!(waiting < 700, "{waiting}");
    }

    #[test]
    fn it_is_silent_until_wanted_and_fades_between_tracks() {
        let (mut producer, mut monitor) = Monitor::new(48_000);
        let mut step = |wanted| {
            (0..256).for_each(|_| producer.push([0.5; 2]).unwrap());
            let mut out = [[0.0; 2]; 256];
            let to = monitor.read(&mut out, 256, wanted);
            (to, out[0][0], out[255][0])
        };
        assert_eq!(step(None).0, None);
        assert_eq!(step(Some(7)).0, None, "waits for a cushion");
        assert!(matches!(step(Some(7)), (Some(7), start, end) if start < 0.01 && end > 0.499));
        assert!(matches!(step(Some(9)), (Some(7), start, end) if start > 0.49 && end == 0.0));
        assert!(matches!(step(Some(9)), (Some(9), start, end) if start < 0.01 && end > 0.499));
        assert!(matches!(step(None), (Some(9), start, end) if start > 0.49 && end == 0.0));
        assert_eq!(step(None).0, None);
    }
}
