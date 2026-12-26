//! Diagnostics: which host copies' bytes cross the bus, and which way: per
//! copy (title address, bytes) what was sent up and what shaders wrote that
//! was fetched, a frame; and how many different 64 KiB pieces of it. Every
//! five seconds, the eight that move most. For placing resources: a copy whose
//! pieces are fetched every frame and never sent up is written by shaders
//! alone, and nobody but shaders may read it.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// Of a copy, each way (up, fetched): bytes, and the pieces (64 KiB).
#[derive(Default)]
struct Moved {
    bytes: [u64; 2],
    pieces: [HashSet<u32>; 2],
    /// Ranges sent up.
    ranges: u64,
}

pub(super) const UP: usize = 0;
pub(super) const FETCHED: usize = 1;

static MOVED: Mutex<Option<HashMap<(u64, u64), Moved>>> = Mutex::new(None);

/// Offsets `ranges` of the copy of `span` (title address, bytes) went `way`.
pub(super) fn moved(way: usize, span: (u64, u64), ranges: impl Iterator<Item = (usize, usize)>) {
    if !crate::copystat::kept() {
        return;
    }
    let mut all = MOVED.lock().unwrap_or_else(|e| e.into_inner());
    let m = all.get_or_insert_with(Default::default).entry(span).or_default();
    // (Thousands of runs lie in one piece, one after the other.)
    let mut last = u32::MAX;
    for (from, to) in ranges.filter(|r| r.0 < r.1) {
        m.bytes[way] += (to - from) as u64;
        m.ranges += u64::from(way == UP);
        let (first, end) = ((from >> 16) as u32, ((to - 1) >> 16) as u32);
        if (first, end) != (last, last) {
            m.pieces[way].extend(first..=end);
        }
        last = end;
    }
}

/// For the log, over `frames` frames.
pub(super) fn line(frames: f64) {
    let all = MOVED.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|(_, m)| std::cmp::Reverse(m.bytes[0] + m.bytes[1]));
    let mb = |b: u64| b as f64 / 1e6 / frames.max(1.0);
    let sum = |way: usize| all.iter().map(|(_, m)| m.bytes[way]).sum::<u64>();
    // Copies that only move one way.
    let only = |way: usize| all.iter().filter(|(_, m)| m.bytes[1 - way] == 0).map(|(_, m)| m.bytes[way]).sum::<u64>();
    tracing::info!(
        "landings in title memory looked at by refreshes per frame (LEONIDA_LAND_ECHO=0: sent up): {:.1} MB held already and left, \
         {:.1} MB the title's too",
        mb(crate::shadow::ECHO[0].swap(0, std::sync::atomic::Ordering::Relaxed)),
        mb(crate::shadow::ECHO[1].swap(0, std::sync::atomic::Ordering::Relaxed)),
    );
    {
        let d = [0, 1, 2, 3].map(|i| crate::shadow::COPYDIFF[i].swap(0, std::sync::atomic::Ordering::Relaxed));
        if d[0] > 0 {
            tracing::info!(
                "plain copies of title memory per frame (LEONIDA_COPY_DIFF): {:.1} MB looked at, {:.1} MB of it already as the copy held it \
                 ({:.0}%); {:.0} pages of 4 KiB, {:.0} of them the same ({:.0}%)",
                mb(d[0]),
                mb(d[1]),
                100.0 * d[1] as f64 / d[0] as f64,
                d[2] as f64 / frames.max(1.0),
                d[3] as f64 / frames.max(1.0),
                100.0 * d[3] as f64 / d[2].max(1) as f64,
            );
        }
    }
    {
        // Windows over a 4 MiB line, and of them those whose lower half shaders write in the cell's own window.
        let mut sums = [(0u64, 0u64, 0u64); 3];
        for (span, m) in &all {
            let kind = match crate::shadow::over_line(*span) {
                false => 0,
                true => 1 + usize::from(crate::shadow::cell_written(span.0)),
            };
            let s = &mut sums[kind];
            *s = (s.0 + 1, s.1 + m.ranges, s.2 + m.bytes[UP]);
        }
        let f = frames.max(1.0);
        tracing::info!(
            "sent up per frame by kind of copy: over no line {} copies {:.0} ranges {:.2} MB; over a 4 MiB line, still {} copies \
             {:.0} ranges {:.2} MB, written by shaders {} copies {:.0} ranges {:.2} MB",
            sums[0].0, sums[0].1 as f64 / f, mb(sums[0].2), sums[1].0, sums[1].1 as f64 / f, mb(sums[1].2), sums[2].0,
            sums[2].1 as f64 / f, mb(sums[2].2),
        );
        // The windows over a line that take the most ranges, and the cells' own windows below and above that line.
        let mut over: Vec<_> = all.iter().filter(|(span, _)| crate::shadow::over_line(*span)).collect();
        over.sort_by_key(|(_, m)| std::cmp::Reverse(m.ranges));
        for ((start, len), m) in over.into_iter().take(6) {
            let own = crate::shadow::window_state(*start);
            let (below, above) = (crate::shadow::window_state(start - len / 2), crate::shadow::window_state(start + len / 2));
            tracing::info!(
                "  over a line {start:#x}: {:.0} ranges {:.3} MB in {} pieces a frame; (alive, asks, written) own {own:?} below {below:?} above {above:?}",
                m.ranges as f64 / f, mb(m.bytes[UP]), m.pieces[UP].len(),
            );
        }
    }
    tracing::info!(
        "bytes of host copies over the bus per frame: {:.1} MB up ({:.1} of copies nothing was fetched from), {:.1} MB fetched \
         ({:.1} of copies nothing was sent up to), {} copies; the most:",
        mb(sum(UP)),
        mb(only(UP)),
        mb(sum(FETCHED)),
        mb(only(FETCHED)),
        all.len()
    );
    for ((start, len), m) in all.into_iter().take(8) {
        let both = m.pieces[0].intersection(&m.pieces[1]).count();
        tracing::info!(
            "  {start:#x}+{len:#x}: {:.2} MB up in {} different pieces, {:.2} MB fetched in {}, {both} of them both ways",
            mb(m.bytes[0]),
            m.pieces[0].len(),
            mb(m.bytes[1]),
            m.pieces[1].len()
        );
    }
}
