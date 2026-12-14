use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

#[cfg(test)]
use leviathan_dsp::sampler::MAX_WAVE_LEN;

#[derive(Clone, Debug)]
pub struct DecodedWav {
    pub name: String,
    pub samples: Arc<[i16]>,
    pub c4_rate_hz: f32,
    pub original_frames: usize,
    pub original_sr: u32,
    pub peaks: [f32; 64],
}

pub fn load_wav_file(path: &Path, limit: usize) -> Result<DecodedWav, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Read error: {e}"))?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sample.wav")
        .to_string();
    decode_sampler_wav(&name, &bytes, limit)
}

#[cfg(test)]
pub fn decode_wav_bytes(name: &str, bytes: &[u8]) -> Result<DecodedWav, String> {
    decode_sampler_wav(name, bytes, MAX_WAVE_LEN)
}

pub fn decode_sampler_wav(name: &str, bytes: &[u8], limit: usize) -> Result<DecodedWav, String> {
    let (sample_rate, mono) = decode_mono(bytes, usize::MAX)?;
    let num_frames = mono.len();
    if num_frames < 2 {
        return Err("WAV contains fewer than 2 sample frames".into());
    }
    make_sample_bank(name, sample_rate, mono, limit)
}

pub const MAX_WAV_BYTES: u64 = 64 * 1024 * 1024;

