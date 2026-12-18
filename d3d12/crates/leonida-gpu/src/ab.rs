//! Diagnostics: switches that change while the title runs, so that one run
//! measures both sides in the same scene. `LEONIDA_AB=<seconds>,<switch>[,<switch>..]`:
//! every so many seconds, at a present, the next phase begins; switch number
//! n is on in the phases whose number has bit n, so that all combinations
//! come one after another, again and again. Each phase's frame times are
//! logged at its end (the frames of its first second left out). A switch
//! named here does not go by its own variable any more.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

struct Asked {
    seconds: f64,
    switches: Vec<String>,
}

fn parse(text: &str) -> Option<Asked> {
    let mut parts = text.split(',').map(str::trim);
    let seconds = parts.next()?.parse::<f64>().ok().filter(|s| *s > 1.0)?;
    let switches: Vec<String> = parts.filter(|s| !s.is_empty()).map(str::to_string).collect();
    (!switches.is_empty() && switches.len() <= 8).then_some(Asked { seconds, switches })
}

/// BTA (2026-12-07): `LEONIDA_AB_FILE=<path>`: the same text as `LEONIDA_AB`, read from that
/// file and read again (at a present, once a second) whenever it changes, so that one run of the
/// title measures one experiment after another without a new start. A new set starts its phases
/// from 0 with every switch off; the phase lines name the set (`set <k>`). An empty or unreadable
/// file: no switches change (any more). Switches read once at the start do not follow; those asked through
/// [`pick`] each time do.
static CURRENT: std::sync::atomic::AtomicPtr<Asked> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
/// The number of the set read from the file (0: from `LEONIDA_AB`, or none yet).
static SET: AtomicU32 = AtomicU32::new(0);

fn file() -> Option<&'static std::path::Path> {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("LEONIDA_AB_FILE").filter(|v| !v.is_empty()).map(Into::into)).as_deref()
}

fn asked() -> Option<&'static Asked> {
    static ASKED: OnceLock<Option<Asked>> = OnceLock::new();
    let current = CURRENT.load(std::sync::atomic::Ordering::Acquire);
    if !current.is_null() {
        // SAFETY: sets read from the file are leaked, never freed.
        return Some(unsafe { &*current });
    }
    ASKED.get_or_init(|| parse(&std::env::var("LEONIDA_AB").ok()?)).as_ref()
}

/// With [`file`]: whether its text changed into another set, now taken (once a second at most).
fn reread(now: std::time::Instant) -> bool {
    static LAST: Mutex<Option<(std::time::Instant, String)>> = Mutex::new(None);
    let Some(path) = file() else { return false };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_ref().is_some_and(|(at, _)| (now - *at).as_secs_f64() < 1.0) {
        return false;
    }
    let text = std::fs::read_to_string(path).unwrap_or_default().trim().to_string();
    let changed = last.as_ref().is_none_or(|(_, was)| *was != text);
    *last = Some((now, text.clone()));
    if !changed {
        return false;
    }
    // BTA 10 Dec: an emptied file ends the set: no switch changes any more, each goes by its own variable again.
    // (It left the last set going before, with the picture one of them breaks.)
    let none = || Asked { seconds: f64::MAX, switches: Vec::new() };
    let Some(new) = parse(&text).or_else(|| (text.is_empty() && SET.load(Relaxed) != 0).then(none)) else {
        if !text.is_empty() {
            tracing::warn!(text, "LEONIDA_AB_FILE: not a set of switches (<seconds>,<switch>[,..]); nothing changes");
        }
        return false;
    };
    let set = SET.fetch_add(1, Relaxed) + 1;
    tracing::info!(set, text, "A/B set {set} from LEONIDA_AB_FILE: phases start again, every switch off");
    CURRENT.store(Box::into_raw(Box::new(new)), std::sync::atomic::Ordering::Release);
    true
}

/// The switches that are on now, a bit each.
static BITS: AtomicU32 = AtomicU32::new(0);

/// Whether `switch` is on now, if it is one of those that change.
pub(crate) fn pick(switch: &str) -> Option<bool> {
    bit(switch).map(on)
}

/// The number of `switch` among those that change. (BTA 10 Dec: `<switch>+<switch>` is one entry, its switches on
/// and off together: whether a group does anything, before it is known which of them.)
pub(crate) fn bit(switch: &str) -> Option<u32> {
    Some(asked()?.switches.iter().position(|s| s.split('+').any(|one| one == switch))? as u32)
}

/// The number a switch has in the set under way ([`bit`]), its name looked up once a set: for
/// paths taken thousands of times a frame (`toggled!`, `asked!`). Those looked it up once in all,
/// so a set written to [`file`] after the first asking was never followed, and its A/B measured
/// nothing (BTA 10 Dec: `LEONIDA_HURRY`, `LEONIDA_CARDED_AT`).
pub(crate) struct Follows(std::sync::atomic::AtomicU64);

impl Follows {
    pub(crate) const fn new() -> Self {
        Follows(std::sync::atomic::AtomicU64::new(u64::MAX))
    }

