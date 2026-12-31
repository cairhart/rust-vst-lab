use std::f32::consts::PI;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::Instant;

use neon_elephant::fonts::{NeonTypeface, NeonWeight, TextAlign};
use neon_elephant::neon_render::{
    generate_neon_chassis_rgba, generate_neon_knob_rgba, NeonElephantRenderer, CHASSIS_H,
    CHASSIS_W, KNOB_TEX_SIZE, STAGE_H, STAGE_W,
};

fn write_ppm(path: &str, w: usize, h: usize, rgba: &[u8]) {
    let mut f = BufWriter::new(File::create(path).expect("create ppm"));
    writeln!(f, "P6\n{w} {h}\n255").unwrap();
    for px in rgba.chunks_exact(4) {
        f.write_all(&[px[0], px[1], px[2]]).unwrap();
    }
    f.flush().unwrap();
}

fn blend_rgba(dst: &mut [u8], x: i32, y: i32, r: f32, g: f32, b: f32, a: f32) {
    if x < 0 || y < 0 || x >= CHASSIS_W as i32 || y >= CHASSIS_H as i32 || a <= 0.002 {
        return;
    }
    let o = (y as usize * CHASSIS_W + x as usize) * 4;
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
                blend_rgba(dst, px, py, col[0], col[1], col[2], cov * alpha);
            }
        }
    }
}

