use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontData, FontDefinitions,
    FontFamily, FontId, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, TextureOptions, Vec2,
};
use nih_plug_egui::{create_egui_editor, EguiState};

use crate::engine::{
    next_geode_seed, GemKind, GeodeRecipe, GeodeTelemetry, MAX_VOICES, NUM_SPIRE_BANDS,
};
use crate::fonts::{JOST_LIGHT_TTF, JOST_MEDIUM_TTF, JOST_REGULAR_TTF};
use crate::geode_render::{
    crystal_icon_points, generate_geode_chassis_rgba, GeodeBake, CHASSIS_H, CHASSIS_W, STAGE_H,
    STAGE_W, STAGE_X, STAGE_Y,
};
use crate::GeodeSynthParams;

pub const WINDOW_WIDTH: u32 = CHASSIS_W as u32;
pub const WINDOW_HEIGHT: u32 = CHASSIS_H as u32;

fn install_geode_fonts(ctx: &egui::Context) {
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
        FontFamily::Name("geode_light".into()),
        vec!["jost_light".to_owned(), "jost_regular".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Name("geode_medium".into()),
        vec!["jost_medium".to_owned(), "jost_regular".to_owned()],
    );
    ctx.set_fonts(fonts);
}

#[inline]
fn font_light(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("geode_light".into()))
}

#[inline]
fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

#[inline]
fn font_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("geode_medium".into()))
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

/// Wait-free atomic bridge between the real-time audio thread and the 60 FPS Geode UI.
pub struct GeodeBridge {
    output_rms: AtomicU32,
    active_voices: AtomicU32,
    glow_energy: AtomicU32,
    pitch_norm: AtomicU32,
    crack_flash: AtomicU32,
    spire_glow: [AtomicU32; NUM_SPIRE_BANDS],
    // UI -> Audio triggers
    crack_seq: AtomicU32,
    audition_seq: AtomicU32,
    audition_x: AtomicU32,
    click_counter: AtomicU64,
}

impl Default for GeodeBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl GeodeBridge {
    pub fn new() -> Self {
        Self {
            output_rms: AtomicU32::new(0.0f32.to_bits()),
            active_voices: AtomicU32::new(0),
            glow_energy: AtomicU32::new(0.0f32.to_bits()),
            pitch_norm: AtomicU32::new(0.5f32.to_bits()),
            crack_flash: AtomicU32::new(0.0f32.to_bits()),
            spire_glow: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
            crack_seq: AtomicU32::new(0),
            audition_seq: AtomicU32::new(0),
            audition_x: AtomicU32::new(0.5f32.to_bits()),
            click_counter: AtomicU64::new(1),
        }
    }

    pub fn publish(&self, tel: GeodeTelemetry) {
        self.output_rms
            .store(tel.output_rms.to_bits(), Ordering::Relaxed);
        self.active_voices
            .store(tel.active_voices, Ordering::Relaxed);
        self.glow_energy
            .store(tel.glow_energy.to_bits(), Ordering::Relaxed);
        self.pitch_norm
            .store(tel.pitch_norm.to_bits(), Ordering::Relaxed);
        self.crack_flash
            .store(tel.crack_flash.to_bits(), Ordering::Relaxed);
        for i in 0..NUM_SPIRE_BANDS {
            self.spire_glow[i].store(tel.spire_glow[i].to_bits(), Ordering::Relaxed);
        }
    }

    pub fn read(&self) -> GeodeTelemetry {
        let mut spire_glow = [0.0f32; NUM_SPIRE_BANDS];
        for i in 0..NUM_SPIRE_BANDS {
            spire_glow[i] = f32::from_bits(self.spire_glow[i].load(Ordering::Relaxed));
        }
        GeodeTelemetry {
            output_rms: f32::from_bits(self.output_rms.load(Ordering::Relaxed)),
            active_voices: self.active_voices.load(Ordering::Relaxed),
            glow_energy: f32::from_bits(self.glow_energy.load(Ordering::Relaxed)),
            pitch_norm: f32::from_bits(self.pitch_norm.load(Ordering::Relaxed)),
            crack_flash: f32::from_bits(self.crack_flash.load(Ordering::Relaxed)),
            spire_glow,
        }
    }

