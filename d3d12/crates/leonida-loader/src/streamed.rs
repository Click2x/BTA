//! BTA (12 Dec 2026): the title's streamed resources' physical chunks, placed and released
//! (`LEONIDA_STREAMED_FINAL=tell|on`, 1.0.2.1 only).
//!
//! Ported from VODKA 0.7.0 / larp (GPL-3.0; credit larp/CNF, skuza-oss): `apps/larp/src/hooks.rs`
//! (`physical_chunks`, `chunks_placed`, `chunk_released`, `map_released`) and the 1.0.2.1 table in
//! `larp-game/src/hooks.rs` (`StreamedChunks`). What the title does, from larp's reading of it: every store's
//! place function ends with `xmem_pager_writeback_ranges_if_unaliased_q(map)`, once the resource is built; no
//! place function writes a physical chunk, and no later title code was found that does. A chunk goes back
//! through `xmem_stream_free_single_chunk_q(address, size, is_physical)` or, below 0x801 bytes and for a map
//! with a page count at +2, through `xmem_resource_map_release_q(manager, map)`. A freed range can be handed out
//! again at once, so the releases are told before the title's function runs, and placed before the placement.
//!
//! Here all three are wrappers that call the title's function as it was (larp replaces the placement, whose
//! cache write-back means nothing with its single window; BTA keeps the title's pager and both windows). The
//! chunks are named in window A (`xmem_pager_cpu_window_A`); what is told is moved to window B, the address the
//! GPU is given, as the title's root view setters do.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(crate) const ENV: &str = "LEONIDA_STREAMED_FINAL";

const PLACE: usize = 0;
const FREE: usize = 1;
const FREE_MAP: usize = 2;
const FILL: usize = 3;
static ORIGINALS: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
/// Vertex copy fills: count, bytes.
pub(crate) static FILLS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The pager's window globals: A, size, B (title + 0x9E1DAC0 / C8 / D0).
static WINDOW_GLOBALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// Placements, chunks placed, chunk bytes placed, single releases, releases in maps.
pub(crate) static TOLD: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Where the events go (`leonida_gpu::streamed_event`): (start, end) in window B, and 1 placed, 0 released,
/// 2 a vertex copy filled.
static SINK: AtomicUsize = AtomicUsize::new(0);

pub fn set_sink(sink: fn(usize, usize, u8)) {
    SINK.store(sink as usize, Ordering::Release);
}

fn tell(start: usize, end: usize, placed: u8) {
    let sink = SINK.load(Ordering::Acquire);
    if sink != 0 {
        // SAFETY: only `set_sink` stores here, a function of this signature.
        let f: fn(usize, usize, u8) = unsafe { std::mem::transmute(sink) };
        f(start, end, placed);
    }
}

pub(crate) fn asked() -> bool {
    std::env::var_os(ENV).is_some_and(|v| !v.is_empty() && v != "0" && v != "off")
}

fn original(row: usize) -> usize {
    ORIGINALS[row].load(Ordering::Acquire)
}

/// (A, size, B) as the title holds them now.
fn windows() -> (usize, usize, usize) {
    let read = |i: usize| {
        let at = WINDOW_GLOBALS[i].load(Ordering::Relaxed);
        // SAFETY: a global of the title's image, mapped for good.
        if at == 0 { 0 } else { unsafe { (at as *const usize).read_volatile() } }
    };
    (read(0), read(1), read(2))
}

/// The address the GPU is given for title address `at`.
fn bound((a, size, b): (usize, usize, usize), at: usize) -> usize {
    if size != 0 && at >= a && at - a < size { at - a + b } else { at }
}

/// (destination, size) of each physical chunk of a resource map: counts of virtual and physical chunks at +0
/// and +1, chunks of 24 bytes `{source, destination, size}` from +16, the physical ones after the virtual ones.
///
/// # Safety
/// `map` is a resource map the title passed to one of its functions, alive for the call.
unsafe fn physical_chunks(map: *const u8) -> Vec<(usize, usize)> {
    // SAFETY: by the contract, the header and the chunks it counts.
    unsafe {
        let (virtuals, physicals) = (usize::from(map.read()), usize::from(map.add(1).read()));
        (virtuals..virtuals + physicals)
            .map(|i| {
                let chunk = map.add(16 + 24 * i).cast::<u64>();
                (chunk.add(1).read_unaligned() as usize, chunk.add(2).read_unaligned() as usize)
            })
            .collect()
    }
}

