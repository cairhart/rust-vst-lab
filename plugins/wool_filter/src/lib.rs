pub mod editor;
pub mod engine;
pub mod fonts;
pub mod wool_render;

use std::num::NonZeroU32;
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;

use crate::editor::{WoolBridge, WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::engine::{WoolConfig, WoolEngine};

#[derive(Params)]
pub struct WoolFilterParams {
    #[persist = "editor-state"]
    editor_state: Arc<EguiState>,

    #[id = "hpf"]
    pub high_pass_hz: FloatParam,

    #[id = "thick"]
    pub thickness: FloatParam,

    #[id = "length"]
    pub length: FloatParam,
}

impl Default for WoolFilterParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(WINDOW_WIDTH, WINDOW_HEIGHT),
            high_pass_hz: FloatParam::new(
                "High Pass",
                20.0,
                FloatRange::Skewed {
                    min: 20.0,
                    max: 4_000.0,
                    factor: FloatRange::skew_factor(-2.2),
                },
            )
            .with_value_to_string(formatters::v2s_f32_hz_then_khz(0))
            .with_string_to_value(formatters::s2v_f32_hz_then_khz()),
            thickness: FloatParam::new(
                "Thickness",
                0.55,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
            length: FloatParam::new(
                "Length (Mix)",
                0.72,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
        }
    }
}

pub struct WoolFilter {
    params: Arc<WoolFilterParams>,
    engine: WoolEngine,
    bridge: Arc<WoolBridge>,
    last_pluck_seq: u32,
    scratch_in_l: Vec<f32>,
    scratch_in_r: Vec<f32>,
    scratch_out_l: Vec<f32>,
    scratch_out_r: Vec<f32>,
}

impl Default for WoolFilter {
    fn default() -> Self {
        Self {
            params: Arc::new(WoolFilterParams::default()),
            engine: WoolEngine::new(44_100.0),
            bridge: Arc::new(WoolBridge::new()),
            last_pluck_seq: 0,
            scratch_in_l: vec![0.0; 4096],
            scratch_in_r: vec![0.0; 4096],
            scratch_out_l: vec![0.0; 4096],
            scratch_out_r: vec![0.0; 4096],
        }
    }
}

impl Plugin for WoolFilter {
    const NAME: &'static str = "Wool Filter";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://github.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@rust-vst-lab.local";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // Pure stereo/mono audio effect — chains right after GBA, OrbitArp, or any synth in Ableton!
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            aux_input_ports: &[],
            aux_output_ports: &[],
            names: PortNames::const_default(),
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            aux_input_ports: &[],
            aux_output_ports: &[],
            names: PortNames::const_default(),
        },
    ];

    const MIDI_INPUT: MidiConfig = MidiConfig::None;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(
            self.params.editor_state.clone(),
            Arc::clone(&self.params),
            Arc::clone(&self.bridge),
        )
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.engine.set_sample_rate(buffer_config.sample_rate);
        let cap = (buffer_config.max_buffer_size as usize).max(4096);
        if self.scratch_in_l.len() < cap {
            self.scratch_in_l.resize(cap, 0.0);
            self.scratch_in_r.resize(cap, 0.0);
            self.scratch_out_l.resize(cap, 0.0);
            self.scratch_out_r.resize(cap, 0.0);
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
        _context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let pluck_seq = self.bridge.pluck_seq();
        if pluck_seq != self.last_pluck_seq {
            self.last_pluck_seq = pluck_seq;
            self.engine.pluck_string(self.bridge.pluck_pos(), 0.9);
        }

        let num_samples = buffer.samples();
        if num_samples == 0 {
            return ProcessStatus::KeepAlive;
        }

        let cfg = WoolConfig {
            high_pass_hz: self.params.high_pass_hz.value(),
            thickness: self.params.thickness.value(),
            length: self.params.length.value(),
        };

        let channels = buffer.channels();
        let cap = self.scratch_in_l.len();
        let mut offset = 0usize;
        while offset < num_samples {
            let chunk = (num_samples - offset).min(cap);
            {
                let slices = buffer.as_slice();
                if channels >= 2 {
                    self.scratch_in_l[..chunk]
                        .copy_from_slice(&slices[0][offset..offset + chunk]);
                    self.scratch_in_r[..chunk]
                        .copy_from_slice(&slices[1][offset..offset + chunk]);
                } else if channels == 1 {
                    self.scratch_in_l[..chunk]
                        .copy_from_slice(&slices[0][offset..offset + chunk]);
                    self.scratch_in_r[..chunk]
                        .copy_from_slice(&slices[0][offset..offset + chunk]);
                } else {
                    self.scratch_in_l[..chunk].fill(0.0);
                    self.scratch_in_r[..chunk].fill(0.0);
                }
            }

            self.engine.process_block(
                &self.scratch_in_l[..chunk],
                &self.scratch_in_r[..chunk],
                &mut self.scratch_out_l[..chunk],
                &mut self.scratch_out_r[..chunk],
                &cfg,
            );

            let slices = buffer.as_slice();
            if channels >= 2 {
                slices[0][offset..offset + chunk].copy_from_slice(&self.scratch_out_l[..chunk]);
                slices[1][offset..offset + chunk].copy_from_slice(&self.scratch_out_r[..chunk]);
            } else if channels == 1 {
                for i in 0..chunk {
                    slices[0][offset + i] =
                        0.5 * (self.scratch_out_l[i] + self.scratch_out_r[i]);
                }
            }
            offset += chunk;
        }

        self.bridge.publish(self.engine.telemetry());
        ProcessStatus::KeepAlive
    }
}

impl ClapPlugin for WoolFilter {
    const CLAP_ID: &'static str = "com.rust-vst-lab.wool-filter";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Wooly textile audio fuzzy synth filter with a 2-ply standing-wave wool visualizer");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Filter,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for WoolFilter {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabWoolFilt1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Fx, Vst3SubCategory::Filter];
}

nih_export_clap!(WoolFilter);
nih_export_vst3!(WoolFilter);
