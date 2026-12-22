//! Compiled host pipelines kept on disk, and the title pipelines worth
//! starting early (decision 0007, "Pipeline cache").
//!
//! 1. Eligible host pipelines go into the host's pipeline library, named by
//!    a hash of all that its host description holds (the translated
//!    shaders' code, which changes when a translation does, our root
//!    signature, the graphics state). The library is saved under the cache
//!    folder; the host refuses a library of another adapter or driver, and
//!    an entry whose description differs, so neither is ever used. NVIDIA
//!    pipelines with static samplers are named by the places of their
//!    samplers too ([`super::places`]), or left to the driver's own cache.
//! 2. The title pipelines a run drew or dispatched with are listed by a key
//!    known when the title creates them (their shader containers and
//!    graphics state); the next run hands those to the workers at
//!    creation, during loading.
//!
//! Library calls overlap: the host documents the library as safe to use
//! from several threads ("The pipeline library is thread-safe to use, and
//! will internally synchronize as necessary", `CreatePipelineLibrary`,
//! Thread Safety), with one exception kept here: two loads of the same
//! pipeline are made one after the other ([`same_name`]). Under one lock of
//! ours for every call, the eight workers made pipelines one at a time:
//! 87 to 96 of 110 looks at each worker found it waiting for that lock
//! (run 49), and an earlier run's 2,300 pipelines, all in the library, were
//! still being loaded 46 s into the opening cutscene.
//! `LEONIDA_LIBRARY_LOCK=1`: one call at a time, as before.
//!
//! The library's file is mapped, not read into memory ([`Blob`]): the host
//! keeps pointing into the bytes it was made from for as long as it lives,
//! and read into a buffer they were 1,352 MB of the process's own memory
//! for the whole run (run 60), all of it in physical memory. Mapped, the
//! pages are the file's: only those the host reads are in memory, and the
//! system can drop them without writing them anywhere. A save writes the
//! new library through a mapping of the new file in the same way (a buffer
//! of the library's size was made, filled and written out at each save).
//! `LEONIDA_LIBRARY_MAP=0`: read and written through buffers, as before.
//!
//! The mapped file's handle stays open for as long as the mapping lives
//! ([`holds`]). A save renames the new library over the file this run has
//! mapped, and with the handle closed Windows then gives up the old file's
//! contents: every page of the mapping that is not in memory at that
//! moment, or leaves memory later (the trim below, or Windows taking pages
//! back), reads as zeros from then on. The host's library reads such pages
//! as stored pipelines; the driver, handed a pipeline of zeros, removes the
//! device with DXGI_ERROR_DRIVER_INTERNAL_ERROR (runs 72, 73 and 82, each
//! within 5 ms of the first library call after a save and a trim; and the
//! library run 77 saved from such pages was refused by run 78). Measured
//! with a 64 MB file written past the system's cache, mapped and replaced:
//! 16,352 of 16,384 pages read zeros with the handle closed, none with it
//! open (the test below). `LEONIDA_LIBRARY_HANDLE=0`: closed, as before.
//!
//! BTA (2026-12-21): the host can only write a library whole, and a large one held up play each time (3.4 GB every ten
//! minutes, in line with bursts of frames over 100 ms). Pipelines made in a run are therefore also stored in a second,
//! small library ([`added`]), and while the title runs only that one is written ([`ADDED_FILE`]). The end of the run
//! writes the large one, which holds them too, and removes the small file. After a crash, a kill or a full disk the
//! small file is still there: the next start looks in it for what the large one does not have.
//! `LEONIDA_LIBRARY_ADDED=0`: no second library, as before.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{HSTRING, Interface, PCWSTR};

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keeps the pipeline library and the early list in `dir` from now on.
pub fn use_pipeline_cache(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The folder the library is kept in.
pub(super) fn folder() -> Option<PathBuf> {
    DIR.get().cloned()
}

/// Host pipelines created, loaded from the library, and title pipelines
/// started at creation, since the start.
pub(crate) static MADE: AtomicU64 = AtomicU64::new(0);
pub(crate) static LOADED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Whether this thread loaded a pipeline from the library or stored one in it since last asked.
    static IN_LIBRARY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Leonida: whether this thread loaded or stored a pipeline since the last call, for `leonida warm`'s
/// store ([`super::known::store`]): whether the pipeline it just made is in the library now.
pub(crate) fn take_in_library() -> bool {
    IN_LIBRARY.with(|k| k.replace(false))
}
pub(crate) static EARLY: AtomicU64 = AtomicU64::new(0);
/// For the memory lines: the bytes of the library's file, kept in memory
/// while the library lives, and the bytes the last save wrote (a buffer of
/// that size is made, filled and written every time pipelines were added,
/// at most every 20 s).
pub(crate) static BLOB: AtomicU64 = AtomicU64::new(0);
pub(crate) static SAVED: AtomicU64 = AtomicU64::new(0);

/// Whether the library's file is mapped ([`Blob`]) and saved through a
/// mapping. On by default; `LEONIDA_LIBRARY_MAP=0` uses buffers, as before.
fn mapped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_LIBRARY_MAP").is_none_or(|v| v != "0"))
}

/// Whether the mapped library file's handle is kept open while it is
/// mapped (see the module's notes: without it a save in the same run turns
/// the mapping's pages into zeros as they leave memory). On by default;
/// `LEONIDA_LIBRARY_HANDLE=0` closes it after mapping, as before.
fn holds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_LIBRARY_HANDLE").is_none_or(|v| v != "0"))
}

/// A whole file mapped into memory: read-only (the library's file) or
/// writable (the file a save fills). Unmapped when dropped.
struct Mapped {
    at: windows_sys::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
    /// The file, for a mapping made by [`Mapped::open`] ([`holds`]): open
    /// until after the view is unmapped, so that the file a rename took
    /// the name from keeps its contents for the view.
    _file: Option<std::fs::File>,
}

impl Mapped {
    /// Maps `file` (`len` bytes, not zero) for reading, or for reading and
    /// writing.
    fn map(file: &std::fs::File, len: usize, write: bool) -> Option<Mapped> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, PAGE_READONLY, PAGE_READWRITE,
        };
        if len == 0 {
            return None;
        }
        // SAFETY: a file we hold open; the view keeps the file's pages
        // after the mapping object and the file are closed.
        let at = unsafe {
            let mapping = CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                if write { PAGE_READWRITE } else { PAGE_READONLY },
                0,
                0,
                std::ptr::null(),
            );
            if mapping.is_null() {
                return None;
            }
            let at = MapViewOfFile(mapping, if write { FILE_MAP_WRITE } else { FILE_MAP_READ }, 0, 0, 0);
            CloseHandle(mapping);
            at
        };
        (!at.Value.is_null()).then_some(Mapped { at, len, _file: None })
    }

    /// The file at `path`, mapped for reading; `None` if it is not there,
    /// is empty or cannot be mapped.
    fn open(path: &std::path::Path) -> Option<Mapped> {
        Mapped::open_holding(path, holds())
    }

    /// As [`Mapped::open`]; `hold` says whether the file stays open with
    /// the mapping.
    fn open_holding(path: &std::path::Path, hold: bool) -> Option<Mapped> {
        // Opened as the standard library opens a file to read: others may
        // read, write, rename and delete it meanwhile, so a save still
        // renames the new library over this one.
        let file = std::fs::File::open(path).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        let mut mapped = Mapped::map(&file, len, false)?;
        if hold {
            mapped._file = Some(file);
        }
        Some(mapped)
    }

    /// A new file of `len` bytes at `path` (replacing what is there),
    /// mapped for writing.
    fn create(path: &std::path::Path, len: usize) -> Option<Mapped> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .ok()?;
        file.set_len(len as u64).ok()?;
        Mapped::map(&file, len, true)
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the view holds `len` readable bytes until dropped.
        unsafe { std::slice::from_raw_parts(self.at.Value.cast(), self.len) }
    }

    /// Only for a view made by [`Mapped::create`].
    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: a writable view of `len` bytes, ours alone.
        unsafe { std::slice::from_raw_parts_mut(self.at.Value.cast(), self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: our view.
        unsafe { windows_sys::Win32::System::Memory::UnmapViewOfFile(self.at) };
    }
}

