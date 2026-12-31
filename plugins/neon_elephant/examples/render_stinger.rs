use std::f32::consts::{PI, TAU};
use std::fs::File;
use std::io::{self, BufWriter, Write};

use dsp_core::midi_note_to_freq;
use neon_elephant::engine::{ElephantConfig, ElephantEngine, NUM_ECHO_GHOSTS};
use neon_elephant::fonts::{NeonTypeface, NeonWeight, TextAlign};
use neon_elephant::neon_render::{
    elephant_stage_paths, generate_neon_chassis_rgba, generate_neon_knob_rgba, ElephantStagePaths,
    NeonElephantRenderer, CHASSIS_H, CHASSIS_W, KNOB_TEX_SIZE, STAGE_H, STAGE_W,
};

// 9:16 Vertical Reel Ratio (1080x1920 @ 60fps)
const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const FPS: usize = 60;
const DURATION_S: usize = 18;
const TOTAL_FRAMES: usize = FPS * DURATION_S;
const SAMPLE_RATE: f32 = 44_100.0;
const SAMPLES_PER_FRAME: usize = 44_100 / FPS; // Exact 735 samples/frame @ 44.1 kHz

// Exact 1:1 aspect-preserving hero VST hardware unit inside 1080x1920 vertical canvas
const UNIT_SCALE: f32 = 976.0 / CHASSIS_W as f32; // ~1.13488x
const UNIT_W: f32 = 976.0;
const UNIT_H: f32 = CHASSIS_H as f32 * UNIT_SCALE; // ~590.14 px
const UNIT_X: f32 = (WIDTH as f32 - UNIT_W) * 0.5; // 52.0
const UNIT_Y: f32 = 590.0;

// Stage rect inside the hero VST (exact match to editor.rs: ox=28, oy=54, STAGE_W=804, STAGE_H=306)
const STAGE_DST_X: f32 = UNIT_X + 28.0 * UNIT_SCALE;
const STAGE_DST_Y: f32 = UNIT_Y + 54.0 * UNIT_SCALE;
const STAGE_DST_W: f32 = STAGE_W as f32 * UNIT_SCALE;
const STAGE_DST_H: f32 = STAGE_H as f32 * UNIT_SCALE;

/// Glassy Rhodes-bell / plucked electric-harp voice designed to shine through Stereo Echo & FDN Reverb.
struct BellPluckVoice {
    active: bool,
    freq: f32,
    phase: f32,
    phase_overtone: f32,
    phase_bell: f32,
    env: f32,
    bell_env: f32,
    pan: f32,
    age: u64,
}

impl BellPluckVoice {
    fn new() -> Self {
        Self {
            active: false,
            freq: 440.0,
            phase: 0.0,
            phase_overtone: 0.0,
            phase_bell: 0.0,
            env: 0.0,
            bell_env: 0.0,
            pan: 0.0,
            age: 0,
        }
    }

    fn trigger(&mut self, midi_note: u8, velocity: f32, pan: f32, age: u64) {
        self.active = true;
        self.freq = midi_note_to_freq(midi_note);
        self.phase = 0.0;
        self.phase_overtone = 0.0;
        self.phase_bell = 0.0;
        self.env = velocity;
        self.bell_env = velocity * 0.65;
        self.pan = pan;
        self.age = age;
    }

    #[inline]
    fn render(&mut self, sr: f32) -> [f32; 2] {
        if !self.active {
            return [0.0, 0.0];
        }
        let f1 = (self.phase * TAU).sin();
        let f2 = (self.phase_overtone * TAU).sin() * 0.34;
        // Crisp glassy electric tine harmonic (3.005x) that decays quickly into warm Rhodes body
        let tine = (self.phase_bell * TAU).sin() * self.bell_env * 0.42;

        self.phase = (self.phase + self.freq / sr).fract();
        self.phase_overtone = (self.phase_overtone + (self.freq * 2.001) / sr).fract();
        self.phase_bell = (self.phase_bell + (self.freq * 3.004) / sr).fract();

        let body_decay = (-1.0 / (0.48 * sr)).exp();
        let bell_decay = (-1.0 / (0.065 * sr)).exp();
        let s = (f1 + f2) * self.env * 0.56 + tine;
        self.env *= body_decay;
        self.bell_env *= bell_decay;
        if self.env < 1e-4 {
            self.active = false;
        }

        let lg = ((1.0 - self.pan) * 0.5).sqrt();
        let rg = ((1.0 + self.pan) * 0.5).sqrt();
        [s * lg, s * rg]
    }
}

struct PluckSynth {
    sr: f32,
    voices: Vec<BellPluckVoice>,
    next_age: u64,
}

impl PluckSynth {
    fn new(sr: f32) -> Self {
        Self {
            sr,
            voices: (0..12).map(|_| BellPluckVoice::new()).collect(),
            next_age: 1,
        }
    }

    fn note_on(&mut self, note: u8, vel: f32, pan: f32) {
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
        let age = self.next_age;
        self.next_age += 1;
        self.voices[idx].trigger(note, vel, pan, age);
    }

    #[inline]
    fn render_stereo(&mut self) -> [f32; 2] {
        let mut l = 0.0f32;
        let mut r = 0.0f32;
        for v in &mut self.voices {
            let [vl, vr] = v.render(self.sr);
            l += vl;
            r += vr;
        }
        [(l * 0.72).tanh(), (r * 0.72).tanh()]
    }
}

