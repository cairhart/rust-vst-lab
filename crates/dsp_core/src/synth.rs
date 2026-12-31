use std::f32::consts::TAU;

pub const MAX_VOICES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waveform {
    Sine,
    Triangle,
    Saw,
    Square,
}

#[derive(Debug, Clone, Copy)]
pub struct AdsrParams {
    pub attack_s: f32,
    pub decay_s: f32,
    pub sustain: f32,
    pub release_s: f32,
}

impl Default for AdsrParams {
    fn default() -> Self {
        Self {
            attack_s: 0.01,
            decay_s: 0.15,
            sustain: 0.7,
            release_s: 0.2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnvelopeStage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone, Copy)]
struct Voice {
    channel: u8,
    note: u8,
    velocity: f32,
    freq_hz: f32,
    phase: f32,
    stage: EnvelopeStage,
    env: f32,
    lp_state: f32,
    age: u64,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            channel: 0,
            note: 0,
            velocity: 0.0,
            freq_hz: 440.0,
            phase: 0.0,
            stage: EnvelopeStage::Idle,
            env: 0.0,
            lp_state: 0.0,
            age: 0,
        }
    }
}

impl Voice {
    fn is_idle(&self) -> bool {
        self.stage == EnvelopeStage::Idle
    }

    fn trigger(&mut self, channel: u8, note: u8, velocity: f32, age: u64) {
        self.channel = channel;
        self.note = note;
        self.velocity = velocity.clamp(0.0, 1.0);
        self.freq_hz = midi_note_to_freq(note);
        self.phase = 0.0;
        self.stage = EnvelopeStage::Attack;
        self.env = 0.0;
        self.lp_state = 0.0;
        self.age = age;
    }

    fn release(&mut self) {
        if self.stage != EnvelopeStage::Idle {
            self.stage = EnvelopeStage::Release;
        }
    }

    fn render_sample(
        &mut self,
        sample_rate: f32,
        waveform: Waveform,
        adsr: AdsrParams,
        filter_alpha: f32,
    ) -> f32 {
        if self.stage == EnvelopeStage::Idle {
            return 0.0;
        }

        match self.stage {
            EnvelopeStage::Idle => return 0.0,
            EnvelopeStage::Attack => {
                let inc = 1.0 / (adsr.attack_s.max(0.001) * sample_rate);
                self.env += inc;
                if self.env >= 1.0 {
                    self.env = 1.0;
                    self.stage = EnvelopeStage::Decay;
                }
            }
            EnvelopeStage::Decay => {
                let target = adsr.sustain.clamp(0.0, 1.0);
                let dec = (1.0 - target) / (adsr.decay_s.max(0.001) * sample_rate);
                self.env -= dec;
                if self.env <= target {
                    self.env = target;
                    self.stage = EnvelopeStage::Sustain;
                }
            }
            EnvelopeStage::Sustain => {
                self.env = adsr.sustain.clamp(0.0, 1.0);
            }
            EnvelopeStage::Release => {
                let dec = 1.0 / (adsr.release_s.max(0.001) * sample_rate);
                self.env -= dec;
                if self.env <= 0.0001 {
                    self.env = 0.0;
                    self.stage = EnvelopeStage::Idle;
                    return 0.0;
                }
            }
        }

        let dt = (self.freq_hz / sample_rate).clamp(0.0, 0.49);
        let raw = match waveform {
            Waveform::Sine => (self.phase * TAU).sin(),
            Waveform::Triangle => {
                let x = 2.0 * self.phase - 1.0;
                2.0 * (2.0 * x.abs() - 1.0) * 0.5
            }
            Waveform::Saw => {
                let mut value = 2.0 * self.phase - 1.0;
                value -= poly_blep(self.phase, dt);
                value
            }
            Waveform::Square => {
                let mut value = if self.phase < 0.5 { 1.0 } else { -1.0 };
                value += poly_blep(self.phase, dt);
                value -= poly_blep((self.phase + 0.5) % 1.0, dt);
                value
            }
        };

        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }

        self.lp_state += filter_alpha * (raw - self.lp_state);
        self.lp_state * self.env * self.velocity
    }
}

/// Pure-Rust polyphonic synthesizer engine with zero heap allocations during rendering.
pub struct PolySynthEngine {
    sample_rate: f32,
    voices: [Voice; MAX_VOICES],
    next_age: u64,
}

impl Default for PolySynthEngine {
    fn default() -> Self {
        Self::new(44_100.0)
    }
}

