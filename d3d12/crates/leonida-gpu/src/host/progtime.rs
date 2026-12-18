//! BTA diagnostics (12 Dec 2026): the card's time in each compute program
//! (`LEONIDA_PROGRAM_TIMES=1`). A timestamp before and after each of the
//! title's dispatches (direct and indirect), summed by the program's hash and
//! logged every 15 s, the costliest first: which programs a hand-written
//! replacement could make cheaper is a question of where the card's time goes.
//! Dispatches that overlap on the card share their time: the sum is a guide.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

use super::{Host, HostList};

const SLOTS: u32 = 1 << 20;

struct Ring {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    data: usize,
    per_s: f64,
}

// SAFETY: free-threaded D3D12 objects and a mapping read at whole words.
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

static RING: OnceLock<Option<Ring>> = OnceLock::new();
static NEXT: AtomicU32 = AtomicU32::new(0);
/// Stamped pairs not read yet: start slot, end slot, program.
static PENDING: Mutex<Vec<(u32, u32, &'static str)>> = Mutex::new(Vec::new());
/// Per program: ticks and dispatches in this window; frames in it.
static SUMS: Mutex<(Option<HashMap<&'static str, (u64, u64)>>, f64, u32)> = Mutex::new((None, 0.0, 0));
/// Program hashes, kept for good (a few thousand).
static NAMES: Mutex<Option<HashMap<String, &'static str>>> = Mutex::new(None);

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_PROGRAM_TIMES").is_some_and(|v| v == "1"))
}

fn ring() -> Option<&'static Ring> {
    RING.get_or_init(|| {
        let host = super::host()?;
        host.make_program_ring()
            .inspect(|_| tracing::info!("compute program card times: on (LEONIDA_PROGRAM_TIMES)"))
            .inspect_err(|e| tracing::warn!(error = %e, "no compute program card times"))
            .ok()
    })
    .as_ref()
}

impl Host {
    fn make_program_ring(&self) -> windows::core::Result<Ring> {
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

/// On unless `LEONIDA_PROGRAM_TIMES_LATE=0` (BTA 18 Dec; measured: ZeroOperation 6.5 -> 3.1 us): a dispatch's start stamp is resolved with its end
/// stamp, after the dispatch, so that no read-back copy lies inside the interval timed (the
/// ~7 us each that small programs showed may be that copy).
fn late() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_PROGRAM_TIMES_LATE").is_none_or(|v| v != "0"))
}

fn stamp(list: &HostList) -> Option<u32> {
    stamp_as(list, true)
}

fn stamp_as(list: &HostList, resolved: bool) -> Option<u32> {
    let ring = ring()?;
    // SAFETY: a list being recorded by this thread.
    unsafe {
        if list.list.GetType() == D3D12_COMMAND_LIST_TYPE_COPY {
            return None;
        }
        let slot = NEXT.fetch_add(1, Relaxed) % SLOTS;
        (ring.data as *mut u64).add(slot as usize).write_volatile(0);
        list.list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, slot);
        if resolved {
            list.list.ResolveQueryData(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, slot, 1, &ring.back, u64::from(slot) * 8);
        }
        Some(slot)
    }
}

/// Before a dispatch of a compute program.
pub(crate) fn begin(list: &HostList) -> Option<u32> {
    if !on() {
        return None;
    }
    stamp_as(list, !late())
}

/// After it: `start` from [`begin`].
pub(crate) fn end(list: &HostList, start: Option<u32>, hash: &str) {
    let Some(start) = start else { return };
    let Some(end) = stamp(list) else { return };
    if late()
        && let Some(ring) = RING.get().and_then(Option::as_ref)
    {
        // SAFETY: a list being recorded by this thread.
        unsafe { list.list.ResolveQueryData(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, start, 1, &ring.back, u64::from(start) * 8) };
    }
    let name = {
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        let names = names.get_or_insert_with(HashMap::new);
        match names.get(hash) {
            Some(n) => *n,
            None => {
                let n: &'static str = Box::leak(hash.to_owned().into_boxed_str());
                names.insert(hash.to_owned(), n);
                n
            }
        }
    };
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((start, end, name));
}

