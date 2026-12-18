//! The heap feed's transport, one copy (`LEONIDA_HEAP_FEED=on`; `LEONIDA_HEAP_FEED_DIRECT=0`: the staging path
//! of `crate::shadow::fed_written`, as before).
//!
//! The title's threads (the loader's hooks, and our own layer's writes) copy each announced range of the graphics
//! heap straight from title memory into upload memory of ours, once, and note it as a piece: where in the heap, where
//! in the memory, how long. Nothing goes through the heap's CPU side, its dirty list, the submission's own bytes
//! (`send`), page rounding or the card's hashes. Before each submission [`take`] closes the pieces gathered since the
//! last, keeps the newest bytes of each heap byte (an older piece under a newer one is cut away), and records one
//! copy per run into a list of its own, run on the card ahead of the submission: on the drawing queue, or on a copy
//! queue of its own that the drawing queue waits for (`LEONIDA_HEAP_FEED_QUEUE=copy`).
//!
//! The memory goes back when the submission has run (`Host::card_done`).
//!
//! LOCAL (6 Dec 2026), after gamingwithhomie/larp `heapfeed.rs` (`Feed::queue`, `send`, GPL-3.0-or-later) and
//! review 07 (devsite/docs/reviews/07-heapfeed-gap.md): our first cut copied twice and sent 4 KiB pages.

use super::*;
use std::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize};

/// Whether the fed heap uses this transport (`LEONIDA_HEAP_FEED_DIRECT=0`: the staging path).
pub(crate) fn direct() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("LEONIDA_HEAP_FEED_DIRECT").is_none_or(|v| v != "0");
        if crate::shadow::fed_on() {
            tracing::info!(
                "LEONIDA_HEAP_FEED_DIRECT={}: the fed heap's bytes go {}",
                u8::from(on),
                if on { "into upload memory once, on the title's thread" } else { "through its CPU side, as before" }
            );
        }
        on
    })
}

/// Whether the fed copies run on a copy queue of their own (the default since 6 Dec 2026: +4.6% with frame generation
/// off), else on the drawing queue (`LEONIDA_HEAP_FEED_QUEUE=draw`).
fn on_copy_queue() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LEONIDA_HEAP_FEED_QUEUE").is_ok_and(|v| v.trim() == "draw"))
}

/// A segment's first memory, and the size of a further piece of memory when that is full.
const MAIN: usize = 16 << 20;
/// Pieces a segment notes without a lock.
const PIECES: usize = 1 << 16;
/// A piece's place: its bytes are still in title memory, to be copied at the take (`LEONIDA_FED_DEFER`).
const DEFERRED: u64 = 1 << 63;
/// The heap's title address (title memory of heap offset 0), for deferred pieces.
static BASE: AtomicUsize = AtomicUsize::new(0);
/// Pieces deferred since the start.
static DEFERS: AtomicU64 = AtomicU64::new(0);

/// `LEONIDA_FED_DEFER=<KiB>` in bytes; 0 (the default) defers none.
///
/// BTA (2026-12-09): 64 takes ~98 pieces a frame (27 of 28 MB, 6.7 ms) off the title's threads, and the sender copies
/// them in ~0.4 ms a take, with no stall. The frame is no shorter for it: +0.35 ms median over 14 pairs on the
/// balcony (95% -0.05..+1.40). Off: those threads are not what the frame waits for.
fn defer_from() -> usize {
    static FROM: OnceLock<usize> = OnceLock::new();
    *FROM.get_or_init(|| {
        std::env::var("LEONIDA_FED_DEFER").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) << 10
    })
}

/// Diagnostics, `LEONIDA_FED_DEFER_CHECK=1`: one deferred piece in 8 is also read at its announcement, and title
/// memory as the take copied it is compared with that: a difference is title memory changed between the two (the
/// deferral sent newer bytes than the statement's). Counted: checked, differing, bytes differing.
///
/// Never compare with the copy itself: it is write-combined memory, and reading it back byte by byte took ~27 ms a
/// take (the 6 Dec run that "broke pacing"; BTA, 2026-12-09).
mod check {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    static SEEN: Mutex<Vec<(usize, u64, Vec<u8>)>> = Mutex::new(Vec::new());
    static N: AtomicU64 = AtomicU64::new(0);
    pub(super) static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        cfg!(feature = "diagnostics")
            && *ON.get_or_init(|| std::env::var_os("LEONIDA_FED_DEFER_CHECK").is_some_and(|v| v == "1"))
    }

    pub(super) fn announced(seg: usize, key: u64, src: usize, len: usize) {
        if !on() || N.fetch_add(1, Relaxed) % 8 != 0 {
            return;
        }
        let mut bytes = vec![0u8; len];
        crate::host::copy_mapped(bytes.as_mut_ptr(), src as *const u8, len, false);
        SEEN.lock().unwrap_or_else(|e| e.into_inner()).push((seg, key, bytes));
    }

    /// `key`: the piece's heap offset and length as `put` stored them.
    pub(super) fn taken(seg: usize, key: u64, src: usize, len: usize) {
        if !on() {
            return;
        }
        let found = {
            let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
            seen.iter().position(|e| e.0 == seg && e.1 == key).map(|k| seen.swap_remove(k))
        };
        let Some((_, _, bytes)) = found else { return };
        if bytes.len() != len {
            return;
        }
        let mut now = vec![0u8; len];
        crate::host::copy_mapped(now.as_mut_ptr(), src as *const u8, len, false);
        let differ = bytes.iter().zip(&now).filter(|(a, b)| a != b).count();
        COUNTS[0].fetch_add(1, Relaxed);
        if differ > 0 {
            COUNTS[1].fetch_add(1, Relaxed);
            COUNTS[2].fetch_add(differ as u64, Relaxed);
        }
    }
}

/// Upload memory, mapped.
struct Chunk {
    buffer: ID3D12Resource,
    data: usize,
    size: usize,
}

// SAFETY: a D3D12 object (free-threaded) and its mapping.
unsafe impl Send for Chunk {}
unsafe impl Sync for Chunk {}

/// More memory and pieces of a segment, past its first (under a lock: rare).
#[derive(Default)]
struct Extra {
    /// Each with the bytes used.
    chunks: Vec<(Chunk, usize)>,
    /// Pieces past [`PIECES`]: number, then as in [`Segment::pieces`].
    pieces: Vec<(usize, u64, u64)>,
}

