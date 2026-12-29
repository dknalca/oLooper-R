//! SWF container parsing, embedded/streaming MP3 and ADPCM audio, and covers.
//!
//! Supports `FWS` (raw) and `CWS` (zlib) containers. `ZWS` (LZMA) is reported
//! as unsupported, never guessed. Reads are bounds-checked and the declared
//! container length and materialized audio are subject to independent budgets.

use std::fmt;
use std::io::{Cursor, Read as _};

/// Hard cap for any SWF-declared length (256 MiB). Above this we reject
/// instead of allocating on a file-controlled size.
pub const MAX_SWF_LEN: u32 = 256 * 1024 * 1024;

/// `DefineSound` tag id.
const TAG_DEFINE_SOUND: u16 = 14;
const TAG_DEFINE_BITS: u16 = 6;
const TAG_JPEG_TABLES: u16 = 8;
const TAG_DEFINE_BITS_JPEG2: u16 = 21;
const TAG_DEFINE_BITS_JPEG3: u16 = 35;
const TAG_DEFINE_BITS_JPEG4: u16 = 90;
const TAG_SOUND_STREAM_HEAD: u16 = 18;
const TAG_SOUND_STREAM_BLOCK: u16 = 19;
const TAG_SOUND_STREAM_HEAD2: u16 = 45;
/// `DefineSound` format id for MP3.
pub const FORMAT_MP3: u8 = 2;
pub const FORMAT_ADPCM: u8 = 1;
const FORMAT_UNCOMPRESSED_NATIVE: u8 = 0;
const FORMAT_UNCOMPRESSED_LE: u8 = 3;
/// Highest SWF version we accept.
pub(crate) const MAX_VERSION: u8 = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwfError {
    TooSmall,
    BadMagic([u8; 3]),
    UnsupportedCompression(&'static str),
    VersionTooNew(u8),
    DeclaredTooLarge(u32),
    Truncated { declared: u32, actual: usize },
    LengthMismatch { declared: u32, actual: usize },
    Decompress(String),
    BadRect,
    ResourceLimit,
    Cancelled,
    TagOverrun,
}

impl fmt::Display for SwfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooSmall => write!(f, "file too small to be a SWF"),
            Self::BadMagic(m) => write!(f, "not a SWF file (magic {m:02X?})"),
            Self::UnsupportedCompression(c) => {
                write!(f, "SWF compression '{c}' is not supported yet")
            }
            Self::VersionTooNew(v) => write!(f, "SWF version {v} is newer than supported"),
            Self::DeclaredTooLarge(n) => {
                write!(f, "SWF declares {n} bytes, above the safety limit")
            }
            Self::Truncated { declared, actual } => write!(
                f,
                "SWF truncated: declares {declared} bytes but file has {actual}"
            ),
            Self::LengthMismatch { declared, actual } => write!(
                f,
                "SWF body length mismatch: declares {declared} bytes, got {actual}"
            ),
            Self::Decompress(e) => write!(f, "SWF decompression failed: {e}"),
            Self::BadRect => write!(f, "SWF frame-size record is malformed"),
            Self::ResourceLimit => write!(f, "SWF audio exceeds the working memory budget"),
            Self::Cancelled => write!(f, "import cancelled"),
            Self::TagOverrun => write!(f, "SWF tag overruns the file"),
        }
    }
}

impl std::error::Error for SwfError {}

/// User-facing message: what failed + source intact + next action.
pub fn user_message(e: &SwfError) -> String {
    format!("{e}. The original file was not modified. Try another file or report it.")
}

/// One extracted sound in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sound {
    pub id: u16,
    pub format: u8,
    /// Container produced for the library. ADPCM is decoded to WAV; MP3 stays raw.
    pub codec: String,
    /// Raw sample count from `DefineSound`.
    pub sample_count: u32,
    /// MP3 `SeekSamples` prefix (not audio); frames exclude it.
    pub seek_samples: i16,
    /// Leading non-frame bytes stripped before the first frame
    /// (e.g. zero padding some authoring tools prepend). Frames are
    /// preserved byte-identical; stripping is de-containering, not transcoding.
    pub trimmed_leading: usize,
    /// Audio payload bytes (MP3 frames for format 2), preserved as-is.
    pub frames: Vec<u8>,
}

