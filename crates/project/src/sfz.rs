//! Reads instruments in the SFZ format: a text file that says which recording each key plays.
//!
//! Controllers stay at the values the file starts with, and only the main playing style is loaded.
use crate::Error;
use crate::audio::{read_audio, wav_loop};
use dsp::instrument::{Envelope, Filter, FilterKind, Instrument, Looping, Region, Sweep};
use dsp::{Frame, Sample};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

/// Most memory that one instrument may use.
pub(crate) const MOST_BYTES: u64 = 2 << 30;
const MOST_REGIONS: usize = 100_000;
const MOST_TEXT: u64 = 32 << 20;

/// Settings by name.
type Opcodes = HashMap<String, String>;

struct Parser {
    /// Where the main file is. Included files are found from here too.
    folder: PathBuf,
    defines: Vec<(String, String)>,
    text: u64,
    header: String,
    /// Global, master, group and region, each adding to the one before.
    levels: [Opcodes; 4],
    path: String,
    shift: [i32; 2],
    controllers: HashMap<u32, f32>,
    labels: BTreeMap<u8, String>,
    regions: Vec<Opcodes>,
    skipped: BTreeSet<&'static str>,
}

fn invalid(why: impl Into<String>) -> Error {
    Error::Instrument(why.into())
}

fn read_text(path: &Path) -> Result<String, Error> {
    let bytes = fs::read(path)?;
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// A key as a number, or a name such as `c#4`, where `c4` is 60.
fn key(text: &str) -> Option<i32> {
    if let Ok(n) = text.parse() {
        return Some(n);
    }
    let mut letters = text.chars();
    let base = match letters.next()?.to_ascii_lowercase() {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let rest = letters.as_str();
    let (rest, change) = match rest.chars().next()? {
        '#' | '♯' => (rest.trim_start_matches(['#', '♯']), 1),
        'b' | '♭' => (rest.trim_start_matches(['b', '♭']), -1),
        _ => (rest, 0),
    };
    Some((rest.parse::<i32>().ok()?.checked_add(1)?).checked_mul(12)? + base + change)
}

/// Splits a setting that a controller changes, such as `volume_oncc7`, into its name and controller.
fn controlled(name: &str) -> Option<(&str, u32)> {
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = name[base.len()..].parse().ok()?;
    let base = base.strip_suffix("cc")?;
    Some((base.strip_suffix("_on").or(base.strip_suffix('_')).unwrap_or(base), number))
}

/// Where the value that starts at the beginning of `text` ends: at the next setting or header.
fn value_end(text: &str) -> usize {
    for (i, c) in text.char_indices() {
        if c == '<' {
            return i;
        }
        if c.is_whitespace() {
            let next = text[i..].trim_start();
            let name = next.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).unwrap_or(next.len());
            if name > 0 && next[name..].starts_with('=') || next.starts_with("#define") || next.starts_with("#include") {
                return i;
            }
        }
    }
    text.len()
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('/') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        } else if rest.starts_with("/*") {
            rest = rest.find("*/").map_or("", |end| &rest[end + 2..]);
            out.push(' ');
        } else {
            out.push('/');
            rest = &rest[1..];
        }
    }
    out + rest
}

impl Parser {
    fn read(&mut self, path: &Path, depth: usize) -> Result<(), Error> {
        self.text += fs::metadata(path)?.len();
        if depth > 16 || self.text > MOST_TEXT {
            return Err(invalid("its files include each other without end, or are too long"));
        }
        for line in without_comments(&read_text(path)?).lines() {
            self.line(line, depth)?;
        }
        Ok(())
    }

    fn expand(&self, text: &str) -> String {
        let mut out = text.to_string();
        if out.contains('$') {
            for (name, value) in &self.defines {
                out = out.replace(name, value);
            }
        }
        out
    }

