//! Buffer views the title writes into a descriptor table's slot after a draw of the same frame has read the slot
//! through the table.
//!
//! A buffer view the title writes is not made in its host slot: the slot shows nothing until a draw reads it, and the
//! draw then makes it and brings what it views up to date (`crate::descriptor::host::HostHeap::mirror`). With list calls
//! translated while the title still records (`crate::list::thin`), the draws that read a slot may be translated before
//! the title writes it: on the console the card looks at the slot only when the list runs, so the title may write it
//! until it submits. The write then made a slot null that translated draws were still to read, and if no draw was
//! translated after it, the slot was still null when the lists ran: what was drawn with it was lost for a frame. The
//! title rewrites one view of its table of the frame every frame from a worker, mostly early and sometimes late, and
//! the mesh draws of plants and props read through it: every distant tree, or every leaf nearby, gone for one frame.
//!
//! `LEONIDA_TABLE_WRITES` (on; `0`: as before): a buffer view written into a slot that a draw of the frame under way has
//! read through the title's own table is made as it is written, and what it views is brought up to date with the
//! submissions that follow. Nothing waits and nothing is ordered for it.
//!
//! The cause and the rule are staticman256's, found and measured in ReTerryDavis/ReVIctory #178 (d772beec8,
//! GPL-3.0-or-later, as this); ported here 2026-12-09.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Whether a buffer view written into a slot a draw of the frame has read already is made at once
/// (`LEONIDA_TABLE_WRITES`).
pub(crate) fn on() -> bool {
    crate::toggled!("LEONIDA_TABLE_WRITES")
}

/// Views noted at a time: what more are written so is made all the same, and brought up to date by the draws that read
/// it, as before.
const MOST: usize = 64;

/// The views made as they were written ([`made`]): the frame, the slot in the title's heap and the record it held.
static NOTES: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(Vec::new());

/// How many [`NOTES`] holds (asked at every submission).
static NOTED: AtomicUsize = AtomicUsize::new(0);

/// Since the start: views made as they were written, those of them not noted ([`MOST`]), and ranges given to submissions
/// for them; when the three were last told (`crate::host::now_ms`).
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static TOLD: AtomicU64 = AtomicU64::new(0);

/// The title wrote the buffer view of record `key` into the slot at `handle` after a draw of the frame had read the slot,
/// and the view was made at once: what it views is still to be brought up to date ([`due`]).
pub(crate) fn made(handle: u64, key: u64) {
    let frame = crate::frame::current();
    {
        let mut notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
        notes.retain(|&(noted, at, _)| noted + 1 >= frame && at != handle);
        if notes.len() < MOST {
            notes.push((frame, handle, key));
        } else {
            COUNTS[1].fetch_add(1, Ordering::Relaxed);
        }
        NOTED.store(notes.len(), Ordering::Release);
    }
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    let now = crate::host::now_ms();
    let told = TOLD.load(Ordering::Relaxed);
    if now.saturating_sub(told) > 5000 && TOLD.compare_exchange(told, now, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        tracing::info!(
            "table writes (LEONIDA_TABLE_WRITES), since the start: {} buffer views made as the title wrote them into slots draws of \
             the frame had read, {} of them not noted (more than {MOST} at a time), {} ranges brought up to date with submissions",
            COUNTS[0].load(Ordering::Relaxed),
            COUNTS[1].load(Ordering::Relaxed),
            COUNTS[2].load(Ordering::Relaxed)
        );
    }
}

/// At a submission: the ranges to bring up to date before the first of its lists, for the views noted in this frame and
/// the one before ([`made`]) whose slots still hold them: every submission until then, as the lists that read a slot may
/// be in any of them.
pub(crate) fn due() -> Vec<(Arc<crate::shadow::Shadow>, u64, u64)> {
    if NOTED.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    let frame = crate::frame::current();
    let notes: Vec<(u64, u64)> = {
        let mut notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
        notes.retain(|&(noted, ..)| noted + 1 >= frame);
        NOTED.store(notes.len(), Ordering::Release);
        notes.iter().map(|&(_, at, key)| (at, key)).collect()
    };
    let mut found = Vec::new();
    for (handle, key) in notes {
        // (Written again since: that write's own.)
        let Some([_, i, generation]) = crate::descriptor::record_at(handle) else {
            continue;
        };
        if u64::from(generation) << 32 | u64::from(i) != key {
            continue;
        }
        let Some(view) = crate::descriptor::view(handle) else {
            continue;
        };
        let Some((shadow, address, len)) = crate::descriptor::host::buffer_copy(&view) else {
            continue;
        };
        let (from, to) = shadow.refresh_range(address, len);
        found.push((shadow, from, to));
    }
    COUNTS[2].fetch_add(found.len() as u64, Ordering::Relaxed);
    found
}
