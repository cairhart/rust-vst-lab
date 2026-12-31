use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use nih_plug_egui::{create_egui_editor, EguiState};

use crate::engine::{WoolTelemetry, NUM_MODES};
use crate::fonts::{JOST_LIGHT_TTF, JOST_MEDIUM_TTF, JOST_REGULAR_TTF};
use crate::wool_render::{
    generate_linen_chassis_rgba, generate_wooly_knob_rgba, hz_to_grid_u, WoolRenderer, CHASSIS_H,
    CHASSIS_W, FREQ_GRID_HZ, KNOB_TEX_SIZE, STAGE_H, STAGE_W,
};
use crate::WoolFilterParams;

fn install_wooly_fonts(ctx: &egui::Context) {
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
        FontFamily::Name("wooly_light".into()),
        vec!["jost_light".to_owned(), "jost_regular".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Name("wooly_medium".into()),
        vec!["jost_medium".to_owned(), "jost_regular".to_owned()],
    );
    ctx.set_fonts(fonts);
}

#[inline]
fn font_light(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("wooly_light".into()))
}

#[inline]
fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

#[inline]
fn font_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("wooly_medium".into()))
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

pub const WINDOW_WIDTH: u32 = CHASSIS_W as u32; // 840
pub const WINDOW_HEIGHT: u32 = CHASSIS_H as u32; // 486

/// Wait-free atomic bridge between the audio thread and the 60fps Wooly UI.
pub struct WoolBridge {
    mode_amps: [AtomicU32; NUM_MODES],
    input_rms: AtomicU32,
    output_rms: AtomicU32,
    fuzz_level: AtomicU32,
    pluck_seq: AtomicU32,
    pluck_pos: AtomicU32,
}

impl Default for WoolBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl WoolBridge {
    pub fn new() -> Self {
        Self {
            mode_amps: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
            input_rms: AtomicU32::new(0.0f32.to_bits()),
            output_rms: AtomicU32::new(0.0f32.to_bits()),
            fuzz_level: AtomicU32::new(0.0f32.to_bits()),
            pluck_seq: AtomicU32::new(0),
            pluck_pos: AtomicU32::new(0.5f32.to_bits()),
        }
    }

    pub fn publish(&self, tel: WoolTelemetry) {
        for i in 0..NUM_MODES {
            self.mode_amps[i].store(tel.mode_amps[i].to_bits(), Ordering::Relaxed);
        }
        self.input_rms
            .store(tel.input_rms.to_bits(), Ordering::Relaxed);
        self.output_rms
            .store(tel.output_rms.to_bits(), Ordering::Relaxed);
        self.fuzz_level
            .store(tel.fuzz_level.to_bits(), Ordering::Relaxed);
    }

    pub fn read(&self) -> WoolTelemetry {
        let mut mode_amps = [0.0f32; NUM_MODES];
        for i in 0..NUM_MODES {
            mode_amps[i] = f32::from_bits(self.mode_amps[i].load(Ordering::Relaxed));
        }
        WoolTelemetry {
            mode_amps,
            input_rms: f32::from_bits(self.input_rms.load(Ordering::Relaxed)),
            output_rms: f32::from_bits(self.output_rms.load(Ordering::Relaxed)),
            fuzz_level: f32::from_bits(self.fuzz_level.load(Ordering::Relaxed)),
        }
    }

    pub fn trigger_pluck(&self, pos: f32) {
        self.pluck_pos
            .store(pos.clamp(0.1, 0.9).to_bits(), Ordering::Relaxed);
        self.pluck_seq.fetch_add(1, Ordering::Release);
    }

    pub fn pluck_seq(&self) -> u32 {
        self.pluck_seq.load(Ordering::Acquire)
    }

    pub fn pluck_pos(&self) -> f32 {
        f32::from_bits(self.pluck_pos.load(Ordering::Relaxed))
    }
}

