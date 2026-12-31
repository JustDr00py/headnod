use crate::project::STEP;

/// Turns the moment a key was pressed into a note start.
///
/// Playback delays odd steps by the swing amount, so that delay is taken off first; otherwise a
/// recorded note would be swung twice. `snap` then rounds to a grid, wrapping at the loop point.
pub fn recorded_start(position: f64, swing: f32, snap: Option<u32>, length: u32) -> u32 {
    let step = STEP as f64;
    let index = (position / step).floor();
    let straight = if index as u64 % 2 == 1 {
        (position - swing as f64 * step / 2.0).max(index * step)
    } else {
        position
    };
    let grid = snap.unwrap_or(1).max(1);
    let start = (straight / grid as f64).round() as u32 * grid;
    if start >= length { 0 } else { start }
}

/// Turns how long a key was held into a note length.
pub fn recorded_length(ticks: f64, snap: Option<u32>, limit: u32) -> u32 {
    let grid = snap.unwrap_or(1).max(1);
    let shortest = snap.unwrap_or(30).min(limit);
    ((ticks / grid as f64).round() as u32).saturating_mul(grid).clamp(shortest, limit)
}

/// Ticks until a note recorded at `position` sounds by itself, if rounding made it later than it was played, or else 0.
/// Added to the pattern any earlier, it would be heard twice.
pub fn until_heard(position: f64, start: u32, swing: f32, length: u32) -> f64 {
    let step = STEP as f64;
    let late = if start / STEP % 2 == 1 { swing as f64 * step / 2.0 } else { 0.0 };
    let wait = (start as f64 + late - position).rem_euclid(length as f64);
    if wait <= step { wait } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_snap_wrap_and_lose_their_swing() {
        assert_eq!(recorded_start(250.0, 0.0, Some(240), 3840), 240);
        assert_eq!(recorded_start(3800.0, 0.0, Some(240), 3840), 0);
        assert_eq!(recorded_start(3800.0, 0.0, None, 3840), 3800);
        // At full swing, step 1 sounds at tick 360.
        assert_eq!(recorded_start(360.0, 1.0, None, 3840), 240);
        assert_eq!(recorded_start(300.0, 1.0, None, 3840), 240);
        assert_eq!(recorded_start(480.0, 1.0, None, 3840), 480);
    }

    #[test]
    fn lengths_stay_usable() {
        assert_eq!(recorded_length(5.0, Some(240), 3840), 240);
        assert_eq!(recorded_length(5.0, None, 3840), 30);
        assert_eq!(recorded_length(500.0, Some(240), 3840), 480);
        assert_eq!(recorded_length(1e12, None, 3840), 3840);
    }

    #[test]
    fn notes_played_early_wait_until_they_have_sounded() {
        assert_eq!(until_heard(200.0, 240, 0.0, 3840), 40.0);
        assert_eq!(until_heard(300.0, 240, 0.0, 3840), 0.0);
        assert_eq!(until_heard(3800.0, 0, 0.0, 3840), 40.0, "the loop starts over");
        assert_eq!(until_heard(300.0, 240, 1.0, 3840), 60.0, "swing makes odd steps later");
    }
}
