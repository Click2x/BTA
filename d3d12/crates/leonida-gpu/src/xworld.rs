//! BTA (17 Dec 2026): the world on Series X when the title's FidelityFX upscaler is forced
//! (`LEONIDA_X_WORLD=1`, off by default).
//!
//! On that path the upscale (ours: DLSS or the stretch) writes the 4K HDR image, and the tonemap
//! draw (pixel shader 7c649c422f6208e4) reads it and writes the world at the render size
//! (2560x1440, R10G10B10A2). On Series X the title's own upscaler pass would then take that image
//! to the 4K target it presents; forced to the FidelityFX path, the title skips that pass, so
//! nothing reads the world image and the present target keeps whatever was there (the last loading
//! screen). The interface is then blended onto that target (pixel shader a78d088fa55aa495), and the
//! title presents it as its one plane.
//!
//! Here: the tonemap's target is noted, and before the interface blend the world image is
//! stretched into the target the blend draws into, so the blend lays the interface over the world.
//! shortcut: by the two shaders' names, as this build of the title has them.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::host::HostList;

type This = *const crate::object::Object;

const TONEMAP: &str = "pixel 7c649c422f6208e4";
const INTERFACE_BLEND: &str = "pixel a78d088fa55aa495";

/// The tonemap's last target (a title resource), 0 if none yet.
static WORLD: AtomicUsize = AtomicUsize::new(0);

/// BTA (17 Dec): the ghosting on this path. After the upscale a tiled pass at the output size draws the
/// upscaled image into a scratch image (pixel shader 3c0e984537499224, only the tiles a list made on the card
/// names, some pixels left out) and a second draw copies the scratch image back over the upscaled one with the
/// same tiles (f79e8a2e8c379374). Wherever the first left a pixel out, the copy-back put that scratch pixel from
/// an older frame on screen: a see-through, blocky older view. Here the scratch image is first filled with this
/// frame's upscaled image, so a pixel left out is copied back unchanged (`LEONIDA_X_SEED=1`; off: it did not remove the ghosting, 17 Dec).
const TILE_SCRATCH: &str = "pixel 3c0e984537499224";

/// The upscale's last output (a title resource, ours to write: DLSS or the stretch), 0 if none yet.
static UPSCALED: AtomicUsize = AtomicUsize::new(0);

/// The upscale's last input (a title resource: the render-size HDR image), 0 if none yet.
static COLOUR: AtomicUsize = AtomicUsize::new(0);

/// The upscale (`crate::list::upscale_now`) wrote `output` from `colour`.
pub(crate) fn note_upscaled(output: usize, colour: usize) {
    UPSCALED.store(output, Relaxed);
    COLOUR.store(colour, Relaxed);
}

/// BTA (17 Dec): the Series X ghosting's cause. The bloom's first two passes (compute 93cbd0fbe56c13e3, the
/// large dispatch, then 84cab312955c0693) read the upscaled image texel by texel as if it were twice the size
/// of their 1280x720 output, the render size on the title's own path. With FidelityFX forced the image is the
/// output size (1.5 times the render size at quality), so they take only its top-left render-size corner, and
/// the bloom, sampled by coordinate, lays that corner over the frame 1.5 times larger: a see-through second
/// view, every edge pushed away from the top-left corner (17 Dec: measured on the laptop screen behind the hero).
/// Here, for those two passes only, the corner holds the render-size image the upscale read, and is put back
/// right after (`LEONIDA_X_BLOOM`, on with `LEONIDA_X_WORLD`; `0`: off).
const BLOOM_FIRST: &str = "compute 93cbd0fbe56c13e3";
const BLOOM_SECOND: &str = "compute 84cab312955c0693";

fn bloom_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_X_BLOOM").is_none_or(|v| v != "0"))
}

/// Before a dispatch of pipeline `name` with `groups`: the upscaled image's corner swapped for the render-size
/// image before the bloom's first pass. True if a copy was recorded.
#[cfg(windows)]
pub(crate) fn before_dispatch(list: &HostList, name: &str, groups: [u32; 3]) -> bool {
    // (The first pass's later dispatches, 23x13 and smaller, read the bloom's own levels.)
    if !bloom_on() || !name.contains(BLOOM_FIRST) || groups[0] < 64 {
        return false;
    }
    corner::swap_in(list)
}

/// After a dispatch of pipeline `name`: the upscaled image's corner put back after the bloom's second pass.
#[cfg(windows)]
pub(crate) fn after_dispatch(list: &HostList, name: &str) -> bool {
    if !bloom_on() || !name.contains(BLOOM_SECOND) {
        return false;
    }
    corner::put_back(list)
}