/// A `DefineSound` we deliberately did not extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedSound {
    pub id: u16,
    pub format: u8,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwfSounds {
    pub version: u8,
    pub sounds: Vec<Sound>,
    pub skipped: Vec<SkippedSound>,
    /// Largest embedded JPEG cover candidate, if present.
    pub cover_image: Option<Vec<u8>>,
}

struct BitReader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit: 0 }
    }

    fn read_bits(&mut self, n: usize) -> Result<u32, SwfError> {
        if n == 0 {
            return Ok(0);
        }
        if n > 32 {
            return Err(SwfError::BadRect);
        }
        let end = self.bit.checked_add(n).ok_or(SwfError::BadRect)?;
        let offset = self.bit % 8;
        let bytes = self
            .data
            .get(self.bit / 8..end.div_ceil(8))
            .ok_or(SwfError::BadRect)?;
        let mut value = 0u64;
        for byte in bytes {
            value = (value << 8) | u64::from(*byte);
        }
        let result = ((value >> (bytes.len() * 8 - offset - n)) & ((1u64 << n) - 1)) as u32;
        self.bit = end;
        Ok(result)
    }

    fn read_signed(&mut self, n: usize) -> Result<i32, SwfError> {
        let value = self.read_bits(n)? as i32;
        Ok(if value & (1 << (n - 1)) != 0 {
            value - (1 << n)
        } else {
            value
        })
    }
}

/// Byte length of the RECT starting at `body[0]` (frame size record).
fn rect_len(body: &[u8]) -> Result<usize, SwfError> {
    let mut r = BitReader::new(body);
    let nbits = r.read_bits(5)? as usize;
    if nbits > 32 {
        return Err(SwfError::BadRect);
    }
    for _ in 0..4 {
        r.read_bits(nbits)?;
    }
    Ok(r.bit.div_ceil(8))
}

fn u16le_at(data: &[u8], off: usize) -> Result<u16, SwfError> {
    data.get(off..off + 2)
        .and_then(|b| b.try_into().ok())
        .map(u16::from_le_bytes)
        .ok_or(SwfError::TagOverrun)
}

fn u32le_at(data: &[u8], off: usize) -> Result<u32, SwfError> {
    data.get(off..off + 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or(SwfError::TagOverrun)
}

/// Decompress the body; returns owned bytes so FWS/CWS share one code path.
fn body_bytes(data: &[u8]) -> Result<(u8, Vec<u8>), SwfError> {
    if data.len() < 8 {
        return Err(SwfError::TooSmall);
    }
    let magic: [u8; 3] = [data[0], data[1], data[2]];
    let version = data[3];
    let declared = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);

    if version == 0 || version > MAX_VERSION {
        return Err(SwfError::VersionTooNew(version));
    }
    if declared > MAX_SWF_LEN {
        return Err(SwfError::DeclaredTooLarge(declared));
    }
    if declared < 8 {
        return Err(SwfError::TooSmall);
    }
    if declared as usize > crate::memory::working_budget(MAX_SWF_LEN as usize) {
        return Err(SwfError::ResourceLimit);
    }
    match &magic {
        b"FWS" => {
            if data.len() < declared as usize {
                return Err(SwfError::Truncated {
                    declared,
                    actual: data.len(),
                });
            }
            Ok((version, data[8..declared as usize].to_vec()))
        }
        b"CWS" => {
            // The header length is for the decompressed FWS image. A valid
            // compressed stream is normally much smaller, so do not compare
            // the on-disk length with `declared` before decompression.
            let expected = declared as usize - 8;
            let dec = flate2::read::ZlibDecoder::new(&data[8..]);
            let mut out = Vec::new();
            let mut reader = dec.take((expected + 1) as u64);
            let mut chunk = [0u8; 64 * 1024];
            loop {
                crate::check_cancelled().map_err(|_| SwfError::Cancelled)?;
                let count = reader
                    .read(&mut chunk)
                    .map_err(|e| SwfError::Decompress(e.to_string()))?;
                if count == 0 {
                    break;
                }
                out.extend_from_slice(&chunk[..count]);
            }
            if out.len() != expected {
                return Err(SwfError::LengthMismatch {
                    declared,
                    actual: out.len() + 8,
                });
            }
            Ok((version, out))
        }
        b"ZWS" => Err(SwfError::UnsupportedCompression("ZWS/LZMA")),
        _ => Err(SwfError::BadMagic(magic)),
    }
}

