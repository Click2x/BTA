//! One tracing setup for every binary.
//!
//! Filter with `LEONIDA_LOG` (falls back to `RUST_LOG`), e.g.
//! `LEONIDA_LOG=leonida_loader=trace,info`. Debug and trace output exist
//! only in builds with the `diagnostics` feature; a plain release build
//! logs info and above whatever the filter asks for.
//!
//! BTA (2027-01-01): lines go out by a thread of their own, all that wait in one write. Behind a pipe (the
//! launcher's "Write a full log") a write took about 4 ms, and the report once a second is some 50 lines: the
//! game stood for 0.2 s. An error is waited for, and [`finish`] sends what is left before the process ends.
//! `LEONIDA_LOG_DIRECT=1` writes as before, at once (for a PC that stops dead: nothing waits then).

use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

/// Waiting lines the game may be ahead by; past it, it waits for the writer.
const MOST: usize = 16 << 20;
/// The longest an error or the end of the process waits for the lines before it.
const WAIT: Duration = Duration::from_millis(1000);

#[derive(Default)]
struct Waiting {
    lines: Vec<u8>,
    /// The writer has taken lines it has not written yet.
    writing: bool,
}

/// Lines on their way to `out`, in the order they came.
struct Lines {
    waiting: Mutex<Waiting>,
    come: Condvar,
    gone: Condvar,
    /// No writer any more (or none wanted): lines are written where they are made.
    direct: AtomicBool,
    out: File,
}

impl Lines {
    fn new(out: File, direct: bool) -> Self {
        Self {
            waiting: Mutex::default(),
            come: Condvar::new(),
            gone: Condvar::new(),
            direct: AtomicBool::new(direct),
            out,
        }
    }

