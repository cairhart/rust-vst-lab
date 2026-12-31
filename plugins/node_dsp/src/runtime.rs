use std::collections::{HashMap, VecDeque};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use dsp_core::{
    design_lowpass_fir, spectral_entropy, spectral_filter_and_tilt, spectral_freeze, spectral_gate,
    spectral_shift, spectral_vocode, white_noise, AdsrParams, AnalogTexture, Complex, DcBlocker,
    DelayLine, DriftMode, EnvelopeFollower, FastRng, FilterMode, FreqDomainConvolver, Lfo,
    LfoWaveform, NoiseColor, NoiseGenerator, OrganicDrift, PolySynthEngine, StftAnalyzer,
    StftContext, StftSynthesizer, SvfFilter, TimeDomainConvolver, Waveform,
};

use crate::model::{NodeId, NodeKind, PatchGraph, PortKind};

pub const STFT_FFT_SIZE: usize = 512;
pub const STFT_HOP_SIZE: usize = 128;
pub const MAX_SUBBLOCK: usize = STFT_HOP_SIZE;
pub const SCOPE_SAMPLES: usize = 512;

#[derive(Debug, Clone, Copy)]
pub struct MidiMsg {
    pub timing: u32,
    pub is_note_on: bool,
    pub channel: u8,
    pub note: u8,
    pub velocity: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct ScopeFrame {
    pub samples: [f32; SCOPE_SAMPLES],
    pub sample_rate: f32,
    pub peak: f32,
    pub rms_db: f32,
}

impl Default for ScopeFrame {
    fn default() -> Self {
        Self {
            samples: [0.0; SCOPE_SAMPLES],
            sample_rate: 48_000.0,
            peak: 0.0,
            rms_db: -120.0,
        }
    }
}

/// Thread-safe lock-free parameter table shared between UI and audio threads.
/// Sliders update `AtomicU32` bit-patterns directly without rebuilding the audio graph.
#[derive(Default)]
pub struct ParamBank {
    slots: HashMap<(NodeId, usize), Arc<AtomicU32>>,
}

impl ParamBank {
    pub fn get_or_create(&mut self, node_id: NodeId, param_idx: usize, initial: f32) -> Arc<AtomicU32> {
        self.slots
            .entry((node_id, param_idx))
            .or_insert_with(|| Arc::new(AtomicU32::new(initial.to_bits())))
            .clone()
    }

    pub fn set(&mut self, node_id: NodeId, param_idx: usize, value: f32) {
        let slot = self.get_or_create(node_id, param_idx, value);
        slot.store(value.to_bits(), Ordering::Relaxed);
    }

    pub fn sync_from_graph(&mut self, graph: &PatchGraph) {
        for node in &graph.nodes {
            for (idx, &val) in node.params.iter().enumerate() {
                self.set(node.id, idx, val);
            }
        }
    }
}

#[inline]
fn read_param(params: &[Arc<AtomicU32>], idx: usize, default: f32) -> f32 {
    params
        .get(idx)
        .map(|a| f32::from_bits(a.load(Ordering::Relaxed)))
        .unwrap_or(default)
}

#[derive(Clone)]
struct SpectrumBus {
    bins: [Complex; STFT_FFT_SIZE],
    ready: bool,
    frame_index: u64,
}

impl Default for SpectrumBus {
    fn default() -> Self {
        Self {
            bins: [Complex::ZERO; STFT_FFT_SIZE],
            ready: false,
            frame_index: 0,
        }
    }
}

enum NodeState {
    AudioIn,
    MidiSynth {
        engine: PolySynthEngine,
    },
    Oscillator {
        phase: f32,
        rng: u64,
    },
    Lfo {
        lfo: Lfo,
    },
    EnvFollower {
        ef: EnvelopeFollower,
    },
    NoiseGen {
        gen: NoiseGenerator,
    },
    ChaosDrift {
        drift: OrganicDrift,
    },
    AnalogTexture {
        tape: AnalogTexture,
    },
    SpectralEntropy {
        rng: FastRng,
    },
    SvfFilter {
        svf: SvfFilter,
    },
    FeedbackDelay {
        delay: DelayLine,
        damp: SvfFilter,
        dc: DcBlocker,
    },
    Waveshaper {
        dc: DcBlocker,
    },
    TimeConvolve {
        convolvers: Vec<TimeDomainConvolver>,
    },
    FreqConvolve {
        convolvers: Vec<FreqDomainConvolver>,
        scratch: [f32; MAX_SUBBLOCK],
    },
    MixMath,
    Gain,
    FftAnalysis {
        analyzer: StftAnalyzer,
    },
    SpectralFilter,
    SpectralGate,
    SpectralFreeze {
        memory: [f32; STFT_FFT_SIZE / 2 + 1],
    },
    SpectralShift {
        scratch: [Complex; STFT_FFT_SIZE],
    },
    SpectralVocoder,
    IfftSynthesis {
        synth: StftSynthesizer,
    },
    ScopeProbe,
    AudioOut {
        dc: DcBlocker,
    },
}

struct CompiledNode {
    params: Vec<Arc<AtomicU32>>,
    audio_in: [Option<usize>; 3],
    spec_in: [Option<usize>; 2],
    audio_out: Option<usize>,
    spec_out: Option<usize>,
    state: NodeState,
}

/// Pre-allocated, topologically sorted DSP patch ready for zero-allocation execution on the audio thread.
pub struct CompiledPatch {
    sample_rate: f32,
    steps: Vec<CompiledNode>,
    audio_buses: Vec<[f32; MAX_SUBBLOCK]>,
    spectrum_buses: Vec<SpectrumBus>,
    audio_in_bus: [f32; MAX_SUBBLOCK],
    master_out_bus: [f32; MAX_SUBBLOCK],
    has_scope_probe: bool,
    scope_accum: [f32; SCOPE_SAMPLES],
    scope_pos: usize,
}

impl CompiledPatch {
    /// Compiles a visual [`PatchGraph`] into a real-time safe [`CompiledPatch`].
    ///
    /// Rejects cycles cleanly via Kahn's topological sort.
    pub fn compile(
        graph: &PatchGraph,
        sample_rate: f32,
        param_bank: &mut ParamBank,
    ) -> Result<Self, String> {
        let sr = sample_rate.max(1.0);
        let node_map: HashMap<NodeId, usize> = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id, i))
            .collect();

