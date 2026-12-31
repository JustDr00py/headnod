//! Reads instruments from SoundFonts (`.sf2`, and `.sf3` with compressed sound). One file holds many,
//! so each has a path of its own: `/sounds/Set.sf2/000-012` is program 12 of bank 0.
use crate::audio::{decode, ending};
use crate::{Error, on_disk};
use dsp::instrument::{Envelope, Filter, FilterKind, Instrument, Looping, Region, Sweep, Vibrato};
use dsp::{Frame, Sample};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Longest list of instruments and their settings. Real ones are under 5 MB.
const MOST_SETTINGS: u32 = 64 << 20;
const MOST_REGIONS: usize = 50_000;
/// The bank that holds drum kits.
const DRUMS: u16 = 128;
/// Envelopes here fall by 100 dB in the given time, and the player's by about 69.5 dB.
const FALL: f32 = 0.695;
/// Attenuation is played at 0.4 of what is written, as the sound cards that the format was made for
/// did, and as other players do.
const ATTENUATION: f32 = 0.4;

// Settings ("generators") by their number in the format.
const START: usize = 0;
const END: usize = 1;
const LOOP_START: usize = 2;
const LOOP_END: usize = 3;
const START_COARSE: usize = 4;
const WOBBLE_TO_PITCH: usize = 5;
const VIBRATO_TO_PITCH: usize = 6;
const SWEEP_TO_PITCH: usize = 7;
const CUTOFF: usize = 8;
const RESONANCE: usize = 9;
const SWEEP_TO_CUTOFF: usize = 11;
const END_COARSE: usize = 12;
const PAN: usize = 17;
const WOBBLE: usize = 21;
const VIBRATO: usize = 23;
const SWEEP_ENVELOPE: usize = 25;
const ENVELOPE: usize = 33;
const INSTRUMENT: usize = 41;
const KEYS: usize = 43;
const VELOCITIES: usize = 44;
const LOOP_START_COARSE: usize = 45;
const FIXED_KEY: usize = 46;
const FIXED_VELOCITY: usize = 47;
const QUIETER: usize = 48;
const LOOP_END_COARSE: usize = 50;
const TUNE: usize = 51;
const FINE_TUNE: usize = 52;
const SAMPLE: usize = 53;
const LOOPING: usize = 54;
const BY_KEY: usize = 56;
const CLASS: usize = 57;
const ROOT: usize = 58;
const SETTINGS: usize = 61;

/// The usual names of drums, from key 35 up.
const DRUM_NAMES: [&str; 47] = [
    "Low kick", "Kick", "Side stick", "Snare", "Clap", "Electric snare", "Low floor tom", "Closed hat", "High floor tom", "Pedal hat", "Low tom",
    "Open hat", "Low-mid tom", "High-mid tom", "Crash", "High tom", "Ride", "China cymbal", "Ride bell", "Tambourine", "Splash", "Cowbell",
    "Second crash", "Vibraslap", "Second ride", "High bongo", "Low bongo", "Muted conga", "Open conga", "Low conga", "High timbale", "Low timbale",
    "High agogo", "Low agogo", "Cabasa", "Maracas", "Short whistle", "Long whistle", "Short guiro", "Long guiro", "Claves", "High wood block",
    "Low wood block", "Muted cuica", "Open cuica", "Muted triangle", "Open triangle",
];

fn invalid(why: &str) -> Error {
    Error::Instrument(why.into())
}

/// The SoundFont that a path leads into, and which of its instruments is meant. A folder may have
/// such a name too.
pub(crate) fn inside(path: &Path) -> Option<(PathBuf, Option<String>)> {
    let is = |p: &Path| matches!(ending(p).as_str(), "sf2" | "sf3") && !p.is_dir();
    if is(path) {
        return Some((path.into(), None));
    }
    let file = path.parent().filter(|p| is(p))?;
    Some((file.into(), Some(path.file_name()?.to_str()?.into())))
}

/// An instrument in a SoundFont.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    /// Bank and program, as in `000-012`.
    pub id: String,
    pub name: String,
}

/// The instruments in a SoundFont.
pub fn programs(path: &Path) -> Result<Vec<Program>, Error> {
    let font = Font::open(&on_disk(path))?;
    Ok(font.presets().into_iter().map(|p| Program { id: p.id(), name: p.name }).collect())
}

struct Preset {
    name: String,
    bank: u16,
    program: u16,
    zones: Range<usize>,
}

impl Preset {
    fn id(&self) -> String {
        format!("{:03}-{:03}", self.bank, self.program)
    }
}

