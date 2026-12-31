use std::fmt::Write as _;
use std::io;
use std::path::Path;

use crate::fft::{analyze_spectrum, SpectrumSnapshot, WindowType};
use crate::wav::write_wav_f32;

/// Summary statistics for a single audio frame/block.
#[derive(Debug, Clone, Copy)]
pub struct FrameStats {
    pub frame_index: usize,
    pub sample_offset: usize,
    pub num_samples: usize,
    pub peak: f32,
    pub rms: f32,
    pub rms_db: f32,
    pub dc_offset: f32,
    pub zero_crossings: usize,
    pub nan_or_inf_count: usize,
    pub clipped_count: usize,
}

impl FrameStats {
    pub fn compute(
        frame_index: usize,
        sample_offset: usize,
        samples: &[f32],
        clip_threshold: f32,
    ) -> Self {
        let num_samples = samples.len();
        if num_samples == 0 {
            return Self {
                frame_index,
                sample_offset,
                num_samples: 0,
                peak: 0.0,
                rms: 0.0,
                rms_db: -240.0,
                dc_offset: 0.0,
                zero_crossings: 0,
                nan_or_inf_count: 0,
                clipped_count: 0,
            };
        }

        let mut peak = 0.0f32;
        let mut sum = 0.0f64;
        let mut sum_sq = 0.0f64;
        let mut zero_crossings = 0usize;
        let mut nan_or_inf_count = 0usize;
        let mut clipped_count = 0usize;
        let mut prev = samples[0];

        for (i, &s) in samples.iter().enumerate() {
            if !s.is_finite() {
                nan_or_inf_count += 1;
                continue;
            }
            let abs = s.abs();
            if abs > peak {
                peak = abs;
            }
            if abs > clip_threshold {
                clipped_count += 1;
            }
            sum += s as f64;
            sum_sq += (s as f64) * (s as f64);

            if i > 0 && ((prev < 0.0 && s >= 0.0) || (prev >= 0.0 && s < 0.0)) {
                zero_crossings += 1;
            }
            prev = s;
        }

        let valid = (num_samples - nan_or_inf_count).max(1) as f64;
        let rms = (sum_sq / valid).sqrt() as f32;
        let rms_db = 20.0 * rms.max(1e-12).log10();
        let dc_offset = (sum / valid) as f32;

        Self {
            frame_index,
            sample_offset,
            num_samples,
            peak,
            rms,
            rms_db,
            dc_offset,
            zero_crossings,
            nan_or_inf_count,
            clipped_count,
        }
    }
}

/// Complete captured record of a single audio frame (time-domain samples + stats + optional spectrum).
#[derive(Debug, Clone)]
pub struct FrameRecord {
    pub stats: FrameStats,
    pub samples: Vec<f32>,
    pub spectrum: Option<SpectrumSnapshot>,
}

/// Frame-by-frame audio debugger for offline DSP testing, spectral inspection, and WAV capture.
pub struct FrameDebugger {
    sample_rate: f32,
    capture_spectrum: bool,
    window: WindowType,
    clip_threshold: f32,
    total_samples: usize,
    frames: Vec<FrameRecord>,
}

