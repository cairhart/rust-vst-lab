use std::cell::UnsafeCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use mgba::{Core, GBA_HEIGHT, GBA_PIXELS, GBA_SAMPLE_RATE, GBA_WIDTH};

pub const SCREEN_WIDTH: usize = GBA_WIDTH;
pub const SCREEN_HEIGHT: usize = GBA_HEIGHT;
pub const SCREEN_RGBA_LEN: usize = GBA_PIXELS * 4;

/// Power-of-two capacity in stereo frames (~340 ms at 48 kHz) for lock-free audio transfer.
const RING_FRAMES: usize = 16_384;
const RING_MASK: usize = RING_FRAMES - 1;
/// Target audio cushion (~45 ms at 48 kHz) to keep emulation locked to the DAW sample clock.
const TARGET_BUFFERED_FRAMES: usize = 2_160;

/// Single-producer (emulator thread), single-consumer (DAW audio thread) lock-free stereo ring.
pub struct StereoRing {
    buf: Box<[UnsafeCell<[f32; 2]>]>,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
}

// Safety: Only the emulator thread writes at `write_pos` and only the audio thread reads at `read_pos`,
// synchronized via Acquire/Release atomic ordering on monotonically increasing indices.
unsafe impl Send for StereoRing {}
unsafe impl Sync for StereoRing {}

impl StereoRing {
    pub fn new() -> Self {
        let mut v = Vec::with_capacity(RING_FRAMES);
        for _ in 0..RING_FRAMES {
            v.push(UnsafeCell::new([0.0f32; 2]));
        }
        Self {
            buf: v.into_boxed_slice(),
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
        }
    }

    #[inline]
    pub fn available_read(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let r = self.read_pos.load(Ordering::Relaxed);
        w.wrapping_sub(r)
    }

    #[inline]
    pub fn available_write(&self) -> usize {
        RING_FRAMES.saturating_sub(self.available_read())
    }

    /// Push one stereo frame from the emulator thread. Returns `false` if full.
    #[inline]
    pub fn push(&self, sample: [f32; 2]) -> bool {
        let w = self.write_pos.load(Ordering::Relaxed);
        let r = self.read_pos.load(Ordering::Acquire);
        if w.wrapping_sub(r) >= RING_FRAMES {
            return false;
        }
        // Safety: slot `w & RING_MASK` is exclusively owned by the producer until `write_pos` advances.
        unsafe {
            *self.buf[w & RING_MASK].get() = sample;
        }
        self.write_pos.store(w.wrapping_add(1), Ordering::Release);
        true
    }

    /// Pop one stereo frame from the DAW audio thread (zero allocations, lock-free).
    #[inline]
    pub fn pop(&self) -> Option<[f32; 2]> {
        let r = self.read_pos.load(Ordering::Relaxed);
        let w = self.write_pos.load(Ordering::Acquire);
        if r == w {
            return None;
        }
        // Safety: slot `r & RING_MASK` is exclusively owned by the consumer until `read_pos` advances.
        let sample = unsafe { *self.buf[r & RING_MASK].get() };
        self.read_pos.store(r.wrapping_add(1), Ordering::Release);
        Some(sample)
    }

    /// Request draining buffered audio on the consumer side (called on ROM load/reset).
    pub fn request_clear(&self) {
        let w = self.write_pos.load(Ordering::Acquire);
        self.read_pos.store(w, Ordering::Release);
    }
}

/// Shared framebuffer between emulator thread and egui thread.
pub struct VideoShare {
    pub rgba: Vec<u8>,
    pub generation: u64,
}

impl VideoShare {
    fn new() -> Self {
        Self {
            rgba: vec![0u8; SCREEN_RGBA_LEN],
            generation: 0,
        }
    }
}

enum EmuCommand {
    LoadRomPath(PathBuf),
    Shutdown,
}

/// Thread-safe bridge connecting the mGBA emulator thread, the DAW audio thread, and the UI thread.
pub struct GbaShared {
    pub audio_ring: StereoRing,
    pub video: Mutex<VideoShare>,
    pub keys_mask: AtomicU32,
    pub host_sample_rate: AtomicU32,
    pub rom_loaded: AtomicBool,
    pub frame_count: AtomicU64,
    pending_cmd: Mutex<Option<EmuCommand>>,
}

