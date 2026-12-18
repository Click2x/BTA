//! Opt-in compatibility hooks for known title builds.
//!
//! LOCAL: copied from vitutu1/leonida-perf crates/leonida-loader/src/hooks.rs, which ported it from
//! ZigZagBoi1/ScarlettPort (`runtime/victory`, GPL-3.0-or-later).
//! Only per-build offsets and short byte signatures live here (asset policy:
//! nothing of the title itself). Every hook checks the build's hash and the
//! exact bytes it replaces, and does nothing otherwise.

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// First 16 hex digits of the BLAKE3 of the Series X 1.0.2.1 executable.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// Whether `hash` is the 1.0.2.1 executable's.
pub(crate) fn is_build_1_0_2_1(hash: &blake3::Hash) -> bool {
    hash.to_hex().starts_with(BUILD_1_0_2_1)
}

/// Environment variable for the watchdog hook: on unless `0`.
pub(crate) const NO_WATCHDOG_ENV: &str = "LEONIDA_NO_WATCHDOG";

/// Whether the watchdog hook applies, given [`NO_WATCHDOG_ENV`]'s value: always but for `0`, which leaves the
/// title's watchdog alone. Leonida: on by default, as trustno1-coder/VIctory-NVIDIA aee4c45a (through
/// KyleS98/VIctory-Neo b686df1, GPL-3.0) quiets the title's watchdog by default: a stall of the title's main thread
/// past 30 s (a long load, the driver compiling) is then not ended as a crash. Those ports set the watchdog's own
/// quit flag twice a second; the patches here (checked against the build and their bytes) skip its fault instead.
pub(crate) fn watchdog_disarmed(switch: Option<&str>) -> bool {
    switch.is_none_or(|value| value.trim() != "0")
}

/// One code patch: `rva` must hold exactly `expect` before `new` is written.
pub(crate) struct Patch<'a> {
    pub(crate) what: &'static str,
    pub(crate) rva: usize,
    pub(crate) expect: &'a [u8],
    pub(crate) new: &'a [u8],
}

/// The title's watchdog thread ends the process on purpose when its main
/// thread has not advanced for about 30 one-second ticks. Two places do it:
/// the handler it calls (`mov dword ptr [0], imm32`) and, when the handler
/// returns or is unset, a fallback right after the call (`mov dword ptr [0],
/// 0; int3`). Jumping over the whole block returns the loop to its normal
/// path; the first patch makes the handler harmless if something else calls it.
const WATCHDOG: &[Patch<'static>] = &[
    Patch {
        what: "watchdog: skip the call and the fallback fault",
        rva: 0x2215c27,
        // mov rax, [rip + disp32] (the handler pointer)
        expect: &[0x48, 0x8B, 0x05, 0x1A, 0x07, 0xFA, 0x04],
        // jmp +0x18 (to the loop's normal continuation), then NOPs
        new: &[0xEB, 0x18, 0x90, 0x90, 0x90, 0x90, 0x90],
    },
    Patch {
        what: "watchdog: handler's deliberate fault",
        rva: 0x23cf683,
        expect: &[0xC7, 0x04, 0x25, 0, 0, 0, 0, 0x21, 0xD4, 0x8B, 0x4D],
        // an eleven-byte NOP
        new: &[0x66, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0, 0, 0, 0, 0],
    },
];

/// Applies the watchdog patches whose bytes match. Returns how many applied.
///
/// # Safety
/// `base` is the mapped image whose original BLAKE3 is `hash`, and no title
/// code is running yet.
pub(crate) unsafe fn disarm_watchdog(base: usize, hash: &blake3::Hash) -> usize {
    if !hash.to_hex().starts_with(BUILD_1_0_2_1) {
        return 0;
    }
    WATCHDOG
        .iter()
        // SAFETY: forwarded from this function's contract.
        .filter(|p| unsafe { apply(base, p) })
        .count()
}

/// Environment variable that pins the title's internal render scale
/// (`0.2..=1.0` of the output size). Testing lever, off by default.
pub(crate) const RENDER_SCALE_ENV: &str = "LEONIDA_RENDER_SCALE";
/// Environment variable that makes the title use its own temporal upscaler
/// on every console profile (Series S otherwise picks FSR).
pub(crate) const OWN_UPSCALER_ENV: &str = "LEONIDA_OWN_UPSCALER";
/// Leonida: environment variable for the title's own dynamic resolution (`0.2..=1.0` of the output size). The own
/// upscaler takes the larger of a minimum (2/3 as shipped) and the scale the title picks frame by frame;
/// [`RENDER_SCALE_ENV`] pins both to one value. This sets the minimum alone and leaves the title's choice above it,
/// so the title can render less in a heavy scene, as the console does (0.75 with a 2560x1440 output: 1080 to 1440
/// lines). A valid [`RENDER_SCALE_ENV`] wins over it.
pub(crate) const RENDER_SCALE_MIN_ENV: &str = "LEONIDA_RENDER_SCALE_MIN";

/// Leonida: environment variable that tops the title's output modes at 2560x1440 (Series X: the 3840x2160 row
/// of its mode table becomes 2560x1440, so it never finds a 4K mode and presents 1440p): [`OUTPUT_ENV`] with
/// `2560x1440`.
pub(crate) const OUTPUT_1440_ENV: &str = "LEONIDA_OUTPUT_1440";

/// Leonida: environment variable that sets the size of the title's largest output mode, `WIDTHxHEIGHT` (Series X:
/// `2560x1440`, or a wide one such as `5040x2160` or `3440x1440`). EXPERIMENTAL, not run yet: three places change
/// together ([`output_patches`], after VIctory's native 1440p profile as `runtime/src/display_profile.h` records
/// it). Alone, the mode row made the title stop at its own check at rva 0x247af2d a second after its window came
/// up (2026-11-27 runs, render scale 0.75 and 1.0 alike): what is left of the memory reserved for its scanout
/// buffers has to be under 2 MiB once they are made (`int3` when over), and the reservation was still the one for
/// 3840x2160.
pub(crate) const OUTPUT_ENV: &str = "LEONIDA_OUTPUT";

/// The title's table of output modes in `.rdata` (width, height, refresh, 1 per row: 720p, 936p, 1080p, 1440p,
/// 2160p, all 60 Hz): its last row, 3840x2160. The code that builds the mode list copies the rows, and the two
/// checks for a 4K output look 3840x2160 up in that list.
const OUTPUT_ROW: usize = 0x615c100;
/// `mov ecx, 0x4000000`: the bytes reserved for the scanout buffers off Series S (Series S takes another
/// immediate, by the `cmovne` after it).
const SCANOUT_RESERVATION: usize = 0x247ad4a;
/// `vmovsd xmm1, [rip + disp32]`: the Settings screen's viewport, read from a 3840x2160 pair of its own in `.data`.
const SETTINGS_VIEWPORT: usize = 0x58048d4;
/// `vmovss xmm0, [rip + disp32]` and `vmovss xmm1, [rip + disp32]`: the title's fallback screen size, a 3840.0 /
/// 2160.0 float pair in `.rdata`, taken when the rectangle it asks for (rva 0x4f21e60) comes back empty, as it does
/// here. Left at 3840x2160 with another output, it put the map cursor at a third of the screen and stretched the
/// pause menu (owner, 16 Dec). Same-length fix: convert the patched mode row's integers instead
/// (`vcvtsi2ss xmm0, xmm0, dword [rip + row]`, then `xmm1` from `row + 4`); neither touches the flags the jumps after
/// them read.
const FALLBACK_WIDTH: usize = 0x22b18e1;
const FALLBACK_HEIGHT: usize = 0x22b18f7;

