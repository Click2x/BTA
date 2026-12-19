//! Ported from VODKA 0.7.0 (skuza-oss/vodka, GPL-3.0-or-later), crates/larp-gpu/src/rt.rs, adapted for Leonida.
//!
//! Host ray-tracing structures in **shadow mode** (`LEONIDA_RT_HOST=shadow`; unset, nothing here
//! runs and nothing else changes). The title's own structure builder (`XboxBvhBuilder.dll` and its
//! programs, `LEONIDA_BVH_BUILDER=1`) runs exactly as before, so the software walks keep their
//! structures. Beside it, from the same calls ([`crate::bvh`] hooks them and calls through), the
//! runtime builds D3D12 structures of its own, keyed by the title's structure address (a build's
//! destination), and binds the top level to the programs translated with ray queries
//! (`LEONIDA_RT_SITES`, `leonida_shader::emit::sites`: root SRVs `t248` to `t251`).
//!
//! - **At the call** (the title's recording thread): the build descriptions are read from title
//!   memory (they live only through the call) into [`Job`]s, kept under a number, and a mark with
//!   that number is put among the list's calls through its own pipeline-sync method
//!   (`crate::list::rt_mark`): written down with the other calls (`LEONIDA_THIN=1`) or made at once.
//! - **At the mark** ([`marked`], with the host list in the list's order): the inputs are read, never
//!   written, in the host copies the title's binds made, or read from title memory into the list's
//!   upload memory ([`Inputs`], [`INVARIANT`]: shadow mode changes no byte a title program reads);
//!   the console's packed index format 53 and quantised vertex format 16 are decoded, and 16- and
//!   32-bit indices clamped, by passes of ours first ([`DECODE`], [`INDICES`], [`POSITIONS`]); a
//!   geometry's 3x4 transform is the title's 48 bytes read at the call, in the list's upload memory.
//!   A top level's instances are read from title memory at the mark, each bottom
//!   level's title address replaced by its host structure's (an instance naming none gets mask 0 and
//!   no structure, counted), into upload memory the build reads ([`instances`]). Then the builds:
//!   bottom levels, a barrier, top levels, a barrier, on the list after everything before the mark
//!   (one queue: the builds run before every later dispatch that reads them).
//! - **Binding** ([`tlas`]): a program's structure view names the title's top level; its host
//!   structure is bound, or the dispatch is **dropped** when there is none yet, on every GPU (an
//!   unbuilt top level removed the device, 0x887A0006, in VODKA; counted).
//!
//! Lifetime: a host structure lives while the map or a top level that names it holds it; when it
//! goes, its memory waits [`GRAVE_FRAMES`] frames and a second before it is given back ([`sweep`]).
//! The title's frees are not seen in shadow mode: a structure not used for [`keep_frames`] frames
//! leaves the map. Memory: bottom levels up to [`SLAB_MOST`] lie in [`SLAB`] buffers, larger ones in
//! buffers of their own; all of it is held under `LEONIDA_RT_HOST_MB` (default 768), and a build
//! that would go over is refused (counted, never a crash).
//!
//! Carried over from VODKA's fixes: drop on an unbuilt top level; no `ALLOW_COMPACTION` at all (no
//! compaction in this phase, so none on in-place updates); `PREFER_FAST_TRACE` on top levels only;
//! an update is checked against what stands (level, flags, geometry), else made a full build; all
//! the packed index records are read ([`crate::bvh::packed_indices`]); the builds are on the one
//! queue in the list's order.
//!
//! Left out (VODKA's, not needed in shadow mode or not this phase): the prebuild answer and the
//! title's structure memory as host buffers (alloc/free detours), compaction and post-build sizes,
//! the positions pool and instance arrays for replacement shaders, prebuilt-structure leases tied
//! to streamed memory, sparse/reserved backing, and the diagnostics reports of hits.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::host::HostList;

// ---- the switch ----

/// Host structures on: `LEONIDA_RT_HOST=shadow` (beside the title's own) or `only` ([`only`]).
pub(crate) fn shadow() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LEONIDA_RT_HOST").is_ok_and(|v| {
            let v = v.trim();
            v.eq_ignore_ascii_case("shadow") || v.eq_ignore_ascii_case("only")
        })
    })
}

/// `LEONIDA_RT_HOST=only` (phase 4): our structures only. The structure builder's build,
/// rehydrate and copy are not called ([`crate::bvh`]): none of its programs runs and the title's
/// structure memory is never written. What the title reads back of them on the CPU, the compacted
/// sizes it asks at its builds, is answered ([`answer_compacted`]); its prebuild (sizes, CPU only)
/// and its structure memory stay its own (no detours: host structures are found by the title's
/// address and never lie in title memory). A program that still reads the title's structures by
/// a view's address gets none built: its dispatches are dropped ([`title_structure_reader`]).
pub(crate) fn only() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LEONIDA_RT_HOST").is_ok_and(|v| v.trim().eq_ignore_ascii_case("only")))
}

/// The most bytes of structure memory held, the triangle pool's included (`LEONIDA_RT_HOST_MB`,
/// MiB; default by the card, [`cap_for_card`]). Said once.
fn cap() -> u64 {
    static CAP: OnceLock<u64> = OnceLock::new();
    let asked = || std::env::var("LEONIDA_RT_HOST_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&m| m > 0);
    if let Some(&cap) = CAP.get() {
        return cap;
    }
    let (cap, why) = match (asked(), dedicated_vram()) {
        (Some(mb), vram) => (mb << 20, ("LEONIDA_RT_HOST_MB", vram)),
        (None, Some(vram)) => (cap_for_card(vram), ("the card's dedicated memory / 16, within 768 MB to 2 GB", Some(vram))),
        // (No host device yet: the floor, not kept, so that the card decides once it is there.)
        (None, None) if crate::host::host().is_none() => return cap_for_card(0),
        (None, None) => (cap_for_card(0), ("no card memory known: the floor", None)),
    };
    let cap = *CAP.get_or_init(|| cap);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            target: "leonida_gpu::rt",
            cap_mb = cap >> 20,
            pool_most_mb = pool_most() >> 20,
            vram_mb = why.1.map_or(0, |v| v >> 20),
            by = why.0,
            "host ray tracing: the memory cap"
        );
    });
    cap
}

/// The default cap for a card of `vram` dedicated bytes: a sixteenth of it, within 768 MB and
/// 2 GB (24 GB: 1536 MB). The boat run's structures alone took 500 to 550 MB with 6d7f's far view;
/// at 768 MB with the pool the structures were evicted and refused.
fn cap_for_card(vram: u64) -> u64 {
    (vram / 16).clamp(768 << 20, 2048 << 20)
}

/// The host card's dedicated video memory, if the host device is up.
fn dedicated_vram() -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};
    let host = crate::host::host()?;
    // SAFETY: plain queries of the factory and the device's adapter.
    unsafe {
        let factory = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter = factory.EnumAdapterByLuid::<IDXGIAdapter1>(host.device.GetAdapterLuid()).ok()?;
        let desc = adapter.GetDesc1().ok()?;
        Some(desc.DedicatedVideoMemory as u64)
    }
}

/// How far the host side goes (`LEONIDA_RT_HOST_STEPS`, to find in a run which step a fault
/// follows; each step does all the ones before it):
/// - `hooks`: the title's calls are hooked and their descriptions read; nothing is put in the lists.
/// - `mark`: marks are put in the lists and reached; nothing is recorded there.
/// - `decode`: the inputs are looked up and the index and position passes recorded; no builds.
/// - `blas`: bottom levels are built too; no top level.
/// - `tlas`: top levels are built too, over instances all masked (title memory not read for them).
/// - `all` (the default): top levels over the title's instances, read when the list is submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Stage {
    Hooks,
    Mark,
    Decode,
    Blas,
    Tlas,
    All,
}

fn parse_stage(v: &str) -> Option<Stage> {
    Some(match v.trim().to_ascii_lowercase().as_str() {
        "hooks" | "hook" | "0" => Stage::Hooks,
        "mark" | "marks" | "1" => Stage::Mark,
        "decode" | "2" => Stage::Decode,
        "blas" | "bottom" | "3" => Stage::Blas,
        "tlas" | "top" | "4" => Stage::Tlas,
        "all" | "5" => Stage::All,
        _ => return None,
    })
}

pub(crate) fn stage() -> Stage {
    static STAGE: OnceLock<Stage> = OnceLock::new();
    *STAGE.get_or_init(|| std::env::var("LEONIDA_RT_HOST_STEPS").ok().and_then(|v| parse_stage(&v)).unwrap_or(Stage::All))
}

/// Where a build's vertex and index buffers are read (`LEONIDA_RT_HOST_INPUTS`). **Shadow mode
/// never changes a byte a title program reads**: no host copy of title memory is made, brought up to
/// date or written for it, no title memory is written, and no step of the list's submission reads
/// title memory for it ([`INVARIANT`]). So:
/// - `copies`: only host copies the title's own binds made ([`crate::shadow::peek`]), read by our
///   passes and builds and never written.
/// - `title`: only title memory as the CPU sees it at the mark, read into the list's upload memory
///   (ours).
/// - `both` (the default): a copy where there is one, else title memory.
///
/// (`find` and `refresh`, which made copies and brought them up to date from title memory, are gone:
/// a refresh copies title memory over what the title's GPU work wrote in a copy and the title has not
/// got back in its memory, and a copy made for us becomes the one the title's binds find. The runs of
/// 14 Dec with them: walks 1.6x to 6x slower, a hang in the title's own compute f6e47efa50226beb, and
/// a failed TDR.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Inputs {
    Copies,
    Title,
    Both,
}

fn parse_inputs(v: &str) -> Option<Inputs> {
    Some(match v.trim().to_ascii_lowercase().as_str() {
        "copies" | "peek" => Inputs::Copies,
        "title" | "upload" => Inputs::Title,
        "both" | "" => Inputs::Both,
        _ => return None,
    })
}

fn inputs_mode() -> Inputs {
    static MODE: OnceLock<Inputs> = OnceLock::new();
    *MODE.get_or_init(|| {
        let asked = std::env::var("LEONIDA_RT_HOST_INPUTS").unwrap_or_default();
        parse_inputs(&asked).unwrap_or_else(|| {
            tracing::warn!(
                target: "leonida_gpu::rt",
                asked = %asked,
                "host ray tracing: LEONIDA_RT_HOST_INPUTS takes copies, title or both (find and refresh are gone: they changed what the title reads); both"
            );
            Inputs::Both
        })
    })
}

/// The invariant of shadow mode: nothing of ours writes where the title's programs read. By
/// construction (this module asks the host copies only through `peek`, reads title memory only with
/// `host::read_into` into memory of its own, and puts no title range on a list's submission), and
/// checked where our passes and builds write: every write lies in a buffer this module made for it
/// ([`inside`]); one that does not is not recorded and counted here (the report's "title-visible
/// writes", which must stay 0).
static INVARIANT: AtomicU64 = AtomicU64::new(0);

/// Whether `[at, at + len)` lies in `[base, base + size)`; counted in [`INVARIANT`] and said once if
/// not.
fn inside(at: u64, len: u64, base: u64, size: u64, what: &str) -> bool {
    let ok = at >= base && at.checked_add(len).is_some_and(|end| end <= base.saturating_add(size));
    if !ok {
        if INVARIANT.fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::error!(
                target: "leonida_gpu::rt",
                what,
                at = format_args!("{at:#x}"),
                len,
                base = format_args!("{base:#x}"),
                size,
                "host ray tracing: a write of ours outside our own buffers is not recorded (the shadow invariant)"
            );
        }
    }
    ok
}

/// The pipeline sync that is our mark ([`crate::list::rt_mark`]): flags and control no title call has.
pub(crate) const MARK_FLAGS: u32 = 0xFFFF_FFFF;
pub(crate) const MARK_CONTROL: u32 = 0x4B4D_5452;

/// Whether a pipeline sync's `(flags, control)` is our mark.
pub(crate) fn is_mark(flags: u32, control: u32) -> bool {
    flags == MARK_FLAGS && control == MARK_CONTROL && shadow()
}

// ---- counts ----

#[derive(Clone, Copy)]
#[repr(usize)]
enum C {
    CallsBuild,
    CallsRehydrate,
    CallsCopy,
    SeenBottom,
    SeenTop,
    MadeBottom,
    MadeUpdate,
    MadeTop,
    UpdateAsFull,
    InPlace,
    Aliased,
    Decoded,
    Clamped,
    Positions,
    Binds,
    DropNotReady,
    DropUnknown,
    DropUnbuilt,
    Instances,
    Masked,
    RefusedCap,
    RefusedMemory,
    RefusedVertexFormat,
    RefusedIndexFormat,
    RefusedAlignment,
    RefusedNoCopy,
    RefusedProcedural,
    RefusedLayout,
    RefusedUnreadable,
    RefusedHeader,
    RefusedCopyMode,
    CopyNoSource,
    NoList,
    MarksLost,
    FromCopies,
    FromWindows,
    MissUnknown,
    MissLeft,
    MissNotReadable,
    MissTop,
    GpuTops,
    GpuInstances,
    GpuMissUnknown,
    GpuMissNotReadable,
    GpuMissTop,
    GpuMissLeft,
    GpuMissListFull,
    LeftRows,
    TableFull,
    PoolTooBig,
    PoolFull,
    CornerCopies,
    CornerTriangles,
    CopiesBound,
    PostAnswered,
    PostFailed,
    Prebuilt,
    Reused,
    PostOther,
    ReaderDispatches,
    ReaderRuns,
    BuilderDispatches,
    CornersSkipped,
    CopiesDropped,
    EvictedPressure,
    GpuReadBacks,
    UnheldBuffer,
    UnheldShort,
    UnheldNothing,
    FromTitle,
    TitleBytes,
    Unmarked,
    Skipped,
    RefusedSize,
    RefusedNull,
    RefusedInputUnreadable,
    RefusedPackedHeader,
    PackedToCopyEnd,
    BeforeReleased,
    Evicted,
    TransientBytes,
    PoolReused,
    PoolMade,
    End,
}

static COUNTS: [AtomicU64; C::End as usize] = [const { AtomicU64::new(0) }; C::End as usize];

fn count(c: C) {
    add(c, 1);
}

fn add(c: C, n: u64) {
    COUNTS[c as usize].fetch_add(n, Ordering::Relaxed);
}

/// Why a structure gets no host structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    VertexFormat,
    IndexFormat,
    /// A stride not on the vertex format's component, or a buffer's host address not on its element.
    Alignment,
    /// A vertex, index or instance buffer with no host copy.
    NoCopy,
    Procedural,
    /// Descriptions through an array of pointers.
    Layout,
    /// A description that cannot be read.
    Unreadable,
    /// Vertex format 16 whose 32-byte header cannot be read.
    Header,
    /// Over `LEONIDA_RT_HOST_MB`.
    Cap,
    /// No buffer could be made.
    Memory,
    /// Counts or sizes past the guards ([`MOST_VERTICES`] and the others).
    Size,
    /// A null vertex, index, geometry or instance buffer address.
    Null,
    /// An input with no host copy whose title memory the CPU cannot read.
    InputUnreadable,
    /// A packed index buffer whose header neither title memory nor a host copy gives.
    PackedHeader,
}

impl Refusal {
    fn count(self) {
        count(match self {
            Refusal::VertexFormat => C::RefusedVertexFormat,
            Refusal::IndexFormat => C::RefusedIndexFormat,
            Refusal::Alignment => C::RefusedAlignment,
            Refusal::NoCopy => C::RefusedNoCopy,
            Refusal::Procedural => C::RefusedProcedural,
            Refusal::Layout => C::RefusedLayout,
            Refusal::Unreadable => C::RefusedUnreadable,
            Refusal::Header => C::RefusedHeader,
            Refusal::Cap => C::RefusedCap,
            Refusal::Memory => C::RefusedMemory,
            Refusal::Size => C::RefusedSize,
            Refusal::Null => C::RefusedNull,
            Refusal::InputUnreadable => C::RefusedInputUnreadable,
            Refusal::PackedHeader => C::RefusedPackedHeader,
        });
    }
}

// ---- reading title memory ----

/// A `T` of title memory at `at`; `None` if it is not readable.
fn read<T: Copy + Default>(at: u64) -> Option<T> {
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is plain data of that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    crate::host::read_into(at as *const u8, bytes).then_some(v)
}

// ---- what a call asks (read at the call) ----

/// A triangle geometry description (56 bytes) as the title gave it.
#[derive(Clone)]
struct Geometry {
    flags: u32,
    /// The transform's 48 bytes as read at the call (the title writes a record's transform before it
    /// hands the record to the call, and not again while it is in use: VODKA `Job::transforms`).
    transform: Option<[u32; 12]>,
    index_format: u32,
    vertex_format: u32,
    indices: u32,
    vertices: u32,
    ib: u64,
    vb: u64,
    /// The low 15 bits of the console's stride word.
    stride: u64,
    /// Bit 15 of it: corners 0 and 2 of a packed index buffer's triangles change places.
    swap: bool,
}

/// One structure of a call.
struct Job {
    /// The title's structure address: the key.
    dest: u64,
    top: bool,
    /// The title's D3D12 build flags (its bits above them dropped).
    flags: u32,
    count: u32,
    geometries: Vec<Geometry>,
    /// Top level: the title address of its 64-byte instance descriptions.
    instances: u64,
    /// Why it gets no host structure, found at the call.
    refused: Option<Refusal>,
    /// From a rehydrate call (a prebuilt structure).
    rehydrate: bool,
}

/// What a mark stands for.
enum Work {
    Builds(Vec<Job>),
    Copy { dest: u64, source: u64, mode: u32 },
}

/// The work of the marks not yet reached, by number, with the frame it was asked in.
static PENDING: Mutex<BTreeMap<u64, (u64, Work)>> = Mutex::new(BTreeMap::new());
static NEXT_MARK: AtomicU64 = AtomicU64::new(1);

/// Guards (a description past one is refused, never built): geometries of one bottom level,
/// instances of one top level, vertices and indices of one geometry, triangles of one bottom level,
/// a vertex stride, the bytes of one structure, of the scratch and decoded inputs of one call.
const MOST_GEOMETRIES: u32 = 4096;
const MOST_INSTANCES: u32 = 1 << 20;
const MOST_VERTICES: u32 = 1 << 24;
const MOST_INDICES: u32 = 3 << 24;
const MOST_TRIANGLES: u64 = 1 << 24;
const MOST_STRIDE: u64 = 4096;
const MOST_STRUCTURE: u64 = 256 << 20;
const MOST_CALL_SCRATCH: u64 = 512 << 20;
const MOST_CALL_DECODED: u64 = 256 << 20;
/// The bytes of one packed index buffer.
const MOST_PACKED: u64 = 64 << 20;
/// Threads of one pass of ours on a vertex or triangle each: 65535 groups of 64 (D3D12's most
/// groups of a dispatch).
const MOST_THREADS: u32 = 65535 * 64;

/// The 24-byte D3D12 inputs at `at` (type, flags, count, layout, pointer).
struct Header {
    top: bool,
    flags: u32,
    count: u32,
    descs: u64,
}

fn header(at: u64) -> Result<Header, Refusal> {
    let (Some(kind), Some(flags), Some(count), Some(layout), Some(descs)) =
        (read::<u32>(at), read::<u32>(at + 4), read::<u32>(at + 8), read::<u32>(at + 12), read::<u64>(at + 16))
    else {
        return Err(Refusal::Unreadable);
    };
    if count > 0 && layout != 0 {
        return Err(Refusal::Layout);
    }
    Ok(Header { top: kind == 0, flags: flags & 0x3F, count, descs })
}

/// The component bytes of a vertex format the host builds from (tier 1.1), `None` for others.
fn component(format: u32) -> Option<u64> {
    match format {
        6 | 16 | 24 => Some(4),
        10 | 34 | 13 | 37 | 11 | 35 => Some(2),
        28 | 31 | 49 | 51 => Some(1),
        _ => None,
    }
}

/// The bytes of one vertex of a format [`component`] takes.
fn vertex_bytes(format: u32) -> u64 {
    match format {
        6 => 12,
        16 | 10 | 13 | 11 => 8,
        34 | 37 | 35 | 24 | 28 | 31 => 4,
        _ => 2,
    }
}

/// The geometry description at `g`.
fn geometry(g: u64) -> Result<Geometry, Refusal> {
    let r = |at: u64| read::<u32>(at).ok_or(Refusal::Unreadable);
    let r64 = |at: u64| read::<u64>(at).ok_or(Refusal::Unreadable);
    if r(g)? != 0 {
        return Err(Refusal::Procedural);
    }
    let flags = r(g + 4)?;
    let transform = r64(g + 8)?;
    let (index_format, vertex_format) = (r(g + 16)?, r(g + 20)?);
    let (indices, vertices) = (r(g + 24)?, r(g + 28)?);
    let (ib, vb) = (r64(g + 32)?, r64(g + 40)?);
    let stride_word = r64(g + 48)?;
    let stride = stride_word & 0x7FFF;
    let swap = stride_word & 0x8000 != 0;
    let comp = component(vertex_format).ok_or(Refusal::VertexFormat)?;
    if vertices > 0 && stride % comp != 0 {
        return Err(Refusal::Alignment);
    }
    if !matches!(index_format, 0 | 57 | 42 | 53) {
        return Err(Refusal::IndexFormat);
    }
    if !sizes_ok(vertex_format, index_format, vertices, indices, stride) {
        return Err(Refusal::Size);
    }
    if (vertices > 0 && vb == 0) || (index_format != 0 && indices > 0 && ib == 0) {
        return Err(Refusal::Null);
    }
    let transform = match transform {
        0 => None,
        at => Some(read::<[u32; 12]>(at).ok_or(Refusal::Unreadable)?),
    };
    Ok(Geometry { flags, transform, index_format, vertex_format, indices, vertices, ib, vb, stride, swap })
}

/// The counts and stride of a geometry within the guards: vertices and indices not past theirs, a
/// stride that holds a vertex (one vertex may have any), whole triangles of indices (or of
/// vertices without indices).
fn sizes_ok(vertex_format: u32, index_format: u32, vertices: u32, indices: u32, stride: u64) -> bool {
    if vertices > MOST_VERTICES || indices > MOST_INDICES || stride > MOST_STRIDE {
        return false;
    }
    // One thread a vertex (format 16) or a triangle (16- and 32-bit indices; packed: a pair).
    if (vertex_format == 16 && vertices > MOST_THREADS) || indices / 3 > MOST_THREADS {
        return false;
    }
    if vertices > 1 && stride < vertex_bytes(vertex_format) {
        return false;
    }
    if index_format != 0 && indices > 0 && vertices == 0 {
        return false;
    }
    if index_format == 0 { vertices % 3 == 0 } else { indices % 3 == 0 || index_format == 53 }
}

/// The structure whose inputs are at `inputs`, built at `dest`.
fn job(dest: u64, inputs: u64) -> Job {
    let mut job = Job { dest, top: false, flags: 0, count: 0, geometries: Vec::new(), instances: 0, refused: None, rehydrate: false };
    let h = match header(inputs) {
        Ok(h) => h,
        Err(r) => {
            job.refused = Some(r);
            return job;
        }
    };
    (job.top, job.flags, job.count) = (h.top, h.flags, h.count);
    if h.top {
        if dest != 0 {
            count(C::SeenTop);
        }
        job.instances = h.descs;
        if h.count > MOST_INSTANCES {
            job.refused = Some(Refusal::Size);
        } else if job.count > 0 && h.descs == 0 {
            job.refused = Some(Refusal::Null);
        }
        return job;
    }
    if dest != 0 {
        count(C::SeenBottom);
    }
    if h.count > MOST_GEOMETRIES || (h.count > 0 && h.descs == 0) {
        job.refused = Some(if h.count > MOST_GEOMETRIES { Refusal::Size } else { Refusal::Null });
        return job;
    }
    for i in 0..u64::from(h.count) {
        match geometry(h.descs + i * 56) {
            Ok(g) => job.geometries.push(g),
            Err(r) => {
                job.refused = Some(r);
                job.geometries.clear();
                break;
            }
        }
    }
    let triangles: u64 =
        job.geometries.iter().map(|g| u64::from(if g.index_format == 0 { g.vertices } else { g.indices }) / 3).sum();
    if triangles > MOST_TRIANGLES {
        job.refused = Some(Refusal::Size);
        job.geometries.clear();
    }
    job
}

/// In the hook of `BuildRaytracingAccelerationStructureBatched2X(list, count, descs)`: 80-byte
/// descriptions (destination, then the inputs at +8).
pub(crate) fn called_build(count: u32, descs: u64) -> Option<Asked> {
    if !shadow() || descs == 0 {
        return None;
    }
    self::count(C::CallsBuild);
    let jobs: Vec<Job> = (0..u64::from(count.min(4096)))
        .filter_map(|i| {
            let d = descs + i * 80;
            read::<u64>(d).filter(|&dest| dest != 0).map(|dest| {
                let job = job(dest, d + 8);
                if only() {
                    for post in post_asks(d) {
                        answer_compacted(post, compacted_answer(&job));
                    }
                }
                job
            })
        })
        .collect();
    for j in &jobs {
        asked_at(j.dest, if j.flags & PERFORM_UPDATE != 0 { How::Update } else { How::Build }, j.top);
    }
    Some(Asked(Work::Builds(jobs)))
}

/// The compacted-size asks of the 80-byte build description at `d` (VODKA `post_asks`): a count at
/// +0x30 and at +0x38 an array of 16-byte asks (destination, type); the destinations of the
/// compacted-size ones (type 0). Others are counted and said once a type.
fn post_asks(d: u64) -> Vec<u64> {
    let (Some(n), Some(at)) = (read::<u32>(d + 0x30), read::<u64>(d + 0x38)) else { return Vec::new() };
    let mut asks = Vec::new();
    for p in 0..u64::from(n.min(16)) {
        let (Some(dest), Some(kind)) = (read::<u64>(at + p * 16), read::<u32>(at + p * 16 + 8)) else { continue };
        if dest == 0 {
            continue;
        }
        if kind == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE.0 as u32 {
            asks.push(dest);
            continue;
        }
        count(C::PostOther);
        static SAID: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.contains(&kind) {
            said.push(kind);
            tracing::warn!(
                target: "leonida_gpu::rt",
                kind,
                dest = format_args!("{dest:#x}"),
                "host ray tracing (only): the title asks post-build information of another type than the compacted size; not answered"
            );
        }
    }
    asks
}

/// The compacted size the title is told for `job` ([`only`]): the host's result size for its inputs
/// (D3D12's prebuild, which reads no address), on 256 bytes; 256 for one the host cannot size (the
/// title then makes a small range and copies into it: a copy names the source's host structure,
/// whatever its size, [`copied`]). The title allocates that much for the compacted copy and
/// nothing writes it (a copy names the source's host structure).
fn compacted_answer(job: &Job) -> u64 {
    let fallback = ALIGN;
    let Some(ready) = ready() else { return fallback };
    if job.refused.is_some() {
        return fallback;
    }
    let descs: Vec<D3D12_RAYTRACING_GEOMETRY_DESC> = job
        .geometries
        .iter()
        .map(|g| {
            let quantised = g.vertex_format == 16;
            let index = match g.index_format {
                0 => DXGI_FORMAT_UNKNOWN,
                53 => DXGI_FORMAT_R16_UINT,
                _ => DXGI_FORMAT_R32_UINT,
            };
            D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(g.flags as i32 & 3),
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        Transform3x4: u64::from(g.transform.is_some()) * 256,
                        IndexFormat: index,
                        VertexFormat: if quantised { DXGI_FORMAT_R32G32B32_FLOAT } else { DXGI_FORMAT(g.vertex_format as i32) },
                        IndexCount: if g.index_format == 0 { 0 } else { g.indices / 3 * 3 },
                        VertexCount: g.vertices,
                        IndexBuffer: u64::from(g.index_format != 0) * 256,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                            StartAddress: 256,
                            StrideInBytes: if quantised { 12 } else { g.stride },
                        },
                    },
                },
            }
        })
        .collect();
    let probe = inputs(job.top, job.flags & !PERFORM_UPDATE, job.count, &descs, 256);
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    // SAFETY: inputs whose descriptions live through the call; D3D12 reads no address.
    unsafe { ready.device.GetRaytracingAccelerationStructurePrebuildInfo(&probe, &mut info) };
    match info.ResultDataMaxSizeInBytes {
        0 => fallback,
        n => n.next_multiple_of(ALIGN),
    }
}

