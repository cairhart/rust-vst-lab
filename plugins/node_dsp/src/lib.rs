pub mod editor;
pub mod model;
pub mod runtime;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, EguiState};
use parking_lot::Mutex;

use editor::{draw_editor, EditorUiState, UiBridge};
use model::PatchGraph;
use runtime::{CompiledPatch, MidiMsg, ParamBank, ScopeFrame};

const MAX_HOST_BLOCK: usize = 4096;

#[derive(Params)]
pub struct NodeDspParams {
    #[persist = "editor-state"]
    pub editor_state: Arc<EguiState>,

    #[persist = "patch-json"]
    pub patch_json: Arc<Mutex<String>>,
}

impl Default for NodeDspParams {
    fn default() -> Self {
        let default_json =
            serde_json::to_string(&PatchGraph::default()).unwrap_or_else(|_| "{}".into());
        Self {
            editor_state: EguiState::from_size(1160, 680),
            patch_json: Arc::new(Mutex::new(default_json)),
        }
    }
}

pub struct NodeDsp {
    params: Arc<NodeDspParams>,
    ui_bridge: Arc<UiBridge>,
    active_patch: CompiledPatch,
    patch_rx: rtrb::Consumer<CompiledPatch>,
    retired_tx: rtrb::Producer<CompiledPatch>,
    scope_tx: rtrb::Producer<ScopeFrame>,
    was_test_note_held: bool,
    scratch_in: Vec<f32>,
    scratch_out: Vec<f32>,
}

impl Default for NodeDsp {
    fn default() -> Self {
        let params = Arc::new(NodeDspParams::default());
        let initial_sr = 48_000.0f32;
        let sample_rate = Arc::new(AtomicU32::new(initial_sr.to_bits()));

        let initial_graph = PatchGraph::default();
        let mut param_bank = ParamBank::default();
        let active_patch = CompiledPatch::compile(&initial_graph, initial_sr, &mut param_bank)
            .expect("default starter patch must compile");

        let (patch_tx, patch_rx) = rtrb::RingBuffer::<CompiledPatch>::new(8);
        let (retired_tx, retired_rx) = rtrb::RingBuffer::<CompiledPatch>::new(8);
        let (scope_tx, scope_rx) = rtrb::RingBuffer::<ScopeFrame>::new(8);

        let ui_bridge = Arc::new(UiBridge {
            patch_json: params.patch_json.clone(),
            sample_rate,
            param_bank: Mutex::new(param_bank),
            patch_tx: Mutex::new(patch_tx),
            retired_rx: Mutex::new(retired_rx),
            scope_rx: Mutex::new(scope_rx),
            test_note_held: Arc::new(AtomicBool::new(false)),
        });

        Self {
            params,
            ui_bridge,
            active_patch,
            patch_rx,
            retired_tx,
            scope_tx,
            was_test_note_held: false,
            scratch_in: vec![0.0; MAX_HOST_BLOCK],
            scratch_out: vec![0.0; MAX_HOST_BLOCK],
        }
    }
}

impl Plugin for NodeDsp {
    const NAME: &'static str = "NodeDSP";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://example.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@example.com";

    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // Hybrid Audio FX + MIDI Synth: accepts stereo (or mono) audio input AND MIDI input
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
    const MIDI_OUTPUT: MidiConfig = MidiConfig::None;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let bridge = self.ui_bridge.clone();
        let initial_state = EditorUiState::from_bridge(&bridge);

        create_egui_editor(
            self.params.editor_state.clone(),
            initial_state,
            |_, _| {},
            move |ctx, _setter, state| {
                draw_editor(ctx, state, &bridge);
            },
        )
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        let sr = buffer_config.sample_rate.max(1.0);
        self.ui_bridge
            .sample_rate
            .store(sr.to_bits(), Ordering::Relaxed);

        let max_len = (buffer_config.max_buffer_size as usize).max(MAX_HOST_BLOCK);
        if self.scratch_in.len() < max_len {
            self.scratch_in.resize(max_len, 0.0);
            self.scratch_out.resize(max_len, 0.0);
        }