pub fn load_kit_wav(path: &Path) -> Result<(String, u32, Vec<i16>), String> {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("sample.wav");
    let file = std::fs::File::open(path).map_err(|e| format!("Read error: {e}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_WAV_BYTES + 1).read_to_end(&mut bytes)
        .map_err(|e| format!("Read error: {e}"))?;
    decode_kit_wav(name, &bytes)
}

pub fn decode_kit_wav(name: &str, bytes: &[u8]) -> Result<(String, u32, Vec<i16>), String> {
    if bytes.len() as u64 > MAX_WAV_BYTES {
        return Err("Kit WAV exceeds 64 MiB".into());
    }
    let (rate, mono) = decode_mono(bytes, leviathan_dsp::otis_kit::MAX_FRAMES)?;
    let pcm = mono.into_iter().map(|s| (s * 32_768.0).round() as i16).collect();
    Ok((name.to_owned(), rate, pcm))
}

struct WavLayout {
    tag: u16,
    channels: usize,
    rate: u32,
    bits: u16,
    data_start: u64,
    data_size: u64,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    complete: bool,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    standard_subformat: bool,
}

fn read_layout(reader: &mut (impl Read + Seek), len: u64) -> Result<WavLayout, String> {
    let mut header = [0; 12];
    if len < 44
        || reader.read_exact(&mut header).is_err()
        || &header[..4] != b"RIFF"
        || &header[8..] != b"WAVE"
    {
        return Err("Expected a RIFF/WAVE file".into());
    }

    let mut layout = WavLayout {
        tag: 0, channels: 0, rate: 0, bits: 0, data_start: 0, data_size: 0,
        complete: false, standard_subformat: true,
    };
    let read_error = |error| format!("WAV read error: {error}");
    let mut pos = 12;
    while pos + 8 <= len {
        let mut chunk = [0; 8];
        reader.seek(SeekFrom::Start(pos)).map_err(read_error)?;
        reader.read_exact(&mut chunk).map_err(read_error)?;
        let chunk_len = u64::from(u32::from_le_bytes(chunk[4..].try_into().unwrap()));
        let start = pos + 8;
        let available = chunk_len.min(len - start);

        if &chunk[..4] == b"fmt " && available >= 16 {
            let mut fmt = [0; 40];
            reader.read_exact(&mut fmt[..available.min(40) as usize]).map_err(read_error)?;
            let word = |offset| u16::from_le_bytes([fmt[offset], fmt[offset + 1]]);
            layout.tag = word(0);
            layout.channels = usize::from(word(2));
            layout.rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
            layout.bits = word(14);
            layout.standard_subformat = true;
            if layout.tag == 0xfffe && available >= 26 {
                layout.tag = word(24);
                layout.standard_subformat = available >= 40
                    && word(16) >= 22
                    && fmt[26..] == [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
            }
        } else if &chunk[..4] == b"data" {
            layout.data_start = start;
            layout.data_size = available;
            layout.complete = available == chunk_len;
            if layout.tag != 0 {
                break;
            }
        }
        pos = start + available + (chunk_len & 1);
    }
    if layout.channels == 0 || layout.rate == 0 {
        return Err("Missing or invalid WAV fmt chunk".into());
    }
    if layout.data_start == 0 {
        return Err("Missing WAV data chunk".into());
    }
    Ok(layout)
}

#[derive(Clone, Copy)]
enum SampleEncoding {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
    Float64,
}

impl SampleEncoding {
    fn from_layout(layout: &WavLayout) -> Result<Self, String> {
        match (layout.tag, layout.bits) {
            (1, 8) => Ok(Self::Pcm8),
            (1, 16) => Ok(Self::Pcm16),
            (1, 24) => Ok(Self::Pcm24),
            (1, 32) => Ok(Self::Pcm32),
            (3, 32) => Ok(Self::Float32),
            (3, 64) => Ok(Self::Float64),
            (tag, bits) => Err(format!("Unsupported WAV encoding (tag={tag}, bits={bits})")),
        }
    }

    fn decode(self, bytes: &[u8]) -> f32 {
        match self {
            Self::Pcm8 => (f32::from(bytes[0]) - 128.0) * (1.0 / 128.0),
            Self::Pcm16 => f32::from(i16::from_le_bytes(bytes.try_into().unwrap())) * (1.0 / 32_768.0),
            Self::Pcm24 => {
                let v = i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8;
                v as f32 * (1.0 / 8_388_608.0)
            }
            Self::Pcm32 => i32::from_le_bytes(bytes.try_into().unwrap()) as f32 * (1.0 / 2_147_483_648.0),
            Self::Float32 => f32::from_le_bytes(bytes.try_into().unwrap()),
            Self::Float64 => f64::from_le_bytes(bytes.try_into().unwrap()) as f32,
        }
    }
}

fn decode_mono(bytes: &[u8], max_frames: usize) -> Result<(u32, Vec<f32>), String> {
    let layout = read_layout(&mut Cursor::new(bytes), bytes.len() as u64)?;
    let raw_data = &bytes[layout.data_start as usize..][..layout.data_size as usize];
    let bytes_per_sample = usize::from(layout.bits / 8);
    if bytes_per_sample == 0 {
        return Err(format!("Unsupported bit depth: {}", layout.bits));
    }
    let stride = bytes_per_sample * layout.channels;
    let frames = raw_data.len() / stride;
    if frames < 2 {
        return Err("WAV contains fewer than 2 sample frames".into());
    }
    if frames > max_frames {
        return Err("WAV exceeds the kit frame budget".into());
    }
    let encoding = SampleEncoding::from_layout(&layout)?;
    let ch_scale = 1.0 / layout.channels as f32;
    let mut mono = Vec::with_capacity(frames);
    for frame in raw_data.chunks_exact(stride) {
        let mut sum = 0.0;
        for bytes in frame.chunks_exact(bytes_per_sample) {
            let s = encoding.decode(bytes);
            if s.is_finite() {
                sum += s.clamp(-1.0, 1.0);
            }
        }
        mono.push((sum * ch_scale).clamp(-1.0, 1.0));
    }
    Ok((layout.rate, mono))
}

#[cfg(not(target_os = "android"))]
pub(crate) struct StereoWavReader {
    reader: io::BufReader<std::fs::File>,
    encoding: SampleEncoding,
    bytes_per_sample: usize,
    pub rate: u32,
    pub frames: u32,
}

#[cfg(not(target_os = "android"))]
impl StereoWavReader {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("Open error: {e}"))?;
        Self::from_file(file)
    }

    pub(crate) fn from_file(file: std::fs::File) -> Result<Self, String> {
        let len = file.metadata().map_err(|e| format!("WAV metadata error: {e}"))?.len();
        let mut reader = io::BufReader::new(file);
        let layout = read_layout(&mut reader, len)?;
        if layout.channels != 2 {
            return Err(format!("Mastering requires a stereo WAV, got {} channels", layout.channels));
        }
        let encoding = SampleEncoding::from_layout(&layout)?;
        if matches!(encoding, SampleEncoding::Pcm8) || !layout.standard_subformat {
            return Err("Mastering requires 16/24/32-bit PCM or 32/64-bit float WAV".into());
        }
        let bytes_per_sample = usize::from(layout.bits / 8);
        let stride = (2 * bytes_per_sample) as u64;
        if !layout.complete || layout.data_size % stride != 0 {
            return Err("WAV data chunk contains an incomplete frame or is truncated".into());
        }
        let frames = (layout.data_size / stride) as u32;
        if frames == 0 {
            return Err("WAV contains no sample frames".into());
        }
        reader.seek(SeekFrom::Start(layout.data_start)).map_err(|e| format!("Seek error: {e}"))?;
        Ok(Self { reader, encoding, bytes_per_sample, rate: layout.rate, frames })
    }

    /// Skip complete stereo frames from the current reader position without
    /// decoding them. Used for bounded mastering previews.
    pub(crate) fn skip_frames(&mut self, frames: u32) -> io::Result<()> {
        let bytes = i64::from(frames) * self.bytes_per_sample as i64 * 2;
        self.reader.seek(SeekFrom::Current(bytes))?;
        Ok(())
    }

    pub(crate) fn read_frame(&mut self) -> io::Result<[f32; 2]> {
        let mut bytes = [0; 16];
        let n = self.bytes_per_sample;
        self.reader.read_exact(&mut bytes[..2 * n])?;
        let frame = [self.encoding.decode(&bytes[..n]), self.encoding.decode(&bytes[n..2 * n])];
        if frame.iter().any(|sample| !sample.is_finite()) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "WAV contains a non-finite sample"));
        }
        Ok(frame)
    }
}