/// The pieces gathered for one submission.
struct Segment {
    main: Chunk,
    used: AtomicUsize,
    /// Title threads putting a piece in it now.
    writers: AtomicUsize,
    /// Pieces numbered (their order).
    count: AtomicUsize,
    /// Per piece: `heap offset << 32 | length`, then `chunk << 40 | offset in it` (chunk 0 the main one, k the
    /// k-th extra one). A first word of 0: none.
    pieces: Box<[[AtomicU64; 2]]>,
    extra: Mutex<Extra>,
}

/// Where pieces go now (none before the fed heap is made). Segments are never freed (a title thread may still
/// look at one it found here): they go back to [`SPARE`].
static CURRENT: AtomicPtr<Segment> = AtomicPtr::new(std::ptr::null_mut());
static SPARE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Extra memory given back, for the next that needs it.
static SPARE_CHUNKS: Mutex<Vec<Chunk>> = Mutex::new(Vec::new());

/// Since the start: pieces, bytes put, bytes sent after cutting, copies recorded, extra chunks made, takes,
/// microseconds of taking, pieces put on the staging path (no segment yet); of the taking, microseconds getting a
/// segment, waiting for title threads, cutting the pieces, recording and sending; segments made.
pub(crate) static STATS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// Since the start: pieces of upload memory made anew (none spare was big enough), the microseconds that took.
static MADE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn chunk(size: usize) -> Option<Chunk> {
    {
        let mut spare = SPARE_CHUNKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = spare.iter().position(|c| c.size >= size) {
            return Some(spare.swap_remove(i));
        }
    }
    let size = size.max(MAIN).next_power_of_two();
    let began = std::time::Instant::now();
    // BTA (2026-12-06): `LEONIDA_FED_WB=1` takes the bytes into write-back (cached) memory the card reads over
    // the bus, not write-combined upload memory: the title threads' 6,900 copies a frame into it took 10.7 ms,
    // 1.56 us each (~2.3 GB/s for pieces of ~3.6 KB).
    static WB: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let wb = *WB.get_or_init(|| std::env::var_os("LEONIDA_FED_WB").is_some_and(|v| v == "1"));
    let (buffer, data) =
        if wb { host()?.shared_buffer(size as u64)? } else { host()?.upload_buffer(size as u64)? };
    name(&buffer, || "leonida: the fed heap's bytes".into());
    MADE[0].fetch_add(1, Ordering::Relaxed);
    MADE[1].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
    Some(Chunk {
        buffer,
        data: data as usize,
        size,
    })
}

fn segment() -> Option<*mut Segment> {
    if let Some(p) = SPARE.lock().unwrap_or_else(|e| e.into_inner()).pop() {
        return Some(p as *mut Segment);
    }
    let main = chunk(MAIN)?;
    STATS[12].fetch_add(1, Ordering::Relaxed);
    Some(Box::into_raw(Box::new(Segment {
        main,
        used: AtomicUsize::new(0),
        writers: AtomicUsize::new(0),
        count: AtomicUsize::new(0),
        pieces: (0..PIECES).map(|_| [AtomicU64::new(0), AtomicU64::new(0)]).collect(),
        extra: Mutex::new(Extra::default()),
    })))
}

/// The fed heap is made: pieces are gathered from here on.
pub(crate) fn start() {
    if !CURRENT.load(Ordering::Acquire).is_null() {
        return;
    }
    if let Some(s) = segment()
        && CURRENT.compare_exchange(std::ptr::null_mut(), s, Ordering::SeqCst, Ordering::SeqCst).is_err()
    {
        SPARE.lock().unwrap_or_else(|e| e.into_inner()).push(s as usize);
    }
}

/// Whether pieces are gathered (else the caller uses the staging path).
pub(crate) fn started() -> bool {
    !CURRENT.load(Ordering::Acquire).is_null()
}

/// The title wrote heap offset `at`, `len` bytes, from title memory `src`: into upload memory now. `false` if no
/// segment is there yet.
pub(crate) fn put(at: usize, src: usize, len: usize) -> bool {
    let seg = loop {
        let p = CURRENT.load(Ordering::SeqCst);
        if p.is_null() {
            return false;
        }
        // SAFETY: segments are never freed.
        let seg = unsafe { &*p };
        seg.writers.fetch_add(1, Ordering::SeqCst);
        // (Taken meanwhile: its taker may have found no writer. The next one.)
        if CURRENT.load(Ordering::SeqCst) == p {
            break seg;
        }
        seg.writers.fetch_sub(1, Ordering::SeqCst);
    };
    let i = seg.count.fetch_add(1, Ordering::Relaxed);
    // BTA (2026-12-06): `LEONIDA_FED_ALIGN=1` places each piece at the source's offset within 64 bytes, so that
    // `rep movsb` copies between equally aligned addresses (pieces were packed one after another: 6,700 copies a
    // frame took 10.5 ms, the same into cached memory).
    static ALIGN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let pad = if *ALIGN.get_or_init(|| std::env::var_os("LEONIDA_FED_ALIGN").is_some_and(|v| v == "1")) { 63 } else { 0 };
    let room = len + pad;
    // BTA (2026-12-06): `LEONIDA_FED_DEFER=<KiB>`: a piece this big or bigger is not copied here, on the title's
    // thread, but by whoever takes the segment (the sender), from title memory as it is then; its place is marked
    // [`DEFERRED`]. The ~93 pieces a frame past 64 KiB were 26 MB, 10 ms of title threads, read cold.
    // (`LEONIDA_AB=<s>,LEONIDA_FED_DEFER_ON`: on and off in one run.)
    let defer = defer_from() != 0 && len >= defer_from() && crate::toggled!("LEONIDA_FED_DEFER_ON");
    let key = ((at as u64) << 32) | len as u64;
    if defer {
        BASE.store(src - at, Ordering::Relaxed);
        DEFERS.fetch_add(1, Ordering::Relaxed);
    }
    let from = seg.used.fetch_add(room, Ordering::Relaxed);
    let place = if from + room <= seg.main.size {
        let at = from + (src.wrapping_sub(seg.main.data + from) & pad);
        if defer {
            check::announced(seg as *const Segment as usize, key, src, len);
        } else {
            fed_move((seg.main.data + at) as *mut u8, src as *const u8, len);
        }
        at as u64 | if defer { DEFERRED } else { 0 }
    } else {
        // The first memory is full: more, under the lock.
        let mut extra = seg.extra.lock().unwrap_or_else(|e| e.into_inner());
        let k = match extra.chunks.iter().rposition(|(c, used)| used + room <= c.size) {
            Some(k) => k,
            None => {
                let Some(c) = chunk(room) else {
                    fail(format_args!("no upload memory for the fed heap ({len} bytes)"));
                };
                STATS[4].fetch_add(1, Ordering::Relaxed);
                extra.chunks.push((c, 0));
                extra.chunks.len() - 1
            }
        };
        let (c, used) = &mut extra.chunks[k];
        let data = c.data;
        let at = *used + (src.wrapping_sub(data + *used) & pad);
        *used = at + len;
        // BTA (2026-12-10): the bytes go in after the lock is let go. The place is this piece's alone, the memory
        // stays where it is mapped, and whoever takes the segment waits for its writers (this thread is one until
        // its piece is noted) before it looks at the bytes or gives the memory back. Copied under the lock, every
        // title thread of a busy street queued here once the first 16 MiB were full, in every second frame: up to
        // 31 ms each (`LEONIDA_TIMELINE`, 8 x 4 frames). `LEONIDA_FED_SHORT_LOCK=0`: copied under it, as before.
        let held = (!crate::toggled!("LEONIDA_FED_SHORT_LOCK")).then_some(extra);
        if defer {
            check::announced(seg as *const Segment as usize, key, src, len);
        } else {
            fed_move((data + at) as *mut u8, src as *const u8, len);
        }
        drop(held);
        ((k as u64 + 1) << 40) | at as u64 | if defer { DEFERRED } else { 0 }
    };
    let first = ((at as u64) << 32) | len as u64;
    if i < PIECES {
        seg.pieces[i][1].store(place, Ordering::Relaxed);
        seg.pieces[i][0].store(first, Ordering::Release);
    } else {
        seg.extra.lock().unwrap_or_else(|e| e.into_inner()).pieces.push((i, first, place));
    }
    seg.writers.fetch_sub(1, Ordering::Release);
    STATS[0].fetch_add(1, Ordering::Relaxed);
    STATS[1].fetch_add(len as u64, Ordering::Relaxed);
    true
}

