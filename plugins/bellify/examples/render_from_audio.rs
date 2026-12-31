use std::fs::File;
use std::io::{self, BufWriter, Cursor, Write};

use bellify::editor::{
    rendered_bell_alpha, rendered_bell_height_fraction, sync_bell_field, VisualBell,
};
use bellify::engine::{BellCharacter, BellConfig, BellifyEngine, VoiceSnapshot, MAX_BELL_VOICES};

// 9:16 Vertical Reel Ratio (1080x1920 @ 60fps) driven directly by real audio through BellifyEngine!
const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const FPS: usize = 60;
const SAMPLE_RATE: f32 = 44_100.0;
const SAMPLES_PER_FRAME: usize = 44_100 / FPS; // Exact 735 samples/frame @ 44.1 kHz!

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

/// Smooth dry -> Bellify mix automation curve matching the original Ableton slide:
/// - 0.0s .. 2.8s: 0% wet (pure dry stereo intro so the song is instantly recognizable)
/// - 2.8s .. 9.2s: smooth ease-in-out slide from 0% -> 100% PureBell composite bells
/// - 9.2s .. end:  100% pure composite bells!
fn slide_mix_at(t: f32) -> f32 {
    if t <= 2.8 {
        0.0
    } else if t >= 9.2 {
        1.0
    } else {
        ease_in_out((t - 2.8) / (9.2 - 2.8))
    }
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let raw_stereo_path = args.get(1).expect(
        "usage: render_from_audio <stereo_44100_f32le.raw> [--out-wav OUT.wav] [--preview-dir DIR]",
    );
    let out_wav_path = args
        .windows(2)
        .find(|w| w[0] == "--out-wav")
        .map(|w| w[1].as_str());
    let preview_dir = args
        .windows(2)
        .find(|w| w[0] == "--preview-dir")
        .map(|w| w[1].as_str());

    let raw_bytes = std::fs::read(raw_stereo_path)?;
    let interleaved: Vec<f32> = raw_bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    let total_samples = interleaved.len() / 2;
    let total_frames = total_samples / SAMPLES_PER_FRAME;
    let total_dur_s = total_frames as f32 / FPS as f32;

    let bell_img = RgbaImage::from_png(EMBEDDED_BELL_PNG);
    let clapper_img = RgbaImage::from_png(EMBEDDED_CLAPPER_PNG);
    let aspect = bell_img.w as f32 / bell_img.h as f32;

    // Upgraded 2048-pt Phase-Vocoder + PureBell engine tuned for tight vocal & melody tracking!
    let mut bell_engine = BellifyEngine::new(SAMPLE_RATE);
    let wet_cfg = BellConfig {
        mix: 1.0, // Always compute 100% pure wet bells; we crossfade stereo dry -> wet below!
        decay_s: 0.78,
        sensitivity: 0.72,
        brightness: 0.72,
        quantize_pitch: false,
        freq_grouping: 0.36,
        time_grouping: 0.30,
        character: BellCharacter::PureBell,
    };

    let mut fb = FrameBuf::new();
    let mut mono_in = [0.0f32; SAMPLES_PER_FRAME];
    let mut wet_mono = [0.0f32; SAMPLES_PER_FRAME];
    let mut mixed_mono = [0.0f32; SAMPLES_PER_FRAME];
    let mut visual_bells = [VisualBell::default(); MAX_BELL_VOICES];
    let mut rendered_stereo: Vec<f32> = if out_wav_path.is_some() {
        Vec::with_capacity(total_frames * SAMPLES_PER_FRAME * 2)
    } else {
        Vec::new()
    };

    let stdout = io::stdout();
    let mut out_writer = BufWriter::with_capacity(WIDTH * HEIGHT * 4, stdout.lock());

    let canvas_x = 40.0f32;
    let canvas_y = 280.0f32;
    let canvas_w = WIDTH as f32 - 80.0;
    let canvas_h = 1220.0f32;
    let cx = WIDTH as f32 * 0.5;

    let mut dry_sq = 0.0f64;
    let mut dry_n = 0usize;
    let mut wet_sq = 0.0f64;
    let mut wet_n = 0usize;
    let mut active_bells_sum = 0usize;
    let mut active_bells_frames = 0usize;

    for frame_idx in 0..total_frames {
        let t = frame_idx as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;
        let start = frame_idx * SAMPLES_PER_FRAME;

        // Downmix incoming clean stereo frame to mono for BellifyEngine analysis
        for i in 0..SAMPLES_PER_FRAME {
            let l = interleaved[(start + i) * 2];
            let r = interleaved[(start + i) * 2 + 1];
            mono_in[i] = 0.5 * (l + r);
        }

        // Run REAL BellifyEngine (2048-pt Phase-Vocoder + PureBell) on the clean audio!
        bell_engine.process_block(&mono_in, &mut wet_mono, &wet_cfg);

        // Smooth sample-accurate dry (stereo) -> Bellify (PureBell) mix slide
        let mix_start = slide_mix_at(t);
        let mix_end = slide_mix_at(t + dt);
        for i in 0..SAMPLES_PER_FRAME {
            let frac = i as f32 / SAMPLES_PER_FRAME as f32;
            let mix = mix_start + (mix_end - mix_start) * frac;
            let dry_l = interleaved[(start + i) * 2];
            let dry_r = interleaved[(start + i) * 2 + 1];
            // Level-match PureBell wet output to the mastered dry track (~0.21 RMS) so the slide stays punchy
            let wet = (wet_mono[i] * 1.42).tanh();
            let out_l = (dry_l * (1.0 - mix) + wet * mix).clamp(-0.98, 0.98);
            let out_r = (dry_r * (1.0 - mix) + wet * mix).clamp(-0.98, 0.98);
            mixed_mono[i] = 0.5 * (out_l + out_r);
            if out_wav_path.is_some() {
                rendered_stereo.push(out_l);
                rendered_stereo.push(out_r);
            }
            if t < 2.5 {
                dry_sq += (mixed_mono[i] as f64) * (mixed_mono[i] as f64);
                dry_n += 1;
            } else if t >= 9.5 {
                wet_sq += (mixed_mono[i] as f64) * (mixed_mono[i] as f64);
                wet_n += 1;
            }
        }

        // Sync visual golden bells strictly non-overlapping with in-place pulsing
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

        let mix_vis = mix_start;
        // As the mix slides from 0% -> 100%, the golden bells bloom into full presence!
        let bell_vis_gain = mix_vis.powf(0.65);

        fb.clear_white();

        let slate_dark = [34.0, 46.0, 62.0];
        let slate_mid = [120.0, 134.0, 150.0];
        let brass = [168.0, 108.0, 0.0];

        fb.draw_text_centered(cx, 178.0, "BELLIFY", 9, slate_dark, 0.94);

        let mut total_presence = 0.0f32;
        let mut visible_count = 0usize;
        for b in &visual_bells {
            if b.placed && rendered_bell_alpha(b) * bell_vis_gain > 0.008 {
                total_presence += rendered_bell_alpha(b) * bell_vis_gain;
                visible_count += 1;
            }
        }
        if t >= 9.5 {
            active_bells_sum += visible_count;
            active_bells_frames += 1;
        }

        // Subtle resting golden bell silhouette while dry (0% mix) before the slide starts
        if total_presence < 0.12 {
            let idle_alpha = (1.0 - (total_presence / 0.12)).clamp(0.0, 1.0) * 0.11;
            let bh = canvas_h * 0.36;
            let bw = bh * aspect;
            let bx = cx - bw * 0.5;
            let by = canvas_y + canvas_h * 0.50 - bh * 0.5;
            fb.blit_image(&bell_img, bx, by, bw, bh, idle_alpha);
            let cw = bw * CLAPPER_W_NORM;
            let ch = bh * CLAPPER_H_NORM;
            let ccx = bx + CLAPPER_REST_U * bw;
            let ccy = by + CLAPPER_REST_V * bh;
            fb.blit_image(
                &clapper_img,
                ccx - cw * 0.5,
                ccy - ch * 0.5,
                cw,
                ch,
                idle_alpha,
            );
        }

        for b in &visual_bells {
            if !b.placed {
                continue;
            }
            let eff_alpha = rendered_bell_alpha(b) * bell_vis_gain;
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
            fb.blit_image(
                &clapper_img,
                ccx - cw * 0.5,
                ccy - ch * 0.5,
                cw,
                ch,
                eff_alpha,
            );
        }

        // Live waveform of the actual mixed output (dry -> PureBell)
        let sx = 120.0;
        let sy = 1575.0;
        let sw = WIDTH as f32 - 240.0;
        let sh = 104.0;
        let mid_y = sy + sh * 0.5;
        fb.draw_line(sx, mid_y, sx + sw, mid_y, [228.0, 234.0, 242.0], 2.0, 0.8);

        let wave_col = [
            slate_dark[0] + (brass[0] - slate_dark[0]) * mix_vis,
            slate_dark[1] + (brass[1] - slate_dark[1]) * mix_vis,
            slate_dark[2] + (brass[2] - slate_dark[2]) * mix_vis,
        ];
        let step = 4usize;
        let npts = mixed_mono.len() / step;
        let mut px = sx;
        let mut py = mid_y - mixed_mono[0].clamp(-1.0, 1.0) * (sh * 0.45);
        for i in 1..npts {
            let nx = sx + (i as f32 / (npts - 1) as f32) * sw;
            let ny = mid_y - mixed_mono[i * step].clamp(-1.0, 1.0) * (sh * 0.45);
            fb.draw_line(px, py, nx, ny, wave_col, 3.0, 0.82);
            px = nx;
            py = ny;
        }

        // Minimal Mix slider bar right below the waveform so viewers see the live 0% -> 100% slide!
        let bar_x = 250.0;
        let bar_y = 1712.0;
        let bar_w = WIDTH as f32 - 500.0;
        fb.draw_line(bar_x, bar_y, bar_x + bar_w, bar_y, [222.0, 228.0, 236.0], 5.0, 0.9);
        if mix_vis > 0.005 {
            fb.draw_line(
                bar_x,
                bar_y,
                bar_x + bar_w * mix_vis,
                bar_y,
                brass,
                5.0,
                0.92,
            );
        }
        fb.draw_ellipse_filled(
            bar_x + bar_w * mix_vis,
            bar_y,
            9.0,
            9.0,
            brass,
            0.95,
        );
        fb.draw_text_centered(bar_x - 52.0, bar_y, "DRY", 2, slate_mid, 0.85);
        fb.draw_text_centered(bar_x + bar_w + 70.0, bar_y, "BELLS", 2, brass, 0.88);

        // Clean footer
        fb.draw_text_centered(
            cx,
            1778.0,
            "REAL-TIME COMPOSITE BELLS  *  VST3 / CLAP",
            2,
            slate_mid,
            0.84,
        );

        let fade = if t < 0.25 {
            ease_in_out(t / 0.25)
        } else if t > total_dur_s - 0.55 {
            1.0 - ease_in_out((t - (total_dur_s - 0.55)) / 0.55)
        } else {
            1.0
        };
        let bytes = fb.to_bgra_bytes(fade);

        if let Some(dir) = preview_dir {
            let f1 = (FPS as f32 * 1.5) as usize; // Dry intro
            let f2 = (FPS as f32 * 6.2) as usize; // Mid-slide
            let f3 = (FPS as f32 * 12.2) as usize; // Full 100% PureBell
            if frame_idx == f1 || frame_idx == f2 || frame_idx == f3 {
                let path = format!("{dir}/frame_{frame_idx:04}.ppm");
                write_ppm_from_bgra(&path, bytes)?;
            }
        }

        out_writer.write_all(bytes)?;
    }

    out_writer.flush()?;

    if let Some(wav_path) = out_wav_path {
        write_stereo_wav_16bit(wav_path, SAMPLE_RATE as u32, &rendered_stereo)?;
    }

    let dry_rms = (dry_sq / dry_n.max(1) as f64).sqrt();
    let wet_rms = (wet_sq / wet_n.max(1) as f64).sqrt();
    let avg_bells = active_bells_sum as f64 / active_bells_frames.max(1) as f64;
    eprintln!(
        "Streamed {} frames ({:.2}s) | triggers={} | dry_rms={:.3} | wet_rms={:.3} | avg_visible_bells@100%={:.1}",
        total_frames,
        total_dur_s,
        bell_engine.ring_count_total(),
        dry_rms,
        wet_rms,
        avg_bells,
    );
    Ok(())
}

