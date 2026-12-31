use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use nih_plug_egui::{create_egui_editor, EguiState};

use crate::engine::{ElephantTelemetry, NUM_ECHO_GHOSTS};
use crate::fonts::{JOST_LIGHT_TTF, JOST_MEDIUM_TTF, JOST_REGULAR_TTF};
use crate::neon_render::{
    generate_neon_chassis_rgba, generate_neon_knob_rgba, NeonElephantRenderer, CHASSIS_H,
    CHASSIS_W, KNOB_TEX_SIZE, STAGE_H, STAGE_W,
};
use crate::NeonElephantParams;

pub const WINDOW_WIDTH: u32 = CHASSIS_W as u32; // 860
pub const WINDOW_HEIGHT: u32 = CHASSIS_H as u32; // 520

fn install_neon_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "jost_light".to_owned(),
        Arc::new(FontData::from_static(JOST_LIGHT_TTF)),
    );
    fonts.font_data.insert(
        "jost_regular".to_owned(),
        Arc::new(FontData::from_static(JOST_REGULAR_TTF)),
    );
    fonts.font_data.insert(
        "jost_medium".to_owned(),
        Arc::new(FontData::from_static(JOST_MEDIUM_TTF)),
    );

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "jost_regular".to_owned());
    fonts.families.insert(
        FontFamily::Name("neon_light".into()),
        vec!["jost_light".to_owned(), "jost_regular".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Name("neon_medium".into()),
        vec!["jost_medium".to_owned(), "jost_regular".to_owned()],
    );
    ctx.set_fonts(fonts);
}

#[inline]
fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

#[inline]
fn font_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("neon_medium".into()))
}

fn draw_tracked_text(
    painter: &egui::Painter,
    anchor: Pos2,
    align: Align2,
    text: &str,
    font_id: FontId,
    tracking_px: f32,
    color: Color32,
) {
    if text.is_empty() {
        return;
    }
    let galleys: Vec<_> = text
        .chars()
        .map(|ch| painter.layout_no_wrap(ch.to_string(), font_id.clone(), color))
        .collect();
    let total_w: f32 = galleys.iter().map(|g| g.size().x).sum::<f32>()
        + tracking_px * (galleys.len().saturating_sub(1) as f32);
    let h = galleys.first().map(|g| g.size().y).unwrap_or(0.0);

    let mut x = match align.x() {
        egui::Align::LEFT => anchor.x,
        egui::Align::Center => anchor.x - total_w * 0.5,
        egui::Align::RIGHT => anchor.x - total_w,
    };
    let y = match align.y() {
        egui::Align::TOP => anchor.y,
        egui::Align::Center => anchor.y - h * 0.5,
        egui::Align::BOTTOM => anchor.y - h,
    };

    for g in galleys {
        let w = g.size().x;
        painter.galley(Pos2::new(x, y), g, color);
        x += w + tracking_px;
    }
}

/// Wait-free atomic bridge between the audio thread and the 60 FPS Neon Elephant UI.
pub struct ElephantBridge {
    input_rms: AtomicU32,
    echo_rms: AtomicU32,
    reverb_rms: AtomicU32,
    output_rms: AtomicU32,
    echo_ghosts: [AtomicU32; NUM_ECHO_GHOSTS],
    bloom_energy: AtomicU32,
    ping_seq: AtomicU32,
    ping_x: AtomicU32,
}

impl Default for ElephantBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl ElephantBridge {
    pub fn new() -> Self {
        Self {
            input_rms: AtomicU32::new(0.0f32.to_bits()),
            echo_rms: AtomicU32::new(0.0f32.to_bits()),
            reverb_rms: AtomicU32::new(0.0f32.to_bits()),
            output_rms: AtomicU32::new(0.0f32.to_bits()),
            echo_ghosts: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
            bloom_energy: AtomicU32::new(0.0f32.to_bits()),
            ping_seq: AtomicU32::new(0),
            ping_x: AtomicU32::new(0.5f32.to_bits()),
        }
    }

