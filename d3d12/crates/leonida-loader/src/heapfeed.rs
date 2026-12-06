//! Stage A of the heap feed: the title's statements that it wrote a range of
//! its graphics heap, heard and turned into byte ranges, with nothing fed
//! from them yet (`LEONIDA_HEAP_FEED`; off by default; build 1.0.2.1 only).
//!
//! - `tell`: the ranges are counted by kind (calls and bytes a second), and
//!   at each frame-heap flip the title's own layout (heap bases, the card's
//!   own buffers, the transient pool, the gpupool region) is read from its
//!   globals and logged now and then, to show the table's offsets hold here.
//! - `check`: as `tell`, and a model of the heap in our memory is kept from
//!   the announcements alone (a snapshot at the first flip, then each
//!   announced range copied in). Every `LEONIDA_HEAP_FEED_EVERY` flips (30)
//!   title memory is compared with the model outside the transient pool: a
//!   difference is a CPU write no announcement carried (or, with our
//!   copy-back on, a card write we put back: run it with
//!   `LEONIDA_HEAP_NO_BACK=1`). The model is then set to title memory, so
//!   each line counts what is new since the last.
//!
//! LOCAL (6 Dec 2026): the hooks and the table are ported from
//! gamingwithhomie/larp (CNF build, GPL-3.0-or-later) at 8d685b6c5:
//! `apps/larp/src/heap_events.rs` (the detours, nearly as they are: the
//! reflex call and the view-finish list filter `without_unheld` are left out)
//! and `crates/larp-game/src/hooks.rs` `HeapEvents` (offsets for the Series X
//! 1.0.2.1 executable); the check is after larp's `heapfeed::check`, cut to
//! a model without a card buffer. Every detour compares the entry bytes
//! before it writes, so another build is left alone.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};

pub(crate) const ENV: &str = "LEONIDA_HEAP_FEED";

/// 1 `tell`, 2 `check`, 3 `on` (fed: each range goes to the sink, `leonida_gpu::heap_fed_written`), 0 off.
/// On by default since 6 Dec 2026 (dev); `off` or `0`: off.
fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var(ENV).as_deref().map(str::trim) {
        Ok("tell") => 1,
        Ok("check") => 2,
        Ok("off" | "0") => 0,
        _ => 3,
    })
}

/// Told once every detour of the feed is placed (`on`): the card's copy may then be fed.
static HOOKED: AtomicUsize = AtomicUsize::new(0);

/// What to tell when the feed's detours are all placed (the app's main: `leonida_gpu::heap_feed_hooked`).
pub fn set_hooked(f: fn()) {
    HOOKED.store(f as usize, Ordering::Release);
}

/// The detours are placed: `placed` of `all`.
pub(crate) fn placed(placed: usize, all: usize) {
    let f = HOOKED.load(Ordering::Acquire);
    if mode() == 3 && placed == all && f != 0 {
        // SAFETY: set once by `set_hooked`, a `fn()`.
        unsafe { std::mem::transmute::<usize, fn()>(f)() };
    }
}

/// Whether the feed's hooks were asked for.
pub(crate) fn asked() -> bool {
    mode() != 0
}

// ---------------------------------------------------------------------------
// The table (larp `HeapEvents` for 1.0.2.1).

struct Function {
    name: &'static str,
    rva: usize,
    entry: &'static [u8],
    rip_relative: &'static [usize],
}

mod frame_heaps {
    pub const BASE: usize = 0x77A_E310;
    pub const STATE: usize = 0x77A_E340;
    pub const BUFFERS: usize = 0x77A_E1D0;
    pub const BUFFER_STRIDE: usize = 0x18;
    pub const BUFFER_SLOTS: usize = 3;
    pub const SIZES: usize = 0x77A_E260;
    pub const COUNTS: usize = 0x77A_E280;
    pub const WRITTEN_BACK: [usize; 3] = [1, 2, 3];
    pub const CARDS: [usize; 1] = [4];
    pub const GPUPOOL: usize = 0x77A_E390;
    pub const GPUPOOL_SIZE: usize = 0x77A_E398;
}

mod transient {
    pub const POOL_BASE: usize = 0x75D_F1B8;
    pub const POOL_SIZE: usize = 0x75D_F1D0;
    pub const PAGE_COUNT: usize = 0x75D_F1C8;
    pub const PAGE_SIZE: usize = 0x75D_F1CC;
    pub const BATCH_ENTRIES_AT: usize = 0x58;
    pub const ENTRY_NEXT_AT: usize = 0x70;
    pub const ENTRY_FREED_AT: usize = 0x68;
    pub const PAGE_NEXT_AT: usize = 0x38;
    pub const PAGE_MEMORY_AT: usize = 0x10;
    pub const ENTRY_TAKEN_AT: usize = 0x60;
    pub const PAGE_NEXT_TAKEN_AT: usize = 0x30;
    pub const PAGE_AT: usize = 0x88;
    pub const CURSOR_AT: usize = 0x90;
    pub const LEFT_AT: usize = 0x98;
    pub const TRIM: usize = 0x80;
    pub const CONTEXT_CMDBUF_AT: usize = 0x1_2780;
    pub const SUBMIT_FLAG_AT: usize = 0xC;
    pub const SUBMIT_FLAG: u8 = 1;
}

mod materials {
    pub const HANDLES_AT: usize = 0x30;
    pub const HANDLE: usize = 16;
    pub const STAMP_AT: usize = 8;
    pub const BLOCK_COUNT_AT: usize = 0;
    pub const BLOCK_SIZES_AT: usize = 24;
    pub const PARAMS_AT: usize = 80;
    pub const PARAM_STRIDE: usize = 16;
    pub const PARAM_BLOCK_AT: usize = 8;
    pub const PARAM_KIND_AT: usize = 12;
    pub const PARAM_CONSTANT: u8 = 3;
    pub const TABLE_SLOTS_AT: usize = 3325;
    pub const TABLE_SLOT: usize = 4;
    pub const BIND_ROOT_AT: usize = 0;
    pub const BIND_VIEW_AT: usize = 1;
    pub const BIND_TEXTURES_AT: usize = 2;
    pub const NO_ROOT_CONSTANT: u8 = 0xFF;
}

mod record_pool {
    pub const REBUILD_AT: usize = 16;
    pub const INDEX_MASK: u64 = 0x3F_FFFF;
    pub const POOL: usize = 0x8F2_37C8;
    pub const RECORDS_AT: usize = 16;
    pub const STRIDE_AT: usize = 32;
    pub const RECORD: usize = 48;
}

mod view_items {
    pub const VIEW_AT: usize = 0x184;
    pub const LISTS: usize = 0x856_3F08;
    pub const LIST_STRIDE: usize = 16;
    pub const COUNT_AT: usize = 4;
    pub const ENTRIES_AT: usize = 8;
    pub const ENTRY: usize = 24;
    pub const ENTRY_ENTITY_AT: usize = 8;
    pub const SKIP_AT: usize = 0x33C;
    pub const SKIP_BIT: u8 = 4;
    pub const ITEM_COUNT_AT: usize = 0x2B0;
    pub const ITEMS_AT: usize = 0x160;
    pub const ITEMS_MOST: usize = 23;
    pub const ITEM_KEY_AT: usize = 0xA0;
    pub const VIEW_SHIFT: u32 = 25;
    pub const SUB_SHIFT: u32 = 23;
    pub const SUB_MASK: u32 = 3;
    pub const LOD_LISTS_AT: usize = 0x28;
    pub const LODS: usize = 4;
    pub const LIST_ENTRY: usize = 4;
    pub const RECORD_COUNT_AT: usize = 32;
}