/// What one submission sends of the fed heap, kept until it has run.
pub(crate) struct Taken {
    segment: usize,
    /// With the copy queue: its list, given back with the segment.
    list: Option<CopyList>,
}

// SAFETY: the segment is this one's alone until given back; the list is a D3D12 object.
unsafe impl Send for Taken {}

struct CopyList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
}

/// Lists of the copy queue whose run is over.
static COPY_LISTS: Mutex<Vec<CopyList>> = Mutex::new(Vec::new());

/// The copy queue and its fence (`LEONIDA_HEAP_FEED_QUEUE=copy`), with the fence's last value.
struct CopyQueue {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    value: AtomicU64,
}

// SAFETY: D3D12 objects, free-threaded.
unsafe impl Send for CopyQueue {}
unsafe impl Sync for CopyQueue {}

fn copy_queue(host: &Host) -> Option<&'static CopyQueue> {
    static QUEUE: OnceLock<Option<CopyQueue>> = OnceLock::new();
    QUEUE
        .get_or_init(|| {
            // SAFETY: plain object creation.
            let made = unsafe {
                (|| -> windows::core::Result<CopyQueue> {
                    let queue: ID3D12CommandQueue = host.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COPY,
                        ..Default::default()
                    })?;
                    name(&queue, || "leonida: the fed heap's copies".into());
                    Ok(CopyQueue {
                        queue,
                        fence: host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                        value: AtomicU64::new(0),
                    })
                })()
            };
            made.inspect_err(|e| tracing::warn!(error = %e, "no copy queue for the fed heap: its copies go on the drawing queue"))
                .ok()
        })
        .as_ref()
}

fn copy_list(host: &Host) -> Option<CopyList> {
    if let Some(l) = COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner()).pop() {
        return Some(l);
    }
    // SAFETY: plain object creation.
    unsafe {
        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY).ok()?;
        let list: ID3D12GraphicsCommandList =
            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None).ok()?;
        list.Close().ok()?;
        Some(CopyList { allocator, list })
    }
}

/// The runs to copy: (chunk, offset in it, heap offset, bytes), apart, the newest bytes of each heap byte.
fn runs(seg: &Segment) -> Vec<(usize, usize, usize, usize)> {
    let n = seg.count.load(Ordering::Acquire);
    let mut pieces: Vec<(u64, u64)> = Vec::with_capacity(n);
    for p in seg.pieces.iter().take(n.min(PIECES)) {
        let first = p[0].swap(0, Ordering::Acquire);
        if first != 0 {
            pieces.push((first, p[1].load(Ordering::Relaxed)));
        }
    }
    {
        let mut extra = seg.extra.lock().unwrap_or_else(|e| e.into_inner());
        extra.pieces.sort_unstable_by_key(|p| p.0);
        pieces.extend(extra.pieces.drain(..).map(|p| (p.1, p.2)));
        // The deferred pieces, copied now from title memory (`LEONIDA_FED_DEFER`); the mark taken off.
        let base = BASE.load(Ordering::Relaxed);
        for p in pieces.iter_mut() {
            if p.1 & DEFERRED == 0 {
                continue;
            }
            p.1 &= !DEFERRED;
            let (at, len) = ((p.0 >> 32) as usize, (p.0 & 0xffff_ffff) as usize);
            let (k, from) = ((p.1 >> 40) as usize, (p.1 & ((1 << 40) - 1)) as usize);
            let data = if k == 0 { seg.main.data } else { extra.chunks[k - 1].0.data };
            fed_move((data + from) as *mut u8, (base + at) as *const u8, len);
            check::taken(seg as *const Segment as usize, p.0, base + at, len);
        }
    }
    // As (heap offset, length, chunk, offset in it), in the order they were put.
    let pieces: Vec<(usize, usize, usize, usize)> = pieces
        .iter()
        .map(|&(first, place)| {
            ((first >> 32) as usize, (first & 0xffff_ffff) as usize, (place >> 40) as usize, (place & ((1 << 40) - 1)) as usize)
        })
        .collect();
    // In heap order (put order among equals); a piece that meets no other goes as it is, and only the clusters
    // of pieces that meet are cut, newest first (most takes have none: review 07's newest-wins on all of a
    // take's pieces cost 0.36 ms).
    let mut order: Vec<u32> = (0..pieces.len() as u32).collect();
    order.sort_by_key(|&i| pieces[i as usize].0);
    let mut out: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(pieces.len());
    let mut i = 0;
    while i < order.len() {
        let (at, len, ..) = pieces[order[i] as usize];
        let mut end = at + len;
        let mut k = i + 1;
        while k < order.len() && pieces[order[k] as usize].0 < end {
            end = end.max(pieces[order[k] as usize].0 + pieces[order[k] as usize].1);
            k += 1;
        }
        if k == i + 1 {
            let (at, len, chunk, from) = pieces[order[i] as usize];
            out.push((chunk, from, at, len));
        } else {
            let mut cluster: Vec<u32> = order[i..k].to_vec();
            cluster.sort_unstable();
            newest_wins(cluster.iter().map(|&j| pieces[j as usize]), &mut out);
            CLUSTERS.fetch_add(1, Ordering::Relaxed);
        }
        i = k;
    }
    // In heap order, and runs that follow on in both places as one.
    out.sort_unstable_by_key(|r| r.2);
    let mut joined: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(out.len());
    for r in out {
        match joined.last_mut() {
            Some(l) if l.0 == r.0 && l.1 + l.3 == r.1 && l.2 + l.3 == r.2 => l.3 += r.3,
            _ => joined.push(r),
        }
    }
    joined
}

