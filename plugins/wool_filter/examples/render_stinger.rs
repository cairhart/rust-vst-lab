use std::f32::consts::PI;
use std::fs::File;
use std::io::{self, BufWriter, Write};

use dsp_core::{midi_note_to_freq, DcBlocker, DelayLine, FastRng, FilterMode, SvfFilter};
use wool_filter::engine::{WoolConfig, WoolEngine, NUM_MODES};
use wool_filter::fonts::{TextAlign, WoolTypeface, WoolWeight};
use wool_filter::wool_render::{
    generate_wooly_knob_rgba, hz_to_grid_u, WoolRenderer, FREQ_GRID_HZ, KNOB_TEX_SIZE, STAGE_H,
    STAGE_W,
};

// 9:16 Vertical Reel Ratio (1080x1920 @ 60fps)
const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const FPS: usize = 60;
const DURATION_S: usize = 16;
const TOTAL_FRAMES: usize = FPS * DURATION_S;
const SAMPLE_RATE: f32 = 44_100.0;
const SAMPLES_PER_FRAME: usize = 44_100 / FPS; // Exact 735 samples/frame @ 44.1 kHz!

/// 6-voice Karplus-Strong physical-modeling electric guitar voice (chimey Telecaster/Strat pick + sustain).
struct GuitarString {
    delay: DelayLine,
    damp_lp: SvfFilter,
    prev_out: f32,
    delay_samples: f32,
    feedback: f32,
    active: bool,
    energy: f32,
    age: u64,
}

impl GuitarString {
    fn new(sr: f32) -> Self {
        Self {
            delay: DelayLine::from_ms(sr, 30.0),
            damp_lp: SvfFilter::new(sr, FilterMode::LowPass, 5_600.0, 0.707),
            prev_out: 0.0,
            delay_samples: 200.0,
            feedback: 0.992,
            active: false,
            energy: 0.0,
            age: 0,
        }
    }

    fn pluck(&mut self, sr: f32, midi_note: u8, velocity: f32, rng: &mut FastRng, age: u64) {
        let freq = midi_note_to_freq(midi_note).clamp(75.0, 1_800.0);
        // Slight fractional tuning offset for realistic string latency
        let period = (sr / freq - 0.5).clamp(16.0, sr * 0.025);
        self.delay.reset();
        self.damp_lp.reset();
        self.prev_out = 0.0;
        self.delay_samples = period;
        // High notes decay a bit faster than low strings, just like real wound/plain steel strings
        self.feedback = (0.9965 - (freq / 2200.0) * 0.006).clamp(0.985, 0.997);
        self.damp_lp
            .set_params(FilterMode::LowPass, (4_600.0 + freq * 2.2).min(9_500.0), 0.707, 0.0);
        self.active = true;
        self.energy = velocity;
        self.age = age;

        // Pre-fill 1 period with pick-position comb-filtered noise burst (gives real electric guitar twang!)
        let n = period.ceil() as usize;
        let pick_offset = ((n as f32) * 0.19).round().max(2.0) as usize;
        let mut exc = vec![0.0f32; n];
        let mut lp = 0.0f32;
        for i in 0..n {
            let raw = rng.next_bipolar();
            lp = lp * 0.45 + raw * 0.55;
            exc[i] = lp * velocity * 0.92;
        }
        // Pick-position comb cancellation (1 - z^-k) + warm bridge body
        for i in (pick_offset..n).rev() {
            exc[i] -= exc[i - pick_offset] * 0.62;
        }
        // Write burst into the delay line
        for &s in &exc {
            self.delay.write(s);
        }
    }

    #[inline]
    fn render_sample(&mut self) -> f32 {
        if !self.active {
            return 0.0;
        }
        let d = self.delay.read_cubic(self.delay_samples);
        // Classic bright Karplus-Strong bridge damping blend
        let avg = 0.62 * d + 0.38 * self.prev_out;
        self.prev_out = d;
        let filtered = self.damp_lp.process_sample(avg) * self.feedback;
        self.delay.write(filtered);
        self.energy = self.energy * 0.9992 + d.abs() * 0.0008;
        if self.energy < 1e-4 {
            self.active = false;
        }
        d
    }
}

/// Three-guitar physical-modeling ensemble matching Radiohead's "Airbag" opening score (86 BPM, 4/4):
/// - Jonny Greenwood: monophonic low-E distortion guitar (ShredMaster crunch, left-center)
/// - Thom Yorke: 3-string "let ring" clean Jazzmaster arpeggio (right-center)
/// - Ed O'Brien: high-register 12-string counter-melody entering at Measure 4 with subtle delay
struct MidiElectricGuitar {
    sr: f32,
    jonny: GuitarString,
    thom_strings: [GuitarString; 4],
    next_thom: usize,
    ed: GuitarString,
    next_age: u64,
    rng: FastRng,
    // Jonny's ShredMaster crunch chain
    jonny_hp: SvfFilter,
    jonny_mid: SvfFilter,
    jonny_cab: SvfFilter,
    // Thom's bright bridge-pickup Jazzmaster chain
    thom_hp: SvfFilter,
    thom_chime: SvfFilter,
    thom_cab: SvfFilter,
    // Ed's delayed Rickenbacker shimmer
    ed_hp: SvfFilter,
    ed_delay: DelayLine,
    dc_l: DcBlocker,
    dc_r: DcBlocker,
    room_l: DelayLine,
    room_r: DelayLine,
}

#[derive(Clone, Copy)]
enum GuitarTrack {
    JonnyFuzz,
    ThomClean,
    EdShimmer,
}