const DRAW_RECORD_AT: usize = 0x60;
const DRAW_RECORD: usize = 92;

/// The graphics heap's size (one title buffer from the transient pool's
/// base; our `shadow` sees one copy of this size).
const HEAP_LEN: usize = 0xae0_0000;

// Rows of ORIGINALS.
const WRITEBACK: usize = 0;
const FLIP: usize = 1;
const ENQUEUE_LISTS: usize = 2;
const ENQUEUE_BATCH: usize = 3;
const KICK: usize = 4;
const KICK_ASYNC: usize = 5;
const END_PHASE_SUBMIT: usize = 6;
const MATERIAL_CREATE: usize = 7;
const MATERIAL_SET_PARAM: usize = 8;
const MATERIAL_SET_TEXTURE: usize = 9;
const MATERIAL_REBUILD_TEXTURES: usize = 10;
const MATERIAL_BIND: usize = 11;
const RECORD_REBUILD: usize = 12;
const DRAWPACKET_BUILD: usize = 13;
const DISCARD_BATCH: usize = 14;
const VIEW_FINISH: usize = 15;
const MATERIAL_COPY_PARAM: usize = 16;

static ORIGINALS: [AtomicUsize; 17] = [const { AtomicUsize::new(0) }; 17];

/// The image's base, once the detours are in.
static IMAGE: AtomicUsize = AtomicUsize::new(0);

fn image() -> Option<usize> {
    let i = IMAGE.load(Ordering::Acquire);
    (i != 0).then_some(i)
}

/// # Safety
/// Slot `row` of [`ORIGINALS`] holds the function as it was, of type `F`.
unsafe fn original<F: Copy>(row: usize) -> F {
    let at = ORIGINALS[row].load(Ordering::Acquire);
    // SAFETY: by the contract.
    unsafe { std::mem::transmute_copy(&at) }
}

/// # Safety
/// `address` is readable for a `T`.
unsafe fn load<T: Copy>(address: usize) -> T {
    // SAFETY: by the contract.
    unsafe { (address as *const T).read_unaligned() }
}

/// # Safety
/// `address` is a global of the title's image, aligned for a `T`.
unsafe fn global<T: Copy>(address: usize) -> T {
    // SAFETY: by the contract.
    unsafe { (address as *const T).read_volatile() }
}

// ---------------------------------------------------------------------------
// What the hooks tell: counts, and with `check` the model.

#[derive(Clone, Copy)]
enum Event {
    WriteBack,
    Flip,
    TransientRelease,
    TransientKick,
    TransientRetired,
    Material,
    RecordPool,
    InstanceLists,
    /// Our own layer wrote it (gamingwithhomie/larp `layer_wrote`): bottom-of-pipe values, the title's buffer copies
    /// done at submission, and the like.
    Layer,
}

const EVENT_NAMES: [&str; 9] = [
    "write-back",
    "flip",
    "transient release",
    "transient kick",
    "transient retired",
    "material",
    "record pool",
    "instance lists",
    "our layer",
];

/// Per event: calls and bytes (all of each call, before cutting).
static COUNTS: [AtomicU64; 2 * EVENT_NAMES.len()] = [const { AtomicU64::new(0) }; 2 * EVENT_NAMES.len()];
/// Bytes refused (the card's own ranges), bytes outside the heap, calls
/// dropped (before the model), ns the model's lock was held by announcements.
static REFUSED: AtomicU64 = AtomicU64::new(0);
static OUTSIDE_HEAP: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static HELD_NS: AtomicU64 = AtomicU64::new(0);

/// What the detours saw that the title's code says does not happen (larp's
/// `SEEN`).
static SEEN: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const WALK_STOPPED: usize = 0;
const OUTSIDE: usize = 1;
const STALE_MARK: usize = 2;
const KICK_BELOW_TRIM: usize = 3;
const END_PHASE_BELOW_TRIM: usize = 4;
const ASYNC_KICK_ALLOCATED: usize = 5;
const BIND_WHILE_SETTING: usize = 6;
const BIND_WAITED: usize = 7;

fn seen(what: usize, n: u64) {
    SEEN[what].fetch_add(n, Ordering::Relaxed);
}

const WALK_GUARD: usize = 1 << 16;

/// The model of the heap (`check`).
struct Model {
    start: usize,
    end: usize,
    bytes: Vec<u8>,
    /// Per MiB of the heap: whether it could be read at the snapshot (if all
    /// could, announced ranges are copied directly).
    all_read: bool,
    cards_own: Vec<(usize, usize)>,
    transient: (usize, usize),
    regions: Vec<(String, usize, usize)>,
}

static MODEL: Mutex<Option<Model>> = Mutex::new(None);

