//! `leonida warm`: host pipelines made ahead of a run (`known_pipelines`), in
//! processes of their own: a compiler that crashes or hangs costs one pipeline.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use leonida_hle::known_pipelines as known;

/// Pipelines a process makes before another takes its place: the compiler's
/// and the translations' memory goes with it.
const AT_ONCE: usize = 40;
/// A pipeline that takes longer is taken for one the compiler hangs on.
const LONGEST: Duration = Duration::from_secs(180);

/// As the runs count one that takes long.
const SLOW_MS: f64 = 1000.0;

fn folder() -> Result<PathBuf> {
    let cfg = leonida_core::Config::load()?;
    Ok(cfg.cache_subdir("shaders")?.with_file_name("pipelines"))
}

pub fn run(
    jobs: Option<usize>,
    limit: Option<usize>,
    again: bool,
    used: bool,
    these: Option<String>,
    first: Option<usize>,
    store: bool,
) -> Result<()> {
    let dir = folder()?;
    if let Some(these) = these {
        return if store { store_these(&dir, &these) } else { make(&dir, &these) };
    }
    let began = Instant::now();
    leonida_hle::known_pipelines::use_translations(dir.with_file_name("shaders"));
    let fingerprint = known::fingerprint();
    // Leonida: the driver keeps a cache on disk for each name a process runs under (the launcher's
    // `leonida_sm.exe` beside `leonida.exe`), so what was made is noted for the name it was made under.
    let mark = driver_mark(&fingerprint);
    // Those in the pipeline library already are not compiled here: the store loads them under this
    // name, which fills the name's cache in a fraction of the time ([`store_in_library`]).
    let in_library = library_done(&dir, &fingerprint);
    let done_file = dir.join("warm-done.txt");
    let bad_file = dir.join("warm-bad.txt");
    let slow_file = dir.join("slow-pipelines.txt");
    let early = known::or_starter_list(std::fs::read_to_string(dir.join("early-pipelines.txt")).unwrap_or_default());
    // Leonida: pipelines drawn with that the title never created (masked twins) are looked for first.
    if twins_on() {
        let looked = Instant::now();
        let found = known::find_twins(&dir, early.lines());
        if found > 0 {
            println!("{found} masked pipelines of earlier runs found in {:.0} s", looked.elapsed().as_secs_f64());
        }
    }
    let keys = if twins_on() { known::all_keys(&dir) } else { known::booked_keys(&dir) };
    let listed = std::fs::read_to_string(&done_file).unwrap_or_default();
    let mut done: HashSet<&str> = HashSet::new();
    for line in listed.lines() {
        if let Some((of, key)) = line.split_once(' ')
            && of == mark
        {
            done.insert(key);
        }
    }
    let bad = std::fs::read_to_string(&bad_file).unwrap_or_default();
    let bad: HashSet<&str> = bad.lines().filter_map(|l| l.split(' ').next()).collect();
    // The list is in the order the title first asked for each pipeline (BTA): its position is the
    // order they are made in, and --first N keeps the first N of it (the opening of the game).
    let mut early_at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for line in early.lines().filter(|l| !l.is_empty()) {
        let at = early_at.len();
        early_at.entry(line).or_insert(at);
    }
    let cut = first.unwrap_or(usize::MAX);
    // Those earlier runs drew with first, in the order the title met them; the others by key.
    let mut all: Vec<usize> = keys
        .numbers()
        .filter(|&n| {
            let key = keys[n].as_str();
            let at = early_at.get(key).copied();
            (again || !done.contains(key))
                && !in_library.contains(key)
                && !bad.contains(key)
                && (!used || at.is_some())
                && at.is_none_or(|a| a < cut || first.is_none())
                && (first.is_none() || at.is_some())
        })
        .collect();
    all.sort_by_key(|&n| (early_at.get(keys[n].as_str()).copied().unwrap_or(usize::MAX), &keys[n]));
    all.truncate(limit.unwrap_or(usize::MAX));
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let jobs = jobs.unwrap_or(cores * 2 / 3).max(1);
    println!(
        "{} pipelines known, {} made before ({mark}), {} bad; {} to make, {jobs} processes",
        keys.len(),
        done.len(),
        bad.len(),
        all.len()
    );
    // BTA (9 Dec 2026): one pass, in which many threads of one process make each pipeline and put it into the library
    // as it is made. The two passes below compiled a new install's pipelines twice: 378 s for the driver's cache,
    // then 282 s again for the library. They are for what a driver fails on: a process of its own tells which it is.
    static FAILED: AtomicBool = AtomicBool::new(false);
    if one_pass() && library_store_on() && !FAILED.load(Ordering::Relaxed) {
        let mut todo = all.clone();
        let asked: HashSet<usize> = all.iter().copied().collect();
        todo.extend(keys.numbers().filter(|&n| {
            let key = keys[n].as_str();
            let (made, kept) = (done.contains(key), in_library.contains(key));
            (made || kept)
                && (again || !(made && kept))
                && !asked.contains(&n)
                && !bad.contains(key)
                && (!used || early_at.contains_key(key))
        }));
        todo.sort_by_key(|&n| (early_at.get(keys[n].as_str()).copied().unwrap_or(usize::MAX), &keys[n]));
        if store_in_library(&dir, &fingerprint, &mark, &keys, &todo, Some(&slow_file)) {
            return Ok(());
        }
        FAILED.store(true, Ordering::Relaxed);
        return run(Some(jobs), limit, again, used, None, first, store);
    }
    let chunks: Vec<&[usize]> = all.chunks(AT_ONCE).collect();
    let next = AtomicUsize::new(0);
    let state = Mutex::new((Vec::<f64>::new(), 0usize, 0usize));
    let done_out = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&done_file)?);
    // (Read back by the runs: these are made beside the others, not before.)
    let slow_out = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&slow_file)?);
    let bad_out = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&bad_file)?);
    let done_all = done_all();
    std::thread::scope(|s| {
        for _ in 0..jobs.min(chunks.len()) {
            s.spawn(|| {
                while let Some(&chunk) = chunks.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut rest = chunk;
                    while !rest.is_empty() {
                        let (made, ended) = child(rest, None, |told| {
                            let Told::Made(n, ms, kept) = told else { return };
                            let there = kept == 1;
                            if ms >= SLOW_MS {
                                let _ = writeln!(lock(&slow_out), "\n{} {ms:.0}", keys[n]);
                            }
                            let mut state = lock(&state);
                            state.0.push(ms);
                            state.1 += usize::from(!there);
                            let count = state.0.len();
                            if count % 1000 == 0 {
                                println!("{count} of {}, {:.0} s", all.len(), began.elapsed().as_secs_f64());
                            }
                            // BTA: a machine line for the launch progress window (bta_play.py).
                            if count % 10 == 0 || count == all.len() {
                                println!("@@pipelines {count} {}", all.len());
                            }
                            drop(state);
                            if there || done_all {
                                let _ = writeln!(lock(&done_out), "{mark} {}", keys[n]);
                            }
                        });
                        rest = &rest[made.min(rest.len())..];
                        match (ended, rest.split_first()) {
                            (Some(why), Some((&n, after))) => {
                                // The one it was at.
                                println!("pipeline {n} {}: {why}", keys[n]);
                                let _ = writeln!(lock(&bad_out), "{} {why}", keys[n]);
                                lock(&state).2 += 1;
                                rest = after;
                            }
                            _ => break,
                        }
                    }
                }
            });
        }
    });
    let (mut times, refused, crashed) = state.into_inner().unwrap_or_else(|e| e.into_inner());
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times.get((times.len() as f64 * q) as usize).copied().unwrap_or(0.0);
    println!(
        "{} made in {:.0} s ({refused} have no host pipeline, {crashed} ended their process); ms each: median {:.1}, p90 {:.1}, p99 {:.1}, most {:.0}, sum {:.0} s",
        times.len(),
        began.elapsed().as_secs_f64(),
        at(0.5),
        at(0.9),
        at(0.99),
        times.last().copied().unwrap_or(0.0),
        times.iter().sum::<f64>() / 1e3
    );
    // Leonida: then the pipeline library, where the game looks first. Those made for this translation that
    // are not in it are put there, and those in it this name's driver cache has not seen are loaded from it
    // under this name (with `again`: all of them, its cache was emptied); in the order they were made in.
    // Not cut to `--first`: what is made already goes in too, or what the precompile beside the game made
    // (it leaves the library alone) would never get there.
    let made_now = std::fs::read_to_string(&done_file).unwrap_or_default();
    let made_now: HashSet<&str> = made_now
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(of, _)| *of == mark)
        .map(|(_, key)| key)
        .collect();
    let mut todo: Vec<usize> = keys
        .numbers()
        .filter(|&n| {
            let key = keys[n].as_str();
            let (made, kept) = (made_now.contains(key), in_library.contains(key));
            (made || kept) && (again || !(made && kept)) && !bad.contains(key) && (!used || early_at.contains_key(key))
        })
        .collect();
    todo.sort_by_key(|&n| (early_at.get(keys[n].as_str()).copied().unwrap_or(usize::MAX), &keys[n]));
    todo.truncate(limit.unwrap_or(usize::MAX));
    store_in_library(&dir, &fingerprint, &mark, &keys, &todo, None);
    Ok(())
}