    fn line(&mut self, line: &str, depth: usize) -> Result<(), Error> {
        let mut rest = line.trim();
        while !rest.is_empty() {
            if let Some(define) = rest.strip_prefix("#define") {
                let define = define.trim_start();
                let (name, after) = define.split_once(char::is_whitespace).unwrap_or((define, ""));
                let after = after.trim_start();
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                if name.len() > 1 && name.starts_with('$') {
                    let value = self.expand(&after[..end]);
                    self.defines.retain(|d| d.0 != name);
                    self.defines.push((name.into(), value));
                    // Longer names first, so that $KICK does not replace part of $KICKKEY.
                    self.defines.sort_by_key(|d| std::cmp::Reverse(d.0.len()));
                }
                rest = after[end..].trim_start();
            } else if let Some(include) = rest.strip_prefix("#include") {
                let mut parts = include.splitn(3, '"');
                let (_, name, after) = (parts.next(), parts.next(), parts.next());
                let name = self.expand(name.ok_or_else(|| invalid("an #include has no file name"))?);
                let path = find(&self.folder, &name).ok_or_else(|| invalid(format!("it needs the file {name}, which is missing")))?;
                self.read(&path, depth + 1)?;
                rest = after.unwrap_or("").trim_start();
            } else if let Some(header) = rest.strip_prefix('<') {
                let Some((name, after)) = header.split_once('>') else { break };
                self.start(&name.to_lowercase())?;
                rest = after.trim_start();
            } else if let Some((name, after)) = rest.split_once('=') {
                let after = after.trim_start_matches([' ', '\t']);
                let end = value_end(after);
                // Anything before the last space is not part of a name.
                let name = self.expand(name.split_whitespace().last().unwrap_or("")).to_lowercase();
                let value = self.expand(after[..end].trim());
                self.set(name, value);
                rest = after[end..].trim_start();
            } else {
                break;
            }
        }
        Ok(())
    }

    /// Finishes the current region, and starts what comes after a header.
    fn start(&mut self, header: &str) -> Result<(), Error> {
        self.finish()?;
        let level = match header {
            "global" => 0,
            "master" => 1,
            "group" => 2,
            _ => 3,
        };
        self.levels[level..].iter_mut().for_each(Opcodes::clear);
        if header == "effect" {
            self.skipped.insert("built-in effects");
        }
        self.header = header.into();
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Error> {
        if self.header != "region" {
            return Ok(());
        }
        if self.regions.len() >= MOST_REGIONS {
            return Err(invalid("it has too many sounds"));
        }
        let mut all = Opcodes::new();
        for level in &self.levels {
            all.extend(level.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        self.regions.push(all);
        Ok(())
    }

    fn set(&mut self, name: String, value: String) {
        let shift = self.shift[0] + 12 * self.shift[1];
        match self.header.as_str() {
            "control" => {
                let number = |prefix: &str| name.strip_prefix(prefix).and_then(|n| n.parse::<u32>().ok());
                match name.as_str() {
                    "default_path" => self.path = value,
                    "note_offset" => self.shift[0] = value.parse().unwrap_or(0),
                    "octave_offset" => self.shift[1] = value.parse().unwrap_or(0),
                    _ => {
                        if let (Some(cc), Ok(v)) = (number("set_cc"), value.parse::<f32>()) {
                            self.controllers.insert(cc, v / 127.0);
                        } else if let (Some(cc), Ok(v)) = (number("set_hdcc").or(number("set_realcc")), value.parse()) {
                            self.controllers.insert(cc, v);
                        } else if let Some(k) = number("label_key").filter(|k| *k < 128) {
                            self.labels.insert(k as u8, value);
                        }
                    }
                }
            }
            "global" | "master" | "group" | "region" => {
                let level = &mut self.levels[["global", "master", "group", "region"].iter().position(|h| *h == self.header).unwrap_or(3)];
                let shifted = |v: &str| key(v).map(|k| if k < 0 { k } else { k + shift }.to_string());
                match name.as_str() {
                    "key" => {
                        if let Some(k) = shifted(&value) {
                            for n in ["lokey", "hikey", "key"] {
                                level.insert(n.into(), k.clone());
                            }
                        }
                    }
                    "lokey" | "hikey" | "pitch_keycenter" | "sw_last" | "sw_default" | "sw_lolast" | "sw_hilast" => {
                        let value = if value == "sample" { Some(value) } else { shifted(&value) };
                        level.extend(value.map(|v| (name, v)));
                    }
                    "sample" => {
                        let path = if value.starts_with('*') { value } else { format!("{}{value}", self.path) };
                        level.insert(name, path);
                    }
                    // Other names for the same settings.
                    "pitch" => drop(level.insert("tune".into(), value)),
                    "gain" => drop(level.insert("volume".into(), value)),
                    "loopmode" => drop(level.insert("loop_mode".into(), value)),
                    "loopstart" => drop(level.insert("loop_start".into(), value)),
                    "loopend" => drop(level.insert("loop_end".into(), value)),
                    "offby" => drop(level.insert("off_by".into(), value)),
                    "filtype" => drop(level.insert("fil_type".into(), value)),
                    _ => drop(level.insert(name, value)),
                }
            }
            _ => {}
        }
    }
}

/// Finds a file by a path written on any system, which may use backslashes or other capitals.
fn find(folder: &Path, name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    let exact = folder.join(&name);
    if exact.is_file() {
        return Some(exact);
    }
    let mut at = folder.to_path_buf();
    for part in name.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let next = at.join(part);
        at = if part == ".." || next.exists() {
            next
        } else {
            fs::read_dir(&at).ok()?.flatten().find(|e| e.file_name().to_string_lossy().to_lowercase() == part.to_lowercase())?.path()
        };
    }
    at.is_file().then_some(at)
}

/// One region's settings, with controllers where the file starts them.
struct Settings<'a> {
    opcodes: &'a Opcodes,
    controllers: &'a HashMap<u32, f32>,
}

impl<'a> Settings<'a> {
    fn text(&self, name: &str) -> Option<&'a str> {
        self.opcodes.get(name).map(String::as_str)
    }

