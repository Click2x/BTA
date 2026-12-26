//! What the card was at when it stopped (`LEONIDA_HANG_TRACE=1`, off by default).
//!
//! A card that hangs takes the PC down before Windows reports a removed device, so nothing that waits for that report
//! ever speaks. This keeps two words per draw and dispatch that the CARD writes, one when it takes the command up and
//! one when it is done with it, in memory the CPU reads; and a thread of its own that sees the queue stand still and
//! writes to a file at once, through every cache, what was begun and not finished. Windows gives a command two seconds.
//!
//! The file: `LEONIDA_HANG_FILE`, else `leonida-hang.txt` in the working folder. It is opened at the start, so that
//! nothing has to be opened while the PC is going down.

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

/// Commands kept: some thirty frames of the heaviest streets.
const SLOTS: usize = 1 << 18;
/// How long the queue may stand still before the first report.
const FIRST: Duration = Duration::from_millis(600);
/// How often it is looked at.
const LOOK: Duration = Duration::from_millis(50);

/// A command as it was recorded.
#[derive(Clone, Copy)]
struct Noted {
    id: u32,
    list: usize,
    kind: Kind,
    size: [u32; 3],
    /// The program's hash or the pipeline's name, cut to what fits.
    name: [u8; 40],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Draw,
    Indexed,
    Mesh,
    Dispatch,
    Indirect,
}

struct Trace {
    /// The buffer the card writes: per slot the number of the command begun, then of the command done.
    _buffer: ID3D12Resource,
    va: u64,
    marks: usize,
    noted: Vec<Mutex<Option<Noted>>>,
    file: Mutex<std::fs::File>,
}

// SAFETY: a buffer kept for good, a mapping read at whole words, and locks.
unsafe impl Send for Trace {}
// SAFETY: as above.
unsafe impl Sync for Trace {}

static NEXT: AtomicU32 = AtomicU32::new(0);
static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
/// The last tile changes: when (microseconds), the window's address, its bytes, and 1 for up to the card.
static MOVES: Mutex<std::collections::VecDeque<(u64, u64, u64, bool)>> = Mutex::new(std::collections::VecDeque::new());
static MOVED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("LEONIDA_HANG_TRACE"))
}

fn trace() -> Option<&'static Trace> {
    if !on() {
        return None;
    }
    TRACE
        .get_or_init(|| {
            let host = crate::host::host()?;
            match make(host) {
                Ok(t) => {
                    tracing::info!("hang trace on: the card marks every draw and dispatch (LEONIDA_HANG_TRACE)");
                    Some(t)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "no hang trace");
                    None
                }
            }
        })
        .as_ref()
}

fn make(host: &crate::host::Host) -> Result<Trace, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const WRITE_THROUGH: u32 = 0x8000_0000;
    let path = std::env::var_os("LEONIDA_HANG_FILE").unwrap_or_else(|| "leonida-hang.txt".into());
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(WRITE_THROUGH)
        .open(&path)
        .map_err(|e| format!("{}: {e}", std::path::Path::new(&path).display()))?;
    let buffer = host.read_back_buffer((SLOTS * 8) as u64).ok_or("no read-back buffer")?;
    let mut data = std::ptr::null_mut();
    // SAFETY: a read-back buffer of ours, mapped for good and cleared before the card knows it.
    let va = unsafe {
        buffer.Map(0, None, Some(&mut data)).map_err(|e| e.to_string())?;
        std::ptr::write_bytes(data.cast::<u8>(), 0, SLOTS * 8);
        buffer.GetGPUVirtualAddress()
    };
    Ok(Trace {
        _buffer: buffer,
        va,
        marks: data as usize,
        noted: (0..SLOTS).map(|_| Mutex::new(None)).collect(),
        file: Mutex::new(file),
    })
}

