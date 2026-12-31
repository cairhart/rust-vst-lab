pub mod engine;

use std::sync::Arc;

use engine::{ChordEngine, ChordType};
use nih_plug::prelude::*;

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordTypeParam {
    #[name = "Unison"]
    Unison,
    #[name = "Major"]
    Major,
    #[name = "Minor"]
    Minor,
    #[name = "Sus2"]
    Sus2,
    #[name = "Sus4"]
    Sus4,
    #[name = "Power (5th)"]
    Power,
    #[name = "Major 7"]
    Major7,
    #[name = "Minor 7"]
    Minor7,
    #[name = "Octaves"]
    Octaves,
}

impl From<ChordTypeParam> for ChordType {
    fn from(value: ChordTypeParam) -> Self {
        match value {
            ChordTypeParam::Unison => ChordType::Unison,
            ChordTypeParam::Major => ChordType::Major,
            ChordTypeParam::Minor => ChordType::Minor,
            ChordTypeParam::Sus2 => ChordType::Sus2,
            ChordTypeParam::Sus4 => ChordType::Sus4,
            ChordTypeParam::Power => ChordType::Power,
            ChordTypeParam::Major7 => ChordType::Major7,
            ChordTypeParam::Minor7 => ChordType::Minor7,
            ChordTypeParam::Octaves => ChordType::Octaves,
        }
    }
}

#[derive(Params)]
pub struct ChordGenParams {
    #[id = "chord"]
    pub chord_type: EnumParam<ChordTypeParam>,

    #[id = "transpose"]
    pub transpose: IntParam,

    #[id = "vel_scale"]
    pub velocity_scale: FloatParam,
}

impl Default for ChordGenParams {
    fn default() -> Self {
        Self {
            chord_type: EnumParam::new("Chord", ChordTypeParam::Major),
            transpose: IntParam::new("Transpose", 0, IntRange::Linear { min: -24, max: 24 })
                .with_unit(" st"),
            velocity_scale: FloatParam::new(
                "Velocity",
                1.0,
                FloatRange::Linear { min: 0.1, max: 1.5 },
            )
            .with_unit("%")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
        }
    }
}

pub struct ChordGen {
    params: Arc<ChordGenParams>,
    engine: ChordEngine,
}

impl Default for ChordGen {
    fn default() -> Self {
        Self {
            params: Arc::new(ChordGenParams::default()),
            engine: ChordEngine::default(),
        }
    }
}

impl Plugin for ChordGen {
    const NAME: &'static str = "ChordGen";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://example.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@example.com";

    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // Supports both pure MIDI-only hosts (0 audio channels) and DAWs that expect a stereo pass-through bus.
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout::const_default(),
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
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

    fn reset(&mut self) {
        self.engine.reset();
    }

    fn process(
        &mut self,
        _buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let chord: ChordType = self.params.chord_type.value().into();
        let transpose = self.params.transpose.value() as i8;
        let velocity_scale = self.params.velocity_scale.value();

        while let Some(event) = context.next_event() {
            match event {
                NoteEvent::NoteOn {
                    timing,
                    channel,
                    note,
                    velocity,
                    ..
                } => {
                    let (to_release, to_trigger, scaled_vel) = self.engine.note_on(
                        channel,
                        note,
                        velocity,
                        chord,
                        transpose,
                        velocity_scale,
                    );

                    for &old_note in to_release.as_slice() {
                        context.send_event(NoteEvent::NoteOff {
                            timing,
                            voice_id: None,
                            channel,
                            note: old_note,
                            velocity: 0.0,
                        });
                    }

                    for &out_note in to_trigger.as_slice() {
                        context.send_event(NoteEvent::NoteOn {
                            timing,
                            voice_id: None,
                            channel,
                            note: out_note,
                            velocity: scaled_vel,
                        });
                    }
                }
                NoteEvent::NoteOff {
                    timing,
                    channel,
                    note,
                    velocity,
                    ..
                } => {
                    let to_release = self.engine.note_off(channel, note);
                    for &out_note in to_release.as_slice() {
                        context.send_event(NoteEvent::NoteOff {
                            timing,
                            voice_id: None,
                            channel,
                            note: out_note,
                            velocity,
                        });
                    }
                }
                // Pass through pitch bend, pressure, etc. untouched
                other => context.send_event(other),
            }
        }

        ProcessStatus::Normal
    }
}

impl ClapPlugin for ChordGen {
    const CLAP_ID: &'static str = "com.rust-vst-lab.chord-gen";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("MIDI chord generator effect built with Rust and nih-plug");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::NoteEffect, ClapFeature::Utility];
}

impl Vst3Plugin for ChordGen {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabChordGen_";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];
}

nih_export_clap!(ChordGen);
nih_export_vst3!(ChordGen);
