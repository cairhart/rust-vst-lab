use std::f32::consts::TAU;

use crate::engine::NUM_ECHO_GHOSTS;

pub const CHASSIS_W: usize = 860;
pub const CHASSIS_H: usize = 520;
pub const STAGE_W: usize = 804;
pub const STAGE_H: usize = 306;
pub const KNOB_TEX_SIZE: usize = 160;

const ELEPHANT_SVG: &str = include_str!("../assets/elephant.svg");

#[inline]
fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_216.0
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Generate the warm bead-blasted satin-silver anodized aluminum chassis (Concept B / Braun / TE aesthetic)
/// with directional top-left studio lighting, fine micro-bead texture, and precision milled edge bevels.
pub fn generate_neon_chassis_rgba() -> Vec<u8> {
    let mut out = vec![0u8; CHASSIS_W * CHASSIS_H * 4];
    for py in 0..CHASSIS_H {
        let ny = py as f32 / CHASSIS_H as f32;
        for px in 0..CHASSIS_W {
            let nx = px as f32 / CHASSIS_W as f32;

            // Soft gallery studio illumination: warm satin platinum top-left -> softly shaded bottom-right
            let light = 1.0 - (nx * 0.075 + ny * 0.115);
            // Subtle horizontal brushed-anodized grain + micro bead-blast sparkle
            let brush = (hash01(((py / 1) as u32).wrapping_mul(977) ^ ((px / 14) as u32).wrapping_mul(37)) - 0.5) * 2.2;
            let bead = (hash01((px as u32).wrapping_mul(73) ^ (py as u32).wrapping_mul(911)) - 0.5) * 2.4;

            let mut r = 228.0 * light + brush + bead;
            let mut g = 228.0 * light + brush + bead;
            let mut b = 224.0 * light + brush + bead;

            // Subtle milled outer enclosure chamfer (top/left bright catch-light, bottom/right shadow lip)
            let d_l = px;
            let d_r = CHASSIS_W - 1 - px;
            let d_t = py;
            let d_b = CHASSIS_H - 1 - py;
            let edge = d_l.min(d_r).min(d_t).min(d_b);
            if edge == 0 {
                r = 148.0;
                g = 148.0;
                b = 144.0;
            } else if edge <= 2 {
                if d_t <= 2 || d_l <= 2 {
                    r += 20.0;
                    g += 20.0;
                    b += 19.0;
                } else {
                    r -= 28.0;
                    g -= 28.0;
                    b -= 27.0;
                }
            } else if edge == 3 {
                if d_b == 3 || d_r == 3 {
                    r -= 10.0;
                    g -= 10.0;
                    b -= 10.0;
                }
            }

            let o = (py * CHASSIS_W + px) * 4;
            out[o] = r.clamp(0.0, 255.0) as u8;
            out[o + 1] = g.clamp(0.0, 255.0) as u8;
            out[o + 2] = b.clamp(0.0, 255.0) as u8;
            out[o + 3] = 255;
        }
    }
    out
}