/// Before a command is recorded into `list`: the card notes that it takes it up. The number to give to [`end`].
pub(crate) fn begin(list: &ID3D12GraphicsCommandList, kind: Kind, size: [u32; 3], name: &str) -> Option<u32> {
    let trace = trace()?;
    let id = NEXT.fetch_add(1, Relaxed).wrapping_add(1);
    let mut kept = [0u8; 40];
    let n = name.len().min(kept.len());
    kept[..n].copy_from_slice(&name.as_bytes()[..n]);
    let slot = id as usize % SLOTS;
    *trace.noted[slot].lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Noted { id, list: list.as_raw() as usize, kind, size, name: kept });
    mark(trace, list, slot * 2, id, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_IN);
    Some(id)
}

/// After it: the card notes that it is done with it.
pub(crate) fn end(list: &ID3D12GraphicsCommandList, id: Option<u32>) {
    let (Some(id), Some(trace)) = (id, trace()) else { return };
    mark(trace, list, id as usize % SLOTS * 2 + 1, id, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT);
}

fn mark(trace: &Trace, list: &ID3D12GraphicsCommandList, word: usize, id: u32, mode: D3D12_WRITEBUFFERIMMEDIATE_MODE) {
    let Ok(list) = list.cast::<ID3D12GraphicsCommandList2>() else { return };
    let to = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: trace.va + word as u64 * 4, Value: id };
    // SAFETY: an open list; one word inside a buffer kept for good, in the state such writes need.
    unsafe { list.WriteBufferImmediate(1, &to, Some(&mode)) };
}

/// A window's tiles were changed (`crate::hot`).
pub(crate) fn moved(va: u64, bytes: u64, up: bool) {
    if !on() {
        return;
    }
    MOVED.fetch_add(1, Relaxed);
    let mut moves = MOVES.lock().unwrap_or_else(|e| e.into_inner());
    if moves.len() >= 64 {
        moves.pop_front();
    }
    moves.push_back((crate::host::now_us(), va, bytes, up));
}

/// The commands the card has begun and not finished, oldest first, and the newest one it finished.
fn standing(notes: impl Iterator<Item = (Noted, u32, u32)>) -> (Vec<Noted>, Option<Noted>) {
    let (mut open, mut last) = (Vec::new(), None::<Noted>);
    for (noted, begun, done) in notes {
        if done == noted.id {
            if last.is_none_or(|l| noted.id.wrapping_sub(l.id) as i32 > 0) {
                last = Some(noted);
            }
        } else if begun == noted.id {
            open.push(noted);
        }
    }
    open.sort_by_key(|n| n.id);
    (open, last)
}

fn said(n: &Noted) -> String {
    let name = String::from_utf8_lossy(&n.name);
    format!("#{} list {:x} {:?} {:?} {}", n.id, n.list, n.kind, n.size, name.trim_end_matches('\0'))
}

fn report(trace: &Trace, stood: Duration, sent: u64, reached: u64) -> String {
    let read = |word: usize| {
        // SAFETY: inside the mapping; the card writes whole words.
        unsafe { (trace.marks as *const u32).add(word).read_volatile() }
    };
    // Never waits for a lock: whoever holds one may be the thread that stands.
    let notes = trace.noted.iter().enumerate().filter_map(|(slot, n)| {
        let noted = (*n.try_lock().ok()?)?;
        Some((noted, read(slot * 2), read(slot * 2 + 1)))
    });
    let (open, last) = standing(notes);
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    let mut text = format!(
        "\n=== {at:.3} the card stands still for {} ms: signal {reached} reached of {sent} sent; {} commands begun and not done; {}\n",
        stood.as_millis(),
        open.len(),
        crate::host::submitting_now(),
    );
    let _ = writeln!(text, "newest finished: {}", last.as_ref().map_or("none".into(), said));
    for n in open.iter().take(40) {
        let _ = writeln!(text, "  open {}", said(n));
    }
    if let Ok(moves) = MOVES.try_lock() {
        let now = crate::host::now_us();
        let _ = writeln!(text, "tile changes so far {}; the last:", MOVED.load(Relaxed));
        for (when, va, bytes, up) in moves.iter().rev().take(16) {
            let ms = now.saturating_sub(*when) as f64 / 1e3;
            let _ = writeln!(text, "  {ms:.1} ms ago {va:x}+{bytes:x} {}", if *up { "to the card" } else { "to the PC's memory" });
        }
    }
    text
}

