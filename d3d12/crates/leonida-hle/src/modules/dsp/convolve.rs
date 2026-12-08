//! The DSP's convolution, computed on the CPU.
//!
//! The title hands over each impulse response already in the coprocessor's
//! layout. Read from the responses the retail title passes to `XDspActivate`
//! (every block below checked against its neighbours): blocks of 2048 floats, each
//! the unscaled 2048-point FFT of a 2048-sample window of the response that
//! starts one block (1024 samples) before that block's own 1024 samples
//! (window k covers samples (k-1)*1024 .. (k+1)*1024, zeros before 0). The
//! bins are interleaved re/im, 0 to 1023 in natural order; bin 0's imaginary
//! slot is 0 (the Nyquist bin is not kept). A last block that starts with
//! the word 0xFFFFACE1 holds the hardware's schedule and is not response data.
//!
//! With windows like that, an input block zero-padded to 2048 samples and
//! multiplied with window k gives, in the second half of the inverse FFT,
//! that block's part of the output k blocks later: each output block is the
//! second half of IFFT(sum over k of X[t-k] * H[k]) / 2048. How the hardware
//! scales its result is not known; `dsp::GAIN` makes up for it.

const N: usize = 2048;
const B: usize = 1024;
const TRAILER: u32 = 0xFFFF_ACE1;

/// A complex radix-2 FFT of 2048 points.
struct Fft {
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<u16>,
}

fn fft() -> &'static Fft {
    static FFT: std::sync::OnceLock<Fft> = std::sync::OnceLock::new();
    FFT.get_or_init(|| {
        let bits = N.trailing_zeros();
        let rev = (0..N).map(|i| (i.reverse_bits() >> (usize::BITS - bits)) as u16).collect();
        let (cos, sin) = (0..N / 2)
            .map(|k| {
                let a = -2.0 * std::f64::consts::PI * k as f64 / N as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .unzip();
        Fft { cos, sin, rev }
    })
}

impl Fft {
    /// In place; `inverse` flips the sign of the exponent and does not scale.
    fn run(&self, re: &mut [f32; N], im: &mut [f32; N], inverse: bool) {
        for i in 0..N {
            let j = self.rev[i] as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let sign = if inverse { -1.0 } else { 1.0 };
        let mut len = 2;
        while len <= N {
            let half = len / 2;
            let step = N / len;
            for start in (0..N).step_by(len) {
                for k in 0..half {
                    let (wr, wi) = (self.cos[k * step], sign * self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let (br, bi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                    re[b] = re[a] - br;
                    im[b] = im[a] - bi;
                    re[a] += br;
                    im[a] += bi;
                }
            }
            len *= 2;
        }
    }
}

/// Silent blocks skipped and the AVX2/FMA sum (`LEONIDA_DSP_SLOW=1`: the plain sum over every block, as before).
fn fast() -> bool {
    // diagnostics: also an in-run A/B switch (on = the old path)
    #[cfg(all(windows, feature = "diagnostics"))]
    if let Some(slow) = leonida_gpu::switched("LEONIDA_DSP_SLOW") {
        return !slow;
    }
    static FAST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FAST.get_or_init(|| std::env::var_os("LEONIDA_DSP_SLOW").is_none_or(|v| v != "1"))
}

#[cfg(target_arch = "x86_64")]
fn avx2() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma"))
}

/// While alive: denormal results flushed to zero and denormal inputs read as zero (MXCSR FTZ|DAZ);
/// the thread's MXCSR as it was on drop.
pub(crate) struct Flush {
    #[cfg(target_arch = "x86_64")]
    was: u32,
}

impl Flush {
    const FTZ_DAZ: u32 = 0x8040;

    pub(crate) fn new() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            let mut was = 0u32;
            // SAFETY: stmxcsr/ldmxcsr on this thread's own control register; only FTZ and DAZ change.
            unsafe {
                std::arch::asm!("stmxcsr [{}]", in(reg) &mut was, options(nostack, preserves_flags));
                let now = was | Self::FTZ_DAZ;
                std::arch::asm!("ldmxcsr [{}]", in(reg) &now, options(nostack, preserves_flags));
            }
            Self { was }
        }
        #[cfg(not(target_arch = "x86_64"))]
        Self {}
    }
}

impl Drop for Flush {
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: as in `new`: the register as it was.
        unsafe {
            std::arch::asm!("ldmxcsr [{}]", in(reg) &self.was, options(nostack, preserves_flags));
        }
    }
}

