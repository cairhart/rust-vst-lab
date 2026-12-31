use std::f32::consts::TAU;

use dsp_core::{DcBlocker, DelayLine, FilterMode, SvfFilter};

pub const NUM_ECHO_GHOSTS: usize = 4;
const FDN_CHANNELS: usize = 8;

/// Prime-ish delay line lengths (ms) for an 8-channel lush Hadamard FDN with zero metallic ringing.
const FDN_BASE_MS: [f32; FDN_CHANNELS] = [29.3, 37.1, 43.7, 53.3, 61.9, 71.1, 83.7, 97.3];
/// Irrational slow LFO rates (Hz) for subtle chorus-free tail modulation.
const FDN_LFO_HZ: [f32; FDN_CHANNELS] = [0.31, 0.43, 0.53, 0.61, 0.37, 0.47, 0.59, 0.71];

#[derive(Clone, Copy, Debug)]
pub struct ElephantConfig {
    /// Echo delay time in milliseconds (`40.0 ..= 1200.0`).
    pub echo_time_ms: f32,
    /// Echo regeneration / feedback (`0.0 ..= 0.90`).
    pub echo_feedback: f32,
    /// Echo wet mix (`0.0 ..= 1.0`).
    pub echo_mix: f32,
    /// Reverb space & decay (`0.0 ..= 1.0`: tight neon room -> vast shimmering hall).
    pub reverb_space: f32,
    /// Reverb wet mix (`0.0 ..= 1.0`).
    pub reverb_mix: f32,
}

