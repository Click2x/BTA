//! The loop report (`LEONIDA_LOOP_REPORT=1`, diagnostics builds, off by default): which
//! translated loops end at the translator's iteration limit and not by their own test
//! (`leonida_shader::emit::loop_report`). For finding the program and loop that run to the limit
//! across big dispatches, when the card hangs and its reset fails (bug check 0x116).
//!
//! A translation made with the switch stores, where the limit stops a lane, its program's hash
//! and the loop header's console offset into a buffer every view heap shows at one slot, the one
//! before its null slot (`leonida_shader::emit::loop_report_slot`, [`show`]; the heap keeps that
//! slot out of its dynamic ones). The buffer lies in memory the CPU maps: [`report`], with the
//! diagnostics report, says each loop the first time its entry is found, and clears what it
//! read, so an entry two loops share shows both in turn.
//!
//! From VODKA 0.7.0 (GPL-3.0), larp-gpu/src/loopreport.rs.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::host;

/// The buffer's dwords: four an entry.
const DWORDS: usize = leonida_shader::emit::LOOP_REPORT_ENTRIES as usize * 4;

struct Made {
    buffer: ID3D12Resource,
    data: usize,
}

// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping.
unsafe impl Send for Made {}
// SAFETY: as above.
unsafe impl Sync for Made {}

static MADE: OnceLock<Option<Made>> = OnceLock::new();

fn made() -> Option<&'static Made> {
    MADE.get_or_init(|| {
        let (buffer, data) = host()?.shared_buffer(DWORDS as u64 * 4)?;
        // SAFETY: the buffer's whole mapping (a pooled one comes zeroed; one of its own may not).
        unsafe { std::ptr::write_bytes(data, 0, DWORDS * 4) };
        crate::host::name(&buffer, || "loop report".into());
        tracing::info!(
            slot = leonida_shader::emit::loop_report_slot(),
            "loop report on: translated loops stopped by the iteration limit are named (LEONIDA_LOOP_REPORT)"
        );
        Some(Made { buffer, data: data as usize })
    })
    .as_ref()
}

/// The slot a view heap whose null slot is `null` keeps for the report, if the switch is on: the
/// one shaders store through.
pub(crate) fn slot(null: u32) -> Option<u32> {
    if !leonida_shader::emit::loop_report() || null < 2 {
        return None;
    }
    let slot = leonida_shader::emit::loop_report_slot()?;
    if slot + 1 != null {
        tracing::warn!(null, slot, "loop report: not shown in a view heap whose null slot lies elsewhere");
        return None;
    }
    Some(slot)
}

/// Shows the report's buffer in view heap `heap`, whose null slot is `null`, at the slot shaders
/// store through ([`slot`]).
pub(crate) fn show(heap: &crate::descriptor::host::HostHeap, null: u32) {
    let Some(slot) = slot(null) else { return };
    if let Some(made) = made() {
        heap.loop_report_view_at(slot, &made.buffer, DWORDS as u32);
    }
}

/// The loops found so far, by program and loop offset: the reports that found each.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
static FOUND: Mutex<BTreeMap<(u64, u32), u64>> = Mutex::new(BTreeMap::new());

/// Says the loops stopped by the limit since the last report (with the diagnostics report).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn report() {
    let Some(Some(made)) = MADE.get() else { return };
    let data = made.data as *mut u32;
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    let (mut again, mut torn) = (0u64, 0u64);
    for entry in 0..DWORDS / 4 {
        // SAFETY: the mapping of DWORDS dwords. Shaders store into it while it is read and
        // cleared: an entry read or cleared in the middle of a store is told by its mark, and
        // its loop stores again on its next stop.
        let d: [u32; 4] = std::array::from_fn(|i| unsafe { data.add(entry * 4 + i).read_volatile() });
        if d == [0; 4] {
            continue;
        }
        for i in 0..4 {
            // SAFETY: as above.
            unsafe { data.add(entry * 4 + i).write_volatile(0) };
        }
        let Some((hash, offset)) = leonida_shader::emit::loop_report_read(d) else {
            torn += 1;
            continue;
        };
        let reports = found.entry((hash, offset)).or_insert(0);
        *reports += 1;
        if *reports == 1 {
            tracing::info!(
                hash = format_args!("{hash:016x}"),
                loop_at = format_args!("{offset:#x}"),
                "loop report: a translated loop was stopped by the iteration limit (said once per loop)"
            );
        } else {
            again += 1;
        }
    }
    let programs = found.keys().map(|k| k.0).collect::<std::collections::BTreeSet<_>>().len();
    tracing::debug!(
        loops = found.len(),
        programs,
        stopped_again = again,
        torn_entries = torn,
        "loop report: loops stopped by the iteration limit since the start, their programs, those found again \
         since the last report, entries read in the middle of a store"
    );
}
