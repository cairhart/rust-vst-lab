use std::f32::consts::{PI, TAU};

use crate::engine::NUM_MODES;

/// Native 1:1 resolution of the recessed woven-linen frequency/standing-wave stage.
pub const STAGE_W: usize = 780;
pub const STAGE_H: usize = 248;

/// Full chassis woven-linen background dimensions (generated once at startup!).
pub const CHASSIS_W: usize = 840;
pub const CHASSIS_H: usize = 486;

const CURVE_SAMPLES: usize = 240;
const SRGB_LUT_LEN: usize = 4096;

/// Logarithmic frequency grid lines (`20 Hz .. 20 kHz`) inside the recessed linen panel.
pub const FREQ_GRID_HZ: [(f32, &str); 10] = [
    (20.0, "20 Hz"),
    (50.0, "50 Hz"),
    (100.0, "100 Hz"),
    (200.0, "200 Hz"),
    (500.0, "500 Hz"),
    (1_000.0, "1 kHz"),
    (2_000.0, "2 kHz"),
    (5_000.0, "5 kHz"),
    (10_000.0, "10 kHz"),
    (20_000.0, "20 kHz"),
];

#[derive(Clone, Copy)]
struct CurvePoint {
    x: f32,
    y: f32,
    tx: f32,
    ty: f32,
    nx: f32,
    ny: f32,
    arc_px: f32,
}

/// High-resolution (2x Retina supersampled) photorealistic 3D cream-and-brass rotary knob sprite.
pub const KNOB_TEX_SIZE: usize = 160;

