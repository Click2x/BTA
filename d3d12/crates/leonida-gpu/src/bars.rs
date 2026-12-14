//! BTA (2026-12-13): whether the title's picture has black bars above and below (its cutscenes, and the camera it
//! turns to when the player stands idle), so that the light stand-in (`crate::ambient`) can leave out its floors there.
//!
//! The bars are not in the scene the stand-in reads (the title renders the whole frame and blacks the bands out when it
//! composes the picture, measured with `LEONIDA_AMBIENT_ROWS`), so they are looked for in the picture that is presented:
//! each present copies three rows of it (4% from the top, the middle, 4% from the bottom) into a buffer the processor
//! reads some frames later. Bars: both outer rows black, the middle not. It counts once that was seen in 6 looks out of
//! the last 8, and stops after 3 s without it (cuts through black between shots), so a fade does not flip it.
//!
//! `LEONIDA_CUTSCENE_FLOORS=1` (or `LEONIDA_AB=<s>,CUTSCENE_FLOORS`) turns the looking on; off, nothing is copied.
#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Slots of copies in flight: the one read is the oldest.
const SLOTS: usize = 4;
/// Rows a look copies.
const ROWS: usize = 3;

static BARS: AtomicBool = AtomicBool::new(false);
/// The last 8 looks, a bit each (1: bars).
static SEEN: AtomicU32 = AtomicU32::new(0);
/// When bars were last seen ([`crate::host::now_ms`]).
static LAST_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// How long without bars before they count as gone.
const GONE_MS: u64 = 3000;

/// Whether the picture has had bars of late.
pub(crate) fn now() -> bool {
    BARS.load(Relaxed)
}

/// Whether presents look for bars at all.
pub(crate) fn wanted() -> bool {
    static SET: OnceLock<bool> = OnceLock::new();
    let set = *SET.get_or_init(|| crate::switch::on("LEONIDA_CUTSCENE_FLOORS"));
    #[cfg(feature = "diagnostics")]
    if !set && crate::ab::bit("CUTSCENE_FLOORS").is_some() {
        return true;
    }
    set
}

struct Rows {
    buffer: ID3D12Resource,
    mapped: usize,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    pitch: u64,
    next: usize,
    looks: usize,
}

// SAFETY: the buffer is only used under the mutex; the mapping lives as long as it.
unsafe impl Send for Rows {}

static ROWS_OF: Mutex<Option<Rows>> = Mutex::new(None);

fn four_bytes(format: DXGI_FORMAT) -> bool {
    matches!(
        format,
        DXGI_FORMAT_R8G8B8A8_UNORM
            | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
            | DXGI_FORMAT_B8G8R8A8_UNORM
            | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
            | DXGI_FORMAT_R10G10B10A2_UNORM
    )
}

/// The brightest channel of a texel, from 0 to 1.
fn brightest(format: DXGI_FORMAT, texel: u32) -> f32 {
    if format == DXGI_FORMAT_R10G10B10A2_UNORM {
        let c = [texel & 0x3ff, (texel >> 10) & 0x3ff, (texel >> 20) & 0x3ff];
        c.into_iter().max().unwrap_or(0) as f32 / 1023.0
    } else {
        let c = [texel & 0xff, (texel >> 8) & 0xff, (texel >> 16) & 0xff];
        c.into_iter().max().unwrap_or(0) as f32 / 255.0
    }
}

/// Whether three rows (top, middle, bottom) read back show bars.
fn bars_in(format: DXGI_FORMAT, top: &[u32], middle: &[u32], bottom: &[u32]) -> bool {
    let black = |row: &[u32]| row.iter().step_by(4).all(|&t| brightest(format, t) <= 3.0 / 255.0);
    let lit = middle.iter().step_by(4).filter(|&&t| brightest(format, t) > 8.0 / 255.0).count();
    black(top) && black(bottom) && lit * 4 * 20 > middle.len()
}

