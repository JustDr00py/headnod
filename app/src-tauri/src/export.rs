//! Writes the finished song, or each track on its own, as WAV, FLAC or MP3 files.
use dsp::Sample;
use engine::{Plan, Rack, Scene, cores, render_offline_with};
use model::{Id, Project};
use plugins::Catalogue;
use project::{Bank, Tags};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const RATE: u32 = 48_000;
/// A track quieter than this, about -80 dB, is left out of the stems.
const SILENCE: f32 = 1e-4;

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Wav,
    Flac,
    Mp3,
}

impl Format {
    pub fn ending(self) -> &'static str {
        match self {
            Format::Wav => "wav",
            Format::Flac => "flac",
            Format::Mp3 => "mp3",
        }
    }

    /// A WAV has no place for tags that all programs read.
    fn write(self, path: &Path, audio: &Sample, tags: &Tags) -> Result<(), String> {
        match self {
            Format::Wav => project::export_wav(path, audio),
            Format::Flac => project::export_flac(path, audio, tags),
            Format::Mp3 => project::export_mp3(path, audio, tags),
        }.map_err(|e| e.to_string())
    }
}

/// What the user chose.
#[derive(Clone, Deserialize)]
pub struct Choice {
    pub format: Format,
    /// LUFS to bring the song to, or `None` to leave it as it is mixed.
    pub loudness: Option<f64>,
    /// Whether peaks may be turned down to get there.
    pub soften: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
}

/// A copy of everything an export needs, so editing can go on while it runs.
pub struct Job {
    pub project: Project,
    pub bank: Bank,
    pub pattern: Id,
    pub plugins: Arc<Catalogue>,
}

#[derive(Serialize)]
pub struct Report {
    path: PathBuf,
    files: usize,
    seconds: f64,
    /// Rows that play synthesizers outside, which a file cannot have in it.
    outside: Vec<String>,
    /// Highest level, where 1 is the most a file can hold.
    peak: f32,
    /// How loud the song is, in LUFS. Nothing for stems, or if it is too short to tell.
    loudness: Option<f64>,
    /// The same before it was matched, and the most dB that a peak was turned down by.
    matched: Option<(f64, f32)>,
}

impl Job {
    /// `helpers` is the number of threads next to this one.
    fn render(&self, project: &Project, helpers: usize) -> Result<(Sample, f32), String> {
        // With no song yet, export what is playing: the pattern, four times.
        let (scene, loops) = if project.song.clips.is_empty() { (Scene::Pattern(self.pattern), 4) } else { (Scene::Song, 1) };
        let plan = Plan::compile(project, scene, &self.bank).ok_or("There is nothing to export.")?;
        // Copies of the plugins, because the ones that play cannot be in two places at once.
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let rack = Rack::for_export(program, self.plugins.clone(), project, RATE, &self.bank)?;
        let frames = render_offline_with(plan.with_plugins(project, &rack), RATE, loops, helpers);
        if rack.failed() {
            return Err("A plugin stopped working, so nothing was exported.".into());
        }
        let peak = frames.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
        Ok((Sample { rate: RATE, frames }, peak))
    }

    pub fn song(&self, path: &Path, choice: &Choice) -> Result<Report, String> {
        if choice.loudness.is_some_and(|l| !(-40.0..=-5.0).contains(&l)) {
            return Err("That loudness is out of range.".into());
        }
        let (mut audio, mut peak) = self.render(&self.project, cores() / 2)?;
        let outside = self.outside();
        if peak < SILENCE && !outside.is_empty() {
            return Err(format!("Nothing was exported, because {} plays outside of Headnod. Record it into the song first.", outside.join(", ")));
        }
        if peak < SILENCE {
            return Err("Nothing was exported, because the song is silent.".into());
        }
        let mut now = dsp::loud::measure(&audio);
        let mut matched = None;
        if let Some(target) = choice.loudness.filter(|_| now.lufs.is_finite()) {
            let m = dsp::loud::match_to(&mut audio, target, choice.soften);
            matched = Some((now.lufs, m.softened));
            (now, peak) = (m.now, m.now.peak);
        }
        let tags = Tags { title: choice.title.clone(), artist: choice.artist.clone() };
        choice.format.write(path, &audio, &tags)?;
        let loudness = Some(now.lufs).filter(|l| l.is_finite());
        Ok(Report { path: path.into(), files: 1, seconds: audio.frames.len() as f64 / RATE as f64, outside, peak, loudness, matched })
    }

