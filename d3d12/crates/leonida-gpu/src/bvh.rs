//! Ported from VODKA 0.7.0 (skuza-oss/vodka, GPL-3.0-or-later), crates/larp-gpu/src/bvh.rs, adapted for Leonida.
//!
//! The console's ray-tracing structure builder (`XboxBvhBuilder.dll`) at its API boundary, for host
//! structures in **shadow mode** (`LEONIDA_RT_HOST=shadow`, [`crate::rt`]). The title's imports of the
//! builder's build, rehydrate and copy are bound to the functions here (`apps/leonida` run.rs, by the
//! resolver of the executable's imports: no loader change); each tells [`crate::rt`] what the call asks
//! and then calls the DLL's own function, so the title's builder runs exactly as before (its prebuild is
//! passed through: the title's sizes stay the DLL's, and are noted for the structures' title ranges). Unset, no import is bound here and none of this runs.
//!
//! Leonida: VODKA answers the three calls with host structures alone and detours the title's
//! structure-memory functions as well; in shadow mode the title's structure memory stays title memory
//! and nothing of that is needed. With `LEONIDA_RT_HOST=only` (phase 4, [`crate::rt::only`]) the
//! DLL's build, rehydrate and copy are not called (none of its programs runs; the rehydrate answers
//! S_OK, as VODKA's): the host structures alone, keyed by the title's addresses as in shadow mode,
//! so the title's structure memory and its prebuild stay its own (no detours), and only the
//! compacted sizes it reads back are answered (`crate::rt`).

use std::sync::atomic::{AtomicUsize, Ordering};

/// The DLL's functions as the title's imports were bound (0: not hooked).
static BUILD: AtomicUsize = AtomicUsize::new(0);
static REHYDRATE: AtomicUsize = AtomicUsize::new(0);
static COPY: AtomicUsize = AtomicUsize::new(0);
static PREBUILD: AtomicUsize = AtomicUsize::new(0);

/// The DLL's name as the executable imports it (compared without case, as a part).
const DLL: &str = "xboxbvhbuilder";

/// Whether the builder's calls are to be hooked (`LEONIDA_RT_HOST=shadow`).
pub fn wanted() -> bool {
    crate::rt::shadow()
}

/// For the binding of the executable's imports: the function to bind in place of `dll!symbol`,
/// which resolved to `original`, or `None` to leave it as it is (not asked for, another import, or
/// nothing to call through to).
pub fn hook_for(dll: &str, symbol: &str, original: usize) -> Option<usize> {
    if original == 0 || !wanted() || !dll.to_ascii_lowercase().contains(DLL) {
        return None;
    }
    let (slot, hook) = if symbol.contains("?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@") {
        (&BUILD, build as *const () as usize)
    } else if symbol.contains("?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@") {
        (&REHYDRATE, rehydrate as *const () as usize)
    } else if symbol.contains("?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@") {
        (&COPY, copy as *const () as usize)
    } else if symbol.contains("?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@") {
        (&PREBUILD, prebuild as *const () as usize)
    } else {
        return None;
    };
    slot.store(original, Ordering::Release);
    tracing::info!(target: "leonida_gpu::rt", symbol, "host ray tracing (shadow): the title's call into the structure builder is hooked");
    Some(hook)
}

/// `BuildRaytracingAccelerationStructureBatched2X(this, list, count, descs)`: the descriptions read
/// for the host structures ([`crate::rt::called_build`]), the DLL's own, then the host's mark in the
/// list behind the DLL's programs ([`crate::rt::after_call`]). (Its return register is passed back
/// as the DLL left it.)
extern "system" fn build(this: usize, list: usize, count: u32, descs: *const u8) -> u64 {
    let asked = crate::rt::called_build(count, descs as u64);
    if crate::rt::only() {
        crate::rt::after_call(list, asked);
        return 0;
    }
    // SAFETY: the DLL's function as the title's import was bound (stored before the import could be
    // called), called as the title calls it.
    let original: extern "system" fn(usize, usize, u32, *const u8) -> u64 =
        unsafe { std::mem::transmute(BUILD.load(Ordering::Acquire)) };
    let result = original(this, list, count, descs);
    crate::rt::after_call(list, asked);
    result
}

/// `RehydrateRaytracingAccelerationStructureBatched2X(this, list, count, descs, cpu)`: as [`build`].
extern "system" fn rehydrate(this: usize, list: usize, count: u32, descs: *const u8, cpu: *const u64) -> u64 {
    let asked = crate::rt::called_rehydrate(count, descs as u64);
    if crate::rt::only() {
        crate::rt::after_call(list, asked);
        return 0;
    }
    // SAFETY: as in `build`.
    let original: extern "system" fn(usize, usize, u32, *const u8, *const u64) -> u64 =
        unsafe { std::mem::transmute(REHYDRATE.load(Ordering::Acquire)) };
    let result = original(this, list, count, descs, cpu);
    crate::rt::after_call(list, asked);
    result
}