/// Offset of the first plausible MPEG frame header, or `None`.
///
/// Validates the 4-byte header (sync, version/layer reserved values excluded,
/// bitrate and sample-rate indices valid) to avoid false positives inside
/// audio data.
fn mp3_frame_start(data: &[u8]) -> Option<usize> {
    if data.len() < 4 {
        return None;
    }
    for i in 0..data.len() - 3 {
        let b = &data[i..i + 4];
        if b[0] != 0xFF || b[1] & 0xE0 != 0xE0 {
            continue;
        }
        let version = (b[1] >> 3) & 0x03;
        let layer = (b[1] >> 1) & 0x03;
        let bitrate = (b[2] >> 4) & 0x0F;
        let freq = (b[2] >> 2) & 0x03;
        if version == 1 || layer == 0 || bitrate == 0 || bitrate == 15 || freq == 3 {
            continue;
        }
        return Some(i);
    }
    None
}

fn wav_from_adpcm(payload: &[u8], flags: u8, sample_count: u32) -> Option<Vec<u8>> {
    if payload.is_empty()
        || sample_count == 0
        || u64::from(sample_count) > crate::audio::MAX_DURATION_MS * 44_100 / 1000
    {
        return None;
    }
    let rate: u32 = match (flags >> 2) & 0x03 {
        0 => 5_512,
        1 => 11_025,
        2 => 22_050,
        _ => 44_100,
    };
    let channels = if flags & 0x01 != 0 { 2usize } else { 1usize };
    let mut bits = BitReader::new(payload);
    let code_bits = bits.read_bits(2).ok()? as usize + 2;
    // Each 4096-frame block emits its initial predictor, then up to 4095
    // delta frames. Reject truncated payloads before spending time decoding.
    let total = sample_count as usize;
    let blocks = total.div_ceil(4096);
    let required_bits = 2 + channels * (blocks * 22 + (total - blocks) * code_bits);
    if payload.len().checked_mul(8)? < required_bits {
        return None;
    }
    let steps: [i32; 89] = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60,
        66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371,
        408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878,
        2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845,
        8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086,
        29794, 32767,
    ];
    let index_adjust: &[i32] = match code_bits {
        2 => &[-1, 2],
        3 => &[-1, -1, 2, 4],
        4 => &[-1, -1, -1, -1, 2, 4, 6, 8],
        5 => &[-1, -1, -1, -1, -1, -1, -1, -1, 1, 2, 4, 6, 8, 10, 13, 16],
        _ => return None,
    };
    let mut sample = Vec::with_capacity(channels);
    let mut index = Vec::with_capacity(channels);
    let mut pcm = Vec::with_capacity(total.checked_mul(channels)?.checked_mul(2)?);
    for frame in 0..total {
        if frame % 4096 == 0 && crate::check_cancelled().is_err() {
            return None;
        }
        // SWF ADPCM emits the predictor as the first frame of each block,
        // followed by 4095 delta frames (4096 output frames in total).
        if frame % 4096 == 0 {
            sample.clear();
            index.clear();
            for _ in 0..channels {
                sample.push(bits.read_signed(16).ok()?);
                index.push(bits.read_bits(6).ok()?.min(88) as usize);
            }
        }
        for channel in 0..channels {
            if frame % 4096 == 0 {
                pcm.extend_from_slice(&(sample[channel] as i16).to_le_bytes());
                continue;
            }
            let code = bits.read_bits(code_bits).ok()? as usize;
            let step = steps[index[channel]];
            let mut diff = step >> (code_bits - 1);
            for bit in 0..code_bits - 1 {
                if code & (1 << bit) != 0 {
                    diff += step >> (code_bits - 2 - bit);
                }
            }
            if code & (1 << (code_bits - 1)) != 0 {
                sample[channel] -= diff;
            } else {
                sample[channel] += diff;
            }
            sample[channel] = sample[channel].clamp(i16::MIN as i32, i16::MAX as i32);
            index[channel] = (index[channel] as i32 + index_adjust[code & (index_adjust.len() - 1)])
                .clamp(0, 88) as usize;
            pcm.extend_from_slice(&(sample[channel] as i16).to_le_bytes());
        }
    }
    let byte_rate = rate * channels as u32 * 2;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&(channels as u16).to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&((channels * 2) as u16).to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    Some(wav)
}