    pub fn request_crack(&self) {
        self.crack_seq.fetch_add(1, Ordering::Release);
    }

    pub fn crack_seq(&self) -> u32 {
        self.crack_seq.load(Ordering::Acquire)
    }

    pub fn request_audition(&self, norm_x: f32) {
        self.audition_x
            .store(norm_x.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.audition_seq.fetch_add(1, Ordering::Release);
    }

    pub fn audition_seq(&self) -> u32 {
        self.audition_seq.load(Ordering::Acquire)
    }

    pub fn audition_x(&self) -> f32 {
        f32::from_bits(self.audition_x.load(Ordering::Relaxed))
    }

    pub fn next_salt(&self) -> u64 {
        let count = self.click_counter.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0xCAFE_BABE);
        nanos ^ count.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }
}

struct EditorState {
    chassis_rgba: Vec<u8>,
    chassis_tex: Option<TextureHandle>,
    stage_tex: Option<TextureHandle>,
    stage_rgba: Vec<u8>,
    bake: Option<GeodeBake>,
    baked_seed: u64,
    crack_anim: f32,
    last_frame: Instant,
    start_time: Instant,
}

impl EditorState {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            chassis_rgba: generate_geode_chassis_rgba(),
            chassis_tex: None,
            stage_tex: None,
            stage_rgba: vec![0u8; STAGE_W * STAGE_H * 4],
            bake: None,
            baked_seed: 0,
            crack_anim: 0.0,
            last_frame: now,
            start_time: now,
        }
    }

    fn ensure_bake(&mut self, recipe: &GeodeRecipe) {
        if self.bake.is_none() || self.baked_seed != recipe.seed {
            self.bake = Some(GeodeBake::generate(recipe));
            self.baked_seed = recipe.seed;
        }
    }
}

/// Roll a fresh seed inside `[1, 999_999_999]` that always switches to a different rainbow gem
/// so every single CRACK feels visually & sonically distinct.
fn roll_fresh_seed(current_seed: i32, current_gem: GemKind, salt: u64) -> i32 {
    let mut candidate = current_seed as u64;
    for attempt in 0..32u64 {
        candidate = next_geode_seed(candidate, salt.wrapping_add(attempt * 7919));
        let bounded = 1 + (candidate % 999_999_998) as i32;
        let recipe = GeodeRecipe::from_seed(bounded as u64);
        if bounded != current_seed && recipe.gem != current_gem {
            return bounded;
        }
    }
    1 + ((current_seed as u64).wrapping_add(137_431) % 999_999_998) as i32
}

fn trigger_crack_action(
    params: &GeodeSynthParams,
    setter: &ParamSetter,
    bridge: &GeodeBridge,
    state: &mut EditorState,
) {
    let cur = params.geode_seed.value();
    let cur_gem = GeodeRecipe::from_seed(cur as u64).gem;
    let new_seed = roll_fresh_seed(cur, cur_gem, bridge.next_salt());

    setter.begin_set_parameter(&params.geode_seed);
    setter.set_parameter(&params.geode_seed, new_seed);
    setter.end_set_parameter(&params.geode_seed);

    bridge.request_crack();
    state.crack_anim = 1.0;
}

