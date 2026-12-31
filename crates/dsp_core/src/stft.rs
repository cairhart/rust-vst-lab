use std::f32::consts::TAU;

use crate::fft::{fft_in_place, ifft_in_place, Complex};

/// Metadata passed to spectral transforms on every STFT hop.
#[derive(Debug, Clone, Copy)]
pub struct StftContext {
    pub sample_rate: f32,
    pub fft_size: usize,
    pub hop_size: usize,
    pub frame_index: u64,
}

impl StftContext {
    #[inline]
    pub fn bin_hz(&self, bin_idx: usize) -> f32 {
        (bin_idx as f32) * self.sample_rate / (self.fft_size.max(1) as f32)
    }

    #[inline]
    pub fn nyquist_bin(&self) -> usize {
        self.fft_size / 2
    }
}

/// Real-time STFT analysis stage (time-domain audio -> windowed complex spectrum on each hop).
///
/// Zero heap allocations during `push_samples`. Uses a Hann window with 75% overlap (`hop = fft_size / 4`)
/// so paired with [`StftSynthesizer`] it achieves exact Constant Overlap-Add (COLA) unity reconstruction.
#[derive(Debug, Clone)]
pub struct StftAnalyzer {
    fft_size: usize,
    hop_size: usize,
    window: Vec<f32>,
    in_ring: Vec<f32>,
    write_pos: usize,
    samples_since_hop: usize,
    frame_index: u64,
}

impl StftAnalyzer {
    pub fn new(fft_size: usize, hop_size: usize) -> Self {
        assert!(fft_size.is_power_of_two() && fft_size >= 16);
        assert!(hop_size > 0 && hop_size <= fft_size && fft_size % hop_size == 0);
        let window = make_periodic_hann(fft_size);
        Self {
            fft_size,
            hop_size,
            window,
            in_ring: vec![0.0; fft_size],
            write_pos: 0,
            samples_since_hop: 0,
            frame_index: 0,
        }
    }

    pub fn fft_size(&self) -> usize {
        self.fft_size
    }

    pub fn hop_size(&self) -> usize {
        self.hop_size
    }

    pub fn reset(&mut self) {
        self.in_ring.fill(0.0);
        self.write_pos = 0;
        self.samples_since_hop = 0;
        self.frame_index = 0;
    }

