use std::f32::consts::{PI, TAU};
use std::io::{self, BufWriter, Write};

use dsp_core::write_wav_f32;
use orbit_arp::engine::{
    midi_note_name, EmittedNote, OrbitArpEngine, OrbitMode, Quat, Vec3, BPM_DIVISIONS,
};

// 9:16 Vertical Reel Ratio (Instagram Reels / TikTok / YouTube Shorts)
const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const FPS: usize = 60;
const DURATION_S: usize = 30;
const TOTAL_FRAMES: usize = FPS * DURATION_S;
const SAMPLE_RATE: f32 = 48_000.0;
const SAMPLES_PER_FRAME: usize = 48_000 / FPS; // Exact 800 samples/frame!
const WIREFRAME_DETAIL: usize = 14;
const CAM_Z: f32 = 3.2;

#[derive(Clone, Copy)]
struct Palette {
    bright: [f32; 3],
    dim: [f32; 3],
    faint: [f32; 3],
}

fn palette(mode: OrbitMode) -> Palette {
    match mode {
        OrbitMode::FreeArp => Palette {
            bright: [0.0, 255.0, 112.0],
            dim: [0.0, 52.0, 22.0],
            faint: [0.0, 34.0, 15.0],
        },
        OrbitMode::BpmSync => Palette {
            bright: [0.0, 232.0, 255.0],
            dim: [0.0, 46.0, 64.0],
            faint: [0.0, 30.0, 44.0],
        },
        OrbitMode::Entropy => Palette {
            bright: [255.0, 166.0, 0.0],
            dim: [68.0, 34.0, 0.0],
            faint: [46.0, 22.0, 0.0],
        },
    }
}

struct FrameBuf {
    rgb: Vec<[f32; 3]>,
    bgra: Vec<u8>,
}

impl FrameBuf {
    fn new() -> Self {
        Self {
            rgb: vec![[0.0; 3]; WIDTH * HEIGHT],
            bgra: vec![0u8; WIDTH * HEIGHT * 4],
        }
    }

    fn clear(&mut self) {
        self.rgb.fill([0.0; 3]);
    }

    #[inline]
    fn add_px(&mut self, x: i32, y: i32, col: [f32; 3], alpha: f32) {
        if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 || alpha <= 0.0 {
            return;
        }
        let p = &mut self.rgb[y as usize * WIDTH + x as usize];
        p[0] += col[0] * alpha;
        p[1] += col[1] * alpha;
        p[2] += col[2] * alpha;
    }