struct WoolUiState {
    renderer: WoolRenderer,
    chassis_rgba: Vec<u8>,
    knob_rgba: Vec<u8>,
    chassis_tex: Option<TextureHandle>,
    stage_tex: Option<TextureHandle>,
    knob_tex: Option<TextureHandle>,
    phase: f32,
    smooth_modes: [f32; NUM_MODES],
    smooth_energy: f32,
    pluck_boost: f32,
    pluck_u: f32,
    last_time: f64,
}

impl Default for WoolUiState {
    fn default() -> Self {
        Self {
            renderer: WoolRenderer::new(),
            chassis_rgba: generate_linen_chassis_rgba(),
            knob_rgba: generate_wooly_knob_rgba(),
            chassis_tex: None,
            stage_tex: None,
            knob_tex: None,
            phase: 0.0,
            smooth_modes: [0.0; NUM_MODES],
            smooth_energy: 0.0,
            pluck_boost: 0.0,
            pluck_u: 0.5,
            last_time: 0.0,
        }
    }
}

pub fn create(
    egui_state: Arc<EguiState>,
    params: Arc<WoolFilterParams>,
    bridge: Arc<WoolBridge>,
) -> Option<Box<dyn Editor>> {
    create_egui_editor(
        egui_state,
        WoolUiState::default(),
        |ctx, state| {
            // Reopen-safe font + GL texture reset whenever Ableton closes/reopens the plugin window
            install_wooly_fonts(ctx);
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

            let hp_hz = params.high_pass_hz.value();
            let thickness = params.thickness.value();
            let length = params.length.value();
            let tel = bridge.read();

            // Advance standing-wave harmonic clock
            let speed = 5.2 - length * 1.4 - thickness * 0.8;
            state.phase += dt * speed;
            state.pluck_boost *= (-dt / 0.55).exp();

            let energy_target = tel.output_rms.max(tel.input_rms * 0.75);
            state.smooth_energy +=
                (energy_target - state.smooth_energy) * (1.0 - (-dt * 14.0).exp());
            for i in 0..NUM_MODES {
                let target = tel.mode_amps[i];
                let rate = if target > state.smooth_modes[i] {
                    18.0
                } else {
                    6.5
                };
                state.smooth_modes[i] +=
                    (target - state.smooth_modes[i]) * (1.0 - (-dt * rate).exp());
            }

            // Upload static woven-linen chassis & 3D shaded knob sprite once per window open
            if state.chassis_tex.is_none() {
                let img = ColorImage::from_rgba_unmultiplied(
                    [CHASSIS_W, CHASSIS_H],
                    &state.chassis_rgba,
                );
                state.chassis_tex =
                    Some(ctx.load_texture("wooly_linen_chassis", img, TextureOptions::LINEAR));
            }
            if state.knob_tex.is_none() {
                let img = ColorImage::from_rgba_unmultiplied(
                    [KNOB_TEX_SIZE, KNOB_TEX_SIZE],
                    &state.knob_rgba,
                );
                state.knob_tex =
                    Some(ctx.load_texture("wooly_3d_knob", img, TextureOptions::LINEAR));
            }

            // Render live 2-ply wool yarn over the recessed woven-linen frequency grid
            state.renderer.render(
                hp_hz,
                thickness,
                length,
                state.phase,
                &state.smooth_modes,
                state.smooth_energy,
                state.pluck_boost,
                state.pluck_u,
            );
            let stage_img =
                ColorImage::from_rgba_unmultiplied([STAGE_W, STAGE_H], &state.renderer.rgba);
            match &mut state.stage_tex {
                Some(tex) => tex.set(stage_img, TextureOptions::LINEAR),
                None => {
                    state.stage_tex =
                        Some(ctx.load_texture("wooly_stage", stage_img, TextureOptions::LINEAR));
                }
            }

            let frame = egui::Frame::NONE.fill(Color32::from_rgb(232, 226, 214));
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                let full_rect = ui.max_rect();

                // 1. Woven natural linen background + brushed-aluminum outer bezel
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
                    // Outer brushed-aluminum frame matching the hardware textile enclosure
                    painter.rect_stroke(
                        full_rect,
                        CornerRadius::same(2),
                        Stroke::new(5.0_f32, Color32::from_rgb(196, 194, 188)),
                        egui::StrokeKind::Inside,
                    );
                    painter.rect_stroke(
                        full_rect.shrink(4.5),
                        CornerRadius::same(1),
                        Stroke::new(1.0_f32, Color32::from_rgb(156, 152, 144)),
                        egui::StrokeKind::Inside,
                    );
                }

                let inner = full_rect.shrink(28.0);
                let header_h = 46.0;
                let stage_h = STAGE_H as f32;
                let stage_rect = Rect::from_min_size(
                    Pos2::new(inner.left(), inner.top() + header_h),
                    Vec2::new(inner.width(), stage_h),
                );
                let knobs_rect = Rect::from_min_max(
                    Pos2::new(inner.left(), stage_rect.bottom() + 14.0),
                    Pos2::new(inner.right(), full_rect.bottom() - 16.0),
                );

                // 2. Refined Header (`WOOLY | FUZZY SYNTH FILTER`) + subtle live activity indicator
                {
                    let painter = ui.painter();
                    let header_y = inner.top() + 18.0;
                    let ink_dark = Color32::from_rgb(44, 41, 36);
                    let ink_mid = Color32::from_rgb(98, 93, 85);
                    let ink_light = Color32::from_rgb(142, 136, 126);

                    draw_tracked_text(
                        painter,
                        Pos2::new(inner.left() + 2.0, header_y),
                        Align2::LEFT_CENTER,
                        "WOOLY",
                        font_light(33.0),
                        3.2,
                        ink_dark,
                    );
                    painter.line_segment(
                        [
                            Pos2::new(inner.left() + 132.0, header_y - 12.0),
                            Pos2::new(inner.left() + 132.0, header_y + 12.0),
                        ],
                        Stroke::new(1.0_f32, Color32::from_rgb(184, 177, 165)),
                    );
                    draw_tracked_text(
                        painter,
                        Pos2::new(inner.left() + 146.0, header_y - 6.0),
                        Align2::LEFT_CENTER,
                        "FUZZY SYNTH FILTER",
                        font_medium(12.5),
                        0.8,
                        ink_dark,
                    );
                    draw_tracked_text(
                        painter,
                        Pos2::new(inner.left() + 146.0, header_y + 9.0),
                        Align2::LEFT_CENTER,
                        "RUST VST LAB  ·  2-PLY  ·  VST3 / CLAP",
                        font_regular(9.5),
                        0.65,
                        ink_mid,
                    );

                    // Subtle machined brass audio-input LED on right side of header
                    let dot_center = Pos2::new(inner.right() - 12.0, header_y);
                    let active_glow = (tel.input_rms * 2.2).clamp(0.0, 1.0);
                    painter.circle_filled(
                        dot_center,
                        6.0,
                        Color32::from_rgb(206, 200, 188),
                    );
                    painter.circle_stroke(
                        dot_center,
                        6.0,
                        Stroke::new(1.0_f32, ink_light),
                    );
                    let led_col = Color32::from_rgb(
                        (166.0 + active_glow * 64.0) as u8,
                        (142.0 + active_glow * 46.0) as u8,
                        (98.0 + active_glow * 12.0) as u8,
                    );
                    painter.circle_filled(dot_center, 3.6, led_col);
                }

                // 3. Recessed Woven-Linen Standing-Wave / Filter Stage (interactive: click/drag to pluck!)
                let stage_resp = ui.allocate_rect(stage_rect, Sense::click_and_drag());
                let (u_left, _, u_right, _) = WoolRenderer::string_endpoints_norm(length);
                let x_left = stage_rect.left() + u_left * stage_rect.width();
                let span_px = ((u_right - u_left) * stage_rect.width()).max(1.0);

                if stage_resp.clicked() || stage_resp.drag_started() {
                    if let Some(pos) = stage_resp.interact_pointer_pos() {
                        let u = ((pos.x - x_left) / span_px).clamp(0.12, 0.88);
                        state.pluck_u = u;
                        state.pluck_boost = 1.0;
                        bridge.trigger_pluck(u);
                    }
                }

                {
                    let painter = ui.painter();
                    if let Some(tex) = &state.stage_tex {
                        painter.image(
                            tex.id(),
                            stage_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }

                    // Recessed tray hairline border (subtle shadow top/left, bright catch bottom/right)
                    painter.rect_stroke(
                        stage_rect,
                        CornerRadius::same(4),
                        Stroke::new(1.0_f32, Color32::from_rgb(178, 170, 156)),
                        egui::StrokeKind::Inside,
                    );

                    // Crisp logarithmic frequency labels along the bottom edge of the recessed grid
                    let label_y = stage_rect.bottom() - 13.0;
                    let label_col = Color32::from_rgb(108, 102, 92);
                    for &(hz, label) in &FREQ_GRID_HZ {
                        let gx = stage_rect.left() + hz_to_grid_u(hz) * stage_rect.width();
                        painter.text(
                            Pos2::new(gx, label_y),
                            Align2::CENTER_CENTER,
                            label,
                            font_regular(10.5),
                            label_col,
                        );
                    }
                }

                // 4. Three Tactile Cream-and-Brass Rotary Knobs matching the WOOLY textile aesthetic!
                let knob_y = knobs_rect.center().y - 2.0;
                let cx = knobs_rect.center().x;
                let spacing = 196.0;

                let hp_val = if hp_hz >= 1_000.0 {
                    format!("{:.1} kHz", hp_hz / 1_000.0)
                } else {
                    format!("{:.0} Hz", hp_hz)
                };
                let thick_val = format!("{:.0}%", thickness * 100.0);
                let len_val = format!("{:.0}%", length * 100.0);

                let knob_tex_id = state.knob_tex.as_ref().map(|t| t.id());
                draw_wooly_knob(
                    ui,
                    setter,
                    &params.high_pass_hz,
                    knob_tex_id,
                    Pos2::new(cx - spacing, knob_y),
                    "HIGH PASS",
                    "20 Hz",
                    "4 kHz",
                    &hp_val,
                );
                draw_wooly_knob(
                    ui,
                    setter,
                    &params.thickness,
                    knob_tex_id,
                    Pos2::new(cx, knob_y),
                    "THICKNESS",
                    "FINE",
                    "HEAVY",
                    &thick_val,
                );
                draw_wooly_knob(
                    ui,
                    setter,
                    &params.length,
                    knob_tex_id,
                    Pos2::new(cx + spacing, knob_y),
                    "LENGTH (MIX)",
                    "0%",
                    "100%",
                    &len_val,
                );
            });
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_wooly_knob(
    ui: &mut egui::Ui,
    setter: &ParamSetter,
    param: &FloatParam,
    knob_tex: Option<egui::TextureId>,
    center: Pos2,
    title: &str,
    min_label: &str,
    max_label: &str,
    value_label: &str,
) {
    // Visual outer radius matches r_skirt = 56/160 of the 106px sprite (~37 px skirt, ~28 px domed top!)
    let sprite_size = 104.0f32;
    let knob_r = 36.4f32;
    let hit_rect = Rect::from_center_size(center, Vec2::new(112.0, 102.0));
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
    // Standard 270-degree rotary sweep: -135 deg (7:30) to +135 deg (4:30)
    let start_ang = -2.356_194_5_f32;
    let end_ang = 2.356_194_5_f32;
    let angle = -PI * 0.5 + start_ang + norm * (end_ang - start_ang);

    let painter = ui.painter();
    let ink_dark = Color32::from_rgb(48, 44, 39);
    let ink_muted = Color32::from_rgb(122, 116, 106);

    // Title above knob
    draw_tracked_text(
        painter,
        Pos2::new(center.x, center.y - knob_r - 20.0),
        Align2::CENTER_CENTER,
        title,
        font_medium(12.0),
        0.75,
        ink_dark,
    );

    // Refined continuous thin hairline track arc around the knob (matching reference!)
    let arc_r = knob_r + 5.0;
    let arc_segs = 36usize;
    let mut arc_pts = Vec::with_capacity(arc_segs + 1);
    for s in 0..=arc_segs {
        let frac = s as f32 / arc_segs as f32;
        let a = -PI * 0.5 + start_ang + frac * (end_ang - start_ang);
        arc_pts.push(center + Vec2::new(a.cos(), a.sin()) * arc_r);
    }
    painter.add(egui::Shape::line(
        arc_pts,
        Stroke::new(1.1_f32, Color32::from_rgb(142, 134, 122)),
    ));

    // Delicate minimal radial reference ticks (0%, 25%, 50%, 75%, 100%)
    for t_i in 0..5 {
        let frac = t_i as f32 / 4.0;
        let a = -PI * 0.5 + start_ang + frac * (end_ang - start_ang);
        let dir = Vec2::new(a.cos(), a.sin());
        painter.line_segment(
            [center + dir * (arc_r - 1.5), center + dir * (arc_r + 4.5)],
            Stroke::new(1.1_f32, Color32::from_rgb(132, 124, 112)),
        );
    }

    // Photorealistic 3D shaded matte-cream & brushed-brass knob sprite (offset +2.6px down because sprite cy is -4px for shadow!)
    if let Some(tex_id) = knob_tex {
        let sprite_center = Pos2::new(center.x, center.y + 2.6);
        let sprite_rect = Rect::from_center_size(sprite_center, Vec2::splat(sprite_size));
        let tint = if resp.hovered() || resp.dragged() {
            Color32::from_rgb(255, 254, 250)
        } else {
            Color32::WHITE
        };
        painter.image(
            tex_id,
            sprite_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            tint,
        );
    }

    // Physically milled recessed indicator groove on the matte-cream cap (dark channel + warm rim catch-light!)
    let dir = Vec2::new(angle.cos(), angle.sin());
    let perp = Vec2::new(-dir.y, dir.x);
    let groove_p0 = center + dir * 10.6;
    let groove_p1 = center + dir * 27.0;
    // Catch-light along bottom/right milled lip
    painter.line_segment(
        [
            groove_p0 + Vec2::new(0.8, 0.9) + perp * 0.5,
            groove_p1 + Vec2::new(0.8, 0.9) + perp * 0.5,
        ],
        Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(255, 252, 244, 185)),
    );
    // Soft shadow wall
    painter.line_segment(
        [groove_p0, groove_p1],
        Stroke::new(2.6_f32, Color32::from_rgba_unmultiplied(112, 102, 88, 175)),
    );
    // Crisp dark milled groove center
    painter.line_segment(
        [groove_p0 + dir * 0.6, groove_p1 - dir * 0.6],
        Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(74, 66, 56, 230)),
    );

    // Min / Max tiny endpoint labels + crisp value readout below knob
    painter.text(
        Pos2::new(center.x - knob_r - 12.0, center.y + knob_r - 2.0),
        Align2::RIGHT_CENTER,
        min_label,
        font_regular(9.5),
        ink_muted,
    );
    painter.text(
        Pos2::new(center.x + knob_r + 12.0, center.y + knob_r - 2.0),
        Align2::LEFT_CENTER,
        max_label,
        font_regular(9.5),
        ink_muted,
    );
    painter.text(
        Pos2::new(center.x, center.y + knob_r + 18.0),
        Align2::CENTER_CENTER,
        value_label,
        font_medium(13.0),
        ink_dark,
    );
}