extern "system" fn placing(map: *const u8) -> u64 {
    // SAFETY: the function as it was, one argument.
    let f: extern "system" fn(*const u8) -> u64 = unsafe { std::mem::transmute(original(PLACE)) };
    let result = f(map);
    if !map.is_null() {
        // SAFETY: the map the title passed, alive for this call.
        let chunks = unsafe { physical_chunks(map) };
        let w = windows();
        TOLD[0].fetch_add(1, Ordering::Relaxed);
        for (at, size) in chunks {
            if at == 0 || size == 0 {
                continue;
            }
            TOLD[1].fetch_add(1, Ordering::Relaxed);
            TOLD[2].fetch_add(size as u64, Ordering::Relaxed);
            let start = bound(w, at);
            tell(start, start.saturating_add(size), 1);
        }
    }
    result
}

extern "system" fn freeing(address: u64, size: u64, is_physical: u64) -> u64 {
    // SAFETY: the function as it was, three arguments.
    let f: extern "system" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(original(FREE)) };
    if is_physical & 0xff != 0 && address != 0 {
        TOLD[3].fetch_add(1, Ordering::Relaxed);
        let start = bound(windows(), address as usize);
        tell(start, start.saturating_add((size as usize).max(1)), 0);
    }
    f(address, size, is_physical)
}

extern "system" fn freeing_map(manager: usize, map: *const u8) -> u64 {
    // SAFETY: the function as it was, two arguments.
    let f: extern "system" fn(usize, *const u8) -> u64 = unsafe { std::mem::transmute(original(FREE_MAP)) };
    if !map.is_null() {
        // SAFETY: the map the title passed, alive for this call.
        let (whole, chunks) = unsafe { (map.add(2).cast::<u16>().read_unaligned() != 0, physical_chunks(map)) };
        let w = windows();
        for (at, size) in chunks {
            if at != 0 && (whole || size < 0x801) {
                TOLD[4].fetch_add(1, Ordering::Relaxed);
                let start = bound(w, at);
                tell(start, start.saturating_add(size.max(1)), 0);
            }
        }
    }
    f(manager, map)
}

/// The three functions that write the vertices of a vertex-buffer editor copy (`fn(owner, ...)`, larp's
/// `vertex_copy_filled`): the function, then the bytes of the copy's vertex buffer object are told (event 2):
/// owner +32 the copy, copy +32 its buffer object (+8 count, +0xC stride in the low 12 bits, +0x18 memory).
fn filled<const N: usize>(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was; at most four integer arguments, its `rax` passed back.
    let f: extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(original(FILL + N)) };
    let result = f(owner, b, c, d);
    if owner != 0 {
        // SAFETY: the owner the title passed, alive for this call; its copy and the copy's buffer object.
        let (memory, len) = unsafe {
            let copy = ((owner as usize + 32) as *const usize).read_unaligned();
            let buffer = if copy == 0 { 0 } else { ((copy + 32) as *const usize).read_unaligned() };
            if buffer == 0 {
                (0, 0)
            } else {
                let count = ((buffer + 8) as *const u32).read_unaligned() as usize;
                let stride = (((buffer + 0xC) as *const u16).read_unaligned() & 0xFFF) as usize;
                (((buffer + 0x18) as *const u64).read_unaligned() as usize, count * stride)
            }
        };
        if memory != 0 && len != 0 {
            FILLS[0].fetch_add(1, Ordering::Relaxed);
            FILLS[1].fetch_add(len as u64, Ordering::Relaxed);
            let start = bound(windows(), memory);
            tell(start, start.saturating_add(len), 2);
        }
    }
    result
}