/// The bytes a library is made from: the host reads them for as long as
/// the library lives, so they are kept beside it.
enum Blob {
    /// No file (an empty library).
    None,
    /// The file read into memory (`LEONIDA_LIBRARY_MAP=0`, tests, or a file
    /// that could not be mapped).
    Held(Vec<u8>),
    /// The file itself, mapped.
    Mapped(Mapped),
}

impl Blob {
    /// The library file in `dir`: a library a save left beside it
    /// ([`NEXT_FILE`]) takes its place first.
    fn of(dir: &std::path::Path) -> Blob {
        let path = dir.join(LIBRARY_FILE);
        let next = dir.join(NEXT_FILE);
        if next.exists() && std::fs::rename(&next, &path).is_err() {
            tracing::warn!("the host pipeline library saved last could not take the old one's place");
        }
        Blob::at(&path)
    }

    /// The file at `path`: mapped, else read.
    fn at(path: &std::path::Path) -> Blob {
        if mapped()
            && let Some(file) = Mapped::open(path)
        {
            return Blob::Mapped(file);
        }
        match std::fs::read(path) {
            Ok(bytes) if !bytes.is_empty() => Blob::Held(bytes),
            _ => Blob::None,
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Blob::None => &[],
            Blob::Held(bytes) => bytes,
            Blob::Mapped(file) => file.bytes(),
        }
    }
}

/// The mapped library file's view (address, bytes; 0: not mapped), when a
/// pipeline was last loaded from the library (`crate::host::now_ms`), and
/// whether the view's pages were let go since ([`trim`]).
static VIEW: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];
static LOADED_AT: AtomicU64 = AtomicU64::new(0);
static TRIMMED: AtomicBool = AtomicBool::new(false);
/// The bytes of the view let go so far, for the memory line.
pub(crate) static TRIMMED_BYTES: AtomicU64 = AtomicU64::new(0);
/// When the view's pages were last let go (`crate::host::now_ms`), and how
/// often and when a save of this run last renamed a new library over the
/// mapped file: for [`removal_note`].
static TRIMMED_AT: AtomicU64 = AtomicU64::new(0);
static REPLACED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The library calls running now: thread, what (load, make, store,
/// serialise), the pipeline, and since when (`crate::host::now_us`).
static CALLS: Mutex<Vec<(u32, &'static str, String, u64)>> = Mutex::new(Vec::new());

thread_local! {
    /// The pipeline this thread is making (its shaders), for [`CALLS`].
    static LABEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Names the pipeline this thread makes next.
pub(crate) fn label(text: String) {
    LABEL.with(|l| *l.borrow_mut() = text);
}

/// A library call of this thread, listed in [`CALLS`] until dropped.
struct Call(u32, u64);

fn call(what: &'static str, name: &str) -> Call {
    let (thread, since) = (crate::host::thread_id(), crate::host::now_us());
    let label = LABEL.with(|l| l.borrow().clone());
    CALLS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((thread, what, format!("{name} {label}"), since));
    Call(thread, since)
}

impl Drop for Call {
    fn drop(&mut self) {
        CALLS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|c| (c.0, c.3) != (self.0, self.1));
    }
}

/// For the report when the host device is removed: the library calls
/// running at that moment, whether this run replaced the mapped file and
/// let its pages go, and how many pages of the mapping read as zeros now.
/// A library holds no page of zeros (the 259 MB one of run 83 has no run of
/// 2,048 zero bytes): each such page is one whose contents were lost (see
/// the module's notes), and a pipeline stored there is what the driver was
/// handed.
pub(crate) fn removal_note() -> String {
    use std::fmt::Write;
    let now = crate::host::now_us();
    let mut text = String::from("pipeline library: ");
    {
        let calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        if calls.is_empty() {
            text.push_str("no call running");
        }
        for (i, (thread, what, name, since)) in calls.iter().enumerate() {
            let _ = write!(
                text,
                "{}{what} of {name} running for {:.1} ms on thread {thread}",
                if i == 0 { "" } else { ", " },
                now.saturating_sub(*since) as f64 / 1000.0
            );
        }
    }
    let (at, len) = (VIEW[0].load(Ordering::Relaxed), VIEW[1].load(Ordering::Relaxed));
    if at == 0 {
        text.push_str("; its file is not mapped");
        return text;
    }
    let ago = |ms: u64| crate::host::now_ms().saturating_sub(ms) as f64 / 1000.0;
    let _ = write!(
        text,
        "; its file is mapped ({len} bytes), the handle {}",
        if holds() { "kept open" } else { "closed (LEONIDA_LIBRARY_HANDLE=0)" }
    );
    match REPLACED[0].load(Ordering::Relaxed) {
        0 => text.push_str("; this run has not replaced the file"),
        n => {
            let _ = write!(
                text,
                "; this run replaced the file under the mapping {n} times, last {:.1} s ago",
                ago(REPLACED[1].load(Ordering::Relaxed))
            );
        }
    }
    if TRIMMED_BYTES.load(Ordering::Relaxed) > 0 {
        let _ = write!(text, "; its pages were last let go {:.1} s ago", ago(TRIMMED_AT.load(Ordering::Relaxed)));
    }
    // Within two seconds: pages not in memory come from the disk.
    let started = std::time::Instant::now();
    // SAFETY: the view lives as long as the library, which is never dropped.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
    let (mut zero, mut looked, mut first) = (0u64, 0u64, None);
    for (n, page) in bytes.chunks(4096).enumerate() {
        if n % 4096 == 0 && started.elapsed() > std::time::Duration::from_secs(2) {
            break;
        }
        looked += 1;
        if page.iter().all(|&b| b == 0) {
            zero += 1;
            if first.is_none() {
                first = Some(n);
            }
        }
    }
    let _ = write!(text, "; {zero} of the {looked} pages looked at read as zeros now");
    if let Some(first) = first {
        let _ = write!(text, " (the first is page {first}): the library's contents were lost there");
    }
    text
}

/// Lets the mapped library file's pages go from the process's memory once
/// no pipeline has been loaded for ten seconds. The host reads nearly the
/// whole file while the early pipelines load (run 65: all 1,490 MB of it
/// were in the process's memory a minute in, and 1,300 MB still at the
/// end, on a PC with 2 GB free); after that it reads the file again only
/// when a new pipeline loads. Pages let go stay in Windows' file cache
/// while nothing else wants the memory, and come back on the next read.
/// Called once a second by the sweep; does its work on a thread of its own
/// (hundreds of thousands of pages), once after each burst of loads.
/// `LEONIDA_LIBRARY_TRIM=0`: the pages stay until Windows takes them.
pub(crate) fn trim() {
    static ON: OnceLock<bool> = OnceLock::new();
    let (at, len) = (VIEW[0].load(Ordering::Relaxed), VIEW[1].load(Ordering::Relaxed));
    if at == 0
        || TRIMMED.load(Ordering::Relaxed)
        || !*ON.get_or_init(|| std::env::var_os("LEONIDA_LIBRARY_TRIM").is_none_or(|v| v != "0"))
    {
        return;
    }
    let quiet_ms = crate::host::ram_idle_ms(crate::host::available_physical_ram());
    if crate::host::now_ms() < LOADED_AT.load(Ordering::Relaxed) + quiet_ms
        || TRIMMED.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let work = move || {
        // SAFETY: the view lives as long as the library, which is never
        // dropped. Unlocking pages that are not locked fails, as expected,
        // and takes them out of the working set: the documented way to let
        // pages of a mapped file go.
        unsafe { windows_sys::Win32::System::Memory::VirtualUnlock(at as *const _, len) };
        TRIMMED_BYTES.fetch_add(len as u64, Ordering::Relaxed);
        TRIMMED_AT.store(crate::host::now_ms(), Ordering::Relaxed);
        crate::host::trail(|| format!("pipeline library: the mapped file's pages let go from memory ({len} bytes)"));
    };
    if std::thread::Builder::new().name("leonida-library-trim".into()).spawn(work).is_err() {
        TRIMMED.store(false, Ordering::Relaxed);
    }
}

pub(super) struct Library {
    library: ID3D12PipelineLibrary1,
    /// The blob the library was made from: it must outlive the library.
    _blob: Blob,
    /// Pipelines stored since the last save.
    added: AtomicU64,
    /// Stores share it and a save takes it alone: the size the library
    /// asks for must still be its size when it is written out.
    saving: RwLock<()>,
}

// SAFETY: D3D12 objects are free-threaded, and the library synchronises
// its own calls (see the module's notes); what it does not, two loads of
// one name, is serialised by `same_name`.
unsafe impl Send for Library {}
// SAFETY: as above; the other fields are an atomic and a lock.
unsafe impl Sync for Library {}

/// Held by a load of the pipeline named `name`: loads of the same name
/// wait for each other (the host's one exception to the library's thread
/// safety: such a load may change that pipeline's entry). Names share 64
/// locks, so two different names seldom wait.
fn same_name(name: &str) -> MutexGuard<'static, ()> {
    static LOADING: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let at = name.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    LOADING[at % LOADING.len()].lock().unwrap_or_else(|e| e.into_inner())
}

/// With `LEONIDA_LIBRARY_LOCK=1`: held by every library call, as before.
fn one_call() -> Option<MutexGuard<'static, ()>> {
    static ON: OnceLock<bool> = OnceLock::new();
    static CALLING: Mutex<()> = Mutex::new(());
    ON.get_or_init(|| std::env::var_os("LEONIDA_LIBRARY_LOCK").is_some_and(|v| v == "1"))
        .then(|| CALLING.lock().unwrap_or_else(|e| e.into_inner()))
}