fn wav_from_pcm(payload: &[u8], flags: u8, sample_count: u32, format: u8) -> Option<Vec<u8>> {
    let rate: u32 = match (flags >> 2) & 0x03 {
        0 => 5_512,
        1 => 11_025,
        2 => 22_050,
        _ => 44_100,
    };
    let channels = if flags & 0x01 != 0 { 2usize } else { 1 };
    let bytes_per_sample = if flags & 0x02 != 0 { 2usize } else { 1 };
    if sample_count == 0
        || u64::from(sample_count) > u64::from(rate) * crate::audio::MAX_DURATION_MS / 1000
    {
        return None;
    }
    let expected = (sample_count as usize)
        .checked_mul(channels)?
        .checked_mul(bytes_per_sample)?;
    if payload.len() != expected {
        return None;
    }
    let output_samples = (sample_count as usize).checked_mul(channels)?;
    let pcm_bytes = output_samples.checked_mul(2)?;
    let pcm_len = u32::try_from(pcm_bytes).ok()?;
    let byte_rate = rate.checked_mul(channels as u32)?.checked_mul(2)?;
    let mut wav = Vec::with_capacity(44usize.checked_add(pcm_bytes)?);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&36u32.checked_add(pcm_len)?.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&(channels as u16).to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&((channels * 2) as u16).to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&pcm_len.to_le_bytes());
    if bytes_per_sample == 1 {
        for (index, &sample) in payload.iter().enumerate() {
            if index % 65536 == 0 && crate::check_cancelled().is_err() {
                return None;
            }
            let signed = (i16::from(sample) - 128) << 8;
            wav.extend_from_slice(&signed.to_le_bytes());
        }
    } else {
        for (index, bytes) in payload.chunks_exact(2).enumerate() {
            if index % 65536 == 0 && crate::check_cancelled().is_err() {
                return None;
            }
            let raw = [bytes[0], bytes[1]];
            let sample = if format == FORMAT_UNCOMPRESSED_NATIVE {
                i16::from_ne_bytes(raw)
            } else {
                i16::from_le_bytes(raw)
            };
            wav.extend_from_slice(&sample.to_le_bytes());
        }
    }
    Some(wav)
}

