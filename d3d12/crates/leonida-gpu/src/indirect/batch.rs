//! Clamps of many executions in one pass: the arguments of every indirect
//! execution between two points where they may change are bounded together,
//! at the first of them.
//!
//! The executions that come after it are not known yet when the pass is
//! recorded, so it reads what to clamp from a table of jobs in upload
//! memory, which the CPU goes on filling while the list is recorded: the
//! pass is as wide as the table and its threads past the count do nothing.
//! An execution that asks for a record already in the table (the title's
//! tile classes) reads the same clamped one.
//!
//! What the records charge the list's budget is as for records clamped
//! alone, times the executions that read them.

use windows::Win32::Graphics::Direct3D12::*;

use super::{Clamp, uav_barrier};
use crate::host::transition;

/// The jobs of one pass (its room; [`jobs_cap`] says how many are used).
pub(crate) const JOBS: u32 = 1024;
/// The bytes of its table in upload memory: the count, then the jobs.
pub(crate) const TABLE: u64 = 16 + 16 * JOBS as u64;
/// The bytes of a clamped record's place in the scratch buffer.
pub(crate) const SLOT: u32 = 32;
/// The source buffers a pass can read (its room; [`sources_cap`] says how many are used).
pub(crate) const SOURCES: usize = 16;

/// BTA (2026-12-08): batches ended for a full table or a fifth argument buffer (all of them: another buffer), 44 of 146 a frame on the
/// balcony (LEONIDA_BATCH_WHY), and each batch's clamp costs ~30 us of frame (the argument barrier after it,
/// notrans4-1208). `LEONIDA_BATCH_WIDE` (in-run switch, diagnostics): 16 sources and 1,024 jobs; otherwise 4
/// and 256, as before.
fn wide() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_BATCH_WIDE") {
        return on;
    }
    // Read once: asking Windows for a variable takes a lock of the whole process, and this runs for every batch.
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("LEONIDA_BATCH_WIDE"))
}

/// The source buffers a new pass takes.
pub(crate) fn sources_cap() -> usize {
    if wide() { SOURCES } else { 4 }
}

/// The jobs a new pass takes.
pub(crate) fn jobs_cap() -> u32 {
    if wide() { JOBS } else { 256 }
}
/// The most executions charged by one job: the most a record costs (2^26)
/// as often still fits 32 bits.
pub(crate) const TIMES: u32 = 31;

