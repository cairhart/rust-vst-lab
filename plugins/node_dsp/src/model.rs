use serde::{Deserialize, Serialize};

pub type NodeId = u32;

/// Typed socket domain (prevents connecting incompatible time/frequency signals).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PortKind {
    Audio,
    Spectrum,
    Control,
}

impl PortKind {
    /// Returns true if an output of `self` can connect to an input of `target`.
    /// Audio signals can also feed Control inputs for audio-rate modulation (AM/FM).
    pub fn can_connect_to(self, target: PortKind) -> bool {
        self == target || (self == PortKind::Audio && target == PortKind::Control)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeCategory {
    Source,
    NoiseEntropy,
    TimeDsp,
    Spectral,
    Modulation,
    OutputProbe,
}

#[derive(Debug, Clone, Copy)]
pub struct PortDesc {
    pub name: &'static str,
    pub kind: PortKind,
}

#[derive(Debug, Clone, Copy)]
pub struct ParamDesc {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
    pub choices: Option<&'static [&'static str]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKind {
    // Sources
    AudioIn,
    MidiSynth,
    Oscillator,
    Lfo,
    EnvFollower,
    // Noise & Entropy augments
    NoiseGen,
    ChaosDrift,
    AnalogTexture,
    SpectralEntropy,
    // Time-domain DSP
    SvfFilter,
    FeedbackDelay,
    Waveshaper,
    TimeConvolve,
    FreqConvolve,
    MixMath,
    Gain,
    // Frequency-domain (STFT)
    FftAnalysis,
    SpectralFilter,
    SpectralGate,
    SpectralFreeze,
    SpectralShift,
    SpectralVocoder,
    IfftSynthesis,
    // Output & Debugging
    ScopeProbe,
    AudioOut,
}

pub const ALL_NODE_KINDS: &[NodeKind] = &[
    NodeKind::AudioIn,
    NodeKind::MidiSynth,
    NodeKind::Oscillator,
    NodeKind::NoiseGen,
    NodeKind::ChaosDrift,
    NodeKind::AnalogTexture,
    NodeKind::SpectralEntropy,
    NodeKind::Lfo,
    NodeKind::EnvFollower,
    NodeKind::SvfFilter,
    NodeKind::FeedbackDelay,
    NodeKind::Waveshaper,
    NodeKind::TimeConvolve,
    NodeKind::FreqConvolve,
    NodeKind::MixMath,
    NodeKind::Gain,
    NodeKind::FftAnalysis,
    NodeKind::SpectralFilter,
    NodeKind::SpectralGate,
    NodeKind::SpectralFreeze,
    NodeKind::SpectralShift,
    NodeKind::SpectralVocoder,
    NodeKind::IfftSynthesis,
    NodeKind::ScopeProbe,
    NodeKind::AudioOut,
];

impl NodeKind {
    pub const fn title(self) -> &'static str {
        match self {
            Self::AudioIn => "Audio In",
            Self::MidiSynth => "MIDI Synth",
            Self::Oscillator => "Oscillator",
            Self::Lfo => "LFO",
            Self::EnvFollower => "Env Follower",
            Self::NoiseGen => "Noise Gen",
            Self::ChaosDrift => "Chaos / Drift",
            Self::AnalogTexture => "Analog Tape/Grit",
            Self::SpectralEntropy => "Spectral Entropy",
            Self::SvfFilter => "SVF Filter",
            Self::FeedbackDelay => "Feedback Delay",
            Self::Waveshaper => "Waveshaper",
            Self::TimeConvolve => "Time Convolve",
            Self::FreqConvolve => "FFT Convolve",
            Self::MixMath => "Mix / Math",
            Self::Gain => "Gain / VCA",
            Self::FftAnalysis => "FFT (To Freq)",
            Self::SpectralFilter => "Spectral Filter",
            Self::SpectralGate => "Spectral Gate",
            Self::SpectralFreeze => "Spectral Freeze",
            Self::SpectralShift => "Spectral Shift",
            Self::SpectralVocoder => "Spectral Vocoder",
            Self::IfftSynthesis => "IFFT (To Time)",
            Self::ScopeProbe => "Scope Probe",
            Self::AudioOut => "Audio Out",
        }
    }

    pub const fn category(self) -> NodeCategory {
        match self {
            Self::AudioIn | Self::MidiSynth | Self::Oscillator => NodeCategory::Source,
            Self::NoiseGen
            | Self::ChaosDrift
            | Self::AnalogTexture
            | Self::SpectralEntropy => NodeCategory::NoiseEntropy,
            Self::Lfo | Self::EnvFollower => NodeCategory::Modulation,
            Self::SvfFilter
            | Self::FeedbackDelay
            | Self::Waveshaper
            | Self::TimeConvolve
            | Self::FreqConvolve
            | Self::MixMath
            | Self::Gain => NodeCategory::TimeDsp,
            Self::FftAnalysis
            | Self::SpectralFilter
            | Self::SpectralGate
            | Self::SpectralFreeze
            | Self::SpectralShift
            | Self::SpectralVocoder
            | Self::IfftSynthesis => NodeCategory::Spectral,
            Self::ScopeProbe | Self::AudioOut => NodeCategory::OutputProbe,
        }
    }

    pub const fn inputs(self) -> &'static [PortDesc] {
        match self {
            Self::AudioIn | Self::MidiSynth | Self::Lfo | Self::ChaosDrift => &[],
            Self::NoiseGen => &[PortDesc {
                name: "Amp Mod",
                kind: PortKind::Control,
            }],
            Self::AnalogTexture => &[
                PortDesc {
                    name: "Audio",
                    kind: PortKind::Audio,
                },
                PortDesc {
                    name: "Flutter Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::SpectralEntropy => &[
                PortDesc {
                    name: "Spec",
                    kind: PortKind::Spectrum,
                },
                PortDesc {
                    name: "Entropy Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::Oscillator => &[PortDesc {
                name: "Freq Mod",
                kind: PortKind::Control,
            }],
            Self::EnvFollower => &[PortDesc {
                name: "Audio",
                kind: PortKind::Audio,
            }],
            Self::SvfFilter => &[
                PortDesc {
                    name: "Audio",
                    kind: PortKind::Audio,
                },
                PortDesc {
                    name: "Cut Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::FeedbackDelay => &[
                PortDesc {
                    name: "Audio",
                    kind: PortKind::Audio,
                },
                PortDesc {
                    name: "Time Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::Waveshaper => &[
                PortDesc {
                    name: "Audio",
                    kind: PortKind::Audio,
                },
                PortDesc {
                    name: "Drive Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::TimeConvolve | Self::FreqConvolve => &[PortDesc {
                name: "Audio",
                kind: PortKind::Audio,
            }],
            Self::MixMath => &[
                PortDesc {
                    name: "In A",
                    kind: PortKind::Audio,
                },
                PortDesc {
                    name: "In B",
                    kind: PortKind::Audio,
                },
                PortDesc {
                    name: "Mix Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::Gain => &[
                PortDesc {
                    name: "Audio",
                    kind: PortKind::Audio,
                },
                PortDesc {
                    name: "Amp Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::FftAnalysis => &[PortDesc {
                name: "Audio",
                kind: PortKind::Audio,
            }],
            Self::SpectralFilter
            | Self::SpectralGate
            | Self::SpectralFreeze
            | Self::SpectralShift => &[
                PortDesc {
                    name: "Spec",
                    kind: PortKind::Spectrum,
                },
                PortDesc {
                    name: "Mod",
                    kind: PortKind::Control,
                },
            ],
            Self::SpectralVocoder => &[
                PortDesc {
                    name: "Carrier",
                    kind: PortKind::Spectrum,
                },
                PortDesc {
                    name: "Mod Spec",
                    kind: PortKind::Spectrum,
                },
            ],
            Self::IfftSynthesis => &[PortDesc {
                name: "Spec",
                kind: PortKind::Spectrum,
            }],
            Self::ScopeProbe | Self::AudioOut => &[PortDesc {
                name: "Audio",
                kind: PortKind::Audio,
            }],
        }
    }

    pub const fn outputs(self) -> &'static [PortDesc] {
        match self {
            Self::AudioIn
            | Self::MidiSynth
            | Self::Oscillator
            | Self::NoiseGen
            | Self::AnalogTexture
            | Self::SvfFilter
            | Self::FeedbackDelay
            | Self::Waveshaper
            | Self::TimeConvolve
            | Self::FreqConvolve
            | Self::MixMath
            | Self::Gain
            | Self::IfftSynthesis
            | Self::ScopeProbe => &[PortDesc {
                name: "Audio",
                kind: PortKind::Audio,
            }],
            Self::Lfo | Self::EnvFollower | Self::ChaosDrift => &[PortDesc {
                name: "Ctrl",
                kind: PortKind::Control,
            }],
            Self::FftAnalysis
            | Self::SpectralFilter
            | Self::SpectralGate
            | Self::SpectralFreeze
            | Self::SpectralShift
            | Self::SpectralVocoder
            | Self::SpectralEntropy => &[PortDesc {
                name: "Spec",
                kind: PortKind::Spectrum,
            }],
            Self::AudioOut => &[],
        }
    }

    pub const fn params(self) -> &'static [ParamDesc] {
        const WAVE_CHOICES: &[&str] = &["Sine", "Triangle", "Saw", "Square"];
        const OSC_CHOICES: &[&str] = &["Sine", "Saw", "Square", "Noise"];
        const FILTER_CHOICES: &[&str] = &["LowPass", "HighPass", "BandPass", "Notch", "Peak"];
        const SHAPE_CHOICES: &[&str] = &["Soft Clip", "Hard Clip", "Wavefold"];
        const MIX_CHOICES: &[&str] = &["Add", "Crossfade", "Ring Mod"];
        const TIME_IR_CHOICES: &[&str] = &["LPF Sinc", "Slapback", "Comb Res", "Short Room"];
        const FREQ_IR_CHOICES: &[&str] = &["Warm Room", "Bright Hall", "Cab Sim", "LPF Sinc"];
        const OFF_ON: &[&str] = &["Off", "Robotize"];
        const NOISE_CHOICES: &[&str] = &[
            "White", "Pink", "Brown", "Blue", "Violet", "Velvet", "Vinyl", "TapeHiss",
        ];
        const DRIFT_CHOICES: &[&str] = &["Smooth", "RandWalk", "S & H", "Flutter"];

        match self {
            Self::AudioIn => &[ParamDesc {
                name: "Gain",
                min: 0.0,
                max: 2.0,
                default: 1.0,
                unit: "x",
                choices: None,
            }],
            Self::MidiSynth => &[
                ParamDesc {
                    name: "Wave",
                    min: 0.0,
                    max: 3.0,
                    default: 2.0,
                    unit: "",
                    choices: Some(WAVE_CHOICES),
                },
                ParamDesc {
                    name: "Attack",
                    min: 1.0,
                    max: 500.0,
                    default: 10.0,
                    unit: "ms",
                    choices: None,
                },
                ParamDesc {
                    name: "Release",
                    min: 10.0,
                    max: 2000.0,
                    default: 220.0,
                    unit: "ms",
                    choices: None,
                },
                ParamDesc {
                    name: "Gain",
                    min: 0.0,
                    max: 2.0,
                    default: 0.85,
                    unit: "x",
                    choices: None,
                },
            ],
            Self::Oscillator => &[
                ParamDesc {
                    name: "Wave",
                    min: 0.0,
                    max: 3.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(OSC_CHOICES),
                },
                ParamDesc {
                    name: "Freq",
                    min: 20.0,
                    max: 4000.0,
                    default: 220.0,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Amt",
                    min: 0.0,
                    max: 1000.0,
                    default: 80.0,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "Amp",
                    min: 0.0,
                    max: 1.0,
                    default: 0.35,
                    unit: "",
                    choices: None,
                },
            ],
            Self::Lfo => &[
                ParamDesc {
                    name: "Wave",
                    min: 0.0,
                    max: 3.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(WAVE_CHOICES),
                },
                ParamDesc {
                    name: "Rate",
                    min: 0.05,
                    max: 20.0,
                    default: 1.5,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "Depth",
                    min: 0.0,
                    max: 1.0,
                    default: 1.0,
                    unit: "",
                    choices: None,
                },
            ],
            Self::EnvFollower => &[
                ParamDesc {
                    name: "Attack",
                    min: 1.0,
                    max: 200.0,
                    default: 8.0,
                    unit: "ms",
                    choices: None,
                },
                ParamDesc {
                    name: "Release",
                    min: 5.0,
                    max: 1000.0,
                    default: 120.0,
                    unit: "ms",
                    choices: None,
                },
                ParamDesc {
                    name: "Gain",
                    min: 0.1,
                    max: 5.0,
                    default: 1.5,
                    unit: "x",
                    choices: None,
                },
            ],
            Self::NoiseGen => &[
                ParamDesc {
                    name: "Color",
                    min: 0.0,
                    max: 7.0,
                    default: 1.0, // Pink
                    unit: "",
                    choices: Some(NOISE_CHOICES),
                },
                ParamDesc {
                    name: "Level",
                    min: 0.0,
                    max: 1.0,
                    default: 0.18,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Density",
                    min: 0.0,
                    max: 1.0,
                    default: 0.45,
                    unit: "",
                    choices: None,
                },
            ],
            Self::ChaosDrift => &[
                ParamDesc {
                    name: "Mode",
                    min: 0.0,
                    max: 3.0,
                    default: 0.0, // Smooth Drift
                    unit: "",
                    choices: Some(DRIFT_CHOICES),
                },
                ParamDesc {
                    name: "Rate",
                    min: 0.05,
                    max: 25.0,
                    default: 1.8,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "Depth",
                    min: 0.0,
                    max: 1.0,
                    default: 0.85,
                    unit: "",
                    choices: None,
                },
            ],
            Self::AnalogTexture => &[
                ParamDesc {
                    name: "Wow/Flut",
                    min: 0.0,
                    max: 1.0,
                    default: 0.35,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Hiss",
                    min: 0.0,
                    max: 1.0,
                    default: 0.35,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Crackle",
                    min: 0.0,
                    max: 1.0,
                    default: 0.25,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Warmth",
                    min: 0.0,
                    max: 1.0,
                    default: 0.45,
                    unit: "",
                    choices: None,
                },
            ],
            Self::SpectralEntropy => &[
                ParamDesc {
                    name: "Phase Jit",
                    min: 0.0,
                    max: 1.0,
                    default: 0.22,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Shimmer",
                    min: 0.0,
                    max: 1.0,
                    default: 0.3,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Amt",
                    min: 0.0,
                    max: 0.8,
                    default: 0.25,
                    unit: "",
                    choices: None,
                },
            ],
            Self::SvfFilter => &[
                ParamDesc {
                    name: "Mode",
                    min: 0.0,
                    max: 4.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(FILTER_CHOICES),
                },
                ParamDesc {
                    name: "Cutoff",
                    min: 40.0,
                    max: 16000.0,
                    default: 1600.0,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "Q",
                    min: 0.5,
                    max: 12.0,
                    default: 1.2,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Amt",
                    min: 0.0,
                    max: 8000.0,
                    default: 1000.0,
                    unit: "Hz",
                    choices: None,
                },
            ],
            Self::FeedbackDelay => &[
                ParamDesc {
                    name: "Time",
                    min: 1.0,
                    max: 800.0,
                    default: 220.0,
                    unit: "ms",
                    choices: None,
                },
                ParamDesc {
                    name: "Feedback",
                    min: 0.0,
                    max: 0.92,
                    default: 0.45,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Damp",
                    min: 300.0,
                    max: 16000.0,
                    default: 4500.0,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Amt",
                    min: 0.0,
                    max: 25.0,
                    default: 3.0,
                    unit: "ms",
                    choices: None,
                },
                ParamDesc {
                    name: "Mix",
                    min: 0.0,
                    max: 1.0,
                    default: 0.4,
                    unit: "",
                    choices: None,
                },
            ],
            Self::Waveshaper => &[
                ParamDesc {
                    name: "Type",
                    min: 0.0,
                    max: 2.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(SHAPE_CHOICES),
                },
                ParamDesc {
                    name: "Drive",
                    min: 1.0,
                    max: 20.0,
                    default: 3.5,
                    unit: "x",
                    choices: None,
                },
                ParamDesc {
                    name: "Mix",
                    min: 0.0,
                    max: 1.0,
                    default: 0.8,
                    unit: "",
                    choices: None,
                },
            ],
            Self::TimeConvolve => &[
                ParamDesc {
                    name: "IR Preset",
                    min: 0.0,
                    max: 3.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(TIME_IR_CHOICES),
                },
                ParamDesc {
                    name: "Mix",
                    min: 0.0,
                    max: 1.0,
                    default: 0.65,
                    unit: "",
                    choices: None,
                },
            ],
            Self::FreqConvolve => &[
                ParamDesc {
                    name: "IR Preset",
                    min: 0.0,
                    max: 3.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(FREQ_IR_CHOICES),
                },
                ParamDesc {
                    name: "Mix",
                    min: 0.0,
                    max: 1.0,
                    default: 0.55,
                    unit: "",
                    choices: None,
                },
            ],
            Self::MixMath => &[
                ParamDesc {
                    name: "Op",
                    min: 0.0,
                    max: 2.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(MIX_CHOICES),
                },
                ParamDesc {
                    name: "Balance",
                    min: 0.0,
                    max: 1.0,
                    default: 0.5,
                    unit: "",
                    choices: None,
                },
            ],
            Self::Gain => &[
                ParamDesc {
                    name: "Gain",
                    min: 0.0,
                    max: 2.0,
                    default: 1.0,
                    unit: "x",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Depth",
                    min: 0.0,
                    max: 1.0,
                    default: 0.5,
                    unit: "",
                    choices: None,
                },
            ],
            Self::FftAnalysis | Self::IfftSynthesis | Self::ScopeProbe => &[],
            Self::SpectralFilter => &[
                ParamDesc {
                    name: "Low Cut",
                    min: 20.0,
                    max: 4000.0,
                    default: 80.0,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "High Cut",
                    min: 300.0,
                    max: 20000.0,
                    default: 8000.0,
                    unit: "Hz",
                    choices: None,
                },
                ParamDesc {
                    name: "Tilt",
                    min: -12.0,
                    max: 12.0,
                    default: 0.0,
                    unit: "dB",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Amt",
                    min: 0.0,
                    max: 12.0,
                    default: 4.0,
                    unit: "dB",
                    choices: None,
                },
            ],
            Self::SpectralGate => &[
                ParamDesc {
                    name: "Thresh",
                    min: 0.0,
                    max: 0.25,
                    default: 0.02,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Floor",
                    min: 0.0,
                    max: 1.0,
                    default: 0.05,
                    unit: "",
                    choices: None,
                },
            ],
            Self::SpectralFreeze => &[
                ParamDesc {
                    name: "Freeze",
                    min: 0.0,
                    max: 0.99,
                    default: 0.5,
                    unit: "",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Amt",
                    min: 0.0,
                    max: 0.5,
                    default: 0.2,
                    unit: "",
                    choices: None,
                },
            ],
            Self::SpectralShift => &[
                ParamDesc {
                    name: "Shift",
                    min: -32.0,
                    max: 32.0,
                    default: 0.0,
                    unit: "bins",
                    choices: None,
                },
                ParamDesc {
                    name: "Mod Amt",
                    min: 0.0,
                    max: 24.0,
                    default: 6.0,
                    unit: "bins",
                    choices: None,
                },
                ParamDesc {
                    name: "Phase",
                    min: 0.0,
                    max: 1.0,
                    default: 0.0,
                    unit: "",
                    choices: Some(OFF_ON),
                },
            ],
            Self::SpectralVocoder => &[ParamDesc {
                name: "Mix",
                min: 0.0,
                max: 1.0,
                default: 0.85,
                unit: "",
                choices: None,
            }],
            Self::AudioOut => &[ParamDesc {
                name: "Master",
                min: 0.0,
                max: 1.5,
                default: 0.9,
                unit: "x",
                choices: None,
            }],
        }
    }

    pub fn default_param_values(self) -> Vec<f32> {
        self.params().iter().map(|p| p.default).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeData {
    pub id: NodeId,
    pub kind: NodeKind,
    pub pos: [f32; 2],
    pub params: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wire {
    pub from_node: NodeId,
    pub from_port: usize,
    pub to_node: NodeId,
    pub to_port: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchGraph {
    pub nodes: Vec<NodeData>,
    pub wires: Vec<Wire>,
    pub next_node_id: NodeId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarterPreset {
    MidiSynthFilterLfo,
    OrganicAnalogTape,
    TapeEchoChorus,
    SpectralShiftFreeze,
    SpectralVocoder,
    PartitionedRoomConv,
}

impl StarterPreset {
    pub const ALL: &'static [Self] = &[
        Self::MidiSynthFilterLfo,
        Self::OrganicAnalogTape,
        Self::TapeEchoChorus,
        Self::SpectralShiftFreeze,
        Self::SpectralVocoder,
        Self::PartitionedRoomConv,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::MidiSynthFilterLfo => "Synth + LFO Filter",
            Self::OrganicAnalogTape => "Organic Analog Tape",
            Self::TapeEchoChorus => "Tape Echo",
            Self::SpectralShiftFreeze => "STFT Shift/Freeze",
            Self::SpectralVocoder => "STFT Vocoder",
            Self::PartitionedRoomConv => "FFT Room Conv",
        }
    }
}

impl Default for PatchGraph {
    fn default() -> Self {
        Self::from_preset(StarterPreset::MidiSynthFilterLfo)
    }
}

impl PatchGraph {
    pub fn empty() -> Self {
        Self {
            nodes: Vec::new(),
            wires: Vec::new(),
            next_node_id: 1,
        }
    }

    pub fn add_node(&mut self, kind: NodeKind, pos: [f32; 2]) -> NodeId {
        let id = self.next_node_id;
        self.next_node_id += 1;
        self.nodes.push(NodeData {
            id,
            kind,
            pos,
            params: kind.default_param_values(),
        });
        id
    }

    pub fn set_param(&mut self, node_id: NodeId, idx: usize, value: f32) {
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == node_id) {
            if let Some(slot) = node.params.get_mut(idx) {
                *slot = value;
            }
        }
    }

    pub fn remove_node(&mut self, node_id: NodeId) {
        self.nodes.retain(|n| n.id != node_id);
        self.wires
            .retain(|w| w.from_node != node_id && w.to_node != node_id);
    }

    /// Connects `(from_node, from_port)` -> `(to_node, to_port)` if port kinds are compatible.
    /// Replaces any existing wire going into `(to_node, to_port)` (1 wire per input socket).
    pub fn connect(
        &mut self,
        from_node: NodeId,
        from_port: usize,
        to_node: NodeId,
        to_port: usize,
    ) -> Result<(), String> {
        if from_node == to_node {
            return Err("Cannot connect a node to itself".into());
        }
        let src = self
            .nodes
            .iter()
            .find(|n| n.id == from_node)
            .ok_or("Source node not found")?;
        let dst = self
            .nodes
            .iter()
            .find(|n| n.id == to_node)
            .ok_or("Destination node not found")?;

        let src_port = src
            .kind
            .outputs()
            .get(from_port)
            .ok_or("Invalid source port")?;
        let dst_port = dst
            .kind
            .inputs()
            .get(to_port)
            .ok_or("Invalid destination port")?;

        if !src_port.kind.can_connect_to(dst_port.kind) {
            return Err(format!(
                "Incompatible ports: {:?} cannot connect to {:?}",
                src_port.kind, dst_port.kind
            ));
        }

        self.wires
            .retain(|w| !(w.to_node == to_node && w.to_port == to_port));
        self.wires.push(Wire {
            from_node,
            from_port,
            to_node,
            to_port,
        });
        Ok(())
    }

    pub fn disconnect_input(&mut self, to_node: NodeId, to_port: usize) {
        self.wires
            .retain(|w| !(w.to_node == to_node && w.to_port == to_port));
    }

    pub fn from_preset(preset: StarterPreset) -> Self {
        let mut g = Self::empty();
        match preset {
            StarterPreset::MidiSynthFilterLfo => {
                let audio_in = g.add_node(NodeKind::AudioIn, [30.0, 40.0]);
                let synth = g.add_node(NodeKind::MidiSynth, [30.0, 165.0]);
                let mix = g.add_node(NodeKind::MixMath, [245.0, 90.0]);
                let lfo = g.add_node(NodeKind::Lfo, [245.0, 260.0]);
                let svf = g.add_node(NodeKind::SvfFilter, [465.0, 110.0]);
                let probe = g.add_node(NodeKind::ScopeProbe, [685.0, 130.0]);
                let out = g.add_node(NodeKind::AudioOut, [850.0, 130.0]);

                g.set_param(svf, 1, 1_400.0);
                g.set_param(svf, 2, 2.5);
                g.set_param(svf, 3, 900.0);
                g.set_param(lfo, 1, 1.2);

                let _ = g.connect(audio_in, 0, mix, 0);
                let _ = g.connect(synth, 0, mix, 1);
                let _ = g.connect(mix, 0, svf, 0);
                let _ = g.connect(lfo, 0, svf, 1);
                let _ = g.connect(svf, 0, probe, 0);
                let _ = g.connect(probe, 0, out, 0);
            }
            StarterPreset::OrganicAnalogTape => {
                let synth = g.add_node(NodeKind::MidiSynth, [20.0, 30.0]);
                let noise = g.add_node(NodeKind::NoiseGen, [20.0, 220.0]);
                let mix = g.add_node(NodeKind::MixMath, [225.0, 100.0]);
                let drift = g.add_node(NodeKind::ChaosDrift, [225.0, 265.0]);
                let svf = g.add_node(NodeKind::SvfFilter, [430.0, 95.0]);
                let tape = g.add_node(NodeKind::AnalogTexture, [640.0, 95.0]);
                let room = g.add_node(NodeKind::FreqConvolve, [850.0, 115.0]);
                let out = g.add_node(NodeKind::AudioOut, [1055.0, 125.0]);

                g.set_param(noise, 0, 6.0); // Vinyl Crackle
                g.set_param(noise, 1, 0.12);
                g.set_param(noise, 2, 0.35);
                g.set_param(drift, 0, 0.0); // Smooth Drift
                g.set_param(drift, 1, 1.4);
                g.set_param(svf, 1, 1_800.0);
                g.set_param(svf, 2, 1.8);
                g.set_param(svf, 3, 750.0);
                g.set_param(tape, 0, 0.45); // Wow/Flutter
                g.set_param(tape, 1, 0.35); // Tape Hiss
                g.set_param(tape, 2, 0.25); // Crackle
                g.set_param(tape, 3, 0.55); // Warmth
                g.set_param(room, 0, 0.0); // Warm Room
                g.set_param(room, 1, 0.35);

                let _ = g.connect(synth, 0, mix, 0);
                let _ = g.connect(noise, 0, mix, 1);
                let _ = g.connect(mix, 0, svf, 0);
                let _ = g.connect(drift, 0, svf, 1);
                let _ = g.connect(svf, 0, tape, 0);
                let _ = g.connect(drift, 0, tape, 1);
                let _ = g.connect(tape, 0, room, 0);
                let _ = g.connect(room, 0, out, 0);
            }
            StarterPreset::TapeEchoChorus => {
                let audio_in = g.add_node(NodeKind::AudioIn, [30.0, 40.0]);
                let synth = g.add_node(NodeKind::MidiSynth, [30.0, 165.0]);
                let mix = g.add_node(NodeKind::MixMath, [245.0, 85.0]);
                let lfo = g.add_node(NodeKind::Lfo, [245.0, 255.0]);
                let delay = g.add_node(NodeKind::FeedbackDelay, [470.0, 85.0]);
                let shape = g.add_node(NodeKind::Waveshaper, [695.0, 110.0]);
                let out = g.add_node(NodeKind::AudioOut, [905.0, 120.0]);

                g.set_param(lfo, 1, 0.7);
                g.set_param(delay, 0, 240.0);
                g.set_param(delay, 1, 0.55);
                g.set_param(delay, 3, 4.0);
                g.set_param(delay, 4, 0.45);
                g.set_param(shape, 1, 2.2);

                let _ = g.connect(audio_in, 0, mix, 0);
                let _ = g.connect(synth, 0, mix, 1);
                let _ = g.connect(mix, 0, delay, 0);
                let _ = g.connect(lfo, 0, delay, 1);
                let _ = g.connect(delay, 0, shape, 0);
                let _ = g.connect(shape, 0, out, 0);
            }
            StarterPreset::SpectralShiftFreeze => {
                let synth = g.add_node(NodeKind::MidiSynth, [25.0, 45.0]);
                let audio_in = g.add_node(NodeKind::AudioIn, [25.0, 235.0]);
                let mix = g.add_node(NodeKind::MixMath, [225.0, 110.0]);
                let fft = g.add_node(NodeKind::FftAnalysis, [425.0, 120.0]);
                let lfo = g.add_node(NodeKind::Lfo, [425.0, 240.0]);
                let shift = g.add_node(NodeKind::SpectralShift, [605.0, 100.0]);
                let freeze = g.add_node(NodeKind::SpectralFreeze, [810.0, 100.0]);
                let ifft = g.add_node(NodeKind::IfftSynthesis, [1010.0, 115.0]);
                let out = g.add_node(NodeKind::AudioOut, [1180.0, 115.0]);

                g.set_param(lfo, 1, 0.5);
                g.set_param(shift, 0, 2.0);
                g.set_param(shift, 1, 5.0);
                g.set_param(freeze, 0, 0.65);

                let _ = g.connect(synth, 0, mix, 0);
                let _ = g.connect(audio_in, 0, mix, 1);
                let _ = g.connect(mix, 0, fft, 0);
                let _ = g.connect(fft, 0, shift, 0);
                let _ = g.connect(lfo, 0, shift, 1);
                let _ = g.connect(shift, 0, freeze, 0);
                let _ = g.connect(freeze, 0, ifft, 0);
                let _ = g.connect(ifft, 0, out, 0);
            }
            StarterPreset::SpectralVocoder => {
                let synth = g.add_node(NodeKind::MidiSynth, [25.0, 35.0]);
                let osc = g.add_node(NodeKind::Oscillator, [25.0, 230.0]);
                let fft_c = g.add_node(NodeKind::FftAnalysis, [250.0, 65.0]);
                let fft_m = g.add_node(NodeKind::FftAnalysis, [250.0, 250.0]);
                let voc = g.add_node(NodeKind::SpectralVocoder, [450.0, 145.0]);
                let ifft = g.add_node(NodeKind::IfftSynthesis, [665.0, 145.0]);
                let out = g.add_node(NodeKind::AudioOut, [850.0, 145.0]);

                g.set_param(osc, 0, 1.0); // Saw modulator
                g.set_param(osc, 1, 140.0);

                let _ = g.connect(synth, 0, fft_c, 0);
                let _ = g.connect(osc, 0, fft_m, 0);
                let _ = g.connect(fft_c, 0, voc, 0);
                let _ = g.connect(fft_m, 0, voc, 1);
                let _ = g.connect(voc, 0, ifft, 0);
                let _ = g.connect(ifft, 0, out, 0);
            }
            StarterPreset::PartitionedRoomConv => {
                let audio_in = g.add_node(NodeKind::AudioIn, [30.0, 40.0]);
                let synth = g.add_node(NodeKind::MidiSynth, [30.0, 175.0]);
                let mix = g.add_node(NodeKind::MixMath, [245.0, 95.0]);
                let conv = g.add_node(NodeKind::FreqConvolve, [465.0, 100.0]);
                let probe = g.add_node(NodeKind::ScopeProbe, [685.0, 115.0]);
                let out = g.add_node(NodeKind::AudioOut, [860.0, 115.0]);

                g.set_param(conv, 0, 0.0); // Warm Room
                g.set_param(conv, 1, 0.55);

                let _ = g.connect(audio_in, 0, mix, 0);
                let _ = g.connect(synth, 0, mix, 1);
                let _ = g.connect(mix, 0, conv, 0);
                let _ = g.connect(conv, 0, probe, 0);
                let _ = g.connect(probe, 0, out, 0);
            }
        }
        g
    }
}