/// With the frame line: read what has run, log every 15 s.
pub(super) fn line(frames: f64) {
    build_line(frames);
    pass_line(frames);
    if !on() {
        return;
    }
    let Some(ring) = RING.get().and_then(Option::as_ref) else { return };
    let read = |slot: u32| -> u64 {
        // SAFETY: inside the mapping; the card writes whole words.
        unsafe { (ring.data as *const u64).add(slot as usize).read_volatile() }
    };
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    let mut keep = Vec::new();
    let mut sums = SUMS.lock().unwrap_or_else(|e| e.into_inner());
    let map = sums.0.get_or_insert_with(HashMap::new);
    let mut lost = 0u64;
    for (a, b, name) in pending {
        let (ta, tb) = (read(a), read(b));
        if ta != 0 && tb != 0 {
            let e = map.entry(name).or_insert((0, 0));
            e.0 += tb.saturating_sub(ta).min(ring.per_s as u64);
            e.1 += 1;
        } else if keep.len() < 400_000 {
            keep.push((a, b, name));
        } else {
            lost += 1;
        }
    }
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).extend(keep);
    sums.1 += frames;
    sums.2 += 1;
    if sums.2 < 15 {
        return;
    }
    let f = sums.1.max(1.0);
    let mut all: Vec<(&'static str, u64, u64)> =
        sums.0.take().unwrap_or_default().into_iter().map(|(k, (t, n))| (k, t, n)).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1));
    let ms = |t: u64| t as f64 * 1000.0 / ring.per_s / f;
    let total: f64 = all.iter().map(|x| ms(x.1)).sum();
    let mut top: Vec<String> =
        all.iter().take(top_n()).map(|(k, t, n)| format!("{k} {:.3} ms {:.1}/f", ms(*t), *n as f64 / f)).collect();
    // BTA (15 Dec 2026): the programs past those listed, as one figure.
    if let Some((programs, t, n)) = rest(&all, top_n()) {
        top.push(format!("rest ({programs} programs) {:.3} ms {:.1}/f", ms(t), n as f64 / f));
    }
    tracing::info!(
        "compute program card times over {f:.0} frames: {total:.2} ms/frame in {} programs ({lost} pairs lost): {}",
        all.len(),
        top.join("; ")
    );
    sums.1 = 0.0;
    sums.2 = 0;
}

/// How many programs the summary line lists (`LEONIDA_PROGRAM_TIMES_TOP`, default 60).
fn top_n() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| std::env::var("LEONIDA_PROGRAM_TIMES_TOP").ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(60))
}

/// The programs past the first `listed` of `all` (name, ticks, dispatches): how many, their ticks and dispatches.
fn rest(all: &[(&'static str, u64, u64)], listed: usize) -> Option<(usize, u64, u64)> {
    let past = all.get(listed..).filter(|p| !p.is_empty())?;
    Some((past.len(), past.iter().map(|x| x.1).sum(), past.iter().map(|x| x.2).sum()))
}

/// BTA diagnostics (15 Dec 2026), `LEONIDA_RT_BUILD_TIMES=1` (diagnostics builds; off otherwise): the card's time
/// in the ray tracing structures' steps, by timestamps before and after each as for the programs above: bottom
/// level builds, their updates, top level builds, the passes that decode geometry, copies of triangles (corners into
/// the pool) and the passes that translate instances. Steps
/// that overlap on the card share their time: a guide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Bottom,
    Update,
    Top,
    Decode,
    Copy,
    Instances,
}

const STEPS: [&str; 6] =
    ["bottom level builds", "bottom level updates", "top level builds", "decode passes", "triangle copies", "instance passes"];
/// Stamped pairs of steps not read yet: start slot, end slot, step.
static BUILD_PENDING: Mutex<Vec<(u32, u32, u8)>> = Mutex::new(Vec::new());
/// Per step: ticks and count since the last line.
static BUILD_SUMS: Mutex<[(u64, u64); 6]> = Mutex::new([(0, 0); 6]);

pub(crate) fn build_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cfg!(feature = "diagnostics") && std::env::var_os("LEONIDA_RT_BUILD_TIMES").is_some_and(|v| v == "1"))
}

/// Before a step of the structures' on `list`.
pub(crate) fn build_begin(list: &HostList) -> Option<u32> {
    if !build_on() {
        return None;
    }
    stamp(list)
}

