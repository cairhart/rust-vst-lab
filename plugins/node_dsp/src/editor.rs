use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use dsp_core::{analyze_spectrum, WindowType};
use nih_plug_egui::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};
use parking_lot::Mutex;

use crate::model::{
    NodeCategory, NodeId, NodeKind, PatchGraph, PortKind, StarterPreset, ALL_NODE_KINDS,
};
use crate::runtime::{CompiledPatch, ParamBank, ScopeFrame};

const NODE_WIDTH: f32 = 178.0;
const HEADER_HEIGHT: f32 = 24.0;
const PORT_ROW_HEIGHT: f32 = 20.0;
const PARAM_ROW_HEIGHT: f32 = 22.0;
const PORT_RADIUS: f32 = 6.0;

pub struct UiBridge {
    pub patch_json: Arc<Mutex<String>>,
    pub sample_rate: Arc<AtomicU32>,
    pub param_bank: Mutex<ParamBank>,
    pub patch_tx: Mutex<rtrb::Producer<CompiledPatch>>,
    pub retired_rx: Mutex<rtrb::Consumer<CompiledPatch>>,
    pub scope_rx: Mutex<rtrb::Consumer<ScopeFrame>>,
    pub test_note_held: Arc<AtomicBool>,
}

pub struct EditorUiState {
    pub graph: PatchGraph,
    pub pan: Vec2,
    pub dragging_wire: Option<(NodeId, usize, PortKind)>,
    pub dragging_node: Option<(NodeId, Vec2)>,
    pub selected_node: Option<NodeId>,
    pub status_msg: Option<(String, bool)>,
    pub last_scope: ScopeFrame,
    pub spectrum_bars: Vec<f32>,
    pub dominant_hz: Option<f32>,
    pub selected_preset: StarterPreset,
}

impl EditorUiState {
    pub fn from_bridge(bridge: &UiBridge) -> Self {
        let json = bridge.patch_json.lock().clone();
        let graph = serde_json::from_str::<PatchGraph>(&json).unwrap_or_default();
        Self {
            graph,
            pan: Vec2::new(10.0, 10.0),
            dragging_wire: None,
            dragging_node: None,
            selected_node: None,
            status_msg: Some((
                "Drag output ports (right) to input ports (left). Right-click an input port to disconnect.".into(),
                false,
            )),
            last_scope: ScopeFrame::default(),
            spectrum_bars: vec![0.0; 48],
            dominant_hz: None,
            selected_preset: StarterPreset::MidiSynthFilterLfo,
        }
    }

    pub fn recompile_and_send(&mut self, bridge: &UiBridge) {
        // Persist serialized patch JSON for DAW project save/restore
        if let Ok(json) = serde_json::to_string(&self.graph) {
            *bridge.patch_json.lock() = json;
        }

        let sr = f32::from_bits(bridge.sample_rate.load(Ordering::Relaxed)).max(1.0);
        let compiled = {
            let mut bank = bridge.param_bank.lock();
            bank.sync_from_graph(&self.graph);
            CompiledPatch::compile(&self.graph, sr, &mut bank)
        };

        match compiled {
            Ok(patch) => {
                let mut tx = bridge.patch_tx.lock();
                if tx.push(patch).is_ok() {
                    self.status_msg = Some((
                        format!(
                            "Active: {} nodes, {} wires",
                            self.graph.nodes.len(),
                            self.graph.wires.len()
                        ),
                        false,
                    ));
                }
            }
            Err(err) => {
                self.status_msg = Some((err, true));
            }
        }
    }

