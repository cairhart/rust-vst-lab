pub mod editor;
pub mod engine;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, EguiState};

use editor::{draw_orbit_editor, OrbitBridge, ScopeChunk, UiState, SCOPE_LEN};
use engine::{EmittedNote, OrbitArpEngine, OrbitMode, Quat, Vec3};

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrbitModeParam {
    #[name = "Free Arp"]
    FreeArp,
    #[name = "BPM Sync"]
    BpmSync,
    #[name = "Entropy"]
    Entropy,
}

impl From<OrbitModeParam> for OrbitMode {
    fn from(v: OrbitModeParam) -> Self {
        match v {
            OrbitModeParam::FreeArp => OrbitMode::FreeArp,
            OrbitModeParam::BpmSync => OrbitMode::BpmSync,
            OrbitModeParam::Entropy => OrbitMode::Entropy,
        }
    }
}

impl From<OrbitMode> for OrbitModeParam {
    fn from(v: OrbitMode) -> Self {
        match v {
            OrbitMode::FreeArp => OrbitModeParam::FreeArp,
            OrbitMode::BpmSync => OrbitModeParam::BpmSync,
            OrbitMode::Entropy => OrbitModeParam::Entropy,
        }
    }
}

#[derive(Params)]
pub struct OrbitArpParams {
    #[persist = "editor-state"]
    pub editor_state: Arc<EguiState>,

    #[id = "mode"]
    pub mode: EnumParam<OrbitModeParam>,
}

impl Default for OrbitArpParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(640, 660),
            mode: EnumParam::new("Mode", OrbitModeParam::FreeArp),
        }
    }
}

pub struct OrbitArp {
    params: Arc<OrbitArpParams>,
    bridge: Arc<OrbitBridge>,
    engine: OrbitArpEngine,
    last_drag_seq: u32,
    last_cmd_seq: u32,
    scratch_in: Vec<f32>,
    scratch_out: Vec<f32>,
    scope_tx: rtrb::Producer<ScopeChunk>,
    scope_accum: [f32; SCOPE_LEN],
    scope_pos: usize,
}

impl Default for OrbitArp {
    fn default() -> Self {
        let (scope_tx, scope_rx) = rtrb::RingBuffer::<ScopeChunk>::new(8);
        Self {
            params: Arc::new(OrbitArpParams::default()),
            bridge: Arc::new(OrbitBridge::new(scope_rx)),
            engine: OrbitArpEngine::new(48_000.0),
            last_drag_seq: 0,
            last_cmd_seq: 0,
            scratch_in: vec![0.0; 4096],
            scratch_out: vec![0.0; 4096],
            scope_tx,
            scope_accum: [0.0; SCOPE_LEN],
            scope_pos: 0,
        }
    }
}