#[cfg(windows)]
mod corner {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    const COPY_DEST: u32 = 0x400;
    const COPY_SOURCE: u32 = 0x800;

    struct Corner {
        /// What the corner held, while the render-size image is there.
        backup: ID3D12Resource,
        size: (u32, u32),
        format: DXGI_FORMAT,
        /// Whether the backup is a copy destination now (else a copy source).
        dest: bool,
        /// The upscaled image whose corner is swapped now, 0 if none.
        swapped: usize,
    }
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Corner {}

    static CORNER: Mutex<Option<Corner>> = Mutex::new(None);

    fn at(t: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed for the call.
            pResource: unsafe { std::mem::transmute_copy(t) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        }
    }

    fn make(device: &ID3D12Device, (w, h): (u32, u32), format: DXGI_FORMAT) -> Option<ID3D12Resource> {
        let heap_props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture of ours.
        unsafe {
            device
                .CreateCommittedResource(&heap_props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut texture)
                .ok()?;
        }
        let texture = texture?;
        crate::host::name(&texture, || format!("BTA Series X bloom corner {w}x{h}"));
        Some(texture)
    }

    pub(super) fn swap_in(list: &HostList) -> bool {
        let (up, colour) = (UPSCALED.load(Relaxed), COLOUR.load(Relaxed));
        if up == 0 || colour == 0 || up == colour {
            return false;
        }
        let (Some(out), Some(from), Some(host)) =
            (crate::resource::host_resource(up as This), crate::resource::host_resource(colour as This), crate::host::host())
        else {
            return false;
        };
        // SAFETY: live resources.
        let (o, c) = unsafe { (out.GetDesc(), from.GetDesc()) };
        let (w, h) = (c.Width as u32, c.Height);
        if c.Format != o.Format || u64::from(w) > o.Width || h > o.Height || (u64::from(w), h) == (o.Width, o.Height) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    upscaled = ?(o.Width, o.Height, o.Format.0),
                    render = ?(c.Width, c.Height, c.Format.0),
                    "LEONIDA_X_BLOOM: the render-size image does not fit the upscaled one's corner; left as it is"
                )
            });
            return false;
        }
        let mut guard = CORNER.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_none_or(|k| k.size != (w, h) || k.format != o.Format) {
            *guard = make(&host.device, (w, h), o.Format)
                .map(|backup| Corner { backup, size: (w, h), format: o.Format, dest: true, swapped: 0 });
            tracing::warn!(size = ?(w, h), upscaled = ?(o.Width, o.Height), made = guard.is_some(), "LEONIDA_X_BLOOM: the bloom reads the render-size image in the upscaled one's corner");
        }
        let Some(k) = guard.as_mut() else { return false };
        let area = D3D12_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
        let l = &list.list;
        crate::list::ensure_state(list, up as This, COPY_SOURCE);
        // SAFETY: an open list; live textures of one format; the corner fits (checked above).
        unsafe {
            if !k.dest {
                l.ResourceBarrier(&[crate::host::transition(&k.backup, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
                k.dest = true;
            }
            l.CopyTextureRegion(&at(&k.backup), 0, 0, 0, &at(out), Some(&area));
        }
        crate::list::ensure_state(list, up as This, COPY_DEST);
        crate::list::ensure_state(list, colour as This, COPY_SOURCE);
        // SAFETY: as above.
        unsafe {
            l.CopyTextureRegion(&at(out), 0, 0, 0, &at(from), Some(&area));
            l.ResourceBarrier(&[crate::host::transition(&k.backup, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        }
        k.dest = false;
        k.swapped = up;
        list.keep(&k.backup);
        crate::texture::host_written(up as This);
        true
    }

    pub(super) fn put_back(list: &HostList) -> bool {
        let mut guard = CORNER.lock().unwrap_or_else(|e| e.into_inner());
        let Some(k) = guard.as_mut().filter(|k| k.swapped != 0) else { return false };
        let up = std::mem::take(&mut k.swapped);
        let Some(out) = crate::resource::host_resource(up as This) else { return false };
        crate::list::ensure_state(list, up as This, COPY_DEST);
        // SAFETY: an open list; the backup is a copy source of the corner's size and the image's format.
        unsafe { list.list.CopyTextureRegion(&at(out), 0, 0, 0, &at(&k.backup), None) };
        list.keep(&k.backup);
        crate::texture::host_written(up as This);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("LEONIDA_X_BLOOM: the upscaled image's corner put back after the bloom"));
        true
    }
}

fn seed_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_X_SEED").is_some_and(|v| v == "1"))
}

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_X_WORLD").is_some_and(|v| v == "1"))
}

/// Before a draw of pipeline `name` into `target`: notes the world image, or puts it into the
/// interface blend's target. True if a pass of ours was recorded (the caller replays its state).
pub(crate) fn before_draw(list: &HostList, name: &str, target: Option<usize>) -> bool {
    let Some(target) = target.filter(|&t| t != 0) else {
        return false;
    };
    if name.contains(TONEMAP) {
        if WORLD.swap(target, Relaxed) != target {
            tracing::info!(world = format_args!("{target:#x}"), "LEONIDA_X_WORLD: the tonemap's target");
        }
        return false;
    }
    #[cfg(windows)]
    if name.contains(TILE_SCRATCH) && seed_on() {
        return seed(list, target as This);
    }
    if !name.contains(INTERFACE_BLEND) {
        return false;
    }
    #[cfg(windows)]
    note_output(target as This);
    #[cfg(windows)]
    if full::put_under(list, target as This) {
        return true;
    }
    let world = WORLD.load(Relaxed);
    if world == 0 || world == target {
        return false;
    }
    stretch_into(list, world as This, target as This)
}

/// The interface blend's target size (width << 32 | height): the output the full-detail tonemap is drawn at.
static OUTPUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(windows)]
fn note_output(target: This) {
    if let Some(t) = crate::resource::host_resource(target) {
        // SAFETY: a live resource.
        let d = unsafe { t.GetDesc() };
        OUTPUT.store(d.Width << 32 | u64::from(d.Height), Relaxed);
    }
}

