use std::f32::consts::TAU;

use crate::fft::{rfft, Complex};

/// Generates a Dirac delta unit impulse (`1.0` at `offset`, `0.0` elsewhere).
pub fn impulse(len: usize, offset: usize) -> Vec<f32> {
    let mut buf = vec![0.0f32; len];
    if offset < len {
        buf[offset] = 1.0;
    }
    buf
}

/// Generates a unit step (`amplitude` starting at `offset`, `0.0` before).
pub fn step(len: usize, offset: usize, amplitude: f32) -> Vec<f32> {
    (0..len)
        .map(|i| if i >= offset { amplitude } else { 0.0 })
        .collect()
}

/// Generates a pure sine wave.
pub fn sine_wave(len: usize, freq_hz: f32, sample_rate: f32, amplitude: f32) -> Vec<f32> {
    (0..len)
        .map(|i| amplitude * (TAU * freq_hz * i as f32 / sample_rate).sin())
        .collect()
}

/// Generates a logarithmic sine sweep (chirp) from `start_hz` to `end_hz` over `len` samples.
pub fn log_chirp(
    len: usize,
    start_hz: f32,
    end_hz: f32,
    sample_rate: f32,
    amplitude: f32,
) -> Vec<f32> {
    if len == 0 {
        return Vec::new();
    }
    let duration_s = (len as f32) / sample_rate.max(1.0);
    let f0 = start_hz.max(1.0);
    let f1 = end_hz.max(f0 + 1e-3);
    let ratio = f1 / f0;
    let ln_ratio = ratio.ln();

    (0..len)
        .map(|i| {
            let t = i as f32 / sample_rate.max(1.0);
            let phase = TAU * f0 * duration_s / ln_ratio * ((t / duration_s * ln_ratio).exp() - 1.0);
            amplitude * phase.sin()
        })
        .collect()
}

/// Generates deterministic white noise in `[-amplitude, +amplitude]` using Xorshift64*.
pub fn white_noise(len: usize, seed: u64, amplitude: f32) -> Vec<f32> {
    let mut state = if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed };
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let raw = state.wrapping_mul(0x2545_F491_4F6C_DD1D);
        // Map top 24 bits to [-1.0, 1.0]
        let unit = ((raw >> 40) as f32 / ((1u32 << 24) as f32)) * 2.0 - 1.0;
        out.push(unit * amplitude);
    }
    out
}

/// Generates deterministic pink noise (-3 dB/octave) using Paul Kellet's filter approximation.
pub fn pink_noise(len: usize, seed: u64, amplitude: f32) -> Vec<f32> {
    let white = white_noise(len, seed, 1.0);
    let mut b0 = 0.0f32;
    let mut b1 = 0.0f32;
    let mut b2 = 0.0f32;
    let mut b3 = 0.0f32;
    let mut b4 = 0.0f32;
    let mut b5 = 0.0f32;
    let mut b6 = 0.0f32;

    let mut out = Vec::with_capacity(len);
    for w in white {
        b0 = 0.99886 * b0 + w * 0.0555179;
        b1 = 0.99332 * b1 + w * 0.0750759;
        b2 = 0.96900 * b2 + w * 0.1538520;
        b3 = 0.86650 * b3 + w * 0.3104856;
        b4 = 0.55000 * b4 + w * 0.5329522;
        b5 = -0.7616 * b5 - w * 0.0168980;
        let pink = (b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362) * 0.11;
        b6 = w * 0.115926;
        out.push(pink * amplitude);
    }
    out
}

/// Measured frequency response & impulse response of any linear audio processor.
#[derive(Debug, Clone)]
pub struct TransferFunction {
    pub sample_rate: f32,
    pub fft_size: usize,
    pub impulse_response: Vec<f32>,
    pub bins: Vec<Complex>,
}

impl TransferFunction {
    fn bin_index_for_hz(&self, freq_hz: f32) -> usize {
        let raw = (freq_hz / self.sample_rate * self.fft_size as f32).round() as isize;
        raw.clamp(0, (self.bins.len().saturating_sub(1)) as isize) as usize
    }

    pub fn magnitude_at_hz(&self, freq_hz: f32) -> f32 {
        self.bins[self.bin_index_for_hz(freq_hz)].mag()
    }

