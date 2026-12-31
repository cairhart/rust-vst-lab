use std::f32::consts::TAU;

use dsp_core::{midi_note_to_freq, DcBlocker, DelayLine, FilterMode, SvfFilter};

pub const MAX_VOICES: usize = 12;
pub const NUM_SPIRE_BANDS: usize = 6;
pub const DEFAULT_SEED: u64 = 0x9E37_79B9_7F4A_4819;

/// Deterministic SplitMix64 PRNG so any geode seed produces the exact same visual crystal
/// geometry and LP square/triangle synth patch on reload.
#[derive(Clone, Copy, Debug)]
pub struct SeedRng {
    state: u64,
}

impl SeedRng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0xA076_1D64_78BD_642F,
        }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    #[inline]
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

/// Mix a new random seed from a previous seed + monotonic counter / time entropy.
pub fn next_geode_seed(prev: u64, salt: u64) -> u64 {
    let mut rng = SeedRng::new(prev.wrapping_mul(0xD1B5_4A32_D192_ED03) ^ salt.wrapping_add(1));
    let next = rng.next_u64();
    if next == prev {
        next.wrapping_add(0x9E37_79B9_7F4A_7C15)
    } else {
        next
    }
}

/// Seven rainbow gem archetypes — each defines a distinct crystal color palette
/// AND a distinct low-passed Square / Triangle synthesis topology.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GemKind {
    Ruby,       // Red
    Citrine,    // Orange
    Topaz,      // Yellow / Gold
    Emerald,    // Green
    Aquamarine, // Cyan
    Sapphire,   // Blue
    Amethyst,   // Violet / Magenta
}

impl GemKind {
    pub const ALL: [GemKind; 7] = [
        GemKind::Ruby,
        GemKind::Citrine,
        GemKind::Topaz,
        GemKind::Emerald,
        GemKind::Aquamarine,
        GemKind::Sapphire,
        GemKind::Amethyst,
    ];

