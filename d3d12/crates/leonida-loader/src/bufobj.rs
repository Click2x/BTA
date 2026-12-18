//! BTA (2026-12-06): a census of the title's buffer objects, before feeding them the way the heap is fed
//! (`LEONIDA_BUFOBJ_CENSUS=<file>`, 1.0.2.1 only; counts and a list, it changes nothing).
//!
//! The method is larp's (`larp_gpu::bufobj`, `wcheap`; credit larp/CNF): a buffer object the CPU writes goes up
//! whole when a write lock on it closes, and nothing watches it. Before building that here this module asks
//! whether those objects are the ranges our refreshes spend their time on (the 1-16 MB class, 61% of them on
//! 6 Dec). Three wrapper detours, each calling the title's function as it was:
//!
//! - `gbuf_create_resource(buf, init) -> byte` (title+0x6DC20): on true, the buffer (`rage_gpu_buffer`: +8 the
//!   count, +0xC the stride in the low 12 bits, +0xE the bind, +0x10 mem_flags, +0x18 the memory) is noted.
//! - `gbuf_release_parts(parts)` (title+0x4FAFE10): +0x18 the memory the buffer owned; its entry goes.
//! - `tex_unlock(lock)` (title+0x4E8ABE0): the lock (`rage_tex_lock`: +0 the pointer, +0x18 the size, +0x30 the
//!   resource, +0x3C the mode: 1 read, 2 write, 3 read-write, 4 discard, 5 no-overwrite) closes a write window.
//!
//! Every 10 s the list is written to the file (one line per object: start, length, bind, mem_flags, write
//! closes, bytes closed) and a line is logged.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(crate) const ENV: &str = "LEONIDA_BUFOBJ_CENSUS";

const CREATE: usize = 0;
const RELEASE: usize = 1;
const UNLOCK: usize = 2;
static ORIGINALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

struct Object {
    len: usize,
    bind: u16,
    flags: u16,
    closes: u64,
    closed_bytes: u64,
}

static OBJECTS: Mutex<BTreeMap<usize, Object>> = Mutex::new(BTreeMap::new());

/// Created, released, unlocks by mode (0..=5, 6 other), unlock bytes by mode, unlocks of no object.
static CREATED: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);
static UNLOCKS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
static UNLOCK_BYTES: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
static UNLOCK_UNKNOWN: AtomicU64 = AtomicU64::new(0);

/// Where the census's events go besides its counts (`leonida_gpu::title_buffer_event`): (memory, len, bind,
/// mem_flags, event: 0 made, 1 let go, 2 a write lock on it closed). 0: nowhere.
static SINK: AtomicUsize = AtomicUsize::new(0);

/// Sets where the census's events go (the app's main).
pub fn set_sink(sink: fn(usize, usize, u16, u16, u8)) {
    SINK.store(sink as usize, Ordering::Release);
}

fn tell(memory: usize, len: usize, bind: u16, flags: u16, event: u8) {
    let sink = SINK.load(Ordering::Acquire);
    if sink != 0 {
        // SAFETY: only `set_sink` stores here, a function of this signature.
        let f: fn(usize, usize, u16, u16, u8) = unsafe { std::mem::transmute(sink) };
        f(memory, len, bind, flags, event);
    }
}

pub(crate) fn asked() -> bool {
    std::env::var_os(ENV).is_some_and(|v| !v.is_empty() && v != "0")
}

fn original(row: usize) -> usize {
    ORIGINALS[row].load(Ordering::Acquire)
}

/// # Safety
/// `at` is readable for `T`.
unsafe fn load<T: Copy>(at: usize) -> T {
    // SAFETY: by the contract.
    unsafe { (at as *const T).read_unaligned() }
}

extern "system" fn creating(buf: usize, init: usize) -> u64 {
    // SAFETY: the function as it was, two arguments.
    let f: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(original(CREATE)) };
    let result = f(buf, init);
    if result & 0xff != 0 && buf != 0 {
        // SAFETY: the buffer the title passed, alive for the call; its header.
        let (count, stride, bind, flags, memory) = unsafe {
            (
                load::<u32>(buf + 8) as usize,
                (load::<u16>(buf + 0xC) & 0xFFF) as usize,
                load::<u16>(buf + 0xE),
                load::<u16>(buf + 0x10),
                load::<u64>(buf + 0x18) as usize,
            )
        };
        let len = count * stride;
        if memory != 0 && len != 0 {
            CREATED.fetch_add(1, Ordering::Relaxed);
            let mut map = OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(memory, Object { len, bind, flags, closes: 0, closed_bytes: 0 });
            drop(map);
            tell(memory, len, bind, flags, 0);
        }
    }
    result
}

