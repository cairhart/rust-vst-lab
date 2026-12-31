use std::f32::consts::TAU;
use std::io::{self, BufWriter, Cursor, Write};

use bellify::engine::{BellCharacter, BellConfig, BellifyEngine};
use dsp_core::{write_wav_f32, AdsrParams, FastRng, PolySynthEngine, Waveform};

// 9:16 Vertical Reel Ratio (Instagram Reels / TikTok / YouTube Shorts)
const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const FPS: usize = 60;
const DURATION_S: usize = 30;
const TOTAL_FRAMES: usize = FPS * DURATION_S;
const SAMPLE_RATE: f32 = 48_000.0;
const SAMPLES_PER_FRAME: usize = 48_000 / FPS; // Exact 800 samples/frame

const MAX_FLAKES: usize = 360;
const SNOW_COLS: usize = 112;

const EMBEDDED_BELL_PNG: &[u8] = include_bytes!("../assets/bell.png");
const EMBEDDED_CLAPPER_PNG: &[u8] = include_bytes!("../assets/clapper.png");

// Exact normalized geometry of path1-3 (clapper) inside bell.svg viewBox (108.80635 x 137.14078)
const CLAPPER_REST_U_LEFT: f32 = 53.198_624 / 108.806_35;
const CLAPPER_REST_U_RIGHT: f32 = 1.0 - CLAPPER_REST_U_LEFT;
const CLAPPER_REST_V: f32 = 124.550_322 / 137.140_78;
const CLAPPER_W_NORM: f32 = (2.0 * 14.455_703) / 108.806_35;
const CLAPPER_H_NORM: f32 = (2.0 * 12.590_450) / 137.140_78;

const BG_WHITE: [f32; 3] = [252.0, 253.0, 255.0];

struct RgbaImage {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

impl RgbaImage {
    fn from_png(bytes: &[u8]) -> Self {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder
            .set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().expect("valid embedded PNG");
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).expect("PNG frame");
        let raw = &buf[..info.buffer_size()];
        let w = info.width as usize;
        let h = info.height as usize;

        let data = match info.color_type {
            png::ColorType::Rgba => raw.to_vec(),
            png::ColorType::Rgb => {
                let mut out = Vec::with_capacity(w * h * 4);
                for px in raw.chunks_exact(3) {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
                out
            }
            png::ColorType::GrayscaleAlpha => {
                let mut out = Vec::with_capacity(w * h * 4);
                for px in raw.chunks_exact(2) {
                    out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
                out
            }
            png::ColorType::Grayscale => {
                let mut out = Vec::with_capacity(w * h * 4);
                for &g in raw {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                out
            }
            _ => panic!("unsupported PNG color type"),
        };
        Self { w, h, data }
    }

    fn flipped_horizontal(&self) -> Self {
        let mut out = vec![0u8; self.w * self.h * 4];
        for row in 0..self.h {
            let row_off = row * self.w * 4;
            for col in 0..self.w {
                let src = row_off + col * 4;
                let dst = row_off + (self.w - 1 - col) * 4;
                out[dst..dst + 4].copy_from_slice(&self.data[src..src + 4]);
            }
        }
        Self {
            w: self.w,
            h: self.h,
            data: out,
        }
    }

    fn trace_top_surface(&self) -> [Option<f32>; SNOW_COLS] {
        let mut surf = [None; SNOW_COLS];
        for col in 0..SNOW_COLS {
            let px_x = ((col as f32 + 0.5) / SNOW_COLS as f32 * self.w as f32)
                .clamp(0.0, (self.w - 1) as f32) as usize;
            for py in 0..self.h {
                if self.data[(py * self.w + px_x) * 4 + 3] > 48 {
                    surf[col] = Some(py as f32 / self.h as f32);
                    break;
                }
            }
        }
        surf
    }

    #[inline]
    fn sample_bilinear(&self, u: f32, v: f32) -> [f32; 4] {
        let fx = (u * (self.w - 1) as f32).clamp(0.0, (self.w - 1) as f32);
        let fy = (v * (self.h - 1) as f32).clamp(0.0, (self.h - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;

        let p00 = self.pixel(x0, y0);
        let p10 = self.pixel(x1, y0);
        let p01 = self.pixel(x0, y1);
        let p11 = self.pixel(x1, y1);

        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let top = p00[c] + (p10[c] - p00[c]) * tx;
            let bot = p01[c] + (p11[c] - p01[c]) * tx;
            out[c] = top + (bot - top) * ty;
        }
        out
    }

    #[inline]
    fn pixel(&self, x: usize, y: usize) -> [f32; 4] {
        let o = (y * self.w + x) * 4;
        [
            self.data[o] as f32,
            self.data[o + 1] as f32,
            self.data[o + 2] as f32,
            self.data[o + 3] as f32 / 255.0,
        ]
    }
}

struct FrameBuf {
    rgb: Vec<[f32; 3]>,
    bgra: Vec<u8>,
}

impl FrameBuf {
    fn new() -> Self {
        Self {
            rgb: vec![BG_WHITE; WIDTH * HEIGHT],
            bgra: vec![0u8; WIDTH * HEIGHT * 4],
        }
    }

    fn clear_white(&mut self) {
        self.rgb.fill(BG_WHITE);
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, col: [f32; 3], alpha: f32) {
        if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 || alpha <= 0.001 {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let p = &mut self.rgb[y as usize * WIDTH + x as usize];
        let inv = 1.0 - a;
        p[0] = p[0] * inv + col[0] * a;
        p[1] = p[1] * inv + col[1] * a;
        p[2] = p[2] * inv + col[2] * a;
    }

    fn blit_image(&mut self, img: &RgbaImage, x: f32, y: f32, w: f32, h: f32, opacity: f32) {
        let min_x = (x.floor() as i32).max(0);
        let max_x = ((x + w).ceil() as i32).min(WIDTH as i32 - 1);
        let min_y = (y.floor() as i32).max(0);
        let max_y = ((y + h).ceil() as i32).min(HEIGHT as i32 - 1);
        let inv_w = 1.0 / w.max(1.0);
        let inv_h = 1.0 / h.max(1.0);

        for py in min_y..=max_y {
            let v = (py as f32 + 0.5 - y) * inv_h;
            if !(0.0..=1.0).contains(&v) {
                continue;
            }
            for px in min_x..=max_x {
                let u = (px as f32 + 0.5 - x) * inv_w;
                if !(0.0..=1.0).contains(&u) {
                    continue;
                }
                let s = img.sample_bilinear(u, v);
                let a = s[3] * opacity;
                if a > 0.002 {
                    self.blend_px(px, py, [s[0], s[1], s[2]], a);
                }
            }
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
                let cov = (r + 0.7 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, col, cov * alpha);
                }
            }
        }
    }

    fn draw_ellipse_filled(
        &mut self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        col: [f32; 3],
        alpha: f32,
    ) {
        let min_x = ((cx - rx).floor() as i32 - 1).max(0);
        let max_x = ((cx + rx).ceil() as i32 + 1).min(WIDTH as i32 - 1);
        let min_y = ((cy - ry).floor() as i32 - 1).max(0);
        let max_y = ((cy + ry).ceil() as i32 + 1).min(HEIGHT as i32 - 1);
        let inv_rx = 1.0 / rx.max(1.0);
        let inv_ry = 1.0 / ry.max(1.0);
        for py in min_y..=max_y {
            let ny = (py as f32 + 0.5 - cy) * inv_ry;
            for px in min_x..=max_x {
                let nx = (px as f32 + 0.5 - cx) * inv_rx;
                let d = (nx * nx + ny * ny).sqrt();
                let cov = ((1.0 - d) * rx.min(ry) * 0.45).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, col, cov * alpha);
                }
            }
        }
    }