pub(crate) const SOURCE: &str = r#"
#define RS "SRV(t0), SRV(t1), SRV(t2), SRV(t3), SRV(t4), SRV(t5), SRV(t6), SRV(t7), SRV(t8), SRV(t9), SRV(t10), SRV(t11), SRV(t12), SRV(t13), SRV(t14), SRV(t15), SRV(t16), UAV(u0), UAV(u1)"
ByteAddressBuffer src0 : register(t0);
ByteAddressBuffer src1 : register(t1);
ByteAddressBuffer src2 : register(t2);
ByteAddressBuffer src3 : register(t3);
ByteAddressBuffer src4 : register(t4);
ByteAddressBuffer src5 : register(t5);
ByteAddressBuffer src6 : register(t6);
ByteAddressBuffer src7 : register(t7);
ByteAddressBuffer src8 : register(t8);
ByteAddressBuffer src9 : register(t9);
ByteAddressBuffer src10 : register(t10);
ByteAddressBuffer src11 : register(t11);
ByteAddressBuffer src12 : register(t12);
ByteAddressBuffer src13 : register(t13);
ByteAddressBuffer src14 : register(t14);
ByteAddressBuffer src15 : register(t15);
// The count, the timing experiments' bits (`experiments`: 1 mesh records run empty, 2 draw records,
// 4 dispatch records), 8 bytes of nothing, then per job: source (bits 0-3), kind
// (4-7), words (8-11) and the executions that read it (16-31); the
// record's offset in the source; its place in the scratch buffer; for a
// dispatch, the console groups a host group runs of a packed program (0: one).
ByteAddressBuffer jobs : register(t16);
RWByteAddressBuffer dst_args : register(u0);
RWByteAddressBuffer budget : register(u1);
static const uint BUDGET = 1u << 27;
static const uint GROUPS = 1u << 20;
groupshared uint costs[64];
groupshared uint fits[64];
groupshared uint largest_asked;
groupshared uint all_asked;
uint load(uint source, uint at) {
    switch (source) {
    case 0: return src0.Load(at);
    case 1: return src1.Load(at);
    case 2: return src2.Load(at);
    case 3: return src3.Load(at);
    case 4: return src4.Load(at);
    case 5: return src5.Load(at);
    case 6: return src6.Load(at);
    case 7: return src7.Load(at);
    case 8: return src8.Load(at);
    case 9: return src9.Load(at);
    case 10: return src10.Load(at);
    case 11: return src11.Load(at);
    case 12: return src12.Load(at);
    case 13: return src13.Load(at);
    case 14: return src14.Load(at);
    default: return src15.Load(at);
    }
}
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    uint count = jobs.Load(0);
    bool active = id.x < count;
    uint4 job = uint4(0, 0, 0, 0);
    uint record[5] = {0, 0, 0, 0, 0};
    uint cost = 0;
    uint asked = 0;
    uint kind = 0;
    uint words = 0;
    // As `super::SOURCE` notes them: a dispatch record that asks for more groups in x than run.
    uint wide = 0;
    uint wide_cut = 0;
    if (gi == 0) {
        largest_asked = 0;
        all_asked = 0;
    }
    // As the clamp of one execution (`super::SOURCE`) bounds them.
    if (active) {
        job = jobs.Load4(16 + id.x * 16);
        kind = (job.x >> 4) & 15;
        words = min((job.x >> 8) & 15, 5);
        for (uint w = 0; w < words; w++) {
            record[w] = load(job.x & 15, job.y + w * 4);
        }
        if (kind <= 1) {
            if (record[0] >= 1u << 23) {
                record[0] = 0;
                record[1] = 0;
            }
            record[1] = min(record[1], (1u << 26) / max(record[0], 1u));
            cost = record[0] * record[1];
        } else if (kind == 2) {
            uint3 g = uint3(record[0], record[1], record[2]);
            g = min(g, uint3(g.x <= WIDEST ? WIDEST : 65535u, 65535u, 65535u));
            if ((g.y != 0 && g.x > GROUPS / g.y) || (g.z != 0 && g.x * g.y > GROUPS / g.z)) {
                g = uint3(0, 0, 0);
            }
            cost = g.x * g.y * g.z * 64u;
            if (record[0] > g.x && record[0] <= (1u << 24)) {
                wide = record[0];
                wide_cut = record[0] - g.x;
            }
            record[0] = g.x;
            record[1] = g.y;
            record[2] = g.z;
        } else {
            // Mesh dispatches: X alone, Y and Z run as 1 (indirect.rs: the
            // terrain writes (X, 0, 0), which D3D12 drops).
            if (record[0] > 65535u) {
                record[0] = 0;
                record[1] = 0;
                record[2] = 0;
            } else {
                record[1] = 1u;
                record[2] = 1u;
            }
            asked = record[0];
            cost = record[0] * 128u;
        }
        uint empty = jobs.Load(4);
        if (((empty & 1u) != 0 && kind > 2) || ((empty & 2u) != 0 && kind <= 1) || ((empty & 4u) != 0 && kind == 2)) {
            record[0] = 0;
            record[1] = 0;
            record[2] = 0;
            cost = 0;
            asked = 0;
        }
        cost *= job.x >> 16;
    }
    costs[gi] = cost;
    GroupMemoryBarrierWithGroupSync();
    if (active && kind > 2) {
        uint was;
        InterlockedMax(largest_asked, asked, was);
        InterlockedAdd(all_asked, min(asked, 1u << 24), was);
    }
    uint first = id.x - gi;
    uint n = count > first ? min(64u, count - first) : 0u;
    if (gi == 0 && n > 0) {
        uint before;
        budget.InterlockedOr(0, 0, before);
        [allow_uav_condition]
        while (before < BUDGET) {
            uint next = before;
            for (uint j = 0; j < n; j++) {
                uint c = costs[j];
                if (c > 0 && next < BUDGET) {
                    next = (BUDGET - next < c) ? (REST ? BUDGET : next) : (next + c);
                }
            }
            if (next == before) break;
            uint prev;
            budget.InterlockedCompareExchange(0, before, next, prev);
            if (prev == before) break;
            before = prev;
        }
        uint at = before;
        uint refused = 0;
        uint biggest = 0;
        for (uint k = 0; k < n; k++) {
            uint c = costs[k];
            uint fit = 1;
            if (c > 0) {
                fit = (at < BUDGET && BUDGET - at >= c) ? 1u : 0u;
                at = (at >= BUDGET || BUDGET - at < c) ? (REST ? BUDGET : at) : (at + c);
                refused += 1 - fit;
                biggest = max(biggest, c);
            }
            fits[k] = fit;
        }
        // Diagnostics: the records that run empty for want of budget, and
        // the largest cost there was (small ones are not told).
        uint told;
        if (refused > 0) {
            budget.InterlockedAdd(12, refused, told);
        }
        if (biggest >= (1u << 22)) {
            budget.InterlockedMax(16, biggest, told);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0 && n > 0 && all_asked > 0) {
        uint was;
        budget.InterlockedMax(4, largest_asked, was);
        budget.InterlockedAdd(8, all_asked, was);
    }
    if (!active) {
        return;
    }
    if (wide > 0) {
        uint was;
        budget.InterlockedMax(20, wide, was);
        budget.InterlockedAdd(24, wide_cut, was);
    }
    if (fits[gi] == 0) {
        record[0] = 0;
        record[1] = 0;
        if (kind > 1) {
            record[2] = 0;
        }
    }
    if (kind == 2 && job.w > 1) {
        // A packed program's dispatch (as the clamp of one execution writes it): the console's
        // grid in three dwords, then the host's (at most 2^20 groups in all).
        uint total = record[0] * record[1] * record[2];
        uint n = (total + job.w - 1) / job.w;
        uint hx = min(n, 65535u);
        uint hy = hx == 0 ? 1u : (n + hx - 1) / hx;
        dst_args.Store3(job.z, uint3(record[0], record[1], total));
        dst_args.Store3(job.z + 12, uint3(hx, hy, 1));
        return;
    }
    for (uint s = 0; s < words; s++) {
        dst_args.Store(job.z + s * 4, record[s]);
    }
}
"#;

