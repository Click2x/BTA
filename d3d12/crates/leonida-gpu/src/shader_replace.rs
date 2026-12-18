//! BTA (17 Dec 2026): compiled shaders of our own in place of the translator's code, for programs
//! named by hash. `LEONIDA_REPLACE=<hash>,<hash>` or `all`; unset, empty or `0`: none, the default.
//!
//! The replacements are VODKA 0.7.0's (`shaders/replace` of skuza-oss/vodka, by skuza, with the
//! work it carries from larpcity/larp; GPL-3.0-or-later), re-bound to this runtime's translation
//! interface, and one written here from the console listing (`87bf9e3f2bf2f052`):
//! `d3d12/shaders/replace/README.md` says how, which programs, and what each changes.
//! The loading here follows VODKA's `crates/larp-gpu/src/shader_replace.rs` in what it checks (a
//! container, no root signature, bindings the translation declares), written for this runtime.
//!
//! Only the code is replaced. The program is translated as ever, from the shader cache or into it
//! (`crate::shader_cache`, whose keys and entries no switch here touches), and the translation's
//! [`HostShader`] is kept, its `dxil` swapped for the compiled container. So the host's root
//! signature, user data and views are the translation's, and a replacement binds a subset of them.
//! A replaced program's pipeline is another pipeline to the pipeline library (it is named by its
//! code, `crate::pipeline::library`); no other program's changes.
//!
//! The containers are built in (`shaders/replace/compiled`, made by
//! `scripts/build-replacements.py` with dxc; [`BUILT_IN`]). `LEONIDA_REPLACE_DIR=<folder>` names a
//! folder whose `<hash>.compute.dxil` files come first, for trying a changed source without a
//! build of the program (compiled for the run's layout, below: `-D BTA_LAYOUT_TWINS` or not).
//!
//! A replacement is refused, with one line in the log, and the translation runs, when
//! - the program is not a compute program, or the run's translations are of neither layout
//!   the containers were compiled for ([`LAYOUTS`]: 32-lane waves and either the null slot at
//!   999,999 without raw twins, a card that caps view heaps at 1,000,000 views, NVIDIA; or the
//!   null slot at 2,097,151 and raw twins from 2,097,152), or constants are read as raw bytes
//!   (`LEONIDA_PORT_CBV=1`);
//! - the run scrubs NaN (`LEONIDA_NAN_SCRUB=1` or 2, as `scripts/play-nvidia.ps1` sets it) and
//!   the program's translation is one the scrub changes ([`SCRUB_FREE`] names those it does
//!   not): the replacement stores what it computes, NaN included.
//!   `LEONIDA_REPLACE_UNSCRUBBED=1` lets it run so;
//! - the container is not a signed DXIL container, or carries a root signature;
//! - its thread group is not the translation's (a packed program's is not,
//!   `LEONIDA_GROUP_PACK`);
//! - it binds a register the translation does not declare.
//!
//! What is not checked here, and is offline (`scripts/replace-check.py`): the views it takes from
//! the view heap (which table, which descriptor, slot or raw twin, as which kind), the user-data
//! dwords it reads, and its samplers' pairing. What nothing checks: that its code computes what
//! the console program computes; the README lists what is known of each.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use leonida_shader::emit::{HostShader, ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
use leonida_shader::{Container, FourCC, HwStage};

/// The host settings the built-in containers were compiled for, each replacement once per
/// layout (`leonida_shader::emit::host_settings`: wave, the view heap's null slot, the raw
/// twins' first slot; `shaders/replace/bta_views.hlsli` holds the same slots): the folder of
/// `shaders/replace/compiled` and the settings. Which one a run has is the card's
/// (`descriptor::host::probe_view_limit`): the first where view heaps are capped at 1,000,000
/// views (NVIDIA), the second where a heap of 2^22 is taken.
const LAYOUTS: [(&str, [u32; 3]); 2] = [("capped", [32, 999_999, 0]), ("twins", [32, (1 << 21) - 1, 1 << 21])];

macro_rules! built_in {
    ($($hash:literal $name:literal,)*) => {
        &[$((
            $hash,
            $name,
            [
                include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders/replace/compiled/capped/", $hash, ".compute.dxil")) as &[u8],
                include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders/replace/compiled/twins/", $hash, ".compute.dxil")) as &[u8],
            ],
        ),)*]
    };
}