/// After a draw of pipeline `name` into `target` (its arguments as issued): the tonemap drawn again at the output
/// size into a texture of ours (`LEONIDA_X_WORLD_FULL`, on with `LEONIDA_X_WORLD`; `0`: the stretch of the
/// render-size world). True if recorded (the caller replays its state).
#[cfg(windows)]
pub(crate) fn after_draw(list: &HostList, name: &str, target: Option<usize>, args: [u32; 4]) -> bool {
    if !name.contains(TONEMAP) || !full::on() {
        return false;
    }
    let Some(target) = target.filter(|&t| t != 0) else { return false };
    full::draw(list, target as This, OUTPUT.load(Relaxed), args)
}

/// BTA (17 Dec): full detail on Series X with FidelityFX forced. The tonemap samples the upscaled image by
/// texture coordinate (its one use of the pixel position tiles a 64x64 grain texture), so the same draw at the
/// output size gives the world at full detail; that image, not the render-size one stretched, goes under the
/// interface.
#[cfg(windows)]
mod full {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    struct Full {
        texture: ID3D12Resource,
        _heap: ID3D12DescriptorHeap,
        rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
        size: (u32, u32),
        format: DXGI_FORMAT,
        /// Whether it is a render target now (else a shader resource).
        target: bool,
    }
    // SAFETY: D3D12 objects are free-threaded; the handle is an address in our heap.
    unsafe impl Send for Full {}

    static FULL: Mutex<Option<Full>> = Mutex::new(None);
    /// The frame being built when the full-size world was last drawn.
    static DRAWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

