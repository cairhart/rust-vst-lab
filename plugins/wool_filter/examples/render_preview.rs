use std::f32::consts::PI;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::Instant;

use wool_filter::fonts::{TextAlign, WoolTypeface, WoolWeight};
use wool_filter::wool_render::{
    generate_linen_chassis_rgba, generate_wooly_knob_rgba, hz_to_grid_u, WoolRenderer, CHASSIS_H,
    CHASSIS_W, FREQ_GRID_HZ, KNOB_TEX_SIZE, STAGE_H, STAGE_W,
};

fn write_ppm(path: &str, w: usize, h: usize, rgba: &[u8]) {
    let mut f = BufWriter::new(File::create(path).expect("create ppm"));
    writeln!(f, "P6\n{w} {h}\n255").unwrap();
    for px in rgba.chunks_exact(4) {
        f.write_all(&[px[0], px[1], px[2]]).unwrap();
    }
    f.flush().unwrap();
}

fn blend_rgba(dst: &mut [u8], w: usize, h: usize, x: i32, y: i32, r: f32, g: f32, b: f32, a: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a <= 0.002 {
        return;
    }
    let o = (y as usize * w + x as usize) * 4;
    let aa = a.clamp(0.0, 1.0);
    let inv = 1.0 - aa;
    dst[o] = (dst[o] as f32 * inv + r * aa).clamp(0.0, 255.0) as u8;
    dst[o + 1] = (dst[o + 1] as f32 * inv + g * aa).clamp(0.0, 255.0) as u8;
    dst[o + 2] = (dst[o + 2] as f32 * inv + b * aa).clamp(0.0, 255.0) as u8;
}

fn draw_line(dst: &mut [u8], x0: f32, y0: f32, x1: f32, y1: f32, col: [f32; 3], lw: f32, alpha: f32) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-4 {
        return;
    }
    let hw = lw * 0.5;
    let pad = hw.ceil() as i32 + 2;
    let min_x = (x0.min(x1).floor() as i32 - pad).max(0);
    let max_x = (x0.max(x1).ceil() as i32 + pad).min(CHASSIS_W as i32 - 1);
    let min_y = (y0.min(y1).floor() as i32 - pad).max(0);
    let max_y = (y0.max(y1).ceil() as i32 + pad).min(CHASSIS_H as i32 - 1);
    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let t = (((fx - x0) * dx + (fy - y0) * dy) / len_sq).clamp(0.0, 1.0);
            let cx = x0 + t * dx;
            let cy = y0 + t * dy;
            let d = ((fx - cx) * (fx - cx) + (fy - cy) * (fy - cy)).sqrt();
            let cov = (hw + 0.7 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_rgba(dst, CHASSIS_W, CHASSIS_H, px, py, col[0], col[1], col[2], cov * alpha);
            }
        }
    }
}

fn draw_text(
    dst: &mut [u8],
    tf: &WoolTypeface,
    weight: WoolWeight,
    text: &str,
    x: f32,
    y: f32,
    px_size: f32,
    tracking: f32,
    align: TextAlign,
    col: [f32; 3],
    alpha: f32,
) {
    tf.draw_text(weight, text, x, y, px_size, tracking, align, |px, py, cov| {
        blend_rgba(dst, CHASSIS_W, CHASSIS_H, px, py, col[0], col[1], col[2], cov * alpha);
    });
}

