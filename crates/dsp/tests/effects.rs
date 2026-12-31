use dsp::{Context, EffectUnit, Frame};
use model::{EffectKind, MAX_PARAMS};

const RATE: f32 = 48_000.0;

fn settings(kind: EffectKind, changes: &[(&str, f32)]) -> [f32; MAX_PARAMS] {
    let mut out = [0.0; MAX_PARAMS];
    for (o, p) in out.iter_mut().zip(kind.params()) {
        *o = changes.iter().find(|c| c.0 == p.name).map_or(p.default, |c| c.1);
    }
    out
}

fn run(kind: EffectKind, changes: &[(&str, f32)], input: &[Frame], key: Option<&[Frame]>) -> Vec<Frame> {
    let (mut unit, p) = (EffectUnit::new(kind), settings(kind, changes));
    let mut out = input.to_vec();
    for (i, b) in out.chunks_mut(64).enumerate() {
        let key = key.map(|k| &k[i * 64..i * 64 + b.len()]);
        unit.process(b, &p, &Context { rate: RATE, step: 0.125, key, listen: None });
    }
    out
}

fn sine(hz: f32, level: f32, frames: usize) -> Vec<Frame> {
    (0..frames).map(|i| [level * (i as f32 * hz / RATE * std::f32::consts::TAU).sin(); 2]).collect()
}

/// Change in level caused by an effect, in dB, once it has settled.
fn change(kind: EffectKind, changes: &[(&str, f32)], hz: f32, level: f32) -> f32 {
    let input = sine(hz, level, 48_000);
    let out = run(kind, changes, &input, None);
    let power = |x: &[Frame]| x[24_000..].iter().map(|f| f[0] * f[0]).sum::<f32>();
    10.0 * (power(&out) / power(&input)).log10()
}

#[track_caller]
fn near(got: f32, wanted: f32, within: f32) {
    assert!((got - wanted).abs() <= within, "got {got}, wanted {wanted}");
}

#[test]
fn eq_bands_change_their_own_part_of_the_spectrum() {
    let k = EffectKind::Eq;
    near(change(k, &[], 1000.0, 0.5), 0.0, 0.01);
    near(change(k, &[("gain1", 12.0)], 25.0, 0.1), 12.0, 0.5);
    near(change(k, &[("gain1", 12.0)], 5000.0, 0.1), 0.0, 0.2);
    near(change(k, &[("gain3", -12.0)], 18_000.0, 0.1), -12.0, 0.7);
    near(change(k, &[("gain3", -12.0)], 200.0, 0.1), 0.0, 0.2);
    near(change(k, &[("gain2", 6.0), ("freq2", 1000.0)], 1000.0, 0.1), 6.0, 0.1);
}

#[test]
fn every_eq_band_type_sounds_like_its_curve() {
    let k = EffectKind::Eq;
    let places = [40.0, 150.0, 400.0, 1000.0, 2500.0, 9000.0];
    for (kind, slope) in [(0.0, 1.0), (1.0, 1.0), (2.0, 1.0), (3.0, 1.0), (3.0, 4.0), (4.0, 2.0), (5.0, 1.0)] {
        let changes = [("on6", 1.0), ("type6", kind), ("freq6", 700.0), ("gain6", 9.0), ("q6", 0.9), ("slope6", slope)];
        let (total, bands) = dsp::eq::response(&settings(k, &changes), RATE, &places);
        assert_eq!(bands.iter().flatten().count(), 4);
        for (hz, wanted) in places.iter().zip(total).filter(|(_, w)| *w > -70.0) {
            near(change(k, &changes, *hz, 0.1), wanted, 0.1);
        }
    }
    // The steepest cut takes off 48 dB per octave, and leaves the corner at -3 dB.
    let cut = settings(k, &[("type1", 3.0), ("freq1", 1000.0), ("slope1", 4.0)]);
    let (total, _) = dsp::eq::response(&cut, RATE, &[250.0, 500.0, 1000.0, 4000.0]);
    near(total[1] - total[0], 48.0, 1.0);
    near(total[2], -3.0, 0.1);
    near(total[3], 0.0, 0.1);
}

#[test]
fn switching_eq_bands_does_not_click() {
    let k = EffectKind::Eq;
    let mut unit = EffectUnit::new(k);
    let mut out = sine(200.0, 0.5, 48_000);
    for (i, b) in out.chunks_mut(64).enumerate() {
        let kind = (i / 100 % 6) as f32;
        let p = settings(k, &[("type2", kind), ("on5", (i / 150 % 2) as f32), ("gain5", 12.0), ("freq2", 3000.0), ("gain2", 6.0)]);
        let listen = (i / 170 % 2 == 1).then_some(1);
        unit.process(b, &p, &Context { rate: RATE, step: 0.125, key: None, listen });
    }
    // The sine itself moves by up to 0.026 between frames where it is boosted.
    let jump = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.04, "{jump}");
}