fn model() -> std::sync::MutexGuard<'static, Option<Model>> {
    MODEL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads title memory through the kernel (a missing page is an error, not
/// a fault).
fn read_title(src: usize, dst: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut done = 0usize;
    // SAFETY: `dst` is ours, of its length; the kernel checks the source.
    let ok =
        unsafe { ReadProcessMemory(GetCurrentProcess(), src as *const _, dst.as_mut_ptr().cast(), dst.len(), &mut done) != 0 };
    ok && done == dst.len()
}

/// `[from, to)` without the ranges in `skip` (sorted and apart).
fn outside(from: usize, to: usize, skip: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = from;
    for &(a, b) in skip.iter().filter(|&&(a, b)| a < to && b > from) {
        if a > at {
            out.push((at, a));
        }
        at = at.max(b);
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// These bytes of title memory are final now (`event`). Counted; with
/// `check`, copied into the model, cut to the heap and without the card's
/// own ranges.
fn written(address: usize, len: usize, event: Event) {
    if len == 0 {
        return;
    }
    COUNTS[2 * event as usize].fetch_add(1, Ordering::Relaxed);
    COUNTS[2 * event as usize + 1].fetch_add(len as u64, Ordering::Relaxed);
    if mode() == 3 {
        let sink = SINK.load(Ordering::Acquire);
        if sink == 0 {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // SAFETY: set once by `set_sink`, a `fn(usize, usize)`.
        let sink: fn(usize, usize) = unsafe { std::mem::transmute::<usize, fn(usize, usize)>(sink) };
        // (Timed one call in 64: two clock reads a call were a cost of their own at 119,000 calls a second.)
        let timed = COUNTS[2 * event as usize].load(Ordering::Relaxed) % 64 == 0;
        let held = timed.then(std::time::Instant::now);
        let end = address.saturating_add(len);
        let (own, n) = cards_own();
        let mut kept = 0;
        let mut at = address;
        for &(a, b) in own[..n].iter().filter(|&&(a, b)| a < end && b > address) {
            if a > at {
                sink(at, a - at);
                kept += a - at;
            }
            at = at.max(b);
        }
        if at < end {
            sink(at, end - at);
            kept += end - at;
        }
        REFUSED.fetch_add((len - kept) as u64, Ordering::Relaxed);
        if let Some(held) = held {
            HELD_NS.fetch_add(held.elapsed().as_nanos() as u64 * 64, Ordering::Relaxed);
        }
        return;
    }
    if mode() != 2 {
        return;
    }
    let held = std::time::Instant::now();
    let mut guard = model();
    let Some(m) = guard.as_mut() else {
        DROPPED.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let end = address.saturating_add(len);
    let (from, to) = (address.max(m.start), end.min(m.end));
    if from >= to {
        OUTSIDE_HEAP.fetch_add(len as u64, Ordering::Relaxed);
        drop(guard);
        return;
    }
    OUTSIDE_HEAP.fetch_add((len - (to - from)) as u64, Ordering::Relaxed);
    let mut kept = 0;
    for (a, b) in outside(from, to, &m.cards_own) {
        let dst = &mut m.bytes[a - m.start..b - m.start];
        if m.all_read {
            // SAFETY: inside the heap, which could all be read at the
            // snapshot and stays mapped for the run.
            unsafe { std::ptr::copy_nonoverlapping(a as *const u8, dst.as_mut_ptr(), b - a) };
        } else if !read_title(a, dst) {
            dst.fill(0);
        }
        kept += b - a;
    }
    REFUSED.fetch_add((to - from - kept) as u64, Ordering::Relaxed);
    drop(guard);
    HELD_NS.fetch_add(held.elapsed().as_nanos() as u64, Ordering::Relaxed);
}

/// The heap's start as the last flip read it (0 before the first).
static HEAP_START: AtomicUsize = AtomicUsize::new(0);

/// Our own layer wrote title memory `[address, address + len)` (`check` and `on`; after gamingwithhomie/larp
/// `heapfeed.rs` `layer_wrote`, GPL-3.0-or-later): what of it lies in the heap is announced as any statement, so
/// the card's copy (and the check's model) has it too. Cheap when outside the heap.
pub fn layer_wrote(address: usize, len: usize) {
    let start = HEAP_START.load(Ordering::Acquire);
    if start == 0 || mode() < 2 {
        return;
    }
    let (from, to) = (address.max(start), address.saturating_add(len).min(start + HEAP_LEN));
    if from < to {
        written(from, to - from, Event::Layer);
    }
}

/// Where fed ranges go (`on`): a `fn(usize, usize)`, 0 until set.
static SINK: AtomicUsize = AtomicUsize::new(0);

/// The card's own ranges as the last flip read them (`on`): sorted, apart, at most [`OWN_MOST`], read with no
/// lock (a sequence lock: odd while a flip writes them).
const OWN_MOST: usize = 8;
static OWN_SEQ: AtomicU64 = AtomicU64::new(0);
static OWN_N: AtomicUsize = AtomicUsize::new(0);
static OWN: [[AtomicUsize; 2]; OWN_MOST] = [const { [const { AtomicUsize::new(0) }; 2] }; OWN_MOST];

fn cards_own() -> ([(usize, usize); OWN_MOST], usize) {
    loop {
        let seq = OWN_SEQ.load(Ordering::Acquire);
        if seq & 1 == 1 {
            std::hint::spin_loop();
            continue;
        }
        let n = OWN_N.load(Ordering::Acquire).min(OWN_MOST);
        let mut out = [(0, 0); OWN_MOST];
        for (o, r) in out.iter_mut().zip(&OWN).take(n) {
            *o = (r[0].load(Ordering::Acquire), r[1].load(Ordering::Acquire));
        }
        std::sync::atomic::fence(Ordering::Acquire);
        if OWN_SEQ.load(Ordering::Relaxed) == seq {
            return (out, n);
        }
    }
}

/// Only the flip's thread writes them.
fn set_cards_own(mut ranges: Vec<(usize, usize)>) {
    ranges.sort_unstable();
    if ranges.len() > OWN_MOST {
        // (Never seen: the card's own heap is one range. Joined into the last so none is overwritten.)
        let last = ranges[OWN_MOST - 1..].iter().fold((usize::MAX, 0), |m, r| (m.0.min(r.0), m.1.max(r.1)));
        ranges.truncate(OWN_MOST - 1);
        ranges.push(last);
    }
    OWN_SEQ.fetch_add(1, Ordering::AcqRel);
    for (r, &(a, b)) in OWN.iter().zip(&ranges) {
        r[0].store(a, Ordering::Release);
        r[1].store(b, Ordering::Release);
    }
    OWN_N.store(ranges.len(), Ordering::Release);
    OWN_SEQ.fetch_add(1, Ordering::AcqRel);
}

/// Where the fed ranges go (`LEONIDA_HEAP_FEED=on`): set before the title runs.
pub fn set_sink(sink: fn(usize, usize)) {
    SINK.store(sink as usize, Ordering::Release);
}

/// The flips since the start.
static FLIPS: AtomicU64 = AtomicU64::new(0);

/// The check's totals since the last line: checks, bytes differing, 4 KiB
/// pages, of the bytes those in the card's own ranges, bytes unread, ms.
static CHECKED: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
/// The differing bytes by part since the last line.
static BY_PART: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
/// The first differing bytes since the last line.
static FIRST: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn every() -> u64 {
    static EVERY: OnceLock<u64> = OnceLock::new();
    *EVERY.get_or_init(|| {
        std::env::var("LEONIDA_HEAP_FEED_EVERY").ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(30)
    })
}

/// At a flip, after its own announcements: with `check`, the model is made
/// (first flip with the pool known) or compared.
fn flipped(transient: (usize, usize), cards_own: Vec<(usize, usize)>, regions: Vec<(String, usize, usize)>) {
    let flips = FLIPS.fetch_add(1, Ordering::Relaxed) + 1;
    if transient.0 != 0 {
        HEAP_START.store(transient.0, Ordering::Release);
    }
    if mode() == 3 {
        set_cards_own(cards_own);
        return;
    }
    if mode() != 2 || transient.0 == 0 || transient.0 >= transient.1 {
        return;
    }
    let mut guard = model();
    match guard.as_mut() {
        None => {
            let (start, end) = (transient.0, transient.0 + HEAP_LEN);
            let mut bytes = vec![0u8; HEAP_LEN];
            let mut all_read = true;
            for (i, chunk) in bytes.chunks_mut(1 << 20).enumerate() {
                if !read_title(start + (i << 20), chunk) {
                    all_read = false;
                }
            }
            tracing::info!(
                "{ENV}=check: model of the heap {start:#x}+{HEAP_LEN:#x} made at flip {flips} (all of it readable: {all_read}); \
                 compared with title memory every {} flips",
                every()
            );
            *guard = Some(Model { start, end, bytes, all_read, cards_own, transient, regions });
        }
        Some(m) => {
            m.cards_own = cards_own;
            m.transient = transient;
            m.regions = regions;
            if flips % every() == 0 {
                check(m);
            }
        }
    }
}

/// Title memory against the model outside the transient pool; the model
/// then takes title memory's bytes.
fn check(m: &mut Model) {
    const CHUNK: usize = 1 << 20;
    let began = std::time::Instant::now();
    let mut now = vec![0u8; CHUNK];
    let (mut bytes, mut pages, mut in_own, mut unread) = (0u64, 0u64, 0u64, 0u64);
    let mut last_page = usize::MAX;
    let mut by_part: BTreeMap<String, u64> = BTreeMap::new();
    let mut first: Vec<String> = Vec::new();
    // For the catcher: differing addresses in the record pool's records.
    let mut caught: Vec<usize> = Vec::new();
    let own = |cards: &[(usize, usize)], at: usize| {
        let i = cards.partition_point(|&(_, b)| b <= at);
        cards.get(i).is_some_and(|&(a, _)| a <= at)
    };
    for (a, b) in outside(m.start, m.end, &[m.transient]) {
        let mut at = a;
        while at < b {
            let n = (b - at).min(CHUNK);
            let now = &mut now[..n];
            if !read_title(at, now) {
                unread += n as u64;
                at += n;
                continue;
            }
            let was = &mut m.bytes[at - m.start..at - m.start + n];
            if now != was {
                for (i, (is, went)) in now.iter().zip(was.iter_mut()).enumerate() {
                    if is == went {
                        continue;
                    }
                    let address = at + i;
                    bytes += 1;
                    if address >> 12 != last_page {
                        last_page = address >> 12;
                        pages += 1;
                    }
                    in_own += u64::from(own(&m.cards_own, address));
                    let part = m
                        .regions
                        .iter()
                        .find(|(_, f, t)| (*f..*t).contains(&address))
                        .map_or("elsewhere in the heap", |(name, _, _)| name.as_str());
                    *by_part.entry(part.to_string()).or_default() += 1;
                    let records = RECORDS.load(Ordering::Relaxed);
                    if records != 0 && address >= records && caught.len() < 16 {
                        caught.push(address);
                    }
                    if first.len() < 16 {
                        let (r, st) = (RECORDS.load(Ordering::Relaxed), RECORD_STRIDE.load(Ordering::Relaxed));
                        let place = if r != 0 && st != 0 && address >= r {
                            format!(" (record {} +{})", (address - r) / st, (address - r) % st)
                        } else {
                            String::new()
                        };
                        first.push(format!("{address:#x} {went:02x}>{is:02x}{place}"));
                    }
                    *went = *is;
                }
            }
            at += n;
        }
    }
    if crate::heapcatch::asked() && !caught.is_empty() && !crate::heapcatch::hit() {
        crate::heapcatch::pick(&caught);
    }
    let ms = began.elapsed().as_millis() as u64;
    for (c, v) in CHECKED.iter().zip([1, bytes, pages, in_own, unread, ms]) {
        c.fetch_add(v, Ordering::Relaxed);
    }
    let mut total = BY_PART.lock().unwrap_or_else(PoisonError::into_inner);
    for (k, v) in by_part {
        *total.entry(k).or_default() += v;
    }
    let mut f = FIRST.lock().unwrap_or_else(PoisonError::into_inner);
    for line in first {
        if f.len() < 16 {
            f.push(line);
        }
    }
}

/// The record pool's records and stride, as the last flip read them.
static RECORDS: AtomicUsize = AtomicUsize::new(0);
static RECORD_STRIDE: AtomicUsize = AtomicUsize::new(0);

/// The layout as the last flip read it, for `tell`'s line.
static LAYOUT: Mutex<String> = Mutex::new(String::new());

/// Every 10 s: the announcements by kind, the check's totals, what the
/// detours saw, and (now and then) the layout.
fn report() {
    let mut last = [0u64; 2 * EVENT_NAMES.len()];
    let mut lines = 0u64;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(10));
        lines += 1;
        let mut by_kind = String::new();
        let (mut calls, mut bytes) = (0u64, 0u64);
        for (i, name) in EVENT_NAMES.iter().enumerate() {
            let (c, b) = (COUNTS[2 * i].load(Ordering::Relaxed), COUNTS[2 * i + 1].load(Ordering::Relaxed));
            let (dc, db) = (c - last[2 * i], b - last[2 * i + 1]);
            last[2 * i] = c;
            last[2 * i + 1] = b;
            calls += dc;
            bytes += db;
            by_kind.push_str(&format!("{name} {:.0}/s {:.2} MB/s, ", dc as f64 / 10.0, db as f64 / 10e6));
        }
        let flips = FLIPS.load(Ordering::Relaxed);
        tracing::info!(
            "{ENV}: announced {:.0}/s, {:.1} MB/s ({by_kind}); cut: refused (card's own) {:.1} MB, outside the heap {:.1} MB, \
             dropped {} calls; model lock held {:.1} ms/s; flips {flips}",
            calls as f64 / 10.0,
            bytes as f64 / 10e6,
            REFUSED.swap(0, Ordering::Relaxed) as f64 / 1e6,
            OUTSIDE_HEAP.swap(0, Ordering::Relaxed) as f64 / 1e6,
            DROPPED.swap(0, Ordering::Relaxed),
            HELD_NS.swap(0, Ordering::Relaxed) as f64 / 1e7,
        );
        if mode() == 2 {
            let c: Vec<u64> = CHECKED.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect();
            let parts: Vec<String> = std::mem::take(&mut *BY_PART.lock().unwrap_or_else(PoisonError::into_inner))
                .into_iter()
                .map(|(k, v)| format!("{k} {v}"))
                .collect();
            let first = std::mem::take(&mut *FIRST.lock().unwrap_or_else(PoisonError::into_inner));
            tracing::info!(
                "{ENV} check: {} checks ({} ms in all): {} bytes differ, in {} pages of 4 KiB, {} in the card's own ranges, \
                 {} unread; by part: {}; first (address, model>title): {}",
                c[0],
                c[5],
                c[1],
                c[2],
                c[3],
                c[4],
                parts.join(", "),
                first.join(", ")
            );
        }
        if lines % 6 == 1 {
            let n = |i: usize| SEEN[i].load(Ordering::Relaxed);
            tracing::info!(
                "{ENV} layout at the last flip: {}; seen: walks stopped {}, outside the pool {}, stale marks {}, \
                 below trim at kicks {} and ends of phase {}, async kick bytes {}, binds while setting {}, binds waited {}",
                LAYOUT.lock().unwrap_or_else(PoisonError::into_inner),
                n(WALK_STOPPED),
                n(OUTSIDE),
                n(STALE_MARK),
                n(KICK_BELOW_TRIM),
                n(END_PHASE_BELOW_TRIM),
                n(ASYNC_KICK_ALLOCATED),
                n(BIND_WHILE_SETTING),
                n(BIND_WAITED),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The detours (larp `heap_events.rs`).

struct Pool {
    base: usize,
    page: usize,
    marks: Box<[AtomicUsize]>,
}

impl Pool {
    fn mark(&self, memory: usize) -> Option<&AtomicUsize> {
        let offset = memory.wrapping_sub(self.base);
        if offset % self.page != 0 {
            return None;
        }
        self.marks.get(offset / self.page)
    }
}

struct Marks {
    heaps: Mutex<[(usize, usize); 3]>,
    pool: OnceLock<Pool>,
}

static MARKS: Marks = Marks { heaps: Mutex::new([(0, 0); 3]), pool: OnceLock::new() };

impl Marks {
    fn job_wrote(&self, i: usize, base: usize, end: usize) {
        self.heaps.lock().unwrap_or_else(PoisonError::into_inner)[i] = (base, end);
    }

    fn job_end(&self, i: usize, base: usize) -> Option<usize> {
        let (of, end) = std::mem::take(&mut self.heaps.lock().unwrap_or_else(PoisonError::into_inner)[i]);
        (of == base && base != 0).then_some(end)
    }

    fn pool(&self, image: usize) -> Option<&Pool> {
        if let Some(pool) = self.pool.get() {
            return Some(pool);
        }
        // SAFETY: the title's globals, written once by its pool's init.
        let (base, page, count) = unsafe {
            (
                global::<usize>(image + transient::POOL_BASE),
                global::<u32>(image + transient::PAGE_SIZE) as usize,
                global::<u32>(image + transient::PAGE_COUNT) as usize,
            )
        };
        if base == 0 || page == 0 || count == 0 {
            return None;
        }
        let marks = (0..count).map(|_| AtomicUsize::new(0)).collect();
        let _ = self.pool.set(Pool { base, page, marks });
        self.pool.get()
    }
}

extern "system" fn written_back(address: usize, len: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { original(WRITEBACK) };
    if let Some(image) = image() {
        written(address, len, Event::WriteBack);
        for (i, &heap) in frame_heaps::WRITTEN_BACK.iter().enumerate() {
            // SAFETY: the title's global, eight bytes per heap.
            let base: usize = unsafe { global(image + frame_heaps::BASE + 8 * heap) };
            if base != 0 && base == address {
                MARKS.job_wrote(i, base, address + len);
            }
        }
    }
    original(address, len)
}

extern "system" fn flipping() -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn() -> u64 = unsafe { original(FLIP) };
    if let Some(image) = image() {
        // SAFETY: the table's globals; the flip runs on the update thread
        // with the render thread idle.
        unsafe { flip_ranges(image) };
    }
    original()
}

/// # Safety
/// The image's frame heaps and pool are laid out as the table says.
unsafe fn flip_ranges(image: usize) {
    let mut layout = String::new();
    for (i, &heap) in frame_heaps::WRITTEN_BACK.iter().enumerate() {
        // SAFETY: by the contract.
        let (base, state) = unsafe {
            (global::<usize>(image + frame_heaps::BASE + 8 * heap), global::<u64>(image + frame_heaps::STATE + 8 * heap))
        };
        let start = MARKS.job_end(i, base).unwrap_or(base);
        let end = base + (state as u32) as usize;
        if base != 0 && end > start {
            written(start, end - start, Event::Flip);
        }
        layout.push_str(&format!("heap {heap} base {base:#x} bottom {:#x}, ", state as u32));
    }
    let mut cards = Vec::new();
    let mut regions = Vec::new();
    for heap in 1..6 {
        // SAFETY: by the contract.
        unsafe {
            let count = (global::<u32>(image + frame_heaps::COUNTS + 4 * heap) as usize).min(frame_heaps::BUFFER_SLOTS);
            let size = global::<u32>(image + frame_heaps::SIZES + 4 * heap) as usize;
            for slot in 0..count {
                let buffer: usize = global(image + frame_heaps::BUFFERS + frame_heaps::BUFFER_STRIDE * heap + 8 * slot);
                if buffer != 0 && size != 0 {
                    if frame_heaps::CARDS.contains(&heap) {
                        cards.push((buffer, buffer + size));
                    }
                    regions.push((format!("frame heap {heap} buffer {slot}"), buffer, buffer + size));
                    layout.push_str(&format!("heap {heap}/{slot} {buffer:#x}+{size:#x}, "));
                }
            }
        }
    }
    cards.sort_unstable();
    // SAFETY: by the contract.
    let (gp, gp_len) =
        unsafe { (global::<usize>(image + frame_heaps::GPUPOOL), global::<u64>(image + frame_heaps::GPUPOOL_SIZE) as usize) };
    if gp != 0 && gp_len != 0 {
        regions.push(("the gpupool region".into(), gp, gp + gp_len));
    }
    // SAFETY: by the contract.
    let (pool, pool_len) =
        unsafe { (global::<usize>(image + transient::POOL_BASE), global::<u64>(image + transient::POOL_SIZE) as usize) };
    layout.push_str(&format!("gpupool {gp:#x}+{gp_len:#x}, transient pool {pool:#x}+{pool_len:#x}"));
    if pool != 0 {
        let end = pool + HEAP_LEN;
        let inside = regions.iter().all(|(_, a, b)| *a >= pool && *b <= end);
        layout.push_str(&format!("; all parts inside {pool:#x}+{HEAP_LEN:#x}: {inside}"));
    }
    // The record pool's records (to place differences the check finds).
    // SAFETY: by the contract, the pool's descriptor read only when not 0.
    unsafe {
        let q: usize = global(image + record_pool::POOL);
        if q != 0 {
            let records: usize = load(q + record_pool::RECORDS_AT);
            let stride = load::<u32>(q + record_pool::STRIDE_AT) as usize;
            RECORDS.store(records, Ordering::Relaxed);
            RECORD_STRIDE.store(stride, Ordering::Relaxed);
            layout.push_str(&format!("; record pool records {records:#x} stride {stride}"));
        }
    }
    *LAYOUT.lock().unwrap_or_else(PoisonError::into_inner) = layout;
    flipped((pool, pool + pool_len), cards, regions);
}

/// # Safety
/// `batch` is a submit batch the title passed, alive for the call.
unsafe fn walk_freed(image: usize, batch: usize, each: impl FnMut(Option<&Pool>, usize, usize)) {
    // SAFETY: by the contract.
    unsafe { walk_pages(image, batch, transient::ENTRY_FREED_AT, transient::PAGE_NEXT_AT, each) };
}

/// # Safety
/// As [`walk_freed`]; the offsets are those of one of an entry's chains.
unsafe fn walk_pages(image: usize, batch: usize, head_at: usize, next_at: usize, mut each: impl FnMut(Option<&Pool>, usize, usize)) {
    let pool = MARKS.pool(image);
    // SAFETY: the title's global.
    let page = pool.map_or_else(|| unsafe { global::<u32>(image + transient::PAGE_SIZE) } as usize, |p| p.page);
    if batch == 0 || page == 0 {
        return;
    }
    let most = pool.map_or(WALK_GUARD, |p| p.marks.len());
    let (mut entries, mut pages) = (0, 0);
    // SAFETY: by the contract: the batch's entries and chains, each ending
    // at 0, every link read only when not 0.
    unsafe {
        let mut entry: usize = load(batch + transient::BATCH_ENTRIES_AT);
        while entry != 0 {
            entries += 1;
            if entries > WALK_GUARD {
                seen(WALK_STOPPED, 1);
                return;
            }
            let mut record: usize = load(entry + head_at);
            while record != 0 {
                pages += 1;
                if pages > most {
                    seen(WALK_STOPPED, 1);
                    return;
                }
                each(pool, load(record + transient::PAGE_MEMORY_AT), page);
                record = load(record + next_at);
            }
            entry = load(entry + transient::ENTRY_NEXT_AT);
        }
    }
}

/// # Safety
/// As [`walk_freed`].
unsafe fn release_freed(image: usize, batch: usize) {
    // SAFETY: by the contract.
    unsafe { walk_freed(image, batch, release_page) };
}

#[derive(Clone, Copy, Default)]
struct Held {
    kept: usize,
    left: Option<(usize, usize)>,
}

static LAST_KEPT: Mutex<BTreeMap<usize, (usize, usize)>> = Mutex::new(BTreeMap::new());

/// # Safety
/// As [`walk_freed`].
unsafe fn enqueue_pages(image: usize, batch: usize, held: Held) {
    let mut freed = Vec::new();
    // SAFETY: by the contract.
    unsafe {
        walk_freed(image, batch, |pool, memory, page| {
            freed.push(memory);
            release_page(pool, memory, page);
        });
        walk_pages(image, batch, transient::ENTRY_TAKEN_AT, transient::PAGE_NEXT_TAKEN_AT, |_, memory, page| {
            if memory != 0 && memory != held.kept && !freed.contains(&memory) {
                written(memory, page, Event::TransientRetired);
            }
        });
    }
    if let Some((memory, cursor)) = held.left
        && cursor > memory
        && let Some(mark) = MARKS.pool(image).and_then(|p| p.mark(memory))
        && mark.load(Ordering::Acquire) == cursor
    {
        written(memory, cursor - memory, Event::TransientRetired);
    }
}

fn release_page(pool: Option<&Pool>, memory: usize, page: usize) {
    if memory == 0 {
        seen(OUTSIDE, 1);
        return;
    }
    let end = memory + page;
    let mark = match pool.and_then(|p| p.mark(memory)) {
        Some(mark) => mark.swap(0, Ordering::AcqRel),
        None => {
            seen(OUTSIDE, 1);
            0
        }
    };
    let top = match mark {
        0 => end,
        m if (memory..=end).contains(&m) => m,
        _ => {
            seen(STALE_MARK, 1);
            end
        }
    };
    if top > memory {
        written(memory, top - memory, Event::TransientRelease);
    }
}

#[derive(Clone, Copy)]
struct PageState {
    record: usize,
    memory: usize,
    cursor: usize,
    left: usize,
}

/// # Safety
/// `cmdbuf` is a context's page state.
unsafe fn page_state(cmdbuf: usize) -> PageState {
    // SAFETY: by the contract.
    unsafe {
        let record: usize = load(cmdbuf + transient::PAGE_AT);
        PageState {
            record,
            memory: if record == 0 { 0 } else { load(record + transient::PAGE_MEMORY_AT) },
            cursor: load(cmdbuf + transient::CURSOR_AT),
            left: load::<u32>(cmdbuf + transient::LEFT_AT) as usize,
        }
    }
}

fn trimmed(state: PageState) -> usize {
    state.cursor - (state.cursor % transient::TRIM).min(state.left)
}

/// # Safety
/// As [`page_state`].
unsafe fn kept(image: usize, cmdbuf: usize) -> Option<PageState> {
    // SAFETY: by the contract.
    let state = unsafe { page_state(cmdbuf) };
    if state.record == 0 {
        return None;
    }
    let pool = MARKS.pool(image)?;
    let end = state.memory + pool.page;
    if state.memory == 0 || !(state.memory..=end).contains(&state.cursor) {
        seen(OUTSIDE, 1);
        return None;
    }
    let previous = match pool.mark(state.memory) {
        Some(mark) => mark.swap(state.cursor, Ordering::AcqRel),
        None => {
            seen(OUTSIDE, 1);
            0
        }
    };
    let top = match previous {
        0 => end,
        m if (state.cursor..=end).contains(&m) => m,
        _ => {
            seen(STALE_MARK, 1);
            end
        }
    };
    if top > state.cursor {
        written(state.cursor, top - state.cursor, Event::TransientKick);
    }
    Some(state)
}

#[derive(Clone, Copy)]
struct Keeping {
    cmdbuf: usize,
    entry: PageState,
    below_trim: usize,
}

thread_local! {
    static KEEPING: Cell<Option<Keeping>> = const { Cell::new(None) };
}

struct KeepNote(Option<Keeping>);

impl KeepNote {
    fn new(keeping: Keeping) -> Self {
        KeepNote(KEEPING.replace(Some(keeping)))
    }
}

impl Drop for KeepNote {
    fn drop(&mut self) {
        KEEPING.set(self.0);
    }
}

/// # Safety
/// As [`page_state`].
unsafe fn keep_note(cmdbuf: usize, below_trim: usize) -> KeepNote {
    // SAFETY: by the contract.
    KeepNote::new(Keeping { cmdbuf, entry: unsafe { page_state(cmdbuf) }, below_trim })
}

/// # Safety
/// As [`kept`].
unsafe fn kept_at_enqueue(image: usize, keeping: Keeping) -> Held {
    // SAFETY: by the contract.
    let now = unsafe { kept(image, keeping.cmdbuf) };
    let mut last = LAST_KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(now) = now else {
        last.remove(&keeping.cmdbuf);
        return Held::default();
    };
    let before = last.insert(keeping.cmdbuf, (now.memory, now.cursor));
    drop(last);
    if now.record == keeping.entry.record {
        let expected = trimmed(keeping.entry);
        if now.cursor < expected {
            seen(keeping.below_trim, (expected - now.cursor) as u64);
        }
    }
    Held { kept: now.memory, left: before.filter(|b| b.0 != now.memory) }
}

extern "system" fn enqueueing_lists(batch: usize, b: usize, c: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(ENQUEUE_LISTS) };
    if let Some(image) = image() {
        // SAFETY: the context of the keep-enqueue this call is nested in.
        let held = KEEPING.take().map_or_else(Held::default, |keeping| unsafe { kept_at_enqueue(image, keeping) });
        // SAFETY: the batch the title passed.
        unsafe { enqueue_pages(image, batch, held) };
    }
    original(batch, b, c)
}

extern "system" fn enqueueing_batch(queue: usize, batch: usize, c: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(ENQUEUE_BATCH) };
    if let Some(image) = image() {
        // SAFETY: the batch the title passed.
        unsafe { release_freed(image, batch) };
    }
    original(queue, batch, c)
}

extern "system" fn discarding(queue: usize, batch: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { original(DISCARD_BATCH) };
    if let Some(image) = image() {
        // SAFETY: the batch the title passed.
        unsafe {
            walk_freed(image, batch, |pool, memory, _| {
                if let Some(mark) = pool.and_then(|p| p.mark(memory)) {
                    mark.store(0, Ordering::Release);
                }
            })
        };
    }
    original(queue, batch)
}

extern "system" fn kicking(cmdbuf: usize, token: usize, ctx: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(KICK) };
    // SAFETY: the context's page state the title passed.
    let _note = image().map(|_| unsafe { keep_note(cmdbuf, KICK_BELOW_TRIM) });
    original(cmdbuf, token, ctx)
}

extern "system" fn phase_submitting(ctx: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(END_PHASE_SUBMIT) };
    let _note = image().and_then(|_| {
        // SAFETY: the context the title passed: its flag byte and page state.
        unsafe {
            (load::<u8>(ctx + transient::SUBMIT_FLAG_AT) == transient::SUBMIT_FLAG)
                .then(|| keep_note(ctx + transient::CONTEXT_CMDBUF_AT, END_PHASE_BELOW_TRIM))
        }
    });
    original(ctx)
}

extern "system" fn kicking_async(cmdbuf: usize, token: usize, cctx: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(KICK_ASYNC) };
    let Some(image) = image() else {
        return original(cmdbuf, token, cctx);
    };
    // SAFETY: the context's page state the title passed.
    let entry = unsafe { kept(image, cmdbuf) };
    let result = original(cmdbuf, token, cctx);
    if let Some(entry) = entry {
        // SAFETY: as above.
        let now = unsafe { page_state(cmdbuf) };
        let expected = trimmed(entry);
        if now.record == entry.record && now.cursor < expected {
            written(now.cursor, entry.cursor - now.cursor, Event::TransientKick);
            if let Some(mark) = MARKS.pool(image).and_then(|p| p.mark(entry.memory)) {
                mark.store(now.cursor, Ordering::Release);
            }
            seen(ASYNC_KICK_ALLOCATED, (expected - now.cursor) as u64);
        }
    }
    result
}

struct Instances {
    shader: usize,
    handles: usize,
    blocks: usize,
    slots: usize,
}

/// # Safety
/// `material` is 0 or a material the title passed, alive for the call.
unsafe fn instances(material: usize) -> Option<Instances> {
    if material == 0 {
        return None;
    }
    // SAFETY: by the contract, each pointer read only when not 0.
    unsafe {
        let p: usize = load(material);
        if p == 0 {
            return None;
        }
        let shader: usize = load(p);
        if shader == 0 {
            return None;
        }
        Some(Instances {
            shader,
            handles: load(material + materials::HANDLES_AT),
            blocks: usize::from(load::<u8>(shader + materials::BLOCK_COUNT_AT)),
            slots: usize::from(load::<u8>(p + materials::TABLE_SLOTS_AT)),
        })
    }
}

fn handle(of: &Instances, i: usize) -> usize {
    of.handles + materials::HANDLE * i
}

/// # Safety
/// `of` was read by [`instances`] with handles; handle `i` exists.
unsafe fn stamp(of: &Instances, i: usize) -> u64 {
    // SAFETY: by the contract.
    unsafe { load(handle(of, i) + materials::STAMP_AT) }
}

/// # Safety
/// `of` was read by [`instances`] with handles.
unsafe fn block_written(of: &Instances, k: usize) {
    if k >= of.blocks {
        return;
    }
    // SAFETY: by the contract.
    unsafe {
        let sizes: usize = load(of.shader + materials::BLOCK_SIZES_AT);
        if sizes == 0 {
            return;
        }
        let size = usize::from(load::<u16>(sizes + 2 * k));
        let ptr: usize = load(handle(of, k));
        if ptr != 0 && size != 0 {
            written(ptr, size, Event::Material);
        }
    }
}

/// # Safety
/// `of` was read by [`instances`] with handles.
unsafe fn table_written(of: &Instances) {
    if of.slots == 0 {
        return;
    }
    // SAFETY: by the contract: with slots the table's handle is H[n].
    let ptr: usize = unsafe { load(handle(of, of.blocks)) };
    if ptr != 0 {
        written(ptr, materials::TABLE_SLOT * of.slots, Event::Material);
    }
}

struct Setters {
    materials: Mutex<Vec<usize>>,
    done: Condvar,
}

static SETTERS: Setters = Setters { materials: Mutex::new(Vec::new()), done: Condvar::new() };
static SETTING: AtomicUsize = AtomicUsize::new(0);

struct Setting(usize);

impl Setting {
    fn new(material: usize) -> Self {
        let mut materials = SETTERS.materials.lock().unwrap_or_else(PoisonError::into_inner);
        materials.push(material);
        SETTING.fetch_add(1, Ordering::SeqCst);
        Setting(material)
    }
}

impl Drop for Setting {
    fn drop(&mut self) {
        let mut materials = SETTERS.materials.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(i) = materials.iter().position(|&m| m == self.0) {
            materials.swap_remove(i);
        }
        SETTING.fetch_sub(1, Ordering::SeqCst);
        drop(materials);
        SETTERS.done.notify_all();
    }
}

/// Only with `check`: a bind waits for a setter of its material in flight,
/// so that the bytes it announced are complete (larp's rule). With `tell`
/// nothing is fed and nothing waits.
fn setters_done(material: usize) {
    seen(BIND_WHILE_SETTING, 1);
    let mut materials = SETTERS.materials.lock().unwrap_or_else(PoisonError::into_inner);
    if !materials.contains(&material) {
        return;
    }
    seen(BIND_WAITED, 1);
    if mode() < 2 {
        return;
    }
    while materials.contains(&material) {
        materials = SETTERS.done.wait(materials).unwrap_or_else(PoisonError::into_inner);
    }
}

fn material_written(material: usize, blocks: bool, table: bool) {
    // SAFETY: the material the title passed, alive at the return.
    unsafe {
        let Some(of) = instances(material).filter(|of| of.handles != 0) else {
            return;
        };
        if blocks {
            for k in 0..of.blocks {
                block_written(&of, k);
            }
        }
        if table {
            table_written(&of);
        }
    }
}

extern "system" fn material_created(material: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(MATERIAL_CREATE) };
    let result = original(material);
    if image().is_some() {
        material_written(material, true, true);
    }
    result
}

