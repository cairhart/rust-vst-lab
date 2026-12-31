use std::f32::consts::TAU;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};

use crate::engine::{BellifyEngine, VoiceSnapshot, MAX_BELL_VOICES};
use crate::{BellCharacterParam, BellifyParams};

const EMBEDDED_BELL_PNG: &[u8] = include_bytes!("../assets/bell.png");
const EMBEDDED_CLAPPER_PNG: &[u8] = include_bytes!("../assets/clapper.png");

// Exact normalized geometry of path1-3 (clapper) inside updated symmetrical bell.svg
const CLAPPER_REST_U: f32 = 53.820_375 / 108.814_756;
const CLAPPER_REST_V: f32 = 113.047_936 / 125.638_386;
const CLAPPER_W_NORM: f32 = 28.911_406 / 108.814_756;
const CLAPPER_H_NORM: f32 = 25.180_900 / 125.638_386;

/// Wait-free atomic bridge between the real-time Bellify audio thread and the 60fps UI.
pub struct BellBridge {
    pub activity: AtomicU32,
    pub strike: AtomicU32,
    pub input_level: AtomicU32,
    pub sound_level: AtomicU32,
    pub last_hz: AtomicU32,
    pub ring_count: AtomicU32,
    pub ui_click_seq: AtomicU32,
    pub ui_click_hz: AtomicU32,

    // Per-voice real-time pitch, envelope, velocity & trigger ID for the fading bell field
    pub voice_freq: [AtomicU32; MAX_BELL_VOICES],
    pub voice_env: [AtomicU32; MAX_BELL_VOICES],
    pub voice_vel: [AtomicU32; MAX_BELL_VOICES],
    pub voice_id: [AtomicU32; MAX_BELL_VOICES],
}

