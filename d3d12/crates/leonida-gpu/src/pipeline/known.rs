//! Every pipeline the title has ever created, kept on disk
//! (`LEONIDA_PIPELINE_BOOK=1`), and their host pipelines made ahead of a run
//! (`leonida warm`), so that the driver's own cache on disk has them before
//! a draw asks for one.
//!
//! The title creates 84,000 pipelines while it loads and draws with some
//! 2,000 of them; which ones is known from earlier runs (`library`), and
//! those are made during loading. One met for the first time (a place never
//! seen, or everything after a change of the translator or of the driver) is
//! compiled when a draw wants it. Making all of them in the running title
//! (`LEONIDA_EARLY_ALL=1`) ended it inside the driver's compiler; made here,
//! a compiler that crashes or hangs ends a child process, costs that pipeline
//! alone and is named in `warm-bad.txt`.
//!
//! Two files beside the library, both only ever added to (a torn end is cut
//! off): `known-shaders.bin` (stage, hash, length, container) and
//! `known-pipelines.bin` (length, then the key, the shaders' stages and
//! hashes, and the graphics state). They hold the title's own code: they stay
//! in the cache folder.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

const SHADERS: &str = "known-shaders.bin";
const PIPELINES: &str = "known-pipelines.bin";
/// Stages by their number in the files.
const STAGES: [&str; 8] =
    ["vertex", "pixel", "domain", "hull", "geometry", "compute", "amplification", "mesh"];

/// `LEONIDA_PIPELINE_BOOK=1`: the pipelines the title creates are kept.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_PIPELINE_BOOK").is_some_and(|v| v == "1"))
}

pub use super::library::or_starter_list;

struct Book {
    dir: PathBuf,
    keys: HashSet<[u8; 16]>,
    shaders: HashSet<[u8; 32]>,
    /// Not yet written: shaders, then pipelines.
    new: [Vec<u8>; 2],
    added: usize,
}

static BOOK: OnceLock<Option<Mutex<Book>>> = OnceLock::new();

fn book() -> Option<&'static Mutex<Book>> {
    BOOK.get_or_init(|| {
        let dir = super::library::folder().filter(|_| on())?;
        std::fs::create_dir_all(&dir).ok()?;
        let mut keys = HashSet::new();
        let mut shaders = HashSet::new();
        let ends = [
            walk_shaders(&dir, |_, hash, _, _| drop(shaders.insert(hash))),
            walk_pipelines(&dir, |_, bytes| {
                keys.extend(bytes.first_chunk::<16>().copied());
            }),
        ];
        for (file, end) in [SHADERS, PIPELINES].iter().zip(ends) {
            let path = dir.join(file);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > end)
                && let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path)
            {
                let _ = f.set_len(end);
            }
        }
        tracing::info!(pipelines = keys.len(), shaders = shaders.len(), "title pipelines known from earlier runs");
        let spawned = std::thread::Builder::new().name("leonida-known".into()).spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                flush();
            }
        });
        spawned.ok()?;
        Some(Mutex::new(Book { dir, keys, shaders, new: Default::default(), added: 0 }))
    })
    .as_ref()
}

/// The title created a pipeline.
pub(super) fn note(key: &str, shaders: &[Arc<Shader>], graphics: Option<&GraphicsState>) {
    let Some(book) = book() else { return };
    let mut id = [0u8; 16];
    for (at, b) in id.iter_mut().enumerate() {
        *b = key.get(2 * at..2 * at + 2).and_then(|x| u8::from_str_radix(x, 16).ok()).unwrap_or(0);
    }
    let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
    if shaders.is_empty() || !book.keys.insert(id) {
        return;
    }
    let mut entry = id.to_vec();
    entry.push(shaders.len() as u8);
    for s in shaders {
        let hash = *blake3::hash(&s.container).as_bytes();
        let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u8;
        entry.push(stage);
        entry.extend(hash);
        if book.shaders.insert(hash) {
            let new = &mut book.new[0];
            new.push(stage);
            new.extend(hash);
            new.extend((s.container.len() as u32).to_le_bytes());
            new.extend(&s.container);
        }
    }
    entry.push(u8::from(graphics.is_some()));
    if let Some(g) = graphics {
        g.put(&mut entry);
    }
    book.new[1].extend((entry.len() as u32).to_le_bytes());
    book.new[1].extend(entry);
    book.added += 1;
}