extern "system" fn material_param_set(material: usize, param: usize, source: usize, size: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize, usize) -> u64 = unsafe { original(MATERIAL_SET_PARAM) };
    if image().is_none() {
        return original(material, param, source, size);
    }
    let _setting = Setting::new(material);
    let result = original(material, param, source, size);
    let param = param & 0xff;
    if param != 0 {
        // SAFETY: the material the title passed, alive at the return.
        unsafe {
            if let Some(of) = instances(material).filter(|of| of.handles != 0) {
                let params: usize = load(of.shader + materials::PARAMS_AT);
                if params != 0 {
                    let k = load::<u16>(params + materials::PARAM_STRIDE * (param - 1) + materials::PARAM_BLOCK_AT);
                    block_written(&of, usize::from(k));
                }
            }
        }
    }
    result
}

extern "system" fn material_param_copied(material: usize, param: usize, source: usize, source_param: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize, usize) -> u64 = unsafe { original(MATERIAL_COPY_PARAM) };
    let result = original(material, param, source, source_param);
    let param = param & 0xff;
    if param != 0 && image().is_some() {
        // SAFETY: the material the title passed, alive at the return.
        unsafe {
            if let Some(of) = instances(material).filter(|of| of.handles != 0) {
                let params: usize = load(of.shader + materials::PARAMS_AT);
                if params != 0 {
                    let record = params + materials::PARAM_STRIDE * (param - 1);
                    if load::<u8>(record + materials::PARAM_KIND_AT) == materials::PARAM_CONSTANT {
                        block_written(&of, usize::from(load::<u16>(record + materials::PARAM_BLOCK_AT)));
                    }
                }
            }
        }
    }
    result
}

