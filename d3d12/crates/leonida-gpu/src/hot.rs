//! BTA (24 Dec): the loose windows of title memory that are asked for most lie on the card, the rest in the PC's memory
//! (`LEONIDA_HOT_WINDOWS_MB`: how many MB of them on the card; 0, the default: windows stay where they are made).
//!
//! Where a window lies was settled when it was made: on a card of 8 GB the first 1.3 to 2.1 GB of them went to the card's
//! memory and all later ones, 2.2 to 3.0 GB, were read over the bus for good. In a street scene that is all an 8 GB card
//! loses against a 24 GB one (44 against 33 ms), and 1.1 GB more of them on the card, first come first served, won
//! nothing back; while the busiest 1 GB takes 85 % of the asks, the first 1.2 GB took 60 %.
//!
//! Descriptor slots show a window's buffer for as long as the title leaves them, so a window cannot become another buffer.
//! It is a reserved one here: its address stays, and its tiles lie in one of two heaps, in the PC's memory (the CPU's side
//! itself: what the CPU writes is there without a copy) or on the card. A move:
//! - up: the card's heap is filled through a buffer placed in it, by the next submission's sends, and gets every change
//!   from then on ([`FILL`]). When that submission has finished, every list still to run finds the same bytes on both
//!   sides, and the tiles are changed, whatever is on the queue ([`CARD`]).
//! - down: changes go through the placed buffer again ([`LEAVING`]) until no send names the window's own; then the tiles
//!   are changed back (the PC's side always has every byte), and once all lists from before have finished the card's heap
//!   goes ([`PC`]).
//!
//! A window shaders were declared to write is not moved any more.

use crate::shadow::Shadow;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

/// How often the worker looks, and the most windows it sends up at a look (12 MB: some 120 MB a second).
const EVERY_MS: u64 = 100;
const AT_ONCE: usize = 3;
/// Looks between two countings of the asks.
const COUNT_EVERY: u64 = 5;
/// A window colder than this (see [`cooled`]) is not sent up.
const LEAST: u64 = 64;
/// Submissions a mark is put ahead of the newest one: the one being prepared, and some to spare.
const AHEAD: u64 = 4;
const TILE: u64 = 64 << 10;

/// The most bytes of windows on the card; 0: windows are not moved.
pub(crate) fn most() -> u64 {
    static MOST: OnceLock<u64> = OnceLock::new();
    *MOST.get_or_init(|| {
        let mb = std::env::var("LEONIDA_HOT_WINDOWS_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
        if mb != 0 && crate::shadow::cards() { mb << 20 } else { 0 }
    })
}

/// The bytes of windows' heaps on the card now.
static BYTES: AtomicU64 = AtomicU64::new(0);

/// The bytes the texture queue leaves free for windows not on the card yet.
pub(crate) fn room_kept() -> u64 {
    most().saturating_sub(BYTES.load(Ordering::Relaxed))
}

/// Where a window's tiles lie, and who gets its changes (see the module).
pub(crate) const PC: u8 = 0;
pub(crate) const FILL: u8 = 1;
pub(crate) const CARD: u8 = 2;
pub(crate) const LEAVING: u8 = 3;

/// A window's memory: its heap in the PC's memory, and the one on the card with a buffer placed over all of it.
pub(crate) struct Movable {
    pc: ID3D12Heap,
    state: AtomicU8,
    /// With [`FILL`]: the submission after which the card's heap holds everything (0: its fill was not taken yet).
    /// With [`LEAVING`]: the one after which the next step may be taken.
    after: AtomicU64,
    /// With [`LEAVING`]: whether the tiles were changed back.
    back: std::sync::atomic::AtomicBool,
    card: Mutex<Option<OnCard>>,
}

struct OnCard {
    heap: ID3D12Heap,
    side: ID3D12Resource,
    bytes: u64,
}

impl Drop for OnCard {
    fn drop(&mut self) {
        BYTES.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// The newest submission that may have been prepared by now.
fn mark() -> u64 {
    crate::host::submissions().0 + crate::queue::queued() + AHEAD
}

fn finished(mark: u64) -> bool {
    crate::host::submissions().1 >= mark
}

impl Movable {
    pub(crate) fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }

    /// The buffer sends write to on the card, where that is not the window's own.
    pub(crate) fn side(&self) -> Option<ID3D12Resource> {
        if self.state() == CARD {
            return None;
        }
        self.card.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.side.clone())
    }

    /// A send took everything the CPU's side holds.
    pub(crate) fn filled(&self) {
        if self.state() == FILL {
            let _ = self.after.compare_exchange(0, mark(), Ordering::AcqRel, Ordering::Relaxed);
        }
    }

    pub(crate) fn set(&self, state: u8) {
        self.state.store(state, Ordering::Release);
    }
}

fn buffer_desc(bytes: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

/// A heap of `bytes` and a buffer placed over all of it.
fn heap_of(device: &ID3D12Device, bytes: u64, on_card: bool) -> windows::core::Result<(ID3D12Heap, ID3D12Resource)> {
    let properties = if on_card {
        D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }
    } else {
        // As `Host::shared_buffer`.
        D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        }
    };
    let desc = D3D12_HEAP_DESC { SizeInBytes: bytes, Properties: properties, Alignment: TILE, Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS };
    let mut heap: Option<ID3D12Heap> = None;
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; the buffer has the heap's size.
    unsafe {
        device.CreateHeap(&desc, &mut heap)?;
        let heap = heap.ok_or_else(windows::core::Error::empty)?;
        device.CreatePlacedResource(&heap, 0, &buffer_desc(bytes), D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)?;
        Ok((heap, buffer.ok_or_else(windows::core::Error::empty)?))
    }
}