/// Writes the compacted size `size` the title asked into its 8 bytes at `dest` (title memory the
/// title reads back once its submission has run; written now, before the submission, as the
/// builder's program would have written it on the card). [`only`] alone: the one write of title
/// memory this file makes, counted apart from the shadow invariant.
fn answer_compacted(dest: u64, size: u64) {
    if !only() {
        return;
    }
    if crate::host::lua_write(dest as usize, &size.to_le_bytes()) {
        count(C::PostAnswered);
    } else {
        count(C::PostFailed);
    }
}

/// Phase 4 ([`only`]): a program that reads the title's structures by a view's address is about to
/// run: said once a program, counted. True to drop its dispatch (the title's structure memory is
/// never written): an unconverted walker; one `converted` (it traces our structures too, its sites)
/// runs and is said as a reader to keep feeding. `LEONIDA_RT_ONLY_READERS=run` lets all run.
pub(crate) fn title_structure_reader(hash: &str, converted: bool) -> bool {
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static RUN: OnceLock<bool> = OnceLock::new();
    let run = *RUN.get_or_init(|| std::env::var("LEONIDA_RT_ONLY_READERS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("run")));
    let drop = !run && !converted;
    count(if drop { C::ReaderDispatches } else { C::ReaderRuns });
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.iter().any(|h| h == hash) {
        seen.push(hash.to_owned());
        tracing::warn!(
            target: "leonida_gpu::rt",
            program = hash,
            converted,
            dropped = drop,
            "host ray tracing (only): a program reads the title's structures by a view's address (the title's \
             structures are not built); an unconverted walker is dropped unless LEONIDA_RT_ONLY_READERS=run"
        );
    }
    drop
}

/// Phase 4 ([`only`]): a dispatch of one of the structure builder's own programs (none is expected:
/// only the builder's calls, not made, record them). Said once.
pub(crate) fn builder_dispatch() {
    count(C::BuilderDispatches);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(target: "leonida_gpu::rt", "host ray tracing (only): a structure builder program is dispatched although its calls are not made")
    });
}

/// In the hook of `RehydrateRaytracingAccelerationStructureBatched2X(list, count, descs, cpu)`: 48-byte
/// descriptions (destination, then the inputs at +8), each a full build from its inputs (the
/// dehydrated bytes are not read).
pub(crate) fn called_rehydrate(count: u32, descs: u64) -> Option<Asked> {
    if !shadow() || descs == 0 {
        return None;
    }
    self::count(C::CallsRehydrate);
    let jobs: Vec<Job> = (0..u64::from(count.min(4096)))
        .filter_map(|i| {
            let d = descs + i * 48;
            read::<u64>(d).filter(|&dest| dest != 0).map(|dest| {
                let mut job = job(dest, d + 8);
                job.flags &= !0x20;
                job.rehydrate = true;
                job
            })
        })
        .collect();
    for j in &jobs {
        asked_at(j.dest, How::Rehydrate, j.top);
    }
    Some(Asked(Work::Builds(jobs)))
}

/// In the hook of `CopyRaytracingAccelerationStructure(list, dest, source, mode)`.
pub(crate) fn called_copy(dest: u64, source: u64, mode: u32) -> Option<Asked> {
    if !shadow() {
        return None;
    }
    count(C::CallsCopy);
    asked_at(dest, if mode == 1 { How::Compact } else { How::Copy }, false);
    Some(Asked(Work::Copy { dest, source, mode }))
}

/// What a call asked of the host structures, read before the DLL's own function runs (the
/// descriptions live only through the call) and marked in the list after it ([`after_call`]).
pub(crate) struct Asked(Work);

/// After the DLL's own function recorded its programs on `list`: the mark of `asked` goes after
/// them, so our passes and builds run behind the title's builder programs, whose binds made (and
/// brought up to date, as every bind does) the host copies of their inputs that we then only read.
pub(crate) fn after_call(list: usize, asked: Option<Asked>) {
    if let Some(Asked(work)) = asked {
        mark(list, work);
    }
}

/// Keeps `work` under a new number and puts the mark among the list's calls.
fn mark(list: usize, work: Work) {
    if list == 0 {
        count(C::NoList);
        return;
    }
    if stage() == Stage::Hooks {
        drop(work);
        count(C::Unmarked);
        report();
        return;
    }
    let id = NEXT_MARK.fetch_add(1, Ordering::Relaxed);
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).insert(id, (crate::frame::current(), work));
    crate::list::rt_mark(list as crate::object::This, id);
    report();
}

// ---- ready ----

/// A compute pass of ours (root signature in its source).
struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

struct Ready {
    device: ID3D12Device5,
    decode: Pass,
    indices: Pass,
    instances: Pass,
    positions: Pass,
    corners: Pass,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Ready {}
// SAFETY: as above.
unsafe impl Sync for Ready {}

/// The device's tier 1.1 and our passes; `None` without them (every build is skipped and every
/// dispatch that traces dropped). Said once.
fn ready() -> Option<&'static Ready> {
    static READY: OnceLock<Option<Ready>> = OnceLock::new();
    READY
        .get_or_init(|| {
            let made = make_ready();
            match &made {
                Ok(_) => tracing::info!(
                    target: "leonida_gpu::rt",
                    cap_mb = cap() >> 20,
                    steps = ?stage(),
                    inputs = ?inputs_mode(),
                    "host ray tracing (shadow): ready (tier 1.1); structures are built beside the title's own"
                ),
                Err(why) => tracing::warn!(
                    target: "leonida_gpu::rt",
                    why = %why,
                    "host ray tracing (shadow): not available; no host structure is built and programs that trace them are dropped"
                ),
            }
            made.ok()
        })
        .as_ref()
}

fn make_ready() -> Result<Ready, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let device: ID3D12Device5 = host.device.cast().map_err(|e| format!("no ID3D12Device5: {e}"))?;
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // SAFETY: the query writes its own structure of the given size.
    unsafe {
        device
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5, (&raw mut options).cast(), size_of_val(&options) as u32)
            .map_err(|e| format!("no options 5: {e}"))?;
    }
    if options.RaytracingTier.0 < D3D12_RAYTRACING_TIER_1_1.0 {
        return Err(format!("ray tracing tier {:#x}, 1.1 is needed", options.RaytracingTier.0));
    }
    let decode = pass(&host.device, DECODE).map_err(|e| format!("the index decode pass: {e}"))?;
    let indices = pass(&host.device, INDICES).map_err(|e| format!("the index clamp pass: {e}"))?;
    let positions = pass(&host.device, POSITIONS).map_err(|e| format!("the positions pass: {e}"))?;
    let instances = pass(&host.device, INSTANCES).map_err(|e| format!("the instance pass: {e}"))?;
    let corners = pass(&host.device, CORNERS).map_err(|e| format!("the corners pass: {e}"))?;
    Ok(Ready { device, decode, indices, instances, positions, corners })
}

fn pass(device: &ID3D12Device, source: &str) -> windows::core::Result<Pass> {
    let code = crate::host::compile(source, windows::core::s!("main"), windows::core::s!("cs_5_1"))?;
    // SAFETY: plain object creation; the code holds its root signature and lives through the calls.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
        let pso: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        })?;
        Ok(Pass { root, pso })
    }
}

impl Pass {
    fn bind(&self, l: &ID3D12GraphicsCommandList) {
        // SAFETY: an open list; the objects live as long as the process.
        unsafe {
            l.SetComputeRootSignature(&self.root);
            l.SetPipelineState(&self.pso);
        }
    }
}

// ---- structure memory ----

/// A slab's bytes, and the largest structure placed in one (larger ones get a buffer of their own).
const SLAB: u64 = 8 << 20;
const SLAB_MOST: u64 = 1 << 20;
/// D3D12's structure alignment.
const ALIGN: u64 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BYTE_ALIGNMENT as u64;
/// A buffer of its own is made on this.
const OWN_ALIGN: u64 = 64 << 10;

/// Free runs of a slab (offset, length), joined where they meet.
#[derive(Default)]
struct Runs(BTreeMap<u64, u64>);

impl Runs {
    fn whole(len: u64) -> Runs {
        let mut r = Runs::default();
        r.0.insert(0, len);
        r
    }

    /// The first run that holds `len` bytes, taken from its start.
    fn take(&mut self, len: u64) -> Option<u64> {
        let (&at, &run) = self.0.iter().find(|&(_, &run)| run >= len)?;
        self.0.remove(&at);
        if run > len {
            self.0.insert(at + len, run - len);
        }
        Some(at)
    }

    fn give(&mut self, mut at: u64, mut len: u64) {
        if let Some((&before, &run)) = self.0.range(..at).next_back()
            && before + run == at
        {
            self.0.remove(&before);
            at = before;
            len += run;
        }
        if let Some(&run) = self.0.get(&(at + len)) {
            self.0.remove(&(at + len));
            len += run;
        }
        self.0.insert(at, len);
    }

    fn free(&self) -> u64 {
        self.0.values().sum()
    }
}

struct Slab {
    resource: ID3D12Resource,
    gpu: u64,
    runs: Runs,
}

#[derive(Default)]
struct Memory {
    slabs: BTreeMap<u64, Slab>,
    next_slab: u64,
    /// Bytes of slabs and of buffers of their own: what the cap counts.
    slab_bytes: u64,
    own_bytes: u64,
    /// Bytes of the triangle pool's buffers ([`POOL`]), the one in use and grown-out ones waiting.
    pool_bytes: u64,
    /// Bytes of the structures placed (slab ranges and own buffers) and of the pool's copies, live
    /// or waiting in [`GRAVES`].
    placed: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Memory {}

static MEMORY: Mutex<Memory> = Mutex::new(Memory {
    slabs: BTreeMap::new(),
    next_slab: 0,
    slab_bytes: 0,
    own_bytes: 0,
    pool_bytes: 0,
    placed: 0,
});

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    MEMORY.lock().unwrap_or_else(|e| e.into_inner())
}

/// A buffer for structures, in the structures' state for good.
fn structure_buffer(size: u64) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a device-local buffer.
    let made = unsafe {
        host.device.CreateCommittedResource(
            &heap,
            crate::host::not_resident(),
            &desc,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            None,
            &mut buffer,
        )
    };
    let made = made
        .and_then(|()| buffer.as_ref().map_or(Ok(()), |b| crate::host::resident(&host.device, b)))
        .and_then(|()| crate::host::mapped(&host.device));
    if let Err(e) = made {
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 4 {
            tracing::warn!(target: "leonida_gpu::rt", error = %e, size, "host ray tracing (shadow): no structure buffer");
        }
        return None;
    }
    let buffer = buffer?;
    crate::host::name(&buffer, || format!("host ray-tracing structures {size:#x}"));
    Some(buffer)
}

/// Where a host structure lies: a range of a slab or a buffer of its own. When the last holder
/// lets go, its memory waits in [`GRAVES`] before it is given back.
struct Storage {
    resource: ID3D12Resource,
    gpu: u64,
    len: u64,
    /// The slab and the offset in it; `None`: a buffer of its own.
    slab: Option<(u64, u64)>,
    /// A build into it was submitted (in the queue's order, before anything submitted later).
    built: AtomicBool,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Storage {}
// SAFETY: as above.
unsafe impl Sync for Storage {}

impl Drop for Storage {
    fn drop(&mut self) {
        let grave = match self.slab {
            Some((slab, at)) => Grave::Range { slab, at, len: self.len },
            None => Grave::Own { resource: self.resource.clone(), len: self.len },
        };
        graves().push_back((crate::frame::current(), std::time::Instant::now(), grave));
    }
}

/// A structure's memory between its last holder and its release.
enum Grave {
    Range { slab: u64, at: u64, len: u64 },
    Own { resource: ID3D12Resource, len: u64 },
    /// A bottom level's copy in the triangle pool ([`PoolCopy`]), and a pool buffer grown out of.
    PoolRange { at: u64, len: u64 },
    PoolBuffer { resource: ID3D12Resource, len: u64 },
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Grave {}

/// Frames (and a second) a structure's memory waits before it is given back: every list that may
/// have named it has run by then.
const GRAVE_FRAMES: u64 = 8;
static GRAVES: Mutex<VecDeque<(u64, std::time::Instant, Grave)>> = Mutex::new(VecDeque::new());

fn graves() -> std::sync::MutexGuard<'static, VecDeque<(u64, std::time::Instant, Grave)>> {
    GRAVES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Memory for a structure of `size` bytes; `capacity`: the bytes to take (at least `size`).
fn storage(capacity: u64) -> Result<Arc<Storage>, Refusal> {
    let len = capacity.max(ALIGN).next_multiple_of(ALIGN);
    let mut guard = memory();
    let m = &mut *guard;
    if len <= SLAB_MOST {
        for (&id, slab) in m.slabs.iter_mut() {
            if let Some(at) = slab.runs.take(len) {
                let (resource, gpu) = (slab.resource.clone(), slab.gpu + at);
                m.placed += len;
                return Ok(Arc::new(Storage { resource, gpu, len, slab: Some((id, at)), built: AtomicBool::new(false) }));
            }
        }
        kept_presses(&m, SLAB);
        if m.slab_bytes + m.own_bytes + m.pool_bytes + SLAB > cap() {
            return Err(Refusal::Cap);
        }
        let resource = structure_buffer(SLAB).ok_or(Refusal::Memory)?;
        // SAFETY: a live buffer.
        let base = unsafe { resource.GetGPUVirtualAddress() };
        let id = m.next_slab;
        m.next_slab += 1;
        m.slab_bytes += SLAB;
        let mut runs = Runs::whole(SLAB);
        let at = runs.take(len).ok_or(Refusal::Memory)?;
        m.slabs.insert(id, Slab { resource: resource.clone(), gpu: base, runs });
        m.placed += len;
        return Ok(Arc::new(Storage { resource, gpu: base + at, len, slab: Some((id, at)), built: AtomicBool::new(false) }));
    }
    let len = len.next_multiple_of(OWN_ALIGN);
    kept_presses(&m, len);
    if m.slab_bytes + m.own_bytes + m.pool_bytes + len > cap() {
        return Err(Refusal::Cap);
    }
    drop(guard);
    let resource = structure_buffer(len).ok_or(Refusal::Memory)?;
    // SAFETY: a live buffer.
    let gpu = unsafe { resource.GetGPUVirtualAddress() };
    let mut m = memory();
    m.own_bytes += len;
    m.placed += len;
    Ok(Arc::new(Storage { resource, gpu, len, slab: None, built: AtomicBool::new(false) }))
}

// ---- the triangle pool (6d7f, `POOL-CONTRACT.md`) ----

/// Whether bottom levels keep their corners in the triangle pool and top levels an instance-to-copy
/// table, for the translated 6d7fe7745ab9c6d8 (`LEONIDA_RT_6D7F=1`, with `LEONIDA_RT_HOST=shadow`).
/// Off: no pool, and the program's pool words are 0 (its fallback).
pub(crate) fn pool_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| shadow() && std::env::var("LEONIDA_RT_6D7F").is_ok_and(|v| v.trim() == "1"))
}

/// The pool's first buffer, and the most it grows to (`LEONIDA_RT_POOL_MB`, default a quarter of
/// the cap: VODKA reserves 512 MB, but here the pool shares [`cap`] with the structures, and the boat
/// run's 256 MB pool with every bottom level's copy pushed them past it).
const POOL_FIRST: u64 = 32 << 20;
fn pool_most() -> u64 {
    static MOST: OnceLock<u64> = OnceLock::new();
    *MOST.get_or_init(|| {
        std::env::var("LEONIDA_RT_POOL_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n > 0)
            .map_or(cap() / 4, |mb| mb << 20)
    })
}

/// A copy the translated 6d7f's top levels did not name for so many [`keep_frames`] windows goes
/// ([`sweep`]; one window when memory is short).
const COPY_KEEP: u64 = 10;

/// The bytes of one copy most (a bottom level past it gets none: its hits take the fallback).
const MOST_COPY: u64 = 64 << 20;

/// The bytes of a copy of `triangles` triangles in `geometries` geometries (the contract's layout:
/// the count, the first triangles, the total, 36 bytes a triangle), on 16.
fn copy_bytes(geometries: u64, triangles: u64) -> u64 {
    (4 * (geometries + 2) + 36 * triangles).next_multiple_of(16)
}

/// One buffer of every bottom level's copy: grown (a bigger buffer, what the old one holds copied
/// to the same offsets on the card), never moved.
struct Pool {
    resource: Option<ID3D12Resource>,
    len: u64,
    runs: Runs,
    /// Bytes of live copies (and ones waiting in [`GRAVES`]), copies made, buffers made.
    used: u64,
    made: u64,
    grows: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pool {}

static POOL: Mutex<Pool> = Mutex::new(Pool { resource: None, len: 0, runs: Runs(BTreeMap::new()), used: 0, made: 0, grows: 0 });

fn pool() -> std::sync::MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

/// A bottom level's range of the pool, given back through [`GRAVES`] when the last holder lets go.
struct PoolCopy {
    at: u64,
    len: u64,
}

impl Drop for PoolCopy {
    fn drop(&mut self) {
        graves().push_back((crate::frame::current(), std::time::Instant::now(), Grave::PoolRange { at: self.at, len: self.len }));
    }
}

impl PoolCopy {
    /// The word an instance table holds for it: its offset in dwords, plus 1.
    fn word(&self) -> u32 {
        u32::try_from(self.at / 4 + 1).unwrap_or(0)
    }
}

/// A top level's instance-to-copy table: a range of a buffer of ours.
#[derive(Clone)]
pub(crate) struct CopiesTable {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) at: u64,
    pub(crate) len: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for CopiesTable {}
// SAFETY: as above.
unsafe impl Sync for CopiesTable {}

/// The pool's state in a list being recorded (buffers decay to common at each submission's end).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PoolState {
    Common,
    /// Read by shaders and copies (after our corner passes).
    Read,
    /// Written by the copy of a grow.
    CopyDest,
}

/// The pool's state by (list, its resets) and buffer: lists being recorded only.
static POOL_STATES: Mutex<Vec<((usize, u64), usize, PoolState)>> = Mutex::new(Vec::new());

fn pool_state(on: (usize, u64), buffer: &ID3D12Resource) -> PoolState {
    let key = buffer.as_raw() as usize;
    let mut v = POOL_STATES.lock().unwrap_or_else(|e| e.into_inner());
    // (A list reset since: its states are over.)
    v.retain(|e| e.0.0 != on.0 || e.0.1 == on.1);
    v.iter().find(|e| e.0 == on && e.1 == key).map_or(PoolState::Common, |e| e.2)
}

fn set_pool_state(on: (usize, u64), buffer: &ID3D12Resource, state: PoolState) {
    let key = buffer.as_raw() as usize;
    let mut v = POOL_STATES.lock().unwrap_or_else(|e| e.into_inner());
    match v.iter_mut().find(|e| e.0 == on && e.1 == key) {
        Some(e) => e.2 = state,
        None => v.push((on, key, state)),
    }
    if v.len() > 4096 {
        v.drain(..2048);
    }
}

fn state_bits(state: PoolState) -> D3D12_RESOURCE_STATES {
    match state {
        PoolState::Common => D3D12_RESOURCE_STATE_COMMON,
        PoolState::Read => {
            D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_COPY_SOURCE.0)
        }
        PoolState::CopyDest => D3D12_RESOURCE_STATE_COPY_DEST,
    }
}

/// A copy of `len` bytes in the pool, growing it if need be (the grow's copy recorded on `list`).
/// `None`: past [`MOST_COPY`], past the pool's most or the cap, or no buffer.
///
/// A grow's copy runs where `list` is submitted: a list recorded before it but submitted after
/// writes its corners into the old buffer (those copies read the fallback until rewritten), and
/// one submitted before it that rewrote a copy below the old end has it overwritten by the old
/// bytes. Both only at a grow, a few times a run.
fn pool_copy(list: &HostList, len: u64) -> Option<Arc<PoolCopy>> {
    if len > MOST_COPY {
        count(C::PoolTooBig);
        return None;
    }
    let mut p = pool();
    if let Some(at) = p.runs.take(len) {
        return Some(placed_copy(&mut p, at, len));
    }
    let old_len = p.len;
    let mut new_len = (old_len * 2).max(POOL_FIRST);
    while new_len - old_len < len {
        new_len *= 2;
    }
    if new_len > pool_most() {
        count(C::PoolFull);
        return None;
    }
    {
        let m = memory();
        kept_presses(&m, new_len);
        if m.slab_bytes + m.own_bytes + m.pool_bytes + new_len > cap() {
            drop(m);
            count(C::PoolFull);
            return None;
        }
    }
    let host = crate::host::host()?;
    let new = host.uav_buffer(new_len)?;
    crate::host::name(&new, || format!("host ray-tracing triangle pool {new_len:#x}"));
    let on = list_key(list);
    if let Some(old) = p.resource.take() {
        // What the old buffer holds, at the same offsets (the old one's state here: common or read,
        // both of which a copy reads from).
        // SAFETY: an open list; both buffers are ours and live while the list holds them.
        unsafe { list.list.CopyBufferRegion(&new, 0, &old, 0, old_len) };
        set_pool_state(on, &new, PoolState::CopyDest);
        list.keep(&old);
        graves().push_back((crate::frame::current(), std::time::Instant::now(), Grave::PoolBuffer { resource: old, len: old_len }));
    }
    list.keep(&new);
    p.runs.give(old_len, new_len - old_len);
    p.resource = Some(new);
    p.len = new_len;
    p.grows += 1;
    memory().pool_bytes += new_len;
    let at = p.runs.take(len)?;
    Some(placed_copy(&mut p, at, len))
}

fn placed_copy(p: &mut Pool, at: u64, len: u64) -> Arc<PoolCopy> {
    p.used += len;
    p.made += 1;
    memory().placed += len;
    Arc::new(PoolCopy { at, len })
}

/// For a dispatch of the translated 6d7f (`crate::draw`, user-data kind `USER_RT_POOL`): the pool's
/// buffer, whole, which `list` keeps. `None` with the pool off or not made yet (the word is 0).
pub(crate) fn pool_view(list: &HostList) -> Option<CopiesTable> {
    if !pool_on() {
        return None;
    }
    let p = pool();
    let buffer = p.resource.clone()?;
    list.keep_once(&buffer);
    Some(CopiesTable { buffer, at: 0, len: p.len })
}

/// For a dispatch of the translated 6d7f (user-data kind `USER_RT_COPIES + k`): the instance table
/// of the top level the view at title address `title` names, as [`tlas`] finds it. `None`: the
/// pool off, no such top level, or one whose instances were not translated on the GPU.
pub(crate) fn copies_view(list: &HostList, title: u64) -> Option<CopiesTable> {
    if !pool_on() || title == 0 {
        return None;
    }
    let b = {
        let map = map_read();
        map.as_ref()?.get(&title)?.readable(list_key(list)).filter(|b| b.top)?.clone()
    };
    traced_by_6d7f(title);
    let t = b.copies.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    list.keep_once(&t.buffer);
    count(C::CopiesBound);
    Some(t)
}

/// The title addresses of the top levels the translated 6d7f traces ([`copies_view`]): the bottom
/// levels their instances name are the ones whose corners it reads ([`read_backs`]).
static TRACED: Mutex<Option<std::collections::HashSet<u64>>> = Mutex::new(None);

fn traced_by_6d7f(title: u64) {
    let mut t = TRACED.lock().unwrap_or_else(|e| e.into_inner());
    let t = t.get_or_insert_with(Default::default);
    if t.len() > 4096 {
        t.clear();
    }
    t.insert(title);
}

fn is_traced(title: u64) -> bool {
    TRACED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|t| t.contains(&title))
}

fn any_traced() -> bool {
    TRACED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|t| !t.is_empty())
}

/// Whether a bottom level a top level the translated 6d7f traces last named at frame `pooled` (0:
/// never) keeps (or gets) a copy at `frame`: named within [`keep_frames`], or no such top level
/// known yet.
fn wanted_copy(pooled: u64, frame: u64) -> bool {
    !any_traced() || (pooled > 0 && frame.saturating_sub(pooled) < keep_frames())
}

/// The corners of `steps`' bottom levels with a copy, into the pool ([`CORNERS`], a dispatch a
/// geometry, from the inputs as their builds read them). True if our pass was bound.
fn corner_passes(ready: &Ready, list: &HostList, jobs: &[Job], steps: &[Step]) -> bool {
    let Some(buffer) = pool().resource.clone() else { return false };
    // SAFETY: live buffers.
    let (base, size) = unsafe { (buffer.GetGPUVirtualAddress(), buffer.GetDesc().Width) };
    let l = &list.list;
    let on = list_key(list);
    let mut bound = false;
    for s in steps.iter().filter(|s| !s.built.top) {
        let Some(copy) = s.built.copy() else { continue };
        let descs = &s.plan.descs;
        let triangles: Vec<u32> = descs.iter().map(desc_triangles).collect();
        let total: u64 = triangles.iter().map(|&t| u64::from(t)).sum();
        let need = copy_bytes(descs.len() as u64, total);
        if need > copy.len || !inside(base + copy.at, need, base, size, "a bottom level's corners") {
            continue;
        }
        if !bound {
            let from = state_bits(pool_state(on, &buffer));
            let to_write = crate::host::transition(&buffer, from, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            // SAFETY: an open list; the pool in the state this list left it in.
            unsafe { l.ResourceBarrier(&[to_write]) };
            ready.corners.bind(l);
            bound = true;
        }
        let job = &jobs[s.plan.job];
        let mut first = 0u32;
        for (g, d) in descs.iter().enumerate() {
            // SAFETY: triangle descriptions (made only so, [`plan_bottom`]).
            let t = unsafe { d.Anonymous.Triangles };
            let index_kind = match t.IndexFormat {
                DXGI_FORMAT_R16_UINT => 2u32,
                DXGI_FORMAT_R32_UINT => 4,
                _ => 0,
            };
            // (No vertices: no triangle is read; the pool stands in for the views.)
            let vb = if t.VertexBuffer.StartAddress == 0 { base } else { t.VertexBuffer.StartAddress };
            let ib = if index_kind == 0 || t.IndexBuffer == 0 { vb } else { t.IndexBuffer };
            let transform = job.geometries.get(g).and_then(|g| g.transform);
            let mut constants = [0u32; 28];
            constants[..13].copy_from_slice(&[
                triangles[g],
                (ib & 15) as u32,
                index_kind,
                (vb & 15) as u32,
                t.VertexBuffer.StrideInBytes as u32,
                t.VertexFormat.0 as u32,
                t.VertexCount,
                copy.at as u32,
                first,
                g as u32,
                descs.len() as u32,
                total as u32,
                u32::from(transform.is_some()),
            ]);
            if let Some(m) = transform {
                constants[16..28].copy_from_slice(&m);
            }
            let groups = triangles[g].div_ceil(64).max(1);
            note(list, || format!("corners: {} triangles of geometry {g} into the pool at {:#x}", triangles[g], copy.at));
            // SAFETY: an open list; the inputs (as the build reads them) and the pool live while the
            // list holds them.
            unsafe {
                l.SetComputeRoot32BitConstants(0, 28, constants.as_ptr().cast(), 0);
                l.SetComputeRootShaderResourceView(1, ib & !15);
                l.SetComputeRootShaderResourceView(2, vb & !15);
                l.SetComputeRootUnorderedAccessView(3, base);
                #[cfg(feature = "diagnostics")]
                let timed = crate::host::progtime::build_begin(list);
                l.Dispatch(groups, 1, 1);
                #[cfg(feature = "diagnostics")]
                crate::host::progtime::build_end(list, timed, crate::host::progtime::Step::Copy);
            }
            first += triangles[g];
        }
        count(C::CornerCopies);
        add(C::CornerTriangles, total);
    }
    if bound {
        let to_read = crate::host::transition(&buffer, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, state_bits(PoolState::Read));
        // SAFETY: an open list; written as unordered access above.
        unsafe { l.ResourceBarrier(&[to_read]) };
        set_pool_state(on, &buffer, PoolState::Read);
        list.keep(&buffer);
    }
    bound
}

/// A geometry's triangles as its build takes them.
fn desc_triangles(d: &D3D12_RAYTRACING_GEOMETRY_DESC) -> u32 {
    // SAFETY: triangle descriptions (made only so).
    let t = unsafe { d.Anonymous.Triangles };
    if t.IndexFormat == DXGI_FORMAT_UNKNOWN { t.VertexCount / 3 } else { t.IndexCount / 3 }
}

// ---- the map ----

/// A host structure as built.
struct Built {
    storage: Arc<Storage>,
    /// The bytes of the structure (its build's result size).
    size: u64,
    top: bool,
    /// The title's flags it was built with (update bit dropped), and whether it takes updates.
    flags: u32,
    updatable: bool,
    /// The geometry's or instances' layout ([`signature`]).
    signature: u64,
    /// The host list it was recorded on and that list's resets then ([`HostList::resets`]), and its
    /// place among all the structures recorded ([`SEQ`]).
    recorded_on: (usize, u64),
    seq: u64,
    /// The frame it was last built, named by a top level or bound in.
    used: AtomicU64,
    /// Top level: the bottom levels its instances name, as of the submission of its build.
    holds: Mutex<Vec<Arc<Built>>>,
    /// Top level: its instances were translated on the GPU ([`INSTANCES`]): `holds` is every bottom
    /// level it could name, and which it named comes back by [`read_backs`].
    gpu_instances: AtomicBool,
    /// Bottom level: its copy in the triangle pool ([`POOL`]), if it has one (let go when no top
    /// level the translated 6d7f traces names it lately, [`sweep`]).
    copy: Mutex<Option<Arc<PoolCopy>>>,
    /// Bottom level: the frame a top level the translated 6d7f traces last named it ([`read_backs`];
    /// 0: never), carried over to the builds after it at its address.
    pooled: AtomicU64,
    /// Top level: its instance-to-copy table (`POOL-CONTRACT.md`), a range of our buffer: the
    /// buffer, the offset, the bytes.
    copies: Mutex<Option<CopiesTable>>,
    /// Bottom level: the decoded index buffers it was last built or updated from, kept for its updates
    /// ([`refit_reuse`]); gone with it.
    indices: Mutex<Option<Arc<Kept>>>,
}

impl Built {
    /// Whether a list may read it: a build of its memory was submitted, or it was recorded on `list`
    /// itself (before what reads it).
    fn readable_on(&self, list: (usize, u64)) -> bool {
        self.readable_before(list, u64::MAX)
    }

    /// [`Built::readable_on`] for a top level's build of place `seq` on `list`, which reads the
    /// bottom levels it names: only one recorded before it on the same list counts.
    fn readable_before(&self, list: (usize, u64), seq: u64) -> bool {
        self.storage.built.load(Ordering::Acquire) || (self.recorded_on == list && self.seq < seq)
    }
}

/// The place of each structure recorded among all of them.
static SEQ: AtomicU64 = AtomicU64::new(1);

/// What the map holds for a title address: the newest host structure, the one before it in other
/// memory (still readable while the newest's first build is on its way), and whether its memory is
/// another address's too (a copy made it so: no update or rebuild in place then).
struct Entry {
    now: Arc<Built>,
    before: Option<Arc<Built>>,
    shared: bool,
    /// How the newest came to be here, and the frame it did (for the missed addresses' notes).
    how: How,
    since: u64,
    /// The bytes the title gave the structure here (its prebuild's result size for inputs like
    /// these, [`prebuilt`]); 0: not known.
    title_size: u64,
}

/// How a structure came to an address: the title's call that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Build,
    Update,
    Rehydrate,
    Copy,
    Compact,
}