fn write_stereo_wav_16bit(path: &str, sample_rate: u32, stereo: &[f32]) -> io::Result<()> {
    let mut f = BufWriter::new(File::create(path)?);
    let num_channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * num_channels as u32 * (bits_per_sample as u32 / 8);
    let block_align = num_channels * (bits_per_sample / 8);
    let data_bytes = (stereo.len() * 2) as u32;
    let riff_size = 36 + data_bytes;

    f.write_all(b"RIFF")?;
    f.write_all(&riff_size.to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&num_channels.to_le_bytes())?;
    f.write_all(&sample_rate.to_le_bytes())?;
    f.write_all(&byte_rate.to_le_bytes())?;
    f.write_all(&block_align.to_le_bytes())?;
    f.write_all(&bits_per_sample.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;

    for &s in stereo {
        let clamped = s.clamp(-1.0, 1.0);
        let i16_val = (clamped * 32767.0).round() as i16;
        f.write_all(&i16_val.to_le_bytes())?;
    }
    f.flush()
}

fn write_ppm_from_bgra(path: &str, bgra: &[u8]) -> io::Result<()> {
    let mut f = BufWriter::new(File::create(path)?);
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
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '*' => [0x00, 0x0E, 0x1F, 0x1F, 0x1F, 0x0E, 0x00],
        _ => [0x00; 7],
    }
}