fn decode_sample(raw_data: &[u8], off: usize, fmt_tag: u16, bits_per_sample: u16) -> Result<f32, String> {
    Ok(match (fmt_tag, bits_per_sample) {
        (1, 8) => (raw_data[off] as f32 - 128.0) * (1.0 / 128.0),
        (1, 16) => {
            i16::from_le_bytes([raw_data[off], raw_data[off + 1]]) as f32
                * (1.0 / 32_768.0)
        }
        (1, 24) => {
            let v = (raw_data[off] as i32)
                | ((raw_data[off + 1] as i32) << 8)
                | (((raw_data[off + 2] as i8) as i32) << 16);
            v as f32 * (1.0 / 8_388_608.0)
        }
        (1, 32) => {
            i32::from_le_bytes([
                raw_data[off],
                raw_data[off + 1],
                raw_data[off + 2],
                raw_data[off + 3],
            ]) as f32
                * (1.0 / 2_147_483_648.0)
        }
        (3, 32) => f32::from_le_bytes([
            raw_data[off],
            raw_data[off + 1],
            raw_data[off + 2],
            raw_data[off + 3],
        ]),
        (3, 64) => f64::from_le_bytes([
            raw_data[off],
            raw_data[off + 1],
            raw_data[off + 2],
            raw_data[off + 3],
            raw_data[off + 4],
            raw_data[off + 5],
            raw_data[off + 6],
            raw_data[off + 7],
        ]) as f32,
        _ => {
            return Err(format!(
                "Unsupported WAV encoding (tag={fmt_tag}, bits={bits_per_sample})"
            ))
        }
    })
}

/// Seek over headers before committing any decoded clip memory.
pub struct ClipWav {
    reader: BufReader<std::fs::File>,
    pub rate: u32,
    pub frames: usize,
    stride: usize,
    channels: usize,
    format: u16,
    bits: u16,
}

