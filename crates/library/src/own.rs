//! Sounds that the user adds to the library: from a file, a folder or the web.
//!
//! Nothing is known about these beforehand, so only sounds are kept, and nothing ends up outside the
//! folder made for them.
use crate::{Error, Library, Progress, fetch, folder_error, wanted};
use flate2::read::GzDecoder;
use serde::Serialize;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

/// The folder in the library that holds them, which no pack may be called.
pub const OWN: &str = "own";
/// More than this is a mistake, or an archive made to fill the disk.
const MOST: u64 = 20 << 30;
const MOST_FILES: usize = 100_000;
/// Folders within folders.
const DEEPEST: usize = 24;

#[derive(Serialize, Debug, PartialEq)]
pub struct Own {
    /// Also the name of its folder.
    pub name: String,
    pub size: u64,
    /// How many SFZ files and SoundFonts, and how many plain sounds.
    pub instruments: usize,
    pub sounds: usize,
}

fn ending(name: &str) -> String {
    Path::new(name).extension().map_or(String::new(), |e| e.to_string_lossy().to_ascii_lowercase())
}

fn instrument(name: &str) -> bool {
    matches!(ending(name).as_str(), "sfz" | "sf2" | "sf3")
}

fn sound(name: &str) -> bool {
    matches!(ending(name).as_str(), "wav" | "flac" | "ogg" | "mp3" | "aif" | "aiff" | "aifc")
}

fn keep(name: &str) -> bool {
    // The last two are parts that some SFZ files include.
    wanted(name) || instrument(name) || sound(name) || matches!(ending(name).as_str(), "sfzh" | "inc")
}

/// A name that works as a folder everywhere.
fn clean(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|%".contains(c) { ' ' } else { c }).collect();
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(['.', ' ']).chars().take(60).collect();
    if name.is_empty() { "Sounds".into() } else { name }
}

/// Where a link really leads: for a project on GitHub, to everything in it. Also says what to call it.
fn follow(link: &str) -> Result<(String, String), Error> {
    let link = link.trim();
    let rest = link.strip_prefix("https://").or_else(|| (!link.contains("://")).then_some(link)).ok_or(Error::Link)?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let path = rest.split('?').next().unwrap_or(rest);
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let host = parts.next().filter(|h| h.contains('.') && !h.contains(['@', ' '])).ok_or(Error::Link)?;
    let parts: Vec<_> = parts.collect();
    if matches!(host, "github.com" | "www.github.com")
        && let [owner, repository, more @ ..] = &parts[..]
    {
        let repository = repository.trim_end_matches(".git");
        match more {
            [] => return Ok((format!("https://codeload.github.com/{owner}/{repository}/tar.gz/HEAD"), repository.into())),
            ["tree", branch] => return Ok((format!("https://codeload.github.com/{owner}/{repository}/tar.gz/{branch}"), repository.into())),
            // The page about a file, instead of the file.
            ["blob", file @ ..] if file.len() > 1 => {
                return Ok((format!("https://github.com/{owner}/{repository}/raw/{}", file.join("/")), title(file[file.len() - 1])));
            }
            _ => {}
        }
    }
    Ok((format!("https://{rest}"), title(parts.last().unwrap_or(&host))))
}

/// The name of a file without its ending.
fn title(file: &str) -> String {
    let file = file.replace("%20", " ");
    let lower = file.to_ascii_lowercase();
    let end = [".tar.gz", ".tgz", ".zip", ".sf2", ".sf3", ".sfz"].iter().find(|e| lower.ends_with(**e)).map_or(0, |e| e.len());
    file[..file.len() - end].into()
}

/// Puts files into a new folder, counting them.
struct Into<'a> {
    folder: &'a Path,
    progress: &'a Progress,
    size: u64,
    files: usize,
}