/// Clusters of pieces that met, since the start.
static CLUSTERS: AtomicU64 = AtomicU64::new(0);

/// Of `pieces` (heap offset, length, chunk, offset in it; oldest first), the newest bytes of each heap byte, into
/// `out` as (chunk, offset in it, heap offset, length).
fn newest_wins(pieces: impl DoubleEndedIterator<Item = (usize, usize, usize, usize)>, out: &mut Vec<(usize, usize, usize, usize)>) {
    let mut covered: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
    for (at, len, chunk, from) in pieces.rev() {
        let end = at + len;
        // The covered ranges that meet [at, end), in order.
        let mut meets: Vec<(usize, usize)> = Vec::new();
        if let Some((&a, &b)) = covered.range(..at).next_back()
            && b > at
        {
            meets.push((a, b));
        }
        meets.extend(covered.range(at..end).map(|(&a, &b)| (a, b)));
        let mut cursor = at;
        for &(a, b) in &meets {
            if a > cursor {
                out.push((chunk, from + (cursor - at), cursor, a - cursor));
            }
            cursor = cursor.max(b);
        }
        if cursor < end {
            out.push((chunk, from + (cursor - at), cursor, end - cursor));
        }
        let (lo, hi) = meets.iter().fold((at, end), |m, &(a, b)| (m.0.min(a), m.1.max(b)));
        for (a, _) in &meets {
            covered.remove(a);
        }
        covered.insert(lo, hi);
    }
}

impl Segment {
    fn chunk_buffer<'a>(&'a self, extra: &'a Extra, k: usize) -> &'a ID3D12Resource {
        if k == 0 { &self.main.buffer } else { &extra.chunks[k - 1].0.buffer }
    }

    /// Empty again, its extra memory given back.
    fn reset(&self) {
        let mut extra = self.extra.lock().unwrap_or_else(|e| e.into_inner());
        let mut spare = SPARE_CHUNKS.lock().unwrap_or_else(|e| e.into_inner());
        spare.extend(extra.chunks.drain(..).map(|(c, _)| c));
        // (At most 256 MiB kept.)
        spare.sort_by_key(|c| std::cmp::Reverse(c.size));
        while spare.iter().map(|c| c.size).sum::<usize>() > 256 << 20 {
            spare.remove(0);
        }
        extra.pieces.clear();
        drop(spare);
        drop(extra);
        self.used.store(0, Ordering::Relaxed);
        self.count.store(0, Ordering::Release);
    }
}