/// After it: `start` from [`build_begin`].
pub(crate) fn build_end(list: &HostList, start: Option<u32>, step: Step) {
    let Some(start) = start else { return };
    let Some(end) = stamp(list) else { return };
    BUILD_PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((start, end, step as u8));
}

/// What a line says of `sums` (ticks, count per step) over `frames` frames at `per_s` ticks a second.
fn build_text(sums: &[(u64, u64); 6], frames: f64, per_s: f64) -> String {
    let f = frames.max(1.0);
    let parts: Vec<String> = STEPS
        .iter()
        .zip(sums)
        .map(|(name, (t, n))| format!("{name} {:.1} in {:.3} ms", *n as f64 / f, *t as f64 * 1000.0 / per_s / f))
        .collect();
    let total: f64 = sums.iter().map(|x| x.0 as f64 * 1000.0 / per_s / f).sum();
    format!("{total:.3} ms in all: {}", parts.join(", "))
}

fn build_line(frames: f64) {
    if !build_on() {
        return;
    }
    let Some(ring) = RING.get().and_then(Option::as_ref) else { return };
    let read = |slot: u32| -> u64 {
        // SAFETY: inside the mapping; the card writes whole words.
        unsafe { (ring.data as *const u64).add(slot as usize).read_volatile() }
    };
    let pending = std::mem::take(&mut *BUILD_PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    let mut keep = Vec::new();
    let mut sums = BUILD_SUMS.lock().unwrap_or_else(|e| e.into_inner());
    for (a, b, step) in pending {
        let (ta, tb) = (read(a), read(b));
        if ta != 0 && tb != 0 {
            let s = &mut sums[usize::from(step) % 6];
            s.0 += tb.saturating_sub(ta).min(ring.per_s as u64);
            s.1 += 1;
        } else if keep.len() < 100_000 {
            keep.push((a, b, step));
        }
    }
    BUILD_PENDING.lock().unwrap_or_else(|e| e.into_inner()).extend(keep);
    let taken = std::mem::take(&mut *sums);
    if taken.iter().all(|x| x.1 == 0) {
        return;
    }
    tracing::info!(
        "ray tracing structure steps on the card per frame (LEONIDA_RT_BUILD_TIMES): {}",
        build_text(&taken, frames, ring.per_s)
    );
}

/// BTA diagnostics (15 Dec 2026), `LEONIDA_GRAPHICS_TIMES=1` (off otherwise): the card's time by pass. A stamp
/// where a host list sets new render targets and one where it closes: the time between two is the pass's, with
/// everything the list does in it (its draws, and any dispatches and copies recorded between them: with
/// `LEONIDA_PROGRAM_TIMES=1` too, the programs' line says how much of it is compute). A list's work before its
/// first targets is not counted. Lists run one after another on the queue, so the passes' times add up. Summed by
/// the targets' count and size, logged every 15 lines, the costliest 30 and the rest.
pub(crate) fn passes_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_GRAPHICS_TIMES").is_some_and(|v| v == "1"))
}

/// The pass open on each list (by the host list's address): its first stamp and its name.
static PASS_OPEN: Mutex<Option<HashMap<usize, (u32, &'static str)>>> = Mutex::new(None);
static PASS_PENDING: Mutex<Vec<(u32, u32, &'static str)>> = Mutex::new(Vec::new());
/// Per pass: ticks and times begun in this window; frames in it; lines in it.
static PASS_SUMS: Mutex<(Option<HashMap<&'static str, (u64, u64)>>, f64, u32)> = Mutex::new((None, 0.0, 0));

fn kept_name(name: &str) -> &'static str {
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let names = names.get_or_insert_with(HashMap::new);
    match names.get(name) {
        Some(n) => n,
        None => {
            let n: &'static str = Box::leak(name.to_owned().into_boxed_str());
            names.insert(name.to_owned(), n);
            n
        }
    }
}

fn list_key(list: &HostList) -> usize {
    windows::core::Interface::as_raw(&list.list) as usize
}

/// `list` has just set the render targets of the pass `name`: the pass before it on the list ends here.
pub(crate) fn pass(list: &HostList, name: &str) {
    if !passes_on() {
        return;
    }
    let Some(at) = stamp(list) else { return };
    let name = kept_name(name);
    let before = PASS_OPEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(list_key(list), (at, name));
    if let Some((start, was)) = before {
        PASS_PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((start, at, was));
    }
}

/// `list` is about to be closed: its open pass ends here.
pub(crate) fn pass_end(list: &HostList) {
    if !passes_on() {
        return;
    }
    let open = PASS_OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(&list_key(list)));
    if let Some((start, name)) = open
        && let Some(end) = stamp(list)
    {
        PASS_PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((start, end, name));
    }
}

/// `list` is reset: a pass left open on it (a list never closed) is dropped.
pub(crate) fn pass_forget(list: &HostList) {
    if !passes_on() {
        return;
    }
    if let Some(m) = PASS_OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(&list_key(list));
    }
}