    fn plain(&self, name: &str) -> Option<f32> {
        self.text(name)?.parse().ok().filter(|v: &f32| v.is_finite())
    }

    /// A controller's value from 0 to 1.
    fn controller(&self, cc: u32) -> f32 {
        // Volume, pan and expression do not start at zero.
        let usual = match cc {
            7 => 100.0 / 127.0,
            10 => 64.0 / 127.0,
            11 => 1.0,
            _ => 0.0,
        };
        self.controllers.get(&cc).copied().unwrap_or(usual)
    }

    /// Controllers that change a setting, with their value and how far they move it. Numbers from
    /// 128 stand for things like velocity, which are not followed.
    fn changes<'b>(&'b self, name: &'b str) -> impl Iterator<Item = (f32, f32)> + 'b {
        self.opcodes.iter().filter_map(move |(n, v)| {
            let (base, cc) = controlled(n)?;
            (base == name && cc < 128).then(|| Some((self.controller(cc), v.parse::<f32>().ok().filter(|v| v.is_finite())?)))?
        })
    }

    fn number(&self, name: &str, usual: f32) -> f32 {
        self.plain(name).unwrap_or(usual) + self.changes(name).map(|(at, by)| at * by).sum::<f32>()
    }

    fn key(&self, name: &str) -> Option<i32> {
        self.text(name)?.parse().ok()
    }

    fn whole(&self, name: &str) -> Option<i64> {
        self.plain(name).map(|v| v as i64)
    }

    fn velocity(&self, name: &str, usual: u8) -> u8 {
        self.plain(name).map_or(usual, |v| v.clamp(0.0, 127.0) as u8)
    }

    /// Whether every controller is where the region needs it.
    fn allowed(&self) -> bool {
        self.opcodes.iter().all(|(n, v)| {
            let (Some((base, cc)), Ok(v)) = (controlled(n), v.parse::<f32>()) else { return true };
            let now = (self.controller(cc) * 127.0).round();
            match base {
                "lo" if cc < 128 => now >= v,
                "hi" if cc < 128 => now <= v,
                // Played by moving a controller, not by a note.
                "on_lo" | "on_hi" | "start_lo" | "start_hi" => false,
                _ => true,
            }
        })
    }

