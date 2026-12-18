//! Switches between graphics, compute, copy and UAV-clear work, per frame, by the code that caused
//! them (`LEONIDA_BARRIER_COUNT=1`, diagnostics; off by default). BTA (2026-12-08): a GPU trace of
//! the shipped configuration found 769 go-idle commands and 391 graphics/compute subchannel
//! switches a frame, ~2 drains per switch, and barrier removals neutral: where do the switches
//! come from?
//!
//! The direct lists' work entries (one table for every list of the driver) and the queue's
//! `ExecuteCommandLists` are pointed at counting stand-ins, which note each call's class per list
//! and call the driver's own. Within a list a change of class is a switch, charged to the two
//! return addresses of the call that changed it; at submission the last class of one list against
//! the first of the next is a boundary switch. Barriers recorded between two pieces of work of
//! different classes are counted as next to a switch. Read-only: no call is changed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, Interface};

type Raw = *mut core::ffi::c_void;

const NONE: u8 = 0;
const GFX: u8 = 1;
const CMP: u8 = 2;
const CPY: u8 = 3;
const UAVC: u8 = 4;
const UNKNOWN: u8 = 5;
const NAMES: [&str; 6] = ["none", "graphics", "compute", "copy", "uav-clear", "indirect?"];

static ON: AtomicBool = AtomicBool::new(false);

#[derive(Default, Clone, Copy)]
struct ListState {
    first: u8,
    last: u8,
    /// Barrier calls since the last piece of work.
    pending: u32,
}

/// Per host list (its address), while it records; at `Close` its (first, last) move to `CLOSED`.
static LISTS: Mutex<Option<HashMap<usize, ListState>>> = Mutex::new(None);
static CLOSED: Mutex<Option<HashMap<usize, (u8, u8)>>> = Mutex::new(None);
/// Command signature -> class, from the device's `CreateCommandSignature`.
static SIGS: Mutex<Option<HashMap<usize, u8>>> = Mutex::new(None);
/// Pipeline -> class, learnt from the direct calls made with it bound.
static PIPES: Mutex<Option<HashMap<usize, u8>>> = Mutex::new(None);
/// List -> its bound pipeline.
static BOUND: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

#[derive(Default)]
struct Counts {
    /// (from, to) -> switches inside lists.
    pairs: HashMap<(u8, u8), u64>,
    /// (from, to) -> switches at list boundaries in submitted order.
    boundary: HashMap<(u8, u8), u64>,
    /// (return address, its caller, from, to) -> switches.
    sites: HashMap<(usize, usize, u8, u8), u64>,
    /// Work calls by class.
    work: [u64; 6],
    /// Barrier calls next to a switch / all barrier calls (legacy and enhanced).
    barriers_at_switch: u64,
    barriers: u64,
    enhanced_barriers: u64,
    lists_submitted: u64,
    /// Lists by number of class blocks: 1, 2, 3, 4+.
    blocks: [u64; 4],
}
static COUNTS: Mutex<Option<Counts>> = Mutex::new(None);
/// Per list while recording: class blocks so far.
static BLOCKS: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);
/// The last class submitted on the direct queue.
static QUEUE_LAST: AtomicUsize = AtomicUsize::new(0);
/// Execution-only syncs after trusted reads (`draw.rs`, the title's wait).
pub(crate) static EXEC_SYNC: AtomicUsize = AtomicUsize::new(0);

fn with<T: Default, R>(m: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> R) -> R {
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(T::default))
}

#[inline(never)]
fn callers() -> (usize, usize) {
    let mut frames = [std::ptr::null_mut(); 3];
    // SAFETY: a plain stack walk into our buffer.
    let got = unsafe { windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(3, &mut frames, None) };
    (if got > 0 { frames[0] as usize } else { 0 }, if got > 1 { frames[1] as usize } else { 0 })
}