/// The size [`OUTPUT_ENV`] asks for, if it is one the mode table can hold: even, 1280x720 to 7680x4320.
fn parse_output(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.trim().split_once(['x', 'X'])?;
    let (w, h): (u32, u32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    ((1280..=7680).contains(&w) && (720..=4320).contains(&h) && w % 2 == 0 && h % 2 == 0).then_some((w, h))
}

/// The bytes the title reserves for its two scanout buffers of `width` x `height`: RGBA8 in the console's 64 KiB
/// tiling (128x128 texels a tile), together rounded up to 2 MiB. 0x4000000 for 3840x2160, the title's own figure.
fn scanout_pool_bytes(width: u32, height: u32) -> u32 {
    const TWO_MIB: u64 = 2 << 20;
    let tiles = u64::from(width.div_ceil(128)) * u64::from(height.div_ceil(128));
    ((tiles * 65536 * 2).div_ceil(TWO_MIB) * TWO_MIB) as u32
}

/// The patches for an output of `width` x `height` in place of 3840x2160: the mode row, the scanout
/// reservation that fits it, and the Settings viewport pointed at the mode row (it reads a pair of its own
/// otherwise). All three or none ([`apply_all`]).
fn output_patches(width: u32, height: u32) -> Vec<OwnedPatch> {
    let pair = |w: u32, h: u32| [w.to_le_bytes(), h.to_le_bytes()].concat();
    let reservation = |bytes: u32| [&[0xB9][..], &bytes.to_le_bytes()].concat();
    let viewport = (OUTPUT_ROW as i64 - (SETTINGS_VIEWPORT as i64 + 8)) as i32;
    // rip-relative displacement from an 8-byte instruction at `at` to the mode row's width (+0) or height (+4).
    let to_row = |at: usize, plus: i64| (OUTPUT_ROW as i64 + plus - (at as i64 + 8)) as i32;
    vec![
        OwnedPatch {
            what: "output: the 3840x2160 mode row",
            rva: OUTPUT_ROW,
            expect: pair(3840, 2160),
            new: pair(width, height),
        },
        OwnedPatch {
            what: "output: the scanout buffers' reservation",
            rva: SCANOUT_RESERVATION,
            expect: reservation(scanout_pool_bytes(3840, 2160)),
            new: reservation(scanout_pool_bytes(width, height)),
        },
        OwnedPatch {
            what: "output: the Settings screen's viewport",
            rva: SETTINGS_VIEWPORT,
            expect: vec![0xC5, 0xFB, 0x10, 0x0D, 0x10, 0xF0, 0x13, 0x05],
            new: [&[0xC5, 0xFB, 0x10, 0x0D][..], &viewport.to_le_bytes()].concat(),
        },
        OwnedPatch {
            what: "output: the fallback screen width",
            rva: FALLBACK_WIDTH,
            expect: vec![0xC5, 0xFA, 0x10, 0x05, 0x03, 0x8B, 0xEA, 0x03],
            new: [&[0xC5, 0xFA, 0x2A, 0x05][..], &to_row(FALLBACK_WIDTH, 0).to_le_bytes()].concat(),
        },
        OwnedPatch {
            what: "output: the fallback screen height",
            rva: FALLBACK_HEIGHT,
            expect: vec![0xC5, 0xFA, 0x10, 0x0D, 0xF1, 0x8A, 0xEA, 0x03],
            new: [&[0xC5, 0xF2, 0x2A, 0x0D][..], &to_row(FALLBACK_HEIGHT, 4).to_le_bytes()].concat(),
        },
    ]
}

/// Leonida: on unless `0` (default on since 16 Dec, owner). Lays the title's menus and HUD out at their designed (3840x2160) proportions on the
/// [`OUTPUT_ENV`] size and fixes the pause map to match ([`crate::hudscale`], ported from VODKA, GPL-3.0). Owner,
/// 16 Dec: at 2560x1440 the button hints came out 1.5x. Only with [`OUTPUT_ENV`]; takes the place of [`UI_4K_ENV`].
pub(crate) const HUD_SCALE_ENV: &str = "LEONIDA_HUD_SCALE";

/// BTA (17 Dec, TEST, off unless set): `LEONIDA_RT_QUALITY=<gi>,<reflections>,<bvh>` (each 0 low .. 3 ultra, or `-`
/// to keep the title's): at the entry of `frame_settings_mgr_apply(manager, block, flag)` the three fields are written
/// into the block the title is about to make current (offsets 0x4a8, 0x4c4, 0x4f8 of the 0x6F8-byte block, from VODKA
/// `larp-game/src/settings.rs`, GPL-3.0, where they are marked untested; VODKA notes a crash after changing
/// reflections during play, so here they are only written as the title applies its settings). To measure what each
/// costs; not a player setting.
pub(crate) const RT_QUALITY_ENV: &str = "LEONIDA_RT_QUALITY";

/// See [`RT_QUALITY_ENV`]. Returns 1 if the entry was hooked.
///
/// # Safety
/// As `disarm_watchdog`.
unsafe fn rt_quality(base: usize, text: &str) -> usize {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    const APPLY: usize = 0x1D70C40;
    const ENTRY: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55]; // push r15; push r14; push r13
    const FIELDS: [u32; 3] = [0x4a8, 0x4c4, 0x4f8];
    // Either three values (global illumination, reflections, structures) or `offset:value` pairs (hex offset in the
    // 0x6F8-byte block, 4-byte aligned, value 0-3; e.g. 4b4:3,4a8:0 for lighting and global illumination).
    let pairs: Vec<(u32, u32)> = if text.contains(':') {
        text.split(',')
            .filter_map(|p| {
                let (o, v) = p.split_once(':')?;
                let o = u32::from_str_radix(o.trim().trim_start_matches("0x"), 16).ok()?;
                let v = v.trim().parse::<u32>().ok().filter(|&n| n <= 3)?;
                (o % 4 == 0 && (0x460..0x6f8).contains(&o)).then_some((o, v))
            })
            .collect()
    } else {
        let values: Vec<Option<u32>> = text.split(',').map(|v| v.trim().parse::<u32>().ok().filter(|&n| n <= 3)).collect();
        if values.len() != 3 {
            vec![]
        } else {
            FIELDS.iter().zip(&values).filter_map(|(f, v)| v.map(|v| (*f, v))).collect()
        }
    };
    if pairs.is_empty() {
        tracing::warn!(text, "{RT_QUALITY_ENV} wants three values 0-3 or -, e.g. 3,1,-, or offset:value pairs, e.g. 4b4:3");
        return 0;
    }
    // SAFETY: inside the mapped image; only read here.
    let now = unsafe { std::slice::from_raw_parts((base + APPLY) as *const u8, ENTRY.len()) };
    if now != ENTRY {
        tracing::warn!(?now, "{RT_QUALITY_ENV}: the settings apply entry is not the expected bytes; nothing patched");
        return 0;
    }
    // SAFETY: the PE header of the mapped image.
    let size = unsafe {
        let pe = *((base + 0x3c) as *const u32) as usize;
        *((base + pe + 0x50) as *const u32) as usize
    };
    let start = (base + size + 0xffff) & !0xffff;
    let Some(mem) = (0..0x4000).find_map(|i| {
        let at = start + (0x4000 + i) * 0x10000;
        // SAFETY: asks for a free range; nothing is written yet.
        let p = unsafe { VirtualAlloc(at as *const _, 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
        (!p.is_null()).then_some(p as usize)
    }) else {
        tracing::warn!("{RT_QUALITY_ENV}: no memory near the title; nothing patched");
        return 0;
    };
    let mut cave = Vec::new();
    for (field, v) in &pairs {
        // mov dword [rdx + field], v
        cave.extend([0xc7, 0x82]);
        cave.extend(field.to_le_bytes());
        cave.extend(v.to_le_bytes());
    }
    cave.extend(ENTRY);
    let back = base + APPLY + ENTRY.len();
    cave.push(0xe9);
    let next = mem + cave.len() + 4;
    cave.extend(((back as i64 - next as i64) as i32).to_le_bytes());
    // SAFETY: the block just made, executable and writable, larger than the stub.
    unsafe { std::ptr::copy_nonoverlapping(cave.as_ptr(), mem as *mut u8, cave.len()) };
    let mut jump = vec![0xe9];
    jump.extend(((mem as i64 - (base + APPLY + 5) as i64) as i32).to_le_bytes());
    jump.push(0x90);
    let p = Patch { what: "RT quality fields at settings apply (BTA test)", rva: APPLY, expect: &ENTRY, new: &jump };
    // SAFETY: forwarded from this function's contract.
    let done = unsafe { apply(base, &p) };
    tracing::warn!(text, done, "{RT_QUALITY_ENV}: global illumination, reflections, ray-tracing structures written at each settings apply");
    usize::from(done)
}

/// Writes [`crate::hudscale::plan`] for an output of `width` x `height`: all of it, or (any bytes not the expected
/// ones) none. Returns how many patches were written.
///
/// # Safety
/// As `disarm_watchdog`.
unsafe fn hud_scale(base: usize, width: u32, height: u32) -> usize {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    // SAFETY: the PE header of the mapped image.
    let size = unsafe {
        let pe = *((base + 0x3c) as *const u32) as usize;
        *((base + pe + 0x50) as *const u32) as usize
    };
    // Fresh executable bytes just above the image, in rel32 reach (VODKA's alloc_near).
    let start = (base + size + 0xffff) & !0xffff;
    let Some(mem) = (0..0x4000).find_map(|i| {
        let at = start + i * 0x10000;
        // SAFETY: asks for a free range; nothing is written yet.
        let p = unsafe {
            VirtualAlloc(at as *const _, crate::hudscale::HUD_MEM, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE)
        };
        (!p.is_null()).then_some(p as usize)
    }) else {
        tracing::warn!("{HUD_SCALE_ENV}: no memory near the title for the HUD stubs; nothing patched");
        return 0;
    };
    // 17 Dec (owner watching at 2560x1440): `u`, VODKA's UI composite projection and pixel size, put the opening
    // cinematic off; without it the start screen, HUD, pause map and Settings are right. Left out by default.
    let parts = std::env::var("LEONIDA_HUD_PARTS").unwrap_or_else(|_| "lfm".to_owned());
    let plan = crate::hudscale::plan(width, height, mem - base, &parts);
    for (rva, expect, new) in &plan {
        // SAFETY: inside the mapped image or the block just made; only read here.
        let now = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expect.len()) };
        if now != &expect[..] || new.len() != expect.len() {
            tracing::warn!(rva = format_args!("{rva:#x}"), "{HUD_SCALE_ENV}: the bytes are not the expected ones; nothing patched");
            return 0;
        }
    }
    let done = plan
        .iter()
        .filter(|(rva, expect, new)| {
            let p = Patch { what: "HUD scale (after VODKA)", rva: *rva, expect, new };
            // SAFETY: forwarded from this function's contract.
            unsafe { apply(base, &p) }
        })
        .count();
    tracing::warn!(width, height, k = crate::hudscale::hud_k(width, height), patches = done, of = plan.len(), parts, "{HUD_SCALE_ENV}: menus and HUD at 4K proportions");
    done
}