impl Default for BellBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl BellBridge {
    pub fn new() -> Self {
        Self {
            activity: AtomicU32::new(0.0f32.to_bits()),
            strike: AtomicU32::new(0.0f32.to_bits()),
            input_level: AtomicU32::new(0.0f32.to_bits()),
            sound_level: AtomicU32::new(0.0f32.to_bits()),
            last_hz: AtomicU32::new(523.25f32.to_bits()),
            ring_count: AtomicU32::new(0),
            ui_click_seq: AtomicU32::new(0),
            ui_click_hz: AtomicU32::new(0.0f32.to_bits()),
            voice_freq: std::array::from_fn(|_| AtomicU32::new(440.0f32.to_bits())),
            voice_env: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
            voice_vel: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
            voice_id: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    pub fn publish_from_audio(
        &self,
        activity: f32,
        strike: f32,
        input_level: f32,
        sound_level: f32,
        last_hz: f32,
        ring_count: u32,
        engine: &BellifyEngine,
    ) {
        self.activity.store(activity.to_bits(), Ordering::Relaxed);
        self.strike.store(strike.to_bits(), Ordering::Relaxed);
        self.input_level
            .store(input_level.to_bits(), Ordering::Relaxed);
        self.sound_level
            .store(sound_level.to_bits(), Ordering::Relaxed);
        self.last_hz.store(last_hz.to_bits(), Ordering::Relaxed);
        self.ring_count.store(ring_count, Ordering::Relaxed);

        for i in 0..MAX_BELL_VOICES {
            let snap = engine.voice_snapshot(i);
            self.voice_freq[i].store(snap.freq_hz.to_bits(), Ordering::Relaxed);
            self.voice_env[i].store(snap.env.to_bits(), Ordering::Relaxed);
            self.voice_vel[i].store(snap.velocity.to_bits(), Ordering::Relaxed);
            self.voice_id[i].store(snap.trigger_id, Ordering::Relaxed);
        }
    }

    pub fn trigger_ui_click_at_hz(&self, freq_hz: f32) {
        self.ui_click_hz.store(freq_hz.to_bits(), Ordering::Relaxed);
        self.ui_click_seq.fetch_add(1, Ordering::Release);
    }

    fn read_voice(&self, idx: usize) -> VoiceSnapshot {
        let env = f32::from_bits(self.voice_env[idx].load(Ordering::Relaxed)).clamp(0.0, 1.0);
        VoiceSnapshot {
            active: env > 1e-4,
            freq_hz: f32::from_bits(self.voice_freq[idx].load(Ordering::Relaxed)),
            env,
            velocity: f32::from_bits(self.voice_vel[idx].load(Ordering::Relaxed)).clamp(0.0, 1.0),
            trigger_id: self.voice_id[idx].load(Ordering::Relaxed),
        }
    }
}

/// Visual state for one fading bell instance mapped directly from an audio voice.
#[derive(Clone, Copy, Default)]
pub struct VisualBell {
    pub trigger_id: u32,
    pub freq_hz: f32,
    pub velocity: f32,
    /// Normalized canvas position `(u, v)` in `0..1`.
    pub u: f32,
    pub v: f32,
    /// Peak height fraction (in `0..1` of canvas height) locked at placement so bells never grow into neighbors.
    pub peak_h_frac: f32,
    /// Whether this trigger found a non-overlapping spot on the canvas.
    pub placed: bool,
    /// Smoothed opacity (`0.0` = invisible, `1.0` = crisp full ink).
    pub alpha: f32,
    /// Crisp re-strike pulse (`0.0 .. 1.0`) when an overlapping trigger pulses this bell in place!
    pub pulse: f32,
    /// Normalized pitch height factor (`0.0` = deep huge bass bell, `1.0` = tiny high bell).
    pub pitch_norm: f32,
    /// Gentle calm clapper pendulum (`-1.0 .. 1.0`).
    pub clapper_pos: f32,
    pub clapper_vel: f32,
    pub clapper_phase: f32,
}

/// Maps frequency (65 Hz .. 4200 Hz) to normalized `0.0` (deepest bass) .. `1.0` (highest chime).
pub fn freq_to_pitch_norm(freq_hz: f32) -> f32 {
    let f = freq_hz.clamp(65.0, 4200.0);
    let lo = 65.0f32.log2();
    let hi = 4200.0f32.log2();
    ((f.log2() - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// Inverse mapping: clicking lower on canvas rings a deep big bell, higher rings a little chime.
pub fn canvas_v_to_freq(v: f32) -> f32 {
    let p_norm = (1.0 - v.clamp(0.08, 0.92)) / 0.84;
    let lo = 110.0f32.log2(); // A2
    let hi = 2093.0f32.log2(); // C7
    2.0f32.powf(lo + p_norm.clamp(0.0, 1.0) * (hi - lo))
}

/// Base target height fraction from pitch + sound loudness (before optional shrink-to-fit packing).
pub fn target_bell_height_fraction(pitch_norm: f32, velocity: f32) -> f32 {
    // Low pitch -> big monumental bell (~0.48); high pitch -> delicate little bell (~0.075)
    let pitch_size = 0.075 + (1.0 - pitch_norm).powf(1.55) * 0.40;
    let sound_size = 0.72 + 0.36 * velocity.clamp(0.0, 1.0).sqrt();
    (pitch_size * sound_size).clamp(0.065, 0.50)
}

/// Current rendered height fraction (blooms from 0.86x -> 0.94x, and pulses cleanly to 1.0x
/// of its locked `peak_h_frac` so it NEVER exceeds its non-overlapping reserved bounding box!).
pub fn rendered_bell_height_fraction(bell: &VisualBell) -> f32 {
    let bloom = 0.86 + 0.08 * bell.alpha.clamp(0.0, 1.0) + 0.06 * bell.pulse.clamp(0.0, 1.0);
    bell.peak_h_frac * bloom
}

/// Effective rendered opacity including any active in-place re-strike pulse.
pub fn rendered_bell_alpha(bell: &VisualBell) -> f32 {
    (bell.alpha + bell.pulse * 0.42).clamp(0.0, 0.98)
}

#[inline]
fn boxes_overlap(
    u1: f32,
    v1: f32,
    w1: f32,
    h1: f32,
    u2: f32,
    v2: f32,
    w2: f32,
    h2: f32,
    pad_u: f32,
    pad_v: f32,
) -> bool {
    (u1 - u2).abs() < 0.5 * (w1 + w2) + pad_u && (v1 - v2).abs() < 0.5 * (h1 + h2) + pad_v
}

/// Finds a strictly non-overlapping `(u, v, peak_h_frac)` for a new bell against all currently
/// visible bells in `bells` (ignoring `self_idx`). Returns `None` if no open pocket exists.
pub fn find_non_overlapping_slot(
    bells: &[VisualBell; MAX_BELL_VOICES],
    self_idx: usize,
    trigger_id: u32,
    freq_hz: f32,
    velocity: f32,
    bell_aspect: f32,
    canvas_aspect: f32,
    preferred_pos: Option<(f32, f32)>,
) -> Option<(f32, f32, f32)> {
    let p = freq_to_pitch_norm(freq_hz);
    let base_h = target_bell_height_fraction(p, velocity);
    let safe_canvas_aspect = canvas_aspect.max(0.25);

    // Crisp breathing space between bells (~2% of smaller dimension)
    let pad_v = 0.020f32;
    let pad_u = pad_v / safe_canvas_aspect;

    let fits = |u: f32, v: f32, h: f32| -> bool {
        let w = h * bell_aspect / safe_canvas_aspect;
        let half_w = w * 0.5;
        let half_h = h * 0.5;
        // Keep the entire bell cleanly inside canvas margins (leaving room for top header & ground shadow)
        if u - half_w < 0.04
            || u + half_w > 0.96
            || v - half_h < 0.08
            || v + half_h > 0.94
        {
            return false;
        }
        for (j, other) in bells.iter().enumerate() {
            if j == self_idx || !other.placed || other.alpha <= 0.008 {
                continue;
            }
            let oh = other.peak_h_frac;
            let ow = oh * bell_aspect / safe_canvas_aspect;
            if boxes_overlap(u, v, w, h, other.u, other.v, ow, oh, pad_u, pad_v) {
                return false;
            }
        }
        true
    };

    // Preferred vertical band by frequency: low/big bells near bottom-center, high/little bells higher
    let band_v_center = 0.64 - p * 0.34; // ~0.64 (low) .. ~0.30 (high)
    let seed = trigger_id.wrapping_mul(2_654_435_761);

    // Try full ideal size first, then gracefully step down if canvas is busy
    const SCALE_STEPS: [f32; 5] = [1.0, 0.82, 0.66, 0.52, 0.40];
    for &scale in &SCALE_STEPS {
        let h = (base_h * scale).max(0.058);
        let w = h * bell_aspect / safe_canvas_aspect;
        let min_u = (0.04 + w * 0.5).min(0.5);
        let max_u = (0.96 - w * 0.5).max(0.5);
        let min_v = (0.08 + h * 0.5).min(0.5);
        let max_v = (0.94 - h * 0.5).max(0.5);

        // 1. Direct click position if user clicked an open spot
        if let Some((cu, cv)) = preferred_pos {
            let u = cu.clamp(min_u, max_u);
            let v = cv.clamp(min_v, max_v);
            if fits(u, v, h) {
                return Some((u, v, h));
            }
        }

        // 2. Sample 48 well-distributed candidates biased toward the bell's frequency band first,
        //    then expanding smoothly across the entire open canvas!
        for k in 0..48u32 {
            let idx = seed.wrapping_add(k.wrapping_mul(1_013_904_223));
            // Low-discrepancy golden-ratio pair in 0..1
            let g1 = ((idx as f64) * 0.618_033_988_75).fract() as f32;
            let g2 = ((idx as f64) * 0.754_877_666_25).fract() as f32;

            let (u, v) = if k < 20 {
                // Frequency-band biased placement
                let span_u = (max_u - min_u) * (0.45 + p * 0.55);
                let u_cand = (0.5 + (g1 - 0.5) * span_u).clamp(min_u, max_u);
                let span_v = 0.22 + p * 0.24;
                let v_cand = (band_v_center + (g2 - 0.5) * span_v).clamp(min_v, max_v);
                (u_cand, v_cand)
            } else {
                // Full-canvas open-pocket search
                let u_cand = min_u + g1 * (max_u - min_u);
                let v_cand = min_v + g2 * (max_v - min_v);
                (u_cand, v_cand)
            };

            if fits(u, v, h) {
                return Some((u, v, h));
            }
        }
    }

    None
}

/// Synchronizes all 24 visual bell slots with real-time audio voice snapshots, strictly
/// guaranteeing that no two visible bells ever overlap — if a new trigger would overlap an
/// existing bell (or no open pocket remains), it pulses that existing bell in place instead!
pub fn sync_bell_field(
    bells: &mut [VisualBell; MAX_BELL_VOICES],
    snapshots: &[VoiceSnapshot; MAX_BELL_VOICES],
    bell_aspect: f32,
    canvas_aspect: f32,
    pending_click_pos: &mut Option<(f32, f32)>,
    dt: f32,
) {
    let safe_canvas_aspect = canvas_aspect.max(0.25);

    for i in 0..MAX_BELL_VOICES {
        let snap = snapshots[i];

        // Newly triggered voice in slot `i`
        if snap.trigger_id != 0 && snap.trigger_id != bells[i].trigger_id && snap.env > 0.005 {
            let preferred = pending_click_pos.take();

            // 1. If the user clicked directly on an existing visible bell, pulse THAT bell in place!
            let clicked_existing = preferred.and_then(|(cu, cv)| {
                bells.iter().enumerate().find_map(|(j, other)| {
                    if j == i || !other.placed || other.alpha <= 0.01 {
                        return None;
                    }
                    let oh = other.peak_h_frac;
                    let ow = oh * bell_aspect / safe_canvas_aspect;
                    if (cu - other.u).abs() <= ow * 0.55 && (cv - other.v).abs() <= oh * 0.55 {
                        Some(j)
                    } else {
                        None
                    }
                })
            });

            if let Some(target_idx) = clicked_existing {
                pulse_existing_bell(&mut bells[target_idx], snap.velocity, snap.trigger_id);
                bells[i].trigger_id = snap.trigger_id;
                bells[i].placed = false;
                bells[i].alpha = 0.0;
                bells[i].pulse = 0.0;
            } else {
                // 2. Otherwise try to find a strictly non-overlapping pocket on the canvas
                let placement = find_non_overlapping_slot(
                    bells,
                    i,
                    snap.trigger_id,
                    snap.freq_hz,
                    snap.velocity,
                    bell_aspect,
                    safe_canvas_aspect,
                    preferred,
                );

                if let Some((u, v, peak_h)) = placement {
                    let b = &mut bells[i];
                    b.trigger_id = snap.trigger_id;
                    b.freq_hz = snap.freq_hz;
                    b.velocity = snap.velocity;
                    b.pitch_norm = freq_to_pitch_norm(snap.freq_hz);
                    b.u = u;
                    b.v = v;
                    b.peak_h_frac = peak_h;
                    b.placed = true;
                    b.alpha = 0.0;
                    b.pulse = 0.65;
                    let dir = if (snap.trigger_id & 1) == 0 { 1.0 } else { -1.0 };
                    b.clapper_pos = 0.0;
                    b.clapper_vel = dir * (1.2 + snap.velocity * 1.1);
                    b.clapper_phase = (snap.trigger_id as f32) * 1.37;
                } else {
                    // 3. No open pocket -> pulse the existing bell closest in pitch/position instead!
                    let p_new = freq_to_pitch_norm(snap.freq_hz);
                    let target_v = 0.64 - p_new * 0.34;
                    let best_idx = bells
                        .iter()
                        .enumerate()
                        .filter(|&(j, o)| j != i && o.placed && o.alpha > 0.008)
                        .min_by(|(_, a), (_, b)| {
                            let da = (a.pitch_norm - p_new).abs() * 1.4 + (a.v - target_v).abs();
                            let db = (b.pitch_norm - p_new).abs() * 1.4 + (b.v - target_v).abs();
                            da.total_cmp(&db)
                        })
                        .map(|(j, _)| j);
                    if let Some(target_idx) = best_idx {
                        pulse_existing_bell(&mut bells[target_idx], snap.velocity, snap.trigger_id);
                    }
                    bells[i].trigger_id = snap.trigger_id;
                    bells[i].placed = false;
                    bells[i].alpha = 0.0;
                    bells[i].pulse = 0.0;
                }
            }
        }

        let b = &mut bells[i];
        b.pulse *= (-dt / 0.24).exp();
        if b.pulse < 0.004 {
            b.pulse = 0.0;
        }

        let target_alpha = if b.placed && snap.active && snap.trigger_id == b.trigger_id {
            (snap.env.powf(0.52) * (0.34 + 0.66 * b.velocity)).clamp(0.0, 0.96)
        } else if b.placed && b.pulse > 0.02 {
            // Keep a pulsed bell visible briefly while its pulse rings out
            (b.pulse * 0.72).clamp(0.0, 0.96)
        } else {
            0.0
        };

        let rate = if target_alpha > b.alpha { 14.0 } else { 4.4 };
        let k = 1.0 - (-rate * dt).exp();
        b.alpha += (target_alpha - b.alpha) * k;
        if b.alpha < 0.006 && target_alpha == 0.0 && b.pulse < 0.005 {
            b.alpha = 0.0;
            b.placed = false;
        }

        // Calm weighted clapper swing while this bell is ringing or pulsing
        if b.placed && (b.alpha > 0.01 || b.pulse > 0.01) {
            let active_env = if snap.trigger_id == b.trigger_id {
                snap.env.max(b.pulse * 0.6)
            } else {
                b.pulse * 0.6
            };
            if active_env > 0.015 {
                b.clapper_phase =
                    (b.clapper_phase + dt * TAU * (0.95 + b.pitch_norm * 0.45)) % TAU;
            }
            let drive = if active_env > 0.015 {
                b.clapper_phase.sin() * (active_env * 16.0)
            } else {
                0.0
            };
            let damping = if active_env > 0.015 { 4.8 } else { 6.5 };
            let accel = -42.0 * b.clapper_pos - damping * b.clapper_vel + drive;
            b.clapper_vel = (b.clapper_vel + accel * dt).clamp(-3.2, 3.2);
            b.clapper_pos = (b.clapper_pos + b.clapper_vel * dt).clamp(-1.0, 1.0);
        } else {
            b.clapper_pos = 0.0;
            b.clapper_vel = 0.0;
        }
    }
}

fn pulse_existing_bell(bell: &mut VisualBell, velocity: f32, trigger_id: u32) {
    bell.pulse = (bell.pulse + 0.65 + velocity * 0.35).min(1.0);
    bell.alpha = bell.alpha.max((0.45 + velocity * 0.45).clamp(0.0, 0.96));
    let dir = if bell.clapper_pos >= 0.0 { -1.0 } else { 1.0 };
    let sign = if (trigger_id & 1) == 0 { dir } else { -dir };
    bell.clapper_vel = (bell.clapper_vel + sign * (1.2 + velocity * 1.1)).clamp(-3.2, 3.2);
}

struct BellArt {
    bell_tex: TextureHandle,
    clapper_tex: TextureHandle,
    aspect: f32,
}

pub struct BellUiState {
    bells: [VisualBell; MAX_BELL_VOICES],
    pending_click_pos: Option<(f32, f32)>,
    time_s: f32,
    bell_art: Option<BellArt>,
}

impl Default for BellUiState {
    fn default() -> Self {
        Self {
            bells: [VisualBell::default(); MAX_BELL_VOICES],
            pending_click_pos: None,
            time_s: 0.0,
            bell_art: None,
        }
    }
}

impl BellUiState {
    fn load_bell_art(&mut self, ctx: &egui::Context, prefer_disk: bool) {
        if prefer_disk {
            for path in candidate_disk_paths("bell.png") {
                if path.exists() {
                    if let Ok(bell_bytes) = std::fs::read(&path) {
                        let clapper_bytes = path
                            .with_file_name("clapper.png")
                            .exists()
                            .then(|| std::fs::read(path.with_file_name("clapper.png")).ok())
                            .flatten();
                        let clapper_slice = clapper_bytes
                            .as_deref()
                            .unwrap_or(EMBEDDED_CLAPPER_PNG);
                        if let Some(art) = decode_bell_art(ctx, &bell_bytes, clapper_slice) {
                            self.bell_art = Some(art);
                            return;
                        }
                    }
                }
            }
        }
        self.bell_art = decode_bell_art(ctx, EMBEDDED_BELL_PNG, EMBEDDED_CLAPPER_PNG);
    }
}

fn candidate_disk_paths(file_name: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let h = PathBuf::from(home);
        paths.push(
            h.join("Documents/code/rust-vst-lab/plugins/bellify/assets")
                .join(file_name),
        );
        paths.push(
            h.join("Library/Application Support/Bellify")
                .join(file_name),
        );
    }
    paths.push(Path::new("plugins/bellify/assets").join(file_name));
    paths
}

fn decode_png_rgba(png_bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];

    let w = info.width as usize;
    let h = info.height as usize;
    if w == 0 || h == 0 {
        return None;
    }

    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in bytes.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in bytes.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(w * h * 4);
            for &g in bytes {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        _ => return None,
    };

    Some((w, h, rgba))
}

fn decode_bell_art(
    ctx: &egui::Context,
    bell_png_bytes: &[u8],
    clapper_png_bytes: &[u8],
) -> Option<BellArt> {
    let (w, h, bell_rgba) = decode_png_rgba(bell_png_bytes)?;
    let (cw, ch, clapper_rgba) = decode_png_rgba(clapper_png_bytes)?;

    let bell_tex = ctx.load_texture(
        "bell_body",
        ColorImage::from_rgba_unmultiplied([w, h], &bell_rgba),
        TextureOptions::LINEAR,
    );
    let clapper_tex = ctx.load_texture(
        "bell_clapper",
        ColorImage::from_rgba_unmultiplied([cw, ch], &clapper_rgba),
        TextureOptions::LINEAR,
    );

    Some(BellArt {
        bell_tex,
        clapper_tex,
        aspect: w as f32 / h as f32,
    })
}

pub fn draw_bellify_editor(
    ctx: &egui::Context,
    setter: &ParamSetter,
    params: &Arc<BellifyParams>,
    bridge: &Arc<BellBridge>,
    state: &mut BellUiState,
) {
    ctx.request_repaint();

    if state.bell_art.is_none() {
        state.load_bell_art(ctx, false);
    }

    let dt = ctx.input(|i| i.stable_dt).clamp(1.0 / 240.0, 0.05);
    state.time_s += dt;

    let input_level = f32::from_bits(bridge.input_level.load(Ordering::Relaxed)).clamp(0.0, 1.0);
    let snapshots: [VoiceSnapshot; MAX_BELL_VOICES] =
        std::array::from_fn(|i| bridge.read_voice(i));

    // Pure bright winter-white theme
    let mut visuals = egui::Visuals::light();
    let bg_white = Color32::from_rgb(252, 253, 255);
    visuals.window_fill = bg_white;
    visuals.panel_fill = bg_white;
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(242, 245, 249);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(218, 226, 236));
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(232, 239, 247);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(172, 194, 216));
    ctx.set_visuals(visuals);

    // === Minimal Two-Row Bottom Strip ===
    egui::TopBottomPanel::bottom("minimal_controls")
        .frame(
            egui::Frame::NONE
                .fill(bg_white)
                .inner_margin(egui::Margin::symmetric(16, 8)),
        )
        .show(ctx, |ui| {
            ui.vertical(|ui| {
                // Row 1: Core tone & mode controls
                ui.horizontal(|ui| {
                    // Live audio-input presence dot (blue when audio is arriving)
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    let dot_col = if input_level > 0.01 {
                        let a = (110.0 + input_level * 145.0).clamp(0.0, 255.0) as u8;
                        Color32::from_rgba_unmultiplied(64, 154, 224, a)
                    } else {
                        Color32::from_rgb(212, 222, 232)
                    };
                    ui.painter().circle_filled(dot_rect.center(), 4.0, dot_col);

                    draw_param_slider(ui, setter, &params.mix, "Mix", 78.0, "Dry / composite bells blend");
                    ui.add_space(6.0);
                    draw_param_slider(ui, setter, &params.decay_s, "Ring", 66.0, "Bell ring decay time");
                    ui.add_space(6.0);
                    draw_param_slider(ui, setter, &params.sensitivity, "Sens", 66.0, "Input detection sensitivity");
                    ui.add_space(6.0);

                    let cur_char = params.character.value();
                    if ui
                        .small_button(
                            egui::RichText::new(params.character.to_string())
                                .size(11.0)
                                .color(Color32::from_rgb(65, 80, 98)),
                        )
                        .clicked()
                    {
                        let next = match cur_char {
                            BellCharacterParam::PureBell => BellCharacterParam::HolidayChurch,
                            BellCharacterParam::HolidayChurch => BellCharacterParam::SilverChime,
                            BellCharacterParam::SilverChime => BellCharacterParam::Tubular,
                            BellCharacterParam::Tubular => BellCharacterParam::PureBell,
                        };
                        setter.begin_set_parameter(&params.character);
                        setter.set_parameter(&params.character, next);
                        setter.end_set_parameter(&params.character);
                    }

                    let quant = params.quantize_pitch.value();
                    if ui
                        .small_button(
                            egui::RichText::new(if quant { "Snap" } else { "Exact" })
                                .size(11.0)
                                .color(Color32::from_rgb(65, 80, 98)),
                        )
                        .clicked()
                    {
                        setter.begin_set_parameter(&params.quantize_pitch);
                        setter.set_parameter(&params.quantize_pitch, !quant);
                        setter.end_set_parameter(&params.quantize_pitch);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button(
                                egui::RichText::new("Reload Art")
                                    .size(10.5)
                                    .color(Color32::from_rgb(105, 125, 145)),
                            )
                            .clicked()
                        {
                            state.load_bell_art(ctx, true);
                        }
                    });
                });

                ui.add_space(4.0);

                // Row 2: Frequency-Domain & Time-Domain Grouping sliders
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.label(
                        egui::RichText::new("Group")
                            .size(11.0)
                            .color(Color32::from_rgb(138, 150, 164)),
                    );
                    ui.add_space(4.0);
                    draw_param_slider(
                        ui,
                        setter,
                        &params.freq_grouping,
                        "Freq",
                        120.0,
                        "Frequency-domain grouping: merge nearby harmonics & vocal vibrato into fewer bells",
                    );
                    ui.add_space(14.0);
                    draw_param_slider(
                        ui,
                        setter,
                        &params.time_grouping,
                        "Time",
                        120.0,
                        "Time-domain grouping: hold long sustained notes cleanly instead of retriggering",
                    );
                });
            });
        });

    // === Pure White Canvas: Little-to-Big Bells Fading In & Out by Pitch & Sound Size ===
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(bg_white))
        .show(ctx, |ui| {
            let canvas = ui.available_rect_before_wrap();
            let resp = ui.allocate_rect(canvas, Sense::click());
            let painter = ui.painter_at(canvas);
            painter.rect_filled(canvas, CornerRadius::ZERO, bg_white);

            // Click anywhere on the canvas to ring a bell right there (low = big bass, high = tiny chime!)
            if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let u = ((pos.x - canvas.min.x) / canvas.width().max(1.0)).clamp(0.10, 0.90);
                    let v = ((pos.y - canvas.min.y) / canvas.height().max(1.0)).clamp(0.14, 0.80);
                    let hz = canvas_v_to_freq(v);
                    state.pending_click_pos = Some((u, v));
                    bridge.trigger_ui_click_at_hz(hz);
                }
            }

            // Minimal header
            painter.text(
                Pos2::new(canvas.center().x, canvas.min.y + 22.0),
                Align2::CENTER_CENTER,
                "BELLIFY",
                FontId::proportional(13.5),
                Color32::from_rgb(148, 160, 174),
            );

            let Some(art) = &state.bell_art else {
                return;
            };
            let canvas_aspect = canvas.width() / canvas.height().max(1.0);
            sync_bell_field(
                &mut state.bells,
                &snapshots,
                art.aspect,
                canvas_aspect,
                &mut state.pending_click_pos,
                dt,
            );

            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

            let mut total_presence = 0.0f32;
            for b in &state.bells {
                if b.placed && b.alpha > 0.006 {
                    total_presence += b.alpha;
                }
            }

            // Whisper-faint centered resting silhouette ONLY when completely silent
            if total_presence < 0.01 {
                let idle_alpha = (1.0 - total_presence * 100.0).clamp(0.0, 1.0) * 0.09;
                let bh = (canvas.height() * 0.42).clamp(110.0, 240.0);
                let bw = bh * art.aspect;
                let r = Rect::from_center_size(
                    Pos2::new(canvas.center().x, canvas.center().y + 10.0),
                    Vec2::new(bw, bh),
                );
                let tint =
                    Color32::from_rgba_unmultiplied(255, 255, 255, (idle_alpha * 255.0) as u8);
                painter.image(art.bell_tex.id(), r, uv, tint);
                draw_clapper(&painter, &art.clapper_tex, r, 0.0, idle_alpha);
            }

            for b in &state.bells {
                if !b.placed {
                    continue;
                }
                let eff_alpha = rendered_bell_alpha(b);
                if eff_alpha <= 0.006 {
                    continue;
                }
                let bell_h = rendered_bell_height_fraction(b) * canvas.height();
                let bell_w = bell_h * art.aspect;
                let cx = canvas.min.x + b.u * canvas.width();
                let cy = canvas.min.y + b.v * canvas.height();
                let bell_rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(bell_w, bell_h));

                let alpha_u8 = (eff_alpha * 255.0) as u8;
                let tint = Color32::from_rgba_unmultiplied(255, 255, 255, alpha_u8);

                // Subtle soft ground shadow scaled to bell size & opacity
                let sh_alpha = (eff_alpha * 34.0) as u8;
                if sh_alpha > 1 {
                    painter.rect_filled(
                        Rect::from_center_size(
                            Pos2::new(bell_rect.center().x, bell_rect.max.y + bell_h * 0.03),
                            Vec2::new(bell_w * 0.68, (bell_h * 0.032).clamp(3.0, 12.0)),
                        ),
                        CornerRadius::same(6),
                        Color32::from_rgba_unmultiplied(168, 182, 198, sh_alpha),
                    );
                }

                painter.image(art.bell_tex.id(), bell_rect, uv, tint);
                draw_clapper(&painter, &art.clapper_tex, bell_rect, b.clapper_pos, eff_alpha);
            }
        });
}