impl PolySynthEngine {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.max(1.0),
            voices: [Voice::default(); MAX_VOICES],
            next_age: 1,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
    }

    pub fn reset(&mut self) {
        for voice in &mut self.voices {
            *voice = Voice::default();
        }
        self.next_age = 1;
    }

    pub fn note_on(&mut self, channel: u8, note: u8, velocity: f32) {
        if velocity <= 0.0 {
            self.note_off(channel, note);
            return;
        }

        let age = self.next_age;
        self.next_age = self.next_age.wrapping_add(1);

        if let Some(voice) = self
            .voices
            .iter_mut()
            .find(|v| !v.is_idle() && v.channel == channel && v.note == note)
        {
            voice.trigger(channel, note, velocity, age);
            return;
        }

        if let Some(voice) = self.voices.iter_mut().find(|v| v.is_idle()) {
            voice.trigger(channel, note, velocity, age);
            return;
        }

        let steal_idx = self
            .voices
            .iter()
            .enumerate()
            .filter(|(_, v)| v.stage == EnvelopeStage::Release)
            .min_by_key(|(_, v)| v.age)
            .or_else(|| self.voices.iter().enumerate().min_by_key(|(_, v)| v.age))
            .map(|(idx, _)| idx)
            .unwrap_or(0);

        self.voices[steal_idx].trigger(channel, note, velocity, age);
    }

    pub fn note_off(&mut self, channel: u8, note: u8) {
        for voice in &mut self.voices {
            if !voice.is_idle() && voice.channel == channel && voice.note == note {
                voice.release();
            }
        }
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| !v.is_idle()).count()
    }

    pub fn render_sample(
        &mut self,
        waveform: Waveform,
        adsr: AdsrParams,
        cutoff_hz: f32,
        gain: f32,
    ) -> f32 {
        let clamped_cutoff = cutoff_hz.clamp(20.0, self.sample_rate * 0.45);
        let filter_alpha = 1.0 - (-TAU * clamped_cutoff / self.sample_rate).exp();

        let mut sum = 0.0f32;
        for voice in &mut self.voices {
            sum += voice.render_sample(self.sample_rate, waveform, adsr, filter_alpha);
        }

        (sum * 0.25 * gain).tanh()
    }

    /// Renders an entire audio frame into `out`.
    pub fn render_frame(
        &mut self,
        out: &mut [f32],
        waveform: Waveform,
        adsr: AdsrParams,
        cutoff_hz: f32,
        gain: f32,
    ) {
        for sample in out.iter_mut() {
            *sample = self.render_sample(waveform, adsr, cutoff_hz, gain);
        }
    }
}

pub fn midi_note_to_freq(note: u8) -> f32 {
    440.0 * 2.0f32.powf((note as f32 - 69.0) / 12.0)
}

#[inline]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return 0.0;
    }
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_a4_is_440_hz() {
        let freq = midi_note_to_freq(69);
        assert!((freq - 440.0).abs() < 1e-4);
    }

    #[test]
    fn silent_before_note_on() {
        let mut engine = PolySynthEngine::new(48_000.0);
        let adsr = AdsrParams::default();
        for _ in 0..128 {
            let s = engine.render_sample(Waveform::Sine, adsr, 12_000.0, 1.0);
            assert_eq!(s, 0.0);
        }
    }

    #[test]
    fn note_on_produces_signal_and_note_off_returns_to_silence() {
        let sr = 48_000.0;
        let mut engine = PolySynthEngine::new(sr);
        let adsr = AdsrParams {
            attack_s: 0.005,
            decay_s: 0.01,
            sustain: 0.8,
            release_s: 0.02,
        };

        engine.note_on(0, 69, 1.0);
        assert_eq!(engine.active_voice_count(), 1);

        let mut peak = 0.0f32;
        for _ in 0..2048 {
            let s = engine.render_sample(Waveform::Sine, adsr, 16_000.0, 1.0);
            peak = peak.max(s.abs());
        }
        assert!(peak > 0.1, "expected audible output, got peak {peak}");

        engine.note_off(0, 69);
        for _ in 0..4096 {
            engine.render_sample(Waveform::Sine, adsr, 16_000.0, 1.0);
        }
        assert_eq!(engine.active_voice_count(), 0);
        assert_eq!(
            engine.render_sample(Waveform::Sine, adsr, 16_000.0, 1.0),
            0.0
        );
    }

    #[test]
    fn polyphony_and_voice_stealing_are_bounded() {
        let mut engine = PolySynthEngine::new(48_000.0);
        let adsr = AdsrParams::default();

        for note in 40..(40 + MAX_VOICES as u8 + 8) {
            engine.note_on(0, note, 0.8);
            engine.render_sample(Waveform::Saw, adsr, 8_000.0, 1.0);
        }

        assert_eq!(engine.active_voice_count(), MAX_VOICES);
    }

    #[test]
    fn lowpass_filter_reduces_high_frequency_energy() {
        let sr = 48_000.0;
        let adsr = AdsrParams {
            attack_s: 0.001,
            decay_s: 0.001,
            sustain: 1.0,
            release_s: 0.05,
        };

        let measure_rms = |cutoff_hz: f32| -> f32 {
            let mut engine = PolySynthEngine::new(sr);
            engine.note_on(0, 84, 1.0);
            let mut sum_sq = 0.0f32;
            let n = 4096;
            for _ in 0..n {
                let s = engine.render_sample(Waveform::Saw, adsr, cutoff_hz, 1.0);
                sum_sq += s * s;
            }
            (sum_sq / n as f32).sqrt()
        };

        let bright_rms = measure_rms(16_000.0);
        let dark_rms = measure_rms(200.0);
        assert!(dark_rms < bright_rms * 0.5);
    }
}