/// `GetRaytracingAccelerationStructurePrebuildInfo(this, inputs, stream, info)`: the DLL's own
/// (the title's sizes stay the builder's, in both modes); the result size it answered is kept by
/// the inputs' layout ([`crate::rt::prebuilt`]), so that a structure's title range is known and a
/// range the title gives out again ends the structure that stood there.
extern "system" fn prebuild(this: usize, inputs: *const u8, stream: *const u8, info: *mut u8) {
    // SAFETY: as in `build`.
    let original: extern "system" fn(usize, *const u8, *const u8, *mut u8) =
        unsafe { std::mem::transmute(PREBUILD.load(Ordering::Acquire)) };
    original(this, inputs, stream, info);
    crate::rt::prebuilt(inputs as u64, info as u64);
}

/// `CopyRaytracingAccelerationStructure(this, list, dest, source, mode)`: as [`build`].
extern "system" fn copy(this: usize, list: usize, dest: u64, source: u64, mode: u32) -> u64 {
    let asked = crate::rt::called_copy(dest, source, mode);
    if crate::rt::only() {
        crate::rt::after_call(list, asked);
        return 0;
    }
    // SAFETY: as in `build`.
    let original: extern "system" fn(usize, usize, u64, u64, u32) -> u64 =
        unsafe { std::mem::transmute(COPY.load(Ordering::Acquire)) };
    let result = original(this, list, dest, source, mode);
    crate::rt::after_call(list, asked);
    result
}

/// The bytes of an index buffer in the console's packed format (DXGI format 53 in a geometry
/// description), at `ib`, as the builder's triangle loaders read it: a 12-byte header whose first
/// dword's low 17 bits count 16-byte block records after it, then a dword per triangle (the second
/// header dword counts them), then 16-bit indices, which a block record places at up to 2 x 0x1FFFF
/// bytes and a triangle's dword up to 254 bytes further. The end is taken from all the block records
/// (VODKA #2282: a capped scan under-sized it); 0 if the header cannot be read.
pub(crate) fn packed_indices(ib: u64) -> u64 {
    let mut head = [0u8; 8];
    if ib == 0 || !crate::host::read_into(ib as *const u8, &mut head) {
        return 0;
    }
    let d0 = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let d1 = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    let blocks = u64::from(d0 & 0x1FFFF);
    let mut records = vec![0u8; (blocks * 16) as usize];
    if !records.is_empty() && !crate::host::read_into((ib + 12) as *const u8, &mut records) {
        // Records that cannot be read: the furthest placement is the format's furthest.
        records.clear();
    }
    packed_indices_len(d0, d1, &records)
}

/// [`packed_indices`]'s arithmetic, for header dwords `d0`, `d1` and the block records read (none:
/// there are none or they could not be read, and the furthest placement is the format's furthest).
fn packed_indices_len(d0: u32, d1: u32, records: &[u8]) -> u64 {
    let blocks = u64::from(d0 & 0x1FFFF);
    let triangles = 12 + 16 * blocks;
    let indices = triangles + 4 * u64::from(d1);
    let mut furthest = 0u64;
    for r in records.chunks_exact(16) {
        let x = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
        let y = u32::from_le_bytes([r[4], r[5], r[6], r[7]]);
        furthest = furthest.max(u64::from(((x << 2) & 0x1_0000) | (y & 0xFFFF)));
    }
    if records.is_empty() {
        furthest = 0x1FFFF;
    }
    indices + 2 * furthest + 256 + 4
}

#[cfg(test)]
mod tests {
    use super::packed_indices_len;

    /// A 16-byte block record: `x` and `y` as the loaders read them.
    fn record(x: u32, y: u32) -> [u8; 16] {
        let mut r = [0u8; 16];
        r[0..4].copy_from_slice(&x.to_le_bytes());
        r[4..8].copy_from_slice(&y.to_le_bytes());
        r
    }

    #[test]
    fn packed_indices_len_takes_the_furthest_record() {
        let (blocks, d1) = (100u32, 50u32);
        let mut records = Vec::new();
        for i in 0..blocks {
            records.extend_from_slice(&record(0, if i == 30 { 0x1234 } else { 0 }));
        }
        let expected = 12 + 16 * u64::from(blocks) + 4 * u64::from(d1) + 2 * 0x1234 + 256 + 4;
        assert_eq!(packed_indices_len(blocks, d1, &records), expected);
    }

    /// The furthest placement in record 4500, past VODKA's old 4096-record window (#2282).
    #[test]
    fn packed_indices_len_scans_every_record() {
        let (blocks, d1) = (5000u32, 10000u32);
        let mut records = Vec::new();
        for i in 0..blocks {
            records.extend_from_slice(&record(0, if i == 4500 { 0xFFFF } else { 0 }));
        }
        let expected = 12 + 16 * u64::from(blocks) + 4 * u64::from(d1) + 2 * 0xFFFF + 256 + 4;
        assert_eq!(expected, 251342);
        assert_eq!(packed_indices_len(blocks, d1, &records), expected);
    }

    /// Bit 14 of a record's first dword is bit 16 of its base.
    #[test]
    fn packed_indices_len_reads_the_high_base_bit() {
        let records = record(1 << 14, 2);
        assert_eq!(packed_indices_len(1, 0, &records), 12 + 16 + 2 * 0x10002 + 256 + 4);
    }

    /// Records that cannot be read (or none): the format's furthest.
    #[test]
    fn packed_indices_len_falls_back_without_records() {
        assert_eq!(packed_indices_len(3, 2, &[]), 12 + 16 * 3 + 4 * 2 + 2 * 0x1FFFF + 256 + 4);
    }
}