/// What the title's calls asked at an address (build, update, rehydrate or copy destination), kept
/// for the missed addresses' notes ([`missed`]): the first and last frame asked, how last, how many
/// times, and whether a top level. Cleared past a quarter million addresses.
#[derive(Debug, Clone, Copy)]
struct AskedAt {
    first: u64,
    last: u64,
    how: How,
    times: u64,
    top: bool,
}

static ASKED: Mutex<Option<HashMap<u64, AskedAt>>> = Mutex::new(None);

fn asked_at(dest: u64, how: How, top: bool) {
    let frame = crate::frame::current();
    let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let a = a.get_or_insert_with(HashMap::new);
    if a.len() > 1 << 18 {
        a.clear();
    }
    let e = a.entry(dest).or_insert(AskedAt { first: frame, last: frame, how, times: 0, top });
    (e.last, e.how, e.top) = (frame, how, top);
    e.times += 1;
}

fn asked(dest: u64) -> Option<AskedAt> {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|a| a.get(&dest).copied())
}

impl Entry {
    /// The structure a list may read here: the newest, or the one before.
    fn readable(&self, list: (usize, u64)) -> Option<&Arc<Built>> {
        self.readable_before(list, u64::MAX)
    }

    /// As [`Entry::readable`], for what is recorded before place `seq` ([`Built::readable_before`]).
    fn readable_before(&self, list: (usize, u64), seq: u64) -> Option<&Arc<Built>> {
        if self.now.readable_before(list, seq) {
            return Some(&self.now);
        }
        self.before.as_ref().filter(|b| b.readable_before(list, seq))
    }
}

static MAP: RwLock<Option<HashMap<u64, Entry>>> = RwLock::new(None);

/// Bumped under the map's write lock at each taking of it ([`TableBase`]).
static MAP_GEN: AtomicU64 = AtomicU64::new(0);

fn map_write() -> std::sync::RwLockWriteGuard<'static, Option<HashMap<u64, Entry>>> {
    let m = MAP.write().unwrap_or_else(|e| e.into_inner());
    MAP_GEN.fetch_add(1, Ordering::AcqRel);
    m
}

fn map_read() -> std::sync::RwLockReadGuard<'static, Option<HashMap<u64, Entry>>> {
    MAP.read().unwrap_or_else(|e| e.into_inner())
}

/// The title's prebuild answers (its builder's own sizes, `crate::bvh`'s pass-through hook): the
/// result size by the inputs' layout and flags ([`signature`]; the size depends on nothing else).
static PREBUILT: Mutex<Option<HashMap<(u64, u32), u64>>> = Mutex::new(None);

/// After the builder's `GetRaytracingAccelerationStructurePrebuildInfo(inputs, stream, info)`
/// answered the title: the result size it gave (the first qword at `info`) for the inputs at
/// `inputs`, kept for [`title_size`]. Reads only.
pub(crate) fn prebuilt(inputs: u64, info: u64) {
    if !shadow() || inputs == 0 || info == 0 {
        return;
    }
    let Some(size) = read::<u64>(info).filter(|&n| n > 0) else { return };
    let j = job(0, inputs);
    if j.refused.is_some() {
        return;
    }
    let key = (signature(j.top, j.count, &j.geometries), j.flags & !PERFORM_UPDATE);
    let mut p = PREBUILT.lock().unwrap_or_else(|e| e.into_inner());
    let p = p.get_or_insert_with(HashMap::new);
    if p.len() > 1 << 16 {
        p.clear();
    }
    p.insert(key, size);
    count(C::Prebuilt);
}

/// The bytes the title gave `job`'s structure: its prebuild's answer for such inputs, 0 if none was
/// seen.
fn title_size(job: &Job) -> u64 {
    let key = (signature(job.top, job.count, &job.geometries), job.flags & !PERFORM_UPDATE);
    PREBUILT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| p.get(&key).copied()).unwrap_or(0)
}

/// Structures the title made at `made` (address, the bytes it gave there, 0 not known): an entry
/// whose title range one of them lies in, or that lies in one's range, stood in memory the title has
/// since freed and given out again (its frees are not seen): it can be named no more and leaves the
/// map (not into the left set). Only ranges known by the title's own sizes are compared.
fn reused(m: &mut HashMap<u64, Entry>, made: &[(u64, u64)]) {
    if made.is_empty() {
        return;
    }
    let dead = overlapped(m.iter().map(|(&k, e)| (k, e.title_size)), made);
    for k in &dead {
        m.remove(k);
    }
    add(C::Reused, dead.len() as u64);
}

/// [`reused`]'s test: of the `entries` (address, title bytes, 0 not known), those a structure made
/// at one of `made` (the same) overlaps: one of them lies in the entry's range, or the entry in one
/// of theirs. An entry at one of their addresses is not.
fn overlapped(entries: impl Iterator<Item = (u64, u64)>, made: &[(u64, u64)]) -> Vec<u64> {
    let mut new: Vec<(u64, u64)> = made.to_vec();
    new.sort_unstable();
    entries
        .filter(|&(k, size)| {
            if new.binary_search_by_key(&k, |n| n.0).is_ok() {
                return false;
            }
            let i = new.partition_point(|n| n.0 <= k);
            // A new one inside this one's range; this one inside the new one just below it.
            let inside_old = size > 0 && new.get(i).is_some_and(|n| n.0 < k.saturating_add(size));
            let inside_new = i > 0 && new[i - 1].1 > 0 && k < new[i - 1].0.saturating_add(new[i - 1].1);
            inside_old || inside_new
        })
        .map(|(k, _)| k)
        .collect()
}

/// The title's structure at `dest` gets no host structure (any it had ends).
fn gone(dest: u64) {
    if map_write().as_mut().and_then(|m| m.remove(&dest)).is_some() {
        left_map([dest]);
    }
}

/// Addresses that were in the map and left it (evicted or refused since), with the frame they left,
/// for the masked instances' reasons ([`Miss`]); forgotten when the title builds there again.
/// Cleared past a million.
static LEFT: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);

/// Bumped under [`LEFT`]'s lock at each change of it ([`TableBase`]).
static LEFT_GEN: AtomicU64 = AtomicU64::new(0);

fn left_map(keys: impl IntoIterator<Item = u64>) {
    let frame = crate::frame::current();
    let mut left = LEFT.lock().unwrap_or_else(|e| e.into_inner());
    let left = left.get_or_insert_with(Default::default);
    if left.len() > 1 << 20 {
        left.clear();
    }
    left.extend(keys.into_iter().map(|k| (k, frame)));
    LEFT_GEN.fetch_add(1, Ordering::AcqRel);
}

/// The frame `key` left the map, if it did and is not back.
fn left_at(key: u64) -> Option<u64> {
    LEFT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|l| l.get(&key).copied())
}

/// The addresses that left the map since frame `since`, newest first, `most` at most (the GPU
/// table's left rows, [`gpu_top`]).
fn left_since(since: u64, most: usize) -> Vec<u64> {
    let left = LEFT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(l) = left.as_ref() else { return Vec::new() };
    let mut v: Vec<(u64, u64)> = l.iter().filter(|e| *e.1 >= since).map(|(&k, &f)| (f, k)).collect();
    if v.len() > most {
        v.select_nth_unstable_by(most, |a, b| b.cmp(a));
        v.truncate(most);
    }
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.into_iter().map(|e| e.1).collect()
}

fn back_in_map(key: u64) {
    if let Some(left) = LEFT.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        && left.remove(&key).is_some()
    {
        LEFT_GEN.fetch_add(1, Ordering::AcqRel);
    }
}

fn has_left(key: u64) -> bool {
    LEFT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|l| l.contains_key(&key))
}

/// Why an instance got mask 0 ([`instances`], and on the GPU [`INSTANCES`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Miss {
    /// Its address was never in the map (no build, rehydrate or copy of ours there).
    Unknown,
    /// It was, and was evicted or refused since.
    Left,
    /// In the map but not yet readable ahead of this top level (built later, or on a list not yet
    /// submitted).
    NotReadable,
    /// It names a top level.
    Top,
}

fn miss(m: Miss) {
    count(match m {
        Miss::Unknown => C::MissUnknown,
        Miss::Left => C::MissLeft,
        Miss::NotReadable => C::MissNotReadable,
        Miss::Top => C::MissTop,
    });
}

fn list_key(list: &HostList) -> (usize, u64) {
    (std::ptr::from_ref(list) as usize, list.resets())
}

/// A structure not used for so many frames leaves the map (the title's frees are not seen).
const STALE_FRAMES: u64 = 600;

/// The placed bytes past which idle structures leave the map ([`sweep`]): seven eighths of the cap
/// (`LEONIDA_RT_HOST_MB`); the longest idle go until three quarters of it ([`relieved_bytes`]).
/// (At half the cap, the boat run evicted thousands that the top levels named again.)
fn pressure_bytes() -> u64 {
    cap() / 8 * 7
}

fn relieved_bytes() -> u64 {
    cap() / 4 * 3
}

/// A structure no top level's instances named, no build made and no program bound for so many frames
/// is idle (`LEONIDA_RT_HOST_KEEP_FRAMES`, default 60), and leaves the map when memory is short
/// ([`pressure_bytes`]; the title's frees are not seen). One named again later is masked in the top
/// levels until the title builds it anew (counted as masked instances).
fn keep_frames() -> u64 {
    static KEEP: OnceLock<u64> = OnceLock::new();
    *KEEP.get_or_init(|| {
        std::env::var("LEONIDA_RT_HOST_KEEP_FRAMES").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n > 0).unwrap_or(60)
    })
}

// ---- at the mark ----

/// The mark `id` is reached on `list` (`crate::list::sync`): its work is recorded there. True if
/// our passes set the list's compute root signature and pipeline.
pub(crate) fn marked(list: &HostList, id: u64) -> bool {
    let work = PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    let Some((_, work)) = work else {
        count(C::MarksLost);
        return false;
    };
    let mut t = cpu::start();
    sweep();
    cpu::lap(cpu::SWEEP, &mut t);
    report();
    cpu::lap(cpu::REPORT, &mut t);
    match work {
        Work::Builds(jobs) => {
            let Some(ready) = ready() else { return false };
            if stage() < Stage::Decode {
                add(C::Skipped, jobs.len() as u64);
                return false;
            }
            let r = record(ready, list, jobs, &mut t);
            cpu::lap(cpu::REST, &mut t);
            cpu::frame_line();
            r
        }
        Work::Copy { dest, source, mode } => {
            copied(dest, source, mode);
            false
        }
    }
}

/// A copy (D3D12's clone 0 or compaction 1): the destination names the source's host structure (no
/// host copy is made: it is not compacted, and nothing builds into it while it is shared).
fn copied(dest: u64, source: u64, mode: u32) {
    if dest == source {
        return;
    }
    let mut m = map_write();
    let m = m.get_or_insert_with(HashMap::new);
    if mode > 1 {
        count(C::RefusedCopyMode);
        if m.remove(&dest).is_some() {
            left_map([dest]);
        }
        return;
    }
    let Some(s) = m.get_mut(&source) else {
        // A copy of an address we hold nothing for: the destination has nothing either.
        count(C::CopyNoSource);
        if m.remove(&dest).is_some() {
            left_map([dest]);
        }
        return;
    };
    s.shared = true;
    let now = s.now.clone();
    let frame = crate::frame::current();
    now.used.store(frame, Ordering::Relaxed);
    let how = if mode == 1 { How::Compact } else { How::Copy };
    m.insert(dest, Entry { now, before: None, shared: true, how, since: frame, title_size: 0 });
    reused(m, &[(dest, 0)]);
    back_in_map(dest);
    count(C::Aliased);
}

/// A bottom level's geometry as the host builds it, before the decoded buffers' addresses are known.
struct Plan {
    job: usize,
    descs: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    /// Packed index buffers to decode: (geometry, the copy's address on 16 bytes, the bias, triangles,
    /// swap, the buffer's bytes).
    decodes: Vec<(usize, u64, u32, u32, bool, u32)>,
    /// 16- and 32-bit index buffers, made 32-bit with every index inside the vertices ([`INDICES`]):
    /// (geometry, the copy's address on 16 bytes, the bias, triangles, the bytes of an index).
    clamps: Vec<(usize, u64, u32, u32, u32)>,
    /// Quantised positions to decode: (geometry, the header's copy address on 16 bytes, the bias,
    /// vertices, stride).
    positions: Vec<(usize, u64, u32, u32, u32)>,
    /// Each geometry's vertices.
    vertices: Vec<u32>,
    /// Top level: the upload memory of its instances (host address, CPU pointer).
    instances: Option<(u64, usize)>,
    signature: u64,
    /// Where each decoded or clamped index buffer was put: (geometry, host address), decodes then clamps.
    places: Vec<(usize, u64)>,
    /// An update that takes its index buffers from the structure standing there ([`refit_reuse`]): that
    /// structure and what it kept.
    reuse: Option<(Arc<Built>, Arc<Kept>)>,
    /// Verify mode: an update whose fresh index buffers are compared with these, which it would have reused.
    check: Option<Arc<Kept>>,
}

impl Plan {
    fn new(job: usize) -> Plan {
        Plan {
            job,
            descs: Vec::new(),
            decodes: Vec::new(),
            clamps: Vec::new(),
            positions: Vec::new(),
            vertices: Vec::new(),
            instances: None,
            signature: 0,
            places: Vec::new(),
            reuse: None,
            check: None,
        }
    }
}

/// The bytes [`INDICES`] writes for `triangles` triangles, on 256 bytes.
fn decoded_clamped(triangles: u32) -> u64 {
    (u64::from(triangles) * 12).next_multiple_of(256)
}

/// The bytes [`DECODE`] writes for `triangles` triangles, on 256 bytes: 12 a pair.
fn decoded_indices(triangles: u32) -> u64 {
    (u64::from(triangles.div_ceil(2)) * 12).next_multiple_of(256)
}

fn decoded_positions(vertices: u32) -> u64 {
    (u64::from(vertices) * 12).next_multiple_of(256)
}

/// The bytes of title memory one call reads into the list's upload memory at most.
const MOST_CALL_TITLE: u64 = 128 << 20;

/// Which input of a geometry [`input_of`] is asked for (for the breakdown of what is missing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input {
    Vertices,
    Positions,
    Indices,
    Packed,
}

/// The host address our passes and builds read `[at, at + len)` of title memory at: in the host copy
/// the title's own binds made (a buffer's or a window's, `crate::shadow::peek_held`: read only,
/// never made, written or brought up to date for us), or else read from title memory now into the
/// list's upload memory ([`Inputs`]). Our mark follows the title's builder programs in the list
/// ([`after_call`]), so the copy they bound is there and holds what the title's GPU work wrote.
/// `taken`: the bytes of title memory the call read so far.
fn input_of(list: &HostList, at: u64, len: u64, taken: &mut u64, input: Input) -> Result<u64, Refusal> {
    let mode = inputs_mode();
    let index = matches!(input, Input::Indices | Input::Packed);
    let held = if mode == Inputs::Title {
        Err(crate::shadow::Unheld::Nothing)
    } else if index && filled_window() {
        crate::shadow::peek_held_filled(at, len.max(1)).map(|h| {
            window_chosen(at, len, input, &h);
            h.copy
        })
    } else {
        crate::shadow::peek_held(at, len.max(1))
    };
    let held = match held {
        Ok(c) if c.offset_in(at).is_some() && c.left(at) >= len => {
            if index
                && index_from_title()
                && c.never_filled(at, len)
                && let Some(gpu) = index_title_bytes(list, at, len, taken)
            {
                return Ok(gpu);
            }
            list.keep(&c.buffer);
            count(if c.is_window() { C::FromWindows } else { C::FromCopies });
            return Ok(c.gpu(at));
        }
        Ok(_) => crate::shadow::Unheld::WindowsShort,
        Err(why) => why,
    };
    if mode == Inputs::Copies {
        return Err(Refusal::NoCopy);
    }
    if *taken + len > MOST_CALL_TITLE {
        return Err(Refusal::Size);
    }
    let (gpu, data) = list.scratch(len.max(1)).ok_or(Refusal::Memory)?;
    // SAFETY: `len` bytes of the list's upload memory, held until it is reset.
    let out = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    if !crate::host::read_into(at as *const u8, out) {
        unreadable(at, len, input, held);
        return Err(Refusal::InputUnreadable);
    }
    *taken += len;
    count(C::FromTitle);
    add(C::TitleBytes, len);
    Ok(gpu)
}

/// BTA (16 Dec 2026), `LEONIDA_RT_FILLED_WINDOW` (on; `=0`: the window asked of last, as before; by turns under
/// `LEONIDA_AB`): an index input's copy is, of the windows that hold its range, one that shows bytes there
/// before one that never took any (`crate::shadow::peek_held_filled`; read only). rp-ref4/5, rp-idx1: index
/// buffers decoded to all zeros from a copy at another address than the build before had, their title memory
/// unreadable (bytes only the card has).
fn filled_window() -> bool {
    crate::toggled!("LEONIDA_RT_FILLED_WINDOW")
}

/// Since the last report: index inputs given another window than the one asked of last; those with several
/// windows of which none shows bytes; those whose only window shows none.
static WINDOW_CHOICE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn window_chosen(at: u64, len: u64, input: Input, h: &crate::shadow::Held) {
    if h.windows == 0 {
        return;
    }
    if h.skipped.is_none() {
        if h.unfilled == h.windows {
            WINDOW_CHOICE[if h.windows > 1 { 1 } else { 2 }].fetch_add(1, Ordering::Relaxed);
        }
        return;
    }
    WINDOW_CHOICE[0].fetch_add(1, Ordering::Relaxed);
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) >= 20 {
        return;
    }
    let Some(skipped) = &h.skipped else { return };
    let tell = |c: &crate::shadow::Shadow| {
        let ((id, used), (start, span)) = (c.told(), c.span());
        format!("window {id} of {start:#x}+{span:#x} at host {:#x}, last asked for at {used}", c.gpu(at))
    };
    tracing::warn!(
        target: "leonida_gpu::rt",
        "LEONIDA_RT_FILLED_WINDOW: index input {at:#x}+{len:#x} ({input:?}) of {} windows ({} never filled there): taken {} (shows bytes there), \
         not {} (never filled there)",
        h.windows,
        h.unfilled,
        tell(&h.copy),
        tell(skipped),
    );
}

fn window_line(frames: u64) {
    let n: Vec<u64> = WINDOW_CHOICE.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect();
    if n.iter().all(|&v| v == 0) {
        return;
    }
    let f = frames.max(1) as f64;
    tracing::info!(
        target: "leonida_gpu::rt",
        "host ray tracing index inputs' windows (LEONIDA_RT_FILLED_WINDOW) per frame: {:.2} given a window that shows bytes and not the one asked \
         of last ({} in all); no window showing bytes: {:.2} of several, {:.2} of one (ranges with a whole 64 KiB block only)",
        n[0] as f64 / f,
        n[0],
        n[1] as f64 / f,
        n[2] as f64 / f,
    );
}

/// BTA (16 Dec 2026), `LEONIDA_RT_INDEX_FROM_TITLE=1` (off unless set since rp-idx1: the ranges it is for are
/// not readable by the CPU, their bytes only the card has; by turns under `LEONIDA_AB`): an index input
/// whose range the host copy surely never took (`crate::shadow::Shadow::never_filled`) is read from title
/// memory now into the list's upload memory, as an input with no copy is: the copy held nothing there, and the
/// decode gave indices that were all 0 (rp-ref4/5: geometries of 32-42 thousand packed triangles, built and
/// updated from zeros). Nothing is written to the copy or to title memory.
fn index_from_title() -> bool {
    crate::asked!("LEONIDA_RT_INDEX_FROM_TITLE")
}

/// Since the last report: index inputs taken from title memory for want of bytes in their copy, their bytes,
/// those left with the copy: title memory unreadable, the call's title bytes used up, no upload memory.
static INDEX_TITLE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// [`index_from_title`]'s read: the host address of `len` bytes at `at` in the list's upload memory.
fn index_title_bytes(list: &HostList, at: u64, len: u64, taken: &mut u64) -> Option<u64> {
    let got = (|| {
        if *taken + len > MOST_CALL_TITLE {
            return Err(3);
        }
        let (gpu, data) = list.scratch(len.max(1)).ok_or(4_usize)?;
        // SAFETY: `len` bytes of the list's upload memory, held until it is reset.
        let out = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
        if crate::host::read_into(at as *const u8, out) { Ok(gpu) } else { Err(2) }
    })();
    match got {
        Ok(_) => {
            *taken += len;
            INDEX_TITLE[0].fetch_add(1, Ordering::Relaxed);
            INDEX_TITLE[1].fetch_add(len, Ordering::Relaxed);
        }
        Err(why) => {
            INDEX_TITLE[why].fetch_add(1, Ordering::Relaxed);
        }
    }
    got.ok()
}

fn index_title_line(frames: u64) {
    let n: Vec<u64> = INDEX_TITLE.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect();
    if n.iter().all(|&v| v == 0) {
        return;
    }
    let f = frames.max(1) as f64;
    tracing::info!(
        target: "leonida_gpu::rt",
        "host ray tracing index inputs read from title memory because their copy never took the range (LEONIDA_RT_INDEX_FROM_TITLE) per \
         frame: {:.2} inputs, {:.1} KB; left with the copy, in all: {} title memory unreadable, {} past the call's title bytes, {} no upload \
         memory",
        n[0] as f64 / f,
        n[1] as f64 / 1024.0 / f,
        n[2],
        n[3],
        n[4],
    );
}

/// An input with no host copy whose title memory the CPU cannot read: counted by why there is no
/// copy, and the first ones said with what the memory is (cheap: one query each, only then).
fn unreadable(at: u64, len: u64, input: Input, held: crate::shadow::Unheld) {
    count(match held {
        crate::shadow::Unheld::BufferNoCopy => C::UnheldBuffer,
        crate::shadow::Unheld::WindowsShort => C::UnheldShort,
        crate::shadow::Unheld::Nothing => C::UnheldNothing,
    });
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) >= 24 {
        return;
    }
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size; the query reads nothing of the memory.
    let known = unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } != 0;
    tracing::info!(
        target: "leonida_gpu::rt",
        at = format_args!("{at:#x}"),
        len,
        input = ?input,
        copy = ?held,
        state = format_args!("{:#x}", if known { m.State } else { 0 }),
        protect = format_args!("{:#x}", if known { m.Protect } else { 0 }),
        kind = format_args!("{:#x}", if known { m.Type } else { 0 }),
        region = format_args!("{:#x}+{:#x}", m.BaseAddress as usize, m.RegionSize),
        "host ray tracing: an input with no host copy that the CPU cannot read (the first 24 are said)"
    );
}

/// A bottom level's geometries in host form: addresses of the host copies, the transforms in the
/// list's upload memory; what is to be decoded.
fn plan_bottom(list: &HostList, k: usize, job: &Job, taken: &mut u64) -> Result<Plan, Refusal> {
    let mut plan = Plan::new(k);
    for (n, g) in job.geometries.iter().enumerate() {
        plan.vertices.push(g.vertices);
        let comp = component(g.vertex_format).ok_or(Refusal::VertexFormat)?;
        let quantised = g.vertex_format == 16;
        let mut vertex_gpu = 0;
        if g.vertices > 0 {
            let len = u64::from(g.vertices - 1) * g.stride + vertex_bytes(g.vertex_format);
            if quantised {
                let header = g.vb.checked_sub(POSITIONS_HEADER).ok_or(Refusal::Header)?;
                read::<[u32; 8]>(header).ok_or(Refusal::Header)?;
                let gpu = input_of(list, header, POSITIONS_HEADER + len, taken, Input::Positions)?;
                if (gpu + POSITIONS_HEADER) % comp != 0 {
                    return Err(Refusal::Alignment);
                }
                plan.positions.push((n, gpu & !15, (gpu & 15) as u32, g.vertices, g.stride as u32));
            } else {
                vertex_gpu = input_of(list, g.vb, len, taken, Input::Vertices)?;
                if vertex_gpu % comp != 0 {
                    return Err(Refusal::Alignment);
                }
            }
        }
        let (index_host, index_count, index_gpu) = match g.index_format {
            0 => (DXGI_FORMAT_UNKNOWN, 0, 0),
            57 | 42 => {
                // Made 32-bit by [`INDICES`], an index past the vertices taking its triangle out (the
                // builder reads no vertex past them then).
                let size = if g.index_format == 57 { 2 } else { 4 };
                let gpu = input_of(list, g.ib, u64::from(g.indices) * size, taken, Input::Indices)?;
                if gpu % size != 0 {
                    return Err(Refusal::Alignment);
                }
                let triangles = g.indices / 3;
                plan.clamps.push((n, gpu & !15, (gpu & 15) as u32, triangles, size as u32));
                (DXGI_FORMAT_R32_UINT, triangles * 3, 0)
            }
            _ => {
                // 53, the packed format ([`geometry`] takes no other).
                let mut len = crate::bvh::packed_indices(g.ib);
                if inputs_mode() != Inputs::Title
                    && let Ok(c) = crate::shadow::peek_held(g.ib, 12)
                    && c.offset_in(g.ib).is_some()
                    && c.left(g.ib) >= 12
                {
                    // The copy the title's builder program bound holds the header as its GPU work
                    // left it (the CPU's may be old or unreadable): the pass reads the header there
                    // and keeps inside the bytes given, here to the copy's end.
                    let to_end = c.left(g.ib).min(MOST_PACKED);
                    len = to_end;
                    count(C::PackedToCopyEnd);
                }
                if len == 0 {
                    return Err(Refusal::PackedHeader);
                }
                if len > MOST_PACKED {
                    return Err(Refusal::Size);
                }
                let bytes = u32::try_from(len).ok().filter(|&n| n <= u32::MAX - 16).ok_or(Refusal::Size)?;
                let gpu = input_of(list, g.ib, len, taken, Input::Packed)?;
                if gpu % 4 != 0 {
                    return Err(Refusal::Alignment);
                }
                plan.decodes.push((n, gpu & !15, (gpu & 15) as u32, g.indices / 3, g.swap, bytes));
                (DXGI_FORMAT_R16_UINT, g.indices / 3 * 3, 0)
            }
        };
        let transform = match g.transform {
            Some(bytes) => {
                let (gpu, data) = list.scratch(48).ok_or(Refusal::Memory)?;
                // SAFETY: 48 bytes of the list's upload memory, held until it is reset.
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<u8>(), data, 48) };
                gpu
            }
            None => 0,
        };
        plan.descs.push(D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(g.flags as i32 & 3),
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: transform,
                    IndexFormat: index_host,
                    VertexFormat: if quantised { DXGI_FORMAT_R32G32B32_FLOAT } else { DXGI_FORMAT(g.vertex_format as i32) },
                    IndexCount: index_count,
                    VertexCount: g.vertices,
                    IndexBuffer: index_gpu,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: vertex_gpu,
                        StrideInBytes: if quantised { 12 } else { g.stride },
                    },
                },
            },
        });
    }
    plan.signature = signature(false, job.count, &job.geometries);
    Ok(plan)
}

