//! Which plugins are on this computer.
use crate::{Description, scan};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// What was found, which can be kept between runs so that only new files have to be looked into.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalogue {
    pub files: Vec<Scanned>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scanned {
    pub path: PathBuf,
    changed: u64,
    size: u64,
    pub found: Vec<Description>,
    /// Why nothing could be found out.
    pub problem: Option<String>,
}

impl Catalogue {
    /// Looks through some folders. Files that have not changed keep what is known about them, except
    /// that `again` gives those with a problem another chance. `program` is as for `scan`.
    pub fn update(&self, program: &Path, folders: &[PathBuf], again: bool) -> Self {
        let files = files(folders).into_iter().filter_map(|path| {
            let data = path.metadata().ok()?;
            let changed = data.modified().ok()?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let size = data.len();
            let known = self.files.iter().find(|f| (&f.path, f.changed, f.size) == (&path, changed, size) && !(again && f.problem.is_some()));
            Some(known.cloned().unwrap_or_else(|| {
                let (found, problem) = match scan(program, &path) {
                    Ok(found) => (found, None),
                    Err(e) => (vec![], Some(e.to_string())),
                };
                Scanned { path, changed, size, found, problem }
            }))
        }).collect();
        Self { files }
    }

    /// Every plugin with its file. If several files have the same one, only the first counts.
    pub fn plugins(&self) -> impl Iterator<Item = (&Path, &Description)> {
        let all = || self.files.iter().flat_map(|f| f.found.iter().map(move |d| (f.path.as_path(), d)));
        all().enumerate().filter(move |(i, (_, d))| !all().take(*i).any(|(_, o)| o.id == d.id)).map(|(_, p)| p)
    }

    pub fn file(&self, id: &str) -> Option<&Path> {
        self.plugins().find(|(_, d)| d.id == id).map(|(f, _)| f)
    }
}

/// The folders that hold plugins.
pub fn folders() -> Vec<PathBuf> {
    let own = std::env::var_os("CLAP_PATH");
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".clap"));
    let usual = ["/usr/lib/clap", "/usr/lib64/clap", "/usr/local/lib/clap", "/usr/local/lib64/clap"];
    own.iter().flat_map(std::env::split_paths).chain(home).chain(usual.map(Into::into)).collect()
}

/// Every plugin file in some folders and the folders inside them.
fn files(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = std::collections::BTreeSet::new();
    let mut todo: Vec<_> = folders.iter().map(|f| (f.clone(), 0)).collect();
    while let Some((folder, depth)) = todo.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() && depth < 5 {
                todo.push((path, depth + 1));
            } else if path.is_file() && path.extension().is_some_and(|e| e == "clap") {
                // The same file may be reached in several ways.
                out.insert(path.canonicalize().unwrap_or(path));
            }
        }
    }
    out.into_iter().collect()
}
