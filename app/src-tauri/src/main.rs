//! The desktop shell: owns the project and connects the UI to the audio engine.
mod export;
mod session;

use engine::midi::{self, MidiNote};
use model::{Command, EffectKind, Id, Param};
use serde::Serialize;
use session::{Session, View};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

const APP_NAME: &str = "OpenStudio";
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

/// Plays a key from any keyboard, and tells the UI if that recorded a note.
fn play_key(app: &AppHandle, note: MidiNote) -> Reply<()> {
    let recorded = {
        let state = app.state();
        let mut s = lock(&state);
        match note {
            MidiNote::On { pitch, velocity } => s.note_on(pitch, velocity).map(|()| false),
            MidiNote::Off { pitch } => s.note_off(pitch),
        }?
    };
    if recorded { app.emit("changed", ()).map_err(text) } else { Ok(()) }
}

#[tauri::command]
fn key(app: AppHandle, pitch: u8, down: bool) -> Reply<()> {
    let pitch = pitch.min(127);
    play_key(&app, if down { MidiNote::On { pitch, velocity: 0.8 } } else { MidiNote::Off { pitch } })
}

#[derive(Serialize)]
struct Transport {
    position: f64,
    playing: bool,
    song: bool,
    peaks: [f32; 2],
    tracks: Vec<f32>,
    dropouts: u32,
}

#[tauri::command]
fn transport(s: Shared) -> Option<Transport> {
    let s = lock(&s);
    let (c, o) = s.output.as_ref()?;
    Some(Transport {
        position: c.status.position_ticks(),
        playing: c.status.playing(),
        song: s.song,
        peaks: c.status.take_peaks(),
        tracks: c.status.take_track_peaks(s.history.project().mixer.tracks.len()),
        dropouts: o.health.xruns.load(std::sync::atomic::Ordering::Relaxed),
    })
}

#[tauri::command]
fn preview_channel(s: Shared, channel: Id, pitch: u8) -> Reply<()> {
    lock(&s).preview_channel(channel, pitch)
}

#[derive(Serialize)]
struct Listing {
    path: PathBuf,
    parent: Option<PathBuf>,
    folders: Vec<String>,
    files: Vec<String>,
}

#[tauri::command]
async fn browse(path: PathBuf) -> Reply<Listing> {
    let (mut folders, mut files) = (vec![], vec![]);
    for entry in std::fs::read_dir(&path).map_err(text)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if entry.path().is_dir() {
            folders.push(name);
        } else if Path::new(&name).extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
            files.push(name);
        }
    }
    folders.sort_by_key(|n| n.to_lowercase());
    files.sort_by_key(|n| n.to_lowercase());
    Ok(Listing { parent: path.parent().map(Into::into), path, folders, files })
}

#[tauri::command]
async fn pick_sample_folder(app: AppHandle) -> Reply<Option<Listing>> {
    match app.dialog().file().set_title("Choose a sample folder").blocking_pick_folder() {
        Some(p) => browse(p.into_path().map_err(text)?).await.map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
async fn preview_file(s: Shared<'_>, path: PathBuf) -> Reply<()> {
    // Decode before locking, so a long file cannot stall the interface.
    let sample = project::read_wav(&path).map_err(text)?;
    lock(&s).preview(&path, sample)
}

#[tauri::command]
async fn add_file(s: Shared<'_>, path: PathBuf) -> Reply<View> {
    let sample = project::read_wav(&path).map_err(text)?;
    lock(&s).add_sample(&path, sample)
}

#[tauri::command]
async fn add_audio(s: Shared<'_>, path: PathBuf, lane: Option<usize>, start: u32) -> Reply<View> {
    let sample = project::read_wav(&path).map_err(text)?;
    lock(&s).add_audio(&path, sample, lane, start)
}

/// The loudest level in each of up to 4,096 equal parts of a sample, for drawing it.
#[tauri::command]
async fn waveform(s: Shared<'_>, hash: String) -> Reply<Vec<f32>> {
    // The lock is released before the slow part.
    let sample = lock(&s).sample(&hash);
    let Some(sample) = sample else { return Ok(vec![]) };
    let part = sample.frames.len().div_ceil(4096).max(1);
    Ok(sample.frames.chunks(part).map(|c| c.as_flattened().iter().fold(0.0f32, |m, x| m.max(x.abs()))).collect())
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

/// Asks where to save, then renders. Returns nothing if the user cancels.
#[tauri::command]
async fn export(app: AppHandle, s: Shared<'_>, stems: bool) -> Reply<Option<export::Report>> {
    let job = lock(&s).export();
    let name = export::file_name(&job.project.name);
    let dialog = app.dialog().file();
    let choice = if stems {
        dialog.set_title("Export stems as a new folder").set_file_name(format!("{name} stems")).blocking_save_file()
    } else {
        dialog.set_title("Export song").add_filter("WAV audio", &["wav"]).set_file_name(format!("{name}.wav")).blocking_save_file()
    };
    let Some(path) = choice else { return Ok(None) };
    export_to(&job, path.into_path().map_err(text)?, stems).map(Some)
}

fn export_to(job: &export::Job, path: PathBuf, stems: bool) -> Reply<export::Report> {
    if stems {
        if path.exists() {
            return Err("Something with that name already exists. Choose a new name.".into());
        }
        return job.stems(&path);
    }
    let named = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    if named {
        return job.song(&path);
    }
    // The dialog only asked about replacing the name as it was typed.
    let path = PathBuf::from(format!("{}.wav", path.display()));
    if path.exists() { Err("A file with that name already exists. Choose a new name.".into()) } else { job.song(&path) }
}

/// Asks before losing unsaved work. True means it is fine to continue.
fn may_discard(app: &AppHandle) -> bool {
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
    lock(&s).save(path)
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
    // `--bench` scrolls 5,000 notes while audio plays silently, prints timings and exits.
    // `--bench-empty` does the same with nothing to draw. `--demo` opens the demo beat.
    let flag = |name: &str| std::env::args().any(|a| a == name);
    let (empty, demo) = (flag("--bench-empty"), flag("--demo"));
    let bench = empty || flag("--bench");
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            app.manage(Mutex::new(Session::new(bench, bench || demo)?));
            let page = if empty { "index.html#bench-empty" } else if bench { "index.html#bench" } else { "index.html" };
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App(page.into()))
                .title(APP_NAME).inner_size(1280.0, 800.0).min_inner_size(900.0, 560.0).build()?;
            let (keys, names) = (app.handle().clone(), app.handle().clone());
            midi::listen(
                APP_NAME,
                move |note| {
                    if let Err(e) = play_key(&keys, note) {
                        eprintln!("MIDI note was not played: {e}");
                    }
                },
                move |keyboards| {
                    lock(&names.state()).keyboards = keyboards;
                    let _ = names.emit("changed", ());
                },
            );
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let window = window.clone();
                // Dialogs block, which the main thread must not do.
                std::thread::spawn(move || {
                    if may_discard(window.app_handle()) {
                        let _ = lock(&window.app_handle().state()).audio().map(|a| a.stop());
                        std::thread::sleep(Duration::from_millis(20));
                        let _ = window.destroy();
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            view, edit, end_gesture, undo, redo, select_pattern, play, stop, set_song, edit_pattern, seek, record, set_tidy, focus_channel,
            release_keys, key, transport, preview_channel, browse,
            pick_sample_folder, preview_file, add_file, add_audio, waveform, effects, export, new_project, open_project, save_project, bench_done
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("{APP_NAME} could not start: {e}");
        std::process::exit(1);
    }
}
