use dsp_core::{DcBlocker, DelayLine, FastRng, FilterMode, Smoother, SvfFilter};

pub const NUM_MODES: usize = 6;

const MODE_CENTER_HZ: [f32; NUM_MODES] = [110.0, 220.0, 440.0, 880.0, 1_760.0, 3_520.0];

#[derive(Debug, Clone, Copy)]
pub struct WoolConfig {
    /// High-pass cutoff frequency (`20.0 .. 4000.0 Hz`, default `20.0 Hz` wide open).
    pub high_pass_hz: f32,
    /// Thickness of the fuzzy wool filter (`0.0` = light thread, `1.0` = ultra-thick plush wool fuzz).
    pub thickness: f32,
    /// Physical length of the wool string & dry/wet mix (`0.0` = short / dry, `1.0` = full span / 100% wet).
    pub length: f32,
}

impl Default for WoolConfig {
    fn default() -> Self {
        Self {
            high_pass_hz: 20.0,
            thickness: 0.48,
            length: 0.72,
        }
    }
}

/// Real-time telemetry snapshot pushed wait-free to the standing-wave wool graphic.
#[derive(Debug, Clone, Copy, Default)]
pub struct WoolTelemetry {
    pub mode_amps: [f32; NUM_MODES],
    pub input_rms: f32,
    pub output_rms: f32,
    pub fuzz_level: f32,
}

struct WoolChannel {
    /// Sculptable high-pass pre-filter (`20 Hz` wide open -> `4 kHz`)
    hp: SvfFilter,
    /// Primary warm resonant wool low-pass filter
    lp1: SvfFilter,
    /// Secondary velvet steepening & air-taming low-pass
    lp2: SvfFilter,
    /// Warm low-mid wool chest/body resonant peak
    body_bp: SvfFilter,
    /// Standing-wave sympathetic wool string delay line
    string_delay: DelayLine,
    /// Damping low-pass inside the wool string feedback loop
    string_damp: SvfFilter,
    /// DC blocker after asymmetric fuzz saturation
    dc: DcBlocker,
    /// Pink-ish micro-fuzz 1-pole state (input-gated so idle noise floor is strictly zero!)
    fuzz_lp: f32,
}

impl WoolChannel {
    fn new(sr: f32) -> Self {
        Self {
            hp: SvfFilter::new(sr, FilterMode::HighPass, 20.0, 0.707),
            lp1: SvfFilter::new(sr, FilterMode::LowPass, 4_000.0, 0.9),
            lp2: SvfFilter::new(sr, FilterMode::LowPass, 8_000.0, 0.707),
            body_bp: SvfFilter::new(sr, FilterMode::BandPass, 260.0, 1.1),
            string_delay: DelayLine::from_ms(sr, 40.0),
            string_damp: SvfFilter::new(sr, FilterMode::LowPass, 2_200.0, 0.707),
            dc: DcBlocker::new(sr, 18.0),
            fuzz_lp: 0.0,
        }
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.hp.set_sample_rate(sr);
        self.lp1.set_sample_rate(sr);
        self.lp2.set_sample_rate(sr);
        self.body_bp.set_sample_rate(sr);
        self.string_delay = DelayLine::from_ms(sr, 40.0);
        self.string_damp.set_sample_rate(sr);
        self.dc = DcBlocker::new(sr, 18.0);
        self.fuzz_lp = 0.0;
    }

    fn reset(&mut self) {
        self.hp.reset();
        self.lp1.reset();
        self.lp2.reset();
        self.body_bp.reset();
        self.string_delay.reset();
        self.string_damp.reset();
        self.dc.reset();
        self.fuzz_lp = 0.0;
    }
}

/// Real-time stereo fuzzy wool synth filter + sympathetic standing-wave string resonator.
///
/// Zero heap allocations during `process_block`.
pub struct WoolEngine {
    sample_rate: f32,
    ch_l: WoolChannel,
    ch_r: WoolChannel,
    hp_smooth: Smoother,
    thick_smooth: Smoother,
    len_smooth: Smoother,
    env_follow: f32,
    rng: FastRng,

    // Interactive string pluck exciter (triggered when clicking/strumming the wool string!)
    pluck_remaining: usize,
    pluck_pos: f32,
    pluck_vel: f32,

    // 6-band standing-wave harmonic analyzer for the visual wool string
    mode_filters: [SvfFilter; NUM_MODES],
    mode_envs: [f32; NUM_MODES],
    telemetry: WoolTelemetry,
}

