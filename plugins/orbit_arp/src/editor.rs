use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind,
};

use crate::engine::{midi_note_name, OrbitMode, Quat, Vec3, BPM_DIVISIONS};
use crate::{OrbitArpParams, OrbitModeParam};

pub const SCOPE_LEN: usize = 256;
const WIREFRAME_DETAIL: usize = 14;

#[derive(Debug, Clone, Copy)]
pub struct ScopeChunk {
    pub samples: [f32; SCOPE_LEN],
}

impl Default for ScopeChunk {
    fn default() -> Self {
        Self {
            samples: [0.0; SCOPE_LEN],
        }
    }
}

/// Wait-free atomic bridge between the audio thread and the 60fps wireframe GUI.
pub struct OrbitBridge {
    // Audio -> UI telemetry
    pub pub_qw: AtomicU32,
    pub pub_qx: AtomicU32,
    pub pub_qy: AtomicU32,
    pub pub_qz: AtomicU32,
    pub pub_ox: AtomicU32,
    pub pub_oy: AtomicU32,
    pub pub_oz: AtomicU32,
    pub pub_rate_hz: AtomicU32,
    pub pub_bpm: AtomicU32,
    pub pub_entropy: AtomicU32,
    pub pub_flash: AtomicU32,
    pub pub_note: AtomicU8,
    pub pub_div_idx: AtomicU8,

    // UI -> Audio physical interaction commands
    pub is_holding: AtomicBool,
    pub drag_qw: AtomicU32,
    pub drag_qx: AtomicU32,
    pub drag_qy: AtomicU32,
    pub drag_qz: AtomicU32,
    pub drag_seq: AtomicU32,

    pub cmd_ox: AtomicU32,
    pub cmd_oy: AtomicU32,
    pub cmd_oz: AtomicU32,
    pub cmd_seq: AtomicU32,

    pub scope_rx: parking_lot::Mutex<rtrb::Consumer<ScopeChunk>>,
}