impl Default for ElephantConfig {
    fn default() -> Self {
        Self {
            echo_time_ms: 320.0,
            echo_feedback: 0.48,
            echo_mix: 0.42,
            reverb_space: 0.62,
            reverb_mix: 0.45,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ElephantTelemetry {
    pub input_rms: f32,
    pub echo_rms: f32,
    pub reverb_rms: f32,
    pub output_rms: f32,
    /// Live envelope energy sampled at 4 echo ghost horizons inside the stereo delay lines.
    pub echo_ghosts: [f32; NUM_ECHO_GHOSTS],
    /// Smooth overall echo+reverb bloom factor driving the neon atmospheric glow.
    pub bloom_energy: f32,
}

/// Simple Schroeder all-pass diffuser for silky transient smearing into the FDN reverb.
struct AllPassDiffuser {
    delay: DelayLine,
    delay_samples: f32,
    gain: f32,
}

impl AllPassDiffuser {
    fn new(sr: f32, ms: f32, gain: f32) -> Self {
        Self {
            delay: DelayLine::from_ms(sr, (ms + 5.0).max(10.0)),
            delay_samples: (ms * 0.001 * sr).max(2.0),
            gain,
        }
    }

    fn reset(&mut self) {
        self.delay.reset();
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let d = self.delay.read_linear(self.delay_samples);
        let v = x - self.gain * d;
        self.delay.write(v);
        let y = d + self.gain * v;
        if y.abs() < 1e-24 { 0.0 } else { y }
    }
}

/// Real-time stereo ping-pong analog-damped Echo + 8-channel modulated Hadamard FDN Reverb.
/// Zero heap allocations in `process_block`; strictly zero noise floor on silence.
pub struct ElephantEngine {
    sr: f32,
    // Stereo echo delay lines (1.5s capacity each)
    echo_l: DelayLine,
    echo_r: DelayLine,
    echo_hp_l: SvfFilter,
    echo_hp_r: SvfFilter,
    echo_lp_l: SvfFilter,
    echo_lp_r: SvfFilter,
    smooth_echo_ms: f32,

    // Pre-delay + stereo input all-pass diffusers
    predelay_l: DelayLine,
    predelay_r: DelayLine,
    diff_l1: AllPassDiffuser,
    diff_l2: AllPassDiffuser,
    diff_r1: AllPassDiffuser,
    diff_r2: AllPassDiffuser,

    // 8-channel Hadamard FDN Reverb
    fdn_delays: Vec<DelayLine>,
    fdn_lp_state: [f32; FDN_CHANNELS],
    fdn_lfo_phase: [f32; FDN_CHANNELS],
    dc_l: DcBlocker,
    dc_r: DcBlocker,

    // Interactive UI neon-chime ping audition voice
    ping_env: f32,
    ping_phase1: f32,
    ping_phase2: f32,
    ping_freq: f32,

    // Telemetry envelopes
    smooth_ghosts: [f32; NUM_ECHO_GHOSTS],
    smooth_bloom: f32,
    telemetry: ElephantTelemetry,
}

impl ElephantEngine {
    pub fn new(sr: f32) -> Self {
        let sr = sr.max(8_000.0);
        let fdn_delays = FDN_BASE_MS
            .iter()
            .map(|&ms| DelayLine::from_ms(sr, ms * 1.65 + 16.0))
            .collect();

        Self {
            sr,
            echo_l: DelayLine::from_ms(sr, 1_500.0),
            echo_r: DelayLine::from_ms(sr, 1_500.0),
            echo_hp_l: SvfFilter::new(sr, FilterMode::HighPass, 115.0, 0.707),
            echo_hp_r: SvfFilter::new(sr, FilterMode::HighPass, 115.0, 0.707),
            echo_lp_l: SvfFilter::new(sr, FilterMode::LowPass, 3_800.0, 0.707),
            echo_lp_r: SvfFilter::new(sr, FilterMode::LowPass, 3_600.0, 0.707),
            smooth_echo_ms: 320.0,

            predelay_l: DelayLine::from_ms(sr, 80.0),
            predelay_r: DelayLine::from_ms(sr, 80.0),
            diff_l1: AllPassDiffuser::new(sr, 13.7, 0.56),
            diff_l2: AllPassDiffuser::new(sr, 19.3, 0.52),
            diff_r1: AllPassDiffuser::new(sr, 15.1, 0.56),
            diff_r2: AllPassDiffuser::new(sr, 21.7, 0.52),

            fdn_delays,
            fdn_lp_state: [0.0; FDN_CHANNELS],
            fdn_lfo_phase: [0.0, 0.9, 1.7, 2.6, 3.4, 4.2, 5.1, 5.8],
            dc_l: DcBlocker::new(sr, 20.0),
            dc_r: DcBlocker::new(sr, 20.0),

            ping_env: 0.0,
            ping_phase1: 0.0,
            ping_phase2: 0.0,
            ping_freq: 440.0,

            smooth_ghosts: [0.0; NUM_ECHO_GHOSTS],
            smooth_bloom: 0.0,
            telemetry: ElephantTelemetry::default(),
        }
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        if (self.sr - sr).abs() > 1.0 && sr >= 8_000.0 {
            *self = Self::new(sr);
        }
    }

    pub fn reset(&mut self) {
        self.echo_l.reset();
        self.echo_r.reset();
        self.echo_hp_l.reset();
        self.echo_hp_r.reset();
        self.echo_lp_l.reset();
        self.echo_lp_r.reset();
        self.predelay_l.reset();
        self.predelay_r.reset();
        self.diff_l1.reset();
        self.diff_l2.reset();
        self.diff_r1.reset();
        self.diff_r2.reset();
        for d in &mut self.fdn_delays {
            d.reset();
        }
        self.fdn_lp_state = [0.0; FDN_CHANNELS];
        self.dc_l.reset();
        self.dc_r.reset();
        self.ping_env = 0.0;
        self.smooth_ghosts = [0.0; NUM_ECHO_GHOSTS];
        self.smooth_bloom = 0.0;
        self.telemetry = ElephantTelemetry::default();
    }

    /// Trigger a musical neon-bell audition ping (e.g., clicking the elephant in the UI).
    pub fn trigger_ping(&mut self, norm_x: f32) {
        // Pentatonic scale (A4, C5, D5, E5, G5, A5) mapped cleanly across elephant click position
        const NOTES_HZ: [f32; 6] = [440.0, 523.25, 587.33, 659.25, 783.99, 880.0];
        let idx = ((norm_x.clamp(0.0, 0.999)) * NOTES_HZ.len() as f32) as usize;
        self.ping_freq = NOTES_HZ[idx.min(NOTES_HZ.len() - 1)];
        self.ping_env = 0.72;
        self.ping_phase1 = 0.0;
        self.ping_phase2 = 0.0;
    }

    pub fn telemetry(&self) -> ElephantTelemetry {
        self.telemetry
    }

    pub fn process_block(
        &mut self,
        in_l: &[f32],
        in_r: &[f32],
        out_l: &mut [f32],
        out_r: &mut [f32],
        cfg: &ElephantConfig,
    ) {
        let n = in_l.len().min(in_r.len()).min(out_l.len()).min(out_r.len());
        if n == 0 {
            return;
        }

        let target_ms = cfg.echo_time_ms.clamp(40.0, 1_200.0);
        let echo_fb = cfg.echo_feedback.clamp(0.0, 0.96);
        let echo_mix = cfg.echo_mix.clamp(0.0, 1.0);
        let space = cfg.reverb_space.clamp(0.0, 1.0);
        let rev_mix = cfg.reverb_mix.clamp(0.0, 1.0);

        // Crisp sparkling echo tone that warms gracefully only at very high dub feedback
        let echo_lp_hz = 6_800.0 - echo_fb * 3_200.0;
        self.echo_lp_l
            .set_params(FilterMode::LowPass, echo_lp_hz, 0.707, 0.0);
        self.echo_lp_r
            .set_params(FilterMode::LowPass, echo_lp_hz * 0.94, 0.707, 0.0);

        // FDN reverb parameters scaled dramatically across `space` (0..1):
        //   0% = tight punchy 0.30s tiled club room
        //  50% = rich lush 3.5s studio hall
        // 100% = massive cavernous 18.0s shimmering neon cathedral!
        let size_scale = 0.48 + space * 1.02; // 0.48x .. 1.50x
        let rt60_s = 0.30 + space * 2.4 + space * space * space * 15.5; // 0.30s .. 18.2s!
        let predelay_samps = ((4.0 + space * 44.0) * 0.001 * self.sr).max(1.0);
        // Keep high frequencies airy & luminous even in huge spaces (9.5 kHz -> 5.0 kHz)
        let damp_hz = 9_500.0 - space * 4_500.0;
        let damp_a = (-TAU * damp_hz / self.sr).exp().clamp(0.04, 0.85);

        let mut fdn_gains = [0.0f32; FDN_CHANNELS];
        let mut fdn_base_samps = [0.0f32; FDN_CHANNELS];
        for c in 0..FDN_CHANNELS {
            let d_s = FDN_BASE_MS[c] * 0.001 * size_scale;
            fdn_base_samps[c] = (d_s * self.sr).max(16.0);
            // Exact RT60 per-channel feedback gain: 10^(-3 * delay_sec / rt60), up to lush 0.992!
            fdn_gains[c] = 10.0_f32.powf(-3.0 * d_s / rt60_s).clamp(0.0, 0.992);
        }

        let time_glide = 1.0 - (-1.0 / (0.045 * self.sr)).exp();
        // Richer lush chorus modulation in larger spaces (eliminates any metallic static ring)
        let mod_depth_samps = (0.00085 * self.sr) * (0.25 + 0.75 * space);
        let ping_decay = (-1.0 / (0.085 * self.sr)).exp();

        let mut in_sq = 0.0f32;
        let mut echo_sq = 0.0f32;
        let mut rev_sq = 0.0f32;
        let mut out_sq = 0.0f32;
        let mut ghost_acc = [0.0f32; NUM_ECHO_GHOSTS];

        for i in 0..n {
            // Optional interactive neon chime ping mixed cleanly into input
            let ping_sig = if self.ping_env > 1e-5 {
                let s1 = (self.ping_phase1 * TAU).sin();
                let s2 = (self.ping_phase2 * TAU).sin() * 0.42;
                self.ping_phase1 = (self.ping_phase1 + self.ping_freq / self.sr).fract();
                self.ping_phase2 = (self.ping_phase2 + (self.ping_freq * 2.003) / self.sr).fract();
                let out = (s1 + s2) * self.ping_env;
                self.ping_env *= ping_decay;
                if self.ping_env < 1e-5 {
                    self.ping_env = 0.0;
                }
                out
            } else {
                0.0
            };

            let xl = in_l[i] + ping_sig * 0.85;
            let xr = in_r[i] + ping_sig * 0.85;

            // --- 1. Stereo Ping-Pong Tape Echo ---
            self.smooth_echo_ms += (target_ms - self.smooth_echo_ms) * time_glide;
            let echo_samps_l = (self.smooth_echo_ms * 0.001 * self.sr).clamp(64.0, self.sr * 1.45);
            // Subtle stereo offset on R channel (97.5% of L) for wide spatial echo shimmer
            let echo_samps_r = (echo_samps_l * 0.975).clamp(64.0, self.sr * 1.45);

            let tap_l = self.echo_l.read_cubic(echo_samps_l);
            let tap_r = self.echo_r.read_cubic(echo_samps_r);

            // Sample intermediate echo tap horizons so neon ghost elephants mirror real delay energy!
            for g in 0..NUM_ECHO_GHOSTS {
                let frac = (g as f32 + 1.0) / (NUM_ECHO_GHOSTS as f32);
                let g_l = self.echo_l.read_linear((echo_samps_l * frac).max(8.0));
                let g_r = self.echo_r.read_linear((echo_samps_r * frac).max(8.0));
                ghost_acc[g] += 0.5 * (g_l.abs() + g_r.abs());
            }

            // Analog-warm damped ping-pong feedback (68% cross-feed + 32% straight)
            let fb_in_l = self.echo_lp_l.process_sample(self.echo_hp_l.process_sample(tap_r * 0.68 + tap_l * 0.32));
            let fb_in_r = self.echo_lp_r.process_sample(self.echo_hp_r.process_sample(tap_l * 0.68 + tap_r * 0.32));
            // Gentle saturation in feedback loop keeps high feedback warm and never runaway
            let write_l = (xl * 0.85 + xr * 0.15 + fb_in_l * echo_fb).tanh();
            let write_r = (xr * 0.85 + xl * 0.15 + fb_in_r * echo_fb).tanh();
            self.echo_l.write(if write_l.abs() < 1e-24 { 0.0 } else { write_l });
            self.echo_r.write(if write_r.abs() < 1e-24 { 0.0 } else { write_r });

            let echo_out_l = tap_l;
            let echo_out_r = tap_r;

            // --- 2. 8-Channel Modulated Hadamard FDN Reverb ---
            // Feed dry signal + 70% of echo bounces into the reverb hall so echoes splash richly into the space!
            let rev_in_l = xl + echo_out_l * echo_mix * 0.70;
            let rev_in_r = xr + echo_out_r * echo_mix * 0.70;

            let pre_l = self.predelay_l.read_linear(predelay_samps);
            let pre_r = self.predelay_r.read_linear(predelay_samps);
            self.predelay_l.write(rev_in_l);
            self.predelay_r.write(rev_in_r);

            let diff_l = self.diff_l2.process(self.diff_l1.process(pre_l));
            let diff_r = self.diff_r2.process(self.diff_r1.process(pre_r));

            // Read all 8 modulated delay lines + apply airy HF absorption
            let mut tap = [0.0f32; FDN_CHANNELS];
            for c in 0..FDN_CHANNELS {
                self.fdn_lfo_phase[c] += FDN_LFO_HZ[c] / self.sr;
                if self.fdn_lfo_phase[c] >= 1.0 {
                    self.fdn_lfo_phase[c] -= 1.0;
                }
                let mod_off = (self.fdn_lfo_phase[c] * TAU).sin() * mod_depth_samps;
                let raw = self.fdn_delays[c].read_linear((fdn_base_samps[c] + mod_off).max(8.0));
                let lp = raw * (1.0 - damp_a) + self.fdn_lp_state[c] * damp_a;
                self.fdn_lp_state[c] = if lp.abs() < 1e-24 { 0.0 } else { lp };
                tap[c] = self.fdn_lp_state[c];
            }

            // Orthogonal normalized 8x8 Walsh-Hadamard feedback mixing (scale 1 / sqrt(8) = 0.3535534)
            let mut mixed = tap;
            hadamard_8(&mut mixed);

            // Strong lush injection across all 8 channels + gentle soft-clip safety at near-infinite decay
            let inj_l = diff_l * 0.56;
            let inj_r = diff_r * 0.56;
            let inj = [inj_l, inj_r, -inj_l, inj_r, inj_l, -inj_r, -inj_l, -inj_r];
            for c in 0..FDN_CHANNELS {
                let w = (inj[c] + mixed[c] * fdn_gains[c]).tanh();
                self.fdn_delays[c].write(if w.abs() < 1e-24 { 0.0 } else { w });
            }

            // Full-bodied decorrelated stereo reverb sum (+ immediate early-reflection diffusion presence)
            let fdn_l = 0.52 * (tap[0] + tap[2] - tap[4] + tap[6] + 0.55 * (tap[1] - tap[5]));
            let fdn_r = 0.52 * (tap[1] - tap[3] + tap[5] + tap[7] + 0.55 * (tap[2] - tap[6]));
            let rev_l = self.dc_l.process_sample((fdn_l + diff_l * 0.22).tanh());
            let rev_r = self.dc_r.process_sample((fdn_r + diff_r * 0.22).tanh());

            // --- 3. Full-Range Musical Dry / Echo / Reverb Crossfade ---
            // True 0% (100% dry) -> 50% (lush balanced blend) -> 100% (pure 100% wet ambient wash!)
            let max_wet = echo_mix.max(rev_mix);
            let dry_gain = (1.0 - max_wet * max_wet).sqrt(); // Smooth equal-power dry curve: 1.0 @ 0%, 0.87 @ 50%, 0.0 @ 100%!
            let echo_wet = (echo_mix * 1.15).min(1.15);
            let rev_wet = (rev_mix * 1.28).min(1.28);
            let yl = (xl * dry_gain + echo_out_l * echo_wet + rev_l * rev_wet).clamp(-1.5, 1.5);
            let yr = (xr * dry_gain + echo_out_r * echo_wet + rev_r * rev_wet).clamp(-1.5, 1.5);

            out_l[i] = yl;
            out_r[i] = yr;

            let m_in = 0.5 * (xl + xr);
            let m_ec = 0.5 * (echo_out_l + echo_out_r) * echo_mix;
            let m_rv = 0.5 * (rev_l + rev_r) * rev_mix;
            let m_out = 0.5 * (yl + yr);
            in_sq += m_in * m_in;
            echo_sq += m_ec * m_ec;
            rev_sq += m_rv * m_rv;
            out_sq += m_out * m_out;
        }

        let inv_n = 1.0 / n as f32;
        let input_rms = (in_sq * inv_n).sqrt();
        let echo_rms = (echo_sq * inv_n).sqrt();
        let reverb_rms = (rev_sq * inv_n).sqrt();
        let output_rms = (out_sq * inv_n).sqrt();

        let block_dt = n as f32 / self.sr;
        let atk = 1.0 - (-block_dt * 26.0).exp();
        let rel = 1.0 - (-block_dt * 5.5).exp();
        for g in 0..NUM_ECHO_GHOSTS {
            // Scale ghost energy by echo_mix & feedback so knob tweaks immediately show in neon trails
            let target = (ghost_acc[g] * inv_n * 3.8 * (0.25 + 0.75 * echo_mix)).clamp(0.0, 1.0);
            let k = if target > self.smooth_ghosts[g] { atk } else { rel };
            self.smooth_ghosts[g] += (target - self.smooth_ghosts[g]) * k;
        }
        let bloom_target = ((reverb_rms * 3.4 + echo_rms * 1.8) * (0.35 + 0.65 * space)).clamp(0.0, 1.0);
        let bk = if bloom_target > self.smooth_bloom { atk } else { rel * 0.6 };
        self.smooth_bloom += (bloom_target - self.smooth_bloom) * bk;

        self.telemetry = ElephantTelemetry {
            input_rms,
            echo_rms,
            reverb_rms,
            output_rms,
            echo_ghosts: self.smooth_ghosts,
            bloom_energy: self.smooth_bloom,
        };
    }
}

/// Fast orthogonal normalized 8x8 Walsh-Hadamard Transform (energy-preserving FDN diffuser).
#[inline]
fn hadamard_8(x: &mut [f32; 8]) {
    let mut step = 1usize;
    while step < 8 {
        let mut i = 0usize;
        while i < 8 {
            for j in 0..step {
                let a = x[i + j];
                let b = x[i + j + step];
                x[i + j] = a + b;
                x[i + j + step] = a - b;
            }
            i += step * 2;
        }
        step *= 2;
    }
    const INV_SQRT8: f32 = 0.353_553_38;
    for v in x.iter_mut() {
        *v *= INV_SQRT8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_stays_strictly_silent_with_zero_noise_floor() {
        let mut eng = ElephantEngine::new(44_100.0);
        let cfg = ElephantConfig::default();
        let in_l = [0.0f32; 512];
        let in_r = [0.0f32; 512];
        let mut out_l = [0.0f32; 512];
        let mut out_r = [0.0f32; 512];
        for _ in 0..20 {
            eng.process_block(&in_l, &in_r, &mut out_l, &mut out_r, &cfg);
            assert!(out_l.iter().all(|&s| s == 0.0));
            assert!(out_r.iter().all(|&s| s == 0.0));
        }
    }

    #[test]
    fn impulse_produces_echo_at_configured_delay_time() {
        let sr = 44_100.0;
        let mut eng = ElephantEngine::new(sr);
        let cfg = ElephantConfig {
            echo_time_ms: 200.0,
            echo_feedback: 0.55,
            echo_mix: 1.0,
            reverb_space: 0.2,
            reverb_mix: 0.0,
        };
        // Settle delay glide
        eng.smooth_echo_ms = 200.0;

        let total = 24_000usize; // ~0.54s
        let mut in_l = vec![0.0f32; total];
        let mut in_r = vec![0.0f32; total];
        // Short 6ms musical 440 Hz burst (realistic audio inside warm echo LP band)
        for i in 0..264 {
            let env = (i as f32 / 264.0 * std::f32::consts::PI).sin();
            let s = (i as f32 * TAU * 440.0 / sr).sin() * env * 0.9;
            in_l[i] = s;
            in_r[i] = s;
        }
        let mut out_l = vec![0.0f32; total];
        let mut out_r = vec![0.0f32; total];

        eng.process_block(&in_l, &in_r, &mut out_l, &mut out_r, &cfg);

        // Expect clear echo peak right around 200ms (~8820 samples) and second echo around 400ms (~17640)
        let peak_200 = out_l[8_500..9_400]
            .iter()
            .fold(0.0f32, |m, &s| m.max(s.abs()));
        let peak_400 = out_l[17_000..18_400]
            .iter()
            .fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(peak_200 > 0.35, "expected clear 1st echo at 200ms, got {peak_200}");
        assert!(peak_400 > 0.15, "expected clear 2nd echo at 400ms, got {peak_400}");
        assert!(peak_200 > peak_400, "echoes should decay naturally");
    }

    #[test]
    fn reverb_space_scales_tail_decay_and_stereo_width() {
        let sr = 44_100.0;
        let mut small = ElephantEngine::new(sr);
        let mut huge = ElephantEngine::new(sr);
        let cfg_small = ElephantConfig {
            echo_mix: 0.0,
            reverb_space: 0.1,
            reverb_mix: 1.0,
            ..Default::default()
        };
        let cfg_huge = ElephantConfig {
            echo_mix: 0.0,
            reverb_space: 0.95,
            reverb_mix: 1.0,
            ..Default::default()
        };

        let n = 44_100usize; // 1.0s
        let mut in_l = vec![0.0f32; n];
        let mut in_r = vec![0.0f32; n];
        for i in 0..256 {
            let s = (i as f32 * 0.12).sin() * 0.7;
            in_l[i] = s;
            in_r[i] = s;
        }
        let mut sl = vec![0.0f32; n];
        let mut sr_buf = vec![0.0f32; n];
        let mut hl = vec![0.0f32; n];
        let mut hr = vec![0.0f32; n];
        small.process_block(&in_l, &in_r, &mut sl, &mut sr_buf, &cfg_small);
        huge.process_block(&in_l, &in_r, &mut hl, &mut hr, &cfg_huge);

        let tail_small: f32 = sl[30_000..].iter().map(|s| s * s).sum::<f32>().sqrt();
        let tail_huge: f32 = hl[30_000..].iter().map(|s| s * s).sum::<f32>().sqrt();
        let stereo_diff: f32 = hl[4_000..20_000]
            .iter()
            .zip(&hr[4_000..20_000])
            .map(|(l, r)| (l - r).abs())
            .sum();

        assert!(
            tail_huge > tail_small * 2.5,
            "large space should sustain much longer tail ({tail_huge} vs {tail_small})"
        );
        assert!(stereo_diff > 10.0, "reverb should decorrelate mono input into stereo");
    }

    #[test]
    fn interactive_ping_produces_audible_neon_chime() {
        let mut eng = ElephantEngine::new(44_100.0);
        eng.trigger_ping(0.5);
        let in_l = [0.0f32; 2048];
        let in_r = [0.0f32; 2048];
        let mut out_l = [0.0f32; 2048];
        let mut out_r = [0.0f32; 2048];
        eng.process_block(&in_l, &in_r, &mut out_l, &mut out_r, &ElephantConfig::default());
        let peak = out_l.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(peak > 0.15, "ping should emit audible chime, got {peak}");
    }
}