        // Build adjacency list and in-degrees for Kahn's topological sort
        let n_nodes = graph.nodes.len();
        let mut in_degree = vec![0usize; n_nodes];
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n_nodes];

        for wire in &graph.wires {
            let Some(&u) = node_map.get(&wire.from_node) else {
                continue;
            };
            let Some(&v) = node_map.get(&wire.to_node) else {
                continue;
            };
            adj[u].push(v);
            in_degree[v] += 1;
        }

        let mut queue = VecDeque::new();
        for (i, &deg) in in_degree.iter().enumerate() {
            if deg == 0 {
                queue.push_back(i);
            }
        }

        let mut topo_order = Vec::with_capacity(n_nodes);
        while let Some(u) = queue.pop_front() {
            topo_order.push(u);
            for &v in &adj[u] {
                in_degree[v] -= 1;
                if in_degree[v] == 0 {
                    queue.push_back(v);
                }
            }
        }

        if topo_order.len() != n_nodes {
            return Err("Graph contains a feedback cycle! Use the Feedback Delay node for feedback loops.".into());
        }

        // Assign output buses for every node output port
        let mut audio_bus_map: HashMap<(NodeId, usize), usize> = HashMap::new();
        let mut spec_bus_map: HashMap<(NodeId, usize), usize> = HashMap::new();
        let mut next_audio_bus = 0usize;
        let mut next_spec_bus = 0usize;

        for &idx in &topo_order {
            let node = &graph.nodes[idx];
            for (port_idx, port) in node.kind.outputs().iter().enumerate() {
                match port.kind {
                    PortKind::Audio | PortKind::Control => {
                        audio_bus_map.insert((node.id, port_idx), next_audio_bus);
                        next_audio_bus += 1;
                    }
                    PortKind::Spectrum => {
                        spec_bus_map.insert((node.id, port_idx), next_spec_bus);
                        next_spec_bus += 1;
                    }
                }
            }
        }

        // Build compiled steps
        let mut steps = Vec::with_capacity(n_nodes);
        let mut has_scope_probe = false;

        for &idx in &topo_order {
            let node = &graph.nodes[idx];
            let mut audio_in = [None; 3];
            let mut spec_in = [None; 2];

            for (in_idx, in_port) in node.kind.inputs().iter().enumerate() {
                if let Some(wire) = graph
                    .wires
                    .iter()
                    .find(|w| w.to_node == node.id && w.to_port == in_idx)
                {
                    match in_port.kind {
                        PortKind::Audio | PortKind::Control => {
                            if in_idx < audio_in.len() {
                                audio_in[in_idx] =
                                    audio_bus_map.get(&(wire.from_node, wire.from_port)).copied();
                            }
                        }
                        PortKind::Spectrum => {
                            if in_idx < spec_in.len() {
                                spec_in[in_idx] =
                                    spec_bus_map.get(&(wire.from_node, wire.from_port)).copied();
                            }
                        }
                    }
                }
            }

            let audio_out = audio_bus_map.get(&(node.id, 0)).copied();
            let spec_out = spec_bus_map.get(&(node.id, 0)).copied();

            let defaults = node.kind.default_param_values();
            let params: Vec<Arc<AtomicU32>> = defaults
                .iter()
                .enumerate()
                .map(|(p_idx, &def)| {
                    let val = node.params.get(p_idx).copied().unwrap_or(def);
                    param_bank.get_or_create(node.id, p_idx, val)
                })
                .collect();

            if node.kind == NodeKind::ScopeProbe {
                has_scope_probe = true;
            }

            let state = create_node_state(node.kind, node.id, sr);

            steps.push(CompiledNode {
                params,
                audio_in,
                spec_in,
                audio_out,
                spec_out,
                state,
            });
        }

        Ok(Self {
            sample_rate: sr,
            steps,
            audio_buses: vec![[0.0; MAX_SUBBLOCK]; next_audio_bus],
            spectrum_buses: vec![SpectrumBus::default(); next_spec_bus],
            audio_in_bus: [0.0; MAX_SUBBLOCK],
            master_out_bus: [0.0; MAX_SUBBLOCK],
            has_scope_probe,
            scope_accum: [0.0; SCOPE_SAMPLES],
            scope_pos: 0,
        })
    }

    pub fn reset(&mut self) {
        for bus in &mut self.audio_buses {
            bus.fill(0.0);
        }
        for bus in &mut self.spectrum_buses {
            bus.bins.fill(Complex::ZERO);
            bus.ready = false;
            bus.frame_index = 0;
        }
        self.scope_accum.fill(0.0);
        self.scope_pos = 0;

        for step in &mut self.steps {
            match &mut step.state {
                NodeState::MidiSynth { engine } => engine.reset(),
                NodeState::Oscillator { phase, .. } => *phase = 0.0,
                NodeState::Lfo { lfo } => lfo.reset(),
                NodeState::EnvFollower { ef } => ef.reset(),
                NodeState::NoiseGen { gen } => gen.reset(),
                NodeState::ChaosDrift { drift } => drift.reset(),
                NodeState::AnalogTexture { tape } => tape.reset(),
                NodeState::SvfFilter { svf } => svf.reset(),
                NodeState::FeedbackDelay { delay, damp, dc } => {
                    delay.reset();
                    damp.reset();
                    dc.reset();
                }
                NodeState::Waveshaper { dc } => dc.reset(),
                NodeState::TimeConvolve { convolvers } => {
                    for c in convolvers {
                        c.reset();
                    }
                }
                NodeState::FreqConvolve { convolvers, .. } => {
                    for c in convolvers {
                        c.reset();
                    }
                }
                NodeState::FftAnalysis { analyzer } => analyzer.reset(),
                NodeState::SpectralFreeze { memory } => memory.fill(0.0),
                NodeState::IfftSynthesis { synth } => synth.reset(),
                NodeState::AudioOut { dc } => dc.reset(),
                _ => {}
            }
        }
    }

    /// Processes an arbitrary host audio block in place with **zero heap allocations**.
    pub fn process_block(
        &mut self,
        input_mono: &[f32],
        output_mono: &mut [f32],
        midi_events: &[MidiMsg],
        mut scope_tx: Option<&mut rtrb::Producer<ScopeFrame>>,
    ) {
        let total = input_mono.len().min(output_mono.len());
        let mut offset = 0usize;
        let mut midi_cursor = 0usize;

        while offset < total {
            let chunk_len = (total - offset).min(MAX_SUBBLOCK);
            let chunk_end = offset + chunk_len;

            // Dispatch MIDI events falling inside this sub-block to all MidiSynth nodes
            while midi_cursor < midi_events.len() && (midi_events[midi_cursor].timing as usize) < chunk_end {
                let ev = midi_events[midi_cursor];
                for step in &mut self.steps {
                    if let NodeState::MidiSynth { engine } = &mut step.state {
                        if ev.is_note_on {
                            engine.note_on(ev.channel, ev.note, ev.velocity);
                        } else {
                            engine.note_off(ev.channel, ev.note);
                        }
                    }
                }
                midi_cursor += 1;
            }

            self.audio_in_bus[..chunk_len].copy_from_slice(&input_mono[offset..chunk_end]);
            self.master_out_bus[..chunk_len].fill(0.0);

            self.process_subblock(chunk_len, scope_tx.as_deref_mut());

            output_mono[offset..chunk_end].copy_from_slice(&self.master_out_bus[..chunk_len]);
            offset = chunk_end;
        }
    }

    fn process_subblock(
        &mut self,
        n: usize,
        mut scope_tx: Option<&mut rtrb::Producer<ScopeFrame>>,
    ) {
        let sr = self.sample_rate;
        let has_probe = self.has_scope_probe;
        let mut probe_captured = false;

        for step in &mut self.steps {
            match &mut step.state {
                NodeState::AudioIn => {
                    let gain = read_param(&step.params, 0, 1.0);
                    if let Some(out_id) = step.audio_out {
                        let out = &mut self.audio_buses[out_id];
                        for i in 0..n {
                            out[i] = self.audio_in_bus[i] * gain;
                        }
                    }
                }
                NodeState::MidiSynth { engine } => {
                    let wave_idx = read_param(&step.params, 0, 2.0).round() as i32;
                    let waveform = match wave_idx {
                        0 => Waveform::Sine,
                        1 => Waveform::Triangle,
                        3 => Waveform::Square,
                        _ => Waveform::Saw,
                    };
                    let attack_s = read_param(&step.params, 1, 10.0) * 0.001;
                    let release_s = read_param(&step.params, 2, 220.0) * 0.001;
                    let gain = read_param(&step.params, 3, 0.85);
                    let adsr = AdsrParams {
                        attack_s,
                        decay_s: 0.12,
                        sustain: 0.75,
                        release_s,
                    };

                    if let Some(out_id) = step.audio_out {
                        let out = &mut self.audio_buses[out_id];
                        engine.render_frame(&mut out[..n], waveform, adsr, 14_000.0, gain);
                    }
                }
                NodeState::Oscillator { phase, rng } => {
                    let wave_idx = read_param(&step.params, 0, 0.0).round() as i32;
                    let base_freq = read_param(&step.params, 1, 220.0);
                    let mod_amt = read_param(&step.params, 2, 80.0);
                    let amp = read_param(&step.params, 3, 0.35);

                    let mod_bus = step.audio_in[0];
                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let freq = (base_freq + m * mod_amt).clamp(10.0, sr * 0.45);
                            let sample = match wave_idx {
                                1 => 2.0 * *phase - 1.0,
                                2 => {
                                    if *phase < 0.5 {
                                        1.0
                                    } else {
                                        -1.0
                                    }
                                }
                                3 => {
                                    *rng ^= *rng >> 12;
                                    *rng ^= *rng << 25;
                                    *rng ^= *rng >> 27;
                                    let r = rng.wrapping_mul(0x2545_F491_4F6C_DD1D);
                                    ((r >> 40) as f32 / ((1u32 << 24) as f32)) * 2.0 - 1.0
                                }
                                _ => (*phase * TAU).sin(),
                            };
                            *phase += freq / sr;
                            if *phase >= 1.0 {
                                *phase -= phase.floor();
                            }
                            self.audio_buses[out_id][i] = sample * amp;
                        }
                    }
                }
                NodeState::Lfo { lfo } => {
                    let wave_idx = read_param(&step.params, 0, 0.0).round() as i32;
                    let rate = read_param(&step.params, 1, 1.5);
                    let depth = read_param(&step.params, 2, 1.0);
                    let wf = match wave_idx {
                        1 => LfoWaveform::Triangle,
                        2 => LfoWaveform::Saw,
                        3 => LfoWaveform::Square,
                        _ => LfoWaveform::Sine,
                    };
                    lfo.set_waveform(wf);
                    lfo.set_rate(rate);
                    if let Some(out_id) = step.audio_out {
                        let out = &mut self.audio_buses[out_id];
                        for i in 0..n {
                            out[i] = lfo.next() * depth;
                        }
                    }
                }
                NodeState::EnvFollower { ef } => {
                    let atk = read_param(&step.params, 0, 8.0);
                    let rel = read_param(&step.params, 1, 120.0);
                    let gain = read_param(&step.params, 2, 1.5);
                    ef.set_times(atk, rel);
                    let in_bus = step.audio_in[0];
                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            self.audio_buses[out_id][i] = (ef.process_sample(x) * gain).clamp(0.0, 2.0);
                        }
                    }
                }
                NodeState::NoiseGen { gen } => {
                    let color_idx = read_param(&step.params, 0, 1.0).round() as i32;
                    let color = match color_idx {
                        0 => NoiseColor::White,
                        2 => NoiseColor::Brown,
                        3 => NoiseColor::Blue,
                        4 => NoiseColor::Violet,
                        5 => NoiseColor::Velvet,
                        6 => NoiseColor::VinylCrackle,
                        7 => NoiseColor::TapeHiss,
                        _ => NoiseColor::Pink,
                    };
                    let level = read_param(&step.params, 1, 0.18);
                    let density = read_param(&step.params, 2, 0.45);
                    gen.set_color(color);
                    let mod_bus = step.audio_in[0];

                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let amp = (level * (1.0 + m * 0.75)).max(0.0);
                            self.audio_buses[out_id][i] = gen.next_sample(density) * amp;
                        }
                    }
                }
                NodeState::ChaosDrift { drift } => {
                    let mode_idx = read_param(&step.params, 0, 0.0).round() as i32;
                    let mode = match mode_idx {
                        1 => DriftMode::RandomWalk,
                        2 => DriftMode::SampleAndHold,
                        3 => DriftMode::Flutter,
                        _ => DriftMode::SmoothDrift,
                    };
                    let rate = read_param(&step.params, 1, 1.8);
                    let depth = read_param(&step.params, 2, 0.85);
                    drift.set_mode(mode);
                    drift.set_rate(rate);
                    if let Some(out_id) = step.audio_out {
                        let out = &mut self.audio_buses[out_id];
                        for i in 0..n {
                            out[i] = drift.next() * depth;
                        }
                    }
                }
                NodeState::AnalogTexture { tape } => {
                    let base_wf = read_param(&step.params, 0, 0.35);
                    let hiss = read_param(&step.params, 1, 0.35);
                    let crackle = read_param(&step.params, 2, 0.25);
                    let warmth = read_param(&step.params, 3, 0.45);
                    let in_bus = step.audio_in[0];
                    let mod_bus = step.audio_in[1];
                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let wf = (base_wf + m * 0.3).clamp(0.0, 1.0);
                            self.audio_buses[out_id][i] =
                                tape.process_sample(x, wf, hiss, crackle, warmth);
                        }
                    }
                }
                NodeState::SpectralEntropy { rng } => {
                    let base_pj = read_param(&step.params, 0, 0.22);
                    let shimmer = read_param(&step.params, 1, 0.3);
                    let mod_amt = read_param(&step.params, 2, 0.25);
                    let mod_val = step.audio_in[1]
                        .map(|b| self.audio_buses[b][0])
                        .unwrap_or(0.0);

                    if let Some(out_id) = step.spec_out {
                        if let Some(in_id) = step.spec_in[0] {
                            let ready = self.spectrum_buses[in_id].ready;
                            let frame_index = self.spectrum_buses[in_id].frame_index;
                            if ready {
                                let src_bins = self.spectrum_buses[in_id].bins;
                                let dst = &mut self.spectrum_buses[out_id];
                                dst.bins = src_bins;
                                dst.ready = true;
                                dst.frame_index = frame_index;
                                let pj = (base_pj + mod_val * mod_amt).clamp(0.0, 1.0);
                                spectral_entropy(&mut dst.bins, rng, pj, shimmer);
                            } else {
                                self.spectrum_buses[out_id].ready = false;
                            }
                        } else {
                            self.spectrum_buses[out_id].ready = false;
                        }
                    }
                }
                NodeState::SvfFilter { svf } => {
                    let mode_idx = read_param(&step.params, 0, 0.0).round() as i32;
                    let mode = match mode_idx {
                        1 => FilterMode::HighPass,
                        2 => FilterMode::BandPass,
                        3 => FilterMode::Notch,
                        4 => FilterMode::Peak,
                        _ => FilterMode::LowPass,
                    };
                    let base_cut = read_param(&step.params, 1, 1600.0);
                    let q = read_param(&step.params, 2, 1.2);
                    let mod_amt = read_param(&step.params, 3, 1000.0);
                    let in_bus = step.audio_in[0];
                    let mod_bus = step.audio_in[1];

                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let cut = (base_cut + m * mod_amt).clamp(30.0, sr * 0.45);
                            let gain_db = if mode == FilterMode::Peak { 6.0 } else { 0.0 };
                            svf.set_params(mode, cut, q, gain_db);
                            self.audio_buses[out_id][i] = svf.process_sample(x);
                        }
                    }
                }
                NodeState::FeedbackDelay { delay, damp, dc } => {
                    let base_ms = read_param(&step.params, 0, 220.0);
                    let fb = read_param(&step.params, 1, 0.45).clamp(0.0, 0.94);
                    let damp_hz = read_param(&step.params, 2, 4500.0);
                    let mod_ms = read_param(&step.params, 3, 3.0);
                    let mix = read_param(&step.params, 4, 0.4).clamp(0.0, 1.0);
                    damp.set_params(FilterMode::LowPass, damp_hz, 0.707, 0.0);

                    let in_bus = step.audio_in[0];
                    let mod_bus = step.audio_in[1];
                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let d_ms = (base_ms + m * mod_ms).clamp(0.5, 950.0);
                            let d_samp = d_ms * 0.001 * sr;
                            let delayed = delay.read_cubic(d_samp);
                            let fb_sig = dc.process_sample(damp.process_sample(delayed));
                            delay.write((x + fb_sig * fb).clamp(-2.0, 2.0));
                            self.audio_buses[out_id][i] = x * (1.0 - mix) + delayed * mix;
                        }
                    }
                }
                NodeState::Waveshaper { dc } => {
                    let kind = read_param(&step.params, 0, 0.0).round() as i32;
                    let base_drive = read_param(&step.params, 1, 3.5);
                    let mix = read_param(&step.params, 2, 0.8).clamp(0.0, 1.0);
                    let in_bus = step.audio_in[0];
                    let mod_bus = step.audio_in[1];

                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let drive = (base_drive * (1.0 + m * 0.5)).clamp(1.0, 30.0);
                            let driven = x * drive;
                            let wet = match kind {
                                1 => driven.clamp(-1.0, 1.0),
                                2 => driven.sin(),
                                _ => driven.tanh(),
                            };
                            let cleaned = dc.process_sample(wet);
                            self.audio_buses[out_id][i] = x * (1.0 - mix) + cleaned * mix;
                        }
                    }
                }
                NodeState::TimeConvolve { convolvers } => {
                    let preset = (read_param(&step.params, 0, 0.0).round() as usize)
                        .min(convolvers.len().saturating_sub(1));
                    let mix = read_param(&step.params, 1, 0.65).clamp(0.0, 1.0);
                    let conv = &mut convolvers[preset];
                    let in_bus = step.audio_in[0];
                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let wet = conv.process_sample(x);
                            self.audio_buses[out_id][i] = x * (1.0 - mix) + wet * mix;
                        }
                    }
                }
                NodeState::FreqConvolve {
                    convolvers,
                    scratch,
                } => {
                    let preset = (read_param(&step.params, 0, 0.0).round() as usize)
                        .min(convolvers.len().saturating_sub(1));
                    let mix = read_param(&step.params, 1, 0.55).clamp(0.0, 1.0);
                    let conv = &mut convolvers[preset];
                    let in_bus = step.audio_in[0];

                    for i in 0..n {
                        scratch[i] = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                    }
                    conv.process_streaming(&mut scratch[..n]);

                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let dry = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            self.audio_buses[out_id][i] = dry * (1.0 - mix) + scratch[i] * mix;
                        }
                    }
                }
                NodeState::MixMath => {
                    let op = read_param(&step.params, 0, 0.0).round() as i32;
                    let base_bal = read_param(&step.params, 1, 0.5);
                    let in_a = step.audio_in[0];
                    let in_b = step.audio_in[1];
                    let mod_bus = step.audio_in[2];

                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let a = in_a.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let b = in_b.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let bal = (base_bal + m * 0.5).clamp(0.0, 1.0);
                            self.audio_buses[out_id][i] = match op {
                                1 => a * (1.0 - bal) + b * bal,
                                2 => a * b,
                                _ => a + b,
                            };
                        }
                    }
                }
                NodeState::Gain => {
                    let gain = read_param(&step.params, 0, 1.0);
                    let depth = read_param(&step.params, 1, 0.5);
                    let in_bus = step.audio_in[0];
                    let mod_bus = step.audio_in[1];
                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let m = mod_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            let amp = (gain * (1.0 + m * depth)).max(0.0);
                            self.audio_buses[out_id][i] = x * amp;
                        }
                    }
                }
                NodeState::FftAnalysis { analyzer } => {
                    let in_bus = step.audio_in[0];
                    if let Some(spec_id) = step.spec_out {
                        let out_spec = &mut self.spectrum_buses[spec_id];
                        out_spec.ready = false;
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            if analyzer.push_sample(x, &mut out_spec.bins) {
                                out_spec.ready = true;
                                out_spec.frame_index = analyzer.frame_index();
                            }
                        }
                    }
                }
                NodeState::SpectralFilter => {
                    let low_cut = read_param(&step.params, 0, 80.0);
                    let high_cut = read_param(&step.params, 1, 8000.0);
                    let tilt = read_param(&step.params, 2, 0.0);
                    let mod_amt = read_param(&step.params, 3, 4.0);
                    let mod_val = step.audio_in[1]
                        .map(|b| self.audio_buses[b][0])
                        .unwrap_or(0.0);

                    if let Some(out_id) = step.spec_out {
                        if let Some(in_id) = step.spec_in[0] {
                            let ready = self.spectrum_buses[in_id].ready;
                            let frame_index = self.spectrum_buses[in_id].frame_index;
                            if ready {
                                let src_bins = self.spectrum_buses[in_id].bins;
                                let dst = &mut self.spectrum_buses[out_id];
                                dst.bins = src_bins;
                                dst.ready = true;
                                dst.frame_index = frame_index;
                                let ctx = StftContext {
                                    sample_rate: sr,
                                    fft_size: STFT_FFT_SIZE,
                                    hop_size: STFT_HOP_SIZE,
                                    frame_index,
                                };
                                spectral_filter_and_tilt(
                                    &mut dst.bins,
                                    &ctx,
                                    low_cut,
                                    high_cut.max(low_cut + 20.0),
                                    tilt + mod_val * mod_amt,
                                );
                            } else {
                                self.spectrum_buses[out_id].ready = false;
                            }
                        } else {
                            self.spectrum_buses[out_id].ready = false;
                        }
                    }
                }
                NodeState::SpectralGate => {
                    let base_thresh = read_param(&step.params, 0, 0.02);
                    let floor = read_param(&step.params, 1, 0.05);
                    let mod_val = step.audio_in[1]
                        .map(|b| self.audio_buses[b][0])
                        .unwrap_or(0.0);

                    if let Some(out_id) = step.spec_out {
                        if let Some(in_id) = step.spec_in[0] {
                            let ready = self.spectrum_buses[in_id].ready;
                            let frame_index = self.spectrum_buses[in_id].frame_index;
                            if ready {
                                let src_bins = self.spectrum_buses[in_id].bins;
                                let dst = &mut self.spectrum_buses[out_id];
                                dst.bins = src_bins;
                                dst.ready = true;
                                dst.frame_index = frame_index;
                                let thresh = (base_thresh * (1.0 + mod_val * 0.5)).max(0.0);
                                spectral_gate(&mut dst.bins, thresh, floor);
                            } else {
                                self.spectrum_buses[out_id].ready = false;
                            }
                        } else {
                            self.spectrum_buses[out_id].ready = false;
                        }
                    }
                }
                NodeState::SpectralFreeze { memory } => {
                    let base_freeze = read_param(&step.params, 0, 0.5);
                    let mod_amt = read_param(&step.params, 1, 0.2);
                    let mod_val = step.audio_in[1]
                        .map(|b| self.audio_buses[b][0])
                        .unwrap_or(0.0);

                    if let Some(out_id) = step.spec_out {
                        if let Some(in_id) = step.spec_in[0] {
                            let ready = self.spectrum_buses[in_id].ready;
                            let frame_index = self.spectrum_buses[in_id].frame_index;
                            if ready {
                                let src_bins = self.spectrum_buses[in_id].bins;
                                let dst = &mut self.spectrum_buses[out_id];
                                dst.bins = src_bins;
                                dst.ready = true;
                                dst.frame_index = frame_index;
                                let f = (base_freeze + mod_val * mod_amt).clamp(0.0, 0.992);
                                spectral_freeze(&mut dst.bins, memory, f);
                            } else {
                                self.spectrum_buses[out_id].ready = false;
                            }
                        } else {
                            self.spectrum_buses[out_id].ready = false;
                        }
                    }
                }
                NodeState::SpectralShift { scratch } => {
                    let base_shift = read_param(&step.params, 0, 0.0);
                    let mod_amt = read_param(&step.params, 1, 6.0);
                    let robotize = read_param(&step.params, 2, 0.0) >= 0.5;
                    let mod_val = step.audio_in[1]
                        .map(|b| self.audio_buses[b][0])
                        .unwrap_or(0.0);

                    if let Some(out_id) = step.spec_out {
                        if let Some(in_id) = step.spec_in[0] {
                            let ready = self.spectrum_buses[in_id].ready;
                            let frame_index = self.spectrum_buses[in_id].frame_index;
                            if ready {
                                let src_bins = self.spectrum_buses[in_id].bins;
                                let dst = &mut self.spectrum_buses[out_id];
                                dst.bins = src_bins;
                                dst.ready = true;
                                dst.frame_index = frame_index;
                                let shift = (base_shift + mod_val * mod_amt).round() as i32;
                                spectral_shift(&mut dst.bins, scratch, shift, robotize);
                            } else {
                                self.spectrum_buses[out_id].ready = false;
                            }
                        } else {
                            self.spectrum_buses[out_id].ready = false;
                        }
                    }
                }
                NodeState::SpectralVocoder => {
                    let mix = read_param(&step.params, 0, 0.85);
                    if let Some(out_id) = step.spec_out {
                        if let (Some(c_id), Some(m_id)) = (step.spec_in[0], step.spec_in[1]) {
                            let ready = self.spectrum_buses[c_id].ready;
                            let frame_index = self.spectrum_buses[c_id].frame_index;
                            if ready {
                                let c_bins = self.spectrum_buses[c_id].bins;
                                let m_bins = self.spectrum_buses[m_id].bins;
                                let dst = &mut self.spectrum_buses[out_id];
                                dst.bins = c_bins;
                                dst.ready = true;
                                dst.frame_index = frame_index;
                                spectral_vocode(&mut dst.bins, &m_bins, mix);
                            } else {
                                self.spectrum_buses[out_id].ready = false;
                            }
                        } else if let Some(c_id) = step.spec_in[0] {
                            let ready = self.spectrum_buses[c_id].ready;
                            let frame_index = self.spectrum_buses[c_id].frame_index;
                            if ready {
                                let c_bins = self.spectrum_buses[c_id].bins;
                                let dst = &mut self.spectrum_buses[out_id];
                                dst.bins = c_bins;
                                dst.ready = true;
                                dst.frame_index = frame_index;
                            } else {
                                self.spectrum_buses[out_id].ready = false;
                            }
                        } else {
                            self.spectrum_buses[out_id].ready = false;
                        }
                    }
                }
                NodeState::IfftSynthesis { synth } => {
                    if let Some(in_id) = step.spec_in[0] {
                        if self.spectrum_buses[in_id].ready {
                            synth.push_spectrum(&self.spectrum_buses[in_id].bins);
                        }
                    }
                    if let Some(out_id) = step.audio_out {
                        let out = &mut self.audio_buses[out_id];
                        for i in 0..n {
                            out[i] = synth.pop_sample();
                        }
                    }
                }
                NodeState::ScopeProbe => {
                    let in_bus = step.audio_in[0];
                    if let Some(out_id) = step.audio_out {
                        for i in 0..n {
                            let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                            self.audio_buses[out_id][i] = x;
                        }
                        if !probe_captured {
                            probe_captured = true;
                            let samples = self.audio_buses[out_id];
                            push_scope_samples(
                                &mut self.scope_accum,
                                &mut self.scope_pos,
                                &samples[..n],
                                sr,
                                scope_tx.as_deref_mut(),
                            );
                        }
                    }
                }
                NodeState::AudioOut { dc } => {
                    let master = read_param(&step.params, 0, 0.9);
                    let in_bus = step.audio_in[0];
                    for i in 0..n {
                        let x = in_bus.map(|b| self.audio_buses[b][i]).unwrap_or(0.0);
                        let cleaned = dc.process_sample(x * master);
                        // Gentle soft limiter to protect ears/monitors when experimenting with patches
                        let limited = if cleaned.is_finite() {
                            (cleaned * 0.95).tanh()
                        } else {
                            0.0
                        };
                        self.master_out_bus[i] += limited;
                    }
                }
            }
        }

        if !has_probe {
            let out_copy = self.master_out_bus;
            push_scope_samples(
                &mut self.scope_accum,
                &mut self.scope_pos,
                &out_copy[..n],
                sr,
                scope_tx,
            );
        }
    }
}