impl OrbitBridge {
    pub fn new(scope_rx: rtrb::Consumer<ScopeChunk>) -> Self {
        let init_q = Quat::from_axis_angle(Vec3::new(1.0, 0.25, 0.0), 0.35);
        Self {
            pub_qw: AtomicU32::new(init_q.w.to_bits()),
            pub_qx: AtomicU32::new(init_q.x.to_bits()),
            pub_qy: AtomicU32::new(init_q.y.to_bits()),
            pub_qz: AtomicU32::new(init_q.z.to_bits()),
            pub_ox: AtomicU32::new(0.0f32.to_bits()),
            pub_oy: AtomicU32::new(0.0f32.to_bits()),
            pub_oz: AtomicU32::new(0.0f32.to_bits()),
            pub_rate_hz: AtomicU32::new(0.0f32.to_bits()),
            pub_bpm: AtomicU32::new(120.0f32.to_bits()),
            pub_entropy: AtomicU32::new(0.0f32.to_bits()),
            pub_flash: AtomicU32::new(0.0f32.to_bits()),
            pub_note: AtomicU8::new(48),
            pub_div_idx: AtomicU8::new(2),

            is_holding: AtomicBool::new(false),
            drag_qw: AtomicU32::new(init_q.w.to_bits()),
            drag_qx: AtomicU32::new(init_q.x.to_bits()),
            drag_qy: AtomicU32::new(init_q.y.to_bits()),
            drag_qz: AtomicU32::new(init_q.z.to_bits()),
            drag_seq: AtomicU32::new(0),

            cmd_ox: AtomicU32::new(0.0f32.to_bits()),
            cmd_oy: AtomicU32::new(0.0f32.to_bits()),
            cmd_oz: AtomicU32::new(0.0f32.to_bits()),
            cmd_seq: AtomicU32::new(0),

            scope_rx: parking_lot::Mutex::new(scope_rx),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn publish_from_audio(
        &self,
        q: Quat,
        omega: Vec3,
        rate_hz: f32,
        bpm: f32,
        entropy: f32,
        flash: f32,
        note: u8,
        div_idx: usize,
    ) {
        self.pub_qw.store(q.w.to_bits(), Ordering::Relaxed);
        self.pub_qx.store(q.x.to_bits(), Ordering::Relaxed);
        self.pub_qy.store(q.y.to_bits(), Ordering::Relaxed);
        self.pub_qz.store(q.z.to_bits(), Ordering::Relaxed);
        self.pub_ox.store(omega.x.to_bits(), Ordering::Relaxed);
        self.pub_oy.store(omega.y.to_bits(), Ordering::Relaxed);
        self.pub_oz.store(omega.z.to_bits(), Ordering::Relaxed);
        self.pub_rate_hz.store(rate_hz.to_bits(), Ordering::Relaxed);
        self.pub_bpm.store(bpm.to_bits(), Ordering::Relaxed);
        self.pub_entropy.store(entropy.to_bits(), Ordering::Relaxed);
        self.pub_flash.store(flash.to_bits(), Ordering::Relaxed);
        self.pub_note.store(note, Ordering::Relaxed);
        self.pub_div_idx.store(div_idx as u8, Ordering::Relaxed);
    }

    pub fn read_orientation(&self) -> Quat {
        Quat {
            w: f32::from_bits(self.pub_qw.load(Ordering::Relaxed)),
            x: f32::from_bits(self.pub_qx.load(Ordering::Relaxed)),
            y: f32::from_bits(self.pub_qy.load(Ordering::Relaxed)),
            z: f32::from_bits(self.pub_qz.load(Ordering::Relaxed)),
        }
        .normalized()
    }

    pub fn read_omega(&self) -> Vec3 {
        Vec3::new(
            f32::from_bits(self.pub_ox.load(Ordering::Relaxed)),
            f32::from_bits(self.pub_oy.load(Ordering::Relaxed)),
            f32::from_bits(self.pub_oz.load(Ordering::Relaxed)),
        )
    }

    pub fn send_drag_orientation(&self, q: Quat) {
        self.drag_qw.store(q.w.to_bits(), Ordering::Relaxed);
        self.drag_qx.store(q.x.to_bits(), Ordering::Relaxed);
        self.drag_qy.store(q.y.to_bits(), Ordering::Relaxed);
        self.drag_qz.store(q.z.to_bits(), Ordering::Relaxed);
        self.drag_seq.fetch_add(1, Ordering::Release);
    }

    pub fn send_spin_command(&self, omega: Vec3) {
        self.cmd_ox.store(omega.x.to_bits(), Ordering::Relaxed);
        self.cmd_oy.store(omega.y.to_bits(), Ordering::Relaxed);
        self.cmd_oz.store(omega.z.to_bits(), Ordering::Relaxed);
        self.cmd_seq.fetch_add(1, Ordering::Release);
    }
}

/// Distinct phosphor CRT palette per operating mode.
#[derive(Clone, Copy)]
struct ModePalette {
    bright: [f32; 3],
    dim: [f32; 3],
    faint: Color32,
    text: Color32,
    text_dim: Color32,
}

fn palette_for_mode(mode: OrbitMode) -> ModePalette {
    match mode {
        OrbitMode::FreeArp => ModePalette {
            bright: [0.0, 255.0, 108.0],
            dim: [0.0, 48.0, 20.0],
            faint: Color32::from_rgb(0, 36, 16),
            text: Color32::from_rgb(0, 255, 108),
            text_dim: Color32::from_rgb(0, 165, 72),
        },
        OrbitMode::BpmSync => ModePalette {
            bright: [0.0, 232.0, 255.0],
            dim: [0.0, 44.0, 62.0],
            faint: Color32::from_rgb(0, 34, 46),
            text: Color32::from_rgb(0, 232, 255),
            text_dim: Color32::from_rgb(0, 155, 190),
        },
        OrbitMode::Entropy => ModePalette {
            bright: [255.0, 165.0, 0.0],
            dim: [64.0, 32.0, 0.0],
            faint: Color32::from_rgb(48, 24, 0),
            text: Color32::from_rgb(255, 175, 20),
            text_dim: Color32::from_rgb(195, 115, 0),
        },
    }
}

pub struct UiState {
    pub local_q: Quat,
    pub holding: bool,
    pub pre_press_omega: Vec3,
    pub prev_arc_vec: Option<Vec3>,
    pub flick_omega: Vec3,
    pub press_elapsed: f32,
    pub drag_moved_px: f32,
    pub mode_flash: f32,
    pub visual_time: f32,
    pub last_scope: ScopeChunk,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            local_q: Quat::from_axis_angle(Vec3::new(1.0, 0.25, 0.0), 0.35),
            holding: false,
            pre_press_omega: Vec3::ZERO,
            prev_arc_vec: None,
            flick_omega: Vec3::ZERO,
            press_elapsed: 0.0,
            drag_moved_px: 0.0,
            mode_flash: 0.0,
            visual_time: 0.0,
            last_scope: ScopeChunk::default(),
        }
    }
}

