use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

/// Decoded WAV audio container (interleaved `f32` samples normalized to `-1.0..=1.0`).
#[derive(Debug, Clone)]
pub struct WavData {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl WavData {
    pub fn num_frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }

    /// Extracts a single channel (`0 = Left`, `1 = Right`, etc.).
    pub fn channel(&self, ch: usize) -> Vec<f32> {
        let stride = self.channels as usize;
        if stride == 0 || ch >= stride {
            return Vec::new();
        }
        self.samples.iter().skip(ch).step_by(stride).copied().collect()
    }

    /// Downmixes to mono by averaging all channels per frame.
    pub fn to_mono(&self) -> Vec<f32> {
        let stride = self.channels as usize;
        if stride == 0 {
            return Vec::new();
        }
        if stride == 1 {
            return self.samples.clone();
        }
        let inv = 1.0 / stride as f32;
        self.samples
            .chunks_exact(stride)
            .map(|frame| frame.iter().sum::<f32>() * inv)
            .collect()
    }
}

/// Reads an uncompressed PCM (16-bit or 24-bit signed int) or 32-bit IEEE float WAV file.
///
/// Zero external dependencies. Handy for loading impulse responses and real audio test fixtures.
pub fn read_wav<P: AsRef<Path>>(path: P) -> io::Result<WavData> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;

    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a valid RIFF/WAVE file",
        ));
    }

    let mut audio_format: Option<u16> = None;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let chunk_id = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(chunk_size).min(bytes.len());
        let payload = &bytes[payload_start..payload_end];

        if chunk_id == b"fmt " {
            if payload.len() < 16 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "fmt chunk too short",
                ));
            }
            let raw_fmt = u16::from_le_bytes([payload[0], payload[1]]);
            channels = u16::from_le_bytes([payload[2], payload[3]]);
            sample_rate = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
            bits_per_sample = u16::from_le_bytes([payload[14], payload[15]]);

            // Handle WAVE_FORMAT_EXTENSIBLE (0xFFFE) by inspecting the first 2 bytes of SubFormat GUID
            audio_format = if raw_fmt == 0xFFFE && payload.len() >= 40 {
                Some(u16::from_le_bytes([payload[24], payload[25]]))
            } else {
                Some(raw_fmt)
            };
        } else if chunk_id == b"data" {
            data_slice = Some(payload);
        }

        // RIFF chunks are word-aligned (padded to even byte boundary)
        pos = payload_start.saturating_add(chunk_size + (chunk_size & 1));
    }

    let fmt = audio_format.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing fmt chunk in WAV")
    })?;
    let data = data_slice.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing data chunk in WAV")
    })?;

    let samples = match (fmt, bits_per_sample) {
        // PCM 16-bit signed little-endian
        (1, 16) => data
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect(),
        // PCM 24-bit signed little-endian
        (1, 24) => data
            .chunks_exact(3)
            .map(|c| {
                let sign = if c[2] & 0x80 != 0 { 0xFF } else { 0x00 };
                let val = i32::from_le_bytes([c[0], c[1], c[2], sign]);
                val as f32 / 8_388_608.0
            })
            .collect(),
        // IEEE Float 32-bit little-endian
        (3, 32) => data
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "unsupported WAV format={fmt}, bits_per_sample={bits_per_sample} (supported: 16/24-bit PCM, 32-bit float)"
                ),
            ));
        }
    };

    Ok(WavData {
        sample_rate,
        channels,
        samples,
    })
}

/// Writes a mono 32-bit IEEE float WAV file (`format = 3`) with zero external dependencies.
pub fn write_wav_f32<P: AsRef<Path>>(path: P, sample_rate: u32, samples: &[f32]) -> io::Result<()> {
    write_wav_f32_interleaved(path, sample_rate, 1, samples)
}

/// Writes a multi-channel interleaved 32-bit IEEE float WAV file.
pub fn write_wav_f32_interleaved<P: AsRef<Path>>(
    path: P,
    sample_rate: u32,
    channels: u16,
    samples: &[f32],
) -> io::Result<()> {
    let file = File::create(path)?;
    let mut w = BufWriter::new(file);

    let bits_per_sample: u16 = 32;
    let byte_rate: u32 = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
    let block_align: u16 = channels * (bits_per_sample / 8);
    let data_bytes: u32 = (samples.len() * 4) as u32;
    let riff_size: u32 = 36 + data_bytes;

    w.write_all(b"RIFF")?;
    w.write_all(&riff_size.to_le_bytes())?;
    w.write_all(b"WAVE")?;

    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&3u16.to_le_bytes())?;
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&bits_per_sample.to_le_bytes())?;

    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    for &s in samples {
        w.write_all(&s.to_le_bytes())?;
    }
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_f32_stereo_write_and_read_round_trip() {
        let path = std::env::temp_dir().join("dsp_core_round_trip_test.wav");
        let interleaved = vec![0.25f32, -0.5, 0.75, -0.25, 0.0, 1.0];

        write_wav_f32_interleaved(&path, 48_000, 2, &interleaved).unwrap();
        let loaded = read_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(loaded.sample_rate, 48_000);
        assert_eq!(loaded.channels, 2);
        assert_eq!(loaded.num_frames(), 3);
        assert_eq!(loaded.samples, interleaved);
        assert_eq!(loaded.channel(0), vec![0.25, 0.75, 0.0]);
        assert_eq!(loaded.channel(1), vec![-0.5, -0.25, 1.0]);
        assert_eq!(loaded.to_mono(), vec![-0.125, 0.25, 0.5]);
    }
}