/// Before a submission: the pieces gathered since the last are closed and their copies go to the card ahead of
/// it (on `prelude`, a list of the drawing queue's that the caller runs, or on the copy queue, run here, which
/// the drawing queue then waits for). `None`: nothing gathered.
///
/// # Safety
/// The caller holds the queue's order; `prelude`, if given, is reset and open for recording.
pub(crate) unsafe fn take(host: &Host, heap: &ID3D12Resource, prelude: impl FnOnce() -> Option<ID3D12GraphicsCommandList>) -> Option<(Taken, bool)> {
    let p = CURRENT.load(Ordering::Acquire);
    if p.is_null() {
        return None;
    }
    // SAFETY: segments are never freed.
    if unsafe { &*p }.count.load(Ordering::Acquire) == 0 {
        // (Sent early: the drawing queue still waits for those copies.)
        if early_from() != 0
            && let Some((q, _)) = sender(host)
        {
            let v = q.value.load(Ordering::Acquire);
            if WAITED.fetch_max(v, Ordering::AcqRel) < v {
                #[cfg(feature = "diagnostics")]
                crate::host::stalls::before_wait(&host.queue, &q.fence, v, crate::host::stalls::Kind::Fed);
                // SAFETY: live objects.
                if let Err(e) = unsafe { host.queue.Wait(&q.fence, v) } {
                    fail(format_args!("the drawing queue could not wait for the fed heap's copies ({e})"));
                }
            }
        }
        return None;
    }
    let began = std::time::Instant::now();
    let fresh = segment()?;
    let t1 = began.elapsed();
    // With the sender: the drawing queue waits for a fence value of the copy queue, and the rest is the sender's.
    if let Some((q, sender)) = sender(host) {
        // (The swap, the value and the job under the inbox's lock: early sends take the same lock, so segments,
        // values and jobs keep one order.)
        let inbox = sender.lock().unwrap_or_else(|e| e.into_inner());
        let old = CURRENT.swap(fresh, Ordering::SeqCst);
        let v = q.value.fetch_add(1, Ordering::AcqRel) + 1;
        WAITED.fetch_max(v, Ordering::AcqRel);
        // SAFETY: live objects; the sender signals `v` (in order: values are taken under the queue's order).
        #[cfg(feature = "diagnostics")]
        crate::host::stalls::before_wait(&host.queue, &q.fence, v, crate::host::stalls::Kind::Fed);
        if let Err(e) = unsafe { host.queue.Wait(&q.fence, v) } {
            fail(format_args!("the drawing queue could not wait for the fed heap's copies ({e})"));
        }
        if inbox.send((old as usize, v, Heap(heap.clone()), false)).is_err() {
            fail(format_args!("the fed heap's sender is gone"));
        }
        drop(inbox);
        STATS[5].fetch_add(1, Ordering::Relaxed);
        STATS[6].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
        return Some((
            Taken {
                segment: old as usize,
                list: None,
            },
            false,
        ));
    }
    let old = CURRENT.swap(fresh, Ordering::SeqCst);
    // SAFETY: as above.
    let seg = unsafe { &*old };
    while seg.writers.load(Ordering::SeqCst) != 0 {
        std::hint::spin_loop();
    }
    let t2 = began.elapsed();
    let runs = runs(seg);
    let t3 = began.elapsed();
    STATS[8].fetch_add(t1.as_micros() as u64, Ordering::Relaxed);
    STATS[9].fetch_add((t2 - t1).as_micros() as u64, Ordering::Relaxed);
    STATS[10].fetch_add((t3 - t2).as_micros() as u64, Ordering::Relaxed);
    let extra = seg.extra.lock().unwrap_or_else(|e| e.into_inner());
    let bytes: usize = runs.iter().map(|r| r.3).sum();
    STATS[2].fetch_add(bytes as u64, Ordering::Relaxed);
    STATS[3].fetch_add(runs.len() as u64, Ordering::Relaxed);
    STATS[5].fetch_add(1, Ordering::Relaxed);
    let record = |list: &ID3D12GraphicsCommandList| {
        for &(k, from, at, n) in &runs {
            // SAFETY: the caller's; live buffers, ranges inside them.
            unsafe { list.CopyBufferRegion(heap, at as u64, seg.chunk_buffer(&extra, k), from as u64, n as u64) };
        }
    };
    let mut taken = Taken {
        segment: old as usize,
        list: None,
    };
    let mut on_draw = false;
    let queue = if on_copy_queue() { copy_queue(host) } else { None };
    match queue {
        Some(q) => {
            let Some(l) = copy_list(host) else {
                fail(format_args!("no copy list for the fed heap"));
            };
            // SAFETY: the list's last run is over (given back after its submission ran); live objects.
            let done = unsafe {
                (|| -> windows::core::Result<()> {
                    l.allocator.Reset()?;
                    l.list.Reset(&l.allocator, None)?;
                    record(&l.list);
                    l.list.Close()?;
                    q.queue.ExecuteCommandLists(&[Some(l.list.cast()?)]);
                    let v = q.value.fetch_add(1, Ordering::AcqRel) + 1;
                    q.queue.Signal(&q.fence, v)?;
                    #[cfg(feature = "diagnostics")]
                    crate::host::stalls::before_wait(&host.queue, &q.fence, v, crate::host::stalls::Kind::Fed);
                    host.queue.Wait(&q.fence, v)?;
                    Ok(())
                })()
            };
            if let Err(e) = done {
                fail(format_args!("the fed heap's copies could not be sent ({e})"));
            }
            taken.list = Some(l);
        }
        None => {
            if let Some(list) = prelude() {
                record(&list);
                on_draw = true;
            }
        }
    }
    drop(extra);
    let total = began.elapsed();
    STATS[11].fetch_add((total - t3).as_micros() as u64, Ordering::Relaxed);
    STATS[6].fetch_add(total.as_micros() as u64, Ordering::Relaxed);
    Some((taken, on_draw))
}

/// The heap's card buffer, handed to the sender.
struct Heap(ID3D12Resource);
// SAFETY: a D3D12 object, free-threaded.
unsafe impl Send for Heap {}

/// Whether a thread of ours closes and sends the fed copies (`LEONIDA_HEAP_FEED_SENDER=0`: the submitting thread
/// does), with the copy queue only.
fn sender_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_HEAP_FEED_SENDER").is_none_or(|v| v != "0"))
}

/// A job: the segment, its fence value, the heap, and whether it was sent early (the sender gives it back itself
/// once its copies ran; a take's goes back with its submission).
type Job = (usize, u64, Heap, bool);

/// BTA (2026-12-07): `LEONIDA_FED_EARLY=<KiB>` in bytes; 0 (the default) sends nothing early. With it, the sender
/// closes the gathering segment whenever it holds this much (looking every `LEONIDA_FED_EARLY_US`, default 500)
/// and sends its copies at once, between submissions, so that the drawing queue's wait at the next submission
/// finds most of them run. The drawing queue stood 2.5-4.7 ms a frame at the fed copies (`LEONIDA_QUEUE_STALLS`).
fn early_from() -> usize {
    static FROM: OnceLock<usize> = OnceLock::new();
    *FROM.get_or_init(|| {
        let from = std::env::var("LEONIDA_FED_EARLY").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) << 10;
        if from != 0 {
            tracing::info!("LEONIDA_FED_EARLY={}: the fed heap's copies go early, every {} KiB", from >> 10, from >> 10);
        }
        from
    })
}

fn early_tick() -> std::time::Duration {
    static US: OnceLock<u64> = OnceLock::new();
    std::time::Duration::from_micros(
        *US.get_or_init(|| std::env::var("LEONIDA_FED_EARLY_US").ok().and_then(|v| v.parse().ok()).unwrap_or(500)),
    )
}

/// The copy queue's last value the drawing queue was told to wait for.
static WAITED: AtomicU64 = AtomicU64::new(0);
/// Since the start: segments sent early, their bytes put.
static EARLY: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

static INBOX: OnceLock<Option<Mutex<std::sync::mpsc::Sender<Job>>>> = OnceLock::new();

/// The copy queue and the sender thread's inbox (`LEONIDA_HEAP_FEED_QUEUE=copy`, [`sender_on`]).
fn sender(host: &Host) -> Option<(&'static CopyQueue, &'static Mutex<std::sync::mpsc::Sender<Job>>)> {
    if !on_copy_queue() || !sender_on() {
        return None;
    }
    let q = copy_queue(host)?;
    let inbox = INBOX
        .get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Job>();
            std::thread::Builder::new().name("fed heap sender".into()).spawn(move || send_all(q, &rx)).ok()?;
            tracing::info!("LEONIDA_HEAP_FEED_QUEUE=copy: the fed heap's copies are closed and sent by a thread of their own");
            Some(Mutex::new(tx))
        })
        .as_ref()?;
    Some((q, inbox))
}

