pub mod editor;
pub mod engine;
pub mod fonts;
pub mod geode_render;

use std::num::NonZeroU32;
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;

use crate::editor::{GeodeBridge, WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::engine::GeodeEngine;

const INITIAL_SEED_PARAM: i32 = 481_920_317;

#[derive(Params)]
pub struct GeodeSynthParams {
    #[persist = "editor-state"]
    editor_state: Arc<EguiState>,

    /// Deterministic specimen seed (saved/restored automatically by DAW projects & presets).
    #[id = "seed"]
    pub geode_seed: IntParam,
}

impl Default for GeodeSynthParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(WINDOW_WIDTH, WINDOW_HEIGHT),
            geode_seed: IntParam::new(
                "Geode Seed",
                INITIAL_SEED_PARAM,
                IntRange::Linear {
                    min: 1,
                    max: 999_999_999,
                },
            ),
        }
    }
}

pub struct GeodeSynth {
    params: Arc<GeodeSynthParams>,
    engine: GeodeEngine,
    bridge: Arc<GeodeBridge>,
    last_seed: i32,
    last_crack_seq: u32,
    last_audition_seq: u32,
}

impl Default for GeodeSynth {
    fn default() -> Self {
        let params = Arc::new(GeodeSynthParams::default());
        let initial_seed = params.geode_seed.value();
        Self {
            params,
            engine: GeodeEngine::new(44_100.0, initial_seed as u64),
            bridge: Arc::new(GeodeBridge::new()),
            last_seed: initial_seed,
            last_crack_seq: 0,
            last_audition_seq: 0,
        }
    }
}

impl Plugin for GeodeSynth {
    const NAME: &'static str = "Geode";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://github.com/cairhart/rust-vst-lab";
    const EMAIL: &'static str = "dev@rust-vst-lab.local";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // True MIDI-to-Audio polyphonic instrument (stereo output)
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: None,
        main_output_channels: NonZeroU32::new(2),
        aux_input_ports: &[],
        aux_output_ports: &[],
        names: PortNames::const_default(),
    }];

    const MIDI_INPUT: MidiConfig = MidiConfig::Basic;
    const MIDI_OUTPUT: MidiConfig = MidiConfig::None;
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
        let seed = self.params.geode_seed.value();
        self.last_seed = seed;
        self.engine.set_seed_silent(seed as u64);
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
        let cur_seed = self.params.geode_seed.value();
        let crack_seq = self.bridge.crack_seq();
        if crack_seq != self.last_crack_seq {
            self.last_crack_seq = crack_seq;
            self.last_seed = cur_seed;
            self.engine.crack_with_seed(cur_seed as u64);
        } else if cur_seed != self.last_seed {
            self.last_seed = cur_seed;
            self.engine.set_seed_silent(cur_seed as u64);
        }

        let audition_seq = self.bridge.audition_seq();
        if audition_seq != self.last_audition_seq {
            self.last_audition_seq = audition_seq;
            self.engine.trigger_audition(self.bridge.audition_x());
        }

        let mut next_event = context.next_event();

        for (sample_idx, mut channel_samples) in buffer.iter_samples().enumerate() {
            while let Some(event) = next_event {
                if event.timing() > sample_idx as u32 {
                    break;
                }
                match event {
                    NoteEvent::NoteOn {
                        channel,
                        note,
                        velocity,
                        ..
                    } => {
                        self.engine.note_on(channel, note, velocity);
                    }
                    NoteEvent::NoteOff { channel, note, .. } => {
                        self.engine.note_off(channel, note);
                    }
                    NoteEvent::MidiPitchBend { value, .. } => {
                        self.engine.set_pitch_bend(value);
                    }
                    _ => {}
                }
                next_event = context.next_event();
            }

            let (out_l, out_r) = self.engine.render_sample();
            let mut it = channel_samples.iter_mut();
            if let Some(l) = it.next() {
                *l = out_l;
            }
            if let Some(r) = it.next() {
                *r = out_r;
            }
        }

        self.bridge.publish(self.engine.telemetry());
        ProcessStatus::KeepAlive
    }
}

impl ClapPlugin for GeodeSynth {
    const CLAP_ID: &'static str = "com.rust-vst-lab.geode-synth";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("GEODE randomized rainbow crystal synthesizer focused on low-passed square and triangle waves");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::Instrument,
        ClapFeature::Synthesizer,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for GeodeSynth {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabGeodeSyn1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[
        Vst3SubCategory::Instrument,
        Vst3SubCategory::Synth,
    ];
}

nih_export_clap!(GeodeSynth);
nih_export_vst3!(GeodeSynth);
