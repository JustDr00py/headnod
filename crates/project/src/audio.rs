//! Reads audio files of any supported format.
use crate::demo::read_built_in;
use crate::{BUILT_IN, Error, LIBRARY, on_disk, read_wav};
use dsp::Sample;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use symphonia::core::errors::Error as Failure;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::{MediaSource, MediaSourceStream};

/// File name endings that `read_audio` accepts.
pub const FORMATS: [&str; 7] = ["wav", "flac", "ogg", "mp3", "aif", "aiff", "aifc"];

pub(crate) fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Reads a sound file. Mono plays on both sides; channels past the second are dropped.
pub fn read_audio(path: &Path) -> Result<Sample, Error> {
    let inside = path.to_str().and_then(|p| p.strip_prefix(LIBRARY)).and_then(|p| p.trim_start_matches('/').strip_prefix(BUILT_IN));
    if let Some(name) = inside.and_then(|n| n.strip_prefix('/')) {
        return read_built_in(name);
    }
    let path = &on_disk(path);
    if ending(path) == "wav" {
        return read_wav(path);
    }
    decode(Box::new(File::open(path)?), &ending(path))
}

/// Decodes a sound of a kind other than WAV.
pub(crate) fn decode(source: Box<dyn MediaSource>, ending: &str) -> Result<Sample, Error> {
    let failed = |e: Failure| Error::Decode(e.to_string());
    let missing = || Error::Decode("it holds no sound".into());
    let stream = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ending);
    let mut file = symphonia::default::get_probe().probe(&hint, stream, Default::default(), Default::default()).map_err(failed)?;
    let track = file.default_track(TrackType::Audio).ok_or_else(missing)?;
    let settings = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or_else(missing)?;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(settings, &Default::default()).map_err(failed)?;
    let id = track.id;
    let mut out = Sample { rate: 0, frames: vec![] };
    let mut part: Vec<f32> = vec![];
    while let Some(packet) = file.next_packet().map_err(failed)? {
        if packet.track_id != id {
            continue;
        }
        let sound = match decoder.decode(&packet) {
            Ok(s) => s,
            // One damaged piece is skipped.
            Err(Failure::DecodeError(_)) => continue,
            Err(e) => return Err(failed(e)),
        };
        let channels = sound.spec().channels().count().max(1);
        out.rate = sound.spec().rate();
        sound.copy_to_vec_interleaved(&mut part);
        let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
        out.frames.extend(part.chunks_exact(channels).map(|c| [clean(c[0]), clean(c[channels.min(2) - 1])]));
    }
    if out.rate == 0 { Err(missing()) } else { Ok(out) }
}

/// The first loop stored in a WAV file: its first frame, and the one after its last.
pub(crate) fn wav_loop(path: &Path) -> Option<(usize, usize)> {
    let mut f = File::open(path).ok()?;
    let mut head = [0; 12];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return None;
    }
    loop {
        let mut chunk = [0; 8];
        f.read_exact(&mut chunk).ok()?;
        let size = u32::from_le_bytes(chunk[4..].try_into().ok()?);
        if &chunk[..4] == b"smpl" && size >= 60 {
            let mut data = [0; 60];
            f.read_exact(&mut data).ok()?;
            let at = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
            let (count, from, to) = (at(28), at(44), at(48).saturating_add(1));
            return (count > 0 && to > from + 1).then_some((from, to));
        }
        // Chunks start on even bytes.
        f.seek(SeekFrom::Current(size as i64 + (size % 2) as i64)).ok()?;
    }
}