impl FrameDebugger {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            capture_spectrum: true,
            window: WindowType::Hann,
            clip_threshold: 1.0,
            total_samples: 0,
            frames: Vec::new(),
        }
    }

    pub fn with_spectrum(mut self, enabled: bool, window: WindowType) -> Self {
        self.capture_spectrum = enabled;
        self.window = window;
        self
    }

    pub fn with_clip_threshold(mut self, threshold: f32) -> Self {
        self.clip_threshold = threshold;
        self
    }

    /// Captures one audio frame, computing time-domain stats and (optionally) its FFT spectrum.
    pub fn record_frame(&mut self, samples: &[f32]) -> &FrameRecord {
        let frame_index = self.frames.len();
        let stats = FrameStats::compute(
            frame_index,
            self.total_samples,
            samples,
            self.clip_threshold,
        );
        let spectrum = if self.capture_spectrum {
            Some(analyze_spectrum(samples, self.sample_rate, self.window))
        } else {
            None
        };

        self.total_samples += samples.len();
        self.frames.push(FrameRecord {
            stats,
            samples: samples.to_vec(),
            spectrum,
        });
        self.frames.last().expect("just pushed")
    }

    pub fn frames(&self) -> &[FrameRecord] {
        &self.frames
    }

    pub fn frame(&self, index: usize) -> Option<&FrameRecord> {
        self.frames.get(index)
    }

    /// Flattens all recorded frames into a single contiguous buffer (e.g., for WAV export or diffing).
    pub fn all_samples(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.total_samples);
        for f in &self.frames {
            out.extend_from_slice(&f.samples);
        }
        out
    }

    /// Validates that no recorded frame contains NaN/Inf values (and optionally no clipping).
    pub fn assert_clean(&self, disallow_clipping: bool) -> Result<(), String> {
        for f in &self.frames {
            if f.stats.nan_or_inf_count > 0 {
                return Err(format!(
                    "frame {} (offset {}) has {} NaN/Inf sample(s)",
                    f.stats.frame_index, f.stats.sample_offset, f.stats.nan_or_inf_count
                ));
            }
            if disallow_clipping && f.stats.clipped_count > 0 {
                return Err(format!(
                    "frame {} (offset {}) has {} clipped sample(s) (peak {:.4} > {:.4})",
                    f.stats.frame_index,
                    f.stats.sample_offset,
                    f.stats.clipped_count,
                    f.stats.peak,
                    self.clip_threshold
                ));
            }
        }
        Ok(())
    }

    /// Renders a concise frame-by-frame ASCII diagnostic table with peak meters and dominant FFT Hz.
    pub fn summary_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{:>5} | {:>13} | {:>7} | {:>8} | {:>6} | {:>9} | {}",
            "Frame", "Samples", "Peak", "RMS dB", "ZC", "Dom Hz", "Meter"
        );
        let _ = writeln!(out, "{}", "-".repeat(78));

        for f in &self.frames {
            let s = &f.stats;
            let end = s.sample_offset + s.num_samples;
            let dom_hz = f
                .spectrum
                .as_ref()
                .and_then(|sp| sp.dominant_peak())
                .map(|p| format!("{:>7.1}Hz", p.freq_hz))
                .unwrap_or_else(|| "      -  ".to_string());

            let meter_width = 16usize;
            let filled = ((s.peak.clamp(0.0, 1.0) * meter_width as f32).round() as usize)
                .min(meter_width);
            let mut meter = String::with_capacity(meter_width + 4);
            meter.push('[');
            for i in 0..meter_width {
                meter.push(if i < filled { '#' } else { ' ' });
            }
            meter.push(']');
            if s.nan_or_inf_count > 0 {
                meter.push_str(" NAN!");
            } else if s.clipped_count > 0 {
                meter.push_str(" CLIP");
            }

            let rms_str = if s.rms < 1e-9 {
                "    -inf".to_string()
            } else {
                format!("{:>8.1}", s.rms_db)
            };

            let _ = writeln!(
                out,
                "{:>5} | {:>6}..{:<6}| {:>7.4} | {} | {:>6} | {} | {}",
                s.frame_index, s.sample_offset, end, s.peak, rms_str, s.zero_crossings, dom_hz, meter
            );
        }
        out
    }

    /// Formats a detailed dump of a single frame's time-domain samples and top FFT peaks.
    pub fn format_frame_detail(&self, frame_index: usize, max_samples: usize, top_bins: usize) -> String {
        let Some(f) = self.frames.get(frame_index) else {
            return format!("Frame {frame_index} not found (recorded {} frames)\n", self.frames.len());
        };

        let s = &f.stats;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "=== Frame {} (samples {}..{}, N={}) ===",
            s.frame_index,
            s.sample_offset,
            s.sample_offset + s.num_samples,
            s.num_samples
        );
        let _ = writeln!(
            out,
            "Peak: {:.5} | RMS: {:.5} ({:.2} dB) | DC: {:+.5} | ZeroCrossings: {} | Clipped: {} | NaN/Inf: {}",
            s.peak, s.rms, s.rms_db, s.dc_offset, s.zero_crossings, s.clipped_count, s.nan_or_inf_count
        );

        let show_n = max_samples.min(f.samples.len());
        let _ = write!(out, "First {show_n} samples:");
        for (i, &val) in f.samples.iter().take(show_n).enumerate() {
            if i % 8 == 0 {
                let _ = write!(out, "\n  [{:>4}]: ", i);
            }
            let _ = write!(out, "{:+.4} ", val);
        }
        let _ = writeln!(out);

        if let Some(spec) = &f.spectrum {
            let _ = writeln!(
                out,
                "Top {top_bins} FFT bins (FFT={}, res={:.2} Hz, window={:?}):",
                spec.fft_size,
                spec.bin_resolution_hz(),
                spec.window
            );
            for bin in spec.top_peaks(top_bins) {
                let _ = writeln!(
                    out,
                    "  bin {:>4} | {:>8.2} Hz | mag {:.5} ({:>7.2} dB) | phase {:+.3} rad",
                    bin.index, bin.freq_hz, bin.magnitude, bin.magnitude_db, bin.phase_rad
                );
            }
        }

        out
    }

    /// Writes all recorded audio frames to a mono 32-bit IEEE float WAV file for listening/external inspection.
    pub fn write_wav<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        let samples = self.all_samples();
        write_wav_f32(path, self.sample_rate as u32, &samples)
    }
}