/// Timing experiments, each a switch of `LEONIDA_AB` and off otherwise: the bits the pass reads
/// from its table. With one on, the title's indirect executions of that kind are still recorded and
/// run, but with nothing to do, so a phase's frame time against the next one's says what their work
/// costs the card apart from what executing them at all costs:
/// `LEONIDA_EXP_EMPTY_MESH` (bit 0: mesh dispatches of no group; the world's geometry is gone),
/// `LEONIDA_EXP_EMPTY_DRAWS` (bit 1: draws of no vertex), `LEONIDA_EXP_EMPTY_DISPATCHES` (bit 2:
/// indirect dispatches of no group; what the title's compute passes make is stale or missing).
/// For timing only: the picture is wrong while one is on.
pub(crate) fn experiments() -> u32 {
    #[cfg(feature = "diagnostics")]
    {
        let on = |name: &str| crate::ab::pick(name).unwrap_or(false);
        // (14 Dec: `LEONIDA_EXP_EMPTY_ALL` is all three at once, as one switch of an A/B.)
        if on("LEONIDA_EXP_EMPTY_ALL") {
            return 7;
        }
        u32::from(on("LEONIDA_EXP_EMPTY_MESH"))
            | u32::from(on("LEONIDA_EXP_EMPTY_DRAWS")) << 1
            | u32::from(on("LEONIDA_EXP_EMPTY_DISPATCHES")) << 2
    }
    #[cfg(not(feature = "diagnostics"))]
    0
}

/// The words of a record of `kind` (PC argument numbering).
pub(crate) fn words(kind: u32) -> Option<u32> {
    super::min_stride(kind).map(|bytes| bytes / 4)
}

/// A job's first word.
pub(crate) fn job(source: u32, kind: u32, times: u32) -> u32 {
    source | (kind << 4) | (words(kind).unwrap_or(0) << 8) | (times << 16)
}

/// The jobs of a pass as the CPU fills them ([`SOURCE`]), and where it
/// keeps which record is where.
#[derive(Default)]
pub(crate) struct Table {
    /// The table in upload memory ([`TABLE`] bytes).
    at: usize,
    /// The place of the first clamped record in the scratch buffer.
    base: u32,
    /// The host copies it can read, by number ([`crate::shadow::Shadow::id`];
    /// 0: none).
    sources: [u64; SOURCES],
    /// How many executions each job is charged for so far.
    times: Vec<u32>,
    /// The job of a record (source, offset, kind, the console groups to a host group of a packed
    /// program, 0: none).
    known: std::collections::HashMap<(u32, u32, u32, u32), u32>,
    /// The jobs it takes ([`jobs_cap`] when it was made).
    cap: u32,
}