#[test]
fn a_band_can_be_heard_alone() {
    let k = EffectKind::Eq;
    let level = |hz: f32, band: usize| {
        let mut unit = EffectUnit::new(k);
        let mut out = sine(hz, 0.5, 48_000);
        let p = settings(k, &[("type1", 3.0), ("freq1", 100.0), ("gain2", -20.0), ("freq2", 1000.0)]);
        for b in out.chunks_mut(64) {
            unit.process(b, &p, &Context { rate: RATE, step: 0.125, key: None, listen: Some(band) });
        }
        20.0 * (out[24_000..].iter().fold(0.0f32, |m, f| m.max(f[0].abs())) / 0.5).log10()
    };
    near(level(1000.0, 1), 0.0, 0.1);
    assert!(level(60.0, 1) < -30.0 && level(12_000.0, 1) < -30.0);
    // For a low cut, that is what it removes.
    near(level(30.0, 0), 0.0, 0.5);
    assert!(level(1000.0, 0) < -60.0);
}

#[test]
fn filter_removes_the_side_it_should() {
    let k = EffectKind::Filter;
    near(change(k, &[("cutoff", 1000.0)], 100.0, 0.5), 0.0, 0.5);
    assert!(change(k, &[("cutoff", 1000.0)], 8000.0, 0.5) < -30.0);
    assert!(change(k, &[("cutoff", 1000.0), ("type", 1.0)], 100.0, 0.5) < -30.0);
    near(change(k, &[("cutoff", 1000.0), ("type", 1.0)], 10_000.0, 0.5), 0.0, 0.5);
}

#[test]
fn compressor_reduces_by_its_ratio_and_leaves_quiet_sound_alone() {
    let changes = [("threshold", -20.0), ("ratio", 4.0), ("attack", 0.0001), ("release", 1.0)];
    // A 0 dB sine is 20 dB over, so 4:1 takes off 15.
    near(change(EffectKind::Compressor, &changes, 1000.0, 1.0), -15.0, 0.6);
    near(change(EffectKind::Compressor, &changes, 1000.0, 0.03), 0.0, 0.05);
}

#[test]
fn compressor_can_duck_from_another_track() {
    let input = vec![[0.05; 2]; 48_000];
    let key: Vec<Frame> = (0..48_000).map(|i| if i < 24_000 { [1.0; 2] } else { [0.0; 2] }).collect();
    let out = run(EffectKind::Compressor, &[("threshold", -20.0)], &input, Some(&key));
    assert!(out[20_000][0] < 0.01);
    near(out[47_999][0], 0.05, 0.002);
}

#[test]
fn delay_repeats_in_time_with_the_beat() {
    let mut input = vec![[0.0; 2]; 48_000];
    input[0] = [1.0; 2];
    // Three steps of 0.125 s is 18,000 frames.
    let out = run(EffectKind::Delay, &[("tone", 18_000.0), ("width", 0.0), ("mix", 0.5), ("feedback", 0.5)], &input, None);
    let loudest = |r: std::ops::Range<usize>| r.clone().max_by(|&a, &b| out[a][0].abs().total_cmp(&out[b][0].abs())).unwrap();
    assert_eq!((loudest(1..30_000), loudest(30_000..48_000)), (18_000, 36_000));
    assert_eq!(out[0], [1.0; 2]);
}

#[test]
fn reverb_dies_away_in_its_decay_time() {
    let mut input = vec![[0.0; 2]; 96_000];
    input[0] = [1.0; 2];
    let out = run(EffectKind::Reverb, &[("decay", 1.0), ("tone", 16_000.0), ("mix", 1.0), ("low_cut", 20.0)], &input, None);
    let level = |at: usize| 10.0 * (out[at..at + 4800].iter().map(|f| f[0] * f[0] + f[1] * f[1]).sum::<f32>()).log10();
    // Half a second should lose about 30 dB; damping of high notes makes it a little more.
    let lost = level(9600) - level(9600 + 24_000);
    assert!((27.0..45.0).contains(&lost), "{lost}");
}

#[test]
fn limiter_never_passes_its_ceiling() {
    let mut input = sine(90.0, 0.9, 20_000);
    input[10_000] = [5.0, -5.0];
    let out = run(EffectKind::Limiter, &[("gain", 18.0), ("ceiling", -1.0)], &input, None);
    let peak = out.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak <= 0.8913 && peak > 0.85, "{peak}");
}

#[test]
fn drive_and_lofi_keep_a_sensible_level() {
    for db in [0.0, 12.0, 36.0] {
        let c = change(EffectKind::Drive, &[("amount", db), ("tone", 18_000.0)], 200.0, 0.5);
        assert!((-3.0..3.5).contains(&c), "{db}: {c}");
    }
    near(change(EffectKind::Lofi, &[], 200.0, 0.5), 0.0, 0.2);
}

#[test]
fn every_effect_is_stable_at_its_limits_and_falls_silent() {
    for kind in EffectKind::ALL {
        for high in [false, true] {
            let all: Vec<_> = kind.params().iter().map(|p| (p.name, if high { p.max } else { p.min })).collect();
            let mut input = sine(110.0, 1.0, 96_000);
            input[48_000..].fill([0.0; 2]);
            let out = run(kind, &all, &input, None);
            let peak = out.iter().flatten().fold(0.0f32, |m, x| if x.is_finite() { m.max(x.abs()) } else { f32::INFINITY });
            assert!(peak < 40.0, "{kind:?} high={high} reaches {peak}");
            if !matches!(kind, EffectKind::Delay | EffectKind::Reverb) {
                assert!(out[95_000][0].abs() < 1e-3, "{kind:?} high={high} keeps sounding");
            }
        }
    }
}