    /// Unmuted rows with notes that play synthesizers outside.
    fn outside(&self) -> Vec<String> {
        let plays = |id| self.project.patterns.iter().any(|p| p.notes.get(&id).is_some_and(|n| !n.is_empty()));
        self.project.channels.iter().filter(|c| c.external.is_some() && !c.muted && plays(c.id)).map(|c| c.name.clone()).collect()
    }

    /// One file per track that makes a sound, all starting together. Shared effects get files of
    /// their own, so the files add up to the mix. Master effects are left out, because they act on
    /// the whole mix.
    pub fn stems(&self, folder: &Path, format: Format) -> Result<Report, String> {
        if format == Format::Mp3 {
            return Err("Stems cannot be MP3, because that would shift them slightly.".into());
        }
        std::fs::create_dir(folder).map_err(|e| format!("Could not create the folder: {e}"))?;
        let tracks = &self.project.mixer.tracks;
        let next = AtomicUsize::new(0);
        let work = || -> Result<Vec<(f64, f32)>, String> {
            let mut done = vec![];
            while let Some((i, track)) = Some(next.fetch_add(1, Relaxed)).and_then(|i| Some((i, tracks.get(i)?))) {
                let mut p = self.project.clone();
                p.mixer.effects.clear();
                for t in &mut p.mixer.tracks {
                    t.solo = t.id == track.id;
                    t.muted |= t.shared && !track.shared;
                    // Not heard, so there is no need to wait for them.
                    if !track.shared && t.id != track.id {
                        t.effects.clear();
                    }
                }
                let (audio, peak) = self.render(&p, 0)?;
                if peak >= SILENCE {
                    let name = format!("{:02} {}.{}", i + 1, file_name(&track.name), format.ending());
                    format.write(&folder.join(name), &audio, &Tags::default())?;
                    done.push((audio.frames.len() as f64 / RATE as f64, peak));
                }
            }
            Ok(done)
        };
        // Leave most of the processor to playback and the interface.
        let workers = (cores() / 3).clamp(1, 4);
        let done = std::thread::scope(|s| {
            let threads: Vec<_> = (0..workers).map(|_| s.spawn(work)).collect();
            threads.into_iter().map(|t| t.join().map_err(|_| "The export stopped unexpectedly.".to_string())?).collect::<Result<Vec<_>, _>>()
        })?.concat();
        let most = |f: fn(&(f64, f32)) -> f64| done.iter().map(f).fold(0.0, f64::max);
        Ok(Report { path: folder.into(), files: done.len(), seconds: most(|d| d.0), outside: self.outside(), peak: most(|d| d.1 as f64) as f32, loudness: None, matched: None })
    }
}