extern "system" fn material_texture_set(material: usize, slot: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { original(MATERIAL_SET_TEXTURE) };
    if image().is_none() {
        return original(material, slot);
    }
    let setting = Setting::new(material);
    let result = original(material, slot);
    material_written(material, false, true);
    drop(setting);
    result
}

extern "system" fn material_textures_rebuilt(material: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(MATERIAL_REBUILD_TEXTURES) };
    if image().is_none() {
        return original(material);
    }
    let setting = Setting::new(material);
    let result = original(material);
    material_written(material, false, true);
    drop(setting);
    result
}

extern "system" fn material_binding(material: usize, ctx: usize, descriptor: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { original(MATERIAL_BIND) };
    if image().is_none() || descriptor == 0 {
        return original(material, ctx, descriptor);
    }
    // SAFETY: the material and descriptor the title passed, alive for the
    // call.
    unsafe {
        if let Some(of) = instances(material).filter(|of| of.handles != 0) {
            let root: u8 = load(descriptor + materials::BIND_ROOT_AT);
            let view: u8 = load(descriptor + materials::BIND_VIEW_AT);
            if (root != materials::NO_ROOT_CONSTANT || view != 0) && of.slots != 0 && stamp(&of, of.blocks) == 0 {
                table_written(&of);
            }
            let textures = usize::from(load::<u8>(descriptor + materials::BIND_TEXTURES_AT));
            let blocks_at = descriptor + materials::BIND_TEXTURES_AT + 1 + textures;
            let named = usize::from(load::<u8>(blocks_at));
            for j in 0..named {
                let k = usize::from(load::<u8>(blocks_at + 1 + j));
                if k < of.blocks && stamp(&of, k) == 0 {
                    block_written(&of, k);
                }
            }
        }
    }
    let result = original(material, ctx, descriptor);
    fence(Ordering::SeqCst);
    if SETTING.load(Ordering::Relaxed) != 0 {
        setters_done(material);
    }
    result
}