extern "system" fn releasing(parts: usize) -> u64 {
    // SAFETY: the function as it was, one argument.
    let f: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(original(RELEASE)) };
    if parts != 0 {
        // SAFETY: the parts record the title passed, alive for the call.
        let memory = unsafe { load::<u64>(parts + 0x18) } as usize;
        let gone = if memory != 0 { OBJECTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&memory) } else { None };
        if let Some(o) = gone {
            RELEASED.fetch_add(1, Ordering::Relaxed);
            tell(memory, o.len, o.bind, o.flags, 1);
        }
    }
    f(parts)
}

extern "system" fn unlocking(lock: usize) -> u64 {
    // SAFETY: the function as it was, one argument.
    let f: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(original(UNLOCK)) };
    if lock != 0 {
        // SAFETY: the lock the title passed, its 64 bytes alive for the call.
        let (ptr, size, mode) =
            unsafe { (load::<u64>(lock) as usize, load::<u32>(lock + 0x18) as usize, load::<u8>(lock + 0x3C)) };
        let m = (mode as usize).min(6);
        UNLOCKS[m].fetch_add(1, Ordering::Relaxed);
        UNLOCK_BYTES[m].fetch_add(size as u64, Ordering::Relaxed);
        if ptr != 0 && mode != 1 {
            let found = {
                let mut map = OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
                match map.range_mut(..=ptr).next_back() {
                    Some((&start, o)) if ptr < start + o.len => {
                        o.closes += 1;
                        o.closed_bytes += size as u64;
                        Some((start, o.len, o.bind, o.flags))
                    }
                    _ => None,
                }
            };
            match found {
                Some((start, len, bind, flags)) => tell(start, len, bind, flags, 2),
                None => {
                    UNLOCK_UNKNOWN.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    f(lock)
}

/// Places the three detours in the image at `base`; returns how many were placed (all or the first ones).
///
/// # Safety
/// `base` is the 1.0.2.1 title image, mapped, and no title code has run.
pub(crate) unsafe fn place(base: usize) -> usize {
    let hooks: [(&str, usize, &[u8], usize, usize); 3] = [
        ("gbuf_release_parts", 0x4FA_FE10, &[0x56, 0x48, 0x83, 0xEC, 0x20], releasing as *const () as usize, RELEASE),
        ("tex_unlock", 0x4E8_ABE0, &[0x49, 0x89, 0xC8, 0x48, 0x8B, 0x49, 0x10], unlocking as *const () as usize, UNLOCK),
        ("gbuf_create_resource", 0x6_DC20, &[0x41, 0x57, 0x41, 0x56, 0x56], creating as *const () as usize, CREATE),
    ];
    let mut placed = 0;
    for (name, rva, entry, hook, row) in hooks {
        // SAFETY: by this function's contract; each hook has its function's signature.
        match unsafe { crate::detour::detour(base + rva, entry, &[], hook, &ORIGINALS[row]) } {
            Ok(()) => placed += 1,
            Err(e) => {
                tracing::warn!(function = name, "{ENV}: not placed: {e}");
                return placed;
            }
        }
    }
    std::thread::Builder::new().name("buffer census".into()).spawn(report).ok();
    placed
}

fn report() {
    let file = std::env::var_os(ENV).unwrap_or_default();
    let mut last = [0u64; 7];
    let mut last_bytes = [0u64; 7];
    loop {
        std::thread::sleep(std::time::Duration::from_secs(10));
        let now: Vec<u64> = UNLOCKS.iter().map(|a| a.load(Ordering::Relaxed)).collect();
        let now_bytes: Vec<u64> = UNLOCK_BYTES.iter().map(|a| a.load(Ordering::Relaxed)).collect();
        let modes: Vec<String> = (0..7)
            .map(|m| {
                format!(
                    "{m}: {:.0}/s {:.2} MB/s",
                    (now[m] - last[m]) as f64 / 10.0,
                    (now_bytes[m] - last_bytes[m]) as f64 / 1e7
                )
            })
            .collect();
        last.copy_from_slice(&now);
        last_bytes.copy_from_slice(&now_bytes);
        let mut text = String::from("start,len,bind,flags,closes,closed_bytes\n");
        let (alive, bytes) = {
            let map = OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
            for (start, o) in map.iter() {
                text.push_str(&format!(
                    "{start:#x},{:#x},{:#x},{:#x},{},{}\n",
                    o.len, o.bind, o.flags, o.closes, o.closed_bytes
                ));
            }
            (map.len(), map.values().map(|o| o.len as u64).sum::<u64>())
        };
        if !file.is_empty() && file != "1" {
            let _ = std::fs::write(&file, text);
        }
        tracing::info!(
            "{ENV}: {alive} buffer objects alive ({:.1} MB); created {}, released {}; unlocks by mode {}; write \
             unlocks of no object {}",
            bytes as f64 / 1e6,
            CREATED.load(Ordering::Relaxed),
            RELEASED.load(Ordering::Relaxed),
            modes.join(", "),
            UNLOCK_UNKNOWN.load(Ordering::Relaxed)
        );
    }
}
