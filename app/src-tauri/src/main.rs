//! The desktop shell: owns the project and connects the UI to the audio engine.
mod export;
mod moves;
mod session;

use ::library::{Library, OWN, Own, Pack, Progress};
use engine::device;
use engine::external::Externals;
use engine::midi;
use engine::record::{self, Input, Side};
use model::{Command, Edit, EffectKind, Id, Param, Target};
use project::{Recovery, Version};
use serde::Serialize;
use session::{Found, Session, Sound, View};
use plugins::{Catalogue, Description, Setting};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

const APP_NAME: &str = "Headnod";
/// The most work a crash can lose.
const AUTOSAVE: Duration = Duration::from_secs(2);
/// Where unsaved work is stored. Empty in benchmarks and while closing. Lock it before the session.
type Keeper = Mutex<Option<Recovery>>;
/// Where the sound settings are kept. Empty in benchmarks.
struct SoundFile(Option<PathBuf>);
type Shared<'a> = State<'a, Mutex<Session>>;
type Reply<T> = Result<T, String>;

fn lock<'a>(s: &'a Shared) -> MutexGuard<'a, Session> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

fn text(e: impl ToString) -> String {
    e.to_string()
}

// Editing commands are synchronous so they run in the order the UI sent them.

#[tauri::command]
fn view(s: Shared) -> View {
    lock(&s).view()
}

#[tauri::command]
fn edit(s: Shared, command: Command, gesture: bool) -> Reply<View> {
    lock(&s).edit(command, gesture)
}

#[tauri::command]
fn end_gesture(s: Shared) {
    lock(&s).history.end_gesture();
}

#[tauri::command]
fn undo(s: Shared) -> Reply<View> {
    lock(&s).step_history(true)
}

#[tauri::command]
fn redo(s: Shared) -> Reply<View> {
    lock(&s).step_history(false)
}

#[tauri::command]
fn select_pattern(s: Shared, pattern: Id) -> Reply<View> {
    lock(&s).select(pattern)
}

#[tauri::command]
fn play(s: Shared) -> Reply<()> {
    lock(&s).audio()?.play().map_err(text)
}

#[tauri::command]
fn stop(s: Shared) -> Reply<View> {
    lock(&s).stop()
}

#[tauri::command]
fn set_song(s: Shared, song: bool) -> Reply<View> {
    lock(&s).set_song(song)
}

#[tauri::command]
fn edit_pattern(s: Shared, pattern: Id) -> Reply<View> {
    let mut s = lock(&s);
    s.set_song(false)?;
    s.select(pattern)
}

#[tauri::command]
fn seek(s: Shared, tick: f64) -> Reply<()> {
    lock(&s).seek(tick)
}

#[tauri::command]
fn record(s: Shared, on: bool) -> Reply<View> {
    lock(&s).record(on)
}

#[derive(Serialize)]
struct DeviceName {
    id: String,
    name: String,
}

#[tauri::command]
async fn inputs() -> Vec<DeviceName> {
    record::inputs().into_iter().map(|i| DeviceName { id: i.id, name: i.name }).collect()
}

#[tauri::command]
async fn outputs() -> Vec<DeviceName> {
    device::outputs().into_iter().map(|o| DeviceName { id: o.id, name: o.name }).collect()
}

/// Changes the output or buffer size, or goes back to the old ones if that fails. Playback stops.
#[tauri::command]
async fn set_sound(s: Shared<'_>, file: State<'_, SoundFile>, output: Option<String>, buffer: u32) -> Reply<View> {
    let (mut paused, old, silent) = {
        let mut s = lock(&s);
        (s.close_sound()?, s.sound.clone(), s.silent)
    };
    // Opened without the lock, because the sound system may take a while to answer.
    let new = Sound { output, buffer };
    let (opened, sound, problem) = match new.open(silent) {
        Ok(o) => (Some(o), new, None),
        Err(e) => (old.open(silent).ok(), old, Some(format!("That did not work, so nothing was changed: {e}."))),
    };
    let rate = opened.as_ref().map_or(48_000, |(_, o)| o.rate);
    let input = paused.input.take().map(|(id, side)| (open_input(&id, rate, sound.buffer), id, side));
    let mut s = lock(&s);
    let mut view = s.use_sound(opened, sound, &paused)?;
    if let Some((input, id, side)) = input {
        let input = input?;
        input.set_side(side);
        view = s.set_input(Some((id, input)))?;
    }
    if let Some(problem) = problem {
        return Err(problem);
    }
    if let Some(path) = &file.0 {
        s.sound.save(path).map_err(|e| format!("The sound was changed, but this could not be remembered for next time: {e}"))?;
    }
    Ok(view)
}

fn open_input(id: &str, rate: u32, buffer: u32) -> Reply<Input> {
    Input::open(Some(id).filter(|i| !i.is_empty()), rate, buffer).map_err(|e| format!("The input could not be opened: {e}"))
}

/// Opens an audio input, or closes it when `id` is missing. An empty id is the default input.
#[tauri::command]
async fn set_input(s: Shared<'_>, id: Option<String>) -> Reply<View> {
    let (rate, buffer) = {
        let s = lock(&s);
        (s.rate(), s.sound.buffer)
    };
    // Opened before locking, because the sound system may take a while to answer.
    let input = match id {
        Some(id) => {
            let input = open_input(&id, rate, buffer)?;
            Some((id, input))
        }
        None => None,
    };
    lock(&s).set_input(input)
}

#[tauri::command]
fn set_hear(s: Shared, track: Option<Id>) -> Reply<View> {
    lock(&s).set_hear(track)
}

#[tauri::command]
fn set_side(s: Shared, side: &str) {
    if let Some((_, input)) = &lock(&s).input {
        input.set_side(match side { "left" => Side::Left, "right" => Side::Right, _ => Side::Both });
    }
}

#[tauri::command]
fn record_audio(s: Shared, count_in: bool, nudge: f64) -> Reply<View> {
    lock(&s).record_audio(count_in, nudge)
}

#[tauri::command]
fn punch_in(s: Shared, clip: Id, from: u32, to: u32, nudge: f64) -> Reply<View> {
    lock(&s).punch_in(clip, from, to, nudge)
}

#[tauri::command]
fn set_loop(s: Shared, range: Option<(u32, u32)>) -> Reply<View> {
    lock(&s).set_loop(range)
}