impl GbaShared {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            audio_ring: StereoRing::new(),
            video: Mutex::new(VideoShare::new()),
            keys_mask: AtomicU32::new(0),
            host_sample_rate: AtomicU32::new(sample_rate.max(8_000)),
            rom_loaded: AtomicBool::new(false),
            frame_count: AtomicU64::new(0),
            pending_cmd: Mutex::new(None),
        }
    }

    pub fn request_load_rom(&self, path: PathBuf) {
        if let Ok(mut cmd) = self.pending_cmd.lock() {
            *cmd = Some(EmuCommand::LoadRomPath(path));
        }
    }

    pub fn set_host_sample_rate(&self, sr: u32) {
        self.host_sample_rate.store(sr.max(8_000), Ordering::Relaxed);
    }

    pub fn set_keys(&self, mask: u32) {
        self.keys_mask.store(mask, Ordering::Relaxed);
    }

    pub fn is_rom_loaded(&self) -> bool {
        self.rom_loaded.load(Ordering::Acquire)
    }

    fn take_cmd(&self) -> Option<EmuCommand> {
        self.pending_cmd.lock().ok().and_then(|mut c| c.take())
    }
}

/// Stateful stereo linear resampler converting mGBA's native ~32768 Hz stereo `i16` stream
/// cleanly into the DAW's sample rate (44.1 kHz, 48 kHz, 96 kHz, etc.).
struct StereoResampler {
    prev_l: f32,
    prev_r: f32,
    frac: f64,
    has_prev: bool,
}

impl StereoResampler {
    fn new() -> Self {
        Self {
            prev_l: 0.0,
            prev_r: 0.0,
            frac: 0.0,
            has_prev: false,
        }
    }

    fn reset(&mut self) {
        self.prev_l = 0.0;
        self.prev_r = 0.0;
        self.frac = 0.0;
        self.has_prev = false;
    }

    fn push_resampled(&mut self, src_interleaved: &[i16], src_sr: u32, dst_sr: u32, ring: &StereoRing) {
        let pairs = src_interleaved.len() / 2;
        if pairs == 0 {
            return;
        }
        let step = (src_sr.max(8_000) as f64) / (dst_sr.max(8_000) as f64);
        const SCALE: f32 = 1.0 / 32768.0;

        for i in 0..pairs {
            let cur_l = src_interleaved[i * 2] as f32 * SCALE;
            let cur_r = src_interleaved[i * 2 + 1] as f32 * SCALE;

            if !self.has_prev {
                self.prev_l = cur_l;
                self.prev_r = cur_r;
                self.has_prev = true;
                self.frac = 0.0;
                continue;
            }

            while self.frac < 1.0 {
                let t = self.frac as f32;
                let out_l = self.prev_l + (cur_l - self.prev_l) * t;
                let out_r = self.prev_r + (cur_r - self.prev_r) * t;
                let _ = ring.push([out_l, out_r]);
                self.frac += step;
            }
            self.frac -= 1.0;
            self.prev_l = cur_l;
            self.prev_r = cur_r;
        }
    }
}

/// Owns the dedicated background mGBA emulation thread and shuts it down cleanly on drop.
pub struct GbaRunner {
    shared: Arc<GbaShared>,
    handle: Option<JoinHandle<()>>,
}

impl GbaRunner {
    pub fn spawn(shared: Arc<GbaShared>) -> Self {
        let thread_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("gba-mgba-emu".to_string())
            .spawn(move || run_emulator_loop(thread_shared))
            .expect("failed to spawn mGBA emulator thread");

        Self {
            shared,
            handle: Some(handle),
        }
    }

    pub fn shared(&self) -> &Arc<GbaShared> {
        &self.shared
    }
}

