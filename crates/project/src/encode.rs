//! Writes finished songs as FLAC and MP3 files.
use crate::{Error, write_atomic};
use dsp::Sample;
use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, ChannelAssignment, Frame, FrameHeader, FrameOffset, MetadataBlockData, Stream, StreamInfo, SubFrame, Verbatim};
use flacenc::error::Verify;
use flacenc::source::{Context, Fill, FrameBuf};
use mp3lame_encoder::{Bitrate, Builder, FlushNoGap, InterleavedPcm, Mode, Quality};
use std::io::Write;
use std::path::Path;

/// The sizes that the encoders work in, in frames.
const PART: usize = 1 << 16;

/// What a file says about the song in it. Empty texts are left out.
#[derive(Clone, Debug, Default)]
pub struct Tags {
    pub title: String,
    pub artist: String,
}

impl Tags {
    /// The texts that there are, on one line each, with their names in FLAC and in MP3 files.
    fn given(&self) -> Vec<(&'static str, &'static [u8; 4], String)> {
        [("TITLE", b"TIT2", &self.title), ("ARTIST", b"TPE1", &self.artist)].into_iter()
            .map(|(flac, mp3, text)| (flac, mp3, text.replace(char::is_control, " ").trim().to_string()))
            .filter(|(.., text)| !text.is_empty())
            .collect()
    }

    /// The comment block of a FLAC file.
    fn vorbis(&self) -> Vec<u8> {
        let with_length = |text: &str| [&(text.len() as u32).to_le_bytes(), text.as_bytes()].concat();
        let given = self.given();
        let mut out = with_length("Headnod");
        out.extend((given.len() as u32).to_le_bytes());
        given.iter().for_each(|(name, _, text)| out.extend(with_length(&format!("{name}={text}"))));
        out
    }

    /// The start of an MP3 file, as ID3 2.3, which old players know as well. Nothing if there are no texts.
    fn id3(&self) -> Vec<u8> {
        let mut frames = vec![];
        for (_, name, text) in self.given() {
            // 1 stands for UTF-16, and the mark after it for its byte order.
            let body: Vec<u8> = [1, 0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect();
            frames.extend(name);
            frames.extend((body.len() as u32).to_be_bytes());
            frames.extend([0, 0]);
            frames.extend(body);
        }
        if frames.is_empty() {
            return frames;
        }
        // Seven bits to a byte, so that it is never mistaken for sound.
        let size = [21, 14, 7, 0].map(|by| (frames.len() >> by) as u8 & 0x7F);
        [b"ID3\x03\0\0".as_slice(), &size, &frames].concat()
    }
}

fn failed(what: impl std::fmt::Debug) -> Error {
    Error::Encode(format!("{what:?}"))
}

/// Writes a 24-bit FLAC, which sounds the same as the WAV and is smaller.
pub fn export_flac(path: &Path, sample: &Sample, tags: &Tags) -> Result<(), Error> {
    let config = flacenc::config::Encoder::default().into_verified().map_err(|e| failed(e.1))?;
    let size = config.block_size;
    let mut info = StreamInfo::new(sample.rate as usize, 2, 24).map_err(failed)?;
    let mut block = FrameBuf::with_size(2, size).map_err(failed)?;
    let mut context = Context::new(24, 2);
    let mut frames = vec![];
    // One block at a time. The library can take a whole song, but then needs gigabytes of memory for it.
    for (i, part) in sample.frames.chunks(size).enumerate() {
        let part: Vec<i32> = part.as_flattened().iter().map(|x| crate::to_24_bit(*x)).collect();
        block.fill_interleaved(&part).map_err(failed)?;
        context.fill_interleaved(&part).map_err(failed)?;
        let mut frame = flacenc::encode_fixed_size_frame(&config, &block, i, &info).map_err(failed)?;
        // On loud noise, like a snare, the library loses count and can make a block of gigabytes.
        // Such blocks are stored as they are instead.
        if frame.count_bits() > part.len() * 24 {
            frame = plain(&part, sample.rate, i).map_err(failed)?;
        }
        info.update_frame_info(&frame);
        let mut bytes = ByteSink::new();
        frame.write(&mut bytes).map_err(failed)?;
        frames.extend_from_slice(bytes.as_slice());
    }
    // The header notes the smallest block. By the standard that leaves out the last one, but the library
    // counts it, and strict readers then refuse the file.
    info.set_block_sizes(size, size).map_err(failed)?;
    info.set_total_samples(sample.frames.len());
    info.set_md5_digest(&context.md5_digest());
    let mut header = ByteSink::new();
    let mut stream = Stream::with_stream_info(info);
    // 4 is the number of comments.
    stream.add_metadata_block(MetadataBlockData::new_unknown(4, &tags.vorbis()).map_err(failed)?);
    stream.write(&mut header).map_err(failed)?;
    write_atomic(path, |f| {
        f.write_all(header.as_slice())?;
        Ok(f.write_all(&frames)?)
    })
}

/// A block of a FLAC file that is not compressed.
fn plain(part: &[i32], rate: u32, number: usize) -> Result<Frame, flacenc::error::VerifyError> {
    let sides = part.as_chunks::<2>().0;
    let header = FrameHeader::new(sides.len(), ChannelAssignment::Independent(2), 24, rate as usize, FrameOffset::Frame(number as u32))?;
    let side = |k: usize| Verbatim::new(&sides.iter().map(|f| f[k]).collect::<Vec<_>>(), 24).map(SubFrame::from);
    Frame::new(header, [side(0)?, side(1)?].into_iter())
}

/// Writes an MP3 of 320 kbit/s, the best that the format has.
pub fn export_mp3(path: &Path, sample: &Sample, tags: &Tags) -> Result<(), Error> {
    let mut encoder = Builder::new().ok_or_else(|| failed("no memory"))?
        .with_num_channels(2).map_err(failed)?
        .with_sample_rate(sample.rate).map_err(failed)?
        .with_mode(Mode::JointStereo).map_err(failed)?
        .with_brate(Bitrate::Kbps320).map_err(failed)?
        .with_quality(Quality::NearBest).map_err(failed)?
        .build().map_err(failed)?;
    let mut bytes = tags.id3();
    for part in sample.frames.chunks(PART) {
        let part: Vec<f32> = part.as_flattened().iter().map(|x| x.clamp(-1.0, 1.0)).collect();
        bytes.reserve(mp3lame_encoder::max_required_buffer_size(part.len()));
        encoder.encode_to_vec(InterleavedPcm(&part), &mut bytes).map_err(failed)?;
    }
    bytes.reserve(mp3lame_encoder::max_required_buffer_size(0).max(7200));
    encoder.flush_to_vec::<FlushNoGap>(&mut bytes).map_err(failed)?;
    write_atomic(path, |f| Ok(f.write_all(&bytes)?))
}