    fn gain(&self) -> f32 {
        let decibels = ["volume", "gain", "global_volume", "master_volume", "group_volume"].iter().map(|n| self.number(n, 0.0)).sum::<f32>();
        let mut gain = 10f32.powf(decibels.clamp(-144.0, 48.0) / 20.0);
        for n in ["amplitude", "global_amplitude", "master_amplitude", "group_amplitude"] {
            gain *= self.plain(n).unwrap_or(100.0) / 100.0;
            gain *= self.changes(n).map(|(at, by)| at * by / 100.0).product::<f32>();
        }
        // Fades between controller positions.
        for (n, v) in self.opcodes {
            let (Some((base, cc)), Ok(low)) = (controlled(n), v.parse::<f32>()) else { continue };
            let Some(kind) = base.strip_suffix("_lo").filter(|b| *b == "xfin" || *b == "xfout") else { continue };
            let high = self.plain(&format!("{kind}_hicc{cc}")).unwrap_or(low);
            let now = self.controller(cc) * 127.0;
            let up = if high > low { ((now - low) / (high - low)).clamp(0.0, 1.0) } else { f32::from(now >= low) };
            gain *= if kind == "xfin" { up } else { 1.0 - up }.sqrt();
        }
        gain
    }

    fn envelope(&self, prefix: &str, usual: Envelope) -> Envelope {
        let get = |n: &str, usual| self.number(&format!("{prefix}{n}"), usual).clamp(-100.0, 100.0);
        Envelope {
            delay: get("delay", usual.delay),
            attack: get("attack", usual.attack),
            hold: get("hold", usual.hold),
            decay: get("decay", usual.decay),
            sustain: get("sustain", usual.sustain * 100.0) / 100.0,
            release: get("release", usual.release),
        }
    }

    fn sweep(&self, prefix: &str) -> Option<Sweep> {
        let cents = self.number(&format!("{prefix}depth"), 0.0);
        (cents != 0.0).then(|| Sweep { envelope: self.envelope(prefix, Envelope { sustain: 1.0, ..Envelope::default() }), cents })
    }

    fn filter(&self, skipped: &mut BTreeSet<&'static str>) -> Option<Filter> {
        let cutoff = self.plain("cutoff").filter(|c| *c > 0.0)?;
        let kind = match self.text("fil_type").unwrap_or("lpf_2p") {
            "lpf_1p" => FilterKind::Low1,
            "hpf_1p" => FilterKind::High1,
            "lpf_2p" | "lpf_2p_sv" => FilterKind::Low2,
            "hpf_2p" | "hpf_2p_sv" => FilterKind::High2,
            "bpf_2p" | "bpf_2p_sv" => FilterKind::Band2,
            other => {
                skipped.insert("some kinds of filter");
                match other {
                    "lpf_4p" | "lpf_6p" => FilterKind::Low2,
                    "hpf_4p" | "hpf_6p" => FilterKind::High2,
                    _ => return None,
                }
            }
        };
        let cents = self.changes("cutoff").map(|(at, by)| at * by).sum::<f32>();
        Some(Filter {
            kind,
            cutoff: cutoff * 2f32.powf(cents / 1200.0),
            resonance: self.number("resonance", 0.0).clamp(0.0, 40.0),
            by_velocity: self.number("fil_veltrack", 0.0),
            by_key: self.number("fil_keytrack", 0.0),
            sweep: self.sweep("fileg_"),
        })
    }

    /// Level at each velocity, in straight lines between the ones that are given.
    fn curve(&self) -> Option<Box<[f32; 128]>> {
        let mut points: BTreeMap<usize, f32> = self.opcodes.iter()
            .filter_map(|(n, v)| Some((n.strip_prefix("amp_velcurve_")?.parse().ok().filter(|i| *i < 128)?, v.parse().ok()?)))
            .collect();
        if points.is_empty() {
            return None;
        }
        points.entry(0).or_insert(0.0);
        points.entry(127).or_insert(1.0);
        let mut out = Box::new([0.0; 128]);
        for (i, o) in out.iter_mut().enumerate() {
            let (Some((a, x)), Some((b, y))) = (points.range(..=i).next_back(), points.range(i..).next()) else { continue };
            *o = if a == b { *x } else { x + (y - x) * (i - a) as f32 / (b - a) as f32 };
        }
        Some(out)
    }