/// The thread that watches: `progress` says how many signals were sent behind lists and how many the card reached.
/// Started once, with the card's clock.
pub(crate) fn watch(progress: impl Fn() -> (u64, u64) + Send + 'static) {
    if !on() {
        return;
    }
    let spawned = std::thread::Builder::new().name("leonida-hang-watch".into()).spawn(move || {
        let (mut seen, mut since, mut told) = (0, Instant::now(), 0u32);
        loop {
            std::thread::sleep(LOOK);
            let (sent, reached) = progress();
            if reached != seen || reached >= sent {
                if told > 0 {
                    say(&format!("=== the card went on after {} ms\n", since.elapsed().as_millis()));
                }
                (seen, since, told) = (reached, Instant::now(), 0);
                continue;
            }
            // At 0.6, 1.2, 2.4 and 4.8 s.
            let stood = since.elapsed();
            if told < 4 && stood >= FIRST * (1 << told) {
                told += 1;
                if let Some(trace) = trace() {
                    say(&report(trace, stood, sent, reached));
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "no thread for the hang trace");
    }
}

/// Into the file, and on the disk before this returns.
fn say(text: &str) {
    let Some(trace) = trace() else { return };
    let mut file = trace.file.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()) {
        tracing::warn!(error = %e, "the hang trace could not be written");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noted(id: u32) -> Noted {
        Noted { id, list: 1, kind: Kind::Dispatch, size: [1, 1, 1], name: [0; 40] }
    }

    #[test]
    fn begun_and_not_done_stands_and_the_rest_does_not() {
        // 5 and 6 done, 7 begun, 8 never reached, 9 begun; 4's words are of an older command in its place.
        let all = [(noted(9), 9, 1), (noted(5), 5, 5), (noted(7), 7, 3), (noted(6), 6, 6), (noted(8), 2, 2), (noted(4), 1, 1)];
        let (open, last) = standing(all.into_iter());
        assert_eq!(open.iter().map(|n| n.id).collect::<Vec<_>>(), [7, 9]);
        assert_eq!(last.unwrap().id, 6);
    }

    /// The marks as a device writes them, and the report made of them. On the software adapter, by itself:
    /// `LEONIDA_D3D12_WARP=1 LEONIDA_HANG_TRACE=1 LEONIDA_HANG_FILE=... cargo test ... -- --ignored the_marks_of_a_device`.
    #[test]
    #[ignore = "needs LEONIDA_HANG_TRACE=1; meant for the software adapter"]
    fn the_marks_of_a_device_say_what_was_begun_and_not_done() {
        assert!(on(), "LEONIDA_HANG_TRACE=1");
        let host = crate::host::host().expect("a device");
        // SAFETY: plain objects of the test's own, kept until the queue is done.
        unsafe {
            let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            let done = begin(&list, Kind::Dispatch, [1, 2, 3], "done0001");
            end(&list, done);
            let open = begin(&list, Kind::Draw, [6, 1, 0], "open0001");
            assert!(done.is_some() && open.is_some());
            list.Close().unwrap();
            // Recorded and never sent: neither begun nor done.
            let other: ID3D12GraphicsCommandList =
                host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            begin(&other, Kind::Draw, [9, 9, 9], "unsent01");
            host.queue().ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            host.queue().Signal(&fence, 1).unwrap();
            let started = Instant::now();
            while fence.GetCompletedValue() < 1 {
                assert!(started.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        moved(0x1000, 0x40_0000, true);
        let text = report(trace().unwrap(), Duration::from_millis(600), 8, 7);
        say(&text);
        assert!(text.contains("1 commands begun and not done") && text.contains("Draw [6, 1, 0] open0001"), "{text}");
        assert!(text.contains("Dispatch [1, 2, 3] done0001") && !text.contains("unsent01"), "{text}");
        assert!(text.contains("tile changes so far 1") && text.contains("to the card"), "{text}");
    }

    #[test]
    fn the_newest_finished_is_right_over_the_counters_end() {
        let all = [(noted(u32::MAX), u32::MAX, u32::MAX), (noted(2), 2, 2)];
        assert_eq!(standing(all.into_iter()).1.unwrap().id, 2);
    }
}