const LIBRARY_FILE: &str = "host-pipelines.bin";
/// A saved library that could not replace [`LIBRARY_FILE`] while this run
/// had it mapped (a system that refuses to replace a mapped file): the next
/// start renames it over the library first ([`Blob::of`]).
const NEXT_FILE: &str = "host-pipelines.next";
/// The library file of the save before the last one.
const BACKUP_FILE: &str = "host-pipelines.bak";
/// A library file the host rejected, kept until the next one it rejects.
const REJECTED_FILE: &str = "host-pipelines.rejected";
/// The pipelines made since the library was last written whole ([`added`]).
const ADDED_FILE: &str = "host-pipelines.added";
/// A library too large to be written at every new pipeline is written at least this much new apart.
const NOW_AND_THEN_LEAST: u64 = 25;
const EARLY_FILE: &str = "early-pipelines.txt";
/// Title pipelines listed for an early start, at most.
const EARLY_MAX: usize = 100_000;

/// The host's library, for what is kept in it beside title pipelines
/// ([`super::places`]).
pub(super) fn host_library() -> Option<&'static Library> {
    library()
}

impl Library {
    /// The pipeline stored as `name`, loaded by `load`; `None` if it is not
    /// there with that description.
    pub(super) fn load(
        &self,
        name: &str,
        load: impl Fn(&ID3D12PipelineLibrary1, PCWSTR) -> windows::core::Result<ID3D12PipelineState>,
    ) -> Option<ID3D12PipelineState> {
        let wide = HSTRING::from(name);
        let _all = one_call();
        let _one = same_name(name);
        let _call = call("load", name);
        let loaded = load(&self.library, PCWSTR(wide.as_ptr())).ok().or_else(|| self.load_added(name, &load));
        // The load read the library's file (see `trim`).
        LOADED_AT.store(crate::host::now_ms(), Ordering::Relaxed);
        TRIMMED.store(false, Ordering::Relaxed);
        if loaded.is_some() {
            IN_LIBRARY.with(|k| k.set(true));
        }
        loaded
    }

    /// Stores `pso` as `name` (with the next save); false if the name is
    /// taken.
    pub(super) fn store(&self, name: &str, pso: &ID3D12PipelineState) -> bool {
        let wide = HSTRING::from(name);
        let _all = one_call();
        let _stores = self.saving.read().unwrap_or_else(|e| e.into_inner());
        let _call = call("store", name);
        // SAFETY: a live pipeline; a name already stored is refused, which
        // leaves the library as it was.
        let stored = unsafe { self.library.StorePipeline(PCWSTR(wide.as_ptr()), pso) }.is_ok();
        if stored {
            IN_LIBRARY.with(|k| k.set(true));
            self.added.fetch_add(1, Ordering::Relaxed);
            if let Some(added) = added() {
                added.put(name, pso);
            }
        }
        stored
    }

    /// The pipeline named `name` from the library of added ones ([`added`]), if it is there; it is then stored in
    /// this one too, so that the next whole write holds it.
    fn load_added(
        &self,
        name: &str,
        load: impl Fn(&ID3D12PipelineLibrary1, PCWSTR) -> windows::core::Result<ID3D12PipelineState>,
    ) -> Option<ID3D12PipelineState> {
        // One made anew this run is in both: only what an earlier run left can be here alone.
        let added = added().filter(|a| !matches!(a._blob, Blob::None))?;
        let wide = HSTRING::from(name);
        let pso = load(&added.library, PCWSTR(wide.as_ptr())).ok()?;
        self.put(name, &pso);
        Some(pso)
    }

    /// Stores `pso` in this library alone and counts it.
    fn put(&self, name: &str, pso: &ID3D12PipelineState) {
        let wide = HSTRING::from(name);
        let _stores = self.saving.read().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a live pipeline; a name already stored is refused, which leaves the library as it was.
        if unsafe { self.library.StorePipeline(PCWSTR(wide.as_ptr()), pso) }.is_ok() {
            self.added.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// This library's bytes. Stores wait for it; loads go on.
    fn serialised(&self) -> windows::core::Result<Vec<u8>> {
        let _alone = self.saving.write().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a plain query, then a buffer of the size the library asks for.
        unsafe {
            let mut bytes = vec![0u8; self.library.GetSerializedSize()];
            self.library.Serialize(&mut bytes)?;
            self.added.store(0, Ordering::Relaxed);
            Ok(bytes)
        }
    }
}

/// `LEONIDA_LIBRARY_ADDED=0`: no library of added pipelines.
fn added_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LEONIDA_LIBRARY_ADDED").map_or(true, |v| v.trim() != "0"))
}

/// The small library of the pipelines made since the large one was last written whole (see the module's notes).
fn added() -> Option<&'static Library> {
    static ADDED: OnceLock<Option<Library>> = OnceLock::new();
    ADDED
        .get_or_init(|| {
            let dir = DIR.get().filter(|_| added_on())?;
            open_added(&crate::host::host()?.device.cast::<ID3D12Device1>().ok()?, dir)
        })
        .as_ref()
}

