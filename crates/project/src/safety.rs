//! Copies that protect work: unsaved changes kept for after a crash, and earlier saved versions.
use crate::{Bank, Error, parse, read_samples, write_atomic, write_samples};
use model::Project;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const UNSAVED: &str = "unsaved.json";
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
                Ok((project, time, path)) => found.push(Unsaved { dir, _lock: lock, time, path, project }),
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
        Ok((Self { dir, _lock: lock, kept: None }, found))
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
