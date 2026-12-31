use std::io::{self, BufWriter, Cursor, Write};

use bellify::editor::{
    rendered_bell_alpha, rendered_bell_height_fraction, sync_bell_field, VisualBell,
};
use bellify::engine::{BellCharacter, BellConfig, BellifyEngine, VoiceSnapshot, MAX_BELL_VOICES};
use dsp_core::write_wav_f32;

// Minimalist 10-second 9:16 explainer clip (1080x1920 @ 60fps, 48 kHz audio)
// Matches `bellify_stinger.mp4` visually frame-for-frame with a few calm, spaced-out golden bells.
const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const FPS: usize = 60;
const DURATION_S: usize = 10;
const TOTAL_FRAMES: usize = FPS * DURATION_S;
const SAMPLE_RATE: f32 = 48_000.0;
const SAMPLES_PER_FRAME: usize = 48_000 / FPS; // Exact 800 samples/frame

const EMBEDDED_BELL_PNG: &[u8] = include_bytes!("../assets/bell.png");
const EMBEDDED_CLAPPER_PNG: &[u8] = include_bytes!("../assets/clapper.png");

const CLAPPER_REST_U: f32 = 53.820_375 / 108.814_756;
const CLAPPER_REST_V: f32 = 113.047_936 / 125.638_386;
const CLAPPER_W_NORM: f32 = 28.911_406 / 108.814_756;
const CLAPPER_H_NORM: f32 = 25.180_900 / 125.638_386;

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
        let mut reader = decoder.read_info().expect("valid PNG");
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
        if opacity <= 0.002 {
            return;
        }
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
        let mut cursor_x = start_x as i32;
        let base_y = start_y as i32;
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

    fn to_bgra_bytes(&mut self, fade: f32) -> &[u8] {
        let f = fade.clamp(0.0, 1.0);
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

fn ease_in_out(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let wav_path = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("target/bellify_explainer_audio.wav");
    let audio_only = args.iter().any(|a| a == "--audio-only");
    let stream_stdout = args.iter().any(|a| a == "--stream-bgra");
    let preview_dir = args
        .windows(2)
        .find(|w| w[0] == "--preview-dir")
        .map(|w| w[1].as_str());

    let bell_img = RgbaImage::from_png(EMBEDDED_BELL_PNG);
    let clapper_img = RgbaImage::from_png(EMBEDDED_CLAPPER_PNG);
    let aspect = bell_img.w as f32 / bell_img.h as f32;

    let mut bell_engine = BellifyEngine::new(SAMPLE_RATE);
    let cfg = BellConfig {
        mix: 1.0,
        decay_s: 2.35,
        sensitivity: 0.72,
        brightness: 0.62,
        quantize_pitch: true,
        character: BellCharacter::HolidayChurch,
        ..BellConfig::default()
    };

    let mut fb = if audio_only {
        None
    } else {
        Some(FrameBuf::new())
    };
    let mut all_audio = Vec::with_capacity(TOTAL_FRAMES * SAMPLES_PER_FRAME);

    let zero_in = [0.0f32; SAMPLES_PER_FRAME];
    let mut frame_audio = [0.0f32; SAMPLES_PER_FRAME];
    let mut visual_bells = [VisualBell::default(); MAX_BELL_VOICES];

    let stdout = io::stdout();
    let mut out_writer = BufWriter::with_capacity(WIDTH * HEIGHT * 4, stdout.lock());

    let canvas_x = 40.0f32;
    let canvas_y = 280.0f32;
    let canvas_w = WIDTH as f32 - 80.0;
    let canvas_h = 1220.0f32;
    let cx = WIDTH as f32 * 0.5;

    // Sparse, calm, voiceover-friendly sequence: just 6 clean golden bells over 10 seconds!
    // (frame_idx, midi_note, velocity)
    const HITS: [(usize, u8, f32); 6] = [
        (24, 52, 0.85),  // 0.4s: Warm low E3 (big grounded bell)
        (114, 67, 0.76), // 1.9s: G4 (medium bell)
        (198, 76, 0.72), // 3.3s: E5 (medium-small bell)
        (276, 83, 0.74), // 4.6s: B5 (little sparkling bell)
        (366, 60, 0.82), // 6.1s: C4 (warm large bell)
        (432, 79, 0.76), // 7.2s: G5 (bright finishing chime)
    ];

    for frame_idx in 0..TOTAL_FRAMES {
        let t = frame_idx as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;

        for &(hit_f, note, vel) in &HITS {
            if frame_idx == hit_f {
                bell_engine.trigger_midi_note(note, vel, &cfg);
            }
        }

        bell_engine.process_block(&zero_in, &mut frame_audio, &cfg);
        // Slightly gentler headroom (~ -4 dB) so it sits cleanly under voiceover
        for s in &mut frame_audio {
            *s *= 0.72;
        }
        all_audio.extend_from_slice(&frame_audio);

        let snaps: [VoiceSnapshot; MAX_BELL_VOICES] =
            std::array::from_fn(|i| bell_engine.voice_snapshot(i));
        let mut no_click = None;
        sync_bell_field(
            &mut visual_bells,
            &snaps,
            aspect,
            canvas_w / canvas_h,
            &mut no_click,
            dt,
        );

        let Some(fb) = fb.as_mut() else {
            continue;
        };

        fb.clear_white();

        let slate_dark = [34.0, 46.0, 62.0];
        let slate_mid = [120.0, 134.0, 150.0];
        let brass = [168.0, 108.0, 0.0];

        fb.draw_text_centered(cx, 178.0, "BELLIFY", 9, slate_dark, 0.94);

        let mut total_presence = 0.0f32;
        for b in &visual_bells {
            if b.placed && rendered_bell_alpha(b) > 0.006 {
                total_presence += rendered_bell_alpha(b);
            }
        }

        if total_presence < 0.01 {
            let idle_alpha = (1.0 - total_presence * 100.0).clamp(0.0, 1.0) * 0.09;
            let bh = canvas_h * 0.36;
            let bw = bh * aspect;
            let bx = cx - bw * 0.5;
            let by = canvas_y + canvas_h * 0.50 - bh * 0.5;
            fb.blit_image(&bell_img, bx, by, bw, bh, idle_alpha);
            let cw = bw * CLAPPER_W_NORM;
            let ch = bh * CLAPPER_H_NORM;
            let ccx = bx + CLAPPER_REST_U * bw;
            let ccy = by + CLAPPER_REST_V * bh;
            fb.blit_image(&clapper_img, ccx - cw * 0.5, ccy - ch * 0.5, cw, ch, idle_alpha);
        }

        for b in &visual_bells {
            if !b.placed {
                continue;
            }
            let eff_alpha = rendered_bell_alpha(b);
            if eff_alpha <= 0.006 {
                continue;
            }
            let bh = rendered_bell_height_fraction(b) * canvas_h;
            let bw = bh * aspect;
            let bx = canvas_x + b.u * canvas_w - bw * 0.5;
            let by = canvas_y + b.v * canvas_h - bh * 0.5;

            fb.draw_ellipse_filled(
                bx + bw * 0.5,
                by + bh + bh * 0.032,
                bw * 0.36,
                (bh * 0.022).clamp(3.0, 14.0),
                [172.0, 184.0, 198.0],
                eff_alpha * 0.16,
            );

            fb.blit_image(&bell_img, bx, by, bw, bh, eff_alpha);

            let cw = bw * CLAPPER_W_NORM;
            let ch = bh * CLAPPER_H_NORM;
            let ccx = bx + CLAPPER_REST_U * bw + b.clapper_pos * bw * 0.15;
            let ccy = by + CLAPPER_REST_V * bh - (b.clapper_pos * b.clapper_pos) * bh * 0.018;
            fb.blit_image(&clapper_img, ccx - cw * 0.5, ccy - ch * 0.5, cw, ch, eff_alpha);
        }

        // Clean matching brass live waveform at bottom
        let sx = 120.0;
        let sy = 1585.0;
        let sw = WIDTH as f32 - 240.0;
        let sh = 104.0;
        let mid_y = sy + sh * 0.5;
        fb.draw_line(sx, mid_y, sx + sw, mid_y, [228.0, 234.0, 242.0], 2.0, 0.8);

        let step = 4usize;
        let npts = frame_audio.len() / step;
        let mut px = sx;
        let mut py = mid_y - frame_audio[0].clamp(-1.0, 1.0) * (sh * 0.45);
        for i in 1..npts {
            let nx = sx + (i as f32 / (npts - 1) as f32) * sw;
            let ny = mid_y - frame_audio[i * step].clamp(-1.0, 1.0) * (sh * 0.45);
            fb.draw_line(px, py, nx, ny, brass, 3.0, 0.78);
            px = nx;
            py = ny;
        }

        fb.draw_text_centered(
            cx,
            1755.0,
            "REAL-TIME COMPOSITE BELLS  *  VST3 / CLAP",
            2,
            slate_mid,
            0.84,
        );

        let fade = if t < 0.30 {
            ease_in_out(t / 0.30)
        } else if t > DURATION_S as f32 - 0.55 {
            1.0 - ease_in_out((t - (DURATION_S as f32 - 0.55)) / 0.55)
        } else {
            1.0
        };
        let bytes = fb.to_bgra_bytes(fade);

        if let Some(dir) = preview_dir {
            if matches!(frame_idx, 150 | 310 | 460) {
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
        eprintln!("Wrote 10s explainer audio -> {wav_path}");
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
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '*' => [0x00, 0x0E, 0x1F, 0x1F, 0x1F, 0x0E, 0x00],
        _ => [0x00; 7],
    }
}