/// Writes what was noted.
fn flush() {
    let Some(Some(book)) = BOOK.get() else { return };
    let (dir, new, added) = {
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        if book.added == 0 {
            return;
        }
        (book.dir.clone(), std::mem::take(&mut book.new), std::mem::take(&mut book.added))
    };
    for (file, bytes) in [SHADERS, PIPELINES].iter().zip(&new) {
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(file))
            .and_then(|mut f| f.write_all(bytes));
        if let Err(e) = written {
            tracing::warn!(error = %e, file, "title pipelines not written down");
            return;
        }
    }
    tracing::info!(pipelines = added, "title pipelines written down");
}

/// Calls `f` with each container's stage, hash, place and length; where the
/// last whole one ends.
fn walk_shaders(dir: &Path, mut f: impl FnMut(u8, [u8; 32], u64, u32)) -> u64 {
    let Ok(file) = std::fs::File::open(dir.join(SHADERS)) else { return 0 };
    let len = file.metadata().map_or(0, |m| m.len());
    let mut file = std::io::BufReader::new(file);
    let mut at = 0;
    let mut head = [0u8; 37];
    while file.read_exact(&mut head).is_ok() {
        let size = u32::from_le_bytes([head[33], head[34], head[35], head[36]]);
        if at + 37 + u64::from(size) > len || file.seek_relative(i64::from(size)).is_err() {
            break;
        }
        let mut hash = [0; 32];
        hash.copy_from_slice(&head[1..33]);
        f(head[0], hash, at + 37, size);
        at += 37 + u64::from(size);
    }
    at
}

/// Calls `f` with each pipeline's number and entry; where the last whole one
/// ends.
fn walk_pipelines(dir: &Path, mut f: impl FnMut(usize, &[u8])) -> u64 {
    walk_entries(&std::fs::read(dir.join(PIPELINES)).unwrap_or_default(), &mut f)
}

/// [`walk_pipelines`] over the file's bytes.
fn walk_entries(bytes: &[u8], mut f: impl FnMut(usize, &[u8])) -> u64 {
    let (mut at, mut n) = (0, 0);
    while let Some(head) = bytes.get(at..at + 4) {
        let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(entry) = bytes.get(at + 4..at + 4 + size) else { break };
        f(n, entry);
        (at, n) = (at + 4 + size, n + 1);
    }
    at as u64
}

/// The stage and container hash of each shader of a pipeline's entry; `None`: it is cut short.
fn entry_shaders(entry: &[u8]) -> Option<Vec<(u8, [u8; 32])>> {
    let (&count, rest) = entry.get(16..)?.split_first()?;
    let shaders = rest.get(..33 * usize::from(count))?;
    Some(shaders.chunks_exact(33).map(|s| (s[0], s[1..].try_into().unwrap_or([0; 32]))).collect())
}

/// BTA: the entries (as [`PIPELINES`] has them) of the pipelines of the starter list
/// ([`super::library::or_starter_list`]): keys, the hashes of their containers and their states, none of the title's
/// code. A new install has no book of its own before its first run, and made its first scene's pipelines in it, at
/// about 0.2 frames a second for six minutes (9 Dec 2026).
const FIRST_RECIPES: &[u8] = include_bytes!("first-pipelines.recipes");

/// BTA: the book a new install begins with: [`FIRST_RECIPES`], with their containers from the title's own files as
/// the shader precompile comes past them.
pub struct FirstBook {
    dir: PathBuf,
    wanted: HashSet<[u8; 32]>,
    found: Mutex<HashMap<[u8; 32], Vec<u8>>>,
}

impl FirstBook {
    /// `None` where `dir` has a book, or with `LEONIDA_STARTER_LIST=0`.
    pub fn new(dir: PathBuf) -> Option<FirstBook> {
        if dir.join(PIPELINES).exists() || !super::library::starter_list_on() {
            return None;
        }
        let mut wanted = HashSet::new();
        walk_entries(FIRST_RECIPES, |_, e| wanted.extend(entry_shaders(e).into_iter().flatten().map(|s| s.1)));
        Some(FirstBook { dir, wanted, found: Mutex::default() })
    }

    /// A container of the title's files.
    pub fn offer(&self, hash: &[u8; 32], container: &[u8]) {
        if self.wanted.contains(hash) {
            self.found.lock().unwrap_or_else(|e| e.into_inner()).insert(*hash, container.to_vec());
        }
    }