/// Exact analytical ray-sphere intersection matching `draw_wireframe_sphere`'s perspective camera
/// (`cam_z = 3.2`, focal scale `cam_z - 0.15`), so the clicked 3D wireframe point stays locked
/// under the cursor with zero perspective drift.
fn project_to_arcball(pos: Pos2, center: Pos2, radius: f32) -> Vec3 {
    let cam_z = 3.2_f32;
    let focal = (cam_z - 0.15) * radius.max(1.0);
    let u = (pos.x - center.x) / focal;
    let v = -(pos.y - center.y) / focal;

    // Ray P(t) = (0, 0, cam_z) + t * (u, v, -1); intersect |P(t)|^2 = 1
    let a = u * u + v * v + 1.0;
    let b = -2.0 * cam_z;
    let c = cam_z * cam_z - 1.0;
    let disc = b * b - 4.0 * a * c;

    if disc >= 0.0 {
        let t = (-b - disc.sqrt()) / (2.0 * a);
        Vec3::new(t * u, t * v, cam_z - t).normalized()
    } else {
        // Outside silhouette: project cleanly onto the tangent limb circle for smooth Z-roll
        let t = -b / (2.0 * a);
        Vec3::new(t * u, t * v, cam_z - t).normalized()
    }
}

pub fn draw_orbit_editor(
    ctx: &egui::Context,
    setter: &ParamSetter,
    params: &Arc<OrbitArpParams>,
    bridge: &Arc<OrbitBridge>,
    state: &mut UiState,
) {
    ctx.request_repaint();

    let dt = ctx.input(|i| i.stable_dt).clamp(1.0 / 240.0, 0.05);
    state.visual_time += dt;
    state.mode_flash *= (-dt / 0.22).exp();

    // Drain latest waveform frame from audio thread
    {
        let mut rx = bridge.scope_rx.lock();
        while let Ok(chunk) = rx.pop() {
            state.last_scope = chunk;
        }
    }

    let mode: OrbitMode = params.mode.value().into();
    let pal = palette_for_mode(mode);

    // Spacebar also stops the sphere
    if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
        state.holding = false;
        bridge.is_holding.store(false, Ordering::Relaxed);
        bridge.send_spin_command(Vec3::ZERO);
    }

    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = Color32::BLACK;
    visuals.panel_fill = Color32::BLACK;
    ctx.set_visuals(visuals);

    let live_q = if state.holding {
        state.local_q
    } else {
        let q = bridge.read_orientation();
        state.local_q = q;
        q
    };
    let omega = bridge.read_omega();
    let speed = omega.length();
    let rate_hz = f32::from_bits(bridge.pub_rate_hz.load(Ordering::Relaxed));
    let bpm = f32::from_bits(bridge.pub_bpm.load(Ordering::Relaxed));
    let entropy = f32::from_bits(bridge.pub_entropy.load(Ordering::Relaxed));
    let flash = f32::from_bits(bridge.pub_flash.load(Ordering::Relaxed));
    let last_note = bridge.pub_note.load(Ordering::Relaxed);
    let div_idx = (bridge.pub_div_idx.load(Ordering::Relaxed) as usize)
        .min(BPM_DIVISIONS.len().saturating_sub(1));

    let tilt_deg = if speed > 1e-4 {
        let horiz = (omega.y * omega.y + omega.z * omega.z).sqrt();
        (-omega.x).atan2(horiz).to_degrees()
    } else {
        0.0
    };

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(Color32::BLACK))
        .show(ctx, |ui| {
            let full = ui.available_rect_before_wrap();
            let resp = ui.allocate_rect(full, Sense::click_and_drag());
            let painter = ui.painter_at(full);

            // Pure black canvas
            painter.rect_filled(full, CornerRadius::ZERO, Color32::BLACK);

            let top_pad = 42.0;
            let bottom_pad = 72.0;
            let sphere_area = Rect::from_min_max(
                Pos2::new(full.min.x, full.min.y + top_pad),
                Pos2::new(full.max.x, (full.max.y - bottom_pad).max(full.min.y + 180.0)),
            );
            let center = sphere_area.center();
            let radius = sphere_area.width().min(sphere_area.height()) * 0.43;

            // === Physical Grab / Hold-to-Stop / Flick / Quick-Click-Mode State Machine ===
            let pointer_pos = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
            let primary_down = ctx.input(|i| i.pointer.primary_down());
            let primary_pressed = ctx.input(|i| i.pointer.primary_pressed());
            let primary_released = ctx.input(|i| i.pointer.primary_released());

            if primary_pressed {
                if let Some(pos) = pointer_pos {
                    if sphere_area.contains(pos) {
                        state.holding = true;
                        state.pre_press_omega = bridge.read_omega();
                        state.local_q = bridge.read_orientation();
                        state.prev_arc_vec = Some(project_to_arcball(pos, center, radius));
                        state.flick_omega = Vec3::ZERO;
                        state.press_elapsed = 0.0;
                        state.drag_moved_px = 0.0;
                        // Physically catch & stop the sphere immediately when grabbed!
                        bridge.is_holding.store(true, Ordering::Relaxed);
                        bridge.send_spin_command(Vec3::ZERO);
                    }
                }
            }

            if state.holding && primary_down {
                state.press_elapsed += dt;
                if let Some(pos) = pointer_pos {
                    let delta = resp.drag_delta();
                    let moved = delta.length();
                    state.drag_moved_px += moved;

                    let curr_arc = project_to_arcball(pos, center, radius);
                    if let Some(prev_arc) = state.prev_arc_vec {
                        if moved > 0.2 {
                            let dq = Quat::from_unit_vectors(prev_arc, curr_arc);
                            state.local_q = dq.mul(state.local_q).normalized();
                            bridge.send_drag_orientation(state.local_q);

                            let (axis, angle) = dq.to_axis_angle();
                            let inst_omega = axis.scale((angle / dt).min(30.0));
                            let alpha = 0.48;
                            state.flick_omega = Vec3::new(
                                state.flick_omega.x * (1.0 - alpha) + inst_omega.x * alpha,
                                state.flick_omega.y * (1.0 - alpha) + inst_omega.y * alpha,
                                state.flick_omega.z * (1.0 - alpha) + inst_omega.z * alpha,
                            );
                        } else {
                            // Holding still bleeds off flick inertia rapidly, just like a real object!
                            let damp = (-dt / 0.04).exp();
                            state.flick_omega = state.flick_omega.scale(damp);
                        }
                    }
                    state.prev_arc_vec = Some(curr_arc);
                }
            }

            if state.holding && (primary_released || !primary_down) {
                state.holding = false;
                state.prev_arc_vec = None;
                bridge.is_holding.store(false, Ordering::Relaxed);

                let is_quick_click = state.drag_moved_px < 6.0 && state.press_elapsed < 0.22;
                let is_hold_stop = state.drag_moved_px < 6.0 && state.press_elapsed >= 0.22;

                if is_quick_click {
                    // Quick tap cycles mode & changes color while preserving current spin!
                    let next_mode: OrbitModeParam = mode.next().into();
                    setter.begin_set_parameter(&params.mode);
                    setter.set_parameter(&params.mode, next_mode);
                    setter.end_set_parameter(&params.mode);
                    state.mode_flash = 1.0;
                    bridge.send_spin_command(state.pre_press_omega);
                } else if is_hold_stop {
                    // Held onto the ball -> stays dead stopped!
                    bridge.send_spin_command(Vec3::ZERO);
                } else if state.flick_omega.length() >= 0.35 {
                    // Flicked -> continues spinning indefinitely along release axis & speed!
                    bridge.send_spin_command(state.flick_omega);
                } else {
                    // Rotated gently and paused before releasing -> stays still!
                    bridge.send_spin_command(Vec3::ZERO);
                }
            }

            // === Subtle Orbital Reticle & Physical Grip Halo ===
            let outer_r = radius * 1.08 + state.mode_flash * 10.0;
            let ring_col = if state.holding {
                pal.text
            } else if state.mode_flash > 0.05 {
                pal.text
            } else {
                pal.faint
            };
            painter.circle_stroke(
                center,
                outer_r,
                Stroke::new(if state.holding { 1.8_f32 } else { 1.0_f32 }, ring_col),
            );

            // Subtle crosshairs
            painter.line_segment(
                [
                    Pos2::new(center.x - radius * 1.18, center.y),
                    Pos2::new(center.x + radius * 1.18, center.y),
                ],
                Stroke::new(1.0_f32, pal.faint),
            );
            painter.line_segment(
                [
                    Pos2::new(center.x, center.y - radius * 1.18),
                    Pos2::new(center.x, center.y + radius * 1.18),
                ],
                Stroke::new(1.0_f32, pal.faint),
            );

            // === 3D Wireframe Sphere ===
            draw_wireframe_sphere(
                &painter,
                center,
                radius,
                live_q,
                omega,
                pal,
                flash,
                last_note,
                if mode == OrbitMode::Entropy {
                    entropy
                } else {
                    0.0
                },
                state.visual_time,
            );

            // === Minimal Top HUD ===
            let mode_text = match mode {
                OrbitMode::FreeArp => {
                    let note_str = format_note(speed, last_note);
                    format!(
                        "● {}   |   {:.1} Hz   |   TILT {:+.0}°   |   {}",
                        mode.label(),
                        rate_hz,
                        tilt_deg,
                        note_str
                    )
                }
                OrbitMode::BpmSync => {
                    let div_label = if speed > 0.05 {
                        BPM_DIVISIONS[div_idx].label
                    } else {
                        "---"
                    };
                    let note_str = format_note(speed, last_note);
                    format!(
                        "● {}   |   {:.0} BPM   |   {}   |   {}",
                        mode.label(),
                        bpm,
                        div_label,
                        note_str
                    )
                }
                OrbitMode::Entropy => {
                    let pct = (entropy * 100.0).round() as u32;
                    let filled = ((entropy * 10.0).round() as usize).min(10);
                    let mut bar = String::with_capacity(12);
                    for i in 0..10 {
                        bar.push(if i < filled { '█' } else { '░' });
                    }
                    format!(
                        "● {}   |   {} {:>3}%   |   SPD {:.1}",
                        mode.label(),
                        bar,
                        pct,
                        speed
                    )
                }
            };

            painter.text(
                Pos2::new(full.center().x, full.min.y + 20.0),
                Align2::CENTER_CENTER,
                mode_text,
                FontId::monospace(13.0),
                pal.text,
            );

            // Holding indicator directly beneath sphere if user is holding it still
            if state.holding && state.drag_moved_px < 6.0 && state.press_elapsed >= 0.18 {
                painter.text(
                    Pos2::new(center.x, sphere_area.max.y - 8.0),
                    Align2::CENTER_CENTER,
                    "HELD — STOPPED",
                    FontId::monospace(11.0),
                    pal.text,
                );
            }

            // === Bottom Minimal Oscilloscope + Gesture Key ===
            let scope_rect = Rect::from_min_max(
                Pos2::new(full.min.x + 18.0, full.max.y - 54.0),
                Pos2::new(full.max.x - 18.0, full.max.y - 22.0),
            );
            draw_minimal_scope(&painter, scope_rect, &state.last_scope.samples, pal, flash);

            painter.text(
                Pos2::new(full.center().x, full.max.y - 10.0),
                Align2::CENTER_CENTER,
                "CLICK: SWITCH MODE   •   DRAG & FLICK: SPIN   •   HOLD: STOP",
                FontId::monospace(10.0),
                pal.text_dim,
            );
        });
}

