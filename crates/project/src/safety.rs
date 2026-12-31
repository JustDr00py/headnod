//! Copies that protect work: unsaved changes kept for after a crash, and earlier saved versions.
use crate::{Bank, Error, parse, read_samples, write_atomic, write_samples};
use dsp::Frame;
use model::{Id, Project};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const UNSAVED: &str = "unsaved.json";
/// The recording in progress: where it belongs, and its sound as little-endian f32 stereo.
const RECORDING: &str = "recording.json";
const SOUND: &str = "recording.raw";
/// Unnamed versions that are always kept. Older ones are thinned to the last of each day.
const RECENT: usize = 30;
const DAY: u64 = 86_400_000;

/// A project as it was at one moment.
#[derive(Serialize)]
struct Copy<'a> {
    time: u64,
    name: Option<&'a str>,
    path: Option<&'a Path>,
    project: &'a Project,
}

#[derive(Deserialize)]
struct Stored {
    time: u64,
    name: Option<String>,
    path: Option<PathBuf>,
    project: serde_json::Value,
}

/// What is needed to put an unfinished recording where it belongs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recording {
    pub rate: u32,
    /// Frames of its sound to leave out at the start, or to add as silence if less than zero.
    pub skip: i64,
    /// Tick of the song where it starts.
    pub start: u32,
    /// Length of the loop it was made over, in ticks and seconds.
    pub pass: Option<(u32, f64)>,
    /// The clip that it replaces a part of, and from which tick to which.
    #[serde(default)]
    pub punch: Option<(Id, u32, u32)>,
}

/// Milliseconds since 1970.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn write(path: &Path, copy: &Copy) -> Result<(), Error> {
    let json = serde_json::to_vec(copy)?;
    write_atomic(path, |f| Ok(f.write_all(&json)?))
}

fn read(path: &Path) -> Result<Stored, Error> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

/// This run's folder for unsaved changes. The system drops the lock if the app dies, which is how
/// the next run tells abandoned work from another open window.
pub struct Recovery {
    dir: PathBuf,
    _lock: File,
    kept: Option<(Project, Option<PathBuf>)>,
    /// The number of the recording being stored, and how many of its frames are.
    recorded: Option<(u64, usize)>,
}

/// Unsaved work left by a run that did not end properly.
pub struct Unsaved {
    dir: PathBuf,
    /// Held so that a second window does not offer the same work.
    _lock: File,
    pub time: u64,
    /// The project folder it belongs to, if it was ever saved.
    pub path: Option<PathBuf>,
    pub project: Project,
    /// The recording that was in progress.
    pub recording: Option<Recording>,
}