impl MidiElectricGuitar {
    fn new(sr: f32) -> Self {
        let mut jonny_mid = SvfFilter::new(sr, FilterMode::Peak, 920.0, 1.0);
        jonny_mid.set_params(FilterMode::Peak, 920.0, 1.0, 5.5);
        let mut thom_chime = SvfFilter::new(sr, FilterMode::Peak, 2_400.0, 0.9);
        thom_chime.set_params(FilterMode::Peak, 2_400.0, 0.9, 4.0);

        Self {
            sr,
            jonny: GuitarString::new(sr),
            thom_strings: std::array::from_fn(|_| GuitarString::new(sr)),
            next_thom: 0,
            ed: GuitarString::new(sr),
            next_age: 1,
            rng: FastRng::new(0xA18B_A697_6017_A401),
            jonny_hp: SvfFilter::new(sr, FilterMode::HighPass, 72.0, 0.707),
            jonny_mid,
            jonny_cab: SvfFilter::new(sr, FilterMode::LowPass, 3_600.0, 0.85),
            thom_hp: SvfFilter::new(sr, FilterMode::HighPass, 105.0, 0.707),
            thom_chime,
            thom_cab: SvfFilter::new(sr, FilterMode::LowPass, 5_600.0, 0.75),
            ed_hp: SvfFilter::new(sr, FilterMode::HighPass, 260.0, 0.707),
            ed_delay: DelayLine::from_ms(sr, 400.0),
            dc_l: DcBlocker::new(sr, 22.0),
            dc_r: DcBlocker::new(sr, 22.0),
            room_l: DelayLine::from_ms(sr, 45.0),
            room_r: DelayLine::from_ms(sr, 55.0),
        }
    }

    fn note_on(&mut self, track: GuitarTrack, midi_note: u8, velocity: f32) {
        let age = self.next_age;
        self.next_age += 1;
        match track {
            GuitarTrack::JonnyFuzz => {
                // Monophonic single-string low E (cleanly chokes previous fret on slide/pick!)
                self.jonny
                    .pluck(self.sr, midi_note, velocity, &mut self.rng, age);
            }
            GuitarTrack::ThomClean => {
                // "Let ring" across strings (bass + D7 + G9 ring together!)
                let idx = self.next_thom % self.thom_strings.len();
                self.next_thom += 1;
                self.thom_strings[idx].pluck(self.sr, midi_note, velocity, &mut self.rng, age);
            }
            GuitarTrack::EdShimmer => {
                self.ed
                    .pluck(self.sr, midi_note, velocity, &mut self.rng, age);
            }
        }
    }

    #[inline]
    fn render_stereo(&mut self) -> [f32; 2] {
        // 1. Jonny's gritty low-E ShredMaster fuzz guitar
        let j_raw = self.jonny.render_sample();
        let j_pre = self.jonny_mid.process_sample(self.jonny_hp.process_sample(j_raw));
        let j_drv = ((j_pre * 4.4 + 0.22).tanh() - 0.22_f32.tanh()) * 0.62;
        let jonny = self.jonny_cab.process_sample(j_drv);

        // 2. Thom's crisp clean Fender Jazzmaster arpeggio (bridge pickup chime)
        let mut t_raw = 0.0f32;
        for s in &mut self.thom_strings {
            t_raw += s.render_sample();
        }
        let t_pre = self.thom_chime.process_sample(self.thom_hp.process_sample(t_raw));
        let thom = self.thom_cab.process_sample((t_pre * 1.35).tanh() * 0.72);

        // 3. Ed's delayed high-register Rickenbacker line (dotted-8th / 348ms BOSS DD-5 style echo)
        let e_raw = self.ed_hp.process_sample(self.ed.render_sample());
        let e_echo = self.ed_delay.read_cubic(0.348 * self.sr);
        self.ed_delay.write(e_raw + e_echo * 0.34);
        let ed = (e_raw * 0.42 + e_echo * 0.26).tanh();

        // Stereo placement + subtle live room reflections
        let mix_l = self.dc_l.process_sample(jonny * 0.84 + thom * 0.56 + ed * 0.38);
        let mix_r = self.dc_r.process_sample(jonny * 0.66 + thom * 0.80 + ed * 0.64);

        let rl = self.room_l.read_cubic(0.014 * self.sr);
        let rr = self.room_r.read_cubic(0.022 * self.sr);
        self.room_l.write(mix_l + rr * 0.16);
        self.room_r.write(mix_r + rl * 0.16);

        let l = (mix_l * 0.90 + rl * 0.20).clamp(-0.98, 0.98);
        let r = (mix_r * 0.90 + rr * 0.20).clamp(-0.98, 0.98);
        [l, r]
    }
}