        // Recompile current persisted patch for the host's exact sample rate
        let json = self.params.patch_json.lock().clone();
        let graph = serde_json::from_str::<PatchGraph>(&json).unwrap_or_default();
        let mut bank = self.ui_bridge.param_bank.lock();
        bank.sync_from_graph(&graph);
        if let Ok(compiled) = CompiledPatch::compile(&graph, sr, &mut bank) {
            self.active_patch = compiled;
        }
        true
    }

    fn reset(&mut self) {
        self.active_patch.reset();
        self.was_test_note_held = false;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        // 1. Lock-free swap in any newly compiled visual graph from UI thread.
        //    Old patches are pushed to `retired_tx` so the audio thread NEVER calls drop/free!
        while let Ok(new_patch) = self.patch_rx.pop() {
            let old = std::mem::replace(&mut self.active_patch, new_patch);
            let _ = self.retired_tx.push(old);
        }

        let num_samples = buffer.samples();
        if num_samples == 0 || num_samples > self.scratch_in.len() {
            return ProcessStatus::Normal;
        }

        // 2. Collect incoming MIDI events + UI "Hold Test Chord" trigger into a fixed stack array (zero alloc)
        let mut midi_buf = [MidiMsg {
            timing: 0,
            is_note_on: false,
            channel: 0,
            note: 0,
            velocity: 0.0,
        }; 64];
        let mut midi_len = 0usize;

        let test_held = self.ui_bridge.test_note_held.load(Ordering::Relaxed);
        if test_held != self.was_test_note_held {
            self.was_test_note_held = test_held;
            for &note in &[60u8, 64, 67] {
                if midi_len < midi_buf.len() {
                    midi_buf[midi_len] = MidiMsg {
                        timing: 0,
                        is_note_on: test_held,
                        channel: 0,
                        note,
                        velocity: 0.85,
                    };
                    midi_len += 1;
                }
            }
        }

        while let Some(ev) = context.next_event() {
            if midi_len >= midi_buf.len() {
                break;
            }
            match ev {
                NoteEvent::NoteOn {
                    timing,
                    channel,
                    note,
                    velocity,
                    ..
                } => {
                    midi_buf[midi_len] = MidiMsg {
                        timing,
                        is_note_on: true,
                        channel,
                        note,
                        velocity,
                    };
                    midi_len += 1;
                }
                NoteEvent::NoteOff {
                    timing,
                    channel,
                    note,
                    velocity,
                    ..
                } => {
                    midi_buf[midi_len] = MidiMsg {
                        timing,
                        is_note_on: false,
                        channel,
                        note,
                        velocity,
                    };
                    midi_len += 1;
                }
                _ => {}
            }
        }

        // 3. Downmix host audio input to mono scratch buffer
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

        // 4. Execute compiled node graph (zero heap allocations!)
        self.active_patch.process_block(
            &self.scratch_in[..num_samples],
            &mut self.scratch_out[..num_samples],
            &midi_buf[..midi_len],
            Some(&mut self.scope_tx),
        );

        // 5. Write processed output back to all host output channels
        let slices = buffer.as_slice();
        for ch in slices.iter_mut() {
            ch[..num_samples].copy_from_slice(&self.scratch_out[..num_samples]);
        }

        ProcessStatus::Normal
    }
}

impl ClapPlugin for NodeDsp {
    const CLAP_ID: &'static str = "com.rust-vst-lab.node-dsp";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Visual node-and-wire modular time & frequency-domain DSP studio");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Instrument,
        ClapFeature::Synthesizer,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for NodeDsp {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabNodeDSP__";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[
        Vst3SubCategory::Fx,
        Vst3SubCategory::Instrument,
        Vst3SubCategory::Synth,
    ];
}

nih_export_clap!(NodeDsp);
nih_export_vst3!(NodeDsp);
