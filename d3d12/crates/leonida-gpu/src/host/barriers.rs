//! Every resource barrier recorded, per frame, by kind and by the code that asked for it
//! (`LEONIDA_BARRIER_COUNT=1`, diagnostics; off by default). BTA (2026-12-07): a GPU trace of the
//! balcony found the card's front end stalled on wait-for-idle 46.6% of the frame (892 go-idle
//! commands a frame), and leaving out the title's ~940 barriers on every resource saved only
//! ~1.5 ms: which other barriers drain the card?
//!
//! The command lists' `ResourceBarrier` entry (one table for every direct list of the driver) is
//! pointed at [`counted`], which notes the barriers and two return addresses, then calls the
//! driver's own. The addresses are named from the program's debug symbols at report time.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

type Barrier = unsafe extern "system" fn(*mut core::ffi::c_void, u32, *const D3D12_RESOURCE_BARRIER);

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ON: AtomicBool = AtomicBool::new(false);

#[derive(Default, Clone, Copy)]
struct Tally {
    calls: u64,
    transitions: u64,
    aliasing: u64,
    uav_one: u64,
    uav_all: u64,
}

impl Tally {
    fn add(&mut self, o: &Tally) {
        self.calls += o.calls;
        self.transitions += o.transitions;
        self.aliasing += o.aliasing;
        self.uav_one += o.uav_one;
        self.uav_all += o.uav_all;
    }
}

/// By (return address, its caller's return address).
static BY_SITE: Mutex<Option<HashMap<(usize, usize), Tally>>> = Mutex::new(None);

fn wanted() -> bool {
    static W: OnceLock<bool> = OnceLock::new();
    *W.get_or_init(|| std::env::var_os("LEONIDA_BARRIER_COUNT").is_some_and(|v| v == "1"))
}

unsafe extern "system" fn counted(this: *mut core::ffi::c_void, n: u32, barriers: *const D3D12_RESOURCE_BARRIER) {
    if ON.load(Relaxed) && n > 0 && !barriers.is_null() {
        let mut frames = [std::ptr::null_mut(); 3];
        // SAFETY: a plain stack walk into our buffer.
        let got = unsafe { windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(1, &mut frames, None) };
        let key = (if got > 0 { frames[0] as usize } else { 0 }, if got > 1 { frames[1] as usize } else { 0 });
        let mut t = Tally { calls: 1, ..Default::default() };
        // SAFETY: the caller's array of `n` barriers.
        for b in unsafe { std::slice::from_raw_parts(barriers, n as usize) } {
            match b.Type {
                D3D12_RESOURCE_BARRIER_TYPE_TRANSITION => t.transitions += 1,
                D3D12_RESOURCE_BARRIER_TYPE_ALIASING => t.aliasing += 1,
                _ => {
                    // SAFETY: a UAV barrier's union member.
                    let none = unsafe { b.Anonymous.UAV.pResource.as_ref() }.is_none();
                    if none { t.uav_all += 1 } else { t.uav_one += 1 }
                }
            }
        }
        let mut map = BY_SITE.lock().unwrap_or_else(|e| e.into_inner());
        map.get_or_insert_with(HashMap::new).entry(key).or_default().add(&t);
    }
    let original = ORIGINAL.load(Relaxed);
    // SAFETY: the driver's own entry, saved before ours took its place.
    unsafe { std::mem::transmute::<usize, Barrier>(original)(this, n, barriers) }
}

/// Points the direct lists' `ResourceBarrier` at [`counted`] (once).
fn install() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        let Some(host) = crate::host::host() else { return false };
        // SAFETY: a throwaway list of ours, only to find the driver's table.
        unsafe {
            let Ok(alloc) = host.device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT) else {
                return false;
            };
            let Ok(list) =
                host.device.CreateCommandList::<_, _, ID3D12GraphicsCommandList>(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
            else {
                return false;
            };
            let _ = list.Close();
            let table = list.as_raw() as *const *mut ID3D12GraphicsCommandList_Vtbl;
            let vtbl = *table;
            let slot = std::ptr::addr_of_mut!((*vtbl).ResourceBarrier);
            let mut old = windows::Win32::System::Memory::PAGE_PROTECTION_FLAGS(0);
            if windows::Win32::System::Memory::VirtualProtect(
                slot as *const core::ffi::c_void,
                std::mem::size_of::<usize>(),
                windows::Win32::System::Memory::PAGE_EXECUTE_READWRITE,
                &mut old,
            )
            .is_err()
            {
                return false;
            }
            ORIGINAL.store(*slot as usize, Relaxed);
            *slot = counted;
            let mut back = old;
            let _ = windows::Win32::System::Memory::VirtualProtect(slot as *const core::ffi::c_void, std::mem::size_of::<usize>(), old, &mut back);
        }
        tracing::info!("barriers counted by site (LEONIDA_BARRIER_COUNT=1)");
        true
    })
}