#[tauri::command]
fn set_metronome(s: Shared, on: bool) -> Reply<View> {
    lock(&s).set_metronome(on)
}

#[tauri::command]
fn set_tidy(s: Shared, tidy: bool) -> View {
    lock(&s).set_tidy(tidy)
}

#[tauri::command]
fn focus_channel(s: Shared, channel: Id) -> View {
    lock(&s).set_focus(channel)
}

#[tauri::command]
fn release_keys(s: Shared) -> Reply<View> {
    lock(&s).release_keys()
}

/// Plays something live, and tells the UI if that changed the project.
fn play_live(app: &AppHandle, act: impl FnOnce(&mut Session) -> Reply<bool>) -> Reply<()> {
    let changed = act(&mut lock(&app.state()))?;
    if changed { app.emit("changed", ()).map_err(text) } else { Ok(()) }
}

#[tauri::command]
fn key(app: AppHandle, pitch: u8, down: bool) -> Reply<()> {
    play_live(&app, |s| s.type_key(pitch.min(127), down))
}

/// Hits the pad of a channel, or lets go of it if there is no velocity.
#[tauri::command]
fn pad(app: AppHandle, channel: Id, velocity: Option<f32>) -> Reply<()> {
    play_live(&app, |s| s.hit_pad(channel, velocity))
}

#[tauri::command]
fn show_pads(s: Shared, rows: Option<Vec<Id>>) -> Reply<View> {
    lock(&s).show_pads(rows)
}

#[tauri::command]
fn record_moves(s: Shared) -> Reply<View> {
    lock(&s).record_moves()
}

#[tauri::command]
fn midi_devices(s: Shared) -> Vec<session::Device> {
    lock(&s).midi_devices()
}

#[tauri::command]
fn set_midi_device(s: Shared, name: String, on: bool, clock: bool) -> Reply<View> {
    lock(&s).set_midi_device(name, on, clock)
}

#[tauri::command]
fn link_knob(s: Shared, target: Option<Target>) -> View {
    lock(&s).link_knob(target)
}

#[tauri::command]
fn learn_pads(s: Shared) -> View {
    lock(&s).learn_pads()
}

#[tauri::command]
fn finish_pads(s: Shared, keep: bool) -> Reply<View> {
    lock(&s).finish_pads(keep)
}

#[tauri::command]
fn forget_pads(s: Shared) -> Reply<View> {
    lock(&s).set_pads(vec![])
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Transport {
    position: f64,
    playing: bool,
    song: bool,
    peaks: [f32; 2],
    tracks: Vec<f32>,
    dropouts: u32,
    /// Level of the open audio input.
    input: Option<[f32; 2]>,
    input_failed: bool,
    /// Milliseconds until the input is heard back.
    delay: Option<f64>,
    /// Channels played live since the last call.
    struck: Vec<Id>,
}

#[tauri::command]
fn transport(app: AppHandle, s: Shared) -> Option<Transport> {
    if let Err(e) = play_live(&app, |s| s.settle(false)) {
        eprintln!("a recorded note was lost: {e}");
    }
    let mut s = lock(&s);
    let struck = s.take_struck();
    let (c, o) = s.output.as_ref()?;
    Some(Transport {
        position: c.status.position_ticks(),
        playing: c.status.playing(),
        song: s.song,
        peaks: c.status.take_peaks(),
        tracks: c.status.take_track_peaks(s.history.project().mixer.tracks.len()),
        dropouts: o.health.xruns.load(std::sync::atomic::Ordering::Relaxed) + s.late_plugins(),
        input: s.input.as_ref().map(|(_, i)| i.take_peaks()),
        input_failed: s.input.as_ref().is_some_and(|(_, i)| i.failed()),
        delay: c.status.delay().map(|d| d * 1e3),
        struck,
    })
}

#[tauri::command]
fn preview_channel(s: Shared, channel: Id, pitch: u8, layer: Option<usize>) -> Reply<()> {
    lock(&s).preview_channel(channel, pitch, layer)
}

#[derive(Serialize)]
struct Listing {
    path: PathBuf,
    parent: Option<PathBuf>,
    folders: Vec<String>,
    files: Vec<String>,
    /// Better names for some of the folders and files.
    labels: HashMap<String, String>,
}

#[tauri::command]
async fn browse(shelf: State<'_, Shelf>, path: PathBuf) -> Reply<Listing> {
    list(&shelf, path)
}

/// Lists a folder, or part of the Sound Library if the path starts with `library:`.
fn list(shelf: &Shelf, path: PathBuf) -> Reply<Listing> {
    if let Some(inside) = path.to_str().and_then(|p| p.strip_prefix(project::LIBRARY)) {
        let mut labels = HashMap::new();
        let mut named = |(key, name): (&String, &String)| {
            labels.insert(key.clone(), name.clone());
            key.clone()
        };
        let there = |p: &&Pack| shelf.library.as_ref().is_some_and(|l| l.installed(p));
        if inside.trim_matches('/') == project::BUILT_IN {
            return Ok(Listing { path, parent: Some(project::LIBRARY.into()), folders: vec![], files: project::built_in(), labels });
        }
        // What the user added is shown as the folders it is made of.
        if inside.trim_matches('/').starts_with(&format!("{OWN}/")) && project::on_disk(&path).is_dir() {
            let top = inside.trim_matches('/').matches('/').count() == 1;
            let parent = if top { Some(project::LIBRARY.into()) } else { path.parent().map(Into::into) };
            let mut l = folder(path.clone())?;
            l.parent = parent;
            return Ok(l);
        }
        // One that was removed shows the rest of the library instead.
        return Ok(match ::library::pack(inside.trim_matches('/')).filter(there) {
            Some(p) => {
                let files = p.programs.iter().map(|(file, name)| named((file, name))).collect();
                Listing { path, parent: Some(project::LIBRARY.into()), folders: vec![], files, labels }
            }
            None => {
                let ours = named((&project::BUILT_IN.into(), &"Built-in sounds".into()));
                let packs = ::library::packs().iter().filter(there).map(|p| named((&p.id, &p.title)));
                let mut folders: Vec<String> = std::iter::once(ours).chain(packs).collect();
                for own in shelf.library.iter().flat_map(|l| l.own()) {
                    let key = format!("{OWN}/{}", own.name);
                    labels.insert(key.clone(), own.name);
                    folders.push(key);
                }
                Listing { path: project::LIBRARY.into(), parent: None, folders, files: vec![], labels }
            }
        });
    }
    folder(path)
}

/// Lists a folder of files, or the instruments in a SoundFont.
fn folder(path: PathBuf) -> Reply<Listing> {
    let parent = path.parent().map(Into::into);
    // A SoundFont is like a folder of instruments.
    if project::soundfont(&path).as_deref() == Some(&path) {
        let programs = project::programs(&path).map_err(text)?;
        let files = programs.iter().map(|p| p.id.clone()).collect();
        return Ok(Listing { path, parent, folders: vec![], files, labels: programs.into_iter().map(|p| (p.id, p.name)).collect() });
    }
    let (mut folders, mut files) = (vec![], vec![]);
    for entry in std::fs::read_dir(project::on_disk(&path)).map_err(text)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if entry.path().is_dir() || project::soundfont(&entry.path()).as_deref() == Some(&entry.path()) {
            folders.push(name);
        } else if Path::new(&name).extension().is_some_and(|e| e.eq_ignore_ascii_case("sfz") || project::FORMATS.iter().any(|f| e.eq_ignore_ascii_case(f))) {
            files.push(name);
        }
    }
    folders.sort_by_key(|n| n.to_lowercase());
    files.sort_by_key(|n| n.to_lowercase());
    Ok(Listing { path, parent, folders, files, labels: HashMap::new() })
}