/// Literal transcription of Measures 1–6 (plus 8th-note pickup bar) from the Songsterr score
/// for Radiohead's "Airbag" (OK Computer, ♩ = 86 BPM, 4/4 time):
///
/// - Jonny Greenwood (Low E string, E2 = MIDI 40):
///     Pickup (4&): E2 (0)
///     Bar 1: F2 (1) [1.5b]  -> C3 (8) [1.5b]  -> B2 (7) [1.0b]
///     Bar 2: C#3 (9) [1.5b] -> A2 (5) [1.5b]  -> E2 (0) [1.0b]
///     Bar 3: F2 (1) [1.5b]  -> C3 (8) [1.5b]  -> B2 (7) [1.0b]
///     Bar 4: A2 (5) [1.5b]  -> C#3 (9) [1.5b] -> E3 (12) [1.0b]
///     Bar 5: F3 (13) [1.5b] -> C3 (8) [1.5b]  -> B2 (7) [1.0b]
///     Bar 6: C#3 (9) [1.5b] -> A2 (5) [1.5b]  -> E2 (0) [1.0b]
///
/// - Thom Yorke (Clean Jazzmaster "let ring", E A D G A E tuning):
///     Every bar hits bass root on 1, 2&, 4 with the signature 16th-note syncopated D7 (A3=57) -> G9 (E4=64):
///       Beat 1: root (8th), 1&: A3 (16th), 1a: E4 (16th tied across Beat 2)
///       Beat 2&: root (8th), 3: A3 (16th), 3e: E4 (dotted 8th)
///       Beat 4: root (8th), 4&: A3 (16th), 4a: E4 (16th)
///
/// - Ed O'Brien (12-string counter-melody entering at Measure 4 on D string frets 14-12-11-12-11 = E4-D4-C#4).
fn build_guitar_midi_events() -> Vec<(f32, GuitarTrack, u8, f32)> {
    // 86 BPM exact from score: 1 beat = 0.69767s, 1 bar = 2.7907s
    let beat_s = 60.0 / 86.0;
    // Start pickup (4&) at t = 0.04s so Measure 1 Beat 1 lands cleanly at t = 0.39s
    let bar1_start_beats = 0.5f32;
    let t0_offset = 0.04f32;

    let mut events: Vec<(f32, GuitarTrack, u8, f32)> = Vec::new();
    let mut push_beat = |beat_from_bar1: f32, track: GuitarTrack, note: u8, vel: f32| {
        let t = t0_offset + (bar1_start_beats + beat_from_bar1) * beat_s;
        if t >= 0.0 && t < DURATION_S as f32 - 0.25 {
            events.push((t, track, note, vel));
        }
    };

    // 1. Jonny Greenwood's low-E distortion riff (Pickup + Measures 1..6)
    // Pickup bar beat 4& (-0.5 beats before Measure 1)
    push_beat(-0.5, GuitarTrack::JonnyFuzz, 40, 0.88); // E2 (fret 0)

    // (measure_index_0_based, [beat_1_fret, beat_2and_fret, beat_4_fret])
    let jonny_bars: &[(usize, [u8; 3])] = &[
        (0, [1, 8, 7]),   // Measure 1: F2 -> C3 -> B2
        (1, [9, 5, 0]),   // Measure 2: C#3 -> A2 -> E2
        (2, [1, 8, 7]),   // Measure 3: F2 -> C3 -> B2
        (3, [5, 9, 12]),  // Measure 4: A2 -> C#3 -> E3
        (4, [13, 8, 7]),  // Measure 5: F3 -> C3 -> B2
        (5, [9, 5, 0]),   // Measure 6: C#3 -> A2 -> E2
    ];
    for &(bar, [f1, f2, f3]) in jonny_bars {
        let b = (bar * 4) as f32;
        push_beat(b + 0.0, GuitarTrack::JonnyFuzz, 40 + f1, 0.96); // Beat 1 (dotted quarter)
        push_beat(b + 1.5, GuitarTrack::JonnyFuzz, 40 + f2, 0.94); // Beat 2& (dotted quarter)
        push_beat(b + 3.0, GuitarTrack::JonnyFuzz, 40 + f3, 0.90); // Beat 4 (quarter)
    }

    // 2. Thom Yorke's clean Jazzmaster arpeggio (Measures 1..6, exact 16th-note syncopation!)
    // Odd measures (1, 3, 5): roots = A-str fret 8 (F3=53), E-str fret 8 (C3=48), E-str fret 7 (B2=47)
    // Even measures (2, 4, 6): roots = E-str fret 9 (C#3=49), open A (A2=45), A-str fret 7 (E3=52)
    for bar in 0..6usize {
        let b = (bar * 4) as f32;
        let (r1, r2, r3) = if bar % 2 == 0 {
            (53u8, 48u8, 47u8) // Fmaj7 -> C6 -> B7sus4
        } else {
            (49u8, 45u8, 52u8) // A/C# -> A5 -> Esus4
        };
        // Beat 1: root (8th), 1&: D7 (A3=57, 16th), 1a: G9 (E4=64, 16th tied across Beat 2)
        push_beat(b + 0.00, GuitarTrack::ThomClean, r1, 0.86);
        push_beat(b + 0.50, GuitarTrack::ThomClean, 57, 0.78);
        push_beat(b + 0.75, GuitarTrack::ThomClean, 64, 0.88);
        // Beat 2&: root (8th), 3: D7 (A3=57, 16th), 3e: G9 (E4=64, dotted 8th)
        push_beat(b + 1.50, GuitarTrack::ThomClean, r2, 0.84);
        push_beat(b + 2.00, GuitarTrack::ThomClean, 57, 0.78);
        push_beat(b + 2.25, GuitarTrack::ThomClean, 64, 0.88);
        // Beat 4: root (8th), 4&: D7 (A3=57, 16th), 4a: G9 (E4=64, 16th)
        push_beat(b + 3.00, GuitarTrack::ThomClean, r3, 0.84);
        push_beat(b + 3.50, GuitarTrack::ThomClean, 57, 0.76);
        push_beat(b + 3.75, GuitarTrack::ThomClean, 64, 0.84);
    }

    // 3. Ed O'Brien's 12-string counter-melody entering at Measure 4 (D string = D3=50 + frets 14,12,11)
    let ed_bar: &[(f32, u8)] = &[
        (0.00, 64), // 1   : fret 14 (E4)
        (0.25, 62), // 1e  : fret 12 (D4)
        (0.50, 61), // 1&  : fret 11 (C#4)
        (0.75, 62), // 1a  : fret 12 (D4)
        (1.00, 61), // 2   : fret 11 (C#4, 8th)
        (1.50, 64), // 2&  : fret 14 (E4)
        (1.75, 62), // 2a  : fret 12 (D4)
        (2.00, 61), // 3   : fret 11 (C#4)
        (2.25, 62), // 3e  : fret 12 (D4)
        (2.50, 61), // 3&  : fret 11 (C#4, 8th)
        (3.00, 64), // 4   : fret 14 (E4)
        (3.25, 62), // 4e  : fret 12 (D4)
        (3.50, 61), // 4&  : fret 11 (C#4)
        (3.75, 62), // 4a  : fret 12 (D4)
    ];
    for bar in 3..6usize {
        let b = (bar * 4) as f32;
        for &(sub, note) in ed_bar {
            push_beat(b + sub, GuitarTrack::EdShimmer, note, 0.74);
        }
    }

    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    events
}