/// y += x * h, complex, per bin.
#[inline(always)]
fn mac(yr: &mut [f32; B], yi: &mut [f32; B], xr: &[f32], xi: &[f32], hr: &[f32], hi: &[f32]) {
    let (xr, xi, hr, hi) = (&xr[..B], &xi[..B], &hr[..B], &hi[..B]);
    for bin in 0..B {
        yr[bin] += xr[bin] * hr[bin] - xi[bin] * hi[bin];
        yi[bin] += xr[bin] * hi[bin] + xi[bin] * hr[bin];
    }
}

/// [`mac`] with fused multiply-adds, eight bins at a time.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn mac_avx2(yr: &mut [f32; B], yi: &mut [f32; B], xr: &[f32], xi: &[f32], hr: &[f32], hi: &[f32]) {
    use std::arch::x86_64::*;
    let (xr, xi, hr, hi) = (&xr[..B], &xi[..B], &hr[..B], &hi[..B]);
    for i in (0..B).step_by(8) {
        // SAFETY: i + 8 <= B for every slice (all B long).
        unsafe {
            let (a, b) = (_mm256_loadu_ps(xr.as_ptr().add(i)), _mm256_loadu_ps(xi.as_ptr().add(i)));
            let (c, d) = (_mm256_loadu_ps(hr.as_ptr().add(i)), _mm256_loadu_ps(hi.as_ptr().add(i)));
            let mut r = _mm256_loadu_ps(yr.as_ptr().add(i));
            let mut m = _mm256_loadu_ps(yi.as_ptr().add(i));
            r = _mm256_fmadd_ps(a, c, r);
            r = _mm256_fnmadd_ps(b, d, r);
            m = _mm256_fmadd_ps(a, d, m);
            m = _mm256_fmadd_ps(b, c, m);
            _mm256_storeu_ps(yr.as_mut_ptr().add(i), r);
            _mm256_storeu_ps(yi.as_mut_ptr().add(i), m);
        }
    }
}

/// What the sums cost, logged every 10 seconds (BTA 7 Dec): blocks, response windows in all and
/// those summed (the others' input was silent), and the time in the sums.
mod stats {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    struct S {
        since: Option<Instant>,
        blocks: u64,
        parts: u64,
        done: u64,
        longest: usize,
        time: Duration,
    }
    static S: Mutex<S> = Mutex::new(S { since: None, blocks: 0, parts: 0, done: 0, longest: 0, time: Duration::ZERO });
    pub(super) fn note(parts: usize, done: usize, took: Duration) {
        let mut s = S.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let since = *s.since.get_or_insert(now);
        s.blocks += 1;
        s.parts += parts as u64;
        s.done += done as u64;
        s.longest = s.longest.max(parts);
        s.time += took;
        let secs = (now - since).as_secs_f64();
        if secs >= 10.0 {
            tracing::info!(
                "audio DSP convolutions: {:.0} blocks/s, {:.0} windows a block ({} at most), {:.0}% summed (the rest silent), \
                 {:.1} ms/s in the sums",
                s.blocks as f64 / secs,
                s.parts as f64 / s.blocks as f64,
                s.longest,
                100.0 * s.done as f64 / s.parts.max(1) as f64,
                s.time.as_secs_f64() * 1e3 / secs
            );
            *s = S { since: Some(now), blocks: 0, parts: 0, done: 0, longest: 0, time: Duration::ZERO };
        }
    }
}

/// One mono convolution stream's state.
pub(super) struct Convolver {
    /// The response's windows: `parts` blocks of 1024 bins, split re/im.
    h_re: Vec<f32>,
    h_im: Vec<f32>,
    parts: usize,
    /// The last `parts` input spectra, a ring; `head` is the newest.
    x_re: Vec<f32>,
    x_im: Vec<f32>,
    head: usize,
    /// Per ring slot: its input block was silent (its spectrum is zeros).
    silent: Vec<bool>,
    /// Input blocks in a row that were silent: once the ring holds only
    /// silence, the output is silence without any arithmetic.
    quiet: usize,
}

impl Convolver {
    /// `None` when the response is not in the layout described above.
    pub(super) fn new(ir: &[f32]) -> Option<Self> {
        if ir.is_empty() || !ir.len().is_multiple_of(N) {
            return None;
        }
        let mut blocks = ir.len() / N;
        if ir[(blocks - 1) * N].to_bits() == TRAILER {
            blocks -= 1;
        }
        // trailing windows of zeros add nothing
        while blocks > 0 && ir[(blocks - 1) * N..blocks * N].iter().all(|&v| v == 0.0) {
            blocks -= 1;
        }
        let parts = blocks.max(1);
        let mut h_re = vec![0f32; parts * B];
        let mut h_im = vec![0f32; parts * B];
        for k in 0..blocks {
            let block = &ir[k * N..(k + 1) * N];
            for bin in 0..B {
                let (r, i) = (block[2 * bin], block[2 * bin + 1]);
                // a non-finite value is not response data; leave it out
                h_re[k * B + bin] = if r.is_finite() { r } else { 0.0 };
                h_im[k * B + bin] = if i.is_finite() { i } else { 0.0 };
            }
        }
        Some(Self {
            h_re,
            h_im,
            parts,
            x_re: vec![0f32; parts * B],
            x_im: vec![0f32; parts * B],
            silent: vec![true; parts],
            head: 0,
            quiet: usize::MAX,
        })
    }