    fn held(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn add(&self, line: &[u8], wait: bool) {
        if self.direct.load(Ordering::Acquire) {
            let _ = (&self.out).write_all(line);
            return;
        }
        let mut w = self.held();
        while w.lines.len() > MOST && !self.direct.load(Ordering::Acquire) {
            w = self.gone.wait_timeout(w, WAIT).unwrap_or_else(|e| e.into_inner()).0;
        }
        w.lines.extend_from_slice(line);
        drop(w);
        self.come.notify_one();
        if wait {
            self.wait_written();
        }
    }

    /// The writer's thread: all that waits, in one write.
    fn write_on(&self) {
        let mut batch = Vec::new();
        loop {
            let mut w = self.held();
            while w.lines.is_empty() {
                w = self.come.wait(w).unwrap_or_else(|e| e.into_inner());
            }
            std::mem::swap(&mut batch, &mut w.lines);
            w.writing = true;
            drop(w);
            let _ = (&self.out).write_all(&batch);
            batch.clear();
            self.held().writing = false;
            self.gone.notify_all();
        }
    }

    /// Waits until every line so far is out, [`WAIT`] at most; false if they are not.
    fn wait_written(&self) -> bool {
        let until = Instant::now() + WAIT;
        // The lock is only tried: a thread that was ended can hold it for good.
        loop {
            if let Ok(w) = self.waiting.try_lock()
                && w.lines.is_empty()
                && !w.writing
            {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn finish(&self) {
        if self.direct.swap(true, Ordering::AcqRel) {
            return;
        }
        // Not written in time (the writer's thread is gone, or whoever reads the log stands): by this thread.
        if !self.wait_written()
            && let Ok(mut w) = self.waiting.try_lock()
        {
            let left = std::mem::take(&mut w.lines);
            drop(w);
            let _ = (&self.out).write_all(&left);
        }
    }
}

static LINES: OnceLock<Lines> = OnceLock::new();

/// Sends every line that still waits; later ones are written at once. Call it before the process or its
/// threads end. Safe in a crash: it never waits for long.
pub fn finish() {
    if let Some(lines) = LINES.get() {
        lines.finish();
    }
}

/// One event's line, sent whole when it is dropped.
struct Line {
    to: &'static Lines,
    text: Vec<u8>,
    wait: bool,
}

impl Write for Line {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.text.extend_from_slice(part);
        Ok(part.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if !self.text.is_empty() {
            self.to.add(&self.text, self.wait);
        }
    }
}

struct Sender(&'static Lines);

impl<'a> MakeWriter<'a> for Sender {
    type Writer = Line;
    fn make_writer(&'a self) -> Line {
        Line { to: self.0, text: Vec::new(), wait: false }
    }
    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Line {
        Line { to: self.0, text: Vec::new(), wait: *meta.level() == tracing::Level::ERROR }
    }
}

/// The process's error output as a file of our own (no lock of the standard library's around it).
fn error_output() -> Option<File> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Some(File::from(std::io::stderr().as_handle().try_clone_to_owned().ok()?))
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Some(File::from(std::io::stderr().as_fd().try_clone_to_owned().ok()?))
    }
}

/// The lines' way out, its thread started; none without an error output.
fn lines() -> Option<&'static Lines> {
    let asked = std::env::var("LEONIDA_LOG_DIRECT").is_ok_and(|v| v == "1");
    if LINES.get().is_some() {
        return None; // (set up before)
    }
    let out = error_output()?;
    let lines = LINES.get_or_init(|| Lines::new(out, asked));
    // `exit` from anywhere (the title's own ending has its calls of `finish`).
    unsafe extern "C" {
        fn atexit(f: extern "C" fn()) -> i32;
    }
    extern "C" fn at_exit() {
        finish();
    }
    // SAFETY: the C library's own function, given a function that stays.
    unsafe { atexit(at_exit) };
    if !asked {
        let started = std::thread::Builder::new()
            .name("leonida-log".into())
            .spawn(move || lines.write_on());
        if started.is_err() {
            lines.direct.store(true, Ordering::Release);
        }
    }
    Some(lines)
}

pub fn init(default_level: &str) {
    let filter = std::env::var("LEONIDA_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(default_level));
    let layer = tracing_subscriber::fmt::layer().with_target(true);
    let all = tracing_subscriber::registry().with(CAP).with(filter);
    let _ = match lines() {
        Some(lines) => all.with(layer.with_writer(Sender(lines))).try_init(),
        None => all.with(layer.with_writer(std::io::stderr)).try_init(),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(direct: bool) -> (tempfile::NamedTempFile, &'static Lines) {
        let file = tempfile::NamedTempFile::new().unwrap();
        let out = file.reopen().unwrap();
        (file, Box::leak(Box::new(Lines::new(out, direct))))
    }

    fn read(file: &tempfile::NamedTempFile) -> String {
        std::fs::read_to_string(file.path()).unwrap()
    }

    #[test]
    fn every_line_comes_out_once_and_in_order() {
        let (file, lines) = kept(false);
        std::thread::spawn(|| lines.write_on());
        let makers: Vec<_> = (0..4)
            .map(|t| {
                std::thread::spawn(move || {
                    for i in 0..2000 {
                        lines.add(format!("{t} {i}\n").as_bytes(), false);
                    }
                })
            })
            .collect();
        for m in makers {
            m.join().unwrap();
        }
        lines.finish();
        lines.add(b"after\n", false);
        let text = read(&file);
        assert_eq!(text.lines().count(), 8001);
        assert!(text.ends_with("after\n"));
        for t in 0..4 {
            let of: Vec<_> = text.lines().filter_map(|l| l.strip_prefix(&format!("{t} "))).collect();
            assert!(of.iter().enumerate().all(|(i, n)| *n == i.to_string()), "thread {t}");
        }
    }

    #[test]
    fn an_error_is_out_before_its_call_returns() {
        let (file, lines) = kept(false);
        std::thread::spawn(|| lines.write_on());
        lines.add(b"first\n", false);
        lines.add(b"error\n", true);
        assert_eq!(read(&file), "first\nerror\n");
    }

    #[test]
    fn without_its_thread_the_end_writes_what_is_left() {
        let (file, lines) = kept(false);
        lines.add(b"left\n", false);
        assert_eq!(read(&file), "");
        lines.finish();
        assert_eq!(read(&file), "left\n");
    }

    #[test]
    fn a_lock_held_for_good_does_not_hold_the_end() {
        let (file, lines) = kept(false);
        let _held = lines.held();
        let began = Instant::now();
        lines.finish();
        lines.add(b"still\n", true);
        assert!(began.elapsed() < WAIT * 3);
        assert_eq!(read(&file), "still\n");
    }

    #[test]
    fn asked_for_direct_writes_at_once() {
        let (file, lines) = kept(true);
        lines.add(b"now\n", false);
        assert_eq!(read(&file), "now\n");
    }
}