#[allow(clippy::too_many_arguments)]
fn composite_knob(
    dst: &mut [u8],
    tf: &WoolTypeface,
    knob_rgba: &[u8],
    cx: f32,
    cy: f32,
    norm: f32,
    title: &str,
    min_label: &str,
    max_label: &str,
    val_label: &str,
) {
    let sprite_size = 104.0f32;
    let knob_r = 36.4f32;
    let start_ang = -2.356_194_5_f32;
    let end_ang = 2.356_194_5_f32;
    let arc_r = knob_r + 5.0;

    let ink_dark = [46.0, 42.0, 37.0];
    let ink_muted = [118.0, 112.0, 102.0];

    draw_text(
        dst,
        tf,
        WoolWeight::Medium,
        title,
        cx,
        cy - knob_r - 20.0,
        13.5,
        0.75,
        TextAlign::Center,
        ink_dark,
        0.95,
    );

    // Hairline 270 deg arc + 5 minimal reference ticks
    let segs = 36usize;
    for s in 0..segs {
        let a0 = -PI * 0.5 + start_ang + (s as f32 / segs as f32) * (end_ang - start_ang);
        let a1 = -PI * 0.5 + start_ang + ((s + 1) as f32 / segs as f32) * (end_ang - start_ang);
        draw_line(
            dst,
            cx + a0.cos() * arc_r,
            cy + a0.sin() * arc_r,
            cx + a1.cos() * arc_r,
            cy + a1.sin() * arc_r,
            [142.0, 134.0, 122.0],
            1.1,
            0.9,
        );
    }
    for i in 0..5 {
        let a = -PI * 0.5 + start_ang + (i as f32 / 4.0) * (end_ang - start_ang);
        draw_line(
            dst,
            cx + a.cos() * (arc_r - 1.5),
            cy + a.sin() * (arc_r - 1.5),
            cx + a.cos() * (arc_r + 4.5),
            cy + a.sin() * (arc_r + 4.5),
            [132.0, 124.0, 112.0],
            1.1,
            0.9,
        );
    }

    // Blit 160x160 3D shaded knob sprite bilinearly onto linen
    let x0 = cx - sprite_size * 0.5;
    let y0 = (cy + 2.6) - sprite_size * 0.5;
    let inv = (KNOB_TEX_SIZE - 1) as f32 / sprite_size;
    for py in (y0.floor() as i32).max(0)..=((y0 + sprite_size).ceil() as i32).min(CHASSIS_H as i32 - 1) {
        let sy = ((py as f32 - y0) * inv).clamp(0.0, (KNOB_TEX_SIZE - 1) as f32);
        let iy0 = sy.floor() as usize;
        let iy1 = (iy0 + 1).min(KNOB_TEX_SIZE - 1);
        let ty = sy - iy0 as f32;
        for px in (x0.floor() as i32).max(0)..=((x0 + sprite_size).ceil() as i32).min(CHASSIS_W as i32 - 1) {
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
                let top = knob_rgba[o00 + c] as f32 + (knob_rgba[o10 + c] as f32 - knob_rgba[o00 + c] as f32) * tx;
                let bot = knob_rgba[o01 + c] as f32 + (knob_rgba[o11 + c] as f32 - knob_rgba[o01 + c] as f32) * tx;
                s[c] = top + (bot - top) * ty;
            }
            blend_rgba(dst, CHASSIS_W, CHASSIS_H, px, py, s[0], s[1], s[2], s[3] / 255.0);
        }
    }

    // Milled recessed indicator groove
    let angle = -PI * 0.5 + start_ang + norm * (end_ang - start_ang);
    let dx = angle.cos();
    let dy = angle.sin();
    let gx0 = cx + dx * 10.6;
    let gy0 = cy + dy * 10.6;
    let gx1 = cx + dx * 27.0;
    let gy1 = cy + dy * 27.0;
    draw_line(dst, gx0 + 0.8, gy0 + 0.9, gx1 + 0.8, gy1 + 0.9, [255.0, 252.0, 244.0], 1.4, 0.72);
    draw_line(dst, gx0, gy0, gx1, gy1, [112.0, 102.0, 88.0], 2.6, 0.68);
    draw_line(dst, gx0 + dx * 0.6, gy0 + dy * 0.6, gx1 - dx * 0.6, gy1 - dy * 0.6, [74.0, 66.0, 56.0], 1.5, 0.9);

    draw_text(
        dst,
        tf,
        WoolWeight::Regular,
        min_label,
        cx - knob_r - 12.0,
        cy + knob_r - 2.0,
        11.0,
        0.2,
        TextAlign::Right,
        ink_muted,
        0.92,
    );
    draw_text(
        dst,
        tf,
        WoolWeight::Regular,
        max_label,
        cx + knob_r + 12.0,
        cy + knob_r - 2.0,
        11.0,
        0.2,
        TextAlign::Left,
        ink_muted,
        0.92,
    );
    draw_text(
        dst,
        tf,
        WoolWeight::Medium,
        val_label,
        cx,
        cy + knob_r + 18.0,
        14.5,
        0.3,
        TextAlign::Center,
        ink_dark,
        0.95,
    );
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp".to_string());
    let tf = WoolTypeface::new();
    let chassis = generate_linen_chassis_rgba();
    let knob = generate_wooly_knob_rgba();
    let mut r = WoolRenderer::new();

    let modes = [0.42, 0.65, 0.30, 0.16, 0.10, 0.05];
    let t0 = Instant::now();
    r.render(280.0, 0.78, 0.94, 0.65, &modes, 0.55, 0.20, 0.42);
    let ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut out = chassis;

    // Outer brushed-aluminum frame matching VST editor
    for py in 0..CHASSIS_H {
        for px in 0..CHASSIS_W {
            let edge = px.min(CHASSIS_W - 1 - px).min(py).min(CHASSIS_H - 1 - py);
            let o = (py * CHASSIS_W + px) * 4;
            if edge < 5 {
                out[o] = 196;
                out[o + 1] = 194;
                out[o + 2] = 188;
            } else if edge == 5 {
                out[o] = 156;
                out[o + 1] = 152;
                out[o + 2] = 144;
            }
        }
    }

    // Header typography (exact Jost Light / Regular / Medium hierarchy)
    let ink_dark = [44.0, 41.0, 36.0];
    let ink_mid = [104.0, 98.0, 90.0];
    let inner_l = 28.0f32;
    let header_y = 28.0 + 18.0;
    draw_text(
        &mut out,
        &tf,
        WoolWeight::Light,
        "WOOLY",
        inner_l + 2.0,
        header_y,
        36.0,
        3.2,
        TextAlign::Left,
        ink_dark,
        0.96,
    );
    draw_line(
        &mut out,
        inner_l + 132.0,
        header_y - 12.0,
        inner_l + 132.0,
        header_y + 12.0,
        [184.0, 177.0, 165.0],
        1.0,
        1.0,
    );
    draw_text(
        &mut out,
        &tf,
        WoolWeight::Medium,
        "FUZZY SYNTH FILTER",
        inner_l + 146.0,
        header_y - 6.0,
        14.0,
        0.8,
        TextAlign::Left,
        ink_dark,
        0.94,
    );
    draw_text(
        &mut out,
        &tf,
        WoolWeight::Regular,
        "RUST VST LAB  ·  2-PLY  ·  VST3 / CLAP",
        inner_l + 146.0,
        header_y + 9.0,
        10.5,
        0.65,
        TextAlign::Left,
        ink_mid,
        0.92,
    );

    let ox = (CHASSIS_W - STAGE_W) / 2;
    let oy = 74usize;
    for sy in 0..STAGE_H {
        for sx in 0..STAGE_W {
            let so = (sy * STAGE_W + sx) * 4;
            let doff = ((oy + sy) * CHASSIS_W + (ox + sx)) * 4;
            out[doff..doff + 4].copy_from_slice(&r.rgba[so..so + 4]);
        }
    }
    // Recessed tray border
    let sx0 = ox as f32;
    let sy0 = oy as f32;
    let sw = STAGE_W as f32;
    let sh = STAGE_H as f32;
    draw_line(&mut out, sx0, sy0, sx0 + sw, sy0, [178.0, 170.0, 156.0], 1.0, 1.0);
    draw_line(&mut out, sx0, sy0 + sh, sx0 + sw, sy0 + sh, [178.0, 170.0, 156.0], 1.0, 1.0);
    draw_line(&mut out, sx0, sy0, sx0, sy0 + sh, [178.0, 170.0, 156.0], 1.0, 1.0);
    draw_line(&mut out, sx0 + sw, sy0, sx0 + sw, sy0 + sh, [178.0, 170.0, 156.0], 1.0, 1.0);

    // Frequency labels along bottom of recessed panel
    for &(hz, label) in &FREQ_GRID_HZ {
        let gx = sx0 + hz_to_grid_u(hz) * sw;
        draw_text(
            &mut out,
            &tf,
            WoolWeight::Regular,
            label,
            gx,
            sy0 + sh - 13.0,
            11.5,
            0.2,
            TextAlign::Center,
            [108.0, 102.0, 92.0],
            0.94,
        );
    }

    // Composite all 3 photorealistic 3D knobs + Jost typography onto the linen chassis!
    let knob_y = 402.0;
    let cx = CHASSIS_W as f32 * 0.5;
    composite_knob(&mut out, &tf, &knob, cx - 196.0, knob_y, 0.42, "HIGH PASS", "20 Hz", "4 kHz", "280 Hz");
    composite_knob(&mut out, &tf, &knob, cx, knob_y, 0.78, "THICKNESS", "FINE", "HEAVY", "78%");
    composite_knob(&mut out, &tf, &knob, cx + 196.0, knob_y, 0.72, "LENGTH (MIX)", "0%", "100%", "72%");

    write_ppm(&format!("{out_dir}/wooly_full_knobs.ppm"), CHASSIS_W, CHASSIS_H, &out);
    println!("Rendered full Wooly VST + Jost fonts + 3D knobs preview in {ms:.2} ms");
}