impl Drop for GbaRunner {
    fn drop(&mut self) {
        if let Ok(mut cmd) = self.shared.pending_cmd.lock() {
            *cmd = Some(EmuCommand::Shutdown);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn configure_core_audio(core: &mut Core) {
    // Load explicit mGBA defaults so master volume is 100% (0x100), unmuted, HLE BIOS enabled,
    // and the internal audio ring has plenty of headroom (4096 stereo pairs).
    unsafe {
        let raw = core.raw_ptr();
        if !raw.is_null() {
            let opts = mgba_sys::mCoreOptions {
                useBios: false,
                skipBios: true,
                audioBuffers: 4096,
                sampleRate: GBA_SAMPLE_RATE,
                volume: 0x100,
                mute: false,
                ..Default::default()
            };
            mgba_sys::mCoreConfigLoadDefaults(&mut (*raw).config, &opts);
            mgba_sys::mCoreLoadConfig(raw);
        }
    }
    let _ = core.set_audio_buffer_size(4096);
}

fn load_rom_from_path(core: &mut Core, path: &Path) -> bool {
    if core.load_rom(path).is_err() {
        return false;
    }
    configure_core_audio(core);
    core.reset().is_ok()
}

fn run_emulator_loop(shared: Arc<GbaShared>) {
    let mut core: Option<Core> = None;
    let mut audio_scratch = vec![0i16; 8192];
    let mut resampler = StereoResampler::new();
    let mut rgba_scratch = vec![0u8; SCREEN_RGBA_LEN];
    let mut rom_active = false;

    loop {
        if let Some(cmd) = shared.take_cmd() {
            match cmd {
                EmuCommand::Shutdown => break,
                EmuCommand::LoadRomPath(path) => {
                    // Create a fresh mGBA core on every ROM load so SRAM/timers/APU start pristine.
                    if let Ok(mut fresh) = Core::with_port("gba_vst") {
                        if load_rom_from_path(&mut fresh, &path) {
                            resampler.reset();
                            shared.audio_ring.request_clear();
                            core = Some(fresh);
                            rom_active = true;
                            shared.rom_loaded.store(true, Ordering::Release);
                        }
                    }
                }
            }
        }

        if !rom_active {
            thread::sleep(Duration::from_millis(8));
            continue;
        }

        let Some(ref mut emu) = core else {
            thread::sleep(Duration::from_millis(8));
            continue;
        };

        // Audio-clock pacing: keep ~45 ms buffered in the lock-free ring so emulation runs
        // at exact hardware 59.73 Hz locked to the DAW's audio sample rate.
        let buffered = shared.audio_ring.available_read();
        if buffered >= TARGET_BUFFERED_FRAMES {
            thread::sleep(Duration::from_millis(2));
            continue;
        }

        // 1. Deliver current keyboard bitmask
        let keys = shared.keys_mask.load(Ordering::Relaxed);
        let _ = emu.set_keys(keys);

        // 2. Step one complete GBA frame (CPU + PPU + APU)
        if emu.run_frame().is_err() {
            thread::sleep(Duration::from_millis(4));
            continue;
        }

        // 3. Drain all generated stereo APU samples & resample to DAW sample rate
        let src_sr = emu.audio_sample_rate().unwrap_or(GBA_SAMPLE_RATE);
        let dst_sr = shared.host_sample_rate.load(Ordering::Relaxed);
        while let Ok(pairs) = emu.read_audio_samples(&mut audio_scratch) {
            if pairs == 0 {
                break;
            }
            resampler.push_resampled(
                &audio_scratch[..pairs * 2],
                src_sr,
                dst_sr,
                &shared.audio_ring,
            );
        }

        // 4. Convert 240x160 XBGR8 (0x00BBGGRR) -> RGBA8 for crisp pixel-sharp display
        let pixels = emu.video_buffer();
        for (i, &px) in pixels.iter().enumerate() {
            let o = i * 4;
            rgba_scratch[o] = (px & 0xFF) as u8;
            rgba_scratch[o + 1] = ((px >> 8) & 0xFF) as u8;
            rgba_scratch[o + 2] = ((px >> 16) & 0xFF) as u8;
            rgba_scratch[o + 3] = 255;
        }

        if let Ok(mut vid) = shared.video.lock() {
            vid.rgba.copy_from_slice(&rgba_scratch);
            vid.generation = vid.generation.wrapping_add(1);
        }
        shared.frame_count.fetch_add(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny, valid GBA ARM7TDMI ROM (256 bytes) that:
    /// 1. Turns on GBA Mode 3 bitmap video (`DISPCNT = 0x0403`) and paints bright green into VRAM,
    /// 2. Enables GBA master sound (`SOUNDCNT_X = 0x0080`), stereo PSG mix (`SOUNDCNT_L = 0x1177`, `SOUNDCNT_H = 0x0002`),
    /// 3. Triggers PSG Channel 1 (square wave at ~440 Hz, max volume) and loops cleanly!
    fn build_minimal_sound_test_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 0x400];

        // 0x000: ARM branch to 0x0C0 (standard GBA ROM entry point after 192-byte header)
        // B 0x0C0 => offset = (0x0C0 - 0x008) / 4 = 0x2E => 0xEA00002E
        rom[0..4].copy_from_slice(&0xEA00_002Eu32.to_le_bytes());
        // Nintendo logo / fixed value at 0xB2 = 0x96
        rom[0xB2] = 0x96;
        // Header complement check over 0xA0..=0xBC
        let mut chk: u8 = 0;
        for &b in &rom[0xA0..=0xBC] {
            chk = chk.wrapping_add(b);
        }
        rom[0xBD] = (0u8.wrapping_sub(chk.wrapping_add(0x19))) & 0xFF;

        // ARM code starting at 0x0C0:
        let code: &[u32] = &[
            0xE3A0_0301, // mov r0, #0x04000000 (IO base)
            0xE59F_1038, // ldr r1, [pc, #56]   ; DISPCNT = 0x0403 (Mode 3 + BG2)
            0xE1C0_10B0, // strh r1, [r0, #0]
            // Enable Sound: SOUNDCNT_X (0x84) = 0x0080
            0xE3A0_1080, // mov r1, #0x80
            0xE1C0_18B4, // strh r1, [r0, #0x84]
            // SOUNDCNT_L (0x80) = 0x1177 (max L/R PSG vol, Ch1 enabled L+R)
            0xE59F_102C, // ldr r1, [pc, #44]
            0xE1C0_18B0, // strh r1, [r0, #0x80]
            // SOUNDCNT_H (0x82) = 0x0002 (PSG 100% ratio)
            0xE3A0_1002, // mov r1, #2
            0xE1C0_18B2, // strh r1, [r0, #0x82]
            // SOUND1CNT_L (0x60) = 0x0000 (no sweep)
            0xE3A0_1000, // mov r1, #0
            0xE1C0_16B0, // strh r1, [r0, #0x60]
            // SOUND1CNT_H (0x62) = 0xF080 (max volume 15, 50% duty square)
            0xE59F_1018, // ldr r1, [pc, #24]
            0xE1C0_16B2, // strh r1, [r0, #0x62]
            // SOUND1CNT_X (0x64) = 0x86D6 (trigger note + ~440 Hz period)
            0xE59F_1014, // ldr r1, [pc, #20]
            0xE1C0_16B4, // strh r1, [r0, #0x64]
            // Paint bright green pixel into VRAM (0x06000000) so framebuffer is non-black
            0xE3A0_2406, // mov r2, #0x06000000
            0xE3A0_1F7C, // mov r1, #0x01F0 (green RGB555)
            0xE1C2_10B0, // strh r1, [r2, #0]
            // Infinite loop: B .
            0xEAFF_FFFE, // b .
            // Literal pool (at 0x0C0 + 19*4 = 0x10C):
            0x0000_0403, // [0x10C] DISPCNT (pc at instr 1 is 0x0C0+4+8 = 0x0CC; 0x0CC+0x40=0x10C -> wait, let's compute exact offsets!)
            0x0000_1177, // [0x110] SOUNDCNT_L
            0x0000_F080, // [0x114] SOUND1CNT_H
            0x0000_86D6, // [0x118] SOUND1CNT_X
        ];
        // Fix exact PC-relative offsets:
        // instr 1 (0x0C4): pc = 0x0CC, target = 0x10C => offset = 0x40 (64)
        // instr 5 (0x0D4): pc = 0x0DC, target = 0x110 => offset = 0x34 (52)
        // instr 11 (0x0EC): pc = 0x0F4, target = 0x114 => offset = 0x20 (32)
        // instr 13 (0x0F4): pc = 0x0FC, target = 0x118 => offset = 0x1C (28)
        let mut patched = code.to_vec();
        patched[1] = 0xE59F_1040;
        patched[5] = 0xE59F_1034;
        patched[11] = 0xE59F_1020;
        patched[13] = 0xE59F_101C;

        for (i, &word) in patched.iter().enumerate() {
            let off = 0x0C0 + i * 4;
            rom[off..off + 4].copy_from_slice(&word.to_le_bytes());
        }
        rom
    }

    #[test]
    fn mgba_boots_homebrew_rom_and_streams_real_stereo_audio_and_video() {
        let shared = Arc::new(GbaShared::new(44_100));
        let _runner = GbaRunner::spawn(Arc::clone(&shared));

        let rom = build_minimal_sound_test_rom();
        let rom_path = std::env::temp_dir().join("gba_vst_sound_test.gba");
        std::fs::write(&rom_path, &rom).expect("write temp test ROM");
        shared.request_load_rom(rom_path.clone());

        // Wait up to 2 seconds for mGBA to boot and fill the lock-free audio ring
        let mut collected = Vec::new();
        for _ in 0..200 {
            while let Some(pair) = shared.audio_ring.pop() {
                collected.push(pair);
            }
            if collected.len() >= 2048 && shared.frame_count.load(Ordering::Acquire) >= 4 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        let _ = std::fs::remove_file(&rom_path);

        assert!(shared.is_rom_loaded(), "expected ROM to load cleanly via mGBA");
        assert!(
            collected.len() >= 2048,
            "expected resampled stereo audio frames from mGBA, got {}",
            collected.len()
        );

        let peak = collected
            .iter()
            .fold(0.0f32, |acc, &[l, r]| acc.max(l.abs()).max(r.abs()));
        let vid = shared.video.lock().unwrap();
        assert!(vid.generation >= 1, "expected video frames from mGBA");
        // First pixel (0, 0) was written with bright green RGB555 (0x01F0)
        assert!(
            vid.rgba[1] > 100,
            "expected painted green VRAM pixel at (0,0), got RGBA {:?}",
            &vid.rgba[0..4]
        );
        assert!(
            peak > 0.01,
            "expected audible GBA PSG square wave in stereo output, got peak {peak}"
        );
    }
}