/// Pre-renders a photorealistic matte-cream & brushed-brass rotary knob with soft directional
/// cast shadow, contact AO, chamfered 3D skirt, and radial-lathed brass center cap (RGBA, premul-free).
pub fn generate_wooly_knob_rgba() -> Vec<u8> {
    let mut lut = vec![0u8; SRGB_LUT_LEN];
    for (i, slot) in lut.iter_mut().enumerate() {
        let c = i as f32 / (SRGB_LUT_LEN - 1) as f32;
        let srgb = if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        *slot = (srgb * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    let size = KNOB_TEX_SIZE;
    let cx = size as f32 * 0.5;
    let cy = size as f32 * 0.5 - 4.0; // Leave generous space below for the soft directional cast shadow!

    let r_skirt = 56.0f32; // Outer base where knob meets the woven linen
    let r_bevel = 48.0f32; // Top chamfer transition
    let r_cap = 42.5f32; // Gently domed top matte-cream face
    let r_brass_groove = 15.2f32; // Recessed seam around brass center dimple
    let r_brass = 13.8f32; // Brushed machined-brass center insert

    let l_key = normalize3(-0.42, -0.72, 0.55);
    let l_fill = normalize3(0.35, 0.68, 0.64);
    let h_key = normalize3(l_key[0], l_key[1], l_key[2] + 1.0);

    let mut rgba = vec![0u8; size * size * 4];

    for py in 0..size {
        let fy = py as f32 + 0.5;
        for px in 0..size {
            let fx = px as f32 + 0.5;
            let dx = fx - cx;
            let dy = fy - cy;
            let r = (dx * dx + dy * dy).sqrt();

            // 1. Soft multi-layer warm cast shadow on the woven linen (offset down-right!)
            let sdx = dx - 7.5;
            let sdy = dy - 14.5;
            let sr_dist = (sdx * sdx + sdy * sdy).sqrt();
            let mut out_r = 0.0f32;
            let mut out_g = 0.0f32;
            let mut out_b = 0.0f32;
            let mut out_a = 0.0f32;

            // Broad soft ambient directional cast shadow
            let sh_outer = r_skirt + 20.0;
            if sr_dist < sh_outer {
                let t = ((sh_outer - sr_dist) / 26.0).clamp(0.0, 1.0);
                let soft = t * t * (3.0 - 2.0 * t);
                let sh_a = soft * 0.34;
                out_r = 0.14;
                out_g = 0.12;
                out_b = 0.095;
                out_a = sh_a;
            }
            // Tight contact ambient-occlusion shadow directly beneath the knob skirt
            let ao_outer = r_skirt + 7.0;
            let adx = dx - 1.5;
            let ady = dy - 3.5;
            let ar_dist = (adx * adx + ady * ady).sqrt();
            if ar_dist < ao_outer {
                let t = ((ao_outer - ar_dist) / 9.0).clamp(0.0, 1.0);
                let ao_a = t * t * 0.42;
                out_r = 0.11;
                out_g = 0.095;
                out_b = 0.075;
                out_a = (out_a + ao_a * (1.0 - out_a)).clamp(0.0, 1.0);
            }

            // 2. Sculpted 3D matte-cream rotary knob body + machined brass center insert
            if r < r_skirt + 1.2 {
                let aa = (r_skirt + 0.6 - r).clamp(0.0, 1.0);
                let inv_r = 1.0 / r.max(1e-4);
                let rx = dx * inv_r;
                let ry = dy * inv_r;

                // Subtle soft-touch matte ceramic/ABS micro-grain
                let grain = (smooth_wool_noise(fx * 0.55, fy * 0.55, 733) - 0.5) * 0.018;

                let col = if r <= r_brass + 0.6 {
                    // === Brushed Machined-Brass Center Cap (anisotropic conical lathe sheen!) ===
                    let rn = (r / r_brass).clamp(0.0, 1.0);
                    // Gentle concave-to-bevel machined brass profile
                    let slope = if rn > 0.78 {
                        (rn - 0.78) / 0.22 * 0.65
                    } else {
                        -rn * 0.18
                    };
                    let n = normalize3(rx * slope, ry * slope, (1.0 - slope * slope).max(0.25).sqrt());
                    let diff = (dot3(n, l_key) * 0.55 + 0.48).clamp(0.0, 1.0);
                    let ndoth = dot3(n, h_key).max(0.0);
                    let s2 = ndoth * ndoth;
                    let s4 = s2 * s2;
                    let spec = s4 * s4 * 0.58;

                    // Authentic radial/conical brushed-brass anisotropic sheen!
                    let ang = dy.atan2(dx);
                    let aniso = (ang * 2.0 + 1.15).cos().abs();
                    let brush_rings = 0.94 + 0.06 * (rn * 28.0).sin();
                    let sheen = (0.78 + 0.34 * aniso) * brush_rings;

                    // Subtle dark recessed bevel right at the outer seam of the brass button
                    let seam_ao = if rn > 0.86 {
                        1.0 - ((rn - 0.86) / 0.14) * 0.38
                    } else {
                        1.0
                    };
                    let brass = [
                        ((0.58 * diff * sheen + spec * 0.98) * seam_ao).clamp(0.0, 1.0),
                        ((0.43 * diff * sheen + spec * 0.86) * seam_ao).clamp(0.0, 1.0),
                        ((0.20 * diff * sheen + spec * 0.54) * seam_ao).clamp(0.0, 1.0),
                    ];
                    if r > r_brass - 0.6 {
                        let b_aa = (r_brass + 0.6 - r).clamp(0.0, 1.0);
                        let groove = [0.22, 0.19, 0.15];
                        [
                            groove[0] * (1.0 - b_aa) + brass[0] * b_aa,
                            groove[1] * (1.0 - b_aa) + brass[1] * b_aa,
                            groove[2] * (1.0 - b_aa) + brass[2] * b_aa,
                        ]
                    } else {
                        brass
                    }
                } else {
                    // === Matte Cream Ceramic/Bakelite Knob Body (skirt -> chamfer -> domed top!) ===
                    let (slope, surface_ao, is_top_lip) = if r < r_brass_groove {
                        // Recessed dark ring seating the brass insert
                        let t = (r - r_brass) / (r_brass_groove - r_brass).max(0.1);
                        (-0.45 * (1.0 - t), 0.70 + 0.30 * t, false)
                    } else if r < r_cap {
                        // Gently domed matte-cream top face
                        let t = (r - r_brass_groove) / (r_cap - r_brass_groove);
                        (t * 0.16, 1.0, false)
                    } else if r < r_bevel {
                        // Smooth chamfered rim catching a crisp top-left highlight & warm lower-right shadow
                        let t = (r - r_cap) / (r_bevel - r_cap);
                        let s = 0.16 + t * 0.58;
                        (s, 0.98 - t * 0.05, true)
                    } else {
                        // Tapered cylindrical knob skirt with subtle warm-linen reflection near the base
                        let t = (r - r_bevel) / (r_skirt - r_bevel);
                        let s = 0.74 + t * 0.20;
                        let base_ao = 0.93 - t * 0.24;
                        (s, base_ao, false)
                    };

                    let nz = (1.0 - slope * slope).max(0.18).sqrt();
                    let n = normalize3(rx * slope, ry * slope, nz);

                    let ndotl = dot3(n, l_key);
                    let wrap = ((ndotl + 0.52) / 1.52).clamp(0.0, 1.0);
                    let bounce = ((dot3(n, l_fill) + 0.55) / 1.55).clamp(0.0, 1.0);
                    let ndoth = dot3(n, h_key).max(0.0);
                    let spec = ndoth.powi(10) * if is_top_lip { 0.18 } else { 0.07 };

                    // Warm natural matte-ivory cream albedo matching the reference knobs (#EFECE4)
                    let light = (0.28 + wrap * 0.66 + bounce * 0.14) * surface_ao;
                    [
                        (0.86 * light + spec + grain).clamp(0.0, 1.0),
                        (0.82 * light + spec * 0.96 + grain).clamp(0.0, 1.0),
                        (0.74 * light + spec * 0.88 + grain).clamp(0.0, 1.0),
                    ]
                };

                // Composite opaque knob body cleanly over its own cast shadow
                if aa >= 0.999 {
                    out_r = col[0];
                    out_g = col[1];
                    out_b = col[2];
                    out_a = 1.0;
                } else {
                    let new_a = aa + out_a * (1.0 - aa);
                    if new_a > 1e-4 {
                        out_r = (col[0] * aa + out_r * out_a * (1.0 - aa)) / new_a;
                        out_g = (col[1] * aa + out_g * out_a * (1.0 - aa)) / new_a;
                        out_b = (col[2] * aa + out_b * out_a * (1.0 - aa)) / new_a;
                        out_a = new_a;
                    }
                }
            }

            let o = (py * size + px) * 4;
            rgba[o] = lut[(out_r.clamp(0.0, 1.0) * (SRGB_LUT_LEN - 1) as f32) as usize];
            rgba[o + 1] = lut[(out_g.clamp(0.0, 1.0) * (SRGB_LUT_LEN - 1) as f32) as usize];
            rgba[o + 2] = lut[(out_b.clamp(0.0, 1.0) * (SRGB_LUT_LEN - 1) as f32) as usize];
            rgba[o + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    rgba
}

/// Generates a warm tactile woven-linen chassis texture (`CHASSIS_W x CHASSIS_H` RGBA) once at startup.
pub fn generate_linen_chassis_rgba() -> Vec<u8> {
    let mut lut = vec![0u8; SRGB_LUT_LEN];
    for (i, slot) in lut.iter_mut().enumerate() {
        let c = i as f32 / (SRGB_LUT_LEN - 1) as f32;
        let srgb = if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        *slot = (srgb * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    let mut rgba = vec![0u8; CHASSIS_W * CHASSIS_H * 4];
    for py in 0..CHASSIS_H {
        let ny = (py as f32 / CHASSIS_H as f32) - 0.5;
        for px in 0..CHASSIS_W {
            let nx = (px as f32 / CHASSIS_W as f32) - 0.5;
            let vignette = 1.0 - (nx * nx * 0.22 + ny * ny * 0.20);
            let col = linen_cloth_sample(px, py, vignette, 1.0);
            let o = (py * CHASSIS_W + px) * 4;
            rgba[o] = lut[(col[0].clamp(0.0, 1.0) * (SRGB_LUT_LEN - 1) as f32) as usize];
            rgba[o + 1] = lut[(col[1].clamp(0.0, 1.0) * (SRGB_LUT_LEN - 1) as f32) as usize];
            rgba[o + 2] = lut[(col[2].clamp(0.0, 1.0) * (SRGB_LUT_LEN - 1) as f32) as usize];
            rgba[o + 3] = 255;
        }
    }
    rgba
}

/// Warm natural woven linen cloth procedural shading (warp/weft slub threads in linear RGB).
#[inline]
fn linen_cloth_sample(px: usize, py: usize, shade: f32, recessed_mul: f32) -> [f32; 3] {
    let fx = px as f32;
    let fy = py as f32;

    // Fine alternating warp & weft linen threads (~2-3 px pitch) + organic natural linen slub streaks
    let warp_idx = px / 2;
    let weft_idx = py / 2;
    let warp_slub = (fiber_hash(warp_idx as i32, (py / 28) as i32, 13) - 0.5) * 0.030;
    let weft_slub = (fiber_hash((px / 32) as i32, weft_idx as i32, 47) - 0.5) * 0.030;
    let cross = if ((px + py) & 1) == 0 { 0.011 } else { -0.011 };
    let micro = (smooth_wool_noise(fx * 0.14, fy * 0.14, 91) - 0.5) * 0.022;

    let weave = 1.0 + warp_slub + weft_slub + cross + micro;
    let mul = shade * recessed_mul * weave;

    // Warm oatmeal/ecru natural linen (#EAE4D8 in sRGB -> ~[0.82, 0.78, 0.70] linear)
    [0.785 * mul, 0.745 * mul, 0.665 * mul]
}

/// Converts frequency (`20..20000 Hz`) to horizontal normalized `u` (`0.04..0.96`) on the log grid.
#[inline]
pub fn hz_to_grid_u(hz: f32) -> f32 {
    let t = (hz.clamp(20.0, 20_000.0) / 20.0).log10() / 3.0; // log10(1000) = 3.0
    0.045 + t * 0.91
}

/// Real-time 2-ply twisted wool (warm ivory cream + heather gray) standing-wave & filter renderer
/// over a recessed woven-linen frequency grid with realistic cast shadows and machined brass pins.
pub struct WoolRenderer {
    pub rgba: Vec<u8>,
    curve: Vec<CurvePoint>,
    /// Precomputed recessed woven-linen backdrop + inner inset shadow + dashed log frequency grid!
    backdrop: Vec<[f32; 3]>,
    srgb_lut: Vec<u8>,
}

impl Default for WoolRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl WoolRenderer {
    pub fn new() -> Self {
        let mut srgb_lut = vec![0u8; SRGB_LUT_LEN];
        for (i, slot) in srgb_lut.iter_mut().enumerate() {
            let c = i as f32 / (SRGB_LUT_LEN - 1) as f32;
            let srgb = if c <= 0.0031308 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            *slot = (srgb * 255.0).round().clamp(0.0, 255.0) as u8;
        }

        let mut backdrop = vec![[0.0f32; 3]; STAGE_W * STAGE_H];
        let grid_top = 18.0f32;
        let grid_bot = STAGE_H as f32 - 30.0;
        let grid_left = STAGE_W as f32 * 0.045;
        let grid_right = STAGE_W as f32 * 0.955;

        // Full nonlinear logarithmic frequency grid across 20 Hz .. 20 kHz:
        // Solid decade anchors (100 Hz, 1 kHz, 10 kHz) + crisp dashed lines for EVERY 2..9 log step
        // so the iconic nonlinear decade crowding (60-70-80-90->100, 600..900->1k, 6k..9k->10k) reads cleanly!
        let mut solid_xs = Vec::with_capacity(4);
        let mut dashed_xs = Vec::with_capacity(28);
        for &hz in &[
            20.0f32, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0, 200.0, 300.0, 400.0, 500.0,
            600.0, 700.0, 800.0, 900.0, 1_000.0, 2_000.0, 3_000.0, 4_000.0, 5_000.0, 6_000.0,
            7_000.0, 8_000.0, 9_000.0, 10_000.0, 20_000.0,
        ] {
            let x = hz_to_grid_u(hz) * STAGE_W as f32;
            if (hz - 100.0).abs() < 0.5
                || (hz - 1_000.0).abs() < 0.5
                || (hz - 10_000.0).abs() < 0.5
            {
                solid_xs.push(x);
            } else {
                dashed_xs.push(x);
            }
        }

        // 5 horizontal reference lines (centerline solid, 2 upper & 2 lower crisp dashed)
        let mut h_ys = [0.0f32; 5];
        for i in 0..5 {
            h_ys[i] = grid_top + (grid_bot - grid_top) * (i as f32 / 4.0);
        }

        for py in 0..STAGE_H {
            let fy = py as f32 + 0.5;
            for px in 0..STAGE_W {
                let fx = px as f32 + 0.5;

                // Subtle recessed linen inner shadow along top & left edges, gentle catch light bottom/right
                let d_top = fy;
                let d_left = fx;
                let d_bot = STAGE_H as f32 - fy;
                let d_right = STAGE_W as f32 - fx;

                let mut inset_shade = 1.0f32;
                if d_top < 18.0 {
                    let t = 1.0 - d_top / 18.0;
                    inset_shade -= t * t * 0.22;
                }
                if d_left < 15.0 {
                    let t = 1.0 - d_left / 15.0;
                    inset_shade -= t * t * 0.16;
                }
                if d_bot < 7.0 {
                    let t = 1.0 - d_bot / 7.0;
                    inset_shade += t * t * 0.055;
                }
                if d_right < 7.0 {
                    let t = 1.0 - d_right / 7.0;
                    inset_shade += t * t * 0.045;
                }

                // Slightly deeper warm tone inside the recessed linen tray
                let mut col = linen_cloth_sample(px, py, inset_shade, 0.935);

                // Crisp architectural nonlinear log-frequency grid inside [grid_left..grid_right, grid_top..grid_bot]
                if fx >= grid_left - 1.0
                    && fx <= grid_right + 1.0
                    && fy >= grid_top - 1.0
                    && fy <= grid_bot + 1.0
                {
                    let mut grid_alpha = 0.0f32;
                    let dash_v = (py % 9) < 5;
                    let dash_h = (px % 9) < 5;

                    for &gx in &solid_xs {
                        let d = (fx - gx).abs();
                        if d < 0.95 {
                            grid_alpha = grid_alpha.max((1.0 - d / 0.95) * 0.44);
                        }
                    }
                    if dash_v {
                        for &gx in &dashed_xs {
                            let d = (fx - gx).abs();
                            if d < 0.90 {
                                grid_alpha = grid_alpha.max((1.0 - d / 0.90) * 0.30);
                            }
                        }
                    }
                    for (idx, &gy) in h_ys.iter().enumerate() {
                        let d = (fy - gy).abs();
                        if d < 0.95 {
                            let is_center = idx == 2;
                            if is_center || dash_h {
                                let a = (1.0 - d / 0.95) * if is_center { 0.40 } else { 0.28 };
                                grid_alpha = grid_alpha.max(a);
                            }
                        }
                    }

                    if grid_alpha > 0.0 {
                        // Clean warm graphite drafting ink on the linen weave
                        let ink = [0.22, 0.20, 0.17];
                        col[0] = col[0] * (1.0 - grid_alpha) + ink[0] * grid_alpha;
                        col[1] = col[1] * (1.0 - grid_alpha) + ink[1] * grid_alpha;
                        col[2] = col[2] * (1.0 - grid_alpha) + ink[2] * grid_alpha;
                    }
                }

                backdrop[py * STAGE_W + px] = col;
            }
        }

        Self {
            rgba: vec![0u8; STAGE_W * STAGE_H * 4],
            curve: vec![
                CurvePoint {
                    x: 0.0,
                    y: 0.0,
                    tx: 1.0,
                    ty: 0.0,
                    nx: 0.0,
                    ny: 1.0,
                    arc_px: 0.0,
                };
                CURVE_SAMPLES + 1
            ],
            backdrop,
            srgb_lut,
        }
    }

    #[inline]
    fn to_srgb(&self, linear: f32) -> u8 {
        let idx = (linear.clamp(0.0, 1.0) * (SRGB_LUT_LEN - 1) as f32) as usize;
        self.srgb_lut[idx]
    }

    /// Returns `(u_left, v_left, u_right, v_right)` in normalized `[0..1]` stage coordinates.
    /// Lengthening the string (`length`: 0..1) stretches the brass pins outward across the frequency grid!
    pub fn string_endpoints_norm(length: f32) -> (f32, f32, f32, f32) {
        let len = length.clamp(0.0, 1.0);
        let span = 0.28 + len * 0.61; // 28% short taut cord -> 89% full grid span
        let left = 0.5 - span * 0.5;
        let right = 0.5 + span * 0.5;
        // Graceful filter slope matching the reference: lower-left peg rising to upper-right peg
        let v_left = 0.72 + len * 0.04;
        let v_right = 0.24 - len * 0.02;
        (left, v_left, right, v_right)
    }

    /// Renders one 60fps frame of the two-tone cream & heather-gray 2-ply wool yarn over the linen grid.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        high_pass_hz: f32,
        thickness: f32,
        length: f32,
        phase: f32,
        mode_amps: &[f32; NUM_MODES],
        live_energy: f32,
        pluck_boost: f32,
        pluck_u: f32,
    ) {
        let thick = thickness.clamp(0.0, 1.0);
        let len = length.clamp(0.0, 1.0);

        let (u_left, v_left, u_right, v_right) = Self::string_endpoints_norm(len);
        let x_left = u_left * STAGE_W as f32;
        let y_left = v_left * STAGE_H as f32;
        let x_right = u_right * STAGE_W as f32;
        let y_right = v_right * STAGE_H as f32;
        let span_px = (x_right - x_left).max(1.0);

        // High-Pass cutoff shifts the S-curve knee smoothly across the frequency grid!
        let hp_grid_u = hz_to_grid_u(high_pass_hz);
        let knee_u = ((hp_grid_u - u_left) / (u_right - u_left).max(0.05)).clamp(0.16, 0.84);

        // 1. Evaluate the combined S-curve + real-time physical standing-wave displacement!
        let mix_scale = 0.28 + len * 0.72;
        let live_amp = (live_energy * 1.15 + pluck_boost * 0.85).min(1.35);
        let idle_breath = 0.045 + 0.025 * len;
        let max_wave_disp = STAGE_H as f32 * (0.19 + len * 0.06);

        let mut eff_modes = [0.0f32; NUM_MODES];
        for m in 0..NUM_MODES {
            let harmonic_n = (m + 1) as f32;
            let pluck_w = (harmonic_n * PI * pluck_u).sin().abs() / harmonic_n.powf(0.85);
            let base_w = match m {
                0 => 0.35,
                1 => 0.65 * len,
                2 => 0.42 * len,
                _ => 0.20 * len / harmonic_n,
            };
            let audio_m = mode_amps[m] * (1.15 / harmonic_n.powf(0.45));
            eff_modes[m] = (audio_m * mix_scale
                + pluck_boost * pluck_w * 0.60
                + idle_breath * base_w)
                .min(1.0);
        }

        let mut min_y_curve = y_left.min(y_right);
        let mut max_y_curve = y_left.max(y_right);
        let mut cum_arc = 0.0f32;

        // Smooth sigmoid S-curve normalized so it hits exact 0.0 at u=0 and 1.0 at u=1
        let k_slope = 6.2;
        let sig = |u: f32| -> f32 { 1.0 / (1.0 + (-k_slope * (u - knee_u)).exp()) };
        let sig0 = sig(0.0);
        let sig1 = sig(1.0);
        let inv_sig_span = 1.0 / (sig1 - sig0).max(1e-4);

        for s in 0..=CURVE_SAMPLES {
            let u = s as f32 / CURVE_SAMPLES as f32;
            let x = x_left + u * span_px;

            // Smooth S-curve filter contour connecting the lower-left and upper-right brass pins
            let s_norm = ((sig(u) - sig0) * inv_sig_span).clamp(0.0, 1.0);
            let y_base = y_left + (y_right - y_left) * s_norm;

            // Standing wave vibrates right along the 2-ply wool rope, pinned to 0 at both brass pegs!
            let mut y_wave = 0.0f32;
            for m in 0..NUM_MODES {
                let n_mode = (m + 1) as f32;
                let spatial = (n_mode * PI * u).sin();
                let omega = 1.0 + m as f32 * 0.72;
                let temporal = (phase * omega + m as f32 * 0.85).cos();
                y_wave += eff_modes[m] * spatial * temporal;
            }

            let pin_taper = (u * PI).sin().max(0.0).powf(0.32);
            let y = (y_base + y_wave * max_wave_disp * 0.62 * pin_taper)
                .clamp(22.0, STAGE_H as f32 - 32.0);

            if s > 0 {
                let prev = self.curve[s - 1];
                cum_arc += ((x - prev.x).powi(2) + (y - prev.y).powi(2)).sqrt();
            }

            min_y_curve = min_y_curve.min(y);
            max_y_curve = max_y_curve.max(y);

            self.curve[s] = CurvePoint {
                x,
                y,
                tx: 1.0,
                ty: 0.0,
                nx: 0.0,
                ny: 1.0,
                arc_px: cum_arc,
            };
        }

        for s in 0..=CURVE_SAMPLES {
            let p0 = self.curve[s.saturating_sub(1)];
            let p1 = self.curve[(s + 1).min(CURVE_SAMPLES)];
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let inv_l = 1.0 / (dx * dx + dy * dy).sqrt().max(1e-4);
            let tx = dx * inv_l;
            let ty = dy * inv_l;
            self.curve[s].tx = tx;
            self.curve[s].ty = ty;
            self.curve[s].nx = -ty;
            self.curve[s].ny = tx;
        }

        // 2. Sculpted 2-ply wool yarn geometry (only 2-ply, smoothly thinner <-> thicker!)
        let ply_r_base = 2.6 + thick * 11.4; // Fine 2-ply twine -> plush chunky 2-ply wool rope!
        let helix_amp_v = ply_r_base * 0.62;
        let helix_amp_z = ply_r_base * 0.70;
        let fuzz_edge = 1.5 + thick * 2.6;
        let max_half_extent = helix_amp_v + ply_r_base + fuzz_edge + 3.0;
        // Relaxed chunky hand-spun 2-ply twist pitch matching the reference wool yarn
        let twist_pitch_px = (ply_r_base * 5.2).max(20.0);
        let twist_omega_px = TAU / twist_pitch_px;

        // Soft studio daylight key from upper-left + gentle linen bounce fill from below!
        let l_key = normalize3(-0.34, -0.74, 0.58);
        let l_fill = normalize3(0.30, 0.65, 0.70);

        // Two-tone natural 2-ply wool matching the reference:
        // Ply 0: Warm Creamy Ivory Merino | Ply 1: Soft Warm Heather Stone Gray
        const PLY_ALBEDO: [[f32; 3]; 2] = [
            [0.84, 0.78, 0.67], // Natural ivory cream wool
            [0.34, 0.33, 0.31], // Warm heather stone-gray wool
        ];

        // Fill precomputed recessed linen + frequency grid backdrop
        for py in 0..STAGE_H {
            let row_off = py * STAGE_W;
            for px in 0..STAGE_W {
                let bg = self.backdrop[row_off + px];
                let o = (row_off + px) * 4;
                self.rgba[o] = self.to_srgb(bg[0]);
                self.rgba[o + 1] = self.to_srgb(bg[1]);
                self.rgba[o + 2] = self.to_srgb(bg[2]);
                self.rgba[o + 3] = 255;
            }
        }

        let pin_r = (9.5 + thick * 3.5).clamp(9.5, 13.5);
        let shadow_dx = 3.5 + thick * 4.0;
        let shadow_dy = 8.0 + thick * 8.5 + live_amp * 2.0;
        let x_min_bb = ((x_left - pin_r - 14.0).floor() as i32).max(0) as usize;
        let x_max_bb = ((x_right + pin_r + 18.0).ceil() as i32).min(STAGE_W as i32 - 1) as usize;
        let y_min_bb = ((min_y_curve.min(y_right - pin_r) - max_half_extent - 14.0).floor() as i32)
            .max(0) as usize;
        let y_max_bb = ((max_y_curve.max(y_left + pin_r) + max_half_extent + shadow_dy + 16.0).ceil()
            as i32)
            .min(STAGE_H as i32 - 1) as usize;

        let inv_span = 1.0 / span_px;

        // 3. Per-pixel 2-ply wool yarn + realistic soft cast shadow onto the woven linen!
        for py in y_min_bb..=y_max_bb {
            let fy = py as f32 + 0.5;
            let row_off = py * STAGE_W;

            for px in x_min_bb..=x_max_bb {
                let fx = px as f32 + 0.5;
                let mut col = self.backdrop[row_off + px];
                let mut touched = false;

                // A. Soft realistic cast shadow onto the linen fabric (offset down-right from overhead key light!)
                let u_sh = ((fx - shadow_dx) - x_left) * inv_span;
                if (0.0..=1.0).contains(&u_sh) {
                    let idx_f = u_sh * CURVE_SAMPLES as f32;
                    let i0 = (idx_f.floor() as usize).min(CURVE_SAMPLES - 1);
                    let f = idx_f - i0 as f32;
                    let c0 = self.curve[i0];
                    let c1 = self.curve[i0 + 1];
                    let sx = c0.x + (c1.x - c0.x) * f;
                    let sy = c0.y + (c1.y - c0.y) * f;
                    let snx = c0.nx + (c1.nx - c0.nx) * f;
                    let sny = c0.ny + (c1.ny - c0.ny) * f;

                    let v_sh = ((fx - shadow_dx - sx) * snx + (fy - shadow_dy - sy) * sny).abs();
                    let sh_width = helix_amp_v + ply_r_base + 8.0 + thick * 6.0 + live_amp * 2.5;
                    if v_sh < sh_width {
                        let end_fade = ((u_sh * PI).sin().max(0.0) * 4.5).min(1.0);
                        let norm_d = v_sh / sh_width;
                        let sh = (1.0 - norm_d * norm_d).powi(2) * (0.35 + thick * 0.16) * end_fade;
                        // Warm brownish shadow tint on natural linen (not muddy gray!)
                        col[0] *= 1.0 - sh * 0.92;
                        col[1] *= 1.0 - sh * 0.98;
                        col[2] *= 1.0 - sh * 1.08;
                        touched = true;
                    }
                }

                // B. Two-Tone 2-Ply Twisted Wool Yarn
                let u_raw = (fx - x_left) * inv_span;
                if (-0.03..=1.03).contains(&u_raw) {
                    let u_clamped = u_raw.clamp(0.0, 1.0);
                    let idx_f = u_clamped * CURVE_SAMPLES as f32;
                    let i0 = (idx_f.floor() as usize).min(CURVE_SAMPLES - 1);
                    let f = idx_f - i0 as f32;
                    let c0 = self.curve[i0];
                    let c1 = self.curve[i0 + 1];

                    let cx_p = c0.x + (c1.x - c0.x) * f;
                    let cy_p = c0.y + (c1.y - c0.y) * f;
                    let nx = c0.nx + (c1.nx - c0.nx) * f;
                    let ny = c0.ny + (c1.ny - c0.ny) * f;
                    let tx = c0.tx + (c1.tx - c0.tx) * f;
                    let ty = c0.ty + (c1.ty - c0.ty) * f;
                    let arc_base = c0.arc_px + (c1.arc_px - c0.arc_px) * f;

                    let dx_c = fx - cx_p;
                    let dy_c = fy - cy_p;
                    let v = dx_c * nx + dy_c * ny;
                    let along_corr = dx_c * tx + dy_c * ty;

                    if v.abs() <= max_half_extent {
                        let u_local = (u_clamped + along_corr * inv_span).clamp(0.0, 1.0);
                        let end_sin = (u_local * PI).sin().max(0.0);
                        let end_cinch = (end_sin * 6.5).min(1.0);
                        let end_smooth = end_cinch * end_cinch * (3.0 - 2.0 * end_cinch);

                        // Also clip smoothly just past the brass pin centers so yarn wraps neatly around pegs!
                        let in_span = if u_raw < 0.0 {
                            (1.0 + u_raw / 0.025).clamp(0.0, 1.0)
                        } else if u_raw > 1.0 {
                            (1.0 - (u_raw - 1.0) / 0.025).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };

                        if in_span > 0.0 {
                            let s_px = (arc_base + along_corr).max(0.0);
                            let theta = s_px * twist_omega_px;

                            let ply_r = ply_r_base * (0.56 + 0.44 * end_smooth);
                            let amp_v = helix_amp_v * (0.35 + 0.65 * end_smooth);
                            let amp_z = helix_amp_z * (0.35 + 0.65 * end_smooth);

                            let sin_t = theta.sin();
                            let cos_t = theta.cos();
                            let vc = [amp_v * sin_t, -amp_v * sin_t];
                            let zc = [amp_z * cos_t, -amp_z * cos_t];
                            let slope_scale = amp_v * twist_omega_px;
                            let dv_ds = [slope_scale * cos_t, -slope_scale * cos_t];

                            // Organic soft brushed-wool contour variation along both plies
                            let mut r_effs = [ply_r; 2];
                            let mut d_outer = 1e9f32;
                            for k in 0..2 {
                                let dv = v - vc[k];
                                let wobble = (smooth_wool_noise(
                                    s_px * 0.38 + k as f32 * 9.0,
                                    dv * 0.34,
                                    307 + k as u32 * 41,
                                ) - 0.5)
                                    * (0.85 + thick * 1.45)
                                    * end_smooth;
                                let fine_tuft = (smooth_wool_noise(
                                    s_px * 1.15 - k as f32 * 5.0,
                                    dv * 0.95,
                                    613 + k as u32 * 29,
                                ) - 0.5)
                                    * (0.45 + thick * 0.90)
                                    * end_smooth;
                                let r_e = (ply_r + wobble + fine_tuft).max(0.6);
                                r_effs[k] = r_e;
                                d_outer = d_outer.min(dv.abs() - r_e);
                            }

                            // Subtle soft wool fiber halo on the light linen (delicate warm-gray fuzz wisps, NOT neon glow!)
                            if d_outer > -0.4 && d_outer < fuzz_edge {
                                let t_h = (1.0 - d_outer.max(0.0) / fuzz_edge).clamp(0.0, 1.0);
                                let wisp = smooth_wool_noise(s_px * 0.95, v * 0.95, 919);
                                if wisp > 0.36 {
                                    let a = t_h * t_h * ((wisp - 0.36) / 0.64) * (0.28 + thick * 0.24) * in_span;
                                    // Soft pale warm-wool wisp tint against linen
                                    let fuzz_col = [0.64, 0.60, 0.54];
                                    col[0] = col[0] * (1.0 - a) + fuzz_col[0] * a;
                                    col[1] = col[1] * (1.0 - a) + fuzz_col[1] * a;
                                    col[2] = col[2] * (1.0 - a) + fuzz_col[2] * a;
                                    touched = true;
                                }
                            }

                            // True per-pixel 3D Z-buffer across the two-tone cream & gray plies
                            let mut best_k: Option<usize> = None;
                            let mut best_z = -1e9f32;
                            let mut other_z = -1e9f32;
                            let mut best_aa = 0.0f32;
                            let edge_soft = 0.70 + thick * 0.75;

                            for k in 0..2 {
                                let dv = v - vc[k];
                                let r_eff = r_effs[k];
                                if dv.abs() < r_eff + edge_soft {
                                    let ratio = (dv / r_eff).clamp(-0.998, 0.998);
                                    let nz = (1.0 - ratio * ratio).max(0.0).sqrt();
                                    let z_surf = zc[k] + nz * r_eff;
                                    if z_surf > best_z {
                                        other_z = best_z;
                                        best_z = z_surf;
                                        best_k = Some(k);
                                        best_aa = ((r_eff + edge_soft - dv.abs()) / (edge_soft * 1.55))
                                            .clamp(0.0, 1.0)
                                            * in_span;
                                    } else if z_surf > other_z {
                                        other_z = z_surf;
                                    }
                                }
                            }

                            if let Some(k) = best_k {
                                touched = true;
                                let other = 1 - k;
                                let dv = v - vc[k];
                                let ratio = (dv / r_effs[k]).clamp(-0.996, 0.996);
                                let nz_cyl = (1.0 - ratio * ratio).max(0.0).sqrt();
                                let angle_cyl = ratio.asin();

                                // Deep tactile ambient occlusion right inside the 2-ply twist groove!
                                let dist_other = (v - vc[other]).abs() / (ply_r * 1.32).max(1.0);
                                let prox = (-dist_other * dist_other * 1.95).exp();
                                let dz = zc[other] - zc[k];
                                let under_factor = ((dz + ply_r * 0.38) / (amp_z.max(0.5) * 1.75)).clamp(0.0, 1.0);
                                let mut crevice_ao = 1.0 - prox * (0.34 + 0.50 * under_factor);
                                if other_z > -1e8 {
                                    let gap = ((best_z - other_z) / (ply_r * 0.58).max(0.5)).clamp(0.0, 1.0);
                                    crevice_ao *= 0.55 + 0.45 * gap;
                                }

                                // Combed spun-wool fiber strands wrapping along the ply twist!
                                let strand_u = s_px * (0.28 / (0.6 + thick * 0.45)) + angle_cyl * 1.75;
                                let strand_v = angle_cyl * (4.6 + thick * 3.4) - s_px * 0.07;

                                let n_coarse = smooth_wool_noise(strand_u * 1.15, strand_v * 1.65, 101 + k as u32 * 59);
                                let n_fine = smooth_wool_noise(strand_u * 3.1 + 4.3, strand_v * 4.8 - 2.1, 211 + k as u32 * 73);
                                let ridge_phase = s_px * (0.38 / (0.6 + thick * 0.45)) + angle_cyl * 3.6 + k as f32 * 1.7;
                                let ridge_sin = ridge_phase.sin();
                                let ridge_cos = ridge_phase.cos();

                                let bump_along = ridge_cos * 0.17 + (n_fine - 0.5) * 0.28;
                                let bump_across = ridge_sin * 0.09 + (n_coarse - 0.5) * 0.22;

                                let n = normalize3(
                                    nx * (ratio + bump_across) - tx * (dv_ds[k] * 0.18 - bump_along),
                                    ny * (ratio + bump_across) - ty * (dv_ds[k] * 0.18 - bump_along),
                                    nz_cyl,
                                );

                                let fiber_ao = (0.76 + 0.24 * (0.5 + 0.5 * ridge_sin))
                                    * (0.82 + 0.28 * n_coarse)
                                    * (0.88 + 0.20 * n_fine);

                                let lit = shade_daylight_wool_fresnel(
                                    n,
                                    PLY_ALBEDO[k],
                                    crevice_ao * fiber_ao,
                                    l_key,
                                    l_fill,
                                    thick,
                                    n_fine,
                                );

                                col[0] = col[0] * (1.0 - best_aa) + lit[0] * best_aa;
                                col[1] = col[1] * (1.0 - best_aa) + lit[1] * best_aa;
                                col[2] = col[2] * (1.0 - best_aa) + lit[2] * best_aa;
                            }
                        }
                    }
                }

                // C. Machined Brushed-Brass Pegs pinning both ends of the 2-ply wool rope!
                for &(pin_x, pin_y) in &[(x_left, y_left), (x_right, y_right)] {
                    let dx_p = fx - pin_x;
                    let dy_p = fy - pin_y;
                    let d2_p = dx_p * dx_p + dy_p * dy_p;
                    let sh_lim = pin_r * 1.9;
                    if d2_p < sh_lim * sh_lim {
                        touched = true;
                        // Realistic cast shadow of the brass peg onto the linen
                        let d_sh = ((dx_p - 3.0).powi(2) + (dy_p - 5.5).powi(2)).sqrt();
                        if d_sh < pin_r * 1.55 {
                            let s = 1.0 - d_sh / (pin_r * 1.55);
                            let sh = s * s * 0.42;
                            col[0] *= 1.0 - sh * 0.92;
                            col[1] *= 1.0 - sh * 0.98;
                            col[2] *= 1.0 - sh * 1.08;
                        }
                        let d_p = d2_p.sqrt();
                        if d_p < pin_r + 1.0 {
                            let aa = (pin_r + 0.5 - d_p).clamp(0.0, 1.0);
                            let nx_p = (dx_p / pin_r).clamp(-1.0, 1.0);
                            let ny_p = (dy_p / pin_r).clamp(-1.0, 1.0);
                            let r_norm = (nx_p * nx_p + ny_p * ny_p).sqrt();
                            let nz_p = (1.0 - (nx_p * nx_p + ny_p * ny_p).min(0.99)).sqrt();
                            // Flat machined cap top with chamfered brass bevel ring!
                            let bevel = if r_norm > 0.72 { 1.0 } else { 0.25 };
                            let np = normalize3(nx_p * bevel, ny_p * bevel, nz_p.max(0.25));
                            let diff = (dot3(np, l_key) * 0.52 + 0.52).clamp(0.0, 1.0);
                            let h_vec = normalize3(l_key[0], l_key[1], l_key[2] + 1.0);
                            let ndoth = dot3(np, h_vec).max(0.0);
                            let s2 = ndoth * ndoth;
                            let s4 = s2 * s2;
                            let s8 = s4 * s4;
                            let spec = s8 * s4 * 0.62;
                            // Subtle concentric brushed-brass lathe ring
                            let lathe = 0.95 + 0.05 * (r_norm * 24.0).sin();
                            let rim_ring = if (r_norm - 0.80).abs() < 0.08 { 0.86 } else { 1.0 };
                            let brass = [
                                ((0.64 * diff + spec * 0.96) * lathe * rim_ring).min(1.0),
                                ((0.47 * diff + spec * 0.85) * lathe * rim_ring).min(1.0),
                                ((0.22 * diff + spec * 0.56) * lathe * rim_ring).min(1.0),
                            ];
                            col[0] = col[0] * (1.0 - aa) + brass[0] * aa;
                            col[1] = col[1] * (1.0 - aa) + brass[1] * aa;
                            col[2] = col[2] * (1.0 - aa) + brass[2] * aa;
                        }
                    }
                }

                if touched {
                    let o = (row_off + px) * 4;
                    self.rgba[o] = self.to_srgb(col[0]);
                    self.rgba[o + 1] = self.to_srgb(col[1]);
                    self.rgba[o + 2] = self.to_srgb(col[2]);
                    self.rgba[o + 3] = 255;
                }
            }
        }
    }
}

/// Studio-daylight wool cloth BRDF calibrated for the warm woven-linen palette:
/// - Soft wrapped diffuse (tactile matte wool, deep sculptural 2-ply twist shadows)
/// - Grazing-angle **Fresnel wool sheen** brightening curved outer edges of both cream & gray plies
/// - Warm linen-bounce underside fill so shadows feel natural and sunlit, never harsh black
#[inline]
fn shade_daylight_wool_fresnel(
    n: [f32; 3],
    albedo: [f32; 3],
    ao: f32,
    l_key: [f32; 3],
    l_fill: [f32; 3],
    thick: f32,
    micro_fiber: f32,
) -> [f32; 3] {
    let ndotl = dot3(n, l_key);
    let wrap_diff = ((ndotl + 0.48) / 1.48).clamp(0.0, 1.0);
    let fill_bounce = ((dot3(n, l_fill) + 0.55) / 1.55).clamp(0.0, 1.0);

    // Grazing-angle Fresnel velvet sheen (subtle creamy highlight hugging the edge of each ply!)
    let ndotv = n[2].clamp(0.0, 1.0);
    let inv_v = 1.0 - ndotv;
    let fresnel = inv_v * inv_v * (0.55 + 0.45 * inv_v.sqrt());
    let sin2 = (1.0 - ndotv * ndotv).max(0.0);
    let velvet_sheen = sin2 * sin2.sqrt() * (0.20 + 0.16 * thick) * (0.80 + 0.40 * micro_fiber);

    let ambient = 0.22;
    let light = (ambient + wrap_diff * 0.78 + fill_bounce * 0.16) * ao;

    // Gentle sunlit lanolin wool Fresnel sheen (proportional to AO so crevices stay rich & deep)
    let sheen_scale = (0.30 + 0.70 * ao) * (velvet_sheen + fresnel * 0.28);
    let sheen_r = sheen_scale * 0.94;
    let sheen_g = sheen_scale * 0.90;
    let sheen_b = sheen_scale * 0.82;

    [
        (albedo[0] * light + sheen_r).clamp(0.0, 1.0),
        (albedo[1] * light + sheen_g).clamp(0.0, 1.0),
        (albedo[2] * light + sheen_b).clamp(0.0, 1.0),
    ]
}

#[inline]
fn smooth_wool_noise(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);

    let a = fiber_hash(ix, iy, seed);
    let b = fiber_hash(ix + 1, iy, seed);
    let c = fiber_hash(ix, iy + 1, seed);
    let d = fiber_hash(ix + 1, iy + 1, seed);

    let top = a + (b - a) * ux;
    let bot = c + (d - c) * ux;
    top + (bot - top) * uy
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn normalize3(x: f32, y: f32, z: f32) -> [f32; 3] {
    let inv = 1.0 / (x * x + y * y + z * z).sqrt().max(1e-5);
    [x * inv, y * inv, z * inv]
}

#[inline]
fn fiber_hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x27D4_EB2D)
        ^ (y as u32).wrapping_mul(0x1656_67B1)
        ^ seed.wrapping_mul(0x9E37_79B9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    (h & 0x00FF_FFFF) as f32 / 16_777_216.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn renders_wooly_linen_and_two_ply_yarn_fast() {
        let mut r = WoolRenderer::new();
        let modes = [0.65, 0.85, 0.45, 0.25, 0.15, 0.08];
        let t0 = Instant::now();
        r.render(280.0, 0.72, 0.85, 1.15, &modes, 0.72, 0.35, 0.4);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!("Wooly 2-ply linen stage ({STAGE_W}x{STAGE_H}): {elapsed_ms:.2} ms");
        assert_eq!(r.rgba.len(), STAGE_W * STAGE_H * 4);
        // Verify bright linen + cream wool + darker shadow/gray contrast
        let mut min_lum = 255u8;
        let mut max_lum = 0u8;
        for px in r.rgba.chunks_exact(4) {
            min_lum = min_lum.min(px[0].min(px[1]).min(px[2]));
            max_lum = max_lum.max(px[0].max(px[1]).max(px[2]));
        }
        assert!(max_lum > 200 && min_lum < 140, "expected rich wool contrast: min={min_lum}, max={max_lum}");
    }
}
