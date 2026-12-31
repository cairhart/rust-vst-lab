# rust-vst-lab

A multi-plugin Rust workspace for writing, unit-testing, and bundling **VST3**, **CLAP**, and **Standalone** audio/MIDI plugins with [`nih-plug`](https://github.com/robbert-vdh/nih-plug).

## Workspace Layout

| Crate | Type | What it does |
| :--- | :--- | :--- |
| **`crates/dsp_core`** | Shared DSP Library | Radix-2 FFT/IFFT & spectral peak analysis, real-time STFT overlap-add (`StftProcessor`), time-domain & partitioned FFT convolution, TPT SVF filters, DC blocker, parameter smoother, fractional cubic `DelayLine`, `Lfo` / `EnvelopeFollower`, WAV reader/writer, test signal generators + transfer-function/THD+N measurement, and `FrameDebugger` / `FrameTap` |
| **`plugins/orbit_arp`** | 3D Wireframe Arpeggiator + Synth | Green-on-black interactive 3D wireframe sphere: drag & flick to spin indefinitely along any 3D axis; spin speed, direction, tilt, and roll drive sample-accurate MIDI arpeggios + built-in organic synth with full tunable parameters |
| **`plugins/node_dsp`** | Visual Node-and-Wire FX + Synth | Interactive Blender/Max-style modular DSP canvas inside a VST3/CLAP/Standalone window: 21 time-domain, STFT frequency-domain, convolution, and modulation nodes, typed Audio/Spectrum/Control cables, 5 starter presets, live waveform + FFT scopes, and DAW patch persistence |
| **`plugins/poly_synth`** | MIDI → Sound | 16-voice polyphonic synthesizer (PolyBLEP Saw/Square + Sine/Triangle, ADSR envelope, 1-pole low-pass filter, gain) |
| **`plugins/chord_gen`** | MIDI → MIDI | Chord generator (Major, Minor, Sus2/4, Power, Maj7/Min7, Octaves + transpose & velocity scale) with stuck-note prevention |

Each plugin separates its **pure-Rust DSP / MIDI engine** (`dsp.rs` / `engine.rs`) from the thin `nih-plug` wrapper (`lib.rs`), so you can iterate, inspect frames, and unit-test without opening a DAW.

---

## Quickstart Commands

### 1. Run Pure-Rust DSP, FFT, Convolution & MIDI Unit Tests
```bash
cargo test
```

### 2. Debug Audio Frame-by-Frame (Time + FFT Spectrum + Convolution)
```bash
cargo run -p poly_synth --example debug_frames
# Optionally dump dry & convolved 32-bit float WAV files into target/:
cargo run -p poly_synth --example debug_frames -- --write-wav
```

### 3. Test Live in Standalone Mode (No DAW Required)
```bash
# Launch the interactive NodeDSP visual patcher standalone (includes a "Hold Test Chord" button!):
cargo run -p node_dsp --bin node_dsp_standalone --release

# Or run PolySynth standalone (pass --midi-input "" to list MIDI devices):
cargo run -p poly_synth --bin poly_synth_standalone --release
```

### 4. Build VST3 & CLAP Bundles
```bash
cargo xtask bundle node_dsp --release
cargo xtask bundle poly_synth --release
cargo xtask bundle chord_gen --release
```
Compiled bundles are written to `target/bundled/`:
* `target/bundled/NodeDSP.vst3` / `target/bundled/NodeDSP.clap`
* `target/bundled/PolySynth.vst3` / `target/bundled/PolySynth.clap`
* `target/bundled/ChordGen.vst3` / `target/bundled/ChordGen.clap`

### 4. Build & Install Straight Into Your macOS DAW Plugin Folders
```bash
./scripts/install-plugins.sh
# Or install a single plugin:
./scripts/install-plugins.sh poly_synth
```
Copies bundles into:
* `~/Library/Audio/Plug-Ins/VST3/`
* `~/Library/Audio/Plug-Ins/CLAP/`

Then rescan plugins in Ableton Live, Reaper, Bitwig, FL Studio, etc.

### 5. Stress-Test VST3 Compliance with `pluginval` (Optional)
Download [`pluginval`](https://github.com/Tracktion/pluginval/releases) (or `brew install --cask pluginval`), then run:
```bash
pluginval --strictness-level 10 --validate "./target/bundled/PolySynth.vst3"
pluginval --strictness-level 10 --validate "./target/bundled/ChordGen.vst3"
```

---

## Adding a New Plugin

1. Duplicate `plugins/poly_synth` (for an instrument/effect) or `plugins/chord_gen` (for MIDI FX) into `plugins/my_plugin`.
2. Add `"plugins/my_plugin"` to `members` in root `Cargo.toml` and add a `[my_plugin]` entry in `bundler.toml`.
3. Change `CLAP_ID` and the 16-byte `VST3_CLASS_ID` so DAWs identify it uniquely.
4. Keep `assert_process_allocs` enabled during dev—it immediately catches accidental heap allocations on the real-time audio thread!