fn parse_define_sound(tag: &[u8], remaining: usize) -> Result<Sound, SkippedSound> {
    let bad = |reason: &'static str| SkippedSound {
        id: tag.first().copied().unwrap_or(0) as u16
            | ((tag.get(1).copied().unwrap_or(0) as u16) << 8),
        format: tag.get(2).copied().unwrap_or(0) >> 4,
        reason,
    };
    if tag.len() < 7 {
        return Err(bad("tag too short"));
    }
    let id = u16::from_le_bytes([tag[0], tag[1]]);
    let format = tag[2] >> 4;
    let sample_count = u32::from_le_bytes([tag[3], tag[4], tag[5], tag[6]]);
    if format != FORMAT_MP3
        && format != FORMAT_ADPCM
        && format != FORMAT_UNCOMPRESSED_NATIVE
        && format != FORMAT_UNCOMPRESSED_LE
    {
        return Err(SkippedSound {
            id,
            format,
            reason: "non-MP3 sound codec not supported yet",
        });
    }
    if format == FORMAT_ADPCM {
        let channels = if tag[2] & 1 != 0 { 2usize } else { 1 };
        if (sample_count as usize)
            .saturating_mul(channels)
            .saturating_mul(2)
            .saturating_add(44)
            > remaining
        {
            return Err(bad("ADPCM sound exceeds the container audio budget"));
        }
        let Some(frames) = wav_from_adpcm(&tag[7..], tag[2], sample_count) else {
            return Err(SkippedSound {
                id,
                format,
                reason: "malformed or oversized ADPCM sound",
            });
        };
        return Ok(Sound {
            id,
            format,
            codec: "wav".to_string(),
            sample_count,
            seek_samples: 0,
            trimmed_leading: 0,
            frames,
        });
    }
    if format == FORMAT_UNCOMPRESSED_NATIVE || format == FORMAT_UNCOMPRESSED_LE {
        let flags = tag[2];
        let rate = match (flags >> 2) & 0x03 {
            0 => 5_512usize,
            1 => 11_025,
            2 => 22_050,
            _ => 44_100,
        };
        let channels = if flags & 0x01 != 0 { 2usize } else { 1 };
        let output_bytes = (sample_count as usize)
            .checked_mul(channels)
            .and_then(|samples| samples.checked_mul(2))
            .and_then(|bytes| bytes.checked_add(44));
        if u64::from(sample_count) > rate as u64 * crate::audio::MAX_DURATION_MS / 1000
            || output_bytes.is_none_or(|bytes| bytes > remaining)
        {
            return Err(bad("uncompressed sound exceeds the audio budget"));
        }
        let Some(frames) = wav_from_pcm(&tag[7..], flags, sample_count, format) else {
            return Err(bad("malformed uncompressed sound"));
        };
        return Ok(Sound {
            id,
            format,
            codec: "wav".to_string(),
            sample_count,
            seek_samples: 0,
            trimmed_leading: 0,
            frames,
        });
    }
    if tag.len() < 9 {
        return Err(SkippedSound {
            id,
            format,
            reason: "MP3 sound has no audio data",
        });
    }
    let payload = &tag[9..];
    if payload.len() > remaining {
        return Err(bad("sound exceeds the container audio budget"));
    }
    let Some(start) = mp3_frame_start(payload) else {
        return Err(SkippedSound {
            id,
            format,
            reason: "MP3 sound contains no frame sync",
        });
    };
    Ok(Sound {
        id,
        format,
        codec: "mp3".to_string(),
        sample_count,
        seek_samples: i16::from_le_bytes([tag[7], tag[8]]),
        trimmed_leading: start,
        frames: payload[start..].to_vec(),
    })
}

struct StreamSound {
    id: u16,
    format: u8,
    flags: u8,
    sample_count: u32,
    seek_samples: i16,
    frames: Vec<u8>,
    saw_block: bool,
    malformed: bool,
}

fn finish_stream(
    stream: StreamSound,
    sounds: &mut Vec<Sound>,
    skipped: &mut Vec<SkippedSound>,
    audio_budget: usize,
    retained_bytes: &mut usize,
) -> Result<(), SwfError> {
    // Some timelines declare a stream without placing any audio blocks.
    // Keep its ID reserved, but don't report a missing track.
    if !stream.saw_block {
        return Ok(());
    }
    if stream.malformed {
        *retained_bytes = retained_bytes.saturating_sub(stream.frames.len());
        skipped.push(SkippedSound {
            id: stream.id,
            format: stream.format,
            reason: "malformed streaming sound block",
        });
        return Ok(());
    }
    if stream.frames.is_empty() {
        skipped.push(SkippedSound {
            id: stream.id,
            format: stream.format,
            reason: "streaming sound contains no decodable audio frames",
        });
        return Ok(());
    }
    if stream.format == FORMAT_UNCOMPRESSED_NATIVE || stream.format == FORMAT_UNCOMPRESSED_LE {
        let retained_without_stream = retained_bytes.saturating_sub(stream.frames.len());
        let channels = if stream.flags & 1 != 0 { 2usize } else { 1 };
        let output_size = (stream.sample_count as usize)
            .checked_mul(channels)
            .and_then(|samples| samples.checked_mul(2))
            .and_then(|bytes| bytes.checked_add(44));
        if output_size
            .is_none_or(|size| retained_without_stream.saturating_add(size) > audio_budget)
        {
            return Err(SwfError::ResourceLimit);
        }
        let Some(frames) = wav_from_pcm(
            &stream.frames,
            stream.flags,
            stream.sample_count,
            stream.format,
        ) else {
            crate::check_cancelled().map_err(|_| SwfError::Cancelled)?;
            *retained_bytes = retained_without_stream;
            skipped.push(SkippedSound {
                id: stream.id,
                format: stream.format,
                reason: "malformed or oversized uncompressed streaming sound",
            });
            return Ok(());
        };
        *retained_bytes = retained_without_stream + frames.len();
        sounds.push(Sound {
            id: stream.id,
            format: stream.format,
            codec: "wav".to_string(),
            sample_count: stream.sample_count,
            seek_samples: 0,
            trimmed_leading: 0,
            frames,
        });
        return Ok(());
    }
    sounds.push(Sound {
        id: stream.id,
        format: FORMAT_MP3,
        codec: "mp3".to_string(),
        sample_count: stream.sample_count,
        seek_samples: stream.seek_samples,
        trimmed_leading: 0,
        frames: stream.frames,
    });
    Ok(())
}

