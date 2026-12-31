use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mgba::Key;
use nih_plug::prelude::Editor;
use nih_plug_egui::egui::{
    self, Color32, ColorImage, CornerRadius, Pos2, Rect, Sense, Stroke, TextureHandle,
    TextureOptions, Vec2,
};
use nih_plug_egui::{create_egui_editor, EguiState};

use crate::emulator::{GbaShared, SCREEN_HEIGHT, SCREEN_WIDTH};

/// Exact 3x integer scale of the GBA's 240x160 LCD — pixel-sharp with zero borders or text!
pub const WINDOW_WIDTH: u32 = (SCREEN_WIDTH as u32) * 3; // 720
pub const WINDOW_HEIGHT: u32 = (SCREEN_HEIGHT as u32) * 3; // 480

struct EditorUiState {
    texture: Option<TextureHandle>,
    last_gen: u64,
    local_rgba: Vec<u8>,
    picker_open: Arc<AtomicBool>,
}

impl Default for EditorUiState {
    fn default() -> Self {
        Self {
            texture: None,
            last_gen: 0,
            local_rgba: vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4],
            picker_open: Arc::new(AtomicBool::new(false)),
        }
    }
}

pub fn create(
    egui_state: Arc<EguiState>,
    shared: Arc<GbaShared>,
    persisted_rom_path: Arc<Mutex<String>>,
) -> Option<Box<dyn Editor>> {
    let shared_for_build = Arc::clone(&shared);
    create_egui_editor(
        egui_state,
        EditorUiState::default(),
        move |_ctx, ui_state| {
            // nih_plug_egui reuses EditorUiState across window close/reopen, but each reopen
            // creates a brand-new egui + OpenGL context. Drop the stale TextureHandle and force
            // an immediate upload so reopening the window always renders cleanly!
            ui_state.texture = None;
            ui_state.last_gen = u64::MAX;
            shared_for_build.set_keys(0);
        },
        move |ctx, _setter, ui_state| {
            // Keep repainting smoothly at ~60 Hz so the GBA LCD updates in real time.
            ctx.request_repaint();

            // 1. Handle drag-and-drop .gba ROM files directly onto the window
            let dropped_path: Option<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .find_map(|f| f.path.clone())
            });
            if let Some(path) = dropped_path {
                load_rom_and_persist(&path, &shared, &persisted_rom_path);
            }

            // 2. Fixed standard mGBA keyboard mapping (no remapping, no extra UI clutter):
            //    Arrow Keys = D-Pad, X = A, Z = B, A = L, S = R, Enter = Start, Backspace/Shift = Select
            let keys_mask = ctx.input(|i| read_fixed_gba_keys(i));
            shared.set_keys(keys_mask);

            // 3. Copy latest 240x160 RGBA framebuffer if mGBA produced a new frame
            let rom_loaded = shared.is_rom_loaded();
            if rom_loaded {
                let mut updated = false;
                if let Ok(vid) = shared.video.lock() {
                    if vid.generation != ui_state.last_gen {
                        ui_state.local_rgba.copy_from_slice(&vid.rgba);
                        ui_state.last_gen = vid.generation;
                        updated = true;
                    }
                }
                if updated || ui_state.texture.is_none() {
                    let img = ColorImage::from_rgba_unmultiplied(
                        [SCREEN_WIDTH, SCREEN_HEIGHT],
                        &ui_state.local_rgba,
                    );
                    match &mut ui_state.texture {
                        Some(tex) => tex.set(img, TextureOptions::NEAREST),
                        None => {
                            ui_state.texture =
                                Some(ctx.load_texture("gba_lcd", img, TextureOptions::NEAREST));
                        }
                    }
                }
            }

            // 4. Pure full-bleed clean viewport — ZERO extra text anywhere in the window!
            let frame = egui::Frame::NONE.fill(Color32::from_rgb(10, 12, 16));
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                let rect = ui.max_rect();

                if rom_loaded {
                    if let Some(tex) = &ui_state.texture {
                        // Preserve exact 3:2 GBA aspect ratio, centered cleanly in the window
                        let target_aspect = SCREEN_WIDTH as f32 / SCREEN_HEIGHT as f32;
                        let win_aspect = rect.width() / rect.height().max(1.0);
                        let (w, h) = if win_aspect > target_aspect {
                            (rect.height() * target_aspect, rect.height())
                        } else {
                            (rect.width(), rect.width() / target_aspect)
                        };
                        let screen_rect = Rect::from_center_size(rect.center(), Vec2::new(w, h));
                        ui.painter().image(
                            tex.id(),
                            screen_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }

                    // Subtle icon-only ROM-load button in top-right corner ONLY when hovering that corner
                    let corner_zone = Rect::from_min_size(
                        Pos2::new(rect.right() - 56.0, rect.top() + 8.0),
                        Vec2::new(48.0, 48.0),
                    );
                    let pointer_near = ctx
                        .input(|i| i.pointer.hover_pos())
                        .map(|p| corner_zone.expand(16.0).contains(p))
                        .unwrap_or(false);
                    if pointer_near {
                        let btn_rect = Rect::from_min_size(
                            Pos2::new(rect.right() - 44.0, rect.top() + 10.0),
                            Vec2::new(34.0, 34.0),
                        );
                        let resp = ui.allocate_rect(btn_rect, Sense::click());
                        let bg_alpha = if resp.hovered() { 190 } else { 125 };
                        let painter = ui.painter();
                        painter.rect_filled(
                            btn_rect,
                            CornerRadius::same(7),
                            Color32::from_rgba_unmultiplied(16, 18, 24, bg_alpha),
                        );
                        draw_folder_icon(
                            painter,
                            btn_rect.center(),
                            18.0,
                            Color32::from_rgba_unmultiplied(235, 240, 248, 235),
                        );
                        if resp.clicked() {
                            pick_and_load_rom(
                                &shared,
                                &persisted_rom_path,
                                &ui_state.picker_open,
                            );
                        }
                    }
                } else {
                    // Clean empty-cartridge state: clickable minimal folder icon, ZERO text!
                    let resp = ui.allocate_rect(rect, Sense::click());
                    let pill = Rect::from_center_size(rect.center(), Vec2::new(96.0, 96.0));
                    let hovered = resp.hovered();
                    let painter = ui.painter();
                    painter.rect(
                        pill,
                        CornerRadius::same(18),
                        if hovered {
                            Color32::from_rgb(28, 33, 44)
                        } else {
                            Color32::from_rgb(20, 24, 32)
                        },
                        Stroke::new(
                            1.5_f32,
                            if hovered {
                                Color32::from_rgb(112, 128, 160)
                            } else {
                                Color32::from_rgb(56, 64, 82)
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    draw_folder_icon(
                        painter,
                        pill.center(),
                        38.0,
                        if hovered {
                            Color32::from_rgb(232, 238, 248)
                        } else {
                            Color32::from_rgb(164, 174, 196)
                        },
                    );
                    if resp.clicked() {
                        pick_and_load_rom(
                            &shared,
                            &persisted_rom_path,
                            &ui_state.picker_open,
                        );
                    }
                }
            });
        },
    )
}