    #[inline]
    pub(crate) fn bit(&self, switch: &str) -> Option<u32> {
        // The set (its address: it is never freed; 0 for the one of `LEONIDA_AB`, or none) and,
        // in the low byte, the number in it and one more (0: not in it).
        let set = CURRENT.load(std::sync::atomic::Ordering::Acquire) as u64;
        let mut known = self.0.load(Relaxed);
        if known >> 8 != set {
            known = set << 8 | bit(switch).map_or(0, |bit| u64::from(bit) + 1);
            // (A set that came in between is seen at the next asking: the address is the old one's.
            // Its number may be the new one's this once.)
            self.0.store(known, Relaxed);
        }
        (known as u8 as u32).checked_sub(1)
    }
}

/// Whether the switch of that number is on now.
pub(crate) fn on(bit: u32) -> bool {
    let mask = 1 << bit;
    if SEEN.load(Relaxed) & mask == 0 {
        SEEN.fetch_or(mask, Relaxed);
    }
    BITS.load(Relaxed) & mask != 0
}

/// The switches of the set whose state the run asked for ([`on`]) since the set began, a bit each.
/// A switch never asked does not follow the set (read once before it began, or asked by nobody, a
/// misspelt name): its phases then differ in nothing, and an A/B of it measures noise. BTA 8 Dec:
/// `LEONIDA_TRUST_ARGS`, read once during the load, never followed a file written after it, and two
/// A/Bs compared on with on before anyone saw.
static SEEN: AtomicU32 = AtomicU32::new(0);
/// The set the "not followed" warning was given for (once a set).
static WARNED: AtomicU32 = AtomicU32::new(u32::MAX);

/// What the run has seen of the phase under way.
struct Phase {
    started: std::time::Instant,
    number: u64,
    began: std::time::Instant,
    last: std::time::Instant,
    drawn: u64,
    frames: Vec<f32>,
    draws: u64,
    /// When the host last handed a frame over to be shown ([`shown`]), and the intervals between
    /// those of the phase, in order (ms).
    shown_last: Option<std::time::Instant>,
    shown: Vec<f32>,
    /// Leonida: the card's idle microseconds so far (`crate::host::CARD_IDLE_TOTAL_US`) when the
    /// phase's frames began to count (its second second), for its card idle and busy time a frame;
    /// and the submitting thread's worked microseconds then (`crate::host::worked`).
    idle_from: Option<u64>,
    worked_from: Option<u64>,
}

static PHASE: Mutex<Option<Phase>> = Mutex::new(None);

/// The frames' mean, median and nine tenths.
fn summary(frames: &mut [f32]) -> (f32, f32, f32) {
    if frames.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mean = frames.iter().sum::<f32>() / frames.len() as f32;
    frames.sort_by(f32::total_cmp);
    (mean, frames[frames.len() / 2], frames[frames.len() * 9 / 10])
}

