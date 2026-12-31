//! Renders full-resolution UI preview PNGs of GEODE across multiple rainbow crystal gems
//! so we can visually inspect and refine our procedural 3D rock & crystal raytracer!

use std::fs::File;
use std::io::Write;
use std::time::Instant;

use geode_synth::engine::{next_geode_seed, GemKind, GeodeRecipe, MAX_VOICES, NUM_SPIRE_BANDS};
use geode_synth::fonts::{GeodeTypeface, GeodeWeight, TextAlign};
use geode_synth::geode_render::{
    crystal_icon_points, generate_geode_chassis_rgba, GeodeBake, CHASSIS_H, CHASSIS_W, STAGE_H,
    STAGE_W, STAGE_X, STAGE_Y,
};

fn blend_px(buf: &mut [u8], w: usize, h: usize, x: i32, y: i32, rgb: [u8; 3], a: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a <= 0.001 {
        return;
    }
    let idx = (y as usize * w + x as usize) * 4;
    let inv = 1.0 - a;
    for k in 0..3 {
        buf[idx + k] = (buf[idx + k] as f32 * inv + rgb[k] as f32 * a).clamp(0.0, 255.0) as u8;
    }
}

fn fill_rounded_rect(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    rw: f32,
    rh: f32,
    radius: f32,
    rgb: [u8; 3],
    alpha: f32,
) {
    let cx = x0 + rw * 0.5;
    let cy = y0 + rh * 0.5;
    let hx = rw * 0.5 - radius;
    let hy = rh * 0.5 - radius;

    let min_x = (x0 - 2.0).max(0.0) as i32;
    let max_x = (x0 + rw + 2.0).min(w as f32 - 1.0) as i32;
    let min_y = (y0 - 2.0).max(0.0) as i32;
    let max_y = (y0 + rh + 2.0).min(h as f32 - 1.0) as i32;

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dx = ((x as f32 + 0.5) - cx).abs() - hx;
            let dy = ((y as f32 + 0.5) - cy).abs() - hy;
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
            let cov = (0.5 - d).clamp(0.0, 1.0) * alpha;
            if cov > 0.002 {
                blend_px(buf, w, h, x, y, rgb, cov);
            }
        }
    }
}

fn draw_line(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thick: f32,
    rgb: [u8; 3],
) {
    let min_x = (x0.min(x1) - thick - 2.0).max(0.0) as i32;
    let max_x = (x0.max(x1) + thick + 2.0).min(w as f32 - 1.0) as i32;
    let min_y = (y0.min(y1) - thick - 2.0).max(0.0) as i32;
    let max_y = (y0.max(y1) + thick + 2.0).min(h as f32 - 1.0) as i32;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let l2 = (vx * vx + vy * vy).max(1e-6);

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5 - x0;
            let py = y as f32 + 0.5 - y0;
            let t = ((px * vx + py * vy) / l2).clamp(0.0, 1.0);
            let dist = (px - vx * t).hypot(py - vy * t);
            let cov = (thick * 0.5 + 0.6 - dist).clamp(0.0, 1.0);
            if cov > 0.002 {
                blend_px(buf, w, h, x, y, rgb, cov);
            }
        }
    }
}

