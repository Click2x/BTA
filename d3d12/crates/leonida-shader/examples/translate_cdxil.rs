//! Offline translation of console shader containers (`.cdxil`, as
//! `LEONIDA_SHADER_SAVE` writes them) with the host settings of the
//! NVIDIA run: waves of 32, a view heap of 2^21 slots with raw twins, no
//! RDNA shortcuts.
//!
//! (`TRANSLATE_VALIDATE=1` with `--census` runs each translation through dxil.dll's validator and
//! prints `INVALID` lines for the ones it refuses.)
//!
//! `LEONIDA_RT_SITES=<hash>,<hash>` (and `LEONIDA_RT_6D7F=1`, `LEONIDA_RT_SHADOWS=1`): as in a run
//! (`leonida-gpu`'s `shader_cache`), the listed
//! structure walks of these programs become host ray queries (`FormsFor::rt_sites`). Here a
//! program's hash is the first 16 hex digits of its file's name, as `LEONIDA_SHADER_SAVE`
//! names them.
//!
//! `translate_cdxil <out dir> <file.cdxil>...` writes `<stem>.dxil` (the
//! translation) and `<stem>.s` (the console code in SP3 text, with the
//! program's wave size, threads and LDS in a header) and prints a line of
//! counts per shader. Shaders are the user's own: nothing here is kept in
//! the repository.

use leonida_shader::native::StageIo;
use leonida_shader::{Container, FourCC, emit, gfx10, native_programs};

fn main() {
    let mut args = std::env::args().skip(1);
    // `--census <out dir> files...`: one TSV line per shader, no files written
    let census_only = std::env::args().nth(1).as_deref() == Some("--census");
    if census_only {
        args.next();
        // SAFETY: before any other thread exists
        unsafe { std::env::set_var("LEONIDA_SHADER_CENSUS", "1") };
    }
    let out = std::path::PathBuf::from(args.next().expect("out dir"));
    // `--validate` (with `--census`): each translation also goes through dxil.dll's validator
    let validate = std::env::var_os("TRANSLATE_VALIDATE").is_some();
    #[cfg(windows)]
    let mut validator = validate
        .then(|| emit::validator::Validator::load(emit::validator::Validator::default_path().as_deref()).expect("dxil.dll"));
    std::fs::create_dir_all(&out).unwrap();
    emit::set_host_max_wave(32);
    emit::set_raw_views(1 << 21);
    emit::set_view_heap_limit((1 << 21) - 1);
    emit::set_host_rdna(false);
    for path in args {
        let path = std::path::PathBuf::from(path);
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        let c = Container::parse(&bytes).unwrap();
        let mut head = String::new();
        let mut native_insts = 0usize;
        if let Some(part) = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) {
            for p in native_programs(part.data).unwrap() {
                let mut text = String::new();
                if let StageIo::Cs(cs) = &p.io {
                    head = format!(
                        "wave64={} threads={:?} lds={} vgprs={}",
                        p.wave64,
                        cs.threads,
                        cs.lds_bytes(),
                        p.vgprs
                    );
                }
                text.push_str(&format!("; {:?} {head}\n", p.stage));
                if let Ok(insts) = gfx10::decode(&p.code) {
                    native_insts = insts.len();
                    for i in &insts {
                        text.push_str(&format!("{:04x}: {}\n", i.offset, i.text(p.wave64)));
                    }
                }
                if !census_only {
                    std::fs::write(out.join(format!("{stem}.s")), text).unwrap();
                }
            }
        }
        let t = std::time::Instant::now();
        // `TRANSLATE_MESH_RECORDS=1`: as a writer of mesh dispatch records (`FormsFor::mesh_records`).
        let forms = emit::FormsFor {
            mesh_records: std::env::var_os("TRANSLATE_MESH_RECORDS").is_some(),
            rt_sites: rt_sites(&stem),
            // `TRANSLATE_TEXEL_CENTRES=1`: level samples at texel centres (`FormsFor::texel_centres`).
            texel_centres: std::env::var_os("TRANSLATE_TEXEL_CENTRES").is_some(),
            ..Default::default()
        };
        match emit::with_forms_for(forms, || emit::translate(&bytes)) {
            Ok(h) if census_only => {
                #[cfg(windows)]
                if let Some(v) = validator.as_mut() {
                    let mut copy = h.dxil.clone();
                    if let Err(e) = v.validate(&mut copy) {
                        println!("{stem}	INVALID	{}", e.lines().next().unwrap_or(""));
                        continue;
                    }
                }
                let c = emit::census::take(&h.dxil).unwrap_or_default();
                let counts: Vec<String> = c.counts.iter().map(|n| n.to_string()).collect();
                // (with LEONIDA_GROUP_PACK: the packing of the program, or why not)
                let packed = h
                    .user_data
                    .iter()
                    .find(|u| u.root == leonida_shader::native::RootType::Other(emit::USER_PACK_GROUPS))
                    .map_or_else(|| format!("0 {}", emit::take_pack_why().unwrap_or("").replace(' ', "_")), |u| format!("{} -", u.dword));
                println!("{stem}	{}	{native_insts}	{}	{}	pack	{packed}", head.replace(' ', ","), h.dxil.len(), counts.join("	"));
            }
            Ok(h) => {
                std::fs::write(out.join(format!("{stem}.dxil")), &h.dxil).unwrap();
                println!(
                    "{stem}: {head} native_insts={native_insts} dxil_bytes={} ({} ms)",
                    h.dxil.len(),
                    t.elapsed().as_millis()
                );
            }
            Err(e) if census_only => println!("{stem}	ERR	{e}"),
            Err(e) => println!("{stem}: {head} native_insts={native_insts} ERROR {e}"),
        }
    }
}

/// The program's hash when `LEONIDA_RT_SITES` names it and the translator lists it
/// (`FormsFor::rt_sites`): the file's name begins with the hash.
fn rt_sites(stem: &str) -> Option<u64> {
    let hash = stem.get(..16)?;
    // (`LEONIDA_RT_6D7F=1`: 6d7fe7745ab9c6d8 as if named, as in a run)
    if hash == "6d7fe7745ab9c6d8" && std::env::var("LEONIDA_RT_6D7F").is_ok_and(|v| v.trim() == "1") {
        return Some(0x6d7f_e774_5ab9_c6d8).filter(|&h| emit::rt_sites_listed(h));
    }
    // (`LEONIDA_RT_SHADOWS=1`: the shadow programs, as in a run)
    const SHADOWS: [&str; 7] = [
        "0873f80dd84a3c5c",
        "32ed072b9f845048",
        "559d9f0184e15fe3",
        "17829ac71aab4e8d",
        "a1b20bc47e3c9597",
        "afeea48bbb9913ad",
        "e8c962358d862e3f",
    ];
    if SHADOWS.contains(&hash) && std::env::var("LEONIDA_RT_SHADOWS").is_ok_and(|v| v.trim() == "1") {
        return u64::from_str_radix(hash, 16).ok().filter(|&h| emit::rt_sites_listed(h));
    }
    let names = std::env::var("LEONIDA_RT_SITES").ok()?;
    let named = names.split(',').map(|h| h.trim().to_ascii_lowercase()).any(|h| !h.is_empty() && hash.starts_with(h.as_str()) && h.len() >= 8);
    let hash = u64::from_str_radix(hash, 16).ok()?;
    (named && emit::rt_sites_listed(hash)).then_some(hash)
}
