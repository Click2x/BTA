//! Diagnostics: the console's labels of the title's reservations (the protection it asked for and the XMem flags),
//! by address, and per label the bytes our refreshes read into host copies and the bytes fetched back from the card
//! a frame. Which kinds of memory the copying is spent on, for leaving memory the card owns on the card.
//!
//! Release builds keep nothing: [`title_memory_labelled`] returns at once.

#[cfg(all(windows, feature = "diagnostics"))]
use std::collections::BTreeMap;
#[cfg(all(windows, feature = "diagnostics"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(all(windows, feature = "diagnostics"))]
use std::sync::{Mutex, RwLock};

/// Labels told apart, the last one "in no reservation we were told of".
#[cfg(all(windows, feature = "diagnostics"))]
const LABELS: usize = 24;
#[cfg(all(windows, feature = "diagnostics"))]
const NONE: usize = LABELS - 1;

/// Reservations by start: (end, label).
#[cfg(all(windows, feature = "diagnostics"))]
static TABLE: RwLock<BTreeMap<usize, (usize, usize)>> = RwLock::new(BTreeMap::new());
/// The labels seen, (protection, flags), in the order seen.
#[cfg(all(windows, feature = "diagnostics"))]
static NAMES: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());
/// Per label: bytes refreshed, us refreshing, refreshes, bytes fetched back, fetches.
#[cfg(all(windows, feature = "diagnostics"))]
static COUNTS: [[AtomicU64; 5]; LABELS] = [const { [const { AtomicU64::new(0) }; 5] }; LABELS];

/// The title reserved `[at, at + len)` asking for console protection `protect` with XMem flags `flags`.
pub fn title_memory_labelled(at: usize, len: usize, protect: u32, flags: u64) {
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        if at == 0 || len == 0 {
            return;
        }
        let label = {
            let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
            match names.iter().position(|&n| n == (protect, flags)) {
                Some(i) => i,
                None if names.len() < NONE => {
                    names.push((protect, flags));
                    names.len() - 1
                }
                None => NONE,
            }
        };
        let mut table = TABLE.write().unwrap_or_else(|e| e.into_inner());
        // A new reservation over old ones (the old ones were let go): theirs go.
        let over: Vec<usize> = table.range(..at + len).filter(|&(&s, &(e, _))| e > at && s < at + len).map(|(&s, _)| s).collect();
        for s in over {
            table.remove(&s);
        }
        table.insert(at, (at + len, label));
    }
    #[cfg(not(all(windows, feature = "diagnostics")))]
    let _ = (at, len, protect, flags);
}

#[cfg(all(windows, feature = "diagnostics"))]
fn label_of(at: usize) -> usize {
    let table = TABLE.read().unwrap_or_else(|e| e.into_inner());
    match table.range(..=at).next_back() {
        Some((_, &(end, label))) if at < end => label,
        _ => NONE,
    }
}

/// A refresh read `bytes` from title memory at `at` into a host copy, in `us`.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn refreshed(at: usize, bytes: u64, us: u64) {
    let c = &COUNTS[label_of(at)];
    c[0].fetch_add(bytes, Ordering::Relaxed);
    c[1].fetch_add(us, Ordering::Relaxed);
    c[2].fetch_add(1, Ordering::Relaxed);
}

/// `bytes` of a host copy of title memory at `at` were fetched back from the card.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn fetched(at: usize, bytes: u64) {
    let c = &COUNTS[label_of(at)];
    c[3].fetch_add(bytes, Ordering::Relaxed);
    c[4].fetch_add(1, Ordering::Relaxed);
}

/// Refreshes skipped and bytes of shader writes left on the card by [`alias_owned`], since the last line.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) static ALIAS_SKIPPED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Experiment (`LEONIDA_EXP_ALIAS_OWNED=1`, diagnostics; in-run with the A/B file): a host copy wholly in the
/// title's alias pool (the reservation asked for as protection 0x2404 with XMem flags 0x23) is the card's: it is
/// not refreshed from title memory and what shaders write there is not copied back. The rule is larp's
/// (larpcity/larp v1.2.4 `regions.rs`, GPL-3.0): no CPU code of the title reads or writes alias pool bytes, and
/// each copy-back into one resource there marked the pages of every resource sharing them as written.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn alias_owned(at: usize, len: usize) -> bool {
    const SWITCH: &str = "LEONIDA_EXP_ALIAS_OWNED";
    let on = crate::ab::pick(SWITCH).unwrap_or_else(|| {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var(SWITCH).is_ok_and(|v| v.trim() == "1"))
    });
    if !on {
        return false;
    }
    let label = {
        let table = TABLE.read().unwrap_or_else(|e| e.into_inner());
        match table.range(..=at).next_back() {
            Some((_, &(end, label))) if at + len <= end => label,
            _ => return false,
        }
    };
    NAMES.lock().unwrap_or_else(|e| e.into_inner()).get(label) == Some(&(0x2404, 0x23))
}

