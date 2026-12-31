pub mod convolution;
pub mod debug;
pub mod delay;
pub mod fft;
pub mod filter;
pub mod modulators;
pub mod noise;
pub mod stft;
pub mod synth;
pub mod test_signals;
pub mod wav;

pub use convolution::{
    convolve_freq, convolve_time, FreqDomainConvolver, TimeDomainConvolver,
};
pub use debug::{FrameDebugger, FrameRecord, FrameStats, FrameTap};
pub use delay::DelayLine;
pub use fft::{
    analyze_spectrum, apply_window, design_lowpass_fir, fft_in_place, ifft_in_place, irfft, rfft,
    Complex, SpectrumBin, SpectrumSnapshot, WindowType,
};
pub use filter::{DcBlocker, FilterMode, Smoother, SvfFilter};
pub use modulators::{EnvelopeFollower, Lfo, LfoWaveform};
pub use noise::{
    spectral_entropy, AnalogTexture, DriftMode, FastRng, NoiseColor, NoiseGenerator, OrganicDrift,
};
pub use stft::{
    enforce_hermitian_symmetry, spectral_filter_and_tilt, spectral_freeze, spectral_gate,
    spectral_shift, spectral_vocode, StftAnalyzer, StftContext, StftProcessor, StftSynthesizer,
};
pub use synth::{midi_note_to_freq, AdsrParams, PolySynthEngine, Waveform, MAX_VOICES};
pub use test_signals::{
    impulse, log_chirp, measure_thd_n, measure_transfer_function, pink_noise, sine_wave, step,
    white_noise, TransferFunction,
};
pub use wav::{read_wav, write_wav_f32, write_wav_f32_interleaved, WavData};
