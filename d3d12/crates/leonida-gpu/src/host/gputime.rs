//! BTA (8 Dec 2026): the title's GPU timestamps from the card's own clock
//! (`LEONIDA_REAL_GPU_TIME=1`, the launcher's switch, or a switch of `LEONIDA_AB`; on by default on 9 Dec 2026 only).
//!
//! Without it every timestamp the title asks for is the CPU's time when the
//! frame's last submission has landed, so each start/end pair it reads says
//! the GPU took no time at all, and its dynamic resolution, fed by them,
//! always sees headroom. With it each one is a timestamp query on the host
//! list at the place the title put it, resolved there into a mapped read-back
//! ring, and turned into the title's clock ([`crate::queue::title_now`]) by
//! the queue's clock calibration when the list has run: the pairs read the
//! card's real time, as on the console. Copy lists (no timestamps on that
//! queue's heap type) keep the old value.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;

use super::{Host, HostList};

/// Timestamps in the ring: a few thousand frames' worth, read long before a
/// slot comes round again.
const SLOTS: u32 = 16384;

struct Ring {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    /// The mapped read-back buffer, a u64 a slot.
    data: usize,
    /// Card ticks per second.
    per_s: f64,
}

// SAFETY: free-threaded D3D12 objects and a mapping read at whole words.
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

static RING: OnceLock<Option<Ring>> = OnceLock::new();
static NEXT: AtomicU32 = AtomicU32::new(0);
/// The title's timestamp queries stamped on the card: (its heap, index) to slot.
static MARKED: Mutex<Option<HashMap<(usize, u32), u32>>> = Mutex::new(None);
/// When last calibrated, and title ticks = card ticks * k + offset.
static CAL: Mutex<Option<(Instant, f64, f64)>> = Mutex::new(None);

/// Whether the title's timestamps come from the card now.
pub(crate) fn on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_REAL_GPU_TIME") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_REAL_GPU_TIME").is_some_and(|v| v == "1"))
}

fn ring() -> Option<&'static Ring> {
    RING.get_or_init(|| {
        let host = super::host()?;
        host.make_time_ring()
            .inspect(|_| tracing::info!("the title's GPU timestamps: from the card's clock (LEONIDA_REAL_GPU_TIME)"))
            .inspect_err(|e| tracing::warn!(error = %e, "no card timestamps for the title; its old values stay"))
            .ok()
    })
    .as_ref()
}

impl Host {
    fn make_time_ring(&self) -> windows::core::Result<Ring> {
        // SAFETY: plain object creation and a persistent read-back mapping.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            self.device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: SLOTS, NodeMask: 0 },
                &mut heap,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let back = self.read_back_buffer(8 * u64::from(SLOTS)).ok_or_else(windows::core::Error::empty)?;
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data))?;
            std::ptr::write_bytes(data.cast::<u8>(), 0, 8 * SLOTS as usize);
            Ok(Ring { heap, back, data: data as usize, per_s: self.queue.GetTimestampFrequency()? as f64 })
        }
    }
}

/// A card timestamp recorded on `list` here: its slot, if it can have one.
pub(crate) fn stamp(list: &HostList) -> Option<u32> {
    let ring = ring()?;
    // SAFETY: a list being recorded by this thread.
    unsafe {
        if list.list.GetType() == D3D12_COMMAND_LIST_TYPE_COPY {
            return None;
        }
        let slot = NEXT.fetch_add(1, Relaxed) % SLOTS;
        (ring.data as *mut u64).add(slot as usize).write_volatile(0);
        list.list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, slot);
        list.list.ResolveQueryData(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, slot, 1, &ring.back, u64::from(slot) * 8);
        Some(slot)
    }
}

/// The title's `EndQuery(heap, TIMESTAMP, index)` on `list`.
pub(crate) fn mark(list: Option<&HostList>, heap: usize, index: u32) {
    let mut marked = MARKED.lock().unwrap_or_else(|e| e.into_inner());
    let map = marked.get_or_insert_with(HashMap::new);
    match list.filter(|_| on()).and_then(stamp) {
        Some(slot) => {
            map.insert((heap, index), slot);
        }
        None => {
            map.remove(&(heap, index));
        }
    }
}

/// The slot of the title's timestamp query, taken when it is resolved.
pub(crate) fn marked(heap: usize, index: u32) -> Option<u32> {
    MARKED.lock().unwrap_or_else(|e| e.into_inner()).as_mut()?.remove(&(heap, index))
}