#[tauri::command]
async fn pick_sample_folder(app: AppHandle, shelf: State<'_, Shelf>) -> Reply<Option<Listing>> {
    match app.dialog().file().set_title("Choose a sample folder").blocking_pick_folder() {
        Some(p) => list(&shelf, p.into_path().map_err(text)?).map(Some),
        None => Ok(None),
    }
}

/// The Sound Library, and what is happening to it.
struct Shelf {
    /// Empty in benchmarks.
    library: Option<Library>,
    /// Downloads in progress.
    jobs: Mutex<HashMap<&'static str, Arc<Progress>>>,
    /// Why the last download of a pack failed.
    failed: Mutex<HashMap<&'static str, String>>,
    /// Something that the user is adding, one at a time.
    adding: Mutex<Option<Arc<Progress>>>,
}

#[derive(Serialize)]
struct PackInfo {
    #[serde(flatten)]
    pack: &'static Pack,
    installed: bool,
    /// Bytes so far, while downloading.
    received: Option<u64>,
    error: Option<String>,
    /// Whether the open project plays it.
    used: bool,
}

fn place_of(pack: &Pack) -> String {
    format!("{}/{}/", project::LIBRARY, pack.id)
}

fn find_pack(id: &str) -> Reply<&'static Pack> {
    ::library::pack(id).ok_or_else(|| "The Sound Library does not have that.".into())
}

#[tauri::command]
fn library(s: Shared, shelf: State<Shelf>) -> Vec<PackInfo> {
    let s = lock(&s);
    let jobs = shelf.jobs.lock().unwrap_or_else(|e| e.into_inner());
    let failed = shelf.failed.lock().unwrap_or_else(|e| e.into_inner());
    ::library::packs().iter().map(|pack| PackInfo {
        pack,
        installed: shelf.library.as_ref().is_some_and(|l| l.installed(pack)),
        received: jobs.get(pack.id.as_str()).map(|j| j.received()),
        error: failed.get(pack.id.as_str()).cloned(),
        used: s.plays_from(&place_of(pack)),
    }).collect()
}

/// Loads what the open project was missing from a place that was just filled.
fn find_lost(app: &AppHandle, place: &str) {
    let s: Shared = app.state();
    let lost = lock(&s).lost_from(place);
    for path in &lost {
        if let Err(e) = load_instrument(&s, path) {
            eprintln!("{} was not loaded: {e}", path.display());
        }
    }
    if !lost.is_empty() {
        lock(&s).found_instruments();
        let _ = app.emit("changed", ());
    }
}

#[derive(Serialize)]
struct OwnInfo {
    #[serde(flatten)]
    own: Own,
    used: bool,
}

#[derive(Serialize)]
struct Added {
    own: Vec<OwnInfo>,
    /// Bytes downloaded so far, while something is being added.
    received: Option<u64>,
}

/// What the user added to the library.
#[tauri::command]
async fn own_sounds(s: Shared<'_>, shelf: State<'_, Shelf>) -> Reply<Added> {
    // Looking through the folders comes before the lock.
    let own = shelf.library.as_ref().map(|l| l.own()).unwrap_or_default();
    let s = lock(&s);
    let own = own.into_iter().map(|own| OwnInfo { used: s.plays_from(&format!("{}/{OWN}/{}/", project::LIBRARY, own.name)), own }).collect();
    let received = shelf.adding.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| p.received());
    Ok(Added { own, received })
}

/// Adds sounds from a file, a folder or a link, and returns their name when they are there.
#[tauri::command]
async fn add_own(app: AppHandle, shelf: State<'_, Shelf>, path: Option<PathBuf>, link: Option<String>) -> Reply<Option<String>> {
    let Some(library) = &shelf.library else { return Ok(None) };
    let progress = Arc::new(Progress::default());
    {
        let mut adding = shelf.adding.lock().unwrap_or_else(|e| e.into_inner());
        if adding.is_some() {
            return Err("Something else is being added. Wait until that is done.".into());
        }
        *adding = Some(progress.clone());
    }
    let result = match (path, link) {
        (Some(path), _) => library.add(&path, &progress).map(Some),
        (_, Some(link)) => library.add_link(&link, &progress).map(Some),
        _ => Ok(None),
    };
    *shelf.adding.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let result = match result {
        Err(::library::Error::Cancelled) => Ok(None),
        result => result.map_err(text),
    };
    if let Ok(Some(name)) = &result {
        find_lost(&app, &format!("{}/{OWN}/{name}/", project::LIBRARY));
    }
    let _ = app.emit("library", None::<&str>);
    result
}

/// Asks for a file or a folder to add.
#[tauri::command]
async fn pick_own(app: AppHandle, folder: bool) -> Reply<Option<PathBuf>> {
    let dialog = app.dialog().file();
    let picked = if folder {
        dialog.set_title("Add a folder of sounds").blocking_pick_folder()
    } else {
        dialog.set_title("Add an archive or SoundFont").add_filter("ZIP, TAR.GZ and SoundFonts", &["zip", "gz", "tgz", "sf2", "sf3", "sfz"]).blocking_pick_file()
    };
    picked.map(|p| p.into_path().map_err(text)).transpose()
}