/// The sender: each take in turn, its title threads waited for, its pieces cut, recorded, sent, and its fence
/// value signalled (always: the drawing queue waits for it).
fn send_all(q: &'static CopyQueue, rx: &std::sync::mpsc::Receiver<Job>) {
    let Some(host) = host() else { return };
    // Lists with the fence value after which they are free.
    let mut lists: std::collections::VecDeque<(CopyList, u64)> = std::collections::VecDeque::new();
    // Segments sent early, with the fence value after which they are free.
    let mut early: std::collections::VecDeque<(usize, u64)> = std::collections::VecDeque::new();
    // The heap, from the first take (early sends wait for one: the fill comes first).
    let mut last_heap: Option<ID3D12Resource> = None;
    loop {
        let job = if early_from() == 0 {
            match rx.recv() {
                Ok(j) => j,
                Err(_) => return,
            }
        } else {
            // SAFETY: live objects.
            let done_at = unsafe { q.fence.GetCompletedValue() };
            while let Some(&(s, free)) = early.front()
                && free <= done_at
            {
                early.pop_front();
                // SAFETY: segments are never freed; this one's copies ran.
                unsafe { &*(s as *const Segment) }.reset();
                SPARE.lock().unwrap_or_else(|e| e.into_inner()).push(s);
            }
            match rx.recv_timeout(early_tick()) {
                Ok(j) => j,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let p = CURRENT.load(Ordering::Acquire);
                    // (`LEONIDA_AB=<s>,LEONIDA_FED_EARLY_ON`: on and off in one run.)
                    if let Some(heap) = &last_heap
                        && crate::toggled!("LEONIDA_FED_EARLY_ON")
                        && !p.is_null()
                        // SAFETY: segments are never freed.
                        && unsafe { &*p }.used.load(Ordering::Relaxed) >= early_from()
                        && let Some(Some(inbox)) = INBOX.get()
                        && let Some(fresh) = segment()
                    {
                        // Into the inbox like a take's, under its lock: one order of segments, values and jobs.
                        let inbox = inbox.lock().unwrap_or_else(|e| e.into_inner());
                        let old = CURRENT.swap(fresh, Ordering::SeqCst);
                        let v = q.value.fetch_add(1, Ordering::AcqRel) + 1;
                        // SAFETY: as above.
                        EARLY[1].fetch_add(unsafe { &*old }.used.load(Ordering::Relaxed) as u64, Ordering::Relaxed);
                        EARLY[0].fetch_add(1, Ordering::Relaxed);
                        let _ = inbox.send((old as usize, v, Heap(heap.clone()), true));
                    }
                    continue;
                }
            }
        };
        let (segment, v, heap, sent_early) = job;
        if !sent_early {
            last_heap = Some(heap.0.clone());
        }
        let began = std::time::Instant::now();
        // SAFETY: segments are never freed; this one is the sender's until its submission ran.
        let seg = unsafe { &*(segment as *const Segment) };
        while seg.writers.load(Ordering::SeqCst) != 0 {
            std::hint::spin_loop();
        }
        let t2 = began.elapsed();
        let runs = runs(seg);
        let t3 = began.elapsed();
        STATS[9].fetch_add(t2.as_micros() as u64, Ordering::Relaxed);
        STATS[10].fetch_add((t3 - t2).as_micros() as u64, Ordering::Relaxed);
        STATS[2].fetch_add(runs.iter().map(|r| r.3 as u64).sum(), Ordering::Relaxed);
        STATS[3].fetch_add(runs.len() as u64, Ordering::Relaxed);
        // SAFETY: live objects.
        let done_at = unsafe { q.fence.GetCompletedValue() };
        let l = match lists.front() {
            Some((_, free)) if *free <= done_at => lists.pop_front().map(|(l, _)| l),
            _ => copy_list(host),
        };
        let Some(l) = l else {
            fail(format_args!("no copy list for the fed heap"));
        };
        let extra = seg.extra.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the list's last run is over (its fence value is done); live buffers, ranges inside them.
        let recorded = unsafe {
            (|| -> windows::core::Result<()> {
                l.allocator.Reset()?;
                l.list.Reset(&l.allocator, None)?;
                for &(k, from, at, n) in &runs {
                    l.list.CopyBufferRegion(&heap.0, at as u64, seg.chunk_buffer(&extra, k), from as u64, n as u64);
                }
                l.list.Close()
            })()
        };
        drop(extra);
        // SAFETY: live objects.
        let sent = recorded.and_then(|()| unsafe {
            q.queue.ExecuteCommandLists(&[Some(l.list.cast()?)]);
            q.queue.Signal(&q.fence, v)
        });
        if let Err(e) = sent {
            fail(format_args!("the fed heap's copies could not be sent ({e})"));
        }
        lists.push_back((l, v));
        if sent_early {
            early.push_back((segment, v));
        }
        STATS[11].fetch_add((began.elapsed() - t3).as_micros() as u64, Ordering::Relaxed);
    }
}

/// The submission has run: its segment (and list) back.
pub(crate) fn give_back(taken: Taken) {
    // SAFETY: segments are never freed.
    let seg = unsafe { &*(taken.segment as *const Segment) };
    seg.reset();
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).push(taken.segment);
    if let Some(l) = taken.list {
        COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner()).push(l);
    }
}