/// Lush, spacious F#m9 -> Dmaj9 -> Aadd9 -> E6 arpeggio (~104 BPM) with rhythmic rests so
/// you unmistakably hear the dry notes in Act 1, the neon reverb bloom in Act 2, and the
/// bouncing stereo ping-pong echoes in Act 4!
fn build_synth_events() -> Vec<(f32, u8, f32, f32)> {
    let beat_s = 60.0 / 104.0;
    // Sparse, crystalline notes with space between phrases so echoes & reverb tails breathe clearly!
    let motif: &[(f32, u8, f32, f32)] = &[
        // Bar 1: F#m9
        (0.00, 54, 0.78, -0.22), // F#3
        (0.50, 61, 0.74, 0.18),  // C#4
        (1.00, 64, 0.84, -0.15), // E4
        (1.50, 68, 0.88, 0.25),  // G#4
        (2.50, 66, 0.76, -0.10), // F#4
        // Bar 2: Dmaj9
        (4.00, 50, 0.80, 0.20),  // D3
        (4.50, 57, 0.74, -0.22), // A3
        (5.00, 61, 0.84, 0.14),  // C#4
        (5.50, 64, 0.88, -0.26), // E4
        (6.50, 69, 0.80, 0.15),  // A4
        // Bar 3: Aadd9
        (8.00, 57, 0.80, -0.20), // A3
        (8.50, 64, 0.76, 0.22),  // E4
        (9.00, 68, 0.82, -0.12), // G#4
        (9.50, 71, 0.90, 0.24),  // B4
        (10.50, 73, 0.86, -0.16), // C#5
        // Bar 4: E6 -> lift
        (12.00, 52, 0.80, 0.18), // E3
        (12.50, 59, 0.74, -0.18), // B3
        (13.00, 64, 0.84, 0.20), // E4
        (13.50, 68, 0.86, -0.22), // G#4
    ];

    let mut events = Vec::new();
    for rep in 0..2 {
        let base_beat = rep as f32 * 16.0;
        for &(b, note, vel, pan) in motif {
            let t = 0.20 + (base_beat + b) * beat_s;
            // Stop new dry notes around 15.2s so the final 2.8s showcases pure stereo echo + cathedral reverb tail!
            if t < 15.25 {
                events.push((t, note, vel, pan));
            }
        }
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    events
}

#[inline]
fn ease_in_out(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
fn ease_out_back(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    let c1 = 1.45;
    let c3 = c1 + 1.0;
    1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
}

/// Choreographed 5-act ElephantEngine parameters synced with visual build stages:
/// - Act 1 (0.0..3.4s): 100% Dry (Inkscape vector drawing)
/// - Act 2 (3.4..6.0s): Neon tubes ignite + Lush FDN Reverb blooms open (`REVERB MIX 0% -> 68%`)
/// - Act 3 (6.0..9.6s): Cut to NodeDSP visual patch mixer (`ECHO MIX 0% -> 46%`, showing full signal graph live!)
/// - Act 4 (9.6..12.6s): Hardware VST assembles around glowing elephant
/// - Act 5 (12.6..18.0s): Full live performance (`ECHO MIX 46% -> 88%`, `FEEDBACK -> 84%`, `SPACE -> 95%`)!
fn elephant_params_at(t: f32) -> ElephantConfig {
    let reverb_mix = if t < 3.4 {
        0.0
    } else if t < 5.4 {
        ease_in_out((t - 3.4) / 2.0) * 0.68
    } else if t < 14.4 {
        0.68
    } else {
        0.68 + ease_in_out((t - 14.4) / 2.2) * 0.26
    };

    let reverb_space = if t < 3.4 {
        0.25
    } else if t < 5.8 {
        0.25 + ease_in_out((t - 3.4) / 2.4) * 0.50
    } else if t < 14.4 {
        0.75
    } else {
        0.75 + ease_in_out((t - 14.4) / 2.4) * 0.20
    };

    let echo_mix = if t < 6.4 {
        0.0
    } else if t < 8.4 {
        ease_in_out((t - 6.4) / 2.0) * 0.46
    } else if t < 12.6 {
        0.46
    } else if t < 14.6 {
        0.46 + ease_in_out((t - 12.6) / 2.0) * 0.42
    } else {
        0.88
    };

    let echo_feedback = if t < 6.4 {
        0.34
    } else if t < 8.8 {
        0.34 + ease_in_out((t - 6.4) / 2.4) * 0.26
    } else if t < 12.6 {
        0.60
    } else if t < 15.0 {
        0.60 + ease_in_out((t - 12.6) / 2.4) * 0.24
    } else {
        0.84
    };

    let echo_time_ms = if t < 13.8 {
        300.0
    } else if t < 16.0 {
        300.0 + ease_in_out((t - 13.8) / 2.2) * 150.0
    } else {
        450.0
    };

    ElephantConfig {
        echo_time_ms,
        echo_feedback,
        echo_mix,
        reverb_space,
        reverb_mix,
    }
}

/// Precomputed cumulative arc lengths for smooth constant-speed SVG stroke drawing animation!
struct TracePath {
    pts: Vec<(f32, f32)>,
    cum_len: Vec<f32>,
    total_len: f32,
}

impl TracePath {
    fn from_stage_pts(stage_pts: &[(f32, f32)]) -> Self {
        let pts: Vec<(f32, f32)> = stage_pts
            .iter()
            .map(|&(x, y)| (STAGE_DST_X + x * UNIT_SCALE, STAGE_DST_Y + y * UNIT_SCALE))
            .collect();
        let mut cum_len = Vec::with_capacity(pts.len());
        let mut acc = 0.0f32;
        if !pts.is_empty() {
            cum_len.push(0.0);
            for w in pts.windows(2) {
                acc += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                cum_len.push(acc);
            }
        }
        Self {
            pts,
            cum_len,
            total_len: acc.max(1e-4),
        }
    }

    /// Return the current pen tip `(x, y)` at normalized progress `u ∈ [0, 1]`.
    fn tip_at(&self, u: f32) -> Option<(f32, f32)> {
        if self.pts.len() < 2 {
            return self.pts.first().copied();
        }
        let target = u.clamp(0.0, 1.0) * self.total_len;
        for i in 1..self.pts.len() {
            if self.cum_len[i] >= target {
                let d0 = self.cum_len[i - 1];
                let d1 = self.cum_len[i];
                let frac = ((target - d0) / (d1 - d0).max(1e-5)).clamp(0.0, 1.0);
                let x = self.pts[i - 1].0 + (self.pts[i].0 - self.pts[i - 1].0) * frac;
                let y = self.pts[i - 1].1 + (self.pts[i].1 - self.pts[i - 1].1) * frac;
                return Some((x, y));
            }
        }
        self.pts.last().copied()
    }
}

struct ReelFrame {
    chassis_rgba: Vec<u8>,
    knob_rgba: Vec<u8>,
    typeface: NeonTypeface,
    rgb: Vec<[f32; 3]>,
    bgra: Vec<u8>,
}

impl ReelFrame {
    fn new() -> Self {
        Self {
            chassis_rgba: generate_neon_chassis_rgba(),
            knob_rgba: generate_neon_knob_rgba(),
            typeface: NeonTypeface::new(),
            rgb: vec![[0.0; 3]; WIDTH * HEIGHT],
            bgra: vec![0u8; WIDTH * HEIGHT * 4],
        }
    }

    /// Fill vertical gallery studio background that smoothly transitions from
    /// clean bright Inkscape drafting paper (`gallery_t = 0.0`) -> warm studio gallery stone (`gallery_t = 1.0`).
    fn clear_studio_bg(&mut self, gallery_t: f32, grid_alpha: f32) {
        let gt = gallery_t.clamp(0.0, 1.0);
        let base_r = 244.0 + (222.0 - 244.0) * gt;
        let base_g = 243.0 + (222.0 - 243.0) * gt;
        let base_b = 240.0 + (218.0 - 240.0) * gt;

        for py in 0..HEIGHT {
            let ny = (py as f32 / HEIGHT as f32) - 0.48;
            let row = py * WIDTH;
            for px in 0..WIDTH {
                let nx = (px as f32 / WIDTH as f32) - 0.5;
                let vig = 1.0 - (nx * nx * 0.14 + ny * ny * 0.18);
                let mut r = base_r * vig;
                let mut g = base_g * vig;
                let mut b = base_b * vig;

                // Subtle Inkscape mm drafting grid across the hero artboard area during Act 1
                if grid_alpha > 0.005 {
                    let in_board = px as f32 >= UNIT_X - 10.0
                        && px as f32 <= UNIT_X + UNIT_W + 10.0
                        && py as f32 >= STAGE_DST_Y - 30.0
                        && py as f32 <= STAGE_DST_Y + STAGE_DST_H + 30.0;
                    if in_board {
                        let gx = (px - UNIT_X as usize) % 24;
                        let gy = (py - STAGE_DST_Y as usize) % 24;
                        let major = ((px - UNIT_X as usize) % 120 == 0) || ((py - STAGE_DST_Y as usize) % 120 == 0);
                        if gx == 0 || gy == 0 {
                            let darken = if major { 22.0 } else { 9.0 } * grid_alpha;
                            r -= darken;
                            g -= darken * 0.92;
                            b -= darken * 0.72;
                        }
                    }
                }
                self.rgb[row + px] = [r, g, b];
            }
        }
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
                let cov = (hw + 0.72 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, col, cov * alpha);
                }
            }
        }
    }

    fn draw_rect_filled(&mut self, x: f32, y: f32, w: f32, h: f32, col: [f32; 3], alpha: f32) {
        let min_x = (x.floor() as i32).max(0);
        let max_x = ((x + w).ceil() as i32).min(WIDTH as i32 - 1);
        let min_y = (y.floor() as i32).max(0);
        let max_y = ((y + h).ceil() as i32).min(HEIGHT as i32 - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                self.blend_px(px, py, col, alpha);
            }
        }
    }

    fn draw_rect_stroke(&mut self, x: f32, y: f32, w: f32, h: f32, col: [f32; 3], lw: f32, alpha: f32) {
        self.draw_line(x, y, x + w, y, col, lw, alpha);
        self.draw_line(x, y + h, x + w, y + h, col, lw, alpha);
        self.draw_line(x, y, x, y + h, col, lw, alpha);
        self.draw_line(x + w, y, x + w, y + h, col, lw, alpha);
    }

    fn draw_circle_filled(&mut self, cx: f32, cy: f32, r: f32, col: [f32; 3], alpha: f32) {
        let min_x = ((cx - r).floor() as i32 - 1).max(0);
        let max_x = ((cx + r).ceil() as i32 + 1).min(WIDTH as i32 - 1);
        let min_y = ((cy - r).floor() as i32 - 1).max(0);
        let max_y = ((cy + r).ceil() as i32 + 1).min(HEIGHT as i32 - 1);
        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - cy;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (r + 0.65 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, col, cov * alpha);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        weight: NeonWeight,
        text: &str,
        x: f32,
        y: f32,
        px_size: f32,
        tracking_px: f32,
        align: TextAlign,
        col: [f32; 3],
        alpha: f32,
    ) {
        if alpha <= 0.004 {
            return;
        }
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

    /// Draw a traced vector SVG path progressively from `0.0 ..= progress` (Act 1 Inkscape drawing!).
    fn draw_traced_path(&mut self, trace: &TracePath, progress: f32, col: [f32; 3], width: f32, alpha: f32) {
        if progress <= 0.001 || alpha <= 0.002 || trace.pts.len() < 2 {
            return;
        }
        let target = progress.clamp(0.0, 1.0) * trace.total_len;
        for i in 1..trace.pts.len() {
            let d0 = trace.cum_len[i - 1];
            let d1 = trace.cum_len[i];
            if d0 >= target {
                break;
            }
            let (x0, y0) = trace.pts[i - 1];
            let (x1, y1) = if d1 <= target {
                trace.pts[i]
            } else {
                let f = ((target - d0) / (d1 - d0).max(1e-5)).clamp(0.0, 1.0);
                (x0 + (trace.pts[i].0 - x0) * f, y0 + (trace.pts[i].1 - y0) * f)
            };
            self.draw_line(x0, y0, x1, y1, col, width, alpha);
        }
    }

    /// Draw subtle Inkscape vector anchor square nodes along drawn vertices.
    fn draw_anchor_nodes(&mut self, anchors_stage: &[(f32, f32)], progress: f32, alpha: f32) {
        if progress <= 0.02 || alpha <= 0.005 || anchors_stage.is_empty() {
            return;
        }
        let count = ((anchors_stage.len() as f32 * progress).floor() as usize).min(anchors_stage.len());
        for &(ax, ay) in &anchors_stage[..count] {
            let x = STAGE_DST_X + ax * UNIT_SCALE;
            let y = STAGE_DST_Y + ay * UNIT_SCALE;
            self.draw_rect_filled(x - 3.5, y - 3.5, 7.0, 7.0, [255.0, 255.0, 255.0], alpha * 0.92);
            self.draw_rect_stroke(x - 3.5, y - 3.5, 7.0, 7.0, [52.0, 130.0, 224.0], 1.5, alpha * 0.90);
        }
    }

    /// Soft physical studio drop shadow underneath the hardware enclosure as it materializes!
    fn draw_unit_shadow(&mut self, alpha: f32) {
        if alpha <= 0.004 {
            return;
        }
        let pad = 34.0f32;
        let sx = UNIT_X + 10.0;
        let sy = UNIT_Y + 22.0;
        let min_x = ((sx - pad).floor() as i32).max(0);
        let max_x = ((sx + UNIT_W + pad).ceil() as i32).min(WIDTH as i32 - 1);
        let min_y = ((sy - pad).floor() as i32).max(0);
        let max_y = ((sy + UNIT_H + pad).ceil() as i32).min(HEIGHT as i32 - 1);
        for py in min_y..=max_y {
            let dy = if (py as f32) < sy {
                sy - py as f32
            } else if (py as f32) > sy + UNIT_H {
                py as f32 - (sy + UNIT_H)
            } else {
                0.0
            };
            for px in min_x..=max_x {
                let dx = if (px as f32) < sx {
                    sx - px as f32
                } else if (px as f32) > sx + UNIT_W {
                    px as f32 - (sx + UNIT_W)
                } else {
                    0.0
                };
                let d = (dx * dx + dy * dy).sqrt();
                if d < pad {
                    let s = (1.0 - d / pad).powf(2.2) * 0.24 * alpha;
                    self.blend_px(px, py, [22.0, 22.0, 26.0], s);
                }
            }
        }
    }

    /// Blit the warm satin-silver anodized aluminum Concept-B chassis with controllable `alpha`.
    fn blit_chassis(&mut self, alpha: f32) {
        if alpha <= 0.003 {
            return;
        }
        let min_x = (UNIT_X.floor() as i32).max(0);
        let max_x = ((UNIT_X + UNIT_W).ceil() as i32).min(WIDTH as i32 - 1);
        let min_y = (UNIT_Y.floor() as i32).max(0);
        let max_y = ((UNIT_Y + UNIT_H).ceil() as i32).min(HEIGHT as i32 - 1);
        let inv_w = (CHASSIS_W - 1) as f32 / UNIT_W;
        let inv_h = (CHASSIS_H - 1) as f32 / UNIT_H;
        for py in min_y..=max_y {
            let fy = ((py as f32 - UNIT_Y) * inv_h).clamp(0.0, (CHASSIS_H - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(CHASSIS_H - 1);
            let ty = fy - y0 as f32;
            for px in min_x..=max_x {
                let fx = ((px as f32 - UNIT_X) * inv_w).clamp(0.0, (CHASSIS_W - 1) as f32);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(CHASSIS_W - 1);
                let tx = fx - x0 as f32;
                let o00 = (y0 * CHASSIS_W + x0) * 4;
                let o10 = (y0 * CHASSIS_W + x1) * 4;
                let o01 = (y1 * CHASSIS_W + x0) * 4;
                let o11 = (y1 * CHASSIS_W + x1) * 4;
                let mut out = [0.0f32; 3];
                for c in 0..3 {
                    let top = self.chassis_rgba[o00 + c] as f32
                        + (self.chassis_rgba[o10 + c] as f32 - self.chassis_rgba[o00 + c] as f32) * tx;
                    let bot = self.chassis_rgba[o01 + c] as f32
                        + (self.chassis_rgba[o11 + c] as f32 - self.chassis_rgba[o01 + c] as f32) * tx;
                    out[c] = top + (bot - top) * ty;
                }
                self.blend_px(px, py, out, alpha);
            }
        }
    }

    /// Blit the live smoked-glass neon stage with controllable `alpha`.
    fn blit_stage(&mut self, stage_rgba: &[u8], alpha: f32) {
        if alpha <= 0.003 {
            return;
        }
        let min_x = (STAGE_DST_X.floor() as i32).max(0);
        let max_x = ((STAGE_DST_X + STAGE_DST_W).ceil() as i32).min(WIDTH as i32 - 1);
        let min_y = (STAGE_DST_Y.floor() as i32).max(0);
        let max_y = ((STAGE_DST_Y + STAGE_DST_H).ceil() as i32).min(HEIGHT as i32 - 1);
        let inv_w = (STAGE_W - 1) as f32 / STAGE_DST_W;
        let inv_h = (STAGE_H - 1) as f32 / STAGE_DST_H;
        for py in min_y..=max_y {
            let fy = ((py as f32 - STAGE_DST_Y) * inv_h).clamp(0.0, (STAGE_H - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(STAGE_H - 1);
            let ty = fy - y0 as f32;
            for px in min_x..=max_x {
                let fx = ((px as f32 - STAGE_DST_X) * inv_w).clamp(0.0, (STAGE_W - 1) as f32);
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
                self.blend_px(px, py, out, alpha);
            }
        }
    }

    /// Composite one Concept-B conical brushed-aluminum rotary knob with progressive pop-in `reveal ∈ [0, 1]`.
    #[allow(clippy::too_many_arguments)]
    fn draw_gallery_knob(
        &mut self,
        cx: f32,
        cy: f32,
        norm: f32,
        title: &str,
        val_label: &str,
        reveal: f32,
    ) {
        if reveal <= 0.005 {
            return;
        }
        let pop = ease_out_back(reveal);
        let alpha = reveal.clamp(0.0, 1.0);
        let sprite_size = 86.0 * UNIT_SCALE * (0.72 + 0.28 * pop);
        let knob_r = 29.0 * UNIT_SCALE * (0.72 + 0.28 * pop);
        let start_ang = -2.356_194_5_f32;
        let end_ang = 2.356_194_5_f32;
        let arc_r = knob_r + 6.4;

        // Hairline 270-degree engraved ring
        let segs = 40usize;
        for s in 0..segs {
            let a0 = -PI * 0.5 + start_ang + (s as f32 / segs as f32) * (end_ang - start_ang);
            let a1 = -PI * 0.5 + start_ang + ((s + 1) as f32 / segs as f32) * (end_ang - start_ang);
            self.draw_line(
                cx + a0.cos() * arc_r,
                cy + a0.sin() * arc_r,
                cx + a1.cos() * arc_r,
                cy + a1.sin() * arc_r,
                [106.0, 106.0, 104.0],
                1.25,
                0.95 * alpha,
            );
        }

        // Luminous warm-pearl pip at active knob angle
        let angle = -PI * 0.5 + start_ang + norm.clamp(0.0, 1.0) * (end_ang - start_ang);
        let dx = angle.cos();
        let dy = angle.sin();
        let pip_x = cx + dx * arc_r;
        let pip_y = cy + dy * arc_r;
        self.draw_circle_filled(pip_x, pip_y, 6.0, [255.0, 224.0, 170.0], 0.34 * alpha);
        self.draw_circle_filled(pip_x, pip_y, 2.3, [255.0, 248.0, 232.0], 0.96 * alpha);

        // Conical brushed-aluminum sprite
        let x0 = cx - sprite_size * 0.5;
        let y0 = (cy + 1.8 * UNIT_SCALE) - sprite_size * 0.5;
        let inv = (KNOB_TEX_SIZE - 1) as f32 / sprite_size.max(1.0);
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
                let a = (s[3] / 255.0) * alpha;
                if a > 0.003 {
                    self.blend_px(px, py, [s[0], s[1], s[2]], a);
                }
            }
        }

        // Precision etched radial indicator line
        let p0x = cx + dx * 8.5 * UNIT_SCALE;
        let p0y = cy + dy * 8.5 * UNIT_SCALE;
        let p1x = cx + dx * 20.5 * UNIT_SCALE;
        let p1y = cy + dy * 20.5 * UNIT_SCALE;
        self.draw_line(p0x + 0.7, p0y + 0.8, p1x + 0.7, p1y + 0.8, [255.0, 255.0, 255.0], 1.3, 0.55 * alpha);
        self.draw_line(p0x, p0y, p1x, p1y, [44.0, 44.0, 48.0], 2.0, 0.96 * alpha);

        // Labels stacked cleanly below knob
        let label_y = cy + 29.0 * UNIT_SCALE + 25.0;
        self.draw_text(
            NeonWeight::Medium,
            title,
            cx,
            label_y,
            14.0,
            0.8,
            TextAlign::Center,
            [32.0, 32.0, 36.0],
            0.96 * alpha,
        );
        self.draw_text(
            NeonWeight::Regular,
            val_label,
            cx,
            label_y + 18.5,
            14.5,
            0.3,
            TextAlign::Center,
            [76.0, 76.0, 82.0],
            0.94 * alpha,
        );
    }

    /// Draw a smooth cubic Bezier NodeDSP patch cable + live traveling signal pulse dot!
    #[allow(clippy::too_many_arguments)]
    fn draw_dsp_wire(
        &mut self,
        p0: (f32, f32),
        p1: (f32, f32),
        col: [f32; 3],
        alpha: f32,
        pulse_phase: f32,
        pulse_energy: f32,
        loop_under: f32,
    ) {
        if alpha <= 0.005 {
            return;
        }
        let (x0, y0) = p0;
        let (x1, y1) = p1;
        let (c1x, c1y, c2x, c2y) = if loop_under > 0.5 {
            (x0 + 55.0, y0 + loop_under, x1 - 55.0, y1 + loop_under)
        } else {
            let span = ((x1 - x0).abs() * 0.48).max(46.0);
            (x0 + span, y0, x1 - span, y1)
        };

        let segs = 28usize;
        let eval = |u: f32| -> (f32, f32) {
            let mu = 1.0 - u;
            let x = mu * mu * mu * x0
                + 3.0 * mu * mu * u * c1x
                + 3.0 * mu * u * u * c2x
                + u * u * u * x1;
            let y = mu * mu * mu * y0
                + 3.0 * mu * mu * u * c1y
                + 3.0 * mu * u * u * c2y
                + u * u * u * y1;
            (x, y)
        };

        let mut prev = eval(0.0);
        for s in 1..=segs {
            let cur = eval(s as f32 / segs as f32);
            // Soft outer cable glow + crisp core wire
            self.draw_line(prev.0, prev.1, cur.0, cur.1, col, 6.0, 0.16 * alpha);
            self.draw_line(prev.0, prev.1, cur.0, cur.1, col, 2.5, 0.90 * alpha);
            prev = cur;
        }

        // Animated signal packet dots streaming along the cable!
        if pulse_energy > 0.02 {
            for k in 0..2 {
                let u = (pulse_phase + k as f32 * 0.5).fract();
                let (px, py) = eval(u);
                let e = (0.35 + 0.65 * pulse_energy).clamp(0.0, 1.0) * alpha;
                self.draw_circle_filled(px, py, 8.5, col, 0.28 * e);
                self.draw_circle_filled(px, py, 3.6, [248.0, 252.0, 255.0], 0.94 * e);
            }
        }
    }

    /// Draw a single NodeDSP scratch-style module card with category header bar, live readout, mini-meter & ports.
    #[allow(clippy::too_many_arguments)]
    fn draw_dsp_node(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        header_col: [f32; 3],
        title: &str,
        line1: &str,
        line2: &str,
        meter: f32,
        has_in: bool,
        has_out: bool,
        alpha: f32,
    ) {
        if alpha <= 0.005 {
            return;
        }
        // Soft card drop shadow
        self.draw_rect_filled(x + 4.0, y + 6.0, w, h, [6.0, 8.0, 14.0], 0.45 * alpha);
        // Card body
        self.draw_rect_filled(x, y, w, h, [26.0, 31.0, 44.0], 0.97 * alpha);
        // Category-colored top header bar (matches NodeDSP editor.rs!)
        self.draw_rect_filled(x, y, w, 30.0, header_col, 0.92 * alpha);
        self.draw_rect_stroke(x, y, w, h, [66.0, 76.0, 102.0], 1.5, 0.92 * alpha);

        self.draw_text(
            NeonWeight::Medium,
            title,
            x + 12.0,
            y + 15.0,
            13.5,
            0.8,
            TextAlign::Left,
            [14.0, 16.0, 22.0],
            0.96 * alpha,
        );
        self.draw_text(
            NeonWeight::Regular,
            line1,
            x + 12.0,
            y + 50.0,
            13.0,
            0.35,
            TextAlign::Left,
            [218.0, 226.0, 242.0],
            0.94 * alpha,
        );
        self.draw_text(
            NeonWeight::Regular,
            line2,
            x + 12.0,
            y + 70.0,
            12.0,
            0.3,
            TextAlign::Left,
            [146.0, 158.0, 184.0],
            0.92 * alpha,
        );

        // Live DSP node mini signal-level meter bar along bottom of node card
        let bar_x = x + 12.0;
        let bar_y = y + h - 18.0;
        let bar_w = w - 24.0;
        self.draw_rect_filled(bar_x, bar_y, bar_w, 6.0, [14.0, 18.0, 26.0], 0.95 * alpha);
        let fill_w = (bar_w * meter.clamp(0.0, 1.0)).max(2.0);
        self.draw_rect_filled(bar_x, bar_y, fill_w, 6.0, header_col, 0.92 * alpha);

        // Circular left/right NodeDSP ports
        let port_y = y + 58.0;
        if has_in {
            self.draw_circle_filled(x, port_y, 7.0, [18.0, 22.0, 32.0], alpha);
            self.draw_circle_filled(x, port_y, 4.8, [78.0, 168.0, 222.0], alpha);
        }
        if has_out {
            self.draw_circle_filled(x + w, port_y, 7.0, [18.0, 22.0, 32.0], alpha);
            self.draw_circle_filled(x + w, port_y, 4.8, [78.0, 168.0, 222.0], alpha);
        }
    }

    /// Render the Act 3 cut to our live NodeDSP visual scratch-style DSP mixer showing the exact
    /// ElephantEngine configuration (Stereo Ping-Pong Echo + Analog LP Damp + All-Pass Diffuser + 8x8 Hadamard FDN)!
    #[allow(clippy::too_many_arguments)]
    fn draw_nodedsp_mixer_cut(
        &mut self,
        cfg: &ElephantConfig,
        t: f32,
        in_rms: f32,
        echo_rms: f32,
        rev_rms: f32,
        out_rms: f32,
        alpha: f32,
    ) {
        if alpha <= 0.005 {
            return;
        }
        let x = UNIT_X;
        let y = UNIT_Y;
        let w = UNIT_W;
        let h = UNIT_H;

        self.draw_unit_shadow(alpha);

        // Dark NodeDSP dot-grid workspace canvas
        self.draw_rect_filled(x, y, w, h, [16.0, 20.0, 29.0], 0.98 * alpha);
        // Dot grid (24px spacing matching NodeDSP editor.rs!)
        let mut gy = y + 56.0;
        while gy < y + h - 14.0 {
            let mut gx = x + 20.0;
            while gx < x + w - 14.0 {
                self.blend_px(gx as i32, gy as i32, [64.0, 74.0, 98.0], 0.65 * alpha);
                self.blend_px(gx as i32 + 1, gy as i32, [64.0, 74.0, 98.0], 0.45 * alpha);
                gx += 24.0;
            }
            gy += 24.0;
        }

        // Top NodeDSP Window Chrome Bar
        self.draw_rect_filled(x, y, w, 44.0, [24.0, 29.0, 42.0], 0.98 * alpha);
        self.draw_line(x, y + 44.0, x + w, y + 44.0, [58.0, 68.0, 94.0], 1.5, alpha);
        self.draw_text(
            NeonWeight::Medium,
            "NODE DSP MIXER",
            x + 20.0,
            y + 22.0,
            16.5,
            1.6,
            TextAlign::Left,
            [236.0, 240.0, 250.0],
            0.96 * alpha,
        );
        self.draw_text(
            NeonWeight::Regular,
            "PATCH: NEON ELEPHANT  ·  6 NODES  ·  8 WIRES  ·  LOCK-FREE",
            x + w - 20.0,
            y + 22.0,
            13.0,
            0.7,
            TextAlign::Right,
            [138.0, 152.0, 182.0],
            0.92 * alpha,
        );

        // NodeDSP category colors (verbatim from plugins/node_dsp/src/editor.rs!)
        let col_source = [86.0, 174.0, 232.0];
        let col_time = [166.0, 130.0, 232.0];
        let col_mod = [88.0, 196.0, 145.0];
        let col_probe = [233.0, 196.0, 106.0];
        let wire_audio = [78.0, 168.0, 222.0];
        let wire_fb = [232.0, 118.0, 158.0];
        let wire_send = [88.0, 196.0, 145.0];

        // Clean 3-column × 2-row patch layout inside 976x590 window
        let nw = 204.0;
        let nh = 112.0;

        let n_in = (x + 36.0, y + 236.0);
        let n_echo = (x + 292.0, y + 108.0);
        let n_diff = (x + 292.0, y + 364.0);
        let n_fdn = (x + 538.0, y + 364.0);
        let n_mix = (x + 538.0, y + 108.0);
        let n_out = (x + 754.0, y + 236.0); // slightly narrower final out card (`nw_out = 186`)
        let nw_out = 186.0;

        let in_port = |pos: (f32, f32)| (pos.0, pos.1 + 58.0);
        let out_port = |pos: (f32, f32), width: f32| (pos.0 + width, pos.1 + 58.0);

        let p_in = (in_rms * 3.8).clamp(0.0, 1.0);
        let p_ec = (echo_rms * 4.5 + cfg.echo_mix * 0.25).clamp(0.0, 1.0);
        let p_rv = (rev_rms * 4.2 + cfg.reverb_mix * 0.25).clamp(0.0, 1.0);
        let p_ou = (out_rms * 3.5).clamp(0.0, 1.0);

        // 1. Draw live cubic Bezier patch cables FIRST (behind node cards!)
        let speed = t * 1.15;
        // Audio In -> Ping-Pong Echo
        self.draw_dsp_wire(out_port(n_in, nw), in_port(n_echo), wire_audio, alpha, speed, p_in, 0.0);
        // Audio In -> All-Pass Diffuser (Reverb branch)
        self.draw_dsp_wire(out_port(n_in, nw), in_port(n_diff), wire_audio, alpha, speed + 0.15, p_in, 0.0);
        // Audio In -> Equal-Power Mix (Dry path)
        self.draw_dsp_wire(out_port(n_in, nw), (n_mix.0, n_mix.1 + 78.0), [142.0, 154.0, 182.0], alpha * 0.8, speed + 0.3, p_in, 0.0);
        // Ping-Pong Echo -> Self Feedback + Analog LP Loop (glowing coral loop underneath Echo node!)
        self.draw_dsp_wire(out_port(n_echo, nw), in_port(n_echo), wire_fb, alpha, speed * 1.35, p_ec, 102.0);
        // Ping-Pong Echo -> Equal-Power Mix
        self.draw_dsp_wire(out_port(n_echo, nw), in_port(n_mix), wire_audio, alpha, speed + 0.2, p_ec, 0.0);
        // Ping-Pong Echo -> All-Pass Diffuser (70% cross-send so echoes bloom into the reverb hall!)
        self.draw_dsp_wire(out_port(n_echo, nw), (n_diff.0, n_diff.1 + 38.0), wire_send, alpha * 0.9, speed + 0.4, p_ec, 0.0);
        // All-Pass Diffuser -> 8-Ch Hadamard FDN
        self.draw_dsp_wire(out_port(n_diff, nw), in_port(n_fdn), wire_audio, alpha, speed + 0.1, p_rv, 0.0);
        // 8-Ch Hadamard FDN -> Equal-Power Mix
        self.draw_dsp_wire(out_port(n_fdn, nw), (n_mix.0, n_mix.1 + 92.0), wire_fb, alpha, speed + 0.35, p_rv, 0.0);
        // Equal-Power Mix -> Stereo Out
        self.draw_dsp_wire(out_port(n_mix, nw), in_port(n_out), col_probe, alpha, speed + 0.5, p_ou, 0.0);

        // 2. Draw all 6 live NodeDSP module cards with real-time parameter values & RMS meters!
        let echo_l1 = format!("TIME {:.0}ms  ·  FB {:.0}%", cfg.echo_time_ms, cfg.echo_feedback * 100.0);
        let lp_khz = (6.8 - cfg.echo_feedback * 3.2).max(2.0);
        let echo_l2 = format!("LP DAMP {:.1}kHz · PING-PONG", lp_khz);
        let rt60 = 0.30 + cfg.reverb_space * 2.4 + cfg.reverb_space.powi(3) * 15.5;
        let fdn_l1 = format!("SPACE {:.0}%  ·  RT60 {:.1}s", cfg.reverb_space * 100.0, rt60);
        let mix_l1 = format!("ECHO {:.0}%  ·  REV {:.0}%", cfg.echo_mix * 100.0, cfg.reverb_mix * 100.0);
        let dry_pct = (1.0 - cfg.echo_mix.max(cfg.reverb_mix).powi(2)).sqrt() * 100.0;
        let mix_l2 = format!("DRY {:.0}% · EQUAL-POWER", dry_pct);

        self.draw_dsp_node(n_in.0, n_in.1, nw, nh, col_source, "AUDIO IN", "STEREO L / R", "44.1 kHz · 32-BIT", p_in, false, true, alpha);
        self.draw_dsp_node(n_echo.0, n_echo.1, nw, nh, col_time, "PING-PONG ECHO", &echo_l1, &echo_l2, p_ec, true, true, alpha);
        self.draw_dsp_node(n_diff.0, n_diff.1, nw, nh, col_mod, "ALL-PASS DIFF", "4x SCHROEDER", "PRE-DELAY + SMEAR", p_in.max(p_rv), true, true, alpha);
        self.draw_dsp_node(n_fdn.0, n_fdn.1, nw, nh, col_time, "8-CH FDN REVERB", &fdn_l1, "HADAMARD 8x8 + MOD", p_rv, true, true, alpha);
        self.draw_dsp_node(n_mix.0, n_mix.1, nw, nh, col_probe, "STEREO MIXER", &mix_l1, &mix_l2, p_ou, true, true, alpha);
        self.draw_dsp_node(n_out.0, n_out.1, nw_out, nh, col_probe, "AUDIO OUT", "STEREO BUS", "ZERO-ALLOC RT", p_ou, true, false, alpha);

        // Crisp dark window border
        self.draw_rect_stroke(x, y, w, h, [72.0, 84.0, 114.0], 2.0, alpha);
    }

    fn to_bgra_bytes(&mut self, fade: f32) -> &[u8] {
        let f = fade.clamp(0.0, 1.0);
        for (i, &[r, g, b]) in self.rgb.iter().enumerate() {
            let rr = 236.0 + (r - 236.0) * f;
            let gg = 236.0 + (g - 236.0) * f;
            let bb = 234.0 + (b - 234.0) * f;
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

    let synth_events = build_synth_events();
    let mut next_ev = 0usize;

    let mut synth = PluckSynth::new(SAMPLE_RATE);
    let mut engine = ElephantEngine::new(SAMPLE_RATE);
    let mut neon_renderer = NeonElephantRenderer::new();
    let stage_paths: ElephantStagePaths = elephant_stage_paths();
    let body_trace = TracePath::from_stage_pts(&stage_paths.body);
    let ear_trace = TracePath::from_stage_pts(&stage_paths.ear);
    let tusk_trace = TracePath::from_stage_pts(&stage_paths.tusk);
    let eye_trace = TracePath::from_stage_pts(&stage_paths.eye);

    let mut frame = ReelFrame::new();

    let mut in_l = [0.0f32; SAMPLES_PER_FRAME];
    let mut in_r = [0.0f32; SAMPLES_PER_FRAME];
    let mut out_l = [0.0f32; SAMPLES_PER_FRAME];
    let mut out_r = [0.0f32; SAMPLES_PER_FRAME];
    let mut stereo_wav: Vec<f32> = Vec::with_capacity(TOTAL_FRAMES * SAMPLES_PER_FRAME * 2);

    let mut smooth_input = 0.0f32;
    let mut smooth_bloom = 0.0f32;
    let mut smooth_ghosts = [0.0f32; NUM_ECHO_GHOSTS];

    let stdout = io::stdout();
    let mut out_writer = BufWriter::with_capacity(WIDTH * HEIGHT * 4, stdout.lock());

    let mut dry_sq = 0.0f64;
    let mut dry_n = 0usize;
    let mut wet_sq = 0.0f64;
    let mut wet_n = 0usize;

    for frame_idx in 0..TOTAL_FRAMES {
        let t = frame_idx as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;
        let cfg = elephant_params_at(t);

        // 1. Live audio synthesis -> ElephantEngine (real-time Stereo Echo + 8-channel FDN Reverb)
        for i in 0..SAMPLES_PER_FRAME {
            let sample_t = t + i as f32 / SAMPLE_RATE;
            while next_ev < synth_events.len() && synth_events[next_ev].0 <= sample_t {
                let (_, note, vel, pan) = synth_events[next_ev];
                synth.note_on(note, vel, pan);
                next_ev += 1;
            }
            let [sl, sr] = synth.render_stereo();
            in_l[i] = sl;
            in_r[i] = sr;
        }

        engine.process_block(&in_l, &in_r, &mut out_l, &mut out_r, &cfg);

        let end_fade = if t > DURATION_S as f32 - 0.55 {
            1.0 - ease_in_out((t - (DURATION_S as f32 - 0.55)) / 0.55)
        } else {
            1.0
        };
        for i in 0..SAMPLES_PER_FRAME {
            let yl = (out_l[i] * 0.92 * end_fade).tanh();
            let yr = (out_r[i] * 0.92 * end_fade).tanh();
            out_l[i] = yl;
            out_r[i] = yr;
            stereo_wav.push(yl);
            stereo_wav.push(yr);
            let m = 0.5 * (yl + yr);
            if t < 3.8 {
                dry_sq += (m as f64) * (m as f64);
                dry_n += 1;
            } else if t > 10.6 && t < 15.0 {
                wet_sq += (m as f64) * (m as f64);
                wet_n += 1;
            }
        }

        let tel = engine.telemetry();
        let atk = 1.0 - (-dt * 20.0).exp();
        let rel = 1.0 - (-dt * 6.0).exp();
        smooth_input += (tel.input_rms - smooth_input) * if tel.input_rms > smooth_input { atk } else { rel };
        smooth_bloom += (tel.bloom_energy - smooth_bloom) * if tel.bloom_energy > smooth_bloom { atk } else { rel * 0.7 };
        for g in 0..NUM_ECHO_GHOSTS {
            let k = if tel.echo_ghosts[g] > smooth_ghosts[g] { atk } else { rel };
            smooth_ghosts[g] += (tel.echo_ghosts[g] - smooth_ghosts[g]) * k;
        }

        // 2. Compute smooth 5-act process timeline variables!
        // Act 1 (0.0..3.4s): Vector drawing on crisp Inkscape drafting grid
        let p_body = ease_in_out((t - 0.12) / 1.65);
        let p_ear = ease_in_out((t - 1.77) / 0.68);
        let p_tusk = ease_in_out((t - 2.45) / 0.45);
        let p_eye = ease_in_out((t - 2.90) / 0.22);

        // Act 2 (3.4..6.0s): Lights dim into dark smoked glass & neon tubes flicker/ignite!
        let dark_reveal = ease_in_out((t - 3.40) / 0.78);
        let raw_ig = ease_in_out((t - 3.70) / 0.90);
        let strike_flicker = if t > 3.70 && t < 4.50 {
            let flick = ((t * 43.0).sin() * (t * 71.0).cos()).abs();
            if flick < 0.28 { 0.42 } else { 1.0 }
        } else {
            1.0
        };
        let neon_ignition = (raw_ig * strike_flicker).clamp(0.0, 1.0);

        // Act 3 (6.0..9.6s): Smooth cut to live NodeDSP visual patch mixer showing the exact DSP graph!
        let nodedsp_in = ease_in_out((t - 6.00) / 0.35);
        let nodedsp_out = 1.0 - ease_in_out((t - 9.25) / 0.35);
        let nodedsp_alpha = (nodedsp_in * nodedsp_out).clamp(0.0, 1.0);

        // Act 4 (9.6..12.6s): Layer-by-layer hardware VST assembly!
        let chamber_reveal = ease_in_out((t - 9.55) / 0.75);
        let sheen_reveal = ease_in_out((t - 9.95) / 0.70);
        let chassis_reveal = ease_in_out((t - 10.20) / 0.80);
        let header_reveal = ease_in_out((t - 10.65) / 0.60);
        let knob_reveals = [
            ease_in_out((t - 11.05) / 0.38),
            ease_in_out((t - 11.25) / 0.38),
            ease_in_out((t - 11.45) / 0.38),
            ease_in_out((t - 11.65) / 0.38),
            ease_in_out((t - 11.85) / 0.38),
        ];

        // 3. Studio Background + Act 1 Inkscape Drafting Grid
        let gallery_t = ease_in_out((t - 6.0) / 1.2);
        let grid_alpha = (1.0 - ease_in_out((t - 3.30) / 0.70)).clamp(0.0, 1.0);
        frame.clear_studio_bg(gallery_t, grid_alpha);

        let cx = WIDTH as f32 * 0.5;
        let ink_dark = [30.0, 30.0, 34.0];
        let ink_mid = [86.0, 86.0, 94.0];

        // Persistent Top Hook & Setup Description (stays steady across all 5 acts!)
        frame.draw_text(
            NeonWeight::Medium,
            "DAY 5 OF DAILY VSTS",
            cx,
            174.0,
            23.0,
            3.8,
            TextAlign::Center,
            ink_mid,
            0.94,
        );
        frame.draw_text(
            NeonWeight::Light,
            "NEON ELEPHANT",
            cx,
            250.0,
            80.0,
            9.5,
            TextAlign::Center,
            ink_dark,
            0.96,
        );
        frame.draw_line(cx - 250.0, 306.0, cx + 250.0, 306.0, [168.0, 168.0, 164.0], 1.5, 0.85);
        frame.draw_text(
            NeonWeight::Medium,
            "REVERB & ECHO  ·  INKSCAPE SVG TO RUST VST",
            cx,
            346.0,
            21.0,
            2.2,
            TextAlign::Center,
            ink_mid,
            0.94,
        );

        // Live 5-Act Process Step Tag neatly above the hero unit
        let step_caption = if t < 3.4 {
            "01  ·  INKSCAPE VECTOR ART  (elephant.svg)"
        } else if t < 6.0 {
            "02  ·  REAL-TIME GLASS NEON SHADER"
        } else if t < 9.6 {
            "03  ·  NODE DSP MIXER CONFIGURATION"
        } else if t < 12.6 {
            "04  ·  ASSEMBLING THE HARDWARE VST"
        } else {
            "05  ·  LIVE STEREO ECHO & FDN REVERB"
        };
        frame.draw_text(
            NeonWeight::Regular,
            step_caption,
            cx,
            534.0,
            19.5,
            2.0,
            TextAlign::Center,
            [102.0, 102.0, 110.0],
            0.92,
        );

        // Skip drawing the underlying VST layers when the NodeDSP Mixer cut is 100% opaque
        let vst_vis = 1.0 - nodedsp_alpha;
        if vst_vis > 0.005 {

        // 4. Hardware Enclosure Layer (Act 3+)
        if chassis_reveal > 0.005 {
            frame.draw_unit_shadow(chassis_reveal);
            frame.blit_chassis(chassis_reveal);

            // Recessed CNC aluminum bevel around display bay
            let sx0 = STAGE_DST_X;
            let sy0 = STAGE_DST_Y;
            let sw = STAGE_DST_W;
            let sh = STAGE_DST_H;
            frame.draw_line(sx0 - 1.5, sy0 + sh + 1.5, sx0 + sw + 1.5, sy0 + sh + 1.5, [242.0, 242.0, 238.0], 1.8, 0.95 * chassis_reveal);
            frame.draw_line(sx0 + sw + 1.5, sy0 - 1.5, sx0 + sw + 1.5, sy0 + sh + 1.5, [240.0, 240.0, 236.0], 1.8, 0.90 * chassis_reveal);
            frame.draw_line(sx0 - 1.5, sy0 - 1.5, sx0 + sw + 1.5, sy0 - 1.5, [146.0, 146.0, 144.0], 1.8, 0.92 * chassis_reveal);
            frame.draw_line(sx0 - 1.5, sy0 - 1.5, sx0 - 1.5, sy0 + sh + 1.5, [152.0, 152.0, 150.0], 1.8, 0.90 * chassis_reveal);
        }

        // Hardware Header Typography engraved on the Satin-Silver Chassis (Act 3+)
        if header_reveal > 0.005 {
            let hy = UNIT_Y + 28.0 * UNIT_SCALE;
            frame.draw_text(
                NeonWeight::Regular,
                "NEON ELEPHANT",
                STAGE_DST_X + 2.0,
                hy,
                23.5 * UNIT_SCALE,
                1.8 * UNIT_SCALE,
                TextAlign::Left,
                [28.0, 28.0, 32.0],
                0.96 * header_reveal,
            );
            frame.draw_line(
                STAGE_DST_X + 198.0 * UNIT_SCALE,
                hy - 11.0,
                STAGE_DST_X + 198.0 * UNIT_SCALE,
                hy + 11.0,
                [156.0, 156.0, 152.0],
                1.2,
                header_reveal,
            );
            frame.draw_text(
                NeonWeight::Regular,
                "REVERB & ECHO",
                STAGE_DST_X + 212.0 * UNIT_SCALE,
                hy + 0.5,
                13.0 * UNIT_SCALE,
                0.85 * UNIT_SCALE,
                TextAlign::Left,
                [56.0, 56.0, 62.0],
                0.95 * header_reveal,
            );
            frame.draw_text(
                NeonWeight::Regular,
                "RUST VST LAB  ·  VST3 / CLAP",
                STAGE_DST_X + STAGE_DST_W - 2.0,
                hy + 0.5,
                12.0 * UNIT_SCALE,
                0.65 * UNIT_SCALE,
                TextAlign::Right,
                [76.0, 76.0, 82.0],
                0.94 * header_reveal,
            );
        }

        // 5. Stage Region: Seamless Cross-Transition from Inkscape Vector Drawing -> Neon SDF -> Recessed Smoked-Glass Chamber!
        // During Act 1, frame the drafting artboard cleanly with Inkscape crop ticks
        if grid_alpha > 0.01 {
            frame.draw_rect_filled(STAGE_DST_X, STAGE_DST_Y, STAGE_DST_W, STAGE_DST_H, [252.0, 252.0, 250.0], 0.55 * grid_alpha);
            frame.draw_rect_stroke(STAGE_DST_X, STAGE_DST_Y, STAGE_DST_W, STAGE_DST_H, [186.0, 190.0, 198.0], 1.5, 0.85 * grid_alpha);
            // Tiny Inkscape file tag in top-left of artboard
            frame.draw_text(
                NeonWeight::Regular,
                "elephant.svg  ·  4 paths  ·  cubic bezier",
                STAGE_DST_X + 14.0,
                STAGE_DST_Y + 20.0,
                15.0,
                0.5,
                TextAlign::Left,
                [122.0, 128.0, 140.0],
                0.88 * grid_alpha,
            );
        }

        // Render and blit the live smoked-glass Neon Elephant stage once Act 2 begins
        if dark_reveal > 0.005 {
            neon_renderer.render_staged(
                cfg.echo_time_ms,
                cfg.echo_feedback,
                cfg.echo_mix,
                cfg.reverb_space,
                cfg.reverb_mix,
                t,
                smooth_input,
                &smooth_ghosts,
                smooth_bloom,
                neon_ignition,
                chamber_reveal,
                sheen_reveal,
            );
            frame.blit_stage(&neon_renderer.rgba, dark_reveal);
            frame.draw_rect_stroke(
                STAGE_DST_X,
                STAGE_DST_Y,
                STAGE_DST_W,
                STAGE_DST_H,
                [20.0, 20.0, 26.0],
                2.2,
                dark_reveal,
            );
        }

        // Overlay the exact live-traced Inkscape vector strokes (fading smoothly out as neon ignites!)
        let vector_alpha = (1.0 - ease_in_out((t - 3.65) / 0.65)).clamp(0.0, 1.0);
        if vector_alpha > 0.005 {
            // Subtle light ink color shifts to luminous guide outline right as background dims
            let dim_mix = dark_reveal;
            let body_col = [
                24.0 + (225.0 - 24.0) * dim_mix,
                24.0 + (185.0 - 24.0) * dim_mix,
                28.0 + (200.0 - 28.0) * dim_mix,
            ];
            let ear_col = [
                108.0 + (160.0 - 108.0) * dim_mix,
                112.0 + (225.0 - 112.0) * dim_mix,
                120.0 + (240.0 - 120.0) * dim_mix,
            ];
            let tusk_col = [
                120.0 + (240.0 - 120.0) * dim_mix,
                112.0 + (205.0 - 112.0) * dim_mix,
                96.0 + (130.0 - 96.0) * dim_mix,
            ];

            frame.draw_traced_path(&body_trace, p_body, body_col, 3.6, vector_alpha);
            frame.draw_traced_path(&ear_trace, p_ear, ear_col, 3.4, vector_alpha);
            frame.draw_traced_path(&tusk_trace, p_tusk, tusk_col, 3.2, vector_alpha);
            frame.draw_traced_path(&eye_trace, p_eye, ear_col, 3.0, vector_alpha);

            // Authentic Inkscape square anchor nodes popping in during Act 1!
            let node_alpha = vector_alpha * (1.0 - dark_reveal);
            frame.draw_anchor_nodes(&stage_paths.body_anchors, p_body, node_alpha);
            frame.draw_anchor_nodes(&stage_paths.ear_anchors, p_ear, node_alpha);
            frame.draw_anchor_nodes(&stage_paths.tusk_anchors, p_tusk, node_alpha);

            // Active Bezier drafting pen tip cursor while drawing (`t < 3.90s`)
            let pen_tip = if p_body < 1.0 {
                body_trace.tip_at(p_body)
            } else if p_ear < 1.0 {
                ear_trace.tip_at(p_ear)
            } else if p_tusk < 1.0 {
                tusk_trace.tip_at(p_tusk)
            } else if p_eye < 1.0 {
                eye_trace.tip_at(p_eye)
            } else {
                None
            };
            if let Some((px, py)) = pen_tip {
                frame.draw_circle_filled(px, py, 10.5, [255.0, 78.0, 118.0], 0.28 * node_alpha);
                frame.draw_circle_filled(px, py, 4.5, [255.0, 78.0, 118.0], 0.96 * node_alpha);
                frame.draw_circle_filled(px, py, 2.0, [255.0, 255.0, 255.0], 0.98 * node_alpha);
            }
        }

        // 6. Five Conical Brushed-Aluminum Rotary Knobs dropping cleanly onto the deck in Act 3 & animating live in Act 4!
        let knob_y = STAGE_DST_Y + STAGE_DST_H + 62.0 * UNIT_SCALE;
        let spacing = 158.0 * UNIT_SCALE;
        let time_norm = ((cfg.echo_time_ms - 40.0) / 1160.0).clamp(0.0, 1.0);
        let time_str = format!("{:.0} ms", cfg.echo_time_ms);
        let fb_str = format!("{:.0}%", cfg.echo_feedback * 100.0);
        let emix_str = format!("{:.0}%", cfg.echo_mix * 100.0);
        let space_str = format!("{:.0}%", cfg.reverb_space * 100.0);
        let rmix_str = format!("{:.0}%", cfg.reverb_mix * 100.0);

        frame.draw_gallery_knob(cx - spacing * 2.0, knob_y, time_norm, "ECHO TIME", &time_str, knob_reveals[0]);
        frame.draw_gallery_knob(cx - spacing, knob_y, cfg.echo_feedback / 0.96, "FEEDBACK", &fb_str, knob_reveals[1]);
        frame.draw_gallery_knob(cx, knob_y, cfg.echo_mix, "ECHO MIX", &emix_str, knob_reveals[2]);
        frame.draw_gallery_knob(cx + spacing, knob_y, cfg.reverb_space, "SPACE", &space_str, knob_reveals[3]);
        frame.draw_gallery_knob(cx + spacing * 2.0, knob_y, cfg.reverb_mix, "REVERB MIX", &rmix_str, knob_reveals[4]);
        } // end if vst_vis > 0.005

        // Act 3 Cut: Live NodeDSP Visual Scratch-Style DSP Mixer showing exact ElephantEngine patch!
        if nodedsp_alpha > 0.005 {
            frame.draw_nodedsp_mixer_cut(
                &cfg,
                t,
                tel.input_rms,
                tel.echo_rms,
                tel.reverb_rms,
                tel.output_rms,
                nodedsp_alpha,
            );
        }

        // 7. Live Stereo Audio Output Waveform (dry charcoal -> luminous coral-pink L + ice-cyan R as FX bloom!)
        let wx = 104.0;
        let wy = 1365.0;
        let ww = WIDTH as f32 - 208.0;
        let wh = 132.0;
        let mid_y = wy + wh * 0.5;
        frame.draw_line(wx, mid_y, wx + ww, mid_y, [176.0, 176.0, 174.0], 1.6, 0.78);

        let fx_color_t = (cfg.reverb_mix * 0.8 + cfg.echo_mix * 0.8).clamp(0.0, 1.0);
        let col_l = [
            38.0 + (224.0 - 38.0) * fx_color_t,
            38.0 + (66.0 - 38.0) * fx_color_t,
            44.0 + (108.0 - 44.0) * fx_color_t,
        ];
        let col_r = [
            60.0 + (24.0 - 60.0) * fx_color_t,
            60.0 + (168.0 - 60.0) * fx_color_t,
            68.0 + (206.0 - 68.0) * fx_color_t,
        ];
        let step = 4usize;
        let npts = SAMPLES_PER_FRAME / step;
        let mut pxl = wx;
        let mut pyl = mid_y - out_l[0].clamp(-1.0, 1.0) * (wh * 0.44);
        let mut pxr = wx;
        let mut pyr = mid_y - out_r[0].clamp(-1.0, 1.0) * (wh * 0.44);
        for i in 1..npts {
            let nx = wx + (i as f32 / (npts - 1) as f32) * ww;
            let nyl = mid_y - out_l[i * step].clamp(-1.0, 1.0) * (wh * 0.44);
            let nyr = mid_y - out_r[i * step].clamp(-1.0, 1.0) * (wh * 0.44);
            frame.draw_line(pxr, pyr, nx, nyr, col_r, 2.6, 0.68);
            frame.draw_line(pxl, pyl, nx, nyl, col_l, 3.0, 0.88);
            pxl = nx;
            pyl = nyl;
            pxr = nx;
            pyr = nyr;
        }

        // Clean Editorial Footer
        frame.draw_text(
            NeonWeight::Regular,
            "RUST VST LAB  ·  LIVE RUST DSP  ·  VST3 / CLAP",
            cx,
            1675.0,
            20.5,
            2.2,
            TextAlign::Center,
            ink_mid,
            0.88,
        );

        let fade = if t < 0.22 {
            ease_in_out(t / 0.22)
        } else if t > DURATION_S as f32 - 0.50 {
            1.0 - ease_in_out((t - (DURATION_S as f32 - 0.50)) / 0.50)
        } else {
            1.0
        };
        let bytes = frame.to_bgra_bytes(fade);

        if let Some(dir) = preview_dir {
            // Export 5 representative process keyframes (one from each Act, including NodeDSP Mixer cut!)
            let k1 = (FPS as f32 * 2.10) as usize;  // Act 1: Mid Inkscape drawing
            let k2 = (FPS as f32 * 5.10) as usize;  // Act 2: Neon tubes ignited
            let k3 = (FPS as f32 * 7.80) as usize;  // Act 3: Cut to live NodeDSP Mixer configuration!
            let k4 = (FPS as f32 * 11.40) as usize; // Act 4: Hardware & knobs assembling
            let k5 = (FPS as f32 * 15.00) as usize; // Act 5: Full VST with live infinity-mirror echoes!
            if frame_idx == k1 || frame_idx == k2 || frame_idx == k3 || frame_idx == k4 || frame_idx == k5 {
                write_ppm_from_bgra(&format!("{dir}/neon_stinger_{frame_idx:04}.ppm"), bytes)?;
            }
        }

        out_writer.write_all(bytes)?;
    }

    out_writer.flush()?;
    write_stereo_wav_16bit(out_wav_path, SAMPLE_RATE as u32, &stereo_wav)?;

    let dry_rms = (dry_sq / dry_n.max(1) as f64).sqrt();
    let wet_rms = (wet_sq / wet_n.max(1) as f64).sqrt();
    eprintln!(
        "Streamed {} frames ({}s) | synth_notes={} | dry_rms={:.3} | wet_rms={:.3}",
        TOTAL_FRAMES,
        DURATION_S,
        synth_events.len(),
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