/// One of the sounds in the file. Places are in frames, or in bytes if it is compressed.
struct Recorded {
    start: u32,
    end: u32,
    repeat: (u32, u32),
    rate: u32,
    root: u8,
    correction: i8,
    kind: u16,
}

type Settings = [Option<i16>; SETTINGS];

struct Font {
    file: File,
    /// Where the sound is.
    sound: Range<u64>,
    /// Lists by name.
    lists: HashMap<[u8; 4], Vec<u8>>,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn text(b: &[u8]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().into()
}

impl Font {
    fn open(path: &Path) -> Result<Self, Error> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let damaged = || invalid("this is not a SoundFont, or it is damaged");
        let mut head = [0; 12];
        file.read_exact(&mut head).map_err(|_| damaged())?;
        if &head[..4] != b"RIFF" || &head[8..] != b"sfbk" {
            return Err(damaged());
        }
        let mut font = Self { file, sound: 0..0, lists: HashMap::new() };
        let mut at = 12;
        while at + 12 <= length {
            font.file.seek(SeekFrom::Start(at))?;
            font.file.read_exact(&mut head)?;
            let size = u32_at(&head, 4) as u64;
            let end = (at + 8 + size).min(length);
            if &head[..4] == b"LIST" && matches!(&head[8..], b"sdta" | b"pdta") {
                font.read_list(at + 12, end)?;
            }
            // Each part takes up an even number of bytes.
            at += 8 + size + size % 2;
        }
        if font.sound.is_empty() || !font.lists.contains_key(b"phdr") {
            return Err(damaged());
        }
        Ok(font)
    }

    fn read_list(&mut self, mut at: u64, end: u64) -> Result<(), Error> {
        while at + 8 <= end {
            let mut head = [0; 8];
            self.file.seek(SeekFrom::Start(at))?;
            self.file.read_exact(&mut head)?;
            let name = [head[0], head[1], head[2], head[3]];
            let size = u32_at(&head, 4);
            let part = at + 8..(at + 8 + size as u64).min(end);
            if &name == b"smpl" {
                self.sound = part;
            } else if &name != b"sm24" {
                if size > MOST_SETTINGS {
                    return Err(invalid("its list of instruments is too long"));
                }
                let mut data = vec![];
                (&mut self.file).take(part.end - part.start).read_to_end(&mut data)?;
                self.lists.insert(name, data);
            }
            at += 8 + size as u64 + size as u64 % 2;
        }
        Ok(())
    }

    /// The entries of a list. The last one only marks the end, but says where the one before it stops.
    fn list(&self, name: &[u8; 4], size: usize) -> Vec<&[u8]> {
        self.lists.get(name).map_or(vec![], |d| d.chunks_exact(size).collect())
    }

    fn presets(&self) -> Vec<Preset> {
        let all = self.list(b"phdr", 38);
        let mut out: Vec<_> = all.windows(2).map(|p| Preset {
            name: text(&p[0][..20]),
            program: u16_at(p[0], 20),
            bank: u16_at(p[0], 22),
            zones: u16_at(p[0], 24) as usize..u16_at(p[1], 24) as usize,
        }).filter(|p| !p.zones.is_empty()).collect();
        out.sort_by_key(|p| (p.bank, p.program));
        out.dedup_by_key(|p| (p.bank, p.program));
        for p in &mut out {
            if p.name.is_empty() {
                p.name = format!("Instrument {}", p.program + 1);
            }
        }
        out
    }

    /// The zones of a preset or an instrument, with the settings that all of them share filled in.
    /// `target` is the setting that says what a zone plays.
    fn zones(&self, lists: [&[u8; 4]; 3], zones: Range<usize>, target: usize) -> Vec<(Settings, ByVelocity)> {
        let [bags, generators, modulators] = [self.list(lists[0], 4), self.list(lists[1], 4), self.list(lists[2], 10)];
        let mut shared = ([None; SETTINGS], ByVelocity::default());
        let mut out = vec![];
        for (i, pair) in bags.get(zones.start..(zones.end + 1).min(bags.len())).unwrap_or_default().windows(2).enumerate() {
            let (mut settings, mut by_velocity) = shared.clone();
            let part = |all: &[&[u8]], at: usize| u16_at(pair[0], at) as usize..(u16_at(pair[1], at) as usize).min(all.len());
            for g in generators.get(part(&generators, 0)).unwrap_or_default() {
                if let Some(s) = settings.get_mut(u16_at(g, 0) as usize) {
                    *s = Some(u16_at(g, 2) as i16);
                }
            }
            for m in modulators.get(part(&modulators, 2)).unwrap_or_default() {
                by_velocity.read(m);
            }
            if settings[target].is_some() {
                out.push((settings, by_velocity));
            } else if i == 0 {
                shared = (settings, by_velocity);
            }
        }
        out
    }