    fn draw_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        col: [f32; 3],
        width: f32,
        alpha: f32,
    ) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        let half_w = width * 0.5;
        let pad = half_w.ceil() as i32 + 2;
        let min_x = (x0.min(x1).floor() as i32 - pad).max(0);
        let max_x = (x0.max(x1).ceil() as i32 + pad).min(WIDTH as i32 - 1);
        let min_y = (y0.min(y1).floor() as i32 - pad).max(0);
        let max_y = (y0.max(y1).ceil() as i32 + pad).min(HEIGHT as i32 - 1);

        if len_sq < 1e-4 {
            self.draw_disc(x0, y0, half_w, col, alpha);
            return;
        }
        let inv_len_sq = 1.0 / len_sq;

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let t = (((fx - x0) * dx + (fy - y0) * dy) * inv_len_sq).clamp(0.0, 1.0);
                let cx = x0 + t * dx;
                let cy = y0 + t * dy;
                let d = ((fx - cx) * (fx - cx) + (fy - cy) * (fy - cy)).sqrt();
                let cov = (half_w + 0.85 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, col, cov * alpha);
                }
            }
        }
    }

    fn draw_rounded_bar(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        col: [f32; 3],
        alpha: f32,
    ) {
        let r = h * 0.5;
        if w <= h {
            self.draw_disc(x + w * 0.5, y + r, (w * 0.5).max(1.0), col, alpha);
            return;
        }
        self.draw_line(x + r, y + r, x + w - r, y + r, col, h, alpha);
    }

    fn draw_circle_ring(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        col: [f32; 3],
        width: f32,
        alpha: f32,
    ) {
        let segs = 72;
        let mut px = cx + r;
        let mut py = cy;
        for i in 1..=segs {
            let a = (i as f32 / segs as f32) * TAU;
            let nx = cx + r * a.cos();
            let ny = cy + r * a.sin();
            self.draw_line(px, py, nx, ny, col, width, alpha);
            px = nx;
            py = ny;
        }
    }

    fn draw_cursor(&mut self, x: f32, y: f32, pressed: bool) {
        if pressed {
            self.draw_circle_ring(x, y, 28.0, [132.0, 174.0, 212.0], 3.0, 0.75);
            self.draw_disc(x, y, 10.0, [152.0, 190.0, 224.0], 0.35);
        }
        let pts = [
            (0.0, 0.0),
            (0.0, 38.0),
            (11.0, 29.0),
            (20.0, 44.0),
            (26.0, 40.0),
            (17.0, 26.0),
            (29.0, 25.0),
        ];
        // Crisp dark cursor with soft white halo so it reads cleanly over white or black bells
        for i in 0..pts.len() {
            let (x0, y0) = pts[i];
            let (x1, y1) = pts[(i + 1) % pts.len()];
            self.draw_line(x + x0, y + y0, x + x1, y + y1, [255.0, 255.0, 255.0], 5.2, 0.95);
        }
        for i in 0..pts.len() {
            let (x0, y0) = pts[i];
            let (x1, y1) = pts[(i + 1) % pts.len()];
            self.draw_line(x + x0, y + y0, x + x1, y + y1, [26.0, 36.0, 48.0], 2.6, 1.0);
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
        let total_w = text.chars().count().saturating_mul(char_w);
        let start_x = cx - total_w as f32 * 0.5;
        let start_y = cy - (7 * scale) as f32 * 0.5;
        self.draw_text(start_x, start_y, text, scale, col, alpha);
    }

    fn draw_text(
        &mut self,
        x: f32,
        y: f32,
        text: &str,
        scale: usize,
        col: [f32; 3],
        alpha: f32,
    ) {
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
                                self.blend_px(px, py, col, alpha);
                            }
                        }
                    }
                }
            }
            cursor_x += (6 * scale) as i32;
        }
    }

    fn to_bgra_bytes(&mut self, fade_to_white: f32) -> &[u8] {
        let f = fade_to_white.clamp(0.0, 1.0);
        for (i, &[r, g, b]) in self.rgb.iter().enumerate() {
            let rr = BG_WHITE[0] + (r - BG_WHITE[0]) * f;
            let gg = BG_WHITE[1] + (g - BG_WHITE[1]) * f;
            let bb = BG_WHITE[2] + (b - BG_WHITE[2]) * f;
            let o = i * 4;
            self.bgra[o] = bb.clamp(0.0, 255.0) as u8;
            self.bgra[o + 1] = gg.clamp(0.0, 255.0) as u8;
            self.bgra[o + 2] = rr.clamp(0.0, 255.0) as u8;
            self.bgra[o + 3] = 255;
        }
        &self.bgra
    }
}