/// A stable signature of a structure's layout, for whether an update may be made in place (VODKA,
/// larp #5464): the level, the count and each geometry's formats, counts, flags and transform.
fn signature(top: bool, count: u32, geometries: &[Geometry]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    top.hash(&mut h);
    count.hash(&mut h);
    if !top {
        geometries.len().hash(&mut h);
        for g in geometries {
            (g.flags & 3, g.vertex_format, g.vertices, g.index_format, g.indices, g.transform.is_some()).hash(&mut h);
        }
    }
    h.finish()
}

/// The title's flags without compaction (none in this phase: VODKA's Xid 109 on updated compacted
/// structures never arises) or the update bit.
const ALLOW_UPDATE: u32 = 0x1;
const ALLOW_COMPACTION: u32 = 0x2;
const PREFER_FAST_TRACE: u32 = 0x4;
const PREFER_FAST_BUILD: u32 = 0x8;
const PERFORM_UPDATE: u32 = 0x20;

/// Whether an update of a structure built `(top, updatable, flags, signature)` may be made in place
/// with `PERFORM_UPDATE` for one asked with `flags` and `signature` (VODKA `update_compatible`).
fn update_compatible(existing: (bool, bool, u32, u64), top: bool, flags: u32, signature: u64) -> bool {
    let mask = !(PERFORM_UPDATE | ALLOW_COMPACTION);
    existing.0 == top && existing.1 && (existing.2 & mask) == (flags & mask) && existing.3 == signature
}

/// The host build flags of the title's `flags`: no compaction; `PREFER_FAST_TRACE` (instead of fast
/// build) on top levels only (VODKA #66: on bottom levels it grows them and leaves holes and sun leaks).
fn host_flags(top: bool, flags: u32) -> u32 {
    let flags = flags & !ALLOW_COMPACTION;
    if top { (flags & !PREFER_FAST_BUILD) | PREFER_FAST_TRACE } else { flags }
}

fn inputs(
    top: bool,
    flags: u32,
    count: u32,
    descs: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    instances: u64,
) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: if top {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
        },
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(host_flags(top, flags) as i32),
        NumDescs: if top { count } else { descs.len() as u32 },
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: if top {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: instances }
        } else {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: descs.as_ptr() }
        },
    }
}

/// One build, decided.
struct Step {
    plan: Plan,
    built: Arc<Built>,
    update: bool,
    scratch: u64,
    scratch_size: u64,
}

/// BTA (15 Dec 2026), `LEONIDA_RT_REFIT_REUSE=1` (off by default; by turns under `LEONIDA_AB`): an update of a
/// bottom level is built from the decoded index buffers of the build (or update) before it, and its index
/// buffers are not decoded again. An update may not change a structure's triangles' indices (D3D12's rule, and
/// what makes an update one), so the buffers decoded then hold what a decode now would give; quantised positions
/// are decoded as before, every time. Reused only where the update is made as one, of the very structure the
/// buffers were kept with, with the same layout ([`signature`]: each geometry's formats and counts).
///
/// `LEONIDA_RT_REFIT_REUSE=2`: verify mode. Nothing is reused: every update decodes as before and is built from
/// what it decoded, and each index buffer it would have reused is compared with the fresh one on the card
/// ([`COMPARE`]); the line counts the buffers compared and those that differed.
///
/// (armed, on, verify). Armed (the switch is set at all, or named in `LEONIDA_AB`): decoded index buffers are
/// kept with their structures, so that a phase with the switch on finds them. The call's whole decoded buffer
/// is kept while a structure made from it lives, within [`refit_most`] and the room under the cap ([`cap`]);
/// all are let go when the structures need the room ([`kept_presses`]).
fn refit_reuse() -> (bool, bool, bool) {
    static SET: OnceLock<(bool, bool)> = OnceLock::new();
    let on = crate::asked!("LEONIDA_RT_REFIT_REUSE");
    #[cfg(feature = "diagnostics")]
    let named = crate::ab::pick("LEONIDA_RT_REFIT_REUSE").is_some();
    #[cfg(not(feature = "diagnostics"))]
    let named = false;
    let (set, verify) = *SET.get_or_init(|| {
        let v = std::env::var("LEONIDA_RT_REFIT_REUSE").ok();
        (v.as_deref().is_some_and(|v| v != "0"), v.as_deref().map(str::trim) == Some("2"))
    });
    (on || named || set, on, verify)
}

/// Asks the state of this module's switches that go by `LEONIDA_AB` and are read at each use (each build call's
/// update decisions, each index input): for `crate::ab`, which calls a switch nobody asked through a round of
/// phases unfollowed, and no build call comes before the world.
#[cfg(feature = "diagnostics")]
pub(crate) fn follow_switches() {
    let _ = (refit_reuse(), index_from_title(), filled_window());
}

/// Set where structures or the pool find the kept buffers in the way of the cap: all are let go at the next
/// call's builds ([`shed_kept`]).
static SHED: AtomicBool = AtomicBool::new(false);

/// Whether `more` bytes of structures would pass the cap with the kept buffers counted: then those go.
fn kept_presses(m: &Memory, more: u64) {
    let kept = KEPT_BYTES.load(Ordering::Relaxed);
    if kept > 0 && m.slab_bytes + m.own_bytes + m.pool_bytes + more + kept > cap() {
        SHED.store(true, Ordering::Relaxed);
    }
}

/// Lets go of every kept buffer (their memory goes when the lists that hold them are reset).
fn shed_kept() {
    if !SHED.swap(false, Ordering::Relaxed) {
        return;
    }
    REFIT[6].fetch_add(1, Ordering::Relaxed);
    if let Some(m) = map_read().as_ref() {
        for e in m.values() {
            for b in std::iter::once(&e.now).chain(e.before.as_ref()) {
                *b.indices.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
    }
}

/// Verify mode's pass: `bytes` bytes (whole dwords, at least one) of t0 against t1, 16 dwords a thread; the
/// dwords that differ are added to the first dword of row `slot` of u0 (16 bytes a row), the least of their
/// places is its second. `mode` 1: dwords 0..`bytes` of u0 are made empty rows instead. `mode` 2, after the
/// compares: thread 0 puts the kept and the fresh dword of the row's place into its third and fourth. `mode` 3
/// ([`zero_count`]): the dwords of t1 that are not 0 are added to the row's first instead.
/// No load is past `bytes` (HLSL's `&&` evaluates both sides, and the root views have no bounds: the first
/// version read up to 4 KiB past a piece, off the end of its buffer where the piece was the last, 15 Dec).
const COMPARE: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), SRV(t1), UAV(u0)"
cbuffer C : register(b0) { uint bytes; uint slot; uint mode; uint p0; };
ByteAddressBuffer kept : register(t0);
ByteAddressBuffer fresh : register(t1);
RWByteAddressBuffer outb : register(u0);
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (mode == 1u) {
        if (id.x < bytes) outb.Store(4u * id.x, (id.x & 3u) == 1u ? 0xFFFFFFFFu : 0u);
        return;
    }
    if (mode == 3u) {
        uint some = 0u;
        for (uint j = 0u; j < 16u; j++) {
            uint oj = 4u * (16u * id.x + j);
            uint v = fresh.Load(min(oj, bytes - 4u));
            if (oj < bytes && v != 0u) some++;
        }
        if (some != 0u) {
            uint had;
            outb.InterlockedAdd(16u * slot, some, had);
        }
        return;
    }
    if (mode == 2u) {
        uint found = outb.Load(16u * slot + 4u);
        uint where = 4u * min(found, bytes / 4u - 1u);
        uint2 both = uint2(kept.Load(where), fresh.Load(where));
        if (id.x == 0u && found != 0xFFFFFFFFu) outb.Store2(16u * slot + 8u, both);
        return;
    }
    uint differ = 0u;
    uint first = 0xFFFFFFFFu;
    for (uint k = 0u; k < 16u; k++) {
        uint w = 16u * id.x + k;
        uint o = 4u * w;
        uint at = min(o, bytes - 4u);
        uint a = kept.Load(at);
        uint b = fresh.Load(at);
        if (o < bytes && a != b) {
            differ++;
            first = min(first, w);
        }
    }
    if (differ != 0u) {
        uint was;
        outb.InterlockedAdd(16u * slot, differ, was);
        outb.InterlockedMin(16u * slot + 4u, first);
    }
}
"#;

/// [`COMPARE`]'s pass, made when verify mode first needs it (`None`: it could not be made; said once).
fn compare_pass() -> Option<&'static Pass> {
    struct Made(Option<Pass>);
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Made {}
    // SAFETY: as above.
    unsafe impl Sync for Made {}
    static PASS: OnceLock<Made> = OnceLock::new();
    PASS.get_or_init(|| {
        let made = crate::host::host().ok_or_else(|| "no host device".to_string()).and_then(|h| pass(&h.device, COMPARE).map_err(|e| e.to_string()));
        if let Err(e) = &made {
            tracing::warn!(target: "leonida_gpu::rt", "LEONIDA_RT_REFIT_REUSE=2: no compare pass, nothing is verified: {e}");
        }
        Made(made.ok())
    })
    .0
    .as_ref()
}

/// A call's compares on their way back: the frame, when, the read-back buffer, the compares, whether the list
/// was submitted.
struct Compared {
    frame: u64,
    when: std::time::Instant,
    back: ID3D12Resource,
    count: u64,
    done: Arc<AtomicBool>,
    checked: Vec<Checked>,
    /// [`zero_count`]'s: a row's first dword is the dwords not 0.
    zeros: bool,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Compared {}

static COMPARED: Mutex<Vec<Compared>> = Mutex::new(Vec::new());

/// Records verify mode's compares on `list`, after the decodes (the fresh buffers are readable): (the kept
/// buffer's address, the fresh one's, the bytes). True if the passes ran (the list's compute root signature
/// and pipeline are then ours).
fn compare_passes(list: &HostList, compares: &[(u64, u64, u32)], checked: Vec<Checked>, zeros: bool) -> bool {
    let n = compares.len() as u64;
    let (Some(pass), Some(host)) = (compare_pass(), crate::host::host()) else { return false };
    if n == 0 {
        return false;
    }
    let (Some(out), Some(back)) = (host.uav_buffer(16 * n), host.read_back_buffer(16 * n)) else { return false };
    let l = &list.list;
    // SAFETY: a live buffer.
    let out_gpu = unsafe { out.GetGPUVirtualAddress() };
    pass.bind(l);
    // SAFETY: an open list; the kept buffers, the fresh one and ours live while the list holds them; each range
    // read lies in its buffer (the bytes its decode wrote, then and now).
    unsafe {
        let clear = [4 * n as u32, 0, 1, 0];
        l.SetComputeRoot32BitConstants(0, 4, clear.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, compares[0].0);
        l.SetComputeRootShaderResourceView(2, compares[0].1);
        l.SetComputeRootUnorderedAccessView(3, out_gpu);
        l.Dispatch((4 * n as u32).div_ceil(64).max(1), 1, 1);
        l.ResourceBarrier(&[crate::indirect::uav_barrier()]);
        for (slot, &(kept, fresh, bytes)) in compares.iter().enumerate() {
            let constants = [bytes, slot as u32, if zeros { 3 } else { 0 }, 0];
            l.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, kept);
            l.SetComputeRootShaderResourceView(2, fresh);
            l.Dispatch(compare_groups(bytes), 1, 1);
        }
        l.ResourceBarrier(&[crate::indirect::uav_barrier()]);
        for (slot, &(kept, fresh, bytes)) in compares.iter().enumerate().filter(|_| !zeros) {
            let constants = [bytes, slot as u32, 2, 0];
            l.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, kept);
            l.SetComputeRootShaderResourceView(2, fresh);
            l.Dispatch(1, 1, 1);
        }
        l.ResourceBarrier(&[crate::indirect::uav_barrier()]);
        l.ResourceBarrier(&[crate::host::transition(&out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyBufferRegion(&back, 0, &out, 0, 16 * n);
    }
    list.keep(&out);
    list.keep(&back);
    let done = Arc::new(AtomicBool::new(false));
    let submitted = done.clone();
    list.defer_host(move || submitted.store(true, Ordering::Release));
    COMPARED.lock().unwrap_or_else(|e| e.into_inner()).push(Compared {
        frame: crate::frame::current(),
        when: std::time::Instant::now(),
        back,
        count: n,
        done,
        checked,
        zeros,
    });
    true
}

/// BTA (15 Dec 2026), `LEONIDA_RT_ZERO_COUNT=1` (off unless set; costs a small pass a decoded index buffer):
/// counts the index buffers our passes decoded or clamped that came out all zeros (a mesh has no such indices:
/// the source's host copy held nothing yet when the pass ran, rp-ref4), and says the first 20.
fn zero_count() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_RT_ZERO_COUNT").is_some_and(|v| v == "1"))
}

/// Since the last report: index buffers looked at, those all zeros.
static ZEROS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static SAID_ZEROS: AtomicU64 = AtomicU64::new(0);

fn zero_line(frames: u64) {
    let n: Vec<u64> = ZEROS.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect();
    if n[0] == 0 {
        return;
    }
    let f = frames.max(1) as f64;
    tracing::info!(
        target: "leonida_gpu::rt",
        "host ray tracing decoded index buffers that came out all zeros (LEONIDA_RT_ZERO_COUNT) per frame: {:.2} of {:.1} looked at ({} in all)",
        n[1] as f64 / f,
        n[0] as f64 / f,
        n[1],
    );
}

/// [`COMPARE`]'s thread groups for `bytes` bytes: 16 dwords a thread, 64 threads a group.
fn compare_groups(bytes: u32) -> u32 {
    bytes.div_ceil(4).div_ceil(16).div_ceil(64).max(1)
}

/// Reads the compares whose lists have surely run ([`read_backs`]' rule).
fn compared_backs(frame: u64) {
    let due: Vec<Compared> = {
        let mut backs = COMPARED.lock().unwrap_or_else(|e| e.into_inner());
        if backs.is_empty() {
            return;
        }
        backs.retain(|b| b.done.load(Ordering::Acquire) || frame.saturating_sub(b.frame) < STALE_FRAMES);
        let (due, wait): (Vec<Compared>, Vec<Compared>) = backs
            .drain(..)
            .partition(|b| b.done.load(Ordering::Acquire) && frame >= b.frame + GRAVE_FRAMES && b.when.elapsed().as_secs_f64() >= 1.0);
        *backs = wait;
        due
    };
    for b in due {
        let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: (16 * b.count) as usize };
        // SAFETY: a read-back buffer of ours the GPU wrote; read only while mapped.
        if unsafe { b.back.Map(0, Some(&range), Some(&mut data)) }.is_err() || data.is_null() {
            continue;
        }
        // SAFETY: `count` rows of 4 dwords of the mapping, copied out before the unmap.
        let words: Vec<u32> = unsafe { std::slice::from_raw_parts(data.cast::<u32>(), 4 * b.count as usize) }.to_vec();
        // SAFETY: as mapped above; nothing written.
        unsafe { b.back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 })) };
        if b.zeros {
            ZEROS[0].fetch_add(b.count, Ordering::Relaxed);
            for (row, c) in words.chunks_exact(4).zip(&b.checked) {
                if row[0] != 0 {
                    continue;
                }
                ZEROS[1].fetch_add(1, Ordering::Relaxed);
                if SAID_ZEROS.fetch_add(1, Ordering::Relaxed) < 20 {
                    tracing::warn!(
                        target: "leonida_gpu::rt",
                        "LEONIDA_RT_ZERO_COUNT: all zeros: structure {:#x} geometry {}, {} path, {} triangles, {}, decoded at frame {} from the \
                         copy at {:#x}+{}",
                        c.dest,
                        c.geometry,
                        c.path,
                        c.triangles,
                        if c.kept_frame == 1 { "an update" } else { "a build" },
                        b.frame,
                        c.now.0,
                        c.now.1,
                    );
                }
            }
            continue;
        }
        REFIT[4].fetch_add(b.count, Ordering::Relaxed);
        REFIT[5].fetch_add(differing(&words), Ordering::Relaxed);
        for (row, c) in words.chunks_exact(4).zip(&b.checked) {
            if row[0] == 0 || SAID_MISMATCHES.fetch_add(1, Ordering::Relaxed) >= 20 {
                continue;
            }
            tracing::warn!(target: "leonida_gpu::rt", "{}", mismatch_text(c, row, b.frame));
        }
    }
}

/// Mismatches said so far (the first 20 are).
static SAID_MISMATCHES: AtomicU64 = AtomicU64::new(0);

/// A mismatch's line: `row` is the compare's row (dwords that differ, the first's place, kept, fresh).
fn mismatch_text(c: &Checked, row: &[u32], frame: u64) -> String {
    let format = match (c.path, c.index_bytes) {
        ("decode", _) => "packed (format 53)".to_string(),
        (_, n) => format!("{}-bit", 8 * n),
    };
    let dwords = if c.path == "decode" { c.triangles.div_ceil(2) * 3 } else { c.triangles * 3 };
    format!(
        "LEONIDA_RT_REFIT_REUSE=2 mismatch: structure {:#x} geometry {}, {} path, {} triangles, indices {format}: {} of {dwords} dwords differ, \
         the first dword {}: kept {:#010x}, fresh {:#010x}; decoded for the kept ones at frame {} from the copy at {:#x}+{}, for this update at \
         frame {frame} from {:#x}+{} ({}; whether that copy's bytes were refreshed in between is not known here)",
        c.dest,
        c.geometry,
        c.path,
        c.triangles,
        row[0],
        row[1],
        row[2],
        row[3],
        c.kept_frame,
        c.then.0,
        c.then.1,
        c.now.0,
        c.now.1,
        if c.then == c.now { "the same place" } else { "another place" },
    )
}

/// The compares that found a difference: rows of 4 dwords, the first the dwords that differ.
fn differing(words: &[u32]) -> u64 {
    words.chunks_exact(4).filter(|row| row[0] != 0).count() as u64
}

