pub mod editor;
pub mod engine;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, EguiState};

use editor::{draw_bellify_editor, BellBridge, BellUiState};
use engine::{BellCharacter, BellConfig, BellifyEngine};

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BellCharacterParam {
    #[name = "Pure Bell"]
    PureBell,
    #[name = "Holiday Church"]
    HolidayChurch,
    #[name = "Silver Chime"]
    SilverChime,
    #[name = "Tubular"]
    Tubular,
}

impl From<BellCharacterParam> for BellCharacter {
    fn from(v: BellCharacterParam) -> Self {
        match v {
            BellCharacterParam::PureBell => BellCharacter::PureBell,
            BellCharacterParam::HolidayChurch => BellCharacter::HolidayChurch,
            BellCharacterParam::SilverChime => BellCharacter::SilverChime,
            BellCharacterParam::Tubular => BellCharacter::Tubular,
        }
    }
}

#[derive(Params)]
pub struct BellifyParams {
    #[persist = "editor-state"]
    pub editor_state: Arc<EguiState>,

    #[id = "mix"]
    pub mix: FloatParam,

    #[id = "decay"]
    pub decay_s: FloatParam,

    #[id = "sens"]
    pub sensitivity: FloatParam,

    #[id = "bright"]
    pub brightness: FloatParam,

    #[id = "fgrp"]
    pub freq_grouping: FloatParam,

    #[id = "tgrp"]
    pub time_grouping: FloatParam,

    #[id = "quantize"]
    pub quantize_pitch: BoolParam,

    #[id = "character"]
    pub character: EnumParam<BellCharacterParam>,
}

impl Default for BellifyParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(640, 540),

            mix: FloatParam::new("Bellify Mix", 0.90, FloatRange::Linear { min: 0.0, max: 1.0 })
                .with_unit("%")
                .with_value_to_string(formatters::v2s_f32_percentage(0)),

            decay_s: FloatParam::new(
                "Ring Decay",
                1.8,
                FloatRange::Skewed {
                    min: 0.25,
                    max: 4.5,
                    factor: FloatRange::skew_factor(-1.0),
                },
            )
            .with_unit(" s")
            .with_value_to_string(formatters::v2s_f32_rounded(2)),

            sensitivity: FloatParam::new(
                "Sensitivity",
                0.72,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0)),

            brightness: FloatParam::new(
                "Brightness",
                0.65,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0)),

            freq_grouping: FloatParam::new(
                "Freq Group",
                0.45,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0)),

            time_grouping: FloatParam::new(
                "Time Group",
                0.45,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0)),

            quantize_pitch: BoolParam::new("Quantize Pitch", false),

            character: EnumParam::new("Character", BellCharacterParam::PureBell),
        }
    }
}

pub struct Bellify {
    params: Arc<BellifyParams>,
    bridge: Arc<BellBridge>,
    engine: BellifyEngine,
    last_click_seq: u32,
    scratch_in: Vec<f32>,
    scratch_out: Vec<f32>,
}

impl Default for Bellify {
    fn default() -> Self {
        Self {
            params: Arc::new(BellifyParams::default()),
            bridge: Arc::new(BellBridge::new()),
            engine: BellifyEngine::new(48_000.0),
            last_click_seq: 0,
            scratch_in: vec![0.0; 4096],
            scratch_out: vec![0.0; 4096],
        }
    }
}

impl Plugin for Bellify {
    const NAME: &'static str = "Bellify";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://example.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@example.com";

    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // Pure Audio Effect (chains directly after OrbitArp or any synth/audio track in Ableton Live!)
    // Still accepts MIDI input via sidechain/MIDI-To routing and direct UI bell clicks.
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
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
        let params = self.params.clone();
        let bridge = self.bridge.clone();
        create_egui_editor(
            self.params.editor_state.clone(),
            BellUiState::default(),
            |_, _| {},
            move |ctx, setter, state| {
                draw_bellify_editor(ctx, setter, &params, &bridge, state);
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
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let cfg = BellConfig {
            mix: self.params.mix.value(),
            decay_s: self.params.decay_s.value(),
            sensitivity: self.params.sensitivity.value(),
            brightness: self.params.brightness.value(),
            quantize_pitch: self.params.quantize_pitch.value(),
            freq_grouping: self.params.freq_grouping.value(),
            time_grouping: self.params.time_grouping.value(),
            character: self.params.character.value().into(),
        };

        // 1. Handle UI clicks (click anywhere on the canvas to ring a bell pitched by height!)
        let click_seq = self.bridge.ui_click_seq.load(Ordering::Acquire);
        if click_seq != self.last_click_seq {
            self.last_click_seq = click_seq;
            let click_hz = f32::from_bits(self.bridge.ui_click_hz.load(Ordering::Relaxed));
            if click_hz > 40.0 {
                self.engine.trigger_bell(click_hz, 0.88, &cfg);
            } else {
                self.engine.trigger_ui_bell_click(&cfg);
            }
        }

        // 2. Handle MIDI NoteOn triggers directly into the bell bank
        while let Some(ev) = context.next_event() {
            if let NoteEvent::NoteOn { note, velocity, .. } = ev {
                if velocity > 0.0 {
                    self.engine.trigger_midi_note(note, velocity, &cfg);
                }
            }
        }

        let num_samples = buffer.samples();
        if num_samples == 0 {
            return ProcessStatus::KeepAlive;
        }

        // 3 & 4. Downmix incoming audio to mono and process in safe zero-alloc chunks
        let channels = buffer.channels();
        let chunk_cap = self.scratch_in.len();
        let mut offset = 0usize;
        while offset < num_samples {
            let chunk = (num_samples - offset).min(chunk_cap);
            {
                let slices = buffer.as_slice();
                if channels >= 2 {
                    for i in 0..chunk {
                        self.scratch_in[i] = 0.5 * (slices[0][offset + i] + slices[1][offset + i]);
                    }
                } else if channels == 1 {
                    self.scratch_in[..chunk]
                        .copy_from_slice(&slices[0][offset..offset + chunk]);
                } else {
                    self.scratch_in[..chunk].fill(0.0);
                }
            }

            self.engine.process_block(
                &self.scratch_in[..chunk],
                &mut self.scratch_out[..chunk],
                &cfg,
            );

            let slices = buffer.as_slice();
            for ch in slices.iter_mut() {
                ch[offset..offset + chunk].copy_from_slice(&self.scratch_out[..chunk]);
            }
            offset += chunk;
        }

        // 5. Publish real-time per-voice pitch/envelope + global telemetry for the fading bell field!
        self.bridge.publish_from_audio(
            self.engine.activity_level(),
            self.engine.strike_impulse(),
            self.engine.input_level(),
            self.engine.output_level(),
            self.engine.last_bell_hz(),
            self.engine.ring_count_total(),
            &self.engine,
        );

        ProcessStatus::KeepAlive
    }
}

impl ClapPlugin for Bellify {
    const CLAP_ID: &'static str = "com.rust-vst-lab.bellify";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Real-time spectral bell resynthesizer and holiday bell effect");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for Bellify {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabBellifyFx";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx];
}

nih_export_clap!(Bellify);
nih_export_vst3!(Bellify);