    /// Writes the book of those pipelines whose containers were all there: how many, and of how many.
    pub fn write(self) -> std::io::Result<(usize, usize)> {
        let found = self.found.into_inner().unwrap_or_else(|e| e.into_inner());
        let (mut shaders, mut pipelines) = (Vec::new(), Vec::new());
        let mut put = HashSet::new();
        let (mut whole, mut all) = (0, 0);
        walk_entries(FIRST_RECIPES, |_, e| {
            all += 1;
            let Some(stages) = entry_shaders(e).filter(|s| s.iter().all(|(_, h)| found.contains_key(h))) else { return };
            for (stage, hash) in stages {
                if put.insert(hash) {
                    let container = &found[&hash];
                    shaders.push(stage);
                    shaders.extend(hash);
                    shaders.extend((container.len() as u32).to_le_bytes());
                    shaders.extend(container);
                }
            }
            pipelines.extend((e.len() as u32).to_le_bytes());
            pipelines.extend(e);
            whole += 1;
        });
        if whole > 0 {
            std::fs::create_dir_all(&self.dir)?;
            // The pipelines last: without them there is no book, and the next start begins again.
            std::fs::write(self.dir.join(SHADERS), shaders)?;
            let part = self.dir.join("known-pipelines.part");
            std::fs::write(&part, pipelines)?;
            std::fs::rename(part, self.dir.join(PIPELINES))?;
        }
        Ok((whole, all))
    }
}

/// How many pipelines are known in `dir`.
pub fn count(dir: &Path) -> usize {
    let mut n = 0;
    walk_pipelines(dir, |_, _| n += 1);
    n
}

/// The key of each pipeline known in `dir`, as the early list has it.
pub fn keys(dir: &Path) -> Vec<String> {
    let mut all = Vec::new();
    walk_pipelines(dir, |_, e| {
        all.push(e.get(..16).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect());
    });
    all
}

/// Masked twins the precompile found: `key number row` lines, or `key -` for a key that is no twin
/// of a booked pipeline. Only ever appended to, so a line's place stays its number.
const MASKED: &str = "known-masked.txt";
/// Numbers from here up are masked twins (their line in [`MASKED`] among those that name one); those
/// below are pipelines of the book. Both only grow while processes of a precompile look.
const TWINS: usize = 1 << 40;
/// The vertex outputs a sample mask's position can come from that are tried.
const ROWS: u32 = 32;

/// The key of every pipeline that can be made, by its number: the book's, and the masked twins.
pub struct Keys {
    booked: Vec<String>,
    twins: Vec<String>,
}

impl Keys {
    pub fn numbers(&self) -> impl Iterator<Item = usize> + use<> {
        (0..self.booked.len()).chain(TWINS..TWINS + self.twins.len())
    }

    pub fn len(&self) -> usize {
        self.booked.len() + self.twins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl std::ops::Index<usize> for Keys {
    type Output = String;
    fn index(&self, n: usize) -> &String {
        match n.checked_sub(TWINS) {
            Some(t) => &self.twins[t],
            None => &self.booked[n],
        }
    }
}

/// The book's keys alone.
pub fn booked_keys(dir: &Path) -> Keys {
    Keys { booked: keys(dir), twins: Vec::new() }
}

/// The book's keys and those of the masked twins found before ([`find_twins`]).
pub fn all_keys(dir: &Path) -> Keys {
    Keys { booked: keys(dir), twins: twins(dir).into_iter().map(|t| t.0).collect() }
}

/// The twins in [`MASKED`]: key, book number, position row.
fn twins(dir: &Path) -> Vec<(String, usize, Option<u32>)> {
    let listed = std::fs::read_to_string(dir.join(MASKED)).unwrap_or_default();
    listed
        .split_inclusive('\n')
        .filter(|l| l.ends_with('\n'))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let (key, n, row) = (words.next()?, words.next()?.parse().ok()?, words.next()?);
            let row = match row {
                "none" => None,
                row => Some(row.parse().ok()?),
            };
            Some((key.to_owned(), n, row))
        })
        .collect()
}