impl WoolEngine {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate.max(8_000.0);
        let mode_filters = std::array::from_fn(|i| {
            SvfFilter::new(sr, FilterMode::BandPass, MODE_CENTER_HZ[i], 2.2)
        });
        Self {
            sample_rate: sr,
            ch_l: WoolChannel::new(sr),
            ch_r: WoolChannel::new(sr),
            hp_smooth: Smoother::new(20.0, sr, 18.0),
            thick_smooth: Smoother::new(0.48, sr, 18.0),
            len_smooth: Smoother::new(0.72, sr, 18.0),
            env_follow: 0.0,
            rng: FastRng::new(0x574F_4F4C_5354_5247),
            pluck_remaining: 0,
            pluck_pos: 0.5,
            pluck_vel: 0.0,
            mode_filters,
            mode_envs: [0.0; NUM_MODES],
            telemetry: WoolTelemetry::default(),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let sr = sample_rate.max(8_000.0);
        self.sample_rate = sr;
        self.ch_l.set_sample_rate(sr);
        self.ch_r.set_sample_rate(sr);
        self.hp_smooth.set_time_ms(sr, 18.0);
        self.thick_smooth.set_time_ms(sr, 18.0);
        self.len_smooth.set_time_ms(sr, 18.0);
        for (i, f) in self.mode_filters.iter_mut().enumerate() {
            f.set_sample_rate(sr);
            f.set_params(FilterMode::BandPass, MODE_CENTER_HZ[i], 2.2, 0.0);
        }
    }

    pub fn reset(&mut self) {
        self.ch_l.reset();
        self.ch_r.reset();
        self.env_follow = 0.0;
        self.pluck_remaining = 0;
        self.pluck_vel = 0.0;
        for f in &mut self.mode_filters {
            f.reset();
        }
        self.mode_envs.fill(0.0);
        self.telemetry = WoolTelemetry::default();
    }

    /// Plucks the wool string at normalized position `pos` (`0.1..0.9`) with strength `velocity` (`0.2..1.0`).
    pub fn pluck_string(&mut self, pos: f32, velocity: f32) {
        self.pluck_pos = pos.clamp(0.1, 0.9);
        self.pluck_vel = velocity.clamp(0.15, 1.0);
        // Short warm wool-pluck burst (~4 ms) injected directly into the sympathetic string resonator
        self.pluck_remaining = ((0.0045 * self.sample_rate).round() as usize).clamp(32, 512);
    }

    pub fn telemetry(&self) -> WoolTelemetry {
        self.telemetry
    }