/// The most bytes of decoded buffers kept for updates (`LEONIDA_RT_REFIT_KEEP_MB`, 128 by default).
fn refit_most() -> u64 {
    static MOST: OnceLock<u64> = OnceLock::new();
    *MOST.get_or_init(|| std::env::var("LEONIDA_RT_REFIT_KEEP_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(128) << 20)
}

/// A call's decoded buffer, kept past its list for the structures made from it.
struct KeptBuffer {
    resource: ID3D12Resource,
    bytes: u64,
    /// The list its decodes were recorded on ([`list_key`]), and whether that list was submitted since: only
    /// then, or on that very list, has a later reader the decoded bytes before it (15 Dec: an update recorded
    /// on another list in the frame of an in-place rebuild read zeros, rp-ref4).
    recorded_on: (usize, u64),
    submitted: Arc<AtomicBool>,
}

impl Drop for KeptBuffer {
    fn drop(&mut self) {
        KEPT_BYTES.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// A bottom level's decoded index buffers: their buffer, the layout they were decoded for and where each is
/// (geometry, host address), as [`Plan::places`].
struct Kept {
    buffer: Arc<KeptBuffer>,
    signature: u64,
    places: Vec<(usize, u64)>,
    /// What each was decoded from (the copy's address on 16 bytes, the bias), and the frame.
    sources: Vec<(u64, u32)>,
    frame: u64,
}

/// What verify mode says of a compare that differed: the structure's title address, the geometry, the path
/// ("decode": packed, "clamp"), the triangles, the bytes of an index (0: packed), the source then and now (the
/// copy's address on 16 bytes, the bias), the frame the kept ones were decoded.
struct Checked {
    dest: u64,
    geometry: usize,
    path: &'static str,
    triangles: u32,
    index_bytes: u32,
    then: (u64, u32),
    now: (u64, u32),
    kept_frame: u64,
}

/// Bytes of the buffers kept ([`KeptBuffer`]).
static KEPT_BYTES: AtomicU64 = AtomicU64::new(0);
/// Since the last report: index buffers reused by updates, index buffers decoded for updates, buffers not kept
/// for want of room, updates dropped because another structure stood there by the time they were made.
/// Verify mode: buffers compared and read back, those of them that differed. Then: times all were let go.
/// Then, updates that decoded afresh: the kept ones' list not submitted yet; a source at another place.
static REFIT: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Whether a kept buffer's decodes run before what `on` records now: their list was submitted, or is `on`.
fn kept_written(submitted: bool, recorded_on: (usize, u64), on: (usize, u64)) -> bool {
    submitted || recorded_on == on
}

/// Whether what was kept (`kept`, with its layout `kept_signature`) is, buffer for buffer, what a plan of layout
/// `signature` would decode for `geometries` (its decodes', then its clamps').
fn kept_fits(kept: &[(usize, u64)], kept_signature: u64, signature: u64, geometries: impl Iterator<Item = usize>) -> bool {
    !kept.is_empty() && kept_signature == signature && kept.iter().map(|k| k.0).eq(geometries)
}

/// The refits' line, with the report.
fn refit_line(frames: u64) {
    let n: Vec<u64> = REFIT.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect();
    if n.iter().all(|&v| v == 0) {
        return;
    }
    let f = frames.max(1) as f64;
    tracing::info!(
        target: "leonida_gpu::rt",
        "host ray tracing updates' index buffers (LEONIDA_RT_REFIT_REUSE) per frame: {:.1} reused, {:.1} decoded, {:.1} compared with the kept \
         ones of which {:.2} mismatched ({} in all); {} decoded buffers not kept for want of room, {} updates dropped (another structure stood \
         there when they were made), all kept let go {} times for the cap; updates that decoded afresh \
         because the kept ones' list was not submitted yet {}, because a source copy was at another place {}; kept now {} MB of at most {}",
        n[0] as f64 / f,
        n[1] as f64 / f,
        n[4] as f64 / f,
        n[5] as f64 / f,
        n[5],
        n[2],
        n[3],
        n[6],
        n[7],
        n[8],
        KEPT_BYTES.load(Ordering::Relaxed) >> 20,
        refit_most() >> 20,
    );
}

/// A marker on `list` for the device-removed report (diagnostics with `LEONIDA_D3D12_DRED`).
fn note(list: &HostList, what: impl FnOnce() -> String) {
    #[cfg(feature = "diagnostics")]
    list.note_op(|| format!("host ray tracing: {}", what()));
    #[cfg(not(feature = "diagnostics"))]
    let _ = (list, what);
}

/// The bytes of a plan's decoded inputs ([`DECODE`], [`INDICES`], [`POSITIONS`]).
fn decoded_bytes(p: &Plan) -> u64 {
    p.decodes.iter().map(|d| decoded_indices(d.3)).sum::<u64>()
        + p.clamps.iter().map(|c| decoded_clamped(c.3)).sum::<u64>()
        + p.positions.iter().map(|q| decoded_positions(q.3)).sum::<u64>()
}

/// Records the passes that decode `plans`' inputs into `buffer` (at `base`, in the order
/// [`record`] gave them their places); true if any ran (the list's compute root signature and
/// pipeline are then ours).
fn decode_passes(ready: &Ready, list: &HostList, plans: &[Plan], buffer: &ID3D12Resource, base: u64, size: u64) -> bool {
    let l = &list.list;
    let mut passes = false;
    // (What earlier shaders of the list wrote into the inputs' copies is there.)
    // SAFETY: an open list.
    unsafe { l.ResourceBarrier(&[crate::indirect::uav_barrier()]) };
    let mut at = 0u64;
    let mut bound = 0;
    for p in plans {
        for &(g, source, bias, triangles, swap, bytes) in &p.decodes {
            if !inside(base + at, decoded_indices(triangles), base, size, "decoded indices") {
                return passes;
            }
            if bound != 1 {
                ready.decode.bind(l);
                (bound, passes) = (1, true);
            }
            let vertices = p.vertices[g];
            let constants = [triangles, u32::from(swap), bias, vertices, bytes];
            let groups = triangles.div_ceil(2).div_ceil(64).max(1);
            note(list, || format!("decode packed indices: {triangles} triangles, {vertices} vertices, {bytes} bytes, {groups} groups"));
            // SAFETY: an open list; the copies and the buffer live while the list holds them.
            unsafe {
                l.SetComputeRoot32BitConstants(0, 5, constants.as_ptr().cast(), 0);
                l.SetComputeRootShaderResourceView(1, source);
                l.SetComputeRootUnorderedAccessView(2, base + at);
                #[cfg(feature = "diagnostics")]
                let timed = crate::host::progtime::build_begin(list);
                l.Dispatch(groups, 1, 1);
                #[cfg(feature = "diagnostics")]
                crate::host::progtime::build_end(list, timed, crate::host::progtime::Step::Decode);
            }
            at += decoded_indices(triangles);
            count(C::Decoded);
        }
        for &(g, source, bias, triangles, index) in &p.clamps {
            if !inside(base + at, decoded_clamped(triangles), base, size, "clamped indices") {
                return passes;
            }
            if bound != 2 {
                ready.indices.bind(l);
                (bound, passes) = (2, true);
            }
            let vertices = p.vertices[g];
            let constants = [triangles, index, bias, vertices];
            let groups = triangles.div_ceil(64).max(1);
            note(list, || format!("clamp indices: {triangles} triangles of {index}-byte indices, {vertices} vertices, {groups} groups"));
            // SAFETY: as above.
            unsafe {
                l.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                l.SetComputeRootShaderResourceView(1, source);
                l.SetComputeRootUnorderedAccessView(2, base + at);
                #[cfg(feature = "diagnostics")]
                let timed = crate::host::progtime::build_begin(list);
                l.Dispatch(groups, 1, 1);
                #[cfg(feature = "diagnostics")]
                crate::host::progtime::build_end(list, timed, crate::host::progtime::Step::Decode);
            }
            at += decoded_clamped(triangles);
            count(C::Clamped);
        }
        for &(_, source, bias, vertices, stride) in &p.positions {
            if !inside(base + at, decoded_positions(vertices), base, size, "decoded positions") {
                return passes;
            }
            if bound != 3 {
                ready.positions.bind(l);
                (bound, passes) = (3, true);
            }
            let constants = [vertices, stride, bias, 0];
            let groups = vertices.div_ceil(64).max(1);
            note(list, || format!("decode positions: {vertices} vertices, stride {stride}, {groups} groups"));
            // SAFETY: as above.
            unsafe {
                l.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                l.SetComputeRootShaderResourceView(1, source);
                l.SetComputeRootUnorderedAccessView(2, base + at);
                #[cfg(feature = "diagnostics")]
                let timed = crate::host::progtime::build_begin(list);
                l.Dispatch(groups, 1, 1);
                #[cfg(feature = "diagnostics")]
                crate::host::progtime::build_end(list, timed, crate::host::progtime::Step::Decode);
            }
            at += decoded_positions(vertices);
            count(C::Positions);
        }
    }
    let to_read =
        crate::host::transition(buffer, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    // SAFETY: an open list; the buffer was written as unordered access above (promoted from its
    // common state by the first pass).
    unsafe { l.ResourceBarrier(&[to_read]) };
    passes
}

/// Records a call's builds on `list` (as far as [`stage`] goes); true if our passes ran there.
fn record(ready: &Ready, list: &HostList, jobs: Vec<Job>, t: &mut Option<std::time::Instant>) -> bool {
    let Ok(l4) = list.list.cast::<ID3D12GraphicsCommandList4>() else {
        count(C::NoList);
        return false;
    };
    let stage = stage();
    let on = list_key(list);
    let frame = crate::frame::current();
    // The geometries and instances in host form.
    let mut plans = Vec::new();
    let mut taken = 0u64;
    for (k, job) in jobs.iter().enumerate() {
        if let Some(r) = job.refused {
            r.count();
            gone(job.dest);
            continue;
        }
        if job.top && stage < Stage::Tlas {
            count(C::Skipped);
            continue;
        }
        let planned = if job.top {
            let mut plan = Plan::new(k);
            plan.signature = signature(true, job.count, &[]);
            if job.count > 0 {
                let len = u64::from(job.count) * 64;
                match list.scratch(len) {
                    Some((gpu, data)) => {
                        // No instance until the submission writes them (`tlas`: never).
                        // SAFETY: `len` bytes of the list's upload memory, held until it is reset.
                        unsafe { std::ptr::write_bytes(data, 0, len as usize) };
                        plan.instances = Some((gpu, data as usize));
                        Ok(plan)
                    }
                    None => Err(Refusal::Memory),
                }
            } else {
                Ok(plan)
            }
        } else {
            plan_bottom(list, k, job, &mut taken)
        };
        match planned {
            Ok(plan) => plans.push(plan),
            Err(r) => {
                r.count();
                gone(job.dest);
            }
        }
    }
    cpu::lap(cpu::PLAN, t);
    if plans.is_empty() {
        return false;
    }
    // Updates that take their index buffers from the structure standing there ([`refit_reuse`]).
    let (refit_armed, refit_on, refit_verify) = refit_reuse();
    if refit_armed {
        shed_kept();
    }
    if refit_on {
        for p in &mut plans {
            let job = &jobs[p.job];
            if job.top || job.flags & PERFORM_UPDATE == 0 || (p.decodes.is_empty() && p.clamps.is_empty()) {
                continue;
            }
            let standing = map_read().as_ref().and_then(|m| m.get(&job.dest)).map(|e| (e.now.clone(), e.shared));
            let Some((b, shared)) = standing else { continue };
            if shared || !b.readable_on(on) || !update_compatible((b.top, b.updatable, b.flags, b.signature), job.top, job.flags, p.signature) {
                continue;
            }
            let Some(kept) = b.indices.lock().unwrap_or_else(|e| e.into_inner()).clone() else { continue };
            if !kept_fits(&kept.places, kept.signature, p.signature, p.decodes.iter().map(|d| d.0).chain(p.clamps.iter().map(|c| c.0))) {
                continue;
            }
            if !kept_written(kept.buffer.submitted.load(Ordering::Acquire), kept.buffer.recorded_on, on) {
                REFIT[7].fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if !kept.sources.iter().copied().eq(p.decodes.iter().map(|d| (d.1, d.2)).chain(p.clamps.iter().map(|c| (c.1, c.2)))) {
                REFIT[8].fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if refit_verify {
                p.check = Some(kept);
                continue;
            }
            for &(g, at) in &kept.places {
                p.descs[g].Anonymous.Triangles.IndexBuffer = at;
            }
            REFIT[0].fetch_add(kept.places.len() as u64, Ordering::Relaxed);
            list.keep(&kept.buffer.resource);
            p.decodes.clear();
            p.clamps.clear();
            p.reuse = Some((b, kept));
        }
    }
    let mut kept_buffer: Option<Arc<KeptBuffer>> = None;
    // The decoded inputs: one buffer for the call (within its guard).
    let mut decoded = 0u64;
    plans.retain(|p| {
        let bytes = decoded_bytes(p);
        let keep = decoded + bytes <= MOST_CALL_DECODED;
        if keep {
            decoded += bytes;
        } else {
            Refusal::Size.count();
            gone(jobs[p.job].dest);
        }
        keep
    });
    cpu::lap(cpu::REFIT, t);
    let mut passes = false;
    if decoded > 0 {
        match transient(decoded) {
            Some(b) => {
                add(C::TransientBytes, decoded);
                // SAFETY: a live buffer.
                let base = unsafe { b.GetGPUVirtualAddress() };
                let mut at = 0;
                for p in &mut plans {
                    for d in &p.decodes {
                        // (Triangle descriptions: made only so.)
                        p.descs[d.0].Anonymous.Triangles.IndexBuffer = base + at;
                        p.places.push((d.0, base + at));
                        at += decoded_indices(d.3);
                    }
                    for c in &p.clamps {
                        p.descs[c.0].Anonymous.Triangles.IndexBuffer = base + at;
                        p.places.push((c.0, base + at));
                        at += decoded_clamped(c.3);
                    }
                    for q in &p.positions {
                        p.descs[q.0].Anonymous.Triangles.VertexBuffer.StartAddress = base + at;
                        at += decoded_positions(q.3);
                    }
                }
                list.keep(&b);
                if refit_armed && plans.iter().any(|p| !p.places.is_empty()) {
                    let room = {
                        let m = memory();
                        cap().saturating_sub(m.slab_bytes + m.own_bytes + m.pool_bytes)
                    };
                    let kept = KEPT_BYTES.load(Ordering::Relaxed);
                    if kept + decoded <= refit_most().min(room) && !SHED.load(Ordering::Relaxed) {
                        KEPT_BYTES.fetch_add(decoded, Ordering::Relaxed);
                        let submitted = Arc::new(AtomicBool::new(false));
                        let at_submission = submitted.clone();
                        list.defer_host(move || at_submission.store(true, Ordering::Release));
                        kept_buffer = Some(Arc::new(KeptBuffer { resource: b.clone(), bytes: decoded, recorded_on: on, submitted }));
                    } else {
                        REFIT[2].fetch_add(1, Ordering::Relaxed);
                    }
                }
                passes = decode_passes(ready, list, &plans, &b, base, decoded);
                let mut compares: Vec<(u64, u64, u32)> = Vec::new();
                let mut checked: Vec<Checked> = Vec::new();
                for p in &plans {
                    let Some(kept) = &p.check else { continue };
                    let pieces: Vec<(&'static str, u32, u32, (u64, u32))> = p
                        .decodes
                        .iter()
                        .map(|d| ("decode", d.3, 0, (d.1, d.2)))
                        .chain(p.clamps.iter().map(|c| ("clamp", c.3, c.4, (c.1, c.2))))
                        .collect();
                    let dest = jobs[p.job].dest;
                    let bytes = p.decodes.iter().map(|d| d.3.div_ceil(2) * 12).chain(p.clamps.iter().map(|c| c.3 * 12));
                    // SAFETY: a live buffer.
                    let kept_base = unsafe { kept.buffer.resource.GetGPUVirtualAddress() };
                    for (n, ((was, now), bytes)) in kept.places.iter().zip(&p.places).zip(bytes).enumerate() {
                        if bytes >= 4
                            && bytes % 4 == 0
                            && was.0 == now.0
                            && inside(was.1, u64::from(bytes), kept_base, kept.buffer.bytes, "kept indices")
                            && inside(now.1, u64::from(bytes), base, decoded, "fresh indices")
                        {
                            compares.push((was.1, now.1, bytes));
                            let (path, triangles, index_bytes, source) = pieces[n];
                            checked.push(Checked {
                                dest,
                                geometry: now.0,
                                path,
                                triangles,
                                index_bytes,
                                then: kept.sources.get(n).copied().unwrap_or((0, 0)),
                                now: source,
                                kept_frame: kept.frame,
                            });
                        }
                    }
                    list.keep(&kept.buffer.resource);
                }
                if !compares.is_empty() && compare_passes(list, &compares, checked, false) {
                    passes = true;
                }
                if zero_count() {
                    let mut pieces: Vec<(u64, u64, u32)> = Vec::new();
                    let mut what: Vec<Checked> = Vec::new();
                    for p in &plans {
                        let job = &jobs[p.job];
                        let all = p
                            .decodes
                            .iter()
                            .map(|d| ("decode", d.3, 0, (d.1, d.2), d.3.div_ceil(2) * 12))
                            .chain(p.clamps.iter().map(|c| ("clamp", c.3, c.4, (c.1, c.2), c.3 * 12)));
                        for (place, (path, triangles, index_bytes, source, bytes)) in p.places.iter().zip(all) {
                            if bytes >= 4 && inside(place.1, u64::from(bytes), base, decoded, "decoded indices looked at") {
                                pieces.push((place.1, place.1, bytes));
                                // (`kept_frame` 1: the title asked an update.)
                                let kept_frame = u64::from(job.flags & PERFORM_UPDATE != 0);
                                what.push(Checked { dest: job.dest, geometry: place.0, path, triangles, index_bytes, then: source, now: source, kept_frame });
                            }
                        }
                    }
                    if !pieces.is_empty() && compare_passes(list, &pieces, what, true) {
                        passes = true;
                    }
                }
            }
            None => {
                plans.retain(|p| {
                    let keep = decoded_bytes(p) == 0;
                    if !keep {
                        Refusal::Memory.count();
                        gone(jobs[p.job].dest);
                    }
                    keep
                });
            }
        }
    }
    if stage == Stage::Decode {
        add(C::Skipped, plans.len() as u64);
        return passes;
    }
    cpu::lap(cpu::DECODE, t);
    // Sizes, update or full build, memory.
    let mut steps: Vec<Step> = Vec::new();
    let mut scratch_len = 0u64;
    for plan in plans {
        let job = &jobs[plan.job];
        let instances = plan.instances.map_or(0, |i| i.0);
        let mut flags = job.flags;
        let probe = inputs(job.top, flags & !PERFORM_UPDATE, job.count, &plan.descs, instances);
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: inputs whose descriptions live through the call; D3D12 reads no address.
        unsafe { ready.device.GetRaytracingAccelerationStructurePrebuildInfo(&probe, &mut info) };
        if info.ResultDataMaxSizeInBytes == 0 {
            Refusal::Memory.count();
            gone(job.dest);
            continue;
        }
        let most_scratch = info.ScratchDataSizeInBytes.max(info.UpdateScratchDataSizeInBytes);
        if info.ResultDataMaxSizeInBytes > MOST_STRUCTURE
            || most_scratch > MOST_STRUCTURE
            || scratch_len + most_scratch.next_multiple_of(256) > MOST_CALL_SCRATCH
        {
            Refusal::Size.count();
            gone(job.dest);
            continue;
        }
        // What stands there now.
        let standing = map_read().as_ref().and_then(|m| m.get(&job.dest)).map(|e| (e.now.clone(), e.shared));
        if flags & PERFORM_UPDATE != 0 {
            let ok = standing.as_ref().is_some_and(|(b, shared)| {
                !shared
                    && b.readable_on(on)
                    && update_compatible((b.top, b.updatable, b.flags, b.signature), job.top, flags, plan.signature)
            });
            if !ok {
                count(C::UpdateAsFull);
                flags &= !PERFORM_UPDATE;
            }
        }
        let update = flags & PERFORM_UPDATE != 0;
        if let Some((from, _)) = &plan.reuse
            && !(update && standing.as_ref().is_some_and(|(b, _)| Arc::ptr_eq(b, from)))
        {
            // Its index buffers are those of a structure that stands there no more, or this is no update
            // after all: nothing is built from them.
            REFIT[3].fetch_add(1, Ordering::Relaxed);
            gone(job.dest);
            continue;
        }
        if update && plan.reuse.is_none() {
            REFIT[1].fetch_add(plan.places.len() as u64, Ordering::Relaxed);
        }
        let (storage, size) = match (&standing, update) {
            (Some((b, _)), true) => (b.storage.clone(), b.size),
            _ => {
                let need = info.ResultDataMaxSizeInBytes;
                // In place where it fits and is this address's alone (a top level is made with room
                // to grow, so that it mostly stays where it is).
                let reuse = standing.as_ref().filter(|(b, shared)| !shared && b.top == job.top && b.storage.len >= need);
                match reuse {
                    Some((b, _)) => {
                        count(C::InPlace);
                        (b.storage.clone(), need)
                    }
                    None => {
                        let capacity = if job.top { need.next_power_of_two().max(64 << 10) } else { need };
                        match storage(capacity) {
                            Ok(s) => (s, need),
                            Err(r) => {
                                r.count();
                                gone(job.dest);
                                continue;
                            }
                        }
                    }
                }
            }
        };
        // Its corners' copy in the pool, only where the translated 6d7f may read it: at an address
        // new to the map (its first build: no one knows yet), or one a top level it traces named
        // lately (or any, before it traced one). An update keeps the copy it had (the same
        // triangles); a bottom level no such top level named lately gets none (its corners are
        // not written: they are what the pass costs).
        let pooled = standing.as_ref().filter(|(b, _)| !b.top).map_or(0, |(b, _)| b.pooled.load(Ordering::Relaxed));
        let copy = if job.top || !pool_on() || stage < Stage::All {
            None
        } else if standing.is_some() && !wanted_copy(pooled, frame) {
            count(C::CornersSkipped);
            None
        } else if let Some(c) = standing.as_ref().filter(|_| update).and_then(|(b, _)| b.copy()) {
            Some(c)
        } else {
            let triangles: u64 = plan.descs.iter().map(|d| u64::from(desc_triangles(d))).sum();
            pool_copy(list, copy_bytes(plan.descs.len() as u64, triangles))
        };
        let need = if update { info.UpdateScratchDataSizeInBytes } else { info.ScratchDataSizeInBytes };
        let scratch = scratch_len;
        let scratch_size = need.max(1).next_multiple_of(256);
        scratch_len += scratch_size;
        let built = Arc::new(Built {
            storage,
            size,
            top: job.top,
            flags: flags & !PERFORM_UPDATE,
            updatable: flags & ALLOW_UPDATE != 0,
            signature: plan.signature,
            recorded_on: on,
            seq: SEQ.fetch_add(1, Ordering::Relaxed),
            used: AtomicU64::new(frame),
            holds: Mutex::new(standing.as_ref().filter(|_| update).map(|(b, _)| b.holds_now()).unwrap_or_default()),
            gpu_instances: AtomicBool::new(false),
            copy: Mutex::new(copy),
            pooled: AtomicU64::new(pooled),
            copies: Mutex::new(None),
            indices: Mutex::new(match (&plan.reuse, plan.check.as_ref().filter(|_| update)) {
                (Some((_, kept)), _) | (None, Some(kept)) => Some(kept.clone()),
                (None, None) => kept_buffer
                    .as_ref()
                    .filter(|_| !job.top && flags & ALLOW_UPDATE != 0 && !plan.places.is_empty())
                    .map(|b| {
                        Arc::new(Kept {
                            buffer: b.clone(),
                            signature: plan.signature,
                            places: plan.places.clone(),
                            sources: plan.decodes.iter().map(|d| (d.1, d.2)).chain(plan.clamps.iter().map(|c| (c.1, c.2))).collect(),
                            frame,
                        })
                    }),
            }),
        });
        steps.push(Step { plan, built, update, scratch, scratch_size });
    }
    cpu::lap(cpu::SIZES, t);
    if steps.is_empty() {
        return passes;
    }
    let Some(scratch) = transient(scratch_len) else {
        for s in &steps {
            Refusal::Memory.count();
            gone(jobs[s.plan.job].dest);
        }
        return passes;
    };
    add(C::TransientBytes, scratch_len);
    // SAFETY: a live buffer.
    let scratch_base = unsafe { scratch.GetGPUVirtualAddress() };
    // The map, and what runs at the submission (in the list's order: a bottom level's memory is
    // built before a later top level's instances are read).
    {
        let mut m = map_write();
        let m = m.get_or_insert_with(HashMap::new);
        for s in &steps {
            let dest = jobs[s.plan.job].dest;
            let before = m.get(&dest).and_then(|e| {
                // The one before stays readable only in other memory (in the same memory the newest
                // is readable as soon as that memory was ever built).
                let last = e.readable(on).cloned()?;
                (!Arc::ptr_eq(&last.storage, &s.built.storage)).then_some(last)
            });
            let how = match (jobs[s.plan.job].rehydrate, s.update) {
                (true, _) => How::Rehydrate,
                (false, true) => How::Update,
                (false, false) => How::Build,
            };
            let title_size = title_size(&jobs[s.plan.job]);
            m.insert(dest, Entry { now: s.built.clone(), before, shared: false, how, since: frame, title_size });
            back_in_map(dest);
        }
        let made: Vec<(u64, u64)> = steps
            .iter()
            .map(|s| {
                let dest = jobs[s.plan.job].dest;
                (dest, m.get(&dest).map_or(0, |e| e.title_size))
            })
            .collect();
        reused(m, &made);
    }
    // Top levels' instances: translated on the GPU from the host copy the title's programs bound
    // (it holds what the title's GPU work wrote there), else from title memory now.
    cpu::lap(cpu::MAP, t);
    let mut gpu_tops: Vec<GpuTop> = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let job = &jobs[s.plan.job];
        let storage = s.built.storage.clone();
        if let Some((_, data)) = s.plan.instances {
            if stage >= Stage::All {
                match gpu_top(list, i, job, &s.built, on) {
                    Some(g) => gpu_tops.push(g),
                    None => instances(job.instances, job.count, data, &s.built, on),
                }
            } else {
                add(C::Masked, u64::from(job.count));
            }
        }
        list.defer_host(move || storage.built.store(true, Ordering::Release));
        list.keep(&s.built.storage.resource);
    }
    list.keep(&scratch);
    cpu::lap(cpu::TOPS, t);
    if pool_on() && corner_passes(ready, list, &jobs, &steps) {
        passes = true;
    }
    cpu::lap(cpu::CORNERS, t);
    let l = &list.list;
    // The builds: bottom levels, then top levels (which may name them), each after everything
    // before (reads of the structures they write in place, the inputs' writes).
    // SAFETY: an open list.
    unsafe { l.ResourceBarrier(&[crate::indirect::uav_barrier()]) };
    let mut tops = false;
    for pass_top in [false, true] {
        for (i, s) in steps.iter().enumerate().filter(|(_, s)| s.built.top == pass_top) {
            if pass_top && !tops {
                // SAFETY: an open list.
                unsafe { l.ResourceBarrier(&[crate::indirect::uav_barrier()]) };
                tops = true;
                if !gpu_tops.is_empty() {
                    instance_passes(ready, list, &gpu_tops);
                    passes = true;
                }
            }
            let job = &jobs[s.plan.job];
            // The shadow invariant: the structure in its storage, the storage in our buffer, the
            // scratch in ours.
            let storage = &s.built.storage;
            // SAFETY: live buffers.
            let (resource_base, resource_size) = unsafe { (storage.resource.GetGPUVirtualAddress(), storage.resource.GetDesc().Width) };
            if !inside(storage.gpu, s.built.size, storage.gpu, storage.len, "a structure")
                || !inside(storage.gpu, storage.len, resource_base, resource_size, "a structure's storage")
                || !inside(scratch_base + s.scratch, s.scratch_size, scratch_base, scratch_len, "a build's scratch")
            {
                continue;
            }
            let flags = job.flags & !PERFORM_UPDATE | if s.update { PERFORM_UPDATE } else { 0 };
            let instances = match gpu_tops.iter().find(|g| g.step == i) {
                Some(g) => g.out_gpu,
                None => s.plan.instances.map_or(0, |i| i.0),
            };
            let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: s.built.storage.gpu,
                Inputs: inputs(job.top, flags, job.count, &s.plan.descs, instances),
                SourceAccelerationStructureData: if s.update { s.built.storage.gpu } else { 0 },
                ScratchAccelerationStructureData: scratch_base + s.scratch,
            };
            note(list, || {
                format!(
                    "build {} {:#x} ({} {}, {} bytes{}) at {:#x}",
                    if job.top { "top level" } else { "bottom level" },
                    job.dest,
                    if job.top { job.count } else { s.plan.descs.len() as u32 },
                    if job.top { "instances" } else { "geometries" },
                    s.built.size,
                    if s.update { ", update" } else { "" },
                    s.built.storage.gpu,
                )
            });
            // SAFETY: an open list; the structure, scratch and inputs live while the list holds them;
            // the geometry descriptions live through the call.
            #[cfg(feature = "diagnostics")]
            let timed = crate::host::progtime::build_begin(list);
            unsafe { l4.BuildRaytracingAccelerationStructure(&desc, None) };
            #[cfg(feature = "diagnostics")]
            crate::host::progtime::build_end(list, timed, match (job.top, s.update) {
                (true, _) => crate::host::progtime::Step::Top,
                (false, true) => crate::host::progtime::Step::Update,
                (false, false) => crate::host::progtime::Step::Bottom,
            });
            count(match (job.top, s.update) {
                (true, _) => C::MadeTop,
                (false, true) => C::MadeUpdate,
                (false, false) => C::MadeBottom,
            });
        }
    }
    // SAFETY: an open list.
    unsafe { l.ResourceBarrier(&[crate::indirect::uav_barrier()]) };
    passes
}

/// A top level whose instances [`INSTANCES`] translates on the GPU ([`gpu_top`]).
struct GpuTop {
    /// Its place in the call's steps.
    step: usize,
    /// The title's instance descriptions in the host copy, on 16 bytes, and the bias.
    source: u64,
    bias: u32,
    count: u32,
    /// The table of (title address, host address or [`UNUSABLE`] | why) by title address, in the
    /// list's upload memory (a 16-byte header: how many rows), and its room in rows.
    table: u64,
    entries: u32,
    /// Our buffer: the instances, then the feedback ([`FEEDBACK_HEAD`], [`MISSED_SLOTS`] missed
    /// addresses, a dword a row: named).
    out: ID3D12Resource,
    out_gpu: u64,
    out_size: u64,
    /// Where the feedback comes back.
    back: ID3D12Resource,
    /// Where in `out` the instance-to-copy table lies (0: none, the pool off).
    copies_at: u64,
    /// The table as made at the submission.
    fill: Arc<Fill>,
    /// The top level: its title address, the frame its build was recorded and the structure.
    title: u64,
    frame: u64,
    top: std::sync::Weak<Built>,
}

/// A host address in [`INSTANCES`]' table with this high dword is no structure: its low dword says
/// why ([`Miss`]: 1 not readable ahead of the top level, 2 a top level, 3 left the map).
const UNUSABLE: u64 = 0xFFFF_FFFF << 32;

/// The feedback after the instances: 8 dwords (misses by why: unknown, not readable, top level,
/// left; then the missed addresses not listed for want of a slot), then [`MISSED_SLOTS`] slots of
/// 8 dwords (a key, address low and high, the instance's first two dwords of its fourth 16 bytes
/// as the title wrote them: id and mask, contribution and flags; how many instances named it, the
/// first instance's index), then a dword a row.
const FEEDBACK_HEAD: u64 = 32;
const MISSED_SLOTS: u64 = 32;
const MISSED_BYTES: u64 = 32 * MISSED_SLOTS;

fn feedback_len(entries: u32) -> u64 {
    FEEDBACK_HEAD + MISSED_BYTES + 4 * u64::from(entries)
}

/// Rows for addresses that left the map since so many frames ago at most, and so many at most.
const LEFT_ROWS_FRAMES: u64 = 1800;
const LEFT_ROWS_MOST: usize = 16 << 10;

/// The rows of a table most.
const MOST_ROWS: usize = 1 << 18;

/// A top level's instances translated on the GPU, if the title's instance descriptions are in a host
/// copy (read only): the table of every bottom level the map holds, with its host structure if
/// one is readable ahead of `top`, put in the list's upload memory; our output buffer and its read
/// back. `top` holds every usable row until the read back says which it named.
fn gpu_top(list: &HostList, step: usize, job: &Job, top: &Arc<Built>, on: (usize, u64)) -> Option<GpuTop> {
    if inputs_mode() == Inputs::Title || job.count == 0 {
        return None;
    }
    let len = u64::from(job.count) * 64;
    let mut t = cpu::start();
    let c = crate::shadow::peek_held(job.instances, len).ok()?;
    cpu::lap(cpu::T_PEEK, &mut t);
    if c.offset_in(job.instances).is_none() || c.left(job.instances) < len {
        return None;
    }
    let at = c.gpu(job.instances);
    if at % 4 != 0 {
        return None;
    }
    // The table is made at the submission of the list (`fill_table`): by then every list submitted
    // before it was (its bottom levels' builds are readable), whatever order the title recorded its
    // lists in. Its room: the map now, with room to grow, and the left rows.
    let frame = crate::frame::current();
    let in_map = map_read().as_ref().map_or(0, HashMap::len);
    cpu::lap(cpu::T_MAPLEN, &mut t);
    let capacity = (in_map + in_map / 2 + 4096 + LEFT_ROWS_MOST).min(MOST_ROWS);
    let entries = capacity as u32;
    let host = crate::host::host()?;
    // (Rows of 16 bytes, then a dword a row: the row's copy word, [`PoolCopy::word`].)
    let (table_gpu, data) = list.scratch(16 + capacity as u64 * 20)?;
    // (No row until the submission: an empty table masks every instance.)
    // SAFETY: the list's upload memory, held until it is reset; the header's 16 bytes.
    unsafe { std::ptr::write_bytes(data, 0, 16) };
    cpu::lap(cpu::T_SCRATCH, &mut t);
    let back_len = feedback_len(entries);
    // The instance-to-copy table after the feedback (the pool on): a dword an instance.
    let copies_at = if pool_on() { (len + back_len).next_multiple_of(16) } else { 0 };
    let end = if pool_on() { copies_at + 4 * u64::from(job.count) } else { len + back_len };
    let out_size = end.next_multiple_of(256);
    let out = transient(out_size)?;
    cpu::lap(cpu::T_OUT, &mut t);
    let back = transient_back(back_len)?;
    cpu::lap(cpu::T_BACK, &mut t);
    add(C::TransientBytes, out_size);
    // SAFETY: a live buffer.
    let out_gpu = unsafe { out.GetGPUVirtualAddress() };
    list.keep(&c.buffer);
    list.keep(&out);
    list.keep(&back);
    top.gpu_instances.store(true, Ordering::Relaxed);
    if pool_on() {
        *top.copies.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(CopiesTable { buffer: out.clone(), at: copies_at, len: 4 * u64::from(job.count) });
    }
    let fill = Arc::new(Fill::default());
    {
        let (fill, top, data) = (fill.clone(), top.clone(), data as usize);
        list.defer_host(move || fill_table(data, capacity, on, &top, &fill));
    }
    count(C::GpuTops);
    add(C::GpuInstances, u64::from(job.count));
    Some(GpuTop {
        step,
        source: at & !15,
        bias: (at & 15) as u32,
        count: job.count,
        table: table_gpu,
        entries,
        out,
        out_gpu,
        out_size,
        back,
        copies_at,
        fill,
        title: job.dest,
        frame,
        top: Arc::downgrade(top),
    })
}

/// BTA (18 Dec 2026): a table's rows and copy words made in our memory and written to the upload
/// memory in two runs, each copy word read under its lock without taking the copy (off: 16 and 4
/// bytes at a time, an `Arc` taken and let go a row). The same bytes. The writes were 2.1 ms of the
/// submitting thread a frame at 4 tables (`LEONIDA_RT_CPU_TIMES`, boat drive).
/// On unless `LEONIDA_RT_FILL_STAGED=0` (also an `LEONIDA_AB` switch; default on since 18 Dec 2026, with
/// [`table_base`] and the threaded preludes: frame -2.1 ms on the RT boat drive).
fn fill_staged() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_RT_FILL_STAGED") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LEONIDA_RT_FILL_STAGED").map_or(true, |v| v.trim() != "0"))
}

/// A GPU top level's table as made at its list's submission ([`fill_table`]).
#[derive(Default)]
struct Fill {
    /// Made (once: a list submitted again keeps its first table, which the card may be reading).
    done: AtomicBool,
    /// Each row's structure (`None`: an address that left the map).
    rows: Mutex<Vec<Option<Arc<Built>>>>,
}

/// At the submission of the list that builds top level `top` (recorded on list `on`): its table of
/// every bottom level the map holds, with its host structure if one is readable ahead of `top`
/// (built by a list submitted before, or recorded before it on its own list), then the addresses
/// that left the map lately and are not in it, so that the GPU tells them from ones never in it;
/// sorted, at most `capacity` rows, into the upload memory at `data` (16 bytes of header: the rows,
/// then 16 a row). `top` holds every usable row until the read back says which it named.
fn fill_table(data: usize, capacity: usize, on: (usize, u64), top: &Arc<Built>, fill: &Fill) {
    if fill.done.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut t = cpu::start();
    let all = t;
    let frame = crate::frame::current();
    let based = table_base();
    let mut table: Vec<Row> = Vec::new();
    let mut open: Vec<u64> = Vec::new();
    let mut gens = (0, 0);
    let mut reused = false;
    {
        let map = map_read();
        // (Read under the map's lock: no write is under way.)
        gens = (MAP_GEN.load(Ordering::Acquire), LEFT_GEN.load(Ordering::Acquire));
        if let Some(m) = map.as_ref() {
            let base = based.then(|| TABLE_BASE.lock().unwrap_or_else(|e| e.into_inner()));
            if let Some(b) = base.as_ref().and_then(|g| g.as_ref()).filter(|b| b.gens == gens && b.frame == frame && b.on == on && b.capacity == capacity) {
                // Nothing that makes a table changed since the last: only its rows whose structures may
                // since have become readable are made again, for this top level's place.
                table = b.rows.clone();
                for &(i, key) in &b.open {
                    if let Some(e) = m.get(&key) {
                        table[i] = table_row(key, e, on, top.seq);
                    }
                }
                reused = true;
            } else {
                drop(base);
                for (&key, e) in m {
                    table.push(table_row(key, e, on, top.seq));
                    if based && (!e.now.storage.built.load(Ordering::Acquire) || e.before.as_ref().is_some_and(|b| !b.storage.built.load(Ordering::Acquire))) {
                        open.push(key);
                    }
                }
            }
        }
    }
    if reused {
        cpu::lap(cpu::F_REUSE, &mut t);
    } else {
        cpu::lap(cpu::F_WALK, &mut t);
        table = sorted_table(table, capacity, frame, based.then_some(&open), gens, on);
        cpu::lap(cpu::F_SORT, &mut t);
    }
    write_table(data, capacity, top, fill, table, &mut t);
    let mut all = all;
    cpu::lap(cpu::FILL, &mut all);
}

/// A row of a GPU top level's table: the address, the structure's GPU address or why none
/// ([`UNUSABLE`] and 1 bottom, 2 top, 3 left), its structure (`None`: an address that left the map).
type Row = (u64, u64, Option<Arc<Built>>);

/// [`fill_table`]'s row for the map's `key`, for a top level of place `seq` on `on`.
fn table_row(key: u64, e: &Entry, on: (usize, u64), seq: u64) -> Row {
    match e.readable_before(on, seq) {
        Some(b) if !b.top => (key, b.storage.gpu, Some(b.clone())),
        _ => (key, UNUSABLE | if e.now.top { 2 } else { 1 }, Some(e.now.clone())),
    }
}

/// The last table [`fill_table`] made in full (LEONIDA_RT_TABLE_BASE): the next on the same list in
/// the same frame takes it while neither the map nor the left set changed ([`MAP_GEN`],
/// [`LEFT_GEN`]), making again only `open`'s rows (index, address): those whose structure, or the one
/// before it, was not yet built (a build is the only change of a row's readability then: the flag
/// never goes back). Not kept for a table past its room.
struct TableBase {
    gens: (u64, u64),
    frame: u64,
    on: (usize, u64),
    capacity: usize,
    rows: Vec<Row>,
    open: Vec<(usize, u64)>,
}

static TABLE_BASE: Mutex<Option<TableBase>> = Mutex::new(None);

fn table_base() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_RT_TABLE_BASE") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LEONIDA_RT_TABLE_BASE").map_or(true, |v| v.trim() != "0"))
}

