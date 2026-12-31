use crate::fft::{fft_in_place, ifft_in_place, Complex};

/// Direct time-domain linear convolution (`y[n] = sum_k x[n - k] * h[k]`).
///
/// Output length is `signal.len() + kernel.len() - 1` (or empty if either input is empty).
pub fn convolve_time(signal: &[f32], kernel: &[f32]) -> Vec<f32> {
    if signal.is_empty() || kernel.is_empty() {
        return Vec::new();
    }

    let out_len = signal.len() + kernel.len() - 1;
    let mut out = vec![0.0f32; out_len];

    for (i, &x) in signal.iter().enumerate() {
        if x == 0.0 {
            continue;
        }
        for (j, &h) in kernel.iter().enumerate() {
            out[i + j] += x * h;
        }
    }

    out
}

/// Frequency-domain linear convolution using zero-padded radix-2 FFT -> complex multiply -> IFFT.
///
/// Produces the exact linear convolution matching [`convolve_time`] (length `signal.len() + kernel.len() - 1`).
pub fn convolve_freq(signal: &[f32], kernel: &[f32]) -> Vec<f32> {
    if signal.is_empty() || kernel.is_empty() {
        return Vec::new();
    }

    let out_len = signal.len() + kernel.len() - 1;
    let fft_size = out_len.next_power_of_two();

    let mut sig_buf = vec![Complex::ZERO; fft_size];
    let mut ker_buf = vec![Complex::ZERO; fft_size];

    for (dst, &s) in sig_buf.iter_mut().zip(signal.iter()) {
        dst.re = s;
    }
    for (dst, &h) in ker_buf.iter_mut().zip(kernel.iter()) {
        dst.re = h;
    }

    fft_in_place(&mut sig_buf);
    fft_in_place(&mut ker_buf);

    for (s, h) in sig_buf.iter_mut().zip(ker_buf.iter()) {
        *s = *s * *h;
    }

    ifft_in_place(&mut sig_buf);
    sig_buf.truncate(out_len);
    sig_buf.into_iter().map(|c| c.re).collect()
}

/// Stateful real-time time-domain FIR convolver.
///
/// Allocates once at construction; `process_sample` and `process_block` perform zero heap allocations.
#[derive(Debug, Clone)]
pub struct TimeDomainConvolver {
    kernel: Vec<f32>,
    history: Vec<f32>,
    write_pos: usize,
}

impl TimeDomainConvolver {
    pub fn new(kernel: &[f32]) -> Self {
        let len = kernel.len().max(1);
        let stored_kernel = if kernel.is_empty() {
            vec![0.0]
        } else {
            kernel.to_vec()
        };
        Self {
            kernel: stored_kernel,
            history: vec![0.0; len],
            write_pos: 0,
        }
    }

    pub fn kernel_len(&self) -> usize {
        self.kernel.len()
    }

    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.write_pos = 0;
    }

    #[inline]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let len = self.kernel.len();
        self.history[self.write_pos] = input;

        let mut acc = 0.0f32;
        let mut idx = self.write_pos;
        for &h in &self.kernel {
            acc += self.history[idx] * h;
            if idx == 0 {
                idx = len - 1;
            } else {
                idx -= 1;
            }
        }

        self.write_pos += 1;
        if self.write_pos == len {
            self.write_pos = 0;
        }
        acc
    }

    pub fn process_block(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }
}

/// Stateful real-time frequency-domain convolver using Uniformly Partitioned Overlap-Add (UPOA).
///
/// Splits an impulse response of arbitrary length into `block_size`-sample partitions,
/// pre-transforms each partition into the frequency domain, and maintains a circular
/// frequency-domain delay line (FDL).
///
/// * Allocates once in [`Self::new`]; processing methods perform **zero heap allocations**.
/// * [`Self::process_block`] operates on exact `block_size` chunks with **zero extra latency**,
///   matching [`TimeDomainConvolver`] sample-for-sample.
/// * [`Self::process_streaming`] handles arbitrary host buffer sizes with a fixed latency of
///   `block_size` samples.
#[derive(Debug, Clone)]
pub struct FreqDomainConvolver {
    block_size: usize,
    fft_size: usize,
    ir_partitions: Vec<Vec<Complex>>,
    fdl: Vec<Vec<Complex>>,
    fdl_head: usize,
    accum_buf: Vec<Complex>,
    overlap: Vec<f32>,
    // Streaming buffers for arbitrary DAW block sizes
    in_fifo: Vec<f32>,
    out_fifo: Vec<f32>,
    fifo_pos: usize,
}