/// Notes one piece of work of `class` in list `this` (frames: callers, work, the stand-in, then ours).
#[inline(never)]
fn work(this: Raw, class: u8) {
    if !ON.load(Relaxed) {
        return;
    }
    let key = this as usize;
    let (prev, pending) = with(&LISTS, |m| {
        let s = m.entry(key).or_default();
        let prev = s.last;
        let pending = std::mem::take(&mut s.pending);
        if s.first == NONE {
            s.first = class;
        }
        s.last = class;
        (prev, pending)
    });
    let switched = prev != NONE && prev != class;
    if prev != class {
        with(&BLOCKS, |m| *m.entry(key).or_default() += 1);
    }
    let site = if switched { Some(callers()) } else { None };
    with(&COUNTS, |c| {
        c.work[class as usize] += 1;
        if switched {
            *c.pairs.entry((prev, class)).or_default() += 1;
            c.barriers_at_switch += pending as u64;
            let (a, b) = site.unwrap_or_default();
            *c.sites.entry((a, b, prev, class)).or_default() += 1;
        }
    });
}

fn pipe_class(this: Raw) -> u8 {
    let pipe = with(&BOUND, |m| m.get(&(this as usize)).copied());
    pipe.and_then(|p| with(&PIPES, |m| m.get(&p).copied())).unwrap_or(UNKNOWN)
}

fn learn(this: Raw, class: u8) {
    if let Some(p) = with(&BOUND, |m| m.get(&(this as usize)).copied()) {
        with(&PIPES, |m| {
            m.insert(p, class);
        });
    }
}

// Indices into ORIG.
const DRAW: usize = 0;
const DRAW_IDX: usize = 1;
const DISPATCH: usize = 2;
const MESH: usize = 3;
const EXEC: usize = 4;
const COPY_BUF: usize = 5;
const COPY_TEX: usize = 6;
const COPY_RES: usize = 7;
const CLEAR_RTV: usize = 8;
const CLEAR_DSV: usize = 9;
const CLEAR_U: usize = 10;
const CLEAR_F: usize = 11;
const RESET: usize = 12;
const CLOSE: usize = 13;
const SET_PSO: usize = 14;
const BARRIER: usize = 15;
const BARRIER1: usize = 16;
const SUBMIT: usize = 17;
const SIGNATURE: usize = 18;
static ORIG: [AtomicUsize; 19] = [const { AtomicUsize::new(0) }; 19];

macro_rules! orig {
    ($i:expr, $t:ty) => {
        // SAFETY: the driver's own entry, saved before ours took its place.
        std::mem::transmute::<usize, $t>(ORIG[$i].load(Relaxed))
    };
}

