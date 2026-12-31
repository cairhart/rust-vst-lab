pub mod editor;
pub mod emulator;

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;

use crate::editor::{WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::emulator::{GbaRunner, GbaShared};

#[derive(Params)]
pub struct GbaVstParams {
    #[persist = "editor-state"]
    editor_state: Arc<EguiState>,

    /// Persisted ROM path so DAW projects reopen with the same GBA ROM loaded.
    #[persist = "rom-path"]
    rom_path: Arc<Mutex<String>>,
}

impl Default for GbaVstParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(WINDOW_WIDTH, WINDOW_HEIGHT),
            rom_path: Arc::new(Mutex::new(String::new())),
        }
    }
}

pub struct GbaVst {
    params: Arc<GbaVstParams>,
    shared: Arc<GbaShared>,
    _runner: GbaRunner,
}

impl Default for GbaVst {
    fn default() -> Self {
        let shared = Arc::new(GbaShared::new(44_100));
        let runner = GbaRunner::spawn(Arc::clone(&shared));
        Self {
            params: Arc::new(GbaVstParams::default()),
            shared,
            _runner: runner,
        }
    }
}

impl Plugin for GbaVst {
    const NAME: &'static str = "GBA";
    const VENDOR: &'static str = "Rust VST Lab";
    const URL: &'static str = "https://github.com/rust-vst-lab";
    const EMAIL: &'static str = "dev@rust-vst-lab.local";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    // Stereo instrument output — drop onto a track in Ableton and chain into Bellify or any FX!
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: None,
        main_output_channels: NonZeroU32::new(2),
        aux_input_ports: &[],
        aux_output_ports: &[],
        names: PortNames::const_default(),
    }];

    // Ableton Live requires VST3 instruments to expose an event input bus
    const MIDI_INPUT: MidiConfig = MidiConfig::Basic;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(
            self.params.editor_state.clone(),
            Arc::clone(&self.shared),
            Arc::clone(&self.params.rom_path),
        )
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        self.shared
            .set_host_sample_rate(buffer_config.sample_rate.round() as u32);

        // Auto-reload persisted ROM if a DAW project saved a path that still exists on disk
        if !self.shared.is_rom_loaded() {
            if let Ok(saved) = self.params.rom_path.lock() {
                if !saved.is_empty() {
                    let path = PathBuf::from(saved.as_str());
                    if path.is_file() {
                        self.shared.request_load_rom(path);
                    }
                }
            }
        }
        true
    }

    fn reset(&mut self) {
        self.shared.audio_ring.request_clear();
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        _context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let num_samples = buffer.samples();
        if num_samples == 0 {
            return ProcessStatus::KeepAlive;
        }

        let slices = buffer.as_slice();
        let channels = slices.len();
        if channels >= 2 {
            let (left_slice, rest) = slices.split_at_mut(1);
            let left = &mut left_slice[0];
            let right = &mut rest[0];
            for i in 0..num_samples {
                if let Some([l, r]) = self.shared.audio_ring.pop() {
                    left[i] = l;
                    right[i] = r;
                } else {
                    left[i] = 0.0;
                    right[i] = 0.0;
                }
            }
        } else if channels == 1 {
            let mono = &mut slices[0];
            for i in 0..num_samples {
                if let Some([l, r]) = self.shared.audio_ring.pop() {
                    mono[i] = 0.5 * (l + r);
                } else {
                    mono[i] = 0.0;
                }
            }
        }

        ProcessStatus::KeepAlive
    }
}

impl ClapPlugin for GbaVst {
    const CLAP_ID: &'static str = "com.rust-vst-lab.gba-vst";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Game Boy Advance emulator audio instrument powered by mGBA");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::Instrument,
        ClapFeature::Synthesizer,
        ClapFeature::Stereo,
    ];
}

impl Vst3Plugin for GbaVst {
    const VST3_CLASS_ID: [u8; 16] = *b"RustLabGbaEmuVst";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument];
}

nih_export_clap!(GbaVst);
nih_export_vst3!(GbaVst);
