use std::f32::consts::TAU;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LfoWaveform {
    Sine,
    Triangle,
    Saw,
    Square,
}

/// Real-time low-frequency oscillator outputting bipolar values in `[-1.0, 1.0]`.
#[derive(Debug, Clone, Copy)]
pub struct Lfo {
    sample_rate: f32,
    rate_hz: f32,
    phase: f32,
    waveform: LfoWaveform,
}

impl Default for Lfo {
    fn default() -> Self {
        Self::new(48_000.0, 1.0, LfoWaveform::Sine)
    }
}

impl Lfo {
    pub fn new(sample_rate: f32, rate_hz: f32, waveform: LfoWaveform) -> Self {
        Self {
            sample_rate: sample_rate.max(1.0),
            rate_hz: rate_hz.max(0.0),
            phase: 0.0,
            waveform,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
    }

    pub fn set_rate(&mut self, rate_hz: f32) {
        self.rate_hz = rate_hz.clamp(0.0, self.sample_rate * 0.25);
    }

    pub fn set_waveform(&mut self, waveform: LfoWaveform) {
        self.waveform = waveform;
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        let out = match self.waveform {
            LfoWaveform::Sine => (self.phase * TAU).sin(),
            LfoWaveform::Triangle => {
                let x = 2.0 * self.phase - 1.0;
                1.0 - 2.0 * x.abs()
            }
            LfoWaveform::Saw => 2.0 * self.phase - 1.0,
            LfoWaveform::Square => {
                if self.phase < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
        };

        self.phase += self.rate_hz / self.sample_rate;
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
        }
        out
    }

    /// Unipolar output in `[0.0, 1.0]`.
    #[inline]
    pub fn next_unipolar(&mut self) -> f32 {
        0.5 * (self.next() + 1.0)
    }
}

/// Real-time audio envelope follower (converts an audio signal into a smooth unipolar control signal).
#[derive(Debug, Clone, Copy)]
pub struct EnvelopeFollower {
    sample_rate: f32,
    attack_coeff: f32,
    release_coeff: f32,
    env: f32,
}

impl Default for EnvelopeFollower {
    fn default() -> Self {
        Self::new(48_000.0, 10.0, 100.0)
    }
}

impl EnvelopeFollower {
    pub fn new(sample_rate: f32, attack_ms: f32, release_ms: f32) -> Self {
        let mut ef = Self {
            sample_rate: sample_rate.max(1.0),
            attack_coeff: 0.0,
            release_coeff: 0.0,
            env: 0.0,
        };
        ef.set_times(attack_ms, release_ms);
        ef
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
    }

    pub fn set_times(&mut self, attack_ms: f32, release_ms: f32) {
        let a_s = (attack_ms.max(0.1) * 0.001) * self.sample_rate;
        let r_s = (release_ms.max(0.1) * 0.001) * self.sample_rate;
        self.attack_coeff = (-1.0 / a_s).exp();
        self.release_coeff = (-1.0 / r_s).exp();
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
    }

    #[inline]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let level = input.abs();
        let coeff = if level > self.env {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.env = coeff * self.env + (1.0 - coeff) * level;
        self.env
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lfo_cycles_within_bounds() {
        let mut lfo = Lfo::new(1000.0, 10.0, LfoWaveform::Sine);
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for _ in 0..200 {
            let v = lfo.next();
            min = min.min(v);
            max = max.max(v);
        }
        assert!(min < -0.95 && max > 0.95);
        assert!(min >= -1.0001 && max <= 1.0001);
    }

    #[test]
    fn envelope_follower_tracks_attack_and_release() {
        let mut ef = EnvelopeFollower::new(48_000.0, 5.0, 20.0);
        let mut peak = 0.0f32;
        for _ in 0..2_000 {
            peak = ef.process_sample(1.0);
        }
        assert!(peak > 0.95, "expected envelope to approach 1.0, got {peak}");

        let mut decayed = peak;
        for _ in 0..6_000 {
            decayed = ef.process_sample(0.0);
        }
        assert!(decayed < 0.05, "expected envelope to decay near 0, got {decayed}");
    }
}
