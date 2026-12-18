//! Upload at remap (`LEONIDA_REMAP_UPLOAD=<ms>`, off unless given a number
//! above 0): when the title maps other pages into the streaming pager's GPU
//! window (window B, `0x7_0000_0000` up to `0xD_0000_0000`), a thread of its
//! own refreshes the host copies over that memory `<ms>` milliseconds later,
//! so that the submitting thread's refreshes find them up to date
//! (`Shadow::nothing_new`) instead of copying them on its own time.
//!
//! Why: on the boat ~81% of refresh time is window-B memory outside title
//! buffers, ~70% of whose re-copied bytes really changed (the pager maps
//! other pages there); in place is not possible (scattered pages).
//!
//! What it assumes: the title maps pages only once the card is done with
//! what was there (its own fence waits), so writing the new bytes into the
//! copy early touches nothing a queued submission reads. A copy's refresh
//! takes the copy's own lock (`copied`), so this thread and the submitting
//! thread's refreshes of one copy do not overlap.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};

const LO: usize = 0x7_0000_0000;
const HI: usize = 0xD_0000_0000;

/// The delay in milliseconds; 0: off.
pub(crate) fn delay_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("LEONIDA_REMAP_UPLOAD").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0))
}

/// On now: by the in-run A/B if it names `LEONIDA_REMAP_UPLOAD` (then
/// 2 ms unless the variable gives another delay), else by the variable.
fn active() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_REMAP_UPLOAD") {
        return on;
    }
    delay_ms() > 0
}

static QUEUE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
static WAKE: Condvar = Condvar::new();

/// Since the last line: remaps noted, ranges looked at, copies refreshed,
/// bytes copied, microseconds.
static STATS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The runtime mapped title memory `[at, at + len)`.
pub(crate) fn remapped(at: usize, len: usize) {
    if !active() || len == 0 || at < LO || at.saturating_add(len) > HI {
        return;
    }
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("leonida-remap-upload".into()).spawn(worker) {
            tracing::warn!(error = %e, "no remap upload thread");
        }
    });
    STATS[0].fetch_add(1, Relaxed);
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push((at, at + len));
    WAKE.notify_one();
}

fn worker() {
    // Never into the shared job queue: see `crate::shadow::NARROW`.
    crate::shadow::NARROW.set(true);
    let delay = std::time::Duration::from_millis(if delay_ms() == 0 { 2 } else { delay_ms() });
    let mut last_line = std::time::Instant::now();
    loop {
        {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            while q.is_empty() {
                q = WAKE.wait_timeout(q, std::time::Duration::from_secs(1)).unwrap_or_else(|e| e.into_inner()).0;
                if last_line.elapsed().as_secs() >= 10 && q.is_empty() {
                    break;
                }
            }
        }
        std::thread::sleep(delay);
        let mut ranges = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
        ranges.sort_unstable();
        let mut joined: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
        for (a, e) in ranges {
            match joined.last_mut() {
                Some(last) if a <= last.1 => last.1 = last.1.max(e),
                _ => joined.push((a, e)),
            }
        }
        let began = std::time::Instant::now();
        for (a, e) in joined {
            STATS[1].fetch_add(1, Relaxed);
            for shadow in crate::shadow::loose_over(a as u64, e as u64) {
                let (start, end) = shadow.span();
                let (from, to) = (a.max(start as usize), e.min((start + end) as usize));
                if from >= to {
                    continue;
                }
                let copied = shadow.update(from, to - from);
                STATS[2].fetch_add(1, Relaxed);
                STATS[3].fetch_add(copied as u64, Relaxed);
            }
        }
        STATS[4].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        if last_line.elapsed().as_secs() >= 10 {
            last_line = std::time::Instant::now();
            let s = STATS.each_ref().map(|s| s.swap(0, Relaxed));
            tracing::info!(
                "upload at remap (LEONIDA_REMAP_UPLOAD={} ms), last 10 s: {} remaps, {} ranges, {} copies refreshed, {:.1} MB copied, {:.1} ms",
                delay_ms(),
                s[0],
                s[1],
                s[2],
                s[3] as f64 / 1e6,
                s[4] as f64 / 1e3
            );
        }
    }
}
