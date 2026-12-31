use std::f32::consts::{PI, TAU};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMode {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    AllPass,
    Peak,
    LowShelf,
    HighShelf,
}

/// Cytomic / Andy Simper Trapezoidal (TPT) State Variable Filter.
///
/// Unconditionally stable under fast cutoff/Q modulation, zero heap allocations,
/// and supports LP, HP, BP, Notch, AllPass, Peak, LowShelf, and HighShelf responses.
#[derive(Debug, Clone, Copy)]
pub struct SvfFilter {
    sample_rate: f32,
    mode: FilterMode,
    cutoff_hz: f32,
    q: f32,
    gain_db: f32,

    // Precomputed coefficients
    a1: f32,
    a2: f32,
    a3: f32,
    m0: f32,
    m1: f32,
    m2: f32,

    // Integrator states
    ic1eq: f32,
    ic2eq: f32,
}

impl Default for SvfFilter {
    fn default() -> Self {
        Self::new(48_000.0, FilterMode::LowPass, 1_000.0, 0.7071)
    }
}

impl SvfFilter {
    pub fn new(sample_rate: f32, mode: FilterMode, cutoff_hz: f32, q: f32) -> Self {
        let mut f = Self {
            sample_rate: sample_rate.max(1.0),
            mode,
            cutoff_hz,
            q,
            gain_db: 0.0,
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            m0: 1.0,
            m1: 0.0,
            m2: 0.0,
            ic1eq: 0.0,
            ic2eq: 0.0,
        };
        f.update_coefficients();
        f
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
        self.update_coefficients();
    }

    pub fn set_params(&mut self, mode: FilterMode, cutoff_hz: f32, q: f32, gain_db: f32) {
        self.mode = mode;
        self.cutoff_hz = cutoff_hz;
        self.q = q;
        self.gain_db = gain_db;
        self.update_coefficients();
    }

    pub fn set_cutoff(&mut self, cutoff_hz: f32) {
        self.cutoff_hz = cutoff_hz;
        self.update_coefficients();
    }

    pub fn set_q(&mut self, q: f32) {
        self.q = q;
        self.update_coefficients();
    }