    fn recorded(&self) -> Vec<Recorded> {
        self.list(b"shdr", 46).iter().map(|s| Recorded {
            start: u32_at(s, 20),
            end: u32_at(s, 24),
            repeat: (u32_at(s, 28), u32_at(s, 32)),
            rate: u32_at(s, 36),
            root: s[40],
            correction: s[41] as i8,
            kind: u16_at(s, 44),
        }).collect()
    }

    /// Reads one sound, and says where it repeats.
    fn sound(&mut self, r: &Recorded) -> Option<(Sample, (usize, usize))> {
        let packed = r.kind & 0x10 != 0;
        let unit = if packed { 1 } else { 2 };
        let from = self.sound.start + r.start as u64 * unit;
        let to = (self.sound.start + r.end as u64 * unit).min(self.sound.end);
        // Some belong to a sound card's own memory.
        if from >= to || r.kind & 0x8000 != 0 || !(400..=400_000).contains(&r.rate) {
            return None;
        }
        self.file.seek(SeekFrom::Start(from)).ok()?;
        let mut data = vec![];
        (&mut self.file).take(to - from).read_to_end(&mut data).ok()?;
        if packed {
            // Loops of compressed sounds count from their own start.
            return Some((decode(Box::new(Cursor::new(data)), "ogg").ok()?, (r.repeat.0 as usize, r.repeat.1 as usize)));
        }
        let frames = data.as_chunks::<2>().0.iter().map(|b| [i16::from_le_bytes(*b) as f32 / 32_768.0; 2]).collect();
        let place = |at: u32| at.saturating_sub(r.start) as usize;
        Some((Sample { rate: r.rate, frames }, (place(r.repeat.0), place(r.repeat.1))))
    }
}

/// What velocity changes, where the file says so. Other controllers stay where they start.
#[derive(Clone, Default)]
struct ByVelocity {
    /// How much quieter the softest notes are, in centibels, if not as usual.
    level: Option<f32>,
    /// Cents that the cutoff moves by, at the softest and at the hardest note.
    cutoff: Option<(f32, f32)>,
}

impl ByVelocity {
    fn read(&mut self, m: &[u8]) {
        const VELOCITY: u16 = 2;
        let (source, target, amount, second) = (u16_at(m, 0), u16_at(m, 2), u16_at(m, 4) as i16 as f32, u16_at(m, 6));
        // The low bits say that this is about velocity, bit 8 that soft notes count most, and bit 9
        // that the middle counts as nothing.
        if source & 0xff != VELOCITY || source & 0x200 != 0 || second & 0xff > VELOCITY {
            return;
        }
        let falling = source & 0x100 != 0;
        match target as usize {
            QUIETER if falling => self.level = Some(amount),
            CUTOFF => self.cutoff = Some(if falling { (amount, 0.0) } else { (0.0, amount) }),
            _ => {}
        }
    }
}

/// A preset's zone and an instrument's zone, which together make a region.
struct Zone<'a> {
    preset: &'a Settings,
    own: &'a Settings,
}