    /// Feeds one sample; returns `true` and fills `out_bins` (length `fft_size`) whenever a hop completes.
    #[inline]
    pub fn push_sample(&mut self, sample: f32, out_bins: &mut [Complex]) -> bool {
        self.in_ring[self.write_pos] = sample;
        self.write_pos = (self.write_pos + 1) % self.fft_size;
        self.samples_since_hop += 1;

        if self.samples_since_hop >= self.hop_size {
            self.samples_since_hop = 0;
            // Oldest sample in the ring is at self.write_pos
            for i in 0..self.fft_size {
                let idx = (self.write_pos + i) % self.fft_size;
                out_bins[i] = Complex::new(self.in_ring[idx] * self.window[i], 0.0);
            }
            fft_in_place(out_bins);
            self.frame_index = self.frame_index.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn frame_index(&self) -> u64 {
        self.frame_index
    }
}

/// Real-time STFT synthesis stage (complex spectrum -> COLA overlap-add time-domain audio).
///
/// Zero heap allocations during `push_spectrum` / `pop_sample`.
#[derive(Debug, Clone)]
pub struct StftSynthesizer {
    fft_size: usize,
    hop_size: usize,
    window: Vec<f32>,
    cola_scale: f32,
    work_buf: Vec<Complex>,
    out_ring: Vec<f32>,
    read_pos: usize,
    write_pos: usize,
}

impl StftSynthesizer {
    pub fn new(fft_size: usize, hop_size: usize) -> Self {
        assert!(fft_size.is_power_of_two() && fft_size >= 16);
        assert!(hop_size > 0 && hop_size <= fft_size && fft_size % hop_size == 0);

        let window = make_periodic_hann(fft_size);
        // Compute exact COLA normalization factor for dual-window (analysis + synthesis Hann)
        let mut win_sq_sum = 0.0f32;
        let overlap = fft_size / hop_size;
        for k in 0..overlap {
            let w = window[k * hop_size];
            win_sq_sum += w * w;
        }
        let cola_scale = if win_sq_sum > 1e-6 {
            1.0 / win_sq_sum
        } else {
            1.0
        };

        Self {
            fft_size,
            hop_size,
            window,
            cola_scale,
            work_buf: vec![Complex::ZERO; fft_size],
            // 2x fft_size ring buffer gives plenty of overlap headroom.
            // Starting write_pos at hop_size ensures every sample accumulates all (fft_size / hop_size)
            // overlapping Hann frames before read_pos reaches it, yielding exact latency = fft_size.
            out_ring: vec![0.0; fft_size * 2],
            read_pos: 0,
            write_pos: hop_size,
        }
    }

    pub fn latency_samples(&self) -> usize {
        self.fft_size
    }

    pub fn reset(&mut self) {
        self.work_buf.fill(Complex::ZERO);
        self.out_ring.fill(0.0);
        self.read_pos = 0;
        self.write_pos = self.hop_size;
    }

    /// Overlap-adds one complex spectrum frame (length `fft_size`) into the output buffer.
    pub fn push_spectrum(&mut self, bins: &[Complex]) {
        debug_assert_eq!(bins.len(), self.fft_size);
        self.work_buf.copy_from_slice(bins);
        // Enforce Hermitian symmetry so any magnitude/phase edits on bins 0..=N/2 produce pure real output
        enforce_hermitian_symmetry(&mut self.work_buf);
        ifft_in_place(&mut self.work_buf);

        let ring_len = self.out_ring.len();
        for i in 0..self.fft_size {
            let idx = (self.write_pos + i) % ring_len;
            self.out_ring[idx] += self.work_buf[i].re * self.window[i] * self.cola_scale;
        }
        self.write_pos = (self.write_pos + self.hop_size) % ring_len;
    }

    /// Pops one resynthesized time-domain sample and clears the consumed slot for future overlap-add.
    #[inline]
    pub fn pop_sample(&mut self) -> f32 {
        let out = self.out_ring[self.read_pos];
        self.out_ring[self.read_pos] = 0.0;
        self.read_pos = (self.read_pos + 1) % self.out_ring.len();
        out
    }
}

/// Convenience all-in-one Overlap-Add STFT processor (`Audio -> closure(bins, ctx) -> Audio`).
///
/// Zero heap allocations during [`Self::process_with`].
#[derive(Debug, Clone)]
pub struct StftProcessor {
    sample_rate: f32,
    analyzer: StftAnalyzer,
    synthesizer: StftSynthesizer,
    spectrum: Vec<Complex>,
}

impl StftProcessor {
    pub fn new(sample_rate: f32, fft_size: usize, hop_size: usize) -> Self {
        Self {
            sample_rate: sample_rate.max(1.0),
            analyzer: StftAnalyzer::new(fft_size, hop_size),
            synthesizer: StftSynthesizer::new(fft_size, hop_size),
            spectrum: vec![Complex::ZERO; fft_size],
        }
    }

    pub fn latency_samples(&self) -> usize {
        self.synthesizer.latency_samples()
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
    }

    pub fn reset(&mut self) {
        self.analyzer.reset();
        self.synthesizer.reset();
        self.spectrum.fill(Complex::ZERO);
    }

    /// Processes an audio buffer in place, invoking `transform` on the complex spectrum each hop.
    pub fn process_with<F>(&mut self, samples: &mut [f32], mut transform: F)
    where
        F: FnMut(&mut [Complex], &StftContext),
    {
        for s in samples.iter_mut() {
            if self.analyzer.push_sample(*s, &mut self.spectrum) {
                let ctx = StftContext {
                    sample_rate: self.sample_rate,
                    fft_size: self.analyzer.fft_size(),
                    hop_size: self.analyzer.hop_size(),
                    frame_index: self.analyzer.frame_index(),
                };
                transform(&mut self.spectrum, &ctx);
                self.synthesizer.push_spectrum(&self.spectrum);
            }
            *s = self.synthesizer.pop_sample();
        }
    }
}

/// Mirrors bins `1..N/2` onto `N-1..N/2+1` as complex conjugates so the IFFT is strictly real-valued.
pub fn enforce_hermitian_symmetry(bins: &mut [Complex]) {
    let n = bins.len();
    if n < 2 {
        return;
    }
    bins[0].im = 0.0;
    bins[n / 2].im = 0.0;
    for k in 1..(n / 2) {
        bins[n - k] = bins[k].conj();
    }
}

/// Spectral band-pass + tilt EQ operating in place on complex FFT bins.
pub fn spectral_filter_and_tilt(
    bins: &mut [Complex],
    ctx: &StftContext,
    low_cut_hz: f32,
    high_cut_hz: f32,
    tilt_db_per_oct: f32,
) {
    let nyq = ctx.nyquist_bin();
    let pivot_hz = 1_000.0f32;
    for k in 0..=nyq {
        let hz = ctx.bin_hz(k);
        let mut gain = if hz < low_cut_hz || hz > high_cut_hz {
            0.0
        } else {
            1.0
        };
        if gain > 0.0 && tilt_db_per_oct.abs() > 1e-4 && hz > 1.0 {
            let octaves = (hz / pivot_hz).log2();
            let db = (octaves * tilt_db_per_oct).clamp(-24.0, 24.0);
            gain *= 10.0f32.powf(db / 20.0);
        }
        bins[k].re *= gain;
        bins[k].im *= gain;
    }
    enforce_hermitian_symmetry(bins);
}

/// Spectral gate: attenuates bins whose magnitude falls below `threshold`.
pub fn spectral_gate(bins: &mut [Complex], threshold: f32, floor_gain: f32) {
    let nyq = bins.len() / 2;
    let thresh = threshold.max(0.0);
    let floor = floor_gain.clamp(0.0, 1.0);
    let scale = 1.0 / (bins.len().max(1) as f32);
    for k in 0..=nyq {
        let norm_mag = bins[k].mag() * scale * 2.0;
        if norm_mag < thresh {
            bins[k].re *= floor;
            bins[k].im *= floor;
        }
    }
    enforce_hermitian_symmetry(bins);
}

/// Spectral freeze / blur: blends current bin magnitudes with a persistent smoothed memory buffer.
pub fn spectral_freeze(bins: &mut [Complex], memory_mags: &mut [f32], freeze: f32) {
    let nyq = bins.len() / 2;
    let f = freeze.clamp(0.0, 0.995);
    for k in 0..=nyq.min(memory_mags.len().saturating_sub(1)) {
        let mag = bins[k].mag();
        let phase = bins[k].phase();
        let blended = f * memory_mags[k] + (1.0 - f) * mag;
        memory_mags[k] = blended;
        bins[k] = Complex::from_polar(blended, phase);
    }
    enforce_hermitian_symmetry(bins);
}

/// Shifts spectrum bins up or down by `shift_bins` and optionally zeroes phases (robotize effect).
pub fn spectral_shift(
    bins: &mut [Complex],
    scratch: &mut [Complex],
    shift_bins: i32,
    robotize: bool,
) {
    let n = bins.len();
    let nyq = n / 2;
    scratch.fill(Complex::ZERO);

    for k in 1..nyq {
        let dst = k as i32 + shift_bins;
        if dst >= 1 && (dst as usize) < nyq {
            let src = bins[k];
            scratch[dst as usize] = if robotize {
                Complex::new(src.mag(), 0.0)
            } else {
                src
            };
        }
    }
    bins.copy_from_slice(scratch);
    enforce_hermitian_symmetry(bins);
}

/// Spectral vocoder / cross-synthesis: imprints `modulator` magnitude envelope onto `carrier` spectrum.
pub fn spectral_vocode(carrier: &mut [Complex], modulator: &[Complex], mix: f32) {
    let n = carrier.len().min(modulator.len());
    let nyq = n / 2;
    let wet = mix.clamp(0.0, 1.0);
    let norm = 2.0 / (n.max(1) as f32);

    for k in 0..=nyq {
        let c = carrier[k];
        let m_env = (modulator[k].mag() * norm * 6.0).min(4.0);
        let vocoded = Complex::new(c.re * m_env, c.im * m_env);
        carrier[k] = Complex::new(
            c.re * (1.0 - wet) + vocoded.re * wet,
            c.im * (1.0 - wet) + vocoded.im * wet,
        );
    }
    enforce_hermitian_symmetry(carrier);
}

fn make_periodic_hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 * (1.0 - (TAU * i as f32 / n as f32).cos()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::sine_wave;

    #[test]
    fn stft_identity_reconstructs_signal_with_exact_latency() {
        let sr = 48_000.0;
        let fft_size = 512;
        let hop_size = 128;
        let mut stft = StftProcessor::new(sr, fft_size, hop_size);

        let input = sine_wave(2048, 440.0, sr, 0.75);
        let mut output = input.clone();
        stft.process_with(&mut output, |_bins, _ctx| {});

        // Exact COLA latency is fft_size samples
        let lag = stft.latency_samples();
        let mut max_err = 0.0f32;
        for i in (fft_size * 2)..(input.len() - lag) {
            max_err = max_err.max((input[i] - output[i + lag]).abs());
        }
        assert!(
            max_err < 1e-4,
            "expected near-perfect COLA STFT identity reconstruction at latency {lag}, got max_err={max_err}"
        );
    }

    #[test]
    fn stft_spectral_filter_removes_high_tone_while_keeping_low_tone() {
        let sr = 48_000.0;
        let mut stft = StftProcessor::new(sr, 512, 128);

        let low = sine_wave(4096, 375.0, sr, 0.5);
        let high = sine_wave(4096, 6_000.0, sr, 0.5);
        let mut mix: Vec<f32> = low.iter().zip(high.iter()).map(|(a, b)| a + b).collect();

        stft.process_with(&mut mix, |bins, ctx| {
            spectral_filter_and_tilt(bins, ctx, 20.0, 1_500.0, 0.0);
        });

        let spec = crate::fft::analyze_spectrum(&mix[1536..2560], sr, crate::fft::WindowType::Hann);
        let peak = spec.dominant_peak().unwrap();
        assert!(
            (peak.freq_hz - 375.0).abs() < 60.0,
            "expected 375 Hz to remain dominant after spectral lowpass, got {} Hz",
            peak.freq_hz
        );
    }
}