extern "system" fn filled_0(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    filled::<0>(owner, b, c, d)
}
extern "system" fn filled_1(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    filled::<1>(owner, b, c, d)
}
extern "system" fn filled_2(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    filled::<2>(owner, b, c, d)
}

/// Places the three detours in the image at `base` (the releases first); how many were placed.
///
/// # Safety
/// `base` is the 1.0.2.1 title image, mapped, and no title code has run.
pub(crate) unsafe fn place(base: usize) -> usize {
    for (slot, rva) in WINDOW_GLOBALS.iter().zip([0x9E1_DAC0usize, 0x9E1_DAC8, 0x9E1_DAD0]) {
        slot.store(base + rva, Ordering::Relaxed);
    }
    let hooks: [(&str, usize, &[u8], &[usize], usize, usize); 3] = [
        ("xmem_stream_free_single_chunk_q", 0x4F8_EB60, &[0x48, 0x81, 0xEC, 0x98, 0x00, 0x00, 0x00], &[], freeing as *const () as usize, FREE),
        ("xmem_resource_map_release_q", 0x4F8_EA40, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53], &[], freeing_map as *const () as usize, FREE_MAP),
        ("xmem_pager_writeback_ranges_if_unaliased_q", 0x50F_75C0, &[0x48, 0x8B, 0x05, 0xF9, 0x64, 0xD2, 0x04], &[3], placing as *const () as usize, PLACE),
    ];
    let fill_entry: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
    let fills: [(&str, usize, &[u8], &[usize], usize, usize); 3] = [
        ("gbuf_vertex_copy_fill_q", 0x9B_1CC0, fill_entry, &[], filled_0 as *const () as usize, FILL),
        ("gbuf_vertex_copy_fill_from_editor_q", 0xF8_33E0, fill_entry, &[], filled_1 as *const () as usize, FILL + 1),
        ("gbuf_vertex_copy_fill_b_q", 0x336_1680, fill_entry, &[], filled_2 as *const () as usize, FILL + 2),
    ];
    let mut placed = 0;
    for (name, rva, entry, rip, hook, row) in hooks.into_iter().chain(fills) {
        // SAFETY: by this function's contract; each hook has its function's signature.
        match unsafe { crate::detour::detour(base + rva, entry, rip, hook, &ORIGINALS[row]) } {
            Ok(()) => placed += 1,
            Err(e) => {
                tracing::warn!(function = name, "{ENV}: not placed: {e}");
                return placed;
            }
        }
    }
    let (a, size, b) = windows();
    tracing::info!(window_a = format_args!("{a:#x}"), size = format_args!("{size:#x}"), window_b = format_args!("{b:#x}"), "{ENV}: the pager's windows at placing (may be set later)");
    std::thread::Builder::new().name("streamed chunks".into()).spawn(report).ok();
    placed
}

fn report() {
    let mut last = [0u64; 5];
    let mut said_windows = false;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(10));
        if !said_windows {
            let (a, size, b) = windows();
            if size != 0 {
                said_windows = true;
                tracing::info!(window_a = format_args!("{a:#x}"), size = format_args!("{size:#x}"), window_b = format_args!("{b:#x}"), "{ENV}: the pager's windows");
            }
        }
        let now: Vec<u64> = TOLD.iter().map(|a| a.load(Ordering::Relaxed)).collect();
        let d: Vec<f64> = (0..5).map(|i| (now[i] - last[i]) as f64 / 10.0).collect();
        last.copy_from_slice(&now);
        let f = [FILLS[0].swap(0, Ordering::Relaxed) as f64 / 10.0, FILLS[1].swap(0, Ordering::Relaxed) as f64 / 10.0];
        tracing::info!("vertex copy fills per second ({ENV}): {:.0}, {:.2} MB", f[0], f[1] / 1e6);
        tracing::info!(
            "streamed chunks per second ({ENV}): {:.0} placements, {:.0} chunks, {:.2} MB; released {:.0} alone, {:.0} in maps",
            d[0], d[1], d[2] / 1e6, d[3], d[4]
        );
    }
}
