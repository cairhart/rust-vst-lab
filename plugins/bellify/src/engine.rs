use std::f32::consts::{PI, TAU};

use dsp_core::{
    midi_note_to_freq, Complex, DcBlocker, DelayLine, FastRng, FilterMode, StftAnalyzer, SvfFilter,
};

pub const MAX_BELL_VOICES: usize = 24;
const NUM_PARTIALS: usize = 7;
const STFT_SIZE: usize = 2048;
const STFT_HOP: usize = 256;
const NUM_BINS: usize = STFT_SIZE / 2 + 1;

/// Acoustic bell character presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BellCharacter {
    /// Clean harmonic-matched bell (exact fundamental + harmonic octaves/12th + subtle bell chime kiss; best for vocals & chords).
    PureBell,
    /// Warm brass church/holiday bell (hum, prime, minor-third tierce, fifth, nominal, sparkle).
    HolidayChurch,
    /// Bright, crystalline silver sleigh / glockenspiel bell.
    SilverChime,
    /// Deep resonant tubular bell / carillon.
    Tubular,
}

impl BellCharacter {
    /// `(frequency_ratio, relative_amplitude, decay_multiplier)` for the 7 modal partials.
    pub const fn partials(self) -> [(f32, f32, f32); NUM_PARTIALS] {
        match self {
            Self::PureBell => [
                (1.000, 1.00, 1.00), // Exact fundamental
                (2.000, 0.36, 0.65), // Clean octave
                (3.000, 0.16, 0.42), // Clean 12th
                (4.000, 0.08, 0.28), // Clean 2nd octave
                (2.756, 0.09, 0.18), // Subtle crystalline bell shimmer (fast decay)
                (5.404, 0.05, 0.11), // Delicate metallic attack sparkle
                (6.000, 0.03, 0.08), // Airy chime sheen
            ],
            Self::HolidayChurch => [
                (0.500, 0.24, 1.35), // Hum
                (1.000, 1.00, 1.00), // Prime (fundamental)
                (1.183, 0.52, 0.82), // Tierce (minor 3rd bell shimmer)
                (1.506, 0.34, 0.68), // Quint (5th)
                (2.000, 0.48, 0.55), // Nominal (octave)
                (2.756, 0.28, 0.35), // Superquint overtone
                (3.760, 0.16, 0.22), // Crystalline top air
            ],
            Self::SilverChime => [
                (1.000, 1.00, 1.00),
                (2.000, 0.45, 0.72),
                (2.756, 0.62, 0.55),
                (3.000, 0.25, 0.45),
                (4.070, 0.32, 0.30),
                (5.404, 0.22, 0.20),
                (6.820, 0.12, 0.14),
            ],
            Self::Tubular => [
                (0.500, 0.35, 1.25),
                (1.000, 1.00, 1.00),
                (1.498, 0.42, 0.80),
                (2.000, 0.36, 0.65),
                (2.410, 0.24, 0.45),
                (3.120, 0.18, 0.30),
                (4.180, 0.10, 0.18),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BellConfig {
    /// Dry / Wet mix (`0.0` = dry input, `1.0` = 100% composite bells).
    pub mix: f32,
    /// Bell ring decay time in seconds (`0.25 .. 4.5`).
    pub decay_s: f32,
    /// Spectral peak sensitivity (`0.0 .. 1.0`, higher triggers bells on quieter frequencies).
    pub sensitivity: f32,
    /// Brightness / overtone tilt (`0.0 .. 1.0`).
    pub brightness: f32,
    /// Optional pitch quantization to nearest semitone (`true` = musical bells, `false` = exact composite partials).
    pub quantize_pitch: bool,
    /// Frequency-domain grouping (`0.0` = separate partials/harmonics, `1.0` = merge nearby peaks & harmonics into fewer bells).
    pub freq_grouping: f32,
    /// Time-domain grouping (`0.0` = rapid shimmer retriggers, `1.0` = hold long notes / onset-only grouping).
    pub time_grouping: f32,
    pub character: BellCharacter,
}

impl Default for BellConfig {
    fn default() -> Self {
        Self {
            mix: 0.85,
            decay_s: 1.8,
            sensitivity: 0.55,
            brightness: 0.65,
            quantize_pitch: false,
            freq_grouping: 0.45,
            time_grouping: 0.45,
            character: BellCharacter::PureBell,
        }
    }
}

/// Real-time visual state for one active ringing bell voice (zero heap allocation).
#[derive(Debug, Clone, Copy, Default)]
pub struct VoiceSnapshot {
    pub active: bool,
    pub freq_hz: f32,
    pub env: f32,
    pub velocity: f32,
    pub trigger_id: u32,
}

/// One polyphonic modal bell voice (7 pure decaying sinusoidal partials + smooth click-free attack).
#[derive(Debug, Clone, Copy)]
struct BellVoice {
    active: bool,
    base_freq_hz: f32,
    velocity: f32,
    age: u64,
    phases: [f32; NUM_PARTIALS],
    phase_incs: [f32; NUM_PARTIALS],
    amps: [f32; NUM_PARTIALS],
    decays: [f32; NUM_PARTIALS],
    attack_env: f32,
    attack_inc: f32,
}

impl Default for BellVoice {
    fn default() -> Self {
        Self {
            active: false,
            base_freq_hz: 440.0,
            velocity: 0.0,
            age: 0,
            phases: [0.0; NUM_PARTIALS],
            phase_incs: [0.0; NUM_PARTIALS],
            amps: [0.0; NUM_PARTIALS],
            decays: [0.9999; NUM_PARTIALS],
            attack_env: 1.0,
            attack_inc: 1.0,
        }
    }
}

impl BellVoice {
    #[inline]
    fn live_envelope(&self) -> f32 {
        if !self.active {
            return 0.0;
        }
        let mut sum = 0.0f32;
        for &a in &self.amps {
            sum += a;
        }
        (sum / 0.85).clamp(0.0, 1.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger(
        &mut self,
        sample_rate: f32,
        freq_hz: f32,
        velocity: f32,
        decay_s: f32,
        brightness: f32,
        character: BellCharacter,
        age: u64,
    ) {
        let nyquist = sample_rate * 0.46;
        let f0 = freq_hz.clamp(65.0, nyquist * 0.5);
        let vel = velocity.clamp(0.04, 1.0);
        let partials = character.partials();

        self.active = true;
        self.base_freq_hz = f0;
        self.velocity = vel;
        self.age = age;

        // Higher-pitched bells naturally decay slightly quicker than deep church bells
        let pitch_decay_scale = (440.0 / f0).powf(0.32).clamp(0.35, 1.8);
        let base_decay_s = (decay_s * pitch_decay_scale).clamp(0.10, 6.0);

        for i in 0..NUM_PARTIALS {
            let (ratio, rel_amp, decay_mul) = partials[i];
            let p_freq = f0 * ratio;
            if p_freq < nyquist {
                // Exact pitch locking (zero random frequency jitter/detuning!)
                self.phase_incs[i] = p_freq / sample_rate;
                self.phases[i] = 0.0;

                let bright_weight = if ratio > 1.2 {
                    0.35 + brightness * 0.95
                } else {
                    1.0
                };
                self.amps[i] = vel * rel_amp * bright_weight * 0.42;
                let tau_samples = (base_decay_s * decay_mul * sample_rate).max(64.0);
                // -60 dB decay over tau_samples => exp(-6.9077 / tau)
                self.decays[i] = (-6.907_755 / tau_samples).exp();
            } else {
                self.phase_incs[i] = 0.0;
                self.amps[i] = 0.0;
                self.decays[i] = 0.0;
            }
        }

        // Clean 1.5 ms attack ramp (zero broadband white-noise click!)
        self.attack_env = 0.0;
        self.attack_inc = 1.0 / (0.0015 * sample_rate).max(1.0);
    }

    #[inline]
    fn render_sample(&mut self) -> f32 {
        if !self.active {
            return 0.0;
        }

        let mut sum = 0.0f32;
        let mut energy = 0.0f32;

        for i in 0..NUM_PARTIALS {
            let a = self.amps[i];
            if a > 1e-5 {
                let s = (self.phases[i] * TAU).sin() * a;
                sum += s;
                energy += a;

                let mut ph = self.phases[i] + self.phase_incs[i];
                if ph >= 1.0 {
                    ph -= ph.floor();
                }
                self.phases[i] = ph;
                self.amps[i] = a * self.decays[i];
            }
        }

        if self.attack_env < 1.0 {
            self.attack_env = (self.attack_env + self.attack_inc).min(1.0);
            sum *= self.attack_env;
        }

        if energy < 2e-4 {
            self.active = false;
        }

        sum
    }
}

/// Real-time spectral frequency isolator + polyphonic modal bell engine.
///
/// Zero heap allocations during `process_block`.
pub struct BellifyEngine {
    sample_rate: f32,
    voices: [BellVoice; MAX_BELL_VOICES],
    next_age: u64,
    rng: FastRng,

    // Real-time 2048-pt STFT + Phase-Vocoder frequency isolation state
    analyzer: StftAnalyzer,
    fft_bins: [Complex; STFT_SIZE],
    prev_mags: [f32; NUM_BINS],
    prev_raw_mags: [f32; NUM_BINS],
    prev_phases: [f32; NUM_BINS],
    /// Running spectral peak envelope so bell velocities preserve true relative input dynamics!
    spectral_peak_ref: f32,
    /// Per-semitone cooldown in STFT hops so sustained tones & vibrato don't retrigger excessively.
    note_cooldown_hops: [u16; 128],
    /// Brief global onset spacing in STFT hops at high time-grouping.
    global_cooldown_hops: u16,

    // Subtle shimmer space & output conditioning
    shimmer_delay: DelayLine,
    shimmer_lp: SvfFilter,
    dc: DcBlocker,

    // Telemetry for the snowy bell UI!
    strike_impulse: f32,
    activity_level: f32,
    input_level: f32,
    output_level: f32,
    ring_count_total: u32,
    last_bell_hz: f32,
}

impl BellifyEngine {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate.max(1.0);
        Self {
            sample_rate: sr,
            voices: [BellVoice::default(); MAX_BELL_VOICES],
            next_age: 1,
            rng: FastRng::new(0x1225_BE11_C415_7AA5),
            analyzer: StftAnalyzer::new(STFT_SIZE, STFT_HOP),
            fft_bins: [Complex::ZERO; STFT_SIZE],
            prev_mags: [0.0; NUM_BINS],
            prev_raw_mags: [0.0; NUM_BINS],
            prev_phases: [0.0; NUM_BINS],
            spectral_peak_ref: 0.02,
            note_cooldown_hops: [0; 128],
            global_cooldown_hops: 0,
            shimmer_delay: DelayLine::from_ms(sr, 250.0),
            shimmer_lp: SvfFilter::new(sr, FilterMode::LowPass, 6_500.0, 0.707),
            dc: DcBlocker::new(sr, 18.0),
            strike_impulse: 0.0,
            activity_level: 0.0,
            input_level: 0.0,
            output_level: 0.0,
            ring_count_total: 0,
            last_bell_hz: 523.25,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let sr = sample_rate.max(1.0);
        self.sample_rate = sr;
        self.shimmer_delay = DelayLine::from_ms(sr, 250.0);
        self.shimmer_lp.set_sample_rate(sr);
        self.dc = DcBlocker::new(sr, 18.0);
    }

    pub fn reset(&mut self) {
        for v in &mut self.voices {
            *v = BellVoice::default();
        }
        self.analyzer.reset();
        self.fft_bins.fill(Complex::ZERO);
        self.prev_mags.fill(0.0);
        self.prev_raw_mags.fill(0.0);
        self.prev_phases.fill(0.0);
        self.spectral_peak_ref = 0.02;
        self.note_cooldown_hops.fill(0);
        self.global_cooldown_hops = 0;
        self.shimmer_delay.reset();
        self.shimmer_lp.reset();
        self.dc.reset();
        self.strike_impulse = 0.0;
        self.activity_level = 0.0;
        self.input_level = 0.0;
        self.output_level = 0.0;
    }

    /// Manually strikes a bell at an exact frequency (used by STFT resynthesis, MIDI, or clicking the bell!).
    pub fn trigger_bell(&mut self, freq_hz: f32, velocity: f32, cfg: &BellConfig) {
        let freq = if cfg.quantize_pitch {
            quantize_hz_to_semitone(freq_hz)
        } else {
            freq_hz
        };

        let age = self.next_age;
        self.next_age = self.next_age.wrapping_add(1);

        // Pick an idle voice, or steal the quietest / oldest active voice
        let idx = self
            .voices
            .iter()
            .position(|v| !v.active)
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.age)
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            });

        self.voices[idx].trigger(
            self.sample_rate,
            freq,
            velocity,
            cfg.decay_s,
            cfg.brightness,
            cfg.character,
            age,
        );

        self.strike_impulse = (self.strike_impulse + velocity * 0.85).min(1.5);
        self.activity_level = (self.activity_level + velocity * 0.28).min(1.0);
        self.ring_count_total = self.ring_count_total.wrapping_add(1);
        self.last_bell_hz = freq;
    }

    pub fn trigger_midi_note(&mut self, note: u8, velocity: f32, cfg: &BellConfig) {
        let freq = midi_note_to_freq(note);
        self.trigger_bell(freq, velocity, cfg);
    }

    /// Triggers a festive triad chime when the user clicks the bell in the UI!
    pub fn trigger_ui_bell_click(&mut self, cfg: &BellConfig) {
        // Pick a joyful C major / holiday chord partial (C5, E5, G5, B5, D6)
        const CHIME_NOTES: [u8; 6] = [72, 76, 79, 83, 84, 86];
        let base_idx = (self.rng.next_u64() as usize) % CHIME_NOTES.len();
        let note = CHIME_NOTES[base_idx];
        self.trigger_midi_note(note, 0.9, cfg);
        // Gentle octave/fifth shimmer companion
        let companion = CHIME_NOTES[(base_idx + 2) % CHIME_NOTES.len()];
        self.trigger_midi_note(companion, 0.42, cfg);
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    pub fn voice_snapshot(&self, idx: usize) -> VoiceSnapshot {
        if idx >= MAX_BELL_VOICES {
            return VoiceSnapshot::default();
        }
        let v = &self.voices[idx];
        VoiceSnapshot {
            active: v.active,
            freq_hz: v.base_freq_hz,
            env: v.live_envelope(),
            velocity: v.velocity,
            trigger_id: v.age as u32,
        }
    }

    pub fn activity_level(&self) -> f32 {
        self.activity_level
    }

    pub fn strike_impulse(&self) -> f32 {
        self.strike_impulse
    }

    pub fn input_level(&self) -> f32 {
        self.input_level
    }

    pub fn output_level(&self) -> f32 {
        self.output_level
    }

    pub fn ring_count_total(&self) -> u32 {
        self.ring_count_total
    }

    pub fn last_bell_hz(&self) -> f32 {
        self.last_bell_hz
    }

    /// Processes an audio block in real time:
    /// 1. Isolates dominant spectral frequencies from `input_mono` via STFT and replaces them with ringing bells.
    /// 2. Renders all active modal bell voices (both from audio resynthesis and MIDI/UI triggers).
    /// 3. Blends dry input with composite bells according to `cfg.mix`.
    pub fn process_block(&mut self, input_mono: &[f32], out_mono: &mut [f32], cfg: &BellConfig) {
        let n = input_mono.len().min(out_mono.len());
        let dt_block = n as f32 / self.sample_rate;

        // Smooth decay on visual telemetry
        self.strike_impulse *= (-dt_block / 0.14).exp();
        self.activity_level *= (-dt_block / 1.4).exp();

        let delay_samples = (0.042 * self.sample_rate).clamp(32.0, 10_000.0);
        let mix = cfg.mix.clamp(0.0, 1.0);
        let mut energy_sq = 0.0f32;
        let mut in_energy_sq = 0.0f32;

        for i in 0..n {
            let dry = input_mono[i];
            in_energy_sq += dry * dry;

            // 1. Feed real-time STFT analyzer; every hop (256 samples ~5.3ms), isolate dominant frequencies!
            if self.analyzer.push_sample(dry, &mut self.fft_bins) {
                self.extract_and_trigger_bells(cfg);
            }

            // 2. Render all ringing modal bell voices
            let mut bell_sum = 0.0f32;
            for voice in &mut self.voices {
                bell_sum += voice.render_sample();
            }

            // 3. Subtle crystalline slap/halo delay so composite bells bloom in space
            let delayed = self.shimmer_delay.read_cubic(delay_samples);
            let damped = self.shimmer_lp.process_sample(delayed);
            self.shimmer_delay
                .write((bell_sum + damped * 0.28).clamp(-2.0, 2.0));

            let wet = bell_sum + delayed * 0.22;
            let mixed = dry * (1.0 - mix) + wet * mix;
            let out = self.dc.process_sample(mixed).tanh();
            out_mono[i] = out;
            let sig = wet.abs().max(out.abs());
            energy_sq += sig * sig;
        }

        if n > 0 {
            let in_rms = (in_energy_sq / n as f32).sqrt();
            let in_target = (in_rms * 6.0).clamp(0.0, 1.0);
            if in_target > self.input_level {
                self.input_level = self.input_level * 0.35 + in_target * 0.65;
            } else {
                let release = (-dt_block / 0.16).exp();
                self.input_level = in_target + (self.input_level - in_target) * release;
            }

            let rms = (energy_sq / n as f32).sqrt();
            let target = (rms * 4.5).clamp(0.0, 1.0);
            if target > self.output_level {
                self.output_level = self.output_level * 0.35 + target * 0.65;
            } else {
                let release = (-dt_block / 0.14).exp();
                self.output_level = target + (self.output_level - target) * release;
            }
        }
    }

    /// Isolates spectral peaks from the current STFT frame, applying Frequency-Domain Grouping
    /// (pitch clustering + harmonic folding) and Time-Domain Grouping (onset gating + hold cooldown).
    fn extract_and_trigger_bells(&mut self, cfg: &BellConfig) {
        // Tick down per-semitone & global cooldowns
        for cd in &mut self.note_cooldown_hops {
            if *cd > 0 {
                *cd -= 1;
            }
        }
        if self.global_cooldown_hops > 0 {
            self.global_cooldown_hops -= 1;
        }

        let bin_hz = self.sample_rate / STFT_SIZE as f32;
        let min_bin = ((65.0 / bin_hz).ceil() as usize).clamp(2, NUM_BINS - 3);
        let max_bin = ((5_200.0 / bin_hz).floor() as usize).clamp(min_bin + 1, NUM_BINS - 2);

        // Normalize FFT magnitudes to roughly 0..1 for unit-amplitude sine waves
        let norm = 2.0 / (STFT_SIZE as f32 * 0.5);
        // Sensitivity maps 0.0 -> 0.032 (-30 dBFS), 0.72 -> ~0.0025 (-52 dBFS), 1.0 -> 0.0006 (-64 dBFS)
        let sens = cfg.sensitivity.clamp(0.0, 1.0);
        let mag_threshold = 0.032 * (1.0 - sens).powf(2.2) + 0.0006;

        let fg = cfg.freq_grouping.clamp(0.0, 1.0);
        let tg = cfg.time_grouping.clamp(0.0, 1.0);

        // Time-domain grouping reduces sustained re-triggering so long notes ring once at onset
        let sustain_weight = (1.0 - tg).powf(1.6) * 0.60;
        let flux_decay_ref = 0.85 + tg * 0.12;
        let score_thresh = mag_threshold * (0.45 + tg * 0.30);

        // Collect up to 16 local spectral maxima on the stack (zero heap allocation!)
        const MAX_RAW_PEAKS: usize = 16;
        let mut raw_peaks: [(f32, f32, bool); MAX_RAW_PEAKS] = [(0.0, 0.0, false); MAX_RAW_PEAKS];
        let mut raw_count = 0usize;

        let mut mags = [0.0f32; NUM_BINS];
        let mut frame_max_mag = 0.0f32;
        for k in (min_bin - 1)..=(max_bin + 1) {
            let m = self.fft_bins[k].mag() * norm;
            mags[k] = m;
            if m > frame_max_mag {
                frame_max_mag = m;
            }
        }

        // Smooth running spectral reference (fast attack, ~0.45s release) so relative peak
        // dynamics inside every vocal phrase / chord are preserved naturally!
        if frame_max_mag > self.spectral_peak_ref {
            self.spectral_peak_ref = self.spectral_peak_ref * 0.25 + frame_max_mag * 0.75;
        } else {
            self.spectral_peak_ref = (self.spectral_peak_ref * 0.985).max(0.015);
        }

        let expected_step_per_bin = TAU * (STFT_HOP as f32) / (STFT_SIZE as f32);
        let pv_scale = (STFT_SIZE as f32) / (TAU * STFT_HOP as f32);

        for k in min_bin..=max_bin {
            let m = mags[k];
            let prev = self.prev_mags[k];
            let prev_raw = self.prev_raw_mags[k];
            let phase = self.fft_bins[k].im.atan2(self.fft_bins[k].re);
            let prev_phase = self.prev_phases[k];

            // Update spectral memory & phase history for next hop
            self.prev_mags[k] = prev * 0.72 + m * 0.28;
            self.prev_raw_mags[k] = m;
            self.prev_phases[k] = phase;

            // Must be a true local spectral maximum above threshold
            if m > mag_threshold && m > mags[k - 1] && m >= mags[k + 1] {
                // Peak-body confirmation: skip the tiny leading Hann-window tail (where energy is still
                // shooting up >1.95x per hop and prev_phase isn't locked yet) so every trigger gets
                // full amplitude accuracy, synchronized chord/harmonic peaks, and < 0.5 Hz PV pitch lock!
                if prev_raw <= mag_threshold * 0.45 || m > prev_raw * 1.95 {
                    continue;
                }

                let flux = (m - prev * flux_decay_ref).max(0.0);
                let is_onset = flux > mag_threshold * (0.32 + tg * 0.38);

                // 1. Phase-Vocoder instantaneous frequency (< 0.5 Hz accuracy even on low vocals!)
                let expected = (k as f32) * expected_step_per_bin;
                let dphi = wrap_pi(phase - prev_phase - expected);
                let pv_delta = dphi * pv_scale;

                // 2. Parabolic magnitude fallback if phase jump is outside bin width
                let alpha = mags[k - 1];
                let beta = m;
                let gamma = mags[k + 1];
                let denom = alpha - 2.0 * beta + gamma;
                let para_delta = if denom.abs() > 1e-8 {
                    (0.5 * (alpha - gamma) / denom).clamp(-0.5, 0.5)
                } else {
                    0.0
                };

                let delta = if pv_delta.abs() <= 0.65 {
                    pv_delta
                } else {
                    para_delta
                };
                let freq = ((k as f32 + delta) * bin_hz).clamp(65.0, 5_200.0);

                // At medium-to-high time grouping, keep extending cooldown on steady sustained notes
                // so a multi-second held note doesn't retrigger when the initial timer expires!
                if tg > 0.45 && !is_onset {
                    let midi_bin = hz_to_midi_f32(freq).round().clamp(0.0, 127.0) as usize;
                    if self.note_cooldown_hops[midi_bin] > 0 && self.note_cooldown_hops[midi_bin] < 10
                    {
                        self.note_cooldown_hops[midi_bin] = 10;
                    }
                }

                let score = flux * 1.45 + m * sustain_weight;
                if score > score_thresh {
                    if raw_count < MAX_RAW_PEAKS {
                        raw_peaks[raw_count] = (freq, m, is_onset);
                        raw_count += 1;
                    } else if let Some((min_i, _)) = raw_peaks
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
                    {
                        if m > raw_peaks[min_i].1 {
                            raw_peaks[min_i] = (freq, m, is_onset);
                        }
                    }
                }
            }
        }

        if raw_count == 0 || self.global_cooldown_hops > 0 {
            return;
        }

        // Sort strongest peaks first
        raw_peaks[..raw_count].sort_by(|a, b| b.1.total_cmp(&a.1));

        // === Frequency-Domain Grouping: merge nearby spectral peaks & fold integer harmonics ===
        let min_semitone_gap = 0.6 + fg * fg * 11.4; // 0.6 st -> 12.0 st (full octave)
        let max_peaks_per_frame = if fg > 0.78 {
            1
        } else if fg > 0.50 {
            2
        } else if fg > 0.22 {
            3
        } else {
            4
        };
        let fold_harmonics = fg > 0.25;
        let harmonic_tol = 0.045 + fg * 0.035;

        let mut grouped: [(f32, f32); 4] = [(0.0, 0.0); 4];
        let mut grouped_count = 0usize;

        for &(freq, mag, _) in &raw_peaks[..raw_count] {
            let midi_f = hz_to_midi_f32(freq);
            let mut merged = false;

            for g in &mut grouped[..grouped_count] {
                let g_midi = hz_to_midi_f32(g.0);
                // 1. Pitch-proximity cluster merge (folds vocal vibrato / tight clusters into 1 bell)
                if (midi_f - g_midi).abs() < min_semitone_gap {
                    g.1 = g.1.max(mag);
                    merged = true;
                    break;
                }
                // 2. Integer harmonic folding (folds 2x..5x vocal/instrument overtones into fundamental!)
                if fold_harmonics {
                    let (lo, hi) = if freq < g.0 {
                        (freq, g.0)
                    } else {
                        (g.0, freq)
                    };
                    let ratio = hi / lo.max(1.0);
                    let nearest = ratio.round();
                    if (2.0..=5.0).contains(&nearest) && (ratio - nearest).abs() < harmonic_tol {
                        // Prefer the lower fundamental pitch if it has real energy (>= 35% of overtone)
                        if freq < g.0 && mag >= g.1 * 0.35 {
                            g.0 = freq;
                        }
                        g.1 = g.1.max(mag);
                        merged = true;
                        break;
                    }
                }
            }

            if !merged && grouped_count < max_peaks_per_frame {
                grouped[grouped_count] = (freq, mag);
                grouped_count += 1;
            }
        }

        // === Time-Domain Grouping: per-pitch + vibrato-neighborhood cooldown & onset spacing ===
        let cooldown_s = 0.06 + tg * tg * 1.44; // 60 ms -> 1.50 s
        let cooldown_hops =
            (cooldown_s * self.sample_rate / STFT_HOP as f32).round().clamp(4.0, 400.0) as u16;
        let nb_semi = (fg * 3.0).round() as usize;

        let mut triggered_any = false;
        let ref_mag = self.spectral_peak_ref.max(0.015);
        for &(freq, mag) in &grouped[..grouped_count] {
            let midi_bin = hz_to_midi_f32(freq).round().clamp(0.0, 127.0) as usize;
            let lo = midi_bin.saturating_sub(nb_semi);
            let hi = (midi_bin + nb_semi).min(127);
            let blocked = (lo..=hi).any(|b| self.note_cooldown_hops[b] > 0);
            if !blocked {
                // Preserve true relative spectral amplitudes (loud fundamentals strong, softer formants proportional!)
                let rel = (mag / ref_mag).clamp(0.0, 1.35);
                let vel = (rel.powf(0.85) * (0.62 + sens * 0.36)).clamp(0.06, 1.0);
                self.trigger_bell(freq, vel, cfg);
                for b in lo..=hi {
                    self.note_cooldown_hops[b] = self.note_cooldown_hops[b].max(cooldown_hops);
                }
                triggered_any = true;
            }
        }

        if triggered_any && tg > 0.25 {
            let global_s = (tg - 0.25) * (tg - 0.25) * 0.25; // up to ~140 ms at 100%
            let global_hops =
                (global_s * self.sample_rate / STFT_HOP as f32).round().clamp(0.0, 60.0) as u16;
            self.global_cooldown_hops = global_hops;
        }
    }
}

#[inline]
fn wrap_pi(mut angle: f32) -> f32 {
    while angle > PI {
        angle -= TAU;
    }
    while angle < -PI {
        angle += TAU;
    }
    angle
}

fn hz_to_midi_f32(hz: f32) -> f32 {
    69.0 + 12.0 * (hz.max(20.0) / 440.0).log2()
}

fn quantize_hz_to_semitone(hz: f32) -> f32 {
    let midi = hz_to_midi_f32(hz).round().clamp(24.0, 114.0);
    440.0 * 2.0f32.powf((midi - 69.0) / 12.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsp_core::{analyze_spectrum, sine_wave, WindowType};

    #[test]
    fn bellify_isolates_incoming_chord_frequencies_into_composite_bells() {
        let sr = 48_000.0;
        let mut engine = BellifyEngine::new(sr);
        let cfg = BellConfig {
            mix: 1.0, // 100% bell replacement (zero dry signal!)
            sensitivity: 0.7,
            decay_s: 1.5,
            ..BellConfig::default()
        };

        // Feed a 2-note input signal (A4 = 440 Hz + E5 = 659.25 Hz) for 2048 samples, then silence
        let s1 = sine_wave(2048, 440.0, sr, 0.4);
        let s2 = sine_wave(2048, 659.25, sr, 0.4);
        let mut input: Vec<f32> = s1.iter().zip(s2.iter()).map(|(a, b)| a + b).collect();
        input.extend(vec![0.0f32; 4096]); // silence tail to confirm bells keep ringing!

        let mut output = vec![0.0f32; input.len()];
        engine.process_block(&input, &mut output, &cfg);

        assert!(
            engine.ring_count_total() >= 2,
            "expected at least 2 composite bell triggers from 2-tone input, got {}",
            engine.ring_count_total()
        );

        // Even during the silence tail (samples 3072..5120), the composite bells must still ring!
        let tail_peak = output[3072..5120]
            .iter()
            .fold(0.0f32, |acc, s| acc.max(s.abs()));
        assert!(
            tail_peak > 0.02,
            "expected ringing bell tail after input stopped, got peak {tail_peak}"
        );

        // Check that output spectrum contains bell energy at the triggered fundamentals or HolidayChurch partials
        let spec = analyze_spectrum(&output[2560..4608], sr, WindowType::Hann);
        let peak = spec.dominant_peak().expect("expected spectral bell peak");
        assert!(
            (peak.freq_hz - 440.0).abs() < 60.0
                || (peak.freq_hz - 520.5).abs() < 40.0
                || (peak.freq_hz - 659.25).abs() < 60.0
                || (peak.freq_hz - 880.0).abs() < 80.0,
            "unexpected dominant bell frequency: {} Hz",
            peak.freq_hz
        );
    }

    #[test]
    fn manual_bell_click_increases_snow_activity_and_rings_cleanly() {
        let mut engine = BellifyEngine::new(48_000.0);
        let cfg = BellConfig::default();

        engine.trigger_ui_bell_click(&cfg);
        assert!(engine.active_voice_count() >= 2);
        assert!(engine.activity_level() > 0.2);

        let input = vec![0.0f32; 1024];
        let mut out = vec![0.0f32; 1024];
        engine.process_block(&input, &mut out, &cfg);
        assert!(out.iter().all(|s| s.is_finite()));
        assert!(out.iter().any(|s| s.abs() > 0.05));
    }

    #[test]
    fn quiet_daw_synth_input_triggers_loud_composite_bells() {
        let sr = 44_100.0;
        let mut engine = BellifyEngine::new(sr);
        let cfg = BellConfig {
            mix: 1.0,
            sensitivity: 0.72,
            ..BellConfig::default()
        };

        // -26 dBFS (0.05 peak) quiet synth note — typical DAW headroom from OrbitArp!
        let input = sine_wave(4096, 329.63, sr, 0.05);
        let mut out = vec![0.0f32; input.len()];
        engine.process_block(&input, &mut out, &cfg);

        assert!(engine.ring_count_total() >= 1, "quiet -26 dBFS input must trigger bells");
        let peak = out.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        assert!(peak > 0.15, "expected clearly audible bell output (>0.15), got {peak}");
        assert!(engine.input_level() > 0.05);
    }

    #[test]
    fn freq_grouping_merges_vocal_harmonics_into_fewer_bells() {
        let sr = 48_000.0;
        // Rich harmonic voice-like tone: 220 Hz fundamental + 440 Hz (2x) + 660 Hz (3x)
        let f1 = sine_wave(4096, 220.0, sr, 0.35);
        let f2 = sine_wave(4096, 440.0, sr, 0.25);
        let f3 = sine_wave(4096, 660.0, sr, 0.20);
        let input: Vec<f32> = (0..4096).map(|i| f1[i] + f2[i] + f3[i]).collect();

        let mut eng_fine = BellifyEngine::new(sr);
        let mut out_fine = vec![0.0f32; input.len()];
        eng_fine.process_block(
            &input,
            &mut out_fine,
            &BellConfig {
                sensitivity: 0.72,
                freq_grouping: 0.0,
                time_grouping: 0.85,
                ..BellConfig::default()
            },
        );

        let mut eng_grouped = BellifyEngine::new(sr);
        let mut out_grouped = vec![0.0f32; input.len()];
        eng_grouped.process_block(
            &input,
            &mut out_grouped,
            &BellConfig {
                sensitivity: 0.72,
                freq_grouping: 0.90,
                time_grouping: 0.85,
                ..BellConfig::default()
            },
        );

        assert!(
            eng_fine.ring_count_total() >= 3,
            "expected fine freq grouping to separate 3 harmonics, got {}",
            eng_fine.ring_count_total()
        );
        assert!(
            eng_grouped.ring_count_total() < eng_fine.ring_count_total(),
            "expected high freq grouping ({}) to produce fewer bells than fine ({})",
            eng_grouped.ring_count_total(),
            eng_fine.ring_count_total()
        );
    }

    #[test]
    fn time_grouping_prevents_retriggering_on_long_sustained_notes() {
        let sr = 48_000.0;
        // 1.5-second continuous sustained tone
        let input = sine_wave(72_000, 440.0, sr, 0.35);

        let mut eng_rapid = BellifyEngine::new(sr);
        let mut out_rapid = vec![0.0f32; input.len()];
        eng_rapid.process_block(
            &input,
            &mut out_rapid,
            &BellConfig {
                sensitivity: 0.72,
                freq_grouping: 0.5,
                time_grouping: 0.0,
                ..BellConfig::default()
            },
        );

        let mut eng_held = BellifyEngine::new(sr);
        let mut out_held = vec![0.0f32; input.len()];
        eng_held.process_block(
            &input,
            &mut out_held,
            &BellConfig {
                sensitivity: 0.72,
                freq_grouping: 0.5,
                time_grouping: 0.90,
                ..BellConfig::default()
            },
        );

        assert!(
            eng_rapid.ring_count_total() >= 8,
            "expected low time grouping to shimmer repeatedly, got {}",
            eng_rapid.ring_count_total()
        );
        assert!(
            eng_held.ring_count_total() <= 2,
            "expected high time grouping to hold long note without retriggering, got {}",
            eng_held.ring_count_total()
        );
    }

    #[test]
    fn phase_vocoder_locks_low_vocal_pitch_within_two_hz() {
        let sr = 44_100.0;
        let target_hz = 146.832; // D3 — low male vocal fundamental right between FFT bins!
        let input = sine_wave(8192, target_hz, sr, 0.35);
        let mut engine = BellifyEngine::new(sr);
        let mut out = vec![0.0f32; input.len()];
        engine.process_block(
            &input,
            &mut out,
            &BellConfig {
                sensitivity: 0.72,
                quantize_pitch: false,
                freq_grouping: 0.7,
                time_grouping: 0.0, // allow phase-vocoder refinement on subsequent hops
                character: BellCharacter::PureBell,
                ..BellConfig::default()
            },
        );
        let err = (engine.last_bell_hz() - target_hz).abs();
        assert!(
            err < 2.0,
            "expected phase-vocoder lock within 2 Hz of {target_hz} Hz, got {} Hz (err {err:.3} Hz)",
            engine.last_bell_hz()
        );
    }
}