extern "system" fn record_rebuilt(set: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(RECORD_REBUILD) };
    let Some(image) = image() else {
        return original(set);
    };
    // SAFETY: the set the title passed.
    let writes = set != 0 && unsafe { load::<i64>(set + record_pool::REBUILD_AT) } < 0;
    let result = original(set);
    if writes {
        // SAFETY: the title's global and the pool's descriptor.
        unsafe {
            let pool: usize = global(image + record_pool::POOL);
            if pool != 0 {
                let records: usize = load(pool + record_pool::RECORDS_AT);
                let stride = load::<u32>(pool + record_pool::STRIDE_AT) as usize;
                let index = (result & record_pool::INDEX_MASK) as usize;
                if records != 0 {
                    written(records + index * stride, record_pool::RECORD, Event::RecordPool);
                }
            }
        }
    }
    result
}

extern "system" fn drawpacket_built(item: usize, model: usize, a: u64, b: u64, e: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, u64, u64, u64) -> u64 = unsafe { original(DRAWPACKET_BUILD) };
    let result = original(item, model, a, b, e);
    if item != 0 && image().is_some() {
        // SAFETY: the item the title passed, alive at the return.
        let record: usize = unsafe { load(item + DRAW_RECORD_AT) };
        if record != 0 {
            written(record, DRAW_RECORD, Event::WriteBack);
        }
    }
    result
}