impl ClipWav {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::read_header(path).map_err(|error| error.to_string())
    }

    fn read_header(path: &Path) -> io::Result<Self> {
        let invalid = |message: &'static str| io::Error::new(io::ErrorKind::InvalidData, message);
        let file = std::fs::File::open(path)?;
        let file_size = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let mut riff = [0; 12];
        reader.read_exact(&mut riff)?;
        if &riff[..4] != b"RIFF" || &riff[8..] != b"WAVE" {
            return Err(invalid("Expected a RIFF/WAVE file"));
        }
        let end = 8 + u64::from(u32::from_le_bytes(riff[4..8].try_into().unwrap()));
        if end > file_size || end < 12 {
            return Err(invalid("Truncated WAV"));
        }
        let mut position = 12;
        let mut format = None;
        let mut data = None;
        while position + 8 <= end {
            let mut header = [0; 8];
            reader.seek(SeekFrom::Start(position))?;
            reader.read_exact(&mut header)?;
            let bytes = u64::from(u32::from_le_bytes(header[4..].try_into().unwrap()));
            let start = position + 8;
            if start + bytes > end {
                return Err(invalid("Truncated WAV chunk"));
            }
            if &header[..4] == b"fmt " && bytes >= 16 {
                let mut fmt = [0; 40];
                reader.read_exact(&mut fmt[..bytes.min(40) as usize])?;
                let mut tag = u16::from_le_bytes([fmt[0], fmt[1]]);
                if tag == 0xfffe {
                    const SUBTYPE_TAIL: [u8; 14] = [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
                    if bytes < 40 || fmt[26..40] != SUBTYPE_TAIL {
                        return Err(invalid("Unsupported extensible WAV encoding"));
                    }
                    tag = u16::from_le_bytes([fmt[24], fmt[25]]);
                }
                let channels = usize::from(u16::from_le_bytes([fmt[2], fmt[3]]));
                let rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
                let stride = usize::from(u16::from_le_bytes([fmt[12], fmt[13]]));
                let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
                if !matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64))
                    || !matches!(channels, 1 | 2)
                    || !(1_000..=768_000).contains(&rate)
                    || stride != channels * usize::from(bits / 8)
                {
                    return Err(invalid("Clips require mono or stereo PCM or float WAV"));
                }
                format = Some((tag, channels, rate, stride, bits));
            } else if &header[..4] == b"data" {
                data = Some((start, bytes));
            }
            if let (Some((format, channels, rate, stride, bits)), Some((start, bytes))) = (format, data) {
                if bytes % stride as u64 != 0 || bytes == 0 {
                    return Err(invalid("WAV data must contain complete sample frames"));
                }
                reader.seek(SeekFrom::Start(start))?;
                return Ok(Self {
                    reader, rate, frames: (bytes / stride as u64) as usize, stride, channels, format, bits,
                });
            }
            position = start + bytes + (bytes & 1);
        }
        Err(invalid("Missing WAV format or data chunk"))
    }

    pub fn decode(mut self) -> Result<Vec<[f32; 2]>, String> {
        let mut frames = Vec::new();
        frames.try_reserve_exact(self.frames)
            .map_err(|error| format!("Could not allocate clip audio: {error}"))?;
        let mut buffer = [0; 16 * 1024];
        let bytes_per_sample = usize::from(self.bits / 8);
        while frames.len() < self.frames {
            let count = (self.frames - frames.len()).min(buffer.len() / self.stride);
            let bytes = &mut buffer[..count * self.stride];
            self.reader.read_exact(bytes).map_err(|error| error.to_string())?;
            for frame in bytes.chunks_exact(self.stride) {
                let left = decode_sample(frame, 0, self.format, self.bits)?;
                let right = if self.channels == 2 {
                    decode_sample(frame, bytes_per_sample, self.format, self.bits)?
                } else {
                    left
                };
                frames.push([left, right].map(|sample| {
                    if sample.is_finite() { sample } else { 0.0 }
                }));
            }
        }
        Ok(frames)
    }
}

fn make_sample_bank(name: &str, sample_rate: u32, mono: Vec<f32>, limit: usize) -> Result<DecodedWav, String> {
    let num_frames = mono.len();
    let (pcm_vec, c4_rate_hz) = if mono.len() <= limit {
        let pcm: Vec<i16> = mono
            .iter()
            .map(|&s| (s.clamp(-1.0, 1.0) * 32_767.0) as i16)
            .collect();
        (pcm, sample_rate as f32)
    } else {
        let mut pcm = Vec::with_capacity(limit);
        let ratio = mono.len() as f64 / limit as f64;
        for i in 0..limit {
            let s0 = (i as f64 * ratio) as usize;
            let s1 = (((i + 1) as f64 * ratio) as usize)
                .max(s0 + 1)
                .min(mono.len());
            let mut acc = 0.0_f32;
            for &v in &mono[s0..s1] {
                acc += v;
            }
            let avg = (acc / (s1 - s0) as f32).clamp(-1.0, 1.0);
            pcm.push((avg * 32_767.0) as i16);
        }
        let eff_sr = (sample_rate as f64 / ratio) as f32;
        (pcm, eff_sr)
    };

    let peaks = sample_peaks(&pcm_vec);
    Ok(DecodedWav {
        name: name.to_string(),
        samples: Arc::from(pcm_vec.into_boxed_slice()),
        c4_rate_hz,
        original_frames: num_frames,
        original_sr: sample_rate,
        peaks,
    })
}