impl Into<'_> {
    /// `source` is what a failure to read means.
    fn put(&mut self, name: &Path, mut from: impl Read, source: impl Fn(io::Error) -> Error) -> Result<(), Error> {
        let parts: Option<Vec<_>> = name.components().filter(|c| *c != Component::CurDir).map(|c| match c {
            Component::Normal(p) => p.to_str(),
            _ => None,
        }).collect();
        let parts = parts.filter(|p| !p.is_empty() && p.len() <= DEEPEST).ok_or(Error::Unusable)?;
        // Hidden files, and what macOS adds to archives.
        if parts.iter().any(|p| p.starts_with('.') || *p == "__MACOSX") || !keep(parts[parts.len() - 1]) {
            return Ok(());
        }
        self.files += 1;
        if self.files > MOST_FILES {
            return Err(Error::TooBig);
        }
        let to = self.folder.join(parts.join("/"));
        fs::create_dir_all(to.parent().unwrap_or(self.folder)).map_err(folder_error)?;
        // An archive may hold a file twice. The first one stays.
        let mut to = match File::create_new(to) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(()),
            to => to.map_err(folder_error)?,
        };
        let mut buffer = vec![0; 1 << 16];
        loop {
            if self.progress.cancelled.load(Relaxed) {
                return Err(Error::Cancelled);
            }
            let n = match from.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(source(e)),
            };
            self.size += n as u64;
            if self.size > MOST {
                return Err(Error::TooBig);
            }
            to.write_all(&buffer[..n]).map_err(folder_error)?;
        }
    }

    /// Copies a folder. Links are left out, because they may lead anywhere.
    fn copy(&mut self, from: &Path, inside: &Path) -> Result<(), Error> {
        if inside.components().count() > DEEPEST {
            return Err(Error::Unusable);
        }
        for entry in fs::read_dir(from).map_err(Error::Read)? {
            let entry = entry.map_err(Error::Read)?;
            let (kind, name) = (entry.file_type().map_err(Error::Read)?, inside.join(entry.file_name()));
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            } else if kind.is_dir() {
                self.copy(&entry.path(), &name)?;
            } else if kind.is_file() && keep(&entry.file_name().to_string_lossy()) {
                self.put(&name, File::open(entry.path()).map_err(Error::Read)?, Error::Read)?;
            }
        }
        Ok(())
    }

    /// Unpacks or copies a file, by what is in it and not by its name.
    fn file(&mut self, path: &Path, name: &str) -> Result<(), Error> {
        let mut file = File::open(path).map_err(Error::Read)?;
        let mut start = vec![];
        Read::by_ref(&mut file).take(12).read_to_end(&mut start).map_err(Error::Read)?;
        file.rewind().map_err(Error::Read)?;
        let bad = |_| Error::Unusable;
        if start.starts_with(b"PK") {
            let mut zip = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|_| Error::Unusable)?;
            for i in 0..zip.len() {
                let entry = match zip.by_index(i) {
                    Err(zip::result::ZipError::UnsupportedArchive(_)) => return Err(Error::Locked),
                    entry => entry.map_err(|_| Error::Unusable)?,
                };
                if entry.is_file() {
                    let name = entry.enclosed_name().ok_or(Error::Unusable)?;
                    self.put(&name, entry, bad)?;
                }
            }
            Ok(())
        } else if start.starts_with(&[0x1f, 0x8b]) {
            let mut tar = tar::Archive::new(GzDecoder::new(file));
            for entry in tar.entries().map_err(bad)? {
                let entry = entry.map_err(bad)?;
                if entry.header().entry_type().is_file() {
                    let name = entry.path().map_err(bad)?.into_owned();
                    self.put(&name, entry, bad)?;
                }
            }
            Ok(())
        } else if start.starts_with(b"RIFF") && start.ends_with(b"sfbk") {
            self.put(Path::new(&format!("{}.sf2", clean(name))), file, Error::Read)
        } else {
            Err(Error::Unusable)
        }
    }
}

/// Counts what a folder holds.
fn look(folder: &Path, own: &mut Own, depth: usize) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        match entry.metadata() {
            Ok(m) if m.is_dir() && depth < DEEPEST => look(&entry.path(), own, depth + 1),
            Ok(m) if m.is_file() => {
                own.size += m.len();
                own.instruments += instrument(&name) as usize;
                own.sounds += sound(&name) as usize;
            }
            _ => {}
        }
    }
}

impl Library {
    fn own_folder(&self) -> PathBuf {
        self.root.join(OWN)
    }