impl Plugin for OrbitArp {
    const NAME: &'static str = "OrbitArp";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://example.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@example.com";

    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // Supports both stereo FX (process DAW track audio in Entropy mode!) and Instrument (0-in / 2-out)
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: None,
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
    ];

    const MIDI_INPUT: MidiConfig = MidiConfig::Basic;
    const MIDI_OUTPUT: MidiConfig = MidiConfig::Basic;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        let bridge = self.bridge.clone();
        create_egui_editor(
            self.params.editor_state.clone(),
            UiState::default(),
            |_, _| {},
            move |ctx, setter, state| {
                draw_orbit_editor(ctx, setter, &params, &bridge, state);
            },
        )
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.engine.set_sample_rate(buffer_config.sample_rate);
        let max_len = (buffer_config.max_buffer_size as usize).max(4096);
        if self.scratch_in.len() < max_len {
            self.scratch_in.resize(max_len, 0.0);
            self.scratch_out.resize(max_len, 0.0);
        }
        true
    }

    fn reset(&mut self) {
        self.engine.reset();
        self.scope_accum.fill(0.0);
        self.scope_pos = 0;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        // 1. Drain incoming MIDI input (holding keys overrides default scale)
        while let Some(ev) = context.next_event() {
            match ev {
                NoteEvent::NoteOn { note, velocity, .. } => {
                    if velocity > 0.0 {
                        self.engine.midi_note_on(note);
                    } else {
                        self.engine.midi_note_off(note);
                    }
                }
                NoteEvent::NoteOff { note, .. } => {
                    self.engine.midi_note_off(note);
                }
                _ => {}
            }
        }

        // 2. Sync current clickable mode & live DAW tempo (defaults to 120 BPM)
        self.engine.mode = self.params.mode.value().into();
        let bpm = context.transport().tempo.unwrap_or(120.0) as f32;

        // 3. Apply UI physical hold / Arcball drag / flick commands wait-free
        let is_holding = self.bridge.is_holding.load(Ordering::Relaxed);
        let drag_seq = self.bridge.drag_seq.load(Ordering::Acquire);
        if drag_seq != self.last_drag_seq {
            self.last_drag_seq = drag_seq;
            self.engine.orientation = Quat {
                w: f32::from_bits(self.bridge.drag_qw.load(Ordering::Relaxed)),
                x: f32::from_bits(self.bridge.drag_qx.load(Ordering::Relaxed)),
                y: f32::from_bits(self.bridge.drag_qy.load(Ordering::Relaxed)),
                z: f32::from_bits(self.bridge.drag_qz.load(Ordering::Relaxed)),
            }
            .normalized();
        }

        let cmd_seq = self.bridge.cmd_seq.load(Ordering::Acquire);
        if cmd_seq != self.last_cmd_seq {
            self.last_cmd_seq = cmd_seq;
            let new_omega = Vec3::new(
                f32::from_bits(self.bridge.cmd_ox.load(Ordering::Relaxed)),
                f32::from_bits(self.bridge.cmd_oy.load(Ordering::Relaxed)),
                f32::from_bits(self.bridge.cmd_oz.load(Ordering::Relaxed)),
            );
            self.engine.set_spin(new_omega);
        }

        let num_samples = buffer.samples();
        if num_samples == 0 || num_samples > self.scratch_in.len() {
            return ProcessStatus::Normal;
        }

        // 4. Downmix optional incoming DAW audio (useful in Entropy mode)
        let channels = buffer.channels();
        {
            let slices = buffer.as_slice();
            if channels >= 2 {
                for i in 0..num_samples {
                    self.scratch_in[i] = 0.5 * (slices[0][i] + slices[1][i]);
                }
            } else if channels == 1 {
                self.scratch_in[..num_samples].copy_from_slice(&slices[0][..num_samples]);
            } else {
                self.scratch_in[..num_samples].fill(0.0);
            }
        }

        // 5. Advance 3D physics + arpeggio + entropy engine (zero heap allocations!)
        let mut emitted = [EmittedNote {
            timing: 0,
            is_note_on: false,
            note: 0,
            velocity: 0.0,
        }; 64];
        let count = self.engine.process_block(
            &self.scratch_in[..num_samples],
            &mut self.scratch_out[..num_samples],
            bpm,
            is_holding,
            &mut emitted,
        );

        // 6. Emit sample-accurate MIDI notes out to the DAW
        for ev in &emitted[..count] {
            if ev.is_note_on {
                context.send_event(NoteEvent::NoteOn {
                    timing: ev.timing,
                    voice_id: None,
                    channel: 0,
                    note: ev.note,
                    velocity: ev.velocity,
                });
            } else {
                context.send_event(NoteEvent::NoteOff {
                    timing: ev.timing,
                    voice_id: None,
                    channel: 0,
                    note: ev.note,
                    velocity: 0.0,
                });
            }
        }

        // 7. Write audio output + publish live scope & telemetry to UI
        let slices = buffer.as_slice();
        for ch in slices.iter_mut() {
            ch[..num_samples].copy_from_slice(&self.scratch_out[..num_samples]);
        }

        for &s in &self.scratch_out[..num_samples] {
            self.scope_accum[self.scope_pos] = s;
            self.scope_pos += 1;
            if self.scope_pos >= SCOPE_LEN {
                self.scope_pos = 0;
                let _ = self.scope_tx.push(ScopeChunk {
                    samples: self.scope_accum,
                });
            }
        }

        self.bridge.publish_from_audio(
            self.engine.orientation,
            self.engine.omega,
            self.engine.last_step_rate_hz(),
            bpm,
            self.engine.last_entropy(),
            self.engine.note_flash(),
            self.engine.last_triggered_note(),
            self.engine.last_division_idx(),
        );

        ProcessStatus::Normal
    }
}

impl ClapPlugin for OrbitArp {
    const CLAP_ID: &'static str = "com.rust-vst-lab.orbit-arp";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Minimalist 3D wireframe spinning-sphere arpeggiator and entropy engine");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::Instrument,
        ClapFeature::Synthesizer,
        ClapFeature::AudioEffect,
        ClapFeature::NoteEffect,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for OrbitArp {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabOrbitArp_";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[
        Vst3SubCategory::Instrument,
        Vst3SubCategory::Synth,
        Vst3SubCategory::Fx,
    ];
}

nih_export_clap!(OrbitArp);
nih_export_vst3!(OrbitArp);