    pub fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub fn name(self) -> &'static str {
        match self {
            GemKind::Ruby => "RUBY",
            GemKind::Citrine => "CITRINE",
            GemKind::Topaz => "TOPAZ",
            GemKind::Emerald => "EMERALD",
            GemKind::Aquamarine => "AQUAMARINE",
            GemKind::Sapphire => "SAPPHIRE",
            GemKind::Amethyst => "AMETHYST",
        }
    }

    pub fn variant_title(self) -> &'static str {
        match self {
            GemKind::Ruby => "CRIMSON RUBY",
            GemKind::Citrine => "SOLAR CITRINE",
            GemKind::Topaz => "IMPERIAL TOPAZ",
            GemKind::Emerald => "VERDANT EMERALD",
            GemKind::Aquamarine => "CRYSTAL AQUAMARINE",
            GemKind::Sapphire => "COBALT SAPPHIRE",
            GemKind::Amethyst => "PRISMATIC AMETHYST",
        }
    }

    pub fn topology_label(self) -> &'static str {
        match self {
            GemKind::Ruby => "LP DUAL SQ + SUB TRI",
            GemKind::Citrine => "PWM SQ + TRI PLUCK",
            GemKind::Topaz => "HARMONIC TRI + SQ BELL",
            GemKind::Emerald => "HOLLOW SQ + 5TH TRI",
            GemKind::Aquamarine => "3-VOICE TRI-SQ CHORUS",
            GemKind::Sapphire => "SUB SQ + VELVET TRI",
            GemKind::Amethyst => "PRISMATIC SQ/TRI OCT",
        }
    }

    /// Optical palette for 3D crystal Beer-Lambert absorption, core luminescence,
    /// prismatic specular dispersion, and chamber caustics.
    pub fn palette(self) -> GemPalette {
        match self {
            GemKind::Ruby => GemPalette {
                absorption: [0.22, 4.40, 3.80],
                body_tint: [0.92, 0.05, 0.14],
                core_glow: [1.00, 0.14, 0.24],
                tip_highlight: [1.00, 0.56, 0.62],
                dispersion_shift: [1.00, 0.34, 0.12],
                caustic_rgb: [0.96, 0.12, 0.22],
            },
            GemKind::Citrine => GemPalette {
                absorption: [0.18, 1.55, 4.60],
                body_tint: [0.98, 0.40, 0.03],
                core_glow: [1.00, 0.58, 0.10],
                tip_highlight: [1.00, 0.84, 0.48],
                dispersion_shift: [1.00, 0.74, 0.12],
                caustic_rgb: [1.00, 0.48, 0.08],
            },
            GemKind::Topaz => GemPalette {
                absorption: [0.20, 0.62, 4.20],
                body_tint: [0.96, 0.74, 0.05],
                core_glow: [1.00, 0.84, 0.16],
                tip_highlight: [1.00, 0.94, 0.62],
                dispersion_shift: [0.88, 0.96, 0.24],
                caustic_rgb: [0.98, 0.78, 0.12],
            },
            GemKind::Emerald => GemPalette {
                absorption: [4.10, 0.24, 2.85],
                body_tint: [0.04, 0.74, 0.32],
                core_glow: [0.12, 0.92, 0.48],
                tip_highlight: [0.58, 0.98, 0.76],
                dispersion_shift: [0.10, 0.94, 0.72],
                caustic_rgb: [0.08, 0.84, 0.42],
            },
            GemKind::Aquamarine => GemPalette {
                absorption: [3.60, 0.48, 0.28],
                body_tint: [0.05, 0.70, 0.88],
                core_glow: [0.16, 0.88, 1.00],
                tip_highlight: [0.64, 0.95, 1.00],
                dispersion_shift: [0.26, 0.76, 1.00],
                caustic_rgb: [0.10, 0.80, 0.96],
            },
            GemKind::Sapphire => GemPalette {
                absorption: [4.20, 2.25, 0.20],
                body_tint: [0.08, 0.28, 0.96],
                core_glow: [0.22, 0.50, 1.00],
                tip_highlight: [0.62, 0.78, 1.00],
                dispersion_shift: [0.44, 0.28, 1.00],
                caustic_rgb: [0.16, 0.42, 1.00],
            },
            GemKind::Amethyst => GemPalette {
                absorption: [1.35, 3.85, 0.32],
                body_tint: [0.58, 0.14, 0.94],
                core_glow: [0.76, 0.30, 1.00],
                tip_highlight: [0.88, 0.68, 1.00],
                dispersion_shift: [0.94, 0.26, 0.76],
                caustic_rgb: [0.68, 0.22, 0.98],
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GemPalette {
    /// Beer-Lambert optical absorption coefficients (higher = absorbed faster).
    pub absorption: [f32; 3],
    pub body_tint: [f32; 3],
    pub core_glow: [f32; 3],
    pub tip_highlight: [f32; 3],
    pub dispersion_shift: [f32; 3],
    pub caustic_rgb: [f32; 3],
}

/// Complete deterministic synthesis recipe derived from a single geode seed.
#[derive(Clone, Copy, Debug)]
pub struct GeodeRecipe {
    pub seed: u64,
    pub specimen_number: u16,
    pub gem: GemKind,
    /// Primary square oscillator weight (polyBLEP variable pulse width)
    pub square_level: f32,
    /// Primary triangle oscillator weight
    pub tri_level: f32,
    /// Secondary harmonic oscillator weight (square or triangle depending on gem)
    pub harmonic_level: f32,
    /// Harmonic interval in semitones (-12, 0, +7, +12, +19)
    pub harmonic_semitones: f32,
    /// Whether the harmonic layer is a square (true) or triangle (false)
    pub harmonic_is_square: bool,
    /// Base pulse width of square oscillator (0.18..0.52)
    pub pulse_width: f32,
    /// LFO pulse-width modulation depth & rate
    pub pwm_depth: f32,
    pub pwm_rate_hz: f32,
    /// Detune in cents between oscillator pair
    pub detune_cents: f32,
    /// Base low-pass filter cutoff (Hz)
    pub cutoff_hz: f32,
    /// Resonant SVF Q
    pub resonance: f32,
    /// Filter envelope sweep amount in octaves
    pub filter_env_octaves: f32,
    /// Filter envelope decay time (seconds)
    pub filter_decay_s: f32,
    /// Amp ADSR contour
    pub attack_s: f32,
    pub decay_s: f32,
    pub sustain: f32,
    pub release_s: f32,
    /// Subtle warm analog saturation before low-pass
    pub drive: f32,
    /// Subtle stereo crystal diffuse width (0..1)
    pub stereo_shimmer: f32,
    /// Audition chord voicing offset (musical scale flavor per seed)
    pub audition_root_midi: u8,
}

impl GeodeRecipe {
    pub fn from_seed(seed: u64) -> Self {
        let mut rng = SeedRng::new(seed);
        let specimen_number = 1000 + (rng.next_u64() % 9000) as u16;
        let gem = GemKind::from_index((rng.next_u64() % 7) as usize);

        let audition_roots = [48u8, 50, 52, 53, 55, 57, 60];
        let audition_root_midi = audition_roots[(rng.next_u64() as usize) % audition_roots.len()];

        match gem {
            GemKind::Ruby => Self {
                seed,
                specimen_number,
                gem,
                square_level: rng.range(0.62, 0.80),
                tri_level: rng.range(0.28, 0.44),
                harmonic_level: rng.range(0.38, 0.54),
                harmonic_semitones: -12.0,
                harmonic_is_square: false, // Sub triangle under dual detuned square
                pulse_width: rng.range(0.42, 0.50),
                pwm_depth: rng.range(0.04, 0.10),
                pwm_rate_hz: rng.range(0.25, 0.90),
                detune_cents: rng.range(8.0, 16.0),
                cutoff_hz: rng.range(520.0, 1_180.0),
                resonance: rng.range(1.25, 2.35),
                filter_env_octaves: rng.range(1.6, 2.9),
                filter_decay_s: rng.range(0.24, 0.65),
                attack_s: rng.range(0.008, 0.032),
                decay_s: rng.range(0.22, 0.58),
                sustain: rng.range(0.58, 0.84),
                release_s: rng.range(0.28, 0.68),
                drive: rng.range(1.25, 1.75),
                stereo_shimmer: rng.range(0.22, 0.42),
                audition_root_midi,
            },
            GemKind::Citrine => Self {
                seed,
                specimen_number,
                gem,
                square_level: rng.range(0.54, 0.72),
                tri_level: rng.range(0.46, 0.65),
                harmonic_level: rng.range(0.16, 0.30),
                harmonic_semitones: 12.0,
                harmonic_is_square: false,
                pulse_width: rng.range(0.28, 0.44),
                pwm_depth: rng.range(0.14, 0.24),
                pwm_rate_hz: rng.range(0.65, 1.95),
                detune_cents: rng.range(4.5, 10.5),
                cutoff_hz: rng.range(640.0, 1_360.0),
                resonance: rng.range(1.10, 2.05),
                filter_env_octaves: rng.range(2.2, 3.4),
                filter_decay_s: rng.range(0.12, 0.34),
                attack_s: rng.range(0.003, 0.012),
                decay_s: rng.range(0.18, 0.42),
                sustain: rng.range(0.22, 0.48),
                release_s: rng.range(0.22, 0.52),
                drive: rng.range(1.15, 1.50),
                stereo_shimmer: rng.range(0.28, 0.48),
                audition_root_midi,
            },
            GemKind::Topaz => Self {
                seed,
                specimen_number,
                gem,
                square_level: rng.range(0.22, 0.36),
                tri_level: rng.range(0.72, 0.90),
                harmonic_level: rng.range(0.28, 0.46),
                harmonic_semitones: if rng.next_f32() < 0.65 { 12.0 } else { 19.0 },
                harmonic_is_square: false, // Pure triangle bell overtone
                pulse_width: rng.range(0.20, 0.30),
                pwm_depth: rng.range(0.03, 0.08),
                pwm_rate_hz: rng.range(0.35, 1.15),
                detune_cents: rng.range(3.0, 8.0),
                cutoff_hz: rng.range(920.0, 2_150.0),
                resonance: rng.range(0.95, 1.85),
                filter_env_octaves: rng.range(1.4, 2.6),
                filter_decay_s: rng.range(0.18, 0.48),
                attack_s: rng.range(0.004, 0.016),
                decay_s: rng.range(0.32, 0.78),
                sustain: rng.range(0.32, 0.62),
                release_s: rng.range(0.42, 0.95),
                drive: rng.range(1.05, 1.30),
                stereo_shimmer: rng.range(0.35, 0.58),
                audition_root_midi,
            },
            GemKind::Emerald => Self {
                seed,
                specimen_number,
                gem,
                square_level: rng.range(0.58, 0.76),
                tri_level: rng.range(0.36, 0.54),
                harmonic_level: rng.range(0.24, 0.38),
                harmonic_semitones: 7.0, // Lush fifth-interval triangle pad
                harmonic_is_square: false,
                pulse_width: rng.range(0.22, 0.34),
                pwm_depth: rng.range(0.08, 0.16),
                pwm_rate_hz: rng.range(0.20, 0.70),
                detune_cents: rng.range(7.0, 14.0),
                cutoff_hz: rng.range(600.0, 1_450.0),
                resonance: rng.range(1.20, 2.25),
                filter_env_octaves: rng.range(1.2, 2.3),
                filter_decay_s: rng.range(0.45, 1.05),
                attack_s: rng.range(0.045, 0.140),
                decay_s: rng.range(0.35, 0.75),
                sustain: rng.range(0.68, 0.90),
                release_s: rng.range(0.55, 1.15),
                drive: rng.range(1.10, 1.45),
                stereo_shimmer: rng.range(0.40, 0.64),
                audition_root_midi,
            },
            GemKind::Aquamarine => Self {
                seed,
                specimen_number,
                gem,
                square_level: rng.range(0.34, 0.50),
                tri_level: rng.range(0.68, 0.86),
                harmonic_level: rng.range(0.26, 0.42),
                harmonic_semitones: 12.0,
                harmonic_is_square: true, // Soft LP square sparkle above lush tri chorus
                pulse_width: rng.range(0.36, 0.48),
                pwm_depth: rng.range(0.10, 0.18),
                pwm_rate_hz: rng.range(0.40, 1.25),
                detune_cents: rng.range(10.0, 18.0),
                cutoff_hz: rng.range(820.0, 1_850.0),
                resonance: rng.range(0.90, 1.65),
                filter_env_octaves: rng.range(1.1, 2.1),
                filter_decay_s: rng.range(0.35, 0.85),
                attack_s: rng.range(0.020, 0.085),
                decay_s: rng.range(0.28, 0.65),
                sustain: rng.range(0.64, 0.88),
                release_s: rng.range(0.48, 1.05),
                drive: rng.range(1.05, 1.32),
                stereo_shimmer: rng.range(0.48, 0.72),
                audition_root_midi,
            },
            GemKind::Sapphire => Self {
                seed,
                specimen_number,
                gem,
                square_level: rng.range(0.44, 0.60),
                tri_level: rng.range(0.62, 0.82),
                harmonic_level: rng.range(0.42, 0.60),
                harmonic_semitones: -12.0,
                harmonic_is_square: true, // Deep sub-octave LP square organ/bass
                pulse_width: rng.range(0.45, 0.50),
                pwm_depth: rng.range(0.02, 0.07),
                pwm_rate_hz: rng.range(0.18, 0.55),
                detune_cents: rng.range(4.0, 9.5),
                cutoff_hz: rng.range(420.0, 960.0),
                resonance: rng.range(1.15, 2.10),
                filter_env_octaves: rng.range(1.2, 2.4),
                filter_decay_s: rng.range(0.28, 0.72),
                attack_s: rng.range(0.010, 0.045),
                decay_s: rng.range(0.26, 0.60),
                sustain: rng.range(0.66, 0.90),
                release_s: rng.range(0.32, 0.76),
                drive: rng.range(1.20, 1.65),
                stereo_shimmer: rng.range(0.24, 0.44),
                audition_root_midi,
            },
            GemKind::Amethyst => Self {
                seed,
                specimen_number,
                gem,
                square_level: rng.range(0.50, 0.68),
                tri_level: rng.range(0.54, 0.74),
                harmonic_level: rng.range(0.30, 0.48),
                harmonic_semitones: 12.0,
                harmonic_is_square: false,
                pulse_width: rng.range(0.30, 0.46),
                pwm_depth: rng.range(0.09, 0.18),
                pwm_rate_hz: rng.range(0.30, 1.05),
                detune_cents: rng.range(8.5, 16.5),
                cutoff_hz: rng.range(740.0, 1_680.0),
                resonance: rng.range(1.15, 2.20),
                filter_env_octaves: rng.range(1.5, 2.8),
                filter_decay_s: rng.range(0.26, 0.68),
                attack_s: rng.range(0.012, 0.055),
                decay_s: rng.range(0.30, 0.68),
                sustain: rng.range(0.56, 0.82),
                release_s: rng.range(0.45, 0.98),
                drive: rng.range(1.15, 1.50),
                stereo_shimmer: rng.range(0.42, 0.68),
                audition_root_midi,
            },
        }
    }

    pub fn cutoff_display(&self) -> String {
        if self.cutoff_hz >= 1_000.0 {
            format!("{:.1} kHz", self.cutoff_hz * 0.001)
        } else {
            format!("{:.0} Hz", self.cutoff_hz)
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GeodeTelemetry {
    pub output_rms: f32,
    pub active_voices: u32,
    pub glow_energy: f32,
    pub pitch_norm: f32,
    pub crack_flash: f32,
    pub spire_glow: [f32; NUM_SPIRE_BANDS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnvStage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Clone, Copy, Debug)]
struct Voice {
    active: bool,
    audition: bool,
    audition_samples_left: u32,
    channel: u8,
    note: u8,
    velocity: f32,
    age: u64,
    phase_sq_a: f32,
    phase_sq_b: f32,
    phase_tri: f32,
    phase_harm: f32,
    lfo_phase: f32,
    env_stage: EnvStage,
    env: f32,
    filter_env: f32,
    pan: f32,
    lp_a: SvfFilter,
    lp_b: SvfFilter,
}

impl Voice {
    fn new(sample_rate: f32) -> Self {
        Self {
            active: false,
            audition: false,
            audition_samples_left: 0,
            channel: 0,
            note: 60,
            velocity: 0.0,
            age: 0,
            phase_sq_a: 0.0,
            phase_sq_b: 0.0,
            phase_tri: 0.0,
            phase_harm: 0.0,
            lfo_phase: 0.0,
            env_stage: EnvStage::Idle,
            env: 0.0,
            filter_env: 0.0,
            pan: 0.0,
            lp_a: SvfFilter::new(sample_rate, FilterMode::LowPass, 1_000.0, 0.707),
            lp_b: SvfFilter::new(sample_rate, FilterMode::LowPass, 1_000.0, 0.707),
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.audition = false;
        self.audition_samples_left = 0;
        self.env_stage = EnvStage::Idle;
        self.env = 0.0;
        self.filter_env = 0.0;
        self.lp_a.reset();
        self.lp_b.reset();
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.lp_a.set_sample_rate(sr);
        self.lp_b.set_sample_rate(sr);
    }
}

/// Brief procedural mineral fracture + crystalline harmonic chime played when cracking a geode.
#[derive(Clone, Copy, Debug)]
struct CrackChime {
    active: bool,
    t: f32,
    duration: f32,
    freqs: [f32; 3],
    phases: [f32; 3],
    noise_state: u32,
    snap_lp: f32,
}

impl CrackChime {
    fn new() -> Self {
        Self {
            active: false,
            t: 0.0,
            duration: 0.42,
            freqs: [523.25, 783.99, 1046.5],
            phases: [0.0; 3],
            noise_state: 0x1234_5678,
            snap_lp: 0.0,
        }
    }

    fn trigger(&mut self, recipe: &GeodeRecipe) {
        self.active = true;
        self.t = 0.0;
        self.duration = 0.42;
        let base_midi = recipe.audition_root_midi + 12;
        let chord: [i32; 3] = match recipe.gem {
            GemKind::Ruby => [0, 7, 12],
            GemKind::Citrine => [0, 4, 11],
            GemKind::Topaz => [0, 7, 14],
            GemKind::Emerald => [0, 3, 7],
            GemKind::Aquamarine => [0, 5, 12],
            GemKind::Sapphire => [0, 7, 10],
            GemKind::Amethyst => [0, 4, 9],
        };
        for i in 0..3 {
            let m = (base_midi as i32 + chord[i]).clamp(36, 96) as u8;
            self.freqs[i] = midi_note_to_freq(m);
            self.phases[i] = 0.0;
        }
        self.noise_state = (recipe.seed as u32) ^ 0x9E37_79B9;
        self.snap_lp = 0.0;
    }

    #[inline]
    fn next_sample(&mut self, sr: f32) -> (f32, f32) {
        if !self.active {
            return (0.0, 0.0);
        }
        self.t += 1.0 / sr;
        if self.t >= self.duration {
            self.active = false;
            return (0.0, 0.0);
        }

        // Crisp rock fracture transient (0..38 ms)
        let mut x = self.noise_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.noise_state = x;
        let white = ((x as f32) / (u32::MAX as f32)) * 2.0 - 1.0;
        let snap_env = (-self.t * 95.0).exp();
        self.snap_lp += 0.28 * (white - self.snap_lp);
        let snap = self.snap_lp * snap_env * 0.18;

        // Soft low-passed triangle crystal sparkle
        let mut l = snap;
        let mut r = snap;
        let pans = [-0.45f32, 0.0, 0.45];
        for i in 0..3 {
            let onset = i as f32 * 0.022;
            if self.t >= onset {
                let dt = self.t - onset;
                let env = (dt / 0.008).min(1.0) * (-dt * (7.5 + i as f32 * 1.8)).exp();
                self.phases[i] = (self.phases[i] + self.freqs[i] / sr).fract();
                let tri = triangle_wave(self.phases[i]);
                let sig = tri * env * (0.095 - i as f32 * 0.015);
                let p = pans[i];
                l += sig * (0.5 * (1.0 - p)).sqrt();
                r += sig * (0.5 * (1.0 + p)).sqrt();
            }
        }
        (l, r)
    }
}

/// PolyBLEP correction for alias-free square waves.
#[inline]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return 0.0;
    }
    if t < dt {
        let u = t / dt;
        u + u - u * u - 1.0
    } else if t > 1.0 - dt {
        let u = (t - 1.0) / dt;
        u * u + u + u + 1.0
    } else {
        0.0
    }
}

/// Band-limited variable pulse-width square wave.
#[inline]
fn polyblep_square(phase: f32, dt: f32, duty: f32) -> f32 {
    let raw = if phase < duty { 1.0 } else { -1.0 };
    let mut y = raw + poly_blep(phase, dt);
    let shifted = (phase + 1.0 - duty).fract();
    y -= poly_blep(shifted, dt);
    // Remove DC bias for asymmetric pulse widths
    y - (2.0 * duty - 1.0)
}

/// Clean analytic triangle wave in [-1, 1].
#[inline]
fn triangle_wave(phase: f32) -> f32 {
    1.0 - 4.0 * (phase - 0.5).abs()
}

pub struct GeodeEngine {
    sample_rate: f32,
    recipe: GeodeRecipe,
    voices: [Voice; MAX_VOICES],
    age_counter: u64,
    pitch_bend_semitones: f32,
    chime: CrackChime,
    // Gentle built-in stereo crystal shimmer (short cross-coupled modulated delay)
    shimmer_l: DelayLine,
    shimmer_r: DelayLine,
    shimmer_lp_l: f32,
    shimmer_lp_r: f32,
    shimmer_lfo: f32,
    dc_l: DcBlocker,
    dc_r: DcBlocker,
    // Telemetry state
    rms_env: f32,
    glow_env: f32,
    pitch_norm: f32,
    crack_flash: f32,
    spire_glow: [f32; NUM_SPIRE_BANDS],
}

impl GeodeEngine {
    pub fn new(sample_rate: f32, seed: u64) -> Self {
        let sr = sample_rate.max(8_000.0);
        let recipe = GeodeRecipe::from_seed(seed);
        let max_delay = ((sr * 0.12) as usize).max(4096);
        Self {
            sample_rate: sr,
            recipe,
            voices: std::array::from_fn(|_| Voice::new(sr)),
            age_counter: 0,
            pitch_bend_semitones: 0.0,
            chime: CrackChime::new(),
            shimmer_l: DelayLine::new(max_delay),
            shimmer_r: DelayLine::new(max_delay),
            shimmer_lp_l: 0.0,
            shimmer_lp_r: 0.0,
            shimmer_lfo: 0.0,
            dc_l: DcBlocker::new(sr, 16.0),
            dc_r: DcBlocker::new(sr, 16.0),
            rms_env: 0.0,
            glow_env: 0.0,
            pitch_norm: 0.5,
            crack_flash: 0.0,
            spire_glow: [0.0; NUM_SPIRE_BANDS],
        }
    }

    pub fn recipe(&self) -> &GeodeRecipe {
        &self.recipe
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let sr = sample_rate.max(8_000.0);
        self.sample_rate = sr;
        for v in &mut self.voices {
            v.set_sample_rate(sr);
        }
        let max_delay = ((sr * 0.12) as usize).max(4096);
        self.shimmer_l = DelayLine::new(max_delay);
        self.shimmer_r = DelayLine::new(max_delay);
        self.dc_l = DcBlocker::new(sr, 16.0);
        self.dc_r = DcBlocker::new(sr, 16.0);
    }

    pub fn reset(&mut self) {
        for v in &mut self.voices {
            v.reset();
        }
        self.chime.active = false;
        self.shimmer_l.reset();
        self.shimmer_r.reset();
        self.shimmer_lp_l = 0.0;
        self.shimmer_lp_r = 0.0;
        self.dc_l.reset();
        self.dc_r.reset();
        self.rms_env = 0.0;
        self.glow_env = 0.0;
        self.crack_flash = 0.0;
        self.spire_glow = [0.0; NUM_SPIRE_BANDS];
    }

    /// Apply a new seed (without fracture sound — used when restoring a DAW preset).
    pub fn set_seed_silent(&mut self, seed: u64) {
        if self.recipe.seed != seed {
            self.recipe = GeodeRecipe::from_seed(seed);
        }
    }

    /// Crack open a new geode: switches recipe, plays the fracture chime, flashes visuals.
    pub fn crack_with_seed(&mut self, seed: u64) {
        self.recipe = GeodeRecipe::from_seed(seed);
        // Smoothly release any audition voices so the transition is clean
        for v in &mut self.voices {
            if v.active && v.audition {
                v.env_stage = EnvStage::Release;
                v.audition_samples_left = 0;
            }
        }
        self.chime.trigger(&self.recipe);
        self.crack_flash = 1.0;
    }

    pub fn set_pitch_bend(&mut self, value_0_to_1: f32) {
        // nih-plug MidiNote pitch bend is normalized 0..1 with 0.5 center (±2 semitones)
        self.pitch_bend_semitones = (value_0_to_1.clamp(0.0, 1.0) - 0.5) * 4.0;
    }

    pub fn note_on(&mut self, channel: u8, note: u8, velocity: f32) {
        self.start_voice(channel, note, velocity.clamp(0.05, 1.0), false, 0);
    }

    pub fn note_off(&mut self, channel: u8, note: u8) {
        for v in &mut self.voices {
            if v.active && !v.audition && v.channel == channel && v.note == note {
                v.env_stage = EnvStage::Release;
            }
        }
    }

    /// Click directly on the glowing crystal facets to audition a musical note/dyad.
    pub fn trigger_audition(&mut self, norm_x: f32) {
        const PENTA: [i32; 8] = [0, 2, 4, 7, 9, 12, 14, 16];
        let idx = ((norm_x.clamp(0.0, 0.999) * PENTA.len() as f32) as usize).min(PENTA.len() - 1);
        let root = self.recipe.audition_root_midi as i32 + PENTA[idx];
        let note = root.clamp(36, 84) as u8;
        let hold_samples = (self.sample_rate * 0.42) as u32;
        self.start_voice(0, note, 0.82, true, hold_samples);
    }

    fn start_voice(
        &mut self,
        channel: u8,
        note: u8,
        velocity: f32,
        audition: bool,
        audition_samples: u32,
    ) {
        self.age_counter = self.age_counter.wrapping_add(1);
        let age = self.age_counter;

        // Reuse same note if already playing, otherwise find idle or steal quietest/oldest
        let mut slot = self
            .voices
            .iter()
            .position(|v| !v.active)
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        let a_rel = matches!(a.env_stage, EnvStage::Release);
                        let b_rel = matches!(b.env_stage, EnvStage::Release);
                        b_rel
                            .cmp(&a_rel)
                            .then_with(|| a.env.total_cmp(&b.env))
                            .then_with(|| a.age.cmp(&b.age))
                    })
                    .map(|(idx, _)| idx)
                    .unwrap_or(0)
            });

        if !audition {
            if let Some(existing) = self
                .voices
                .iter()
                .position(|v| v.active && !v.audition && v.channel == channel && v.note == note)
            {
                slot = existing;
            }
        }

        let spread = (((note as i32 - 60) as f32 / 24.0).clamp(-1.0, 1.0)) * 0.34
            + (((age % 5) as f32 - 2.0) * 0.08);
        let v = &mut self.voices[slot];
        v.active = true;
        v.audition = audition;
        v.audition_samples_left = audition_samples;
        v.channel = channel;
        v.note = note;
        v.velocity = velocity;
        v.age = age;
        v.phase_sq_a = 0.0;
        v.phase_sq_b = 0.17;
        v.phase_tri = 0.0;
        v.phase_harm = 0.0;
        v.lfo_phase = (age as f32 * 0.23).fract();
        v.env_stage = EnvStage::Attack;
        // Retain small residual env if stealing so there's no hard pop
        v.env = v.env.min(0.05);
        v.filter_env = 1.0;
        v.pan = spread.clamp(-0.55, 0.55);
        v.lp_a.reset();
        v.lp_b.reset();

        self.pitch_norm = ((note as f32 - 36.0) / 48.0).clamp(0.0, 1.0);
        let band = ((note as usize) % NUM_SPIRE_BANDS).min(NUM_SPIRE_BANDS - 1);
        self.spire_glow[band] = (self.spire_glow[band] + 0.65 * velocity).min(1.0);
    }

    /// Render a single stereo sample pair. Strictly zero allocations, zero noise floor on idle.
    #[inline]
    pub fn render_sample(&mut self) -> (f32, f32) {
        let sr = self.sample_rate;
        let inv_sr = 1.0 / sr;
        let r = self.recipe;

        let attack_step = inv_sr / r.attack_s.max(0.002);
        let decay_step = inv_sr / r.decay_s.max(0.015);
        let release_step = inv_sr / r.release_s.max(0.020);
        let filter_decay_coeff = (-inv_sr / r.filter_decay_s.max(0.025)).exp();
        let detune_ratio = 2.0f32.powf(r.detune_cents / 1200.0);
        let harm_ratio = 2.0f32.powf(r.harmonic_semitones / 12.0);
        let bend_ratio = 2.0f32.powf(self.pitch_bend_semitones / 12.0);

        let mut sum_l = 0.0f32;
        let mut sum_r = 0.0f32;
        let mut active_count = 0u32;

        for voice in &mut self.voices {
            if !voice.active {
                continue;
            }
            active_count += 1;

            if voice.audition && voice.env_stage != EnvStage::Release {
                if voice.audition_samples_left == 0 {
                    voice.env_stage = EnvStage::Release;
                } else {
                    voice.audition_samples_left -= 1;
                }
            }

            // Smooth ADSR envelope
            match voice.env_stage {
                EnvStage::Idle => {
                    voice.active = false;
                    continue;
                }
                EnvStage::Attack => {
                    voice.env += attack_step;
                    if voice.env >= 1.0 {
                        voice.env = 1.0;
                        voice.env_stage = EnvStage::Decay;
                    }
                }
                EnvStage::Decay => {
                    voice.env -= (1.0 - r.sustain) * decay_step;
                    if voice.env <= r.sustain {
                        voice.env = r.sustain;
                        voice.env_stage = EnvStage::Sustain;
                    }
                }
                EnvStage::Sustain => {
                    voice.env = r.sustain;
                }
                EnvStage::Release => {
                    voice.env -= voice.env.max(0.02) * release_step * 2.8;
                    if voice.env <= 0.0004 {
                        voice.env = 0.0;
                        voice.env_stage = EnvStage::Idle;
                        voice.active = false;
                        continue;
                    }
                }
            }

            voice.filter_env *= filter_decay_coeff;

            // Pitch & LFO PWM
            let base_freq = midi_note_to_freq(voice.note) * bend_ratio;
            let dt_a = (base_freq * inv_sr).clamp(0.00001, 0.45);
            let dt_b = (base_freq * detune_ratio * inv_sr).clamp(0.00001, 0.45);
            let dt_h = (base_freq * harm_ratio * inv_sr).clamp(0.00001, 0.45);

            voice.lfo_phase = (voice.lfo_phase + r.pwm_rate_hz * inv_sr).fract();
            let lfo = (voice.lfo_phase * TAU).sin();
            let duty_a = (r.pulse_width + lfo * r.pwm_depth).clamp(0.10, 0.88);
            let duty_b = (r.pulse_width - lfo * r.pwm_depth * 0.7).clamp(0.10, 0.88);

            voice.phase_sq_a = (voice.phase_sq_a + dt_a).fract();
            voice.phase_sq_b = (voice.phase_sq_b + dt_b).fract();
            voice.phase_tri = (voice.phase_tri + dt_a).fract();
            voice.phase_harm = (voice.phase_harm + dt_h).fract();

            // Pure low-passed Square & Triangle synthesis core
            let sq_a = polyblep_square(voice.phase_sq_a, dt_a, duty_a);
            let sq_b = polyblep_square(voice.phase_sq_b, dt_b, duty_b);
            let tri_a = triangle_wave(voice.phase_tri);
            let tri_b = triangle_wave(voice.phase_sq_b);
            let harm = if r.harmonic_is_square {
                polyblep_square(voice.phase_harm, dt_h, 0.50)
            } else {
                triangle_wave(voice.phase_harm)
            };

            // Gem-specific oscillator voicing blend
            let osc = match r.gem {
                GemKind::Ruby => {
                    (0.55 * sq_a + 0.45 * sq_b) * r.square_level
                        + tri_a * r.tri_level
                        + harm * r.harmonic_level
                }
                GemKind::Aquamarine => {
                    // 3-voice lush detuned triangle + gentle square chorus
                    let tri_chorus = 0.55 * tri_a + 0.45 * tri_b;
                    sq_a * r.square_level + tri_chorus * r.tri_level + harm * r.harmonic_level
                }
                _ => {
                    (0.62 * sq_a + 0.38 * sq_b) * r.square_level
                        + tri_a * r.tri_level
                        + harm * r.harmonic_level
                }
            };

            // Warm subtle analog pre-filter saturation
            let driven = (osc * 0.48 * r.drive).tanh();

            // Key-tracked + velocity + envelope 24 dB/oct dual-stage resonant Low-Pass SVF
            let key_track = (base_freq / 261.63).powf(0.32).clamp(0.55, 2.6);
            let vel_bright = 0.65 + 0.65 * voice.velocity;
            let env_mult = 2.0f32.powf(r.filter_env_octaves * voice.filter_env * vel_bright);
            let cutoff = (r.cutoff_hz * key_track * env_mult).clamp(90.0, sr * 0.36);

            voice
                .lp_a
                .set_params(FilterMode::LowPass, cutoff, r.resonance, 0.0);
            let stage1 = voice.lp_a.process_sample(driven);
            voice.lp_b.set_params(
                FilterMode::LowPass,
                (cutoff * 1.18).clamp(110.0, sr * 0.38),
                (r.resonance * 0.68).max(0.707),
                0.0,
            );
            let filtered = voice.lp_b.process_sample(stage1);

            let amp = voice.env * (0.28 + 0.72 * voice.velocity) * 0.44;
            let y = filtered * amp;

            let pan_l = (0.5 * (1.0 - voice.pan)).sqrt();
            let pan_r = (0.5 * (1.0 + voice.pan)).sqrt();
            sum_l += y * pan_l;
            sum_r += y * pan_r;

            let band = ((voice.note as usize) % NUM_SPIRE_BANDS).min(NUM_SPIRE_BANDS - 1);
            let target = (voice.env * voice.velocity).min(1.0);
            if target > self.spire_glow[band] {
                self.spire_glow[band] += (target - self.spire_glow[band]) * 0.04;
            }
        }

        // Add brief procedural geode crack chime when randomized
        let (chime_l, chime_r) = self.chime.next_sample(sr);
        let dry_l = sum_l + chime_l;
        let dry_r = sum_r + chime_r;

        // Subtle crystalline stereo shimmer delay (decays cleanly to exact 0.0)
        self.shimmer_lfo = (self.shimmer_lfo + 0.42 * inv_sr).fract();
        let mod_s = (self.shimmer_lfo * TAU).sin();
        let d_l = (0.019 + 0.0024 * mod_s) * sr;
        let d_r = (0.027 - 0.0026 * mod_s) * sr;
        let tap_l = self.shimmer_l.read_linear(d_l);
        let tap_r = self.shimmer_r.read_linear(d_r);
        self.shimmer_lp_l += 0.22 * (tap_l - self.shimmer_lp_l);
        self.shimmer_lp_r += 0.22 * (tap_r - self.shimmer_lp_r);

        // Flush tiny denormals so idle noise floor is strictly 0.0
        if self.shimmer_lp_l.abs() < 1e-12 {
            self.shimmer_lp_l = 0.0;
        }
        if self.shimmer_lp_r.abs() < 1e-12 {
            self.shimmer_lp_r = 0.0;
        }

        let fb = 0.22 * r.stereo_shimmer;
        self.shimmer_l.write(dry_l + self.shimmer_lp_r * fb);
        self.shimmer_r.write(dry_r + self.shimmer_lp_l * fb);

        let wet = 0.28 * r.stereo_shimmer;
        let mut out_l = self.dc_l.process_sample(dry_l + self.shimmer_lp_l * wet);
        let mut out_r = self.dc_r.process_sample(dry_r + self.shimmer_lp_r * wet);

        // Soft master safety limiter
        out_l = (out_l * 1.15).tanh() * 0.88;
        out_r = (out_r * 1.15).tanh() * 0.88;

        if active_count == 0
            && !self.chime.active
            && out_l.abs() < 1e-6
            && out_r.abs() < 1e-6
        {
            out_l = 0.0;
            out_r = 0.0;
        }

        // Update smooth telemetry envelopes
        let inst = 0.5 * (out_l * out_l + out_r * out_r);
        let alpha = if inst > self.rms_env { 0.008 } else { 0.0005 };
        self.rms_env += alpha * (inst - self.rms_env);

        let glow_target = (self.rms_env.sqrt() * 2.8).min(1.0);
        let g_alpha = if glow_target > self.glow_env {
            0.012
        } else {
            0.0008
        };
        self.glow_env += g_alpha * (glow_target - self.glow_env);

        self.crack_flash *= (-inv_sr * 3.8).exp();
        if self.crack_flash < 1e-4 {
            self.crack_flash = 0.0;
        }

        let band_decay = (-inv_sr * 5.2).exp();
        for g in &mut self.spire_glow {
            *g *= band_decay;
            if *g < 1e-4 {
                *g = 0.0;
            }
        }

        (out_l, out_r)
    }

    pub fn telemetry(&self) -> GeodeTelemetry {
        let active_voices = self.voices.iter().filter(|v| v.active).count() as u32;
        GeodeTelemetry {
            output_rms: self.rms_env.sqrt(),
            active_voices,
            glow_energy: self.glow_env,
            pitch_norm: self.pitch_norm,
            crack_flash: self.crack_flash,
            spire_glow: self.spire_glow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_has_strict_zero_noise_floor() {
        let mut engine = GeodeEngine::new(44_100.0, DEFAULT_SEED);
        let mut peak = 0.0f32;
        for _ in 0..8_192 {
            let (l, r) = engine.render_sample();
            peak = peak.max(l.abs()).max(r.abs());
        }
        assert_eq!(peak, 0.0, "idle synth must output exact 0.0 silence");
    }

    #[test]
    fn midi_note_on_off_generates_smooth_audio_and_decays() {
        let mut engine = GeodeEngine::new(44_100.0, DEFAULT_SEED);
        engine.note_on(0, 60, 0.9);
        engine.note_on(0, 64, 0.85);
        engine.note_on(0, 67, 0.85);

        let mut energy = 0.0f32;
        let mut peak = 0.0f32;
        for _ in 0..16_000 {
            let (l, r) = engine.render_sample();
            assert!(l.is_finite() && r.is_finite());
            energy += l * l + r * r;
            peak = peak.max(l.abs()).max(r.abs());
        }
        let rms = (energy / 32_000.0).sqrt();
        assert!(rms > 0.05, "MIDI chord should produce clear audio, got rms={rms}");
        assert!(peak < 0.98, "master limiter should prevent clipping, got peak={peak}");

        engine.note_off(0, 60);
        engine.note_off(0, 64);
        engine.note_off(0, 67);
        for _ in 0..120_000 {
            let _ = engine.render_sample();
        }
        let (l, r) = engine.render_sample();
        assert!(l.abs() < 1e-4 && r.abs() < 1e-4, "released chord must decay cleanly");
    }

    #[test]
    fn randomization_covers_all_seven_rainbow_gems_deterministically() {
        let mut seen = [false; 7];
        let mut seed = DEFAULT_SEED;
        for i in 0..80 {
            let r1 = GeodeRecipe::from_seed(seed);
            let r2 = GeodeRecipe::from_seed(seed);
            assert_eq!(r1.gem, r2.gem);
            assert_eq!(r1.specimen_number, r2.specimen_number);
            assert!((r1.cutoff_hz - r2.cutoff_hz).abs() < 1e-6);
            let idx = GemKind::ALL.iter().position(|&g| g == r1.gem).unwrap();
            seen[idx] = true;
            seed = next_geode_seed(seed, i);
        }
        assert!(
            seen.iter().all(|&s| s),
            "all 7 rainbow gem types should be reachable by cracking: {seen:?}"
        );
    }

    #[test]
    fn low_pass_keeps_square_triangle_warm_not_harsh() {
        // Render 4096 samples of a low note and verify high-frequency energy (>8kHz) is well attenuated
        let mut engine = GeodeEngine::new(44_100.0, DEFAULT_SEED);
        engine.note_on(0, 48, 0.9);
        let mut prev = 0.0f32;
        let mut total_sq = 0.0f32;
        let mut diff_sq = 0.0f32;
        for _ in 0..12_000 {
            let (l, _) = engine.render_sample();
            total_sq += l * l;
            let d = l - prev;
            diff_sq += d * d;
            prev = l;
        }
        let hf_ratio = (diff_sq / total_sq.max(1e-9)).sqrt();
        assert!(
            hf_ratio < 0.65,
            "low-passed square/triangle should be smooth and warm, got hf_ratio={hf_ratio}"
        );
    }
}