fn draw_param_slider(
    ui: &mut egui::Ui,
    setter: &ParamSetter,
    param: &FloatParam,
    label: &str,
    width: f32,
    tooltip: &str,
) {
    let mut val = param.modulated_normalized_value();
    ui.label(
        egui::RichText::new(label)
            .size(11.5)
            .color(Color32::from_rgb(95, 110, 128)),
    );
    ui.spacing_mut().slider_width = width;
    let resp = ui
        .add(egui::Slider::new(&mut val, 0.0..=1.0).show_value(false))
        .on_hover_text(tooltip);
    if resp.drag_started() {
        setter.begin_set_parameter(param);
    }
    if resp.changed() {
        setter.set_parameter_normalized(param, val);
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(param);
    }
}

fn draw_clapper(
    painter: &egui::Painter,
    tex: &TextureHandle,
    bell_rect: Rect,
    swing: f32,
    alpha: f32,
) {
    let w = bell_rect.width() * CLAPPER_W_NORM;
    let h = bell_rect.height() * CLAPPER_H_NORM;
    let cx = bell_rect.min.x + CLAPPER_REST_U * bell_rect.width() + swing * bell_rect.width() * 0.15;
    let cy = bell_rect.min.y + CLAPPER_REST_V * bell_rect.height()
        - (swing * swing) * bell_rect.height() * 0.018;
    let clapper_rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(w, h));
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let tint = Color32::from_rgba_unmultiplied(255, 255, 255, (alpha.clamp(0.0, 1.0) * 255.0) as u8);
    painter.image(tex.id(), clapper_rect, uv, tint);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placed_bells_never_overlap_across_full_polyphony() {
        let mut bells = [VisualBell::default(); MAX_BELL_VOICES];
        let mut click = None;
        let bell_aspect = 0.793;
        let canvas_aspect = 640.0 / 500.0;

        let freqs: [f32; MAX_BELL_VOICES] = [
            130.8, 164.8, 196.0, 220.0, 261.6, 293.7, 329.6, 392.0, 440.0, 493.9, 523.3, 587.3,
            659.3, 784.0, 880.0, 987.8, 1046.5, 1174.7, 1318.5, 1568.0, 1760.0, 2093.0, 2637.0,
            3136.0,
        ];
        let snaps: [VoiceSnapshot; MAX_BELL_VOICES] = std::array::from_fn(|i| VoiceSnapshot {
            active: true,
            freq_hz: freqs[i],
            env: 0.9,
            velocity: 0.85,
            trigger_id: (i + 1) as u32,
        });

        for _ in 0..20 {
            sync_bell_field(&mut bells, &snaps, bell_aspect, canvas_aspect, &mut click, 1.0 / 60.0);
        }

        let visible: Vec<&VisualBell> = bells
            .iter()
            .filter(|b| b.placed && b.alpha > 0.006)
            .collect();
        assert!(visible.len() >= 6, "expected multiple bells placed, got {}", visible.len());

        for i in 0..visible.len() {
            for j in (i + 1)..visible.len() {
                let a = visible[i];
                let b = visible[j];
                let ha = rendered_bell_height_fraction(a);
                let wa = ha * bell_aspect / canvas_aspect;
                let hb = rendered_bell_height_fraction(b);
                let wb = hb * bell_aspect / canvas_aspect;
                assert!(
                    !boxes_overlap(a.u, a.v, wa, ha, b.u, b.v, wb, hb, 0.0, 0.0),
                    "bells {i} and {j} overlapped!"
                );
            }
        }
    }
}