/// Makes a track name safe to use as a file name on any system.
pub fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).take(80).collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() { "Untitled".into() } else { clean.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::{Command, EffectKind};

    fn job() -> Job {
        let mut bank = project::Bank::default();
        let project = project::demo(&mut bank).unwrap();
        Job { project, bank, pattern: 1, plugins: Arc::default() }
    }

    #[test]
    fn stems_add_up_to_the_song() {
        let mut job = job();
        // Shorter, so the test is quick.
        job.project.song.clips.clear();
        job.project.mixer.effects.clear();
        let track = Some(job.project.mixer.tracks[0].id);
        job.project.apply(&Command::AddEffect { track, kind: EffectKind::Drive }).unwrap();
        let dir = std::env::temp_dir().join(format!("stems-{}", std::process::id()));
        let report = job.stems(&dir, Format::Flac).unwrap();
        let (song, _) = job.render(&job.project, 0).unwrap();
        let stems: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|f| project::read_audio(&f.unwrap().path()).unwrap()).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        // The demo uses eight of its ten sounds, and one shared effect.
        assert_eq!((report.files, stems.len()), (9, 9));
        let worst = (0..song.frames.len()).step_by(7).map(|i| {
            let sum: f32 = stems.iter().filter_map(|s| s.frames.get(i)).map(|f| f[0]).sum();
            (sum - song.frames[i][0]).abs()
        }).fold(0.0, f32::max);
        assert!(worst < 1e-4, "{worst}");
    }

    #[test]
    fn the_demo_is_a_whole_song_that_does_not_clip() {
        let job = job();
        let (song, peak) = job.render(&job.project, cores() / 2).unwrap();
        // 36 bars of 90 BPM, and what rings on after them.
        let seconds = song.frames.len() as f64 / RATE as f64;
        assert!((96.0..104.0).contains(&seconds), "{seconds}");
        assert!((0.5..0.95).contains(&peak), "{peak}");
        // Every pattern is used, and the beat is louder than the intro.
        assert!(job.project.patterns.iter().all(|p| job.project.song.clips.iter().any(|c| matches!(c.content, model::Content::Pattern(id) if id == p.id))));
        let part = |from: f64, to: f64| dsp::loud::measure(&Sample { rate: RATE, frames: song.frames[(from * RATE as f64) as usize..(to * RATE as f64) as usize].to_vec() }).lufs;
        let (intro, verse, hook) = (part(0.0, 10.6), part(10.7, 32.0), part(32.0, 53.3));
        assert!(intro + 3.0 < verse && verse < hook, "{intro} {verse} {hook}");
    }

    #[test]
    fn a_song_is_brought_to_a_loudness_in_any_format() {
        let mut job = job();
        job.project.song.clips.clear();
        let dir = std::env::temp_dir().join(format!("loud-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for (format, loudness) in [(Format::Wav, None), (Format::Flac, Some(-14.0)), (Format::Mp3, Some(-9.0))] {
            let path = dir.join(format!("song.{}", format.ending()));
            let report = job.song(&path, &Choice { format, loudness, soften: true, title: "Night".into(), artist: String::new() }).unwrap();
            let heard = dsp::loud::measure(&project::read_audio(&path).unwrap());
            assert!((heard.lufs - report.loudness.unwrap()).abs() < 0.3, "{heard:?}");
            assert!(loudness.is_none_or(|l| (heard.lufs - l).abs() < 0.4 && heard.peak < 1.0), "{heard:?} for {loudness:?}");
            assert_eq!(report.matched.is_some(), loudness.is_some());
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(job.song(&dir, &Choice { format: Format::Wav, loudness: Some(0.0), soften: true, title: String::new(), artist: String::new() }).is_err());
    }

    #[test]
    fn what_plays_outside_is_named() {
        let mut job = job();
        let external = model::External { port: "FM".into(), channel: 0, preset: None };
        job.project.apply(&Command::AddExternal { name: "FM".into(), external }).unwrap();
        assert!(job.outside().is_empty(), "it has no notes");
        let channel = job.project.channels.last().unwrap().id;
        job.project.apply(&Command::SetStep { pattern: 1, channel, step: 0, velocity: Some(1.0) }).unwrap();
        assert_eq!(job.outside(), ["FM"]);
    }

    #[test]
    fn names_are_safe_for_files() {
        assert_eq!(file_name("../Kick: 1/2"), "-Kick- 1-2");
        assert_eq!(file_name(" .. "), "Untitled");
    }
}