/// The pipelines the title drew with that the book does not have are mostly masked twins
/// (`super::host_pipeline_masked`): the title never creates those, so the book never saw them, and a
/// precompile left each to be made in the world. A twin's key follows from the booked pipeline's and
/// the position row of its mask, so those of `used` that are new here are looked for among all of
/// both, and what is found is listed in [`MASKED`]. How many were found now.
pub fn find_twins<'a>(dir: &Path, used: impl Iterator<Item = &'a str>) -> usize {
    let listed = std::fs::read_to_string(dir.join(MASKED)).unwrap_or_default();
    let booked: HashSet<String> = keys(dir).into_iter().collect();
    // BTA: one not found is looked for again once the book has grown (its third word: the book's size then). A
    // title makes many of its pipelines only as it loads its world.
    let seen: HashSet<&str> = listed
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let key = words.next()?;
            let stale = words.next() == Some("-") && words.next().is_some_and(|n| n.parse() != Ok(booked.len()));
            (!stale).then_some(key)
        })
        .collect();
    let mut wanted: HashSet<&str> = used.filter(|k| !k.is_empty() && !seen.contains(k) && !booked.contains(*k)).collect();
    if wanted.is_empty() {
        return 0;
    }
    let mut places = HashMap::new();
    walk_shaders(dir, |stage, hash, at, len| drop(places.insert(hash, (stage, at, len))));
    let Ok(bytes) = std::fs::read(dir.join(SHADERS)) else { return 0 };
    // Each container's hash as keys have it, worked out once.
    let mut hashes: HashMap<[u8; 32], String> = HashMap::new();
    let mut found = String::new();
    let mut count = 0;
    walk_pipelines(dir, |n, entry| {
        if wanted.is_empty() {
            return;
        }
        let Some((&shaders, mut rest)) = entry.get(16..).and_then(<[u8]>::split_first) else { return };
        let mut stages = Vec::new();
        for _ in 0..shaders {
            let Some((head, after)) = rest.split_first_chunk::<33>() else { return };
            rest = after;
            let mut hash = [0; 32];
            hash.copy_from_slice(&head[1..]);
            let Some(&stage) = STAGES.get(usize::from(head[0])) else { return };
            if !hashes.contains_key(&hash) {
                let Some(&(_, at, len)) = places.get(&hash) else { return };
                let Some(container) = bytes.get(at as usize..at as usize + len as usize) else { return };
                hashes.insert(hash, super::shader(stage, container).hash.clone());
            }
            stages.push((stage, hash));
        }
        if !stages.iter().any(|s| s.0 == "pixel") {
            return;
        }
        let Some((&1, rest)) = rest.split_first() else { return };
        let Some(state) = GraphicsState::get(rest).map(|g| g.describe()) else { return };
        for row in std::iter::once(None).chain((0..ROWS).map(Some)) {
            let key = super::make::key_of(
                stages.iter().map(|(stage, hash)| {
                    let mask = (*stage == "pixel").then_some(leonida_shader::emit::PixelMask { position_row: row });
                    (*stage, hashes[hash].as_str(), mask)
                }),
                &state,
            );
            if let Some(key) = wanted.take(key.as_str()) {
                let row = row.map_or_else(|| "none".to_owned(), |r| r.to_string());
                found.push_str(&format!("{key} {n} {row}\n"));
                count += 1;
            }
        }
    });
    for key in wanted {
        found.push_str(&format!("{key} - {}\n", booked.len()));
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(MASKED))
        .and_then(|mut f| f.write_all(found.as_bytes()));
    match written {
        Ok(()) => count,
        Err(e) => {
            tracing::warn!(error = %e, "the masked twins found are not written down");
            0
        }
    }
}

/// What a driver's cached pipelines depend on besides the title's: the
/// translator with its settings, and the driver.
pub fn fingerprint() -> String {
    let mut h = blake3::Hasher::new();
    h.update(&crate::shader_cache::translation());
    if let Some(host) = crate::host::host() {
        h.update(&host.driver().to_le_bytes());
    }
    h.finalize().to_hex()[..16].to_owned()
}

/// The translations of earlier runs are in `dir` (the pipeline library is
/// not used: what is made here is the driver's to keep). The static
/// samplers the game has listed beside the library are made at their places
/// first, as the game makes them, so that the driver keeps what is made here
/// for the game's pipelines (`super::places::use_list`).
pub fn use_translations(dir: PathBuf) {
    super::places::use_list(dir.with_file_name("pipelines"));
    crate::shader_cache::use_shader_cache(dir);
}