fn push_scope_samples(
    accum: &mut [f32; SCOPE_SAMPLES],
    pos: &mut usize,
    chunk: &[f32],
    sample_rate: f32,
    mut scope_tx: Option<&mut rtrb::Producer<ScopeFrame>>,
) {
    for &s in chunk {
        accum[*pos] = s;
        *pos += 1;
        if *pos >= SCOPE_SAMPLES {
            *pos = 0;
            if let Some(tx) = scope_tx.as_deref_mut() {
                let mut peak = 0.0f32;
                let mut sum_sq = 0.0f32;
                for &v in accum.iter() {
                    peak = peak.max(v.abs());
                    sum_sq += v * v;
                }
                let rms = (sum_sq / SCOPE_SAMPLES as f32).sqrt();
                let rms_db = 20.0 * rms.max(1e-6).log10();
                let _ = tx.push(ScopeFrame {
                    samples: *accum,
                    sample_rate,
                    peak,
                    rms_db,
                });
            }
        }
    }
}

fn create_node_state(kind: NodeKind, node_id: NodeId, sample_rate: f32) -> NodeState {
    // Unique deterministic seed per node so multiple noise/drift nodes stay uncorrelated
    let seed = 0xA5A5_1337_55AA_9911u64 ^ (node_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);

    match kind {
        NodeKind::AudioIn => NodeState::AudioIn,
        NodeKind::MidiSynth => NodeState::MidiSynth {
            engine: PolySynthEngine::new(sample_rate),
        },
        NodeKind::Oscillator => NodeState::Oscillator {
            phase: 0.0,
            rng: seed,
        },
        NodeKind::Lfo => NodeState::Lfo {
            lfo: Lfo::new(sample_rate, 1.5, LfoWaveform::Sine),
        },
        NodeKind::EnvFollower => NodeState::EnvFollower {
            ef: EnvelopeFollower::new(sample_rate, 8.0, 120.0),
        },
        NodeKind::NoiseGen => NodeState::NoiseGen {
            gen: NoiseGenerator::new(sample_rate, seed, NoiseColor::Pink),
        },
        NodeKind::ChaosDrift => NodeState::ChaosDrift {
            drift: OrganicDrift::new(sample_rate, seed, DriftMode::SmoothDrift, 1.8),
        },
        NodeKind::AnalogTexture => NodeState::AnalogTexture {
            tape: AnalogTexture::new(sample_rate, seed),
        },
        NodeKind::SpectralEntropy => NodeState::SpectralEntropy {
            rng: FastRng::new(seed),
        },
        NodeKind::SvfFilter => NodeState::SvfFilter {
            svf: SvfFilter::new(sample_rate, FilterMode::LowPass, 1600.0, 1.2),
        },
        NodeKind::FeedbackDelay => NodeState::FeedbackDelay {
            delay: DelayLine::from_ms(sample_rate, 1000.0),
            damp: SvfFilter::new(sample_rate, FilterMode::LowPass, 4500.0, 0.707),
            dc: DcBlocker::new(sample_rate, 15.0),
        },
        NodeKind::Waveshaper => NodeState::Waveshaper {
            dc: DcBlocker::new(sample_rate, 15.0),
        },
        NodeKind::TimeConvolve => {
            let irs = build_time_ir_presets(sample_rate);
            NodeState::TimeConvolve {
                convolvers: irs.iter().map(|ir| TimeDomainConvolver::new(ir)).collect(),
            }
        }
        NodeKind::FreqConvolve => {
            let irs = build_freq_ir_presets(sample_rate);
            NodeState::FreqConvolve {
                convolvers: irs
                    .iter()
                    .map(|ir| FreqDomainConvolver::new(ir, STFT_HOP_SIZE))
                    .collect(),
                scratch: [0.0; MAX_SUBBLOCK],
            }
        }
        NodeKind::MixMath => NodeState::MixMath,
        NodeKind::Gain => NodeState::Gain,
        NodeKind::FftAnalysis => NodeState::FftAnalysis {
            analyzer: StftAnalyzer::new(STFT_FFT_SIZE, STFT_HOP_SIZE),
        },
        NodeKind::SpectralFilter => NodeState::SpectralFilter,
        NodeKind::SpectralGate => NodeState::SpectralGate,
        NodeKind::SpectralFreeze => NodeState::SpectralFreeze {
            memory: [0.0; STFT_FFT_SIZE / 2 + 1],
        },
        NodeKind::SpectralShift => NodeState::SpectralShift {
            scratch: [Complex::ZERO; STFT_FFT_SIZE],
        },
        NodeKind::SpectralVocoder => NodeState::SpectralVocoder,
        NodeKind::IfftSynthesis => NodeState::IfftSynthesis {
            synth: StftSynthesizer::new(STFT_FFT_SIZE, STFT_HOP_SIZE),
        },
        NodeKind::ScopeProbe => NodeState::ScopeProbe,
        NodeKind::AudioOut => NodeState::AudioOut {
            dc: DcBlocker::new(sample_rate, 15.0),
        },
    }
}