/// Generate a 2x supersampled photorealistic conical brushed-aluminum & dark-charcoal skirt rotary knob
/// (`160x160` RGBA) matching Concept B: soft studio drop shadow onto satin-silver, dark anodized skirt,
/// bright machined bevel rim, and radial anisotropic lathe-turned satin-silver top cap!
pub fn generate_neon_knob_rgba() -> Vec<u8> {
    let mut out = vec![0u8; KNOB_TEX_SIZE * KNOB_TEX_SIZE * 4];
    let cx = KNOB_TEX_SIZE as f32 * 0.5;
    let cy = KNOB_TEX_SIZE as f32 * 0.5 - 3.0;

    let r_collar = 54.0f32;
    let r_skirt = 50.5f32;
    let r_rim = 41.5f32;
    let r_top = 37.8f32;

    // Soft top-left gallery studio key light
    let lx = -0.54f32;
    let ly = -0.66f32;
    let lz = 0.52f32;

    let samples = [(-0.25f32, -0.25f32), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)];

    for py in 0..KNOB_TEX_SIZE {
        for px in 0..KNOB_TEX_SIZE {
            let mut acc = [0.0f32; 4];
            for &(ox, oy) in &samples {
                let x = px as f32 + 0.5 + ox;
                let y = py as f32 + 0.5 + oy;
                let dx = x - cx;
                let dy = y - cy;
                let d = (dx * dx + dy * dy).sqrt();

                // Realistic soft cast studio shadow falling down-right onto satin-silver aluminum
                let sdx = dx - 5.5;
                let sdy = dy - 10.5;
                let sd = (sdx * sdx + sdy * sdy).sqrt();
                let shadow_wide = smoothstep(r_collar + 22.0, r_collar - 6.0, sd) * 0.30;
                let shadow_mid = smoothstep(r_collar + 8.0, r_collar - 2.0, (dx - 2.0).hypot(dy - 4.0)) * 0.28;
                let shadow_contact = smoothstep(r_collar + 3.0, r_collar - 1.0, d) * 0.34;
                let shadow_a = (shadow_wide + shadow_mid + shadow_contact).min(0.62);

                let mut sr = 52.0f32;
                let mut sg = 53.0f32;
                let mut sb = 56.0f32;
                let mut sa = shadow_a;

                let body_cov = smoothstep(r_collar + 0.85, r_collar - 0.85, d);
                if body_cov > 0.001 {
                    let ang = dy.atan2(dx);
                    let nx_r = if d > 1e-4 { dx / d } else { 0.0 };
                    let ny_r = if d > 1e-4 { dy / d } else { 0.0 };

                    // Anisotropic radial brushed aluminum sheen (two opposing metallic fans!)
                    let aniso = ((ang * 2.0 - 1.15).cos()).abs().powf(1.85);
                    let aniso_sec = ((ang * 2.0 + 0.42).cos()).abs().powf(4.0) * 0.35;
                    let micro_ring = ((d * 2.4).sin() * 0.5 + 0.5) * 0.03;

                    let (kr, kg, kb) = if d > r_skirt {
                        // Recessed dark gunmetal base collar ring
                        let shade = 0.62 + 0.38 * (-nx_r * 0.55 - ny_r * 0.65).clamp(-0.6, 0.9);
                        let v = (42.0 * shade).clamp(16.0, 90.0);
                        (v, v, v + 2.0)
                    } else if d > r_rim {
                        // Deep anodized charcoal conical skirt with subtle knurled texture
                        let t = (d - r_rim) / (r_skirt - r_rim);
                        let slope = 0.62 + 0.25 * t;
                        let nz = (1.0 - slope * slope).max(0.1).sqrt();
                        let knurl = (ang * 44.0).sin() * 0.04;
                        let nx = nx_r * slope + knurl * (-ny_r);
                        let ny = ny_r * slope + knurl * nx_r;
                        let ndotl = (nx * lx + ny * ly + nz * lz).clamp(0.0, 1.0);
                        let rim_glint = smoothstep(0.45, 0.0, t) * ((-ny_r * 0.7 - nx_r * 0.5 + 0.4).clamp(0.0, 1.0)) * 34.0;
                        let base = 44.0 + 38.0 * ndotl + rim_glint + knurl * 16.0;
                        (base, base, base + 2.0)
                    } else if d > r_top {
                        // Razor-crisp bright machined aluminum chamfer lip around the top face
                        let t = (d - r_top) / (r_rim - r_top);
                        let slope = 0.42 * (1.0 - 0.3 * t);
                        let nz = (1.0 - slope * slope).sqrt();
                        let ndotl = (nx_r * slope * lx + ny_r * slope * ly + nz * lz).clamp(0.0, 1.0);
                        let v = 138.0 + 108.0 * ndotl + aniso * 24.0;
                        (v, v, v - 1.0)
                    } else {
                        // Satin radially-brushed brushed-aluminum conical top face (Concept B signature!)
                        let u = d / r_top;
                        let slope = 0.14 * u;
                        let nz = (1.0 - slope * slope).sqrt();
                        let ndotl = (nx_r * slope * lx + ny_r * slope * ly + nz * lz).clamp(0.0, 1.0);
                        let metal = 152.0 + 48.0 * ndotl + (aniso * 46.0 + aniso_sec * 24.0) * (0.25 + 0.75 * u) + micro_ring * 22.0;
                        // Subtle shadow ring right at inner chamfer edge
                        let edge_ao = 1.0 - smoothstep(r_top - 3.5, r_top, d) * 0.10;
                        let v = metal * edge_ao;
                        (v, v, v - 2.0)
                    };

                    sr = sr * (1.0 - body_cov) + kr.clamp(0.0, 255.0) * body_cov;
                    sg = sg * (1.0 - body_cov) + kg.clamp(0.0, 255.0) * body_cov;
                    sb = sb * (1.0 - body_cov) + kb.clamp(0.0, 255.0) * body_cov;
                    sa = (sa * (1.0 - body_cov) + body_cov).clamp(0.0, 1.0);
                }

                acc[0] += sr * sa;
                acc[1] += sg * sa;
                acc[2] += sb * sa;
                acc[3] += sa;
            }

            let a = (acc[3] * 0.25).clamp(0.0, 1.0);
            let o = (py * KNOB_TEX_SIZE + px) * 4;
            if a > 1e-4 {
                out[o] = (acc[0] * 0.25 / a).clamp(0.0, 255.0) as u8;
                out[o + 1] = (acc[1] * 0.25 / a).clamp(0.0, 255.0) as u8;
                out[o + 2] = (acc[2] * 0.25 / a).clamp(0.0, 255.0) as u8;
                out[o + 3] = (a * 255.0).round() as u8;
            }
        }
    }
    out
}

/// Exact stage-space (`STAGE_W x STAGE_H`) vector polylines & SVG anchor vertices parsed directly
/// from `assets/elephant.svg` so the process stinger draws the exact contours before neon ignition.
#[derive(Clone, Debug)]
pub struct ElephantStagePaths {
    pub body: Vec<(f32, f32)>,
    pub ear: Vec<(f32, f32)>,
    pub tusk: Vec<(f32, f32)>,
    pub eye: Vec<(f32, f32)>,
    pub body_anchors: Vec<(f32, f32)>,
    pub ear_anchors: Vec<(f32, f32)>,
    pub tusk_anchors: Vec<(f32, f32)>,
    pub floor_y: f32,
}

