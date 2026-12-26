//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

// With `mimalloc` the process allocates through mimalloc. On Windows with
// diagnostics, copystat's counting allocator wraps the same backend instead.
#[cfg(all(feature = "mimalloc", not(all(windows, feature = "diagnostics"))))]
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(windows)]
mod ambient;
mod bars;
#[cfg(all(windows, feature = "diagnostics"))]
mod capture;
#[cfg(all(windows, feature = "diagnostics"))]
mod census;
#[cfg(windows)]
mod compose;
pub mod console;
#[cfg(all(windows, feature = "diagnostics"))]
mod copystat;
mod memlabel;
/// BTA (12 Dec 2026): streamed chunks final from placement to release (`LEONIDA_STREAMED_FINAL`).
#[cfg(windows)]
mod finals;
#[cfg(windows)]
pub use finals::streamed_event;
pub use memlabel::{title_buffer_event, title_memory_labelled};
#[cfg(all(windows, feature = "diagnostics"))]
mod faultbook;
#[cfg(windows)]
mod cores;
pub mod descriptor;
pub mod device;
#[cfg(windows)]
mod draw;
#[cfg(any(windows, test))]
mod drops;
#[cfg(windows)]
mod rootcache;
pub mod dxgi;
pub mod fence;
pub mod frame;
#[cfg(all(windows, feature = "diagnostics"))]
mod book;
#[cfg(windows)]
mod host;

/// Leonida: the game window holds the mouse for mouse look (leonida-hle `gameinput`): its window procedures hide the
/// cursor over the client area while this is set.
pub static MOUSE_CAPTURED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub mod aspect;
#[cfg(windows)]
pub mod streamline;
#[cfg(windows)]
mod fg;
/// Leonida: AMD FSR 3 frame generation where DLSS Frame Generation does not run (`LEONIDA_FSR_FRAMEGEN`).
#[cfg(windows)]
mod fsr;
#[cfg_attr(not(windows), allow(dead_code))]
mod smooth;
#[cfg(windows)]
mod indirect;
#[cfg(windows)]
mod hot;
#[cfg(windows)]
mod hang;
#[cfg(windows)]
mod inplace;
#[cfg(windows)]
mod port_journal;
#[cfg(windows)]
mod port;
mod remapup;
#[cfg(windows)]
mod port_cbv;
#[cfg(windows)]
pub mod port_descriptors;
#[cfg(windows)]
mod land;
pub mod list;
pub mod object;
pub mod pipeline;
#[cfg(windows)]
mod picked;
#[cfg(windows)]
mod pool;
#[cfg(all(windows, feature = "diagnostics"))]
mod popwatch;
#[cfg(windows)]
mod primitive;
pub mod query;
pub mod queue;
#[cfg(all(windows, feature = "diagnostics"))]
pub mod replay;
#[cfg(windows)]
mod residency;
pub mod resource;
pub mod root;
#[cfg(windows)]
mod stretch;
mod xworld;
#[cfg(all(windows, feature = "diagnostics"))]
mod rainprobe;
#[cfg(all(windows, feature = "dlss"))]
mod dlss;
#[cfg(windows)]
mod safecopy;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
pub mod shader_cache;
// BTA (17 Dec 2026): compiled shaders of our own in place of the translator's code for programs named by
// hash (`LEONIDA_REPLACE`; ported from VODKA 0.7.0's shaders/replace, GPL-3.0-or-later).
#[cfg(windows)]
mod shader_replace;
#[cfg(windows)]
mod memory;
// BTA (14 Dec 2026): host ray-tracing structures beside the title's own (`LEONIDA_RT_HOST=shadow`),
// and the hooks of the title's calls into its structure builder (ported from VODKA 0.7.0, GPL-3.0).
#[cfg(windows)]
pub mod bvh;
#[cfg(windows)]
mod rt;
#[cfg(windows)]
mod shadow;
#[cfg(windows)]
mod tiles;
pub mod signature;
mod switch;
#[cfg(windows)]
mod tablewrite;
#[cfg(all(windows, feature = "diagnostics"))]
mod ab;
// Leonida: the loop report (LEONIDA_LOOP_REPORT=1, diagnostics; VODKA 0.7.0, GPL-3.0).
#[cfg(windows)]
mod loopreport;
#[cfg(windows)]
mod tdr;
#[cfg(windows)]
#[cfg(feature = "diagnostics")]
mod taa;
mod texture;
pub mod timeline;
#[cfg(windows)]
pub mod titlewrite;
#[cfg(windows)]
mod upload;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
mod texback;

#[cfg(windows)]
pub use host::on_failure;
#[cfg(windows)]
pub use cores::{any_cores, keep_on_slow_cores};

/// Whether `switch` is on now, if it is one of those `LEONIDA_AB` turns on and
/// off while the title runs (`ab`).
#[cfg(all(windows, feature = "diagnostics"))]
pub fn switched(switch: &str) -> Option<bool> {
    ab::pick(switch)
}

/// What the frame is at (`copystat::phase`), for the sampling profiler.
#[cfg(all(windows, feature = "diagnostics"))]
pub fn frame_phase() -> u32 {
    copystat::phase()
}
#[cfg(windows)]
pub use inplace::{title_memory_freeing, title_memory_section, title_memory_section_gone, title_memory_view};
#[cfg(windows)]
pub use shadow::{title_memory_gpu_read_only, title_memory_write_combined};
// LOCAL (6 Dec 2026): heap feed stage C, the title's heap statements in (`LEONIDA_HEAP_FEED=on`).
pub use shadow::fed_written as heap_fed_written;
pub use shadow::set_layer_wrote as set_heap_layer_wrote;
pub use shadow::heap_feed_hooked;
#[cfg(windows)]
pub use watch::{
    kernel_writing, remap_boost, title_memory_allocated, title_memory_freed, title_memory_reading, title_memory_remapped,
    title_memory_remapping, title_memory_remapping_of, title_memory_splitting, title_memory_unmapping, title_memory_written,
    writing as kernel_will_write,
};