fn draw_circle_filled(dst: &mut [u8], cx: f32, cy: f32, r: f32, col: [f32; 3], alpha: f32) {
    let min_x = ((cx - r).floor() as i32 - 1).max(0);
    let max_x = ((cx + r).ceil() as i32 + 1).min(CHASSIS_W as i32 - 1);
    let min_y = ((cy - r).floor() as i32 - 1).max(0);
    let max_y = ((cy + r).ceil() as i32 + 1).min(CHASSIS_H as i32 - 1);
    for py in min_y..=max_y {
        let dy = py as f32 + 0.5 - cy;
        for px in min_x..=max_x {
            let dx = px as f32 + 0.5 - cx;
            let d = (dx * dx + dy * dy).sqrt();
            let cov = (r + 0.65 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_rgba(dst, px, py, col[0], col[1], col[2], cov * alpha);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    dst: &mut [u8],
    tf: &NeonTypeface,
    weight: NeonWeight,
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
        blend_rgba(dst, px, py, col[0], col[1], col[2], cov * alpha);
    });
}

#[allow(clippy::too_many_arguments)]
fn composite_gallery_knob(
    dst: &mut [u8],
    tf: &NeonTypeface,
    knob_rgba: &[u8],
    cx: f32,
    cy: f32,
    norm: f32,
    title: &str,
    val_label: &str,
) {
    let sprite_size = 86.0f32;
    let knob_r = 29.0f32;
    let start_ang = -2.356_194_5_f32;
    let end_ang = 2.356_194_5_f32;
    let arc_r = knob_r + 5.8;

    // Fine engraved 270-degree track ring
    let segs = 40usize;
    for s in 0..segs {
        let a0 = -PI * 0.5 + start_ang + (s as f32 / segs as f32) * (end_ang - start_ang);
        let a1 = -PI * 0.5 + start_ang + ((s + 1) as f32 / segs as f32) * (end_ang - start_ang);
        draw_line(
            dst,
            cx + a0.cos() * arc_r,
            cy + a0.sin() * arc_r,
            cx + a1.cos() * arc_r,
            cy + a1.sin() * arc_r,
            [106.0, 106.0, 104.0],
            1.1,
            0.95,
        );
    }

    // Glowing luminous warm-pearl indicator pip on the hairline ring (Concept B signature!)
    let angle = -PI * 0.5 + start_ang + norm * (end_ang - start_ang);
    let dx = angle.cos();
    let dy = angle.sin();
    let pip_x = cx + dx * arc_r;
    let pip_y = cy + dy * arc_r;
    draw_circle_filled(dst, pip_x, pip_y, 5.2, [255.0, 224.0, 170.0], 0.32);
    draw_circle_filled(dst, pip_x, pip_y, 2.0, [255.0, 248.0, 230.0], 0.96);

    // Bilinear blit of conical brushed-aluminum & dark-skirt knob sprite
    let x0 = cx - sprite_size * 0.5;
    let y0 = (cy + 1.6) - sprite_size * 0.5;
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
            blend_rgba(dst, px, py, s[0], s[1], s[2], s[3] / 255.0);
        }
    }

    // Etched dark indicator line on satin-silver cap
    let p0x = cx + dx * 7.5;
    let p0y = cy + dy * 7.5;
    let p1x = cx + dx * 20.5;
    let p1y = cy + dy * 20.5;
    draw_line(dst, p0x + 0.6, p0y + 0.7, p1x + 0.6, p1y + 0.7, [255.0, 255.0, 255.0], 1.1, 0.55);
    draw_line(dst, p0x, p0y, p1x, p1y, [44.0, 44.0, 48.0], 1.7, 0.96);

    // Clean gallery typography below knob
    draw_text(
        dst,
        tf,
        NeonWeight::Medium,
        title,
        cx,
        cy + knob_r + 22.0,
        12.0,
        0.7,
        TextAlign::Center,
        [32.0, 32.0, 36.0],
        0.96,
    );
    draw_text(
        dst,
        tf,
        NeonWeight::Regular,
        val_label,
        cx,
        cy + knob_r + 38.0,
        12.5,
        0.25,
        TextAlign::Center,
        [76.0, 76.0, 82.0],
        0.94,
    );
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp".to_string());
    let tf = NeonTypeface::new();
    let chassis = generate_neon_chassis_rgba();
    let knob = generate_neon_knob_rgba();
    let t_init = Instant::now();
    let mut renderer = NeonElephantRenderer::new();
    let init_ms = t_init.elapsed().as_secs_f64() * 1000.0;

    let render_shot = |renderer: &mut NeonElephantRenderer,
                       out_name: &str,
                       echo_ms: f32,
                       fb: f32,
                       emix: f32,
                       space: f32,
                       rmix: f32,
                       input_rms: f32,
                       ghosts: &[f32; 4],
                       bloom: f32| -> f64 {
        let t_frame = Instant::now();
        renderer.render(echo_ms, fb, emix, space, rmix, 1.35, input_rms, ghosts, bloom);
        let frame_ms = t_frame.elapsed().as_secs_f64() * 1000.0;

        let mut out = chassis.clone();
        let ox = (CHASSIS_W - STAGE_W) / 2;
        let oy = 54usize;
        let sx0 = ox as f32;
        let sy0 = oy as f32;
        let sw = STAGE_W as f32;
        let sh = STAGE_H as f32;

        // Clean Concept B Header Bar
        let header_y = 28.0f32;
        draw_text(
            &mut out,
            &tf,
            NeonWeight::Regular,
            "NEON ELEPHANT",
            sx0 + 2.0,
            header_y,
            23.5,
            1.8,
            TextAlign::Left,
            [28.0, 28.0, 32.0],
            0.96,
        );
        draw_line(
            &mut out,
            sx0 + 198.0,
            header_y - 10.0,
            sx0 + 198.0,
            header_y + 10.0,
            [156.0, 156.0, 152.0],
            1.0,
            1.0,
        );
        draw_text(
            &mut out,
            &tf,
            NeonWeight::Regular,
            "REVERB & ECHO",
            sx0 + 212.0,
            header_y + 0.5,
            13.0,
            0.85,
            TextAlign::Left,
            [56.0, 56.0, 62.0],
            0.95,
        );
        draw_text(
            &mut out,
            &tf,
            NeonWeight::Regular,
            "RUST VST LAB  ·  VST3 / CLAP",
            sx0 + sw - 2.0,
            header_y + 0.5,
            12.0,
            0.65,
            TextAlign::Right,
            [76.0, 76.0, 82.0],
            0.94,
        );

        // Recessed CNC-milled bright aluminum catch-light border + smoked-glass chamber blit
        draw_line(&mut out, sx0 - 1.5, sy0 + sh + 1.5, sx0 + sw + 1.5, sy0 + sh + 1.5, [242.0, 242.0, 238.0], 1.5, 0.95);
        draw_line(&mut out, sx0 + sw + 1.5, sy0 - 1.5, sx0 + sw + 1.5, sy0 + sh + 1.5, [240.0, 240.0, 236.0], 1.5, 0.90);
        draw_line(&mut out, sx0 - 1.5, sy0 - 1.5, sx0 + sw + 1.5, sy0 - 1.5, [146.0, 146.0, 144.0], 1.5, 0.92);
        draw_line(&mut out, sx0 - 1.5, sy0 - 1.5, sx0 - 1.5, sy0 + sh + 1.5, [152.0, 152.0, 150.0], 1.5, 0.90);

        for sy in 0..STAGE_H {
            for sx in 0..STAGE_W {
                let so = (sy * STAGE_W + sx) * 4;
                let doff = ((oy + sy) * CHASSIS_W + (ox + sx)) * 4;
                out[doff..doff + 4].copy_from_slice(&renderer.rgba[so..so + 4]);
            }
        }
        draw_line(&mut out, sx0, sy0, sx0 + sw, sy0, [18.0, 18.0, 22.0], 2.0, 1.0);
        draw_line(&mut out, sx0, sy0 + sh, sx0 + sw, sy0 + sh, [18.0, 18.0, 22.0], 2.0, 1.0);
        draw_line(&mut out, sx0, sy0, sx0, sy0 + sh, [18.0, 18.0, 22.0], 2.0, 1.0);
        draw_line(&mut out, sx0 + sw, sy0, sx0 + sw, sy0 + sh, [18.0, 18.0, 22.0], 2.0, 1.0);

        // Five Conical Brushed-Aluminum Rotary Knobs (Concept B exact layout!)
        let knob_y = sy0 + sh + 62.0;
        let cx = CHASSIS_W as f32 * 0.5;
        let spacing = 158.0;

        let time_norm = ((echo_ms - 40.0) / 1160.0).clamp(0.0, 1.0);
        let time_str = format!("{:.0} ms", echo_ms);
        let fb_str = format!("{:.0}%", fb * 100.0);
        let emix_str = format!("{:.0}%", emix * 100.0);
        let space_str = format!("{:.0}%", space * 100.0);
        let rmix_str = format!("{:.0}%", rmix * 100.0);

        composite_gallery_knob(&mut out, &tf, &knob, cx - spacing * 2.0, knob_y, time_norm, "ECHO TIME", &time_str);
        composite_gallery_knob(&mut out, &tf, &knob, cx - spacing, knob_y, fb / 0.90, "FEEDBACK", &fb_str);
        composite_gallery_knob(&mut out, &tf, &knob, cx, knob_y, emix, "ECHO MIX", &emix_str);
        composite_gallery_knob(&mut out, &tf, &knob, cx + spacing, knob_y, space, "SPACE", &space_str);
        composite_gallery_knob(&mut out, &tf, &knob, cx + spacing * 2.0, knob_y, rmix, "REVERB MIX", &rmix_str);

        write_ppm(&format!("{out_dir}/{out_name}"), CHASSIS_W, CHASSIS_H, &out);
        frame_ms
    };

    let ms_idle = render_shot(
        &mut renderer,
        "neon_elephant_idle.ppm",
        240.0,
        0.28,
        0.00,
        0.38,
        0.28,
        0.0,
        &[0.0, 0.0, 0.0, 0.0],
        0.0,
    );
    let ms_active = render_shot(
        &mut renderer,
        "neon_elephant_preview.ppm",
        380.0,
        0.72,
        0.82,
        0.72,
        0.64,
        0.55,
        &[0.85, 0.66, 0.48, 0.30],
        0.72,
    );
    println!("Concept-B NeonElephant SDF init={init_ms:.2} ms | idle={ms_idle:.2} ms | active={ms_active:.2} ms");
}