impl Table {
    /// A table at `at`, with no job yet.
    ///
    /// # Safety
    /// `at` is [`TABLE`] bytes of mapped upload memory, 4-byte aligned, that
    /// live until the list that reads them is recorded and is not run
    /// before.
    pub(crate) unsafe fn new(at: *mut u8, base: u32, sources: [u64; SOURCES]) -> Table {
        // SAFETY: the caller's.
        unsafe {
            at.cast::<u32>().write_volatile(0);
            at.cast::<u32>().add(1).write_volatile(experiments());
        }
        Table { at: at as usize, base, sources, cap: jobs_cap(), ..Table::default() }
    }

    /// Whether the pass reads the host copy `id`.
    pub(crate) fn reads(&self, id: u64) -> bool {
        self.sources.contains(&id)
    }

    /// The place in the scratch buffer of the record of `kind` at `offset`
    /// of the host copy `id`, once the pass has run: a job of it is added if
    /// there is none. `None` if the pass cannot read that copy or has no
    /// room for another job.
    pub(crate) fn place(&mut self, id: u64, offset: u64, kind: u32) -> Option<u64> {
        self.place_packed(id, offset, kind, 0)
    }

    /// [`Table::place`] for a dispatch of a program that runs `pack` console groups to a host
    /// group (over 1): the place of the 24 bytes the pass writes for it (`super::PACKED`), which
    /// another program's dispatch of the same record, or of the same program not packed, does
    /// not share.
    pub(crate) fn place_packed(&mut self, id: u64, offset: u64, kind: u32, pack: u32) -> Option<u64> {
        let pack = if kind == 2 && pack > 1 { pack } else { 0 };
        let source = self.sources.iter().position(|&s| s == id)? as u32;
        let offset = u32::try_from(offset).ok().filter(|o| o.is_multiple_of(4))?;
        offset.checked_add(words(kind)? * 4)?;
        let key = (source, offset, kind, pack);
        let table = self.at as *mut u32;
        let place = |i: u32| u64::from(self.base + i * SLOT);
        if let Some(&i) = self.known.get(&key)
            && self.times[i as usize] < TIMES
        {
            self.times[i as usize] += 1;
            // SAFETY: the job's own word of the table ([`Table::new`]).
            unsafe { table.add(4 + 4 * i as usize).write_volatile(job(source, kind, self.times[i as usize])) };
            return Some(place(i));
        }
        let i = self.times.len() as u32;
        if i >= self.cap {
            return None;
        }
        self.times.push(1);
        self.known.insert(key, i);
        // SAFETY: inside the table: fewer than [`JOBS`] jobs before it.
        unsafe {
            let to = table.add(4 + 4 * i as usize);
            to.write_volatile(job(source, kind, 1));
            to.add(1).write_volatile(offset);
            to.add(2).write_volatile(self.base + i * SLOT);
            to.add(3).write_volatile(pack);
            table.write_volatile(i + 1);
        }
        Some(place(i))
    }
}

/// What the pass waits for before it reads the records ([`record`]).
pub(super) enum Wait<'a> {
    /// Every earlier shader write: what the pass needs, and what a run records.
    All,
    /// Timing experiments (`LEONIDA_AB=<s>,LEONIDA_EXP_BATCH_NO_WAIT` and
    /// `..._WAIT_SOURCES`): nothing, or only the unordered access to the buffers the
    /// records are read from. They say what of a pass's cost is its wait for everything.
    /// For timing only: a pass may then read records a shader has not finished writing.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    None,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    For(&'a [&'a ID3D12Resource]),
}

