use std::f32::consts::PI;

use dsp_core::{
    AdsrParams, AnalogTexture, DcBlocker, DelayLine, FastRng, FilterMode, NoiseColor,
    NoiseGenerator, PolySynthEngine, SvfFilter, Waveform,
};

/// Minimal 3D vector for wireframe sphere geometry & angular velocity.
#[derive(Debug, Clone, Copy, Default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    #[inline]
    pub fn cross(self, rhs: Self) -> Self {
        Self::new(
            self.y * rhs.z - self.z * rhs.y,
            self.z * rhs.x - self.x * rhs.z,
            self.x * rhs.y - self.y * rhs.x,
        )
    }

    #[inline]
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    #[inline]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline]
    pub fn normalized(self) -> Self {
        let len = self.length();
        if len > 1e-6 {
            self.scale(1.0 / len)
        } else {
            Self::new(0.0, 1.0, 0.0)
        }
    }
}

/// Unit quaternion for smooth, gimbal-lock-free 3D sphere rotation.
#[derive(Debug, Clone, Copy)]
pub struct Quat {
    pub w: f32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Default for Quat {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Quat {
    pub const IDENTITY: Self = Self {
        w: 1.0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    pub fn from_axis_angle(axis: Vec3, angle_rad: f32) -> Self {
        let half = angle_rad * 0.5;
        let s = half.sin();
        let a = axis.normalized();
        Self {
            w: half.cos(),
            x: a.x * s,
            y: a.y * s,
            z: a.z * s,
        }
        .normalized()
    }

    /// Shortest-arc rotation quaternion mapping unit vector `from` to unit vector `to`.
    pub fn from_unit_vectors(from: Vec3, to: Vec3) -> Self {
        let f = from.normalized();
        let t = to.normalized();
        let dot = f.dot(t).clamp(-1.0, 1.0);
        if dot > 0.99999 {
            return Self::IDENTITY;
        }
        if dot < -0.99999 {
            let ortho = if f.x.abs() < 0.9 {
                Vec3::new(1.0, 0.0, 0.0).cross(f)
            } else {
                Vec3::new(0.0, 1.0, 0.0).cross(f)
            };
            return Self::from_axis_angle(ortho, PI);
        }
        let c = f.cross(t);
        Self {
            w: 1.0 + dot,
            x: c.x,
            y: c.y,
            z: c.z,
        }
        .normalized()
    }

    /// Extracts `(axis, angle_rad)` with `angle_rad >= 0`.
    pub fn to_axis_angle(self) -> (Vec3, f32) {
        let q = if self.w < 0.0 {
            Self {
                w: -self.w,
                x: -self.x,
                y: -self.y,
                z: -self.z,
            }
        } else {
            self
        }
        .normalized();
        let angle = 2.0 * q.w.clamp(-1.0, 1.0).acos();
        let s = (1.0 - q.w * q.w).max(0.0).sqrt();
        if s < 1e-5 {
            (Vec3::new(0.0, 1.0, 0.0), 0.0)
        } else {
            (Vec3::new(q.x / s, q.y / s, q.z / s), angle)
        }
    }

    #[inline]
    pub fn normalized(self) -> Self {
        let n = (self.w * self.w + self.x * self.x + self.y * self.y + self.z * self.z).sqrt();
        if n > 1e-6 {
            let inv = 1.0 / n;
            Self {
                w: self.w * inv,
                x: self.x * inv,
                y: self.y * inv,
                z: self.z * inv,
            }
        } else {
            Self::IDENTITY
        }
    }

    #[inline]
    pub fn mul(self, rhs: Self) -> Self {
        Self {
            w: self.w * rhs.w - self.x * rhs.x - self.y * rhs.y - self.z * rhs.z,
            x: self.w * rhs.x + self.x * rhs.w + self.y * rhs.z - self.z * rhs.y,
            y: self.w * rhs.y - self.x * rhs.z + self.y * rhs.w + self.z * rhs.x,
            z: self.w * rhs.z + self.x * rhs.y - self.y * rhs.x + self.z * rhs.w,
        }
    }

    #[inline]
    pub fn integrate_omega(self, omega: Vec3, dt: f32) -> Self {
        let speed = omega.length();
        let angle = speed * dt;
        if angle < 1e-7 {
            return self;
        }
        let dq = Self::from_axis_angle(omega, angle);
        dq.mul(self).normalized()
    }

    #[inline]
    pub fn rotate_vec3(self, v: Vec3) -> Vec3 {
        let qv = Vec3::new(self.x, self.y, self.z);
        let t = Vec3::new(
            2.0 * (qv.y * v.z - qv.z * v.y),
            2.0 * (qv.z * v.x - qv.x * v.z),
            2.0 * (qv.x * v.y - qv.y * v.x),
        );
        Vec3::new(
            v.x + self.w * t.x + (qv.y * t.z - qv.z * t.y),
            v.y + self.w * t.y + (qv.z * t.x - qv.x * t.z),
            v.z + self.w * t.z + (qv.x * t.y - qv.y * t.x),
        )
    }
}

/// The three clickable operating modes of OrbitArp (each with a distinct wireframe color).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OrbitMode {
    /// Mode 1 (Green): Free-spin arpeggio — spin speed sets continuous rate, angle sets contour.
    FreeArp = 0,
    /// Mode 2 (Cyan): BPM-synced arpeggio — spin speed steps through DAW BPM rhythmic subdivisions.
    BpmSync = 1,
    /// Mode 3 (Amber): Entropy mode — spin velocity acts directly as a 0..100% entropy control.
    Entropy = 2,
}

impl OrbitMode {
    pub const fn from_u8(v: u8) -> Self {
        match v % 3 {
            0 => Self::FreeArp,
            1 => Self::BpmSync,
            _ => Self::Entropy,
        }
    }

    pub const fn next(self) -> Self {
        Self::from_u8((self as u8) + 1)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FreeArp => "FREE ARP",
            Self::BpmSync => "BPM SYNC",
            Self::Entropy => "ENTROPY",
        }
    }
}

/// Rhythmic subdivision lookup for BPM Sync mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BpmDivision {
    pub label: &'static str,
    /// Steps per beat (quarter note = 1.0, eighth = 2.0, sixteenth = 4.0, etc.)
    pub steps_per_beat: f32,
}

