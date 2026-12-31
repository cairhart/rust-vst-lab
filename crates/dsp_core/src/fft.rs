use std::f32::consts::{PI, TAU};
use std::ops::{Add, AddAssign, Mul, Sub};

/// Single-precision complex number for real-time and offline spectral DSP.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    #[inline]
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    #[inline]
    pub fn from_polar(r: f32, theta: f32) -> Self {
        Self {
            re: r * theta.cos(),
            im: r * theta.sin(),
        }
    }

    #[inline]
    pub fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }

    #[inline]
    pub fn norm_sq(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    #[inline]
    pub fn mag(self) -> f32 {
        self.norm_sq().sqrt()
    }

    #[inline]
    pub fn mag_db(self) -> f32 {
        20.0 * self.mag().max(1e-12).log10()
    }

    #[inline]
    pub fn phase(self) -> f32 {
        self.im.atan2(self.re)
    }
}

impl Add for Complex {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.re + rhs.re, self.im + rhs.im)
    }
}

impl AddAssign for Complex {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.re += rhs.re;
        self.im += rhs.im;
    }
}

impl Sub for Complex {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.re - rhs.re, self.im - rhs.im)
    }
}

impl Mul for Complex {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.re * rhs.re - self.im * rhs.im,
            self.re * rhs.im + self.im * rhs.re,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowType {
    Rectangular,
    Hann,
    Hamming,
    Blackman,
}

/// Applies the chosen analysis window in-place to `samples`.
pub fn apply_window(samples: &mut [f32], window: WindowType) {
    let n = samples.len();
    if n <= 1 || window == WindowType::Rectangular {
        return;
    }
    let denom = (n - 1) as f32;
    for (i, sample) in samples.iter_mut().enumerate() {
        let phase = i as f32 / denom;
        let w = match window {
            WindowType::Rectangular => 1.0,
            WindowType::Hann => 0.5 * (1.0 - (TAU * phase).cos()),
            WindowType::Hamming => 0.54 - 0.46 * (TAU * phase).cos(),
            WindowType::Blackman => {
                0.42 - 0.5 * (TAU * phase).cos() + 0.08 * (2.0 * TAU * phase).cos()
            }
        };
        *sample *= w;
    }
}

/// Iterative in-place radix-2 Cooley-Tukey FFT.
///
/// Zero heap allocations. Panics if `buf.len()` is not a power of two.
pub fn fft_in_place(buf: &mut [Complex]) {
    fft_internal(buf, false);
}

/// Iterative in-place radix-2 inverse FFT (scaled by `1 / N`).
///
/// Zero heap allocations. Panics if `buf.len()` is not a power of two.
pub fn ifft_in_place(buf: &mut [Complex]) {
    fft_internal(buf, true);
    let inv_n = 1.0 / (buf.len().max(1) as f32);
    for c in buf.iter_mut() {
        c.re *= inv_n;
        c.im *= inv_n;
    }
}

fn fft_internal(buf: &mut [Complex], inverse: bool) {
    let n = buf.len();
    assert!(
        n.is_power_of_two(),
        "FFT buffer length must be a power of two, got {n}"
    );
    if n <= 1 {
        return;
    }

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }

    // Butterfly stages
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle = sign * TAU / (len as f32);
        let w_step = Complex::new(angle.cos(), angle.sin());