pub fn create(
    editor_state: Arc<EguiState>,
    params: Arc<GeodeSynthParams>,
    bridge: Arc<GeodeBridge>,
) -> Option<Box<dyn Editor>> {
    create_egui_editor(
        editor_state,
        EditorState::new(),
        |ctx, state| {
            // Reopen-safe in Ableton: re-install embedded Jost fonts and invalidate GL textures!
            install_geode_fonts(ctx);
            state.chassis_tex = None;
            state.stage_tex = None;
        },
        move |ctx, setter, state| {
            let now = Instant::now();
            let dt = (now - state.last_frame).as_secs_f32().clamp(0.001, 0.05);
            state.last_frame = now;
            let time_s = (now - state.start_time).as_secs_f32();

            if state.crack_anim > 0.0 {
                state.crack_anim = (state.crack_anim - dt * 1.95).max(0.0);
            }

            let seed = params.geode_seed.value() as u64;
            let recipe = GeodeRecipe::from_seed(seed);
            state.ensure_bake(&recipe);

            let tel = bridge.read();
            let effective_crack = state.crack_anim.max(tel.crack_flash);

            if let Some(bake) = &state.bake {
                bake.composite_frame(
                    &mut state.stage_rgba,
                    tel.glow_energy,
                    &tel.spire_glow,
                    effective_crack,
                    time_s,
                );
            }

            // Upload/refresh textures and extract TextureIds before borrowing `state` inside UI closure
            let chassis_tex_id = state
                .chassis_tex
                .get_or_insert_with(|| {
                    let img = ColorImage::from_rgba_unmultiplied(
                        [CHASSIS_W, CHASSIS_H],
                        &state.chassis_rgba,
                    );
                    ctx.load_texture("geode_chassis", img, TextureOptions::LINEAR)
                })
                .id();

            let stage_img =
                ColorImage::from_rgba_unmultiplied([STAGE_W, STAGE_H], &state.stage_rgba);
            let stage_tex_id = match &mut state.stage_tex {
                Some(tex) => {
                    tex.set(stage_img, TextureOptions::LINEAR);
                    tex.id()
                }
                None => state
                    .stage_tex
                    .insert(ctx.load_texture(
                        "geode_stage",
                        stage_img,
                        TextureOptions::LINEAR,
                    ))
                    .id(),
            };

            let panel_frame = egui::Frame::NONE.fill(Color32::from_rgb(208, 207, 202));
            egui::CentralPanel::default()
                .frame(panel_frame)
                .show(ctx, |ui| {
                    let full_rect = Rect::from_min_size(
                        ui.min_rect().min,
                        Vec2::new(CHASSIS_W as f32, CHASSIS_H as f32),
                    );
                    let painter = ui.painter_at(full_rect);

                    // 1. Satin-silver machined aluminum chassis
                    painter.image(
                        chassis_tex_id,
                        full_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );

                    // 2. Top gallery header typography
                    let ink_dark = Color32::from_rgb(36, 37, 39);
                    let ink_mid = Color32::from_rgb(84, 86, 89);
                    let ink_soft = Color32::from_rgb(122, 124, 128);

                    let header_y = full_rect.min.y + 32.0;
                    draw_tracked_text(
                        &painter,
                        Pos2::new(full_rect.min.x + 30.0, header_y),
                        Align2::LEFT_CENTER,
                        "GEODE",
                        font_medium(21.0),
                        2.6,
                        ink_dark,
                    );
                    // Crisp vertical hairline divider
                    painter.line_segment(
                        [
                            Pos2::new(full_rect.min.x + 128.0, header_y - 10.0),
                            Pos2::new(full_rect.min.x + 128.0, header_y + 10.0),
                        ],
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(60, 62, 65, 110)),
                    );
                    draw_tracked_text(
                        &painter,
                        Pos2::new(full_rect.min.x + 141.0, header_y + 0.5),
                        Align2::LEFT_CENTER,
                        "CRYSTAL SYNTH",
                        font_light(13.0),
                        1.4,
                        ink_mid,
                    );
                    draw_tracked_text(
                        &painter,
                        Pos2::new(full_rect.max.x - 30.0, header_y + 0.5),
                        Align2::RIGHT_CENTER,
                        "RUST VST LAB  ·  MIDI VST3 / CLAP",
                        font_regular(10.5),
                        1.1,
                        ink_mid,
                    );

                    // 3. Recessed 3D Obsidian Specimen Chamber
                    let stage_rect = Rect::from_min_size(
                        Pos2::new(
                            full_rect.min.x + STAGE_X as f32,
                            full_rect.min.y + STAGE_Y as f32,
                        ),
                        Vec2::new(STAGE_W as f32, STAGE_H as f32),
                    );
                    painter.image(
                        stage_tex_id,
                        stage_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );

                    // Interactive clicking inside the chamber:
                    // - Click glowing crystal facets -> audition a note!
                    // - Click grey basalt rock base -> crack open a new geode!
                    let stage_resp = ui.interact(
                        stage_rect,
                        ui.id().with("geode_stage_hit"),
                        Sense::click(),
                    );
                    if let Some(pos) = stage_resp.hover_pos() {
                        let nx = (pos.x - stage_rect.min.x) / stage_rect.width();
                        let ny = (pos.y - stage_rect.min.y) / stage_rect.height();
                        let hit = state
                            .bake
                            .as_ref()
                            .map(|b| b.hit_test(nx, ny))
                            .unwrap_or(0);
                        if hit == 1 || hit == 2 {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                    }
                    if stage_resp.clicked() {
                        if let Some(pos) = stage_resp.interact_pointer_pos() {
                            let nx = (pos.x - stage_rect.min.x) / stage_rect.width();
                            let ny = (pos.y - stage_rect.min.y) / stage_rect.height();
                            let hit = state
                                .bake
                                .as_ref()
                                .map(|b| b.hit_test(nx, ny))
                                .unwrap_or(0);
                            if hit == 1 {
                                bridge.request_audition(nx);
                            } else if hit == 2 {
                                trigger_crack_action(&params, setter, &bridge, state);
                            }
                        }
                    }

                    // 4. Bottom Control Deck (strictly zero knobs — ONLY specimen readout & tactile CRACK button)
                    let deck_cy = full_rect.min.y + 492.0;

                    // Bottom-Left: Specimen ID + Rainbow Gem Name + mineral swatch dot
                    let pal = recipe.gem.palette();
                    let gem_dot_col = Color32::from_rgb(
                        (pal.body_tint[0] * 235.0) as u8,
                        (pal.body_tint[1] * 235.0) as u8,
                        (pal.body_tint[2] * 235.0) as u8,
                    );
                    let spec_label = format!("SPECIMEN #{}", recipe.specimen_number);
                    draw_tracked_text(
                        &painter,
                        Pos2::new(full_rect.min.x + 30.0, deck_cy - 10.0),
                        Align2::LEFT_CENTER,
                        &spec_label,
                        font_regular(11.0),
                        1.0,
                        ink_soft,
                    );
                    painter.circle_filled(
                        Pos2::new(full_rect.min.x + 35.0, deck_cy + 10.0),
                        4.0,
                        gem_dot_col,
                    );
                    painter.circle_stroke(
                        Pos2::new(full_rect.min.x + 35.0, deck_cy + 10.0),
                        4.0,
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(20, 20, 22, 85)),
                    );
                    draw_tracked_text(
                        &painter,
                        Pos2::new(full_rect.min.x + 46.0, deck_cy + 10.0),
                        Align2::LEFT_CENTER,
                        recipe.gem.variant_title(),
                        font_medium(12.5),
                        1.2,
                        ink_dark,
                    );

                    // Center: Tactile Machined Pill CRACK Button (matching Concept A!)
                    let btn_w = 148.0;
                    let btn_h = 46.0;
                    let btn_rect = Rect::from_center_size(
                        Pos2::new(full_rect.center().x, deck_cy),
                        Vec2::new(btn_w, btn_h),
                    );
                    let btn_resp = ui.interact(
                        btn_rect,
                        ui.id().with("geode_crack_btn"),
                        Sense::click(),
                    );
                    if btn_resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let pressed = btn_resp.is_pointer_button_down_on();
                    let hovered = btn_resp.hovered();

                    // Outer recessed dark rubberized gasket bezel
                    let bezel_rect = btn_rect.expand(4.0);
                    painter.rect_filled(
                        bezel_rect.translate(Vec2::new(0.0, 1.5)),
                        CornerRadius::same(27),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 85),
                    );
                    painter.rect_filled(
                        bezel_rect,
                        CornerRadius::same(27),
                        Color32::from_rgb(38, 40, 43),
                    );

                    // Inner machined anodized silver pill cap
                    let cap_offset = if pressed { 1.5 } else { 0.0 };
                    let cap_rect = btn_rect.translate(Vec2::new(0.0, cap_offset));
                    let cap_fill = if pressed {
                        Color32::from_rgb(198, 198, 194)
                    } else if hovered {
                        Color32::from_rgb(228, 228, 224)
                    } else {
                        Color32::from_rgb(216, 215, 210)
                    };
                    painter.rect_filled(cap_rect, CornerRadius::same(23), cap_fill);
                    painter.rect_stroke(
                        cap_rect,
                        CornerRadius::same(23),
                        Stroke::new(
                            1.2_f32,
                            if pressed {
                                Color32::from_rgb(142, 142, 138)
                            } else {
                                Color32::from_rgb(245, 245, 242)
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );

                    // Crisp hexagonal crystal glyph inside CRACK button
                    let icon_cx = cap_rect.center().x - 36.0;
                    let icon_cy = cap_rect.center().y;
                    let pts = crystal_icon_points(icon_cx, icon_cy, 8.2);
                    let poly: Vec<Pos2> = pts.iter().map(|&(x, y)| Pos2::new(x, y)).collect();
                    let icon_stroke = Stroke::new(1.3_f32, ink_dark);
                    painter.add(Shape::closed_line(poly.clone(), icon_stroke));
                    painter.line_segment([poly[0], poly[3]], Stroke::new(0.95_f32, ink_mid));
                    painter.line_segment([poly[1], poly[4]], Stroke::new(0.85_f32, ink_soft));

                    draw_tracked_text(
                        &painter,
                        Pos2::new(cap_rect.center().x + 12.0, cap_rect.center().y + 0.5),
                        Align2::CENTER_CENTER,
                        "CRACK",
                        font_medium(14.5),
                        2.0,
                        ink_dark,
                    );

                    if btn_resp.clicked() {
                        trigger_crack_action(&params, setter, &bridge, state);
                    }

                    // Bottom-Right: Active LP Square/Triangle topology + cutoff + polyphony
                    draw_tracked_text(
                        &painter,
                        Pos2::new(full_rect.max.x - 30.0, deck_cy - 10.0),
                        Align2::RIGHT_CENTER,
                        recipe.gem.topology_label(),
                        font_medium(11.5),
                        1.0,
                        ink_dark,
                    );
                    let voice_str = if tel.active_voices > 0 {
                        format!(
                            "{}  ·  {}/{} VOICES",
                            recipe.cutoff_display(),
                            tel.active_voices,
                            MAX_VOICES
                        )
                    } else {
                        format!("{}  ·  {} VOICES", recipe.cutoff_display(), MAX_VOICES)
                    };
                    draw_tracked_text(
                        &painter,
                        Pos2::new(full_rect.max.x - 30.0, deck_cy + 10.0),
                        Align2::RIGHT_CENTER,
                        &voice_str,
                        font_regular(11.0),
                        0.9,
                        ink_mid,
                    );
                });

            // Smooth 60 FPS refresh while MIDI is playing or crack animation is settling
            if state.crack_anim > 0.0 || tel.active_voices > 0 || tel.glow_energy > 0.005 {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(33));
            }
        },
    )
}