pub const BPM_DIVISIONS: &[BpmDivision] = &[
    BpmDivision {
        label: "1/2",
        steps_per_beat: 0.5,
    },
    BpmDivision {
        label: "1/4",
        steps_per_beat: 1.0,
    },
    BpmDivision {
        label: "1/8",
        steps_per_beat: 2.0,
    },
    BpmDivision {
        label: "1/8T",
        steps_per_beat: 3.0,
    },
    BpmDivision {
        label: "1/16",
        steps_per_beat: 4.0,
    },
    BpmDivision {
        label: "1/16T",
        steps_per_beat: 6.0,
    },
    BpmDivision {
        label: "1/32",
        steps_per_beat: 8.0,
    },
];

pub fn speed_to_bpm_division_index(speed: f32) -> usize {
    if speed < 1.3 {
        0 // 1/2
    } else if speed < 2.6 {
        1 // 1/4
    } else if speed < 4.5 {
        2 // 1/8
    } else if speed < 7.0 {
        3 // 1/8T
    } else if speed < 10.5 {
        4 // 1/16
    } else if speed < 15.0 {
        5 // 1/16T
    } else {
        6 // 1/32
    }
}

/// Sample-accurate MIDI event emitted by [`OrbitArpEngine`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmittedNote {
    pub timing: u32,
    pub is_note_on: bool,
    pub note: u8,
    pub velocity: f32,
}