/// Leonida: what `warm-done.txt` notes pipelines made by: the translation's fingerprint, with the
/// executable's name after it where that is not `leonida` (the driver's cache on disk is the name's;
/// the launcher's Smooth Motion copy runs as `leonida_sm.exe`). `leonida.exe` keeps the bare
/// fingerprint the precompile noted before names were.
fn driver_mark(fingerprint: &str) -> String {
    let name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default();
    if name.is_empty() || name.eq_ignore_ascii_case("leonida") {
        fingerprint.to_owned()
    } else {
        format!("{fingerprint}-{name}")
    }
}

/// Leonida: the keys `library-done.txt` notes in the pipeline library for this translation; none
/// where the library's file is gone (one begun anew holds none of them).
fn library_done(dir: &Path, fingerprint: &str) -> HashSet<String> {
    if !dir.join("host-pipelines.bin").exists() {
        return HashSet::new();
    }
    std::fs::read_to_string(dir.join("library-done.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(of, _)| *of == fingerprint)
        .map(|(_, key)| key.to_owned())
        .collect()
}

/// Leonida: whether the precompile also makes the masked pipelines drawn with (`LEONIDA_WARM_MASKED`,
/// on unless `0`).
fn twins_on() -> bool {
    std::env::var("LEONIDA_WARM_MASKED").map_or(true, |v| v.trim() != "0")
}

/// Leonida: whether the precompile puts what it made into the pipeline library (`LEONIDA_WARM_LIBRARY`,
/// on unless `0`).
fn library_store_on() -> bool {
    std::env::var("LEONIDA_WARM_LIBRARY").map_or(true, |v| v.trim() != "0")
}

/// Leonida: the pipelines of `todo` go through one process of their own ([`store_these`]) with the
/// pipeline library in use: each is loaded from the library by the name the game looks it up by, or
/// made (from the driver's cache, which the processes before filled, where it still has them) and
/// stored, then the library is written. Those in the library are noted in `library-done.txt` for the
/// translation and in `warm-done.txt` for this name's driver cache (`mark`), only once it is written.
/// A load fills the name's driver cache too: 400 pipelines loaded as `leonida_sm.exe` the first time
/// took 43 s together (90th percentile 214 ms), the next time 16 s, as `leonida.exe` 28 s.
///
/// The precompile left its pipelines to the driver's own cache on disk, and the game's runs did not
/// take them from it: right after a precompile that had made them, 1,100 to 2,300 pipelines were
/// "being made" in the first world frames (runs d257, d285, d286, d287), compiled again at a few to
/// thirty a second with frames of 2 to 10 s (the launcher waits 10 s a frame for a pipeline), and
/// none of the driver's files was written in the four minutes of d287's compiling. The game loads
/// from the library (run of 2026-11-27: 2,338 loaded, none made), which it writes only at a run's end.
///
/// BTA: also all of a precompile ([`one_pass`]); those that took long are then noted in `slow`. The library is written
/// every [`SAVE_EVERY`] while it goes, and what is in it noted then, so a start closed half way keeps it. Whether the
/// process ended well.
fn store_in_library(
    dir: &Path,
    fingerprint: &str,
    mark: &str,
    keys: &known::Keys,
    todo: &[usize],
    slow: Option<&Path>,
) -> bool {
    if !library_store_on() || todo.is_empty() {
        return true;
    }
    let done_file = dir.join("library-done.txt");
    // A store that ended badly twice for this translation (a driver that fails on one of them) is not tried
    // again for it: every start would lose that time.
    let failed_file = dir.join("library-failed.txt");
    let failed = std::fs::read_to_string(&failed_file).unwrap_or_default();
    if failed.lines().filter(|l| *l == fingerprint).count() >= 2 {
        println!("the pipeline library is not written for this translation (its store failed twice)");
        return slow.is_none();
    }
    println!("{} pipelines through the pipeline library (put there, or loaded for this name's driver cache)", todo.len());
    let began = Instant::now();
    let mut there = Vec::new();
    let mut count = 0;
    let listed = dir.join("library-todo.txt");
    let list: Vec<String> = todo.iter().map(usize::to_string).collect();
    if let Err(e) = std::fs::write(&listed, list.join(",")) {
        println!("the pipeline library was not written (its list: {e}): the game makes those pipelines itself");
        return slow.is_none();
    }
    let append = |file: &Path, text: String| {
        let noted = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(e) = noted {
            println!("the pipeline library's lists could not be written: {e}");
        }
    };
    // In the library for the translation, and seen by this name's driver cache.
    let note = |there: &[usize]| {
        for (file, of) in [(&done_file, fingerprint), (&dir.join("warm-done.txt"), mark)] {
            append(file, there.iter().map(|&n| format!("{of} {}\n", keys[n])).collect());
        }
    };
    let (mut noted, mut refused) = (0, 0);
    let (_, ended) = child(todo, Some(&listed), |told| {
        let Told::Made(n, ms, kept) = told else {
            note(&there[noted..]);
            noted = there.len();
            return;
        };
        match kept {
            1 => there.push(n),
            // Made, but not for the library: the driver's own cache has it.
            2 => append(&dir.join("warm-done.txt"), format!("{mark} {}\n", keys[n])),
            _ => refused += 1,
        }
        if let Some(slow) = slow.filter(|_| ms >= SLOW_MS) {
            append(slow, format!("\n{} {ms:.0}\n", keys[n]));
        }
        count += 1;
        if count % 1000 == 0 {
            println!("{count} of {} into the pipeline library, {:.0} s", todo.len(), began.elapsed().as_secs_f64());
        }
        // BTA: a machine line for the launch progress window (bta_play.py).
        if count % 10 == 0 || count == todo.len() {
            println!("@@pipelines {count} {}", todo.len());
        }
    });
    let _ = std::fs::remove_file(&listed);
    match ended {
        None => {
            note(&there[noted..]);
            println!(
                "{} of {} in the pipeline library, written in {:.0} s ({refused} have no host pipeline)",
                there.len(),
                todo.len(),
                began.elapsed().as_secs_f64()
            );
            true
        }
        Some(why) => {
            println!("the pipeline library was not written to its end ({why}); {noted} pipelines of this precompile are in it");
            false
        }
    }
}

/// Leonida: what the process that puts pipelines into the library does ([`store_in_library`]).
fn store_these(dir: &Path, these: &str) -> Result<()> {
    let these = match these.strip_prefix('@') {
        Some(file) => std::fs::read_to_string(file).context("--these @file")?,
        None => these.to_owned(),
    };
    let these: Vec<usize> = these.trim().split(',').map(|n| n.parse().context("--these")).collect::<Result<_>>()?;
    let cfg = leonida_core::Config::load()?;
    // As the game has them, before the host device is made: the library, and beside it the list the
    // static samplers' places follow.
    known::use_library(dir.to_path_buf());
    leonida_hle::known_pipelines::use_translations(cfg.cache_subdir("shaders")?);
    let mut out = std::io::stdout();
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let jobs = std::env::var("LEONIDA_WARM_STORE_JOBS").ok().and_then(|v| v.trim().parse().ok());
    let mut saved = Instant::now();
    known::store(dir, &these, jobs.unwrap_or(cores * 2 / 3), |n, ms, there| {
        let kept = match there {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        };
        let mut told = writeln!(out, "made {n} {ms:.2} {kept}").and_then(|()| out.flush());
        if saved.elapsed() >= SAVE_EVERY {
            // All told so far was put into it before it is written.
            known::save_library();
            told = told.and_then(|()| writeln!(out, "saved")).and_then(|()| out.flush());
            saved = Instant::now();
        }
        if told.is_err() {
            std::process::exit(1);
        }
    });
    // (A line before the write, which takes a while: whoever waits hears from us.)
    let _ = writeln!(out, "saving").and_then(|()| out.flush());
    known::save_library();
    let _ = out.flush();
    // Only a process that wrote the library ends well.
    std::process::exit(0)
}

/// Whether a pipeline that got no host pipeline in the warm's process is written to
/// `warm-done.txt` all the same: `LEONIDA_WARM_DONE_ALL=1`, as before; unset or `0` (the
/// default): only those that have one are done.
///
/// One left out by the warm's switches (a skip list, the ray-tracing resolves without the
/// structure builder) or refused was written down as done, so a later warm under other
/// switches passed it over for good and the run made it in play, with the driver's
/// background compile behind it. Asking again costs no compile where it is refused again.
///
/// From trustno1-coder/VIctory-NVIDIA 5ed66db (Yorivel; there a cherry-pick of 4f2be38),
/// GPL-3.0. Its numbers, on an RTX 4090 with ray tracing: about 670 pipelines "being made"
/// in a run's first minutes and frames of 3 to 10 s while the D3D background threads
/// compiled. Not measured here.
fn done_all() -> bool {
    std::env::var("LEONIDA_WARM_DONE_ALL").is_ok_and(|v| v.trim() == "1")
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// BTA: whether a precompile makes its pipelines in one pass, straight into the library (`LEONIDA_WARM_ONE_PASS`, on
/// unless `0`).
fn one_pass() -> bool {
    std::env::var("LEONIDA_WARM_ONE_PASS").map_or(true, |v| v.trim() != "0")
}

/// How often the library is written while pipelines are put into it.
const SAVE_EVERY: Duration = Duration::from_secs(30);

/// What a precompile's process says.
enum Told {
    /// A pipeline's number, its milliseconds, and 0: it got no host pipeline, 1: it has one (a store: in the library),
    /// 2: a store made it, but the library does not take it.
    Made(usize, f64, u8),
    /// All it made so far is in the library's file.
    Saved,
}

/// Has a process make `these`; how many it made, and how it ended if not well.
fn child(these: &[usize], store: Option<&Path>, mut each: impl FnMut(Told)) -> (usize, Option<String>) {
    // (The store's list is in a file: thousands of numbers do not fit a command line.)
    let list = match store {
        Some(file) => format!("@{}", file.display()),
        None => these.iter().map(usize::to_string).collect::<Vec<_>>().join(","),
    };
    let spawned = std::env::current_exe().and_then(|exe| {
        use std::os::windows::process::CommandExt;
        const IDLE_PRIORITY_CLASS: u32 = 0x40;
        let mut command = Command::new(exe);
        command.args(["warm", "--these", &list]);
        if store.is_some() {
            command.arg("--store");
        } else {
            // (The store is one process the launcher waits for: not idle.)
            command.creation_flags(IDLE_PRIORITY_CLASS);
        }
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
    });
    let Ok(mut process) = spawned else { return (these.len(), None) };
    let Some(out) = process.stdout.take() else { return (these.len(), None) };
    let process = Mutex::new(process);
    let (heard, over) = (Mutex::new(Instant::now()), AtomicBool::new(false));
    let hung = AtomicBool::new(false);
    let mut made = 0;
    std::thread::scope(|s| {
        s.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                if lock(&heard).elapsed() > LONGEST {
                    hung.store(true, Ordering::Relaxed);
                    let _ = lock(&process).kill();
                    return;
                }
            }
        });
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            *lock(&heard) = Instant::now();
            let mut words = line.split(' ');
            if line == "saved" {
                each(Told::Saved);
            }
            if words.next() == Some("made")
                && let (Some(n), Some(ms), Some(there)) = (words.next(), words.next(), words.next())
                && let (Ok(n), Ok(ms), Ok(there)) = (n.parse(), ms.parse(), there.parse())
            {
                made += 1;
                each(Told::Made(n, ms, there));
            }
        }
        over.store(true, Ordering::Relaxed);
    });
    let status = lock(&process).wait();
    let well = status.as_ref().is_ok_and(|s| s.success());
    if well {
        return (these.len(), None);
    }
    let why = if hung.load(Ordering::Relaxed) {
        format!("hung for {} s", LONGEST.as_secs())
    } else {
        status.map_or_else(|e| e.to_string(), |s| format!("{s}"))
    };
    (made, Some(why))
}

/// What such a process does.
fn make(dir: &Path, these: &str) -> Result<()> {
    let these: Vec<usize> = these.split(',').map(|n| n.parse().context("--these")).collect::<Result<_>>()?;
    let cfg = leonida_core::Config::load()?;
    leonida_hle::known_pipelines::use_translations(cfg.cache_subdir("shaders")?);
    let mut out = std::io::stdout();
    known::make(dir, &these, |n, came| {
        let told = match came {
            None => writeln!(out, "at {n}"),
            Some((ms, there)) => writeln!(out, "made {n} {ms:.2} {}", u8::from(there)),
        };
        if told.and_then(|()| out.flush()).is_err() {
            // Whoever asked is gone.
            std::process::exit(1);
        }
    });
    // Without what a run's end does (nothing to save, the host's threads).
    let _ = out.flush();
    std::process::exit(0)
}