impl Zone<'_> {
    /// The instrument's setting, moved by the preset's.
    fn get(&self, setting: usize, usual: f32) -> f32 {
        self.own[setting].map_or(usual, f32::from) + self.preset[setting].map_or(0.0, f32::from)
    }
    /// A setting that only instruments have.
    fn own(&self, setting: usize) -> Option<i16> {
        self.own[setting]
    }
    /// The keys or velocities that both allow.
    fn range(&self, setting: usize) -> Option<(u8, u8)> {
        let of = |s: &Settings| s[setting].map_or((0, 127), |v| (v as u16 as u8, (v as u16 >> 8) as u8));
        let ((a, b), (c, d)) = (of(self.preset), of(self.own));
        let (from, to) = (a.max(c), b.min(d).min(127));
        (from <= to).then_some((from, to))
    }
    fn seconds(&self, setting: usize) -> f32 {
        let cents = self.get(setting, -12_000.0);
        // The shortest stands for none at all.
        if cents <= -11_950.0 { 0.0 } else { 2f32.powf(cents.min(8000.0) / 1200.0) }
    }
    /// The envelope whose settings begin at `first`, for one key. Its sustain is as in the file.
    fn envelope(&self, first: usize, key: u8) -> Envelope {
        let by_key = |setting: usize| 2f32.powf((60.0 - key as f32) * self.get(setting, 0.0) / 1200.0);
        Envelope {
            delay: self.seconds(first),
            attack: self.seconds(first + 1),
            hold: self.seconds(first + 2) * by_key(first + 6),
            decay: self.seconds(first + 3) * by_key(first + 7),
            sustain: self.get(first + 4, 0.0).max(0.0),
            release: self.seconds(first + 5),
        }
    }
    fn place(&self, base: usize, fine: usize, coarse: usize, length: usize) -> usize {
        let by = self.own(fine).unwrap_or(0) as i64 + self.own(coarse).unwrap_or(0) as i64 * 32_768;
        (base as i64 + by).clamp(0, length as i64) as usize
    }

    fn regions(&self, sample: &Arc<Sample>, repeat: (usize, usize), of: &Recorded, by_velocity: &ByVelocity, skipped: &mut BTreeSet<&'static str>) -> Vec<Region> {
        let (Some(keys), Some(velocities)) = (self.range(KEYS), self.range(VELOCITIES)) else { return vec![] };
        let length = sample.frames.len();
        let (from, to) = (self.place(0, START, START_COARSE, length), self.place(length, END, END_COARSE, length));
        if from >= to {
            return vec![];
        }
        let repeat = (self.place(repeat.0, LOOP_START, LOOP_START_COARSE, length), self.place(repeat.1, LOOP_END, LOOP_END_COARSE, length));
        // Slow movement of the filter and of the level.
        if [10, 13].iter().any(|s| self.get(*s, 0.0) != 0.0) {
            skipped.insert("tremolo and wah");
        }
        let vibrato = [(VIBRATO, VIBRATO_TO_PITCH), (WOBBLE, WOBBLE_TO_PITCH)].map(|(first, cents)| Vibrato {
            delay: self.seconds(first),
            hz: 8.176 * 2f32.powf(self.get(first + 1, 0.0).clamp(-16_000.0, 4500.0) / 1200.0),
            cents: self.get(cents, 0.0),
        });
        let stored = if of.root < 128 { of.root as f32 } else { 60.0 };
        let root = self.own(ROOT).filter(|k| (0..128).contains(k)).map_or(stored, f32::from);
        let by_key = self.get(BY_KEY, 100.0);
        let mut tune = self.get(TUNE, 0.0) * 100.0 + self.get(FINE_TUNE, 0.0) + of.correction as f32;
        let fixed = self.own(FIXED_KEY).filter(|k| (0..128).contains(k));
        if let Some(k) = fixed {
            tune += (k as f32 - root) * by_key;
        }
        // Pairs of left and right, which are the most common, then play as loud as a stereo file.
        let mut gain = 10f32.powf(-ATTENUATION * self.get(QUIETER, 0.0).max(0.0) / 200.0) * std::f32::consts::FRAC_1_SQRT_2;
        let mut curve: Option<Box<[f32; 128]>> = by_velocity.level.map(|cb| Box::new(std::array::from_fn(|v| (v as f32 / 127.0).powf(cb.max(0.0) / 480.0))));
        let mut follows = 1.0;
        if let Some(v) = self.own(FIXED_VELOCITY).filter(|v| (1..128).contains(v)) {
            gain *= curve.as_ref().map_or((v as f32 / 127.0).powi(2), |c| c[v as usize]);
            (follows, curve) = (0.0, None);
        }
        let class = self.own(CLASS).unwrap_or(0) as i64;
        let looping = match self.own(LOOPING).unwrap_or(0) & 3 {
            1 => Looping::Always,
            3 => Looping::WhileHeld,
            _ => Looping::Never,
        };
        let cutoff = self.get(CUTOFF, 13_500.0);
        let moves = self.get(SWEEP_TO_CUTOFF, 0.0);
        let (soft, hard) = by_velocity.cutoff.unwrap_or((0.0, 0.0));
        let region = |keys: (u8, u8)| {
            let mut envelope = self.envelope(ENVELOPE, keys.0);
            envelope.sustain = if envelope.sustain >= 1000.0 { 0.0 } else { 10f32.powf(-envelope.sustain / 200.0) };
            envelope.decay *= FALL;
            envelope.release *= FALL;
            let sweep = |cents: f32| (cents != 0.0).then(|| {
                let mut envelope = self.envelope(SWEEP_ENVELOPE, keys.0);
                // This one is in tenths of a percent below the top.
                envelope.sustain = 1.0 - (envelope.sustain / 1000.0).min(1.0);
                Sweep { envelope, cents }
            });
            // Fully open, it changes nothing.
            let filter = (cutoff < 13_500.0 || soft.min(hard) < 0.0 || moves < 0.0).then(|| Filter {
                kind: FilterKind::Low2,
                cutoff: 8.176 * 2f32.powf((cutoff.clamp(1500.0, 13_500.0) + soft) / 1200.0),
                resonance: (self.get(RESONANCE, 0.0) / 10.0).clamp(0.0, 40.0),
                by_velocity: hard - soft,
                by_key: 0.0,
                sweep: sweep(moves),
            });
            Region {
                sample: sample.clone(),
                keys,
                velocities,
                random: (0.0, 1.0),
                round: (1, 0),
                gain,
                pan: (self.get(PAN, 0.0) / 500.0).clamp(-1.0, 1.0),
                width: 1.0,
                by_velocity: follows,
                curve: curve.clone(),
                fade_in: (0, 0),
                fade_out: (127, 127),
                center: root,
                by_key: if fixed.is_some() { 0.0 } else { by_key },
                tune,
                delay: 0.0,
                from,
                to,
                looping,
                repeat,
                one_shot: false,
                envelope,
                envelope_by_velocity: Envelope::default(),
                filter,
                bend: sweep(self.get(SWEEP_TO_PITCH, 0.0)),
                vibrato,
                group: class,
                ended_by: class,
                cut: true,
            }
        };
        // Where times depend on the key, each key is a region.
        if [ENVELOPE, SWEEP_ENVELOPE].iter().any(|e| self.get(e + 6, 0.0) != 0.0 || self.get(e + 7, 0.0) != 0.0) {
            (keys.0..=keys.1).map(|k| region((k, k))).collect()
        } else {
            vec![region(keys)]
        }
    }
}