pub fn sample_peaks(pcm: &[i16]) -> [f32; 64] {
    let mut peaks = [0.0_f32; 64];
    for (bin, slot) in peaks.iter_mut().enumerate() {
        let i0 = (bin * pcm.len()) / 64;
        let i1 = (((bin + 1) * pcm.len()) / 64)
            .max(i0 + 1)
            .min(pcm.len());
        let mut max_abs = 0.0_f32;
        for &s in &pcm[i0..i1] {
            let a = (s as f32 / 32_768.0).abs();
            if a > max_abs {
                max_abs = a;
            }
        }
        *slot = max_abs.clamp(0.0, 1.0);
    }

    peaks
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavEncoding {
    Pcm16,
    Pcm24,
    Float32,
}

impl WavEncoding {
    fn bits(self) -> u16 {
        match self {
            Self::Pcm16 => 16,
            Self::Pcm24 => 24,
            Self::Float32 => 32,
        }
    }

    fn format_size(self, channels: u16) -> u32 {
        if channels > 2 {
            40
        } else if self == Self::Float32 {
            18
        } else {
            16
        }
    }

    fn riff_overhead(self, channels: u16) -> u32 {
        let fact_bytes = if self == Self::Float32 { 12 } else { 0 };
        20 + self.format_size(channels) + fact_bytes
    }

    fn frame_bytes(self, channels: u16) -> u32 {
        u32::from(self.bits() / 8) * u32::from(channels)
    }

    pub fn max_frames(self) -> u32 {
        self.max_frames_for(2)
    }

    pub fn max_frames_for(self, channels: u16) -> u32 {
        // An odd-sized data chunk needs one pad byte inside RIFF.
        (u32::MAX - 1 - self.riff_overhead(channels))
            .checked_div(self.frame_bytes(channels))
            .unwrap_or(0)
    }
}

fn pcm16_sample(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * 32_768.0).round() as i16
}

fn pcm24_sample(sample: f32) -> i32 {
    ((sample.clamp(-1.0, 1.0) * 8_388_608.0).round() as i32).min(8_388_607)
}

pub(crate) fn encoded_frame(encoding: WavEncoding, frame: [f32; 2]) -> [f32; 2] {
    match encoding {
        WavEncoding::Pcm16 => frame.map(|s| f32::from(pcm16_sample(s)) * (1.0 / 32_768.0)),
        WavEncoding::Pcm24 => frame.map(|s| pcm24_sample(s) as f32 / 8_388_608.0),
        WavEncoding::Float32 => frame,
    }
}

pub type StereoWav<W> = WavWriter<W, 2>;

pub struct WavWriter<W: Write, const CHANNELS: usize> {
    writer: W,
    encoding: WavEncoding,
    remaining: u32,
    pad: bool,
}

impl<W: Write, const CHANNELS: usize> WavWriter<W, CHANNELS> {
    pub fn new(mut writer: W, encoding: WavEncoding, rate: u32, frames: u32) -> io::Result<Self> {
        let invalid_channels = || {
            io::Error::new(io::ErrorKind::InvalidInput, "Invalid WAV channel count")
        };
        let channels = u16::try_from(CHANNELS).map_err(|_| invalid_channels())?;
        if channels == 0 {
            return Err(invalid_channels());
        }
        let block_align = u16::try_from(encoding.frame_bytes(channels))
            .map_err(|_| invalid_channels())?;
        if frames > encoding.max_frames_for(channels) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Export exceeds RIFF/WAV size"));
        }
        let byte_rate = rate
            .checked_mul(u32::from(block_align))
            .filter(|&bytes| bytes > 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid WAV sample rate"))?;
        let data_size = frames * u32::from(block_align);
        let pad = data_size & 1;
        let float = encoding == WavEncoding::Float32;
        let extensible = channels > 2;
        let subformat = if float { 3_u16 } else { 1_u16 };
        let format_tag = if extensible { 0xfffe } else { subformat };
        let format_size = encoding.format_size(channels);

        writer.write_all(b"RIFF")?;
        writer.write_all(&(encoding.riff_overhead(channels) + data_size + pad).to_le_bytes())?;
        writer.write_all(b"WAVEfmt ")?;
        writer.write_all(&format_size.to_le_bytes())?;
        writer.write_all(&format_tag.to_le_bytes())?;
        writer.write_all(&channels.to_le_bytes())?;
        writer.write_all(&rate.to_le_bytes())?;
        writer.write_all(&byte_rate.to_le_bytes())?;
        writer.write_all(&block_align.to_le_bytes())?;
        writer.write_all(&encoding.bits().to_le_bytes())?;
        if extensible {
            writer.write_all(&22_u16.to_le_bytes())?;
            writer.write_all(&encoding.bits().to_le_bytes())?;
            // Discrete channels in file order, with no speaker positions.
            writer.write_all(&0_u32.to_le_bytes())?;
            writer.write_all(&u32::from(subformat).to_le_bytes())?;
            writer.write_all(&[0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71])?;
        } else if float {
            writer.write_all(&0_u16.to_le_bytes())?;
        }
        if float {
            writer.write_all(b"fact")?;
            writer.write_all(&4_u32.to_le_bytes())?;
            writer.write_all(&frames.to_le_bytes())?;
        }
        writer.write_all(b"data")?;
        writer.write_all(&data_size.to_le_bytes())?;
        Ok(Self { writer, encoding, remaining: frames, pad: pad != 0 })
    }