        let mut start = 0;
        while start < n {
            let mut w = Complex::new(1.0, 0.0);
            for k in 0..half {
                let u = buf[start + k];
                let v = buf[start + k + half] * w;
                buf[start + k] = u + v;
                buf[start + k + half] = u - v;
                w = w * w_step;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Real-to-complex FFT returning the `N / 2 + 1` non-negative frequency bins.
///
/// If `real.len()` is not a power of two, it is zero-padded up to the next power of two.
pub fn rfft(real: &[f32]) -> Vec<Complex> {
    if real.is_empty() {
        return Vec::new();
    }
    let n = real.len().next_power_of_two();
    let mut buf = vec![Complex::ZERO; n];
    for (dst, &src) in buf.iter_mut().zip(real.iter()) {
        dst.re = src;
    }
    fft_in_place(&mut buf);
    buf.truncate(n / 2 + 1);
    buf
}

/// Complex-to-real inverse FFT from `N / 2 + 1` non-negative frequency bins back to `fft_size` real samples.
///
/// Reconstructs Hermitian symmetry automatically. Panics if `fft_size` is not a power of two
/// or `spectrum.len() != fft_size / 2 + 1`.
pub fn irfft(spectrum: &[Complex], fft_size: usize) -> Vec<f32> {
    if fft_size == 0 {
        return Vec::new();
    }
    assert!(
        fft_size.is_power_of_two(),
        "fft_size must be a power of two, got {fft_size}"
    );
    assert_eq!(
        spectrum.len(),
        fft_size / 2 + 1,
        "expected {} bins for fft_size {fft_size}, got {}",
        fft_size / 2 + 1,
        spectrum.len()
    );

    let mut buf = vec![Complex::ZERO; fft_size];
    buf[..spectrum.len()].copy_from_slice(spectrum);
    for k in 1..(fft_size / 2) {
        buf[fft_size - k] = spectrum[k].conj();
    }

    ifft_in_place(&mut buf);
    buf.into_iter().map(|c| c.re).collect()
}

#[derive(Debug, Clone, Copy)]
pub struct SpectrumBin {
    pub index: usize,
    pub freq_hz: f32,
    pub magnitude: f32,
    pub magnitude_db: f32,
    pub phase_rad: f32,
}

#[derive(Debug, Clone)]
pub struct SpectrumSnapshot {
    pub sample_rate: f32,
    pub fft_size: usize,
    pub window: WindowType,
    pub bins: Vec<SpectrumBin>,
}

impl SpectrumSnapshot {
    /// Returns the top `k` strongest spectral bins sorted by descending magnitude.
    pub fn top_peaks(&self, k: usize) -> Vec<SpectrumBin> {
        let mut sorted = self.bins.clone();
        sorted.sort_by(|a, b| {
            b.magnitude
                .partial_cmp(&a.magnitude)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        sorted.truncate(k);
        sorted
    }

    /// Dominant non-DC frequency bin (if any non-zero energy exists).
    pub fn dominant_peak(&self) -> Option<SpectrumBin> {
        self.bins
            .iter()
            .skip(1)
            .copied()
            .max_by(|a, b| {
                a.magnitude
                    .partial_cmp(&b.magnitude)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .filter(|b| b.magnitude > 1e-7)
    }

    /// Frequency resolution per bin in Hz.
    pub fn bin_resolution_hz(&self) -> f32 {
        self.sample_rate / (self.fft_size.max(1) as f32)
    }
}

/// Computes a windowed magnitude/phase spectrum for an audio frame.
pub fn analyze_spectrum(frame: &[f32], sample_rate: f32, window: WindowType) -> SpectrumSnapshot {
    if frame.is_empty() {
        return SpectrumSnapshot {
            sample_rate,
            fft_size: 0,
            window,
            bins: Vec::new(),
        };
    }

    let mut windowed = frame.to_vec();
    apply_window(&mut windowed, window);

    let fft_size = windowed.len().next_power_of_two();
    let raw_bins = rfft(&windowed);

    // Coherent gain normalization so a unit-amplitude sine reads near 1.0 (0 dB).
    let window_scale = match window {
        WindowType::Rectangular => 1.0,
        WindowType::Hann => 0.5,
        WindowType::Hamming => 0.54,
        WindowType::Blackman => 0.42,
    };
    let norm = (windowed.len() as f32) * window_scale;

    let bins = raw_bins
        .iter()
        .enumerate()
        .map(|(idx, &c)| {
            let is_edge = idx == 0 || idx == fft_size / 2;
            let amp_scale = if is_edge { 1.0 / norm } else { 2.0 / norm };
            let magnitude = c.mag() * amp_scale;
            let magnitude_db = 20.0 * magnitude.max(1e-12).log10();
            SpectrumBin {
                index: idx,
                freq_hz: (idx as f32) * sample_rate / (fft_size as f32),
                magnitude,
                magnitude_db,
                phase_rad: c.phase(),
            }
        })
        .collect();

    SpectrumSnapshot {
        sample_rate,
        fft_size,
        window,
        bins,
    }
}

/// Generates a normalized windowed-sinc low-pass FIR kernel (handy for testing convolution).
pub fn design_lowpass_fir(num_taps: usize, cutoff_hz: f32, sample_rate: f32) -> Vec<f32> {
    assert!(num_taps > 0, "num_taps must be > 0");
    let fc = (cutoff_hz / sample_rate).clamp(0.001, 0.499);
    let m = (num_taps - 1) as f32;
    let mut kernel = Vec::with_capacity(num_taps);

    for i in 0..num_taps {
        let n = i as f32 - m / 2.0;
        let sinc = if n.abs() < 1e-6 {
            2.0 * fc
        } else {
            (TAU * fc * n).sin() / (PI * n)
        };
        let window = if num_taps > 1 {
            0.54 - 0.46 * (TAU * (i as f32) / m).cos()
        } else {
            1.0
        };
        kernel.push(sinc * window);
    }

    let sum: f32 = kernel.iter().sum();
    if sum.abs() > 1e-12 {
        for h in &mut kernel {
            *h /= sum;
        }
    }
    kernel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_ifft_round_trip() {
        let input: Vec<f32> = (0..256)
            .map(|i| (i as f32 * 0.13).sin() + 0.4 * (i as f32 * 0.71).cos())
            .collect();

        let spectrum = rfft(&input);
        let recovered = irfft(&spectrum, 256);

        assert_eq!(recovered.len(), input.len());
        for (a, b) in input.iter().zip(recovered.iter()) {
            assert!(
                (a - b).abs() < 1e-5,
                "round-trip mismatch: expected {a}, got {b}"
            );
        }
    }

    #[test]
    fn spectrum_detects_exact_sine_frequency() {
        let sr = 48_000.0;
        let n = 1024;
        // Exact bin frequency: bin 20 => 937.5 Hz
        let target_hz = 20.0 * sr / n as f32;
        let frame: Vec<f32> = (0..n)
            .map(|i| (TAU * target_hz * i as f32 / sr).sin())
            .collect();

        let spec = analyze_spectrum(&frame, sr, WindowType::Hann);
        let peak = spec.dominant_peak().expect("should detect peak");

        assert_eq!(peak.index, 20);
        assert!((peak.freq_hz - target_hz).abs() < 1e-3);
        assert!(
            (peak.magnitude - 1.0).abs() < 0.05,
            "expected near-unit magnitude, got {}",
            peak.magnitude
        );
    }
}