/// For the "heap fed" line: since the last call.
pub(crate) fn line() -> String {
    static LAST: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];
    let d: Vec<u64> = STATS
        .iter()
        .zip(&LAST)
        .map(|(s, l)| {
            let now = s.load(Ordering::Relaxed);
            now - l.swap(now, Ordering::Relaxed)
        })
        .collect();
    format!(
        "direct: {} pieces, {:.1} MB put, {:.1} MB sent in {} copies over {} takes ({:.2} ms a take: {:.2} a segment, {:.2} waiting for title threads, {:.2} cutting, {:.2} recording and sending; {} segments made), {} more memory made, {} pieces before it was there",
        d[0],
        d[1] as f64 / 1e6,
        d[2] as f64 / 1e6,
        d[3],
        d[5],
        if d[5] > 0 { d[6] as f64 / 1e3 / d[5] as f64 } else { 0.0 },
        if d[5] > 0 { d[8] as f64 / 1e3 / d[5] as f64 } else { 0.0 },
        if d[5] > 0 { d[9] as f64 / 1e3 / d[5] as f64 } else { 0.0 },
        if d[5] > 0 { d[10] as f64 / 1e3 / d[5] as f64 } else { 0.0 },
        if d[5] > 0 { d[11] as f64 / 1e3 / d[5] as f64 } else { 0.0 },
        d[12],
        d[4],
        d[7]
    ) + &format!(
        "; deferred so far {} (LEONIDA_FED_DEFER), checked {}, differing {} ({} bytes)",
        DEFERS.load(Ordering::Relaxed),
        check::COUNTS[0].load(Ordering::Relaxed),
        check::COUNTS[1].load(Ordering::Relaxed),
        check::COUNTS[2].load(Ordering::Relaxed)
    ) + &format!(
        "; sent early so far {} segments, {:.1} MB (LEONIDA_FED_EARLY)",
        EARLY[0].load(Ordering::Relaxed),
        EARLY[1].load(Ordering::Relaxed) as f64 / 1e6
    ) + &format!(
        "; upload memory made anew so far {} times in {:.1} ms",
        MADE[0].load(Ordering::Relaxed),
        MADE[1].load(Ordering::Relaxed) as f64 / 1e3
    ) + &diff::line()
}

/// The feed's copy of an announced range into its segment, counted apart from the other moves (BTA, 2026-12-06).
fn fed_move(dst: *mut u8, src: *const u8, len: usize) {
    #[cfg(feature = "diagnostics")]
    let started = std::time::Instant::now();
    // BTA (2026-12-06): `LEONIDA_FED_SPLIT=<KiB>`: a range this big or bigger is copied in 64 KiB pieces on the
    // kept threads and this one (`shadow::wide_run`), this thread waiting for all of them. The 93 copies a frame
    // past 64 KiB (~280 KB each, 26 MB) took 10.2 ms on title threads at 2.6 GB/s; the same again at once 5.3.
    static SPLIT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let split = *SPLIT.get_or_init(|| {
        std::env::var("LEONIDA_FED_SPLIT").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) << 10
    });
    if split != 0 && len >= split {
        const PIECE: usize = 64 << 10;
        let (d, s) = (dst as usize, src as usize);
        let jobs: Vec<Box<dyn FnOnce() + Send>> = (0..len.div_ceil(PIECE))
            .map(|k| {
                let n = PIECE.min(len - k * PIECE);
                Box::new(move || copy_mapped((d + k * PIECE) as *mut u8, (s + k * PIECE) as *const u8, n, false))
                    as Box<dyn FnOnce() + Send>
            })
            .collect();
        crate::shadow::wide_run(jobs);
    } else {
        copy_mapped(dst, src, len, false);
    }
    #[cfg(feature = "diagnostics")]
    {
        let ns = started.elapsed().as_nanos() as u64;
        use crate::copystat::{C, add};
        add(C::FedMoves, 1);
        add(C::FedMoveUs, ns / 1000);
        timing::note(src, len, ns);
    }
}

/// Diagnostics (BTA, 2026-12-06): the feed's copies by size, in ns, and a sample of them copied a second time
/// at once (from the same source, into this thread's scratch): if the second is much quicker, the first read
/// the source from memory, not from the caches.
#[cfg(feature = "diagnostics")]
pub(crate) mod timing {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    const SIZES: [usize; 5] = [1 << 10, 4 << 10, 16 << 10, 64 << 10, usize::MAX];
    const NAMES: [&str; 5] = ["<=1K", "<=4K", "<=16K", "<=64K", ">64K"];
    /// Per size: copies, bytes, ns.
    static BY_SIZE: [[AtomicU64; 3]; 5] = [const { [const { AtomicU64::new(0) }; 3] }; 5];
    /// Sampled: copies, bytes, ns of the first copy, ns of the second.
    static SAMPLED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
    static CALLS: AtomicU64 = AtomicU64::new(0);

    thread_local! {
        static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    pub(super) fn note(src: *const u8, len: usize, ns: u64) {
        let i = SIZES.iter().position(|&s| len <= s).unwrap_or(4);
        BY_SIZE[i][0].fetch_add(1, Relaxed);
        BY_SIZE[i][1].fetch_add(len as u64, Relaxed);
        BY_SIZE[i][2].fetch_add(ns, Relaxed);
        // (Big ones, past 64 KiB, are each sampled: some hundred a frame.)
        if CALLS.fetch_add(1, Relaxed) % 32 == 0 && len <= 16 << 20 {
            SCRATCH.with(|s| {
                let mut s = s.borrow_mut();
                if s.len() < len {
                    s.resize(len.max(64 << 10), 0);
                }
                let began = std::time::Instant::now();
                // SAFETY: the scratch holds `len` bytes; a failed read leaves it as it was.
                unsafe { crate::safecopy::copy(s.as_mut_ptr(), src, len) };
                let again = began.elapsed().as_nanos() as u64;
                let k = if len > 64 << 10 { 4 } else { 0 };
                SAMPLED[k].fetch_add(1, Relaxed);
                SAMPLED[k + 1].fetch_add(len as u64, Relaxed);
                SAMPLED[k + 2].fetch_add(ns, Relaxed);
                SAMPLED[k + 3].fetch_add(again, Relaxed);
            });
        }
    }

    pub(crate) fn report(frames: f64) {
        let take = |a: &AtomicU64| a.swap(0, Relaxed) as f64;
        let sizes: Vec<String> = (0..5)
            .map(|i| {
                let (n, b, ns) = (take(&BY_SIZE[i][0]), take(&BY_SIZE[i][1]), take(&BY_SIZE[i][2]));
                format!(
                    "{}: {:.0} copies {:.1} MB {:.2} ms ({:.2} us each, {:.1} GB/s)",
                    NAMES[i],
                    n / frames,
                    b / 1e6 / frames,
                    ns / 1e6 / frames,
                    ns / 1e3 / n.max(1.0),
                    b / ns.max(1.0)
                )
            })
            .collect();
        let (bn, bb, bfirst, bagain) = (take(&SAMPLED[4]), take(&SAMPLED[5]), take(&SAMPLED[6]), take(&SAMPLED[7]));
        tracing::info!(
            "  the heap feed's big copies sampled (BTA): {:.0}, first {:.1} us each ({:.1} GB/s), the same again at              once {:.1} us ({:.1} GB/s)",
            bn,
            bfirst / 1e3 / bn.max(1.0),
            bb / bfirst.max(1.0),
            bagain / 1e3 / bn.max(1.0),
            bb / bagain.max(1.0)
        );
        let (n, b, first, again) = (take(&SAMPLED[0]), take(&SAMPLED[1]), take(&SAMPLED[2]), take(&SAMPLED[3]));
        tracing::info!(
            "  the heap feed's copies per frame (BTA): {}; sampled {:.0}: first {:.2} us each ({:.1} GB/s), the same              again at once {:.2} us ({:.1} GB/s)",
            sizes.join("; "),
            n,
            first / 1e3 / n.max(1.0),
            b / first.max(1.0),
            again / 1e3 / n.max(1.0),
            b / again.max(1.0)
        );
    }
}

/// BTA (2026-12-06): `LEONIDA_FED_DIFF=<KiB>`: a statement this big or bigger is compared, 4 KiB at a time, with
/// what was sent of those bytes before (a mirror of the heap as sent, kept on the CPU), and only the blocks that
/// differ are put; every put writes the mirror. A block is compared only once the mirror holds it whole (put
/// whole before); until then it is put. 0 (the default): every statement put whole, no mirror.
pub(crate) fn put_maybe_diffed(at: usize, src: usize, len: usize) -> bool {
    let from = diff::from();
    if from == 0 {
        return put(at, src, len);
    }
    if !started() {
        return false;
    }
    if len < from {
        diff::wrote(at, src, len);
        return put(at, src, len);
    }
    diff::put_changed(at, src, len)
}

mod diff {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    const BLOCK: usize = 4 << 10;
    const HEAP: usize = 0xae0_0000;