    /// Everything the user added, by name.
    pub fn own(&self) -> Vec<Own> {
        let mut all: Vec<Own> = fs::read_dir(self.own_folder()).into_iter().flatten().flatten().filter_map(|e| {
            let name = e.file_name().into_string().ok().filter(|n| !n.starts_with('.') && e.path().is_dir())?;
            let mut own = Own { name, size: 0, instruments: 0, sounds: 0 };
            look(&e.path(), &mut own, 0);
            Some(own)
        }).collect();
        all.sort_by_key(|o| o.name.to_lowercase());
        all
    }

    /// Adds an archive, a SoundFont or a folder, or the folder of an SFZ file. Returns its name.
    pub fn add(&self, path: &Path, progress: &Progress) -> Result<String, Error> {
        let sfz = path.is_file() && ending(&path.to_string_lossy()) == "sfz";
        let path = if sfz { path.parent().unwrap_or(path) } else { path };
        // It would copy itself into itself.
        if let (Ok(from), Ok(root)) = (path.canonicalize(), self.root.canonicalize()) && (root.starts_with(&from) || from.starts_with(&root)) {
            return Err(Error::Inside);
        }
        let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let name = if path.is_dir() { name } else { title(&name) };
        self.make(&name, progress, |into, _| if path.is_dir() { into.copy(path, Path::new("")) } else { into.file(path, &name) })
    }

    /// Downloads and adds what a link leads to. Returns its name.
    pub fn add_link(&self, link: &str, progress: &Arc<Progress>) -> Result<String, Error> {
        let (url, name) = follow(link)?;
        self.make(&name, progress, |into, temporary| {
            let mut from = fetch(url, progress.clone());
            let mut file = File::create_new(temporary).map_err(folder_error)?;
            let mut buffer = vec![0; 1 << 16];
            let mut total = 0;
            loop {
                let n = from.read(&mut buffer).map_err(|e| Error::Network(e.to_string()))?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                if total > MOST {
                    return Err(Error::TooBig);
                }
                file.write_all(&buffer[..n]).map_err(folder_error)?;
            }
            drop(file);
            into.file(temporary, &name)
        })
    }

    /// Fills a hidden folder, which gets its name once it is complete.
    fn make(&self, name: &str, progress: &Progress, fill: impl FnOnce(&mut Into, &Path) -> Result<(), Error>) -> Result<String, Error> {
        let _lock = self.lock(OWN)?;
        let part = self.part(OWN);
        let _ = fs::remove_dir_all(&part);
        let folder = part.join("sounds");
        fs::create_dir_all(&folder).and_then(|()| fs::create_dir_all(self.own_folder())).map_err(folder_error)?;
        let result = fill(&mut Into { folder: &folder, progress, size: 0, files: 0 }, &part.join("download")).and_then(|()| {
            let mut found = Own { name: String::new(), size: 0, instruments: 0, sounds: 0 };
            look(&folder, &mut found, 0);
            if found.instruments + found.sounds == 0 {
                return Err(Error::Nothing);
            }
            // Many archives hold a single folder with everything in it.
            let mut top = folder.clone();
            loop {
                let mut inside = fs::read_dir(&top).map_err(folder_error)?.flatten();
                match (inside.next(), inside.next()) {
                    (Some(only), None) if only.path().is_dir() => top = only.path(),
                    _ => break,
                }
            }
            let name = clean(name);
            let free = (1..).map(|i| if i == 1 { name.clone() } else { format!("{name} {i}") }).find(|n| !self.own_folder().join(n).exists());
            let name = free.unwrap_or(name);
            fs::rename(top, self.own_folder().join(&name)).map_err(folder_error)?;
            Ok(name)
        });
        let _ = fs::remove_dir_all(&part);
        if progress.cancelled.load(Relaxed) && result.is_err() { Err(Error::Cancelled) } else { result }
    }