fn ease_in_out(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Choreographed 16-second Wooly knob automation:
/// - 0.0..2.8s: Dry crisp MIDI guitar intro (`Length = 0%`)
/// - 2.8..6.8s: Slide `Length (Mix)` from `0% -> 100%` (wool yarn stretches wide across the grid!)
/// - 6.8..11.6s: Crank `Thickness` from `16% -> 95%` (2-ply yarn swells into heavy plush fuzzy wool!)
/// - 11.6..16.0s: Sweep `High Pass` `20 Hz -> 950 Hz -> 220 Hz` across the nonlinear frequency grid!
fn wool_params_at(t: f32) -> (f32, f32, f32) {
    let length = if t < 2.8 {
        0.0
    } else if t < 6.8 {
        ease_in_out((t - 2.8) / 4.0)
    } else {
        1.0
    };

    let thickness = if t < 6.8 {
        0.18
    } else if t < 11.6 {
        0.18 + ease_in_out((t - 6.8) / 4.8) * 0.77
    } else {
        0.95 - ease_in_out((t - 11.6) / 4.4) * 0.10
    };

    let high_pass_hz = if t < 11.6 {
        20.0
    } else if t < 14.0 {
        let u = ease_in_out((t - 11.6) / 2.4);
        20.0 * (950.0_f32 / 20.0).powf(u)
    } else {
        let u = ease_in_out((t - 14.0) / 2.0);
        950.0 * (220.0_f32 / 950.0).powf(u)
    };

    (high_pass_hz, thickness, length)
}

struct ReelFrame {
    linen_bg: Vec<[f32; 3]>,
    knob_rgba: Vec<u8>,
    typeface: WoolTypeface,
    rgb: Vec<[f32; 3]>,
    bgra: Vec<u8>,
}

impl ReelFrame {
    fn new() -> Self {
        let mut linen_bg = vec![[0.0f32; 3]; WIDTH * HEIGHT];
        for py in 0..HEIGHT {
            let ny = (py as f32 / HEIGHT as f32) - 0.5;
            for px in 0..WIDTH {
                let nx = (px as f32 / WIDTH as f32) - 0.5;
                let vig = 1.0 - (nx * nx * 0.16 + ny * ny * 0.18);
                let warp = (hash01(((px / 2) as u32).wrapping_mul(37) ^ ((py / 30) as u32).wrapping_mul(911)) - 0.5) * 6.0;
                let weft = (hash01(((px / 34) as u32).wrapping_mul(73) ^ ((py / 2) as u32).wrapping_mul(613)) - 0.5) * 6.0;
                let cross = if ((px + py) & 1) == 0 { 2.2 } else { -2.2 };
                let r = (233.0 * vig + warp + weft + cross).clamp(0.0, 255.0);
                let g = (228.0 * vig + warp + weft + cross).clamp(0.0, 255.0);
                let b = (216.0 * vig + warp + weft + cross).clamp(0.0, 255.0);
                linen_bg[py * WIDTH + px] = [r, g, b];
            }
        }

        // Subtle brushed-aluminum vertical Reel border (8 px frame)
        for py in 0..HEIGHT {
            for px in 0..WIDTH {
                let edge = px.min(WIDTH - 1 - px).min(py).min(HEIGHT - 1 - py);
                if edge < 8 {
                    let shade = 186.0 + (edge as f32 / 8.0) * 24.0;
                    linen_bg[py * WIDTH + px] = [shade, shade - 2.0, shade - 6.0];
                } else if edge == 8 || edge == 9 {
                    linen_bg[py * WIDTH + px] = [156.0, 152.0, 144.0];
                }
            }
        }

        let rgb = linen_bg.clone();
        Self {
            linen_bg,
            knob_rgba: generate_wooly_knob_rgba(),
            typeface: WoolTypeface::new(),
            rgb,
            bgra: vec![0u8; WIDTH * HEIGHT * 4],
        }
    }

    fn reset_linen(&mut self) {
        self.rgb.copy_from_slice(&self.linen_bg);
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, col: [f32; 3], alpha: f32) {
        if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 || alpha <= 0.002 {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let p = &mut self.rgb[y as usize * WIDTH + x as usize];
        let inv = 1.0 - a;
        p[0] = p[0] * inv + col[0] * a;
        p[1] = p[1] * inv + col[1] * a;
        p[2] = p[2] * inv + col[2] * a;
    }

    fn blit_stage(&mut self, stage_rgba: &[u8], dst_x: f32, dst_y: f32, dst_w: f32, dst_h: f32) {
        let min_x = (dst_x.floor() as i32).max(0);
        let max_x = ((dst_x + dst_w).ceil() as i32).min(WIDTH as i32 - 1);
        let min_y = (dst_y.floor() as i32).max(0);
        let max_y = ((dst_y + dst_h).ceil() as i32).min(HEIGHT as i32 - 1);
        let inv_w = (STAGE_W - 1) as f32 / dst_w.max(1.0);
        let inv_h = (STAGE_H - 1) as f32 / dst_h.max(1.0);

        for py in min_y..=max_y {
            let fy = ((py as f32 - dst_y) * inv_h).clamp(0.0, (STAGE_H - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(STAGE_H - 1);
            let ty = fy - y0 as f32;
            for px in min_x..=max_x {
                let fx = ((px as f32 - dst_x) * inv_w).clamp(0.0, (STAGE_W - 1) as f32);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(STAGE_W - 1);
                let tx = fx - x0 as f32;

                let o00 = (y0 * STAGE_W + x0) * 4;
                let o10 = (y0 * STAGE_W + x1) * 4;
                let o01 = (y1 * STAGE_W + x0) * 4;
                let o11 = (y1 * STAGE_W + x1) * 4;

                let mut out = [0.0f32; 3];
                for c in 0..3 {
                    let top = stage_rgba[o00 + c] as f32
                        + (stage_rgba[o10 + c] as f32 - stage_rgba[o00 + c] as f32) * tx;
                    let bot = stage_rgba[o01 + c] as f32
                        + (stage_rgba[o11 + c] as f32 - stage_rgba[o01 + c] as f32) * tx;
                    out[c] = top + (bot - top) * ty;
                }
                self.rgb[py as usize * WIDTH + px as usize] = out;
            }
        }
    }

    fn draw_line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, col: [f32; 3], width: f32, alpha: f32) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        if len_sq < 1e-4 {
            return;
        }
        let hw = width * 0.5;
        let pad = hw.ceil() as i32 + 2;
        let min_x = (x0.min(x1).floor() as i32 - pad).max(0);
        let max_x = (x0.max(x1).ceil() as i32 + pad).min(WIDTH as i32 - 1);
        let min_y = (y0.min(y1).floor() as i32 - pad).max(0);
        let max_y = (y0.max(y1).ceil() as i32 + pad).min(HEIGHT as i32 - 1);
        let inv_len_sq = 1.0 / len_sq;
        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let t = (((fx - x0) * dx + (fy - y0) * dy) * inv_len_sq).clamp(0.0, 1.0);
                let cx = x0 + t * dx;
                let cy = y0 + t * dy;
                let d = ((fx - cx) * (fx - cx) + (fy - cy) * (fy - cy)).sqrt();
                let cov = (hw + 0.75 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, col, cov * alpha);
                }
            }
        }
    }

    fn draw_rect_stroke(&mut self, x: f32, y: f32, w: f32, h: f32, col: [f32; 3], lw: f32, alpha: f32) {
        self.draw_line(x, y, x + w, y, col, lw, alpha);
        self.draw_line(x, y + h, x + w, y + h, col, lw, alpha);
        self.draw_line(x, y, x, y + h, col, lw, alpha);
        self.draw_line(x + w, y, x + w, y + h, col, lw, alpha);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        weight: WoolWeight,
        text: &str,
        x: f32,
        y: f32,
        px_size: f32,
        tracking_px: f32,
        align: TextAlign,
        col: [f32; 3],
        alpha: f32,
    ) {
        let rgb = &mut self.rgb;
        self.typeface
            .draw_text(weight, text, x, y, px_size, tracking_px, align, |px, py, cov| {
                if px < 0 || py < 0 || px >= WIDTH as i32 || py >= HEIGHT as i32 {
                    return;
                }
                let a = (cov * alpha).clamp(0.0, 1.0);
                if a <= 0.002 {
                    return;
                }
                let p = &mut rgb[py as usize * WIDTH + px as usize];
                let inv = 1.0 - a;
                p[0] = p[0] * inv + col[0] * a;
                p[1] = p[1] * inv + col[1] * a;
                p[2] = p[2] * inv + col[2] * a;
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_wooly_knob(
        &mut self,
        cx: f32,
        cy: f32,
        norm: f32,
        title: &str,
        min_label: &str,
        max_label: &str,
        value_str: &str,
    ) {
        // Photorealistic 3D shaded matte-cream & radial-lathed brushed-brass knob matching VST + reference!
        let sprite_size = 196.0f32;
        let knob_r = 68.6f32; // matches r_skirt = 56/160 of sprite_size
        let start_ang = -2.356_194_5_f32;
        let end_ang = 2.356_194_5_f32;
        let angle = -PI * 0.5 + start_ang + norm.clamp(0.0, 1.0) * (end_ang - start_ang);

        let ink_dark = [44.0, 40.0, 35.0];
        let ink_muted = [118.0, 112.0, 102.0];

        self.draw_text(
            WoolWeight::Medium,
            title,
            cx,
            cy - knob_r - 40.0,
            25.0,
            1.9,
            TextAlign::Center,
            ink_dark,
            0.95,
        );

        // Refined continuous hairline 270-degree track arc + 5 minimal radial reference ticks
        let arc_r = knob_r + 9.5;
        let segs = 44usize;
        for s in 0..segs {
            let a0 = -PI * 0.5 + start_ang + (s as f32 / segs as f32) * (end_ang - start_ang);
            let a1 = -PI * 0.5 + start_ang + ((s + 1) as f32 / segs as f32) * (end_ang - start_ang);
            self.draw_line(
                cx + a0.cos() * arc_r,
                cy + a0.sin() * arc_r,
                cx + a1.cos() * arc_r,
                cy + a1.sin() * arc_r,
                [142.0, 134.0, 122.0],
                2.0,
                0.90,
            );
        }
        for i in 0..5 {
            let a = -PI * 0.5 + start_ang + (i as f32 / 4.0) * (end_ang - start_ang);
            self.draw_line(
                cx + a.cos() * (arc_r - 2.5),
                cy + a.sin() * (arc_r - 2.5),
                cx + a.cos() * (arc_r + 8.5),
                cy + a.sin() * (arc_r + 8.5),
                [132.0, 124.0, 112.0],
                2.0,
                0.92,
            );
        }

        // Composite 160x160 3D shaded matte-cream & brushed-brass knob sprite bilinearly onto linen
        let x0 = cx - sprite_size * 0.5;
        let y0 = (cy + 4.9) - sprite_size * 0.5;
        let inv = (KNOB_TEX_SIZE - 1) as f32 / sprite_size;
        let min_y = (y0.floor() as i32).max(0);
        let max_y = ((y0 + sprite_size).ceil() as i32).min(HEIGHT as i32 - 1);
        let min_x = (x0.floor() as i32).max(0);
        let max_x = ((x0 + sprite_size).ceil() as i32).min(WIDTH as i32 - 1);
        for py in min_y..=max_y {
            let sy = ((py as f32 - y0) * inv).clamp(0.0, (KNOB_TEX_SIZE - 1) as f32);
            let iy0 = sy.floor() as usize;
            let iy1 = (iy0 + 1).min(KNOB_TEX_SIZE - 1);
            let ty = sy - iy0 as f32;
            for px in min_x..=max_x {
                let sx = ((px as f32 - x0) * inv).clamp(0.0, (KNOB_TEX_SIZE - 1) as f32);
                let ix0 = sx.floor() as usize;
                let ix1 = (ix0 + 1).min(KNOB_TEX_SIZE - 1);
                let tx = sx - ix0 as f32;
                let o00 = (iy0 * KNOB_TEX_SIZE + ix0) * 4;
                let o10 = (iy0 * KNOB_TEX_SIZE + ix1) * 4;
                let o01 = (iy1 * KNOB_TEX_SIZE + ix0) * 4;
                let o11 = (iy1 * KNOB_TEX_SIZE + ix1) * 4;
                let mut s = [0.0f32; 4];
                for c in 0..4 {
                    let top = self.knob_rgba[o00 + c] as f32
                        + (self.knob_rgba[o10 + c] as f32 - self.knob_rgba[o00 + c] as f32) * tx;
                    let bot = self.knob_rgba[o01 + c] as f32
                        + (self.knob_rgba[o11 + c] as f32 - self.knob_rgba[o01 + c] as f32) * tx;
                    s[c] = top + (bot - top) * ty;
                }
                let a = s[3] / 255.0;
                if a > 0.003 {
                    self.blend_px(px, py, [s[0], s[1], s[2]], a);
                }
            }
        }

        // Physically milled recessed indicator groove on the matte-cream cap
        let dx = angle.cos();
        let dy = angle.sin();
        let px_n = -dy;
        let py_n = dx;
        let gx0 = cx + dx * 20.0;
        let gy0 = cy + dy * 20.0;
        let gx1 = cx + dx * 51.0;
        let gy1 = cy + dy * 51.0;
        self.draw_line(
            gx0 + 1.4 + px_n * 0.9,
            gy0 + 1.6 + py_n * 0.9,
            gx1 + 1.4 + px_n * 0.9,
            gy1 + 1.6 + py_n * 0.9,
            [255.0, 252.0, 244.0],
            2.6,
            0.74,
        );
        self.draw_line(gx0, gy0, gx1, gy1, [112.0, 102.0, 88.0], 4.8, 0.70);
        self.draw_line(
            gx0 + dx * 1.1,
            gy0 + dy * 1.1,
            gx1 - dx * 1.1,
            gy1 - dy * 1.1,
            [74.0, 66.0, 56.0],
            2.8,
            0.92,
        );

        // Delicate min/max endpoint labels + crisp value readout below knob
        self.draw_text(
            WoolWeight::Regular,
            min_label,
            cx - knob_r - 18.0,
            cy + knob_r - 3.0,
            18.5,
            0.3,
            TextAlign::Right,
            ink_muted,
            0.92,
        );
        self.draw_text(
            WoolWeight::Regular,
            max_label,
            cx + knob_r + 18.0,
            cy + knob_r - 3.0,
            18.5,
            0.3,
            TextAlign::Left,
            ink_muted,
            0.92,
        );
        self.draw_text(
            WoolWeight::Medium,
            value_str,
            cx,
            cy + knob_r + 36.0,
            27.5,
            0.5,
            TextAlign::Center,
            ink_dark,
            0.95,
        );
    }

    fn to_bgra_bytes(&mut self, fade: f32) -> &[u8] {
        let f = fade.clamp(0.0, 1.0);
        for (i, &[r, g, b]) in self.rgb.iter().enumerate() {
            let rr = 232.0 + (r - 232.0) * f;
            let gg = 227.0 + (g - 227.0) * f;
            let bb = 216.0 + (b - 216.0) * f;
            let o = i * 4;
            self.bgra[o] = bb.clamp(0.0, 255.0) as u8;
            self.bgra[o + 1] = gg.clamp(0.0, 255.0) as u8;
            self.bgra[o + 2] = rr.clamp(0.0, 255.0) as u8;
            self.bgra[o + 3] = 255;
        }
        &self.bgra
    }
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let out_wav_path = args
        .windows(2)
        .find(|w| w[0] == "--out-wav")
        .map(|w| w[1].as_str())
        .expect("usage: render_stinger --out-wav OUT.wav [--preview-dir DIR]");
    let preview_dir = args
        .windows(2)
        .find(|w| w[0] == "--preview-dir")
        .map(|w| w[1].as_str());

    let midi_events = build_guitar_midi_events();
    let mut next_ev = 0usize;

    let mut guitar = MidiElectricGuitar::new(SAMPLE_RATE);
    let mut wool_engine = WoolEngine::new(SAMPLE_RATE);
    let mut wool_renderer = WoolRenderer::new();
    let mut frame = ReelFrame::new();

    let mut in_l = [0.0f32; SAMPLES_PER_FRAME];
    let mut in_r = [0.0f32; SAMPLES_PER_FRAME];
    let mut out_l = [0.0f32; SAMPLES_PER_FRAME];
    let mut out_r = [0.0f32; SAMPLES_PER_FRAME];
    let mut stereo_wav: Vec<f32> = Vec::with_capacity(TOTAL_FRAMES * SAMPLES_PER_FRAME * 2);

    let mut phase = 0.0f32;
    let mut smooth_modes = [0.0f32; NUM_MODES];
    let mut smooth_energy = 0.0f32;

    let stdout = io::stdout();
    let mut out_writer = BufWriter::with_capacity(WIDTH * HEIGHT * 4, stdout.lock());

    let mut dry_sq = 0.0f64;
    let mut dry_n = 0usize;
    let mut wet_sq = 0.0f64;
    let mut wet_n = 0usize;

    for frame_idx in 0..TOTAL_FRAMES {
        let t = frame_idx as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;
        let (hp_hz, thickness, length) = wool_params_at(t);

        // 1. Synthesize real-time MIDI electric guitar audio sample-accurately
        for i in 0..SAMPLES_PER_FRAME {
            let sample_t = t + i as f32 / SAMPLE_RATE;
            while next_ev < midi_events.len() && midi_events[next_ev].0 <= sample_t {
                let (_, track, note, vel) = midi_events[next_ev];
                guitar.note_on(track, note, vel);
                next_ev += 1;
            }
            let [gl, gr] = guitar.render_stereo();
            in_l[i] = gl;
            in_r[i] = gr;
        }

        // 2. Process real MIDI guitar directly through WoolEngine!
        let cfg = WoolConfig {
            high_pass_hz: hp_hz,
            thickness,
            length,
        };
        wool_engine.process_block(&in_l, &in_r, &mut out_l, &mut out_r, &cfg);

        // Gentle fade-out on last 0.45s
        let end_fade = if t > DURATION_S as f32 - 0.45 {
            1.0 - ease_in_out((t - (DURATION_S as f32 - 0.45)) / 0.45)
        } else {
            1.0
        };
        // Gentle level-match so wet wool fuzz stays balanced with dry guitar (no +6 dB jump!)
        let level_comp = 1.12 / (1.0 + length * (0.48 + thickness * 0.42));
        for i in 0..SAMPLES_PER_FRAME {
            let yl = (out_l[i] * level_comp * end_fade).tanh();
            let yr = (out_r[i] * level_comp * end_fade).tanh();
            out_l[i] = yl;
            out_r[i] = yr;
            stereo_wav.push(yl);
            stereo_wav.push(yr);
            let m = 0.5 * (yl + yr);
            if t < 2.6 {
                dry_sq += (m as f64) * (m as f64);
                dry_n += 1;
            } else if t > 7.5 && t < 15.0 {
                wet_sq += (m as f64) * (m as f64);
                wet_n += 1;
            }
        }

        // 3. Drive the real-time 2-ply WoolRenderer standing wave from live WoolEngine telemetry!
        let tel = wool_engine.telemetry();
        let speed = 5.4 - length * 1.4 - thickness * 0.8;
        phase += dt * speed;
        let energy_target = tel.output_rms.max(tel.input_rms * 0.80);
        smooth_energy += (energy_target - smooth_energy) * (1.0 - (-dt * 14.0).exp());
        for m in 0..NUM_MODES {
            let target = tel.mode_amps[m];
            let rate = if target > smooth_modes[m] { 18.0 } else { 6.5 };
            smooth_modes[m] += (target - smooth_modes[m]) * (1.0 - (-dt * rate).exp());
        }

        wool_renderer.render(
            hp_hz,
            thickness,
            length,
            phase,
            &smooth_modes,
            smooth_energy,
            0.0,
            0.5,
        );

        // 4. Composite 1080x1920 vertical Wooly Reel frame
        frame.reset_linen();
        let cx = WIDTH as f32 * 0.5;
        let ink_dark = [44.0, 41.0, 36.0];
        let ink_mid = [104.0, 98.0, 88.0];
        let brass = [158.0, 122.0, 62.0];

        // Refined Editorial Header matching WOOLY textile aesthetic
        frame.draw_text(
            WoolWeight::Light,
            "WOOLY",
            cx,
            244.0,
            108.0,
            14.0,
            TextAlign::Center,
            ink_dark,
            0.95,
        );
        frame.draw_line(cx - 210.0, 306.0, cx + 210.0, 306.0, [186.0, 179.0, 166.0], 1.5, 0.85);
        frame.draw_text(
            WoolWeight::Medium,
            "FUZZY SYNTH FILTER  ·  RUST VST LAB",
            cx,
            344.0,
            22.0,
            2.6,
            TextAlign::Center,
            ink_mid,
            0.92,
        );

        // Recessed Linen Frequency Grid + Live 2-Ply Standing-Wave Wool Yarn (exact 1:1 undistorted aspect!)
        let stage_w = 976.0;
        let stage_h = (stage_w * (STAGE_H as f32 / STAGE_W as f32)).round(); // Exact 310 px!
        let stage_x = (WIDTH as f32 - stage_w) * 0.5;
        let stage_y = 475.0;
        frame.blit_stage(&wool_renderer.rgba, stage_x, stage_y, stage_w, stage_h);
        frame.draw_rect_stroke(stage_x, stage_y, stage_w, stage_h, [174.0, 166.0, 152.0], 2.0, 0.9);

        // Crisp logarithmic frequency labels (all 10 reference labels in Jost Regular!)
        let freq_y = stage_y + stage_h - 16.0;
        for &(hz, label) in &FREQ_GRID_HZ {
            let gx = stage_x + hz_to_grid_u(hz) * stage_w;
            frame.draw_text(
                WoolWeight::Regular,
                label,
                gx,
                freq_y,
                18.5,
                0.3,
                TextAlign::Center,
                ink_mid,
                0.92,
            );
        }

        // Three Live Animated Photorealistic Cream & Brass Rotary Knobs!
        let knob_y = 1075.0;
        let hp_norm = ((hp_hz / 20.0).ln() / (4_000.0_f32 / 20.0).ln()).clamp(0.0, 1.0);
        let hp_str = if hp_hz >= 1_000.0 {
            format!("{:.1} kHz", hp_hz / 1_000.0)
        } else {
            format!("{:.0} Hz", hp_hz)
        };
        let thick_str = format!("{:.0}%", thickness * 100.0);
        let len_str = format!("{:.0}%", length * 100.0);

        frame.draw_wooly_knob(
            cx - 320.0,
            knob_y,
            hp_norm,
            "HIGH PASS",
            "20 Hz",
            "4 kHz",
            &hp_str,
        );
        frame.draw_wooly_knob(
            cx,
            knob_y,
            thickness,
            "THICKNESS",
            "FINE",
            "HEAVY",
            &thick_str,
        );
        frame.draw_wooly_knob(
            cx + 320.0,
            knob_y,
            length,
            "LENGTH (MIX)",
            "0%",
            "100%",
            &len_str,
        );

        // Live Audio Output Waveform right below the knobs
        let wx = 110.0;
        let wy = 1415.0;
        let ww = WIDTH as f32 - 220.0;
        let wh = 120.0;
        let mid_y = wy + wh * 0.5;
        frame.draw_line(wx, mid_y, wx + ww, mid_y, [188.0, 180.0, 166.0], 2.0, 0.85);

        let wave_col = [
            ink_dark[0] + (brass[0] - ink_dark[0]) * length,
            ink_dark[1] + (brass[1] - ink_dark[1]) * length,
            ink_dark[2] + (brass[2] - ink_dark[2]) * length,
        ];
        let step = 4usize;
        let npts = SAMPLES_PER_FRAME / step;
        let mut px = wx;
        let mut py = mid_y - (0.5 * (out_l[0] + out_r[0])).clamp(-1.0, 1.0) * (wh * 0.45);
        for i in 1..npts {
            let nx = wx + (i as f32 / (npts - 1) as f32) * ww;
            let sample = 0.5 * (out_l[i * step] + out_r[i * step]);
            let ny = mid_y - sample.clamp(-1.0, 1.0) * (wh * 0.45);
            frame.draw_line(px, py, nx, ny, wave_col, 3.0 + thickness * 2.0, 0.88);
            px = nx;
            py = ny;
        }

        // Clean Editorial Footer
        frame.draw_text(
            WoolWeight::Regular,
            "RUST VST LAB  ·  2-PLY WOOL STANDING WAVE  ·  VST3 / CLAP",
            cx,
            1685.0,
            21.0,
            2.2,
            TextAlign::Center,
            ink_mid,
            0.88,
        );

        let fade = if t < 0.25 {
            ease_in_out(t / 0.25)
        } else if t > DURATION_S as f32 - 0.5 {
            1.0 - ease_in_out((t - (DURATION_S as f32 - 0.5)) / 0.5)
        } else {
            1.0
        };
        let bytes = frame.to_bgra_bytes(fade);

        if let Some(dir) = preview_dir {
            let f1 = FPS * 2; // Dry intro
            let f2 = FPS * 9; // Mid thickness swell
            let f3 = FPS * 13; // Full heavy 2-ply + High Pass sweep
            if frame_idx == f1 || frame_idx == f2 || frame_idx == f3 {
                write_ppm_from_bgra(&format!("{dir}/wooly_stinger_{frame_idx:04}.ppm"), bytes)?;
            }
        }

        out_writer.write_all(bytes)?;
    }

    out_writer.flush()?;
    write_stereo_wav_16bit(out_wav_path, SAMPLE_RATE as u32, &stereo_wav)?;

    let dry_rms = (dry_sq / dry_n.max(1) as f64).sqrt();
    let wet_rms = (wet_sq / wet_n.max(1) as f64).sqrt();
    eprintln!(
        "Streamed {} frames ({}s) | midi_notes={} | dry_rms={:.3} | wet_rms={:.3}",
        TOTAL_FRAMES,
        DURATION_S,
        midi_events.len(),
        dry_rms,
        wet_rms
    );
    Ok(())
}

fn write_stereo_wav_16bit(path: &str, sample_rate: u32, stereo: &[f32]) -> io::Result<()> {
    let mut f = BufWriter::new(File::create(path)?);
    let num_channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * num_channels as u32 * (bits_per_sample as u32 / 8);
    let block_align = num_channels * (bits_per_sample / 8);
    let data_bytes = (stereo.len() * 2) as u32;
    let riff_size = 36 + data_bytes;

    f.write_all(b"RIFF")?;
    f.write_all(&riff_size.to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&num_channels.to_le_bytes())?;
    f.write_all(&sample_rate.to_le_bytes())?;
    f.write_all(&byte_rate.to_le_bytes())?;
    f.write_all(&block_align.to_le_bytes())?;
    f.write_all(&bits_per_sample.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;

    for &s in stereo {
        let i16_val = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        f.write_all(&i16_val.to_le_bytes())?;
    }
    f.flush()
}

fn write_ppm_from_bgra(path: &str, bgra: &[u8]) -> io::Result<()> {
    let mut f = BufWriter::new(File::create(path)?);
    writeln!(f, "P6\n{} {}\n255", WIDTH, HEIGHT)?;
    for px in bgra.chunks_exact(4) {
        f.write_all(&[px[2], px[1], px[0]])?;
    }
    f.flush()
}

#[inline]
fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_216.0
}