/// [`fill_table`]'s walk made into the table: at most `capacity` rows, the left ones added, sorted;
/// kept as the [`TableBase`] when `open` is given and it fit.
fn sorted_table(mut table: Vec<Row>, capacity: usize, frame: u64, open: Option<&Vec<u64>>, gens: (u64, u64), on: (usize, u64)) -> Vec<Row> {
    let full = table.len() > capacity;
    if full {
        // (The rows past the room: their instances are masked as unknown.)
        count(C::TableFull);
        table.sort_unstable_by_key(|r| std::cmp::Reverse(r.2.as_ref().map_or(0, |b| b.used.load(Ordering::Relaxed))));
        table.truncate(capacity);
    }
    table.sort_unstable_by_key(|r| r.0);
    // Left rows only for addresses not in the map (a live row is never shadowed by one).
    let room = capacity.saturating_sub(table.len()).min(LEFT_ROWS_MOST);
    let left: Vec<u64> = left_since(frame.saturating_sub(LEFT_ROWS_FRAMES), room)
        .into_iter()
        .filter(|k| table.binary_search_by_key(k, |r| r.0).is_err())
        .collect();
    add(C::LeftRows, left.len() as u64);
    table.extend(left.into_iter().map(|k| (k, UNUSABLE | 3, None)));
    table.sort_unstable_by_key(|r| (r.0, r.2.is_none()));
    table.dedup_by_key(|r| r.0);
    match open {
        Some(open) if !full => {
            let open = open.iter().filter_map(|&k| table.binary_search_by_key(&k, |r| r.0).ok().map(|i| (i, k))).collect();
            *TABLE_BASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(TableBase { gens, frame, on, capacity, rows: table.clone(), open });
        }
        Some(_) => *TABLE_BASE.lock().unwrap_or_else(|e| e.into_inner()) = None,
        None => {}
    }
    table
}

/// [`fill_table`]'s rows written to the list's upload memory at `data`, and held.
fn write_table(data: usize, capacity: usize, top: &Arc<Built>, fill: &Fill, table: Vec<Row>, t: &mut Option<std::time::Instant>) {
    let data = data as *mut u8;
    if fill_staged() {
        // The same bytes, made in our memory and written to the upload memory in two runs (each
        // row's copy word read under its lock, its copy not taken).
        let rows: Vec<[u64; 2]> = table.iter().map(|r| [r.0, r.1]).collect();
        let words: Vec<u32> = table
            .iter()
            .map(|r| match &r.2 {
                Some(b) if r.1 & UNUSABLE != UNUSABLE => b.copy.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |c| c.word()),
                _ => 0,
            })
            .collect();
        // SAFETY: as below: `16 * rows` bytes from 16, and `4 * rows` from `16 + 16 * capacity`, both
        // within the `16 + 20 * capacity` bytes of the list's upload memory (rows <= capacity).
        unsafe {
            std::ptr::copy_nonoverlapping(rows.as_ptr().cast::<u8>(), data.add(16), 16 * rows.len());
            std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), data.add(16 + 16 * capacity), 4 * words.len());
        }
    } else {
        for (n, r) in table.iter().enumerate() {
            let row = [r.0, r.1];
            // SAFETY: 16 bytes a row past the header, within the `16 + 16 * capacity` bytes of the
            // list's upload memory, held until it is reset; the card reads it only after this.
            unsafe { std::ptr::copy_nonoverlapping(row.as_ptr().cast::<u8>(), data.add(16 + 16 * n), 16) };
        }
        // Each row's copy word, past the rows' room.
        for (n, r) in table.iter().enumerate() {
            let word = match &r.2 {
                Some(b) if r.1 & UNUSABLE != UNUSABLE => b.copy().map_or(0, |c| c.word()),
                _ => 0,
            };
            // SAFETY: a dword a row past the `16 * capacity` bytes of rows, within the `20 * capacity`
            // after the header.
            unsafe { std::ptr::copy_nonoverlapping((&raw const word).cast::<u8>(), data.add(16 + 16 * capacity + 4 * n), 4) };
        }
    }
    let head = [table.len() as u32, 0, 0, 0];
    // SAFETY: the header, as above.
    unsafe { std::ptr::copy_nonoverlapping(head.as_ptr().cast::<u8>(), data, 16) };
    cpu::lap(cpu::F_WRITE, t);
    let usable: Vec<Arc<Built>> = table.iter().filter(|r| r.1 & UNUSABLE != UNUSABLE).filter_map(|r| r.2.clone()).collect();
    *top.holds.lock().unwrap_or_else(|e| e.into_inner()) = usable;
    *fill.rows.lock().unwrap_or_else(|e| e.into_inner()) = table.into_iter().map(|r| r.2).collect();
    cpu::lap(cpu::F_KEEP, t);
}

/// Records [`INSTANCES`] for `tops` (a clear of the feedback, then the translation), makes the
/// outputs readable by the builds and copies the feedback to the read backs ([`read_backs`]).
fn instance_passes(ready: &Ready, list: &HostList, tops: &[GpuTop]) {
    let l = &list.list;
    ready.instances.bind(l);
    for g in tops {
        let fb = 64 * u64::from(g.count);
        if !inside(g.out_gpu, fb + feedback_len(g.entries), g.out_gpu, g.out_size, "translated instances")
            || (g.copies_at != 0 && !inside(g.out_gpu + g.copies_at, 4 * u64::from(g.count), g.out_gpu, g.out_size, "an instance-to-copy table"))
        {
            continue;
        }
        note(list, || format!("translate {} instances on the GPU, {} rows", g.count, g.entries));
        for mode in [0u32, 1] {
            let constants = [g.count, g.entries, g.bias, mode, g.copies_at as u32];
            let threads = if mode == 0 { (feedback_len(g.entries) / 4) as u32 } else { g.count };
            // SAFETY: an open list; the copy, the table and our buffer live while the list holds them.
            unsafe {
                l.SetComputeRoot32BitConstants(0, 5, constants.as_ptr().cast(), 0);
                l.SetComputeRootShaderResourceView(1, g.source);
                l.SetComputeRootShaderResourceView(2, g.table);
                l.SetComputeRootUnorderedAccessView(3, g.out_gpu);
                #[cfg(feature = "diagnostics")]
                let timed = crate::host::progtime::build_begin(list);
                l.Dispatch(threads.div_ceil(64).max(1), 1, 1);
                #[cfg(feature = "diagnostics")]
                crate::host::progtime::build_end(list, timed, crate::host::progtime::Step::Instances);
                l.ResourceBarrier(&[crate::indirect::uav_barrier()]);
            }
        }
    }
    let read = D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_COPY_SOURCE.0);
    let barriers: Vec<D3D12_RESOURCE_BARRIER> =
        tops.iter().map(|g| crate::host::transition(&g.out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, read)).collect();
    // SAFETY: an open list; the buffers were written as unordered access above.
    unsafe { l.ResourceBarrier(&barriers) };
    let frame = crate::frame::current();
    let mut backs = READ_BACKS.lock().unwrap_or_else(|e| e.into_inner());
    for g in tops {
        let len = feedback_len(g.entries);
        // SAFETY: an open list; ours, in the states the copy needs.
        unsafe { l.CopyBufferRegion(&g.back, 0, &g.out, 64 * u64::from(g.count), len) };
        backs.push(ReadBack {
            frame,
            when: std::time::Instant::now(),
            back: g.back.clone(),
            len,
            fill: g.fill.clone(),
            title: g.title,
            top_frame: g.frame,
            top: g.top.clone(),
            count: g.count,
        });
    }
}

/// The feedback of a translation on the GPU, read when its list has surely run.
struct ReadBack {
    frame: u64,
    when: std::time::Instant,
    back: ID3D12Resource,
    len: u64,
    fill: Arc<Fill>,
    /// The top level's title address, the frame its build was recorded, its structure, its
    /// instances.
    title: u64,
    top_frame: u64,
    top: std::sync::Weak<Built>,
    count: u32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for ReadBack {}

static READ_BACKS: Mutex<Vec<ReadBack>> = Mutex::new(Vec::new());

/// How far back [`sweep`]'s eviction horizon may sit (a read back never comes: idle counted from here).
const HORIZON_MOST: u64 = 600;

fn evict_horizon() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_RT_EVICT_HORIZON") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LEONIDA_RT_EVICT_HORIZON").map_or(true, |v| v.trim() != "0"))
}

/// The read backs due ([`GRAVE_FRAMES`] and a second after their list was recorded): the misses
/// counted by why, the missed addresses said ([`missed`]), and every row an instance named stays in
/// use; the top level then holds exactly the bottom levels it named (kept in use while it is bound,
/// as on the CPU, [`sweep`]).
fn read_backs(frame: u64) {
    let due: Vec<ReadBack> = {
        let mut backs = READ_BACKS.lock().unwrap_or_else(|e| e.into_inner());
        // (Not yet submitted: waits; never submitted: forgotten.)
        backs.retain(|b| b.fill.done.load(Ordering::Acquire) || frame.saturating_sub(b.frame) < STALE_FRAMES);
        let (due, wait): (Vec<ReadBack>, Vec<ReadBack>) = backs.drain(..).partition(|b| {
            b.fill.done.load(Ordering::Acquire) && frame >= b.frame + GRAVE_FRAMES && b.when.elapsed().as_secs_f64() >= 1.0
        });
        *backs = wait;
        due
    };
    let mut t = cpu::start();
    for b in due {
        let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: b.len as usize };
        // SAFETY: a read-back buffer of ours the GPU wrote; read only while mapped.
        if unsafe { b.back.Map(0, Some(&range), Some(&mut data)) }.is_err() || data.is_null() {
            continue;
        }
        // SAFETY: `len` bytes of the mapping, copied out before the unmap.
        let words: Vec<u32> = unsafe { std::slice::from_raw_parts(data.cast::<u32>(), (b.len / 4) as usize) }.to_vec();
        // SAFETY: as mapped above; nothing written.
        unsafe { b.back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 })) };
        cpu::lap(cpu::R_MAP, &mut t);
        add(C::GpuMissUnknown, u64::from(words[0]));
        add(C::GpuMissNotReadable, u64::from(words[1]));
        add(C::GpuMissTop, u64::from(words[2]));
        add(C::GpuMissLeft, u64::from(words[3]));
        add(C::GpuMissListFull, u64::from(words[4]));
        add(C::Masked, words[..4].iter().map(|&w| u64::from(w)).sum());
        let head = (FEEDBACK_HEAD / 4) as usize;
        let rows_at = ((FEEDBACK_HEAD + MISSED_BYTES) / 4) as usize;
        for slot in words[head..rows_at].chunks_exact(8) {
            if slot[0] != 0 && slot[5] != 0 {
                let address = u64::from(slot[1]) | (u64::from(slot[2]) << 32);
                missed(&b, address, slot[3], slot[4], slot[5], slot[6]);
            }
        }
        cpu::lap(cpu::R_MISSED, &mut t);
        let mut named = Vec::new();
        let rows = std::mem::take(&mut *b.fill.rows.lock().unwrap_or_else(|e| e.into_inner()));
        let traced = pool_on() && is_traced(b.title);
        for (row, &n) in rows.iter().zip(&words[rows_at..]) {
            if n != 0
                && let Some(row) = row
            {
                row.used.fetch_max(frame, Ordering::Relaxed);
                if traced {
                    row.pooled.fetch_max(frame, Ordering::Relaxed);
                }
                named.push(row.clone());
            }
        }
        if let Some(top) = b.top.upgrade() {
            *top.holds.lock().unwrap_or_else(|e| e.into_inner()) = named;
            top.gpu_instances.store(false, Ordering::Relaxed);
        }
        drop(rows);
        cpu::lap(cpu::R_ROWS, &mut t);
        count(C::GpuReadBacks);
    }
}

/// The distinct missed addresses said so far (the first [`MOST_MISSED_SAID`]), and how many
/// distinct ones were seen (up to a quarter million kept).
const MOST_MISSED_SAID: usize = 64;
static MISSED: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);

/// An address the instances of top level `b` named that the table had no usable row for: the first
/// [`MOST_MISSED_SAID`] distinct ones said with what is known of it (the map's nearest entries below
/// and above, whether it falls inside one, whether it left the map, what the title's calls asked
/// there, and the memory's state and type); `x`, `y` the instance's id and mask, contribution and
/// flags as the title wrote them; `n` instances named it, the first `index`.
fn missed(b: &ReadBack, address: u64, x: u32, y: u32, n: u32, index: u32) {
    let said = {
        let mut m = MISSED.lock().unwrap_or_else(|e| e.into_inner());
        let m = m.get_or_insert_with(HashMap::new);
        if m.len() > 1 << 18 {
            return;
        }
        let distinct = m.len();
        let e = m.entry(address).or_insert(0);
        *e += u64::from(n);
        if *e != u64::from(n) || distinct >= MOST_MISSED_SAID {
            return;
        }
        distinct + 1
    };
    let note = |key: u64, e: &Entry| {
        format!(
            "{key:#x} size {:#x} {} {:?} at frame {} ({} frames after the top level's){}",
            e.now.size,
            if e.now.top { "top" } else { "bottom" },
            e.how,
            e.since,
            e.since as i64 - b.top_frame as i64,
            if e.shared { ", shared by a copy" } else { "" },
        )
    };
    let (now, below, above, inside) = {
        let map = map_read();
        match map.as_ref() {
            None => ("not in the map".to_owned(), "none".to_owned(), "none".to_owned(), "no".to_owned()),
            Some(m) => {
                let now = m.get(&address).map_or_else(|| "not in the map".to_owned(), |e| format!("in the map now: {}", note(address, e)));
                let lower = m.iter().filter(|e| *e.0 < address).max_by_key(|e| *e.0);
                let upper = m.iter().filter(|e| *e.0 > address).min_by_key(|e| *e.0);
                // (By the title's range where known, else the host structure's.)
                let reach = |e: &Entry| if e.title_size > 0 { e.title_size } else { e.now.size.max(e.now.storage.len) };
                let inside = lower.filter(|(k, e)| address - **k < reach(e)).map_or_else(
                    || "no".to_owned(),
                    |(k, e)| format!("yes, {:#x} into {k:#x} (title range {:#x})", address - k, e.title_size),
                );
                (
                    now,
                    lower.map_or_else(|| "none".to_owned(), |(k, e)| format!("{} ({:#x} below)", note(*k, e), address - k)),
                    upper.map_or_else(|| "none".to_owned(), |(k, e)| format!("{} ({:#x} above)", note(*k, e), k - address)),
                    inside,
                )
            }
        }
    };
    let left = left_at(address).map_or_else(|| "no".to_owned(), |f| format!("yes, at frame {f} ({} frames before the top level)", b.top_frame as i64 - f as i64));
    let asked = asked(address).map_or_else(
        || "never".to_owned(),
        |a| {
            format!(
                "{} times, last {:?} ({}) at frame {}, first at frame {} (top level at frame {})",
                a.times,
                a.how,
                if a.top { "top" } else { "bottom" },
                a.last,
                a.first,
                b.top_frame
            )
        },
    );
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut q: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size; the query reads nothing of the memory.
    let known = unsafe { VirtualQuery(address as *const _, &mut q, size_of_val(&q)) } != 0;
    tracing::info!(
        target: "leonida_gpu::rt",
        n = said,
        address = format_args!("{address:#x}"),
        low_bits = format_args!("{:#x}", address & 0xFF),
        top_level = format_args!("{:#x} ({} instances)", b.title, b.count),
        instances_naming = n,
        first_instance = index,
        id = format_args!("{:#x}", x & 0x00FF_FFFF),
        mask = format_args!("{:#x}", x >> 24),
        contribution = format_args!("{:#x}", y & 0x00FF_FFFF),
        flags = format_args!("{:#x}", y >> 24),
        now = %now,
        below = %below,
        above = %above,
        inside = %inside,
        left_the_map = %left,
        title_calls = %asked,
        state = format_args!("{:#x}", if known { q.State } else { 0 }),
        kind = format_args!("{:#x}", if known { q.Type } else { 0 }),
        protect = format_args!("{:#x}", if known { q.Protect } else { 0 }),
        region = format_args!("{:#x}+{:#x}", q.BaseAddress as usize, q.RegionSize),
        "host ray tracing: an address top levels' instances name that has no host structure (the first 64 distinct are said)"
    );
}

impl Built {
    fn copy(&self) -> Option<Arc<PoolCopy>> {
        self.copy.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn holds_now(&self) -> Vec<Arc<Built>> {
        self.holds.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// At the mark (title memory as the CPU sees it then; nothing of the list's submission reads it): a
/// top level's `n` instance descriptions at title address `title`, each bottom level's title address
/// replaced by its host structure's (one recorded before it, or built), into the upload memory at
/// `data` the build reads; `top` holds the bottom levels it names from now on.
fn instances(title: u64, n: u32, data: usize, top: &Arc<Built>, on: (usize, u64)) {
    let len = n as usize * 64;
    // SAFETY: the list's upload memory of `len` bytes, held until the list is reset.
    let out = unsafe { std::slice::from_raw_parts_mut(data as *mut u8, len) };
    if !crate::host::read_into(title as *const u8, out) {
        // Not readable: no instance.
        out.fill(0);
        add(C::Masked, u64::from(n));
        return;
    }
    let frame = crate::frame::current();
    let mut holds: Vec<Arc<Built>> = Vec::new();
    let map = map_read();
    let (_, masked) = translate_instances(out, |blas| {
        let Some(e) = map.as_ref().and_then(|m| m.get(&blas)) else {
            miss(if has_left(blas) { Miss::Left } else { Miss::Unknown });
            return None;
        };
        let Some(b) = e.readable_before(on, top.seq).cloned() else {
            miss(if e.now.top { Miss::Top } else { Miss::NotReadable });
            return None;
        };
        if b.top {
            miss(Miss::Top);
            return None;
        }
        b.used.store(frame, Ordering::Relaxed);
        let gpu = b.storage.gpu;
        if !holds.last().is_some_and(|h| Arc::ptr_eq(h, &b)) {
            holds.push(b);
        }
        Some(gpu)
    });
    drop(map);
    holds.sort_by_key(|b| Arc::as_ptr(b) as usize);
    holds.dedup_by(|a, b| Arc::ptr_eq(a, b));
    *top.holds.lock().unwrap_or_else(|e| e.into_inner()) = holds;
    add(C::Instances, u64::from(n));
    add(C::Masked, masked);
}

/// D3D12 instance descriptions (64 bytes: transform, id and mask at +48, contribution and flags at
/// +52, the bottom level at +56) with each bottom level's address replaced by `lookup`'s; the flags
/// byte cut to D3D12's four (the title's can hold 0xC0); an instance `lookup` has nothing for gets
/// mask 0 and no structure (it keeps its place, so instance indices do not move). The instances
/// that name one, and those masked.
fn translate_instances(descs: &mut [u8], mut lookup: impl FnMut(u64) -> Option<u64>) -> (u64, u64) {
    let (mut named, mut masked) = (0u64, 0u64);
    for d in descs.chunks_exact_mut(64) {
        let word = |d: &[u8], at: usize| u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
        let flags = word(d, 52) & 0x0FFF_FFFF;
        d[52..56].copy_from_slice(&flags.to_le_bytes());
        let blas = u64::from(word(d, 56)) | u64::from(word(d, 60)) << 32;
        if blas == 0 {
            continue;
        }
        named += 1;
        match lookup(blas) {
            Some(gpu) => d[56..64].copy_from_slice(&gpu.to_le_bytes()),
            None => {
                let id = word(d, 48) & 0x00FF_FFFF;
                d[48..52].copy_from_slice(&id.to_le_bytes());
                d[56..64].fill(0);
                masked += 1;
            }
        }
    }
    (named, masked)
}

// ---- binding ----

/// A program's structure view names the title's top level at `title`: the host address of its host
/// structure to bind on `list`, or `None` to drop the dispatch (no host side, an address nothing
/// built, or one whose first build is not yet ahead of the list).
pub(crate) fn tlas(list: &HostList, title: u64) -> Option<u64> {
    let mut t = cpu::start();
    let r = tlas_inner(list, title);
    cpu::lap(cpu::TLAS, &mut t);
    r
}

fn tlas_inner(list: &HostList, title: u64) -> Option<u64> {
    report();
    let dropped = |c: C, why: &str| {
        count(c);
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                target: "leonida_gpu::rt",
                title = format_args!("{title:#x}"),
                why,
                "host ray tracing (shadow): a dispatch that traces a host structure is dropped (the first 8 are said)"
            );
        }
        None
    };
    if !shadow() || ready().is_none() {
        return dropped(C::DropNotReady, "no host ray tracing (LEONIDA_RT_HOST=shadow and tier 1.1 needed)");
    }
    if title == 0 {
        return dropped(C::DropUnknown, "the view names no structure");
    }
    let map = map_read();
    let Some(entry) = map.as_ref().and_then(|m| m.get(&title)) else {
        drop(map);
        return dropped(C::DropUnknown, "no host structure was built at the address");
    };
    let Some(b) = entry.readable(list_key(list)).filter(|b| b.top).cloned() else {
        drop(map);
        return dropped(C::DropUnbuilt, "its first build is not yet ahead of the list");
    };
    drop(map);
    b.used.store(crate::frame::current(), Ordering::Relaxed);
    list.keep_once(&b.storage.resource);
    count(C::Binds);
    Some(b.storage.gpu)
}

// ---- upkeep ----

/// Gives back the memory of structures let go long enough ago, lets stale structures leave the map
/// and forgets marks never reached (once a second at most).
fn sweep() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now_ms = crate::host::now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now_ms.saturating_sub(last) < 1000 || LAST.compare_exchange(last, now_ms, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let frame = crate::frame::current();
    let mut t = cpu::start();
    read_backs(frame);
    cpu::lap(cpu::S_BACKS, &mut t);
    compared_backs(frame);
    cpu::lap(cpu::S_COMPARED, &mut t);
    let keep_for = keep_frames();
    // Idle structures go only when memory is short: one no top level named lately may be named
    // again (the title builds ahead of use and keeps what it built; its frees are not seen), and
    // once out of the map it stays masked until the title builds there again.
    let placed = memory().placed;
    let pressure = placed > pressure_bytes();
    // Stale structures; a top level used lately keeps the bottom levels it names. The structure a
    // newer build at the same address replaced goes once the newer one's build is submitted (lists
    // recorded since read the newer one; its memory then waits [`GRAVE_FRAMES`] for the ones in
    // flight, and a top level that names it holds it until that top level is built anew).
    // Idle is counted to the oldest read back still to come (LEONIDA_RT_EVICT_HORIZON, on unless =0): a
    // bottom level a GPU top level named is marked used only when its read back comes, a second or more
    // later, so one named since then looked idle, went under memory pressure and stayed masked (19 Dec
    // 2026: ~1.4M masked instances on a long drive). At most [`HORIZON_MOST`] frames back.
    let horizon = if evict_horizon() {
        let oldest = READ_BACKS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|b| b.top_frame.min(b.frame)).min();
        oldest.map_or(frame, |o| o.max(frame.saturating_sub(HORIZON_MOST)).min(frame))
    } else {
        frame
    };
    let evicted = {
        let mut m = map_write();
        let Some(m) = m.as_mut() else { return };
        // (A top level translated on the GPU holds every bottom level it could name: which it named
        // comes back by `read_backs`.)
        for e in m.values().filter(|e| {
            e.now.top
                && !e.now.gpu_instances.load(Ordering::Relaxed)
                && frame.saturating_sub(e.now.used.load(Ordering::Relaxed)) < keep_for
        }) {
            for b in e.now.holds_now() {
                b.used.fetch_max(frame, Ordering::Relaxed);
            }
        }
        // Copies the translated 6d7f has not read lately go (their memory waits in the graves):
        // after [`COPY_KEEP`] idle windows, or one when memory is short (copies go before
        // structures: without one a hit takes the fallback, without a structure it is masked).
        let mut freed = 0u64;
        if pool_on() && any_traced() {
            let window = keep_frames() * if pressure { 1 } else { COPY_KEEP };
            let mut dropped = 0u64;
            for e in m.values().filter(|e| !e.now.top) {
                let since = e.now.pooled.load(Ordering::Relaxed).max(e.since);
                if frame.saturating_sub(since) >= window {
                    let gone = e.now.copy.lock().unwrap_or_else(|x| x.into_inner()).take();
                    if let Some(c) = gone {
                        dropped += 1;
                        // (Counted once: a copy shared by updates or aliases goes with its last holder.)
                        if Arc::strong_count(&c) == 1 {
                            freed += c.len;
                        }
                    }
                }
            }
            add(C::CopiesDropped, dropped);
        }
        let placed = placed.saturating_sub(freed);
        let pressure = placed > pressure_bytes();
        let before = m.len();
        let mut out = Vec::new();
        for e in m.values_mut() {
            if e.before.is_some() && e.now.storage.built.load(Ordering::Acquire) {
                out.push(e.before.take());
                count(C::BeforeReleased);
            }
        }
        let mut keys = Vec::new();
        if pressure {
            // The longest idle first, until what they hold brings the placed bytes under the mark
            // (a structure another address shares by a copy counted at each; near enough).
            let mut idle: Vec<(u64, u64, u64)> = m
                .iter()
                .map(|(&k, e)| (e.now.used.load(Ordering::Relaxed), k, e.now.storage.len))
                .filter(|e| horizon.saturating_sub(e.0) >= keep_for)
                .collect();
            idle.sort_unstable();
            let mut over = placed.saturating_sub(relieved_bytes());
            for (_, k, len) in idle {
                if over == 0 {
                    break;
                }
                over = over.saturating_sub(len);
                if let Some(mut e) = m.remove(&k) {
                    out.push(e.before.take());
                    keys.push(k);
                }
            }
            add(C::EvictedPressure, keys.len() as u64);
        }
        add(C::Evicted, (before - m.len()) as u64);
        left_map(keys);
        out
    };
    drop(evicted);
    cpu::lap(cpu::S_MAP, &mut t);
    // Marks a recording left behind (never submitted, or cut short).
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (asked, _)| frame.saturating_sub(*asked) < STALE_FRAMES);
    // Memory let go long enough ago.
    let due: Vec<Grave> = {
        let mut g = graves();
        let mut due = Vec::new();
        while let Some((at, when, _)) = g.front() {
            if frame < at + GRAVE_FRAMES || when.elapsed().as_secs_f64() < 1.0 {
                break;
            }
            if let Some((_, _, grave)) = g.pop_front() {
                due.push(grave);
            }
        }
        due
    };
    if due.is_empty() {
        return;
    }
    let mut m = memory();
    let mut pool_ranges = Vec::new();
    for grave in due {
        match grave {
            Grave::PoolRange { at, len } => {
                m.placed = m.placed.saturating_sub(len);
                pool_ranges.push((at, len));
            }
            Grave::PoolBuffer { resource, len } => {
                m.pool_bytes = m.pool_bytes.saturating_sub(len);
                drop(resource);
            }
            Grave::Range { slab, at, len } => {
                m.placed = m.placed.saturating_sub(len);
                let empty = m.slabs.get_mut(&slab).is_some_and(|s| {
                    s.runs.give(at, len);
                    s.runs.free() == SLAB
                });
                // An empty slab goes, but the last one stays for the next structures.
                if empty && m.slabs.len() > 1 {
                    m.slabs.remove(&slab);
                    m.slab_bytes = m.slab_bytes.saturating_sub(SLAB);
                }
            }
            Grave::Own { resource, len } => {
                m.placed = m.placed.saturating_sub(len);
                m.own_bytes = m.own_bytes.saturating_sub(len);
                drop(resource);
            }
        }
    }
    // (The pool's lock after the memory's: `pool_copy` takes them the other way round.)
    drop(m);
    if !pool_ranges.is_empty() {
        let mut p = pool();
        for (at, len) in pool_ranges {
            p.runs.give(at, len);
            p.used = p.used.saturating_sub(len);
        }
    }
}