/// The library in `dir`'s [`ADDED_FILE`], or an empty one. Read into memory, not mapped: it is small, and it is
/// written over while this run has it.
fn open_added(device: &ID3D12Device1, dir: &std::path::Path) -> Option<Library> {
    let kept = std::fs::read(dir.join(ADDED_FILE)).ok().filter(|b| !b.is_empty());
    if let Some(bytes) = kept {
        match make_library(device, &bytes) {
            Ok(library) => {
                tracing::info!(bytes = bytes.len(), "pipelines an earlier run added are taken up");
                // The vector's bytes stay where they are when it moves.
                let blob = Blob::Held(bytes);
                return Some(Library { library, _blob: blob, added: AtomicU64::new(0), saving: RwLock::new(()) });
            }
            Err(e) => tracing::info!(error = %e, "the pipelines an earlier run added are rejected"),
        }
    }
    let library = make_library(device, &[]).ok()?;
    Some(Library { library, _blob: Blob::None, added: AtomicU64::new(0), saving: RwLock::new(()) })
}

/// Whether the library of added pipelines may be written again: `since` its last write, of `bytes`. At most every
/// 20 s, and at most 2 MB a second on average as it grows.
fn added_due(since: std::time::Duration, bytes: u64) -> bool {
    since.as_secs() >= (bytes >> 21).max(20)
}

/// Writes the library of added pipelines to `dir`, if any were added and it is due ([`added_due`]) or `now`.
pub(super) fn save_added(dir: &std::path::Path, now: bool) {
    /// When it was last written or tried, and its bytes then.
    static LAST: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);
    let Some(added) = added().filter(|a| a.added.load(Ordering::Relaxed) > 0) else { return };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if !now && last.is_some_and(|(at, bytes)| !added_due(at.elapsed(), bytes)) {
        return;
    }
    let began = std::time::Instant::now();
    let count = added.added.load(Ordering::Relaxed);
    let written = added
        .serialised()
        .map_err(|e| std::io::Error::other(e.to_string()))
        .and_then(|bytes| write_atomically(&dir.join(ADDED_FILE), &bytes).map(|()| bytes.len() as u64));
    let before = last.map_or(0, |(_, bytes)| bytes);
    *last = Some((std::time::Instant::now(), *written.as_ref().unwrap_or(&before)));
    match written {
        Ok(bytes) => {
            SAVED.store(bytes, Ordering::Relaxed);
            tracing::info!(bytes, new = count, ms = began.elapsed().as_millis() as u64, "added pipelines saved");
        }
        Err(e) => {
            // Still to be written.
            added.added.fetch_add(count, Ordering::Relaxed);
            tracing::warn!(error = %e, "added pipelines not saved");
        }
    }
}

/// The large library was written whole and holds everything the small one does: its file goes.
fn forget_added(dir: &std::path::Path) {
    if let Some(added) = added() {
        added.added.store(0, Ordering::Relaxed);
    }
    match std::fs::remove_file(dir.join(ADDED_FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(error = %e, "the file of added pipelines stays")
        }
        _ => {}
    }
}

fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            let device = crate::host::host()?.device.cast::<ID3D12Device1>().ok()?;
            let library = match DIR.get() {
                Some(dir) => open_in(&device, dir),
                None => open(&device, Blob::None),
            };
            if library.is_none() {
                tracing::warn!("no host pipeline library: pipelines are not kept");
            } else if DIR.get().is_some() {
                save_now_and_then();
            }
            library
        })
        .as_ref()
}

/// The library of `dir`: its file, else the one kept from the save before ([`BACKUP_FILE`]), else an empty one.
/// A file the host rejects is set aside ([`REJECTED_FILE`]), so that the next save does not take it for a backup.
fn open_in(device: &ID3D12Device1, dir: &std::path::Path) -> Option<Library> {
    let blob = Blob::of(dir);
    if !blob.bytes().is_empty() {
        if let Some(library) = accept(device, blob) {
            return Some(library);
        }
        if let Err(e) = std::fs::rename(dir.join(LIBRARY_FILE), dir.join(REJECTED_FILE)) {
            tracing::warn!(error = %e, "the rejected host pipeline library could not be set aside");
        }
    }
    let backup = Blob::at(&dir.join(BACKUP_FILE));
    if !backup.bytes().is_empty()
        && let Some(library) = accept(device, backup)
    {
        tracing::warn!("host pipeline library: using the one kept from the save before");
        return Some(library);
    }
    open(device, Blob::None)
}

/// The library in `blob`, if it holds one the host takes.
fn accept(device: &ID3D12Device1, blob: Blob) -> Option<Library> {
    if blob.bytes().is_empty() {
        return None;
    }
    match make_library(device, blob.bytes()) {
        Ok(library) => {
            let bytes = blob.bytes().len();
            BLOB.store(bytes as u64, Ordering::Relaxed);
            tracing::info!(bytes, mapped = matches!(blob, Blob::Mapped(_)), "host pipeline library loaded");
            if let Blob::Mapped(file) = &blob {
                VIEW[1].store(file.len, Ordering::Relaxed);
                VIEW[0].store(file.at.Value as usize, Ordering::Relaxed);
                LOADED_AT.store(crate::host::now_ms(), Ordering::Relaxed);
            }
            Some(Library { library, _blob: blob, added: AtomicU64::new(0), saving: RwLock::new(()) })
        }
        // The rejected bytes are let go (a mapped file is unmapped) with `blob`.
        Err(e) => {
            tracing::info!(error = %e, "host pipeline library rejected");
            None
        }
    }
}

fn make_library(device: &ID3D12Device1, bytes: &[u8]) -> windows::core::Result<ID3D12PipelineLibrary1> {
    // SAFETY: the bytes outlive the library (kept beside it).
    unsafe { device.CreatePipelineLibrary::<ID3D12PipelineLibrary>(bytes)?.cast() }
}

/// The library in `blob`, or an empty one if the host rejects the blob (an
/// adapter or driver change, damage).
fn open(device: &ID3D12Device1, blob: Blob) -> Option<Library> {
    if let Some(library) = accept(device, blob) {
        return Some(library);
    }
    tracing::info!("starting an empty host pipeline library");
    let library = make_library(device, &[]).ok()?;
    Some(Library { library, _blob: Blob::None, added: AtomicU64::new(0), saving: RwLock::new(()) })
}