fn build_time_ir_presets(sr: f32) -> Vec<Vec<f32>> {
    // 0: 65-tap 1.8 kHz LPF
    let lpf = design_lowpass_fir(65, 1_800.0, sr);

    // 1: Short metallic slapback
    let mut slap = vec![0.0f32; 192];
    slap[0] = 0.75;
    slap[95] = 0.45;
    slap[180] = 0.25;

    // 2: Comb resonator
    let mut comb = vec![0.0f32; 192];
    for k in 0..6 {
        let idx = k * 31;
        if idx < comb.len() {
            comb[idx] = 0.65f32.powi(k as i32) * 0.55;
        }
    }

    // 3: Short diffused room
    let mut room = white_noise(256, 777, 1.0);
    for (i, s) in room.iter_mut().enumerate() {
        let env = (-5.5 * (i as f32 / 256.0)).exp();
        *s *= env * 0.18;
    }
    room[0] += 0.6;

    vec![lpf, slap, comb, room]
}

fn build_freq_ir_presets(sr: f32) -> Vec<Vec<f32>> {
    // 0: Warm Room (2048 taps, filtered exponential decay)
    let mut warm_room = white_noise(2048, 101, 1.0);
    let mut lp = SvfFilter::new(sr, FilterMode::LowPass, 2_800.0, 0.707);
    for (i, s) in warm_room.iter_mut().enumerate() {
        let env = (-4.5 * (i as f32 / 2048.0)).exp();
        *s = lp.process_sample(*s * env) * 0.18;
    }
    warm_room[0] += 0.55;

    // 1: Bright Hall (4096 taps)
    let mut hall = white_noise(4096, 202, 1.0);
    let mut lp2 = SvfFilter::new(sr, FilterMode::LowPass, 7_500.0, 0.707);
    for (i, s) in hall.iter_mut().enumerate() {
        let env = (-3.8 * (i as f32 / 4096.0)).exp();
        *s = lp2.process_sample(*s * env) * 0.14;
    }
    hall[0] += 0.45;

    // 2: Guitar Cab-ish resonant impulse (256 taps)
    let mut cab = design_lowpass_fir(129, 3_600.0, sr);
    let mut body = SvfFilter::new(sr, FilterMode::BandPass, 140.0, 2.2);
    for (i, s) in cab.iter_mut().enumerate() {
        let imp = if i == 0 { 1.0 } else { 0.0 };
        *s = *s * 0.85 + body.process_sample(imp) * 0.35;
    }

    // 3: Steep 1.2 kHz linear-phase LPF (257 taps)
    let steep_lpf = design_lowpass_fir(257, 1_200.0, sr);

    vec![warm_room, hall, cab, steep_lpf]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StarterPreset;

    #[test]
    fn all_starter_presets_compile_and_render_cleanly() {
        let sr = 48_000.0;
        let midi = [MidiMsg {
            timing: 0,
            is_note_on: true,
            channel: 0,
            note: 60,
            velocity: 0.9,
        }];

        for &preset in StarterPreset::ALL {
            let graph = PatchGraph::from_preset(preset);
            let mut bank = ParamBank::default();
            let mut patch = CompiledPatch::compile(&graph, sr, &mut bank)
                .unwrap_or_else(|e| panic!("preset {:?} failed to compile: {e}", preset));

            let input = vec![0.0f32; 2048];
            let mut output = vec![0.0f32; 2048];
            patch.process_block(&input, &mut output, &midi, None);

            assert!(
                output.iter().all(|s| s.is_finite()),
                "preset {:?} produced non-finite samples",
                preset
            );
            let peak = output.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
            assert!(
                peak > 0.01,
                "preset {:?} produced silence (peak={peak})",
                preset
            );
        }
    }

    #[test]
    fn cycle_detection_rejects_cyclic_graph() {
        let mut g = PatchGraph::empty();
        let a = g.add_node(NodeKind::Gain, [0.0, 0.0]);
        let b = g.add_node(NodeKind::Gain, [100.0, 0.0]);
        g.connect(a, 0, b, 0).unwrap();
        g.connect(b, 0, a, 0).unwrap();

        let mut bank = ParamBank::default();
        let err = CompiledPatch::compile(&g, 48_000.0, &mut bank);
        assert!(err.is_err(), "expected cyclic graph to be rejected");
    }
}