/// Parse a SWF file image, extracting MP3 `DefineSound`s in file order.
pub fn parse(data: &[u8]) -> Result<SwfSounds, SwfError> {
    parse_mode(data, ParseMode::All)
}

/// Playback must not decode unrelated ADPCM sounds or embedded covers.
#[cfg(test)]
pub(crate) fn parse_sound(data: &[u8], id: u16) -> Result<SwfSounds, SwfError> {
    SoundSource::new(data)?.parse_sound(id)
}

/// Reusable decompressed container. Selected playback still parses all tag
/// bounds, but never decompresses the movie or decodes unrelated sounds again.
pub struct SoundSource {
    version: u8,
    body: Vec<u8>,
}

impl SoundSource {
    pub fn new(data: &[u8]) -> Result<Self, SwfError> {
        let _work = crate::memory::work_guard();
        let (version, body) = body_bytes(data)?;
        Ok(Self { version, body })
    }

    pub fn memory_bytes(&self) -> usize {
        self.body.capacity()
    }

    pub fn parse_sound(&self, id: u16) -> Result<SwfSounds, SwfError> {
        let _work = crate::memory::work_guard();
        parse_body(self.version, &self.body, ParseMode::Sound(id))
    }
}

/// Validate container/tag bounds without materializing audio or images.
pub(crate) fn validate(data: &[u8]) -> Result<(), SwfError> {
    parse_mode(data, ParseMode::Validate).map(|_| ())
}

#[derive(Clone, Copy)]
enum ParseMode {
    All,
    Sound(u16),
    Validate,
}

impl ParseMode {
    fn includes(self, id: u16) -> bool {
        match self {
            Self::All => true,
            Self::Sound(wanted) => wanted == id,
            Self::Validate => false,
        }
    }
}

fn parse_mode(data: &[u8], mode: ParseMode) -> Result<SwfSounds, SwfError> {
    let _work = crate::memory::work_guard();
    let (version, body) = body_bytes(data)?;
    parse_body(version, &body, mode)
}