/// A pipeline's name in the library: the hash of what its host
/// description holds.
pub(crate) fn name(kind: &str, root: &[u8], code: &[&[u8]], state: &str) -> String {
    let mut h = blake3::Hasher::new();
    for part in [kind.as_bytes(), root].into_iter().chain(code.iter().copied()).chain([state.as_bytes()]) {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().to_hex()[..32].to_owned()
}

/// The pipeline named `name`: loaded from the library by `load` if it is
/// there with the same description, else made by `create` and stored. With
/// no name it is made by `create` alone, outside the library.
pub(crate) fn pipeline(
    name: Option<&str>,
    load: impl Fn(&ID3D12PipelineLibrary1, PCWSTR) -> windows::core::Result<ID3D12PipelineState>,
    create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {
    let Some((name, library)) = name.and_then(|name| library().map(|library| (name, library))) else {
        MADE.fetch_add(1, Ordering::Relaxed);
        return create();
    };
    let wide = HSTRING::from(name);
    let began = std::time::Instant::now();
    let loaded = {
        let _all = one_call();
        let _one = same_name(name);
        let _call = call("load", name);
        load(&library.library, PCWSTR(wide.as_ptr())).or_else(|e| library.load_added(name, &load).ok_or(e))
    };
    // The load read the library's file (see `trim`).
    LOADED_AT.store(crate::host::now_ms(), Ordering::Relaxed);
    TRIMMED.store(false, Ordering::Relaxed);
    let refused = match loaded {
        Ok(pso) => {
            LOADED.fetch_add(1, Ordering::Relaxed);
            IN_LIBRARY.with(|k| k.set(true));
            crate::host::trail(|| {
                let label = LABEL.with(|l| l.borrow().clone());
                format!("pipeline library: loaded {label} in {:.1} ms", began.elapsed().as_secs_f64() * 1e3)
            });
            return Ok(pso);
        }
        Err(e) => e,
    };
    // Compiled outside any lock: compiles take up to seconds.
    let pso = {
        let _call = call("make", name);
        create()?
    };
    MADE.fetch_add(1, Ordering::Relaxed);
    crate::host::trail(|| {
        let label = LABEL.with(|l| l.borrow().clone());
        format!(
            "pipeline library: made {label} in {:.1} ms (the library did not load it: {refused})",
            began.elapsed().as_secs_f64() * 1e3
        )
    });
    let _all = one_call();
    let _stores = library.saving.read().unwrap_or_else(|e| e.into_inner());
    let _call = call("store", name);
    // SAFETY: a live pipeline; a name already stored (a description that
    // differs) is refused, which leaves the library as it was.
    if unsafe { library.library.StorePipeline(PCWSTR(wide.as_ptr()), &pso) }.is_ok() {
        library.added.fetch_add(1, Ordering::Relaxed);
        IN_LIBRARY.with(|k| k.set(true));
        if let Some(added) = added() {
            added.put(name, &pso);
        }
    }
    Ok(pso)
}

/// Whether a pipeline with static samplers is kept in the library under its
/// plain name: on every card but NVIDIA's. That driver restores a pipeline
/// with the places its static samplers had in the table of the process
/// that stored it; in a process that made static samplers in another order
/// it samples through others (a wrong filter or address mode). There such
/// pipelines are kept by the places of their samplers, or made by the
/// driver every run ([`super::places`]).
/// `LEONIDA_LIBRARY_STATIC_SAMPLERS=1`: under their plain names on NVIDIA
/// too, for comparison.
pub(super) fn allows_static_samplers(host: &crate::host::Host) -> bool {
    const NVIDIA: u32 = 0x10DE;
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        host.adapter_vendor_id() != Some(NVIDIA)
            || std::env::var_os("LEONIDA_LIBRARY_STATIC_SAMPLERS").is_some_and(|value| value == "1")
    })
}

/// Writes the library and the early list if pipelines were added since the
/// last save and `SAVE_EVERY` has passed (or `now`).
/// The largest library ([`save`]) written while the title runs, in bytes (`LEONIDA_LIBRARY_PLAY_SAVE_MB`, 256 when
/// unset; a large value writes it whatever its size, as before). Larger, it is written at the end of the run only.
fn in_play_most() -> u64 {
    static MOST: OnceLock<u64> = OnceLock::new();
    *MOST.get_or_init(|| {
        let mb = std::env::var("LEONIDA_LIBRARY_PLAY_SAVE_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(256);
        mb.saturating_mul(1 << 20)
    })
}

/// Seconds between writes of a library larger than [`in_play_most`] while the title runs
/// (`LEONIDA_LIBRARY_PLAY_SAVE_SECS`; unset: 0 with a library of added pipelines ([`added`]), else 600; 0: only the end of the run writes it, as before). A crash or a
/// kill then loses at most about this much of what was made.
fn now_and_then_secs() -> u64 {
    static SECS: OnceLock<u64> = OnceLock::new();
    *SECS.get_or_init(|| {
        std::env::var("LEONIDA_LIBRARY_PLAY_SAVE_SECS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(if added_on() { 0 } else { 600 })
    })
}

/// When the large library was last written (at first: when first asked).
static WRITTEN: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Whether such a write is due: `since` the last one, with `added` new pipelines and `waiting` ones still to make
/// (a write holds back every load and store, so not while any are queued).
fn due(since: std::time::Duration, every: u64, added: u64, waiting: u64) -> bool {
    every != 0 && since.as_secs() >= every && added >= NOW_AND_THEN_LEAST && waiting == 0
}

fn due_now(library: &Library) -> bool {
    let since = WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(std::time::Instant::now).elapsed();
    due(since, now_and_then_secs(), library.added.load(Ordering::Relaxed), super::make::waiting())
}

/// Asks every half minute whether the large library is due: after a wave of new pipelines nothing else would.
fn save_now_and_then() {
    if now_and_then_secs() == 0 && !added_on() {
        return;
    }
    let spawned = std::thread::Builder::new().name("leonida-library".into()).spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(30));
            let waits = added().is_some_and(|a| a.added.load(Ordering::Relaxed) > 0);
            if waits || library().is_some_and(due_now) {
                save(false);
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "the host pipeline library is written at the end of the run only");
    }
}