/// Records the pass over the table at `jobs` (a host address) into `dst`,
/// which is in state `before` and left in `INDIRECT_ARGUMENT`: after every
/// earlier shader write (the title's argument passes), before what reads
/// the clamped records.
pub(super) fn record(
    c: &Clamp,
    l: &ID3D12GraphicsCommandList,
    (dst, before): (&ID3D12Resource, D3D12_RESOURCE_STATES),
    budget: u64,
    sources: [u64; SOURCES],
    jobs: u64,
    wait: Wait,
) {
    let after = transition(
        dst,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
    );
    let mut first = Vec::with_capacity(1 + SOURCES);
    match wait {
        Wait::All => first.push(uav_barrier()),
        Wait::None => {}
        Wait::For(buffers) => first.extend(buffers.iter().map(|b| D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    // SAFETY: a borrowed pointer the barrier never releases.
                    pResource: unsafe { std::mem::transmute_copy(*b) },
                }),
            },
        })),
    }
    // BTA (2026-12-08) experiment `LEONIDA_EXP_ENHANCED_ARG` (in-run switch): the scratch buffer's two state changes
    // as enhanced buffer barriers (compute writes made visible to the indirect-argument read only), not legacy
    // transitions; a legacy UAV -> INDIRECT_ARGUMENT here cost ~30 us of frame each (notrans4-1208).
    #[cfg(feature = "diagnostics")]
    let enhanced = crate::ab::pick("LEONIDA_EXP_ENHANCED_ARG") == Some(true) && enhanced_list(l).is_some();
    #[cfg(not(feature = "diagnostics"))]
    let enhanced = false;
    if !enhanced {
        first.push(transition(dst, before, D3D12_RESOURCE_STATE_UNORDERED_ACCESS));
    }
    // SAFETY: an open list; our root signature and pipeline; live buffers:
    // the sources and the table are read in the common state (promoted).
    unsafe {
        if !first.is_empty() {
            l.ResourceBarrier(&first);
        }
        if enhanced && let Some(l7) = enhanced_list(l) {
            let read_before = before != D3D12_RESOURCE_STATE_COMMON;
            buffer_barrier(
                &l7,
                dst,
                if read_before { D3D12_BARRIER_SYNC_EXECUTE_INDIRECT } else { D3D12_BARRIER_SYNC_NONE },
                if read_before { D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT } else { D3D12_BARRIER_ACCESS_NO_ACCESS },
                D3D12_BARRIER_SYNC_COMPUTE_SHADING,
                D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            );
        }
        l.SetComputeRootSignature(&c.root);
        l.SetPipelineState(&c.pso);
        for (i, source) in sources.into_iter().enumerate() {
            l.SetComputeRootShaderResourceView(i as u32, source);
        }
        l.SetComputeRootShaderResourceView(SOURCES as u32, jobs);
        l.SetComputeRootUnorderedAccessView(SOURCES as u32 + 1, dst.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(SOURCES as u32 + 2, budget);
        l.Dispatch(JOBS.div_ceil(64), 1, 1);
        // Nothing else the pass writes is read before the next full wait
        // (the budget, by the next pass): only the records have to be there.
        if enhanced && let Some(l7) = enhanced_list(l) {
            buffer_barrier(
                &l7,
                dst,
                D3D12_BARRIER_SYNC_COMPUTE_SHADING,
                D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
                D3D12_BARRIER_SYNC_EXECUTE_INDIRECT,
                D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT,
            );
        } else {
            l.ResourceBarrier(&[after]);
        }
    }
}

/// The list as one that takes enhanced barriers, if the device has them.
pub(crate) fn enhanced_list(l: &ID3D12GraphicsCommandList) -> Option<ID3D12GraphicsCommandList7> {
    use windows::core::Interface;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let Some(host) = crate::host::host() else { return false };
        let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        // SAFETY: a feature structure of its size.
        let known = unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS12,
                (&raw mut o).cast(),
                size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>() as u32,
            )
        };
        known.is_ok() && o.EnhancedBarriersSupported.as_bool()
    });
    if on { l.cast().ok() } else { None }
}

/// One enhanced barrier on the whole of buffer `b`.
///
/// # Safety
/// An open list; a live buffer.
/// An execution-only barrier: work of `before` finishes before work of `after` starts; no memory is flushed.
pub(crate) fn global_sync(l: &ID3D12GraphicsCommandList7, before: D3D12_BARRIER_SYNC, after: D3D12_BARRIER_SYNC) {
    let barrier = [D3D12_GLOBAL_BARRIER {
        SyncBefore: before,
        SyncAfter: after,
        AccessBefore: D3D12_BARRIER_ACCESS_NO_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_NO_ACCESS,
    }];
    // SAFETY: an open list; the barrier names no resource.
    unsafe {
        l.Barrier(&[D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: barrier.as_ptr() },
        }]);
    }
}

pub(crate) unsafe fn buffer_barrier(
    l: &ID3D12GraphicsCommandList7,
    b: &ID3D12Resource,
    sync_before: D3D12_BARRIER_SYNC,
    access_before: D3D12_BARRIER_ACCESS,
    sync_after: D3D12_BARRIER_SYNC,
    access_after: D3D12_BARRIER_ACCESS,
) {
    let barrier = [D3D12_BUFFER_BARRIER {
        SyncBefore: sync_before,
        SyncAfter: sync_after,
        AccessBefore: access_before,
        AccessAfter: access_after,
        // SAFETY: a borrowed pointer the barrier never releases.
        pResource: unsafe { std::mem::transmute_copy(b) },
        Offset: 0,
        Size: u64::MAX,
    }];
    // SAFETY: the caller's.
    unsafe {
        l.Barrier(&[D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_BUFFER,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: barrier.as_ptr() },
        }]);
    }
}