fn pass_line(frames: f64) {
    if !passes_on() {
        return;
    }
    let Some(ring) = RING.get().and_then(Option::as_ref) else { return };
    let read = |slot: u32| -> u64 {
        // SAFETY: inside the mapping; the card writes whole words.
        unsafe { (ring.data as *const u64).add(slot as usize).read_volatile() }
    };
    let pending = std::mem::take(&mut *PASS_PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    let mut keep = Vec::new();
    let mut sums = PASS_SUMS.lock().unwrap_or_else(|e| e.into_inner());
    let map = sums.0.get_or_insert_with(HashMap::new);
    for (a, b, name) in pending {
        let (ta, tb) = (read(a), read(b));
        if ta != 0 && tb != 0 {
            let e = map.entry(name).or_insert((0, 0));
            e.0 += tb.saturating_sub(ta).min(ring.per_s as u64);
            e.1 += 1;
        } else if keep.len() < 100_000 {
            keep.push((a, b, name));
        }
    }
    PASS_PENDING.lock().unwrap_or_else(|e| e.into_inner()).extend(keep);
    sums.1 += frames;
    sums.2 += 1;
    if sums.2 < 15 {
        return;
    }
    let f = sums.1.max(1.0);
    let mut all: Vec<(&'static str, u64, u64)> =
        sums.0.take().unwrap_or_default().into_iter().map(|(k, (t, n))| (k, t, n)).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1));
    let ms = |t: u64| t as f64 * 1000.0 / ring.per_s / f;
    let total: f64 = all.iter().map(|x| ms(x.1)).sum();
    let mut top: Vec<String> = all.iter().take(30).map(|(k, t, n)| format!("{k} {:.3} ms {:.1}/f", ms(*t), *n as f64 / f)).collect();
    if let Some((passes, t, n)) = rest(&all, 30) {
        top.push(format!("rest ({passes} kinds) {:.3} ms {:.1}/f", ms(t), n as f64 / f));
    }
    tracing::info!(
        "card times by pass over {f:.0} frames (LEONIDA_GRAPHICS_TIMES; a pass: from its targets set to the next or the list's close, \
         dispatches in it included): {total:.2} ms/frame in {} kinds of pass: {}",
        all.len(),
        top.join("; ")
    );
    sums.1 = 0.0;
    sums.2 = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_is_what_lies_past_the_programs_listed() {
        let all = [("a", 50, 5), ("b", 30, 3), ("c", 20, 2), ("d", 10, 1)];
        assert_eq!(rest(&all, 2), Some((2, 30, 3)));
        assert_eq!(rest(&all, 4), None);
        assert_eq!(rest(&all, 60), None);
    }

    #[test]
    fn a_build_line_gives_each_step_per_frame() {
        let sums = [(1000, 20), (0, 0), (500, 10), (0, 0), (250, 100), (0, 0)];
        let text = build_text(&sums, 10.0, 1_000_000.0);
        assert!(text.starts_with("0.175 ms in all: bottom level builds 2.0 in 0.100 ms, bottom level updates 0.0 in 0.000 ms"), "{text}");
        assert!(text.ends_with("top level builds 1.0 in 0.050 ms, decode passes 0.0 in 0.000 ms, triangle copies 10.0 in 0.025 ms, instance passes 0.0 in 0.000 ms"), "{text}");
        assert_eq!(Step::Instances as usize, STEPS.len() - 1);
    }
}