pub(crate) fn save(now: bool) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    const SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(20);
    let (Some(dir), Some(library)) = (DIR.get(), library()) else { return };
    // One save at a time: they share the staging file. The run's last waits for one under way; others leave.
    static SAVING: Mutex<()> = Mutex::new(());
    let _saving = if now {
        SAVING.lock().unwrap_or_else(|e| e.into_inner())
    } else {
        match SAVING.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(held)) => held.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        }
    };
    let periodic = !now && due_now(library);
    let began = std::time::Instant::now();
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if !now && !periodic && last.is_some_and(|t| t.elapsed() < SAVE_EVERY) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        tracing::warn!(error = %e, "host pipeline library not saved");
        return;
    }
    let tmp = dir.join(LIBRARY_FILE).with_extension("tmp");
    // Known to be too large to write in play: not even asked for its size, which stores would wait for.
    static LARGE: AtomicBool = AtomicBool::new(false);
    let large = LARGE.load(Ordering::Relaxed) || BLOB.load(Ordering::Relaxed) > in_play_most();
    let aside = !now && !periodic && large && added_on();
    if aside {
        save_added(dir, false);
        if !USED_CHANGED.swap(false, Ordering::Relaxed) {
            return;
        }
    }
    // The bytes of the library written to `tmp`; 0 when no pipeline was
    // added: the library on disk is then what it was, and only the early
    // list is written (a title pipeline first drawn with wrote all 1,352 MB
    // of the library again: run 60's second save).
    let bytes = if aside {
        0
    } else {
        let _all = one_call();
        // No store between asking the size and writing; loads go on.
        let _alone = library.saving.write().unwrap_or_else(|e| e.into_inner());
        let added = library.added.load(Ordering::Relaxed);
        if !USED_CHANGED.swap(false, Ordering::Relaxed) && added == 0 {
            return;
        }
        // SAFETY: a plain query.
        let size = if added == 0 { 0 } else { unsafe { library.library.GetSerializedSize() } };
        if added == 0 {
            0
        } else if !now && !periodic && size as u64 > in_play_most() {
            // Leonida: not while the title runs. The whole library is written each time, and a pipeline made
            // while playing (a place first seen) asked for that every 20 s: with 1.2 GB of it, a frame of 8.9 s
            // as it was written, and the game ended 8 s later at the next one (run rs2-r1440, 2026-11-28). What
            // was made stays counted, and the end of the run writes it ([`super::save_pipeline_cache`]); the
            // driver's own cache on disk keeps those pipelines meanwhile. The list of pipelines to start early
            // is still written below (it is small).
            LARGE.store(true, Ordering::Relaxed);
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::info!(
                    bytes = size,
                    most = in_play_most(),
                    "host pipeline library: larger than LEONIDA_LIBRARY_PLAY_SAVE_MB, so written now and then (LEONIDA_LIBRARY_PLAY_SAVE_SECS) and at the end of the run"
                )
            });
            0
        } else {
            let _call = call("serialise", "the whole library");
            if let Err(e) = serialise(&library.library, &tmp, size) {
                tracing::warn!(error = %e, "host pipeline library not serialised");
                let _ = std::fs::remove_file(&tmp);
                // The next try waits its turn (on a full disk it came back every half minute), and what was made
                // goes to the small file.
                *WRITTEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
                save_added(dir, true);
                return;
            }
            library.added.store(0, Ordering::Relaxed);
            *WRITTEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
            SAVED.store(size as u64, Ordering::Relaxed);
            size
        }
    };
    // Through `used`: a process that asked for none yet (`leonida shaders`)
    // must not write the earlier runs' list over with nothing.
    // The order: earlier runs' list as it was, new keys appended as this run met them. Only a run that started at
    // the beginning of the game (`LEONIDA_RUN_START=new`) puts its own order first: a run from a save mid-story
    // must not move its scenes ahead of the opening.
    let used: Vec<String> = if run_start_is_new() {
        let run = RUN_ORDER.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let in_run: HashSet<&str> = run.iter().map(String::as_str).collect();
        let rest: Vec<String> =
            used().iter().flat_map(|u| u.order.iter()).filter(|k| !in_run.contains(k.as_str())).cloned().collect();
        run.into_iter().chain(rest).collect()
    } else {
        used().iter().flat_map(|u| u.order.iter()).cloned().collect()
    };
    let library_written = if bytes > 0 { replace_library(dir, &tmp) } else { Ok(()) };
    if bytes > 0 {
        if library_written.is_ok() { forget_added(dir) } else { save_added(dir, true) }
    }
    if bytes > 0 && library_written.is_ok() {
        // In place unless the system refused and the new one waits beside it.
        let in_place = !dir.join(NEXT_FILE).exists();
        if in_place && VIEW[0].load(Ordering::Relaxed) != 0 {
            REPLACED[1].store(crate::host::now_ms(), Ordering::Relaxed);
            REPLACED[0].fetch_add(1, Ordering::Relaxed);
        }
        crate::host::trail(|| {
            format!(
                "pipeline library: saved {bytes} bytes, {}",
                if in_place { "renamed over the library's file" } else { "left beside the library's file for the next start" }
            )
        });
    }
    let slow: Vec<String> = slow_ones().iter().flatten().map(|(key, ms)| format!("{key} {ms}")).collect();
    let written = library_written
        .and_then(|()| write_atomically(&dir.join(SLOW_FILE), slow.join("\n").as_bytes()))
        .and_then(|()| write_atomically(&dir.join(EARLY_FILE), used.join("\n").as_bytes()));
    match written {
        Ok(()) => tracing::info!(
            bytes,
            early = used.len(),
            periodic,
            ms = began.elapsed().as_millis() as u64,
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            started_early = EARLY.load(Ordering::Relaxed),
            "host pipeline library saved"
        ),
        Err(e) => tracing::warn!(error = %e, "host pipeline library not saved"),
    }
}

/// Writes the library's `size` serialised bytes to the file `tmp`: through
/// a mapping of that file, so that the bytes are the file's pages and not
/// 1.3 GB more of the process's own memory for the seconds a save takes;
/// through a buffer where the file cannot be mapped (and with
/// `LEONIDA_LIBRARY_MAP=0`).
fn serialise(library: &ID3D12PipelineLibrary1, tmp: &std::path::Path, size: usize) -> std::io::Result<()> {
    let failed = |e: windows::core::Error| std::io::Error::other(e.to_string());
    if mapped()
        && let Some(mut file) = Mapped::create(tmp, size)
    {
        // SAFETY: a buffer of the size the library asks for.
        return unsafe { library.Serialize(file.bytes_mut()) }.map_err(failed);
    }
    let mut bytes = vec![0u8; size];
    // SAFETY: a buffer of the size the library asks for.
    unsafe { library.Serialize(&mut bytes) }.map_err(failed)?;
    std::fs::write(tmp, &bytes)
}

/// Renames the written library `tmp` over the library's file in `dir`. This
/// run may have that file mapped: Windows 11 replaces a mapped file, and
/// the mapping goes on reading the old one for as long as a handle on it
/// is open ([`holds`]; with none, only the pages in memory at that moment
/// stay: the rest read as zeros). Where a system refuses, the new library
/// is left beside it as [`NEXT_FILE`] for the next start.
fn replace_library(dir: &std::path::Path, tmp: &std::path::Path) -> std::io::Result<()> {
    if let Err(e) = keep_backup(dir) {
        tracing::warn!(error = %e, "the host pipeline library of the save before is not kept");
    }
    std::fs::rename(tmp, dir.join(LIBRARY_FILE)).or_else(|_| std::fs::rename(tmp, dir.join(NEXT_FILE)))
}

/// Keeps the library's file as it is under [`BACKUP_FILE`] before a save replaces it: a second name for the same
/// file, so nothing is copied, and the library's own name never goes missing.
fn keep_backup(dir: &std::path::Path) -> std::io::Result<()> {
    let path = dir.join(LIBRARY_FILE);
    if !path.exists() {
        return Ok(());
    }
    let staged = dir.join(BACKUP_FILE).with_extension("bak.tmp");
    let _ = std::fs::remove_file(&staged);
    std::fs::hard_link(&path, &staged)?;
    std::fs::rename(&staged, dir.join(BACKUP_FILE))
}

/// Writes `bytes` to a temporary file beside `path`, then renames it over
/// `path`: a reader never sees a part. Serialised so concurrent worker and
/// shutdown saves do not race on the same staging file or target rename.
fn write_atomically(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::AtomicU64;
    static WRITING: Mutex<()> = Mutex::new(());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let _guard = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}-{n}", std::process::id()));
    let tmp = path.with_file_name(name);
    let res = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// How long each title pipeline that took long to make took, in ms (beside
/// the early list; a key may be there more than once).
const SLOW_FILE: &str = "slow-pipelines.txt";
/// A pipeline that takes this long is one ([`slow`]).
pub(crate) const SLOW_MS: u64 = 1000;
static SLOW: Mutex<Option<std::collections::HashMap<String, u64>>> = Mutex::new(None);

fn slow_ones() -> std::sync::MutexGuard<'static, Option<std::collections::HashMap<String, u64>>> {
    let mut slow = SLOW.lock().unwrap_or_else(|e| e.into_inner());
    if slow.is_none() {
        let listed = DIR.get().and_then(|d| std::fs::read_to_string(d.join(SLOW_FILE)).ok()).unwrap_or_default();
        *slow = Some(
            listed
                .lines()
                .filter_map(|l| l.split_once(' '))
                .filter_map(|(key, ms)| Some((key.to_owned(), ms.parse().ok()?)))
                .collect(),
        );
    }
    slow
}

/// Whether making the title pipeline with `key` took [`SLOW_MS`] in this or
/// an earlier run.
pub(crate) fn slow(key: &str) -> bool {
    slow_ones().as_ref().is_some_and(|s| s.contains_key(key))
}