/// Puts all of `buffer` (reserved, `bytes` long) on the tiles of `heap`, from here on in the queue's order.
fn put(host: &crate::host::Host, buffer: &ID3D12Resource, heap: &ID3D12Heap, bytes: u64) {
    let tiles = (bytes / TILE) as u32;
    // SAFETY: a live reserved buffer and a live heap of as many tiles; one region and one range, alive through the call.
    unsafe {
        host.queue().UpdateTileMappings(
            buffer,
            1,
            None,
            Some(&D3D12_TILE_REGION_SIZE { NumTiles: tiles, ..Default::default() }),
            heap,
            1,
            None,
            Some(&0),
            Some(&tiles),
            D3D12_TILE_MAPPING_FLAG_NONE,
        );
    }
}

/// A window's memory in the PC's memory: its own buffer, the CPU's side with where it is mapped, and what moves it.
pub(crate) fn make(bytes: u64) -> Option<(ID3D12Resource, ID3D12Resource, *mut u8, Movable)> {
    if most() == 0 || bytes == 0 || !bytes.is_multiple_of(TILE) {
        return None;
    }
    let host = crate::host::host().filter(|h| h.card_ready())?;
    static START: Once = Once::new();
    START.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("leonida-hot-windows".into()).spawn(worker) {
            tracing::warn!(error = %e, "no thread to move busy windows to the card");
        }
    });
    let made = (|| -> windows::core::Result<_> {
        let (heap, side) = heap_of(&host.device, bytes, false)?;
        let mut data = std::ptr::null_mut();
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain mapping and creation.
        unsafe {
            side.Map(0, None, Some(&mut data))?;
            host.device.CreateReservedResource(&buffer_desc(bytes), D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)?;
        }
        Ok((buffer.ok_or_else(windows::core::Error::empty)?, side, data.cast::<u8>(), heap))
    })();
    match made {
        Ok((buffer, side, data, pc)) => {
            // (No list names the buffer yet.)
            put(host, &buffer, &pc, bytes);
            let movable = Movable {
                pc,
                state: AtomicU8::new(PC),
                after: AtomicU64::new(0),
                back: Default::default(),
                card: Mutex::new(None),
            };
            Some((buffer, side, data, movable))
        }
        Err(e) => {
            static SAID: Once = Once::new();
            SAID.call_once(|| tracing::warn!(error = %e, "a window could not be made to move: it stays in the PC's memory"));
            None
        }
    }
}

fn with_frame_generation() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("LEONIDA_HOT_WINDOWS_WITH_FG"))
}

/// A window's heat after a counting: the asks since the last one, and seven eighths of what it had.
fn cooled(heat: u64, asked: u64) -> u64 {
    heat - heat.div_ceil(8) + asked
}