    pub fn magnitude_db_at_hz(&self, freq_hz: f32) -> f32 {
        self.bins[self.bin_index_for_hz(freq_hz)].mag_db()
    }

    pub fn phase_at_hz(&self, freq_hz: f32) -> f32 {
        self.bins[self.bin_index_for_hz(freq_hz)].phase()
    }

    /// Sample index of the largest impulse-response peak (estimates latency for delay/FIR/convolver chains).
    pub fn peak_latency_samples(&self) -> usize {
        self.impulse_response
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.abs()
                    .partial_cmp(&b.abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(idx, _)| idx)
            .unwrap_or(0)
    }
}

/// Feeds a unit impulse into `process_fn` and computes its exact FFT transfer function.
pub fn measure_transfer_function<F>(
    mut process_fn: F,
    fft_size: usize,
    sample_rate: f32,
) -> TransferFunction
where
    F: FnMut(&mut [f32]),
{
    let n = fft_size.max(2).next_power_of_two();
    let mut ir = impulse(n, 0);
    process_fn(&mut ir);
    let bins = rfft(&ir);

    TransferFunction {
        sample_rate,
        fft_size: n,
        impulse_response: ir,
        bins,
    }
}

/// Measures Total Harmonic Distortion + Noise (THD+N) ratio for a frame containing a single
/// fundamental tone at `fundamental_hz` (best when `fundamental_hz` aligns with an FFT bin).
pub fn measure_thd_n(frame: &[f32], fundamental_hz: f32, sample_rate: f32) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let n = frame.len().next_power_of_two();
    let spec = rfft(frame);
    let fund_bin = ((fundamental_hz / sample_rate) * n as f32)
        .round()
        .clamp(1.0, (spec.len() - 1) as f32) as usize;

    let mut fund_power = 0.0f64;
    let mut other_power = 0.0f64;

    for (idx, c) in spec.iter().enumerate().skip(1) {
        let p = c.norm_sq() as f64;
        if idx.abs_diff(fund_bin) <= 1 {
            fund_power += p;
        } else {
            other_power += p;
        }
    }

    if fund_power <= 1e-18 {
        0.0
    } else {
        (other_power / fund_power).sqrt() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convolution::FreqDomainConvolver;
    use crate::fft::analyze_spectrum;
    use crate::fft::WindowType;

    #[test]
    fn transfer_function_detects_exact_streaming_convolver_latency() {
        let mut conv = FreqDomainConvolver::new(&[1.0], 64);
        let tf = measure_transfer_function(|buf| conv.process_streaming(buf), 512, 48_000.0);
        assert_eq!(tf.peak_latency_samples(), 64);
        assert!((tf.magnitude_db_at_hz(1_000.0)).abs() < 0.05);
    }

    #[test]
    fn thd_n_is_near_zero_for_pure_sine_and_rises_after_clipping() {
        let sr = 48_000.0;
        let n = 1024;
        let freq = 16.0 * sr / n as f32; // Exact bin 16 (750 Hz)

        let pure = sine_wave(n, freq, sr, 0.8);
        let clipped: Vec<f32> = pure.iter().map(|&s| (s * 4.0).tanh()).collect();

        let thd_pure = measure_thd_n(&pure, freq, sr);
        let thd_clipped = measure_thd_n(&clipped, freq, sr);

        assert!(thd_pure < 1e-4, "expected near-zero THD for pure sine, got {thd_pure}");
        assert!(thd_clipped > 0.1, "expected significant THD after saturation, got {thd_clipped}");
    }

    #[test]
    fn pink_noise_has_more_low_end_than_high_end() {
        let sr = 48_000.0;
        let noise = pink_noise(4096, 42, 1.0);
        let spec = analyze_spectrum(&noise, sr, WindowType::Hann);

        let low_energy: f32 = spec
            .bins
            .iter()
            .filter(|b| b.freq_hz >= 50.0 && b.freq_hz <= 400.0)
            .map(|b| b.magnitude * b.magnitude)
            .sum();
        let high_energy: f32 = spec
            .bins
            .iter()
            .filter(|b| b.freq_hz >= 4_000.0 && b.freq_hz <= 8_000.0)
            .map(|b| b.magnitude * b.magnitude)
            .sum();

        assert!(
            low_energy > high_energy,
            "expected pink noise low-band energy ({low_energy}) > high-band energy ({high_energy})"
        );
    }
}
