//! Free instruments that can be downloaded, and the folder they are kept in.
//!
//! Every pack is fixed to one version of its source. What was unpacked must match a checksum in the
//! catalogue before it is used, so a changed or damaged download is never installed.
mod own;
pub use own::{OWN, Own};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

/// How long the network may be silent before a download is given up.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pack {
    /// Also the name of its folder.
    pub id: String,
    pub title: String,
    pub about: String,
    pub group: String,
    /// Whose it is on GitHub.
    #[serde(default = "community", skip_serializing)]
    owner: String,
    repository: String,
    version: String,
    digest: String,
    /// Bytes to download, and bytes on disk.
    pub download: u64,
    pub size: u64,
    pub licence: String,
    pub credit: String,
    /// The instruments worth showing: file and name.
    pub programs: Vec<(String, String)>,
}

static PACKS: LazyLock<Vec<Pack>> = LazyLock::new(|| serde_json::from_str(include_str!("packs.json")).expect("the catalogue is valid"));

fn community() -> String {
    "sfzinstruments".into()
}

pub fn packs() -> &'static [Pack] {
    &PACKS
}

pub fn pack(id: &str) -> Option<&'static Pack> {
    packs().iter().find(|p| p.id == id)
}

/// The name of an instrument that a project refers to as `library:/pack/file`.
pub fn program_name(path: &str) -> Option<&'static str> {
    let (id, file) = path.strip_prefix("library:")?.trim_start_matches('/').split_once('/')?;
    pack(id)?.programs.iter().find(|(f, _)| f == file).map(|(_, name)| name.as_str())
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The download was cancelled.")]
    Cancelled,
    #[error("The download failed. Check the internet connection and try again. ({0})")]
    Network(String),
    #[error("The disk is full.")]
    Full,
    #[error("The download is not what was expected, so it was not installed.")]
    Changed,
    #[error("Another Headnod window is installing or removing this.")]
    Busy,
    #[error("This is not a link that Headnod can use. It has to start with https://.")]
    Link,
    #[error("This is not a ZIP or TAR.GZ archive, or a SoundFont, that Headnod can open.")]
    Unusable,
    #[error("This archive is locked with a password, or packed in a way that Headnod cannot open.")]
    Locked,
    #[error("There are no sounds or instruments in it.")]
    Nothing,
    #[error("This is far bigger than any instrument should be.")]
    TooBig,
    #[error("This is part of the Sound Library, or holds it.")]
    Inside,
    #[error("It could not be read: {0}")]
    Read(io::Error),
    #[error("The library folder could not be changed: {0}")]
    Folder(io::Error),
}

fn folder_error(e: io::Error) -> Error {
    if e.kind() == ErrorKind::StorageFull { Error::Full } else { Error::Folder(e) }
}

/// Shared with whoever is waiting for a download.
#[derive(Default)]
pub struct Progress {
    received: AtomicU64,
    cancelled: AtomicBool,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }
    pub fn received(&self) -> u64 {
        self.received.load(Relaxed)
    }
}

pub struct Library {
    root: PathBuf,
}

impl Library {
    /// Opens the folder, removing what an interrupted download left behind.
    pub fn new(root: PathBuf) -> Self {
        let library = Self { root };
        for id in packs().iter().map(|p| p.id.as_str()).chain([OWN]) {
            if library.part(id).exists() && let Ok(_lock) = library.lock(id) {
                let _ = fs::remove_dir_all(library.part(id));
            }
        }
        library
    }

    pub fn folder(&self, pack: &Pack) -> PathBuf {
        self.root.join(&pack.id)
    }

    pub fn installed(&self, pack: &Pack) -> bool {
        self.folder(pack).is_dir()
    }

    fn part(&self, id: &str) -> PathBuf {
        self.root.join(format!(".part-{id}"))
    }