    /// One block: 1024 input samples in, 1024 output samples out, times `gain`.
    pub(super) fn process(&mut self, input: &[f32], output: &mut [f32], gain: f32) {
        // BTA 7 Dec: reverb tails make denormal products, 50-100x slower on this CPU; the game ran
        // these sums at ~3.7 us a window against ~0.2 us. Flushed to zero for the block only (the
        // title thread's own MXCSR comes back after); values under 1e-38 are not audible.
        let _flush = fast().then(Flush::new);
        self.block(input, output, gain);
    }

    fn block(&mut self, input: &[f32], output: &mut [f32], gain: f32) {
        let silent = input.iter().all(|&v| v == 0.0 || !v.is_finite());
        self.quiet = if silent { self.quiet.saturating_add(1) } else { 0 };
        self.head = (self.head + 1) % self.parts;
        let slot = self.head * B;
        if silent {
            self.x_re[slot..slot + B].fill(0.0);
            self.x_im[slot..slot + B].fill(0.0);
            if self.quiet >= self.parts {
                self.silent[self.head] = true;
                output.fill(0.0);
                return;
            }
        } else {
            let mut re = [0f32; N];
            let mut im = [0f32; N];
            for (r, &v) in re.iter_mut().zip(input) {
                *r = if v.is_finite() { v } else { 0.0 };
            }
            fft().run(&mut re, &mut im, false);
            self.x_re[slot..slot + B].copy_from_slice(&re[..B]);
            self.x_im[slot..slot + B].copy_from_slice(&im[..B]);
        }
        self.silent[self.head] = silent;
        // sum over k of X[t-k] * H[k]; a silent input block's spectrum is all zeros and adds nothing
        // (BTA 7 Dec: the trace showed this sum at ~18% of the title's busiest thread).
        let mut yr = [0f32; N];
        let mut yi = [0f32; N];
        let fast = fast();
        let started = std::time::Instant::now();
        let mut done = 0;
        for k in 0..self.parts {
            let slot = (self.head + self.parts - k) % self.parts;
            if fast && self.silent[slot] {
                continue;
            }
            done += 1;
            let (x, h) = (slot * B, k * B);
            let (xr, xi) = (&self.x_re[x..x + B], &self.x_im[x..x + B]);
            let (hr, hi) = (&self.h_re[h..h + B], &self.h_im[h..h + B]);
            let (yr, yi) = ((&mut yr[..B]).try_into().unwrap(), (&mut yi[..B]).try_into().unwrap());
            #[cfg(target_arch = "x86_64")]
            if fast && avx2() {
                // SAFETY: the CPU has AVX2 and FMA (checked).
                unsafe { mac_avx2(yr, yi, xr, xi, hr, hi) };
                continue;
            }
            mac(yr, yi, xr, xi, hr, hi);
        }
        stats::note(self.parts, done, started.elapsed());
        // the spectrum of a real signal: the upper half mirrors the lower (Nyquist bin stays 0)
        for bin in 1..B {
            yr[N - bin] = yr[bin];
            yi[N - bin] = -yi[bin];
        }
        yi[0] = 0.0;
        fft().run(&mut yr, &mut yi, true);
        let scale = gain / N as f32;
        for (o, &v) in output.iter_mut().zip(&yr[B..]) {
            *o = v * scale;
        }
    }
}