/// What to do, from the windows' (heat, bytes, on the card) and the bytes the card may still take: which windows leave the
/// card and which go up. The busiest not there come first. One gives way only to a window busier by more than a quarter,
/// so that two alike do not take turns.
fn plan(windows: &[(u64, u64, bool)], mut room: u64, at_once: usize) -> (Vec<usize>, Vec<usize>) {
    let mut wanting: Vec<usize> = (0..windows.len()).filter(|&i| !windows[i].2 && windows[i].0 >= LEAST).collect();
    wanting.sort_unstable_by_key(|&i| std::cmp::Reverse(windows[i].0));
    let mut having: Vec<usize> = (0..windows.len()).filter(|&i| windows[i].2).collect();
    // (The quietest last.)
    having.sort_unstable_by_key(|&i| std::cmp::Reverse(windows[i].0));
    let (mut lose, mut get) = (Vec::new(), Vec::new());
    for i in wanting.into_iter().take(at_once) {
        while room < windows[i].1 {
            match having.last() {
                Some(&quiet) if windows[quiet].0.saturating_mul(5) / 4 < windows[i].0 => {
                    having.pop();
                    lose.push(quiet);
                    room += windows[quiet].1;
                }
                _ => return (lose, get),
            }
        }
        room -= windows[i].1;
        get.push(i);
    }
    (lose, get)
}

/// Since the last line: windows sent up, windows taken down, asks, and those of a window that was on the card.
static STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn worker() {
    let mut last_line = std::time::Instant::now();
    for turn in 0u64.. {
        std::thread::sleep(std::time::Duration::from_millis(EVERY_MS));
        look(turn % COUNT_EVERY == 0);
        if last_line.elapsed().as_secs() >= 5 {
            last_line = std::time::Instant::now();
            let s = STATS.each_ref().map(|s| s.swap(0, Ordering::Relaxed));
            tracing::info!(
                "busy windows on the card (LEONIDA_HOT_WINDOWS_MB={}): {} MB, {} sent up and {} taken down; {:.0}% of {} asks were of one there",
                most() >> 20,
                BYTES.load(Ordering::Relaxed) >> 20,
                s[0],
                s[1],
                s[3] as f64 * 100.0 / s[2].max(1) as f64,
                s[2]
            );
        }
    }
}

fn look(count: bool) {
    let Some(host) = crate::host::host() else { return };
    // (A window held here is not let go meanwhile: `let_go_idle` asks that only the table holds it.)
    let windows: Vec<(Arc<Shadow>, u8)> = crate::shadow::movable_windows()
        .into_iter()
        .map(|w| {
            let m = w.movable().expect("one that moves");
            step(host, &w, m);
            let state = m.state();
            (w, state)
        })
        .collect();
    let seen: Vec<(u64, u64, bool)> = windows
        .iter()
        .map(|(w, state)| {
            if count {
                let asked = w.asks.swap(0, Ordering::Relaxed);
                STATS[2].fetch_add(asked, Ordering::Relaxed);
                if *state == CARD {
                    STATS[3].fetch_add(asked, Ordering::Relaxed);
                }
                w.heat.store(cooled(w.heat.load(Ordering::Relaxed), asked), Ordering::Relaxed);
            }
            // (One that shaders write stays where it is; one on its way down is no candidate either way.)
            let heat = match *state {
                CARD | FILL if w.written() => u64::MAX,
                PC if w.written() => 0,
                LEAVING => 0,
                _ => w.heat.load(Ordering::Relaxed),
            };
            (heat, w.span().1, matches!(*state, CARD | FILL))
        })
        .collect();
    let held: u64 = seen.iter().filter(|w| w.2).map(|w| w.1).sum();
    // The budget's own line stands, whatever was kept free: with the card at it, a window goes up in another's place.
    let free = host.video_memory().map_or(u64::MAX, |[budget, used, ..]| (budget / 100 * 97).saturating_sub(used));
    let leaving = BYTES.load(Ordering::Relaxed).saturating_sub(held);
    let (lose, get) = plan(&seen, most().saturating_sub(held).min(free.saturating_add(leaving)), AT_ONCE);
    for i in lose {
        let m = windows[i].0.movable().expect("one that moves");
        // (One still being filled is waited for.)
        if m.state() == CARD {
            m.back.store(false, Ordering::Relaxed);
            m.set(LEAVING);
            m.after.store(mark(), Ordering::Release);
            STATS[1].fetch_add(1, Ordering::Relaxed);
        }
    }
    // Not together with frame generation unless asked for: the one run of both ended in a card that stopped
    // (24 Dec 2026), its cause not found. What is up stays; nothing more goes up.
    if crate::fg::active() && !with_frame_generation() {
        return;
    }
    for i in get {
        let bytes = seen[i].1;
        // (What is on its way down still has its memory.)
        if BYTES.load(Ordering::Relaxed) + bytes > most()
            || host.video_memory().is_some_and(|[budget, used, ..]| used + bytes > budget / 100 * 97)
        {
            return;
        }
        let Ok((heap, side)) = heap_of(&host.device, bytes, true) else { return };
        BYTES.fetch_add(bytes, Ordering::Relaxed);
        let (w, m) = (&windows[i].0, windows[i].0.movable().expect("one that moves"));
        *m.card.lock().unwrap_or_else(|e| e.into_inner()) = Some(OnCard { heap, side, bytes });
        m.after.store(0, Ordering::Release);
        w.send_all_up();
        STATS[0].fetch_add(1, Ordering::Relaxed);
    }
}