#[derive(Clone, Copy)]
struct Snowflake {
    active: bool,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    radius: f32,
    phase: f32,
    shade: f32,
}

impl Default for Snowflake {
    fn default() -> Self {
        Self {
            active: false,
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            radius: 3.5,
            phase: 0.0,
            shade: 0.5,
        }
    }
}

fn spawn_flake(flakes: &mut [Snowflake; MAX_FLAKES], rng: &mut FastRng, boost: f32) {
    if let Some(slot) = flakes.iter_mut().find(|f| !f.active) {
        slot.active = true;
        let u = if rng.next_f32_01() < 0.80 {
            0.5 + rng.next_gaussian_approx() * 0.27
        } else {
            rng.next_f32_01()
        };
        slot.x = u.clamp(0.03, 0.97) * WIDTH as f32;
        slot.y = 140.0 - rng.next_f32_01() * 35.0;
        slot.vx = rng.next_bipolar() * 24.0;
        slot.vy = 115.0 + rng.next_f32_01() * 125.0 + boost * 55.0;
        slot.radius = 3.6 + rng.next_f32_01() * 5.2;
        slot.phase = rng.next_f32_01() * TAU;
        slot.shade = rng.next_f32_01();
    }
}

#[derive(Clone, Copy)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

fn try_land_on_bell(
    f: &Snowflake,
    r: RectF,
    surface: &[Option<f32>; SNOW_COLS],
    snow_depth: &mut [f32; SNOW_COLS],
) -> bool {
    let rel_x = f.x - r.x;
    if rel_x < 0.0 || rel_x > r.w {
        return false;
    }
    let u = rel_x / r.w;
    let col = ((u * SNOW_COLS as f32) as usize).min(SNOW_COLS - 1);
    let Some(sy_norm) = surface[col] else {
        return false;
    };
    let surface_y = r.y + sy_norm * r.h;
    let snow_top_y = surface_y - snow_depth[col];
    if f.y + f.radius >= snow_top_y && f.y <= surface_y + 24.0 {
        let max_pile = 58.0;
        let add = f.radius * 0.62;
        snow_depth[col] = (snow_depth[col] + add).min(max_pile);
        if col > 0 && surface[col - 1].is_some() {
            snow_depth[col - 1] = (snow_depth[col - 1] + add * 0.48).min(max_pile);
        }
        if col + 1 < SNOW_COLS && surface[col + 1].is_some() {
            snow_depth[col + 1] = (snow_depth[col + 1] + add * 0.48).min(max_pile);
        }
        return true;
    }
    false
}