    fn draw_glow_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        col: [f32; 3],
        width: f32,
        glow: f32,
    ) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        if len_sq < 1e-4 {
            return;
        }
        let pad = (width + glow * 3.0).ceil() as i32 + 1;
        let min_x = (x0.min(x1).floor() as i32 - pad).max(0);
        let max_x = (x0.max(x1).ceil() as i32 + pad).min(WIDTH as i32 - 1);
        let min_y = (y0.min(y1).floor() as i32 - pad).max(0);
        let max_y = (y0.max(y1).ceil() as i32 + pad).min(HEIGHT as i32 - 1);

        let inv_len_sq = 1.0 / len_sq;
        let half_w = width * 0.5;
        let glow_r = half_w + glow * 3.0;
        let glow_r_sq = glow_r * glow_r;

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let t = (((fx - x0) * dx + (fy - y0) * dy) * inv_len_sq).clamp(0.0, 1.0);
                let cx = x0 + t * dx;
                let cy = y0 + t * dy;
                let d_sq = (fx - cx) * (fx - cx) + (fy - cy) * (fy - cy);
                if d_sq > glow_r_sq {
                    continue;
                }
                let d = d_sq.sqrt();
                let core = (1.0 - ((d - half_w).max(0.0) / 1.15)).clamp(0.0, 1.0);
                let halo = if glow > 0.01 {
                    let g = (1.0 - (d / glow_r)).clamp(0.0, 1.0);
                    g * g * 0.28
                } else {
                    0.0
                };
                let a = core + halo;
                if a > 0.002 {
                    self.add_px(px, py, col, a);
                }
            }
        }
    }

    fn draw_circle_ring(&mut self, cx: f32, cy: f32, r: f32, col: [f32; 3], width: f32, glow: f32) {
        let segs = 104;
        let mut px = cx + r;
        let mut py = cy;
        for i in 1..=segs {
            let a = (i as f32 / segs as f32) * TAU;
            let nx = cx + r * a.cos();
            let ny = cy + r * a.sin();
            self.draw_glow_line(px, py, nx, ny, col, width, glow);
            px = nx;
            py = ny;
        }
    }

    fn draw_disc(&mut self, cx: f32, cy: f32, r: f32, col: [f32; 3], alpha: f32) {
        let pad = r.ceil() as i32 + 2;
        let min_x = (cx as i32 - pad).max(0);
        let max_x = (cx as i32 + pad).min(WIDTH as i32 - 1);
        let min_y = (cy as i32 - pad).max(0);
        let max_y = (cy as i32 + pad).min(HEIGHT as i32 - 1);
        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - cy;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (r + 0.8 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.add_px(px, py, col, cov * alpha);
                }
            }
        }
    }

    fn draw_cursor(&mut self, x: f32, y: f32, pressed: bool, col: [f32; 3]) {
        if pressed {
            self.draw_circle_ring(x, y, 26.0, col, 2.2, 2.0);
            self.draw_disc(x, y, 8.0, col, 0.45);
        }
        let pts = [
            (0.0, 0.0),
            (0.0, 34.0),
            (10.0, 26.0),
            (18.0, 39.0),
            (23.0, 36.0),
            (15.0, 23.0),
            (26.0, 22.0),
        ];
        let white = [235.0, 255.0, 240.0];
        for i in 0..pts.len() {
            let (x0, y0) = pts[i];
            let (x1, y1) = pts[(i + 1) % pts.len()];
            self.draw_glow_line(x + x0, y + y0, x + x1, y + y1, white, 2.4, 0.9);
        }
    }

    fn draw_text_centered(
        &mut self,
        cx: f32,
        cy: f32,
        text: &str,
        scale: usize,
        col: [f32; 3],
        alpha: f32,
    ) {
        let char_w = 6 * scale;
        let total_w = text.chars().count() * char_w;
        let start_x = cx - total_w as f32 * 0.5;
        let start_y = cy - (7 * scale) as f32 * 0.5;
        self.draw_text(start_x, start_y, text, scale, col, alpha);
    }

    fn draw_text(&mut self, x: f32, y: f32, text: &str, scale: usize, col: [f32; 3], alpha: f32) {
        let mut cursor_x = x as i32;
        let base_y = y as i32;
        for ch in text.chars() {
            let glyph = glyph_5x7(ch);
            for (row, &bits) in glyph.iter().enumerate() {
                for col_idx in 0..5 {
                    if (bits >> (4 - col_idx)) & 1 != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                let px = cursor_x + (col_idx * scale + sx) as i32;
                                let py = base_y + (row * scale + sy) as i32;
                                self.add_px(px, py, col, alpha);
                                self.add_px(px + 1, py, col, alpha * 0.16);
                            }
                        }
                    }
                }
            }
            cursor_x += (6 * scale) as i32;
        }
    }

    fn to_bgra_bytes(&mut self, master_fade: f32) -> &[u8] {
        for (i, &[r, g, b]) in self.rgb.iter().enumerate() {
            let r_s = r * master_fade;
            let g_s = g * master_fade;
            let b_s = b * master_fade;
            let r_out = (255.0 * (1.0 - (-r_s / 210.0).exp())).clamp(0.0, 255.0) as u8;
            let g_out = (255.0 * (1.0 - (-g_s / 210.0).exp())).clamp(0.0, 255.0) as u8;
            let b_out = (255.0 * (1.0 - (-b_s / 210.0).exp())).clamp(0.0, 255.0) as u8;

            let o = i * 4;
            self.bgra[o] = b_out;
            self.bgra[o + 1] = g_out;
            self.bgra[o + 2] = r_out;
            self.bgra[o + 3] = 255;
        }
        &self.bgra
    }
}