#[tauri::command]
fn cancel_own(shelf: State<Shelf>) {
    if let Some(p) = &*shelf.adding.lock().unwrap_or_else(|e| e.into_inner()) {
        p.cancel();
    }
}

#[tauri::command]
async fn remove_own(app: AppHandle, shelf: State<'_, Shelf>, name: String) -> Reply<()> {
    let result = shelf.library.as_ref().map_or(Ok(()), |l| l.remove_own(&name));
    let _ = app.emit("library", None::<&str>);
    result.map_err(text)
}

/// Starts a download. The `library` event tells when it ends.
#[tauri::command]
fn install_pack(app: AppHandle, shelf: State<Shelf>, id: String) -> Reply<()> {
    let pack = find_pack(&id)?;
    let progress = Arc::new(Progress::default());
    {
        let mut jobs = shelf.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.contains_key(pack.id.as_str()) {
            return Ok(());
        }
        jobs.insert(&pack.id, progress.clone());
    }
    shelf.failed.lock().unwrap_or_else(|e| e.into_inner()).remove(pack.id.as_str());
    std::thread::spawn(move || {
        let shelf: State<Shelf> = app.state();
        let result = shelf.library.as_ref().map_or(Ok(()), |l| l.install(pack, &progress));
        if result.is_ok() {
            find_lost(&app, &place_of(pack));
        }
        let installed = result.is_ok();
        if let Err(e) = result && !matches!(e, ::library::Error::Cancelled) {
            shelf.failed.lock().unwrap_or_else(|e| e.into_inner()).insert(&pack.id, e.to_string());
        }
        shelf.jobs.lock().unwrap_or_else(|e| e.into_inner()).remove(pack.id.as_str());
        let _ = app.emit("library", installed.then_some(&pack.title));
    });
    Ok(())
}

#[tauri::command]
fn cancel_pack(shelf: State<Shelf>, id: String) {
    if let Some(job) = shelf.jobs.lock().unwrap_or_else(|e| e.into_inner()).get(id.as_str()) {
        job.cancel();
    }
}

#[tauri::command]
async fn remove_pack(app: AppHandle, shelf: State<'_, Shelf>, id: String) -> Reply<()> {
    let pack = find_pack(&id)?;
    let result = shelf.library.as_ref().map_or(Ok(()), |l| l.remove(pack));
    let _ = app.emit("library", None::<&str>);
    result.map_err(text)
}

fn is_instrument(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sfz")) || project::soundfont(path).is_some()
}

/// Loads an instrument if the file is one, and says where it is kept. The lock is not held during the
/// slow part.
fn load_instrument(s: &Shared, path: &Path) -> Reply<Option<PathBuf>> {
    let Some(path) = project::instrument_path(path).map_err(text)? else { return Ok(None) };
    if lock(s).instrument(&path).is_none() {
        let instrument = project::read_instrument(&path).map_err(text)?;
        lock(s).keep_instrument(&path, instrument);
    }
    Ok(Some(path))
}

#[derive(Serialize)]
struct InstrumentInfo {
    /// Keys that make a sound, with names if the file gives them.
    keys: Vec<(u8, Option<String>)>,
    /// What will not be heard.
    skipped: Vec<String>,
    /// The other instruments in the same SoundFont, with their paths.
    others: Vec<(PathBuf, String)>,
}

#[tauri::command]
async fn instrument_info(s: Shared<'_>, path: PathBuf) -> Reply<Option<InstrumentInfo>> {
    let Some(i) = lock(&s).instrument(&path) else { return Ok(None) };
    let others = project::soundfont(&path).and_then(|file| {
        Some(project::programs(&file).ok()?.into_iter().map(|p| (file.join(p.id), p.name)).collect())
    }).unwrap_or_default();
    Ok(Some(InstrumentInfo { keys: i.keys().map(|k| (k, i.labels.get(&k).cloned())).collect(), skipped: i.skipped.clone(), others }))
}

#[tauri::command]
async fn preview_file(s: Shared<'_>, path: PathBuf) -> Reply<()> {
    let known = project::instrument_path(&path).map_err(text)?.is_some_and(|p| lock(&s).instrument(&p).is_some());
    if let Some(path) = load_instrument(&s, &path)? {
        return lock(&s).hear_instrument(&path, !known);
    }
    // Decode before locking, so a long file cannot stall the interface.
    let sample = project::read_audio(&path).map_err(text)?;
    lock(&s).preview(&path, sample)
}

#[tauri::command]
async fn add_file(s: Shared<'_>, path: PathBuf) -> Reply<View> {
    if let Some(path) = load_instrument(&s, &path)? {
        return lock(&s).use_instrument(&path, None);
    }
    let sample = project::read_audio(&path).map_err(text)?;
    lock(&s).add_sample(&path, sample)
}

#[tauri::command]
async fn replace_sound(s: Shared<'_>, channel: Id, path: PathBuf) -> Reply<View> {
    if let Some(path) = load_instrument(&s, &path)? {
        return lock(&s).use_instrument(&path, Some(channel));
    }
    let sample = project::read_audio(&path).map_err(text)?;
    lock(&s).replace_sound(channel, &path, sample)
}

#[tauri::command]
async fn add_layer(s: Shared<'_>, channel: Id, path: PathBuf) -> Reply<View> {
    if is_instrument(&path) {
        return Err("Instruments cannot be layered. Drop it on the left half of a row, or below the rows.".into());
    }
    let sample = project::read_audio(&path).map_err(text)?;
    lock(&s).add_layer(channel, &path, sample)
}

#[tauri::command]
async fn add_audio(s: Shared<'_>, path: PathBuf, lane: Option<usize>, start: u32) -> Reply<View> {
    if is_instrument(&path) {
        return Err("Instruments play notes, so add them in Beat instead.".into());
    }
    let sample = project::read_audio(&path).map_err(text)?;
    lock(&s).add_audio(&path, sample, lane, start)
}

#[derive(Default, Serialize)]
struct Waveform {
    seconds: f64,
    levels: Vec<f32>,
}

