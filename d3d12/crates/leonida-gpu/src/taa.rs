//! BTA (24 Dec 2026): does the title's own upscaler ghost? (Diagnostics builds only.)
//!
//! `CS_TAA2_Resolve` keeps `min(strength * match, limit)` of the older picture for a pixel. The strength (byte 0x9c)
//! and the two limits (0x90 for a moving pixel, 0x94 for a still one) lie in its 208 bytes of settings.
//! `LEONIDA_EXP_TAA_NOW=1` (or within a run: `LEONIDA_AB`) makes the strength 0: the picture is of the new frame
//! alone, rough at the edges but without any ghost of this pass. What still ghosts then comes from another one.
//! `LEONIDA_EXP_TAA_LESS=1`: both limits are `LEONIDA_TAA_KEEP` (hundredths, 80 by default).
//!
//! The title keeps the block at one address and a copy of its lists writes it, at submission: a change of title memory
//! while the list is recorded is lost (the first run, tour-1224-0407-taa1, was void for it). So the pass gets a copy
//! of its own, filled at its place among the list's steps, with other words where ours go.

use std::cell::Cell;

const SETTINGS: u32 = 208;
const LIMIT_MOVING: usize = 0x90;
const LIMIT_STILL: usize = 0x94;
const STRENGTH: usize = 0x9c;

thread_local! {
    /// Whether the dispatch being recorded on this thread is the resolve.
    static RESOLVE: Cell<bool> = const { Cell::new(false) };
}

/// Before a dispatch of pipeline `name` binds.
pub(crate) fn note(name: &str) {
    RESOLVE.set(name.contains("22f4971293b8fdcc") || name.contains("df11dcd012cd7382"));
}

fn keep() -> &'static u32 {
    static KEEP: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    KEEP.get_or_init(|| {
        let set = std::env::var("LEONIDA_TAA_KEEP").ok().and_then(|v| v.trim().parse::<u32>().ok());
        (set.unwrap_or(80).min(99) as f32 / 100.0).to_bits()
    })
}

/// The words to change in the settings (`size` bytes) being bound, each at its byte, in order; empty: the title's as
/// they are.
pub(crate) fn changes(size: u32) -> Vec<(usize, &'static u32)> {
    if size != SETTINGS || !RESOLVE.get() {
        return Vec::new();
    }
    words(crate::asked!("LEONIDA_EXP_TAA_NOW"), crate::asked!("LEONIDA_EXP_TAA_LESS"))
}

fn words(now: bool, less: bool) -> Vec<(usize, &'static u32)> {
    static NONE: u32 = 0;
    let mut words = Vec::new();
    if less {
        words.extend([(LIMIT_MOVING, keep()), (LIMIT_STILL, keep())]);
    }
    if now {
        words.push((STRENGTH, &NONE));
    }
    words
}

/// The copies that make `len` bytes of `src` with the words of `changes` (in order) in place of its own: byte in the
/// copy, source, length. No two touch: they may be done side by side.
pub(crate) fn pieces(src: usize, len: usize, changes: &[(usize, &'static u32)]) -> Vec<(usize, usize, usize)> {
    let mut pieces = Vec::new();
    let mut done = 0;
    for &(at, word) in changes {
        assert!(at >= done && at + 4 <= len);
        if at > done {
            pieces.push((done, src + done, at - done));
        }
        pieces.push((at, std::ptr::from_ref(word) as usize, 4));
        done = at + 4;
    }
    if done < len {
        pieces.push((done, src + done, len - done));
    }
    pieces
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_switched_words_change() {
        let title: Vec<u32> = (1000..1052).collect();
        for (now, less) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut made = vec![0u32; 52];
            let mut filled = 0;
            for (at, src, len) in super::pieces(title.as_ptr() as usize, 208, &super::words(now, less)) {
                filled += len;
                // SAFETY: both hold these bytes.
                unsafe { std::ptr::copy_nonoverlapping(src as *const u8, made.as_mut_ptr().cast::<u8>().add(at), len) };
            }
            assert_eq!(filled, 208);
            for i in 0..52 {
                let want = match i {
                    36 | 37 if less => *super::keep(),
                    39 if now => 0,
                    _ => title[i],
                };
                assert_eq!(made[i], want, "word {i} now {now} less {less}");
            }
        }
        // Another pass's block of the same size stays as it is.
        super::note("compute e535cfd7baac93b8");
        assert!(super::changes(208).is_empty());
    }
}