/// Records the copy of three rows of `texture` (in `state`) on `list`, and reads the look of some presents before.
pub(crate) fn look(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource, state: D3D12_RESOURCE_STATES) {
    if !wanted() {
        return;
    }
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || !four_bytes(desc.Format) || desc.Height < 64 {
        return;
    }
    let (width, height) = (desc.Width as u32, desc.Height);
    let mut slot = ROWS_OF.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_none_or(|r| (r.width, r.height, r.format) != (width, height, desc.Format)) {
        let pitch = (u64::from(width) * 4).next_multiple_of(512);
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let bdesc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: pitch * (SLOTS * ROWS) as u64,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        let mut at = std::ptr::null_mut();
        // SAFETY: a plain readback buffer, mapped for good.
        let ok = unsafe {
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &bdesc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made).is_ok()
                && made.as_ref().is_some_and(|b| b.Map(0, None, Some(&mut at)).is_ok())
        };
        let Some(buffer) = made.filter(|_| ok) else {
            return;
        };
        tracing::info!(width, height, format = desc.Format.0, "looking for a cutscene's black bars in the picture (LEONIDA_CUTSCENE_FLOORS)");
        *slot = Some(Rows { buffer, mapped: at as usize, width, height, format: desc.Format, pitch, next: 0, looks: 0 });
    }
    let Some(rows) = slot.as_mut() else {
        return;
    };
    // The oldest slot holds a look some presents old: read it before it is written again.
    if rows.looks >= SLOTS {
        let at = rows.mapped + (rows.next * ROWS) as usize * rows.pitch as usize;
        let n = rows.width as usize;
        // SAFETY: inside the mapped buffer; the copy into it was recorded SLOTS presents ago.
        let row = |k: usize| unsafe { std::slice::from_raw_parts((at + k * rows.pitch as usize) as *const u32, n) };
        let seen = bars_in(rows.format, row(0), row(1), row(2));
        let last = ((SEEN.load(Relaxed) << 1) | u32::from(seen)) & 0xff;
        SEEN.store(last, Relaxed);
        let now_ms = crate::host::now_ms();
        if seen {
            LAST_SEEN.store(now_ms, Relaxed);
        }
        let was = BARS.load(Relaxed);
        // On after 6 looks of 8; off only after 3 s without one (a cut through black between shots kept the bars).
        let is = if was { now_ms.saturating_sub(LAST_SEEN.load(Relaxed)) < GONE_MS } else { last.count_ones() >= 6 };
        if is != was {
            BARS.store(is, Relaxed);
            tracing::info!(bars = is, "the picture's black bars {}", if is { "came (cutscene)" } else { "went" });
        }
    }
    let ys = [height * 4 / 100, height / 2, height - 1 - height * 4 / 100];
    // SAFETY: an open list; live resources; boxes inside the texture; footprints inside the buffer.
    unsafe {
        if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
            list.ResourceBarrier(&[crate::host::transition(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        }
        for (k, &y) in ys.iter().enumerate() {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&rows.buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: (rows.next * ROWS + k) as u64 * rows.pitch,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: rows.format,
                            Width: rows.width,
                            Height: 1,
                            Depth: 1,
                            RowPitch: rows.pitch as u32,
                        },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let area = D3D12_BOX { left: 0, top: y, front: 0, right: rows.width, bottom: y + 1, back: 1 };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&area));
        }
        if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
            list.ResourceBarrier(&[crate::host::transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state)]);
        }
    }
    rows.next = (rows.next + 1) % SLOTS;
    rows.looks += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_need_black_edges_and_a_lit_middle() {
        let f = DXGI_FORMAT_R8G8B8A8_UNORM;
        let black = vec![0xff00_0000u32; 64];
        let lit = vec![0xff40_6080u32; 64];
        assert!(bars_in(f, &black, &lit, &black));
        assert!(!bars_in(f, &lit, &lit, &lit));
        assert!(!bars_in(f, &black, &black, &black), "a fade to black is not a cutscene");
        assert!(!bars_in(f, &black, &lit, &lit));
        let ten = DXGI_FORMAT_R10G10B10A2_UNORM;
        assert!(bars_in(ten, &vec![0u32; 64], &vec![0x2008_0200u32; 64], &vec![0u32; 64]));
    }
}
