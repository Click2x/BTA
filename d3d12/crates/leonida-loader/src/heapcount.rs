//! The title's statements that it wrote a range of its graphics heap, only
//! counted (`LEONIDA_HEAP_EVENTS=count`; off by default). Stage one of the
//! heap feed: shows that the detours go in on this build and that the title
//! reaches them, before anything is fed from them.
//!
//! LOCAL (6 Dec 2026): the functions, their offsets and first bytes are those
//! of gamingwithhomie/larp `crates/larp-game/src/hooks.rs` `HeapEvents` for the
//! Series X 1.0.2.1 executable (CNF build, GPL-3.0-or-later). Every detour
//! compares the bytes before it writes, so another build is left alone.
//!
//! Each detour's hook is a stub of ours that adds one to the function's
//! counter and jumps to the function as it was; it touches no register but
//! the flags, which no call keeps.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub(crate) const ENV: &str = "LEONIDA_HEAP_EVENTS";

/// A title function: name, offset in the image, its first whole
/// instructions, and where RIP-relative displacements lie in them.
struct Function {
    name: &'static str,
    rva: usize,
    entry: &'static [u8],
    rip_relative: &'static [usize],
}

const FUNCTIONS: [Function; 18] = [
    Function { name: "writeback", rva: 0x4E4_B670, entry: &[0x48, 0x8D, 0x44, 0x0A, 0xFF], rip_relative: &[] },
    Function { name: "flip", rva: 0x267_84B0, entry: &[0x0F, 0xB6, 0x05, 0x4D, 0x5E, 0x13, 0x05], rip_relative: &[3] },
    Function { name: "enqueue_lists", rva: 0x2A_42D0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "enqueue_batch", rva: 0x60_7530, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "discard_batch", rva: 0x1F_6130, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "kick", rva: 0x5_7300, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] },
    Function { name: "kick_async", rva: 0x9_4460, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] },
    Function { name: "end_phase_submit", rva: 0x6_0780, entry: &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
    Function { name: "material_create", rva: 0x4F9_66A0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "material_set_param", rva: 0x4F9_6890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "material_copy_param", rva: 0x128_08C0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
    Function { name: "material_set_texture", rva: 0x4F6_69B0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
    Function { name: "material_rebuild_textures", rva: 0x249_A790, entry: &[0x55, 0x41, 0x57, 0x41, 0x56], rip_relative: &[] },
    Function { name: "material_bind", rva: 0x4DA_8BD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "hit_record", rva: 0x4EE_0570, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "record_rebuild", rva: 0x4F3_F640, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
    Function { name: "drawpacket_build", rva: 0x35A_3B80, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    Function { name: "view_finish", rva: 0x3_1890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
];

const PAGE: usize = 0x1000;
/// One stub: `lock inc qword [rip+d32]` (8 bytes), `jmp [rip+0]` and the
/// address (14 bytes), padded.
const STUB: usize = 32;

/// The counters' page (the second of our two), once the detours are in.
static COUNTERS: AtomicUsize = AtomicUsize::new(0);

/// Whether counting was asked for.
pub(crate) fn asked() -> bool {
    std::env::var(ENV).is_ok_and(|v| v.trim() == "count")
}

/// Places the counting detours in the image at `base`; returns how many went
/// in.
///
/// # Safety
/// `base` is the title image, mapped, and no title code has run.
pub(crate) unsafe fn place(base: usize) -> usize {
    // SAFETY: a fresh allocation of two pages, or null.
    let block = unsafe { VirtualAlloc(std::ptr::null(), 2 * PAGE, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as usize;
    if block == 0 {
        tracing::warn!("{ENV}: no memory for the stubs");
        return 0;
    }
    let code = block;
    let counters = block + PAGE;
    // The stubs, with their jumps back still empty.
    for i in 0..FUNCTIONS.len() {
        let stub = code + i * STUB;
        let counter = counters + i * 8;
        let disp = (counter as i64 - (stub + 8) as i64) as i32;
        let mut bytes = vec![0xF0, 0x48, 0xFF, 0x05];
        bytes.extend_from_slice(&disp.to_le_bytes());
        bytes.extend_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        bytes.extend_from_slice(&0u64.to_le_bytes());
        // SAFETY: our page, writable now.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), stub as *mut u8, bytes.len()) };
    }
    let originals: [AtomicUsize; FUNCTIONS.len()] = [const { AtomicUsize::new(0) }; FUNCTIONS.len()];
    let mut placed = 0;
    for (i, f) in FUNCTIONS.iter().enumerate() {
        // SAFETY: by this function's contract; the stub has the function's
        // signature in effect (it changes no register and jumps on).
        match unsafe { crate::detour::detour(base + f.rva, f.entry, f.rip_relative, code + i * STUB, &originals[i]) } {
            Ok(()) => placed += 1,
            Err(e) => tracing::warn!(function = f.name, "{ENV}: not placed: {e}"),
        }
    }
    // The jumps back, then the code page made executable. A stub whose
    // detour was refused is never reached.
    for i in 0..FUNCTIONS.len() {
        let at = code + i * STUB + 8 + 6;
        let original = originals[i].load(Ordering::Acquire) as u64;
        // SAFETY: our page, still writable.
        unsafe { std::ptr::copy_nonoverlapping(original.to_le_bytes().as_ptr(), at as *mut u8, 8) };
    }
    let mut old = 0u32;
    // SAFETY: our code page.
    unsafe {
        VirtualProtect(code as *const _, PAGE, PAGE_EXECUTE_READ, &mut old);
        FlushInstructionCache(GetCurrentProcess(), code as *const _, PAGE);
    }
    COUNTERS.store(counters, Ordering::Release);
    std::thread::Builder::new()
        .name("heap events".into())
        .spawn(report)
        .ok();
    placed
}

fn count(i: usize) -> u64 {
    let counters = COUNTERS.load(Ordering::Acquire);
    // SAFETY: our counters' page, alive for the process; the stubs add to it
    // with locked instructions.
    unsafe { (*((counters + i * 8) as *const AtomicU64)).load(Ordering::Relaxed) }
}

/// Every 10 s: each function's calls a second over that time, and in all.
fn report() {
    let mut last = [0u64; FUNCTIONS.len()];
    loop {
        std::thread::sleep(std::time::Duration::from_secs(10));
        let mut line = String::new();
        for (i, f) in FUNCTIONS.iter().enumerate() {
            let now = count(i);
            line.push_str(&format!("{} {:.1}/s ({}), ", f.name, (now - last[i]) as f64 / 10.0, now));
            last[i] = now;
        }
        tracing::info!("heap events, calls a second (and in all): {line}");
    }
}