/// Leonida: the pipeline library in `dir` is used as the game uses it ([`store`]). Before anything
/// makes the host device: the static samplers' places are then the game's, from the list beside it.
pub fn use_library(dir: PathBuf) {
    super::library::use_pipeline_cache(dir);
}

/// Leonida: writes the pipeline library if anything was stored in it ([`store`]).
pub fn save_library() {
    super::library::save(true);
}

/// Leonida: as [`make`], with the pipeline library in use ([`use_library`]), as the game makes
/// pipelines: each is loaded from the library by the name the game looks it up by, or made (from
/// the driver's cache, which [`make`]'s processes filled where it still has them) and stored there.
/// `jobs` threads make them, as the game's workers do: one at a time, 4,000 that the driver's cache
/// did not have took over 20 minutes. `each` is told, after each, its number, the milliseconds and
/// whether the pipeline is in the library now (`None`: it got no host pipeline).
///
/// The precompile's pipelines were left to the driver's own cache on disk, which the game's runs
/// did not take them from (no file of it written in the four minutes a run compiled 1,700
/// pipelines, run d287, 2026-12-01); the game loads from the library, saved at the end of a run.
pub fn store(dir: &Path, which: &[usize], jobs: usize, mut each: impl FnMut(usize, f64, Option<bool>)) {
    let source = Source::new(dir, which);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (told, hear) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        for _ in 0..jobs.clamp(1, which.len().max(1)) {
            let told = told.clone();
            let (source, next) = (&source, &next);
            s.spawn(move || {
                let Ok(mut file) = std::fs::File::open(dir.join(SHADERS)) else { return };
                while let Some(&n) = which.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    super::library::take_in_library();
                    let Some((ms, made)) = source.make(n, &mut file, || ()) else { continue };
                    let there = super::library::take_in_library();
                    if told.send((n, ms, made.then_some(there))).is_err() {
                        return;
                    }
                }
            });
        }
        drop(told);
        for (n, ms, there) in hear {
            each(n, ms, there);
        }
    });
}

/// What the pipelines of some numbers are made from.
struct Source {
    places: HashMap<[u8; 32], (u8, u64, u32)>,
    twins: Vec<(String, usize, Option<u32>)>,
    entries: HashMap<usize, Vec<u8>>,
}

impl Source {
    fn new(dir: &Path, which: &[usize]) -> Source {
        let mut places = HashMap::new();
        walk_shaders(dir, |stage, hash, at, len| drop(places.insert(hash, (stage, at, len))));
        let twins = twins(dir);
        let wanted: HashSet<usize> = which.iter().filter_map(|&n| Some(from(&twins, n)?.0)).collect();
        let mut entries = HashMap::new();
        walk_pipelines(dir, |n, bytes| {
            if wanted.contains(&n) {
                entries.insert(n, bytes.to_vec());
            }
        });
        Source { places, twins, entries }
    }

    /// Makes the host pipeline of number `n`, reading its shaders from `file`, and lets it go again;
    /// `before` runs once it is known that there is such a pipeline. The milliseconds, and whether
    /// there is one.
    fn make(&self, n: usize, file: &mut std::fs::File, before: impl FnOnce()) -> Option<(f64, bool)> {
        let (at, mask) = from(&self.twins, n)?;
        let entry = self.entries.get(&at)?;
        before();
        let mut read = |hash: &[u8; 32]| {
            let &(_, at, len) = self.places.get(hash)?;
            let mut bytes = vec![0; len as usize];
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut bytes).ok()?;
            Some(bytes)
        };
        let began = std::time::Instant::now();
        let made = parse(entry, &mut read)
            .and_then(|(mut shaders, g)| {
                if let Some(position_row) = mask {
                    let ps = shaders.iter().position(|s| s.stage == "pixel")?;
                    shaders[ps] = shaders[ps].masked(leonida_shader::emit::PixelMask { position_row });
                }
                HostPipeline::new(&shaders, g.as_deref())
            })
            .is_some();
        Some((began.elapsed().as_secs_f64() * 1e3, made))
    }
}

/// The book entry the number `n` is made from, and for a twin the position row of its mask.
fn from(twins: &[(String, usize, Option<u32>)], n: usize) -> Option<(usize, Option<Option<u32>>)> {
    match n.checked_sub(TWINS) {
        Some(t) => twins.get(t).map(|t| (t.1, Some(t.2))),
        None => Some((n, None)),
    }
}