/// When the next report is due after one at `since_first` ms from the first call: the first a
/// second after that call, then every two seconds for half a minute (a run that faults early still
/// shows its counts), then every ten.
fn report_gap(since_first: u64, printed: u64) -> u64 {
    if printed == 0 {
        1_000
    } else if since_first < 30_000 {
        2_000
    } else {
        10_000
    }
}

/// Now and then (`leonida_gpu::rt=info`, [`report_gap`]): what the title asked, what the host
/// made, its memory, binds and drops.
fn report() {
    static FIRST: AtomicU64 = AtomicU64::new(0);
    static LAST: AtomicU64 = AtomicU64::new(0);
    static PRINTED: AtomicU64 = AtomicU64::new(0);
    static FRAME: AtomicU64 = AtomicU64::new(0);
    let now_ms = crate::host::now_ms().max(1);
    let last = LAST.load(Ordering::Relaxed);
    if last == 0 {
        if LAST.compare_exchange(0, now_ms, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            FIRST.store(now_ms, Ordering::Relaxed);
            FRAME.store(crate::frame::current(), Ordering::Relaxed);
        }
        return;
    }
    let gap = report_gap(now_ms.saturating_sub(FIRST.load(Ordering::Relaxed)), PRINTED.load(Ordering::Relaxed));
    if now_ms.saturating_sub(last) < gap || LAST.compare_exchange(last, now_ms, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    PRINTED.fetch_add(1, Ordering::Relaxed);
    let frame = crate::frame::current();
    let frames = frame.saturating_sub(FRAME.swap(frame, Ordering::Relaxed)).max(1);
    refit_line(frames);
    zero_line(frames);
    index_title_line(frames);
    window_line(frames);
    let c: Vec<u64> = COUNTS.iter().map(|a| a.swap(0, Ordering::Relaxed)).collect();
    let g = |k: C| c[k as usize];
    let (structures, tops) = map_read().as_ref().map_or((0, 0), |m| (m.len(), m.values().filter(|e| e.now.top).count()));
    let (slab_mb, own_mb, placed_mb, slabs) = {
        let m = memory();
        (m.slab_bytes >> 20, m.own_bytes >> 20, m.placed >> 20, m.slabs.len())
    };
    let waiting = graves().len();
    let refused = [
        ("cap", g(C::RefusedCap)),
        ("memory", g(C::RefusedMemory)),
        ("vertex format", g(C::RefusedVertexFormat)),
        ("index format", g(C::RefusedIndexFormat)),
        ("alignment", g(C::RefusedAlignment)),
        ("no host copy", g(C::RefusedNoCopy)),
        ("procedural", g(C::RefusedProcedural)),
        ("layout", g(C::RefusedLayout)),
        ("unreadable", g(C::RefusedUnreadable)),
        ("format 16 header", g(C::RefusedHeader)),
        ("copy mode", g(C::RefusedCopyMode)),
        ("size guards", g(C::RefusedSize)),
        ("null buffer", g(C::RefusedNull)),
        ("input unreadable", g(C::RefusedInputUnreadable)),
        ("packed header", g(C::RefusedPackedHeader)),
    ];
    let refused_all: u64 = refused.iter().map(|r| r.1).sum();
    let refused_text: Vec<String> = refused.iter().filter(|r| r.1 > 0).map(|r| format!("{} {}", r.0, r.1)).collect();
    tracing::info!(
        target: "leonida_gpu::rt",
        "host ray tracing ({}, steps {:?}, inputs {:?}), last {frames} frames: seen {} build calls ({} bottom, {} top), {} rehydrate calls, {} copies; \
         made {} bottom ({} updates, {} updates made full, {} in place, {} decoded index buffers, {} clamped index buffers, {} decoded positions), {} top, {} aliased by copies; \
         not made by the steps: {} unmarked calls, {} structures skipped; \
         inputs from copies {} (buffers) + {} (windows), from title memory {} ({} MB), title-visible writes {} (must be 0); \
         unreadable inputs with no copy: {} in a buffer never copied, {} over windows that do not hold them, {} with neither; packed indices sized to their copy {}; \
         refused {} ({}); binds {}, dropped dispatches {} (unbuilt {}, unknown {}, not ready {}); instances {} ({} masked: on the CPU {} unknown, {} left the map, {} not readable ahead, {} top levels; \
         on the GPU {} top levels with {} instances, {} unknown, {} left the map, {} not readable ahead, {} top levels, {} read backs, \
         {} missed addresses not listed, {} left rows in the tables); copies of a source we hold nothing for {}; \
         marks lost {}, no list {}, evicted {} ({} idle under memory pressure), {} gone with their title memory given out again \
         ({} prebuild answers seen); live {} structures ({} top), placed {} MB in {} slabs ({} MB) and own buffers ({} MB), cap {} MB, {} waiting to go; \
         transient {} MB (buffers reused {}, made {}); only: compacted sizes answered {} (failed {}, other post-build asks {}), \
         dispatches of programs reading the title's structures dropped {}, run {}, builder program dispatches {} (must be 0)",
        if only() { "only" } else { "shadow" },
        stage(),
        inputs_mode(),
        g(C::CallsBuild),
        g(C::SeenBottom),
        g(C::SeenTop),
        g(C::CallsRehydrate),
        g(C::CallsCopy),
        g(C::MadeBottom) + g(C::MadeUpdate),
        g(C::MadeUpdate),
        g(C::UpdateAsFull),
        g(C::InPlace),
        g(C::Decoded),
        g(C::Clamped),
        g(C::Positions),
        g(C::MadeTop),
        g(C::Aliased),
        g(C::Unmarked),
        g(C::Skipped),
        g(C::FromCopies),
        g(C::FromWindows),
        g(C::FromTitle),
        g(C::TitleBytes) >> 20,
        INVARIANT.load(Ordering::Relaxed),
        g(C::UnheldBuffer),
        g(C::UnheldShort),
        g(C::UnheldNothing),
        g(C::PackedToCopyEnd),
        refused_all,
        if refused_text.is_empty() { "none".to_owned() } else { refused_text.join(", ") },
        g(C::Binds),
        g(C::DropUnbuilt) + g(C::DropUnknown) + g(C::DropNotReady),
        g(C::DropUnbuilt),
        g(C::DropUnknown),
        g(C::DropNotReady),
        g(C::Instances) + g(C::GpuInstances),
        g(C::Masked),
        g(C::MissUnknown),
        g(C::MissLeft),
        g(C::MissNotReadable),
        g(C::MissTop),
        g(C::GpuTops),
        g(C::GpuInstances),
        g(C::GpuMissUnknown),
        g(C::GpuMissLeft),
        g(C::GpuMissNotReadable),
        g(C::GpuMissTop),
        g(C::GpuReadBacks),
        g(C::GpuMissListFull),
        g(C::LeftRows),
        g(C::CopyNoSource),
        g(C::MarksLost),
        g(C::NoList),
        g(C::Evicted),
        g(C::EvictedPressure),
        g(C::Reused),
        g(C::Prebuilt),
        structures,
        tops,
        placed_mb,
        slabs,
        slab_mb,
        own_mb,
        cap() >> 20,
        waiting,
        g(C::TransientBytes) >> 20,
        g(C::PoolReused),
        g(C::PoolMade),
        g(C::PostAnswered),
        g(C::PostFailed),
        g(C::PostOther),
        g(C::ReaderDispatches),
        g(C::ReaderRuns),
        g(C::BuilderDispatches),
    );
    let k = split();
    let (pool_len, pool_grows, pool_used, pool_made) = {
        let p = pool();
        (p.len, p.grows, p.used, p.made)
    };
    let mb = |b: u64| format!("{:.1}", b as f64 / f64::from(1 << 20));
    tracing::info!(
        target: "leonida_gpu::rt",
        "host ray tracing memory: bottom {} ({} MB, {} MB of it slack past the structures), top {} ({} MB, {} MB slack); \
         named by the top levels' instances {} bottom ({} MB), not named {} ({} MB), held by top levels but out of the map {} ({} MB); \
         replaced and kept until the newer is submitted {} ({} MB), {} released since; addresses sharing a structure by copies {}; \
         slabs {} MB with {} MB free, own buffers {} MB, waiting to go {} ({} MB); placed {} MB, cap {} MB; idle after {} frames, evicted past {} MB placed; \
         triangle pool {}: buffer {} MB ({} grows), copies {} MB, {} copies made in all; corners written for {} bottom levels ({} triangles), \
         {} too big for a copy, {} with the pool full, {} builds given no copy (no traced top level named them lately), {} copies let go; \
         instance tables bound {}",
        k.bottom.0,
        mb(k.bottom.1),
        mb(k.bottom_slack),
        k.top.0,
        mb(k.top.1),
        mb(k.top_slack),
        k.named.0,
        mb(k.named.1),
        k.bottom.0.saturating_sub(k.named.0 - k.held_out.0),
        mb(k.bottom.1.saturating_sub(k.named.1 - k.held_out.1)),
        k.held_out.0,
        mb(k.held_out.1),
        k.before.0,
        mb(k.before.1),
        g(C::BeforeReleased),
        k.shared,
        mb(k.slab_bytes),
        mb(k.slab_free),
        mb(k.own_bytes),
        k.graves.0,
        mb(k.graves.1),
        mb(k.placed),
        cap() >> 20,
        keep_frames(),
        pressure_bytes() >> 20,
        if pool_on() { "on" } else { "off" },
        mb(pool_len),
        pool_grows,
        mb(pool_used),
        pool_made,
        g(C::CornerCopies),
        g(C::CornerTriangles),
        g(C::PoolTooBig),
        g(C::PoolFull),
        g(C::CornersSkipped),
        g(C::CopiesDropped),
        g(C::CopiesBound),
    );
}

/// The memory of the host structures by what holds it ([`report`]'s second line): (count, bytes)
/// each, a storage counted once.
#[derive(Default, Debug, PartialEq)]
struct Split {
    bottom: (u64, u64),
    bottom_slack: u64,
    top: (u64, u64),
    top_slack: u64,
    /// Bottom levels the top levels in the map name (their last instance lists).
    named: (u64, u64),
    /// Of those, ones no longer in the map (replaced or evicted; held until the top level is rebuilt).
    held_out: (u64, u64),
    /// Structures kept as the one before a newer build at the same address.
    before: (u64, u64),
    /// Map addresses whose structure another address has too (copies).
    shared: u64,
    slab_bytes: u64,
    slab_free: u64,
    own_bytes: u64,
    graves: (u64, u64),
    placed: u64,
}

fn split() -> Split {
    use std::collections::HashSet;
    let mut k = Split::default();
    let mut seen: HashSet<usize> = HashSet::new();
    let mut in_map: HashSet<usize> = HashSet::new();
    let mut named: HashSet<usize> = HashSet::new();
    {
        let map = map_read();
        if let Some(m) = map.as_ref() {
            for e in m.values() {
                k.shared += u64::from(e.shared);
                let b = &e.now;
                in_map.insert(Arc::as_ptr(&b.storage) as usize);
                if seen.insert(Arc::as_ptr(&b.storage) as usize) {
                    let slack = b.storage.len.saturating_sub(b.size);
                    if b.top {
                        k.top = (k.top.0 + 1, k.top.1 + b.storage.len);
                        k.top_slack += slack;
                    } else {
                        k.bottom = (k.bottom.0 + 1, k.bottom.1 + b.storage.len);
                        k.bottom_slack += slack;
                    }
                }
                if let Some(before) = &e.before
                    && seen.insert(Arc::as_ptr(&before.storage) as usize)
                {
                    k.before = (k.before.0 + 1, k.before.1 + before.storage.len);
                }
            }
            for e in m.values().filter(|e| e.now.top) {
                for b in e.now.holds_now() {
                    let key = Arc::as_ptr(&b.storage) as usize;
                    if named.insert(key) {
                        k.named = (k.named.0 + 1, k.named.1 + b.storage.len);
                        if !in_map.contains(&key) {
                            k.held_out = (k.held_out.0 + 1, k.held_out.1 + b.storage.len);
                        }
                    }
                }
            }
        }
    }
    {
        let m = memory();
        k.slab_bytes = m.slab_bytes;
        k.slab_free = m.slabs.values().map(|s| s.runs.free()).sum();
        k.own_bytes = m.own_bytes;
        k.placed = m.placed;
    }
    let g = graves();
    k.graves = (
        g.len() as u64,
        g.iter()
            .map(|(_, _, grave)| match grave {
                Grave::Range { len, .. }
                | Grave::Own { len, .. }
                | Grave::PoolRange { len, .. }
                | Grave::PoolBuffer { len, .. } => *len,
            })
            .sum(),
    );
    k
}

// ---- our passes ----

/// Bytes of vertex format 16's header before the vertex buffer ([`POSITIONS`]).
const POSITIONS_HEADER: u64 = 32;

/// The console's packed index buffer (DXGI format 53) as 16-bit indices (R16_UINT), in triangle
/// order, one pair of triangles a thread: the pair's six indices are three whole dwords at 12 bytes a
/// pair, so no two threads write one dword. The last pair of an odd count has a second triangle of
/// 0 0 0, past the build's index count. At `bias` bytes into t0: a 12-byte header (dword 0 bits 16:0
/// the block records, dword 1 the triangle dwords), the 16-byte block records, a dword per triangle
/// (corners in bits 6:0, 13:7, 20:14, block in 31:21), then the 16-bit indices; a block's base in
/// indices is its record's dword 0 bit 14 << 16 | dword 1 bits 15:0. A triangle past the triangle
/// dwords, or an index past the vertices or the buffer, is 0 0 0. `swap`: corners 0 and 2 change
/// places (the geometry's stride bit 15). (VODKA's `DECODE`, with its root signature here.)
const DECODE: &str = r#"
#define RS "RootConstants(num32BitConstants=5, b0), SRV(t0), UAV(u0)"
cbuffer C : register(b0) { uint triangles; uint swap; uint bias; uint vertex_count; uint ib_bytes; };
ByteAddressBuffer ib : register(t0);
RWByteAddressBuffer outb : register(u0);
uint u16at(uint o) {
    uint a = bias + o;
    uint w = ib.Load(a & ~3u);
    return (w >> ((a & 2u) * 8u)) & 0xFFFFu;
}
uint3 corners(uint t, uint first, uint words, uint blocks, uint at) {
    if (t >= triangles || t >= words) return uint3(0u, 0u, 0u);
    uint tri = ib.Load(bias + first + 4u * t);
    uint id = tri >> 21;
    if (id >= blocks) return uint3(0u, 0u, 0u);
    uint2 rec = ib.Load2(bias + 12u + 16u * id);
    uint base = (((rec.x >> 14) & 1u) << 16) | (rec.y & 0xFFFFu);
    uint c0 = tri & 0x7Fu;
    uint c1 = (tri >> 7) & 0x7Fu;
    uint c2 = (tri >> 14) & 0x7Fu;
    if (swap != 0u) { uint c = c0; c0 = c2; c2 = c; }
    uint max_c = max(c0, max(c1, c2));
    uint max_off = 2u * (base + max_c);
    uint stream_bytes = ib_bytes - at;
    if (stream_bytes < 4u || (max_off & ~3u) > stream_bytes - 4u) return uint3(0u, 0u, 0u);
    uint3 v = uint3(u16at(at + 2u * (base + c0)), u16at(at + 2u * (base + c1)), u16at(at + 2u * (base + c2)));
    if (v.x >= vertex_count || v.y >= vertex_count || v.z >= vertex_count) {
        return uint3(0u, 0u, 0u);
    }
    return v;
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint p = id.x;
    if (2u * p >= triangles) return;
    uint blocks = ib.Load(bias) & 0x1FFFFu;
    uint words = ib.Load(bias + 4u);
    uint first = 12u + 16u * blocks;
    if (vertex_count == 0u || first > ib_bytes || words > ((ib_bytes - first) >> 2)) {
        outb.Store3(12u * p, uint3(0u, 0u, 0u));
        return;
    }
    uint at = first + 4u * words;
    uint3 a = corners(2u * p, first, words, blocks, at);
    uint3 b = corners(2u * p + 1u, first, words, blocks, at);
    outb.Store3(12u * p, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
}
"#;

/// The title's instance descriptions (64 bytes at `bias` into t0, the bottom level's title address
/// at +56) with that address replaced by its host structure's, found in the table t1 of (title,
/// host) rows sorted by title address (VODKA's `INSTANCES`), and the flags byte (+55) cut to the four
/// D3D12 instance flags. An instance whose structure is not there or not usable gets mask 0 and no
/// structure (it keeps its place, so instance indices do not move); after the instances in u0, the
/// feedback ([`FEEDBACK_HEAD`]): the misses by why (dwords 0 unknown, 1 not readable, 2 a top level,
/// 3 left the map; 4 missed addresses that found no slot), the first 32 distinct missed addresses
/// (a slot is claimed by a key made from the address; a key may stand for two addresses, rarely)
/// with how many instances named each, and a dword a row, 1 where an instance named it. `mode` 0
/// clears that feedback first (its own dispatch).
const INSTANCES: &str = r#"
#define RS "RootConstants(num32BitConstants=5, b0), SRV(t0), SRV(t1), UAV(u0)"
cbuffer C : register(b0) { uint count; uint entries; uint bias; uint mode; uint copies_at; };
ByteAddressBuffer src : register(t0);
ByteAddressBuffer table : register(t1);
// (table: 16 bytes of header, the rows in it (at most `entries`), then 16 bytes a row, then past
// `entries` rows a dword a row: its copy word, 0 none.)
RWByteAddressBuffer outb : register(u0);
bool before(uint2 a, uint2 b) { return a.y < b.y || (a.y == b.y && a.x < b.x); }
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    uint fb = 64u * count;
    uint slots = fb + 32u;
    uint rows = slots + 32u * 32u;
    if (mode == 0u) {
        if (i < 8u + 8u * 32u + entries) outb.Store(fb + 4u * i, 0u);
        return;
    }
    if (i >= count) return;
    uint at = bias + 64u * i;
    uint4 d0 = src.Load4(at);
    uint4 d1 = src.Load4(at + 16u);
    uint4 d2 = src.Load4(at + 32u);
    uint4 d3 = src.Load4(at + 48u);
    uint2 title = d3.xy;
    d3.y &= 0x0FFFFFFFu;
    uint2 blas = d3.zw;
    uint copy = 0u;
    if (blas.x != 0u || blas.y != 0u) {
        uint n = min(table.Load(0u), entries);
        uint lo = 0u;
        uint hi = n;
        while (lo < hi) {
            uint mid = (lo + hi) / 2u;
            if (before(table.Load2(16u + 16u * mid), blas)) lo = mid + 1u; else hi = mid;
        }
        uint why = 0u;
        bool ok = false;
        if (lo < n) {
            uint4 e = table.Load4(16u + 16u * lo);
            if (e.x == blas.x && e.y == blas.y) {
                outb.Store(rows + 4u * lo, 1u);
                if (e.w != 0xFFFFFFFFu) {
                    ok = true;
                    d3.zw = e.zw;
                    copy = table.Load(16u + 16u * entries + 4u * lo);
                } else {
                    why = e.z;
                }
            }
        }
        if (!ok) {
            d3.x &= 0x00FFFFFFu;
            d3.zw = uint2(0u, 0u);
            uint was;
            outb.InterlockedAdd(fb + 4u * min(why, 3u), 1u, was);
            uint key = (blas.x ^ (blas.y * 0x9E3779B1u)) | 1u;
            bool listed = false;
            for (uint s = 0u; s < 32u && !listed; s++) {
                uint slot = slots + 32u * s;
                uint had;
                outb.InterlockedCompareExchange(slot, 0u, key, had);
                if (had == 0u) {
                    outb.Store4(slot + 4u, uint4(blas.x, blas.y, title.x, title.y));
                    outb.Store(slot + 24u, i);
                }
                if (had == 0u || had == key) {
                    outb.InterlockedAdd(slot + 20u, 1u, was);
                    listed = true;
                }
            }
            if (!listed) outb.InterlockedAdd(fb + 16u, 1u, was);
        }
    }
    outb.Store4(64u * i, d0);
    outb.Store4(64u * i + 16u, d1);
    outb.Store4(64u * i + 32u, d2);
    outb.Store4(64u * i + 48u, d3);
    if (copies_at != 0u) outb.Store(copies_at + 4u * i, copy);
}
"#;

/// A bottom level's corners into the triangle pool (`POOL-CONTRACT.md`), a dispatch a geometry, a
/// triangle a thread: the triangle's three corners in index order (16- or 32-bit indices at `ib`
/// bytes into t0, or none), each a position of the vertex format the build takes (`vformat`, at
/// `vbias` bytes into t1 and `stride` apart; an index past the vertices reads vertex 0) through the
/// geometry's transform, as 9 floats at the copy (`at` bytes into u0) past its header; thread 0
/// writes the geometry's first triangle into the header, and of geometry 0 the count and total.
const CORNERS: &str = r#"
#define RS "RootConstants(num32BitConstants=28, b0), SRV(t0), SRV(t1), UAV(u0)"
cbuffer C : register(b0) {
    uint triangles; uint ibias; uint ikind; uint vbias;
    uint stride; uint vformat; uint vertices; uint at;
    uint first; uint g; uint G; uint total;
    uint transformed; uint p0; uint p1; uint p2;
    float4 m0; float4 m1; float4 m2;
};
ByteAddressBuffer ib : register(t0);
ByteAddressBuffer vb : register(t1);
RWByteAddressBuffer pool : register(u0);
uint index_of(uint k) {
    if (ikind == 0u) return k;
    if (ikind == 4u) return ib.Load(ibias + 4u * k);
    uint o = ibias + 2u * k;
    uint w = ib.Load(o & ~3u);
    return (o & 2u) != 0u ? (w >> 16) : (w & 0xFFFFu);
}
uint h16(uint o) { uint w = vb.Load(o & ~3u); return (o & 2u) != 0u ? (w >> 16) : (w & 0xFFFFu); }
uint b8(uint o) { return (vb.Load(o & ~3u) >> ((o & 3u) * 8u)) & 0xFFu; }
float sn16(uint v) { return max(float(int(v << 16) >> 16) / 32767.0, -1.0); }
float sn8(uint v) { return max(float(int(v << 24) >> 24) / 127.0, -1.0); }
float3 position(uint v) {
    if (v >= vertices) v = 0u;
    uint o = vbias + v * stride;
    switch (vformat) {
    case 6u: return asfloat(vb.Load3(o));
    case 16u: return float3(asfloat(vb.Load2(o)), 0.0);
    case 10u: return float3(f16tof32(h16(o)), f16tof32(h16(o + 2u)), f16tof32(h16(o + 4u)));
    case 34u: return float3(f16tof32(h16(o)), f16tof32(h16(o + 2u)), 0.0);
    case 13u: return float3(sn16(h16(o)), sn16(h16(o + 2u)), sn16(h16(o + 4u)));
    case 37u: return float3(sn16(h16(o)), sn16(h16(o + 2u)), 0.0);
    case 11u: return float3(h16(o), h16(o + 2u), h16(o + 4u)) / 65535.0;
    case 35u: return float3(h16(o), h16(o + 2u), 0.0) / 65535.0;
    case 24u: { uint w = vb.Load(o); return float3(w & 1023u, (w >> 10) & 1023u, (w >> 20) & 1023u) / 1023.0; }
    case 28u: return float3(b8(o), b8(o + 1u), b8(o + 2u)) / 255.0;
    case 31u: return float3(sn8(b8(o)), sn8(b8(o + 1u)), sn8(b8(o + 2u)));
    case 49u: return float3(b8(o), b8(o + 1u), 0.0) / 255.0;
    case 51u: return float3(sn8(b8(o)), sn8(b8(o + 1u)), 0.0);
    default: return float3(0.0, 0.0, 0.0);
    }
}
float3 placed(float3 p) {
    if (transformed == 0u) return p;
    float4 q = float4(p, 1.0);
    return float3(dot(m0, q), dot(m1, q), dot(m2, q));
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint t = id.x;
    if (t == 0u) {
        pool.Store(at + 4u + 4u * g, first);
        if (g == 0u) {
            pool.Store(at, G);
            pool.Store(at + 4u + 4u * G, total);
        }
    }
    if (t >= triangles || vertices == 0u) return;
    uint o = at + 4u * (G + 2u) + 36u * (first + t);
    [unroll] for (uint c = 0u; c < 3u; c++) {
        float3 p = placed(position(index_of(3u * t + c)));
        pool.Store3(o + 12u * c, asuint(p));
    }
}
"#;

/// 16- or 32-bit indices (`size` bytes each, at `bias` bytes into t0) as 32-bit ones, a triangle a
/// thread: a triangle with an index past the vertices becomes 0 0 0 (inactive), so the builder reads
/// no vertex past them.
const INDICES: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer C : register(b0) { uint triangles; uint size; uint bias; uint vertex_count; };
ByteAddressBuffer ib : register(t0);
RWByteAddressBuffer outb : register(u0);
uint index_at(uint i) {
    uint a = bias + i * size;
    uint w = ib.Load(a & ~3u);
    return size == 2u ? ((w >> ((a & 2u) * 8u)) & 0xFFFFu) : w;
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint t = id.x;
    if (t >= triangles) return;
    uint3 v = uint3(index_at(3u * t), index_at(3u * t + 1u), index_at(3u * t + 2u));
    if (v.x >= vertex_count || v.y >= vertex_count || v.z >= vertex_count) {
        v = uint3(0u, 0u, 0u);
    }
    outb.Store3(12u * t, v);
}
"#;

/// The console's vertex format 16, a quantised position of 8 bytes, as the console's builder decodes
/// it, written as R32G32B32_FLOAT for every vertex of a geometry, one vertex a thread.
/// [`POSITIONS_HEADER`] bytes before the vertex buffer (at `bias` bytes into t0): the offset (3
/// floats) and a mode dword, then the scale (3 floats) at -16. A vertex is two dwords d0, d1 at the
/// stride's step: a = d0 bits 31:8, b = d1 bits 15:0 << 8 | d0 bits 7:0, c = d1 bits 31:16, as
/// unsigned integers; p = (a, b, c) * scale + offset per component. The mode orders p's components
/// as x, y, z: 0 (p2, p1, p0), 1 (p1, p2, p0), any other (p0, p1, p2). NaN, infinities and
/// coordinates over 1e10 become a quiet NaN (an inactive triangle). (VODKA's `POSITIONS`.)
const POSITIONS: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer C : register(b0) { uint vertices; uint stride; uint bias; uint unused; };
ByteAddressBuffer vb : register(t0);
RWByteAddressBuffer outb : register(u0);
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    if (v >= vertices) return;
    uint4 head = vb.Load4(bias);
    float3 offset = asfloat(head.xyz);
    float3 scale = asfloat(vb.Load3(bias + 16u));
    uint2 d = vb.Load2(bias + 32u + stride * v);
    float3 q = float3(float(d.x >> 8), float(((d.y & 0xFFFFu) << 8) | (d.x & 0xFFu)), float(d.y >> 16));
    float3 p = q * scale + offset;
    float3 o = head.w == 0u ? p.zyx : (head.w == 1u ? p.yzx : p);
    uint3 u = asuint(o);
    uint3 m = u & 0x7FFFFFFFu;
    if (m.x > 0x501502F9u || m.y > 0x501502F9u || m.z > 0x501502F9u) {
        u = uint3(0x7FC00000u, 0x7FC00000u, 0x7FC00000u);
    }
    outb.Store3(12u * v, u);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_index_buffers_fit_only_the_same_layout_buffer_for_buffer() {
        let kept = [(0usize, 0x1000u64), (2, 0x2000), (1, 0x3000)];
        assert!(kept_fits(&kept, 7, 7, [0, 2, 1].into_iter()));
        assert!(!kept_fits(&kept, 7, 8, [0, 2, 1].into_iter()), "another layout");
        assert!(!kept_fits(&kept, 7, 7, [0, 1, 2].into_iter()), "another order");
        assert!(!kept_fits(&kept, 7, 7, [0, 2].into_iter()), "fewer buffers");
        assert!(!kept_fits(&[], 7, 7, std::iter::empty()), "nothing kept");
        assert_eq!(differing(&[0, 3, 0, 1, 2, 7, 5, 6, 0, 0xFFFF_FFFF, 0, 0]), 1);
        assert!(COMPARE.contains("uint at = min(o, bytes - 4u);") && !COMPARE.contains("kept.Load(o)"), "no load past the piece");
        assert!(COMPARE.contains("uint where = 4u * min(found, bytes / 4u - 1u);"), "nor where the first difference is read");
        let c = Checked { dest: 0x1000, geometry: 2, path: "clamp", triangles: 10, index_bytes: 2, then: (0x40, 4), now: (0x40, 4), kept_frame: 7 };
        let text = mismatch_text(&c, &[2, 7, 5, 6], 9);
        assert!(text.contains("structure 0x1000 geometry 2, clamp path, 10 triangles, indices 16-bit: 2 of 30 dwords differ"), "{text}");
        assert!(text.contains("the first dword 7: kept 0x00000005, fresh 0x00000006") && text.contains("the same place"), "{text}");
        assert_eq!(compare_groups(12), 1);
        assert!(kept_written(true, (1, 1), (2, 1)), "its list was submitted");
        assert!(kept_written(false, (2, 1), (2, 1)), "the same list");
        assert!(!kept_written(false, (1, 1), (2, 1)) && !kept_written(false, (2, 1), (2, 2)), "another list, or this one reset since");
        assert_eq!(compare_groups(4096), 1);
        assert_eq!(compare_groups(4100), 2);
    }

    fn geometry_of(vertices: u32, indices: u32, index_format: u32, transform: bool, flags: u32) -> Geometry {
        Geometry {
            flags,
            transform: transform.then_some([0; 12]),
            index_format,
            vertex_format: 6,
            indices,
            vertices,
            ib: 0,
            vb: 0,
            stride: 12,
            swap: false,
        }
    }

    #[test]
    fn runs_take_first_fit_and_join_when_given_back() {
        let mut r = Runs::whole(1024);
        assert_eq!(r.take(256), Some(0));
        assert_eq!(r.take(512), Some(256));
        assert_eq!(r.take(512), None);
        assert_eq!(r.take(256), Some(768));
        assert_eq!(r.free(), 0);
        r.give(256, 512);
        r.give(0, 256);
        assert_eq!(r.0.len(), 1);
        r.give(768, 256);
        assert_eq!(r.0.len(), 1);
        assert_eq!(r.free(), 1024);
        assert_eq!(r.take(1024), Some(0));
    }

    #[test]
    fn updates_need_the_same_level_flags_and_layout() {
        let base = [geometry_of(100, 300, 57, false, 1)];
        let sig = signature(false, 1, &base);
        let existing = (false, true, 0x05, sig);
        assert!(update_compatible(existing, false, 0x25, sig));
        // Compaction is not counted (it is never asked of the host).
        assert!(update_compatible((false, true, 0x07, sig), false, 0x25, sig));
        assert!(!update_compatible(existing, false, 0x29, sig));
        assert!(!update_compatible(existing, true, 0x25, sig));
        assert!(!update_compatible((false, false, 0x05, sig), false, 0x25, sig));
        for other in [
            geometry_of(101, 300, 57, false, 1),
            geometry_of(100, 303, 57, false, 1),
            geometry_of(100, 300, 42, false, 1),
            geometry_of(100, 300, 57, true, 1),
            geometry_of(100, 300, 57, false, 0),
        ] {
            assert!(!update_compatible(existing, false, 0x25, signature(false, 1, &[other])));
        }
        assert!(update_compatible((true, true, 0x01, signature(true, 10, &[])), true, 0x21, signature(true, 10, &[])));
        assert!(!update_compatible((true, true, 0x01, signature(true, 10, &[])), true, 0x21, signature(true, 11, &[])));
    }

    #[test]
    fn fast_trace_on_top_levels_only_and_never_compaction() {
        assert_eq!(host_flags(true, PREFER_FAST_BUILD | ALLOW_COMPACTION | ALLOW_UPDATE), PREFER_FAST_TRACE | ALLOW_UPDATE);
        assert_eq!(host_flags(false, PREFER_FAST_BUILD | ALLOW_COMPACTION | ALLOW_UPDATE), PREFER_FAST_BUILD | ALLOW_UPDATE);
        assert_eq!(host_flags(false, PERFORM_UPDATE | ALLOW_UPDATE), PERFORM_UPDATE | ALLOW_UPDATE);
    }

    #[test]
    fn instances_get_host_structures_or_mask_zero() {
        let mut descs = vec![0u8; 3 * 64];
        // Instance 0 names 0x1000 (known), instance 1 names 0x2000 (unknown), instance 2 none.
        for (i, blas) in [(0usize, 0x1000u64), (1, 0x2000)] {
            descs[i * 64 + 48..i * 64 + 52].copy_from_slice(&(0xFF00_0007u32).to_le_bytes());
            descs[i * 64 + 52..i * 64 + 56].copy_from_slice(&(0xC300_0002u32).to_le_bytes());
            descs[i * 64 + 56..i * 64 + 64].copy_from_slice(&blas.to_le_bytes());
        }
        let (named, masked) = translate_instances(&mut descs, |b| (b == 0x1000).then_some(0xAB_0000));
        assert_eq!((named, masked), (2, 1));
        let qword = |at: usize| u64::from_le_bytes(descs[at..at + 8].try_into().unwrap());
        let dword = |at: usize| u32::from_le_bytes(descs[at..at + 4].try_into().unwrap());
        assert_eq!(qword(56), 0xAB_0000);
        assert_eq!(dword(48), 0xFF00_0007);
        assert_eq!(dword(52), 0x0300_0002);
        assert_eq!(qword(64 + 56), 0);
        assert_eq!(dword(64 + 48), 0x0000_0007);
        assert_eq!(qword(128 + 56), 0);
    }

    #[test]
    fn decoded_sizes_are_on_256_bytes() {
        assert_eq!(decoded_indices(1), 256);
        assert_eq!(decoded_indices(42), 256);
        assert_eq!(decoded_indices(43), 512);
        assert_eq!(decoded_positions(22), 512);
        assert_eq!(decoded_clamped(21), 256);
        assert_eq!(decoded_clamped(22), 512);
    }

    /// The shadow invariant by construction: this module and the hooks never call what makes or
    /// writes a host copy of title memory, writes title memory, or puts a title range on a list's
    /// submission. (The names are put together here so that this test does not find itself.)
    #[test]
    fn shadow_mode_writes_nothing_the_title_reads() {
        let forbidden: Vec<String> = [
            ("shadow::", "find("),
            ("shadow::", "find_any("),
            (".ref", "resh("),
            ("refresh", "_range("),
            ("gpu_", "writes("),
            ("defer_host", "_read("),
            ("defer_", "refresh("),
            ("defer_", "fill("),
            (".def", "er("),
            ("lua_", "write("),
            ("Write", "ProcessMemory"),
            ("NtWrite", "VirtualMemory"),
            ("safecopy::", "copy("),
            ("fill_", "scratch("),
        ]
        .iter()
        .map(|(a, b)| format!("{a}{b}"))
        .collect();
        // The one write of title memory, `LEONIDA_RT_HOST=only`'s compacted sizes: its function
        // returns first unless in that mode, and is taken out of the scan.
        let rt = include_str!("rt.rs");
        let head = format!("fn {}(dest: u64, size: u64) {{", "answer_compacted");
        let at = rt.find(&head).expect("the compacted-size answer");
        let end = at + rt[at..].find("\n}\n").expect("its end");
        let body = &rt[at..end];
        assert!(body[head.len()..].trim_start().starts_with("if !only() {\n        return;\n    }"), "the answer is only mode's");
        assert_eq!(body.matches(&format!("{}{}", "lua_", "write(")).count(), 1);
        let rest = format!("{}{}", &rt[..at], &rt[end..]);
        for (name, source) in [("rt.rs", rest.as_str()), ("bvh.rs", include_str!("bvh.rs"))] {
            for f in &forbidden {
                assert!(!source.contains(f.as_str()), "{name} calls {f}");
            }
        }
    }

    #[test]
    fn inside_holds_writes_to_our_buffers() {
        assert!(inside(0x1000, 0x100, 0x1000, 0x100, "t"));
        assert!(inside(0x1080, 0x80, 0x1000, 0x100, "t"));
        let before = INVARIANT.load(Ordering::Relaxed);
        assert!(!inside(0x1080, 0x81, 0x1000, 0x100, "t"));
        assert!(!inside(0xF00, 0x10, 0x1000, 0x100, "t"));
        assert!(!inside(u64::MAX - 4, 0x10, 0x1000, 0x100, "t"));
        assert!(INVARIANT.load(Ordering::Relaxed) >= before + 3);
    }

    #[test]
    fn inputs_parse_and_the_old_modes_are_gone() {
        assert_eq!(parse_inputs("copies"), Some(Inputs::Copies));
        assert_eq!(parse_inputs("peek"), Some(Inputs::Copies));
        assert_eq!(parse_inputs("title"), Some(Inputs::Title));
        assert_eq!(parse_inputs(""), Some(Inputs::Both));
        assert_eq!(parse_inputs("both"), Some(Inputs::Both));
        assert_eq!(parse_inputs("find"), None);
        assert_eq!(parse_inputs("refresh"), None);
    }

    /// Our passes compile (with their root signatures), as `ready` compiles them in a run.
    #[test]
    fn our_passes_compile() {
        for (name, source) in
            [("DECODE", DECODE), ("INDICES", INDICES), ("POSITIONS", POSITIONS), ("INSTANCES", INSTANCES), ("CORNERS", CORNERS), ("COMPARE", COMPARE)]
        {
            let code = crate::host::compile(source, windows::core::s!("main"), windows::core::s!("cs_5_1"));
            assert!(code.as_ref().is_ok_and(|c| !c.is_empty()), "{name}: {:?}", code.err());
        }
    }

    /// The read-only copy lookup says why it found none, and makes nothing.
    #[test]
    fn held_copies_are_looked_up_without_making_any() {
        use crate::shadow::{Unheld, peek_held, register, unregister};
        let start = 0x7_7770_0000_0000u64;
        assert_eq!(peek_held(start + 0x10, 0x10).err(), Some(Unheld::Nothing));
        register(0xD00D, start, 0x1000);
        assert_eq!(peek_held(start + 0x10, 0x10).err(), Some(Unheld::BufferNoCopy));
        assert_eq!(peek_held(start + 0x10, 0x10).err(), Some(Unheld::BufferNoCopy), "still no copy");
        unregister(0xD00D, start);
        assert_eq!(peek_held(start + 0x10, 0x10).err(), Some(Unheld::Nothing));
    }

    #[test]
    fn steps_parse_in_order() {
        assert_eq!(parse_stage("hooks"), Some(Stage::Hooks));
        assert_eq!(parse_stage(" Mark "), Some(Stage::Mark));
        assert_eq!(parse_stage("decode"), Some(Stage::Decode));
        assert_eq!(parse_stage("blas"), Some(Stage::Blas));
        assert_eq!(parse_stage("tlas"), Some(Stage::Tlas));
        assert_eq!(parse_stage("all"), Some(Stage::All));
        assert_eq!(parse_stage("nonsense"), None);
        assert!(Stage::Hooks < Stage::Mark && Stage::Mark < Stage::Decode && Stage::Decode < Stage::Blas);
        assert!(Stage::Blas < Stage::Tlas && Stage::Tlas < Stage::All);
    }

    #[test]
    fn size_guards() {
        // R32G32B32_FLOAT (6), 12-byte vertices, 16-bit indices (57).
        assert!(sizes_ok(6, 57, 100, 300, 12));
        assert!(!sizes_ok(6, 57, 100, 301, 12), "whole triangles");
        assert!(!sizes_ok(6, 57, 100, 300, 8), "a stride that holds a vertex");
        assert!(sizes_ok(6, 57, 1, 3, 0), "one vertex may have any stride");
        assert!(!sizes_ok(6, 57, 0, 3, 12), "indices without vertices");
        assert!(!sizes_ok(6, 57, MOST_VERTICES + 1, 3, 12));
        assert!(!sizes_ok(6, 57, 100, (MOST_THREADS + 1) * 3, 12), "past one pass's threads");
        assert!(!sizes_ok(6, 57, 100, 300, MOST_STRIDE + 4));
        assert!(sizes_ok(6, 0, 99, 0, 12));
        assert!(!sizes_ok(6, 0, 100, 0, 12));
        assert!(sizes_ok(6, 53, 100, 301, 12), "packed: whole triangles taken");
        assert!(!sizes_ok(16, 53, MOST_THREADS + 1, 3, 8));
    }

    #[test]
    fn reports_come_early_then_every_ten_seconds() {
        assert_eq!(report_gap(0, 0), 1_000);
        assert_eq!(report_gap(5_000, 1), 2_000);
        assert_eq!(report_gap(40_000, 9), 10_000);
    }

    #[test]
    fn a_mark_is_no_title_sync_unless_shadow_is_on() {
        // (The switch is read once; in tests it is unset.)
        assert!(!is_mark(MARK_FLAGS, MARK_CONTROL) || shadow());
        assert!(!is_mark(0, MARK_CONTROL));
    }

    /// The feedback's layout as [`INSTANCES`] writes it: the head, 32 slots of 32 bytes, then the rows.
    #[test]
    fn feedback_layout_matches_the_pass() {
        assert_eq!(feedback_len(0), 32 + 32 * 32);
        assert_eq!(feedback_len(5), 32 + 32 * 32 + 20);
        assert!(INSTANCES.contains("uint slots = fb + 32u;"));
        assert!(INSTANCES.contains("uint rows = slots + 32u * 32u;"));
        assert!(INSTANCES.contains("min(why, 3u)"));
        // The table's rows past its 16-byte header, as `fill_table` writes them.
        assert!(INSTANCES.contains("uint n = min(table.Load(0u), entries);"));
        assert!(INSTANCES.contains("table.Load4(16u + 16u * lo)"));
        assert!(pressure_bytes() > relieved_bytes() && pressure_bytes() <= cap());
        assert_eq!(cap_for_card(24 << 30), 1536 << 20);
        assert_eq!(cap_for_card(8 << 30), 768 << 20);
        assert_eq!(cap_for_card(64 << 30), 2048 << 20);
        assert_eq!(cap_for_card(0), 768 << 20);
    }

    /// Left addresses come back newest first, within the frames and the count asked; one back in the
    /// map is forgotten.
    #[test]
    fn left_rows_newest_first() {
        {
            let mut l = LEFT.lock().unwrap();
            let l = l.get_or_insert_with(Default::default);
            for (k, f) in [(0xA000_0000u64, 10u64), (0xA000_1000, 50), (0xA000_2000, 40), (0xA000_3000, 5)] {
                l.insert(k, f);
            }
        }
        let got = left_since(10, 2);
        assert_eq!(got, vec![0xA000_1000, 0xA000_2000]);
        assert_eq!(left_at(0xA000_2000), Some(40));
        back_in_map(0xA000_2000);
        assert_eq!(left_at(0xA000_2000), None);
        assert!(has_left(0xA000_3000));
        LEFT.lock().unwrap().as_mut().unwrap().retain(|k, _| *k >> 28 != 0xA);
    }

    /// A copy's bytes and its table word as `POOL-CONTRACT.md` lays them out: the count, a first
    /// triangle a geometry, the total, then 36 bytes a triangle; the word is the offset in dwords
    /// plus 1 (0: none).
    #[test]
    fn pool_copy_layout_follows_the_contract() {
        assert_eq!(copy_bytes(1, 1), (4 * 3 + 36_u64).next_multiple_of(16));
        assert_eq!(copy_bytes(2, 10), 384);
        let c = PoolCopy { at: 0x40, len: 0x10 };
        assert_eq!(c.word(), 0x40 / 4 + 1);
        assert!(CORNERS.contains("uint o = at + 4u * (G + 2u) + 36u * (first + t);"));
        assert!(CORNERS.contains("pool.Store(at + 4u + 4u * G, total);"));
        assert!(INSTANCES.contains("copy = table.Load(16u + 16u * entries + 4u * lo);"));
        assert!(!pool_on(), "off unless LEONIDA_RT_6D7F=1 with shadow mode");
    }

    /// A structure made in another's title range ends it; one at the same address, or past the
    /// range, or with no size known on either side, does not.
    #[test]
    fn reused_title_ranges_end_what_stood_there() {
        let entries = [(0x1000u64, 0x800u64), (0x2000, 0), (0x3000, 0x100), (0x5000, 0x100), (0x9000, 0x1000)];
        // 0x1400 inside 0x1000's range; 0x2000 inside the new 0x1F00's 0x200; 0x3000 at a new one's
        // address; 0x5000 past nothing; 0x9800 inside 0x9000's.
        let made = [(0x1400u64, 0u64), (0x1F00, 0x200), (0x3000, 0x40), (0x9800, 0)];
        let mut dead = overlapped(entries.into_iter(), &made);
        dead.sort_unstable();
        assert_eq!(dead, vec![0x1000, 0x2000, 0x9000]);
        assert!(overlapped([(0x1000u64, 0u64)].into_iter(), &[(0x1400, 0)]).is_empty(), "no size known");
    }
}

