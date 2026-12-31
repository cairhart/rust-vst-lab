use std::f32::consts::TAU;

use crate::delay::DelayLine;
use crate::fft::Complex;
use crate::filter::{DcBlocker, FilterMode, SvfFilter};
use crate::stft::enforce_hermitian_symmetry;

/// Fast, deterministic Xorshift64* PRNG with zero heap allocations.
#[derive(Debug, Clone, Copy)]
pub struct FastRng {
    state: u64,
}

impl FastRng {
    pub const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform float in `[0.0, 1.0)`.
    #[inline]
    pub fn next_f32_01(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / ((1u32 << 24) as f32)
    }

    /// Uniform bipolar float in `[-1.0, 1.0)`.
    #[inline]
    pub fn next_bipolar(&mut self) -> f32 {
        self.next_f32_01() * 2.0 - 1.0
    }

    /// Approximate Gaussian (triangular/Irwin-Hall sum of 3 uniforms, zero transcendental ops).
    #[inline]
    pub fn next_gaussian_approx(&mut self) -> f32 {
        (self.next_bipolar() + self.next_bipolar() + self.next_bipolar()) * 0.577_350_26
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseColor {
    White,
    Pink,
    Brown,
    Blue,
    Violet,
    Velvet,
    VinylCrackle,
    TapeHiss,
}

/// Real-time multi-color & physical noise generator (zero heap allocations).
#[derive(Debug, Clone)]
pub struct NoiseGenerator {
    sample_rate: f32,
    rng: FastRng,
    color: NoiseColor,
    // Pink filter (Paul Kellet)
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    p4: f32,
    p5: f32,
    p6: f32,
    // Brown integrator & Blue/Violet differentiators
    brown: f32,
    prev_w1: f32,
    prev_w2: f32,
    // Velvet sparse pulse state
    velvet_countdown: usize,
    // Vinyl crackle / tape shaping
    crackle_lp: SvfFilter,
    hiss_bp: SvfFilter,
    hum_phase: f32,
}

impl NoiseGenerator {
    pub fn new(sample_rate: f32, seed: u64, color: NoiseColor) -> Self {
        let sr = sample_rate.max(1.0);
        Self {
            sample_rate: sr,
            rng: FastRng::new(seed),
            color,
            p0: 0.0,
            p1: 0.0,
            p2: 0.0,
            p3: 0.0,
            p4: 0.0,
            p5: 0.0,
            p6: 0.0,
            brown: 0.0,
            prev_w1: 0.0,
            prev_w2: 0.0,
            velvet_countdown: 0,
            crackle_lp: SvfFilter::new(sr, FilterMode::BandPass, 3_200.0, 0.9),
            hiss_bp: SvfFilter::new(sr, FilterMode::BandPass, 4_800.0, 0.55),
            hum_phase: 0.0,
        }
    }

    pub fn set_color(&mut self, color: NoiseColor) {
        self.color = color;
    }

    pub fn reset(&mut self) {
        self.p0 = 0.0;
        self.p1 = 0.0;
        self.p2 = 0.0;
        self.p3 = 0.0;
        self.p4 = 0.0;
        self.p5 = 0.0;
        self.p6 = 0.0;
        self.brown = 0.0;
        self.prev_w1 = 0.0;
        self.prev_w2 = 0.0;
        self.velvet_countdown = 0;
        self.crackle_lp.reset();
        self.hiss_bp.reset();
        self.hum_phase = 0.0;
    }

    #[inline]
    fn next_pink_internal(&mut self, w: f32) -> f32 {
        self.p0 = 0.99886 * self.p0 + w * 0.0555179;
        self.p1 = 0.99332 * self.p1 + w * 0.0750759;
        self.p2 = 0.96900 * self.p2 + w * 0.1538520;
        self.p3 = 0.86650 * self.p3 + w * 0.3104856;
        self.p4 = 0.55000 * self.p4 + w * 0.5329522;
        self.p5 = -0.7616 * self.p5 - w * 0.0168980;
        let out = (self.p0 + self.p1 + self.p2 + self.p3 + self.p4 + self.p5 + self.p6 + w * 0.5362)
            * 0.11;
        self.p6 = w * 0.115926;
        out
    }

    /// Generates one sample. `density` (`0.0..=1.0`) shapes velvet pulse density, crackle rate, or tape warmth.
    #[inline]
    pub fn next_sample(&mut self, density: f32) -> f32 {
        let d = density.clamp(0.0, 1.0);
        let w = self.rng.next_bipolar();

        match self.color {
            NoiseColor::White => w,
            NoiseColor::Pink => self.next_pink_internal(w),
            NoiseColor::Brown => {
                // Leaky integrator prevents unbounded DC drift
                self.brown = (self.brown * 0.996 + w * 0.06).clamp(-1.0, 1.0);
                self.brown * 1.4
            }
            NoiseColor::Blue => {
                let b = (w - self.prev_w1) * 0.5;
                self.prev_w1 = w;
                b
            }
            NoiseColor::Violet => {
                let v = (w - 2.0 * self.prev_w1 + self.prev_w2) * 0.25;
                self.prev_w2 = self.prev_w1;
                self.prev_w1 = w;
                v
            }
            NoiseColor::Velvet => {
                // Sparse signed impulses: high acoustic smoothness with controllable impulse density
                if self.velvet_countdown == 0 {
                    let avg_grid = (4.0 + (1.0 - d) * 60.0) as usize;
                    self.velvet_countdown = 1 + (self.rng.next_u64() as usize % avg_grid.max(2));
                    if self.rng.next_u64() & 1 == 0 {
                        0.9
                    } else {
                        -0.9
                    }
                } else {
                    self.velvet_countdown -= 1;
                    0.0
                }
            }
            NoiseColor::VinylCrackle => {
                // Warm rumble floor + rare dust clicks + sporadic louder vinyl pops
                let pink = self.next_pink_internal(w) * 0.14;
                let pop_prob = (0.00015 + d * 0.0022) * (48_000.0 / self.sample_rate);
                let u = self.rng.next_f32_01();
                let impulse = if u < pop_prob * 0.15 {
                    self.rng.next_bipolar() * 1.6
                } else if u < pop_prob {
                    self.rng.next_bipolar() * 0.55
                } else {
                    0.0
                };
                let crackle = self.crackle_lp.process_sample(impulse) * 1.8;
                (pink + crackle).clamp(-1.0, 1.0)
            }
            NoiseColor::TapeHiss => {
                // Band-shaped magnetic tape hiss + subtle 60 Hz mains warmth scaled by density
                let pink = self.next_pink_internal(w);
                let hiss = self.hiss_bp.process_sample(w * 0.65 + pink * 0.55);
                let hum = (self.hum_phase * TAU).sin() * (0.04 * d);
                self.hum_phase += 60.0 / self.sample_rate;
                if self.hum_phase >= 1.0 {
                    self.hum_phase -= 1.0;
                }
                (hiss * 0.85 + pink * 0.25 + hum).clamp(-1.0, 1.0)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftMode {
    /// Smooth cubic-interpolated random control curve (1D value/Perlin-style noise).
    SmoothDrift,
    /// Mean-reverting Ornstein-Uhlenbeck random walk.
    RandomWalk,
    /// Classic stepped Sample & Hold.
    SampleAndHold,
    /// Fast organic micro-flutter (mix of slow wander + quick jitter).
    Flutter,
}

/// Real-time organic entropy / chaos modulator outputting smooth or stepped values in `[-1.0, 1.0]`.
#[derive(Debug, Clone)]
pub struct OrganicDrift {
    sample_rate: f32,
    rng: FastRng,
    mode: DriftMode,
    rate_hz: f32,
    phase: f32,
    // 4-point history for smooth cubic interpolation
    y0: f32,
    y1: f32,
    y2: f32,
    y3: f32,
    // Ornstein-Uhlenbeck state
    walk: f32,
    flutter_state: f32,
}

impl OrganicDrift {
    pub fn new(sample_rate: f32, seed: u64, mode: DriftMode, rate_hz: f32) -> Self {
        let mut rng = FastRng::new(seed);
        let y0 = rng.next_bipolar();
        let y1 = rng.next_bipolar();
        let y2 = rng.next_bipolar();
        let y3 = rng.next_bipolar();
        Self {
            sample_rate: sample_rate.max(1.0),
            rng,
            mode,
            rate_hz: rate_hz.max(0.01),
            phase: 0.0,
            y0,
            y1,
            y2,
            y3,
            walk: 0.0,
            flutter_state: 0.0,
        }
    }

    pub fn set_mode(&mut self, mode: DriftMode) {
        self.mode = mode;
    }

    pub fn set_rate(&mut self, rate_hz: f32) {
        self.rate_hz = rate_hz.clamp(0.01, self.sample_rate * 0.25);
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.walk = 0.0;
        self.flutter_state = 0.0;
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        let step = self.rate_hz / self.sample_rate;
        self.phase += step;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.y0 = self.y1;
            self.y1 = self.y2;
            self.y2 = self.y3;
            self.y3 = self.rng.next_bipolar();
        }

        match self.mode {
            DriftMode::SampleAndHold => self.y1,
            DriftMode::SmoothDrift => {
                let t = self.phase;
                let c0 = self.y1;
                let c1 = 0.5 * (self.y2 - self.y0);
                let c2 = self.y0 - 2.5 * self.y1 + 2.0 * self.y2 - 0.5 * self.y3;
                let c3 = 0.5 * (self.y3 - self.y0) + 1.5 * (self.y1 - self.y2);
                (((c3 * t + c2) * t + c1) * t + c0).clamp(-1.0, 1.0)
            }
            DriftMode::RandomWalk => {
                // Mean-reverting Ornstein-Uhlenbeck process
                let dt = step.clamp(1e-6, 0.25);
                let theta = 1.5;
                let sigma = 2.2;
                let noise = self.rng.next_gaussian_approx();
                self.walk += -theta * self.walk * dt + sigma * dt.sqrt() * noise;
                self.walk = self.walk.clamp(-1.0, 1.0);
                self.walk
            }
            DriftMode::Flutter => {
                let t = self.phase;
                let slow = self.y1 + (self.y2 - self.y1) * (t * t * (3.0 - 2.0 * t));
                let fast_alpha = (self.rate_hz * 12.0 / self.sample_rate).clamp(0.001, 0.35);
                self.flutter_state += fast_alpha * (self.rng.next_bipolar() - self.flutter_state);
                (slow * 0.6 + self.flutter_state * 0.9).clamp(-1.0, 1.0)
            }
        }
    }
}

/// Signal-reactive analog tape / vinyl texture augment (wow & flutter, asperity hiss, dust crackle, warmth).
///
/// Zero heap allocations during `process_sample`.
#[derive(Debug, Clone)]
pub struct AnalogTexture {
    sample_rate: f32,
    delay: DelayLine,
    wow_drift: OrganicDrift,
    flutter_drift: OrganicDrift,
    hiss_gen: NoiseGenerator,
    crackle_gen: NoiseGenerator,
    warm_lp: SvfFilter,
    dc: DcBlocker,
    env: f32,
}

impl AnalogTexture {
    pub fn new(sample_rate: f32, seed: u64) -> Self {
        let sr = sample_rate.max(1.0);
        Self {
            sample_rate: sr,
            delay: DelayLine::from_ms(sr, 40.0),
            wow_drift: OrganicDrift::new(sr, seed ^ 0x1111, DriftMode::SmoothDrift, 0.8),
            flutter_drift: OrganicDrift::new(sr, seed ^ 0x2222, DriftMode::Flutter, 6.5),
            hiss_gen: NoiseGenerator::new(sr, seed ^ 0x3333, NoiseColor::TapeHiss),
            crackle_gen: NoiseGenerator::new(sr, seed ^ 0x4444, NoiseColor::VinylCrackle),
            warm_lp: SvfFilter::new(sr, FilterMode::LowPass, 11_000.0, 0.707),
            dc: DcBlocker::new(sr, 15.0),
            env: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.delay.reset();
        self.wow_drift.reset();
        self.flutter_drift.reset();
        self.hiss_gen.reset();
        self.crackle_gen.reset();
        self.warm_lp.reset();
        self.dc.reset();
        self.env = 0.0;
    }

    /// Processes one sample with:
    /// * `wow_flutter` (`0..1`): organic pitch/time instability via micro-delay
    /// * `hiss` (`0..1`): signal-reactive tape asperity noise + quiet analog floor
    /// * `crackle` (`0..1`): sparse vinyl dust & pops
    /// * `warmth` (`0..1`): soft magnetic saturation + gentle high-frequency roll-off
    #[inline]
    pub fn process_sample(
        &mut self,
        input: f32,
        wow_flutter: f32,
        hiss: f32,
        crackle: f32,
        warmth: f32,
    ) -> f32 {
        let wf = wow_flutter.clamp(0.0, 1.0);
        let hs = hiss.clamp(0.0, 1.0);
        let cr = crackle.clamp(0.0, 1.0);
        let wm = warmth.clamp(0.0, 1.0);

        // Track input loudness for tape asperity noise (real tape hiss swells slightly on loud peaks)
        let lvl = input.abs();
        self.env = 0.995 * self.env + 0.005 * lvl;

        // 1. Wow & flutter via fractional cubic delay centered at 8 ms
        let base_ms = 8.0f32;
        let mod_ms = (self.wow_drift.next() * 2.2 + self.flutter_drift.next() * 0.45) * wf;
        let delay_samples = ((base_ms + mod_ms).clamp(1.0, 30.0) * 0.001) * self.sample_rate;
        self.delay.write(input);
        let pitched = if wf > 1e-4 {
            self.delay.read_cubic(delay_samples)
        } else {
            input
        };

        // 2. Tape saturation & high-end warmth
        let driven = pitched * (1.0 + wm * 2.4);
        let sat = if wm > 1e-4 {
            let shaped = driven.tanh() / (1.0 + wm * 0.65);
            let cutoff = (16_000.0 - wm * 10_500.0).clamp(2_500.0, 16_000.0);
            self.warm_lp.set_cutoff(cutoff);
            self.warm_lp.process_sample(shaped)
        } else {
            pitched
        };

        // 3. Signal-reactive tape hiss + floor + vinyl crackle
        let hiss_sig = if hs > 1e-4 {
            let asperity = 0.15 + self.env * 1.4;
            self.hiss_gen.next_sample(wm) * hs * 0.16 * asperity
        } else {
            0.0
        };

        let crackle_sig = if cr > 1e-4 {
            self.crackle_gen.next_sample(cr) * cr * 0.28
        } else {
            0.0
        };

        self.dc.process_sample(sat + hiss_sig + crackle_sig)
    }
}

/// Applies organic frequency-domain entropy to complex STFT bins:
/// * `phase_jitter` (`0..1`): rotates each bin's phase randomly by `[-pi * phase_jitter, +pi * phase_jitter]`
///   (subtle breath/chorus at 0.05..0.25, lush diffuse cloud/whisper at 0.7..1.0)
/// * `amp_shimmer` (`0..1`): adds gentle per-bin magnitude micro-fluctuation
pub fn spectral_entropy(
    bins: &mut [Complex],
    rng: &mut FastRng,
    phase_jitter: f32,
    amp_shimmer: f32,
) {
    let nyq = bins.len() / 2;
    let pj = phase_jitter.clamp(0.0, 1.0);
    let ash = amp_shimmer.clamp(0.0, 1.0);

    for k in 1..nyq {
        let mut mag = bins[k].mag();
        let mut phase = bins[k].phase();

        if ash > 1e-4 {
            let scale = (1.0 + rng.next_bipolar() * ash * 0.55).max(0.0);
            mag *= scale;
        }
        if pj > 1e-4 {
            phase += rng.next_bipolar() * std::f32::consts::PI * pj;
        }

        bins[k] = Complex::from_polar(mag, phase);
    }
    enforce_hermitian_symmetry(bins);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::{analyze_spectrum, WindowType};

    #[test]
    fn brown_noise_is_darker_than_blue_noise() {
        let sr = 48_000.0;
        let mut brown_gen = NoiseGenerator::new(sr, 123, NoiseColor::Brown);
        let mut blue_gen = NoiseGenerator::new(sr, 123, NoiseColor::Blue);

        let brown: Vec<f32> = (0..4096).map(|_| brown_gen.next_sample(0.5)).collect();
        let blue: Vec<f32> = (0..4096).map(|_| blue_gen.next_sample(0.5)).collect();

        let high_ratio = |sig: &[f32]| -> f32 {
            let spec = analyze_spectrum(sig, sr, WindowType::Hann);
            let low: f32 = spec
                .bins
                .iter()
                .filter(|b| b.freq_hz >= 40.0 && b.freq_hz <= 600.0)
                .map(|b| b.magnitude * b.magnitude)
                .sum();
            let high: f32 = spec
                .bins
                .iter()
                .filter(|b| b.freq_hz >= 4_000.0 && b.freq_hz <= 14_000.0)
                .map(|b| b.magnitude * b.magnitude)
                .sum();
            high / (low + 1e-12)
        };

        assert!(
            high_ratio(&blue) > high_ratio(&brown) * 20.0,
            "expected blue noise to have far more high-frequency ratio than brown noise"
        );
    }

    #[test]
    fn velvet_and_vinyl_noise_produce_finite_non_zero_entropy() {
        let sr = 48_000.0;
        for color in [
            NoiseColor::White,
            NoiseColor::Pink,
            NoiseColor::Brown,
            NoiseColor::Blue,
            NoiseColor::Violet,
            NoiseColor::Velvet,
            NoiseColor::VinylCrackle,
            NoiseColor::TapeHiss,
        ] {
            let mut gen = NoiseGenerator::new(sr, 999, color);
            let mut peak = 0.0f32;
            for _ in 0..8192 {
                let s = gen.next_sample(0.7);
                assert!(s.is_finite(), "non-finite sample for {color:?}");
                peak = peak.max(s.abs());
            }
            assert!(peak > 0.01, "expected audible output for {color:?}, got peak {peak}");
        }
    }

    #[test]
    fn organic_drift_modes_stay_bounded_and_vary() {
        let sr = 48_000.0;
        for mode in [
            DriftMode::SmoothDrift,
            DriftMode::RandomWalk,
            DriftMode::SampleAndHold,
            DriftMode::Flutter,
        ] {
            let mut drift = OrganicDrift::new(sr, 42, mode, 12.0);
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for _ in 0..24_000 {
                let v = drift.next();
                assert!(v.is_finite() && (-1.001..=1.001).contains(&v));
                min = min.min(v);
                max = max.max(v);
            }
            assert!(
                (max - min) > 0.3,
                "expected {mode:?} to vary meaningfully, got range [{min}, {max}]"
            );
        }
    }

    #[test]
    fn analog_texture_adds_reactive_entropy_cleanly() {
        let mut tape = AnalogTexture::new(48_000.0, 77);
        let mut peak = 0.0f32;
        for i in 0..4096 {
            let x = 0.4 * (TAU * 440.0 * i as f32 / 48_000.0).sin();
            let y = tape.process_sample(x, 0.5, 0.4, 0.3, 0.5);
            assert!(y.is_finite());
            peak = peak.max(y.abs());
        }
        assert!(peak > 0.1 && peak < 2.0);
    }
}