/// Title buffer objects by memory: (end, whether the card owns it), from the buffer census's events
/// ([`title_buffer_event`]).
#[cfg(all(windows, feature = "diagnostics"))]
static OBJECTS: RwLock<BTreeMap<usize, (usize, bool)>> = RwLock::new(BTreeMap::new());
/// Objects made the card's, made not so, and taken back by a CPU write lock, since the start.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) static OBJECT_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A title buffer object event (`leonida_loader` buffer census, `LEONIDA_BUFOBJ_CENSUS`): `event` 0 made, 1 let
/// go, 2 a write lock on it closed. Made with an unordered-access bind (0x80) or a copy-destination bind (0x104,
/// 0x108) and not a readback buffer (`(mem_flags >> 3) & 2`), it is the card's until the CPU write-locks it (larp's
/// rule for its write-combined heap, larpcity/larp v1.2.4 `wcheap.rs`, GPL-3.0; ring members it leaves out by
/// their maker are left out here by their first write lock instead).
pub fn title_buffer_event(memory: usize, len: usize, bind: u16, flags: u16, event: u8) {
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        let mut objects = OBJECTS.write().unwrap_or_else(|e| e.into_inner());
        match event {
            0 => {
                // 10 Dec: both kinds together drew all skin black. `LEONIDA_EXP_GPU_BUFFERS_KIND` takes one of them:
                // `shader` (unordered access) or `copy` (copy destination).
                static KIND: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
                let (shader, copy) = *KIND.get_or_init(|| match std::env::var("LEONIDA_EXP_GPU_BUFFERS_KIND").as_deref() {
                    Ok("shader") => (true, false),
                    Ok("copy") => (false, true),
                    _ => (true, true),
                });
                let owned = (if bind & 0x80 != 0 { shader } else { copy && (bind == 0x104 || bind == 0x108) })
                    && (flags >> 3) & 2 == 0;
                OBJECT_COUNTS[usize::from(!owned)].fetch_add(1, Ordering::Relaxed);
                objects.insert(memory, (memory + len, owned));
            }
            1 => {
                objects.remove(&memory);
            }
            _ => {
                if let Some(o) = objects.get_mut(&memory).filter(|o| o.1) {
                    o.1 = false;
                    OBJECT_COUNTS[2].fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    #[cfg(not(all(windows, feature = "diagnostics")))]
    let _ = (memory, len, bind, flags, event);
}

/// Experiment (`LEONIDA_EXP_GPU_BUFFERS_OWNED=1`, diagnostics; in-run with the A/B file): a host copy wholly in a
/// title buffer object the card owns ([`title_buffer_event`]) is not refreshed and not copied back.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn gpu_buffer_owned(at: usize, len: usize) -> bool {
    const SWITCH: &str = "LEONIDA_EXP_GPU_BUFFERS_OWNED";
    let on = crate::ab::pick(SWITCH).unwrap_or_else(|| {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var(SWITCH).is_ok_and(|v| v.trim() == "1"))
    });
    if !on {
        return false;
    }
    let objects = OBJECTS.read().unwrap_or_else(|e| e.into_inner());
    matches!(objects.range(..=at).next_back(), Some((_, &(end, true))) if at + len <= end)
}

/// Whether `[at, at + len)` lies in a title buffer object made for shaders to write and not write-locked by the CPU
/// since ([`title_buffer_event`]; none without the buffer census), whatever the experiments are set to.
pub(crate) fn shader_object(at: usize, len: usize) -> bool {
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        let objects = OBJECTS.read().unwrap_or_else(|e| e.into_inner());
        matches!(objects.range(..=at).next_back(), Some((_, &(end, true))) if at + len <= end)
    }
    #[cfg(not(all(windows, feature = "diagnostics")))]
    {
        let _ = (at, len);
        false
    }
}

/// Whether memory the card owns is still brought up to date from title memory (`LEONIDA_EXP_OWNED_REFRESH=1`): only
/// the copy back is left out. What the title's own copies and fills put there (done in title memory) reaches the card;
/// a refresh sends only bytes that changed since the last one, so the card's own writes beside them stay. Without it
/// (10 Dec 2026) the card took 14.5 ms a frame longer in moving play, and copy destinations drew skin black.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn refresh_owned() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LEONIDA_EXP_OWNED_REFRESH").is_ok_and(|v| v.trim() == "1"))
}

/// Either experiment: the alias pool or a buffer object the card owns.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn card_owned(at: usize, len: usize) -> bool {
    alias_owned(at, len) || gpu_buffer_owned(at, len)
}

/// For the log, over `frames` frames.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn line(frames: f64) {
    let frames = frames.max(1.0);
    let names = NAMES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut rows: Vec<(f64, String)> = Vec::new();
    for (i, c) in COUNTS.iter().enumerate() {
        let v = c.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
        if v[0] == 0 && v[3] == 0 {
            continue;
        }
        let name = match names.get(i) {
            Some(&(p, f)) if i != NONE => format!("protection {p:#x} flags {f:#x}"),
            _ => "in no reservation".to_string(),
        };
        rows.push((
            (v[0] + v[3]) as f64,
            format!(
                "{name}: refreshed {:.2} MB {:.2} ms in {:.0}, fetched {:.2} MB in {:.0}",
                v[0] as f64 / 1e6 / frames,
                v[1] as f64 / 1e3 / frames,
                v[2] as f64 / frames,
                v[3] as f64 / 1e6 / frames,
                v[4] as f64 / frames,
            ),
        ));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    let rows: Vec<String> = rows.into_iter().map(|r| r.1).collect();
    tracing::info!("copying per frame by the console's label of the memory: {}", rows.join("; "));
    let skipped = ALIAS_SKIPPED.each_ref().map(|a| a.swap(0, Ordering::Relaxed) as f64 / frames);
    tracing::info!(
        "alias pool and buffers the card owns as the card's (LEONIDA_EXP_ALIAS_OWNED, LEONIDA_EXP_GPU_BUFFERS_OWNED): {:.0} refreshes skipped, {:.2} MB of shader writes left on the card, per frame; buffer objects since the start: {} the card's, {} not, {} taken back by a CPU write lock",
        skipped[0],
        skipped[1] / 1e6,
        OBJECT_COUNTS[0].load(Ordering::Relaxed),
        OBJECT_COUNTS[1].load(Ordering::Relaxed),
        OBJECT_COUNTS[2].load(Ordering::Relaxed),
    );
}