/// Pure-Rust 3D spinning-sphere arpeggiator + entropy engine.
///
/// Zero heap allocations during `process_block`.
pub struct OrbitArpEngine {
    sample_rate: f32,
    pub orientation: Quat,
    pub omega: Vec3,
    pub mode: OrbitMode,

    // Sequencer & telemetry
    phase: f32,
    step_cursor: i32,
    active_note: Option<u8>,
    note_gate_remaining: usize,
    last_triggered_note: u8,
    last_step_rate_hz: f32,
    last_division_idx: usize,
    last_entropy: f32,
    note_flash: f32,
    rng: FastRng,

    // Held external MIDI notes (holding keys overrides default C Minor 9 scale)
    held_midi: [bool; 128],
    held_count: usize,

    // Internal synth + organic tape/noise chain
    synth: PolySynthEngine,
    filter: SvfFilter,
    tape: AnalogTexture,
    noise_gen: NoiseGenerator,
    delay: DelayLine,
    delay_damp: SvfFilter,
    dc: DcBlocker,
}

impl OrbitArpEngine {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate.max(1.0);
        Self {
            sample_rate: sr,
            orientation: Quat::from_axis_angle(Vec3::new(1.0, 0.25, 0.0), 0.35),
            omega: Vec3::ZERO,
            mode: OrbitMode::FreeArp,
            phase: 0.0,
            step_cursor: 0,
            active_note: None,
            note_gate_remaining: 0,
            last_triggered_note: 48,
            last_step_rate_hz: 0.0,
            last_division_idx: 2,
            last_entropy: 0.0,
            note_flash: 0.0,
            rng: FastRng::new(0x0B17_A490_1234_5678),
            held_midi: [false; 128],
            held_count: 0,
            synth: PolySynthEngine::new(sr),
            filter: SvfFilter::new(sr, FilterMode::LowPass, 2_200.0, 1.5),
            tape: AnalogTexture::new(sr, 0x0B17_7A9E),
            noise_gen: NoiseGenerator::new(sr, 0x0B17_9015, NoiseColor::VinylCrackle),
            delay: DelayLine::from_ms(sr, 800.0),
            delay_damp: SvfFilter::new(sr, FilterMode::LowPass, 3_600.0, 0.707),
            dc: DcBlocker::new(sr, 15.0),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let sr = sample_rate.max(1.0);
        self.sample_rate = sr;
        self.synth.set_sample_rate(sr);
        self.filter.set_sample_rate(sr);
        self.tape = AnalogTexture::new(sr, 0x0B17_7A9E);
        self.noise_gen = NoiseGenerator::new(sr, 0x0B17_9015, NoiseColor::VinylCrackle);
        self.delay = DelayLine::from_ms(sr, 800.0);
        self.delay_damp.set_sample_rate(sr);
        self.dc = DcBlocker::new(sr, 15.0);
    }

    pub fn reset(&mut self) {
        self.omega = Vec3::ZERO;
        self.phase = 0.0;
        self.active_note = None;
        self.note_gate_remaining = 0;
        self.note_flash = 0.0;
        self.last_step_rate_hz = 0.0;
        self.last_entropy = 0.0;
        self.held_midi.fill(false);
        self.held_count = 0;
        self.synth.reset();
        self.filter.reset();
        self.tape.reset();
        self.noise_gen.reset();
        self.delay.reset();
        self.delay_damp.reset();
        self.dc.reset();
    }

    pub fn set_spin(&mut self, omega: Vec3) {
        let max_speed = 26.0f32;
        let len = omega.length();
        self.omega = if len > max_speed {
            omega.scale(max_speed / len)
        } else {
            omega
        };
    }

    pub fn stop_spin(&mut self) {
        self.omega = Vec3::ZERO;
    }

    pub fn midi_note_on(&mut self, note: u8) {
        let idx = (note & 0x7F) as usize;
        if !self.held_midi[idx] {
            self.held_midi[idx] = true;
            self.held_count += 1;
        }
    }