    pub fn drain_background(&mut self, bridge: &UiBridge) {
        // Safely drop retired audio patches on the UI thread (never on the audio thread)
        {
            let mut rx = bridge.retired_rx.lock();
            while let Ok(old_patch) = rx.pop() {
                drop(old_patch);
            }
        }

        // Pull latest scope telemetry frame for 60fps waveform + FFT display
        let mut got_new = false;
        {
            let mut rx = bridge.scope_rx.lock();
            while let Ok(frame) = rx.pop() {
                self.last_scope = frame;
                got_new = true;
            }
        }

        if got_new {
            let spec = analyze_spectrum(
                &self.last_scope.samples,
                self.last_scope.sample_rate,
                WindowType::Hann,
            );
            self.dominant_hz = spec.dominant_peak().map(|b| b.freq_hz);

            // Bucket bins into 48 log-spaced bars (40 Hz .. 16 kHz)
            let n_bars = self.spectrum_bars.len();
            let min_log = 40.0f32.ln();
            let max_log = 16_000.0f32.ln();

            for i in 0..n_bars {
                let f0 = (min_log + (max_log - min_log) * (i as f32 / n_bars as f32)).exp();
                let f1 = (min_log + (max_log - min_log) * ((i + 1) as f32 / n_bars as f32)).exp();
                let mut peak_db = -80.0f32;
                for bin in &spec.bins {
                    if bin.freq_hz >= f0 && bin.freq_hz <= f1 {
                        peak_db = peak_db.max(bin.magnitude_db);
                    }
                }
                let norm = ((peak_db + 72.0) / 72.0).clamp(0.0, 1.0);
                // Smooth bar decay visually
                self.spectrum_bars[i] = self.spectrum_bars[i] * 0.65 + norm * 0.35;
            }
        }
    }
}