fn format_note(speed: f32, note: u8) -> String {
    if speed > 0.05 {
        let oct = (note as i32 / 12) - 1;
        format!("{}{}", midi_note_name(note), oct)
    } else {
        "---".to_string()
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_wireframe_sphere(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    q: Quat,
    omega: Vec3,
    pal: ModePalette,
    flash: f32,
    last_note: u8,
    entropy_jitter: f32,
    time_s: f32,
) {
    let cam_z = 3.2_f32;
    let project = |p: Vec3, seed: f32| -> (Pos2, f32) {
        let mut v = p;
        if entropy_jitter > 0.02 {
            // Subtle organic CRT vertex shimmer proportional to entropy
            let amt = entropy_jitter * 0.042;
            let phase = time_s * 17.0 + seed * 11.3;
            v.x += phase.sin() * amt;
            v.y += (phase * 1.37).cos() * amt;
        }
        let denom = (cam_z - v.z).max(0.5);
        let scale = (cam_z - 0.15) / denom;
        let sx = center.x + v.x * radius * scale;
        let sy = center.y - v.y * radius * scale;
        (Pos2::new(sx, sy), v.z)
    };

    let lat_rings = (WIREFRAME_DETAIL / 2).max(5);
    let lon_rings = WIREFRAME_DETAIL;
    let segs = 42usize;

    let active_lon = (last_note as usize) % lon_rings;
    let active_lat = (last_note as usize) % lat_rings;

    let segment_style = |z_mid: f32, is_equator: bool, is_hl: bool| -> Stroke {
        let depth = ((z_mid + 1.0) * 0.5).clamp(0.0, 1.0);
        let pulse = if is_hl { flash } else { flash * 0.22 };

        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let r = (lerp(pal.dim[0], pal.bright[0], depth) + pulse * 85.0).clamp(0.0, 255.0) as u8;
        let g = (lerp(pal.dim[1], pal.bright[1], depth) + pulse * 85.0).clamp(0.0, 255.0) as u8;
        let b = (lerp(pal.dim[2], pal.bright[2], depth) + pulse * 85.0).clamp(0.0, 255.0) as u8;

        let base_w = if is_equator {
            1.75_f32
        } else if is_hl && flash > 0.2 {
            1.85_f32
        } else {
            1.15_f32
        };
        Stroke::new(base_w * (0.65 + 0.55 * depth), Color32::from_rgb(r, g, b))
    };

    // Latitude parallels
    for ring in 1..lat_rings {
        let frac = ring as f32 / lat_rings as f32;
        let phi = (frac - 0.5) * PI;
        let y = phi.sin();
        let r_ring = phi.cos();
        let is_equator = (frac - 0.5).abs() < (0.6 / lat_rings as f32);
        let is_hl = ring == active_lat;

        let p0 = q.rotate_vec3(Vec3::new(r_ring, y, 0.0));
        let (mut prev_2d, mut prev_z) = project(p0, ring as f32);

        for s in 1..=segs {
            let theta = (s as f32 / segs as f32) * TAU;
            let p = q.rotate_vec3(Vec3::new(r_ring * theta.cos(), y, r_ring * theta.sin()));
            let (curr_2d, curr_z) = project(p, (ring * 31 + s) as f32);
            painter.line_segment(
                [prev_2d, curr_2d],
                segment_style(0.5 * (prev_z + curr_z), is_equator, is_hl),
            );
            prev_2d = curr_2d;
            prev_z = curr_z;
        }
    }

    // Longitude meridians
    for m in 0..lon_rings {
        let theta = (m as f32 / lon_rings as f32) * PI;
        let ct = theta.cos();
        let st = theta.sin();
        let is_hl = m == active_lon;

        let p0 = q.rotate_vec3(Vec3::new(0.0, -1.0, 0.0));
        let (mut prev_2d, mut prev_z) = project(p0, m as f32);

        for s in 1..=segs {
            let phi = (s as f32 / segs as f32) * TAU - PI * 0.5;
            let r_lat = phi.cos();
            let p = q.rotate_vec3(Vec3::new(r_lat * ct, phi.sin(), r_lat * st));
            let (curr_2d, curr_z) = project(p, (m * 47 + s) as f32);
            painter.line_segment(
                [prev_2d, curr_2d],
                segment_style(0.5 * (prev_z + curr_z), false, is_hl),
            );
            prev_2d = curr_2d;
            prev_z = curr_z;
        }
    }

    // Glowing spin-axis vector
    if omega.length() > 0.05 {
        let axis = omega.normalized();
        let (s_neg, _) = project(axis.scale(-1.24), 0.0);
        let (s_pos, _) = project(axis.scale(1.24), 1.0);
        painter.line_segment([s_neg, s_pos], Stroke::new(1.5_f32, pal.text));
        painter.circle_filled(s_pos, 4.0 + flash * 2.0, Color32::WHITE);
        painter.circle_stroke(s_neg, 3.0, Stroke::new(1.2_f32, pal.text_dim));
    }
}

fn draw_minimal_scope(
    painter: &egui::Painter,
    rect: Rect,
    samples: &[f32],
    pal: ModePalette,
    flash: f32,
) {
    painter.rect_filled(rect, CornerRadius::same(2), Color32::BLACK);
    painter.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0_f32, pal.faint),
        StrokeKind::Inside,
    );

    let mid_y = rect.center().y;
    if samples.len() >= 2 {
        let half_h = rect.height() * 0.44;
        let denom = (samples.len() - 1) as f32;
        let r = (pal.bright[0] + flash * 60.0).clamp(0.0, 255.0) as u8;
        let g = (pal.bright[1] + flash * 60.0).clamp(0.0, 255.0) as u8;
        let b = (pal.bright[2] + flash * 60.0).clamp(0.0, 255.0) as u8;
        let stroke = Stroke::new(1.3_f32, Color32::from_rgb(r, g, b));

        let mut prev = Pos2::new(rect.min.x, mid_y - samples[0].clamp(-1.0, 1.0) * half_h);
        for (i, &s) in samples.iter().enumerate().skip(1) {
            let x = rect.min.x + (i as f32 / denom) * rect.width();
            let y = mid_y - s.clamp(-1.0, 1.0) * half_h;
            let curr = Pos2::new(x, y);
            painter.line_segment([prev, curr], stroke);
            prev = curr;
        }
    }
}