fn lock(dir: &Path) -> Result<Option<File>, Error> {
    let file = File::create(dir.join("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

impl Recovery {
    /// Makes a folder for this run inside `root`, and finds work left by earlier ones, newest first.
    pub fn start(root: &Path) -> Result<(Self, Vec<Unsaved>), Error> {
        fs::create_dir_all(root)?;
        // Held until this returns, so that two windows starting together take turns.
        let turn = File::create(root.join("lock"))?;
        turn.lock()?;
        let mut found = vec![];
        for entry in fs::read_dir(root)?.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(lock) = lock(&dir)? else { continue };
            if !dir.join(UNSAVED).exists() {
                fs::remove_dir_all(&dir)?;
                continue;
            }
            // Work that cannot be read stays where it is: a newer version of the app may manage.
            match read(&dir.join(UNSAVED)).and_then(|s| Ok((parse(s.project)?, s.time, s.path))) {
                Ok((project, time, path)) => {
                    let recording = fs::read(dir.join(RECORDING)).ok().and_then(|r| serde_json::from_slice(&r).ok());
                    found.push(Unsaved { dir, _lock: lock, time, path, project, recording });
                }
                Err(e) => eprintln!("could not read the unsaved work in {}: {e}", dir.display()),
            }
        }
        found.sort_by_key(|u| std::cmp::Reverse(u.time));
        let mut id = now();
        while root.join(id.to_string()).exists() {
            id += 1;
        }
        let dir = root.join(id.to_string());
        fs::create_dir(&dir)?;
        let lock = lock(&dir)?.ok_or_else(|| std::io::Error::other("the recovery folder is in use"))?;
        Ok((Self { dir, _lock: lock, kept: None, recorded: None }, found))
    }

    /// Stores unsaved work, unless this is what was stored last time.
    pub fn keep(&mut self, project: &Project, path: Option<&Path>, bank: &Bank) -> Result<(), Error> {
        if self.kept.as_ref().is_some_and(|(p, at)| p == project && at.as_deref() == path) {
            return Ok(());
        }
        // Audio first, so the stored project never refers to a file that is not there yet.
        write_samples(&self.dir, project, bank)?;
        write(&self.dir.join(UNSAVED), &Copy { time: now(), name: None, path, project })?;
        self.kept = Some((project.clone(), path.map(Into::into)));
        Ok(())
    }

    /// Call when there are no unsaved changes, so old ones are not offered later.
    pub fn clear(&mut self) -> Result<(), Error> {
        if self.kept.is_some() {
            fs::remove_file(self.dir.join(UNSAVED))?;
            self.kept = None;
        }
        Ok(())
    }

    /// How many frames of a recording are stored.
    pub fn recorded(&self, id: u64) -> usize {
        self.recorded.filter(|r| r.0 == id).map_or(0, |r| r.1)
    }

    /// Adds to the stored copy of a recording in progress, after the frames that [`Self::recorded`]
    /// counts. The project it belongs to must have been kept first.
    pub fn keep_recording(&mut self, id: u64, recording: &Recording, frames: &[Frame]) -> Result<(), Error> {
        let done = self.recorded(id);
        if done == 0 {
            // Never leave the details of one recording beside the sound of another.
            self.end_recording()?;
        }
        let mut file = OpenOptions::new().create(true).write(true).truncate(false).open(self.dir.join(SOUND))?;
        self.recorded = Some((id, done));
        // An earlier attempt may have stopped halfway.
        let at = (done * size_of::<Frame>()) as u64;
        file.set_len(at)?;
        file.seek(SeekFrom::Start(at))?;
        file.write_all(&frames.as_flattened().iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>())?;
        file.sync_data()?;
        let json = serde_json::to_vec(recording)?;
        write_atomic(&self.dir.join(RECORDING), |f| Ok(f.write_all(&json)?))?;
        self.recorded = Some((id, done + frames.len()));
        Ok(())
    }

    /// Call when no recording is in progress, after keeping the project that the last one is now in.
    pub fn end_recording(&mut self) -> Result<(), Error> {
        if self.recorded.is_some() {
            for name in [RECORDING, SOUND] {
                match fs::remove_file(self.dir.join(name)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
            self.recorded = None;
        }
        Ok(())
    }

    /// Call when the app closes normally.
    pub fn finish(self) -> Result<(), Error> {
        Ok(fs::remove_dir_all(&self.dir)?)
    }
}

impl Unsaved {
    /// Adds the work's audio to `bank`.
    pub fn load(&self, bank: &mut Bank) -> Result<(), Error> {
        read_samples(&self.dir, &self.project, bank).map(drop)
    }
    /// The sound of the recording that was in progress.
    pub fn sound(&self) -> Result<Vec<Frame>, Error> {
        let bytes = fs::read(self.dir.join(SOUND))?;
        let value = |b: &[u8; 4]| Some(f32::from_le_bytes(*b)).filter(|x| x.is_finite()).unwrap_or(0.0);
        Ok(bytes.as_chunks::<8>().0.iter().map(|f| [value(&[f[0], f[1], f[2], f[3]]), value(&[f[4], f[5], f[6], f[7]])]).collect())
    }
    /// Roughly how long that recording is.
    pub fn recorded_seconds(&self) -> Option<f64> {
        let r = self.recording.as_ref()?;
        let frames = fs::metadata(self.dir.join(SOUND)).ok()?.len() as i64 / size_of::<Frame>() as i64 - r.skip;
        (frames > 0 && r.rate > 0).then(|| frames as f64 / r.rate as f64)
    }
    /// Deletes the work for good.
    pub fn delete(self) -> Result<(), Error> {
        Ok(fs::remove_dir_all(&self.dir)?)
    }
}

/// An earlier state of a saved project.
#[derive(Serialize)]
pub struct Version {
    pub id: String,
    pub time: u64,
    pub name: Option<String>,
    pub project: Project,
}

/// The versions of the project in `dir`, newest first. Unreadable ones are left out.
pub fn versions(dir: &Path) -> Result<Vec<Version>, Error> {
    let entries = match fs::read_dir(dir.join("versions")) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut found = vec![];
    for path in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
        let version = read(&path).and_then(|s| Ok((parse(s.project)?, s.time, s.name)));
        if let (Ok((project, time, name)), Some(id)) = (version, path.file_stem()) {
            found.push(Version { id: id.to_string_lossy().into_owned(), time, name, project });
        }
    }
    found.sort_by(|a, b| (b.time, &b.id).cmp(&(a.time, &a.id)));
    Ok(found)
}

/// Adds the project, just saved in `dir`, to its versions. Without a name, nothing is added if
/// nothing changed, and old unnamed versions are thinned out.
pub fn add_version(dir: &Path, project: &Project, name: Option<&str>) -> Result<(), Error> {
    add_version_at(dir, project, name, now())
}

fn add_version_at(dir: &Path, project: &Project, name: Option<&str>, time: u64) -> Result<(), Error> {
    let folder = dir.join("versions");
    fs::create_dir_all(&folder)?;
    let old = versions(dir)?;
    if name.is_none() && old.first().is_some_and(|v| v.project == *project) {
        return Ok(());
    }
    let mut id = time;
    while folder.join(format!("{id}.json")).exists() {
        id += 1;
    }
    write(&folder.join(format!("{id}.json")), &Copy { time, name, path: None, project })?;
    let mut day = None;
    for (i, v) in old.iter().filter(|v| v.name.is_none()).enumerate() {
        let last_of_day = day.replace(v.time / DAY) != Some(v.time / DAY);
        if i + 1 >= RECENT && !last_of_day {
            fs::remove_file(folder.join(format!("{}.json", v.id)))?;
        }
    }
    Ok(())
}

/// Reads one version and adds its audio to `bank`.
pub fn load_version(dir: &Path, id: &str, bank: &mut Bank) -> Result<Project, Error> {
    // The id becomes a file name, so it must not point anywhere else.
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::BadReference);
    }
    let project = parse(read(&dir.join("versions").join(format!("{id}.json")))?.project)?;
    read_samples(dir, &project, bank)?;
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(tempo: f64) -> Project {
        Project { tempo, ..Default::default() }
    }

    #[test]
    fn old_versions_are_thinned_but_named_ones_stay() {
        let dir = tempfile::tempdir().unwrap();
        // Ten a day for ten days, the very first with a name.
        for i in 0..100u64 {
            let name = (i == 0).then_some("First idea");
            add_version_at(dir.path(), &at(60.0 + i as f64), name, i / 10 * DAY + i % 10).unwrap();
        }
        let kept: Vec<u64> = versions(dir.path()).unwrap().iter().map(|v| v.project.tempo as u64 - 60).collect();
        let recent = (70..100).rev();
        let last_of_each_day = (0..7).rev().map(|d| d * 10 + 9);
        assert_eq!(kept, recent.chain(last_of_each_day).chain([0]).collect::<Vec<_>>());
    }

    #[test]
    fn versions_made_at_the_same_moment_are_all_kept() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3 {
            add_version_at(dir.path(), &at(90.0 + i as f64), None, 5).unwrap();
        }
        assert_eq!(versions(dir.path()).unwrap().len(), 3);
    }
}