    /// Processes stereo buffers in-place with zero heap allocations.
    pub fn process_block(
        &mut self,
        in_l: &[f32],
        in_r: &[f32],
        out_l: &mut [f32],
        out_r: &mut [f32],
        cfg: &WoolConfig,
    ) {
        let n = in_l.len().min(in_r.len()).min(out_l.len()).min(out_r.len());
        if n == 0 {
            return;
        }

        let target_hp = cfg.high_pass_hz.clamp(20.0, 4_000.0);
        let target_thick = cfg.thickness.clamp(0.0, 1.0);
        let target_len = cfg.length.clamp(0.0, 1.0);
        self.hp_smooth.set_target(target_hp);
        self.thick_smooth.set_target(target_thick);
        self.len_smooth.set_target(target_len);
        let dt_block = n as f32 / self.sample_rate;

        let env_att = (-1.0 / (0.008 * self.sample_rate)).exp();
        let env_rel = (-1.0 / (0.14 * self.sample_rate)).exp();
        let mode_att = (-1.0 / (0.012 * self.sample_rate)).exp();
        let mode_rel = (-1.0 / (0.22 * self.sample_rate)).exp();

        let mut in_sq = 0.0f32;
        let mut out_sq = 0.0f32;
        let mut fuzz_acc = 0.0f32;

        for i in 0..n {
            let hp_hz = self.hp_smooth.next();
            let thick = self.thick_smooth.next();
            let len = self.len_smooth.next();

            let dry_l = in_l[i];
            let dry_r = in_r[i];
            let mono_dry = 0.5 * (dry_l + dry_r);
            in_sq += mono_dry * mono_dry;

            // Smooth input envelope (gates wool micro-fuzz & opens filter slightly on loud transients)
            let abs_in = mono_dry.abs();
            let c_env = if abs_in > self.env_follow {
                env_att
            } else {
                env_rel
            };
            self.env_follow = abs_in + (self.env_follow - abs_in) * c_env;

            // Optional interactive mouse pluck burst
            let mut pluck_exc = 0.0f32;
            if self.pluck_remaining > 0 {
                self.pluck_remaining -= 1;
                let noise = self.rng.next_bipolar();
                // Skewed wool-felt pluck transient
                let win = (self.pluck_remaining as f32 / 180.0).clamp(0.0, 1.0);
                pluck_exc = noise * self.pluck_vel * (0.25 + 0.55 * win);
            }

            // === Filter & Fuzz Parameters driven by Thickness + String Length ===
            // Cutoff sweeps from open silky ~13.5 kHz down to thick plush wool ~680 Hz
            let base_cut = 13_500.0 * (680.0_f32 / 13_500.0).powf(thick.powf(0.82));
            // Subtle dynamic breathing so attacks stay tactile and musical through thick wool
            let env_lift = 1.0 + self.env_follow.min(0.6) * (0.35 + thick * 0.65);
            let cutoff_l = (base_cut * env_lift).clamp(180.0, self.sample_rate * 0.42);
            let cutoff_r = (cutoff_l * (1.0 + thick * 0.045)).clamp(180.0, self.sample_rate * 0.42);

            let q1 = 0.72 + thick * 2.15;
            let lp2_cut = (cutoff_l * (2.1 - thick * 0.55)).clamp(350.0, self.sample_rate * 0.44);
            let body_hz = 310.0 - len * 135.0; // Longer string = deeper wool body (310 Hz -> 175 Hz)

            // Sympathetic standing-wave string fundamental: short (230 Hz) -> long (78 Hz)
            let string_hz = 230.0 * (78.0_f32 / 230.0).powf(len);
            let delay_l = (self.sample_rate / string_hz).clamp(32.0, self.sample_rate * 0.036);
            // Slight stereo strand offset grows with Thickness for plush stereo width
            let delay_r = (delay_l * (1.0 + 0.011 * thick)).clamp(32.0, self.sample_rate * 0.036);
            let string_fb = 0.32 + thick * 0.44 + len * 0.14; // up to 0.90 lush wool sustain
            let string_damp_hz = (3_400.0 - thick * 2_250.0).clamp(550.0, 4_200.0);

            // Process Left & Right wool filter channels
            let fuzz_noise_l = self.rng.next_bipolar();
            let fuzz_noise_r = self.rng.next_bipolar();

            let wet_l = process_wool_channel(
                &mut self.ch_l,
                dry_l,
                pluck_exc,
                hp_hz,
                thick,
                cutoff_l,
                lp2_cut,
                q1,
                body_hz,
                delay_l,
                string_fb,
                string_damp_hz,
                self.env_follow,
                fuzz_noise_l,
            );
            let wet_r = process_wool_channel(
                &mut self.ch_r,
                dry_r,
                pluck_exc * (0.75 + 0.25 * self.pluck_pos),
                hp_hz,
                thick,
                cutoff_r,
                lp2_cut,
                q1,
                body_hz,
                delay_r,
                string_fb,
                string_damp_hz,
                self.env_follow,
                fuzz_noise_r,
            );

            // Length slider directly controls Dry/Wet mix (`0.0` = dry, `1.0` = 100% fuzzy wool filter!)
            // Pluck excitations are always audible even at shorter lengths so strumming the string feels alive.
            let mix = len;
            let y_l = (dry_l * (1.0 - mix) + wet_l * mix).tanh();
            let y_r = (dry_r * (1.0 - mix) + wet_r * mix).tanh();

            out_l[i] = y_l;
            out_r[i] = y_r;

            let mono_out = 0.5 * (y_l + y_r);
            out_sq += mono_out * mono_out;
            fuzz_acc += (mono_out - mono_dry).abs();

            // Feed 6 standing-wave mode analyzers from the live wool signal
            let analyze_sig = mono_out * 0.7 + mono_dry * 0.3;
            for m in 0..NUM_MODES {
                let band = self.mode_filters[m].process_sample(analyze_sig).abs();
                let c = if band > self.mode_envs[m] {
                    mode_att
                } else {
                    mode_rel
                };
                self.mode_envs[m] = band + (self.mode_envs[m] - band) * c;
            }
        }

        // Update smooth visual telemetry for the 60fps standing-wave wool graphic
        let in_rms = (in_sq / n as f32).sqrt();
        let out_rms = (out_sq / n as f32).sqrt();
        let rel = (-dt_block / 0.12).exp();

        let in_vis = (in_rms * 4.2).clamp(0.0, 1.0);
        let out_vis = (out_rms * 4.2).clamp(0.0, 1.0);
        self.telemetry.input_rms = if in_vis > self.telemetry.input_rms {
            self.telemetry.input_rms * 0.35 + in_vis * 0.65
        } else {
            in_vis + (self.telemetry.input_rms - in_vis) * rel
        };
        self.telemetry.output_rms = if out_vis > self.telemetry.output_rms {
            self.telemetry.output_rms * 0.35 + out_vis * 0.65
        } else {
            out_vis + (self.telemetry.output_rms - out_vis) * rel
        };
        self.telemetry.fuzz_level = ((fuzz_acc / n as f32) * 3.5).clamp(0.0, 1.0);

        for m in 0..NUM_MODES {
            // Gently boost upper standing-wave modes slightly so harmonics dance visibly too
            let mode_gain = 4.2 + m as f32 * 0.85;
            self.telemetry.mode_amps[m] = (self.mode_envs[m] * mode_gain).clamp(0.0, 1.0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn process_wool_channel(
    ch: &mut WoolChannel,
    dry: f32,
    pluck_exc: f32,
    hp_hz: f32,
    thick: f32,
    cutoff: f32,
    lp2_cut: f32,
    q1: f32,
    body_hz: f32,
    delay_samples: f32,
    string_fb: f32,
    string_damp_hz: f32,
    env: f32,
    raw_noise: f32,
) -> f32 {
    // 0. Optional warm high-pass filter (transparent when at 20 Hz, smoothly sculpts lows as raised)
    let shaped_in = if hp_hz > 22.0 {
        ch.hp
            .set_params(FilterMode::HighPass, hp_hz, 0.72 + thick * 0.55, 0.0);
        ch.hp.process_sample(dry)
    } else {
        dry
    };

    // 1. Input-gated velvet pink-fuzz micro-texture (zero noise when input is silent!)
    ch.fuzz_lp = ch.fuzz_lp * 0.82 + raw_noise * 0.18;
    let wool_grain = ch.fuzz_lp * env.min(0.8) * (thick * thick) * 0.14;

    // 2. Warm asymmetric analog wool fuzz saturation
    let drive = 1.0 + thick * 4.2;
    let bias = 0.14 * thick;
    let driven = (shaped_in + wool_grain) * drive;
    let saturated = (driven + bias).tanh() - bias.tanh();
    // Level-compensate drive so wet stays perceptually balanced with dry
    let makeup = 1.0 / (1.0 + thick * 0.58);
    let fuzzed = ch.dc.process_sample(saturated) * makeup;

    // 3. Dual-stage resonant warm wool filter + low-mid fleece body
    ch.lp1.set_params(FilterMode::LowPass, cutoff, q1, 0.0);
    ch.lp2.set_params(FilterMode::LowPass, lp2_cut, 0.707, 0.0);
    ch.body_bp.set_params(FilterMode::BandPass, body_hz, 1.15, 0.0);

    let filt1 = ch.lp1.process_sample(fuzzed);
    let filt2 = ch.lp2.process_sample(filt1);
    let body = ch.body_bp.process_sample(fuzzed) * (0.18 + thick * 0.42);

    // 4. Sympathetic standing-wave wool string waveguide (also rings when plucked in UI!)
    let delayed = ch.string_delay.read_cubic(delay_samples);
    ch.string_damp
        .set_params(FilterMode::LowPass, string_damp_hz, 0.707, 0.0);
    let damped = ch.string_damp.process_sample(delayed);
    let string_in = (filt1 * 0.24 + pluck_exc + damped * string_fb.min(0.92)).clamp(-1.8, 1.8);
    ch.string_delay.write(string_in);

    let string_blend = 0.16 + thick * 0.26;
    let wet = (filt2 * (1.05 + thick * 0.22) + body + damped * string_blend) * 0.96;
    wet.clamp(-1.5, 1.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsp_core::{analyze_spectrum, sine_wave, WindowType};

    #[test]
    fn length_zero_passes_clean_dry_signal() {
        let sr = 48_000.0;
        let mut engine = WoolEngine::new(sr);
        let input = sine_wave(4096, 440.0, sr, 0.35);
        let mut out_l = vec![0.0f32; input.len()];
        let mut out_r = vec![0.0f32; input.len()];

        // Warm up smoother to length = 0.0
        let cfg = WoolConfig {
            high_pass_hz: 20.0,
            thickness: 0.8,
            length: 0.0,
        };
        engine.process_block(&input, &input, &mut out_l, &mut out_r, &cfg);
        engine.process_block(&input, &input, &mut out_l, &mut out_r, &cfg);

        // Second block should closely track dry input (tanh(0.35) ~ 0.336)
        let max_err = input[2048..]
            .iter()
            .zip(out_l[2048..].iter())
            .fold(0.0f32, |acc, (&d, &y)| acc.max((d.tanh() - y).abs()));
        assert!(
            max_err < 0.015,
            "expected length=0 to pass clean dry audio, max_err={max_err}"
        );
    }

    #[test]
    fn thickness_adds_warm_harmonics_and_rolls_off_harsh_highs() {
        let sr = 48_000.0;
        // 220 Hz fundamental + 5500 Hz bright overtone
        let lo = sine_wave(8192, 220.0, sr, 0.35);
        let hi = sine_wave(8192, 5_500.0, sr, 0.30);
        let input: Vec<f32> = lo.iter().zip(hi.iter()).map(|(a, b)| a + b).collect();

        let mut eng_thin = WoolEngine::new(sr);
        let mut out_thin_l = vec![0.0f32; input.len()];
        let mut out_thin_r = vec![0.0f32; input.len()];
        eng_thin.process_block(
            &input,
            &input,
            &mut out_thin_l,
            &mut out_thin_r,
            &WoolConfig {
                high_pass_hz: 20.0,
                thickness: 0.05,
                length: 1.0,
            },
        );

        let mut eng_thick = WoolEngine::new(sr);
        let mut out_thick_l = vec![0.0f32; input.len()];
        let mut out_thick_r = vec![0.0f32; input.len()];
        eng_thick.process_block(
            &input,
            &input,
            &mut out_thick_l,
            &mut out_thick_r,
            &WoolConfig {
                high_pass_hz: 20.0,
                thickness: 0.92,
                length: 1.0,
            },
        );

        let spec_thin = analyze_spectrum(&out_thin_l[4096..6144], sr, WindowType::Hann);
        let spec_thick = analyze_spectrum(&out_thick_l[4096..6144], sr, WindowType::Hann);

        let energy_near = |spec: &dsp_core::SpectrumSnapshot, hz: f32| -> f32 {
            spec.bins
                .iter()
                .filter(|b| (b.freq_hz - hz).abs() < 80.0)
                .fold(0.0f32, |a, b| a.max(b.magnitude))
        };

        let hi_thin = energy_near(&spec_thin, 5_500.0);
        let hi_thick = energy_near(&spec_thick, 5_500.0);
        assert!(
            hi_thick < hi_thin * 0.35,
            "expected high thickness to tame harsh 5.5 kHz highs: thin={hi_thin}, thick={hi_thick}"
        );

        // Warm 2nd/3rd harmonics of 220 Hz (440 / 660 Hz) should grow with fuzzy wool thickness!
        let harm_thin = energy_near(&spec_thin, 440.0) + energy_near(&spec_thin, 660.0);
        let harm_thick = energy_near(&spec_thick, 440.0) + energy_near(&spec_thick, 660.0);
        assert!(
            harm_thick > harm_thin * 2.0,
            "expected thick wool fuzz to add warm harmonics: thin={harm_thin}, thick={harm_thick}"
        );

        // Standing-wave telemetry should report lively mode amplitudes
        let tel = eng_thick.telemetry();
        assert!(tel.output_rms > 0.1);
        assert!(tel.mode_amps[1] > 0.05 || tel.mode_amps[2] > 0.05);
    }

    #[test]
    fn silence_stays_strictly_silent_with_zero_noise_floor() {
        let sr = 48_000.0;
        let mut engine = WoolEngine::new(sr);
        let silence = vec![0.0f32; 4096];
        let mut out_l = vec![0.0f32; 4096];
        let mut out_r = vec![0.0f32; 4096];
        engine.process_block(
            &silence,
            &silence,
            &mut out_l,
            &mut out_r,
            &WoolConfig {
                high_pass_hz: 20.0,
                thickness: 1.0,
                length: 1.0,
            },
        );
        let peak = out_l.iter().fold(0.0f32, |a, &s| a.max(s.abs()));
        assert!(peak < 1e-6, "idle silence must have zero noise hiss, got {peak}");
    }

    #[test]
    fn plucking_wool_string_produces_audible_standing_wave_ring() {
        let sr = 44_100.0;
        let mut engine = WoolEngine::new(sr);
        engine.pluck_string(0.42, 0.9);
        let silence = vec![0.0f32; 4096];
        let mut out_l = vec![0.0f32; 4096];
        let mut out_r = vec![0.0f32; 4096];
        engine.process_block(
            &silence,
            &silence,
            &mut out_l,
            &mut out_r,
            &WoolConfig {
                high_pass_hz: 20.0,
                thickness: 0.6,
                length: 0.85,
            },
        );
        let peak = out_l.iter().fold(0.0f32, |a, &s| a.max(s.abs()));
        assert!(peak > 0.04, "expected audible wool string pluck, got {peak}");
    }
}