    pub fn midi_note_off(&mut self, note: u8) {
        let idx = (note & 0x7F) as usize;
        if self.held_midi[idx] {
            self.held_midi[idx] = false;
            self.held_count = self.held_count.saturating_sub(1);
        }
    }

    pub fn last_triggered_note(&self) -> u8 {
        self.last_triggered_note
    }

    pub fn last_step_rate_hz(&self) -> f32 {
        self.last_step_rate_hz
    }

    pub fn last_division_idx(&self) -> usize {
        self.last_division_idx
    }

    pub fn last_entropy(&self) -> f32 {
        self.last_entropy
    }

    pub fn note_flash(&self) -> f32 {
        self.note_flash
    }

    /// Processes one audio block with zero heap allocations.
    ///
    /// * `input_audio`: optional DAW track input (processed through analog entropy in Entropy mode)
    /// * `bpm`: DAW transport tempo (defaults to `120.0` when unavailable)
    /// * `is_holding`: true while the user is physically holding/grabbing the sphere (stops spin)
    pub fn process_block(
        &mut self,
        input_audio: &[f32],
        out_audio: &mut [f32],
        bpm: f32,
        is_holding: bool,
        out_events: &mut [EmittedNote],
    ) -> usize {
        let n = out_audio.len().min(input_audio.len());
        let dt_block = n as f32 / self.sample_rate;
        let safe_bpm = bpm.clamp(30.0, 300.0);
        let mut event_count = 0usize;

        // 1. Physical spin integration (spins indefinitely unless user holds/stops it)
        if !is_holding {
            let speed = self.omega.length();
            if speed > 0.02 {
                self.orientation = self.orientation.integrate_omega(self.omega, dt_block);
            } else {
                self.omega = Vec3::ZERO;
            }
        }

        // Smooth visual pulse decay
        self.note_flash *= (-dt_block / 0.16).exp();

        let speed = self.omega.length();
        let spinning = !is_holding && speed > 0.05;

        // 2. Compute mode-specific arpeggio rate & entropy level from spin speed + DAW BPM
        let (rate_hz, entropy) = match self.mode {
            OrbitMode::FreeArp => {
                let r = if spinning {
                    (speed * 1.45).clamp(0.4, 22.0)
                } else {
                    0.0
                };
                (r, 0.18)
            }
            OrbitMode::BpmSync => {
                let div_idx = speed_to_bpm_division_index(speed);
                self.last_division_idx = div_idx;
                let div = BPM_DIVISIONS[div_idx];
                let r = if spinning {
                    (safe_bpm / 60.0) * div.steps_per_beat
                } else {
                    0.0
                };
                (r, 0.12)
            }
            OrbitMode::Entropy => {
                // Spin velocity acts directly as a 0..100% entropy control!
                let ent = if spinning {
                    (speed / 12.0).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                // Steady BPM eighth-note pulse (deformed by entropy jitter) while spinning
                let r = if spinning {
                    (safe_bpm / 60.0) * 2.0
                } else {
                    0.0
                };
                (r, ent)
            }
        };

        self.last_step_rate_hz = rate_hz;
        self.last_entropy = entropy;

        // 3. Spin axis angle -> musical direction, tilt register, stride
        let axis = self.omega.normalized();
        let dir: i32 = if self.omega.y.abs() >= 0.15 {
            if self.omega.y >= 0.0 {
                1
            } else {
                -1
            }
        } else if self.omega.x >= 0.0 {
            1
        } else {
            -1
        };

        let tilt_norm = ((-axis.x).atan2((axis.y * axis.y + axis.z * axis.z).sqrt()) / (PI * 0.5))
            .clamp(-1.0, 1.0);
        let z_ratio = axis.z.abs();
        let stride: i32 = 1 + ((z_ratio * 2.2).round() as i32).clamp(0, 2);

        let mut pool = [0u8; 48];
        let pool_len = self.build_note_pool(tilt_norm, &mut pool);

        // Release active note immediately when caught/stopped
        if !spinning {
            if let Some(old) = self.active_note.take() {
                self.synth.note_off(0, old);
                if event_count < out_events.len() {
                    out_events[event_count] = EmittedNote {
                        timing: 0,
                        is_note_on: false,
                        note: old,
                        velocity: 0.0,
                    };
                    event_count += 1;
                }
            }
            self.note_gate_remaining = 0;
            self.phase = 0.0;
        }

        // 4. Tone & filter setup (adapts subtly per mode)
        let phase_inc = rate_hz / self.sample_rate;
        let adsr = AdsrParams {
            attack_s: 0.006,
            decay_s: 0.10,
            sustain: 0.65,
            release_s: match self.mode {
                OrbitMode::Entropy => 0.22 + entropy * 0.35,
                _ => 0.25,
            },
        };
        let waveform = match self.mode {
            OrbitMode::FreeArp => Waveform::Saw,
            OrbitMode::BpmSync => Waveform::Triangle,
            OrbitMode::Entropy => Waveform::Saw,
        };

        let base_cut = match self.mode {
            OrbitMode::FreeArp => 2_200.0 + (speed * 170.0).min(3_200.0) + tilt_norm * 1_400.0,
            OrbitMode::BpmSync => 2_600.0 + (speed * 150.0).min(3_000.0) + tilt_norm * 1_500.0,
            OrbitMode::Entropy => {
                let wander = self.rng.next_bipolar() * entropy * 1_200.0;
                1_800.0 + entropy * 2_400.0 + tilt_norm * 1_200.0 + wander
            }
        };
        let eff_cut = base_cut.clamp(120.0, 14_000.0);
        let q = match self.mode {
            OrbitMode::Entropy => 1.2 + entropy * 3.5,
            _ => 1.6,
        };
        self.filter.set_params(FilterMode::LowPass, eff_cut, q, 0.0);

        // Delay synced to dotted-eighth of DAW BPM!
        let echo_delay_samples = ((60.0 / safe_bpm) * 0.75 * self.sample_rate).clamp(64.0, 35_000.0);

        for i in 0..n {
            // Gate off check
            if self.note_gate_remaining > 0 {
                self.note_gate_remaining -= 1;
                if self.note_gate_remaining == 0 {
                    if let Some(old) = self.active_note.take() {
                        self.synth.note_off(0, old);
                        if event_count < out_events.len() {
                            out_events[event_count] = EmittedNote {
                                timing: i as u32,
                                is_note_on: false,
                                note: old,
                                velocity: 0.0,
                            };
                            event_count += 1;
                        }
                    }
                }
            }

            // Step arpeggio clock
            if spinning && pool_len > 0 {
                let trigger = self.phase == 0.0 || self.phase >= 1.0;
                if self.phase >= 1.0 {
                    self.phase -= 1.0;
                    // Entropy mode adds progressive timing chaos
                    let timing_jit = match self.mode {
                        OrbitMode::Entropy => self.rng.next_bipolar() * 0.35 * entropy,
                        _ => self.rng.next_bipolar() * 0.02,
                    };
                    self.phase = (self.phase + timing_jit).clamp(0.0, 0.65);
                }

                if trigger {
                    if let Some(old) = self.active_note.take() {
                        self.synth.note_off(0, old);
                        if event_count < out_events.len() {
                            out_events[event_count] = EmittedNote {
                                timing: i as u32,
                                is_note_on: false,
                                note: old,
                                velocity: 0.0,
                            };
                            event_count += 1;
                        }
                    }

                    // In Entropy mode, higher spin velocity introduces stochastic note leaps
                    let idx = if self.mode == OrbitMode::Entropy
                        && self.rng.next_f32_01() < entropy * 0.85
                    {
                        (self.rng.next_u64() as usize) % pool_len
                    } else {
                        self.step_cursor.rem_euclid(pool_len as i32) as usize
                    };
                    let mut note = pool[idx];
                    // Occasional octave/chromatic glitch at extreme entropy (>70%)
                    if self.mode == OrbitMode::Entropy && entropy > 0.7 && self.rng.next_f32_01() < (entropy - 0.65) {
                        let shift = if self.rng.next_u64() & 1 == 0 { 12 } else { -12 };
                        note = (note as i16 + shift).clamp(24, 108) as u8;
                    }
                    self.step_cursor = (self.step_cursor + dir * stride).rem_euclid(pool_len as i32);

                    let base_vel = (0.50 + (speed / 14.0).min(0.42)).clamp(0.35, 0.94);
                    let vel_jit = self.rng.next_bipolar() * (0.08 + entropy * 0.35);
                    let vel = (base_vel + vel_jit).clamp(0.18, 1.0);

                    self.active_note = Some(note);
                    self.last_triggered_note = note;
                    self.note_flash = 1.0;

                    let gate_frac = if self.mode == OrbitMode::Entropy {
                        (0.65 + self.rng.next_bipolar() * 0.4 * entropy).clamp(0.15, 0.95)
                    } else {
                        0.65
                    };
                    let step_samples = (self.sample_rate / rate_hz.max(0.1)) as usize;
                    self.note_gate_remaining = ((step_samples as f32 * gate_frac) as usize).max(32);

                    self.synth.note_on(0, note, vel);
                    if event_count < out_events.len() {
                        out_events[event_count] = EmittedNote {
                            timing: i as u32,
                            is_note_on: true,
                            note,
                            velocity: vel,
                        };
                        event_count += 1;
                    }
                }

                self.phase += phase_inc;
                if self.phase == 0.0 {
                    self.phase = phase_inc;
                }
            }

            // Render synth + optional incoming DAW audio + analog entropy + BPM echo
            let raw_synth = self.synth.render_sample(waveform, adsr, 16_000.0, 1.1);
            let filt = self.filter.process_sample(raw_synth) + input_audio[i];

            let textured = match self.mode {
                OrbitMode::Entropy => {
                    let tape_out = self.tape.process_sample(
                        filt,
                        entropy * 0.95, // Wow & flutter
                        entropy * 0.80, // Signal-reactive tape hiss
                        entropy * 0.75, // Vinyl dust/crackle
                        entropy * 0.70, // Magnetic saturation warmth
                    );
                    let extra_noise = if spinning {
                        self.noise_gen.next_sample(entropy) * entropy * 0.14
                    } else {
                        0.0
                    };
                    tape_out + extra_noise
                }
                _ => self.tape.process_sample(filt, 0.08, 0.06, 0.0, 0.18),
            };

            let delayed = self.delay.read_cubic(echo_delay_samples);
            let damped = self.delay_damp.process_sample(delayed);
            self.delay.write((textured + damped * 0.40).clamp(-2.0, 2.0));

            let echo_mix = 0.24;
            let out = (textured * (1.0 - echo_mix * 0.3) + delayed * echo_mix) * 0.85;
            out_audio[i] = self.dc.process_sample(out).tanh();
        }

        event_count
    }

    fn build_note_pool(&self, tilt_norm: f32, pool: &mut [u8; 48]) -> usize {
        let octaves = 2u8;
        let mut len = 0usize;

        if self.held_count > 0 {
            for oct in 0..octaves {
                for note in 0..128u8 {
                    if self.held_midi[note as usize] {
                        let candidate = note as i16 + (oct as i16 * 12);
                        if (0..=127).contains(&candidate) && len < pool.len() {
                            pool[len] = candidate as u8;
                            len += 1;
                        }
                    }
                }
            }
            return len;
        }

        // Default lush C Minor 9 chord/scale shifted smoothly by 3D tilt angle
        const INTERVALS: &[u8] = &[0, 3, 7, 10, 14];
        let tilt_semitones = (tilt_norm * 10.0).round() as i16;
        let base_root = (48i16 + tilt_semitones).clamp(24, 96);

        for oct in 0..octaves {
            for &semi in INTERVALS {
                let candidate = base_root + (oct as i16 * 12) + semi as i16;
                if (0..=127).contains(&candidate) && len < pool.len() {
                    pool[len] = candidate as u8;
                    len += 1;
                }
            }
        }
        len
    }
}

pub fn midi_note_name(note: u8) -> &'static str {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    NAMES[(note % 12) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spins_indefinitely_until_held_or_stopped() {
        let mut engine = OrbitArpEngine::new(48_000.0);
        engine.set_spin(Vec3::new(0.4, 3.5, 0.2));
        let initial_speed = engine.omega.length();