fn read_fixed_gba_keys(input: &egui::InputState) -> u32 {
    let mut mask = 0u32;
    if input.key_down(egui::Key::X) {
        mask |= Key::A.mask();
    }
    if input.key_down(egui::Key::Z) {
        mask |= Key::B.mask();
    }
    if input.key_down(egui::Key::A) {
        mask |= Key::L.mask();
    }
    if input.key_down(egui::Key::S) {
        mask |= Key::R.mask();
    }
    if input.key_down(egui::Key::ArrowUp) {
        mask |= Key::Up.mask();
    }
    if input.key_down(egui::Key::ArrowDown) {
        mask |= Key::Down.mask();
    }
    if input.key_down(egui::Key::ArrowLeft) {
        mask |= Key::Left.mask();
    }
    if input.key_down(egui::Key::ArrowRight) {
        mask |= Key::Right.mask();
    }
    if input.key_down(egui::Key::Enter) {
        mask |= Key::Start.mask();
    }
    if input.key_down(egui::Key::Backspace) || input.modifiers.shift {
        mask |= Key::Select.mask();
    }
    mask
}

fn draw_folder_icon(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let w = size;
    let h = size * 0.72;
    let left = center.x - w * 0.5;
    let top = center.y - h * 0.45;

    // Folder tab
    let tab = Rect::from_min_size(Pos2::new(left, top - h * 0.20), Vec2::new(w * 0.42, h * 0.26));
    painter.rect_filled(tab, CornerRadius::same(3), color);

    // Folder body
    let body = Rect::from_min_size(Pos2::new(left, top), Vec2::new(w, h));
    painter.rect_filled(body, CornerRadius::same(4), color);
}

fn pick_and_load_rom(
    shared: &Arc<GbaShared>,
    persisted_rom_path: &Arc<Mutex<String>>,
    picker_open: &Arc<AtomicBool>,
) {
    // Never run a modal NSOpenPanel synchronously inside egui's draw callback!
    // Doing so triggers NSWindowDidResignKeyNotification re-entrantly into baseview while
    // egui-baseview still holds a RefCell::borrow_mut(), causing a panic/abort.
    // Spawning a background thread lets draw_frame() return first, then rfd dispatches
    // NSOpenPanel cleanly onto the main runloop via dispatch2::run_on_main.
    if picker_open
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    let shared = Arc::clone(shared);
    let persisted = Arc::clone(persisted_rom_path);
    let guard = Arc::clone(picker_open);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        let picked = rfd::FileDialog::new()
            .add_filter("Game Boy Advance ROM", &["gba", "GBA", "bin"])
            .pick_file();
        if let Some(path) = picked {
            load_rom_and_persist(&path, &shared, &persisted);
        }
        guard.store(false, Ordering::Release);
    });
}

fn load_rom_and_persist(
    path: &PathBuf,
    shared: &Arc<GbaShared>,
    persisted_rom_path: &Arc<Mutex<String>>,
) {
    if let Ok(mut saved) = persisted_rom_path.lock() {
        *saved = path.to_string_lossy().into_owned();
    }
    shared.request_load_rom(path.clone());
}