    /// Keeps other copies of the app away from a pack, or from what the user added, until it is dropped.
    fn lock(&self, id: &str) -> Result<File, Error> {
        fs::create_dir_all(&self.root).map_err(folder_error)?;
        let file = File::create(self.root.join(format!(".lock-{id}"))).map_err(folder_error)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(Error::Busy),
            Err(TryLockError::Error(e)) => Err(folder_error(e)),
        }
    }

    /// Downloads a pack. It appears only once it is complete and checked.
    pub fn install(&self, pack: &Pack, progress: &Arc<Progress>) -> Result<(), Error> {
        let url = format!("https://codeload.github.com/{}/{}/tar.gz/{}", pack.owner, pack.repository, pack.version);
        self.install_from(pack, fetch(url, progress.clone()), progress)
    }

    fn install_from(&self, pack: &Pack, archive: impl Read, progress: &Progress) -> Result<(), Error> {
        let _lock = self.lock(&pack.id)?;
        if self.installed(pack) {
            return Ok(());
        }
        let part = self.part(&pack.id);
        if part.exists() {
            fs::remove_dir_all(&part).map_err(folder_error)?;
        }
        let result = unpack(archive, &part, pack.size)
            .and_then(|digest| if digest == pack.digest { Ok(()) } else { Err(Error::Changed) })
            .and_then(|()| if progress.cancelled.load(Relaxed) { Err(Error::Cancelled) } else { Ok(()) })
            .and_then(|()| fs::rename(&part, self.folder(pack)).map_err(folder_error));
        if result.is_err() {
            let _ = fs::remove_dir_all(&part);
            if progress.cancelled.load(Relaxed) {
                return Err(Error::Cancelled);
            }
        }
        result
    }

    pub fn remove(&self, pack: &Pack) -> Result<(), Error> {
        let _lock = self.lock(&pack.id)?;
        if !self.installed(pack) {
            return Ok(());
        }
        let part = self.part(&pack.id);
        if part.exists() {
            fs::remove_dir_all(&part).map_err(folder_error)?;
        }
        // Renamed first, so that one that is half deleted never looks installed.
        fs::rename(self.folder(pack), &part).map_err(folder_error)?;
        fs::remove_dir_all(&part).map_err(folder_error)
    }
}

/// Sounds, instruments, and what their makers say about them. Not programs or artwork.
fn wanted(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let kind = name.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(kind, "sfz" | "wav" | "flac" | "ogg" | "mp3" | "aif" | "aiff" | "txt" | "md")
        || ["license", "licence", "copying", "readme"].iter().any(|s| name.starts_with(s))
}

/// Unpacks into a new folder and returns the checksum of what was kept.
fn unpack(archive: impl Read, to: &Path, most: u64) -> Result<String, Error> {
    // Reading can fail because of the network or because the data is bad.
    let source = |e: io::Error| match e.kind() {
        ErrorKind::InvalidData | ErrorKind::InvalidInput => Error::Changed,
        _ => Error::Network(e.to_string()),
    };
    fs::create_dir(to).map_err(folder_error)?;
    let mut archive = tar::Archive::new(GzDecoder::new(archive));
    let (mut sums, mut total, mut buffer) = (BTreeMap::new(), 0, vec![0; 1 << 16]);
    for entry in archive.entries().map_err(source)? {
        let mut entry = entry.map_err(source)?;
        // Links are left out, so nothing can lead outside the folder.
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(source)?.into_owned();
        let parts: Option<Vec<&str>> = path.components().map(|c| match c {
            Component::Normal(p) => p.to_str(),
            _ => None,
        }).collect();
        // The archive holds a single folder, named after its version.
        let name = parts.filter(|p| p.len() > 1).ok_or(Error::Changed)?[1..].join("/");
        if !wanted(&name) {
            continue;
        }
        let file = to.join(&name);
        fs::create_dir_all(file.parent().unwrap_or(to)).map_err(folder_error)?;
        let mut file = File::create_new(file).map_err(|e| if e.kind() == ErrorKind::AlreadyExists { Error::Changed } else { folder_error(e) })?;
        let mut sum = Sha256::new();
        loop {
            let n = match entry.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(source(e)),
            };
            total += n as u64;
            if total > most {
                return Err(Error::Changed);
            }
            sum.update(&buffer[..n]);
            file.write_all(&buffer[..n]).map_err(folder_error)?;
        }
        sums.insert(name, format!("{:x}", sum.finalize()));
    }
    let mut all = Sha256::new();
    for (name, sum) in sums {
        all.update(format!("{sum}  {name}\n"));
    }
    Ok(format!("{:x}", all.finalize()))
}

/// A download that can be stopped at any moment, even while the network is silent.
struct Download {
    pieces: Receiver<io::Result<Vec<u8>>>,
    piece: Vec<u8>,
    used: usize,
    ended: bool,
    progress: Arc<Progress>,
}

fn fetch(url: String, progress: Arc<Progress>) -> Download {
    let (send, pieces) = sync_channel(16);
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder().https_only(true)
            .timeout_connect(Some(PATIENCE)).timeout_recv_response(Some(PATIENCE)).timeout_recv_body(Some(Duration::from_secs(6 * 3600)))
            .build().into();
        let mut body = match agent.get(&url).call() {
            Ok(r) => r.into_body().into_reader(),
            Err(e) => return drop(send.send(Err(io::Error::other(e.to_string())))),
        };
        loop {
            let mut piece = vec![0; 1 << 16];
            let read = match body.read(&mut piece) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                read => read,
            };
            let last = !matches!(read, Ok(1..));
            // Nobody is listening any more if the download was cancelled.
            if send.send(read.map(|n| { piece.truncate(n); piece })).is_err() || last {
                return;
            }
        }
    });
    Download { pieces, piece: vec![], used: 0, ended: false, progress }
}