/// # Safety
/// `entity` is an entity the view's list names.
unsafe fn view_item(entity: usize, view: u32) -> usize {
    use view_items as v;
    // SAFETY: by the contract.
    unsafe {
        let count = (load::<u32>(entity + v::ITEM_COUNT_AT) as usize).min(v::ITEMS_MOST);
        for i in 0..count {
            let item: usize = load(entity + v::ITEMS_AT + 8 * i);
            if item == 0 {
                continue;
            }
            let key: u32 = load(item + v::ITEM_KEY_AT);
            if key >> v::VIEW_SHIFT == view && (key >> v::SUB_SHIFT) & v::SUB_MASK == 0 {
                return item;
            }
        }
    }
    0
}

extern "system" fn view_finished(vis: usize) -> u64 {
    use view_items as v;
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize) -> u64 = unsafe { original(VIEW_FINISH) };
    let result = original(vis);
    let Some(image) = image() else {
        return result;
    };
    if vis == 0 {
        return result;
    }
    // SAFETY: the view the title passed, alive at the return; its list as
    // the function just walked it.
    unsafe {
        let view = load::<i32>(vis + v::VIEW_AT);
        if view < 0 {
            return result;
        }
        let list = image + v::LISTS + v::LIST_STRIDE * view as usize;
        let count = global::<u32>(list + v::COUNT_AT) as usize;
        let entries: usize = global(list + v::ENTRIES_AT);
        if entries == 0 {
            return result;
        }
        let (mut last, mut told) = (0, 0);
        for i in 0..count.min(WALK_GUARD) {
            let entity: usize = load(entries + v::ENTRY * i + v::ENTRY_ENTITY_AT);
            if entity == 0 || entity == last || load::<u8>(entity + v::SKIP_AT) & v::SKIP_BIT != 0 {
                continue;
            }
            last = entity;
            let item = view_item(entity, view as u32);
            if item == 0 || item == told {
                continue;
            }
            told = item;
            let record: usize = load(item + DRAW_RECORD_AT);
            if record == 0 {
                continue;
            }
            let bytes = load::<u32>(record + v::RECORD_COUNT_AT) as usize * v::LIST_ENTRY;
            for lod in 0..v::LODS {
                let lod_list: usize = load(item + v::LOD_LISTS_AT + 8 * lod);
                if lod_list != 0 && bytes != 0 {
                    written(lod_list, bytes, Event::InstanceLists);
                }
            }
        }
        if count > WALK_GUARD {
            seen(WALK_STOPPED, 1);
        }
    }
    result
}