/// The loudest level in each of up to 4,096 equal parts of a sample, for drawing it.
#[tauri::command]
async fn waveform(s: Shared<'_>, hash: String) -> Reply<Waveform> {
    // The lock is released before the slow part.
    let sample = lock(&s).sample(&hash);
    let Some(sample) = sample else { return Ok(Waveform::default()) };
    let part = sample.frames.len().div_ceil(4096).clamp(1, 512);
    let levels = sample.frames.chunks(part).map(|c| c.as_flattened().iter().fold(0.0f32, |m, x| m.max(x.abs()))).collect();
    // The last part may be short, so this is the time that all of them cover.
    let seconds = (sample.frames.len().div_ceil(part) * part) as f64 / sample.rate.max(1) as f64;
    Ok(Waveform { seconds, levels })
}

#[derive(Serialize, Default)]
struct Hits {
    seconds: f64,
    /// When each one starts, and how clear it is.
    hits: Vec<(f64, f32)>,
}

/// Where a loop can be cut.
#[tauri::command]
async fn find_hits(s: Shared<'_>, hash: String) -> Reply<Hits> {
    // The lock is released before the slow part.
    let sample = lock(&s).sample(&hash).ok_or("This sound's file is missing.")?;
    Ok(Hits { seconds: sample.frames.len() as f64 / sample.rate.max(1) as f64, hits: dsp::chop::hits(&sample) })
}

#[tauri::command]
fn hear_piece(s: Shared, hash: String, from: f64, to: f64) -> Reply<()> {
    lock(&s).hear_piece(&hash, from, to)
}

/// Works out a changed sound, or nothing if it is not changed. The lock is released meanwhile, because this can take a while.
fn changed_sound(s: &Shared, hash: &str, edit: &Edit) -> Reply<Option<dsp::Sample>> {
    edit.check().map_err(text)?;
    let sample = lock(s).sample(hash).ok_or("This sound's file is missing.")?;
    let whole = sample.frames.len() as f64 / sample.rate.max(1) as f64;
    if (edit.to.unwrap_or(whole).min(whole) - edit.from) * edit.length > dsp::edit::LONGEST {
        return Err("That would be longer than 20 minutes.".into());
    }
    Ok((*edit != Edit::default()).then(|| dsp::edit::render(&sample, edit)))
}

#[tauri::command]
async fn hear_edit(s: Shared<'_>, hash: String, edit: Edit) -> Reply<()> {
    let sound = changed_sound(&s, &hash, &edit)?;
    let mut s = lock(&s);
    let sound = sound.or_else(|| s.sample(&hash).map(|s| (*s).clone())).ok_or("This sound's file is missing.")?;
    s.hear(sound)
}

#[tauri::command]
fn stop_hearing(s: Shared) -> Reply<()> {
    // A new sound stops the one before, and this one is over at once.
    lock(&s).hear(dsp::Sample { rate: 48_000, frames: vec![[0.0; 2]; 1] })
}

#[tauri::command]
fn sound_seconds(s: Shared, hash: String) -> Reply<f64> {
    let sample = lock(&s).sample(&hash).ok_or("This sound's file is missing.")?;
    Ok(sample.frames.len() as f64 / sample.rate.max(1) as f64)
}

#[tauri::command]
async fn edit_sound(s: Shared<'_>, place: session::Place, hash: String, name: String, edit: Edit, ticks: Option<f64>) -> Reply<View> {
    let sound = match changed_sound(&s, &hash, &edit)? {
        // It may have to change later, even if it is as long as it should be now.
        None if ticks.is_some() => lock(&s).sample(&hash).map(|s| (*s).clone()),
        sound => sound,
    };
    lock(&s).edit_sound(place, hash, &name, edit, ticks, sound)
}

/// With `follow`, the pieces are stretched so that the loop lasts its bars at any tempo.
#[tauri::command]
async fn chop(s: Shared<'_>, hash: String, name: String, cuts: Vec<f64>, bars: Option<u32>, mute: Option<Id>, follow: bool) -> Reply<View> {
    let made = match bars.filter(|_| follow) {
        Some(bars) => {
            let work = lock(&s).following_pieces(&hash, &cuts, bars)?;
            let sounds = dsp::edit::render_all(&work.iter().map(|(s, m)| (s.clone(), m.edit.clone())).collect::<Vec<_>>());
            Some(sounds.into_iter().zip(work.into_iter().map(|w| w.1)).collect())
        }
        None => None,
    };
    lock(&s).chop(&hash, &name, &cuts, bars, mute, made)
}

/// Changes the tempo and stretches the sounds that follow it. The lock is released for the slow part.
#[tauri::command]
async fn set_tempo(s: Shared<'_>, bpm: f64) -> Reply<View> {
    // Only other edits at the same moment make this take more than one turn.
    for _ in 0..5 {
        let work = lock(&s).to_stretch(bpm)?;
        let mut made = dsp::edit::render_all(&work.iter().map(|w| (w.original.clone(), w.edit.clone())).collect::<Vec<_>>());
        if let Some(view) = lock(&s).retime(bpm, &work, &mut made)? {
            return Ok(view);
        }
    }
    Err("The project kept changing. Set the tempo again.".into())
}

#[derive(Serialize)]
struct EffectInfo {
    kind: EffectKind,
    label: &'static str,
    params: &'static [Param],
}

#[tauri::command]
fn effects() -> Vec<EffectInfo> {
    EffectKind::ALL.map(|kind| EffectInfo { kind, label: kind.label(), params: kind.params() }).into()
}

#[derive(Serialize)]
struct Curve {
    total: Vec<f32>,
    bands: Vec<Option<Vec<f32>>>,
}

/// The curve of an EQ with these settings, in dB at the same places as `spectrum`.
#[tauri::command]
fn eq_curve(s: Shared, values: HashMap<String, f32>) -> Curve {
    let mut p = [0.0; model::MAX_PARAMS];
    for (p, param) in p.iter_mut().zip(EffectKind::Eq.params()) {
        *p = values.get(param.name).copied().unwrap_or(param.default).clamp(param.min, param.max);
    }
    let rate = lock(&s).output.as_ref().map_or(48_000, |(_, o)| o.rate);
    let (total, bands) = dsp::eq::response(&p, rate as f32, &engine::points());
    Curve { total, bands }
}