    pub fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }

    fn update_coefficients(&mut self) {
        let nyquist_guard = self.sample_rate * 0.49;
        let fc = self.cutoff_hz.clamp(10.0, nyquist_guard);
        let q = self.q.clamp(0.1, 40.0);

        let a_lin = 10.0f32.powf(self.gain_db / 40.0);
        let g0 = (PI * fc / self.sample_rate).tan();

        let (g, k, m0, m1, m2) = match self.mode {
            FilterMode::LowPass => (g0, 1.0 / q, 0.0, 0.0, 1.0),
            FilterMode::HighPass => {
                let k = 1.0 / q;
                (g0, k, 1.0, -k, -1.0)
            }
            FilterMode::BandPass => {
                // Constant-skirt-gain / unit peak bandpass (gain = 1 at cutoff)
                let k = 1.0 / q;
                (g0, k, 0.0, k, 0.0)
            }
            FilterMode::Notch => {
                let k = 1.0 / q;
                (g0, k, 1.0, -k, 0.0)
            }
            FilterMode::AllPass => {
                let k = 1.0 / q;
                (g0, k, 1.0, -2.0 * k, 0.0)
            }
            FilterMode::Peak => {
                let k = 1.0 / (q * a_lin);
                (g0, k, 1.0, k * (a_lin * a_lin - 1.0), 0.0)
            }
            FilterMode::LowShelf => {
                let g = g0 / a_lin.sqrt();
                let k = 1.0 / q;
                (g, k, 1.0, k * (a_lin - 1.0), a_lin * a_lin - 1.0)
            }
            FilterMode::HighShelf => {
                let g = g0 * a_lin.sqrt();
                let k = 1.0 / q;
                (
                    g,
                    k,
                    a_lin * a_lin,
                    k * (1.0 - a_lin) * a_lin,
                    1.0 - a_lin * a_lin,
                )
            }
        };

        self.a1 = 1.0 / (1.0 + g * (g + k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
        self.m0 = m0;
        self.m1 = m1;
        self.m2 = m2;
    }

    #[inline]
    pub fn process_sample(&mut self, v0: f32) -> f32 {
        let v3 = v0 - self.ic2eq;
        let v1 = self.a1 * self.ic1eq + self.a2 * v3;
        let v2 = self.ic2eq + self.a2 * self.ic1eq + self.a3 * v3;
        self.ic1eq = 2.0 * v1 - self.ic1eq;
        self.ic2eq = 2.0 * v2 - self.ic2eq;
        self.m0 * v0 + self.m1 * v1 + self.m2 * v2
    }

    pub fn process_block(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }
}

/// Cheap 1-pole high-pass DC blocker (~15 Hz default) to prevent DC drift after waveshapers or feedback.
#[derive(Debug, Clone, Copy)]
pub struct DcBlocker {
    r: f32,
    prev_in: f32,
    prev_out: f32,
}

impl DcBlocker {
    pub fn new(sample_rate: f32, cutoff_hz: f32) -> Self {
        let r = (-TAU * cutoff_hz.max(1.0) / sample_rate.max(1.0)).exp();
        Self {
            r,
            prev_in: 0.0,
            prev_out: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.prev_in = 0.0;
        self.prev_out = 0.0;
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        let y = x - self.prev_in + self.r * self.prev_out;
        self.prev_in = x;
        self.prev_out = y;
        y
    }

    pub fn process_block(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }
}

/// Exponential one-pole parameter smoother for zipper-free real-time modulation.
#[derive(Debug, Clone, Copy)]
pub struct Smoother {
    current: f32,
    target: f32,
    coeff: f32,
}

impl Smoother {
    pub fn new(initial: f32, sample_rate: f32, time_ms: f32) -> Self {
        let mut s = Self {
            current: initial,
            target: initial,
            coeff: 1.0,
        };
        s.set_time_ms(sample_rate, time_ms);
        s
    }

    pub fn set_time_ms(&mut self, sample_rate: f32, time_ms: f32) {
        let tau_samples = (time_ms.max(0.01) * 0.001) * sample_rate.max(1.0);
        self.coeff = 1.0 - (-1.0 / tau_samples).exp();
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn reset(&mut self, value: f32) {
        self.current = value;
        self.target = value;
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        self.current += self.coeff * (self.target - self.current);
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::measure_transfer_function;

    #[test]
    fn svf_lowpass_has_minus_3db_at_cutoff() {
        let sr = 48_000.0;
        let cutoff = 1_500.0;
        let mut filter = SvfFilter::new(sr, FilterMode::LowPass, cutoff, std::f32::consts::FRAC_1_SQRT_2);

        let tf = measure_transfer_function(|buf| filter.process_block(buf), 4096, sr);

        let dc_db = tf.magnitude_db_at_hz(50.0);
        let cutoff_db = tf.magnitude_db_at_hz(cutoff);
        let stop_db = tf.magnitude_db_at_hz(12_000.0);

        assert!(dc_db.abs() < 0.2, "expected ~0 dB passband, got {dc_db}");
        assert!(
            (cutoff_db - (-3.01)).abs() < 0.35,
            "expected ~-3 dB at cutoff, got {cutoff_db}"
        );
        assert!(
            stop_db < -30.0,
            "expected heavy attenuation at 12 kHz, got {stop_db}"
        );
    }

    #[test]
    fn svf_peak_eq_boosts_target_frequency() {
        let sr = 48_000.0;
        let mut filter = SvfFilter::default();
        filter.set_sample_rate(sr);
        filter.set_params(FilterMode::Peak, 2_000.0, 2.0, 6.0);

        let tf = measure_transfer_function(|buf| filter.process_block(buf), 4096, sr);
        let boost_db = tf.magnitude_db_at_hz(2_000.0);
        let far_db = tf.magnitude_db_at_hz(100.0);

        assert!(
            (boost_db - 6.0).abs() < 0.3,
            "expected +6 dB boost at 2 kHz, got {boost_db}"
        );
        assert!(far_db.abs() < 0.3, "expected ~0 dB far from peak, got {far_db}");
    }

    #[test]
    fn dc_blocker_removes_constant_offset() {
        let mut dc = DcBlocker::new(48_000.0, 20.0);
        let mut y = 0.0;
        for _ in 0..24_000 {
            y = dc.process_sample(1.0);
        }
        assert!(y.abs() < 0.01, "expected DC offset to decay near 0, got {y}");
    }

    #[test]
    fn smoother_converges_without_overshoot() {
        let mut sm = Smoother::new(0.0, 48_000.0, 5.0);
        sm.set_target(1.0);
        let mut prev = 0.0;
        for _ in 0..2_000 {
            let v = sm.next();
            assert!(v >= prev && v <= 1.0001);
            prev = v;
        }
        assert!((prev - 1.0).abs() < 1e-3);
    }
}