    /// Notes parts of the file that will not be heard.
    fn note_skipped(&self, skipped: &mut BTreeSet<&'static str>) {
        for n in self.opcodes.keys() {
            let starts = |list: &[&str]| list.iter().any(|p| n.starts_with(p));
            if starts(&["lfo", "amplfo", "pitchlfo", "fillfo"]) {
                skipped.insert("vibrato and tremolo");
            } else if starts(&["eg0"]) {
                skipped.insert("extra envelopes");
            } else if starts(&["eq1", "eq2", "eq3"]) {
                skipped.insert("equalizers");
            } else if starts(&["cutoff2", "fil2"]) {
                skipped.insert("second filters");
            }
        }
    }

    fn region(&self, sample: Arc<Sample>, stored: Option<(usize, usize)>, skipped: &mut BTreeSet<&'static str>) -> Option<Region> {
        let length = sample.frames.len();
        let frame = |name: &str| self.whole(name).map(|v| v.max(0) as usize);
        let from = frame("offset").unwrap_or(0);
        // The last frame named is played too.
        let to = frame("end").filter(|e| *e > 0).map_or(length, |e| e.saturating_add(1).min(length));
        if from >= to {
            return None;
        }
        let mode = self.text("loop_mode").unwrap_or(if stored.is_some() { "loop_continuous" } else { "no_loop" });
        let stored = stored.unwrap_or((0, length));
        let repeat = (frame("loop_start").unwrap_or(stored.0), frame("loop_end").filter(|e| *e > 0).map_or(stored.1, |e| e.saturating_add(1)).min(length));
        let key = |name: &str, usual: i32| self.key(name).unwrap_or(usual);
        let (low, high) = (key("lokey", 0), key("hikey", 127));
        if high < 0 || low > 127 || low > high {
            return None;
        }
        let center = match self.text("pitch_keycenter") {
            // Files rarely say their pitch, so the key is the better guess.
            Some("sample") | None => key("key", 60),
            Some(_) => key("pitch_keycenter", 60),
        };
        let round = self.whole("seq_length").unwrap_or(1).clamp(1, 1000) as u32;
        let tune = ["tune", "global_tune", "master_tune", "group_tune", "pitch"].iter().map(|n| self.number(n, 0.0)).sum::<f32>();
        self.note_skipped(skipped);
        Some(Region {
            keys: (low.max(0) as u8, high.min(127) as u8),
            velocities: (self.velocity("lovel", 0), self.velocity("hivel", 127)),
            random: (self.plain("lorand").unwrap_or(0.0), self.plain("hirand").filter(|h| *h < 1.0).unwrap_or(2.0)),
            round: (round, (self.whole("seq_position").unwrap_or(1).clamp(1, 1000) as u32) - 1),
            gain: self.gain(),
            pan: (self.number("pan", 0.0) / 100.0).clamp(-1.0, 1.0),
            width: (self.number("width", 100.0) / 100.0).clamp(-1.0, 1.0),
            by_velocity: (self.number("amp_veltrack", 100.0) / 100.0).clamp(-1.0, 1.0),
            curve: self.curve(),
            fade_in: (self.velocity("xfin_lovel", 0), self.velocity("xfin_hivel", 0)),
            fade_out: (self.velocity("xfout_lovel", 127), self.velocity("xfout_hivel", 127)),
            center: center as f32,
            by_key: self.number("pitch_keytrack", 100.0).clamp(-1200.0, 1200.0),
            tune: (self.number("transpose", 0.0) * 100.0 + tune).clamp(-12700.0, 12700.0),
            delay: self.number("delay", 0.0).clamp(0.0, 100.0),
            from,
            to,
            looping: match mode {
                "loop_continuous" => Looping::Always,
                "loop_sustain" => Looping::WhileHeld,
                _ => Looping::Never,
            },
            repeat,
            one_shot: mode == "one_shot" || self.whole("count").is_some_and(|c| c > 0),
            envelope: self.envelope("ampeg_", Envelope { sustain: 1.0, release: 0.03, ..Envelope::default() }),
            envelope_by_velocity: self.envelope("ampeg_vel2", Envelope::default()),
            filter: self.filter(skipped),
            bend: self.sweep("pitcheg_"),
            vibrato: Default::default(),
            group: self.whole("group").unwrap_or(0),
            ended_by: self.whole("off_by").unwrap_or(0),
            cut: self.text("off_mode") != Some("normal"),
            sample,
        })
    }
}

/// A decoded file, and the loop stored in it.
type Recording = (Arc<Sample>, Option<(usize, usize)>);

