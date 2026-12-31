pub mod editor;
pub mod engine;
pub mod fonts;
pub mod neon_render;

use std::num::NonZeroU32;
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;

use crate::editor::{ElephantBridge, WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::engine::{ElephantConfig, ElephantEngine};

#[derive(Params)]
pub struct NeonElephantParams {
    #[persist = "editor-state"]
    editor_state: Arc<EguiState>,

    #[id = "etime"]
    pub echo_time_ms: FloatParam,

    #[id = "efb"]
    pub echo_feedback: FloatParam,

    #[id = "emix"]
    pub echo_mix: FloatParam,

    #[id = "space"]
    pub reverb_space: FloatParam,

    #[id = "rmix"]
    pub reverb_mix: FloatParam,
}

impl Default for NeonElephantParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(WINDOW_WIDTH, WINDOW_HEIGHT),
            echo_time_ms: FloatParam::new(
                "Echo Time",
                320.0,
                FloatRange::Skewed {
                    min: 40.0,
                    max: 1_200.0,
                    factor: FloatRange::skew_factor(-1.4),
                },
            )
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(0)),
            echo_feedback: FloatParam::new(
                "Feedback",
                0.48,
                FloatRange::Linear { min: 0.0, max: 0.96 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
            echo_mix: FloatParam::new(
                "Echo Mix",
                0.42,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
            reverb_space: FloatParam::new(
                "Space",
                0.62,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
            reverb_mix: FloatParam::new(
                "Reverb Mix",
                0.45,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
        }
    }
}

pub struct NeonElephant {
    params: Arc<NeonElephantParams>,
    engine: ElephantEngine,
    bridge: Arc<ElephantBridge>,
    last_ping_seq: u32,
    scratch_in_l: Vec<f32>,
    scratch_in_r: Vec<f32>,
    scratch_out_l: Vec<f32>,
    scratch_out_r: Vec<f32>,
}

impl Default for NeonElephant {
    fn default() -> Self {
        Self {
            params: Arc::new(NeonElephantParams::default()),
            engine: ElephantEngine::new(44_100.0),
            bridge: Arc::new(ElephantBridge::new()),
            last_ping_seq: 0,
            scratch_in_l: vec![0.0; 4096],
            scratch_in_r: vec![0.0; 4096],
            scratch_out_l: vec![0.0; 4096],
            scratch_out_r: vec![0.0; 4096],
        }
    }
}

impl Plugin for NeonElephant {
    const NAME: &'static str = "Neon Elephant";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://github.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@rust-vst-lab.local";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // Pure stereo/mono audio effect — chains right after any synth, guitar, or drum bus in Ableton!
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
        let ping_seq = self.bridge.ping_seq();
        if ping_seq != self.last_ping_seq {
            self.last_ping_seq = ping_seq;
            self.engine.trigger_ping(self.bridge.ping_x());
        }

        let num_samples = buffer.samples();
        if num_samples == 0 {
            return ProcessStatus::KeepAlive;
        }

        let cfg = ElephantConfig {
            echo_time_ms: self.params.echo_time_ms.value(),
            echo_feedback: self.params.echo_feedback.value(),
            echo_mix: self.params.echo_mix.value(),
            reverb_space: self.params.reverb_space.value(),
            reverb_mix: self.params.reverb_mix.value(),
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

impl ClapPlugin for NeonElephant {
    const CLAP_ID: &'static str = "com.rust-vst-lab.neon-elephant";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Neon Elephant stereo ping-pong echo and 8-channel FDN reverb with live neon sign visuals");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Reverb,
        ClapFeature::Delay,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for NeonElephant {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabNeonElph1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[
        Vst3SubCategory::Fx,
        Vst3SubCategory::Reverb,
        Vst3SubCategory::Delay,
    ];
}

nih_export_clap!(NeonElephant);
nih_export_vst3!(NeonElephant);