/// Makes the host pipelines of those of `which` (numbers in the file) and
/// lets each go again: the driver's cache on disk keeps them. `each` is told
/// the number before, and what came of it after: milliseconds and whether
/// there is one.
pub fn make(dir: &Path, which: &[usize], mut each: impl FnMut(usize, Option<(f64, bool)>)) {
    let source = Source::new(dir, which);
    let Ok(mut file) = std::fs::File::open(dir.join(SHADERS)) else { return };
    for &n in which {
        if let Some(came) = source.make(n, &mut file, || each(n, None)) {
            each(n, Some(came));
        }
    }
}

#[allow(clippy::type_complexity)]
fn parse(
    entry: &[u8],
    read: &mut impl FnMut(&[u8; 32]) -> Option<Vec<u8>>,
) -> Option<(Vec<Arc<Shader>>, Option<Box<GraphicsState>>)> {
    let mut rest = entry.get(16..)?;
    let (&count, after) = rest.split_first()?;
    rest = after;
    let mut shaders = Vec::new();
    for _ in 0..count {
        let (head, after) = rest.split_first_chunk::<33>()?;
        rest = after;
        let mut hash = [0; 32];
        hash.copy_from_slice(&head[1..]);
        shaders.push(super::shader(STAGES.get(usize::from(head[0]))?, &read(&hash)?));
    }
    let (&graphics, rest) = rest.split_first()?;
    let g = match graphics {
        0 => None,
        _ => Some(Box::new(GraphicsState::get(rest)?)),
    };
    Some((shaders, g))
}

/// Calls `$f` with each number of a graphics state but its input elements',
/// as a place of 32 bits, in one order.
macro_rules! numbers {
    ($g:expr, $f:ident) => {{
        $f!($g.blend.AlphaToCoverageEnable.0);
        $f!($g.blend.IndependentBlendEnable.0);
        for t in &mut $g.blend.RenderTarget {
            $f!(t.BlendEnable.0);
            $f!(t.LogicOpEnable.0);
            $f!(t.SrcBlend.0);
            $f!(t.DestBlend.0);
            $f!(t.BlendOp.0);
            $f!(t.SrcBlendAlpha.0);
            $f!(t.DestBlendAlpha.0);
            $f!(t.BlendOpAlpha.0);
            $f!(t.LogicOp.0);
            $f!(t.RenderTargetWriteMask);
        }
        $f!($g.sample_mask);
        $f!($g.rasterizer.FillMode.0);
        $f!($g.rasterizer.CullMode.0);
        $f!($g.rasterizer.FrontCounterClockwise.0);
        $f!($g.rasterizer.DepthBias);
        $f!($g.rasterizer.DepthClipEnable.0);
        $f!($g.rasterizer.MultisampleEnable.0);
        $f!($g.rasterizer.AntialiasedLineEnable.0);
        $f!($g.rasterizer.ForcedSampleCount);
        $f!($g.rasterizer.ConservativeRaster.0);
        $f!($g.depth.DepthEnable.0);
        $f!($g.depth.DepthWriteMask.0);
        $f!($g.depth.DepthFunc.0);
        $f!($g.depth.StencilEnable.0);
        $f!($g.depth.StencilReadMask);
        $f!($g.depth.StencilWriteMask);
        for face in [&mut $g.depth.FrontFace, &mut $g.depth.BackFace] {
            $f!(face.StencilFailOp.0);
            $f!(face.StencilDepthFailOp.0);
            $f!(face.StencilPassOp.0);
            $f!(face.StencilFunc.0);
        }
        $f!($g.strip_cut.0);
        $f!($g.topology.0);
        $f!($g.targets.NumRenderTargets);
        for format in &mut $g.targets.RTFormats {
            $f!(format.0);
        }
        $f!($g.depth_format.0);
        $f!($g.samples.Count);
        $f!($g.samples.Quality);
    }};
}