/// The title pipeline with `key` took `ms` to make.
pub(crate) fn note_time(key: &str, ms: u64) {
    if ms < SLOW_MS {
        return;
    }
    let mut slow = slow_ones();
    let known = slow.get_or_insert_default().entry(key.to_owned()).or_insert(0);
    if ms > *known {
        *known = ms;
        // With the next save of the early list.
        USED_CHANGED.store(true, Ordering::Relaxed);
    }
}

/// Title pipeline keys requested by draws or dispatches (this run and the last), in the order the
/// title first asked for them: the earlier runs' list as it was saved, then this run's new keys as
/// they come. `leonida warm --used --first N` makes them in this order (BTA staged prebuild).
#[derive(Default)]
struct Used {
    order: Vec<String>,
    set: HashSet<String>,
}

impl Used {
    fn insert(&mut self, key: &str) -> bool {
        if self.set.len() >= EARLY_MAX || self.set.contains(key) {
            return false;
        }
        self.set.insert(key.to_owned());
        self.order.push(key.to_owned());
        true
    }
}

/// BTA: the keys of title pipelines our own runs drew with (hashes only), for an install that has no list yet.
/// The keys are the same on every PC: the runs of other days held 2,476 of the 2,573 a new install drew with.
const FIRST_PIPELINES: &str = include_str!("first-pipelines.txt");

/// `LEONIDA_STARTER_LIST=0`: a new install begins with no list, as before.
pub(super) fn starter_list_on() -> bool {
    std::env::var("LEONIDA_STARTER_LIST").map_or(true, |v| v.trim() != "0")
}

/// BTA: the early list `listed`, or on a new install, which has none, [`FIRST_PIPELINES`]: it made its first scene's
/// pipelines only when they were drawn with, about six minutes at 0.2 frames a second (9 Dec 2026).
pub fn or_starter_list(listed: String) -> String {
    if listed.trim().is_empty() && starter_list_on() { FIRST_PIPELINES.to_owned() } else { listed }
}

static USED: Mutex<Option<Used>> = Mutex::new(None);
/// This run's title pipelines in the order the title first asked for them (BTA): saved ahead of
/// the earlier runs' keys this run did not reach, so the list's order follows the latest run.
static RUN_ORDER: Mutex<Vec<String>> = Mutex::new(Vec::new());
static USED_CHANGED: AtomicBool = AtomicBool::new(false);

fn used() -> std::sync::MutexGuard<'static, Option<Used>> {
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    if used.is_none() {
        let listed = DIR
            .get()
            .and_then(|d| std::fs::read_to_string(d.join(EARLY_FILE)).ok())
            .unwrap_or_default();
        let mut list = Used::default();
        for line in or_starter_list(listed).lines().filter(|l| !l.is_empty()) {
            list.insert(line);
        }
        tracing::info!(pipelines = list.order.len(), "title pipelines to start early");
        *used = Some(list);
    }
    used
}

/// Whether this run started at the beginning of the game (`LEONIDA_RUN_START=new`), so its first-use order may
/// reorder the saved list (see the library's save).
fn run_start_is_new() -> bool {
    std::env::var("LEONIDA_RUN_START").is_ok_and(|v| v.eq_ignore_ascii_case("new"))
}

/// BTA first-use log: every title pipeline a draw or dispatch asks for the first time in this run,
/// as `<seconds since the run started> <key>` lines appended to `first-use.txt` beside the library
/// (a header line `# run <unix seconds>` starts each run). The stage map of what the title needs
/// where is read from it.
fn note_first_use(key: &str) {
    use std::io::Write as _;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
    let start = *START.get_or_init(std::time::Instant::now);
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.get_or_insert_with(HashSet::new).insert(key.to_owned()) {
            return;
        }
        RUN_ORDER.lock().unwrap_or_else(|e| e.into_inner()).push(key.to_owned());
    }
    let mut file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if file.is_none() {
        let Some(dir) = DIR.get() else { return };
        let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("first-use.txt")) else {
            return;
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        // Where the run started (`LEONIDA_RUN_START`: `new` for the beginning of the game, or a label such as
        // `save: after Lucia's robbery`): the stage map is read against it.
        let start = std::env::var("LEONIDA_RUN_START").unwrap_or_else(|_| "unknown".to_owned());
        let _ = writeln!(f, "# run {now} start={start}");
        *file = Some(f);
    }
    if let Some(f) = file.as_mut() {
        let _ = writeln!(f, "{:.3} {key}", start.elapsed().as_secs_f64());
    }
}

/// Whether the title pipeline with `key` was requested in this or an earlier run.
///
/// `LEONIDA_EARLY_ALL=1`: every title pipeline is started at creation,
/// requested before or not, so that the driver's own cache holds it for
/// later runs.
pub(crate) fn wanted_early(key: &str) -> bool {
    static ALL: OnceLock<bool> = OnceLock::new();
    if *ALL.get_or_init(|| std::env::var_os("LEONIDA_EARLY_ALL").is_some_and(|v| v == "1")) {
        return true;
    }
    used().as_ref().is_some_and(|s| s.set.contains(key))
}