fn relax_snow(depth: &mut [f32; SNOW_COLS], dt: f32) {
    let mut next = *depth;
    let alpha = (dt * 2.5).min(0.25);
    for c in 1..(SNOW_COLS - 1) {
        let d = depth[c];
        if d > 0.1 {
            let avg = (depth[c - 1] + d * 4.0 + depth[c + 1]) / 6.0;
            next[c] = d + (avg - d) * alpha;
        }
    }
    *depth = next;
}

fn step_clapper(pos: &mut f32, vel: &mut f32, drive_force: f32, sound_level: f32, dt: f32) {
    let damping = if sound_level > 0.012 { 3.2 } else { 7.5 };
    let accel = -190.0 * (*pos) - damping * (*vel) + drive_force;
    *vel += accel * dt;
    *pos += *vel * dt;

    if *pos > 1.0 {
        *pos = 1.0;
        if *vel > 0.0 {
            *vel = -*vel * 0.58;
        }
    } else if *pos < -1.0 {
        *pos = -1.0;
        if *vel < 0.0 {
            *vel = -*vel * 0.58;
        }
    }

    if sound_level <= 0.012 && pos.abs() < 0.002 && vel.abs() < 0.02 {
        *pos = 0.0;
        *vel = 0.0;
    }
}

fn draw_snowflake(fb: &mut FrameBuf, f: &Snowflake) {
    let alpha = 0.55 + f.shade * 0.36;
    let col = [
        156.0 + f.shade * 34.0,
        186.0 + f.shade * 30.0,
        216.0 + f.shade * 22.0,
    ];
    fb.draw_disc(f.x, f.y, f.radius, col, alpha);
    fb.draw_disc(f.x, f.y, (f.radius * 0.45).max(1.2), [255.0, 255.0, 255.0], 0.85);
}

fn draw_snowcap(
    fb: &mut FrameBuf,
    r: RectF,
    surface: &[Option<f32>; SNOW_COLS],
    snow_depth: &[f32; SNOW_COLS],
) {
    let col_w = r.w / SNOW_COLS as f32;
    let rim_col = [174.0, 202.0, 226.0];

    // 1. Frosty ice-blue rim
    for c in 0..SNOW_COLS {
        let depth = snow_depth[c];
        if depth < 1.0 {
            continue;
        }
        let Some(sy) = surface[c] else { continue };
        let u = (c as f32 + 0.5) / SNOW_COLS as f32;
        let x = r.x + u * r.w;
        let base_y = r.y + sy * r.h + 5.0;
        let top_y = base_y - depth;
        fb.draw_line(x, top_y - 2.6, x, base_y + 2.0, rim_col, col_w + 5.0, 1.0);
    }

    // 2. Plush crisp white snow fill
    for c in 0..SNOW_COLS {
        let depth = snow_depth[c];
        if depth < 1.0 {
            continue;
        }
        let Some(sy) = surface[c] else { continue };
        let u = (c as f32 + 0.5) / SNOW_COLS as f32;
        let x = r.x + u * r.w;
        let base_y = r.y + sy * r.h + 4.0;
        let top_y = base_y - depth;
        fb.draw_line(x, top_y, x, base_y, [255.0, 255.0, 255.0], col_w + 2.0, 1.0);
        fb.draw_disc(x, top_y, col_w * 0.78, [255.0, 255.0, 255.0], 1.0);
    }
}