    pub(super) fn from() -> usize {
        static FROM: OnceLock<usize> = OnceLock::new();
        *FROM.get_or_init(|| {
            std::env::var("LEONIDA_FED_DIFF").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) << 10
        })
    }

    struct Mirror {
        bytes: *mut u8,
        /// A bit per block: the mirror holds what was last put there, whole.
        whole: Vec<AtomicU64>,
    }
    // SAFETY: plain memory, written by title threads as they put (a race leaves a block's bytes mixed: the
    // check in `report` would show it).
    unsafe impl Send for Mirror {}
    unsafe impl Sync for Mirror {}

    fn mirror() -> &'static Mirror {
        static M: OnceLock<Mirror> = OnceLock::new();
        M.get_or_init(|| {
            let mut v = vec![0u8; HEAP].into_boxed_slice();
            let bytes = v.as_mut_ptr();
            std::mem::forget(v);
            Mirror { bytes, whole: (0..HEAP / BLOCK / 64 + 1).map(|_| AtomicU64::new(0)).collect() }
        })
    }

    /// Counted since the line before: statements diffed, their bytes, blocks compared, blocks unchanged, bytes
    /// put of them, ns diffing.
    pub(super) static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

    fn is_whole(m: &Mirror, b: usize) -> bool {
        m.whole[b / 64].load(Relaxed) >> (b % 64) & 1 != 0
    }
    fn set_whole(m: &Mirror, b: usize) {
        m.whole[b / 64].fetch_or(1 << (b % 64), Relaxed);
    }

    /// `[at, at + len)` of the heap is being put from `src`: into the mirror (blocks it covers whole are whole).
    pub(super) fn wrote(at: usize, src: usize, len: usize) {
        if at + len > HEAP {
            return;
        }
        let m = mirror();
        // SAFETY: inside the mirror; the source is the title's statement, read as `put` reads it.
        unsafe { crate::host::copy_mapped(m.bytes.add(at), src as *const u8, len, false) };
        let (first, end) = (at.div_ceil(BLOCK), (at + len) / BLOCK);
        for b in first..end {
            set_whole(m, b);
        }
    }

    /// A big statement: its blocks that differ from the mirror (or that the mirror does not hold whole) are
    /// put, runs of them as one piece, and written into the mirror.
    pub(super) fn put_changed(at: usize, src: usize, len: usize) -> bool {
        if at + len > HEAP {
            return super::put(at, src, len);
        }
        let began = std::time::Instant::now();
        let m = mirror();
        let end = at + len;
        let (mut compared, mut same, mut put_bytes) = (0u64, 0u64, 0u64);
        let mut run: Option<usize> = None;
        let mut ok = true;
        let mut flush = |a: usize, b: usize, put_bytes: &mut u64| {
            *put_bytes += (b - a) as u64;
            ok &= super::put(a, src + (a - at), b - a);
            wrote(a, src + (a - at), b - a);
        };
        let mut x = at;
        while x < end {
            let next = ((x / BLOCK) + 1) * BLOCK;
            let y = next.min(end);
            let b = x / BLOCK;
            let changed = if x % BLOCK == 0 && y - x == BLOCK && is_whole(m, b) {
                compared += 1;
                // SAFETY: inside the mirror; the title's statement, readable (a failed read counts as changed).
                let mirror = unsafe { std::slice::from_raw_parts(m.bytes.add(x), BLOCK) };
                let mut now = [0u8; BLOCK];
                let read = crate::host::read_into((src + (x - at)) as *const u8, &mut now);
                let differ = !read || now[..] != mirror[..];
                if !differ {
                    same += 1;
                }
                differ
            } else {
                true
            };
            match (changed, run) {
                (true, None) => run = Some(x),
                (false, Some(a)) => {
                    flush(a, x, &mut put_bytes);
                    run = None;
                }
                _ => {}
            }
            x = y;
        }
        if let Some(a) = run {
            flush(a, end, &mut put_bytes);
        }
        COUNTS[0].fetch_add(1, Relaxed);
        COUNTS[1].fetch_add(len as u64, Relaxed);
        COUNTS[2].fetch_add(compared, Relaxed);
        COUNTS[3].fetch_add(same, Relaxed);
        COUNTS[4].fetch_add(put_bytes, Relaxed);
        COUNTS[5].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
        ok
    }

    pub(super) fn line() -> String {
        let c: Vec<u64> = COUNTS.iter().map(|a| a.swap(0, Relaxed)).collect();
        format!(
            "; diffed (LEONIDA_FED_DIFF): {} statements {:.1} MB, {} blocks compared, {} unchanged, {:.1} MB put,              {:.1} ms",
            c[0],
            c[1] as f64 / 1e6,
            c[2],
            c[3],
            c[4] as f64 / 1e6,
            c[5] as f64 / 1e6
        )
    }
}