fn write_ppm(path: &str, w: usize, h: usize, rgba: &[u8]) {
    let mut f = File::create(path).expect("create ppm");
    writeln!(f, "P6\n{w} {h}\n255").unwrap();
    let mut rgb = Vec::with_capacity(w * h * 3);
    for px in rgba.chunks_exact(4) {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    f.write_all(&rgb).unwrap();
}

fn find_seed_for_gem(target: GemKind, start: u64) -> u64 {
    let mut s = start;
    for i in 0..500u64 {
        let r = GeodeRecipe::from_seed(s);
        if r.gem == target {
            return s;
        }
        s = next_geode_seed(s, i + 17);
    }
    start
}

fn render_full_ui(
    chassis: &[u8],
    face: &GeodeTypeface,
    recipe: &GeodeRecipe,
    midi_glow: f32,
    active_voices: u32,
) -> Vec<u8> {
    let t0 = Instant::now();
    let bake = GeodeBake::generate(recipe);
    let bake_ms = t0.elapsed().as_secs_f32() * 1000.0;

    let mut stage_rgba = vec![0u8; STAGE_W * STAGE_H * 4];
    let spires = [midi_glow * 0.8; NUM_SPIRE_BANDS];
    let t1 = Instant::now();
    bake.composite_frame(&mut stage_rgba, midi_glow, &spires, 0.0, 1.2);
    let comp_ms = t1.elapsed().as_secs_f32() * 1000.0;
    println!(
        "Rendered {:?} (#{}) — bake={:.1} ms, composite={:.2} ms",
        recipe.gem, recipe.specimen_number, bake_ms, comp_ms
    );

    let mut frame = chassis.to_vec();
    for sy in 0..STAGE_H {
        let src_off = sy * STAGE_W * 4;
        let dst_off = ((STAGE_Y + sy) * CHASSIS_W + STAGE_X) * 4;
        frame[dst_off..dst_off + STAGE_W * 4]
            .copy_from_slice(&stage_rgba[src_off..src_off + STAGE_W * 4]);
    }

    let ink_dark = [36u8, 37, 39];
    let ink_mid = [84u8, 86, 89];
    let ink_soft = [122u8, 124, 128];

    // Header
    let hy = 32.0;
    face.draw_text(
        GeodeWeight::Medium,
        "GEODE",
        30.0,
        hy,
        24.0,
        2.6,
        TextAlign::Left,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_dark, a),
    );
    draw_line(&mut frame, CHASSIS_W, CHASSIS_H, 128.0, hy - 10.0, 128.0, hy + 10.0, 1.0, [130, 132, 135]);
    face.draw_text(
        GeodeWeight::Light,
        "CRYSTAL SYNTH",
        141.0,
        hy + 0.5,
        15.0,
        1.4,
        TextAlign::Left,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_mid, a),
    );
    face.draw_text(
        GeodeWeight::Regular,
        "RUST VST LAB  ·  MIDI VST3 / CLAP",
        CHASSIS_W as f32 - 30.0,
        hy + 0.5,
        12.0,
        1.1,
        TextAlign::Right,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_mid, a),
    );

    // Bottom deck
    let deck_cy = 492.0;
    let spec_label = format!("SPECIMEN #{}", recipe.specimen_number);
    face.draw_text(
        GeodeWeight::Regular,
        &spec_label,
        30.0,
        deck_cy - 10.0,
        12.5,
        1.0,
        TextAlign::Left,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_soft, a),
    );

    let pal = recipe.gem.palette();
    let dot_rgb = [
        (pal.body_tint[0] * 235.0) as u8,
        (pal.body_tint[1] * 235.0) as u8,
        (pal.body_tint[2] * 235.0) as u8,
    ];
    fill_rounded_rect(
        &mut frame,
        CHASSIS_W,
        CHASSIS_H,
        31.0,
        deck_cy + 6.0,
        8.0,
        8.0,
        4.0,
        dot_rgb,
        1.0,
    );
    face.draw_text(
        GeodeWeight::Medium,
        recipe.gem.variant_title(),
        46.0,
        deck_cy + 10.0,
        14.0,
        1.2,
        TextAlign::Left,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_dark, a),
    );

    // Center machined CRACK pill button
    let bx = (CHASSIS_W as f32 - 148.0) * 0.5;
    let by = deck_cy - 23.0;
    fill_rounded_rect(
        &mut frame,
        CHASSIS_W,
        CHASSIS_H,
        bx - 4.0,
        by - 2.5,
        156.0,
        54.0,
        27.0,
        [250, 250, 248],
        0.35,
    );
    fill_rounded_rect(
        &mut frame,
        CHASSIS_W,
        CHASSIS_H,
        bx - 4.0,
        by - 4.0,
        156.0,
        54.0,
        27.0,
        [38, 40, 43],
        1.0,
    );
    fill_rounded_rect(
        &mut frame,
        CHASSIS_W,
        CHASSIS_H,
        bx,
        by,
        148.0,
        46.0,
        23.0,
        [216, 215, 210],
        1.0,
    );
    // Crystal icon inside button
    let icx = CHASSIS_W as f32 * 0.5 - 36.0;
    let icy = deck_cy;
    let pts = crystal_icon_points(icx, icy, 8.2);
    for i in 0..6 {
        let p0 = pts[i];
        let p1 = pts[(i + 1) % 6];
        draw_line(&mut frame, CHASSIS_W, CHASSIS_H, p0.0, p0.1, p1.0, p1.1, 1.3, ink_dark);
    }
    draw_line(&mut frame, CHASSIS_W, CHASSIS_H, pts[0].0, pts[0].1, pts[3].0, pts[3].1, 0.9, ink_mid);
    face.draw_text(
        GeodeWeight::Medium,
        "CRACK",
        CHASSIS_W as f32 * 0.5 + 12.0,
        deck_cy + 0.5,
        16.5,
        2.0,
        TextAlign::Center,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_dark, a),
    );

    // Bottom right readout
    face.draw_text(
        GeodeWeight::Medium,
        recipe.gem.topology_label(),
        CHASSIS_W as f32 - 30.0,
        deck_cy - 10.0,
        13.0,
        1.0,
        TextAlign::Right,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_dark, a),
    );
    let voice_str = if active_voices > 0 {
        format!("{}  ·  {}/{} VOICES", recipe.cutoff_display(), active_voices, MAX_VOICES)
    } else {
        format!("{}  ·  {} VOICES", recipe.cutoff_display(), MAX_VOICES)
    };
    face.draw_text(
        GeodeWeight::Regular,
        &voice_str,
        CHASSIS_W as f32 - 30.0,
        deck_cy + 10.0,
        12.5,
        0.9,
        TextAlign::Right,
        |x, y, a| blend_px(&mut frame, CHASSIS_W, CHASSIS_H, x, y, ink_mid, a),
    );

    frame
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp".to_string());
    let chassis = generate_geode_chassis_rgba();
    let face = GeodeTypeface::new();

    let showcase = [
        ("geode_amethyst", GemKind::Amethyst, 481_920_317u64, 0.35f32, 3u32),
        ("geode_emerald", GemKind::Emerald, 712_345_678u64, 0.55f32, 4u32),
        ("geode_ruby", GemKind::Ruby, 224_918_301u64, 0.45f32, 3u32),
        ("geode_aquamarine", GemKind::Aquamarine, 901_234_567u64, 0.50f32, 5u32),
        ("geode_citrine", GemKind::Citrine, 315_882_119u64, 0.45f32, 2u32),
        ("geode_sapphire", GemKind::Sapphire, 608_412_993u64, 0.50f32, 4u32),
    ];

    for (name, gem, start, glow, voices) in showcase {
        let seed = find_seed_for_gem(gem, start);
        let recipe = GeodeRecipe::from_seed(seed);
        let rgba = render_full_ui(&chassis, &face, &recipe, glow, voices);
        let path = format!("{out_dir}/{name}.ppm");
        write_ppm(&path, CHASSIS_W, CHASSIS_H, &rgba);
    }
}