/// Reads many files at once. Files that cannot be read are left out.
fn read_all(paths: &[PathBuf]) -> Result<HashMap<&PathBuf, Recording>, Error> {
    let (next, bytes) = (AtomicUsize::new(0), AtomicU64::new(0));
    let work = || {
        let mut done = vec![];
        while let Some(path) = paths.get(next.fetch_add(1, Relaxed)) {
            if bytes.load(Relaxed) > MOST_BYTES {
                break;
            }
            let Ok(sample) = read_audio(path) else { continue };
            bytes.fetch_add((sample.frames.len() * size_of::<Frame>()) as u64, Relaxed);
            done.push((path, (Arc::new(sample), wav_loop(path))));
        }
        done
    };
    let threads = std::thread::available_parallelism().map_or(2, usize::from).min(8);
    let read = std::thread::scope(|s| {
        let running: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        running.into_iter().filter_map(|t| t.join().ok()).flatten().collect()
    });
    if bytes.load(Relaxed) > MOST_BYTES {
        return Err(invalid("it needs more than 2 GB of memory"));
    }
    Ok(read)
}

/// Reads an instrument and all of its recordings.
pub fn read_instrument(path: &Path) -> Result<Instrument, Error> {
    let path = &crate::on_disk(path);
    if let Some((file, id)) = crate::soundfont::inside(path) {
        return crate::soundfont::read(&file, id.as_deref());
    }
    let mut p = Parser {
        folder: path.parent().unwrap_or(Path::new("")).into(),
        defines: vec![], text: 0, header: String::new(), levels: Default::default(), path: String::new(), shift: [0; 2],
        controllers: HashMap::new(), labels: BTreeMap::new(), regions: vec![], skipped: BTreeSet::new(),
    };
    p.read(path, 0)?;
    p.finish()?;
    let mut skipped = std::mem::take(&mut p.skipped);
    let all: Vec<Settings> = p.regions.iter().map(|opcodes| Settings { opcodes, controllers: &p.controllers }).collect();

    // Keys that choose a playing style: use the one it starts with, or the lowest.
    let first = all.iter().find_map(|s| s.key("sw_default")).or(all.iter().filter_map(|s| s.key("sw_last").or(s.key("sw_lolast"))).min());
    let mut wanted = vec![];
    for s in &all {
        let Some(sample) = s.text("sample") else { continue };
        let playing = first.is_none_or(|f| s.key("sw_last").is_none_or(|k| k == f) && s.key("sw_lolast").is_none_or(|k| k <= f) && s.key("sw_hilast").is_none_or(|k| f <= k));
        if !playing {
            skipped.insert("other playing styles");
        } else if matches!(s.text("trigger"), Some("release" | "release_key")) {
            skipped.insert("sounds of keys being let go");
        } else if s.text("trigger") == Some("legato") {
            skipped.insert("slides between notes");
        } else if sample.starts_with('*') {
            if sample != "*silence" {
                skipped.insert("built-in waves");
            }
        } else if s.allowed() && s.gain().abs() > 1e-5 && s.whole("end") != Some(-1) {
            wanted.push((s, sample));
        }
    }

    // Many regions share a file.
    let mut files: HashMap<&str, Option<PathBuf>> = HashMap::new();
    for (_, name) in &wanted {
        files.entry(name).or_insert_with(|| find(&p.folder, name));
    }
    let paths: Vec<PathBuf> = files.values().flatten().cloned().collect::<BTreeSet<_>>().into_iter().collect();
    let sounds = read_all(&paths)?;
    let mut regions = vec![];
    for (s, name) in &wanted {
        match files[name].as_ref().and_then(|f| sounds.get(f)) {
            Some((sample, stored)) => regions.extend(s.region(sample.clone(), *stored, &mut skipped)),
            None => drop(skipped.insert("recordings that are missing or damaged")),
        }
    }
    if regions.is_empty() {
        let why = if wanted.is_empty() { "it has nothing that Headnod can play" } else { "its recordings are missing or cannot be read" };
        return Err(invalid(why));
    }
    Ok(Instrument::new(regions, p.labels, skipped.into_iter().map(Into::into).collect()))
}