/// A sound, and where it repeats.
type Loaded = (Arc<Sample>, (usize, usize));

/// Reads one instrument, and only the sounds that it uses. Without `id`, it is the first.
pub(crate) fn read(path: &Path, id: Option<&str>) -> Result<Instrument, Error> {
    let mut font = Font::open(path)?;
    let preset = font.presets().into_iter().find(|p| id.is_none_or(|id| p.id() == id)).ok_or_else(|| invalid("the SoundFont does not have this instrument"))?;
    let recorded = font.recorded();
    let instruments: Vec<Range<usize>> = font.list(b"inst", 22).windows(2).map(|i| u16_at(i[0], 20) as usize..u16_at(i[1], 20) as usize).collect();
    let mut skipped = BTreeSet::new();
    let mut regions = vec![];
    let mut sounds: HashMap<usize, Option<Loaded>> = HashMap::new();
    let mut bytes = 0;
    for (outer, outer_velocity) in font.zones([b"pbag", b"pgen", b"pmod"], preset.zones.clone(), INSTRUMENT) {
        let Some(zones) = outer[INSTRUMENT].and_then(|i| instruments.get(i as u16 as usize)) else { continue };
        for (own, mut by_velocity) in font.zones([b"ibag", b"igen", b"imod"], zones.clone(), SAMPLE) {
            by_velocity.level = by_velocity.level.or(outer_velocity.level);
            by_velocity.cutoff = by_velocity.cutoff.or(outer_velocity.cutoff);
            let index = own[SAMPLE].map_or(usize::MAX, |s| s as u16 as usize);
            let Some(of) = recorded.get(index) else { continue };
            let zone = Zone { preset: &outer, own: &own };
            if zone.range(KEYS).is_none() || zone.range(VELOCITIES).is_none() {
                continue;
            }
            let sound = sounds.entry(index).or_insert_with(|| font.sound(of).map(|(s, r)| {
                bytes += (s.frames.len() * size_of::<Frame>()) as u64;
                (Arc::new(s), r)
            }));
            if bytes > crate::sfz::MOST_BYTES || regions.len() > MOST_REGIONS {
                return Err(invalid("it is too big to load"));
            }
            match sound {
                Some((sample, repeat)) => regions.extend(zone.regions(sample, *repeat, of, &by_velocity, &mut skipped)),
                None => drop(skipped.insert("recordings that are missing or damaged")),
            }
        }
    }
    if regions.is_empty() {
        return Err(invalid("it has nothing that Headnod can play"));
    }
    let drums = preset.bank == DRUMS;
    let labels: BTreeMap<u8, String> = if drums { (35..).zip(DRUM_NAMES).map(|(k, n)| (k, n.into())).collect() } else { BTreeMap::new() };
    let mut out = Instrument::new(regions, labels, skipped.into_iter().map(Into::into).collect());
    (out.name, out.drums) = (Some(preset.name), drums);
    Ok(out)
}
