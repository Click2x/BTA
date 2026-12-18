//! BTA (17 Dec 2026, diagnostics): `LEONIDA_RAIN_PROBE=1`: what the storm's volume mask holds right
//! after its face-count draws (pixel shader 29c858db8053e16c, additive into an R8 target), not at the
//! present: a capture's dump is taken at the present, and showed the mask empty in a storm.
//!
//! The mask is noted at each face-count draw; at the next draw of another pipeline its bytes are
//! copied on the same list, and three presents later the copy's non-zero bytes are counted and logged
//! (every 60th frame at most).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{D3D12_PLACED_SUBRESOURCE_FOOTPRINT, ID3D12Resource};

use crate::host::HostList;

type This = *const crate::object::Object;

const FACE_COUNT: &str = "pixel 29c858db8053e16c";

/// The mask of the face-count draws since the last copy, 0 if none.
static MASK: AtomicUsize = AtomicUsize::new(0);
/// Face-count draws since the last copy.
static DRAWS: AtomicU64 = AtomicU64::new(0);
/// The present after which the last copy was taken.
static LAST: AtomicU64 = AtomicU64::new(0);

type Pending = (u64, u64, ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT);
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_RAIN_PROBE").is_some_and(|v| v == "1"))
}

/// Before a draw of pipeline `name` into `target`.
pub(crate) fn before_draw(list: &HostList, name: &str, target: Option<usize>) {
    if name.contains(FACE_COUNT) {
        if let Some(t) = target.filter(|&t| t != 0) {
            MASK.store(t, Relaxed);
            DRAWS.fetch_add(1, Relaxed);
        }
        return;
    }
    let mask = MASK.load(Relaxed);
    if mask == 0 {
        return;
    }
    let frame = crate::queue::presented();
    if frame < LAST.load(Relaxed) + 60 {
        return;
    }
    MASK.store(0, Relaxed);
    let draws = DRAWS.swap(0, Relaxed);
    let (Some(texture), Some(host)) = (crate::resource::host_resource(mask as This), crate::host::host()) else {
        return;
    };
    const COPY_SOURCE: u32 = 0x800;
    crate::list::ensure_state(list, mask as This, COPY_SOURCE);
    if let Some((buffer, footprint)) = crate::capture::read_back(&host.device, &list.list, &texture) {
        LAST.store(frame, Relaxed);
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((frame, draws, buffer, footprint));
    }
}

/// The face-count draws' 64-byte matrix and 480-byte view block (title addresses), as the capture's text last
/// described them: compared with their host copies at the next present, after the refresh.
pub(crate) static MATRIX: AtomicU64 = AtomicU64::new(0);
pub(crate) static VIEW: AtomicU64 = AtomicU64::new(0);

fn compare(name: &str, at: u64, len: usize) {
    if at == 0 || !crate::texture::committed(at as *const u8, len) {
        return;
    }
    // SAFETY: `len` committed bytes of title memory.
    let title = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
    let copy = crate::shadow::find_any(at, len as u64).and_then(|s| s.copy_bytes(at, len));
    let differ = copy.as_ref().map(|c| c.iter().zip(title).filter(|(x, y)| x != y).count());
    tracing::warn!(name, at = format_args!("{at:#x}"), ?differ, "LEONIDA_RAIN_PROBE: host copy at the present");
}

/// At a present: copies three presents old are counted.
pub(crate) fn at_present() {
    if !on() {
        return;
    }
    if crate::queue::presented() % 30 == 0 {
        compare("matrix", MATRIX.swap(0, Relaxed), 64);
        compare("view", VIEW.swap(0, Relaxed), 480);
    }
    let now = crate::queue::presented();
    let ready: Vec<Pending> = {
        let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let (ready, wait) = p.drain(..).partition(|e| e.0 + 3 <= now);
        *p = wait;
        ready
    };
    for (frame, draws, buffer, footprint) in ready {
        let f = footprint.Footprint;
        let mut data = std::ptr::null_mut();
        // SAFETY: the copy ran (three presents ago); the mapping spans the footprint's rows.
        unsafe {
            if buffer.Map(0, None, Some(&mut data)).is_err() {
                continue;
            }
            let pitch = f.RowPitch as usize;
            let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * f.Height as usize);
            let (mut nonzero, mut max, mut sum) = (0u64, 0u8, 0u64);
            for y in 0..f.Height as usize {
                for &b in &rows[y * pitch..y * pitch + f.Width as usize] {
                    if b != 0 {
                        nonzero += 1;
                        sum += u64::from(b);
                    }
                    max = max.max(b);
                }
            }
            buffer.Unmap(0, None);
            tracing::warn!(
                frame,
                draws,
                size = ?(f.Width, f.Height, f.Format.0),
                nonzero,
                max,
                sum,
                "LEONIDA_RAIN_PROBE: the volume mask after its draws"
            );
        }
    }
}