/// BTA diagnostics (17 Dec 2026), `LEONIDA_RT_CPU_TIMES=1` (off otherwise): the CPU time of the host
/// structures' work on the recording threads, by part, per frame, said every 300 frames.
mod cpu {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::OnceLock;
    use std::time::Instant;
    pub(super) const SWEEP: usize = 0;
    pub(super) const REPORT: usize = 1;
    pub(super) const PLAN: usize = 2;
    pub(super) const REFIT: usize = 3;
    pub(super) const DECODE: usize = 4;
    pub(super) const SIZES: usize = 5;
    pub(super) const MAP: usize = 6;
    pub(super) const TOPS: usize = 7;
    pub(super) const CORNERS: usize = 8;
    pub(super) const REST: usize = 9;
    pub(super) const TLAS: usize = 10;
    pub(super) const T_PEEK: usize = 11;
    pub(super) const T_MAPLEN: usize = 12;
    pub(super) const T_SCRATCH: usize = 13;
    pub(super) const T_OUT: usize = 14;
    pub(super) const T_BACK: usize = 15;
    pub(super) const S_BACKS: usize = 16;
    pub(super) const S_COMPARED: usize = 17;
    pub(super) const S_MAP: usize = 18;
    pub(super) const R_MAP: usize = 19;
    pub(super) const R_MISSED: usize = 20;
    pub(super) const R_ROWS: usize = 21;
    pub(super) const FILL: usize = 22;
    pub(super) const F_WALK: usize = 23;
    pub(super) const F_SORT: usize = 24;
    pub(super) const F_WRITE: usize = 25;
    pub(super) const F_KEEP: usize = 26;
    pub(super) const F_REUSE: usize = 27;
    const NAMES: [&str; 28] = [
        "sweep", "report", "plan (inputs)", "refit", "decode passes", "sizes+memory", "map", "top levels", "corners",
        "builds", "tlas lookups", "(top: peek", "map size", "table room", "out buffer", "read back)",
        "(sweep: read-backs", "compared read-backs", "map walk + evictions dropped)",
        "(read-backs: map+copy", "misses", "rows)",
        "table fills at submission", "(fill: map walk", "sorts + left rows", "writes", "held lists",
        "base reused)",
    ];
    static NS: [AtomicU64; 28] = [const { AtomicU64::new(0) }; 28];
    static CALLS: [AtomicU64; 28] = [const { AtomicU64::new(0) }; 28];
    /// The longest single lap of each part since the last line (18 Dec: the sweep runs once a
    /// second, so its per-frame average hides one long stall).
    static MAX: [AtomicU64; 28] = [const { AtomicU64::new(0) }; 28];
    static FROM: AtomicU64 = AtomicU64::new(u64::MAX);
    fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var("LEONIDA_RT_CPU_TIMES").is_ok_and(|v| v.trim() == "1"))
    }
    pub(super) fn start() -> Option<Instant> {
        on().then(Instant::now)
    }
    pub(super) fn lap(part: usize, t: &mut Option<Instant>) {
        if let Some(at) = t {
            let now = Instant::now();
            let ns = (now - *at).as_nanos() as u64;
            NS[part].fetch_add(ns, Ordering::Relaxed);
            MAX[part].fetch_max(ns, Ordering::Relaxed);
            CALLS[part].fetch_add(1, Ordering::Relaxed);
            *at = now;
        }
    }
    pub(super) fn frame_line() {
        if !on() {
            return;
        }
        let frame = crate::frame::current();
        let from = FROM.load(Ordering::Relaxed);
        if from == u64::MAX {
            FROM.store(frame, Ordering::Relaxed);
            return;
        }
        if frame < from + 300 || FROM.compare_exchange(from, frame, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return;
        }
        let f = (frame - from) as f64;
        let mut total = 0.0;
        let parts: Vec<String> = (0..NAMES.len())
            .map(|k| {
                let ms = NS[k].swap(0, Ordering::Relaxed) as f64 / 1e6 / f;
                let n = CALLS[k].swap(0, Ordering::Relaxed) as f64 / f;
                let most = MAX[k].swap(0, Ordering::Relaxed) as f64 / 1e6;
                if k < S_BACKS || k == FILL {
                    total += ms;
                }
                format!("{} {ms:.2} ms ({n:.1}/f, longest {most:.1})", NAMES[k])
            })
            .collect();
        tracing::info!(target: "leonida_gpu::rt", "host ray tracing CPU per frame over {f:.0} frames (LEONIDA_RT_CPU_TIMES): {total:.2} ms: {}", parts.join(", "));
    }
}

/// BTA (17 Dec 2026): the call's card buffers (decoded inputs, build scratch, top levels' instances):
/// one of the pool's no list holds any longer (only the pool's reference left: its lists were reset
/// after their submissions ran, and a buffer decays to the common state at the end of a submission),
/// else a new one, kept in the pool up to [`TRANSIENT_MOST`] bytes. Sizes on whole powers of two from
/// 64 KiB. Each was a new committed buffer made resident on the recording thread: 2-3 ms of a frame's
/// CPU in each of three places (`LEONIDA_RT_CPU_TIMES`, interview cutscene). Not zeroed when reused:
/// every user writes what it reads. `LEONIDA_RT_BUFFER_POOL=0`: a new one each time, as before.
fn transient(size: u64) -> Option<ID3D12Resource> {
    static ON: OnceLock<bool> = OnceLock::new();
    let host = crate::host::host()?;
    let on = *ON.get_or_init(|| std::env::var("LEONIDA_RT_BUFFER_POOL").map_or(true, |v| v.trim() != "0"));
    #[cfg(feature = "diagnostics")]
    let on = crate::ab::pick("LEONIDA_RT_BUFFER_POOL").unwrap_or(on);
    if !on {
        return host.uav_buffer(size);
    }
    let size = size.max(64 << 10).next_power_of_two();
    let mut pool = TRANSIENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, b)) = pool.iter().find(|(s, b)| *s == size && crate::host::sole(b)) {
        count(C::PoolReused);
        return Some(b.clone());
    }
    let b = host.uav_buffer(size)?;
    let held: u64 = pool.iter().map(|(s, _)| *s).sum();
    if held + size <= TRANSIENT_MOST {
        pool.push((size, b.clone()));
    }
    count(C::PoolMade);
    Some(b)
}

static TRANSIENT: Mutex<Vec<(u64, ID3D12Resource)>> = Mutex::new(Vec::new());
const TRANSIENT_MOST: u64 = 256 << 20;

/// BTA (17 Dec 2026): as [`transient`], for the top levels' feedback read backs (read-back memory,
/// always in the copy destination state). These never went back to the host's read-back table (that
/// takes only a list's own), so each top level made one: 2.8-3.4 ms of CPU a frame. One is reused
/// once only the pool holds it (its list reset, its read back done and dropped). `LEONIDA_RT_BACK_POOL=0`: off.
fn transient_back(size: u64) -> Option<ID3D12Resource> {
    static ON: OnceLock<bool> = OnceLock::new();
    let host = crate::host::host()?;
    let on = *ON.get_or_init(|| std::env::var("LEONIDA_RT_BACK_POOL").map_or(true, |v| v.trim() != "0"));
    #[cfg(feature = "diagnostics")]
    let on = crate::ab::pick("LEONIDA_RT_BACK_POOL").unwrap_or(on);
    if !on {
        return host.read_back_buffer(size);
    }
    let size = size.max(64 << 10).next_power_of_two();
    let mut pool = TRANSIENT_BACKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, b)) = pool.iter().find(|(s, b)| *s == size && crate::host::sole(b)) {
        count(C::PoolReused);
        return Some(b.clone());
    }
    let b = host.read_back_buffer(size)?;
    let held: u64 = pool.iter().map(|(s, _)| *s).sum();
    if held + size <= TRANSIENT_BACKS_MOST {
        pool.push((size, b.clone()));
    }
    count(C::PoolMade);
    Some(b)
}

static TRANSIENT_BACKS: Mutex<Vec<(u64, ID3D12Resource)>> = Mutex::new(Vec::new());
const TRANSIENT_BACKS_MOST: u64 = 32 << 20;