fn parse_body(version: u8, body: &[u8], mode: ParseMode) -> Result<SwfSounds, SwfError> {
    // Skip FrameSize RECT + FrameRate (2) + FrameCount (2).
    let mut off = rect_len(body)?;
    off = off
        .checked_add(4)
        .filter(|&o| o <= body.len())
        .ok_or(SwfError::TagOverrun)?;

    let mut sounds = Vec::new();
    let audio_budget = crate::memory::working_budget(128 * 1024 * 1024);
    let mut retained_bytes = 0usize;
    let mut skipped = Vec::new();
    let mut jpeg_tables: Option<Vec<u8>> = None;
    let mut cover_candidates: Vec<Vec<u8>> = Vec::new();
    let mut stream: Option<StreamSound> = None;
    let mut next_stream_id = 0x8000u16;
    let mut ended = false;
    while off < body.len() {
        if sounds.len() + skipped.len() >= 4096 {
            return Err(SwfError::ResourceLimit);
        }
        crate::check_cancelled().map_err(|_| SwfError::Cancelled)?;
        if body.len() - off < 2 {
            return Err(SwfError::TagOverrun);
        }
        let head = u16le_at(body, off)?;
        off += 2;
        let code = head >> 6;
        let mut len = (head & 0x3F) as usize;
        if len == 0x3F {
            len = u32le_at(body, off)? as usize;
            off += 4;
        }
        let end = off.checked_add(len).ok_or(SwfError::TagOverrun)?;
        let tag = body.get(off..end).ok_or(SwfError::TagOverrun)?;
        if code == 0 {
            ended = true;
            break; // End tag
        }
        if matches!(mode, ParseMode::All) {
            if code == TAG_JPEG_TABLES && tag.len() <= MAX_COVER_IMAGE_BYTES {
                jpeg_tables = Some(tag.to_vec());
            }
            if let Some(image) = jpeg_from_tag(code, tag, jpeg_tables.as_deref()) {
                cover_candidates.push(image);
                cover_candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.len()));
                cover_candidates.truncate(MAX_COVER_CANDIDATES);
            }
        }
        match code {
            TAG_DEFINE_SOUND if mode.includes(u16le_at(tag, 0).unwrap_or(0)) => {
                match parse_define_sound(tag, audio_budget.saturating_sub(retained_bytes)) {
                    Ok(s) => {
                        retained_bytes += s.frames.len();
                        sounds.push(s);
                    }
                    Err(sk) => skipped.push(sk),
                }
                crate::check_cancelled().map_err(|_| SwfError::Cancelled)?;
            }
            TAG_SOUND_STREAM_HEAD | TAG_SOUND_STREAM_HEAD2 => {
                if let Some(previous) = stream.take() {
                    finish_stream(
                        previous,
                        &mut sounds,
                        &mut skipped,
                        audio_budget,
                        &mut retained_bytes,
                    )?;
                }
                // StreamSoundCompression is the upper nibble of byte 1.
                let format = tag.get(1).copied().unwrap_or(0) >> 4;
                if !mode.includes(next_stream_id) {
                    next_stream_id = next_stream_id.wrapping_add(1);
                } else if format == FORMAT_MP3 && tag.len() >= 6 {
                    stream = Some(StreamSound {
                        id: next_stream_id,
                        format,
                        flags: tag[1],
                        sample_count: 0,
                        seek_samples: i16::from_le_bytes([tag[4], tag[5]]),
                        frames: Vec::new(),
                        saw_block: false,
                        malformed: false,
                    });
                    next_stream_id = next_stream_id.wrapping_add(1);
                } else if (format == FORMAT_UNCOMPRESSED_NATIVE || format == FORMAT_UNCOMPRESSED_LE)
                    && tag.len() >= 4
                {
                    stream = Some(StreamSound {
                        id: next_stream_id,
                        format,
                        flags: tag[1],
                        sample_count: 0,
                        seek_samples: 0,
                        frames: Vec::new(),
                        saw_block: false,
                        malformed: false,
                    });
                    next_stream_id = next_stream_id.wrapping_add(1);
                } else {
                    skipped.push(SkippedSound {
                        id: next_stream_id,
                        format,
                        reason: "non-MP3 or malformed streaming sound",
                    });
                    next_stream_id = next_stream_id.wrapping_add(1);
                }
            }
            TAG_SOUND_STREAM_BLOCK => {
                if let Some(active) = stream.as_mut() {
                    active.saw_block = true;
                    if active.format == FORMAT_MP3 && tag.len() >= 4 {
                        // MP3 blocks start with sample count and seek samples;
                        // the remaining bytes are one or more MPEG frames.
                        active.sample_count = active
                            .sample_count
                            .saturating_add(u16::from_le_bytes([tag[0], tag[1]]) as u32);
                        let payload = &tag[4..];
                        if let Some(start) = mp3_frame_start(payload) {
                            let added = payload.len() - start;
                            if retained_bytes.saturating_add(added) > audio_budget {
                                return Err(SwfError::ResourceLimit);
                            }
                            retained_bytes += added;
                            active.frames.extend_from_slice(&payload[start..]);
                        }
                    } else if active.format == FORMAT_MP3 {
                        active.malformed = true;
                    } else {
                        let channels = if active.flags & 1 != 0 { 2usize } else { 1 };
                        let bytes_per_sample = if active.flags & 2 != 0 { 2usize } else { 1 };
                        let frame_bytes = channels * bytes_per_sample;
                        if tag.is_empty() || tag.len() % frame_bytes != 0 {
                            active.malformed = true;
                        } else {
                            active.sample_count = active
                                .sample_count
                                .saturating_add((tag.len() / frame_bytes) as u32);
                            let added = tag.len();
                            if retained_bytes.saturating_add(added) > audio_budget {
                                return Err(SwfError::ResourceLimit);
                            }
                            retained_bytes += added;
                            active.frames.extend_from_slice(tag);
                        }
                    }
                }
            }
            _ => {}
        }
        off = end;
    }
    if !ended {
        return Err(SwfError::TagOverrun);
    }
    if let Some(stream) = stream {
        finish_stream(
            stream,
            &mut sounds,
            &mut skipped,
            audio_budget,
            &mut retained_bytes,
        )?;
    }
    // Keep a bounded set of the largest candidates, then select the largest
    // one that can actually be decoded. A marker-valid but truncated JPEG must
    // not hide a smaller usable cover later in the movie.
    let cover_image = cover_candidates
        .into_iter()
        .find(|candidate| decodable_cover(candidate));

    Ok(SwfSounds {
        version,
        sounds,
        skipped,
        cover_image,
    })
}