/// The built-in replacements: the program's hash as the log names it, its name, the container
/// of each of [`LAYOUTS`].
/// Each has its source beside `compiled` (`shaders/replace/<hash>.compute.hlsl`); the test below
/// holds the two together.
const BUILT_IN: &[(&str, &str, [&[u8]; 2])] = built_in![
    "0908c3a85098c08c" "CS_CloudDensityField",
    "2dc364df5d3278b8" "CS_FinalGather_0_1_1_0",
    "34fb51b8a0312e82" "CS_ScreenProbes_TemporalResolve_ReflectiveCaustics",
    "87bf9e3f2bf2f052" "CS_BatchCullPreSkinnedMeshlets_ParaboloidShadows",
    "940c2635dc1312f4" "CS_FinalGather_1_1_1_0",
    "a25ed0e3d4d521ba" "CS_ProjectionIteration",
    "b8f3f7979d6bbc50" "CS_WriteRasterClassificationResults",
    "eae3498e6553afa8" "CS_CalcRasterClassificationListCounts",
    "f0c91b4d2578f5bf" "CS_GenerateMaterialMasks",
];

/// The built-in replacements of programs whose translation is the same bytes with and without
/// `LEONIDA_NAN_SCRUB=1` (in both layouts; translated both ways with the `interface` example and
/// compared): they store no float to an image. The other six store colours, which the scrub
/// makes 0 where they are NaN and their replacements do not.
const SCRUB_FREE: [&str; 3] = ["87bf9e3f2bf2f052", "b8f3f7979d6bbc50", "eae3498e6553afa8"];

/// Whether this run's translations scrub NaN (`leonida-shader`'s `LEONIDA_NAN_SCRUB`: 1 or 2)
/// and no `LEONIDA_REPLACE_UNSCRUBBED=1` waives it.
fn scrub_stands() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LEONIDA_NAN_SCRUB").is_ok_and(|v| v == "1" || v == "2")
            && !std::env::var("LEONIDA_REPLACE_UNSCRUBBED").is_ok_and(|v| v.trim() == "1")
    })
}

/// What `LEONIDA_REPLACE` asks for.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    None,
    All,
    /// Hashes or their beginnings, from 8 hex digits on.
    Named(Vec<String>),
}

/// Reads a `LEONIDA_REPLACE` value: the programs named, and what in it names none. Pure.
fn asked(value: Option<&str>) -> (Asked, Vec<String>) {
    let value = value.unwrap_or_default().trim().to_ascii_lowercase();
    if value.is_empty() || value == "0" {
        return (Asked::None, Vec::new());
    }
    if value == "all" || value == "1" {
        return (Asked::All, Vec::new());
    }
    let (named, refused): (Vec<String>, Vec<String>) = value
        .split(',')
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .partition(|h| (8..=16).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()));
    (if named.is_empty() { Asked::None } else { Asked::Named(named) }, refused)
}

impl Asked {
    fn names(&self, hash: &str) -> bool {
        match self {
            Asked::None => false,
            Asked::All => true,
            Asked::Named(names) => names.iter().any(|n| hash.starts_with(n.as_str())),
        }
    }
}

struct State {
    asked: Asked,
    dir: Option<PathBuf>,
    /// Per program looked at: whether its replacement was used (said once in the log).
    said: Mutex<HashMap<String, bool>>,
}

fn state() -> &'static State {
    static STATE: OnceLock<State> = OnceLock::new();
    STATE.get_or_init(|| {
        let (asked, refused) = asked(std::env::var("LEONIDA_REPLACE").ok().as_deref());
        if !refused.is_empty() {
            tracing::warn!(?refused, "LEONIDA_REPLACE: not `all` nor shader hashes (8 to 16 hex digits each): left out");
        }
        let dir = std::env::var_os("LEONIDA_REPLACE_DIR").map(PathBuf::from);
        if asked != Asked::None {
            if let Asked::Named(names) = &asked {
                for n in names {
                    if !BUILT_IN.iter().any(|(h, ..)| h.starts_with(n.as_str())) && dir.is_none() {
                        tracing::warn!(program = %n, "LEONIDA_REPLACE: no built-in replacement of this program");
                    }
                }
            }
            tracing::info!(
                ?asked,
                built_in = BUILT_IN.len(),
                dir = ?dir,
                "shader replacements (LEONIDA_REPLACE): the named programs run compiled code of ours in place of their translation's"
            );
        }
        State { asked, dir, said: Mutex::new(HashMap::new()) }
    })
}

