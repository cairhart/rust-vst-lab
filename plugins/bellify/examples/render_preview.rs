use std::io::{self, BufWriter, Cursor, Write};

use bellify::editor::{
    rendered_bell_alpha, rendered_bell_height_fraction, sync_bell_field, VisualBell,
};
use bellify::engine::{BellCharacter, BellConfig, BellifyEngine, VoiceSnapshot, MAX_BELL_VOICES};
use dsp_core::{write_wav_f32, AdsrParams, PolySynthEngine, Waveform};

// Crisp 16-second 9:16 vertical preview video (1080x1920 @ 60fps, synced 48 kHz audio)
const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const FPS: usize = 60;
const DURATION_S: usize = 16;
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
        .unwrap_or("target/bellify_preview_audio.wav");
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
    let mut synth = PolySynthEngine::new(SAMPLE_RATE);
    let synth_adsr = AdsrParams {
        attack_s: 0.012,
        decay_s: 0.20,
        sustain: 0.50,
        release_s: 0.25,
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

    let mut visual_bells = [VisualBell::default(); MAX_BELL_VOICES];
    let mut active_synth_notes: Vec<u8> = Vec::new();

    // Active canvas region inside 1080x1920 vertical frame
    let canvas_x = 40.0f32;
    let canvas_y = 320.0f32;
    let canvas_w = WIDTH as f32 - 80.0;
    let canvas_h = 1140.0f32;
    let cx = WIDTH as f32 * 0.5;

    for frame_idx in 0..TOTAL_FRAMES {
        let t = frame_idx as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;

        let mut cfg = BellConfig {
            mix: 1.0,
            decay_s: 2.2,
            sensitivity: 0.75,
            brightness: 0.72,
            quantize_pitch: true,
            character: BellCharacter::HolidayChurch,
            ..BellConfig::default()
        };

        let subtitle: &str;

        // Act 1 (0.0 - 4.0s): Single huge bass bell -> mid chord -> tiny sparkling high bells!
        if frame_idx < 240 {
            subtitle = "LOW TO HIGH  *  BIG TO LITTLE BELLS";
            const INTRO_HITS: [(usize, u8, f32); 7] = [
                (24, 48, 0.95),  // C3 (deep huge cathedral bell!)
                (80, 60, 0.78),  // C4 (large mid-low)
                (108, 67, 0.72), // G4 (medium)
                (134, 76, 0.68), // E5 (medium-small)
                (160, 84, 0.72), // C6 (little bell)
                (182, 88, 0.65), // E6 (tiny chime)
                (202, 91, 0.70), // G6 (sparkling tiny chime)
            ];
            for &(hit_f, note, vel) in &INTRO_HITS {
                if frame_idx == hit_f {
                    bell_engine.trigger_midi_note(note, vel, &cfg);
                }
            }
        }
        // Act 2 (4.0 - 10.5s): Real-time ascending synth arpeggio fed into STFT Bellify!
        else if frame_idx < 630 {
            let local_f = frame_idx - 240;
            cfg.decay_s = 1.75;
            subtitle = "LIVE FREQUENCY DISTRIBUTION";

            // Ascending + undulating arpeggio spanning C3 -> E6 through Bellify's STFT isolator!
            const ARP: [u8; 24] = [
                48, 55, 60, 64, 67, 71, 72, 76, 79, 83, 84, 88,
                84, 79, 76, 72, 67, 64, 60, 55, 52, 60, 67, 79,
            ];
            if local_f < 360 && local_f % 15 == 0 {
                let step = local_f / 15;
                for &n in &active_synth_notes {
                    synth.note_off(0, n);
                }
                active_synth_notes.clear();
                let note = ARP[step % ARP.len()];
                synth.note_on(0, note, 0.82);
                active_synth_notes.push(note);
                if step % 6 == 0 {
                    let root = if step < 12 { 48 } else { 43 };
                    synth.note_on(0, root, 0.76);
                    active_synth_notes.push(root);
                }
            }
            if local_f == 360 {
                for &n in &active_synth_notes {
                    synth.note_off(0, n);
                }
                active_synth_notes.clear();
            }
        }
        // Act 3 (10.5 - 14.0s): Rich layered Holiday chord + Silver Chime constellation!
        else if frame_idx < 840 {
            let local_f = frame_idx - 630;
            cfg.character = if local_f < 60 {
                BellCharacter::HolidayChurch
            } else {
                BellCharacter::SilverChime
            };
            cfg.decay_s = 2.4;
            subtitle = "CHORD + OVERTONE CONSTELLATION";

            const FINALE: [(usize, u8, f32); 11] = [
                (0, 48, 0.92),  // Deep C3 anchor
                (14, 55, 0.76), // G3
                (28, 64, 0.72), // E4
                (44, 72, 0.78), // C5
                (62, 79, 0.68), // G5
                (76, 83, 0.64), // B5
                (90, 86, 0.70), // D6
                (104, 88, 0.74), // E6
                (120, 91, 0.68), // G6
                (136, 96, 0.72), // C7
                (156, 60, 0.52), // Soft C4 ghost
            ];
            for &(hit_f, note, vel) in &FINALE {
                if local_f == hit_f {
                    bell_engine.trigger_midi_note(note, vel, &cfg);
                }
            }
        }
        // Act 4 (14.0 - 16.0s): Gentle fade back to serene white!
        else {
            cfg.decay_s = 1.6;
            subtitle = "FADING TO SILENCE";
        }

        // Step real DSP
        for s in &mut synth_in {
            *s = synth.render_sample(Waveform::Saw, synth_adsr, 2_200.0, 0.55);
        }
        bell_engine.process_block(&synth_in, &mut frame_audio, &cfg);
        all_audio.extend_from_slice(&frame_audio);

        // Sync visual bells with exact live audio voices (strictly non-overlapping!)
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
        let slate_mid = [118.0, 134.0, 152.0];
        fb.draw_text_centered(cx, 175.0, "BELLIFY", 8, slate_dark, 0.92);
        fb.draw_text_centered(cx, 255.0, subtitle, 3, slate_mid, 0.88);

        let mut total_presence = 0.0f32;
        for b in &visual_bells {
            if b.placed && b.alpha > 0.006 {
                total_presence += b.alpha;
            }
        }

        // Whisper-faint centered resting silhouette ONLY when completely silent
        if total_presence < 0.01 {
            let idle_alpha = (1.0 - total_presence * 100.0).clamp(0.0, 1.0) * 0.09;
            let bh = canvas_h * 0.36;
            let bw = bh * aspect;
            let bx = cx - bw * 0.5;
            let by = canvas_y + canvas_h * 0.52 - bh * 0.5;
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

            // Soft ground shadow scaled to bell size & opacity
            fb.draw_ellipse_filled(
                bx + bw * 0.5,
                by + bh + bh * 0.032,
                bw * 0.36,
                (bh * 0.022).clamp(3.0, 14.0),
                [168.0, 182.0, 198.0],
                eff_alpha * 0.16,
            );

            fb.blit_image(&bell_img, bx, by, bw, bh, eff_alpha);

            let cw = bw * CLAPPER_W_NORM;
            let ch = bh * CLAPPER_H_NORM;
            let ccx = bx + CLAPPER_REST_U * bw + b.clapper_pos * bw * 0.15;
            let ccy = by + CLAPPER_REST_V * bh - (b.clapper_pos * b.clapper_pos) * bh * 0.018;
            fb.blit_image(&clapper_img, ccx - cw * 0.5, ccy - ch * 0.5, cw, ch, eff_alpha);
        }

        // Minimal clean waveform at bottom
        let sx = 120.0;
        let sy = 1580.0;
        let sw = WIDTH as f32 - 240.0;
        let sh = 96.0;
        let mid_y = sy + sh * 0.5;
        fb.draw_line(sx, mid_y, sx + sw, mid_y, [226.0, 232.0, 240.0], 2.0, 0.8);
        let step = 4usize;
        let npts = frame_audio.len() / step;
        let mut px = sx;
        let mut py = mid_y - frame_audio[0].clamp(-1.0, 1.0) * (sh * 0.45);
        for i in 1..npts {
            let nx = sx + (i as f32 / (npts - 1) as f32) * sw;
            let ny = mid_y - frame_audio[i * step].clamp(-1.0, 1.0) * (sh * 0.45);
            fb.draw_line(px, py, nx, ny, [52.0, 66.0, 84.0], 2.8, 0.85);
            px = nx;
            py = ny;
        }

        fb.draw_text_centered(
            cx,
            1745.0,
            "SOUND SIZE + FREQUENCY DISTRIBUTION",
            2,
            slate_mid,
            0.78,
        );

        let fade = if t < 0.35 {
            ease_in_out(t / 0.35)
        } else if t > 15.2 {
            1.0 - ease_in_out((t - 15.2) / 0.8)
        } else {
            1.0
        };
        let bytes = fb.to_bgra_bytes(fade);

        if let Some(dir) = preview_dir {
            if matches!(frame_idx, 55 | 210 | 450 | 740) {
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
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '*' => [0x00, 0x0E, 0x1F, 0x1F, 0x1F, 0x0E, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        _ => [0x00; 7],
    }
}