const MAX_COVER_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_COVER_CANDIDATES: usize = 8;

fn decodable_cover(bytes: &[u8]) -> bool {
    let Ok(mut reader) = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() else {
        return false;
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(crate::memory::working_budget(128 * 1024 * 1024) as u64);
    reader.limits(limits);
    reader.decode().is_ok()
}

fn jpeg_from_tag(code: u16, tag: &[u8], jpeg_tables: Option<&[u8]>) -> Option<Vec<u8>> {
    let image_data = match code {
        TAG_DEFINE_BITS_JPEG2 => tag.get(2..)?,
        TAG_DEFINE_BITS_JPEG3 => {
            let jpeg_len = u32le_at(tag, 2).ok()? as usize;
            tag.get(6usize..6usize.checked_add(jpeg_len)?)?
        }
        TAG_DEFINE_BITS_JPEG4 => {
            let jpeg_len = u32le_at(tag, 2).ok()? as usize;
            tag.get(8usize..8usize.checked_add(jpeg_len)?)?
        }
        TAG_DEFINE_BITS => {
            let tables = jpeg_tables?;
            let data = tag.get(2..)?;
            if tables.len() < 4 || !tables.starts_with(&[0xff, 0xd8]) {
                return None;
            }
            let tables_end = if tables.ends_with(&[0xff, 0xd9]) {
                tables.len() - 2
            } else {
                tables.len()
            };
            let data = data.strip_prefix(&[0xff, 0xd8]).unwrap_or(data);
            let mut combined = Vec::with_capacity(tables_end.saturating_add(data.len()));
            combined.extend_from_slice(&tables[..tables_end]);
            combined.extend_from_slice(data);
            if !combined.ends_with(&[0xff, 0xd9]) {
                combined.extend_from_slice(&[0xff, 0xd9]);
            }
            return valid_jpeg(combined);
        }
        _ => return None,
    };
    valid_jpeg(image_data.to_vec())
}

fn valid_jpeg(image: Vec<u8>) -> Option<Vec<u8>> {
    if image.len() > MAX_COVER_IMAGE_BYTES {
        return None;
    }
    // Some SWF JPEG2 tags concatenate the shared JPEG tables (SOI…EOI) and the
    // image (SOI…EOI). Merge both streams into one JPEG: retain the tables and
    // image markers, but remove the intermediate EOI/SOI pair.
    let image = image
        .windows(4)
        .rposition(|window| window == [0xff, 0xd9, 0xff, 0xd8])
        .map(|offset| {
            let mut merged = Vec::with_capacity(image.len() - 4);
            merged.extend_from_slice(&image[..offset]);
            merged.extend_from_slice(&image[offset + 4..]);
            merged
        })
        .unwrap_or(image);
    (image.starts_with(&[0xff, 0xd8]) && image.ends_with(&[0xff, 0xd9])).then_some(image)
}

#[cfg(test)]
mod tests;