/// The translation `host` of `container`'s program, with its code replaced when
/// `LEONIDA_REPLACE` names the program and its replacement passes ([`check`]); `host` itself
/// otherwise.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn apply(container: &[u8], host: HostShader) -> HostShader {
    let state = state();
    if state.asked == Asked::None {
        return host;
    }
    let digest = blake3::hash(container).to_hex();
    let hash = &digest[..16];
    if !state.asked.names(hash) {
        return host;
    }
    let loose = state.dir.as_ref().and_then(|dir| {
        let path = dir.join(format!("{hash}.compute.dxil"));
        match std::fs::read(&path) {
            Ok(bytes) => Some((bytes, path.display().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                tracing::warn!(hash, path = %path.display(), error = %e, "shader replacement not read");
                None
            }
        }
    });
    let built_in = BUILT_IN.iter().find(|(h, ..)| *h == hash);
    let settings = leonida_shader::emit::host_settings();
    let layout = LAYOUTS.iter().position(|l| l.1 == settings[..3]);
    let (bytes, from, name) = match (loose, built_in) {
        (Some((bytes, path)), b) => (bytes, path, b.map_or("", |b| b.1)),
        (None, Some((_, name, bytes))) => {
            (bytes[layout.unwrap_or(0)].to_vec(), format!("built in ({})", LAYOUTS[layout.unwrap_or(0)].0), *name)
        }
        (None, None) => return host,
    };
    let verdict = if layout.is_none() {
        Err(format!("this run's translations are for other host settings ({settings:?}; the replacements: {LAYOUTS:?})"))
    } else if leonida_shader::emit::constants_raw() {
        Err("constants are read as raw bytes in this run (LEONIDA_PORT_CBV=1)".to_owned())
    } else if scrub_stands() && !SCRUB_FREE.contains(&hash) {
        Err("this run scrubs NaN (LEONIDA_NAN_SCRUB) and the replacement does not: LEONIDA_REPLACE_UNSCRUBBED=1 runs it without".to_owned())
    } else {
        check(&host, &bytes)
    };
    let mut said = state.said.lock().unwrap_or_else(|e| e.into_inner());
    let first = !said.contains_key(hash);
    match verdict {
        Ok(()) => {
            if first {
                tracing::info!(
                    hash,
                    name,
                    from = %from,
                    bytes = bytes.len(),
                    translation_bytes = host.dxil.len(),
                    blake3 = %blake3::hash(&bytes).to_hex(),
                    "shader replaced (LEONIDA_REPLACE)"
                );
            }
            said.insert(hash.to_owned(), true);
            HostShader { dxil: bytes, ..host }
        }
        Err(why) => {
            if first {
                tracing::warn!(hash, name, from = %from, why = %why, "shader replacement refused: the translation runs");
            }
            said.insert(hash.to_owned(), false);
            host
        }
    }
}

/// A resource bound by register, as `PSV0` lists it: its type (1 sampler, 2 constant buffer,
/// 3 to 5 SRV, 6 to 9 UAV), space and registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Binding {
    kind: u32,
    space: u32,
    lower: u32,
    upper: u32,
}

/// What a container's `PSV0` says of a compute program: its thread group and bindings.
#[derive(Debug, PartialEq, Eq)]
struct Psv {
    threads: [u32; 3],
    bindings: Vec<Binding>,
}

/// Reads `PSV0` (runtime info version 2 or later, which holds the thread group). Pure.
fn psv(part: &[u8]) -> Result<Psv, String> {
    let word = |at: usize| -> Result<u32, String> {
        part.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
            .ok_or_else(|| "its PSV0 part is cut short".to_owned())
    };
    let info = word(0)? as usize;
    if info < 48 {
        return Err(format!("its PSV0 runtime info is {info} bytes: older than version 2, no thread group"));
    }
    let threads = [word(4 + 36)?, word(4 + 40)?, word(4 + 44)?];
    let mut at = 4 + info;
    let count = word(at)? as usize;
    at += 4;
    let mut bindings = Vec::new();
    if count > 0 {
        let size = word(at)? as usize;
        at += 4;
        if size < 16 || count > 4096 {
            return Err("its PSV0 resource list is not one this reads".to_owned());
        }
        for k in 0..count {
            let b = at + k * size;
            bindings.push(Binding { kind: word(b)?, space: word(b + 4)?, lower: word(b + 8)?, upper: word(b + 12)? });
        }
    }
    Ok(Psv { threads, bindings })
}