/// Leonida: EXPERIMENT (16 Dec, owner's 1.5x button hints at 1440p). `1` holds the title's UI size (two ints at
/// [`UI_SIZE`], the size its menus and HUD lay themselves out in; the output size on Series X) at 3840x2160, the size
/// they are designed for, from a thread that puts it back whenever the title writes another. Only with
/// [`OUTPUT_ENV`]. VODKA (GPL-3.0, `crates/larp-ultrawide/src/patches.rs`) instead returns size x K from each of the
/// 66 readers and sizes the UI plane to match; this asks whether the plain size alone is enough.
pub(crate) const UI_4K_ENV: &str = "LEONIDA_UI_4K";
/// The title's UI size: width, then height (`.data`; VODKA's `UI_SIZE`).
const UI_SIZE: usize = 0x92d7924;

/// Leonida: EXPERIMENT with [`UI_4K_ENV`]: readers of the UI size (indices into [`UI_READERS`], e.g. `0-32,40`) that
/// read the output size instead (the patched mode row, [`OUTPUT_ROW`]): to find the ones that place things in output
/// pixels (the pause map's markers came out 1.5x out from the corner with the UI size alone).
pub(crate) const UI_REAL_ENV: &str = "LEONIDA_UI_REAL";

/// Every instruction that reads the UI size through a rip-relative operand: (rva, its bytes, where its disp32
/// starts, +0 width or +4 height). The list is VODKA's (`HUD_SITES`, GPL-3.0, skuza-oss/vodka), checked against
/// this exe: each instruction's bytes are compared before it is changed.
const UI_READERS: [(usize, &str, usize, i64); 66] = [
    (0x323910e, "4c8d350fe80906", 3, 0),
    (0x323911c, "4c8d2505e80906", 3, 4),
    (0x5b6d756, "488d15cba17603", 3, 4),
    (0x5b6d7bf, "488d0d5ea17603", 3, 0),
    (0x1204ca, "c5fa2a0552741b09", 4, 0),
    (0x1204e1, "c5f22a0d3f741b09", 4, 4),
    (0x20b464, "c5f96e05bcc40c09", 4, 4),
    (0x20b46c, "c4e3792205aec40c0901", 5, 0),
    (0x73c7c0, "c5fa2a055cb1b908", 4, 0),
    (0x73c7c8, "c5f22a0d58b1b908", 4, 4),
    (0x961776, "8b05ac619708", 2, 4),
    (0x96177c, "448b0da1619708", 3, 0),
    (0xcab820, "8b05fec06208", 2, 0),
    (0xcab828, "8b05fac06208", 2, 4),
    (0x156b7a7, "c5fa2a0575c1d607", 4, 0),
    (0x156b7d7, "c5f22a0d49c1d607", 4, 4),
    (0x17c0bfa, "3b05246db107", 2, 0),
    (0x17c0c08, "3b051a6db107", 2, 4),
    (0x1833fe3, "c5f22a0d3d39aa07", 4, 4),
    (0x1833fed, "c5fa2a052f39aa07", 4, 0),
    (0x1a4b883, "c5f96e0599c08807", 4, 0),
    (0x1a4b88f, "c4e37922058fc0880701", 5, 4),
    (0x1edb02d, "8b0df5c83f07", 2, 4),
    (0x1edb046, "8b05d8c83f07", 2, 0),
    (0x1edc2b4, "448b0d6db63f07", 3, 4),
    (0x1edc2bb, "448b0562b63f07", 3, 0),
    (0x1fb4e38, "8b35e62a3207", 2, 0),
    (0x1fb4e3e, "8b2de42a3207", 2, 4),
    (0x23402dd, "c5f96e053f76f906", 4, 0),
    (0x23402f3, "c4e37922352b76f90601", 5, 4),
    (0x25d3945, "8b05dd3fd006", 2, 4),
    (0x25d394b, "448b0dd23fd006", 3, 0),
    (0x25efad0, "8b054e7ece06", 2, 0),
    (0x25efae0, "8b05427ece06", 2, 4),
    (0x2627eef, "8b052ffaca06", 2, 0),
    (0x2627ef5, "8b0d2dfaca06", 2, 4),
    (0x27f6bc7, "8b35570dae06", 2, 0),
    (0x27f6bcd, "8b3d550dae06", 2, 4),
    (0x28c0794, "c5f22a058871a106", 4, 0),
    (0x28c07b1, "c5f22a0d6f71a106", 4, 4),
    (0x28edcbb, "c5f96e05619c9e06", 4, 0),
    (0x28edd00, "c4e37922051e9c9e0601", 5, 4),
    (0x28fde4a, "8b1dd89a9d06", 2, 4),
    (0x28fde50, "8b2dce9a9d06", 2, 0),
    (0x32bcf46, "c5fa2a05d6a90106", 4, 0),
    (0x32bcf56, "c5f22a0dcaa90106", 4, 4),
    (0x32be26d, "c5f22a05af960106", 4, 0),
    (0x32be275, "c5f22a0dab960106", 4, 4),
    (0x3a00051, "c5f96e05cb788d05", 4, 0),
    (0x3a00086, "c4e379220598788d0501", 5, 4),
    (0x3c2dd60, "c5fa2a05bc9b6a05", 4, 0),
    (0x3c2dd68, "c5f22a0db89b6a05", 4, 4),
    (0x4f21f00, "8b05225a3b04", 2, 4),
    (0x4f21f10, "8b050e5a3b04", 2, 0),
    (0x5b67adc, "448b0d45fe7603", 3, 4),
    (0x5b67ae3, "448b053afe7603", 3, 0),
    (0x5b67bba, "448b0d67fd7603", 3, 4),
    (0x5b67bc1, "448b055cfd7603", 3, 0),
    (0x5b6d9ca, "c5fa2a35529f7603", 4, 0),
    (0x5b6d9d2, "c5fa2a3d4e9f7603", 4, 4),
    (0x5bc2a2c, "8b1df24e7103", 2, 0),
    (0x5bc2a32, "8b2df04e7103", 2, 4),
    (0x5bfa640, "8b05ded26d03", 2, 0),
    (0x5bfa648, "448b05d9d26d03", 3, 4),
    (0x5efbd20, "8b05febb3d03", 2, 0),
    (0x5efbd28, "8b05fabb3d03", 2, 4),
];