/// The next step of a move under way, if it is time.
fn step(host: &crate::host::Host, w: &Shadow, m: &Movable) {
    let after = m.after.load(Ordering::Acquire);
    match m.state() {
        // Shaders came to write it on its way up: what they wrote lies in the PC's memory, so there it stays.
        FILL if after != 0 && w.written() => {
            m.back.store(true, Ordering::Relaxed);
            m.set(LEAVING);
            m.after.store(mark(), Ordering::Release);
        }
        FILL if after != 0 && finished(after) => {
            if let Some(card) = m.card.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                put(host, &w.buffer, &card.heap, card.bytes);
                crate::hang::moved(w.span().0, card.bytes, true);
            }
            m.set(CARD);
        }
        // The same on its way down, before the tiles were changed: it stays on the card, where every send still goes.
        LEAVING if w.written() && !m.back.load(Ordering::Relaxed) => m.set(CARD),
        LEAVING if finished(after) => {
            if !m.back.swap(true, Ordering::Relaxed) {
                put(host, &w.buffer, &m.pc, w.span().1);
                crate::hang::moved(w.span().0, w.span().1, false);
                m.after.store(mark(), Ordering::Release);
                return;
            }
            m.set(PC);
            if let Some(card) = m.card.lock().unwrap_or_else(|e| e.into_inner()).take() {
                crate::host::retire(card);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{LEAST, cooled, plan};

    #[test]
    fn the_busiest_go_up_and_only_busier_ones_take_a_place_over() {
        // Room for two: the two busiest, in order; one asked for too little stays.
        assert_eq!(plan(&[(100, 4, false), (900, 4, false), (500, 4, false), (LEAST - 1, 4, false)], 8, 6), (vec![], vec![1, 2]));
        assert_eq!(plan(&[(LEAST - 1, 4, false)], 8, 6), (vec![], vec![]));
        // No more than so many at once.
        assert_eq!(plan(&[(100, 4, false), (900, 4, false)], 8, 1), (vec![], vec![1]));
        // Full: the quietest gives way to one busier by more than a quarter, not to one just as much busier.
        assert_eq!(plan(&[(100, 4, true), (300, 4, true), (126, 4, false)], 0, 6), (vec![0], vec![2]));
        assert_eq!(plan(&[(100, 4, true), (300, 4, true), (125, 4, false)], 0, 6), (vec![], vec![]));
        // One sent up now is not taken down in the same look.
        assert_eq!(plan(&[(900, 4, false), (400, 4, false), (100, 4, true)], 0, 6), (vec![2], vec![0]));
    }

    #[test]
    fn a_window_nobody_asks_for_cools_to_nothing() {
        let mut heat = cooled(0, 10_000);
        for _ in 0..200 {
            heat = cooled(heat, 0);
        }
        assert_eq!(heat, 0);
        assert_eq!(cooled(800, 100), 800);
    }

    /// On the card, without the title: whether one buffer with an address of its own can lie in the PC's memory (which the
    /// CPU maps) and be moved to the card's and back, by its tiles alone, and what a move takes.
    #[test]
    #[ignore = "needs the card; run alone with --nocapture"]
    fn a_buffer_moves_between_the_pcs_memory_and_the_cards_behind_its_address() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        const N: u64 = 4 << 20;
        const TILES: u32 = (N / 65536) as u32;
        let device = &crate::host::host().expect("a card").device;
        let desc = |flags| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: N,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        };
        let uav = desc(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let pc = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let card = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        // SAFETY: a test's own objects, all alive until the last wait is over; the mapping is N bytes long.
        unsafe {
            let heap = |properties| {
                let mut heap: Option<ID3D12Heap> = None;
                let d = D3D12_HEAP_DESC { SizeInBytes: N, Properties: properties, Alignment: 65536, Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS };
                device.CreateHeap(&d, &mut heap).map(|()| heap.unwrap())
            };
            let (pc_heap, card_heap) = (heap(pc).expect("a heap in the PC's memory"), heap(card).expect("a heap on the card"));
            let placed = |heap: &ID3D12Heap| {
                let mut made: Option<ID3D12Resource> = None;
                device.CreatePlacedResource(heap, 0, &uav, D3D12_RESOURCE_STATE_COMMON, None, &mut made).unwrap();
                made.unwrap()
            };
            let (pc_side, card_side) = (placed(&pc_heap), placed(&card_heap));
            let mut data = std::ptr::null_mut();
            pc_side.Map(0, None, Some(&mut data)).unwrap();
            let words = std::slice::from_raw_parts_mut(data.cast::<u32>(), N as usize / 4);
            let mut one: Option<ID3D12Resource> = None;
            device.CreateReservedResource(&uav, D3D12_RESOURCE_STATE_COMMON, None, &mut one).unwrap();
            let one = one.unwrap();
            let address = one.GetGPUVirtualAddress();
            let mut back: Option<ID3D12Resource> = None;
            let read = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            device
                .CreateCommittedResource(&read, D3D12_HEAP_FLAG_NONE, &desc(D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
                .unwrap();
            let back = back.unwrap();
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let mut turn = 0;
            let mut run = |to: &ID3D12Resource, from: &ID3D12Resource| {
                alloc.Reset().unwrap();
                list.Reset(&alloc, None).unwrap();
                list.CopyBufferRegion(to, 0, from, 0, N);
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
                turn += 1;
                queue.Signal(&fence, turn).unwrap();
                let began = std::time::Instant::now();
                while fence.GetCompletedValue() < turn {
                    assert!(began.elapsed().as_secs() < 10, "the card did not finish");
                    std::thread::yield_now();
                }
                device.GetDeviceRemovedReason().expect("the device");
            };
            let map = |heap: &ID3D12Heap| {
                let began = std::time::Instant::now();
                queue.UpdateTileMappings(
                    &one, 1, None, Some(&D3D12_TILE_REGION_SIZE { NumTiles: TILES, ..Default::default() }), heap, 1, None, Some(&0), Some(&TILES),
                    D3D12_TILE_MAPPING_FLAG_NONE,
                );
                began.elapsed().as_secs_f64() * 1e3
            };
            let seen = |salt: u32| {
                let mut at = std::ptr::null_mut();
                back.Map(0, None, Some(&mut at)).unwrap();
                let got = std::slice::from_raw_parts(at.cast::<u32>(), N as usize / 4);
                let wrong = got.iter().enumerate().filter(|&(i, &v)| v != (i as u32).wrapping_mul(2_654_435_761) ^ salt).count();
                back.Unmap(0, None);
                wrong
            };
            let fill = |words: &mut [u32], salt: u32| {
                for (i, w) in words.iter_mut().enumerate() {
                    *w = (i as u32).wrapping_mul(2_654_435_761) ^ salt;
                }
            };
            fill(words, 1);
            let a = map(&pc_heap);
            run(&back, &one);
            println!("in the PC's memory: {} words wrong, mapping {a:.3} ms", seen(1));
            assert_eq!(seen(1), 0);
            // What the CPU writes is there without a copy.
            fill(words, 2);
            run(&back, &one);
            println!("written by the CPU since: {} wrong", seen(2));
            assert_eq!(seen(2), 0);
            // Moved: the bytes first, then the tiles.
            run(&card_side, &pc_side);
            let b = map(&card_heap);
            fill(words, 3);
            run(&back, &one);
            println!("on the card: {} wrong (the bytes from before the move), mapping {b:.3} ms", seen(2));
            assert_eq!(seen(2), 0);
            // And back.
            let c = map(&pc_heap);
            run(&back, &one);
            println!("back in the PC's memory: {} wrong, mapping {c:.3} ms", seen(3));
            assert_eq!(seen(3), 0);
            assert_eq!(one.GetGPUVirtualAddress(), address);
            let mut times: Vec<f64> = (0..200).map(|i| map(if i % 2 == 0 { &card_heap } else { &pc_heap })).collect();
            run(&back, &one);
            times.sort_by(f64::total_cmp);
            println!("200 moves: median {:.3} ms, longest {:.3} ms", times[100], times[199]);
        }
    }
}