/// A draw or dispatch requested the title pipeline with `key`.
pub(crate) fn note_used(key: &str) {
    note_first_use(key);
    let mut used = used();
    if used.get_or_insert_with(Used::default).insert(key) {
        USED_CHANGED.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_starter_list_holds_pipeline_keys_once_each() {
        let keys: Vec<&str> = super::FIRST_PIPELINES.lines().collect();
        assert!(keys.len() > 2000);
        assert!(keys.iter().all(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())));
        assert_eq!(keys.iter().collect::<std::collections::HashSet<_>>().len(), keys.len());
    }

    use super::*;

    #[test]
    fn bypassing_the_library_calls_pipeline_creation() {
        let created = std::cell::Cell::new(false);
        let result = pipeline(
            None,
            |_, _| panic!("loaded a pipeline without a library name"),
            || {
                created.set(true);
                Err(windows::core::Error::empty())
            },
        );
        assert!(created.get());
        assert!(result.is_err());
    }

    #[test]
    fn names_change_with_what_goes_into_the_pipeline() {
        let a = name("graphics", b"root", &[b"vs", b"ps"], "state");
        assert_eq!(a, name("graphics", b"root", &[b"vs", b"ps"], "state"));
        assert_ne!(a, name("graphics", b"root", &[b"vs", b"ps2"], "state"));
        assert_ne!(a, name("graphics", b"root", &[b"vs", b"ps"], "state2"));
        assert_ne!(a, name("graphics", b"root2", &[b"vs", b"ps"], "state"));
        assert_ne!(a, name("mesh", b"root", &[b"vs", b"ps"], "state"));
        // Parts do not run into each other.
        assert_ne!(a, name("graphics", b"root", &[b"vsp", b"s"], "state"));
    }

    #[test]
    fn a_large_library_is_due_after_the_interval_with_new_pipelines_and_an_empty_queue() {
        let s = std::time::Duration::from_secs;
        assert!(due(s(600), 600, NOW_AND_THEN_LEAST, 0));
        assert!(!due(s(599), 600, NOW_AND_THEN_LEAST, 0));
        assert!(!due(s(600), 600, NOW_AND_THEN_LEAST - 1, 0));
        assert!(!due(s(600), 600, NOW_AND_THEN_LEAST, 1));
        assert!(!due(s(6000), 0, 1000, 0));
    }

    #[test]
    fn added_pipelines_are_written_less_often_as_they_grow() {
        let s = std::time::Duration::from_secs;
        assert!(!added_due(s(19), 0));
        assert!(added_due(s(20), 40 << 20));
        assert!(!added_due(s(99), 200 << 20));
        assert!(added_due(s(100), 200 << 20));
    }

    #[test]
    fn a_missing_or_rejected_file_of_added_pipelines_gives_an_empty_library() {
        let Some(device) = crate::host::host().and_then(|h| h.device.cast::<ID3D12Device1>().ok()) else {
            return; // no host GPU here
        };
        let dir = tempfile::tempdir().unwrap();
        let empty = open_added(&device, dir.path()).expect("an empty library");
        assert!(matches!(empty._blob, Blob::None));
        std::fs::write(dir.path().join(ADDED_FILE), b"not a pipeline library".repeat(16)).unwrap();
        assert!(matches!(open_added(&device, dir.path()).expect("an empty library")._blob, Blob::None));
        // What one run writes the next takes up, and it can be written over meanwhile.
        write_atomically(&dir.path().join(ADDED_FILE), &empty.serialised().unwrap()).unwrap();
        let kept = open_added(&device, dir.path()).expect("the library written");
        assert!(matches!(kept._blob, Blob::Held(_)));
        write_atomically(&dir.path().join(ADDED_FILE), &kept.serialised().unwrap()).unwrap();
    }

    #[test]
    fn the_save_before_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
        for (n, bytes) in [b"one", b"two", b"six"].into_iter().enumerate() {
            let tmp = dir.path().join("new");
            std::fs::write(&tmp, bytes).unwrap();
            replace_library(dir.path(), &tmp).unwrap();
            assert_eq!(read(LIBRARY_FILE), bytes);
            assert_eq!(dir.path().join(BACKUP_FILE).exists(), n > 0);
        }
        assert_eq!(read(BACKUP_FILE), b"two");
    }

    #[test]
    fn a_rejected_file_is_set_aside_and_the_backup_used() {
        let Some(device) = crate::host::host().and_then(|h| h.device.cast::<ID3D12Device1>().ok()) else {
            return; // no host GPU here
        };
        let empty = open(&device, Blob::None).expect("an empty library");
        // SAFETY: a plain query, and a buffer of that size.
        let mut good = vec![0u8; unsafe { empty.library.GetSerializedSize() }];
        // SAFETY: as above.
        unsafe { empty.library.Serialize(&mut good) }.unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(LIBRARY_FILE), b"not a pipeline library".repeat(16)).unwrap();
        std::fs::write(dir.path().join(BACKUP_FILE), &good).unwrap();
        let library = open_in(&device, dir.path()).expect("a library");
        assert!(!matches!(library._blob, Blob::None));
        assert!(!dir.path().join(LIBRARY_FILE).exists());
        assert!(dir.path().join(REJECTED_FILE).exists());
    }

    #[test]
    fn a_rejected_blob_gives_an_empty_library() {
        let Some(device) = crate::host::host().and_then(|h| h.device.cast::<ID3D12Device1>().ok()) else {
            return; // no host GPU here
        };
        let library = open(&device, Blob::Held(b"not a pipeline library".repeat(16))).expect("an empty library");
        // SAFETY: a plain query on a live library.
        assert!(unsafe { library.library.GetSerializedSize() } > 0);
        assert!(matches!(library._blob, Blob::None));
    }

    /// A mapped file reads as the file's bytes, a file written through a
    /// mapping holds what was written, and the library's file can be
    /// replaced while it is mapped (or the new one waits as the next).
    #[test]
    fn the_library_file_is_mapped_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LIBRARY_FILE);
        assert!(matches!(Blob::of(dir.path()), Blob::None), "no file yet");
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(Blob::of(dir.path()), Blob::None), "an empty file");
        let old: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        std::fs::write(&path, &old).unwrap();
        let blob = Blob::of(dir.path());
        assert!(matches!(blob, Blob::Mapped(_)) || !mapped());
        assert_eq!(blob.bytes(), &old[..]);
        // A save while the old file is mapped.
        let tmp = path.with_extension("tmp");
        let new: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
        {
            let mut file = Mapped::create(&tmp, new.len()).expect("a new file, mapped");
            file.bytes_mut().copy_from_slice(&new);
        }
        assert_eq!(std::fs::read(&tmp).unwrap(), new);
        replace_library(dir.path(), &tmp).unwrap();
        assert!(!tmp.exists());
        // The mapping still reads the old library.
        assert_eq!(blob.bytes(), &old[..]);
        drop(blob);
        // The next start reads the new one, wherever the save left it.
        assert_eq!(Blob::of(dir.path()).bytes(), &new[..]);
        assert!(!dir.path().join(NEXT_FILE).exists());
    }

    /// The bytes at `at` of the pattern the test below writes.
    fn pattern(at: usize, out: &mut [u8]) {
        for (i, word) in out.chunks_exact_mut(4).enumerate() {
            let v = ((at / 4 + i) as u32).wrapping_mul(2_654_435_761).wrapping_add(1);
            word.copy_from_slice(&v.to_le_bytes());
        }
    }

    /// A file of `len` bytes (whole MiB) of [`pattern`], written past the
    /// system's cache: none of its pages is in memory afterwards. False
    /// where the folder's file system does not take such writes.
    fn write_uncached(path: &std::path::Path, len: usize) -> bool {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH
        const UNCACHED: u32 = 0x2000_0000 | 0x8000_0000;
        const CHUNK: usize = 1 << 20;
        let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(UNCACHED)
            .open(path)
        else {
            return false;
        };
        // Such writes want a buffer on a sector boundary.
        let mut store = vec![0u8; CHUNK + 4096];
        let start = store.as_ptr().align_offset(4096);
        for at in (0..len).step_by(CHUNK) {
            let chunk = &mut store[start..start + CHUNK];
            pattern(at, chunk);
            if file.write_all(chunk).is_err() {
                return false;
            }
        }
        true
    }

    /// The device loss of runs 72, 73 and 82: the library's file is
    /// replaced while it is mapped, and pages of the mapping that were not
    /// in memory then are read afterwards (in the runs: pages the trim let
    /// go and Windows gave to something else). With the file's handle kept
    /// open they still read as the old file. (With it closed, as before,
    /// all but the first few read as zeros on the PC this was found on.)
    #[test]
    fn a_replaced_library_file_still_reads_from_the_disk() {
        const LEN: usize = 8 << 20;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LIBRARY_FILE);
        if !write_uncached(&path, LEN) {
            return; // no uncached writes here: nothing to show
        }
        let mapped = Mapped::open_holding(&path, true).expect("the file, mapped");
        // A save: the new library, renamed over the mapped one.
        let tmp = path.with_extension("tmp");
        {
            let mut file = Mapped::create(&tmp, LEN).expect("a new file, mapped");
            file.bytes_mut().fill(0xEE);
        }
        replace_library(dir.path(), &tmp).unwrap();
        // Every page of the old mapping, read for the first time now.
        let mut expected = vec![0u8; 4096];
        for (page, bytes) in mapped.bytes().chunks(4096).enumerate() {
            pattern(page * 4096, &mut expected);
            assert!(bytes == &expected[..], "page {page} of the replaced library no longer reads as the old file");
        }
    }

    #[test]
    fn concurrent_write_atomically_never_fails_or_truncates() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("host-pipelines.bin");
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let target = target.clone();
                std::thread::spawn(move || {
                    let payload = vec![b'a' + t as u8; 4096];
                    for _ in 0..30 {
                        write_atomically(&target, &payload).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let final_bytes = std::fs::read(&target).unwrap();
        assert_eq!(final_bytes.len(), 4096);
        assert!(final_bytes.iter().all(|&b| b == final_bytes[0]));
    }
}