/// Levels before and after an EQ and on another track. Without an effect, it stops listening in.
#[tauri::command]
fn spectrum(s: Shared, effect: Option<Id>, band: Option<usize>, other: Option<Id>) -> Reply<Option<engine::Spectra>> {
    lock(&s).spectra(effect.map(|effect| engine::Watch { effect, band, other }))
}

/// Which plugins there are, and where that is kept between runs. Empty in benchmarks.
struct Plugins {
    file: Option<PathBuf>,
    looking: Mutex<()>,
}

/// Looks for plugins and tells the session and the interface. `again` also tries the ones that failed.
fn look_for_plugins(app: &AppHandle, again: bool) -> Reply<()> {
    let state: State<Plugins> = app.state();
    let Some(file) = &state.file else { return Ok(()) };
    // One search at a time, each starting from what the last one found.
    let _looking = state.looking.lock().unwrap_or_else(|e| e.into_inner());
    let known: Catalogue = std::fs::read(file).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    let found = known.update(&std::env::current_exe().map_err(text)?, &plugins::folders(), again);
    if found != known {
        // Without the file it only takes longer next time.
        if let Err(e) = serde_json::to_vec(&found).map_err(text).and_then(|t| std::fs::write(file, t).map_err(text)) {
            eprintln!("the list of plugins was not kept: {e}");
        }
    }
    lock(&app.state()).found_plugins(Arc::new(found));
    app.emit("changed", ()).map_err(text)?;
    app.emit("plugins", ()).map_err(text)
}

#[derive(Serialize)]
struct PluginList {
    found: Vec<Description>,
    /// Files that could not be used, and why.
    problems: Vec<(PathBuf, String)>,
    folders: Vec<PathBuf>,
}

#[tauri::command]
fn plugins(s: Shared) -> PluginList {
    let c = lock(&s).rack.catalogue();
    let mut found: Vec<_> = c.plugins().map(|(_, d)| d.clone()).collect();
    found.sort_by_key(|d| d.name.to_lowercase());
    let problems = c.files.iter().filter_map(|f| Some((f.path.clone(), f.problem.clone()?))).collect();
    PluginList { found, problems, folders: plugins::folders() }
}

#[tauri::command]
async fn find_plugins(app: AppHandle) -> Reply<()> {
    look_for_plugins(&app, true)
}

#[derive(Serialize)]
struct PluginInfo {
    settings: Vec<Setting>,
    /// Milliseconds that it delays sound by.
    delay: f64,
}

/// What a running plugin says about itself, or nothing if it is not running.
#[tauri::command]
async fn plugin_info(s: Shared<'_>, owner: Id, read: Vec<u32>) -> Reply<Option<PluginInfo>> {
    let (plugin, rate) = {
        let s = lock(&s);
        (s.rack.plugin(owner), s.rate())
    };
    let Some(plugin) = plugin else { return Ok(None) };
    let mut plugin = plugin.lock().unwrap_or_else(|e| e.into_inner());
    // As they are now, because one setting may change the names and values of others.
    let settings = plugin.settings(&read).map_err(|e| e.to_string())?;
    Ok(Some(PluginInfo { settings, delay: plugin.latency() as f64 / rate as f64 * 1e3 }))
}

/// How a plugin writes some values of its settings.
#[tauri::command]
async fn plugin_text(s: Shared<'_>, owner: Id, values: Vec<(u32, f64)>) -> Reply<Vec<String>> {
    // Not while the session is locked, because the plugin may take long to answer.
    let Some(plugin) = lock(&s).rack.plugin(owner) else { return Ok(vec![]) };
    let mut plugin = plugin.lock().unwrap_or_else(|e| e.into_inner());
    values.into_iter().map(|(id, value)| plugin.text(id, value).map_err(text)).collect()
}

/// Opens a plugin's own window, or brings it to the front.
#[tauri::command]
async fn show_plugin(s: Shared<'_>, owner: Id) -> Reply<()> {
    let (plugin, before, title) = {
        let s = lock(&s);
        (s.rack.plugin(owner), s.history.project().plugin(owner).cloned(), s.plugin_title(owner))
    };
    let (Some(plugin), Some(before)) = (plugin, before) else { return Err("The plugin is not running.".into()) };
    let mut plugin = plugin.lock().unwrap_or_else(|e| e.into_inner());
    let state = if plugin.marks().shown() { vec![] } else { plugin.save().map_err(text)? };
    // First, so that undo knows it before the user can change anything.
    lock(&s).rack.remember(owner, before, state.into());
    plugin.show(&title).map_err(text)
}

/// Puts what the user did in plugin windows into the project. With `all`, right now, for when that is
/// about to be stored. Otherwise once they are done with it. Returns whether anything changed.
fn take_changes(app: &AppHandle, all: bool) -> bool {
    let looks = lock(&app.state()).plugins_to_ask(all);
    let mut changed = false;
    for look in looks {
        // Plugins may take long to answer, so nothing else waits for them.
        if let Some(seen) = look.ask() {
            changed |= lock(&app.state()).plugin_seen(seen);
        }
    }
    if changed {
        let _ = app.emit("changed", ());
    }
    changed
}

#[tauri::command]
fn restart_plugin(s: Shared, owner: Id) -> Reply<View> {
    lock(&s).restart_plugin(owner)
}

/// Asks where to save, then renders. Returns nothing if the user cancels.
#[tauri::command]
async fn export(app: AppHandle, s: Shared<'_>, stems: bool, choice: export::Choice) -> Reply<Option<export::Report>> {
    take_changes(&app, true);
    let job = lock(&s).export();
    let name = export::file_name(&job.project.name);
    let dialog = app.dialog().file();
    let ending = choice.format.ending();
    let picked = if stems {
        dialog.set_title("Export stems as a new folder").set_file_name(format!("{name} stems")).blocking_save_file()
    } else {
        dialog.set_title("Export song").add_filter(format!("{} audio", ending.to_uppercase()), &[ending]).set_file_name(format!("{name}.{ending}")).blocking_save_file()
    };
    let Some(path) = picked else { return Ok(None) };
    export_to(&job, path.into_path().map_err(text)?, stems, &choice).map(Some)
}