unsafe extern "system" fn draw(this: Raw, a: u32, b: u32, c: u32, d: u32) {
    if ON.load(Relaxed) {
        learn(this, GFX);
        work(this, GFX);
    }
    unsafe { orig!(DRAW, unsafe extern "system" fn(Raw, u32, u32, u32, u32))(this, a, b, c, d) }
}
unsafe extern "system" fn draw_idx(this: Raw, a: u32, b: u32, c: i32, d: u32, e: u32) {
    if ON.load(Relaxed) {
        learn(this, GFX);
        work(this, GFX);
    }
    unsafe { orig!(DRAW_IDX, unsafe extern "system" fn(Raw, u32, u32, i32, u32, u32))(this, a, b, c, d, e) }
}
unsafe extern "system" fn dispatch(this: Raw, x: u32, y: u32, z: u32) {
    if ON.load(Relaxed) {
        learn(this, CMP);
        work(this, CMP);
    }
    unsafe { orig!(DISPATCH, unsafe extern "system" fn(Raw, u32, u32, u32))(this, x, y, z) }
}
unsafe extern "system" fn mesh(this: Raw, x: u32, y: u32, z: u32) {
    if ON.load(Relaxed) {
        learn(this, GFX);
        work(this, GFX);
    }
    unsafe { orig!(MESH, unsafe extern "system" fn(Raw, u32, u32, u32))(this, x, y, z) }
}
unsafe extern "system" fn exec(this: Raw, sig: Raw, max: u32, args: Raw, at: u64, count: Raw, count_at: u64) {
    if ON.load(Relaxed) {
        let class = with(&SIGS, |m| m.get(&(sig as usize)).copied()).unwrap_or_else(|| pipe_class(this));
        work(this, class);
    }
    unsafe { orig!(EXEC, unsafe extern "system" fn(Raw, Raw, u32, Raw, u64, Raw, u64))(this, sig, max, args, at, count, count_at) }
}
unsafe extern "system" fn copy_buf(this: Raw, d: Raw, da: u64, s: Raw, sa: u64, n: u64) {
    work(this, CPY);
    unsafe { orig!(COPY_BUF, unsafe extern "system" fn(Raw, Raw, u64, Raw, u64, u64))(this, d, da, s, sa, n) }
}
unsafe extern "system" fn copy_tex(this: Raw, d: Raw, x: u32, y: u32, z: u32, s: Raw, b: Raw) {
    work(this, CPY);
    unsafe { orig!(COPY_TEX, unsafe extern "system" fn(Raw, Raw, u32, u32, u32, Raw, Raw))(this, d, x, y, z, s, b) }
}
unsafe extern "system" fn copy_res(this: Raw, d: Raw, s: Raw) {
    work(this, CPY);
    unsafe { orig!(COPY_RES, unsafe extern "system" fn(Raw, Raw, Raw))(this, d, s) }
}
unsafe extern "system" fn clear_rtv(this: Raw, h: D3D12_CPU_DESCRIPTOR_HANDLE, c: *const f32, n: u32, r: *const RECT) {
    work(this, GFX);
    unsafe { orig!(CLEAR_RTV, unsafe extern "system" fn(Raw, D3D12_CPU_DESCRIPTOR_HANDLE, *const f32, u32, *const RECT))(this, h, c, n, r) }
}
unsafe extern "system" fn clear_dsv(this: Raw, h: D3D12_CPU_DESCRIPTOR_HANDLE, f: D3D12_CLEAR_FLAGS, d: f32, s: u8, n: u32, r: *const RECT) {
    work(this, GFX);
    unsafe {
        orig!(CLEAR_DSV, unsafe extern "system" fn(Raw, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CLEAR_FLAGS, f32, u8, u32, *const RECT))(this, h, f, d, s, n, r)
    }
}
unsafe extern "system" fn clear_u(this: Raw, g: D3D12_GPU_DESCRIPTOR_HANDLE, h: D3D12_CPU_DESCRIPTOR_HANDLE, res: Raw, v: *const u32, n: u32, r: *const RECT) {
    work(this, UAVC);
    unsafe {
        orig!(CLEAR_U, unsafe extern "system" fn(Raw, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_CPU_DESCRIPTOR_HANDLE, Raw, *const u32, u32, *const RECT))(this, g, h, res, v, n, r)
    }
}
unsafe extern "system" fn clear_f(this: Raw, g: D3D12_GPU_DESCRIPTOR_HANDLE, h: D3D12_CPU_DESCRIPTOR_HANDLE, res: Raw, v: *const f32, n: u32, r: *const RECT) {
    work(this, UAVC);
    unsafe {
        orig!(CLEAR_F, unsafe extern "system" fn(Raw, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_CPU_DESCRIPTOR_HANDLE, Raw, *const f32, u32, *const RECT))(this, g, h, res, v, n, r)
    }
}
unsafe extern "system" fn reset(this: Raw, alloc: Raw, pso: Raw) -> HRESULT {
    if ON.load(Relaxed) {
        let key = this as usize;
        with(&LISTS, |m| m.remove(&key));
        with(&BLOCKS, |m| m.remove(&key));
        with(&BOUND, |m| {
            if pso.is_null() { m.remove(&key) } else { m.insert(key, pso as usize) }
        });
    }
    unsafe { orig!(RESET, unsafe extern "system" fn(Raw, Raw, Raw) -> HRESULT)(this, alloc, pso) }
}
unsafe extern "system" fn close(this: Raw) -> HRESULT {
    if ON.load(Relaxed) {
        let key = this as usize;
        let s = with(&LISTS, |m| m.remove(&key)).unwrap_or_default();
        let blocks = with(&BLOCKS, |m| m.remove(&key)).unwrap_or(0);
        if s.first != NONE {
            with(&CLOSED, |m| {
                m.insert(key, (s.first, s.last));
            });
            with(&COUNTS, |c| c.blocks[(blocks.max(1) as usize - 1).min(3)] += 1);
        } else {
            with(&CLOSED, |m| m.remove(&key));
        }
    }
    unsafe { orig!(CLOSE, unsafe extern "system" fn(Raw) -> HRESULT)(this) }
}
unsafe extern "system" fn set_pso(this: Raw, pso: Raw) {
    if ON.load(Relaxed) {
        with(&BOUND, |m| {
            m.insert(this as usize, pso as usize);
        });
    }
    unsafe { orig!(SET_PSO, unsafe extern "system" fn(Raw, Raw))(this, pso) }
}
unsafe extern "system" fn barrier(this: Raw, n: u32, b: *const D3D12_RESOURCE_BARRIER) {
    if ON.load(Relaxed) && n > 0 {
        with(&LISTS, |m| m.entry(this as usize).or_default().pending += 1);
        with(&COUNTS, |c| c.barriers += 1);
    }
    unsafe { orig!(BARRIER, unsafe extern "system" fn(Raw, u32, *const D3D12_RESOURCE_BARRIER))(this, n, b) }
}
unsafe extern "system" fn barrier1(this: Raw, n: u32, g: *const D3D12_BARRIER_GROUP) {
    if ON.load(Relaxed) && n > 0 {
        with(&LISTS, |m| m.entry(this as usize).or_default().pending += 1);
        with(&COUNTS, |c| {
            c.barriers += 1;
            c.enhanced_barriers += 1;
        });
    }
    unsafe { orig!(BARRIER1, unsafe extern "system" fn(Raw, u32, *const D3D12_BARRIER_GROUP))(this, n, g) }
}
unsafe extern "system" fn submit(this: Raw, n: u32, lists: *const Raw) {
    if ON.load(Relaxed) && n > 0 && !lists.is_null() {
        // SAFETY: the caller's array of `n` lists.
        let all = unsafe { std::slice::from_raw_parts(lists, n as usize) };
        let mut last = QUEUE_LAST.load(Relaxed) as u8;
        for &l in all {
            // The list table's address is the direct list's (an ID3D12CommandList is the same object).
            let Some((first, end)) = with(&CLOSED, |m| m.get(&(l as usize)).copied()) else { continue };
            with(&COUNTS, |c| {
                c.lists_submitted += 1;
                if last != NONE && last != first {
                    *c.boundary.entry((last, first)).or_default() += 1;
                }
            });
            last = end;
        }
        QUEUE_LAST.store(last as usize, Relaxed);
    }
    unsafe { orig!(SUBMIT, unsafe extern "system" fn(Raw, u32, *const Raw))(this, n, lists) }
}
unsafe extern "system" fn signature(this: Raw, desc: *const D3D12_COMMAND_SIGNATURE_DESC, root: Raw, riid: *const GUID, out: *mut Raw) -> HRESULT {
    let hr = unsafe {
        orig!(SIGNATURE, unsafe extern "system" fn(Raw, *const D3D12_COMMAND_SIGNATURE_DESC, Raw, *const GUID, *mut Raw) -> HRESULT)(this, desc, root, riid, out)
    };
    if hr.is_ok() && !desc.is_null() && !out.is_null() {
        // SAFETY: the caller's description, alive for the call.
        let d = unsafe { &*desc };
        if d.NumArgumentDescs > 0 && !d.pArgumentDescs.is_null() {
            // SAFETY: as above.
            let args = unsafe { std::slice::from_raw_parts(d.pArgumentDescs, d.NumArgumentDescs as usize) };
            let class = match args[args.len() - 1].Type {
                D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH => CMP,
                D3D12_INDIRECT_ARGUMENT_TYPE_DRAW | D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED | D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH => GFX,
                _ => UNKNOWN,
            };
            // SAFETY: the interface the driver just wrote.
            let made = unsafe { *out } as usize;
            with(&SIGS, |m| {
                m.insert(made, class);
            });
        }
    }
    hr
}