    pub(super) fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("LEONIDA_X_WORLD_FULL").is_none_or(|v| v != "0"))
    }

    fn make(device: &ID3D12Device, (w, h): (u32, u32), format: DXGI_FORMAT) -> Option<Full> {
        let heap_props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture, a heap and a view of ours.
        unsafe {
            device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut texture,
                )
                .ok()?;
            let texture = texture?;
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                    NodeMask: 0,
                })
                .ok()?;
            let rtv = heap.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&texture, None, rtv);
            crate::host::name(&texture, || format!("BTA Series X world at {w}x{h}"));
            Some(Full { texture, _heap: heap, rtv, size: (w, h), format, target: true })
        }
    }

    /// The tonemap again, at `output` (width << 32 | height), into our texture.
    pub(super) fn draw(list: &HostList, world: This, output: u64, args: [u32; 4]) -> bool {
        let (w, h) = ((output >> 32) as u32, output as u32);
        let (Some(from), Some(host)) = (crate::resource::host_resource(world), crate::host::host()) else {
            return false;
        };
        // SAFETY: a live resource.
        let d = unsafe { from.GetDesc() };
        if w == 0 || (u64::from(w) <= d.Width && h <= d.Height) {
            return false;
        }
        let mut guard = FULL.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_none_or(|f| f.size != (w, h) || f.format != d.Format) {
            *guard = make(&host.device, (w, h), d.Format);
            tracing::warn!(size = ?(w, h), format = d.Format.0, made = guard.is_some(), "LEONIDA_X_WORLD_FULL: the world drawn at the output size");
        }
        let Some(full) = guard.as_mut() else { return false };
        let l = &list.list;
        // SAFETY: an open list; our texture and view are alive.
        unsafe {
            if !full.target {
                l.ResourceBarrier(&[crate::host::transition(
                    &full.texture,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                )]);
                full.target = true;
            }
            l.OMSetRenderTargets(1, Some(&full.rtv), false, None);
            l.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: w as f32,
                Height: h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            l.RSSetScissorRects(&[RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 }]);
            l.DrawInstanced(args[0], args[1], args[2], args[3]);
        }
        list.keep(&full.texture);
        DRAWN.store(crate::queue::presented() + 1, Relaxed);
        true
    }

    /// Before the interface blend into `target`: our full-size world put there, if this frame drew it.
    pub(super) fn put_under(list: &HostList, target: This) -> bool {
        if !on() || DRAWN.load(Relaxed) != crate::queue::presented() + 1 {
            return false;
        }
        let (Some(to), Some(host)) = (crate::resource::host_resource(target), crate::host::host()) else {
            return false;
        };
        let mut guard = FULL.lock().unwrap_or_else(|e| e.into_inner());
        let Some(full) = guard.as_mut() else { return false };
        // SAFETY: an open list; our texture is alive.
        unsafe {
            if full.target {
                list.list.ResourceBarrier(&[crate::host::transition(
                    &full.texture,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                )]);
                full.target = false;
            }
        }
        const UNORDERED: u32 = 0x8;
        crate::list::ensure_state(list, target, UNORDERED);
        let done = crate::stretch::record_stretch(&host.device, &list.list, &to, &full.texture, [full.size.0, full.size.1]);
        list.keep(&full.texture);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(done, "LEONIDA_X_WORLD_FULL: the full-size world put under the interface"));
        done
    }
}

#[cfg(windows)]
fn stretch_into(list: &HostList, world: This, target: This) -> bool {
    const SHADER_READ: u32 = 0x40;
    const UNORDERED: u32 = 0x8;
    let (Some(from), Some(to), Some(host)) = (
        crate::resource::host_resource(world),
        crate::resource::host_resource(target),
        crate::host::host(),
    ) else {
        return false;
    };
    // SAFETY: a live resource.
    let d = unsafe { from.GetDesc() };
    crate::list::ensure_state(list, world, SHADER_READ);
    crate::list::ensure_state(list, target, UNORDERED);
    let done = crate::stretch::record_stretch(&host.device, &list.list, to, from, [d.Width as u32, d.Height]);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        // SAFETY: a live resource.
        let t = unsafe { to.GetDesc() };
        tracing::warn!(
            done,
            world = ?(d.Width, d.Height, d.Format.0),
            target = ?(t.Width, t.Height, t.Format.0, t.Flags.0),
            "LEONIDA_X_WORLD: the world image stretched under the interface"
        );
    });
    done
}

#[cfg(not(windows))]
fn stretch_into(_list: &HostList, _world: This, _target: This) -> bool {
    false
}

/// The tiled pass's scratch image `target` filled with this frame's upscaled image (same size and format), before
/// the pass draws into it. True if the copy was recorded.
#[cfg(windows)]
fn seed(list: &HostList, target: This) -> bool {
    const COPY_DEST: u32 = 0x400;
    const COPY_SOURCE: u32 = 0x800;
    let up = UPSCALED.load(Relaxed);
    if up == 0 || up == target as usize {
        return false;
    }
    let (Some(to), Some(from)) = (crate::resource::host_resource(target), crate::resource::host_resource(up as This)) else {
        return false;
    };
    // SAFETY: live resources.
    let (dt, df) = unsafe { (to.GetDesc(), from.GetDesc()) };
    if dt.Width != df.Width || dt.Height != df.Height || dt.Format != df.Format {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                scratch = ?(dt.Width, dt.Height, dt.Format.0),
                upscaled = ?(df.Width, df.Height, df.Format.0),
                "LEONIDA_X_SEED: the tiled pass's scratch image is not like the upscaled one; left as it is"
            )
        });
        return false;
    }
    crate::list::ensure_state(list, target, COPY_DEST);
    crate::list::ensure_state(list, up as This, COPY_SOURCE);
    // SAFETY: an open list and live textures of one size and format.
    unsafe { list.list.CopyResource(to, from) };
    crate::texture::host_written(target);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::warn!(size = ?(dt.Width, dt.Height), "LEONIDA_X_SEED: the tiled pass's scratch image filled with this frame's upscale"));
    true
}