fn export_to(job: &export::Job, path: PathBuf, stems: bool, choice: &export::Choice) -> Reply<export::Report> {
    if stems {
        if path.exists() {
            return Err("Something with that name already exists. Choose a new name.".into());
        }
        return job.stems(&path, choice.format);
    }
    let named = path.extension().is_some_and(|e| e.eq_ignore_ascii_case(choice.format.ending()));
    if named {
        return job.song(&path, choice);
    }
    // The dialog only asked about replacing the name as it was typed.
    let path = PathBuf::from(format!("{}.{}", path.display(), choice.format.ending()));
    if path.exists() { Err("A file with that name already exists. Choose a new name.".into()) } else { job.song(&path, choice) }
}

/// Asks before losing unsaved work. True means it is fine to continue.
fn may_discard(app: &AppHandle) -> bool {
    if lock(&app.state()).taking() {
        // Keeps the recording, so that it is there if the user goes back to the project. If there was
        // nothing in it, there is nothing to tell.
        let _ = lock(&app.state()).stop();
        let _ = app.emit("changed", ());
    }
    take_changes(app, true);
    let dirty = lock(&app.state()).dirty();
    !dirty
        || app.dialog().message("This project has unsaved changes.").title(APP_NAME)
            .buttons(MessageDialogButtons::OkCancelCustom("Discard changes".into(), "Keep editing".into()))
            .blocking_show()
}

#[tauri::command]
async fn new_project(app: AppHandle, s: Shared<'_>, demo: bool) -> Reply<View> {
    if may_discard(&app) { lock(&s).reset(demo) } else { Ok(lock(&s).view()) }
}

#[tauri::command]
async fn open_project(app: AppHandle, s: Shared<'_>) -> Reply<View> {
    if may_discard(&app)
        && let Some(p) = app.dialog().file().set_title("Open a project folder").blocking_pick_folder()
    {
        return lock(&s).open(p.into_path().map_err(text)?);
    }
    Ok(lock(&s).view())
}

#[tauri::command]
async fn save_project(app: AppHandle, s: Shared<'_>, save_as: bool) -> Reply<View> {
    take_changes(&app, true);
    let (current, name) = {
        let s = lock(&s);
        (s.path.clone(), s.history.project().name.clone())
    };
    let path = match current.filter(|_| !save_as) {
        Some(p) => p,
        None => {
            let choice = app.dialog().file().set_title("Save project as a new folder").set_file_name(&name).blocking_save_file();
            let Some(p) = choice else { return Ok(lock(&s).view()) };
            let p = p.into_path().map_err(text)?;
            if p.exists() {
                return Err("Something with that name already exists. Choose a new name.".into());
            }
            p
        }
    };
    lock(&s).save(path, None)
}

#[tauri::command]
async fn versions(s: Shared<'_>) -> Reply<Vec<Version>> {
    lock(&s).versions()
}

#[tauri::command]
async fn save_version(app: AppHandle, s: Shared<'_>, name: String) -> Reply<View> {
    take_changes(&app, true);
    lock(&s).save_version(&name)
}

#[tauri::command]
async fn restore_version(s: Shared<'_>, id: String) -> Reply<View> {
    lock(&s).restore_version(&id)
}

/// Stores unsaved changes for after a crash, or clears them once saved. False if the app is closing.
fn autosave(app: &AppHandle) -> bool {
    let keeper = app.state::<Keeper>();
    let mut keeper = keeper.lock().unwrap_or_else(|e| e.into_inner());
    let Some(recovery) = keeper.as_mut() else { return false };
    // The session is only locked while copying, so slow disks do not stall the interface.
    let (work, recording) = {
        let state = app.state();
        let s = lock(&state);
        (s.unsaved_changes(), s.recording(|id| recovery.recorded(id)))
    };
    let result = match &work {
        Some((project, path, bank)) => recovery.keep(project, path.as_deref(), bank),
        None => recovery.clear(),
    };
    // Second, because a recording that just ended is part of the project now.
    let result = result.and_then(|()| match &recording {
        Some((id, about, frames)) => recovery.keep_recording(*id, about, frames),
        None => recovery.end_recording(),
    });
    let problem = result.err().map(|e| format!("Save soon: unsaved changes would be lost in a crash. {e}"));
    let old = std::mem::replace(&mut lock(&app.state()).unprotected, problem.clone());
    if old != problem {
        let _ = app.emit("changed", ());
    }
    true
}

#[tauri::command]
fn unsaved(s: Shared) -> Vec<Found> {
    lock(&s).unsaved()
}

#[tauri::command]
async fn recover(app: AppHandle, s: Shared<'_>, id: u32) -> Reply<View> {
    if may_discard(&app) {
        let old = lock(&s).recover(id)?;
        // The old copy goes only once this run has its own.
        if autosave(&app) && lock(&s).unprotected.is_none() {
            old.delete().map_err(text)?;
        }
    }
    Ok(lock(&s).view())
}

#[tauri::command]
async fn forget_unsaved(s: Shared<'_>, id: u32) -> Reply<View> {
    let work = lock(&s).take_unsaved(id)?;
    work.delete().map_err(text)?;
    Ok(lock(&s).view())
}

#[tauri::command]
fn bench_done(app: AppHandle, s: Shared, report: String) {
    use std::sync::atomic::Ordering::Relaxed;
    println!("canvas: {report}");
    // Read from the system, because a refused request is easy to miss.
    for task in std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten() {
        let read = |file| std::fs::read_to_string(task.path().join(file)).unwrap_or_default();
        if read("comm").trim() == "cpal_alsa_out" {
            // Field 19, counted after the parenthesized name, is the nice level.
            let stat = read("stat");
            let nice = stat.rsplit(')').next().and_then(|s| s.split_whitespace().nth(16)).unwrap_or("unknown");
            println!("audio thread nice level: {nice} (-15 is wanted)");
        }
    }
    if let Some((_, o)) = &lock(&s).output {
        println!(
            "audio: {} callbacks, {} dropouts, worst load {}%",
            o.health.callbacks.load(Relaxed), o.health.xruns.load(Relaxed), o.health.worst_load.load(Relaxed)
        );
    }
    app.exit(0);
}