impl GraphicsState {
    /// The state as bytes.
    fn put(&self, out: &mut Vec<u8>) {
        out.push(u8::from(self.depth_bounds));
        for f in [self.rasterizer.DepthBiasClamp, self.rasterizer.SlopeScaledDepthBias] {
            out.extend(f.to_le_bytes());
        }
        let mut plain = GraphicsState {
            blend: self.blend,
            sample_mask: self.sample_mask,
            rasterizer: self.rasterizer,
            depth: self.depth,
            strip_cut: self.strip_cut,
            topology: self.topology,
            targets: self.targets,
            depth_format: self.depth_format,
            samples: self.samples,
            ..Default::default()
        };
        macro_rules! write {
            ($x:expr) => {
                out.extend(($x as u32).to_le_bytes())
            };
        }
        numbers!(plain, write);
        out.push(self.inputs.len() as u8);
        for (e, name) in self.inputs.iter().zip(&self.names) {
            let name = name.as_bytes();
            out.push(name.len() as u8);
            out.extend(name);
            for v in [
                e.SemanticIndex,
                e.Format.0 as u32,
                e.InputSlot,
                e.AlignedByteOffset,
                e.InputSlotClass.0 as u32,
                e.InstanceDataStepRate,
            ] {
                out.extend(v.to_le_bytes());
            }
        }
    }

