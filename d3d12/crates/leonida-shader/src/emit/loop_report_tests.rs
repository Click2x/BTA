//! The loop report (`LEONIDA_LOOP_REPORT=1`, [`super::loop_report`]): a lane the iteration
//! limit stops stores its program's hash and the loop header's console offset where the host
//! reads them ([`super::loop_report_slot`]). Lowered, validated by `dxil.dll` when present, and
//! run on the host GPU when there is one.

use std::collections::HashSet;

use super::host::{Dispatch, Host, Root, View};
use super::{HostShader, lower, validator};
use crate::native::{HwStage, NativeProgram, RootType};
use crate::{io, ir, resource, structure};

/// A console wave32 compute program of 32 threads: v1 = 0, then `do { v1 += 1 } while (s0 == 0)`,
/// then v1 to dword `thread` of the raw UAV (s0 a root constant). With s0 = 0 the loop never
/// ends by its own test.
fn looping() -> NativeProgram {
    super::wave64_tests::native_of(
        &[
            0x7E02_0280, // v_mov_b32 v1, 0
            // the loop's header: console offset 16 (after the 3 dwords of `native_of`'s load)
            0x4A02_0281, // v_add_nc_u32 v1, 1, v1
            0xBF06_8000, // s_cmp_eq_u32 s0, 0
            0xBF85_FFFD, // s_cbranch_scc1 (the header)
            0x3404_0082, // v_lshlrev_b32 v2, 2, v0
            0xE070_1000,
            0x8002_0102, // buffer_store_dword v1, v2, s[8:11], 0 offen
        ],
        false,
        32,
    )
}

/// The loop header's console offset in [`looping`].
const HEADER: u32 = 16;

fn lowered(native: &NativeProgram) -> HostShader {
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure_wide(&p, &HashSet::new()).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, native).expect("io::raise");
    let was = lower::TEST_HOST_WAVE.replace(Some(32));
    let lowered = lower::lower(&lower::Parts {
        native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    });
    lower::TEST_HOST_WAVE.set(was);
    let lowered = lowered.expect("lower");
    HostShader {
        stage: HwStage::Cs,
        dxil: lowered.dxil,
        user_data: lowered.user_data,
        samplers: lowered.samplers,
        static_samplers: Vec::new(),
        root_cbvs: lowered.root_cbvs,
        root_srvs: lowered.root_srvs,
        root_uavs: lowered.root_uavs,
        root_indexed_views: res.root_indexed_views,
        half_views: lowered.half_views,
    }
}

/// The program hash the tests translate under ([`super::with_program_hash`]).
const HASH: u64 = 0x0123_4567_89ab_cdef;

/// [`looping`] translated with the iteration limit at `limit` and the loop report `on` (slot 1).
fn translated(limit: u32, on: bool) -> HostShader {
    let was = (
        super::TEST_LOOP_LIMIT.replace(Some(limit)),
        super::TEST_LOOP_REPORT.replace(Some(on)),
        super::shader::LOOP_REPORT_SLOT_HERE.replace(Some(1)),
    );
    let shader = super::with_program_hash(HASH, || lowered(&looping()));
    super::TEST_LOOP_LIMIT.set(was.0);
    super::TEST_LOOP_REPORT.set(was.1);
    super::shader::LOOP_REPORT_SLOT_HERE.set(was.2);
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        let mut copy = shader.dxil.clone();
        v.validate(&mut copy).expect("DXIL validation failed");
    }
    shader
}

/// Each thread's v1 and the report buffer's dwords after `shader` ran with s0 = `s0`; none
/// without a device that takes it.
fn ran(shader: &HostShader, s0: u32) -> Option<(Vec<u32>, Vec<u32>)> {
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(host) = Host::new(false) else {
        eprintln!("no SM 6.6 hardware device; not run");
        return None;
    };
    let (root, pso) = match host.compute_pipeline(shader) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("the hardware device does not take this program: {e}; not run");
            return None;
        }
    };
    let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
    for u in &shader.user_data {
        if u.root == RootType::Constants && u.dword == 0 {
            ud[u.index as usize] = s0;
        }
    }
    let mut out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(ud))],
                views: &[View::RawUav(32), View::RawUav(super::LOOP_REPORT_ENTRIES * 4)],
                samplers: &[],
                groups: [1, 1, 1],
            },
        )
        .unwrap_or_else(|e| panic!("dispatch failed: {e}"));
    let report = out.pop().expect("the report's view");
    Some((out.pop().expect("the program's view"), report))
}

#[test]
fn a_loop_stopped_by_the_limit_reports_its_program_and_offset() {
    let shader = translated(16, true);
    let plain = translated(16, false);
    assert_ne!(shader.dxil, plain.dxil, "the report's store is in the translation");
    let (entry, words) = super::loop_report_entry(HASH, HEADER);
    assert_eq!(super::loop_report_read(words), Some((HASH, HEADER)));
    let Some((v1, report)) = ran(&shader, 0) else {
        return;
    };
    // (the limit stops the loop: every thread made 16 passes)
    assert_eq!(v1, vec![16; 32]);
    let at = entry as usize * 4;
    assert_eq!(report[at..at + 4], words, "entry {entry}");
    assert_eq!(report.iter().filter(|&&d| d != 0).count(), 4, "one entry stored");
    // A loop that ends by its own test stores nothing.
    let Some((v1, report)) = ran(&shader, 1) else {
        return;
    };
    assert_eq!(v1, vec![1; 32]);
    assert!(report.iter().all(|&d| d == 0), "nothing stored");
    eprintln!("ran on the hardware device: program {HASH:016x} loop {HEADER:#x} at entry {entry}");
}

#[test]
fn without_the_switch_a_capped_loop_stores_nothing() {
    let plain = translated(16, false);
    let Some((v1, report)) = ran(&plain, 0) else {
        return;
    };
    assert_eq!(v1, vec![16; 32]);
    assert!(report.iter().all(|&d| d == 0), "nothing stored");
}