pub fn draw_editor(ctx: &egui::Context, state: &mut EditorUiState, bridge: &UiBridge) {
    state.drain_background(bridge);
    ctx.request_repaint();

    // Dark studio theme
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = Color32::from_rgb(20, 22, 28);
    visuals.panel_fill = Color32::from_rgb(24, 26, 33);
    ctx.set_visuals(visuals);

    let mut graph_changed = false;

    // === Top Toolbar ===
    egui::TopBottomPanel::top("toolbar")
        .exact_height(38.0)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.strong(
                    egui::RichText::new("NodeDSP")
                        .color(Color32::from_rgb(130, 210, 255))
                        .size(16.0),
                );
                ui.separator();

                ui.label("Preset:");
                for &preset in StarterPreset::ALL {
                    let selected = state.selected_preset == preset;
                    if ui.selectable_label(selected, preset.name()).clicked() {
                        state.selected_preset = preset;
                        state.graph = PatchGraph::from_preset(preset);
                        state.pan = Vec2::new(10.0, 10.0);
                        state.selected_node = None;
                        state.dragging_wire = None;
                        graph_changed = true;
                    }
                }

                ui.separator();

                // One-click audition button (sends C major chord even without a MIDI keyboard)
                let chord_btn = ui.button(
                    egui::RichText::new("Hold Test Chord")
                        .color(Color32::from_rgb(255, 220, 120)),
                );
                let held = chord_btn.is_pointer_button_down_on();
                bridge.test_note_held.store(held, Ordering::Relaxed);

                if ui.button("Reset Pan").clicked() {
                    state.pan = Vec2::new(10.0, 10.0);
                }

                if ui.button("Clear").clicked() {
                    let mut g = PatchGraph::empty();
                    let audio_in = g.add_node(NodeKind::AudioIn, [40.0, 120.0]);
                    let out = g.add_node(NodeKind::AudioOut, [520.0, 120.0]);
                    let _ = g.connect(audio_in, 0, out, 0);
                    state.graph = g;
                    state.selected_node = None;
                    graph_changed = true;
                }
            });
        });

    // === Bottom Live Scope & FFT Dock ===
    egui::TopBottomPanel::bottom("scope_dock")
        .exact_height(140.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some((msg, is_err)) = &state.status_msg {
                    let col = if *is_err {
                        Color32::from_rgb(255, 110, 110)
                    } else {
                        Color32::from_rgb(170, 180, 195)
                    };
                    ui.label(egui::RichText::new(msg).color(col).size(11.5));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dom = state
                        .dominant_hz
                        .map(|h| format!("{h:.1} Hz"))
                        .unwrap_or_else(|| "-".into());
                    ui.label(
                        egui::RichText::new(format!(
                            "Peak: {:.3}  |  RMS: {:.1} dB  |  Dom: {}",
                            state.last_scope.peak, state.last_scope.rms_db, dom
                        ))
                        .monospace()
                        .size(11.5)
                        .color(Color32::from_rgb(160, 225, 190)),
                    );
                });
            });

            ui.separator();

            let avail = ui.available_size();
            let half_w = (avail.x - 10.0).max(80.0) * 0.5;
            let h = (avail.y - 4.0).max(60.0);

            ui.horizontal(|ui| {
                draw_waveform_scope(ui, Vec2::new(half_w, h), &state.last_scope.samples);
                ui.add_space(6.0);
                draw_spectrum_scope(ui, Vec2::new(half_w, h), &state.spectrum_bars);
            });
        });

    // === Left Node Palette ===
    egui::SidePanel::left("palette")
        .exact_width(156.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Add Node")
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.add_space(4.0);

                // Legend for typed sockets
                ui.horizontal(|ui| {
                    ui.colored_label(port_color(PortKind::Audio), "● Audio");
                    ui.colored_label(port_color(PortKind::Spectrum), "● Freq");
                    ui.colored_label(port_color(PortKind::Control), "● Mod");
                });
                ui.separator();

                let categories = [
                    (NodeCategory::Source, "Sources"),
                    (NodeCategory::NoiseEntropy, "Noise & Entropy"),
                    (NodeCategory::Modulation, "Modulators"),
                    (NodeCategory::TimeDsp, "Time DSP"),
                    (NodeCategory::Spectral, "Frequency (STFT)"),
                    (NodeCategory::OutputProbe, "Output & Probes"),
                ];

                for (cat, label) in categories {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(label)
                            .strong()
                            .size(11.5)
                            .color(category_color(cat)),
                    );
                    for &kind in ALL_NODE_KINDS {
                        if kind.category() == cat {
                            let btn = egui::Button::new(
                                egui::RichText::new(kind.title()).size(11.5),
                            )
                            .min_size(Vec2::new(138.0, 21.0));
                            if ui.add(btn).clicked() {
                                let count = state.graph.nodes.len() as f32;
                                let x = -state.pan.x + 260.0 + (count % 5.0) * 28.0;
                                let y = -state.pan.y + 90.0 + (count % 4.0) * 28.0;
                                let id = state.graph.add_node(kind, [x, y]);
                                state.selected_node = Some(id);
                                graph_changed = true;
                            }
                        }
                    }
                }
            });
        });

    // === Main Interactive Node-and-Wire Canvas ===
    egui::CentralPanel::default().show(ctx, |ui| {
        let canvas_rect = ui.available_rect_before_wrap();
        let canvas_resp = ui.allocate_rect(canvas_rect, Sense::click_and_drag());
        let painter = ui.painter_at(canvas_rect);

        // Background + subtle dot grid
        painter.rect_filled(canvas_rect, CornerRadius::ZERO, Color32::from_rgb(16, 18, 24));
        draw_dot_grid(&painter, canvas_rect, state.pan);

        // Pan canvas when dragging empty background
        if canvas_resp.dragged()
            && state.dragging_node.is_none()
            && state.dragging_wire.is_none()
        {
            state.pan += canvas_resp.drag_delta();
        }

        // Precompute screen-space rects & port positions for every node
        let mut out_port_pos: HashMap<(NodeId, usize), (Pos2, PortKind)> = HashMap::new();
        let mut in_port_pos: HashMap<(NodeId, usize), (Pos2, PortKind)> = HashMap::new();
        let mut node_rects: HashMap<NodeId, Rect> = HashMap::new();

        for node in &state.graph.nodes {
            let origin = canvas_rect.min + state.pan + Vec2::new(node.pos[0], node.pos[1]);
            let port_rows = node.kind.inputs().len().max(node.kind.outputs().len());
            let param_rows = node.kind.params().len();
            let height = HEADER_HEIGHT
                + 8.0
                + (port_rows as f32) * PORT_ROW_HEIGHT
                + (param_rows as f32) * PARAM_ROW_HEIGHT
                + 8.0;
            let rect = Rect::from_min_size(origin, Vec2::new(NODE_WIDTH, height));
            node_rects.insert(node.id, rect);

            let ports_top = rect.min.y + HEADER_HEIGHT + 12.0;
            for (i, p) in node.kind.inputs().iter().enumerate() {
                let pos = Pos2::new(rect.min.x, ports_top + i as f32 * PORT_ROW_HEIGHT);
                in_port_pos.insert((node.id, i), (pos, p.kind));
            }
            for (i, p) in node.kind.outputs().iter().enumerate() {
                let pos = Pos2::new(rect.max.x, ports_top + i as f32 * PORT_ROW_HEIGHT);
                out_port_pos.insert((node.id, i), (pos, p.kind));
            }
        }

        // 1. Draw existing Bezier wires underneath nodes
        for wire in &state.graph.wires {
            if let (Some(&(p0, kind)), Some(&(p1, _))) = (
                out_port_pos.get(&(wire.from_node, wire.from_port)),
                in_port_pos.get(&(wire.to_node, wire.to_port)),
            ) {
                draw_bezier_wire(&painter, p0, p1, port_color(kind), 2.5);
            }
        }

        // 2. Draw nodes, headers, sockets, and inline sliders
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let pointer_released = ctx.input(|i| i.pointer.any_released());
        let mut node_to_delete: Option<NodeId> = None;
        let mut wire_to_disconnect: Option<(NodeId, usize)> = None;
        let mut wire_to_connect: Option<(NodeId, usize, NodeId, usize)> = None;

        for idx in 0..state.graph.nodes.len() {
            let node_id = state.graph.nodes[idx].id;
            let kind = state.graph.nodes[idx].kind;
            let rect = node_rects[&node_id];
            let is_selected = state.selected_node == Some(node_id);

            // Node shadow + body
            let body_fill = Color32::from_rgb(31, 34, 44);
            let border = if is_selected {
                Stroke::new(1.8, Color32::from_rgb(130, 210, 255))
            } else {
                Stroke::new(1.0, Color32::from_rgb(62, 68, 86))
            };
            painter.rect_filled(rect, CornerRadius::same(6), body_fill);
            painter.rect_stroke(rect, CornerRadius::same(6), border, StrokeKind::Inside);

            // Header bar
            let header_rect = Rect::from_min_size(rect.min, Vec2::new(NODE_WIDTH, HEADER_HEIGHT));
            painter.rect_filled(
                header_rect,
                CornerRadius {
                    nw: 6,
                    ne: 6,
                    sw: 0,
                    se: 0,
                },
                category_color(kind.category()),
            );
            painter.text(
                header_rect.min + Vec2::new(8.0, HEADER_HEIGHT * 0.5),
                Align2::LEFT_CENTER,
                kind.title(),
                FontId::proportional(12.0),
                Color32::from_rgb(14, 16, 20),
            );

            // Header drag handle
            let drag_rect = Rect::from_min_max(
                header_rect.min,
                Pos2::new(header_rect.max.x - 22.0, header_rect.max.y),
            );
            let header_resp = ui.interact(
                drag_rect,
                ui.id().with(("node_hdr", node_id)),
                Sense::click_and_drag(),
            );
            if header_resp.clicked() || header_resp.drag_started() {
                state.selected_node = Some(node_id);
            }
            if header_resp.drag_started() {
                if let Some(p) = pointer_pos {
                    let node_origin = canvas_rect.min
                        + state.pan
                        + Vec2::new(
                            state.graph.nodes[idx].pos[0],
                            state.graph.nodes[idx].pos[1],
                        );
                    state.dragging_node = Some((node_id, p - node_origin));
                }
            }
            if let Some((drag_id, offset)) = state.dragging_node {
                if drag_id == node_id {
                    if let Some(p) = pointer_pos {
                        let new_pos = p - offset - canvas_rect.min - state.pan;
                        state.graph.nodes[idx].pos = [new_pos.x, new_pos.y];
                    }
                    if pointer_released {
                        state.dragging_node = None;
                        if let Ok(json) = serde_json::to_string(&state.graph) {
                            *bridge.patch_json.lock() = json;
                        }
                    }
                }
            }

            // Close / delete button on node header
            let close_rect = Rect::from_min_size(
                Pos2::new(header_rect.max.x - 20.0, header_rect.min.y + 3.0),
                Vec2::new(16.0, 18.0),
            );
            let close_resp = ui.interact(
                close_rect,
                ui.id().with(("node_del", node_id)),
                Sense::click(),
            );
            painter.text(
                close_rect.center(),
                Align2::CENTER_CENTER,
                "×",
                FontId::proportional(14.0),
                if close_resp.hovered() {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(25, 25, 30)
                },
            );
            if close_resp.clicked() {
                node_to_delete = Some(node_id);
            }

            // Input ports (left edge)
            for (p_idx, p_desc) in kind.inputs().iter().enumerate() {
                let (pos, p_kind) = in_port_pos[&(node_id, p_idx)];
                let hit = Rect::from_center_size(pos, Vec2::splat(PORT_RADIUS * 3.0));
                let resp = ui.interact(
                    hit,
                    ui.id().with(("in_port", node_id, p_idx)),
                    Sense::click(),
                );

                let compatible = state
                    .dragging_wire
                    .map(|(_, _, src_k)| src_k.can_connect_to(p_kind))
                    .unwrap_or(false);
                let fill = port_color(p_kind);
                let r = if resp.hovered() && compatible {
                    PORT_RADIUS + 2.5
                } else {
                    PORT_RADIUS
                };
                painter.circle_filled(pos, r, fill);
                painter.circle_stroke(pos, r, Stroke::new(1.2, Color32::from_rgb(15, 17, 22)));
                painter.text(
                    pos + Vec2::new(10.0, 0.0),
                    Align2::LEFT_CENTER,
                    p_desc.name,
                    FontId::proportional(10.5),
                    Color32::from_rgb(210, 215, 225),
                );

                if resp.secondary_clicked() || (resp.clicked() && state.dragging_wire.is_none()) {
                    wire_to_disconnect = Some((node_id, p_idx));
                }

                // Complete drag-to-connect if pointer released over this input socket
                if pointer_released {
                    if let (Some((src_node, src_port, src_kind)), Some(p)) =
                        (state.dragging_wire, pointer_pos)
                    {
                        if hit.expand(6.0).contains(p) && src_kind.can_connect_to(p_kind) {
                            wire_to_connect = Some((src_node, src_port, node_id, p_idx));
                        }
                    }
                }
            }

            // Output ports (right edge)
            for (p_idx, p_desc) in kind.outputs().iter().enumerate() {
                let (pos, p_kind) = out_port_pos[&(node_id, p_idx)];
                let hit = Rect::from_center_size(pos, Vec2::splat(PORT_RADIUS * 3.0));
                let resp = ui.interact(
                    hit,
                    ui.id().with(("out_port", node_id, p_idx)),
                    Sense::click_and_drag(),
                );
                let fill = port_color(p_kind);
                let r = if resp.hovered() {
                    PORT_RADIUS + 2.0
                } else {
                    PORT_RADIUS
                };
                painter.circle_filled(pos, r, fill);
                painter.circle_stroke(pos, r, Stroke::new(1.2, Color32::from_rgb(15, 17, 22)));
                painter.text(
                    pos - Vec2::new(10.0, 0.0),
                    Align2::RIGHT_CENTER,
                    p_desc.name,
                    FontId::proportional(10.5),
                    Color32::from_rgb(210, 215, 225),
                );

                if resp.drag_started() {
                    state.dragging_wire = Some((node_id, p_idx, p_kind));
                }
            }

            // Inline parameter controls inside the node body
            let port_rows = kind.inputs().len().max(kind.outputs().len());
            let params_top =
                rect.min.y + HEADER_HEIGHT + 8.0 + (port_rows as f32) * PORT_ROW_HEIGHT;
            let params_rect = Rect::from_min_max(
                Pos2::new(rect.min.x + 8.0, params_top),
                Pos2::new(rect.max.x - 8.0, rect.max.y - 4.0),
            );

            if !kind.params().is_empty() && canvas_rect.intersects(params_rect) {
                let mut child_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(params_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                child_ui.set_clip_rect(params_rect.intersect(canvas_rect));

                for (p_idx, p_desc) in kind.params().iter().enumerate() {
                    let mut val = state.graph.nodes[idx]
                        .params
                        .get(p_idx)
                        .copied()
                        .unwrap_or(p_desc.default);
                    let mut changed = false;

                    child_ui.horizontal(|ui| {
                        ui.spacing_mut().slider_width = 78.0;
                        if let Some(choices) = p_desc.choices {
                            let cur = (val.round() as usize).min(choices.len().saturating_sub(1));
                            ui.label(egui::RichText::new(p_desc.name).size(10.5));
                            if ui
                                .small_button(egui::RichText::new(choices[cur]).size(10.5))
                                .clicked()
                            {
                                val = ((cur + 1) % choices.len()) as f32;
                                changed = true;
                            }
                        } else {
                            let resp = ui.add(
                                egui::Slider::new(&mut val, p_desc.min..=p_desc.max)
                                    .text(egui::RichText::new(p_desc.name).size(10.0))
                                    .max_decimals(2),
                            );
                            if resp.changed() {
                                changed = true;
                            }
                        }
                    });

                    if changed {
                        if let Some(slot) = state.graph.nodes[idx].params.get_mut(p_idx) {
                            *slot = val;
                        }
                        // Lock-free atomic update straight to audio thread (zero graph rebuild!)
                        bridge.param_bank.lock().set(node_id, p_idx, val);
                        if let Ok(json) = serde_json::to_string(&state.graph) {
                            *bridge.patch_json.lock() = json;
                        }
                    }
                }
            }
        }

        // 3. Draw active preview wire while dragging
        if let (Some((src_node, src_port, src_kind)), Some(p1)) = (state.dragging_wire, pointer_pos)
        {
            if let Some(&(p0, _)) = out_port_pos.get(&(src_node, src_port)) {
                draw_bezier_wire(&painter, p0, p1, port_color(src_kind), 2.8);
            }
            if pointer_released {
                state.dragging_wire = None;
            }
        }

        // Apply deferred structural edits
        if let Some((sn, sp, dn, dp)) = wire_to_connect {
            match state.graph.connect(sn, sp, dn, dp) {
                Ok(()) => graph_changed = true,
                Err(e) => state.status_msg = Some((e, true)),
            }
        }
        if let Some((dn, dp)) = wire_to_disconnect {
            state.graph.disconnect_input(dn, dp);
            graph_changed = true;
        }
        if let Some(del_id) = node_to_delete {
            state.graph.remove_node(del_id);
            if state.selected_node == Some(del_id) {
                state.selected_node = None;
            }
            graph_changed = true;
        }
    });

    if graph_changed {
        state.recompile_and_send(bridge);
    }
}

