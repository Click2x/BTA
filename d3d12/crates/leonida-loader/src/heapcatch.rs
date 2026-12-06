//! Who writes what the heap feed's check finds unannounced
//! (`LEONIDA_HEAP_FEED=check` with `LEONIDA_HEAP_FEED_CATCH=1`; off by default).
//!
//! The check (`crate::heapfeed`) hands over a few title addresses whose bytes changed with no announcement
//! ([`pick`]). A thread of ours puts a write breakpoint on each in the CPU's debug registers (four at most,
//! four bytes each) of every thread of the process, again every few seconds for threads made since and for
//! newer addresses. When one fires, a vectored handler of ours notes the instruction after the write and the
//! title-image addresses on the stack above it (callers, most likely), and the thread goes on. Every 10 s the
//! writers are logged by instruction, as offsets in the title image where they lie in it.
//!
//! LOCAL (6 Dec 2026): written for BTA, to find the writer of the record pool's first field that larp's table
//! (and ours) does not hear.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, CONTEXT_DEBUG_REGISTERS_AMD64, EXCEPTION_POINTERS, GetThreadContext,
    SetThreadContext,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT,
    THREAD_SET_CONTEXT, THREAD_SUSPEND_RESUME,
};

const EXCEPTION_SINGLE_STEP: i32 = 0x8000_0004_u32 as i32;
const CONTINUE_EXECUTION: i32 = -1;
const CONTINUE_SEARCH: i32 = 0;

/// The title image's base and a bound of its size, for offsets.
static IMAGE: AtomicUsize = AtomicUsize::new(0);
const IMAGE_BOUND: usize = 0x1000_0000;

/// The addresses to watch (four-byte aligned), newest first.
static WATCH: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Whether the addresses changed since they were last armed.
static FRESH: AtomicBool = AtomicBool::new(false);

/// Per writer (instruction after the write): its address, hits, and up to six title addresses from the stack
/// at its first hit.
const SLOTS: usize = 64;
static HIT_AT: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static HITS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static STACK: [[AtomicU64; 6]; SLOTS] = [const { [const { AtomicU64::new(0) }; 6] }; SLOTS];
/// Per watched slot (Dr0-3): its hits, and what was armed.
static BY_REGISTER: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static ARMED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether any write breakpoint has fired.
pub(crate) fn hit() -> bool {
    HIT_AT[0].load(Ordering::Acquire) != 0
}

pub(crate) fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LEONIDA_HEAP_FEED_CATCH").is_ok_and(|v| v.trim() == "1"))
}

/// Starts the catcher for the title image at `image` (once).
pub(crate) fn start(image: usize) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    IMAGE.store(image, Ordering::Release);
    // SAFETY: a handler of ours, for the process's life; first in line.
    unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
    std::thread::Builder::new().name("heap catch".into()).spawn(run).ok();
    tracing::info!("LEONIDA_HEAP_FEED_CATCH=1: write breakpoints on unannounced heap bytes");
}

/// The check found these addresses changed with no announcement: watched from the next arming (the first
/// four distinct four-byte words).
pub(crate) fn pick(addresses: &[usize]) {
    let mut words: Vec<usize> = Vec::new();
    for &a in addresses {
        let w = a & !3;
        if !words.contains(&w) {
            words.push(w);
        }
        if words.len() == 4 {
            break;
        }
    }
    if words.is_empty() {
        return;
    }
    *WATCH.lock().unwrap_or_else(PoisonError::into_inner) = words;
    FRESH.store(true, Ordering::Release);
}

/// Arms the watched addresses on every thread but this one, every 3 s (new threads, new addresses), and
/// logs the writers every 10 s.
fn run() {
    let mut tick = 0u64;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        tick += 1;
        if FRESH.swap(false, Ordering::AcqRel) || tick % 3 == 0 {
            let words = WATCH.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if !words.is_empty() {
                arm(&words);
            }
        }
        if tick % 10 == 0 {
            report();
        }
    }
}

/// Dr7 for `n` write breakpoints of four bytes: local enable, write only, length 4.
fn dr7(n: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..n {
        v |= 1 << (2 * i);
        v |= 0b01 << (16 + 4 * i);
        v |= 0b11 << (18 + 4 * i);
    }
    v
}

