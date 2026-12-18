//! BTA: prints the binding interface of translated console programs (`.cdxil`, as
//! `LEONIDA_SHADER_SAVE` writes them) with the host settings of a run (below; `translate_cdxil` sets
//! those of a host with raw twins): what a replacement of the program's code may bind
//! (`shaders/replace/README.md`). `interface <file.cdxil>...`; with `INTERFACE_DXIL=<dir>` the
//! translation is also written there as `<stem>.dxil`.

use leonida_shader::native::StageIo;
use leonida_shader::{Container, FourCC, emit, native_programs};

fn main() {
    emit::set_host_max_wave(32);
    // The host's view heaps (`probe_view_limit` of leonida-gpu): `INTERFACE_HOST=twins` is a host
    // that takes heaps of 2^22 views (null slot 2,097,151, raw twins from 2,097,152); the default
    // is one that caps them at 1,000,000 (NVIDIA: null slot 999,999, no twins).
    if std::env::var_os("INTERFACE_HOST").is_some_and(|v| v == "twins") {
        emit::set_raw_views(1 << 21);
        emit::set_view_heap_limit((1 << 21) - 1);
    } else {
        emit::set_raw_views(0);
        emit::set_view_heap_limit(999_999);
    }
    emit::set_host_rdna(false);
    let out = std::env::var_os("INTERFACE_DXIL").map(std::path::PathBuf::from);
    for path in std::env::args().skip(1) {
        let path = std::path::PathBuf::from(path);
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        let c = Container::parse(&bytes).unwrap();
        let mut head = String::new();
        if let Some(part) = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) {
            for p in native_programs(part.data).unwrap() {
                if let StageIo::Cs(cs) = &p.io {
                    head = format!("wave64={} threads={:?} lds={}", p.wave64, cs.threads, cs.lds_bytes());
                }
            }
        }
        match emit::translate(&bytes) {
            Ok(h) => {
                println!("{stem}: {head} dxil_bytes={}", h.dxil.len());
                println!("  user data, {} dwords:", h.user_data_dwords());
                for u in &h.user_data {
                    println!("    dword {}: root parameter {} {:?} dword {}", u.index, u.slot, u.root, u.dword);
                }
                for (n, s) in h.samplers.iter().enumerate() {
                    println!("  s{n}: {:08x} {:08x} {:08x} {:08x}", s[0], s[1], s[2], s[3]);
                }
                println!("  root CBVs {:?}; root SRVs {:?}; root UAVs {:?}; picked views {}; half views {:?}", h.root_cbvs, h.root_srvs, h.root_uavs, h.root_indexed_views.len(), h.half_views);
                if let Some(out) = &out {
                    std::fs::write(out.join(format!("{stem}.dxil")), &h.dxil).unwrap();
                }
            }
            Err(e) => println!("{stem}: {head} ERROR {e}"),
        }
    }
}