/// Compute the exact stage-space coordinates of all `elephant.svg` contours (1:1 aligned with `NeonElephantRenderer`).
pub fn elephant_stage_paths() -> ElephantStagePaths {
    let raw_paths = extract_svg_paths(ELEPHANT_SVG);
    let (body_svg, body_anc) = raw_paths
        .first()
        .map(|d| parse_svg_path_d_with_anchors(d))
        .unwrap_or_default();
    let (ear_svg, ear_anc) = raw_paths
        .get(1)
        .map(|d| parse_svg_path_d_with_anchors(d))
        .unwrap_or_default();
    let (tusk_svg, tusk_anc) = raw_paths
        .get(3)
        .map(|d| parse_svg_path_d_with_anchors(d))
        .unwrap_or_default();
    let mut eye_svg = Vec::with_capacity(33);
    for i in 0..=32 {
        let a = (i as f32 / 32.0) * TAU;
        eye_svg.push((129.68607 + 1.7503638 * a.cos(), 97.543007 + 2.0686119 * a.sin()));
    }

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for poly in [&body_svg, &ear_svg, &tusk_svg, &eye_svg] {
        for &(x, y) in poly {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    let svg_w = (max_x - min_x).max(1.0);
    let svg_h = (max_y - min_y).max(1.0);

    let floor_y = STAGE_H as f32 - 28.0;
    let target_h = STAGE_H as f32 * 0.72;
    let scale = target_h / svg_h;
    let draw_w = svg_w * scale;
    let draw_h = svg_h * scale;
    let elephant_cx = STAGE_W as f32 * 0.50;
    let elephant_cy = floor_y - draw_h * 0.5 - 4.0;
    let ox = elephant_cx - draw_w * 0.5 - min_x * scale;
    let oy = elephant_cy - draw_h * 0.5 - min_y * scale;

    let map_poly = |poly: &[(f32, f32)]| -> Vec<(f32, f32)> {
        poly.iter()
            .map(|&(x, y)| (x * scale + ox, y * scale + oy))
            .collect()
    };

    ElephantStagePaths {
        body: map_poly(&body_svg),
        ear: map_poly(&ear_svg),
        tusk: map_poly(&tusk_svg),
        eye: map_poly(&eye_svg),
        body_anchors: map_poly(&body_anc),
        ear_anchors: map_poly(&ear_anc),
        tusk_anchors: map_poly(&tusk_anc),
        floor_y,
    }
}

/// Real-time smoked-glass infinity-mirror neon sculpture renderer matching Concept B:
/// - Deeply recessed 3D dark anodized chamber with slanted sidewalls, floor ledge, and diagonal glass sheen
/// - User's exact `elephant.svg` bent into frosted glass neon tubes (coral-pink, ice-cyan, champagne-gold)
/// - Live inward-receding infinity-mirror echoes scaled by Echo Time, Feedback, and live delay energy
/// - Real-time glossy floor reflection under the elephant's glowing legs!
pub struct NeonElephantRenderer {
    chamber_bg: Vec<[f32; 3]>,
    glass_sheen: Vec<f32>,
    /// Mask (`0.0..1.0`) marking the glossy bottom acrylic interior floor ledge for real-time neon bounce.
    floor_mask: Vec<f32>,
    dist_body: Vec<f32>,
    dist_ear: Vec<f32>,
    dist_tusk: Vec<f32>,
    dist_eye: Vec<f32>,
    elephant_cx: f32,
    elephant_cy: f32,
    floor_y: f32,
    pub rgba: Vec<u8>,
}

impl Default for NeonElephantRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl NeonElephantRenderer {
    pub fn new() -> Self {
        // 1. Parse exact cubic-Bezier SVG contours from user's assets/elephant.svg
        let raw_paths = extract_svg_paths(ELEPHANT_SVG);
        let body_svg = raw_paths.first().map(|d| parse_svg_path_d(d)).unwrap_or_default();
        let ear_svg = raw_paths.get(1).map(|d| parse_svg_path_d(d)).unwrap_or_default();
        // Skip path3 stub; path4 is the full curving tusk
        let tusk_svg = raw_paths.get(3).map(|d| parse_svg_path_d(d)).unwrap_or_default();
        let mut eye_svg = Vec::with_capacity(33);
        for i in 0..=32 {
            let a = (i as f32 / 32.0) * TAU;
            eye_svg.push((129.68607 + 1.7503638 * a.cos(), 97.543007 + 2.0686119 * a.sin()));
        }

        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for poly in [&body_svg, &ear_svg, &tusk_svg, &eye_svg] {
            for &(x, y) in poly {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        let svg_w = (max_x - min_x).max(1.0);
        let svg_h = (max_y - min_y).max(1.0);

        // Center hero neon elephant majestically inside the recessed smoked-glass chamber!
        // Bottom feet sit right above the glossy dark interior floor ledge (`floor_y = STAGE_H - 28`)
        let floor_y = STAGE_H as f32 - 28.0;
        let target_h = STAGE_H as f32 * 0.72;
        let scale = target_h / svg_h;
        let draw_w = svg_w * scale;
        let draw_h = svg_h * scale;
        let elephant_cx = STAGE_W as f32 * 0.50;
        let elephant_cy = floor_y - draw_h * 0.5 - 4.0;
        let ox = elephant_cx - draw_w * 0.5 - min_x * scale;
        let oy = elephant_cy - draw_h * 0.5 - min_y * scale;

        let map_poly = |poly: &[(f32, f32)]| -> Vec<(f32, f32)> {
            poly.iter()
                .map(|&(x, y)| (x * scale + ox, y * scale + oy))
                .collect()
        };

        let body_pts = map_poly(&body_svg);
        let ear_pts = map_poly(&ear_svg);
        let tusk_pts = map_poly(&tusk_svg);
        let eye_pts = map_poly(&eye_svg);

        // Proper hand-bent glass-neon occlusion (no X-ray magenta lines crossing behind the cyan ear or gold tusk!)
        let body_visible_segs = filter_occluded_segments(&body_pts, &[&ear_pts, &tusk_pts], 2.8);
        let ear_segs: Vec<((f32, f32), (f32, f32))> = ear_pts.windows(2).map(|w| (w[0], w[1])).collect();
        let tusk_segs: Vec<((f32, f32), (f32, f32))> = tusk_pts.windows(2).map(|w| (w[0], w[1])).collect();
        let eye_segs: Vec<((f32, f32), (f32, f32))> = eye_pts.windows(2).map(|w| (w[0], w[1])).collect();

        let dist_body = build_exact_segments_sdf(STAGE_W, STAGE_H, &body_visible_segs);
        let dist_ear = build_exact_segments_sdf(STAGE_W, STAGE_H, &ear_segs);
        let dist_tusk = build_exact_segments_sdf(STAGE_W, STAGE_H, &tusk_segs);
        let dist_eye = build_exact_segments_sdf(STAGE_W, STAGE_H, &eye_segs);

        // 2. Precompute deeply recessed 3D smoked-obsidian infinity-mirror chamber geometry & diagonal glass sheen!
        let mut chamber_bg = vec![[0.0f32; 3]; STAGE_W * STAGE_H];
        let mut glass_sheen = vec![0.0f32; STAGE_W * STAGE_H];
        let mut floor_mask = vec![0.0f32; STAGE_W * STAGE_H];

        // Inner back-wall recess dimensions (creating realistic 3D trapezoidal sidewalls, ceiling & floor ledge!)
        let pad_x = 42.0f32;
        let pad_top = 24.0f32;
        let pad_bot = 26.0f32;
        let w_f = STAGE_W as f32;
        let h_f = STAGE_H as f32;

        for py in 0..STAGE_H {
            let fy = py as f32 + 0.5;
            for px in 0..STAGE_W {
                let fx = px as f32 + 0.5;
                let idx = py * STAGE_W + px;

                // Normalized depth into the recessed walls (`0.0` at front glass bezel, `1.0` at inner backplate)
                let t_left = fx / pad_x;
                let t_right = (w_f - fx) / pad_x;
                let t_top = fy / pad_top;
                let t_bot = (h_f - fy) / pad_bot;

                let grain = (hash01((px as u32).wrapping_mul(59) ^ (py as u32).wrapping_mul(919)) - 0.5) * 0.004;

                let col = if t_left >= 1.0 && t_right >= 1.0 && t_top >= 1.0 && t_bot >= 1.0 {
                    // Pitch-dark deep smoked-obsidian infinity mirror backplate
                    let nx = (fx / w_f) - 0.5;
                    let ny = (fy / h_f) - 0.5;
                    let vig = (1.0 - (nx * nx * 0.55 + ny * ny * 0.65)).clamp(0.45, 1.0);
                    [0.018 * vig + grain, 0.019 * vig + grain, 0.030 * vig + grain]
                } else {
                    // Determine which of the 4 slanted interior chamber faces we are on
                    let m_lr = t_left.min(t_right);
                    let m_tb = t_top.min(t_bot);
                    if m_tb < m_lr {
                        if t_top < t_bot {
                            // Top interior dark anodized ceiling bevel
                            let depth = t_top.clamp(0.0, 1.0);
                            let v = 0.085 - 0.055 * depth;
                            // Crisp bevel highlight right at back seam (`depth ~ 0.96`)
                            let seam = smoothstep(0.88, 1.0, depth) * 0.018;
                            [v + seam + grain, v + seam + grain, (v + seam) * 1.12 + grain]
                        } else {
                            // Bottom glossy smoked-glass interior floor ledge!
                            let depth = t_bot.clamp(0.0, 1.0);
                            let v = 0.072 - 0.036 * depth;
                            let rim = smoothstep(0.90, 1.0, depth) * 0.028;
                            floor_mask[idx] = smoothstep(0.05, 0.25, depth) * smoothstep(1.0, 0.85, depth);
                            [v + rim + grain, v + rim + grain, (v + rim) * 1.14 + grain]
                        }
                    } else {
                        // Left or right slanted anodized matte sidewalls
                        let depth = m_lr.clamp(0.0, 1.0);
                        let side_lit = if t_left < t_right { 1.12 } else { 0.88 };
                        let v = (0.095 - 0.062 * depth) * side_lit;
                        let seam = smoothstep(0.92, 1.0, depth) * 0.016;
                        [v + seam + grain, v + seam + grain, (v + seam) * 1.10 + grain]
                    }
                };

                // Subtle front smoked-glass inner bezel lip shadow
                let edge_px = fx.min(w_f - fx).min(fy).min(h_f - fy);
                let bezel_ao = smoothstep(0.0, 6.0, edge_px) * 0.55 + 0.45;
                chamber_bg[idx] = [
                    (col[0] * bezel_ao).max(0.0),
                    (col[1] * bezel_ao).max(0.0),
                    (col[2] * bezel_ao).max(0.0),
                ];

                // Authentic Concept A/B subtle diagonal top-left smoked-glass reflection pane!
                let diag = fx * 0.72 + fy;
                let pane_edge = smoothstep(238.0, 224.0, diag);
                let top_fade = smoothstep(210.0, 12.0, fy);
                let edge_inset = smoothstep(2.0, 10.0, edge_px);
                glass_sheen[idx] = pane_edge * top_fade * edge_inset * 0.088;
            }
        }

        Self {
            chamber_bg,
            glass_sheen,
            floor_mask,
            dist_body,
            dist_ear,
            dist_tusk,
            dist_eye,
            elephant_cx,
            elephant_cy,
            floor_y,
            rgba: vec![0u8; STAGE_W * STAGE_H * 4],
        }
    }

    #[inline]
    fn sample_sdf(sdf: &[f32], fx: f32, fy: f32) -> f32 {
        if fx < 0.0 || fy < 0.0 || fx >= (STAGE_W - 1) as f32 || fy >= (STAGE_H - 1) as f32 {
            return 999.0;
        }
        let x0 = fx as usize;
        let y0 = fy as usize;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let idx = y0 * STAGE_W + x0;
        let d00 = sdf[idx];
        let d10 = sdf[idx + 1];
        let d01 = sdf[idx + STAGE_W];
        let d11 = sdf[idx + STAGE_W + 1];
        let top = d00 + (d10 - d00) * tx;
        let bot = d01 + (d11 - d01) * tx;
        top + (bot - top) * ty
    }

    /// Render one live 60 FPS frame of the smoked-glass infinity-mirror Neon Elephant display!
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        echo_time_ms: f32,
        echo_feedback: f32,
        echo_mix: f32,
        reverb_space: f32,
        reverb_mix: f32,
        time_s: f32,
        input_rms: f32,
        echo_ghosts: &[f32; NUM_ECHO_GHOSTS],
        bloom_energy: f32,
    ) {
        self.render_staged(
            echo_time_ms,
            echo_feedback,
            echo_mix,
            reverb_space,
            reverb_mix,
            time_s,
            input_rms,
            echo_ghosts,
            bloom_energy,
            1.0,
            1.0,
            1.0,
        );
    }

    /// Staged render supporting progressive process animations (neon ignition, 3D chamber reveal, glass sheen).
    #[allow(clippy::too_many_arguments)]
    pub fn render_staged(
        &mut self,
        echo_time_ms: f32,
        echo_feedback: f32,
        echo_mix: f32,
        reverb_space: f32,
        reverb_mix: f32,
        time_s: f32,
        input_rms: f32,
        echo_ghosts: &[f32; NUM_ECHO_GHOSTS],
        bloom_energy: f32,
        ignition: f32,
        chamber_alpha: f32,
        sheen_alpha: f32,
    ) {
        let ig = ignition.clamp(0.0, 1.0);
        let ch_a = chamber_alpha.clamp(0.0, 1.0);
        let sh_a = sheen_alpha.clamp(0.0, 1.0);

        // Subtle authentic glass-neon transformer micro-shimmer + audio dynamics
        let buzz = 1.0 + 0.012 * (time_s * 37.0).sin() + 0.008 * (time_s * 83.0 + 1.4).sin();
        let dry_surge = (input_rms * 2.4).clamp(0.0, 1.0);
        let wet_bloom = (bloom_energy * 0.90 + reverb_mix * reverb_space * 0.22).clamp(0.0, 1.2);

        let tube_gain = (1.02 + dry_surge * 0.34 + wet_bloom * 0.14) * buzz * ig;
        let halo_gain = (0.72 + wet_bloom * 0.42 + reverb_mix * 0.16) * ig;
        let wall_bloom_r = 28.0 + reverb_space * 36.0 + wet_bloom * 20.0;
        let inv_bloom_r2 = 1.0 / (wall_bloom_r * wall_bloom_r);
        let wall_bloom_amp = (0.15 + reverb_mix * (0.10 + reverb_space * 0.12) + wet_bloom * 0.18) * ig;

        // Infinity-mirror receding echo reflections (Concept A & B signature optical tunnel!)
        // - Echo Time adjusts optical mirror depth step
        // - Feedback adjusts decay across the 4 receding bounces
        // - Echo Mix + live delay taps drive brightness & gentle breathing parallax!
        let time_norm = ((echo_time_ms - 40.0) / 1160.0).clamp(0.0, 1.0);
        let depth_step = 0.048 + time_norm * 0.056; // 4.8% .. 10.4% perspective shrink per mirror bounce
        let shift_x = -2.2 - time_norm * 3.8;       // Gentle inward vanishing perspective toward back-left
        let shift_y = -0.8 - time_norm * 1.4;

        // Tinted two-way smoked-mirror spectral shift (coral-rose -> dusty plum -> violet -> cool indigo)
        const MIRROR_BODY_COLS: [[f32; 3]; NUM_ECHO_GHOSTS] = [
            [0.86, 0.26, 0.48],
            [0.62, 0.22, 0.56],
            [0.38, 0.22, 0.62],
            [0.20, 0.28, 0.64],
        ];
        const MIRROR_EAR_COLS: [[f32; 3]; NUM_ECHO_GHOSTS] = [
            [0.14, 0.66, 0.90],
            [0.14, 0.48, 0.84],
            [0.16, 0.34, 0.78],
            [0.14, 0.26, 0.68],
        ];

        struct MirrorLayer {
            inv_scale: f32,
            dx: f32,
            dy: f32,
            intensity: f32,
            body_col: [f32; 3],
            ear_col: [f32; 3],
        }
        let mut layers = [
            MirrorLayer { inv_scale: 1.0, dx: 0.0, dy: 0.0, intensity: 0.0, body_col: [0.0; 3], ear_col: [0.0; 3] },
            MirrorLayer { inv_scale: 1.0, dx: 0.0, dy: 0.0, intensity: 0.0, body_col: [0.0; 3], ear_col: [0.0; 3] },
            MirrorLayer { inv_scale: 1.0, dx: 0.0, dy: 0.0, intensity: 0.0, body_col: [0.0; 3], ear_col: [0.0; 3] },
            MirrorLayer { inv_scale: 1.0, dx: 0.0, dy: 0.0, intensity: 0.0, body_col: [0.0; 3], ear_col: [0.0; 3] },
        ];
        let echo_gain = echo_mix.clamp(0.0, 1.0);
        for k in 0..NUM_ECHO_GHOSTS {
            let kf = (k + 1) as f32;
            // Feedback strictly controls how deeply reflections survive (0% -> 1 bounce, 90% -> full 4-layer tunnel)
            let fb_decay = (0.14 + echo_feedback * 0.94).clamp(0.0, 0.96).powf(kf);
            // Strictly 0.0 when ECHO MIX = 0%, scaling dramatically up with ECHO MIX + live delay taps!
            let knob_reflection = echo_gain * fb_decay * (0.78 / (1.0 + kf * 0.14));
            let live_pulse = echo_ghosts[k] * echo_gain * fb_decay * 1.10;
            let intensity = (knob_reflection + live_pulse).clamp(0.0, 1.05);
            let scale = (1.0 - kf * depth_step).max(0.56);
            let breath_y = (time_s * 1.5 - kf * 0.7).sin() * (0.5 + wet_bloom * 1.8) * echo_gain;
            layers[k] = MirrorLayer {
                inv_scale: 1.0 / scale,
                dx: kf * shift_x,
                dy: kf * shift_y + breath_y,
                intensity,
                body_col: MIRROR_BODY_COLS[k],
                ear_col: MIRROR_EAR_COLS[k],
            };
        }

        // Refined Concept B Frosted Glass Neon Palette:
        // Warm electric coral-pink body, ice-cyan ear & eye, warm champagne-gold tusk!
        const CORAL: [f32; 3] = [1.00, 0.30, 0.42];
        const ICE_CYAN: [f32; 3] = [0.16, 0.86, 1.00];
        const CHAMPAGNE: [f32; 3] = [1.00, 0.72, 0.22];

        let ecx = self.elephant_cx;
        let ecy = self.elephant_cy;
        let floor_y = self.floor_y;

        for py in 0..STAGE_H {
            let fy = py as f32 + 0.5;
            let row_off = py * STAGE_W;
            for px in 0..STAGE_W {
                let fx = px as f32 + 0.5;
                let idx = row_off + px;

                let bg_raw = self.chamber_bg[idx];
                // Blend cleanly from pure pitch-obsidian studio backdrop -> 3D beveled interior chamber!
                let mut r = 0.014 + (bg_raw[0] - 0.014) * ch_a;
                let mut g = 0.015 + (bg_raw[1] - 0.015) * ch_a;
                let mut b = 0.024 + (bg_raw[2] - 0.024) * ch_a;

                // --- 1. Inward-Receding Smoked-Glass Infinity-Mirror Echo Layers ---
                // Keep infinity-mirror reflections cleanly inside the inner recessed backplate
                if fx > 38.0 && fx < (STAGE_W as f32 - 38.0) && fy > 20.0 && fy < (STAGE_H as f32 - 22.0) {
                    for ly in &layers {
                        if ly.intensity < 0.015 {
                            continue;
                        }
                        let sx = (fx - ly.dx - ecx) * ly.inv_scale + ecx;
                        let sy = (fy - ly.dy - ecy) * ly.inv_scale + ecy;
                        if sx < 0.0 || sy < 0.0 || sx >= (STAGE_W - 1) as f32 || sy >= (STAGE_H - 1) as f32 {
                            continue;
                        }
                        let db = Self::sample_sdf(&self.dist_body, sx, sy);
                        if db < 20.0 {
                            let d2 = db * db;
                            let tube = (-d2 / 3.4).exp() * 0.65;
                            let halo = 0.22 / (1.0 + d2 * 0.045);
                            let e = (tube + halo) * ly.intensity;
                            r += ly.body_col[0] * e;
                            g += ly.body_col[1] * e;
                            b += ly.body_col[2] * e;
                        }
                        let de = Self::sample_sdf(&self.dist_ear, sx, sy);
                        if de < 18.0 {
                            let d2 = de * de;
                            let tube = (-d2 / 3.2).exp() * 0.62;
                            let halo = 0.20 / (1.0 + d2 * 0.05);
                            let e = (tube + halo) * ly.intensity;
                            r += ly.ear_col[0] * e;
                            g += ly.ear_col[1] * e;
                            b += ly.ear_col[2] * e;
                        }
                    }
                }

                // --- 2. Glossy Bottom Ledge Reflection of the Elephant's Glowing Legs! ---
                let fmask = self.floor_mask[idx] * ch_a * ig;
                if fmask > 0.01 {
                    let mirror_y = (2.0 * floor_y - fy).clamp(0.0, (STAGE_H - 1) as f32);
                    let db_ref = Self::sample_sdf(&self.dist_body, fx, mirror_y);
                    let d2 = db_ref * db_ref;
                    let ref_glow = (0.34 / (1.0 + d2 * 0.025) + 0.14 / (1.0 + d2 * 0.0028)) * fmask * (0.65 + wet_bloom * 0.45);
                    r += CORAL[0] * ref_glow * 0.85;
                    g += CORAL[1] * ref_glow * 0.72;
                    b += CORAL[2] * ref_glow * 0.78;
                }

                // --- 3. Hero Hand-Bent Frosted Glass Neon Elephant Tubes ---
                // 3a. Warm Electric Coral-Pink Body + Trunk + Legs + Tail
                let d_body = self.dist_body[idx];
                {
                    let d2 = d_body * d_body;
                    let core = if d_body < 5.5 { (-d2 / 1.75).exp() * tube_gain } else { 0.0 };
                    let mid = (0.48 / (1.0 + d2 * 0.048)) * halo_gain;
                    let f_bl = 1.0 / (1.0 + d2 * inv_bloom_r2);
                    let bloom = f_bl * f_bl * wall_bloom_amp;
                    let glow = mid + bloom;
                    r += CORAL[0] * glow + 1.00 * core * 1.48;
                    g += CORAL[1] * glow + 0.86 * core * 1.24;
                    b += CORAL[2] * glow + 0.88 * core * 1.28;
                }

                // 3b. Ice-Cyan Expressive Ear
                let d_ear = self.dist_ear[idx];
                {
                    let d2 = d_ear * d_ear;
                    let core = if d_ear < 5.5 { (-d2 / 1.65).exp() * tube_gain } else { 0.0 };
                    let mid = (0.46 / (1.0 + d2 * 0.052)) * halo_gain;
                    let f_bl = 1.0 / (1.0 + d2 * inv_bloom_r2 * 1.3);
                    let bloom = f_bl * f_bl * wall_bloom_amp * 0.82;
                    let glow = mid + bloom;
                    r += ICE_CYAN[0] * glow + 0.84 * core * 1.24;
                    g += ICE_CYAN[1] * glow + 0.98 * core * 1.42;
                    b += ICE_CYAN[2] * glow + 1.00 * core * 1.46;
                }

                // 3c. Warm Champagne-Gold Curving Tusk
                let d_tusk = self.dist_tusk[idx];
                {
                    let d2 = d_tusk * d_tusk;
                    let core = if d_tusk < 5.5 { (-d2 / 1.55).exp() * tube_gain } else { 0.0 };
                    let mid = (0.44 / (1.0 + d2 * 0.062)) * halo_gain;
                    let f_bl = 1.0 / (1.0 + d2 * inv_bloom_r2 * 2.1);
                    let bloom = f_bl * f_bl * wall_bloom_amp * 0.58;
                    let glow = mid + bloom;
                    r += CHAMPAGNE[0] * glow + 1.00 * core * 1.46;
                    g += CHAMPAGNE[1] * glow + 0.94 * core * 1.36;
                    b += CHAMPAGNE[2] * glow + 0.72 * core * 1.10;
                }

                // 3d. Ice-Cyan Eye Beacon
                let d_eye = self.dist_eye[idx];
                {
                    let d2 = d_eye * d_eye;
                    let core = if d_eye < 5.0 { (-d2 / 1.45).exp() * (tube_gain * 1.10) } else { 0.0 };
                    let mid = (0.44 / (1.0 + d2 * 0.095)) * halo_gain;
                    r += ICE_CYAN[0] * mid + 0.88 * core * 1.32;
                    g += ICE_CYAN[1] * mid + 1.00 * core * 1.44;
                    b += ICE_CYAN[2] * mid + 1.00 * core * 1.46;
                }

                // --- 4. Subtle Smoked-Glass Front Pane Diagonal Sheen ---
                let sheen = self.glass_sheen[idx] * sh_a;
                if sheen > 0.001 {
                    r += sheen * 0.92;
                    g += sheen * 0.95;
                    b += sheen * 1.02;
                }

                // Filmic shoulder tone-mapping (preserves deep rich smoked-obsidian blacks + glowing white-hot cores!)
                let tr = 1.0 - (-r * 1.30).exp();
                let tg = 1.0 - (-g * 1.30).exp();
                let tb = 1.0 - (-b * 1.30).exp();

                let o = idx * 4;
                self.rgba[o] = (tr.powf(0.88) * 255.0).clamp(0.0, 255.0) as u8;
                self.rgba[o + 1] = (tg.powf(0.88) * 255.0).clamp(0.0, 255.0) as u8;
                self.rgba[o + 2] = (tb.powf(0.88) * 255.0).clamp(0.0, 255.0) as u8;
                self.rgba[o + 3] = 255;
            }
        }
    }
}

/// Extract all SVG `<path ... d="...">` attribute strings cleanly (ignoring `id="..."`).
fn extract_svg_paths(svg: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = svg.as_bytes();
    let mut i = 0usize;
    while i + 4 < bytes.len() {
        if bytes[i].is_ascii_whitespace()
            && bytes[i + 1] == b'd'
            && bytes[i + 2] == b'='
            && bytes[i + 3] == b'"'
        {
            let start = i + 4;
            if let Some(rel_end) = svg[start..].find('"') {
                out.push(svg[start..start + rel_end].to_string());
                i = start + rel_end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Parse an SVG path `d` attribute (`m`/`M`, `l`/`L`, `c`/`C`, `z`/`Z`) into a dense smooth polyline.
fn parse_svg_path_d(d: &str) -> Vec<(f32, f32)> {
    parse_svg_path_d_with_anchors(d).0
}

/// Parse an SVG path `d` attribute into `(dense_polyline, svg_anchor_nodes)`.
fn parse_svg_path_d_with_anchors(d: &str) -> (Vec<(f32, f32)>, Vec<(f32, f32)>) {
    let mut tokens: Vec<String> = Vec::new();
    let chars: Vec<char> = d.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_ascii_alphabetic() {
            tokens.push(ch.to_string());
            i += 1;
        } else if ch == '-' || ch == '+' || ch == '.' || ch.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                if c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' {
                    i += 1;
                } else if (c == '-' || c == '+')
                    && i > start
                    && (chars[i - 1] == 'e' || chars[i - 1] == 'E')
                {
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(chars[start..i].iter().collect());
        } else {
            i += 1;
        }
    }

    let mut pts: Vec<(f32, f32)> = Vec::new();
    let mut anchors: Vec<(f32, f32)> = Vec::new();
    let mut idx = 0usize;
    let mut cmd = ' ';
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;

    let parse_f = |tok: &str| -> f32 { tok.parse::<f32>().unwrap_or(0.0) };

    while idx < tokens.len() {
        let first_ch = tokens[idx].chars().next().unwrap_or(' ');
        if first_ch.is_ascii_alphabetic() {
            cmd = first_ch;
            idx += 1;
        }
        match cmd {
            'm' | 'M' => {
                if idx + 1 >= tokens.len() {
                    break;
                }
                let x = parse_f(&tokens[idx]);
                let y = parse_f(&tokens[idx + 1]);
                idx += 2;
                if cmd == 'm' {
                    cx += x;
                    cy += y;
                    cmd = 'l';
                } else {
                    cx = x;
                    cy = y;
                    cmd = 'L';
                }
                sx = cx;
                sy = cy;
                pts.push((cx, cy));
                anchors.push((cx, cy));
            }
            'l' | 'L' => {
                if idx + 1 >= tokens.len() {
                    break;
                }
                let x = parse_f(&tokens[idx]);
                let y = parse_f(&tokens[idx + 1]);
                idx += 2;
                let (nx, ny) = if cmd == 'l' { (cx + x, cy + y) } else { (x, y) };
                let segs = 12usize;
                for k in 1..=segs {
                    let t = k as f32 / segs as f32;
                    pts.push((cx + (nx - cx) * t, cy + (ny - cy) * t));
                }
                cx = nx;
                cy = ny;
                anchors.push((cx, cy));
            }
            'c' | 'C' => {
                if idx + 5 >= tokens.len() {
                    break;
                }
                let mut x1 = parse_f(&tokens[idx]);
                let mut y1 = parse_f(&tokens[idx + 1]);
                let mut x2 = parse_f(&tokens[idx + 2]);
                let mut y2 = parse_f(&tokens[idx + 3]);
                let mut x3 = parse_f(&tokens[idx + 4]);
                let mut y3 = parse_f(&tokens[idx + 5]);
                idx += 6;
                if cmd == 'c' {
                    x1 += cx;
                    y1 += cy;
                    x2 += cx;
                    y2 += cy;
                    x3 += cx;
                    y3 += cy;
                }
                let segs = 28usize;
                for k in 1..=segs {
                    let t = k as f32 / segs as f32;
                    let mt = 1.0 - t;
                    let px = mt * mt * mt * cx
                        + 3.0 * mt * mt * t * x1
                        + 3.0 * mt * t * t * x2
                        + t * t * t * x3;
                    let py = mt * mt * mt * cy
                        + 3.0 * mt * mt * t * y1
                        + 3.0 * mt * t * t * y2
                        + t * t * t * y3;
                    pts.push((px, py));
                }
                cx = x3;
                cy = y3;
                anchors.push((cx, cy));
            }
            'z' | 'Z' => {
                let segs = 10usize;
                for k in 1..=segs {
                    let t = k as f32 / segs as f32;
                    pts.push((cx + (sx - cx) * t, cy + (sy - cy) * t));
                }
                cx = sx;
                cy = sy;
                cmd = ' ';
            }
            _ => {
                idx += 1;
            }
        }
    }
    (pts, anchors)
}

fn point_in_polygon(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersect = ((yi > py) != (yj > py))
            && (px < (xj - xi) * (py - yi) / ((yj - yi) + 1e-12) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn dist_to_polyline(px: f32, py: f32, poly: &[(f32, f32)]) -> f32 {
    let mut best_sq = f32::INFINITY;
    for win in poly.windows(2) {
        let (x0, y0) = win[0];
        let (x1, y1) = win[1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        let t = if len_sq > 1e-6 {
            (((px - x0) * dx + (py - y0) * dy) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = x0 + dx * t;
        let cy = y0 + dy * t;
        let d2 = (px - cx) * (px - cx) + (py - cy) * (py - cy);
        if d2 < best_sq {
            best_sq = d2;
        }
    }
    best_sq.sqrt()
}

fn filter_occluded_segments(
    poly: &[(f32, f32)],
    occluders: &[&[(f32, f32)]],
    gap_px: f32,
) -> Vec<((f32, f32), (f32, f32))> {
    let mut out = Vec::new();
    for win in poly.windows(2) {
        let (x0, y0) = win[0];
        let (x1, y1) = win[1];
        let seg_len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        let subs = (seg_len / 1.5).ceil().max(1.0) as usize;
        for s in 0..subs {
            let t0 = s as f32 / subs as f32;
            let t1 = (s + 1) as f32 / subs as f32;
            let ax = x0 + (x1 - x0) * t0;
            let ay = y0 + (y1 - y0) * t0;
            let bx = x0 + (x1 - x0) * t1;
            let by = y0 + (y1 - y0) * t1;
            let mx = 0.5 * (ax + bx);
            let my = 0.5 * (ay + by);
            let hidden = occluders.iter().any(|occ| {
                point_in_polygon(mx, my, occ) || dist_to_polyline(mx, my, occ) < gap_px
            });
            if !hidden {
                out.push(((ax, ay), (bx, by)));
            }
        }
    }
    out
}

fn build_exact_segments_sdf(
    w: usize,
    h: usize,
    segs: &[((f32, f32), (f32, f32))],
) -> Vec<f32> {
    const INF: f32 = 1e12;
    let mut narrow_sq = vec![INF; w * h];
    let mut mask = vec![false; w * h];

    let band = 6i32;
    for &((x0, y0), (x1, y1)) in segs {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;

        let steps = (len_sq.sqrt() * 2.5).ceil().max(1.0) as usize;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let gx = (x0 + dx * t).floor() as i32;
            let gy = (y0 + dy * t).floor() as i32;
            if gx >= 0 && gy >= 0 && gx < w as i32 && gy < h as i32 {
                mask[gy as usize * w + gx as usize] = true;
            }
        }

        let min_x = (x0.min(x1).floor() as i32 - band).max(0);
        let max_x = (x0.max(x1).ceil() as i32 + band).min(w as i32 - 1);
        let min_y = (y0.min(y1).floor() as i32 - band).max(0);
        let max_y = (y0.max(y1).ceil() as i32 + band).min(h as i32 - 1);

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            let row = py as usize * w;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let t = if len_sq > 1e-6 {
                    (((fx - x0) * dx + (fy - y0) * dy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cx = x0 + dx * t;
                let cy = y0 + dy * t;
                let d2 = (fx - cx) * (fx - cx) + (fy - cy) * (fy - cy);
                let idx = row + px as usize;
                if d2 < narrow_sq[idx] {
                    narrow_sq[idx] = d2;
                }
            }
        }
    }

    let mut f = vec![INF; w * h];
    for i in 0..w * h {
        if mask[i] {
            f[i] = 0.0;
        }
    }

    let max_dim = w.max(h);
    let mut v = vec![0usize; max_dim];
    let mut z = vec![0.0f32; max_dim + 1];
    let mut col_in = vec![0.0f32; h];
    let mut col_out = vec![0.0f32; h];
    let mut row_out = vec![0.0f32; w];

    for x in 0..w {
        for y in 0..h {
            col_in[y] = f[y * w + x];
        }
        edt_1d(&col_in, &mut col_out, &mut v, &mut z);
        for y in 0..h {
            f[y * w + x] = col_out[y];
        }
    }
    for y in 0..h {
        let row = &f[y * w..(y + 1) * w];
        edt_1d(row, &mut row_out, &mut v, &mut z);
        f[y * w..(y + 1) * w].copy_from_slice(&row_out);
    }

    let mut dist = vec![0.0f32; w * h];
    for i in 0..w * h {
        let d_narrow = narrow_sq[i].sqrt();
        let d_global = f[i].sqrt();
        dist[i] = if narrow_sq[i] < 25.0 {
            d_narrow
        } else {
            d_narrow.min(d_global)
        };
    }
    dist
}

fn edt_1d(f: &[f32], out: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 1..n {
        let fq = f[q];
        loop {
            let vk = v[k];
            let s = ((fq + (q * q) as f32) - (f[vk] + (vk * vk) as f32))
                / (2.0 * (q as f32 - vk as f32));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f32::NEG_INFINITY;
                    z[1] = f32::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }

    k = 0;
    for q in 0..n {
        let qf = q as f32;
        while z[k + 1] < qf {
            k += 1;
        }
        let dq = qf - v[k] as f32;
        out[q] = dq * dq + f[v[k]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_elephant_svg_and_renders_neon_frame_fast() {
        let mut r = NeonElephantRenderer::new();
        assert!(r.dist_body.iter().any(|&d| d < 0.5), "body SDF should hit contour");
        assert!(r.dist_ear.iter().any(|&d| d < 0.5), "ear SDF should hit contour");
        assert!(r.dist_tusk.iter().any(|&d| d < 0.5), "tusk SDF should hit contour");
        assert!(r.dist_eye.iter().any(|&d| d < 0.5), "eye SDF should hit contour");

        let ghosts = [0.75, 0.52, 0.31, 0.16];
        r.render(340.0, 0.62, 0.65, 0.72, 0.64, 1.25, 0.45, &ghosts, 0.60);
        let bright = r
            .rgba
            .chunks_exact(4)
            .filter(|px| px[0] > 235 || px[1] > 235 || px[2] > 235)
            .count();
        assert!(bright > 500, "expected bright neon tubes, got only {bright} pixels");
    }
}