    pub fn write_frame(&mut self, frame: [f32; CHANNELS]) -> io::Result<()> {
        if self.remaining == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Too many WAV frames"));
        }
        let frame = frame.map(|s| if s.is_finite() { s } else { 0.0 });
        match self.encoding {
            WavEncoding::Pcm16 => {
                let bytes = frame.map(|s| pcm16_sample(s).to_le_bytes());
                self.writer.write_all(bytes.as_flattened())?;
            }
            WavEncoding::Pcm24 => {
                let bytes = frame.map(|s| {
                    let [lo, mid, hi, _] = pcm24_sample(s).to_le_bytes();
                    [lo, mid, hi]
                });
                self.writer.write_all(bytes.as_flattened())?;
            }
            WavEncoding::Float32 => {
                self.writer.write_all(frame.map(f32::to_le_bytes).as_flattened())?;
            }
        }
        self.remaining -= 1;
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        if self.remaining != 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "WAV export ended early"));
        }
        if self.pad {
            self.writer.write_all(&[0])?;
        }
        self.writer.flush()?;
        Ok(self.writer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_pcm16_wav(sr: u32, frames: &[i16]) -> Vec<u8> {
        let data_bytes = (frames.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + 8 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"JUNK");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sr.to_le_bytes());
        out.extend_from_slice(&(sr * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in frames {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn decodes_16bit_wav_and_preserves_short_rate() {
        let src: Vec<i16> = (0..1024)
            .map(|i| if i % 16 < 8 { 20_000 } else { -20_000 })
            .collect();
        let bytes = build_pcm16_wav(44_100, &src);
        let wav = decode_wav_bytes("kick.wav", &bytes).expect("valid wav");
        assert_eq!(wav.samples.len(), 1024);
        assert!((wav.c4_rate_hz - 44_100.0).abs() < 1.0);
        assert!(wav.peaks.iter().any(|&p| p > 0.5));
    }

    #[test]
    fn downsamples_long_wav_into_8192_frames_preserving_duration() {
        let src: Vec<i16> = (0..24_000)
            .map(|i| if i % 32 < 16 { 16_000 } else { -16_000 })
            .collect();
        let bytes = build_pcm16_wav(48_000, &src);
        let wav = decode_wav_bytes("loop.wav", &bytes).expect("valid wav");
        assert_eq!(wav.samples.len(), MAX_WAVE_LEN);
        let duration_s = wav.samples.len() as f32 / wav.c4_rate_hz;
        assert!((duration_s - 0.50).abs() < 0.01);
    }
}

#[cfg(test)]
#[test]
fn pcm24_odd_data_size_is_padded_outside_the_data_chunk() {
    let mut wav = WavWriter::<_, 1>::new(Vec::new(), WavEncoding::Pcm24, 48000, 1).unwrap();
    wav.write_frame([-0.5]).unwrap();
    let bytes = wav.finish().unwrap();
    assert_eq!(&bytes[4..8], &40_u32.to_le_bytes());
    assert_eq!(&bytes[40..44], &3_u32.to_le_bytes());
    assert_eq!(&bytes[44..], &[0, 0, 192, 0]);
}