/// Zero-allocation, fixed-capacity frame capture tap for inspecting audio inside a real-time
/// VST3/CLAP `process()` callback without violating `assert_process_allocs`.
#[derive(Debug, Clone)]
pub struct FrameTap<const N: usize> {
    buf: [f32; N],
    len: usize,
    armed: bool,
}

impl<const N: usize> Default for FrameTap<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> FrameTap<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0.0; N],
            len: 0,
            armed: false,
        }
    }

    pub fn arm(&mut self) {
        self.len = 0;
        self.armed = true;
    }

    pub fn is_ready(&self) -> bool {
        !self.armed && self.len == N
    }

    #[inline]
    pub fn push_sample(&mut self, sample: f32) {
        if self.armed && self.len < N {
            self.buf[self.len] = sample;
            self.len += 1;
            if self.len == N {
                self.armed = false;
            }
        }
    }

    pub fn samples(&self) -> &[f32] {
        &self.buf[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn debugger_captures_frame_stats_and_detects_nan_or_clip() {
        let sr = 48_000.0;
        let mut dbg = FrameDebugger::new(sr);

        let frame0: Vec<f32> = (0..512)
            .map(|i| 0.5 * (TAU * 468.75 * i as f32 / sr).sin())
            .collect();
        dbg.record_frame(&frame0);
        assert!(dbg.assert_clean(true).is_ok());

        let peak_hz = dbg.frame(0).unwrap().spectrum.as_ref().unwrap().dominant_peak().unwrap().freq_hz;
        assert!((peak_hz - 468.75).abs() < 1e-2);

        let table = dbg.summary_table();
        assert!(table.contains("468.8Hz"));

        // Inject a NaN sample and verify assert_clean catches it
        let mut bad_frame = vec![0.0f32; 64];
        bad_frame[10] = f32::NAN;
        dbg.record_frame(&bad_frame);
        assert!(dbg.assert_clean(true).is_err());
    }

    #[test]
    fn frame_tap_captures_fixed_window_without_allocating() {
        let mut tap = FrameTap::<4>::new();
        tap.arm();
        for x in [0.1, 0.2, 0.3, 0.4, 0.5] {
            tap.push_sample(x);
        }
        assert!(tap.is_ready());
        assert_eq!(tap.samples(), &[0.1, 0.2, 0.3, 0.4]);
    }
}