/// Exact analytical ray-sphere intersection matching `draw_wireframe_sphere`'s perspective camera
/// so the cursor stays 1:1 locked to the exact 3D point on the wireframe!
fn project_to_sphere_perspective(x: f32, y: f32, cx: f32, cy: f32, radius: f32) -> Vec3 {
    let focal = (CAM_Z - 0.15) * radius.max(1.0);
    let u = (x - cx) / focal;
    let v = -(y - cy) / focal;

    let a = u * u + v * v + 1.0;
    let b = -2.0 * CAM_Z;
    let c = CAM_Z * CAM_Z - 1.0;
    let disc = b * b - 4.0 * a * c;

    if disc >= 0.0 {
        let t = (-b - disc.sqrt()) / (2.0 * a);
        Vec3::new(t * u, t * v, CAM_Z - t).normalized()
    } else {
        let t = -b / (2.0 * a);
        Vec3::new(t * u, t * v, CAM_Z - t).normalized()
    }
}

/// Smooth ease-in-out for hovering/gliding cursor between gestures.
fn ease_in_out(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Accelerating flick curve (`t^2` ease-in): starts at 0 velocity when grabbing,
/// peaks smoothly at the exact moment of release so the ball's post-release spin
/// matches the cursor's release speed and direction with 100% physical continuity!
fn flick_curve(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp2(a: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    (lerp(a.0, b.0, t), lerp(a.1, b.1, t))
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let wav_path = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("target/stinger_audio.wav");
    let audio_only = args.iter().any(|a| a == "--audio-only");
    let stream_stdout = args.iter().any(|a| a == "--stream-bgra");
    let preview_dir = args
        .windows(2)
        .find(|w| w[0] == "--preview-dir")
        .map(|w| w[1].as_str());

    let mut engine = OrbitArpEngine::new(SAMPLE_RATE);
    let mut fb = if audio_only {
        None
    } else {
        Some(FrameBuf::new())
    };
    let mut all_audio = Vec::with_capacity(TOTAL_FRAMES * SAMPLES_PER_FRAME);

    let input_zero = [0.0f32; SAMPLES_PER_FRAME];
    let mut frame_audio = [0.0f32; SAMPLES_PER_FRAME];
    let mut emitted = [EmittedNote {
        timing: 0,
        is_note_on: false,
        note: 0,
        velocity: 0.0,
    }; 64];

    let stdout = io::stdout();
    let mut out_writer = BufWriter::with_capacity(WIDTH * HEIGHT * 4, stdout.lock());

    let cx = WIDTH as f32 * 0.5;
    let cy = HEIGHT as f32 * 0.485;
    let base_radius = 395.0f32;

    let mut ripple_age = 10.0f32;
    let mut ripple_center = (cx, cy);

    // Physical Arcball tracking state (identical to the live VST!)
    let mut was_dragging = false;
    let mut prev_arc_vec: Option<Vec3> = None;
    let mut flick_omega = Vec3::ZERO;

    for frame_idx in 0..TOTAL_FRAMES {
        let t = frame_idx as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;
        ripple_age += dt;

        // === Scripted 30-Second Physical Choreography ===
        // Every flick accelerates smoothly across the sphere surface using `flick_curve`
        // and launches with the EXACT `flick_omega` computed from the Arcball drag!
        let cursor_pos: (f32, f32);
        let mut cursor_visible = true;
        let mut cursor_pressed = false;
        let mut is_holding = false;
        let mut drag_active = false;
        let mut show_held_label = false;

        if frame_idx < 90 {
            // 0.0-1.5s: Glide onto left side of sphere
            let p = ease_in_out((frame_idx as f32 - 18.0) / 72.0);
            cursor_pos = lerp2((cx + 340.0, cy + 380.0), (cx - 190.0, cy + 35.0), p);
        } else if frame_idx < 126 {
            // 1.5-2.1s: Flick 1 — gentle right-ascending spin (~3.2 rad/s)
            let p = flick_curve((frame_idx - 90) as f32 / 35.0);
            cursor_pos = lerp2((cx - 190.0, cy + 35.0), (cx + 165.0, cy - 25.0), p);
            cursor_pressed = true;
            is_holding = true;
            drag_active = true;
        } else if frame_idx < 300 {
            // Coast freely, glide to lower-left
            let p = ease_in_out((frame_idx as f32 - 144.0) / 96.0);
            cursor_pos = lerp2((cx + 165.0, cy - 25.0), (cx - 230.0, cy + 160.0), p);
        } else if frame_idx < 326 {
            // 5.0-5.43s: Flick 2 — fast upward-right flick (~6.5 rad/s, positive upward tilt!)
            let p = flick_curve((frame_idx - 300) as f32 / 25.0);
            cursor_pos = lerp2((cx - 230.0, cy + 160.0), (cx + 255.0, cy - 175.0), p);
            cursor_pressed = true;
            is_holding = true;
            drag_active = true;
        } else if frame_idx < 510 {
            // Coast freely, glide to center for mode tap
            let p = ease_in_out((frame_idx as f32 - 350.0) / 100.0);
            cursor_pos = lerp2((cx + 255.0, cy - 175.0), (cx, cy), p);
        } else if frame_idx < 660 {
            // 8.5s: Quick-click -> Mode 2: Cyan BPM Sync (preserves exact spin!)
            if frame_idx == 510 {
                engine.mode = OrbitMode::BpmSync;
                ripple_age = 0.0;
                ripple_center = (cx, cy);
            }
            let p = ease_in_out((frame_idx as f32 - 524.0) / 90.0);
            cursor_pos = lerp2((cx, cy), (cx - 265.0, cy + 115.0), p);
            if frame_idx < 518 {
                cursor_pressed = true;
            }
        } else if frame_idx < 680 {
            // 11.0-11.33s: Flick 3 — crisp fast whip (~9.5 rad/s -> locks to 120 BPM 1/16!)
            let p = flick_curve((frame_idx - 660) as f32 / 19.0);
            cursor_pos = lerp2((cx - 265.0, cy + 115.0), (cx + 270.0, cy - 125.0), p);
            cursor_pressed = true;
            is_holding = true;
            drag_active = true;
        } else if frame_idx < 840 {
            // Coast freely, glide to upper-right
            let p = ease_in_out((frame_idx as f32 - 700.0) / 90.0);
            cursor_pos = lerp2((cx + 270.0, cy - 125.0), (cx + 225.0, cy - 90.0), p);
        } else if frame_idx < 866 {
            // 14.0-14.43s: Flick 4 — reverse-left downward flick (descending 1/8T cyan arp!)
            let p = flick_curve((frame_idx - 840) as f32 / 25.0);
            cursor_pos = lerp2((cx + 225.0, cy - 90.0), (cx - 225.0, cy + 95.0), p);
            cursor_pressed = true;
            is_holding = true;
            drag_active = true;
        } else if frame_idx < 990 {
            // Coast freely, glide to center for mode tap
            let p = ease_in_out((frame_idx as f32 - 882.0) / 76.0);
            cursor_pos = lerp2((cx - 225.0, cy + 95.0), (cx, cy), p);
        } else if frame_idx < 1110 {
            // 16.5s: Quick-click -> Mode 3: Amber Entropy!
            if frame_idx == 990 {
                engine.mode = OrbitMode::Entropy;
                ripple_age = 0.0;
                ripple_center = (cx, cy);
            }
            let p = ease_in_out((frame_idx as f32 - 1004.0) / 72.0);
            cursor_pos = lerp2((cx, cy), (cx - 295.0, cy + 170.0), p);
            if frame_idx < 998 {
                cursor_pressed = true;
            }
        } else if frame_idx < 1126 {
            // 18.5-18.77s: Flick 5 — super hard whip (~13+ rad/s -> 100% Entropy!)
            let p = flick_curve((frame_idx - 1110) as f32 / 15.0);
            cursor_pos = lerp2((cx - 295.0, cy + 170.0), (cx + 295.0, cy - 180.0), p);
            cursor_pressed = true;
            is_holding = true;
            drag_active = true;
        } else if frame_idx < 1320 {
            // Coast at 100% entropy, glide to left-center
            let p = ease_in_out((frame_idx as f32 - 1150.0) / 110.0);
            cursor_pos = lerp2((cx + 295.0, cy - 180.0), (cx - 125.0, cy + 20.0), p);
        } else if frame_idx < 1358 {
            // 22.0-22.63s: Flick 6 — slow gentle flick (~2.4 rad/s -> ~20% warm analog entropy)
            let p = flick_curve((frame_idx - 1320) as f32 / 37.0);
            cursor_pos = lerp2((cx - 125.0, cy + 20.0), (cx + 125.0, cy - 15.0), p);
            cursor_pressed = true;
            is_holding = true;
            drag_active = true;
        } else if frame_idx < 1470 {
            // Coast gently, glide to center to hold-and-stop
            let p = ease_in_out((frame_idx as f32 - 1372.0) / 72.0);
            cursor_pos = lerp2((cx + 125.0, cy - 15.0), (cx, cy), p);
        } else if frame_idx < 1560 {
            // 24.5-26.0s: Physical Hold-to-Stop! Sphere halts dead while echo tail rings out!
            cursor_pos = (cx, cy);
            cursor_pressed = true;
            is_holding = true;
            show_held_label = frame_idx > 1482;
            engine.stop_spin();
        } else {
            // 26.3s: Quick-click back to iconic Phosphor Green & glide cursor away
            if frame_idx == 1578 {
                engine.mode = OrbitMode::FreeArp;
                ripple_age = 0.0;
                ripple_center = (cx, cy);
            }
            if frame_idx >= 1578 && frame_idx < 1585 {
                cursor_pressed = true;
            }
            let p = ease_in_out((frame_idx as f32 - 1588.0) / 76.0);
            cursor_pos = lerp2((cx, cy), (cx + 420.0, cy + 440.0), p);
            cursor_visible = frame_idx < 1660;
        }

        // === Exact Perspective Ray-Sphere Arcball Drag & Continuous Release Physics ===
        if drag_active {
            let curr_arc =
                project_to_sphere_perspective(cursor_pos.0, cursor_pos.1, cx, cy, base_radius);
            if !was_dragging {
                // Caught the ball at start of grab!
                engine.stop_spin();
                flick_omega = Vec3::ZERO;
                prev_arc_vec = Some(curr_arc);
            } else if let Some(prev_arc) = prev_arc_vec {
                let dq = Quat::from_unit_vectors(prev_arc, curr_arc);
                engine.orientation = dq.mul(engine.orientation).normalized();
                let (axis, angle) = dq.to_axis_angle();
                if angle > 1e-6 {
                    let inst_omega = axis.scale((angle / dt).min(26.0));
                    let alpha = 0.6;
                    flick_omega = Vec3::new(
                        flick_omega.x * (1.0 - alpha) + inst_omega.x * alpha,
                        flick_omega.y * (1.0 - alpha) + inst_omega.y * alpha,
                        flick_omega.z * (1.0 - alpha) + inst_omega.z * alpha,
                    );
                }
                prev_arc_vec = Some(curr_arc);
            }
        } else if was_dragging {
            // Just released! Launch with the EXACT 3D angular velocity from the Arcball drag!
            engine.set_spin(flick_omega);
            prev_arc_vec = None;
        }
        was_dragging = drag_active;

        // === Step REAL OrbitArpEngine for exact 800 samples ===
        engine.process_block(&input_zero, &mut frame_audio, 120.0, is_holding, &mut emitted);
        all_audio.extend_from_slice(&frame_audio);

        let Some(fb) = fb.as_mut() else {
            continue;
        };

        // === Render 1080x1920 9:16 Reel Phosphor Frame ===
        fb.clear();

        let pal = palette(engine.mode);
        let speed = engine.omega.length();
        let flash = engine.note_flash();
        let last_note = engine.last_triggered_note();
        let entropy = if engine.mode == OrbitMode::Entropy {
            engine.last_entropy()
        } else {
            0.0
        };

        let intro_scale = if t < 1.1 {
            0.78 + 0.22 * ease_in_out(t / 1.1)
        } else {
            1.0
        };
        let master_fade = if t < 0.7 {
            ease_in_out(t / 0.7)
        } else if t > 29.0 {
            1.0 - ease_in_out((t - 29.0) / 1.0)
        } else {
            1.0
        };
        let radius = base_radius * intro_scale;

        // Top Reel Header
        fb.draw_text_centered(cx, 196.0, "ORBIT ARP", 6, pal.bright, 0.92);

        let tilt_deg = if speed > 1e-4 {
            let horiz = (engine.omega.y * engine.omega.y + engine.omega.z * engine.omega.z).sqrt();
            (-engine.omega.x).atan2(horiz).to_degrees()
        } else {
            0.0
        };
        let note_str = if speed > 0.05 {
            let oct = (last_note as i32 / 12) - 1;
            format!("{}{}", midi_note_name(last_note), oct)
        } else {
            "---".to_string()
        };

        let mode_line = match engine.mode {
            OrbitMode::FreeArp => "* MODE 1: FREE ARP".to_string(),
            OrbitMode::BpmSync => "* MODE 2: BPM SYNC (120 BPM)".to_string(),
            OrbitMode::Entropy => "* MODE 3: ENTROPY".to_string(),
        };
        fb.draw_text_centered(cx, 272.0, &mode_line, 3, pal.bright, 0.95);

        let sub_hud = match engine.mode {
            OrbitMode::FreeArp => format!(
                "{:>4.1} HZ   |   TILT {:>+4.0} DEG   |   NOTE {}",
                engine.last_step_rate_hz(),
                tilt_deg,
                note_str
            ),
            OrbitMode::BpmSync => {
                let div = if speed > 0.05 {
                    BPM_DIVISIONS[engine.last_division_idx()].label
                } else {
                    "---"
                };
                format!(
                    "DIV {:>5}   |   TILT {:>+4.0} DEG   |   NOTE {}",
                    div, tilt_deg, note_str
                )
            }
            OrbitMode::Entropy => {
                let pct = (entropy * 100.0).round() as u32;
                let filled = ((entropy * 12.0).round() as usize).min(12);
                let mut bar = String::with_capacity(14);
                bar.push('[');
                for i in 0..12 {
                    bar.push(if i < filled { '#' } else { '-' });
                }
                bar.push(']');
                format!("{} {:>3}%   |   SPD {:>4.1}", bar, pct, speed)
            }
        };
        fb.draw_text_centered(cx, 326.0, &sub_hud, 3, pal.bright, 0.72);

        // Orbital crosshairs & outer ring
        let outer_r = radius * 1.09;
        let ring_col = if is_holding { pal.bright } else { pal.faint };
        fb.draw_circle_ring(
            cx,
            cy,
            outer_r,
            ring_col,
            if is_holding { 2.8 } else { 1.4 },
            if is_holding { 2.2 } else { 0.6 },
        );
        fb.draw_glow_line(cx - radius * 1.18, cy, cx + radius * 1.18, cy, pal.faint, 1.0, 0.2);
        fb.draw_glow_line(cx, cy - radius * 1.18, cx, cy + radius * 1.18, pal.faint, 1.0, 0.2);

        // Click shockwave ripple
        if ripple_age < 0.55 {
            let p = ripple_age / 0.55;
            let rr = 32.0 + p * (radius * 1.25);
            let a = (1.0 - p) * (1.0 - p);
            let r_col = [pal.bright[0] * a, pal.bright[1] * a, pal.bright[2] * a];
            fb.draw_circle_ring(
                ripple_center.0,
                ripple_center.1,
                rr,
                r_col,
                2.8 * (1.0 - p) + 0.8,
                2.5,
            );
        }

        // Giant centered 3D phosphor wireframe sphere (dims smoothly during outro card)
        let outro_dim = if frame_idx >= 1644 {
            1.0 - 0.78 * ease_in_out((frame_idx - 1644) as f32 / 36.0)
        } else {
            1.0
        };
        let sphere_pal = Palette {
            bright: [
                pal.bright[0] * outro_dim,
                pal.bright[1] * outro_dim,
                pal.bright[2] * outro_dim,
            ],
            dim: [
                pal.dim[0] * outro_dim,
                pal.dim[1] * outro_dim,
                pal.dim[2] * outro_dim,
            ],
            faint: pal.faint,
        };
        draw_wireframe_sphere(
            fb,
            cx,
            cy,
            radius,
            engine.orientation,
            engine.omega,
            sphere_pal,
            flash,
            last_note,
            entropy,
            t,
        );

        if show_held_label {
            fb.draw_text_centered(cx, cy + radius + 72.0, "HELD - STOPPED", 4, pal.bright, 0.95);
        }

        // Lower-third live phosphor oscilloscope
        draw_scope(
            fb,
            84.0,
            1485.0,
            WIDTH as f32 - 168.0,
            115.0,
            &frame_audio,
            pal,
            flash,
        );

        // Footer gesture legend / Outro card
        if frame_idx >= 1644 {
            let title_alpha = ease_in_out((frame_idx - 1644) as f32 / 36.0);
            fb.draw_text_centered(cx, cy - 26.0, "ORBIT ARP", 10, pal.bright, title_alpha);
            fb.draw_text_centered(
                cx,
                cy + 58.0,
                "3D SPIN ARPEGGIATOR - VST3 / CLAP",
                3,
                [185.0, 255.0, 210.0],
                title_alpha * 0.88,
            );
        } else {
            fb.draw_text_centered(
                cx,
                1660.0,
                "CLICK: MODE   *   FLICK: SPIN   *   HOLD: STOP",
                2,
                pal.bright,
                0.62,
            );
        }

        if cursor_visible {
            fb.draw_cursor(cursor_pos.0, cursor_pos.1, cursor_pressed, pal.bright);
        }

        let bytes = fb.to_bgra_bytes(master_fade);

        if let Some(dir) = preview_dir {
            if matches!(frame_idx, 200 | 720 | 1200 | 1700) {
                let path = format!("{dir}/frame_{frame_idx:04}.ppm");
                write_ppm_from_bgra(&path, bytes)?;
            }
        }

        if stream_stdout {
            out_writer.write_all(bytes)?;
        }
    }

    if stream_stdout {
        out_writer.flush()?;
    }

    if audio_only {
        write_wav_f32(wav_path, SAMPLE_RATE as u32, &all_audio)?;
        eprintln!(
            "Wrote synced 48kHz audio ({} samples, {}s) -> {}",
            all_audio.len(),
            DURATION_S,
            wav_path
        );
    } else {
        eprintln!("Streamed {} 1080x1920 frames ({}s)", TOTAL_FRAMES, DURATION_S);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_wireframe_sphere(
    fb: &mut FrameBuf,
    cx: f32,
    cy: f32,
    radius: f32,
    q: Quat,
    omega: Vec3,
    pal: Palette,
    flash: f32,
    last_note: u8,
    entropy_jitter: f32,
    time_s: f32,
) {
    let project = |p: Vec3, seed: f32| -> (f32, f32, f32) {
        let mut v = p;
        if entropy_jitter > 0.02 {
            let amt = entropy_jitter * 0.045;
            let phase = time_s * 18.0 + seed * 11.3;
            v.x += phase.sin() * amt;
            v.y += (phase * 1.37).cos() * amt;
        }
        let denom = (CAM_Z - v.z).max(0.5);
        let scale = (CAM_Z - 0.15) / denom;
        (cx + v.x * radius * scale, cy - v.y * radius * scale, v.z)
    };

    let lat_rings = (WIREFRAME_DETAIL / 2).max(5);
    let lon_rings = WIREFRAME_DETAIL;
    let segs = 44usize;
    let active_lon = (last_note as usize) % lon_rings;
    let active_lat = (last_note as usize) % lat_rings;

    let style = |z_mid: f32, is_eq: bool, is_hl: bool| -> ([f32; 3], f32, f32) {
        let depth = ((z_mid + 1.0) * 0.5).clamp(0.0, 1.0);
        let pulse = if is_hl { flash } else { flash * 0.25 };
        let col = [
            lerp(pal.dim[0], pal.bright[0], depth) + pulse * 110.0,
            lerp(pal.dim[1], pal.bright[1], depth) + pulse * 110.0,
            lerp(pal.dim[2], pal.bright[2], depth) + pulse * 110.0,
        ];
        let w = if is_eq {
            2.9
        } else if is_hl && flash > 0.2 {
            3.1
        } else {
            1.8
        } * (0.65 + 0.55 * depth);
        let glow = (0.75 + depth * 1.65) + if is_hl { flash * 2.4 } else { 0.0 };
        (col, w, glow)
    };

    for ring in 1..lat_rings {
        let frac = ring as f32 / lat_rings as f32;
        let phi = (frac - 0.5) * PI;
        let y = phi.sin();
        let r_ring = phi.cos();
        let is_eq = (frac - 0.5).abs() < (0.6 / lat_rings as f32);
        let is_hl = ring == active_lat;

        let p0 = q.rotate_vec3(Vec3::new(r_ring, y, 0.0));
        let (mut x0, mut y0, mut z0) = project(p0, ring as f32);
        for s in 1..=segs {
            let theta = (s as f32 / segs as f32) * TAU;
            let p = q.rotate_vec3(Vec3::new(r_ring * theta.cos(), y, r_ring * theta.sin()));
            let (x1, y1, z1) = project(p, (ring * 31 + s) as f32);
            let (col, w, g) = style(0.5 * (z0 + z1), is_eq, is_hl);
            fb.draw_glow_line(x0, y0, x1, y1, col, w, g);
            x0 = x1;
            y0 = y1;
            z0 = z1;
        }
    }

    for m in 0..lon_rings {
        let theta = (m as f32 / lon_rings as f32) * PI;
        let ct = theta.cos();
        let st = theta.sin();
        let is_hl = m == active_lon;

        let p0 = q.rotate_vec3(Vec3::new(0.0, -1.0, 0.0));
        let (mut x0, mut y0, mut z0) = project(p0, m as f32);
        for s in 1..=segs {
            let phi = (s as f32 / segs as f32) * TAU - PI * 0.5;
            let r_lat = phi.cos();
            let p = q.rotate_vec3(Vec3::new(r_lat * ct, phi.sin(), r_lat * st));
            let (x1, y1, z1) = project(p, (m * 47 + s) as f32);
            let (col, w, g) = style(0.5 * (z0 + z1), false, is_hl);
            fb.draw_glow_line(x0, y0, x1, y1, col, w, g);
            x0 = x1;
            y0 = y1;
            z0 = z1;
        }
    }

    if omega.length() > 0.05 {
        let axis = omega.normalized();
        let (x0, y0, _) = project(axis.scale(-1.24), 0.0);
        let (x1, y1, _) = project(axis.scale(1.24), 1.0);
        fb.draw_glow_line(x0, y0, x1, y1, pal.bright, 2.5, 2.2);
        fb.draw_disc(x1, y1, 7.5 + flash * 3.5, [220.0, 255.0, 235.0], 1.0);
        fb.draw_circle_ring(x0, y0, 5.5, pal.bright, 2.0, 1.0);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_scope(
    fb: &mut FrameBuf,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    samples: &[f32],
    pal: Palette,
    flash: f32,
) {
    fb.draw_glow_line(x, y, x + w, y, pal.faint, 1.4, 0.3);
    fb.draw_glow_line(x, y + h, x + w, y + h, pal.faint, 1.4, 0.3);
    fb.draw_glow_line(x, y, x, y + h, pal.faint, 1.4, 0.3);
    fb.draw_glow_line(x + w, y, x + w, y + h, pal.faint, 1.4, 0.3);

    let mid_y = y + h * 0.5;
    let half_h = h * 0.44;
    let col = [
        pal.bright[0] + flash * 80.0,
        pal.bright[1] + flash * 80.0,
        pal.bright[2] + flash * 80.0,
    ];

    let step = 3usize;
    let count = samples.len() / step;
    if count < 2 {
        return;
    }
    let mut px = x;
    let mut py = mid_y - samples[0].clamp(-1.0, 1.0) * half_h;
    for i in 1..count {
        let nx = x + (i as f32 / (count - 1) as f32) * w;
        let ny = mid_y - samples[i * step].clamp(-1.0, 1.0) * half_h;
        fb.draw_glow_line(px, py, nx, ny, col, 2.2, 1.6);
        px = nx;
        py = ny;
    }
}

fn write_ppm_from_bgra(path: &str, bgra: &[u8]) -> io::Result<()> {
    let mut f = BufWriter::new(std::fs::File::create(path)?);
    writeln!(f, "P6\n{} {}\n255", WIDTH, HEIGHT)?;
    for px in bgra.chunks_exact(4) {
        f.write_all(&[px[2], px[1], px[0]])?;
    }
    f.flush()
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '*' => [0x00, 0x0E, 0x1F, 0x1F, 0x1F, 0x0E, 0x00],
        _ => [0x00; 7],
    }
}