fn arm(words: &[usize]) {
    let n = words.len().min(4);
    for (i, a) in ARMED.iter().enumerate() {
        a.store(words.get(i).copied().unwrap_or(0) as u64, Ordering::Relaxed);
    }
    // SAFETY: a snapshot of the process's threads; each thread opened, suspended for the two context calls
    // (no allocation meanwhile), resumed and closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == INVALID_HANDLE_VALUE {
            return;
        }
        let me = GetCurrentThreadId();
        let process = GetCurrentProcessId();
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snap, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
                let thread =
                    OpenThread(THREAD_GET_CONTEXT | THREAD_SET_CONTEXT | THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    if SuspendThread(thread) != u32::MAX {
                        let mut ctx: CONTEXT = std::mem::zeroed();
                        ctx.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
                        if GetThreadContext(thread, &mut ctx) != 0 {
                            ctx.Dr0 = words.first().copied().unwrap_or(0) as u64;
                            ctx.Dr1 = words.get(1).copied().unwrap_or(0) as u64;
                            ctx.Dr2 = words.get(2).copied().unwrap_or(0) as u64;
                            ctx.Dr3 = words.get(3).copied().unwrap_or(0) as u64;
                            ctx.Dr7 = dr7(n);
                            ctx.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
                            SetThreadContext(thread, &ctx);
                        }
                        ResumeThread(thread);
                    }
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
}

/// A write breakpoint fired: the writer noted, the thread goes on.
unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system's exception record and context for this thread.
    unsafe {
        let record = &*(*info).ExceptionRecord;
        if record.ExceptionCode != EXCEPTION_SINGLE_STEP {
            return CONTINUE_SEARCH;
        }
        let ctx = &mut *(*info).ContextRecord;
        let fired = ctx.Dr6 & 0xF;
        if fired == 0 {
            return CONTINUE_SEARCH;
        }
        for (i, count) in BY_REGISTER.iter().enumerate() {
            if fired & (1 << i) != 0 {
                count.fetch_add(1, Ordering::Relaxed);
            }
        }
        let rip = ctx.Rip;
        note(rip, ctx.Rsp as usize);
        ctx.Dr6 = 0;
        CONTINUE_EXECUTION
    }
}

/// Counts a hit of the writer at `rip`; at its first, the title addresses on its stack.
fn note(rip: u64, rsp: usize) {
    for i in 0..SLOTS {
        let at = HIT_AT[i].load(Ordering::Acquire);
        if at == rip {
            HITS[i].fetch_add(1, Ordering::Relaxed);
            return;
        }
        if at == 0 && HIT_AT[i].compare_exchange(0, rip, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            HITS[i].fetch_add(1, Ordering::Relaxed);
            let image = IMAGE.load(Ordering::Relaxed);
            let mut found = 0;
            for k in 0..128 {
                // SAFETY: the thread's own stack above its stack pointer, 1 KiB of it.
                let v = unsafe { ((rsp + 8 * k) as *const u64).read_volatile() } as usize;
                if v > image && v < image + IMAGE_BOUND {
                    STACK[i][found].store(v as u64, Ordering::Relaxed);
                    found += 1;
                    if found == 6 {
                        break;
                    }
                }
            }
            return;
        }
        if at == 0 {
            // Lost the race for this slot: look again from it.
            if HIT_AT[i].load(Ordering::Acquire) == rip {
                HITS[i].fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
    }
}

fn where_(v: u64) -> String {
    let image = IMAGE.load(Ordering::Relaxed) as u64;
    if v > image && v < image + IMAGE_BOUND as u64 { format!("title+{:#x}", v - image) } else { format!("{v:#x}") }
}

fn report() {
    let mut lines = Vec::new();
    for i in 0..SLOTS {
        let at = HIT_AT[i].load(Ordering::Acquire);
        if at == 0 {
            break;
        }
        let stack: Vec<String> =
            STACK[i].iter().map(|s| s.load(Ordering::Relaxed)).filter(|&s| s != 0).map(where_).collect();
        lines.push(format!("{} x{} (stack: {})", where_(at), HITS[i].load(Ordering::Relaxed), stack.join(" ")));
    }
    let armed: Vec<String> = ARMED.iter().map(|a| format!("{:#x}", a.load(Ordering::Relaxed))).collect();
    let by: Vec<u64> = BY_REGISTER.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    tracing::info!(
        "LEONIDA_HEAP_FEED_CATCH: armed {}; hits by register {:?}; writers (instruction after the write): {}",
        armed.join(" "),
        by,
        if lines.is_empty() { "none yet".to_string() } else { lines.join("; ") }
    );
}