/// Points `slot` at `ours`, keeping the driver's entry in `ORIG[i]`.
unsafe fn patch(slot: *mut usize, i: usize, ours: usize) -> bool {
    use windows::Win32::System::Memory::*;
    let mut old = PAGE_PROTECTION_FLAGS(0);
    // SAFETY: the driver's table entry, made writable for one store.
    unsafe {
        if VirtualProtect(slot as *const core::ffi::c_void, std::mem::size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old).is_err() {
            return false;
        }
        if *slot != ours {
            ORIG[i].store(*slot, Relaxed);
            *slot = ours;
        }
        let mut back = old;
        let _ = VirtualProtect(slot as *const core::ffi::c_void, std::mem::size_of::<usize>(), old, &mut back);
    }
    true
}

fn install() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        let Some(host) = crate::host::host() else { return false };
        // SAFETY: a throwaway list of ours, only to find the driver's tables; then the device's and queue's tables.
        unsafe {
            let Ok(alloc) = host.device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT) else {
                return false;
            };
            let Ok(list) = host.device.CreateCommandList::<_, _, ID3D12GraphicsCommandList>(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
            else {
                return false;
            };
            let _ = list.Close();
            let Ok(l7) = list.cast::<ID3D12GraphicsCommandList7>() else { return false };
            let v7 = *(l7.as_raw() as *const *mut ID3D12GraphicsCommandList7_Vtbl);
            let v6: *mut ID3D12GraphicsCommandList6_Vtbl = std::ptr::addr_of_mut!((*v7).base__);
            let v: *mut ID3D12GraphicsCommandList_Vtbl = v7.cast();
            macro_rules! slot {
                ($p:expr) => {
                    std::ptr::addr_of_mut!($p) as *mut usize
                };
            }
            let ok = patch(slot!((*v).DrawInstanced), DRAW, draw as usize)
                && patch(slot!((*v).DrawIndexedInstanced), DRAW_IDX, draw_idx as usize)
                && patch(slot!((*v).Dispatch), DISPATCH, dispatch as usize)
                && patch(slot!((*v6).DispatchMesh), MESH, mesh as usize)
                && patch(slot!((*v).ExecuteIndirect), EXEC, exec as usize)
                && patch(slot!((*v).CopyBufferRegion), COPY_BUF, copy_buf as usize)
                && patch(slot!((*v).CopyTextureRegion), COPY_TEX, copy_tex as usize)
                && patch(slot!((*v).CopyResource), COPY_RES, copy_res as usize)
                && patch(slot!((*v).ClearRenderTargetView), CLEAR_RTV, clear_rtv as usize)
                && patch(slot!((*v).ClearDepthStencilView), CLEAR_DSV, clear_dsv as usize)
                && patch(slot!((*v).ClearUnorderedAccessViewUint), CLEAR_U, clear_u as usize)
                && patch(slot!((*v).ClearUnorderedAccessViewFloat), CLEAR_F, clear_f as usize)
                && patch(slot!((*v).Reset), RESET, reset as usize)
                && patch(slot!((*v).Close), CLOSE, close as usize)
                && patch(slot!((*v).SetPipelineState), SET_PSO, set_pso as usize)
                && patch(slot!((*v7).Barrier), BARRIER1, barrier1 as usize);
            if !ok {
                return false;
            }
            // ResourceBarrier: the barrier counter may own this entry already; we wrap whatever is there.
            if !patch(slot!((*v).ResourceBarrier), BARRIER, barrier as usize) {
                return false;
            }
            let qv = *(host.queue.as_raw() as *const *mut ID3D12CommandQueue_Vtbl);
            if !patch(slot!((*qv).ExecuteCommandLists), SUBMIT, submit as usize) {
                return false;
            }
            let dv = *(host.device.as_raw() as *const *mut ID3D12Device_Vtbl);
            if !patch(slot!((*dv).CreateCommandSignature), SIGNATURE, signature as usize) {
                return false;
            }
        }
        tracing::info!("graphics/compute switches counted (LEONIDA_BARRIER_COUNT=1)");
        true
    })
}