/// Whether the compiled container `bytes` can stand for the code of the translation `host`:
/// why not, otherwise. Pure.
fn check(host: &HostShader, bytes: &[u8]) -> Result<(), String> {
    if host.stage != HwStage::Cs {
        return Err("not a compute program".to_owned());
    }
    let theirs = Container::parse(bytes).map_err(|e| format!("not a DXIL container: {e}"))?;
    if theirs.part(FourCC::DXIL).is_none() {
        return Err("no DXIL part".to_owned());
    }
    if theirs.digest == [0; 16] {
        return Err("the container is not signed (compiled without validation)".to_owned());
    }
    if theirs.part(FourCC::RTS0).is_some() {
        return Err("it carries a root signature".to_owned());
    }
    let ours = Container::parse(&host.dxil).map_err(|e| format!("the translation is not a container: {e}"))?;
    let part = |c: &Container<'_>, whose: &str| c.part(FourCC::PSV0).map(|p| p.data.to_vec()).ok_or_else(|| format!("{whose} has no PSV0 part"));
    let ours = psv(&part(&ours, "the translation")?)?;
    let theirs = psv(&part(&theirs, "it")?)?;
    if ours.threads != theirs.threads {
        return Err(format!("its thread group is {:?}, the translation's {:?}", theirs.threads, ours.threads));
    }
    for b in &theirs.bindings {
        let declared = match (b.kind, b.space) {
            // user data
            (2, USER_DATA_SPACE) => b.lower == 0 && b.upper == 0 && !host.user_data.is_empty(),
            // a root constant buffer
            (2, ROOT_CBV_SPACE) => b.lower == b.upper && u8::try_from(b.lower).is_ok_and(|r| host.root_cbvs.contains(&r)),
            // immediate samplers
            (1, SAMPLER_SPACE) => (b.upper as usize) < host.static_samplers.len(),
            // root SRVs and UAVs, raw
            (4, ROOT_CBV_SPACE) => b.lower == b.upper && u8::try_from(b.lower).is_ok_and(|r| host.root_srvs.contains(&r)),
            (7, ROOT_CBV_SPACE) => b.lower == b.upper && u8::try_from(b.lower).is_ok_and(|r| host.root_uavs.contains(&r)),
            _ => false,
        };
        if !declared {
            return Err(format!(
                "it binds a resource of type {} at register {}..{} space {}, which the translation does not declare",
                b.kind, b.lower, b.upper, b.space
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_names_programs_by_hash_or_all() {
        assert_eq!(asked(None), (Asked::None, vec![]));
        assert_eq!(asked(Some("")), (Asked::None, vec![]));
        assert_eq!(asked(Some("0")), (Asked::None, vec![]));
        assert_eq!(asked(Some(" ALL ")), (Asked::All, vec![]));
        let (a, refused) = asked(Some("B8F3F7979D6BBC50, eae3498e, xyz, 1234"));
        assert_eq!(a, Asked::Named(vec!["b8f3f7979d6bbc50".to_owned(), "eae3498e".to_owned()]));
        assert_eq!(refused, vec!["xyz".to_owned(), "1234".to_owned()]);
        assert!(a.names("eae3498e6553afa8"));
        assert!(a.names("b8f3f7979d6bbc50"));
        assert!(!a.names("a25ed0e3d4d521ba"));
        assert!(Asked::All.names("a25ed0e3d4d521ba"));
        assert!(!Asked::None.names("a25ed0e3d4d521ba"));
        // (what names nothing asks for nothing)
        assert_eq!(asked(Some("xyz")).0, Asked::None);
    }

    /// The registers a built-in replacement may bind: user data and immediate samplers, and, for
    /// the one program that picks views from the whole heap (`87bf9e3f2bf2f052`), the host's
    /// strides by slot, a raw root SRV (`leonida_shader::emit::SLOT_STRIDES`). No other of the
    /// nine programs has a root view.
    fn only_user_data_and_samplers(hash: &str, p: &Psv) -> bool {
        let strides = u32::from(leonida_shader::emit::SLOT_STRIDES);
        p.bindings.iter().all(|b| {
            matches!((b.kind, b.space), (2, 0) if b.lower == 0 && b.upper == 0)
                || matches!((b.kind, b.space), (1, 0))
                || (hash == "87bf9e3f2bf2f052" && (b.kind, b.space, b.lower, b.upper) == (4, ROOT_CBV_SPACE, strides, strides))
        })
    }

    #[test]
    fn built_in_replacements_are_signed_containers_binding_only_user_data_and_samplers() {
        let mut hashes: Vec<&str> = BUILT_IN.iter().map(|b| b.0).collect();
        hashes.dedup();
        assert_eq!(hashes.len(), BUILT_IN.len());
        assert!(hashes.windows(2).all(|w| w[0] < w[1]), "kept in order");
        for (hash, name, bytes) in BUILT_IN.iter().flat_map(|(h, n, b)| b.iter().map(move |b| (h, n, b))) {
            let c = Container::parse(bytes).unwrap_or_else(|e| panic!("{hash} {name}: {e}"));
            assert_ne!(c.digest, [0; 16], "{hash}: signed");
            assert!(c.part(FourCC::DXIL).is_some(), "{hash}");
            assert!(c.part(FourCC::RTS0).is_none(), "{hash}: no root signature");
            let p = psv(c.part(FourCC::PSV0).expect("PSV0").data).unwrap_or_else(|e| panic!("{hash}: {e}"));
            assert!(p.threads.iter().all(|&n| n > 0), "{hash}: {:?}", p.threads);
            assert!(only_user_data_and_samplers(hash, &p), "{hash}: {:?}", p.bindings);
            if *hash == "87bf9e3f2bf2f052" {
                assert!(p.bindings.iter().any(|b| b.kind == 4), "{hash}: it reads the strides: {:?}", p.bindings);
            }
        }
    }

    /// FNV-1a, 64 bits: the manifest's sum of a file, which `scripts/build-replacements.py`
    /// computes the same way (it tells a changed file, nothing more).
    fn fnv(parts: &[&[u8]]) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for part in parts {
            for &b in *part {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        format!("{h:016x}")
    }

    /// `compiled/MANIFEST` holds, per replacement, the sum of its source with every file the
    /// source includes, and the sum of the container compiled from it, as
    /// `scripts/build-replacements.py` wrote them: a source changed without a new container, or
    /// a container of another source, fails here.
    #[test]
    fn built_in_replacements_are_the_ones_compiled_from_their_sources() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
        let manifest = std::fs::read_to_string(dir.join("compiled/MANIFEST")).expect("compiled/MANIFEST");
        let text = |name: &str| -> Vec<u8> {
            // (line endings as they are in every checkout)
            std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}")).into_iter().filter(|&b| b != 13).collect()
        };
        let mut seen = 0;
        for line in manifest.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [layout, hash, source, container, includes @ ..] = fields.as_slice() else { panic!("{line}") };
            let layout = LAYOUTS.iter().position(|l| l.0 == *layout).unwrap_or_else(|| panic!("{line}"));
            let (_, _, bytes) = BUILT_IN.iter().find(|b| b.0 == *hash).unwrap_or_else(|| panic!("{hash} is not built in"));
            let bytes = bytes[layout];
            assert_eq!(fnv(&[bytes]), *container, "{hash}: the container is not the manifest's");
            let mut texts = vec![text(&format!("{hash}.compute.hlsl"))];
            texts.extend(includes.iter().map(|i| text(i)));
            let parts: Vec<&[u8]> = texts.iter().map(Vec::as_slice).collect();
            assert_eq!(fnv(&parts), *source, "{hash}: its source changed since it was compiled (scripts/build-replacements.py)");
            seen += 1;
        }
        assert_eq!(seen, 2 * BUILT_IN.len(), "every built-in replacement is in the manifest, once per layout");
    }

    fn translation_of(threads: [u32; 3], samplers: usize) -> HostShader {
        // A container with the parts `check` reads: PSV0 with the thread group and a user-data
        // binding, and an empty DXIL part.
        let mut info = vec![0u8; 48];
        for (k, n) in threads.into_iter().enumerate() {
            info[36 + 4 * k..40 + 4 * k].copy_from_slice(&n.to_le_bytes());
        }
        let mut psv = 48u32.to_le_bytes().to_vec();
        psv.extend(&info);
        psv.extend(1u32.to_le_bytes());
        psv.extend(24u32.to_le_bytes());
        for w in [2u32, 0, 0, 0, 0, 0] {
            psv.extend(w.to_le_bytes());
        }
        HostShader {
            stage: HwStage::Cs,
            dxil: container(&[(b"PSV0", &psv), (b"DXIL", &[0; 4])]),
            user_data: vec![leonida_shader::emit::UserData { index: 4, slot: 0, root: leonida_shader::RootType::Table, dword: 0 }],
            samplers: vec![[0; 4]; samplers],
            static_samplers: vec![
                leonida_shader::emit::StaticSampler { filter: 0, address: [1; 3], mip_lod_bias: 0.0, max_anisotropy: 0, comparison: 0, border: 0, min_lod: 0.0, max_lod: 0.0 };
                samplers
            ],
            root_cbvs: vec![],
            root_srvs: vec![],
            root_uavs: vec![],
            root_indexed_views: vec![],
            half_views: vec![],
        }
    }

    /// A DXBC container of `parts`, with a digest that is not zero.
    fn container(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut out = b"DXBC".to_vec();
        out.extend([7u8; 16]);
        out.extend(1u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        let size_at = out.len();
        out.extend(0u32.to_le_bytes());
        out.extend((parts.len() as u32).to_le_bytes());
        let mut at = out.len() + 4 * parts.len();
        for (_, data) in parts {
            out.extend((at as u32).to_le_bytes());
            at += 8 + data.len();
        }
        for (name, data) in parts {
            out.extend(*name);
            out.extend((data.len() as u32).to_le_bytes());
            out.extend(*data);
        }
        let size = out.len() as u32;
        out[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
        out
    }

    #[test]
    fn a_replacement_must_keep_the_thread_group_and_bind_what_the_translation_declares() {
        let (hash, _, bytes) = BUILT_IN.iter().find(|b| b.0 == "eae3498e6553afa8").expect("built in");
        // CS_CalcRasterClassificationListCounts: 1024 threads, user data, no sampler.
        let bytes = bytes[0];
        assert_eq!(check(&translation_of([1024, 1, 1], 0), bytes), Ok(()), "{hash}");
        let why = check(&translation_of([32, 1, 1], 0), bytes).unwrap_err();
        assert!(why.contains("thread group"), "{why}");
        // A program with samplers: refused where the translation has fewer.
        let (_, _, sampled) = BUILT_IN.iter().find(|b| b.0 == "2dc364df5d3278b8").expect("built in");
        let sampled = sampled[1];
        assert_eq!(check(&translation_of([8, 4, 1], 2), sampled), Ok(()));
        let why = check(&translation_of([8, 4, 1], 1), sampled).unwrap_err();
        assert!(why.contains("does not declare"), "{why}");
        // No user data in the translation: the replacement's b0 is not declared.
        let mut bare = translation_of([1024, 1, 1], 0);
        bare.user_data.clear();
        assert!(check(&bare, bytes).is_err());
        // Not a compute program; not a container; a root signature; unsigned.
        let mut pixel = translation_of([1024, 1, 1], 0);
        pixel.stage = HwStage::Ps;
        assert!(check(&pixel, bytes).is_err());
        assert!(check(&translation_of([1024, 1, 1], 0), b"nothing").is_err());
        let ours = translation_of([1024, 1, 1], 0);
        let psv0 = Container::parse(&ours.dxil).unwrap().part(FourCC::PSV0).unwrap().data.to_vec();
        let rooted = container(&[(b"PSV0", &psv0), (b"DXIL", &[0; 4]), (b"RTS0", &[0; 4])]);
        assert!(check(&ours, &rooted).unwrap_err().contains("root signature"));
        let mut unsigned = container(&[(b"PSV0", &psv0), (b"DXIL", &[0; 4])]);
        unsigned[4..20].fill(0);
        assert!(check(&ours, &unsigned).unwrap_err().contains("not signed"));
    }
}
