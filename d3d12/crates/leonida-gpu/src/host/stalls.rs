//! How long the card's drawing queue stands at its waits on other fences (`LEONIDA_QUEUE_STALLS=1`,
//! diagnostics; off by default): the heap feed's copy queue ([`Kind::Fed`]) and the gate
//! ([`Kind::Gate`]). The card clock counts such a stand as busy (work of ours is queued), and the
//! per-command timer does not see it, so it is the part of "busy" no command explains.
//!
//! Before each such wait the drawing queue signals a fence of ours; a thread notes when the card
//! reached that signal and when the fence waited for reached its value. The time between them, if
//! the second came later, is how long the queue stood (to the watcher's wake-up, tens of
//! microseconds).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Fence, D3D12_FENCE_FLAG_NONE};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

/// What the queue waits for.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Fed = 0,
    Gate = 1,
}

/// Per kind: waits, waits that stood, microseconds stood.
static STOOD: [[AtomicU64; 3]; 2] = [const { [const { AtomicU64::new(0) }; 3] }; 2];

struct Watch {
    mark: ID3D12Fence,
    next: AtomicU64,
    line: Mutex<std::sync::mpsc::Sender<(u64, ID3D12Fence, u64, Kind)>>,
}

// SAFETY: fences are free-threaded; the sender is behind a lock.
unsafe impl Send for Watch {}
// SAFETY: as above.
unsafe impl Sync for Watch {}

static WATCH: OnceLock<Option<Watch>> = OnceLock::new();

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_QUEUE_STALLS").is_some_and(|v| v == "1"))
}

fn watch() -> Option<&'static Watch> {
    if !on() {
        return None;
    }
    WATCH
        .get_or_init(|| {
            let host = crate::host::host()?;
            // SAFETY: a plain fence of ours.
            let mark: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
            let (tx, rx) = std::sync::mpsc::channel::<(u64, ID3D12Fence, u64, Kind)>();
            let seen = mark.clone();
            struct Moved(ID3D12Fence);
            // SAFETY: as above.
            unsafe impl Send for Moved {}
            let seen = Moved(seen);
            std::thread::Builder::new()
                .name("leonida-queue-stalls".into())
                .spawn(move || {
                    let seen = seen;
                    // SAFETY: plain events of our own.
                    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
                        return;
                    };
                    let wait = |fence: &ID3D12Fence, value: u64, event: HANDLE| {
                        // SAFETY: live fence and event.
                        unsafe {
                            if fence.GetCompletedValue() < value && fence.SetEventOnCompletion(value, event).is_ok() {
                                WaitForSingleObject(event, INFINITE);
                            }
                        }
                    };
                    while let Ok((v, waited, value, kind)) = rx.recv() {
                        wait(&seen.0, v, event);
                        let reached = std::time::Instant::now();
                        // SAFETY: a live fence.
                        let done_already = unsafe { waited.GetCompletedValue() } >= value;
                        let k = kind as usize;
                        STOOD[k][0].fetch_add(1, Relaxed);
                        if !done_already {
                            wait(&waited, value, event);
                            STOOD[k][1].fetch_add(1, Relaxed);
                            STOOD[k][2].fetch_add(reached.elapsed().as_micros() as u64, Relaxed);
                        }
                    }
                })
                .ok()?;
            tracing::info!("queue stalls measured (LEONIDA_QUEUE_STALLS=1)");
            Some(Watch { mark, next: AtomicU64::new(0), line: Mutex::new(tx) })
        })
        .as_ref()
}

/// Right before `queue` is told to wait for `fence` to reach `value`: marks the point.
pub(crate) fn before_wait(queue: &ID3D12CommandQueue, fence: &ID3D12Fence, value: u64, kind: Kind) {
    let Some(w) = watch() else {
        return;
    };
    let v = w.next.fetch_add(1, Relaxed) + 1;
    // SAFETY: our fence on a live queue.
    if unsafe { queue.Signal(&w.mark, v) }.is_err() {
        return;
    }
    let _ = w.line.lock().unwrap_or_else(|e| e.into_inner()).send((v, fence.clone(), value, kind));
}

/// For the frame-rate line.
pub(crate) fn report(frames: f64) {
    if !on() || frames <= 0.0 {
        return;
    }
    let take = |a: &AtomicU64| a.swap(0, Relaxed) as f64;
    let [fed, gate] = [0, 1].map(|k| (take(&STOOD[k][0]) / frames, take(&STOOD[k][1]) / frames, take(&STOOD[k][2]) / 1000.0 / frames));
    tracing::info!(
        "the drawing queue stood per frame (LEONIDA_QUEUE_STALLS): at the fed heap's copies {:.2} ms ({:.1} of {:.1} waits); at the gate {:.2} ms ({:.1} of {:.1} waits)",
        fed.2, fed.1, fed.0, gate.2, gate.1, gate.0
    );
}