/// Turns the counting on once (after the barrier counter, so ours wraps its `ResourceBarrier`).
pub(crate) fn ensure() {
    if !ON.load(Relaxed) && install() {
        ON.store(true, Relaxed);
    }
}

/// For the frame-rate line.
pub(crate) fn report(frames: f64, name: impl Fn(usize) -> String) {
    if !ON.load(Relaxed) || frames <= 0.0 {
        return;
    }
    let c = COUNTS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let per = |v: u64| v as f64 / frames;
    let inside: u64 = c.pairs.values().sum();
    let at_bounds: u64 = c.boundary.values().sum();
    let gc = |m: &HashMap<(u8, u8), u64>| -> u64 {
        m.iter().filter(|((a, b), _)| (*a == GFX && *b == CMP) || (*a == CMP && *b == GFX)).map(|(_, v)| v).sum()
    };
    tracing::info!(
        "switches per frame (LEONIDA_BARRIER_COUNT): {:.0} inside lists ({:.0} graphics<->compute), {:.0} at list boundaries ({:.0} graphics<->compute); barrier calls {:.0} ({:.0} enhanced), {:.0} of them next to a switch; execution syncs after trusted reads {:.0}; lists {:.0}, by class blocks 1/2/3/4+: {:.0}/{:.0}/{:.0}/{:.0}",
        per(inside), per(gc(&c.pairs)), per(at_bounds), per(gc(&c.boundary)),
        per(c.barriers), per(c.enhanced_barriers), per(c.barriers_at_switch),
        per(EXEC_SYNC.swap(0, Relaxed) as u64), per(c.lists_submitted),
        per(c.blocks[0]), per(c.blocks[1]), per(c.blocks[2]), per(c.blocks[3])
    );
    tracing::info!(
        "work per frame by class (LEONIDA_BARRIER_COUNT): graphics {:.0}, compute {:.0}, copy {:.0}, uav-clear {:.0}, indirect of unknown class {:.0}",
        per(c.work[1]), per(c.work[2]), per(c.work[3]), per(c.work[4]), per(c.work[5])
    );
    let mut pairs: Vec<_> = c.pairs.iter().chain(c.boundary.iter()).collect();
    pairs.sort_by_key(|(_, v)| std::cmp::Reverse(**v));
    for ((a, b), v) in pairs.into_iter().take(8) {
        tracing::info!("  switches per frame: {:.1} {} -> {}", per(*v), NAMES[*a as usize], NAMES[*b as usize]);
    }
    let mut sites: Vec<_> = c.sites.into_iter().collect();
    sites.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
    for ((a, b, from, to), v) in sites.into_iter().take(16) {
        tracing::info!(
            "  switches per frame by site: {:.1} {} -> {} at {} <- {}",
            per(v), NAMES[from as usize], NAMES[to as usize], name(a), name(b)
        );
    }
}