/// Intervals in order: the mean change from one to the next (jitter) and their spread (standard
/// deviation), ms.
fn jitter(intervals: &[f32]) -> (f32, f32) {
    if intervals.len() < 2 {
        return (0.0, 0.0);
    }
    let n = intervals.len() as f32;
    let jitter = intervals.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>() / (n - 1.0);
    let mean = intervals.iter().sum::<f32>() / n;
    let spread = (intervals.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt();
    (jitter, spread)
}

/// The host hands a frame over to be shown (right before its present, on the presenting
/// thread): the intervals between these are what the phase's line says of how evenly frames come.
pub(crate) fn shown() {
    if asked().is_none() {
        return;
    }
    let now = std::time::Instant::now();
    let mut phase = PHASE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = phase.as_mut() else { return };
    if let Some(last) = p.shown_last
        && (now - p.began).as_secs_f64() > 1.0
    {
        p.shown.push((now - last).as_secs_f32() * 1000.0);
    }
    p.shown_last = Some(now);
}

/// The title's present ends on this thread. `change`: called when another
/// phase begins, before any switch changes, with what `switch` is and what it
/// will be.
pub(crate) fn presented(change: impl Fn(&str, bool, bool)) {
    let now = std::time::Instant::now();
    if file().is_some() {
        let (old, old_bits) = (asked(), BITS.load(Relaxed));
        if reread(now) {
            // The old set's switches that are on go off; the new set begins at its phase 0.
            if let Some(old) = old {
                for (n, switch) in old.switches.iter().enumerate() {
                    if old_bits >> n & 1 != 0 {
                        change(switch, true, false);
                    }
                }
            }
            BITS.store(0, Relaxed);
            SEEN.store(0, Relaxed);
            *PHASE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
    let Some(asked) = asked() else {
        return;
    };
    let drawn = crate::draw::drawn();
    let mut phase = PHASE.lock().unwrap_or_else(|e| e.into_inner());
    let p = phase.get_or_insert_with(|| Phase {
        started: now,
        number: 0,
        began: now,
        last: now,
        drawn,
        frames: Vec::new(),
        draws: 0,
        shown_last: None,
        shown: Vec::new(),
        idle_from: None,
        worked_from: None,
    });
    if (now - p.began).as_secs_f64() > 1.0 {
        p.frames.push((now - p.last).as_secs_f32() * 1000.0);
        p.draws += drawn.saturating_sub(p.drawn);
        // (From the end of the frame before the first counted one: the counted frames' span.)
        p.idle_from.get_or_insert(crate::host::CARD_IDLE_TOTAL_US.load(Relaxed));
        p.worked_from.get_or_insert_with(crate::host::worked);
    }
    (p.last, p.drawn) = (now, drawn);
    let number = ((now - p.started).as_secs_f64() / asked.seconds) as u64;
    if number == p.number {
        return;
    }
    let bits = |number: u64| (number % (1 << asked.switches.len())) as u32;
    let (was, will) = (bits(p.number), bits(number));
    let (title_jitter, title_spread) = jitter(&p.frames);
    let (shown_jitter, shown_spread) = jitter(&p.shown);
    let shown_mean = p.shown.iter().sum::<f32>() / p.shown.len().max(1) as f32;
    let (mean, median, most) = summary(&mut p.frames);
    // The card's idle time a frame over the counted frames, and what is left of their mean.
    let idle = p.idle_from.map_or(0.0, |from| {
        crate::host::CARD_IDLE_TOTAL_US.load(Relaxed).saturating_sub(from) as f32 / 1e3 / p.frames.len().max(1) as f32
    });
    let worked = p.worked_from.map_or(0.0, |from| {
        crate::host::worked().saturating_sub(from) as f32 / 1e3 / p.frames.len().max(1) as f32
    });
    let on: Vec<&str> = asked.switches.iter().enumerate().filter(|(n, _)| was >> n & 1 != 0).map(|(_, s)| s.as_str()).collect();
    tracing::info!(
        "A/B phase {} bits {was} on [{}]: {} frames, mean {mean:.1} ms, median {median:.1}, p90 {most:.1}, {:.0} draws a frame; \
         title presents jitter {title_jitter:.1} ms spread {title_spread:.1}; host presents {} mean {shown_mean:.1} ms jitter {shown_jitter:.1} spread {shown_spread:.1}; \
         card idle {idle:.1} ms a frame, busy {:.1}; submitting thread worked {worked:.1}; set {}",
        p.number,
        on.join(" "),
        p.frames.len(),
        p.draws as f64 / p.frames.len().max(1) as f64,
        p.shown.len(),
        (mean - idle).max(0.0),
        SET.load(Relaxed)
    );
    // (Host ray tracing's switches are asked at each build call, and there is none before the world: asked
    // here too, so that a round in the menus does not call them unfollowed. BTA 16 Dec: rp-refab1/2 were
    // given no verdict though reuse went on and off with the phases.)
    crate::rt::follow_switches();
    // After a whole round of phases (each switch on and off once), a switch nobody asked about does
    // not follow: said once a set, and `abpairs.py` gives the set no verdict.
    let set = SET.load(Relaxed);
    if p.number + 1 >= 1 << asked.switches.len() && WARNED.load(Relaxed) != set {
        let seen = SEEN.load(Relaxed);
        let unseen: Vec<&str> =
            asked.switches.iter().enumerate().filter(|(n, _)| seen >> n & 1 == 0).map(|(_, s)| s.as_str()).collect();
        if !unseen.is_empty() {
            WARNED.store(set, Relaxed);
            tracing::warn!(
                "A/B set {set}: switch not followed [{}]: nothing asked its state through a whole round of phases (read once before the set began, or not asked at all); its pairs measure nothing",
                unseen.join(" ")
            );
        }
    }
    for (n, switch) in asked.switches.iter().enumerate() {
        change(switch, was >> n & 1 != 0, will >> n & 1 != 0);
    }
    BITS.store(will, Relaxed);
    (p.number, p.began, p.draws) = (number, now, 0);
    p.frames.clear();
    p.shown.clear();
    p.idle_from = None;
    p.worked_from = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_and_seconds_are_read_and_frames_summed_up() {
        let a = parse("10, LEONIDA_A,LEONIDA_B").unwrap();
        assert_eq!((a.seconds, a.switches), (10.0, vec!["LEONIDA_A".to_string(), "LEONIDA_B".to_string()]));
        assert!(parse("10").is_none());
        assert!(parse("x,LEONIDA_A").is_none());
        assert!(parse("0,LEONIDA_A").is_none());
        assert_eq!(summary(&mut [30.0, 10.0, 20.0]), (20.0, 20.0, 30.0));
        assert_eq!(summary(&mut []), (0.0, 0.0, 0.0));
        assert_eq!(jitter(&[70.0]), (0.0, 0.0));
        assert_eq!(jitter(&[60.0, 80.0, 60.0, 80.0]), (20.0, 10.0));
        assert_eq!(pick("LEONIDA_NONE_SUCH"), None);
    }

    #[test]
    fn asking_a_state_marks_the_switch_followed() {
        assert_eq!(SEEN.load(Relaxed) >> 7 & 1, 0);
        on(7);
        assert_eq!(SEEN.load(Relaxed) >> 7 & 1, 1);
    }
}