/// The patches behind [`UI_REAL_ENV`] for the readers `pick` names.
fn ui_real_patches(pick: &str) -> Vec<OwnedPatch> {
    let mut want = [false; 66];
    for part in pick.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
            for i in a..=b.min(65) {
                want[i] = true;
            }
        }
    }
    UI_READERS
        .iter()
        .zip(want)
        .filter(|(_, w)| *w)
        .map(|(&(rva, hex, at, plus), _)| {
            let old: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()).collect();
            let disp = (OUTPUT_ROW as i64 + plus - (rva + old.len()) as i64) as i32;
            let mut new = old.clone();
            new[at..at + 4].copy_from_slice(&disp.to_le_bytes());
            OwnedPatch { what: "UI size reader: the output size", rva, expect: old, new }
        })
        .collect()
}

/// Starts the thread behind [`UI_4K_ENV`]: every 50 ms, if the UI size is set and not 3840x2160, it is made so.
fn hold_ui_size_4k(base: usize) {
    let at = base + UI_SIZE;
    let run = move || {
        let (w, h) = (at as *mut i32, (at + 4) as *mut i32);
        let mut puts = 0u32;
        loop {
            // SAFETY: two aligned ints in the title's writable .data, for the life of the process.
            unsafe {
                let (cw, ch) = (w.read_volatile(), h.read_volatile());
                if cw > 0 && ch > 0 && (cw, ch) != (3840, 2160) {
                    w.write_volatile(3840);
                    h.write_volatile(2160);
                    puts += 1;
                    if puts <= 5 || puts.is_power_of_two() {
                        tracing::warn!(was_w = cw, was_h = ch, puts, "{UI_4K_ENV}: UI size put back to 3840x2160");
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    std::thread::Builder::new().name("ui size 4k".into()).spawn(run).ok();
}

/// A patch whose bytes are computed at load time.
struct OwnedPatch {
    what: &'static str,
    rva: usize,
    expect: Vec<u8>,
    new: Vec<u8>,
}

impl OwnedPatch {
    fn borrowed(&self) -> Patch<'_> {
        Patch { what: self.what, rva: self.rva, expect: &self.expect, new: &self.new }
    }
}

/// The upscaler choice: `mov eax, 6` (own upscaler) then `cmovne eax, ecx`
/// (FSR when the profile asks for it). NOPing the cmovne keeps 6.
const OWN_UPSCALER: Patch<'static> = Patch {
    what: "upscaler: always the title's own",
    rva: 0x7e9426,
    expect: &[0x0F, 0x45, 0xC1],
    new: &[0x0F, 0x1F, 0x00],
};

/// Leonida: environment variable that makes the title use its FidelityFX upscaler on every console profile
/// (Series X otherwise uses its own). Its upscale is then one `ffxDispatch` call, which DLSS or the stretch take
/// (`LEONIDA_UPSCALE`, `leonida-hle`'s `ffx.rs`) with the depth, motion vectors and jitter that frame generation
/// needs as well. [`OWN_UPSCALER_ENV`] wins over it.
pub(crate) const FSR_UPSCALER_ENV: &str = "LEONIDA_FSR_UPSCALER";

/// The upscaler choice again ([`OWN_UPSCALER`]), from two instructions earlier: `test al, al` asks whether the
/// console is a Series S (the device type, 6), and only then does the `cmovne` take ecx, which is 7 (FidelityFX)
/// when the title has that upscaler and 6 without it. `or al, 1` gives every console the Series S answer. Off
/// Series S the FidelityFX upscaler renders at scale 1.0 (its other load, [`FSR_LOAD_OTHER`]).
const FSR_UPSCALER: Patch<'static> = Patch {
    what: "upscaler: FidelityFX on every console",
    rva: 0x7e941f,
    expect: &[0x84, 0xC0, 0xB8, 0x06, 0, 0, 0, 0x0F, 0x45, 0xC1],
    new: &[0x0C, 0x01, 0xB8, 0x06, 0, 0, 0, 0x0F, 0x45, 0xC1],
};

/// The scale the FidelityFX upscaler loads on Series S, and where the constant is.
const FSR_SCALE_S: (f32, usize) = (2.0 / 3.0, 0x615d95c);
/// The scale it loads on the other consoles, and where the constant is.
const FSR_SCALE_OTHER: (f32, usize) = (1.0, 0x5fc6ed8);
/// The two loads, `vmovss xmm0, [rip + disp32]` (the next instruction at +8): Series S, the other consoles.
const FSR_LOAD_S: usize = 0x28ef6b2;
const FSR_LOAD_OTHER: usize = 0x28ef6a8;

/// Read-only float constants of this build usable as the FSR scale:
/// value, RVA. The two its loads read untouched are among them.
const FSR_SCALES: [(f32, usize); 8] = [
    (0.5, 0x5fc6edc),
    (0.4, 0x5fc6f90),
    (1.0 / 3.0, 0x615a240),
    (0.75, 0x6159b04),
    FSR_SCALE_S,
    FSR_SCALE_OTHER,
    (0.6, 0x615a220),
    (0.58, 0x61671d4),
];

/// The render-scale patches for `scale`, with the image at `base`:
/// - the own upscaler's minimum scale (an immediate, 2/3 by default) set to
///   `scale` and its maximum made equal to the minimum (`vmaxss` → `vmovss`),
///   so the scale is fixed;
/// - FSR's scale (a load of 2/3 on Series S, another of 1.0 on the other consoles) pointed at a constant
///   equal to `scale`, when this build has one, and its maximum size made the scaled
///   size (vtable slot 11 → slot 10's function).
fn render_scale_patches(base: usize, scale: f32, fsr: bool) -> Vec<OwnedPatch> {
    let mut patches = vec![
        OwnedPatch {
            what: "render scale: own upscaler minimum",
            rva: 0x28f1e7e,
            expect: vec![0xAB, 0xAA, 0x2A, 0x3F],
            new: scale.to_le_bytes().to_vec(),
        },
        OwnedPatch {
            what: "render scale: own upscaler maximum = minimum",
            rva: 0x28f1e87,
            expect: vec![0xC5, 0xFA, 0x5F, 0x86, 0x90, 0, 0, 0],
            new: vec![0xC5, 0xFA, 0x10, 0x86, 0x90, 0, 0, 0],
        },
    ];
    if !fsr {
        return patches;
    }
    match FSR_SCALES.iter().find(|(v, _)| (v - scale).abs() < 1e-3) {
        Some(&(_, constant)) => {
            let load = |at: usize, constant: usize| {
                let disp = (constant as i64 - (at as i64 + 8)) as i32;
                [&[0xC5, 0xFA, 0x10, 0x05][..], &disp.to_le_bytes()].concat()
            };
            for (what, at, stock) in [
                ("render scale: FSR scale", FSR_LOAD_S, FSR_SCALE_S.1),
                ("render scale: FSR scale off Series S", FSR_LOAD_OTHER, FSR_SCALE_OTHER.1),
            ] {
                // A load that reads this scale already stays as it is.
                if constant != stock {
                    patches.push(OwnedPatch { what, rva: at, expect: load(at, stock), new: load(at, constant) });
                }
            }
            patches.push(OwnedPatch {
                what: "render scale: FSR maximum = scaled size",
                rva: 0x6300ba8,
                expect: ((base + 0x28ef6f0) as u64).to_le_bytes().to_vec(),
                new: ((base + 0x28ef680) as u64).to_le_bytes().to_vec(),
            });
        }
        None => tracing::warn!(
            scale,
            "no FSR constant for this scale (1/3, 0.4, 0.5, 0.58, 0.6, 2/3, 0.75, 1); FSR keeps its own (use {OWN_UPSCALER_ENV}=1)"
        ),
    }
    patches
}

/// Leonida: environment variable of the longest step the title's game time takes in one frame, in milliseconds
/// (`100`, `125`, `200` or `250`; unset, `0` or `67`: the title's own 1/15 s).
pub(crate) const MAX_STEP_ENV: &str = "LEONIDA_SIM_MAX_STEP_MS";

/// The title's game timers step `clamp(real time, 1 / rate, 1/15 s)` a frame (+0x2226040, which the frame's own
/// timer at +0x22264d0 runs): a frame longer than 66.7 ms moves game time 66.7 ms, so below 15 frames a second,
/// and at every hitch longer than that, the world runs slower than the wall clock and the sound. The ceiling is
/// the constant at [`MAX_STEP_TITLE`], loaded in these two places (`vmovss xmm, [rip + disp32]`, the displacement
/// its last four bytes: xmm3 in the step, xmm0 in the frame's timer). After kylepelham/El1xr 9372c47f (GPL-3.0),
/// whose runs measured game time against the wall clock at 0.92 and 0.89 with the title's ceiling and 0.97 and
/// 0.98 with 100 ms; the places and constants are checked here against the 1.0.2.1 executable.
const MAX_STEP_LOADS: [(usize, [u8; 4]); 2] = [(0x2226045, [0xC5, 0xFA, 0x10, 0x1D]), (0x2226833, [0xC5, 0xFA, 0x10, 0x05])];

/// The title's ceiling of a frame's game step: its value and the `.rdata` constant that holds it.
const MAX_STEP_TITLE: (f32, usize) = (1.0 / 15.0, 0x6159ec0);

/// The ceilings that can be asked for: milliseconds, the value, and a constant of the image's `.rdata` that holds
/// it (constants the title has, so nothing is added to the image).
const MAX_STEPS: [(u32, f32, usize); 4] =
    [(100, 0.1, 0x6159dfc), (125, 0.125, 0x615a6b8), (200, 0.2, 0x6159f8c), (250, 0.25, 0x6159ca4)];

/// The ceiling `LEONIDA_SIM_MAX_STEP_MS` asks for: `Some(None)` for the title's own, `None` if not one of them.
fn parse_max_step(text: &str) -> Option<Option<(u32, f32, usize)>> {
    match text.trim() {
        "" | "0" | "67" => Some(None),
        v => {
            let ms = v.parse::<u32>().ok()?;
            MAX_STEPS.iter().copied().find(|s| s.0 == ms).map(Some)
        }
    }
}

/// The patches that make the title's game step stop at `value` seconds, the constant at `constant`: the title's
/// ceiling and the new one checked to hold their values (the same bytes put back), then the two loads pointed at
/// the new one. Applied all or none ([`apply_all`]).
fn max_step_patches(value: f32, constant: usize) -> Vec<OwnedPatch> {
    let load = |at: usize, op: [u8; 4], target: usize| {
        let disp = (target as i64 - (at as i64 + 8)) as i32;
        [&op[..], &disp.to_le_bytes()].concat()
    };
    let mut patches = vec![
        OwnedPatch {
            what: "game step: the title's longest step is 1/15 s",
            rva: MAX_STEP_TITLE.1,
            expect: MAX_STEP_TITLE.0.to_le_bytes().to_vec(),
            new: MAX_STEP_TITLE.0.to_le_bytes().to_vec(),
        },
        OwnedPatch {
            what: "game step: the constant of the longest step asked for holds it",
            rva: constant,
            expect: value.to_le_bytes().to_vec(),
            new: value.to_le_bytes().to_vec(),
        },
    ];
    for (at, op) in MAX_STEP_LOADS {
        patches.push(OwnedPatch {
            what: "game step: a load of the longest step a frame",
            rva: at,
            expect: load(at, op, MAX_STEP_TITLE.1),
            new: load(at, op, constant),
        });
    }
    patches
}

/// Leonida: [`MAX_STEP_ENV`] for the 1.0.2.1 executable mapped at `base`. Returns how many places were written.
///
/// # Safety
/// As `disarm_watchdog`.
pub(crate) unsafe fn max_step(base: usize, hash: &blake3::Hash) -> usize {
    let Ok(text) = std::env::var(MAX_STEP_ENV) else {
        return 0;
    };
    let asked = match parse_max_step(&text) {
        Some(Some(asked)) => asked,
        Some(None) => return 0,
        None => {
            tracing::warn!(text, "{MAX_STEP_ENV} wants 100, 125, 200 or 250 (ms), or 0 for the title's 67");
            return 0;
        }
    };
    // Every image the loader maps comes here (the title's DLLs too); only the 1.0.2.1 executable has the places.
    if !is_build_1_0_2_1(hash) {
        tracing::debug!("{MAX_STEP_ENV}: not the 1.0.2.1 executable; nothing patched");
        return 0;
    }
    let (ms, value, constant) = asked;
    // SAFETY: forwarded from this function's contract.
    let applied = unsafe { apply_all(base, &max_step_patches(value, constant)) };
    tracing::info!(ms, applied, "the longest step the title's game time takes a frame ({MAX_STEP_ENV})");
    applied
}

/// The scale `LEONIDA_RENDER_SCALE` asks for, if valid.
fn parse_scale(text: &str) -> Option<f32> {
    let v: f32 = text.trim().parse().ok()?;
    (0.2..=1.0).contains(&v).then_some(v)
}

/// Applies the resolution levers asked for in the environment
/// ([`RENDER_SCALE_ENV`], [`OWN_UPSCALER_ENV`], [`FSR_UPSCALER_ENV`], [`OUTPUT_ENV`]). Returns how many applied.
///
/// # Safety
/// As `disarm_watchdog`.
pub(crate) unsafe fn resolution_levers(base: usize, hash: &blake3::Hash) -> usize {
    let scale = std::env::var(RENDER_SCALE_ENV).ok().filter(|v| !v.trim().is_empty());
    let min = std::env::var(RENDER_SCALE_MIN_ENV).ok().filter(|v| !v.trim().is_empty());
    let pinned = scale.as_deref().and_then(parse_scale).is_some();
    let own = std::env::var_os(OWN_UPSCALER_ENV).is_some_and(|v| v != "0");
    let fsr = std::env::var_os(FSR_UPSCALER_ENV).is_some_and(|v| v == "1");
    let output = std::env::var(OUTPUT_ENV).ok().filter(|v| !v.trim().is_empty()).or_else(|| {
        std::env::var_os(OUTPUT_1440_ENV).is_some_and(|v| v == "1").then(|| "2560x1440".to_owned())
    });
    if scale.is_none() && min.is_none() && !own && !fsr && output.is_none() {
        return 0;
    }
    // Every image the loader maps comes here (the title's DLLs too); only
    // the 1.0.2.1 executable has the patched places.
    if !hash.to_hex().starts_with(BUILD_1_0_2_1) {
        tracing::debug!("resolution levers: not the 1.0.2.1 executable; nothing patched");
        return 0;
    }
    let mut applied = 0;
    if let Some(text) = output {
        match parse_output(&text) {
            // The title's own output.
            Some((3840, 2160)) => {}
            Some((width, height)) => {
                tracing::warn!(width, height, "{OUTPUT_ENV}: experimental, the title's largest output mode is changed");
                // SAFETY: forwarded from this function's contract.
                applied += unsafe { apply_all(base, &output_patches(width, height)) };
                // On by default (owner, 16 Dec); `0` turns it off.
                if std::env::var_os(HUD_SCALE_ENV).is_none_or(|v| v != "0") {
                    // SAFETY: forwarded from this function's contract.
                    applied += unsafe { hud_scale(base, width, height) };
                } else if std::env::var_os(UI_4K_ENV).is_some_and(|v| v == "1") {
                    hold_ui_size_4k(base);
                    if let Some(pick) = std::env::var(UI_REAL_ENV).ok().filter(|v| !v.trim().is_empty()) {
                        let chosen = ui_real_patches(&pick);
                        tracing::warn!(pick, readers = chosen.len(), "{UI_REAL_ENV}: these UI-size readers read the output size");
                        // SAFETY: forwarded from this function's contract.
                        applied += unsafe { apply_all(base, &chosen) };
                    }
                }
            }
            None => tracing::warn!(text, "{OUTPUT_ENV} wants WIDTHxHEIGHT, even, from 1280x720 to 7680x4320"),
        }
    }
    // BTA (17 Dec, test): ray-tracing quality fields written into the settings block at each apply.
    if let Ok(text) = std::env::var(RT_QUALITY_ENV) {
        // SAFETY: forwarded from this function's contract.
        applied += unsafe { rt_quality(base, &text) };
    }
    if own {
        if fsr {
            tracing::warn!("{OWN_UPSCALER_ENV} and {FSR_UPSCALER_ENV} are both set: the title's own upscaler it is");
        }
        // SAFETY: forwarded from this function's contract.
        applied += usize::from(unsafe { apply(base, &OWN_UPSCALER) });
    } else if fsr {
        // SAFETY: forwarded from this function's contract.
        applied += usize::from(unsafe { apply(base, &FSR_UPSCALER) });
    }
    if let Some(text) = scale {
        match parse_scale(&text) {
            Some(scale) => {
                // With the own upscaler forced, FSR is left as it is.
                for p in render_scale_patches(base, scale, !own) {
                    // SAFETY: forwarded from this function's contract.
                    applied += usize::from(unsafe { apply(base, &p.borrowed()) });
                }
            }
            None => tracing::warn!(text, "{RENDER_SCALE_ENV} wants a number in 0.2..=1.0"),
        }
    }
    if let Some(text) = min.filter(|_| !pinned) {
        match parse_scale(&text) {
            Some(min) => {
                // The minimum alone (the first of the render-scale patches); the title's own choice stays above it.
                if let Some(p) = render_scale_patches(base, min, false).into_iter().next() {
                    // SAFETY: forwarded from this function's contract.
                    let done = unsafe { apply(base, &p.borrowed()) };
                    applied += usize::from(done);
                    tracing::info!(min, applied = done, "the title's own dynamic resolution: its lowest render scale set, the scale above it left to the title ({RENDER_SCALE_MIN_ENV})");
                }
            }
            None => tracing::warn!(text, "{RENDER_SCALE_MIN_ENV} wants a number in 0.2..=1.0"),
        }
    }
    applied
}

/// Applies `patches` if every one of them finds its bytes, and none of them otherwise. Returns how many were
/// written.
///
/// # Safety
/// As `disarm_watchdog`.
unsafe fn apply_all(base: usize, patches: &[OwnedPatch]) -> usize {
    let there = |p: &OwnedPatch| {
        // SAFETY: the offset is inside the mapped image of this exact build; only read here.
        let now = unsafe { std::slice::from_raw_parts((base + p.rva) as *const u8, p.expect.len()) };
        now == p.expect && p.new.len() == p.expect.len()
    };
    if let Some(missing) = patches.iter().find(|p| !there(p)) {
        tracing::warn!(what = missing.what, "hooks skipped, all that go with it too: the bytes are not the expected ones");
        return 0;
    }
    patches
        .iter()
        // SAFETY: forwarded from this function's contract.
        .filter(|p| unsafe { apply(base, &p.borrowed()) })
        .count()
}

/// Leonida: applies the game patches of `vipatch.rs` (after VI-Patch, `docs/vi_patch.md`) to the title's
/// executable mapped at `base`: 60 frames a second always, the others by their switches. Each place is found by
/// its pattern in the image's code (at the offset known for 1.0.2.1, or by a search in another build) and a patch
/// is written only if all its places are found. Returns how many places were changed.
///
/// # Safety
/// As `disarm_watchdog`; `info` is the image's.
pub(crate) unsafe fn game_patches(base: usize, info: &leonida_pe::ImageInfo) -> usize {
    use crate::vipatch;
    let mut writes = Vec::new();
    {
        // The image's code as it is mapped. The slices end with this block, before anything is written.
        let code: Vec<(usize, &[u8])> = info
            .sections
            .iter()
            .filter(|s| s.characteristics & vipatch::SCN_MEM_EXECUTE != 0)
            .filter(|s| {
                u64::from(s.rva) + u64::from(s.virtual_size) <= u64::from(info.size_of_image)
            })
            .map(|s| {
                let (start, len) = (s.rva as usize, s.virtual_size as usize);
                // SAFETY: a section of the mapped image, readable, which nothing writes yet.
                let bytes = unsafe { std::slice::from_raw_parts((base + start) as *const u8, len) };
                (start, bytes)
            })
            .collect();
        for patch in vipatch::PATCHES.iter().filter(|p| p.wanted()) {
            match vipatch::plan(patch, &code) {
                Ok(places) => writes.extend(places),
                Err(miss) => tracing::warn!(patch = patch.name, "game patch not applied: {miss}"),
            }
        }
    }
    writes
        .iter()
        .filter(|w| {
            let p = Patch {
                what: w.what,
                rva: w.rva,
                expect: &w.expect,
                new: w.new,
            };
            // SAFETY: forwarded from this function's contract; the place is in the image's code.
            unsafe { apply(base, &p) }
        })
        .count()
}

/// # Safety
/// See `disarm_watchdog`.
pub(crate) unsafe fn apply(base: usize, p: &Patch<'_>) -> bool {
    let at = (base + p.rva) as *mut u8;
    // SAFETY: the offset is inside the mapped image of this exact build (.text, or .rdata for the mode table).
    let now = unsafe { std::slice::from_raw_parts(at, p.expect.len()) };
    if now != p.expect || p.new.len() != p.expect.len() {
        tracing::warn!(what = p.what, "hook skipped: the bytes are not the expected ones");
        return false;
    }
    let mut old = 0;
    // SAFETY: changing the protection of those bytes only, restored below.
    if unsafe { VirtualProtect(at as _, p.new.len(), PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return false;
    }
    // SAFETY: writable now; the bytes are the ones checked above.
    unsafe {
        std::ptr::copy_nonoverlapping(p.new.as_ptr(), at, p.new.len());
        VirtualProtect(at as _, p.new.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), at as _, p.new.len());
    }
    tracing::info!(what = p.what, "hook applied");
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_watchdog_is_quieted_unless_told_not_to() {
        assert!(watchdog_disarmed(None));
        assert!(watchdog_disarmed(Some("1")));
        assert!(watchdog_disarmed(Some("")));
        assert!(!watchdog_disarmed(Some("0")));
        assert!(!watchdog_disarmed(Some(" 0 ")));
    }

    #[test]
    fn the_output_patches_change_the_mode_row_the_reservation_and_the_settings_viewport() {
        let pair = |b: &[u8]| {
            (u32::from_le_bytes(b[0..4].try_into().unwrap()), u32::from_le_bytes(b[4..8].try_into().unwrap()))
        };
        let p = output_patches(2560, 1440);
        assert_eq!(p.len(), 5);
        assert_eq!((p[0].rva, pair(&p[0].expect), pair(&p[0].new)), (0x615c100, (3840, 2160), (2560, 1440)));
        // mov ecx, imm32: the title's own 0x4000000 before, 240 tiles of 64 KiB twice, to 2 MiB, after.
        assert_eq!(p[1].expect, [0xB9, 0, 0, 0, 0x04]);
        assert_eq!(p[1].new, [0xB9, 0, 0, 0xE0, 0x01]);
        // The viewport's load reads the mode row: its displacement from the next instruction.
        assert_eq!(p[2].new, [0xC5, 0xFB, 0x10, 0x0D, 0x24, 0x78, 0x95, 0x00]);
        assert_eq!(0x58048d4 + 8 + 0x957824, 0x615c100);
        // The fallback size converts the row's integers: width from +0, height from +4.
        assert_eq!(p[3].new, [0xC5, 0xFA, 0x2A, 0x05, 0x17, 0xA8, 0xEA, 0x03]);
        assert_eq!(p[4].new, [0xC5, 0xF2, 0x2A, 0x0D, 0x05, 0xA8, 0xEA, 0x03]);
        assert_eq!(0x22b18e1 + 8 + 0x3eaa817, 0x615c100);
        assert_eq!(0x22b18f7 + 8 + 0x3eaa805, 0x615c104);
        assert!(p.iter().all(|p| p.new.len() == p.expect.len() && p.new != p.expect));
    }

    #[test]
    fn the_scanout_reservation_is_two_tiled_buffers_to_two_mib() {
        assert_eq!(scanout_pool_bytes(3840, 2160), 0x400_0000);
        assert_eq!(scanout_pool_bytes(2560, 1440), 0x1E0_0000);
        // 21:9 and 32:9 at the title's height, and a 3440x1440 monitor.
        assert_eq!(scanout_pool_bytes(5040, 2160), 0x560_0000);
        assert_eq!(scanout_pool_bytes(7680, 2160), 0x800_0000);
        assert_eq!(scanout_pool_bytes(3440, 1440), 0x2A0_0000);
    }

    #[test]
    fn output_sizes_are_even_and_within_the_mode_table() {
        assert_eq!(parse_output("5040x2160"), Some((5040, 2160)));
        assert_eq!(parse_output(" 2560X1440 "), Some((2560, 1440)));
        for wrong in ["", "2560", "2561x1440", "640x360", "9000x2160", "21:9", "x", "2560x"] {
            assert_eq!(parse_output(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn the_fidelityfx_patch_gives_every_console_the_series_s_answer() {
        // test al, al -> or al, 1; the mov eax, 6 and the cmovne eax, ecx after it stay.
        assert_eq!(FSR_UPSCALER.expect[..2], [0x84, 0xC0]);
        assert_eq!(FSR_UPSCALER.new[..2], [0x0C, 0x01]);
        assert_eq!(FSR_UPSCALER.expect[2..], FSR_UPSCALER.new[2..]);
        // The own-upscaler patch is the cmovne of the same choice: one or the other.
        assert_eq!(FSR_UPSCALER.rva + 7, OWN_UPSCALER.rva);
        assert_eq!(FSR_UPSCALER.expect[7..], *OWN_UPSCALER.expect);
    }

    #[test]
    fn a_scale_one_of_the_fidelityfx_loads_reads_already_leaves_that_load() {
        let base = 0x7ff0_0000_0000;
        // 2/3 is Series S' own: only the other consoles' load changes.
        let p = render_scale_patches(base, 0.6667, true);
        assert_eq!(p.iter().map(|p| p.rva).collect::<Vec<_>>(), [0x28f1e7e, 0x28f1e87, FSR_LOAD_OTHER, 0x6300ba8]);
        assert_eq!(p[2].expect, [0xC5, 0xFA, 0x10, 0x05, 0x28, 0x78, 0x6D, 0x03]);
        assert_eq!(FSR_LOAD_OTHER + 8 + 0x36d7828, FSR_SCALE_OTHER.1);
        let disp = i32::from_le_bytes(p[2].new[4..].try_into().unwrap());
        assert_eq!((FSR_LOAD_OTHER + 8).wrapping_add_signed(disp as isize), FSR_SCALE_S.1);
        // 1.0 is the other consoles' own: only Series S' load changes.
        let p = render_scale_patches(base, 1.0, true);
        assert_eq!(p.iter().map(|p| p.rva).collect::<Vec<_>>(), [0x28f1e7e, 0x28f1e87, FSR_LOAD_S, 0x6300ba8]);
    }

    /// With `LEONIDA_GAME_DIR` set to the folder of the Xbox package and the 1.0.2.1 executable in it: every
    /// place of the resolution levers holds the bytes expected, and every scale constant its value.
    #[test]
    fn the_resolution_places_are_in_the_retail_executable() {
        let Some(dir) = std::env::var_os("LEONIDA_GAME_DIR") else {
            eprintln!("SKIP: LEONIDA_GAME_DIR is not set");
            return;
        };
        let path = std::path::Path::new(&dir).join("game_scarlett_master.exe");
        let Ok(data) = std::fs::read(&path) else {
            eprintln!("SKIP: {} is not there", path.display());
            return;
        };
        if !is_build_1_0_2_1(&blake3::hash(&data)) {
            eprintln!("SKIP: not the 1.0.2.1 executable");
            return;
        }
        let info = leonida_pe::ImageInfo::parse(&data).expect("a PE image");
        let at = |rva: usize, len: usize| -> &[u8] {
            let s = info
                .sections
                .iter()
                .find(|s| (s.rva as usize..s.rva as usize + s.file_size as usize).contains(&rva))
                .unwrap_or_else(|| panic!("{rva:#x} is in no section's file bytes"));
            let offset = s.file_offset as usize + rva - s.rva as usize;
            &data[offset..offset + len]
        };
        for p in [&FSR_UPSCALER, &OWN_UPSCALER] {
            assert_eq!(at(p.rva, p.expect.len()), p.expect, "{}", p.what);
        }
        // The image's base does not matter to these: the vtable slot (a relocated pointer) is left out.
        let scales = render_scale_patches(0, 0.5, true);
        for p in output_patches(2560, 1440).iter().chain(scales.iter().filter(|p| p.rva != 0x6300ba8)) {
            assert_eq!(at(p.rva, p.expect.len()), p.expect, "{}", p.what);
        }
        for (value, rva) in FSR_SCALES {
            assert_eq!(at(rva, 4), value.to_le_bytes(), "{value} at {rva:#x}");
        }
        // The game step's places and its constants (`LEONIDA_SIM_MAX_STEP_MS`).
        for (_, value, constant) in MAX_STEPS {
            for p in max_step_patches(value, constant) {
                assert_eq!(at(p.rva, p.expect.len()), p.expect, "{} at {:#x}", p.what, p.rva);
            }
        }
    }

    /// The game step's loads are pointed from the title's 1/15 s at the constant asked for, the displacement
    /// counted from the next instruction; the two constants are checked by bytes put back unchanged.
    #[test]
    fn the_game_step_loads_point_at_the_ceiling_asked_for() {
        assert_eq!(parse_max_step(""), Some(None));
        assert_eq!(parse_max_step("67"), Some(None));
        assert_eq!(parse_max_step(" 100 "), Some(Some((100, 0.1, 0x6159dfc))));
        assert_eq!(parse_max_step("150"), None);
        let p = max_step_patches(0.1, 0x6159dfc);
        assert_eq!(p.len(), 4);
        assert_eq!((p[0].rva, p[0].expect.as_slice()), (0x6159ec0, (1.0f32 / 15.0).to_le_bytes().as_slice()));
        assert_eq!(p[0].new, p[0].expect);
        assert_eq!((p[1].rva, p[1].expect.as_slice()), (0x6159dfc, 0.1f32.to_le_bytes().as_slice()));
        assert_eq!(p[1].new, p[1].expect);
        // The title's bytes at the two loads, and the displacements to 0.1 from +0x222604d and +0x222683b.
        assert_eq!(p[2].expect, [0xC5, 0xFA, 0x10, 0x1D, 0x73, 0x3E, 0xF3, 0x03]);
        assert_eq!(p[2].new, [0xC5, 0xFA, 0x10, 0x1D, 0xAF, 0x3D, 0xF3, 0x03]);
        assert_eq!(p[3].expect, [0xC5, 0xFA, 0x10, 0x05, 0x85, 0x36, 0xF3, 0x03]);
        assert_eq!(p[3].new, [0xC5, 0xFA, 0x10, 0x05, 0xC1, 0x35, 0xF3, 0x03]);
    }

    #[test]
    fn scales_outside_the_floor_are_refused() {
        assert_eq!(parse_scale("0.5"), Some(0.5));
        assert_eq!(parse_scale(" 1 "), Some(1.0));
        assert_eq!(parse_scale("0.1"), None);
        assert_eq!(parse_scale("1.5"), None);
        assert_eq!(parse_scale("half"), None);
    }

    #[test]
    fn half_scale_patches_both_upscalers() {
        let base = 0x7ff0_0000_0000;
        let p = render_scale_patches(base, 0.5, true);
        assert_eq!(p.len(), 5);
        assert_eq!(p[0].new, 0.5f32.to_le_bytes());
        // The FSR loads now read 0.5 at 0x5fc6edc: disp from the next instruction. Series S' (2/3 before), then
        // the other consoles' (1.0 before).
        assert_eq!(p[2].expect, [0xC5, 0xFA, 0x10, 0x05, 0xA2, 0xE2, 0x86, 0x03]);
        assert_eq!(p[2].new, [0xC5, 0xFA, 0x10, 0x05, 0x22, 0x78, 0x6D, 0x03]);
        assert_eq!(p[3].expect, [0xC5, 0xFA, 0x10, 0x05, 0x28, 0x78, 0x6D, 0x03]);
        assert_eq!(p[3].new, [0xC5, 0xFA, 0x10, 0x05, 0x2C, 0x78, 0x6D, 0x03]);
        assert_eq!(p[4].new, ((base + 0x28ef680) as u64).to_le_bytes());
        assert!(p.iter().all(|p| p.new.len() == p.expect.len()));
    }

    #[test]
    fn the_game_patches_are_written_into_the_code_of_an_image() {
        use crate::vipatch::{PATCHES, SCN_MEM_EXECUTE};
        // A made-up image: one section of code with the bytes each pattern names (its `??` as zeros), away
        // from the offsets known for the title, so each place is found by the search.
        // (Room for every site, 0x100 each after 0x1010, in whole pages.)
        let sites: usize = PATCHES.iter().map(|p| p.sites.len()).sum();
        let code = (0x10 + sites * 0x100).next_multiple_of(0x1000);
        let mut image = vec![0xCCu8; 0x1000 + code];
        let mut places = Vec::new();
        for (i, (patch, site)) in PATCHES
            .iter()
            .flat_map(|p| p.sites.iter().map(move |s| (p, s)))
            .enumerate()
        {
            let bytes: Vec<u8> = site
                .pattern
                .split_ascii_whitespace()
                .map(|t| u8::from_str_radix(t, 16).unwrap_or(0))
                .collect();
            let at = 0x1010 + i * 0x100;
            image[at..at + bytes.len()].copy_from_slice(&bytes);
            let old = bytes[site.at..site.at + site.new.len()].to_vec();
            places.push((patch.wanted(), at + site.at, old, site.new));
        }
        let info = leonida_pe::ImageInfo {
            machine: leonida_pe::MACHINE_AMD64,
            characteristics: 0,
            timestamp: 0,
            subsystem: 0,
            dll_characteristics: 0,
            image_base: 0,
            size_of_image: image.len() as u32,
            entry_rva: 0,
            stack_reserve: 0,
            stack_commit: 0,
            sections: vec![leonida_pe::SectionInfo {
                name: ".text".to_owned(),
                rva: 0x1000,
                virtual_size: code as u32,
                file_offset: 0,
                file_size: 0,
                characteristics: SCN_MEM_EXECUTE,
            }],
            imports: Vec::new(),
            delay_imports: Vec::new(),
            exports: Vec::new(),
            tls: None,
            has_relocations: false,
            has_exception_table: false,
            has_load_config: false,
            codeview: None,
        };
        // SAFETY: `image` is memory of ours of the size `info` says, and nothing else uses it.
        let applied = unsafe { game_patches(image.as_mut_ptr() as usize, &info) };
        assert_eq!(applied, places.iter().filter(|p| p.0).count());
        // The frame-rate patch has no switch: its two places at least.
        assert!(applied >= 2);
        for (wanted, at, old, new) in places {
            let now = &image[at..at + new.len()];
            assert_eq!(now, if wanted { new } else { &old[..] }, "{at:#x}");
        }
        // A second pass finds nothing to change: the patterns are gone where they were written.
        // SAFETY: as above.
        let again = unsafe { game_patches(image.as_mut_ptr() as usize, &info) };
        assert_eq!(again, 0);
    }

    #[test]
    fn odd_scales_patch_only_the_own_upscaler() {
        assert_eq!(render_scale_patches(0, 0.55, true).len(), 2);
        assert_eq!(render_scale_patches(0, 0.5, false).len(), 2);
    }
}