fn main() {
    // Plugins run in processes of their own, which are this program started again.
    plugins::host_if_asked();
    // `--bench` scrolls 5,000 notes while audio plays silently, prints timings and exits.
    // `--bench-empty` does the same with nothing to draw. `--demo` opens the demo beat, and a
    // folder name opens that project.
    let flag = |name: &str| std::env::args().any(|a| a == name);
    let (empty, demo) = (flag("--bench-empty"), flag("--demo"));
    let bench = empty || flag("--bench");
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            // Tests use their own folder, to stay away from the user's work and settings.
            let test_data = std::env::var_os("HEADNOD_DATA").map(PathBuf::from);
            // Not Tauri's own choice of folder, which would change with the app's identifier.
            let usual = || app.path().data_dir().map(|d| d.join("headnod"));
            let data = if bench { None } else { Some(test_data.map_or_else(usual, Ok)?) };
            let window_data = data.as_ref().map(|d| d.join("window"));
            let pad_file = data.as_ref().map(|d| d.join("pads.json"));
            let device_file = data.as_ref().map(|d| d.join("midi.json"));
            let sound_file = data.as_ref().map(|d| d.join("sound.json"));
            let library = data.as_ref().map(|d| d.join("library"));
            app.manage(Plugins { file: data.as_ref().map(|d| d.join("plugins.json")), looking: Mutex::default() });
            // Before a project is opened, because it may need instruments from there.
            if let Some(folder) = &library {
                project::set_library(folder.clone());
            }
            app.manage(Shelf { library: library.map(Library::new), jobs: Mutex::default(), failed: Mutex::default(), adding: Mutex::default() });
            let (mut session, arrivals) = Session::new(bench, bench || demo, sound_file.as_deref().map(Sound::load).unwrap_or_default())?;
            session.load_pads(pad_file);
            session.load_devices(device_file);
            if let Some(path) = std::env::args_os().skip(1).find(|a| !a.to_string_lossy().starts_with('-')) {
                session.open_first(path.into());
            }
            let mut recovery = None;
            if let Some(data) = data {
                match Recovery::start(&data.join("recovery")) {
                    Ok((r, found)) => {
                        session.set_unsaved(found);
                        recovery = Some(r);
                    }
                    Err(e) => session.unprotected = Some(format!("Save often: unsaved changes would be lost in a crash. {e}")),
                }
            }
            app.manage(Mutex::new(session));
            app.manage(SoundFile(sound_file));
            app.manage(Keeper::new(recovery));
            let saver = app.handle().clone();
            std::thread::spawn(move || {
                while autosave(&saver) {
                    std::thread::sleep(AUTOSAVE);
                }
            });
            let (keeper, finder) = (app.handle().clone(), app.handle().clone());
            std::thread::spawn(move || loop {
                let busy = lock(&keeper.state()).rack.in_use();
                if busy {
                    take_changes(&keeper, false);
                }
                let changed = match arrivals.recv_timeout(Duration::from_millis(if busy { 300 } else { 1000 })) {
                    Ok(a) => lock(&keeper.state()).plugin_arrived(a),
                    Err(RecvTimeoutError::Timeout) => lock(&keeper.state()).watch_plugins(),
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if changed {
                    let _ = keeper.emit("changed", ());
                }
            });
            std::thread::spawn(move || {
                if let Err(e) = look_for_plugins(&finder, false) {
                    eprintln!("plugins were not found: {e}");
                }
            });
            let page = if empty { "index.html#bench-empty" } else if bench { "index.html#bench" } else { "index.html" };
            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App(page.into()))
                .title(APP_NAME).inner_size(1280.0, 800.0).min_inner_size(900.0, 560.0);
            window = match window_data {
                Some(folder) => window.data_directory(folder),
                None => window.incognito(true),
            };
            window.build()?;
            let (keys, names, knobs) = (app.handle().clone(), app.handle().clone(), app.handle().clone());
            let (turned, turns) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                while turns.recv().is_ok() {
                    // Meanwhile more of the same come in.
                    std::thread::sleep(Duration::from_millis(12));
                    turns.try_iter().for_each(drop);
                    if let Err(e) = play_live(&knobs, |s| s.turn_knobs()) {
                        eprintln!("a knob did nothing: {e}");
                    }
                }
            });
            midi::listen(
                APP_NAME,
                move |from, message| {
                    if let Err(e) = play_live(&keys, |s| s.midi(from, message)) {
                        eprintln!("MIDI was not played: {e}");
                    }
                    if matches!(message, midi::Midi::Control { .. }) {
                        let _ = turned.send(());
                    }
                },
                move |keyboards| {
                    lock(&names.state()).keyboards = keyboards;
                    let _ = names.emit("changed", ());
                },
            );
            let synths = app.handle().clone();
            let externals = Externals::start(APP_NAME, move |names| {
                lock(&synths.state()).synths = names;
                let _ = synths.emit("changed", ());
            });
            lock(&app.state()).use_externals(externals);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let window = window.clone();
                // Dialogs block, which the main thread must not do.
                std::thread::spawn(move || {
                    if may_discard(window.app_handle()) {
                        // Taking it waits for a copy being written, and stops further ones.
                        let recovery = window.state::<Keeper>().lock().unwrap_or_else(|e| e.into_inner()).take();
                        if let Some(Err(e)) = recovery.map(Recovery::finish) {
                            eprintln!("could not remove the recovery folder: {e}");
                        }
                        let _ = lock(&window.app_handle().state()).audio().map(|a| a.stop());
                        std::thread::sleep(Duration::from_millis(20));
                        lock(&window.app_handle().state()).silence_externals();
                        let _ = window.destroy();
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            view, edit, end_gesture, undo, redo, select_pattern, play, stop, set_song, edit_pattern, seek, record, inputs, outputs, set_sound, set_input, set_hear, set_side, record_audio, punch_in, set_loop, set_metronome, set_tidy, focus_channel,
            release_keys, key, pad, show_pads, record_moves, midi_devices, set_midi_device, link_knob, learn_pads, finish_pads, forget_pads, transport, preview_channel, browse, library, install_pack, cancel_pack, remove_pack, own_sounds, add_own, pick_own, cancel_own, remove_own,
            pick_sample_folder, preview_file, add_file, replace_sound, instrument_info, add_layer, add_audio, waveform, find_hits, hear_edit, edit_sound, set_tempo, stop_hearing, sound_seconds, hear_piece, chop, effects, eq_curve, spectrum, plugins, find_plugins, plugin_info, plugin_text, show_plugin, restart_plugin, export, new_project, open_project, save_project, versions, save_version, restore_version,
            unsaved, recover, forget_unsaved, bench_done
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("{APP_NAME} could not start: {e}");
        std::process::exit(1);
    }
}