impl FreqDomainConvolver {
    /// Creates a new partitioned FFT convolver.
    ///
    /// `block_size` must be a non-zero power of two (e.g., 64, 128, 256, 512).
    pub fn new(kernel: &[f32], block_size: usize) -> Self {
        assert!(
            block_size > 0 && block_size.is_power_of_two(),
            "block_size must be a non-zero power of two, got {block_size}"
        );
        let fft_size = block_size * 2;
        let num_partitions = kernel.len().max(1).div_ceil(block_size);

        let mut ir_partitions = Vec::with_capacity(num_partitions);
        for p in 0..num_partitions {
            let mut buf = vec![Complex::ZERO; fft_size];
            let start = p * block_size;
            if start < kernel.len() {
                let end = (start + block_size).min(kernel.len());
                for (dst, &h) in buf.iter_mut().zip(&kernel[start..end]) {
                    dst.re = h;
                }
            }
            fft_in_place(&mut buf);
            ir_partitions.push(buf);
        }

        let fdl = vec![vec![Complex::ZERO; fft_size]; num_partitions];

        Self {
            block_size,
            fft_size,
            ir_partitions,
            fdl,
            fdl_head: 0,
            accum_buf: vec![Complex::ZERO; fft_size],
            overlap: vec![0.0; block_size],
            in_fifo: vec![0.0; block_size],
            out_fifo: vec![0.0; block_size],
            fifo_pos: 0,
        }
    }

    pub fn block_size(&self) -> usize {
        self.block_size
    }

    pub fn fft_size(&self) -> usize {
        self.fft_size
    }

    pub fn num_partitions(&self) -> usize {
        self.ir_partitions.len()
    }

    /// Latency in samples introduced when using [`Self::process_streaming`].
    pub fn streaming_latency(&self) -> usize {
        self.block_size
    }

    pub fn reset(&mut self) {
        for slot in &mut self.fdl {
            slot.fill(Complex::ZERO);
        }
        self.fdl_head = 0;
        self.accum_buf.fill(Complex::ZERO);
        self.overlap.fill(0.0);
        self.in_fifo.fill(0.0);
        self.out_fifo.fill(0.0);
        self.fifo_pos = 0;
    }

    /// Processes a single block of length `self.block_size()` in place with **zero extra latency**.
    ///
    /// Panics if `block.len() != self.block_size()`.
    pub fn process_block(&mut self, block: &mut [f32]) {
        assert_eq!(
            block.len(),
            self.block_size,
            "expected block of length {}, got {}",
            self.block_size,
            block.len()
        );

        let num_parts = self.ir_partitions.len();

        // 1. Load input block into current FDL slot (zero-padded to 2 * block_size) and FFT it
        {
            let slot = &mut self.fdl[self.fdl_head];
            for (i, &x) in block.iter().enumerate() {
                slot[i] = Complex::new(x, 0.0);
            }
            for c in &mut slot[self.block_size..self.fft_size] {
                *c = Complex::ZERO;
            }
            fft_in_place(slot);
        }

        // 2. Complex multiply-accumulate across all IR partitions
        self.accum_buf.fill(Complex::ZERO);
        for p in 0..num_parts {
            let fdl_idx = (self.fdl_head + num_parts - p) % num_parts;
            let x_spec = &self.fdl[fdl_idx];
            let h_spec = &self.ir_partitions[p];
            for i in 0..self.fft_size {
                self.accum_buf[i] += x_spec[i] * h_spec[i];
            }
        }

        // 3. Inverse FFT back to time domain
        ifft_in_place(&mut self.accum_buf);

        // 4. Overlap-add: output = first half + previous tail; save second half as next tail
        for i in 0..self.block_size {
            block[i] = self.accum_buf[i].re + self.overlap[i];
            self.overlap[i] = self.accum_buf[self.block_size + i].re;
        }

        // 5. Advance FDL ring pointer
        self.fdl_head = (self.fdl_head + 1) % num_parts;
    }