fn ease_in_out(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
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
        .unwrap_or("target/bellify_stinger_audio.wav");
    let audio_only = args.iter().any(|a| a == "--audio-only");
    let stream_stdout = args.iter().any(|a| a == "--stream-bgra");
    let preview_dir = args
        .windows(2)
        .find(|w| w[0] == "--preview-dir")
        .map(|w| w[1].as_str());

    let left_bell_img = RgbaImage::from_png(EMBEDDED_BELL_PNG);
    let right_bell_img = left_bell_img.flipped_horizontal();
    let clapper_img = RgbaImage::from_png(EMBEDDED_CLAPPER_PNG);
    let aspect = left_bell_img.w as f32 / left_bell_img.h as f32;
    let left_surface = left_bell_img.trace_top_surface();
    let right_surface = right_bell_img.trace_top_surface();

    let mut bell_engine = BellifyEngine::new(SAMPLE_RATE);
    let mut synth = PolySynthEngine::new(SAMPLE_RATE);
    let synth_adsr = AdsrParams {
        attack_s: 0.015,
        decay_s: 0.25,
        sustain: 0.55,
        release_s: 0.32,
    };

    let mut fb = if audio_only {
        None
    } else {
        Some(FrameBuf::new())
    };
    let mut all_audio = Vec::with_capacity(TOTAL_FRAMES * SAMPLES_PER_FRAME);

    let mut synth_in = [0.0f32; SAMPLES_PER_FRAME];
    let mut frame_audio = [0.0f32; SAMPLES_PER_FRAME];

    let stdout = io::stdout();
    let mut out_writer = BufWriter::with_capacity(WIDTH * HEIGHT * 4, stdout.lock());

    // Visual physics state (identical to live Bellify VST!)
    let mut flakes = [Snowflake::default(); MAX_FLAKES];
    let mut snow_left = [0.0f32; SNOW_COLS];
    let mut snow_right = [0.0f32; SNOW_COLS];
    let mut swing_angle = 0.0f32;
    let mut swing_vel = 0.0f32;
    let mut clapper_left = 0.0f32;
    let mut clapper_left_vel = 0.0f32;
    let mut clapper_right = 0.0f32;
    let mut clapper_right_vel = 0.0f32;
    let mut clapper_drive_phase = 0.0f32;
    let mut last_ring_count = 0u32;
    let mut spawn_accum = 0.0f32;
    let mut rng = FastRng::new(0x1225_5900_C0DE_BEEF);

    let cx = WIDTH as f32 * 0.5;
    let bell_h = 470.0f32;
    let bell_w = bell_h * aspect; // ~373 px
    let gap = 34.0f32;
    let center_y = 920.0f32;
    let left_center_base = (cx - bell_w * 0.5 - gap * 0.5, center_y);
    let right_center_base = (cx + bell_w * 0.5 + gap * 0.5, center_y);

    let mut ripple_age = 10.0f32;
    let mut ripple_pos = (cx, center_y);

    // Track active synth notes for clean NoteOff in Act 2
    let mut active_synth_notes: Vec<u8> = Vec::new();

    for frame_idx in 0..TOTAL_FRAMES {
        let t = frame_idx as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;
        ripple_age += dt;

        // === 30-Second Musical & Visual Choreography ===
        let mut cfg = BellConfig {
            mix: 1.0,
            decay_s: 2.0,
            sensitivity: 0.68,
            brightness: 0.70,
            quantize_pitch: true,
            character: BellCharacter::HolidayChurch,
            ..BellConfig::default()
        };

        let mut cursor_pos = (cx + 420.0, center_y + 420.0);
        let mut cursor_visible = false;
        let mut cursor_pressed = false;
        let act_label: &str;
        let mode_label: &str;

        // --- ACT 1 (0.0s - 5.5s): Click the Mirrored Bells ---
        if frame_idx < 330 {
            act_label = "CLICK EITHER BELL TO RING";
            mode_label = "HOLIDAY CHURCH";
            cursor_visible = frame_idx >= 12 && frame_idx < 305;

            if frame_idx < 54 {
                let p = ease_in_out((frame_idx as f32 - 12.0) / 42.0);
                cursor_pos = lerp2((cx + 380.0, center_y + 390.0), left_center_base, p);
            } else if frame_idx < 144 {
                if frame_idx == 54 {
                    bell_engine.trigger_midi_note(72, 0.92, &cfg); // C5
                    bell_engine.trigger_midi_note(79, 0.50, &cfg); // G5
                    clapper_left_vel -= 10.5;
                    ripple_age = 0.0;
                    ripple_pos = left_center_base;
                    for _ in 0..16 {
                        spawn_flake(&mut flakes, &mut rng, 1.0);
                    }
                }
                cursor_pressed = frame_idx < 62;
                let p = ease_in_out((frame_idx as f32 - 72.0) / 68.0);
                cursor_pos = lerp2(left_center_base, right_center_base, p);
            } else if frame_idx < 234 {
                if frame_idx == 144 {
                    bell_engine.trigger_midi_note(76, 0.92, &cfg); // E5
                    bell_engine.trigger_midi_note(83, 0.48, &cfg); // B5
                    clapper_right_vel += 10.5;
                    ripple_age = 0.0;
                    ripple_pos = right_center_base;
                    for _ in 0..16 {
                        spawn_flake(&mut flakes, &mut rng, 1.0);
                    }
                }
                cursor_pressed = frame_idx < 152;
                let p = ease_in_out((frame_idx as f32 - 162.0) / 68.0);
                cursor_pos = lerp2(right_center_base, left_center_base, p);
            } else {
                if frame_idx == 234 {
                    bell_engine.trigger_midi_note(79, 0.95, &cfg); // G5
                    bell_engine.trigger_midi_note(84, 0.58, &cfg); // C6
                    clapper_left_vel += 11.0;
                    ripple_age = 0.0;
                    ripple_pos = left_center_base;
                    for _ in 0..18 {
                        spawn_flake(&mut flakes, &mut rng, 1.0);
                    }
                }
                cursor_pressed = frame_idx < 242;
                let p = ease_in_out((frame_idx as f32 - 248.0) / 56.0);
                cursor_pos = lerp2(left_center_base, (cx + 460.0, center_y + 420.0), p);
            }
        }
        // --- ACT 2 (5.5s - 14.5s): Real-Time Audio -> Composite Bells (Mix 0% -> 100%) ---
        else if frame_idx < 870 {
            let local_f = frame_idx - 330;
            mode_label = "HOLIDAY CHURCH  |  STFT ISOLATION";
            if local_f < 156 {
                cfg.mix = 0.0;
                act_label = "DRY SYNTH INPUT (0% BELLIFY)";
            } else if local_f < 336 {
                cfg.mix = ease_in_out((local_f - 156) as f32 / 180.0);
                act_label = "TRANSFORMING AUDIO INTO BELLS...";
            } else {
                cfg.mix = 1.0;
                act_label = "100% COMPOSITE BELLS IN REAL TIME";
            }

            // Carol-of-the-Bells inspired 12-frame (0.2s) synth ostinato + descending bass!
            const MOTIF: [u8; 4] = [71, 70, 71, 67]; // B4, A#4, B4, G4
            const BASS: [u8; 4] = [52, 50, 48, 47]; // E3, D3, C3, B2
            if local_f < 516 && local_f % 15 == 0 {
                let step = local_f / 15;
                for &n in &active_synth_notes {
                    synth.note_off(0, n);
                }
                active_synth_notes.clear();

                let melody_note = MOTIF[step % 4];
                let bass_note = BASS[(step / 4) % 4];
                synth.note_on(0, melody_note, 0.85);
                active_synth_notes.push(melody_note);
                if step % 4 == 0 {
                    synth.note_on(0, bass_note, 0.72);
                    active_synth_notes.push(bass_note);
                    // Add warm fifth harmonic
                    synth.note_on(0, bass_note + 7, 0.55);
                    active_synth_notes.push(bass_note + 7);
                }
            }
            if local_f == 516 {
                for &n in &active_synth_notes {
                    synth.note_off(0, n);
                }
                active_synth_notes.clear();
            }
        }
        // --- ACT 3 (14.5s - 21.0s): Sparkling Silver Chime Holiday Melody ---
        else if frame_idx < 1260 {
            let local_f = frame_idx - 870;
            cfg.character = BellCharacter::SilverChime;
            cfg.decay_s = 1.65;
            cfg.brightness = 0.85;
            cfg.mix = 1.0;
            act_label = "SPARKLING HOLIDAY CHIMES";
            mode_label = "CHARACTER: SILVER CHIME";

            // Shimmering festive arpeggio sequence (every 12 frames = 0.2s)
            const SILVER_SEQ: [(u8, f32); 30] = [
                (76, 0.85), (75, 0.65), (76, 0.78), (72, 0.72), // E5 D#5 E5 C5
                (79, 0.88), (78, 0.68), (79, 0.82), (76, 0.74), // G5 F#5 G5 E5
                (83, 0.92), (81, 0.72), (79, 0.80), (78, 0.70), // B5 A5 G5 F#5
                (76, 0.86), (79, 0.72), (83, 0.84), (88, 0.95), // E5 G5 B5 E6
                (86, 0.84), (84, 0.76), (83, 0.80), (79, 0.72), // D6 C6 B5 G5
                (84, 0.88), (83, 0.74), (81, 0.78), (76, 0.72), // C6 B5 A5 E5
                (79, 0.86), (83, 0.82), (86, 0.88), (88, 0.94), // G5 B5 D6 E6
                (84, 0.90), (79, 0.76),                         // C6 G5
            ];
            if local_f % 12 == 0 {
                let idx = local_f / 12;
                if idx < SILVER_SEQ.len() {
                    let (note, vel) = SILVER_SEQ[idx];
                    bell_engine.trigger_midi_note(note, vel, &cfg);
                    if idx % 4 == 0 {
                        bell_engine.trigger_midi_note(note - 12, vel * 0.55, &cfg);
                    }
                }
            }
        }
        // --- ACT 4 (21.0s - 26.2s): Deep Tubular Carillon Finale ---
        else if frame_idx < 1572 {
            let local_f = frame_idx - 1260;
            cfg.character = BellCharacter::Tubular;
            cfg.decay_s = 3.2;
            cfg.brightness = 0.65;
            cfg.mix = 1.0;
            act_label = "CATHEDRAL CARILLON FINALE";
            mode_label = "CHARACTER: TUBULAR BELLS";

            // Sweeping Christmas major-9 cathedral bell chord roll
            const FINALE: [(usize, u8, f32); 10] = [
                (0, 60, 0.92),   // C4
                (14, 67, 0.85),  // G4
                (28, 72, 0.88),  // C5
                (42, 74, 0.82),  // D5
                (56, 76, 0.90),  // E5
                (72, 79, 0.88),  // G5
                (92, 83, 0.84),  // B5
                (112, 84, 0.96), // C6
                (150, 72, 0.78), // Warm C5 echo
                (164, 79, 0.82), // Warm G5 echo
            ];
            for &(hit_f, note, vel) in &FINALE {
                if local_f == hit_f {
                    bell_engine.trigger_midi_note(note, vel, &cfg);
                }
            }
        }
        // --- ACT 5 (26.2s - 30.0s): Peace & Outro Card ---
        else {
            cfg.character = BellCharacter::Tubular;
            cfg.decay_s = 2.6;
            cfg.mix = 1.0;
            act_label = "";
            mode_label = "";
        }

        // === Step Real Synth + Real BellifyEngine for Exact 800 Samples ===
        for s in &mut synth_in {
            *s = synth.render_sample(Waveform::Saw, synth_adsr, 1_900.0, 0.55);
        }
        bell_engine.process_block(&synth_in, &mut frame_audio, &cfg);
        all_audio.extend_from_slice(&frame_audio);

        // === Update Bell Sway, Sound-Driven Clappers, and Audio-Only Snow ===
        let strike = bell_engine.strike_impulse();
        let sound_level = bell_engine.output_level();
        let ring_count = bell_engine.ring_count_total();

        if ring_count != last_ring_count {
            let delta = ring_count.wrapping_sub(last_ring_count).min(6) as f32;
            last_ring_count = ring_count;
            let dir = if swing_angle >= 0.0 { -1.0 } else { 1.0 };
            swing_vel += dir * (0.42 + strike * 0.65) * (0.6 + 0.14 * delta);

            let clapper_kick = (6.2 + strike * 5.4) * (0.75 + 0.12 * delta);
            let c_dir = if clapper_left >= 0.0 { -1.0 } else { 1.0 };
            clapper_left_vel += c_dir * clapper_kick;
            clapper_right_vel -= c_dir * clapper_kick;
        }

        let sway_accel = -26.0 * swing_angle - 3.4 * swing_vel;
        swing_vel += sway_accel * dt;
        swing_angle = (swing_angle + swing_vel * dt).clamp(-0.22, 0.22);

        if sound_level > 0.012 {
            clapper_drive_phase =
                (clapper_drive_phase + dt * TAU * (2.35 + sound_level * 1.45)) % TAU;
        }
        let drive_wave = clapper_drive_phase.sin();
        let drive_amp = if sound_level > 0.012 {
            sound_level.powf(0.65) * 185.0
        } else {
            0.0
        };
        step_clapper(
            &mut clapper_left,
            &mut clapper_left_vel,
            drive_wave * drive_amp,
            sound_level,
            dt,
        );
        step_clapper(
            &mut clapper_right,
            &mut clapper_right_vel,
            -drive_wave * drive_amp,
            sound_level,
            dt,
        );

        let sway_px = swing_angle * bell_h * 0.16;
        let left_rect = RectF {
            x: left_center_base.0 - bell_w * 0.5 + sway_px,
            y: center_y - bell_h * 0.5,
            w: bell_w,
            h: bell_h,
        };
        let right_rect = RectF {
            x: right_center_base.0 - bell_w * 0.5 - sway_px,
            y: center_y - bell_h * 0.5,
            w: bell_w,
            h: bell_h,
        };

        // Snow spawns ONLY when audio is actively being emitted!
        if sound_level > 0.012 {
            let spawn_rate = sound_level * 74.0 + strike * 26.0;
            spawn_accum += spawn_rate * dt;
            while spawn_accum >= 1.0 {
                spawn_accum -= 1.0;
                spawn_flake(&mut flakes, &mut rng, sound_level);
            }
        } else {
            spawn_accum = 0.0;
        }

        for f in &mut flakes {
            if !f.active {
                continue;
            }
            let wind = (t * 1.05 + f.phase).sin() * 28.0;
            f.x += (f.vx + wind) * dt;
            f.y += f.vy * dt;
            if f.x < -12.0 {
                f.x = WIDTH as f32 + 10.0;
            } else if f.x > WIDTH as f32 + 12.0 {
                f.x = -10.0;
            }

            if try_land_on_bell(f, left_rect, &left_surface, &mut snow_left) {
                f.active = false;
            } else if try_land_on_bell(f, right_rect, &right_surface, &mut snow_right) {
                f.active = false;
            } else if f.y > HEIGHT as f32 + 16.0 {
                f.active = false;
            }
        }
        relax_snow(&mut snow_left, dt);
        relax_snow(&mut snow_right, dt);

        let Some(fb) = fb.as_mut() else {
            continue;
        };

        // === Render 1080x1920 Pure Winter-White Reel Frame ===
        fb.clear_white();

        let slate_dark = [34.0, 46.0, 62.0];
        let slate_mid = [110.0, 128.0, 148.0];
        let ice_accent = [128.0, 174.0, 214.0];

        // Header
        fb.draw_text_centered(cx, 210.0, "BELLIFY", 9, slate_dark, 0.94);
        if !mode_label.is_empty() {
            fb.draw_text_centered(cx, 295.0, mode_label, 3, slate_mid, 0.92);
        }
        if !act_label.is_empty() {
            fb.draw_text_centered(cx, 355.0, act_label, 3, ice_accent, 0.95);
        }

        // Soft ground shadows under both bells
        for r in [left_rect, right_rect] {
            fb.draw_ellipse_filled(
                r.x + r.w * 0.5,
                r.y + r.h + 22.0,
                r.w * 0.38,
                14.0,
                [172.0, 190.0, 210.0],
                0.28,
            );
        }

        // Background snowflakes
        for f in &flakes {
            if f.active && f.shade < 0.45 {
                draw_snowflake(fb, f);
            }
        }

        // Click ring ripple
        if ripple_age < 0.55 {
            let p = ripple_age / 0.55;
            let rr = 40.0 + p * 210.0;
            let a = (1.0 - p) * (1.0 - p) * 0.65;
            fb.draw_circle_ring(ripple_pos.0, ripple_pos.1, rr, ice_accent, 4.0 * (1.0 - p) + 1.2, a);
        }

        // Twin mirrored Inkscape bell bodies
        fb.blit_image(&left_bell_img, left_rect.x, left_rect.y, left_rect.w, left_rect.h, 1.0);
        fb.blit_image(&right_bell_img, right_rect.x, right_rect.y, right_rect.w, right_rect.h, 1.0);

        // Live swinging clappers inside both bell mouths
        for (r, rest_u, swing) in [
            (left_rect, CLAPPER_REST_U_LEFT, clapper_left),
            (right_rect, CLAPPER_REST_U_RIGHT, clapper_right),
        ] {
            let cw = r.w * CLAPPER_W_NORM;
            let ch = r.h * CLAPPER_H_NORM;
            let ccx = r.x + rest_u * r.w + swing * r.w * 0.30;
            let ccy = r.y + CLAPPER_REST_V * r.h - (swing * swing) * r.h * 0.048;
            fb.blit_image(&clapper_img, ccx - cw * 0.5, ccy - ch * 0.5, cw, ch, 1.0);
        }

        // Plush accumulated snowcaps sitting directly on both bells' exact silhouettes!
        draw_snowcap(fb, left_rect, &left_surface, &snow_left);
        draw_snowcap(fb, right_rect, &right_surface, &snow_right);

        // Foreground snowflakes
        for f in &flakes {
            if f.active && f.shade >= 0.45 {
                draw_snowflake(fb, f);
            }
        }

        // Lower-third Mix meter + Live frosted audio waveform (or Outro Card in Act 5!)
        if frame_idx < 1572 {
            // Mix bar
            let bar_w = 640.0;
            let bar_x = cx - bar_w * 0.5;
            let bar_y = 1350.0;
            let mix_pct = (cfg.mix * 100.0).round() as u32;
            let mix_txt = format!("BELLIFY MIX  {:>3}%", mix_pct);
            fb.draw_text_centered(cx, bar_y - 36.0, &mix_txt, 3, slate_mid, 0.90);
            fb.draw_rounded_bar(bar_x, bar_y, bar_w, 16.0, [226.0, 235.0, 244.0], 1.0);
            if cfg.mix > 0.005 {
                fb.draw_rounded_bar(bar_x, bar_y, bar_w * cfg.mix, 16.0, ice_accent, 0.95);
            }

            // Clean live waveform scope
            let sx = 120.0;
            let sy = 1485.0;
            let sw = WIDTH as f32 - 240.0;
            let sh = 120.0;
            let mid_y = sy + sh * 0.5;
            fb.draw_line(sx, mid_y, sx + sw, mid_y, [224.0, 234.0, 244.0], 2.0, 0.8);

            let step = 4usize;
            let count = frame_audio.len() / step;
            let wave_col = [
                lerp(130.0, 56.0, cfg.mix),
                lerp(148.0, 128.0, cfg.mix),
                lerp(168.0, 186.0, cfg.mix),
            ];
            let mut px = sx;
            let mut py = mid_y - frame_audio[0].clamp(-1.0, 1.0) * (sh * 0.46);
            for i in 1..count {
                let nx = sx + (i as f32 / (count - 1) as f32) * sw;
                let ny = mid_y - frame_audio[i * step].clamp(-1.0, 1.0) * (sh * 0.46);
                fb.draw_line(px, py, nx, ny, wave_col, 3.2, 0.92);
                px = nx;
                py = ny;
            }

            fb.draw_text_centered(
                cx,
                1685.0,
                "REAL-TIME SPECTRAL BELL ENGINE   *   RUST VST3 / CLAP",
                2,
                slate_mid,
                0.75,
            );
        } else {
            let outro_a = ease_in_out((frame_idx - 1572) as f32 / 45.0);
            fb.draw_text_centered(cx, 1380.0, "BELLIFY", 10, slate_dark, outro_a);
            fb.draw_text_centered(
                cx,
                1475.0,
                "REAL-TIME COMPOSITE BELLS - VST3 / CLAP",
                3,
                slate_mid,
                outro_a * 0.92,
            );
            fb.draw_text_centered(
                cx,
                1565.0,
                "MERRY CHRISTMAS",
                5,
                ice_accent,
                outro_a * 0.95,
            );
        }

        if cursor_visible {
            fb.draw_cursor(cursor_pos.0, cursor_pos.1, cursor_pressed);
        }

        // Smooth fade in from white & fade out to white
        let fade = if t < 0.55 {
            ease_in_out(t / 0.55)
        } else if t > 29.1 {
            1.0 - ease_in_out((t - 29.1) / 0.9)
        } else {
            1.0
        };
        let bytes = fb.to_bgra_bytes(fade);

        if let Some(dir) = preview_dir {
            if matches!(frame_idx, 90 | 570 | 1080 | 1680) {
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
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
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
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x0E, 0x1F, 0x1F, 0x1F, 0x0E, 0x00],
        _ => [0x00; 7],
    }
}