fn port_color(kind: PortKind) -> Color32 {
    match kind {
        PortKind::Audio => Color32::from_rgb(78, 168, 222),
        PortKind::Spectrum => Color32::from_rgb(244, 162, 97),
        PortKind::Control => Color32::from_rgb(82, 183, 136),
    }
}

fn category_color(cat: NodeCategory) -> Color32 {
    match cat {
        NodeCategory::Source => Color32::from_rgb(86, 174, 232),
        NodeCategory::NoiseEntropy => Color32::from_rgb(232, 118, 158),
        NodeCategory::Modulation => Color32::from_rgb(88, 196, 145),
        NodeCategory::TimeDsp => Color32::from_rgb(166, 130, 232),
        NodeCategory::Spectral => Color32::from_rgb(244, 162, 97),
        NodeCategory::OutputProbe => Color32::from_rgb(233, 196, 106),
    }
}

fn draw_dot_grid(painter: &egui::Painter, rect: Rect, pan: Vec2) {
    let spacing = 24.0;
    let ox = pan.x.rem_euclid(spacing);
    let oy = pan.y.rem_euclid(spacing);
    let dot_col = Color32::from_rgb(42, 46, 58);

    let mut x = rect.min.x + ox;
    while x < rect.max.x {
        let mut y = rect.min.y + oy;
        while y < rect.max.y {
            painter.circle_filled(Pos2::new(x, y), 1.0, dot_col);
            y += spacing;
        }
        x += spacing;
    }
}

