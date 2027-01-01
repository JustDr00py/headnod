//! Projects on disk: a folder holding `project.json`, `samples/<sha256>.wav`, and what plugins saved in
//! `plugins/<sha256>.state`.
mod audio;
mod demo;
mod encode;
mod safety;
mod sfz;
mod soundfont;

pub use audio::{FORMATS, read_audio};
pub use sfz::read_instrument;
pub use soundfont::{Program, programs};
pub use demo::{BUILT_IN, built_in, demo, starter};
pub use encode::{Tags, export_flac, export_mp3};
pub use safety::{Recording, Recovery, Unsaved, Version, add_version, load_version, versions};

use dsp::instrument::Instrument;
use dsp::{Sample, Sounds};
use model::{FORMAT_VERSION, Project, SampleRef};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("could not access the project files: {0}")]
    Io(#[from] std::io::Error),
    #[error("project.json is not valid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("could not read audio: {0}")]
    Audio(#[from] hound::Error),
    #[error("could not read the sound: {0}")]
    Decode(String),
    #[error("could not load the instrument: {0}")]
    Instrument(String),
    #[error("this file could not be made ({0})")]
    Encode(String),
    #[error("this project was made by a newer version (format {0})")]
    TooNew(u32),
    #[error("project.json contains an invalid sample reference")]
    BadReference,
}

/// How a project refers to instruments from the Sound Library, wherever that is on this computer.
pub const LIBRARY: &str = "library:";
static LIBRARY_FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Says where the Sound Library is. Only the first call counts.
pub fn set_library(folder: PathBuf) {
    let _ = LIBRARY_FOLDER.set(folder);
}

/// Where an instrument's file is, for example for `library:/flute/Ixox Flute.sfz`.
pub fn on_disk(path: &Path) -> PathBuf {
    match (path.to_str().and_then(|p| p.strip_prefix(LIBRARY)), LIBRARY_FOLDER.get()) {
        (Some(inside), Some(folder)) => folder.join(inside.trim_start_matches('/')),
        _ => path.into(),
    }
}

/// The path under which a file's instrument is kept, or `None` if it is a plain sound. For a whole
/// SoundFont that is its first instrument.
pub fn instrument_path(path: &Path) -> Result<Option<PathBuf>, Error> {
    match soundfont::inside(path) {
        Some((_, Some(_))) => Ok(Some(path.into())),
        Some((file, None)) => {
            let first = programs(&file)?.into_iter().next().ok_or_else(|| Error::Instrument("the SoundFont is empty".into()))?;
            Ok(Some(file.join(first.id)))
        }
        None => Ok((audio::ending(path) == "sfz").then(|| path.into())),
    }
}

/// The SoundFont that an instrument's path leads into.
pub fn soundfont(path: &Path) -> Option<PathBuf> {
    soundfont::inside(path).map(|(file, _)| file)
}

/// Decoded audio by content hash. Nothing that may be playing is removed while the app runs, so the audio thread
/// never holds the last reference to a sample.
#[derive(Default, Clone)]
pub struct Bank(HashMap<String, Arc<Sample>>, HashMap<String, Arc<Instrument>>, HashMap<String, Arc<[u8]>>);

impl Sounds for &Bank {
    fn sample(&self, hash: &str) -> Option<Arc<Sample>> {
        self.get(hash)
    }
    fn instrument(&self, path: &str) -> Option<Arc<Instrument>> {
        self.1.get(path).cloned()
    }
    fn state(&self, hash: &str) -> Option<Arc<[u8]>> {
        self.2.get(hash).cloned()
    }
}

impl Bank {
    pub fn add(&mut self, name: &str, sample: Sample) -> SampleRef {
        let hash = hash(&sample);
        self.0.entry(hash.clone()).or_insert_with(|| Arc::new(sample));
        SampleRef { hash, name: name.into(), made: None }
    }
    /// Keeps what a plugin saved, and returns its hash.
    pub fn add_state(&mut self, state: Arc<[u8]>) -> String {
        let hash = hex(Sha256::digest(&state));
        self.2.entry(hash.clone()).or_insert(state);
        hash
    }
    pub fn has_state(&self, hash: &str) -> bool {
        self.2.contains_key(hash)
    }
    /// Keeps the one it has, because the audio thread may be playing it.
    pub fn add_instrument(&mut self, path: &str, instrument: Instrument) {
        self.1.entry(path.into()).or_insert_with(|| Arc::new(instrument));
    }
    pub fn instrument(&self, path: &str) -> Option<Arc<Instrument>> {
        self.1.get(path).cloned()
    }
    /// Forgets an instrument, unless something still holds it, such as the audio thread. True if it
    /// is gone.
    pub fn forget_instrument(&mut self, path: &str) -> bool {
        if self.1.get(path).is_some_and(|i| Arc::strong_count(i) == 1) {
            self.1.remove(path);
        }
        !self.1.contains_key(path)
    }
    pub fn get(&self, hash: &str) -> Option<Arc<Sample>> {
        self.0.get(hash).cloned()
    }
}

fn hash(s: &Sample) -> String {
    let mut h = Sha256::new();
    h.update(s.rate.to_le_bytes());
    for x in s.frames.as_flattened() {
        h.update(x.to_le_bytes());
    }
    hex(h.finalize())
}

fn hex(hash: impl AsRef<[u8]>) -> String {
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// Hashes become file names, so a crafted project must not point outside its folder.
fn check_hash(hash: &str) -> Result<(), Error> {
    if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) { Ok(()) } else { Err(Error::BadReference) }
}

/// Writes a file so that a crash leaves either the old version or the new one, never half of one.
fn write_atomic(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> Result<(), Error>) -> Result<(), Error> {
    let temp = path.with_extension("tmp");
    let mut file = BufWriter::new(File::create(&temp)?);
    write(&mut file)?;
    file.flush()?;
    file.get_ref().sync_all()?;
    fs::rename(&temp, path)?;
    // A name on its own is in this folder, which an empty path does not say.
    if let Some(dir) = path.parent() {
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

pub fn write_wav(path: &Path, sample: &Sample) -> Result<(), Error> {
    let spec = hound::WavSpec {
        channels: 2, sample_rate: sample.rate, bits_per_sample: 32, sample_format: hound::SampleFormat::Float,
    };
    let mut bytes = std::io::Cursor::new(vec![]);
    let mut wav = hound::WavWriter::new(&mut bytes, spec)?;
    for x in sample.frames.as_flattened() {
        wav.write_sample(*x)?;
    }
    wav.finalize()?;
    write_atomic(path, |f| Ok(f.write_all(bytes.get_ref())?))
}

fn to_24_bit(x: f32) -> i32 {
    (x.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32
}

/// Writes a 24-bit WAV, which every music program can read. Levels past full scale are cut off.
pub fn export_wav(path: &Path, sample: &Sample) -> Result<(), Error> {
    let spec = hound::WavSpec {
        channels: 2, sample_rate: sample.rate, bits_per_sample: 24, sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = std::io::Cursor::new(vec![]);
    let mut wav = hound::WavWriter::new(&mut bytes, spec)?;
    for x in sample.frames.as_flattened() {
        wav.write_sample(to_24_bit(*x))?;
    }
    wav.finalize()?;
    write_atomic(path, |f| Ok(f.write_all(bytes.get_ref())?))
}

/// Reads a WAV file. Mono plays on both sides; channels past the second are dropped.
pub fn read_wav(path: &Path) -> Result<Sample, Error> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => wav.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            wav.samples::<i32>().map(|s| s.map(|x| x as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    // A damaged file must not send NaN or infinity to the speakers.
    let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
    let frames = samples
        .chunks_exact(spec.channels as usize)
        .map(|c| [clean(c[0]), clean(c[c.len().min(2) - 1])])
        .collect();
    Ok(Sample { rate: spec.sample_rate, frames })
}

/// Writes the audio that `dir` does not have yet. Audio that was already missing when the project
/// was opened is skipped, so one lost file does not stop the rest from being saved.
fn write_samples(dir: &Path, project: &Project, bank: &Bank) -> Result<(), Error> {
    let samples = dir.join("samples");
    fs::create_dir_all(&samples)?;
    for hash in project.channels.iter().flat_map(|c| c.samples()).flat_map(|(r, _)| r.files()) {
        let path = samples.join(format!("{hash}.wav"));
        if let Some(sample) = bank.get(hash).filter(|_| !path.exists()) {
            write_wav(&path, &sample)?;
        }
    }
    let states = dir.join("plugins");
    for (hash, state) in project.plugins().filter_map(|(_, p)| Some((p.state.as_ref()?, bank.2.get(p.state.as_ref()?)?))) {
        fs::create_dir_all(&states)?;
        let path = states.join(format!("{hash}.state"));
        if !path.exists() {
            write_atomic(&path, |f| Ok(f.write_all(state)?))?;
        }
    }
    Ok(())
}

/// Adds a project's audio to `bank`, and returns the names of samples that could not be read.
fn read_samples(dir: &Path, project: &Project, bank: &mut Bank) -> Result<Vec<String>, Error> {
    let mut missing = vec![];
    for r in project.channels.iter().flat_map(|c| c.samples()).map(|(r, _)| r) {
        for hash in r.files() {
            check_hash(hash)?;
            if bank.get(hash).is_none() {
                match read_wav(&dir.join("samples").join(format!("{hash}.wav"))) {
                    Ok(s) => drop(bank.0.insert(hash.clone(), Arc::new(s))),
                    Err(_) if *hash == r.hash => missing.push(r.name.clone()),
                    // It still plays. Only changing it again is not possible.
                    Err(_) => {}
                }
            }
        }
    }
    for i in project.channels.iter().filter_map(|c| c.instrument.as_ref()) {
        if bank.instrument(&i.path).is_none() {
            match read_instrument(Path::new(&i.path)) {
                Ok(loaded) => bank.add_instrument(&i.path, loaded),
                Err(_) => missing.push(i.name.clone()),
            }
        }
    }
    for (_, p) in project.plugins() {
        let Some(hash) = &p.state else { continue };
        check_hash(hash)?;
        if !bank.has_state(hash) {
            // A damaged one could do anything to the plugin.
            match fs::read(dir.join("plugins").join(format!("{hash}.state"))) {
                Ok(s) if hex(Sha256::digest(&s)) == *hash => drop(bank.add_state(s.into())),
                _ => missing.push(format!("settings of {}", p.name)),
            }
        }
    }
    Ok(missing)
}

fn parse(json: serde_json::Value) -> Result<Project, Error> {
    let version = json["format_version"].as_u64().unwrap_or(0) as u32;
    if version > FORMAT_VERSION {
        return Err(Error::TooNew(version));
    }
    let mut project: Project = serde_json::from_value(json)?;
    project.upgrade();
    Ok(project)
}

pub fn save(dir: &Path, project: &Project, bank: &Bank) -> Result<(), Error> {
    write_samples(dir, project, bank)?;
    let json = serde_json::to_vec_pretty(project)?;
    write_atomic(&dir.join("project.json"), |f| Ok(f.write_all(&json)?))
}

/// Loads a project and adds its audio to `bank`. Also returns the names of samples that could not
/// be read, so one missing file does not block the whole project.
pub fn load(dir: &Path, bank: &mut Bank) -> Result<(Project, Vec<String>), Error> {
    let project = parse(serde_json::from_slice(&fs::read(dir.join("project.json"))?)?)?;
    let missing = read_samples(dir, &project, bank)?;
    Ok((project, missing))
}
