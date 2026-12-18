//! BTA (12 Dec 2026): the title's streamed chunks, final from their placement to their release
//! (`LEONIDA_STREAMED_FINAL=tell|on`; the loader's detours, `leonida_loader::streamed`, tell of them).
//!
//! The method is larp's / VODKA 0.7.0's (`larp_gpu::finals`, `streamed`; GPL-3.0, credit larp/CNF,
//! skuza-oss): a chunk the title placed is not written by the title again before it goes back, so its host
//! copies need no asking of the write watch and no refresh once copied. Step 1 (`tell`): the registry and
//! counters of how much of what the submissions ask about and refresh lies in final chunks; nothing skipped.

use std::collections::BTreeMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Final ranges in window B: start to end.
static FINALS: RwLock<BTreeMap<usize, usize>> = RwLock::new(BTreeMap::new());
/// Vertex copies' buffers the title filled (window B): start to end (diagnostics, step 1).
static FILLED: RwLock<BTreeMap<usize, usize>> = RwLock::new(BTreeMap::new());
static FILL_EVENTS: AtomicU64 = AtomicU64::new(0);
/// Made, ended (whole ranges taken out by a release or a placement over them).
static EVENTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Per frame line: refresh spans, of them wholly final, their bytes, final bytes of them; asked ranges, wholly
/// final, bytes, final bytes.
static SEEN: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// Per frame line: refreshes that copied, bytes, us; of them in final ranges (wholly): count, bytes, us.
static COPIED: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

fn filled_bytes(from: usize, to: usize) -> usize {
    let map = FILLED.read().unwrap_or_else(|e| e.into_inner());
    map.range(..to).rev().take_while(|&(_, &e)| e > from).map(|(&s, &e)| e.min(to) - s.max(from)).sum()
}

/// A refresh of `[src, src + len)` copied `copied` bytes in `us` (diagnostics).
pub(crate) fn note_copied(src: usize, len: usize, copied: u64, us: u64) {
    if copied == 0 {
        return;
    }
    let fill = filled_bytes(src, src + len);
    if fill > 0 {
        for (i, v) in [1, copied, us].into_iter().enumerate() {
            COPIED[6 + i].fetch_add(v, Relaxed);
        }
    }
    let at = if final_bytes(src, src + len) == len { 3 } else { 0 };
    for (i, v) in [1, copied, us].into_iter().enumerate() {
        COPIED[i].fetch_add(v, Relaxed);
        if at == 3 {
            COPIED[3 + i].fetch_add(v, Relaxed);
        }
    }
}

fn take_out(map: &mut BTreeMap<usize, usize>, start: usize, end: usize) -> usize {
    let gone: Vec<usize> = map.range(..end).rev().take_while(|&(_, &e)| e > start).map(|(&s, _)| s).collect();
    for s in &gone {
        map.remove(s);
    }
    gone.len()
}

/// A chunk `[start, end)` (window B) was placed (`placed` 1) or goes back (0).
pub fn streamed_event(start: usize, end: usize, placed: u8) {
    if end <= start {
        return;
    }
    if placed == 2 {
        FILL_EVENTS.fetch_add(1, Relaxed);
        let mut map = FILLED.write().unwrap_or_else(|e| e.into_inner());
        take_out(&mut map, start, end);
        map.insert(start, end);
        return;
    }
    let mut map = FINALS.write().unwrap_or_else(|e| e.into_inner());
    let n = take_out(&mut map, start, end) as u64;
    EVENTS[1].fetch_add(n, Relaxed);
    if placed != 0 {
        map.insert(start, end);
        EVENTS[0].fetch_add(1, Relaxed);
    } else {
        EVENTS[2].fetch_add(1, Relaxed);
    }
}

/// The bytes of `[from, to)` in final ranges.
pub(crate) fn final_bytes(from: usize, to: usize) -> usize {
    let map = FINALS.read().unwrap_or_else(|e| e.into_inner());
    map.range(..to).rev().take_while(|&(_, &e)| e > from).map(|(&s, &e)| e.min(to) - s.max(from)).sum()
}

fn note(at: usize, ranges: impl Iterator<Item = (usize, usize)>) {
    if FINALS.read().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    let (mut n, mut whole, mut bytes, mut fin) = (0u64, 0u64, 0u64, 0u64);
    for (from, to) in ranges {
        if to <= from {
            continue;
        }
        let f = final_bytes(from, to);
        n += 1;
        whole += u64::from(f == to - from);
        bytes += (to - from) as u64;
        fin += f as u64;
    }
    for (i, v) in [n, whole, bytes, fin].into_iter().enumerate() {
        SEEN[at + i].fetch_add(v, Relaxed);
    }
}

/// Spans a flush refreshes (diagnostics).
pub(crate) fn note_refreshes(spans: impl Iterator<Item = (usize, usize)>) {
    note(0, spans);
}

/// Ranges a submission asks the write watch about (diagnostics).
pub(crate) fn note_asked(ranges: &[(usize, usize)]) {
    note(4, ranges.iter().copied());
}

/// With the frame line.
pub(crate) fn line(frames: f64) {
    let e: Vec<u64> = EVENTS.iter().map(|a| a.swap(0, Relaxed)).collect();
    let s: Vec<f64> = SEEN.iter().map(|a| a.swap(0, Relaxed) as f64 / frames).collect();
    let c: Vec<f64> = COPIED.iter().map(|a| a.swap(0, Relaxed) as f64 / frames).collect();
    let (live, live_bytes) = {
        let map = FINALS.read().unwrap_or_else(|e| e.into_inner());
        (map.len(), map.iter().map(|(s, e)| e - s).sum::<usize>())
    };
    if live == 0 && e.iter().all(|&v| v == 0) && c.iter().all(|&v| v == 0.0) {
        return;
    }
    tracing::info!(
        "streamed chunks final (LEONIDA_STREAMED_FINAL): {live} ranges, {:.0} MB; since the last line {} made, {} taken out, {} released; \
         per frame refreshes {:.0} spans, {:.0} wholly final, {:.1} of {:.1} MB final; askings {:.0} ranges, {:.0} wholly final, {:.1} of {:.1} MB final;          refreshes that copied {:.0}, {:.2} MB, {:.2} ms, of them in final ranges {:.0}, {:.2} MB, {:.2} ms,          touching filled vertex copies {:.0}, {:.2} MB, {:.2} ms; fills {:.0}, {} buffers filled ever",
        live_bytes as f64 / 1e6,
        e[0],
        e[1],
        e[2],
        s[0],
        s[1],
        s[3] / 1e6,
        s[2] / 1e6,
        s[4],
        s[5],
        s[7] / 1e6,
        s[6] / 1e6,
        c[0],
        c[1] / 1e6,
        c[2] / 1e3,
        c[3],
        c[4] / 1e6,
        c[5] / 1e3,
        c[6],
        c[7] / 1e6,
        c[8] / 1e3,
        FILL_EVENTS.swap(0, Relaxed) as f64 / frames,
        FILLED.read().unwrap_or_else(|e| e.into_inner()).len(),
    );
}