/// A return address as `function (file:line)`, from the program's debug symbols.
fn name(addr: usize) -> String {
    use windows::Win32::System::Diagnostics::Debug::*;
    use windows::Win32::System::Threading::GetCurrentProcess;
    static INIT: OnceLock<bool> = OnceLock::new();
    // SAFETY: dbghelp on our own process.
    let process = unsafe { GetCurrentProcess() };
    // (Another part of the program may have started dbghelp first: then its session serves.)
    INIT.get_or_init(|| {
        let ok = unsafe { SymInitializeW(process, None, true) }.is_ok();
        let base = unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }.map(|h| h.0 as usize).unwrap_or(0);
        tracing::info!("barrier sites: program loaded at {base:#x}, symbols started here: {ok}");
        ok
    });
    if addr == 0 {
        return format!("{addr:#x}");
    }
    #[repr(C)]
    struct Info {
        info: SYMBOL_INFOW,
        more: [u16; 300],
    }
    // SAFETY: zeroed plain data, sized as dbghelp is told.
    let mut s: Info = unsafe { std::mem::zeroed() };
    s.info.SizeOfStruct = std::mem::size_of::<SYMBOL_INFOW>() as u32;
    s.info.MaxNameLen = 300;
    let mut out = String::new();
    // SAFETY: as above.
    if unsafe { SymFromAddrW(process, (addr - 1) as u64, None, &mut s.info) }.is_ok() {
        let len = (s.info.NameLen as usize).min(300);
        // SAFETY: the name dbghelp wrote, `len` wide characters from `Name`.
        let wide = unsafe { std::slice::from_raw_parts(s.info.Name.as_ptr(), len) };
        let full = String::from_utf16_lossy(wide);
        // (The last two path pieces of a Rust name are enough.)
        let parts: Vec<&str> = full.split("::").collect();
        out = parts[parts.len().saturating_sub(2)..].join("::");
    }
    let mut line: IMAGEHLP_LINEW64 = unsafe { std::mem::zeroed() };
    line.SizeOfStruct = std::mem::size_of::<IMAGEHLP_LINEW64>() as u32;
    let mut disp = 0u32;
    // SAFETY: as above.
    if unsafe { SymGetLineFromAddrW64(process, (addr - 1) as u64, &mut disp, &mut line) }.is_ok() && !line.FileName.is_null() {
        // SAFETY: a nul-terminated wide string of dbghelp's.
        let file = unsafe { line.FileName.to_string() }.unwrap_or_default();
        let short = file.rsplit(['\\', '/']).next().unwrap_or("").to_string();
        out = format!("{out} ({short}:{})", line.LineNumber);
    }
    if out.is_empty() { format!("{addr:#x}") } else { out }
}

/// Work by the title's list type / queue type (0 direct, 2 compute, 3 copy), for the async-compute question:
/// [dispatches, indirect executions, draws, lists submitted] x kind.
static BY_KIND: [[AtomicUsize; 4]; 4] = [const { [const { AtomicUsize::new(0) }; 4] }; 4];
pub(crate) const DISPATCH: usize = 0;
pub(crate) const INDIRECT: usize = 1;
pub(crate) const DRAW: usize = 2;
pub(crate) const SUBMITTED: usize = 3;

/// Notes one piece of work of `what` in a list (or a queue) of `kind`.
pub(crate) fn by_kind(what: usize, kind: u32) {
    if wanted() {
        BY_KIND[what][(kind as usize).min(3)].fetch_add(1, Relaxed);
    }
}

/// For the frame-rate line.
pub(crate) fn report(frames: f64) {
    if !wanted() || frames <= 0.0 {
        return;
    }
    if !ON.load(Relaxed) {
        if install() {
            ON.store(true, Relaxed);
        }
        return;
    }
    let Some(map) = BY_SITE.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let mut all = Tally::default();
    for t in map.values() {
        all.add(t);
    }
    let per = |v: u64| v as f64 / frames;
    tracing::info!(
        "barriers per frame (LEONIDA_BARRIER_COUNT): {:.0} calls, {:.0} transitions, {:.0} aliasing, {:.0} UAV on one resource, {:.0} UAV on every resource",
        per(all.calls), per(all.transitions), per(all.aliasing), per(all.uav_one), per(all.uav_all)
    );
    let k = |w: usize, i: usize| BY_KIND[w][i].swap(0, Relaxed) as f64 / frames;
    let row = |w: usize| [k(w, 0), k(w, 2), k(w, 3)];
    let (d, x, g, s) = (row(DISPATCH), row(INDIRECT), row(DRAW), row(SUBMITTED));
    tracing::info!(
        "work per frame by list kind (direct / compute / copy): dispatches {:.0}/{:.0}/{:.0}, indirect {:.0}/{:.0}/{:.0}, draws {:.0}/{:.0}/{:.0}, lists submitted to queues {:.0}/{:.0}/{:.0}",
        d[0], d[1], d[2], x[0], x[1], x[2], g[0], g[1], g[2], s[0], s[1], s[2]
    );
    let mut sites: Vec<_> = map.into_iter().collect();
    sites.sort_by_key(|(_, t)| std::cmp::Reverse(t.transitions + t.aliasing + t.uav_one + t.uav_all));
    for ((a, b), t) in sites.into_iter().take(14) {
        tracing::info!(
            "  barriers per frame by site: {:.0} calls ({:.0} transitions, {:.0} UAV one, {:.0} UAV all, {:.0} aliasing) at {} <- {}",
            per(t.calls), per(t.transitions), per(t.uav_one), per(t.uav_all), per(t.aliasing), name(a), name(b)
        );
    }
}
