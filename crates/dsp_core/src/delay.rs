/// Pre-allocated circular delay line with integer, linear, and cubic Hermite fractional reads.
///
/// Zero heap allocations during `write` / `read_*` / `process_sample`.
#[derive(Debug, Clone)]
pub struct DelayLine {
    buf: Vec<f32>,
    mask: usize,
    write_pos: usize,
    max_delay: usize,
}

impl DelayLine {
    /// Allocates a delay line capable of holding at least `max_delay_samples` samples.
    ///
    /// Internally rounds buffer length up to a power of two for branchless bitmask wrapping.
    pub fn new(max_delay_samples: usize) -> Self {
        let max_delay = max_delay_samples.max(4);
        // Need extra headroom (+4) for 4-point cubic interpolation around the newest/oldest sample
        let cap = (max_delay + 4).next_power_of_two();
        Self {
            buf: vec![0.0; cap],
            mask: cap - 1,
            write_pos: 0,
            max_delay,
        }
    }

    pub fn from_ms(sample_rate: f32, max_delay_ms: f32) -> Self {
        let samples = ((sample_rate.max(1.0) * max_delay_ms.max(1.0)) / 1000.0).ceil() as usize;
        Self::new(samples)
    }

    pub fn max_delay_samples(&self) -> usize {
        self.max_delay
    }

    pub fn reset(&mut self) {
        self.buf.fill(0.0);
        self.write_pos = 0;
    }

    /// Pushes one sample into the delay line and advances the write cursor.
    #[inline]
    pub fn write(&mut self, sample: f32) {
        self.buf[self.write_pos] = sample;
        self.write_pos = (self.write_pos + 1) & self.mask;
    }

    /// Reads the sample written `delay_samples` ago (`delay_samples = 0` is the most recently written sample).
    #[inline]
    pub fn read_int(&self, delay_samples: usize) -> f32 {
        let d = delay_samples.min(self.max_delay);
        let idx = self.write_pos.wrapping_sub(1 + d) & self.mask;
        self.buf[idx]
    }

    /// Fractional delay read using linear interpolation.
    #[inline]
    pub fn read_linear(&self, delay_samples: f32) -> f32 {
        let d = delay_samples.clamp(0.0, self.max_delay as f32);
        let idx0 = d.floor() as usize;
        let frac = d - idx0 as f32;
        let s0 = self.read_int(idx0);
        let s1 = self.read_int(idx0 + 1);
        s0 + frac * (s1 - s0)
    }

    /// Fractional delay read using 4-point Catmull-Rom / cubic Hermite interpolation
    /// (cleaner high-frequency preservation for chorus, flanger, and Karplus-Strong synthesis).
    #[inline]
    pub fn read_cubic(&self, delay_samples: f32) -> f32 {
        let d = delay_samples.clamp(1.0, (self.max_delay - 2).max(1) as f32);
        let idx0 = d.floor() as usize;
        let t = d - idx0 as f32;

        let ym1 = self.read_int(idx0 - 1);
        let y0 = self.read_int(idx0);
        let y1 = self.read_int(idx0 + 1);
        let y2 = self.read_int(idx0 + 2);

        // 4-point, 3rd-order Hermite polynomial
        let c0 = y0;
        let c1 = 0.5 * (y1 - ym1);
        let c2 = ym1 - 2.5 * y0 + 2.0 * y1 - 0.5 * y2;
        let c3 = 0.5 * (y2 - ym1) + 1.5 * (y0 - y1);

        ((c3 * t + c2) * t + c1) * t + c0
    }

    /// Convenience helper: writes `input` and returns the delayed sample (cubic-interpolated).
    #[inline]
    pub fn process_sample(&mut self, input: f32, delay_samples: f32) -> f32 {
        self.write(input);
        if delay_samples < 1.0 {
            self.read_linear(delay_samples)
        } else {
            self.read_cubic(delay_samples)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn integer_delay_shifts_impulse_accurately() {
        let mut dl = DelayLine::new(64);
        let mut out = Vec::new();
        for i in 0..20 {
            let x = if i == 0 { 1.0 } else { 0.0 };
            dl.write(x);
            out.push(dl.read_int(7));
        }
        for (i, &v) in out.iter().enumerate() {
            let expected = if i == 7 { 1.0 } else { 0.0 };
            assert!((v - expected).abs() < 1e-6, "at sample {i}: expected {expected}, got {v}");
        }
    }

    #[test]
    fn cubic_fractional_delay_tracks_sine_phase_accurately() {
        let sr = 48_000.0;
        let freq = 1_000.0;
        let delay = 12.35f32;
        let mut dl = DelayLine::new(64);

        let mut max_err = 0.0f32;
        for n in 0..200 {
            let x = (TAU * freq * n as f32 / sr).sin();
            let y = dl.process_sample(x, delay);
            if n >= 30 {
                let expected = (TAU * freq * (n as f32 - delay) / sr).sin();
                max_err = max_err.max((y - expected).abs());
            }
        }
        assert!(
            max_err < 2e-3,
            "expected cubic interpolation error < 2e-3, got {max_err}"
        );
    }
}