    pub fn publish(&self, tel: ElephantTelemetry) {
        self.input_rms
            .store(tel.input_rms.to_bits(), Ordering::Relaxed);
        self.echo_rms
            .store(tel.echo_rms.to_bits(), Ordering::Relaxed);
        self.reverb_rms
            .store(tel.reverb_rms.to_bits(), Ordering::Relaxed);
        self.output_rms
            .store(tel.output_rms.to_bits(), Ordering::Relaxed);
        for i in 0..NUM_ECHO_GHOSTS {
            self.echo_ghosts[i].store(tel.echo_ghosts[i].to_bits(), Ordering::Relaxed);
        }
        self.bloom_energy
            .store(tel.bloom_energy.to_bits(), Ordering::Relaxed);
    }

    pub fn read(&self) -> ElephantTelemetry {
        let mut echo_ghosts = [0.0f32; NUM_ECHO_GHOSTS];
        for i in 0..NUM_ECHO_GHOSTS {
            echo_ghosts[i] = f32::from_bits(self.echo_ghosts[i].load(Ordering::Relaxed));
        }
        ElephantTelemetry {
            input_rms: f32::from_bits(self.input_rms.load(Ordering::Relaxed)),
            echo_rms: f32::from_bits(self.echo_rms.load(Ordering::Relaxed)),
            reverb_rms: f32::from_bits(self.reverb_rms.load(Ordering::Relaxed)),
            output_rms: f32::from_bits(self.output_rms.load(Ordering::Relaxed)),
            echo_ghosts,
            bloom_energy: f32::from_bits(self.bloom_energy.load(Ordering::Relaxed)),
        }
    }