fn draw_bezier_wire(painter: &egui::Painter, p0: Pos2, p1: Pos2, color: Color32, width: f32) {
    let dx = ((p1.x - p0.x).abs() * 0.5).clamp(35.0, 160.0);
    let c0 = Pos2::new(p0.x + dx, p0.y);
    let c1 = Pos2::new(p1.x - dx, p1.y);

    let steps = 18;
    let mut prev = p0;
    let stroke = Stroke::new(width, color);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let inv = 1.0 - t;
        let x = inv * inv * inv * p0.x
            + 3.0 * inv * inv * t * c0.x
            + 3.0 * inv * t * t * c1.x
            + t * t * t * p1.x;
        let y = inv * inv * inv * p0.y
            + 3.0 * inv * inv * t * c0.y
            + 3.0 * inv * t * t * c1.y
            + t * t * t * p1.y;
        let next = Pos2::new(x, y);
        painter.line_segment([prev, next], stroke);
        prev = next;
    }
}

fn draw_waveform_scope(ui: &mut egui::Ui, size: Vec2, samples: &[f32]) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 15, 20));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(45, 50, 65)),
        StrokeKind::Inside,
    );

    let mid_y = rect.center().y;
    painter.line_segment(
        [Pos2::new(rect.min.x, mid_y), Pos2::new(rect.max.x, mid_y)],
        Stroke::new(1.0, Color32::from_rgb(35, 40, 52)),
    );

    if samples.len() >= 2 {
        let stroke = Stroke::new(1.5, Color32::from_rgb(78, 195, 247));
        let half_h = rect.height() * 0.44;
        let denom = (samples.len() - 1) as f32;
        let mut prev = Pos2::new(rect.min.x, mid_y - samples[0].clamp(-1.0, 1.0) * half_h);
        for (i, &s) in samples.iter().enumerate().skip(1) {
            let x = rect.min.x + (i as f32 / denom) * rect.width();
            let y = mid_y - s.clamp(-1.0, 1.0) * half_h;
            let curr = Pos2::new(x, y);
            painter.line_segment([prev, curr], stroke);
            prev = curr;
        }
    }

    painter.text(
        rect.min + Vec2::new(6.0, 4.0),
        Align2::LEFT_TOP,
        "Time-Domain Scope",
        FontId::proportional(10.0),
        Color32::from_rgb(140, 155, 175),
    );
}

fn draw_spectrum_scope(ui: &mut egui::Ui, size: Vec2, bars: &[f32]) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 15, 20));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(45, 50, 65)),
        StrokeKind::Inside,
    );

    if !bars.is_empty() {
        let bar_w = rect.width() / bars.len() as f32;
        let pad = 2.0;
        for (i, &val) in bars.iter().enumerate() {
            let h = val.clamp(0.0, 1.0) * (rect.height() - 18.0);
            let x0 = rect.min.x + i as f32 * bar_w + 1.0;
            let x1 = (x0 + bar_w - 2.0).max(x0 + 1.0);
            let bar_rect = Rect::from_min_max(
                Pos2::new(x0, rect.max.y - pad - h),
                Pos2::new(x1, rect.max.y - pad),
            );
            painter.rect_filled(
                bar_rect,
                CornerRadius::same(2),
                Color32::from_rgb(244, 162, 97),
            );
        }
    }

    painter.text(
        rect.min + Vec2::new(6.0, 4.0),
        Align2::LEFT_TOP,
        "FFT Spectrum (40 Hz - 16 kHz)",
        FontId::proportional(10.0),
        Color32::from_rgb(140, 155, 175),
    );
}