/// The card's time at `slot` in the title's clock, once its list has run.
pub(crate) fn title_ticks(slot: u32) -> Option<u64> {
    let ring = ring()?;
    // SAFETY: inside the mapping; the card writes whole words.
    let card = unsafe { (ring.data as *const u64).add(slot as usize).read_volatile() };
    if card == 0 {
        FELL_BACK.fetch_add(1, Relaxed);
        return None;
    }
    let (k, offset) = calibration(ring)?;
    WRITTEN.fetch_add(1, Relaxed);
    Some((card as f64 * k + offset).max(1.0) as u64)
}

fn calibration(ring: &Ring) -> Option<(f64, f64)> {
    let mut cal = CAL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, k, offset)) = *cal
        && at.elapsed().as_secs_f64() < 1.0
    {
        return Some((k, offset));
    }
    let host = super::host()?;
    let (mut card, mut cpu) = (0u64, 0u64);
    // SAFETY: valid out pointers.
    unsafe { host.queue.GetClockCalibration(&mut card, &mut cpu).ok()? };
    let title_now = crate::queue::title_now() as f64;
    let (mut qpc, mut qpf) = (0i64, 0i64);
    // SAFETY: valid out pointers.
    unsafe {
        windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut qpc);
        windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut qpf);
    }
    let per_tick = crate::queue::TIMESTAMP_FREQUENCY as f64;
    let k = per_tick / ring.per_s;
    // The calibration's CPU moment in the title's clock, then the card's ticks from there.
    let offset = title_now + (cpu as f64 - qpc as f64) * per_tick / qpf as f64 - card as f64 * k;
    *cal = Some((Instant::now(), k, offset));
    Some((k, offset))
}

static WRITTEN: AtomicU64 = AtomicU64::new(0);
static FELL_BACK: AtomicU64 = AtomicU64::new(0);
/// The pairs the title reads (start in the second eight of 16 bytes, end in
/// the first): how many were whole and their summed length in ticks.
static PAIRS: Mutex<(u64, u64, Option<HashMap<usize, [u64; 2]>>)> = Mutex::new((0, 0, None));

/// The title's timestamp at `at` got `value` (diagnostics: the pair's length).
pub(crate) fn wrote(at: usize, value: u64) {
    let mut p = PAIRS.lock().unwrap_or_else(|e| e.into_inner());
    let map = p.2.get_or_insert_with(HashMap::new);
    let pair = map.entry(at & !15).or_insert([0, 0]);
    pair[usize::from(at & 8 != 0)] = value;
    let [end, start] = *pair;
    if end != 0 && start != 0 {
        map.remove(&(at & !15));
        if end >= start && end - start < crate::queue::TIMESTAMP_FREQUENCY {
            p.0 += 1;
            p.1 += end - start;
        }
    }
}

/// Scene viewport heights (16:9 ones) since the last line, with how often.
static HEIGHTS: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());

/// A viewport the title set: 16:9 ones tell the height it draws its scene at.
pub(crate) fn viewport(width: u32, height: u32) {
    if height < 360 || (width * 9).abs_diff(height * 16) > 32 {
        return;
    }
    let mut h = HEIGHTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, n)) = h.iter_mut().find(|(v, _)| *v == height) {
        *n += 1;
    } else if h.len() < 64 {
        h.push((height, 1));
    }
}

/// For the frame-rate line.
pub(super) fn line(frames: f64) {
    let (written, fell) = (WRITTEN.swap(0, Relaxed), FELL_BACK.swap(0, Relaxed));
    let (pairs, ticks) = {
        let mut p = PAIRS.lock().unwrap_or_else(|e| e.into_inner());
        let r = (p.0, p.1);
        (p.0, p.1) = (0, 0);
        r
    };
    let mut heights = std::mem::take(&mut *HEIGHTS.lock().unwrap_or_else(|e| e.into_inner()));
    heights.sort_by(|a, b| b.1.cmp(&a.1));
    let total: u64 = heights.iter().map(|h| h.1).sum::<u64>().max(1);
    let top: Vec<String> =
        heights.iter().take(4).map(|(h, n)| format!("{h} ({:.0}%)", 100.0 * *n as f64 / total as f64)).collect();
    tracing::info!(
        "title GPU time: real {} ({:.1} card stamps/frame, {:.1} fell back), its pairs read {:.2} ms avg ({:.1}/frame); 16:9 viewport heights {}",
        if on() { "on" } else { "off" },
        written as f64 / frames,
        fell as f64 / frames,
        if pairs > 0 { ticks as f64 / pairs as f64 * 1000.0 / crate::queue::TIMESTAMP_FREQUENCY as f64 } else { 0.0 },
        pairs as f64 / frames,
        top.join(", ")
    );
}