    pub fn trigger_ping(&self, norm_x: f32) {
        self.ping_x
            .store(norm_x.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.ping_seq.fetch_add(1, Ordering::Release);
    }

    pub fn ping_seq(&self) -> u32 {
        self.ping_seq.load(Ordering::Acquire)
    }

    pub fn ping_x(&self) -> f32 {
        f32::from_bits(self.ping_x.load(Ordering::Relaxed))
    }
}

struct NeonUiState {
    renderer: NeonElephantRenderer,
    chassis_rgba: Vec<u8>,
    knob_rgba: Vec<u8>,
    chassis_tex: Option<TextureHandle>,
    stage_tex: Option<TextureHandle>,
    knob_tex: Option<TextureHandle>,
    time_s: f32,
    last_time: f64,
    smooth_input: f32,
    smooth_bloom: f32,
    smooth_ghosts: [f32; NUM_ECHO_GHOSTS],
}

impl Default for NeonUiState {
    fn default() -> Self {
        Self {
            renderer: NeonElephantRenderer::new(),
            chassis_rgba: generate_neon_chassis_rgba(),
            knob_rgba: generate_neon_knob_rgba(),
            chassis_tex: None,
            stage_tex: None,
            knob_tex: None,
            time_s: 0.0,
            last_time: 0.0,
            smooth_input: 0.0,
            smooth_bloom: 0.0,
            smooth_ghosts: [0.0; NUM_ECHO_GHOSTS],
        }
    }
}

pub fn create(
    egui_state: Arc<EguiState>,
    params: Arc<NeonElephantParams>,
    bridge: Arc<ElephantBridge>,
) -> Option<Box<dyn Editor>> {
    create_egui_editor(
        egui_state,
        NeonUiState::default(),
        |ctx, state| {
            // Reopen-safe font + GL texture reset whenever Ableton closes/reopens the plugin window
            install_neon_fonts(ctx);
            state.chassis_tex = None;
            state.stage_tex = None;
            state.knob_tex = None;
            state.last_time = 0.0;
        },
        move |ctx, setter, state| {
            ctx.request_repaint();

            let now = ctx.input(|i| i.time);
            let dt = if state.last_time > 0.0 {
                ((now - state.last_time) as f32).clamp(0.001, 0.05)
            } else {
                1.0 / 60.0
            };
            state.last_time = now;
            state.time_s += dt;

            let echo_time_ms = params.echo_time_ms.value();
            let echo_fb = params.echo_feedback.value();
            let echo_mix = params.echo_mix.value();
            let rev_space = params.reverb_space.value();
            let rev_mix = params.reverb_mix.value();
            let tel = bridge.read();

            let atk = 1.0 - (-dt * 20.0).exp();
            let rel = 1.0 - (-dt * 6.5).exp();
            let k_in = if tel.input_rms > state.smooth_input { atk } else { rel };
            state.smooth_input += (tel.input_rms - state.smooth_input) * k_in;
            let k_bl = if tel.bloom_energy > state.smooth_bloom { atk } else { rel * 0.7 };
            state.smooth_bloom += (tel.bloom_energy - state.smooth_bloom) * k_bl;
            for i in 0..NUM_ECHO_GHOSTS {
                let k = if tel.echo_ghosts[i] > state.smooth_ghosts[i] { atk } else { rel };
                state.smooth_ghosts[i] += (tel.echo_ghosts[i] - state.smooth_ghosts[i]) * k;
            }

            if state.chassis_tex.is_none() {
                let img = ColorImage::from_rgba_unmultiplied(
                    [CHASSIS_W, CHASSIS_H],
                    &state.chassis_rgba,
                );
                state.chassis_tex =
                    Some(ctx.load_texture("neon_elephant_chassis", img, TextureOptions::LINEAR));
            }
            if state.knob_tex.is_none() {
                let img = ColorImage::from_rgba_unmultiplied(
                    [KNOB_TEX_SIZE, KNOB_TEX_SIZE],
                    &state.knob_rgba,
                );
                state.knob_tex =
                    Some(ctx.load_texture("neon_elephant_knob", img, TextureOptions::LINEAR));
            }

            state.renderer.render(
                echo_time_ms,
                echo_fb,
                echo_mix,
                rev_space,
                rev_mix,
                state.time_s,
                state.smooth_input,
                &state.smooth_ghosts,
                state.smooth_bloom,
            );
            let stage_img =
                ColorImage::from_rgba_unmultiplied([STAGE_W, STAGE_H], &state.renderer.rgba);
            match &mut state.stage_tex {
                Some(tex) => tex.set(stage_img, TextureOptions::LINEAR),
                None => {
                    state.stage_tex =
                        Some(ctx.load_texture("neon_elephant_stage", stage_img, TextureOptions::LINEAR));
                }
            }

            let frame = egui::Frame::NONE.fill(Color32::from_rgb(218, 218, 214));
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                let full_rect = ui.max_rect();

                // 1. Warm bead-blasted satin-silver anodized aluminum chassis (Concept B)
                {
                    let painter = ui.painter();
                    if let Some(tex) = &state.chassis_tex {
                        painter.image(
                            tex.id(),
                            full_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                }

                let margin_x = 28.0;
                let header_y = 28.0;
                let stage_rect = Rect::from_min_size(
                    Pos2::new(full_rect.left() + margin_x, full_rect.top() + 54.0),
                    Vec2::new(STAGE_W as f32, STAGE_H as f32),
                );

                // 2. Clean Braun / Gallery Header Bar (`NEON ELEPHANT | REVERB & ECHO` ... `RUST VST LAB · VST3 / CLAP`)
                {
                    let painter = ui.painter();
                    let ink_dark = Color32::from_rgb(28, 28, 32);
                    let ink_mid = Color32::from_rgb(56, 56, 62);
                    let ink_sub = Color32::from_rgb(76, 76, 82);

                    draw_tracked_text(
                        painter,
                        Pos2::new(stage_rect.left() + 2.0, header_y),
                        Align2::LEFT_CENTER,
                        "NEON ELEPHANT",
                        font_regular(21.0),
                        1.8,
                        ink_dark,
                    );
                    painter.line_segment(
                        [
                            Pos2::new(stage_rect.left() + 198.0, header_y - 10.0),
                            Pos2::new(stage_rect.left() + 198.0, header_y + 10.0),
                        ],
                        Stroke::new(1.0_f32, Color32::from_rgb(156, 156, 152)),
                    );
                    draw_tracked_text(
                        painter,
                        Pos2::new(stage_rect.left() + 212.0, header_y + 0.5),
                        Align2::LEFT_CENTER,
                        "REVERB & ECHO",
                        font_regular(11.5),
                        0.85,
                        ink_mid,
                    );
                    draw_tracked_text(
                        painter,
                        Pos2::new(stage_rect.right() - 2.0, header_y + 0.5),
                        Align2::RIGHT_CENTER,
                        "RUST VST LAB  ·  VST3 / CLAP",
                        font_regular(10.5),
                        0.65,
                        ink_sub,
                    );
                }

                // 3. Deeply Recessed Smoked-Obsidian Infinity-Mirror Display Bay (click to audition!)
                let stage_resp = ui.allocate_rect(stage_rect, Sense::click());
                if stage_resp.clicked() {
                    if let Some(pos) = stage_resp.interact_pointer_pos() {
                        let nx = ((pos.x - stage_rect.left()) / stage_rect.width()).clamp(0.0, 1.0);
                        bridge.trigger_ping(nx);
                    }
                }
                {
                    let painter = ui.painter();
                    // Subtle CNC-milled bright bottom/right aluminum bevel catch-light around recessed bay
                    painter.rect_stroke(
                        stage_rect.expand(1.5),
                        CornerRadius::same(7),
                        Stroke::new(1.5_f32, Color32::from_rgb(238, 238, 234)),
                        egui::StrokeKind::Outside,
                    );
                    // Crisp dark bezel inset border
                    painter.rect_filled(
                        stage_rect.expand(1.0),
                        CornerRadius::same(6),
                        Color32::from_rgb(18, 18, 22),
                    );
                    if let Some(tex) = &state.stage_tex {
                        painter.image(
                            tex.id(),
                            stage_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    painter.rect_stroke(
                        stage_rect,
                        CornerRadius::same(6),
                        Stroke::new(2.0_f32, Color32::from_rgb(22, 22, 28)),
                        egui::StrokeKind::Inside,
                    );
                }

                // 4. Five Tactile Conical Brushed-Aluminum Rotary Knobs (Concept B exact layout!)
                let knob_y = stage_rect.bottom() + 62.0;
                let cx = full_rect.center().x;
                let spacing = 158.0;

                let time_val = if echo_time_ms >= 1_000.0 {
                    format!("{:.2} s", echo_time_ms / 1_000.0)
                } else {
                    format!("{:.0} ms", echo_time_ms)
                };
                let fb_val = format!("{:.0}%", echo_fb * 100.0);
                let emix_val = format!("{:.0}%", echo_mix * 100.0);
                let space_val = format!("{:.0}%", rev_space * 100.0);
                let rmix_val = format!("{:.0}%", rev_mix * 100.0);

                // Warm luminous pearl-gold / subtle accent pip matching Concept B's refined hairline arcs
                let pip_warm = Color32::from_rgb(255, 244, 220);
                let knob_tex_id = state.knob_tex.as_ref().map(|t| t.id());

                draw_gallery_knob(
                    ui,
                    setter,
                    &params.echo_time_ms,
                    knob_tex_id,
                    Pos2::new(cx - spacing * 2.0, knob_y),
                    pip_warm,
                    "ECHO TIME",
                    &time_val,
                );
                draw_gallery_knob(
                    ui,
                    setter,
                    &params.echo_feedback,
                    knob_tex_id,
                    Pos2::new(cx - spacing, knob_y),
                    pip_warm,
                    "FEEDBACK",
                    &fb_val,
                );
                draw_gallery_knob(
                    ui,
                    setter,
                    &params.echo_mix,
                    knob_tex_id,
                    Pos2::new(cx, knob_y),
                    pip_warm,
                    "ECHO MIX",
                    &emix_val,
                );
                draw_gallery_knob(
                    ui,
                    setter,
                    &params.reverb_space,
                    knob_tex_id,
                    Pos2::new(cx + spacing, knob_y),
                    pip_warm,
                    "SPACE",
                    &space_val,
                );
                draw_gallery_knob(
                    ui,
                    setter,
                    &params.reverb_mix,
                    knob_tex_id,
                    Pos2::new(cx + spacing * 2.0, knob_y),
                    pip_warm,
                    "REVERB MIX",
                    &rmix_val,
                );
            });
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_gallery_knob(
    ui: &mut egui::Ui,
    setter: &ParamSetter,
    param: &FloatParam,
    knob_tex: Option<egui::TextureId>,
    center: Pos2,
    pip_col: Color32,
    title: &str,
    value_label: &str,
) {
    let sprite_size = 86.0f32;
    let knob_r = 29.0f32;
    let hit_rect = Rect::from_center_size(center, Vec2::new(112.0, 96.0));
    let resp = ui.allocate_rect(hit_rect, Sense::click_and_drag());

    if resp.drag_started() {
        setter.begin_set_parameter(param);
    }
    if resp.dragged() {
        let delta = resp.drag_delta();
        let sensitivity = if ui.input(|i| i.modifiers.shift) {
            0.0015
        } else {
            0.0055
        };
        let cur = param.unmodulated_normalized_value();
        let next = (cur + (-delta.y + delta.x * 0.35) * sensitivity).clamp(0.0, 1.0);
        setter.set_parameter_normalized(param, next);
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(param);
    }
    if resp.double_clicked() {
        setter.begin_set_parameter(param);
        setter.set_parameter_normalized(param, param.default_normalized_value());
        setter.end_set_parameter(param);
    }

    let norm = param.unmodulated_normalized_value().clamp(0.0, 1.0);
    let start_ang = -2.356_194_5_f32;
    let end_ang = 2.356_194_5_f32;
    let angle = -PI * 0.5 + start_ang + norm * (end_ang - start_ang);

    let painter = ui.painter();

    // Ultra-refined engraved hairline 270-degree track ring around the conical aluminum knob (Concept B)
    let arc_r = knob_r + 5.8;
    let segs = 40usize;
    let mut arc_pts = Vec::with_capacity(segs + 1);
    for s in 0..=segs {
        let frac = s as f32 / segs as f32;
        let a = -PI * 0.5 + start_ang + frac * (end_ang - start_ang);
        arc_pts.push(center + Vec2::new(a.cos(), a.sin()) * arc_r);
    }
    painter.add(egui::Shape::line(
        arc_pts,
        Stroke::new(1.1_f32, Color32::from_rgb(106, 106, 104)),
    ));

    // Delicate glowing warm-pearl indicator pip right on the hairline track ring at current value!
    let dir = Vec2::new(angle.cos(), angle.sin());
    let pip_pos = center + dir * arc_r;
    painter.circle_filled(
        pip_pos,
        5.2,
        Color32::from_rgba_unmultiplied(255, 224, 170, 68),
    );
    painter.circle_filled(pip_pos, 2.0, pip_col);

    // Photorealistic conical brushed-aluminum & dark-charcoal skirt knob sprite
    if let Some(tex_id) = knob_tex {
        let sprite_center = Pos2::new(center.x, center.y + 1.6);
        let sprite_rect = Rect::from_center_size(sprite_center, Vec2::splat(sprite_size));
        let tint = if resp.hovered() || resp.dragged() {
            Color32::from_rgb(255, 255, 255)
        } else {
            Color32::from_rgb(248, 248, 248)
        };
        painter.image(
            tex_id,
            sprite_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            tint,
        );
    }

    // Precision etched dark indicator line on the satin-silver top cap + warm rim catch
    let p0 = center + dir * 7.5;
    let p1 = center + dir * 20.5;
    painter.line_segment(
        [p0 + Vec2::new(0.6, 0.7), p1 + Vec2::new(0.6, 0.7)],
        Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 130)),
    );
    painter.line_segment([p0, p1], Stroke::new(1.7_f32, Color32::from_rgb(44, 44, 48)));

    // Clean gallery typography stacked below knob (exact Concept B hierarchy!)
    draw_tracked_text(
        painter,
        Pos2::new(center.x, center.y + knob_r + 22.0),
        Align2::CENTER_CENTER,
        title,
        font_medium(10.5),
        0.7,
        Color32::from_rgb(32, 32, 36),
    );
    painter.text(
        Pos2::new(center.x, center.y + knob_r + 38.0),
        Align2::CENTER_CENTER,
        value_label,
        font_regular(11.0),
        Color32::from_rgb(76, 76, 82),
    );
}