/// Builds a response in the hardware layout from time-domain samples, as
/// the title's responses were found to be laid out.
#[cfg(test)]
pub(super) fn layout(ir: &[f32]) -> Vec<f32> {
    // one window more than the response has blocks: its first half holds the last block
    let blocks = ir.len().div_ceil(B) + 1;
    let mut out = vec![0f32; (blocks + 1) * N];
    for k in 0..blocks {
        let mut re = [0f32; N];
        let mut im = [0f32; N];
        for (i, r) in re.iter_mut().enumerate() {
            let t = (k * B + i) as isize - B as isize;
            if t >= 0 && (t as usize) < ir.len() {
                *r = ir[t as usize];
            }
        }
        fft().run(&mut re, &mut im, false);
        for bin in 0..B {
            out[k * N + 2 * bin] = re[bin];
            out[k * N + 2 * bin + 1] = if bin == 0 { 0.0 } else { im[bin] };
        }
    }
    out[blocks * N] = f32::from_bits(TRAILER);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_direct_convolution_across_blocks() {
        let ir: Vec<f32> = (0..2500).map(|i| ((i * 37 % 101) as f32 - 50.0) / 400.0 * (-(i as f32) / 900.0).exp()).collect();
        let mut c = Convolver::new(&layout(&ir)).unwrap();
        // block 2 silent: its slot is skipped in the sum
        let input: Vec<f32> =
            (0..B * 5).map(|i| if i / B == 2 { 0.0 } else { ((i * 13 % 29) as f32 - 14.0) / 20.0 }).collect();
        let mut got = vec![0f32; B * 5];
        for (i, o) in input.chunks(B).zip(got.chunks_mut(B)) {
            c.process(i, o, 1.0);
        }
        for n in 0..B * 5 {
            let want: f32 = (0..=n).filter(|&m| n - m < ir.len()).map(|m| input[m] * ir[n - m]).sum();
            assert!((got[n] - want).abs() < 2e-3, "sample {n}: {} vs {want}", got[n]);
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_avx2_sum_matches_the_plain_one() {
        if !avx2() {
            return;
        }
        let v = |s: usize| -> Vec<f32> { (0..B).map(|i| (((i * s) % 97) as f32 - 48.0) / 50.0).collect() };
        let (xr, xi, hr, hi) = (v(3), v(7), v(11), v(13));
        let (mut ar, mut ai, mut br, mut bi) = ([0.5f32; B], [0.25f32; B], [0.5f32; B], [0.25f32; B]);
        mac(&mut ar, &mut ai, &xr, &xi, &hr, &hi);
        // SAFETY: checked above.
        unsafe { mac_avx2(&mut br, &mut bi, &xr, &xi, &hr, &hi) };
        for n in 0..B {
            assert!((ar[n] - br[n]).abs() < 1e-5 && (ai[n] - bi[n]).abs() < 1e-5, "bin {n}");
        }
    }

    /// `cargo test -p leonida-hle --release convolver_speed -- --ignored --nocapture`
    #[cfg(target_arch = "x86_64")]
    #[test]
    #[ignore]
    fn convolver_speed() {
        let parts: usize = std::env::var("PARTS").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
        let tiny: f32 = std::env::var("TINY").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let v = |s: usize| -> Vec<f32> { (0..parts * B).map(|i| (((i * s) % 97) as f32 - 48.0) / 50.0 * tiny).collect() };
        let (xr, xi, hr, hi) = (v(3), v(7), v(11), v(13));
        let (mut yr, mut yi) = ([0f32; B], [0f32; B]);
        for (label, avx, flush) in [("plain", false, false), ("avx2", true, false), ("avx2+flush", true, true)] {
            let _flush = flush.then(Flush::new);
            let t = std::time::Instant::now();
            for _ in 0..200 {
                for k in 0..parts {
                    let s = k * B..(k + 1) * B;
                    if avx {
                        // SAFETY: the test machine has AVX2 (BTA dev PC).
                        unsafe { mac_avx2(&mut yr, &mut yi, &xr[s.clone()], &xi[s.clone()], &hr[s.clone()], &hi[s]) };
                    } else {
                        mac(&mut yr, &mut yi, &xr[s.clone()], &xi[s.clone()], &hr[s.clone()], &hi[s]);
                    }
                }
            }
            println!("{label}: {:.1} us a block of {parts} parts", t.elapsed().as_secs_f64() * 1e6 / 200.0);
            std::hint::black_box((&yr, &yi));
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_flush_is_undone() {
        let read = || {
            let mut v = 0u32;
            // SAFETY: reads this thread's MXCSR.
            unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &mut v, options(nostack, preserves_flags)) };
            v
        };
        let before = read();
        {
            let _f = Flush::new();
            assert_eq!(read() & Flush::FTZ_DAZ, Flush::FTZ_DAZ);
            assert_eq!(std::hint::black_box(1e-20f32) * std::hint::black_box(1e-20f32), 0.0);
        }
        assert_eq!(read(), before);
    }

    #[test]
    fn a_silent_ring_gives_silence() {
        let mut c = Convolver::new(&layout(&[1.0, 0.5])).unwrap();
        let mut out = vec![1f32; B];
        for _ in 0..4 {
            c.process(&[0.0; B], &mut out, 1.0);
        }
        assert!(out.iter().all(|&v| v == 0.0));
    }
}
