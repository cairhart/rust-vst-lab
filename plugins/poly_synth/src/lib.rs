pub mod dsp;

use std::sync::Arc;

use dsp::{AdsrParams, PolySynthEngine, Waveform};
use nih_plug::prelude::*;

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveformParam {
    #[name = "Sine"]
    Sine,
    #[name = "Triangle"]
    Triangle,
    #[name = "Saw"]
    Saw,
    #[name = "Square"]
    Square,
}

impl From<WaveformParam> for Waveform {
    fn from(value: WaveformParam) -> Self {
        match value {
            WaveformParam::Sine => Waveform::Sine,
            WaveformParam::Triangle => Waveform::Triangle,
            WaveformParam::Saw => Waveform::Saw,
            WaveformParam::Square => Waveform::Square,
        }
    }
}

#[derive(Params)]
pub struct PolySynthParams {
    #[id = "gain"]
    pub gain: FloatParam,

    #[id = "waveform"]
    pub waveform: EnumParam<WaveformParam>,

    #[id = "cutoff"]
    pub cutoff_hz: FloatParam,

    #[id = "attack"]
    pub attack_ms: FloatParam,

    #[id = "decay"]
    pub decay_ms: FloatParam,

    #[id = "sustain"]
    pub sustain: FloatParam,

    #[id = "release"]
    pub release_ms: FloatParam,
}

impl Default for PolySynthParams {
    fn default() -> Self {
        Self {
            gain: FloatParam::new(
                "Gain",
                util::db_to_gain(-6.0),
                FloatRange::Skewed {
                    min: util::db_to_gain(-30.0),
                    max: util::db_to_gain(6.0),
                    factor: FloatRange::gain_skew_factor(-30.0, 6.0),
                },
            )
            .with_smoother(SmoothingStyle::Logarithmic(10.0))
            .with_unit(" dB")
            .with_value_to_string(formatters::v2s_f32_gain_to_db(2))
            .with_string_to_value(formatters::s2v_f32_gain_to_db()),

            waveform: EnumParam::new("Waveform", WaveformParam::Saw),

            cutoff_hz: FloatParam::new(
                "Cutoff",
                6_000.0,
                FloatRange::Skewed {
                    min: 80.0,
                    max: 18_000.0,
                    factor: FloatRange::skew_factor(-2.0),
                },
            )
            .with_smoother(SmoothingStyle::Logarithmic(10.0))
            .with_unit(" Hz")
            .with_value_to_string(formatters::v2s_f32_hz_then_khz(2))
            .with_string_to_value(formatters::s2v_f32_hz_then_khz()),

            attack_ms: FloatParam::new(
                "Attack",
                10.0,
                FloatRange::Skewed {
                    min: 1.0,
                    max: 2_000.0,
                    factor: FloatRange::skew_factor(-2.0),
                },
            )
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),

            decay_ms: FloatParam::new(
                "Decay",
                150.0,
                FloatRange::Skewed {
                    min: 1.0,
                    max: 2_000.0,
                    factor: FloatRange::skew_factor(-2.0),
                },
            )
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),

            sustain: FloatParam::new("Sustain", 0.7, FloatRange::Linear { min: 0.0, max: 1.0 })
                .with_unit("%")
                .with_value_to_string(formatters::v2s_f32_percentage(0))
                .with_string_to_value(formatters::s2v_f32_percentage()),

            release_ms: FloatParam::new(
                "Release",
                200.0,
                FloatRange::Skewed {
                    min: 5.0,
                    max: 3_000.0,
                    factor: FloatRange::skew_factor(-2.0),
                },
            )
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),
        }
    }
}

pub struct PolySynth {
    params: Arc<PolySynthParams>,
    engine: PolySynthEngine,
}

impl Default for PolySynth {
    fn default() -> Self {
        Self {
            params: Arc::new(PolySynthParams::default()),
            engine: PolySynthEngine::default(),
        }
    }
}

impl Plugin for PolySynth {
    const NAME: &'static str = "PolySynth";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://example.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@example.com";

    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: None,
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];

    const MIDI_INPUT: MidiConfig = MidiConfig::Basic;
    const MIDI_OUTPUT: MidiConfig = MidiConfig::None;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.engine.set_sample_rate(buffer_config.sample_rate);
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
        let mut next_event = context.next_event();

        for (sample_idx, channel_samples) in buffer.iter_samples().enumerate() {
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
                    _ => {}
                }

                next_event = context.next_event();
            }

            let gain = self.params.gain.smoothed.next();
            let cutoff_hz = self.params.cutoff_hz.smoothed.next();
            let waveform: Waveform = self.params.waveform.value().into();
            let adsr = AdsrParams {
                attack_s: self.params.attack_ms.value() * 0.001,
                decay_s: self.params.decay_ms.value() * 0.001,
                sustain: self.params.sustain.value(),
                release_s: self.params.release_ms.value() * 0.001,
            };

            let sample = self.engine.render_sample(waveform, adsr, cutoff_hz, gain);
            for out in channel_samples {
                *out = sample;
            }
        }

        ProcessStatus::Normal
    }
}

impl ClapPlugin for PolySynth {
    const CLAP_ID: &'static str = "com.rust-vst-lab.poly-synth";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Polyphonic MIDI synthesizer built with Rust and nih-plug");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::Instrument,
        ClapFeature::Synthesizer,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for PolySynth {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabPolySynth";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[
        Vst3SubCategory::Instrument,
        Vst3SubCategory::Synth,
    ];
}

nih_export_clap!(PolySynth);
nih_export_vst3!(PolySynth);
