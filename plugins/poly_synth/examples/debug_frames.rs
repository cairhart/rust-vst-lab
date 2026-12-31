use dsp_core::fft::design_lowpass_fir;
use dsp_core::{FrameDebugger, FreqDomainConvolver, TimeDomainConvolver, WindowType};
use poly_synth::dsp::{AdsrParams, PolySynthEngine, Waveform};

fn main() {
    let sample_rate = 48_000.0;
    let frame_size = 256;
    let write_wav = std::env::args().any(|arg| arg == "--write-wav");

    let mut synth = PolySynthEngine::new(sample_rate);
    let adsr = AdsrParams {
        attack_s: 0.005,
        decay_s: 0.05,
        sustain: 0.8,
        release_s: 0.03,
    };

    // Design a 129-tap windowed-sinc low-pass FIR kernel (cuts off bright saw harmonics above 900 Hz)
    let ir_kernel = design_lowpass_fir(129, 900.0, sample_rate);
    let mut time_conv = TimeDomainConvolver::new(&ir_kernel);
    let mut freq_conv = FreqDomainConvolver::new(&ir_kernel, frame_size);

    let mut dry_dbg = FrameDebugger::new(sample_rate).with_spectrum(true, WindowType::Hann);
    let mut time_dbg = FrameDebugger::new(sample_rate).with_spectrum(true, WindowType::Hann);
    let mut freq_dbg = FrameDebugger::new(sample_rate).with_spectrum(true, WindowType::Hann);

    let mut frame = vec![0.0f32; frame_size];
    let mut max_conv_diff = 0.0f32;

    // Step through 16 frames (~85 ms total) with scripted MIDI events
    for frame_idx in 0..16 {
        match frame_idx {
            1 => synth.note_on(0, 69, 0.9), // A4 (440 Hz)
            5 => {
                synth.note_on(0, 73, 0.8); // C#5 (~554.4 Hz)
                synth.note_on(0, 76, 0.8); // E5 (~659.3 Hz)
            }
            10 => {
                synth.note_off(0, 69);
                synth.note_off(0, 73);
                synth.note_off(0, 76);
            }
            _ => {}
        }

        synth.render_frame(&mut frame, Waveform::Saw, adsr, 12_000.0, 1.0);
        dry_dbg.record_frame(&frame);

        let mut time_frame = frame.clone();
        time_conv.process_block(&mut time_frame);
        time_dbg.record_frame(&time_frame);

        let mut freq_frame = frame.clone();
        freq_conv.process_block(&mut freq_frame);
        freq_dbg.record_frame(&freq_frame);

        for (&a, &b) in time_frame.iter().zip(freq_frame.iter()) {
            max_conv_diff = max_conv_diff.max((a - b).abs());
        }
    }

    dry_dbg.assert_clean(true).expect("dry audio should be clean");
    time_dbg
        .assert_clean(true)
        .expect("time-convolved audio should be clean");
    freq_dbg
        .assert_clean(true)
        .expect("freq-convolved audio should be clean");

    println!("=== Dry PolySynth (Frame-by-Frame) ===");
    print!("{}", dry_dbg.summary_table());

    println!("\n=== Detailed Inspection: Dry Frame 3 (A4 Sawtooth) ===");
    print!("{}", dry_dbg.format_frame_detail(3, 16, 5));

    println!("\n=== Detailed Inspection: Freq-Convolved Frame 3 (900 Hz FIR Low-Pass) ===");
    print!("{}", freq_dbg.format_frame_detail(3, 16, 5));

    println!(
        "\nTime-domain vs Partitioned FFT Convolution (IR={} taps, {} partitions): max sample diff = {:.2e}",
        ir_kernel.len(),
        freq_conv.num_partitions(),
        max_conv_diff
    );

    if write_wav {
        dry_dbg
            .write_wav("target/debug_dry.wav")
            .expect("write dry wav");
        freq_dbg
            .write_wav("target/debug_convolved.wav")
            .expect("write convolved wav");
        println!("Wrote target/debug_dry.wav and target/debug_convolved.wav");
    }
}