impl Read for Download {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let started = Instant::now();
        while self.used == self.piece.len() && !self.ended {
            if self.progress.cancelled.load(Relaxed) {
                return Err(io::Error::other("cancelled"));
            }
            match self.pieces.recv_timeout(Duration::from_millis(100)) {
                Ok(piece) => {
                    (self.piece, self.used) = (piece?, 0);
                    self.ended = self.piece.is_empty();
                    self.progress.received.fetch_add(self.piece.len() as u64, Relaxed);
                }
                Err(RecvTimeoutError::Timeout) if started.elapsed() < PATIENCE => {}
                Err(RecvTimeoutError::Timeout) => return Err(io::Error::other("no answer")),
                Err(RecvTimeoutError::Disconnected) => return Err(io::Error::other("the connection was lost")),
            }
        }
        let n = out.len().min(self.piece.len() - self.used);
        out[..n].copy_from_slice(&self.piece[self.used..self.used + n]);
        self.used += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(GzEncoder::new(vec![], Default::default()));
        for (name, data) in files {
            let mut header = tar::Header::new_gnu();
            // Written directly, because the safe way refuses the names that are tested here.
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append(&header, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn sum(data: &[u8]) -> String {
        format!("{:x}", Sha256::digest(data))
    }

    fn sample() -> (Pack, Vec<u8>) {
        let digest = sum(format!("{}  Kit.sfz\n{}  a/hit.wav\n", sum(b"kit"), sum(b"sound")).as_bytes());
        let pack = Pack { digest, size: 8, ..packs()[0].clone() };
        (pack, archive(&[("x-1/a/hit.wav", b"sound"), ("x-1/setup.sh", b"bad"), ("x-1/Kit.sfz", b"kit")]))
    }

    fn left(root: &Path) -> Vec<String> {
        let names = fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
        names.filter(|n| !n.starts_with(".lock")).collect()
    }

    #[test]
    fn a_pack_is_installed_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().join("library"));
        let (pack, data) = sample();
        library.install_from(&pack, &data[..], &Progress::default()).unwrap();
        assert!(library.installed(&pack));
        assert_eq!(fs::read(library.folder(&pack).join("a/hit.wav")).unwrap(), b"sound");
        assert!(!library.folder(&pack).join("setup.sh").exists());
        library.remove(&pack).unwrap();
        assert!(!library.installed(&pack) && left(&library.root).is_empty());
    }

    #[test]
    fn bad_downloads_leave_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().join("library"));
        let (pack, data) = sample();
        let none = Progress::default();
        let refused = |data: &[u8]| {
            let e = library.install_from(&pack, data, &none).unwrap_err();
            assert!(left(&library.root).is_empty(), "{e}");
            e
        };
        assert!(matches!(refused(&archive(&[("x-1/Kit.sfz", b"kiT"), ("x-1/a/hit.wav", b"sound")])), Error::Changed));
        assert!(matches!(refused(&archive(&[("x-1/Kit.sfz", b"far too long")])), Error::Changed));
        for name in ["x-1/../../out.wav", "/x-1/out.wav", "out.wav"] {
            assert!(matches!(refused(&archive(&[(name, b"kit")])), Error::Changed), "{name}");
        }
        refused(&data[..data.len() / 2]);
        refused(b"not an archive");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        none.cancel();
        assert!(matches!(refused(&data), Error::Cancelled));
    }

    #[test]
    fn only_one_window_works_on_a_pack() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().into());
        let (pack, data) = sample();
        let lock = library.lock(&pack.id).unwrap();
        fs::create_dir(library.part(&pack.id)).unwrap();
        // Another window that starts now must not delete a download in progress.
        Library::new(dir.path().into());
        assert!(library.part(&pack.id).exists());
        assert!(matches!(library.install_from(&pack, &data[..], &Progress::default()), Err(Error::Busy)));
        drop(lock);
        Library::new(dir.path().into());
        assert!(!library.part(&pack.id).exists());
    }

    #[test]
    fn the_catalogue_makes_sense() {
        for (i, p) in packs().iter().enumerate() {
            assert!(p.id != OWN && p.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') && packs()[..i].iter().all(|o| o.id != p.id), "{}", p.id);
            assert!(p.version.len() == 40 && p.digest.len() == 64 && p.download > 0 && p.size > 0 && !p.programs.is_empty(), "{}", p.id);
            assert_eq!(program_name(&format!("library:/{}/{}", p.id, p.programs[0].0)), Some(p.programs[0].1.as_str()));
            assert!(!p.licence.is_empty() && !p.credit.is_empty(), "{}", p.id);
        }
    }
}