    fn get(bytes: &[u8]) -> Option<GraphicsState> {
        let mut g = GraphicsState::default();
        let (&bounds, mut rest) = bytes.split_first()?;
        g.depth_bounds = bounds != 0;
        let mut next = || {
            let (head, after) = rest.split_first_chunk::<4>()?;
            rest = after;
            Some(u32::from_le_bytes(*head))
        };
        g.rasterizer.DepthBiasClamp = f32::from_bits(next()?);
        g.rasterizer.SlopeScaledDepthBias = f32::from_bits(next()?);
        macro_rules! read {
            ($x:expr) => {
                $x = next()? as _
            };
        }
        numbers!(g, read);
        let (&count, mut rest) = rest.split_first()?;
        let mut elements = Vec::new();
        for _ in 0..count {
            let (&len, after) = rest.split_first()?;
            let (name, after) = after.split_at_checked(usize::from(len))?;
            let (numbers, after) = after.split_first_chunk::<24>()?;
            rest = after;
            let mut v = [0u32; 6];
            for (v, b) in v.iter_mut().zip(numbers.chunks_exact(4)) {
                *v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            elements.push((CString::new(name).ok()?, v));
        }
        g.names = elements.iter().map(|e| e.0.clone()).collect();
        g.inputs = g
            .names
            .iter()
            .zip(&elements)
            .map(|(name, (_, v))| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: v[0],
                Format: DXGI_FORMAT(v[1] as i32),
                InputSlot: v[2],
                AlignedByteOffset: v[3],
                InputSlotClass: D3D12_INPUT_CLASSIFICATION(v[4] as i32),
                InstanceDataStepRate: v[5],
            })
            .collect();
        Some(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The starter entries are whole, each has a key of the starter list or is a twin's base, and a book written from
    /// made-up containers is read back.
    #[test]
    fn a_first_book_holds_the_pipelines_whose_containers_were_found() {
        let dir = std::env::temp_dir().join(format!("leonida-first-book-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut first = None;
        let end = walk_entries(FIRST_RECIPES, |_, e| {
            let shaders = entry_shaders(e).expect("a whole entry");
            assert!(shaders.iter().all(|s| usize::from(s.0) < STAGES.len()));
            first.get_or_insert(shaders);
        });
        assert_eq!(end, FIRST_RECIPES.len() as u64);
        let book = FirstBook::new(dir.clone()).expect("no book yet");
        for (_, hash) in first.expect("entries") {
            book.offer(&hash, b"container");
        }
        book.offer(&[7; 32], b"not asked for");
        let (whole, all) = book.write().unwrap();
        assert!(whole >= 1 && whole < all);
        assert_eq!(count(&dir), whole);
        assert!(FirstBook::new(dir.clone()).is_none(), "there is a book now");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_state_comes_back_as_it_was() {
        let mut g = GraphicsState { sample_mask: 7, depth_bounds: true, ..Default::default() };
        g.rasterizer.DepthBias = -3;
        g.rasterizer.SlopeScaledDepthBias = 1.25;
        g.blend.RenderTarget[3].RenderTargetWriteMask = 5;
        g.depth.StencilReadMask = 9;
        g.targets.NumRenderTargets = 2;
        g.targets.RTFormats[1] = DXGI_FORMAT_R8_UNORM;
        g.depth_format = DXGI_FORMAT_D32_FLOAT;
        g.names = vec![CString::new("POSITION").unwrap(), CString::new("T").unwrap()];
        g.inputs = g
            .names
            .iter()
            .enumerate()
            .map(|(n, name)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: n as u32,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 2,
                AlignedByteOffset: D3D12_APPEND_ALIGNED_ELEMENT,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                InstanceDataStepRate: 4,
            })
            .collect();
        let mut bytes = Vec::new();
        g.put(&mut bytes);
        let back = GraphicsState::get(&bytes).expect("whole");
        assert_eq!(back.describe(), g.describe());
        assert!(GraphicsState::get(&bytes[..bytes.len() - 1]).is_none());
        assert!(GraphicsState::get(&bytes[..9]).is_none());
    }

    #[test]
    fn a_drawn_masked_twin_is_found_once_and_numbered_apart() {
        let dir = std::env::temp_dir().join(format!("leonida-twins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let container = [1u8, 2, 3, 4];
        let pixel = super::super::shader("pixel", &container);
        let held = *blake3::hash(&container).as_bytes();
        let stage = STAGES.iter().position(|&x| x == "pixel").unwrap() as u8;
        let mut shaders = vec![stage];
        shaders.extend(held);
        shaders.extend(4u32.to_le_bytes());
        shaders.extend(container);
        std::fs::write(dir.join(SHADERS), &shaders).unwrap();
        let g = GraphicsState::default();
        let mut entry = vec![7u8; 16];
        entry.push(1);
        entry.push(stage);
        entry.extend(held);
        entry.push(1);
        g.put(&mut entry);
        let mut book = (entry.len() as u32).to_le_bytes().to_vec();
        book.extend(entry);
        std::fs::write(dir.join(PIPELINES), &book).unwrap();
        let mask = leonida_shader::emit::PixelMask { position_row: Some(3) };
        let twin = super::super::make::Pending::new(vec![pixel.masked(mask)], Some(Box::new(g)));
        let used = [twin.key().to_owned(), "ab".repeat(16)];
        assert_eq!(find_twins(&dir, used.iter().map(String::as_str)), 1);
        assert_eq!(find_twins(&dir, used.iter().map(String::as_str)), 0);
        let all = all_keys(&dir);
        let numbers: Vec<usize> = all.numbers().collect();
        assert_eq!(numbers, [0, TWINS]);
        assert_eq!(all[TWINS], used[0]);
        assert_eq!(twins(&dir)[0].2, Some(3));
        assert_eq!(std::fs::read_to_string(dir.join(MASKED)).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What [`find_twins`] makes of a pipeline folder (`LEONIDA_TEST_KNOWN_DIR`: a copy; it is
    /// written to).
    #[test]
    #[ignore]
    fn twins_in_a_pipeline_folder() {
        let Some(dir) = std::env::var_os("LEONIDA_TEST_KNOWN_DIR").map(std::path::PathBuf::from) else { return };
        let early = std::fs::read_to_string(dir.join("early-pipelines.txt")).expect("early list");
        let began = std::time::Instant::now();
        let found = find_twins(&dir, early.lines());
        println!("{found} found in {:.1} s; {} numbers in all", began.elapsed().as_secs_f64(), all_keys(&dir).len());
    }

    #[test]
    fn a_torn_end_is_not_read() {
        let dir = std::env::temp_dir().join(format!("leonida-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = Vec::new();
        for n in 0..3u8 {
            bytes.extend(20u32.to_le_bytes());
            bytes.extend([n; 20]);
        }
        std::fs::write(dir.join(PIPELINES), &bytes[..bytes.len() - 5]).unwrap();
        assert_eq!(count(&dir), 2);
        assert_eq!(keys(&dir)[1], "01".repeat(16));
        assert_eq!(walk_pipelines(&dir, |_, _| ()), 48);
        let mut shader = vec![5u8];
        shader.extend([9; 32]);
        shader.extend(4u32.to_le_bytes());
        shader.extend([1, 2, 3, 4]);
        let one = shader.len() as u64;
        shader.extend_from_slice(&shader.clone()[..20]);
        std::fs::write(dir.join(SHADERS), &shader).unwrap();
        let mut seen = Vec::new();
        assert_eq!(walk_shaders(&dir, |stage, hash, at, len| seen.push((stage, hash[0], at, len))), one);
        assert_eq!(seen, [(5, 9, 37, 4)]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