/// Places the detours in the image at `base`; all or none act (a refused
/// detour stops the rest, and the placed ones only call the function).
///
/// # Safety
/// `base` is the 1.0.2.1 title image, mapped, and no title code has run.
pub(crate) unsafe fn place(base: usize) -> usize {
    let hooks: [(Function, usize, usize); 17] = [
        (Function { name: "enqueue_lists", rva: 0x2A_42D0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, enqueueing_lists as *const () as usize, ENQUEUE_LISTS),
        (Function { name: "enqueue_batch", rva: 0x60_7530, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, enqueueing_batch as *const () as usize, ENQUEUE_BATCH),
        (Function { name: "discard_batch", rva: 0x1F_6130, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, discarding as *const () as usize, DISCARD_BATCH),
        (Function { name: "kick", rva: 0x5_7300, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] }, kicking as *const () as usize, KICK),
        (Function { name: "end_phase_submit", rva: 0x6_0780, entry: &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] }, phase_submitting as *const () as usize, END_PHASE_SUBMIT),
        (Function { name: "kick_async", rva: 0x9_4460, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] }, kicking_async as *const () as usize, KICK_ASYNC),
        (Function { name: "flip", rva: 0x267_84B0, entry: &[0x0F, 0xB6, 0x05, 0x4D, 0x5E, 0x13, 0x05], rip_relative: &[3] }, flipping as *const () as usize, FLIP),
        (Function { name: "writeback", rva: 0x4E4_B670, entry: &[0x48, 0x8D, 0x44, 0x0A, 0xFF], rip_relative: &[] }, written_back as *const () as usize, WRITEBACK),
        (Function { name: "material_create", rva: 0x4F9_66A0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, material_created as *const () as usize, MATERIAL_CREATE),
        (Function { name: "material_set_param", rva: 0x4F9_6890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, material_param_set as *const () as usize, MATERIAL_SET_PARAM),
        (Function { name: "material_copy_param", rva: 0x128_08C0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] }, material_param_copied as *const () as usize, MATERIAL_COPY_PARAM),
        (Function { name: "material_set_texture", rva: 0x4F6_69B0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] }, material_texture_set as *const () as usize, MATERIAL_SET_TEXTURE),
        (Function { name: "material_rebuild_textures", rva: 0x249_A790, entry: &[0x55, 0x41, 0x57, 0x41, 0x56], rip_relative: &[] }, material_textures_rebuilt as *const () as usize, MATERIAL_REBUILD_TEXTURES),
        (Function { name: "material_bind", rva: 0x4DA_8BD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, material_binding as *const () as usize, MATERIAL_BIND),
        (Function { name: "record_rebuild", rva: 0x4F3_F640, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] }, record_rebuilt as *const () as usize, RECORD_REBUILD),
        (Function { name: "drawpacket_build", rva: 0x35A_3B80, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, drawpacket_built as *const () as usize, DRAWPACKET_BUILD),
        (Function { name: "view_finish", rva: 0x3_1890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }, view_finished as *const () as usize, VIEW_FINISH),
    ];
    let mut placed = 0;
    for (f, hook, row) in &hooks {
        // SAFETY: by this function's contract; each hook has its function's
        // signature.
        match unsafe { crate::detour::detour(base + f.rva, f.entry, f.rip_relative, *hook, &ORIGINALS[*row]) } {
            Ok(()) => placed += 1,
            Err(e) => {
                tracing::warn!(function = f.name, "{ENV}: not placed: {e}; the hooks stay idle");
                return placed;
            }
        }
    }
    IMAGE.store(base, Ordering::Release);
    if mode() == 2 && crate::heapcatch::asked() {
        crate::heapcatch::start(base);
    }
    std::thread::Builder::new().name("heap feed".into()).spawn(report).ok();
    placed
}