        let input = vec![0.0f32; 512];
        let mut audio = vec![0.0f32; 512];
        let mut events = [EmittedNote {
            timing: 0,
            is_note_on: false,
            note: 0,
            velocity: 0.0,
        }; 32];

        for _ in 0..80 {
            engine.process_block(&input, &mut audio, 120.0, false, &mut events);
        }
        assert!((engine.omega.length() - initial_speed).abs() < 1e-4);

        // Holding/stopping releases any active note cleanly
        engine.stop_spin();
        let c = engine.process_block(&input, &mut audio, 120.0, true, &mut events);
        assert!(engine.omega.length() == 0.0);
        assert!(c <= events.len());
    }

    #[test]
    fn bpm_sync_mode_locks_rate_to_daw_bpm_subdivisions() {
        let mut engine = OrbitArpEngine::new(48_000.0);
        engine.mode = OrbitMode::BpmSync;

        let input = vec![0.0f32; 256];
        let mut audio = vec![0.0f32; 256];
        let mut events = [EmittedNote {
            timing: 0,
            is_note_on: false,
            note: 0,
            velocity: 0.0,
        }; 16];

        // Slow spin -> 1/4 note at 120 BPM = 2.0 Hz
        engine.set_spin(Vec3::new(0.0, 2.0, 0.0));
        engine.process_block(&input, &mut audio, 120.0, false, &mut events);
        assert_eq!(BPM_DIVISIONS[engine.last_division_idx()].label, "1/4");
        assert!((engine.last_step_rate_hz() - 2.0).abs() < 1e-4);

        // Faster spin -> 1/16 note at 150 BPM = (150/60)*4 = 10.0 Hz
        engine.set_spin(Vec3::new(0.0, 9.0, 0.0));
        engine.process_block(&input, &mut audio, 150.0, false, &mut events);
        assert_eq!(BPM_DIVISIONS[engine.last_division_idx()].label, "1/16");
        assert!((engine.last_step_rate_hz() - 10.0).abs() < 1e-4);
    }

    #[test]
    fn entropy_mode_scales_entropy_with_spin_velocity() {
        let mut engine = OrbitArpEngine::new(48_000.0);
        engine.mode = OrbitMode::Entropy;

        let input = vec![0.0f32; 256];
        let mut audio = vec![0.0f32; 256];
        let mut events = [EmittedNote {
            timing: 0,
            is_note_on: false,
            note: 0,
            velocity: 0.0,
        }; 16];

        engine.set_spin(Vec3::new(0.0, 2.4, 0.0));
        engine.process_block(&input, &mut audio, 120.0, false, &mut events);
        let low_ent = engine.last_entropy();

        engine.set_spin(Vec3::new(0.0, 12.0, 0.0));
        engine.process_block(&input, &mut audio, 120.0, false, &mut events);
        let high_ent = engine.last_entropy();

        assert!(low_ent > 0.15 && low_ent < 0.25);
        assert!((high_ent - 1.0).abs() < 1e-4);
    }
}