    /// Processes an arbitrarily sized buffer in-place (suitable for DAW callbacks whose block sizes
    /// vary or don't match `self.block_size()`). Introduces `self.streaming_latency()` samples of latency.
    pub fn process_streaming(&mut self, samples: &mut [f32]) {
        for sample in samples.iter_mut() {
            self.in_fifo[self.fifo_pos] = *sample;
            *sample = self.out_fifo[self.fifo_pos];
            self.fifo_pos += 1;

            if self.fifo_pos == self.block_size {
                self.out_fifo.copy_from_slice(&self.in_fifo);
                // Process out_fifo in place using the zero-latency block engine
                let mut temp_head = self.fdl_head;
                let num_parts = self.ir_partitions.len();
                {
                    let slot = &mut self.fdl[temp_head];
                    for (i, &x) in self.out_fifo.iter().enumerate() {
                        slot[i] = Complex::new(x, 0.0);
                    }
                    for c in &mut slot[self.block_size..self.fft_size] {
                        *c = Complex::ZERO;
                    }
                    fft_in_place(slot);
                }
                self.accum_buf.fill(Complex::ZERO);
                for p in 0..num_parts {
                    let fdl_idx = (temp_head + num_parts - p) % num_parts;
                    let x_spec = &self.fdl[fdl_idx];
                    let h_spec = &self.ir_partitions[p];
                    for i in 0..self.fft_size {
                        self.accum_buf[i] += x_spec[i] * h_spec[i];
                    }
                }
                ifft_in_place(&mut self.accum_buf);
                for i in 0..self.block_size {
                    self.out_fifo[i] = self.accum_buf[i].re + self.overlap[i];
                    self.overlap[i] = self.accum_buf[self.block_size + i].re;
                }
                temp_head = (temp_head + 1) % num_parts;
                self.fdl_head = temp_head;
                self.fifo_pos = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::design_lowpass_fir;

    #[test]
    fn offline_time_and_freq_convolution_match() {
        let signal: Vec<f32> = (0..317)
            .map(|i| (i as f32 * 0.19).sin() + 0.3 * (i as f32 * 0.83).cos())
            .collect();
        let kernel = design_lowpass_fir(65, 2_500.0, 48_000.0);

        let time_out = convolve_time(&signal, &kernel);
        let freq_out = convolve_freq(&signal, &kernel);

        assert_eq!(time_out.len(), freq_out.len());
        let max_err = time_out
            .iter()
            .zip(freq_out.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);

        assert!(
            max_err < 1e-4,
            "time vs freq convolution diverged: max_err={max_err}"
        );
    }

    #[test]
    fn realtime_partitioned_freq_matches_time_domain_across_multiple_blocks() {
        // Multi-partition IR: 173 taps across block_size = 64 => 3 partitions
        let kernel = design_lowpass_fir(173, 1_800.0, 48_000.0);
        let block_size = 64;
        let total_samples = block_size * 10;

        let input: Vec<f32> = (0..total_samples)
            .map(|i| {
                if i < 512 {
                    (i as f32 * 0.07).sin() * 0.8 + (i as f32 * 0.41).sin() * 0.2
                } else {
                    0.0 // Let the IR tail ring out
                }
            })
            .collect();

        let mut time_conv = TimeDomainConvolver::new(&kernel);
        let mut freq_conv = FreqDomainConvolver::new(&kernel, block_size);
        assert_eq!(freq_conv.num_partitions(), 3);

        let mut time_out = input.clone();
        time_conv.process_block(&mut time_out);

        let mut freq_out = input.clone();
        for chunk in freq_out.chunks_exact_mut(block_size) {
            freq_conv.process_block(chunk);
        }

        let max_err = time_out
            .iter()
            .zip(freq_out.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);

        assert!(
            max_err < 1e-4,
            "streaming time vs partitioned FFT convolver diverged: max_err={max_err}"
        );
    }

    #[test]
    fn streaming_arbitrary_block_sizes_match_with_exact_latency() {
        let kernel = vec![0.5, -0.25, 0.125, 0.0625, 0.03125];
        let block_size = 32;
        let input: Vec<f32> = (0..256).map(|i| (i as f32 * 0.23).sin()).collect();

        let mut time_conv = TimeDomainConvolver::new(&kernel);
        let mut expected = input.clone();
        time_conv.process_block(&mut expected);

        let mut freq_conv = FreqDomainConvolver::new(&kernel, block_size);
        let mut actual = input.clone();
        // Feed awkward, non-power-of-two DAW chunk sizes
        let chunk_sizes = [13, 7, 29, 50, 11, 37, 19, 41, 49];
        let mut offset = 0;
        for &sz in &chunk_sizes {
            let end = (offset + sz).min(actual.len());
            freq_conv.process_streaming(&mut actual[offset..end]);
            offset = end;
        }
        assert_eq!(offset, actual.len());

        let latency = freq_conv.streaming_latency();
        let max_err = expected[..(actual.len() - latency)]
            .iter()
            .zip(actual[latency..].iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);

        assert!(
            max_err < 1e-4,
            "arbitrary-chunk streaming convolver diverged: max_err={max_err}"
        );
    }
}