    pub fn remove_own(&self, name: &str) -> Result<(), Error> {
        let _lock = self.lock(OWN)?;
        // Only what is in the list, so that no other folder can be meant.
        let known = fs::read_dir(self.own_folder()).into_iter().flatten().flatten().find(|e| e.file_name().to_str() == Some(name) && !name.starts_with('.'));
        let Some(entry) = known else { return Ok(()) };
        let part = self.part(OWN);
        let _ = fs::remove_dir_all(&part);
        fs::rename(entry.path(), &part).map_err(folder_error)?;
        fs::remove_dir_all(&part).map_err(folder_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(vec![]));
        for (name, data) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn archives_and_folders_are_added_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().join("library"));
        let none = Progress::default();
        let file = dir.path().join("Dusty: Kit.zip");
        fs::write(&file, zip(&[("Kit/Kit.sfz", b"kit"), ("Kit/a/hit.wav", b"sound"), ("Kit/run.sh", b"bad"), ("__MACOSX/Kit/._hit.wav", b"x")])).unwrap();
        assert_eq!(library.add(&file, &none).unwrap(), "Dusty Kit");
        let own = library.own_folder().join("Dusty Kit");
        assert!(own.join("Kit.sfz").exists() && own.join("a/hit.wav").exists() && !own.join("run.sh").exists());
        // The same again gets another name, and a folder is copied without the links in it.
        let folder = dir.path().join("Dusty Kit");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("x.sfz"), b"kit").unwrap();
        std::os::unix::fs::symlink("/etc", folder.join("away")).unwrap();
        assert_eq!(library.add(&folder.join("x.sfz"), &none).unwrap(), "Dusty Kit 2");
        assert_eq!(library.own(), [
            Own { name: "Dusty Kit".into(), size: 8, instruments: 1, sounds: 1 },
            Own { name: "Dusty Kit 2".into(), size: 3, instruments: 1, sounds: 0 },
        ]);
        for name in ["..", "../library", "Dusty Kit/a", ""] {
            library.remove_own(name).unwrap();
        }
        assert_eq!(library.own().len(), 2);
        library.remove_own("Dusty Kit").unwrap();
        assert_eq!(library.own().len(), 1);
        assert!(folder.exists() && file.exists());
        assert!(matches!(library.add(dir.path(), &none), Err(Error::Inside)));
    }

    #[test]
    fn what_cannot_be_used_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().join("library"));
        let file = dir.path().join("x.zip");
        let refused = |data: &[u8]| {
            fs::write(&file, data).unwrap();
            let e = library.add(&file, &Progress::default()).unwrap_err();
            assert!(library.own().is_empty() && !library.part(OWN).exists(), "{e}");
            e
        };
        assert!(matches!(refused(b"hello"), Error::Unusable));
        assert!(matches!(refused(&zip(&[("read.txt", b"x")])), Error::Nothing));
        let good = zip(&[("Kit.sfz", b"kit")]);
        refused(&good[..good.len() / 2]);
        for name in ["../../out.wav", "/out.wav"] {
            // Refused, or kept inside.
            fs::write(&file, zip(&[(name, b"x")])).unwrap();
            let _ = library.add(&file, &Progress::default());
            assert!(!dir.path().join("out.wav").exists() && !Path::new("/out.wav").exists());
        }
    }

    #[test]
    fn links_lead_to_files() {
        let to = |link: &str| follow(link).ok();
        let is = |url: &str, name: &str| Some((url.to_string(), name.to_string()));
        assert_eq!(to("https://github.com/freepats/ukulele1"), is("https://codeload.github.com/freepats/ukulele1/tar.gz/HEAD", "ukulele1"));
        assert_eq!(to(" github.com/a/b.git/ "), is("https://codeload.github.com/a/b/tar.gz/HEAD", "b"));
        assert_eq!(to("https://github.com/a/b/tree/main"), is("https://codeload.github.com/a/b/tar.gz/main", "b"));
        assert_eq!(to("https://github.com/a/b/blob/main/x/My%20Kit.zip"), is("https://github.com/a/b/raw/main/x/My%20Kit.zip", "My Kit"));
        assert_eq!(to("https://example.org/kits/Dusty.tar.gz?dl=1"), is("https://example.org/kits/Dusty.tar.gz?dl=1", "Dusty"));
        for bad in ["", "http://example.org/x.zip", "file:///etc/passwd", "kit", "https://"] {
            assert_eq!(to(bad), None, "{bad}");
        }
    }
}
