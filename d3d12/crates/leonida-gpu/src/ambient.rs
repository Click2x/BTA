//! A stand-in for the indirect light the title traces rays for.
//!
//! With the ray-tracing structure builder off (`crate::pipeline::builder_runs`)
//! the title's rays find nothing. Its program that resolves the diffuse light
//! of its screen probes (`CS_ScreenProbes_TemporalResolve_*`) then leaves the
//! sky's light outdoors, nothing indoors (walls are black where no lamp or
//! sun reaches) and, in blocks of the picture's tiles, what the probes'
//! memory held. Right after that program the light is raised to an estimate
//! and bounded by a multiple of it.
//!
//! That a stand-in can be put there, and in which of the program's images,
//! is beloooo's find (VIctory-Belobug-AMD, 06031237, 4f45ab88, cd9f78ce,
//! GPL-3.0-or-later), which puts a constant there, shaded in creases from the
//! scene's depth. The estimate here is worked out from the frame instead, so
//! it follows the hour, the room and its lamps by itself: the light the
//! visible surfaces send out (the title keeps it for its own screen traces:
//! `CS_CacheScreenSpaceRadiance`, the frame before) is averaged in 64x36
//! cells, and every point gets the mean of the cells weighted by the share of
//! its surroundings they cover, as a directional value (first-order harmonics
//! at 160x90 points, taken between them by depth).
//!
//! What it assumes: what is not on screen sends out what is (with a slow
//! mean of the last seconds, so that turning into a dark corner is not black
//! at once). No occlusion but the creases'.
//!
//! `LEONIDA_AMBIENT`:
//! - unset or `0`/`off`: the title's own output.
//! - a number: that share of the estimate (1: all of it).
//! - `constant:<level>`: the constant, as beloooo's fork has it.
//!
//! `LEONIDA_AMBIENT_SHADE=<strength>,<radius in metres>` sets the creases.
//!
//! The air of a room is lit by the same probes: without rays they hold the
//! sky's light indoors too, a brown veil at sunset. `LEONIDA_AMBIENT_AIR`
//! bounds what the air scatters by a multiple of the light around.

use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{HostList, host};

/// Programs of the title the stand-in follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Resolves the diffuse light.
    Resolve,
    /// Keeps the light visible surfaces send out.
    Radiance,
    /// Adds the lamps' light to what the air scatters (the last program
    /// that writes that volume before it is summed up along the view).
    Air,
    /// Leonida: keeps the reflections of the frames before (packed like the
    /// diffuse light). Without rays they hold the miss colour - sky - on
    /// every glossy texel: white glitter on floors, lit windows and eyes.
    Reflect,
    /// Filters the light of transparent surfaces and particles, a volume
    /// before the eye (`CS_SpatialFilterAlpha`, the last program that writes
    /// it). See [`alpha`].
    Alpha,
    /// Keeps the reflections of see-through surfaces (`CS_TemporalResolve1_Alpha`): as [`Role::Reflect`], every
    /// missed ray is the sky, which glowed on glasses, badges and plastic in dark rooms. See [`glass_most`].
    Glass,
    /// Keeps the light of the whole sky in one picture (`CS_SkyRadianceCache_6349d88b`, 512x512). See [`day`].
    Sky,
}

/// The program's part in this, by its name in the container.
pub(crate) fn role(container: &[u8]) -> Option<Role> {
    let has = |name: &[u8]| container.windows(name.len()).any(|w| w == name);
    if has(b"CS_ScreenProbes_TemporalResolve") {
        Some(Role::Resolve)
    } else if has(b"CS_CacheScreenSpaceRadiance") {
        Some(Role::Radiance)
    } else if has(b"CS_AccumulateLocalLightInscatteringVolume") {
        Some(Role::Air)
    } else if has(b"CS_UpdateHistory") {
        Some(Role::Reflect)
    } else if has(b"CS_SpatialFilterAlpha") {
        Some(Role::Alpha)
    } else if has(b"CS_TemporalResolve1_Alpha") {
        Some(Role::Glass)
    } else if has(b"CS_SkyRadianceCache_6349d88b") {
        Some(Role::Sky)
    } else {
        None
    }
}

/// Where the resolve writes the diffuse light (R9G9B9E5 as 32-bit integers)
/// and reads the scene's depth, and where the other writes the light of
/// visible surfaces: root parameter and place in its table, in dwords.
pub(crate) const LIGHT: (u8, u32) = (1, 176);
pub(crate) const DEPTH: (u8, u32) = (0, 464);
pub(crate) const RADIANCE: (u8, u32) = (1, 16);
/// Where the light the air scatters is.
pub(crate) const AIR: (u8, u32) = (1, 32);
/// Where `CS_UpdateHistory` keeps the reflections (R32_UINT of R9G9B9E5):
/// the place lepotane/VIctory-leonida measured.
pub(crate) const REFLECTIONS: (u8, u32) = (1, 40);
/// Where `CS_TemporalResolve1_Alpha` keeps the see-through reflections (R32_UINT of R9G9B9E5).
pub(crate) const GLASS: (u8, u32) = (1, 152);
/// Where `CS_SpatialFilterAlpha` writes the light of transparent surfaces and
/// particles (a volume of R11G11B10; its direction goes to (1, 16)), as
/// KyleS98/VIctory-Neo a6e85c6 measured.
pub(crate) const ALPHA: (u8, u32) = (1, 24);

/// Where `CS_SkyRadianceCache` keeps the sky's light (R11G11B10).
pub(crate) const SKY: (u8, u32) = (1, 24);

/// Where the fork read the depth of the resolve its prison scene runs
/// (`CS_ScreenProbes_TemporalResolve_ReflectiveCaustics`, `34fb51b8a0312e82`):
/// that program reads the second channel of the view at [`DEPTH`], the
/// stencil plane, and tests the view here against 0 for the sky.
pub(crate) const TRUE_DEPTH: (u8, u32) = (0, 688);

/// Whether the resolve's depth is looked for at [`TRUE_DEPTH`] first
/// (`LEONIDA_AMBIENT_TRUE_DEPTH=1`; off by default: [`DEPTH`] alone, as
/// before). With it, a resolve whose view there is a depth plane of the
/// image's size gives the passes that one; any other keeps [`DEPTH`].
///
/// Why: where [`DEPTH`] holds the stencil plane, the fork's passes read no
/// depth (every point 1,000 m away: no shade in creases, every cell weighed
/// alike). Here the view must be a depth plane (`draw.rs`, `is_depth_srv`):
/// a view that names the stencil plane as such (plane 1, or a stencil
/// format) gets no stand-in at all, and the log says "no stand-in for the
/// indirect light: missing depth SRV" once; one that does not is read as the
/// fork read it. Read off one program by the fork, not measured here, and
/// the fork keeps it off while it is tried (it changes the picture: the
/// creases' shade starts to act), so it is off here too.
///
/// From edsuuu/VI-BR-PORT 783b2e1 (edsuuu; `VICTORY_AMBIENT_TRUE_DEPTH`),
/// GPL-3.0.
pub(crate) fn true_depth() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LEONIDA_AMBIENT_TRUE_DEPTH").is_some_and(|v| v == "1"))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Set {
    Off,
    Estimate(f32),
    Constant(f32),
}

fn parse(set: &str) -> Set {
    let set = set.trim();
    let number = |t: &str| t.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
    match set.strip_prefix("constant:") {
        Some(level) => number(level).map_or(Set::Off, Set::Constant),
        None => number(set).map_or(Set::Off, Set::Estimate),
    }
}

fn set() -> Set {
    static SET: OnceLock<Set> = OnceLock::new();
    *SET.get_or_init(|| parse(&std::env::var("LEONIDA_AMBIENT").unwrap_or_default()))
}

/// Whether the stand-in is on: set, and the title's rays find nothing.
pub(crate) fn on() -> bool {
    // Leonida: `LEONIDA_AB=<s>,LEONIDA_AMBIENT_ON` measures what the passes cost on the card in one run
    // (off: the title's shading as it is with the rays off); unset, as `LEONIDA_AMBIENT` says.
    set() != Set::Off && !crate::pipeline::builder_runs() && switched_on()
}

fn switched_on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_AMBIENT_ON") {
        return on;
    }
    crate::toggled!("LEONIDA_AMBIENT_ON")
}

/// The most the air scatters, as a multiple of the light around
/// (`LEONIDA_AMBIENT_AIR=<multiple>`; unset or 0: what the title has).
fn air() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_AMBIENT_AIR").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 0.0).unwrap_or(0.0)
    })
}

/// How the slow mean of the light around follows the frames
/// (`LEONIDA_AMBIENT_SETTLE=<time constant in ms>[,<jump factor>[,<fresh
/// seconds>]]`, or `LEONIDA_AMBIENT_SETTLE=1`: 250,3; unset or 0: 0.04 of
/// the way a frame, as before, which is 25 frames: 0.8 s at the console's 30
/// frames a second, several seconds at the low rates here, the haze that
/// hangs in a room after walking in). Set, it is the same share of the way a
/// second whatever the frame rate, and a change by more than the jump factor
/// (default 3; 0: none) is taken at once. Fresh seconds (default 0: none):
/// for that long after such a jump the light the title's own resolve left is
/// bounded by the estimate, not `LEONIDA_AMBIENT_MOST` times it. Live with
/// `LEONIDA_AB=<s>,LEONIDA_AMBIENT_SETTLE` (on: the value asked, or 250,3).
/// From avatarmanz/ScarlettPort-7900XTX b4ba4bbb and 9576c45f, through
/// ZigZagBoi1/ScarlettPort f059bbf (GPL-3.0-or-later), without the light
/// probe.
#[derive(Clone, Copy)]
struct Settle {
    ms: f32,
    jump: f32,
    fresh: f32,
}

fn settle() -> Option<Settle> {
    static SET: OnceLock<Option<Settle>> = OnceLock::new();
    let asked = *SET.get_or_init(|| {
        let var = std::env::var("LEONIDA_AMBIENT_SETTLE");
        #[cfg(feature = "diagnostics")]
        let var = if var.is_err() && crate::ab::bit("LEONIDA_AMBIENT_SETTLE").is_some() { Ok("1".to_owned()) } else { var };
        let set = var.ok()?;
        let set = if set.trim() == "1" { "250,3".to_owned() } else { set };
        let mut parts = set.split(',').map(|p| p.trim().parse::<f32>().ok());
        let ms = parts.next().flatten().filter(|v| v.is_finite() && *v > 0.0)?;
        let jump = parts.next().flatten().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(3.0);
        let fresh = parts.next().flatten().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0);
        tracing::info!(ms, jump, fresh, "the stand-in's mean of the light around settles by the clock (LEONIDA_AMBIENT_SETTLE)");
        Some(Settle { ms, jump, fresh })
    });
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_AMBIENT_SETTLE") {
        return asked.filter(|_| on);
    }
    asked
}

/// The share of the way the slow mean goes at this frame's keeping
/// ([`Role::Radiance`]; the other passes do not read it).
fn follow(role: Role, settle: Option<Settle>) -> f32 {
    match settle {
        Some(settle) if role == Role::Radiance => 1.0 - (-frame_ms(role) / settle.ms).exp(),
        _ => 0.04,
    }
}

/// Milliseconds since the last keeping ([`Role::Radiance`], once a frame);
/// the first, and after a pause of over a second, as a frame of 30. Other
/// roles: the last answer.
fn frame_ms(role: Role) -> f32 {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    static DT: AtomicU32 = AtomicU32::new(0x4204_0000); // 33.0
    if role != Role::Radiance {
        return f32::from_bits(DT.load(Relaxed));
    }
    // (Asked twice in a keeping: the words and the share.)
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    if ASKED.swap(now, Relaxed) == now {
        return f32::from_bits(DT.load(Relaxed));
    }
    let last = LAST.swap(now, Relaxed);
    let dt = match now.saturating_sub(last) {
        0 => 1.0,
        dt if last == 0 || dt > 1000 => 33.0,
        dt => dt as f32,
    };
    DT.store(dt.to_bits(), Relaxed);
    dt
}

/// LOCAL: how many times the estimate the title's own result may keep
/// (`LEONIDA_AMBIENT_MOST=<multiple>`, 4 when unset). Without rays the
/// probes hold the sky's light indoors too; at 4 times the estimate a room
/// looked towards a window or the sky goes very bright.
fn most() -> f32 {
    #[cfg(feature = "diagnostics")]
    for (name, value) in [("MOST_4", 4.0), ("MOST_8", 8.0), ("MOST_16", 16.0), ("MOST_32", 32.0)] {
        if crate::ab::pick(name) == Some(true) {
            return value;
        }
    }
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_AMBIENT_MOST").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 0.0).unwrap_or(4.0)
    })
}

/// BTA (2026-12-13): no daylight share and no remembered room light while the picture has a cutscene's black bars
/// (`crate::bars`). In cutscenes the floors flattened the title's own lighting: the prison interview evenly lit where the
/// console shows a hard sunbeam in a dark room (a console recording of it; with both floors off it matches). Out of
/// cutscenes they stay: they keep rooms lit by day. `LEONIDA_CUTSCENE_FLOORS=1`, live with `LEONIDA_AB=<s>,CUTSCENE_FLOORS`.
fn cutscene_floors_off() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("CUTSCENE_FLOORS") {
        return on && crate::bars::now();
    }
    crate::bars::wanted() && crate::bars::now()
}

/// Leonida: the brightest a reflection may be, as a multiple of the light
/// around (`LEONIDA_REFLECT_MOST=<multiple>`; unset or 0: reflections as the
/// title left them). Also pulls colours far from grey towards it: the
/// misses' sky and stale history are what made eyes and posters glow.
///
/// Off unless asked for since the renderer changed (cool_fox's, with DLSS
/// in place of the title's upscaler): it had not been shown to do what it
/// is for there. It had not run there at all: the title dispatches
/// `CS_UpdateHistory` indirectly, and the guard followed direct dispatches
/// only (`draw.rs` follows both since 2026-11-28). Running, with 0.5, the
/// oily white sheen of wooden floors indoors and the white glow of eyes are
/// gone in the hero's house, and the water and sky outdoors look the same
/// (on and off by turns in one run, rf2-rab1/rab2): the launcher sets 0.5. (It was first taken for the
/// cause of the posterized picture of some runs: run n2 with it was
/// posterized and run n3 without it was not. Runs n4 and p1, without it,
/// were posterized too: that fault comes and goes by the run, whatever
/// this is set to.)
fn reflect_most() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    let set = *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_REFLECT_MOST").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v >= 0.0).unwrap_or(0.0)
    });
    // Leonida: `LEONIDA_AB=<s>,LEONIDA_REFLECT_MOST` turns it on (the value
    // asked, or 0.5 as maren-halv/VIctory-DXR 6c30d58 had it) and off by turns,
    // to compare the same place both ways in one run.
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_REFLECT_MOST") {
        return if !on { 0.0 } else if set > 0.0 { set } else { 0.5 };
    }
    set
}

/// The brightest a reflection in a see-through surface may be, as a multiple of the light around
/// (`LEONIDA_GLASS_MOST=<multiple>`; unset or 0: as the title left them). With `LEONIDA_AB=<s>,LEONIDA_GLASS_MOST`
/// on (the value asked, or 2) and off by turns. Leaving the program out instead matched another port's picture of
/// the interview, but would take the sky out of every window outdoors (10 Dec 2026).
fn glass_most() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    let set = *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_GLASS_MOST").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 0.0).unwrap_or(0.0)
    });
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_GLASS_MOST") {
        return if !on { 0.0 } else if set > 0.0 { set } else { 2.0 };
    }
    set
}

/// BTA (2026-12-11): the light remembered of the room (`LEONIDA_AMBIENT_ROOM=<share>[,<seconds>]`; unset or 0: none).
/// The estimate knows only what is on screen: when the view closed in on a face (the wardrobe in the hero's house), the
/// window and the lamp left it and the room went black in four seconds. The brightest light around of the last
/// `seconds` (60) is kept, the street's for two, and no surface gets less than `share` of it, shaded in creases as the rest.
/// `LEONIDA_AB=<s>,LEONIDA_AMBIENT_ROOM` turns it on (the value asked, or 0.4) and off by turns.
fn room() -> (f32, f32) {
    static SET: OnceLock<(f32, f32)> = OnceLock::new();
    let set = *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_AMBIENT_ROOM").unwrap_or_default();
        let mut parts = set.split(',').map(|v| v.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v >= 0.0));
        let share = parts.next().flatten().unwrap_or(0.0);
        let seconds = parts.next().flatten().unwrap_or(60.0);
        if share > 0.0 {
            tracing::info!(share, seconds, "the room's light is remembered when it leaves the view (LEONIDA_AMBIENT_ROOM)");
        }
        (share, seconds)
    });
    #[cfg(feature = "diagnostics")]
    {
        for (switch, share) in [("ROOM_2", 0.2), ("ROOM_4", 0.4), ("ROOM_8", 0.8)] {
            if crate::ab::pick(switch) == Some(true) {
                return (share, set.1);
            }
        }
        if let Some(on) = crate::ab::pick("LEONIDA_AMBIENT_ROOM") {
            return (if !on { 0.0 } else if set.0 > 0.0 { set.0 } else { 0.4 }, set.1);
        }
    }
    set
}

/// BTA (2026-12-11): how far the sky's light must fall at once for the room's remembered light to be let go
/// (`LEONIDA_AMBIENT_ROOM_SKY=<factor>`; unset or 0: never, the room's light fades over its seconds as before). The
/// clock jumps when the player sleeps, a cutscene skips hours or our tools set the time: from midday to 22:00 the room
/// kept the midday light for two minutes (living room 26.8 at 8 s, 18.1 at 150 s). A sunset takes minutes, and the
/// sky's light is compared with its own mean of the last ten seconds, so only a jump lets go.
/// `LEONIDA_AB=<s>,LEONIDA_AMBIENT_ROOM_SKY` turns it on (the value asked, or 4) and off by turns.
fn room_sky() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    let set = *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_AMBIENT_ROOM_SKY").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 1.0).unwrap_or(0.0)
    });
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_AMBIENT_ROOM_SKY") {
        return if !on { 0.0 } else if set > 0.0 { set } else { 4.0 };
    }
    set
}

/// BTA (2026-12-11): the share of the sky's mean light every surface gets at least (`LEONIDA_AMBIENT_DAY=<share>`; unset
/// or 0: none), shaded in creases. By day most of a room's light came in by its windows and bounced: with rays the title
/// measured 9.2 in the hero's house at 16:43 and 0.33 at 23:00, without them 0.33 at both, so rooms were lit as at night by
/// day. The estimate cannot find it (a window is a few texels, the blinds bounce nothing). Outdoors the title's own light
/// of the sky is more than this, and at night the sky has next to none.
/// `LEONIDA_AB=<s>,LEONIDA_AMBIENT_DAY` turns it on (the value asked, or 0.1) and off by turns.
fn day() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    let set = *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_AMBIENT_DAY").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 0.0).unwrap_or(0.0)
    });
    #[cfg(feature = "diagnostics")]
    {
        for (switch, share) in [("DAY_003", 0.003), ("DAY_01", 0.01), ("DAY_03", 0.03), ("DAY_1", 0.1), ("DAY_3", 0.3)] {
            if crate::ab::pick(switch) == Some(true) {
                return share;
            }
        }
        if let Some(on) = crate::ab::pick("LEONIDA_AMBIENT_DAY") {
            return if !on { 0.0 } else if set > 0.0 { set } else { 0.1 };
        }
    }
    set
}

/// The least diffuse light the estimate gives
/// (`LEONIDA_AMBIENT_FLOOR=<level>`, with `LEONIDA_AMBIENT` a number; unset
/// or 0: no floor), a warm fill shaded in creases as the constant stand-in
/// is. The estimate follows the light the visible surfaces send out, which
/// is direct light only: a room lit mostly by light that bounced (the hero's
/// house, every interior away from its windows and lamps) gets almost none,
/// walls and ceilings near black. `LEONIDA_AB=<s>,LEONIDA_AMBIENT_FLOOR`
/// turns it on (the value asked, or 0.4) and off by turns.
///
/// From DoubleGhosty/cool_fox 98c3333 (`VICTORY_AMBIENT_FLOOR`, 0.4 in its
/// launcher), GPL-3.0-or-later.
fn floor() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    let set = *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_AMBIENT_FLOOR").unwrap_or_default();
        let v = set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 0.0).unwrap_or(0.0);
        if v > 0.0 {
            tracing::info!(floor = v, "the stand-in's estimate is held at least at a fill (LEONIDA_AMBIENT_FLOOR)");
        }
        v
    });
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_AMBIENT_FLOOR") {
        return if !on { 0.0 } else if set > 0.0 { set } else { 0.4 };
    }
    set
}

/// The most light transparent surfaces and particles get from around them,
/// as a multiple of the light around (`LEONIDA_AMBIENT_ALPHA=<multiple>`;
/// unset or 0: what the title has). `LEONIDA_AB=<s>,LEONIDA_AMBIENT_ALPHA`
/// turns it on (the value asked, or 4) and off by turns.
///
/// The title keeps that light in a volume before the eye (32x16 cells, 64
/// deep; a mean and a direction a cell) from rays of its own
/// (`CS_GatherAlphaVBuffer`, `CS_ShadeAlpha`, then a variance and a spatial
/// filter). Without the structures its rays find the sky from everywhere,
/// and the dust in a room's air is lit as under the open sky: white specks
/// all over the picture (the hero's house). Bounded right after the last
/// program that writes it, by the pass that bounds the air's light; under
/// the sky the light around is of the sky's order and the bound changes
/// little.
///
/// From KyleS98/VIctory-Neo a6e85c6 (`VICTORY_AMBIENT_ALPHA`, specks gone at
/// 1 and at 4 in the story's first house), GPL-3.0-or-later.
fn alpha() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    let set = *SET.get_or_init(|| {
        let set = std::env::var("LEONIDA_AMBIENT_ALPHA").unwrap_or_default();
        set.trim().parse().ok().filter(|v: &f32| v.is_finite() && *v > 0.0).unwrap_or(0.0)
    });
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("LEONIDA_AMBIENT_ALPHA") {
        return if !on { 0.0 } else if set > 0.0 { set } else { 4.0 };
    }
    set
}

/// Strength and radius of the creases' shade.
fn shade() -> [f32; 2] {
    static SET: OnceLock<[f32; 2]> = OnceLock::new();
    *SET.get_or_init(|| {
        let mut shade = [1.0, 0.6];
        let set = std::env::var("LEONIDA_AMBIENT_SHADE").unwrap_or_default();
        for (to, v) in shade.iter_mut().zip(set.split(',')) {
            if let Ok(v) = v.trim().parse() {
                *to = v;
            }
        }
        shade
    })
}

const SOURCE: &str = r#"
#if defined(PLACE) || defined(GATHER) || defined(RAISE)
#define RESOLVE_DEPTH
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2), DescriptorTable(SRV(t0))"
#else
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2)"
#endif
#define CX 64
#define CY 36
#define CELLS (CX * CY)
#define ROOM (2 * CELLS + 1)
#define PX 160
#define PY 90
cbuffer Set : register(b0) {
    float level; float constant; float strength; float radius;
    float near; float tan_y; uint width; uint height;
    float follow; float most; float air; float unused;
    float jump; float fresh; float dt; float lowest;
};
// Cells: the light they send out (then, at CELLS, the slow mean), from
// CELLS + 1 on where they are.
RWStructuredBuffer<float4> cells : register(u1);
// Three a point: red, green and blue, each a mean and a direction.
RWStructuredBuffer<float4> points : register(u2);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

#ifdef RESOLVE_DEPTH
Texture2D<float> depth : register(t0);
// The point seen at a texel, in metres from the eye (x right, y up, z away).
float3 seen(int2 p, float2 size) {
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    float z = min(near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_y * size.x / size.y * z, -ndc.y * tan_y * z, z);
}
#endif

#ifdef KEEP
RWTexture2D<float3> radiance : register(u0);
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void keep(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    radiance.GetDimensions(w, h);
    float3 sum = 0;
    for (uint y = 0; y < 5; y++) for (uint x = 0; x < 5; x++) {
        uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * float2(w, h) / float2(CX, CY));
        float3 c = max(radiance[p], 0.0);
        c = any(isnan(c)) || any(isinf(c)) ? 0.0 : c;
        // Lamps and glints count, but not for everything.
        sum += c / max(1.0, dot(c, LUMA) / 20.0);
    }
    cells[at.y * CX + at.x] = float4(sum / 25.0, 1.0);
}
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void mean() {
    float3 sum = 0;
    for (uint i = 0; i < CELLS; i++) sum += cells[i].rgb;
    float4 was = cells[CELLS];
    float3 now = sum / CELLS;
    // (`jump` > 0: a change of more than that factor either way is
    // followed at once, as a new room is.)
    float a = max(dot(now, LUMA), 1e-5), b = max(dot(was.rgb, LUMA), 1e-5);
    bool jumped = jump > 0.0 && max(a / b, b / a) > jump;
    // Its fourth part: seconds since the light around last jumped (from
    // 0.001; 0: nothing kept yet).
    float age = was.a > 0.0 && !jumped ? was.a + dt : 0.001;
    cells[CELLS] = float4(was.a > 0.0 ? lerp(was.rgb, now, jumped ? 1.0 : follow) : now, age);
    // BTA: the room's light, remembered: up within half a second, down over `lowest` seconds, so that a view
    // with little light in it (a face, a dark corner) does not darken the room it is in. Light seen together
    // with the sky is the street's, not the room's: it is let go in two seconds, until the light on screen has
    // caught up. The fourth part: the light on screen now, below 0 while what is kept is the street's.
    float4 room = cells[ROOM];
    float sky = 0.0;
    for (uint k = 0; k < CELLS; k++) sky += cells[CELLS + 1 + k].z > 900.0 ? 1.0 : 0.0;
    float left = a / max(dot(room.rgb, LUMA), 1e-5);
    bool street = sky > 0.03 * CELLS || (room.a < 0.0 && left < 0.7);
    float over = left > 1.0 ? 0.5 : street || left < 0.01 ? 2.0 : max(lowest, 0.1);
    float share = 1.0 - exp(-(dt > 0.0 ? dt : 0.04) / over);
    // BTA: the sky's light falling by more than `unused` times its mean of the last ten seconds is a jump of the
    // clock (sleep, a cutscene, a teleport), not a sunset: for three seconds the room's light follows the light on
    // screen within a quarter of a second, as the screen itself catches up with the new hour a few frames after the
    // sky (one frame was not enough: the room took the old light again). (`unused` 0: never.) The fourth part
    // counts the seconds left, the second how many times it happened (for the log).
    float step = dt > 0.0 ? dt : 0.04;
    float4 kept = cells[ROOM + 3];
    float sky_now = dot(cells[ROOM + 2].rgb, LUMA);
    bool dropped = unused > 0.0 && kept.x > 0.0 && sky_now > 0.0 && sky_now * unused < kept.x;
    float left_s = dropped ? 3.0 : max(kept.w - step, 0.0);
    if (sky_now > 0.0) kept.x = dropped || kept.x <= 0.0 ? sky_now : lerp(kept.x, sky_now, 1.0 - exp(-step / 10.0));
    cells[ROOM + 3] = float4(kept.x, kept.y + (dropped ? 1.0 : 0.0), unused, left_s);
    if (left_s > 0.0) share = 1.0 - exp(-step / 0.25);
    cells[ROOM] = float4(room.a != 0.0 ? lerp(room.rgb, now, share) : now, street ? -a : a);
}
#endif

#ifdef PLACE
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(CX, CY)), size);
    cells[CELLS + 1 + at.y * CX + at.x] = float4(p, p.z * p.z);
}
#endif

#ifdef GATHER
[RootSignature(RS)]
[numthreads(8, 2, 1)]
void gather(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0;
    float3 toward = 0, light = 0, red = 0, green = 0, blue = 0;
    for (uint i = 0; i < CELLS; i++) {
        float4 c = cells[CELLS + 1 + i];
        float3 L = cells[i].rgb;
        float3 d = c.xyz - p;
        float dd = dot(d, d);
        float w = c.w / (dd + r2);
        float3 dir = d / sqrt(dd + 0.25 * r2);
        whole += w;
        toward += w * dir;
        light += w * L;
        red += w * L.r * dir;
        green += w * L.g * dir;
        blue += w * L.b * dir;
    }
    whole = max(whole, 1e-6);
    light /= whole;
    toward /= whole;
    uint at0 = (at.y * PX + at.x) * 3;
    points[at0] = float4(red / whole - light.r * toward, light.r);
    points[at0 + 1] = float4(green / whole - light.g * toward, light.g);
    points[at0 + 2] = float4(blue / whole - light.b * toward, light.b);
}
#endif

#ifdef AIR
RWTexture3D<float3> scattered : register(u0);
// No more than a multiple of the light around: of the room as the last
// seconds showed it, and of the surface seen in this direction (towards a
// window the air outside may be as bright as the sky is).
[RootSignature(RS)]
[numthreads(8, 8, 2)]
void clear_air(uint3 at : SV_DispatchThreadID) {
    uint w, h, d;
    scattered.GetDimensions(w, h, d);
    if (at.x >= w || at.y >= h || at.z >= d) return;
    uint2 q = min(uint2((float2(at.xy) + 0.5) / float2(w, h) * float2(PX, PY)), uint2(PX - 1, PY - 1));
    uint at0 = (q.y * PX + q.x) * 3;
    float3 seen_there = float3(points[at0].w, points[at0 + 1].w, points[at0 + 2].w);
    float far = float(at.z) / float(d);
    float cap = air * lerp(dot(cells[CELLS].rgb, LUMA), dot(seen_there, LUMA), far);
    float3 c = scattered[at];
    // A cell that holds no number (NaN) or an infinity (its exponent bits all set) is added up
    // along every view ray through it, and the upscaler shows a NaN as black (a black sun, black
    // or white patches). No comparison with a NaN holds, so the cap below let it through: such a
    // cell is no light. After voidopcode/vilocity bf68945 (GPL-3.0), whose volume also carries
    // what the air lets through; this one is colour alone.
    if (any((asuint(c) & 0x7f800000u) == 0x7f800000u)) { scattered[at] = float3(0.0, 0.0, 0.0); return; }
    float has = dot(c, LUMA);
    if (has > cap) scattered[at] = c * (cap / has);
}
#endif

// R9G9B9E5 kept in 32-bit integers (the light and the reflections).
float3 unpack(uint v) {
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2(float(v >> 27) - 24.0);
}
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}

#ifdef SKYLIGHT
RWTexture2D<float3> whole_sky : register(u0);
// BTA: the mean of the sky's light over its picture (`day`).
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void skylight(uint3 at : SV_DispatchThreadID) {
    float3 sum = 0;
    float lit = 0;
    for (uint y = 0; y < 16; y++) for (uint x = 0; x < 16; x++) {
        float3 c = max(whole_sky[uint2((float2(x, y) + 0.5) * float2(width, height) / 16.0)], 0.0);
        if (any((asuint(c) & 0x7f800000u) == 0x7f800000u)) continue;
        float v = dot(c, LUMA);
        sum += c / max(1.0, v / 200.0);
        lit += v > 0.0 ? 1.0 : 0.0;
    }
    cells[ROOM + 2] = float4(sum / max(lit, 1.0), lit / 256.0);
}
#endif

#ifdef SKY
RWTexture2D<uint> title : register(u0);
// BTA: how bright the title's own answer is: without rays every probe sees the open sky, indoors too. The lower
// quartile, the middle, the upper quartile and the mean of 64x36 texels (by 64 steps of half a stop).
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void sky(uint3 at : SV_DispatchThreadID) {
    uint bins[64];
    uint b;
    for (b = 0; b < 64; b++) bins[b] = 0;
    float sum = 0;
    for (uint y = 0; y < CY; y++) for (uint x = 0; x < CX; x++) {
        float3 c = unpack(title[uint2((float2(x, y) + 0.5) * float2(width, height) / float2(CX, CY))]);
        float v = dot(c, LUMA);
        sum += v;
        bins[uint(clamp(2.0 * log2(max(v, 1e-9)) + 40.0, 0.0, 63.0))]++;
    }
    float3 found = 0;
    uint seen_so_far = 0;
    for (b = 0; b < 64; b++) {
        seen_so_far += bins[b];
        float v = exp2((float(b) + 0.5 - 40.0) * 0.5);
        if (found.x == 0.0 && seen_so_far * 4 >= CELLS) found.x = v;
        if (found.y == 0.0 && seen_so_far * 2 >= CELLS) found.y = v;
        if (found.z == 0.0 && seen_so_far * 4 >= CELLS * 3) found.z = v;
    }
    cells[ROOM + 1] = float4(found, sum / CELLS);
}
#endif

#ifdef REFLECT
RWTexture2D<uint> kept : register(u0);
// Leonida: a reflection no brighter than `unused` times the room's light,
// and a colour more than twice as strong in one channel as its grey pulled
// towards that grey (nothing lit by the scene does that; a miss's sky or a
// stale history does).
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void guard_reflect(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    float3 c = unpack(kept[at.xy]);
    float y = dot(c, LUMA);
    float peak = max(c.r, max(c.g, c.b));
    c = lerp(c, y.xxx, saturate((peak / max(y, 1e-6) - 2.0) * 0.5));
    float cap = unused * max(dot(cells[CELLS].rgb, LUMA), 0.05);
    if (y > cap) c *= cap / y;
    kept[at.xy] = pack(c);
}
#endif

#ifdef GLASS
RWTexture2D<uint> glass : register(u0);
// No brighter than `unused` times the light around: of the room, or of what is seen in this direction.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void guard_glass(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    float3 c = unpack(glass[at.xy]);
    float y = dot(c, LUMA);
    if (!(y > 0.0)) return;
    uint2 q = min(uint2((float2(at.xy) + 0.5) / float2(width, height) * float2(PX, PY)), uint2(PX - 1, PY - 1));
    uint at0 = (q.y * PX + q.x) * 3;
    float3 seen_there = float3(points[at0].w, points[at0 + 1].w, points[at0 + 2].w);
    float cap = unused * max(max(dot(cells[CELLS].rgb, LUMA), dot(seen_there, LUMA)), 1e-4);
    if (y > cap) glass[at.xy] = pack(c * (cap / y));
}
#endif

#ifdef RAISE
RWTexture2D<uint> light : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float3 c = seen(p, size);
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    // How open it is (as in beloooo's cd9f78ce).
    float open = 1.0;
    float px = min(radius * size.y / (2.0 * tan_y * c.z), 128.0);
    float noise = frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
    if (strength > 0.0 && px >= 1.5 && c.z < 400.0) {
        float sum = 0.0;
        const int N = 12;
        for (int i = 0; i < N; i++) {
            float a = i * 2.399963 + noise * 6.2831853;
            float2 o = float2(cos(a), sin(a)) * (sqrt((i + 0.5) / N) * px);
            float3 v = seen(p + int2(round(o)), size) - c;
            float vv = dot(v, v);
            float over = dot(v, n) - 0.004 * c.z - 0.005;
            sum += max(over, 0.0) / sqrt(vv + 1e-6) * saturate(1.0 - vv / (radius * radius));
        }
        open = saturate(1.0 - strength * 2.0 * sum / N);
    }
    float3 found;
    if (constant > 0.0) {
        found = float3(1.0, 0.98, 0.94) * constant * open;
        light[p] = pack(found);
        return;
    }
    // Between the four points around, those at its own depth first; which
    // four is dithered a little.
    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5 + (noise - 0.5) * 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float w = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * PX + q.x) * 3;
        sr += w * points[at0];
        sg += w * points[at0 + 1];
        sb += w * points[at0 + 2];
        sum += w;
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    found = all + 1.2 * float3(dot(sr.xyz, n), dot(sg.xyz, n), dot(sb.xyz, n)) / sum;
    found = clamp(found, 0.2 * all, 2.5 * all);
    found = lerp(found, cells[CELLS].rgb, 0.2) * level * open;
    found = any((asuint(found) & 0x7f800000u) == 0x7f800000u) ? 0.0 : max(found, 0.0);
    // At least the floor (`LEONIDA_AMBIENT_FLOOR`), shaded in creases as the rest.
    found = max(found, float3(1.0, 0.98, 0.94) * lowest * open);
    // BTA: nor less than a share (`unused`) of the light remembered of the room (`LEONIDA_AMBIENT_ROOM`).
    if (unused > 0.0) found = max(found, cells[ROOM].rgb * unused * open);
    // BTA: nor less than a share (`air`, unused here) of the sky's light, most of its blue left outside (`day`).
    if (air > 0.0) {
        float3 sky = cells[ROOM + 2].rgb;
        found = max(found, lerp(dot(sky, LUMA).xxx, sky, 0.3) * air * open);
    }
    float3 was = unpack(light[p]);
    // Magenta (green far below red and blue) is what the probes' memory held, not light.
    // Ported from cocainebunnylaboratories/cblvictoryvi 1bf62e1 (after Belobug/VIctory-Belobug-AMD 81ebb7bd, GPL-3.0).
    if (MAGENTA_DROP && was.g < 0.5 * min(was.r, was.b) && max(was.r, was.b) > 0.02) was = 0.0;
    // What the program left counts as far as it can be true: the sky's light
    // outdoors, not the blocks of other memory.
    // For `fresh` seconds after the light around jumped (a new room) the
    // title's leftover counts for no more than the estimate, then up to
    // `most` times it again: its history holds the place before.
    float bound = fresh > 0.0 ? lerp(1.0, most, saturate(cells[CELLS].a / fresh)) : most;
    float top = max(dot(found, LUMA) * bound, 1e-6);
    float has = dot(was, LUMA);
    was *= min(1.0, top / max(has, 1e-6));
    light[p] = pack(max(was, found));
}
#endif
"#;

/// Bytes of the cells' buffer and of the points'.
const CELLS: u64 = 64 * 36;
const CELL_BYTES: u64 = (2 * CELLS + 5) * 16;
const POINT_BYTES: u64 = 160 * 90 * 48;

struct Pass {
    root: ID3D12RootSignature,
    /// The same with the scene's depth, for the roles that read it.
    resolve_root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    mean: ID3D12PipelineState,
    place: ID3D12PipelineState,
    gather: ID3D12PipelineState,
    raise: ID3D12PipelineState,
    air: ID3D12PipelineState,
    reflect: ID3D12PipelineState,
    glass: ID3D12PipelineState,
    sky: ID3D12PipelineState,
    skylight: ID3D12PipelineState,
    cells: ID3D12Resource,
    points: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn make(device: &ID3D12Device, buffer: impl Fn(u64) -> Option<ID3D12Resource>) -> windows::core::Result<Pass> {
    let mut root: Option<ID3D12RootSignature> = None;
    let mut resolve_root: Option<ID3D12RootSignature> = None;
    let mut pipeline = |part: &str, entry| -> windows::core::Result<ID3D12PipelineState> {
        let code = crate::host::compile(&format!("#define {part}\n#define MAGENTA_DROP {}\n{SOURCE}", u32::from(crate::toggled!("LEONIDA_AMBIENT_MAGENTA"))), entry, s!("cs_5_1"))?;
        let root = if matches!(part, "PLACE" | "GATHER" | "RAISE") { &mut resolve_root } else { &mut root };
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            if root.is_none() {
                *root = Some(device.CreateRootSignature(0, &code)?);
            }
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&*root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            device.CreateComputePipelineState(&desc)
        }
    };
    let keep = pipeline("KEEP", s!("keep"))?;
    let mean = pipeline("KEEP", s!("mean"))?;
    let place = pipeline("PLACE", s!("place"))?;
    let gather = pipeline("GATHER", s!("gather"))?;
    let raise = pipeline("RAISE", s!("raise"))?;
    let air = pipeline("AIR", s!("clear_air"))?;
    let reflect = pipeline("REFLECT", s!("guard_reflect"))?;
    let glass = pipeline("GLASS", s!("guard_glass"))?;
    let sky = pipeline("SKY", s!("sky"))?;
    let skylight = pipeline("SKYLIGHT", s!("skylight"))?;
    let made = |bytes| buffer(bytes).ok_or_else(windows::core::Error::empty);
    Ok(Pass {
        root: root.ok_or_else(windows::core::Error::empty)?,
        resolve_root: resolve_root.ok_or_else(windows::core::Error::empty)?,
        keep,
        mean,
        place,
        gather,
        raise,
        air,
        reflect,
        glass,
        sky,
        skylight,
        cells: made(CELL_BYTES)?,
        points: made(POINT_BYTES)?,
    })
}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let host = host()?;
        make(&host.device, |bytes| host.uav_buffer(bytes))
            .inspect_err(|e| tracing::warn!(error = %e, "no stand-in for the indirect light"))
            .ok()
    })
    .as_ref()
}

fn uav_barrier(list: &ID3D12GraphicsCommandList) {
    let barrier = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
    // SAFETY: an open list; the barrier names no resource.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

/// Whether the light of a frame has been kept: the estimate has something
/// to begin with.
static KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the passes read and write, as views in the heap the list has set.
pub(crate) struct Views {
    /// The image the title's program just wrote.
    pub(crate) image: D3D12_GPU_DESCRIPTOR_HANDLE,
    /// The scene's depth, for [`Role::Resolve`].
    pub(crate) depth: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
    /// The size of the image, and how many slices it has.
    pub(crate) size: [u32; 2],
    pub(crate) slices: u32,
}

/// After the title's program of that role, in `list` with the program's view
/// heap set. Replaces the list's compute root signature and pipeline; false
/// if it recorded nothing.
pub(crate) fn after(list: &HostList, role: Role, views: &Views) -> bool {
    use std::sync::atomic::Ordering;
    let Some(pass) = pass() else {
        return false;
    };
    let (level, constant) = match set() {
        Set::Off => return false,
        Set::Estimate(level) => (level, 0.0f32),
        Set::Constant(level) => (0.0, level),
    };
    if !matches!(role, Role::Radiance | Role::Sky) && constant == 0.0 && !KEPT.load(Ordering::Relaxed) {
        return false;
    }
    if role == Role::Air && (constant > 0.0 || air() == 0.0) {
        return false;
    }
    if role == Role::Alpha && (constant > 0.0 || alpha() == 0.0) {
        return false;
    }
    if role == Role::Glass && (constant > 0.0 || glass_most() == 0.0) {
        return false;
    }
    if role == Role::Reflect && (constant > 0.0 || reflect_most() == 0.0) {
        return false;
    }
    if role == Role::Sky && (constant > 0.0 || day() == 0.0) {
        return false;
    }
    // The first two of each role (one count for all hid the later roles).
    static SAID: Mutex<[u8; 7]> = Mutex::new([0; 7]);
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let n = &mut said[role as usize];
        if *n < 2 {
            *n += 1;
            tracing::info!(?role, size = ?views.size, level, constant, "a stand-in for the indirect light");
        }
    }
    list.keep(&pass.cells);
    list.keep(&pass.points);
    let [strength, radius] = shade();
    let floats = [level, constant, strength, radius, 0.1, 0.45];
    let mut words = [0u32; 16];
    for (to, v) in words.iter_mut().zip(floats) {
        *to = v.to_bits();
    }
    words[6] = views.size[0];
    words[7] = views.size[1];
    let settle = settle();
    words[8] = follow(role, settle).to_bits();
    words[9] = most().to_bits();
    words[10] = if role == Role::Alpha { alpha() } else { air() }.to_bits();
    words[11] = if role == Role::Glass { glass_most() } else { reflect_most() }.to_bits();
    words[12] = settle.map_or(0.0, |s| s.jump).to_bits();
    words[13] = settle.map_or(0.0, |s| s.fresh).to_bits();
    words[14] = (frame_ms(role) / 1000.0).to_bits();
    if role == Role::Resolve {
        words[15] = floor().to_bits();
        let bare = cutscene_floors_off();
        words[11] = if bare { 0.0 } else { room().0 }.to_bits();
        words[10] = if bare { 0.0 } else { day() }.to_bits();
    } else if role == Role::Radiance {
        words[15] = room().1.to_bits();
        words[11] = room_sky().to_bits();
    }
    let l = &list.list;
    // SAFETY: an open list with the heap of the views set; the title's
    // program has just used both views, so their textures are in the states
    // these views need; buffers the list keeps.
    unsafe {
        uav_barrier(l);
        // The depth is bound only where it is read: a table nobody sets is
        // undefined on some drivers.
        l.SetComputeRootSignature(if views.depth.is_some() { &pass.resolve_root } else { &pass.root });
        l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, views.image);
        l.SetComputeRootUnorderedAccessView(2, pass.cells.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(3, pass.points.GetGPUVirtualAddress());
        if let Some(depth) = views.depth {
            l.SetComputeRootDescriptorTable(4, depth);
        }
        let run = |pso: &ID3D12PipelineState, x, y, z| {
            l.SetPipelineState(pso);
            l.Dispatch(x, y, z);
            uav_barrier(l);
        };
        match role {
            Role::Radiance => {
                run(&pass.keep, 8, 9, 1);
                run(&pass.mean, 1, 1, 1);
                #[cfg(feature = "diagnostics")]
                say_levels(l, &pass.cells);
                #[cfg(feature = "diagnostics")]
                say_rows(l, &pass.cells);
                KEPT.store(true, Ordering::Relaxed);
            }
            Role::Air | Role::Alpha => {
                run(&pass.air, views.size[0].div_ceil(8), views.size[1].div_ceil(8), views.slices.div_ceil(2))
            }
            Role::Glass => run(&pass.glass, views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1),
            Role::Sky => run(&pass.skylight, 1, 1, 1),
            Role::Reflect => run(&pass.reflect, views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1),
            Role::Resolve => {
                #[cfg(feature = "diagnostics")]
                if crate::asked!("LEONIDA_AMBIENT_SAY") {
                    // The other root signature's layout begins the same way, so its arguments are set again after.
                    l.SetComputeRootSignature(&pass.root);
                    l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
                    l.SetComputeRootDescriptorTable(1, views.image);
                    l.SetComputeRootUnorderedAccessView(2, pass.cells.GetGPUVirtualAddress());
                    l.SetComputeRootUnorderedAccessView(3, pass.points.GetGPUVirtualAddress());
                    l.SetPipelineState(&pass.sky);
                    l.Dispatch(1, 1, 1);
                    uav_barrier(l);
                    l.SetComputeRootSignature(if views.depth.is_some() { &pass.resolve_root } else { &pass.root });
                    l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
                    l.SetComputeRootDescriptorTable(1, views.image);
                    l.SetComputeRootUnorderedAccessView(2, pass.cells.GetGPUVirtualAddress());
                    l.SetComputeRootUnorderedAccessView(3, pass.points.GetGPUVirtualAddress());
                    if let Some(depth) = views.depth {
                        l.SetComputeRootDescriptorTable(4, depth);
                    }
                }
                if constant == 0.0 {
                    run(&pass.place, 8, 9, 1);
                    run(&pass.gather, 20, 45, 1);
                }
                run(&pass.raise, views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1);
            }
        }
    }
    true
}

/// BTA (2026-12-11): the light on screen, its slow mean and the light remembered of the room, in the log once a second
/// (`LEONIDA_AMBIENT_SAY=1`), as the card had them some frames before.
#[cfg(feature = "diagnostics")]
fn say_levels(l: &ID3D12GraphicsCommandList, cells: &ID3D12Resource) {
    static TO: OnceLock<Option<(ID3D12Resource, usize)>> = OnceLock::new();
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if !crate::asked!("LEONIDA_AMBIENT_SAY") {
        return;
    }
    let Some((to, at)) = TO.get_or_init(|| {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 80,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        let mut at = std::ptr::null_mut();
        // SAFETY: a plain readback buffer, mapped for good.
        unsafe {
            host()?.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made).ok()?;
            made.as_ref()?.Map(0, None, Some(&mut at)).ok()?;
        }
        Some((made?, at as usize))
    }) else {
        return;
    };
    // SAFETY: an open list; both buffers live as long as the process; 80 mapped bytes.
    unsafe {
        l.ResourceBarrier(&[crate::host::transition(cells, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyBufferRegion(to, 0, cells, CELLS * 16, 16);
        l.CopyBufferRegion(to, 16, cells, (2 * CELLS + 1) * 16, 64);
        l.ResourceBarrier(&[crate::host::transition(cells, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        let now = crate::host::now_ms();
        if now.saturating_sub(LAST.load(std::sync::atomic::Ordering::Relaxed)) >= 1000 {
            LAST.store(now, std::sync::atomic::Ordering::Relaxed);
            let v = std::ptr::read_volatile(*at as *const [f32; 20]);
            let luma = |c: &[f32]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            tracing::info!("light around: on screen {:.4}, slow mean {:.4}, {} {:.4} ({:.3} {:.3} {:.3}); the title's own {:.4} {:.4} {:.4} mean {:.4}; sky {:.4} ({:.3} {:.3} {:.3}) lit {:.2}; sky kept {:.4} let go {}", v[7].abs(), luma(&v[..3]), if v[7] < 0.0 { "street" } else { "room" }, luma(&v[4..7]), v[4], v[5], v[6], v[8], v[9], v[10], v[11], luma(&v[12..15]), v[12], v[13], v[14], v[15], v[16], v[17]);
        }
    }
}

/// BTA (2026-12-13, measuring): the light of each of the 36 rows of cells and the depth they were seen at, once a
/// second (`LEONIDA_AMBIENT_ROWS=1`): whether a cutscene's black bars reach the scene the stand-in reads.
#[cfg(feature = "diagnostics")]
fn say_rows(l: &ID3D12GraphicsCommandList, cells: &ID3D12Resource) {
    static TO: OnceLock<Option<(ID3D12Resource, usize)>> = OnceLock::new();
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if !crate::asked!("LEONIDA_AMBIENT_ROWS") {
        return;
    }
    let bytes = (2 * CELLS + 1) * 16;
    let Some((to, at)) = TO.get_or_init(|| {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        let mut at = std::ptr::null_mut();
        // SAFETY: a plain readback buffer, mapped for good.
        unsafe {
            host()?.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made).ok()?;
            made.as_ref()?.Map(0, None, Some(&mut at)).ok()?;
        }
        Some((made?, at as usize))
    }) else {
        return;
    };
    // SAFETY: an open list; both buffers live as long as the process; `bytes` mapped bytes.
    unsafe {
        l.ResourceBarrier(&[crate::host::transition(cells, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyBufferRegion(to, 0, cells, 0, bytes);
        l.ResourceBarrier(&[crate::host::transition(cells, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        let now = crate::host::now_ms();
        if now.saturating_sub(LAST.load(std::sync::atomic::Ordering::Relaxed)) >= 1000 {
            LAST.store(now, std::sync::atomic::Ordering::Relaxed);
            let v = std::slice::from_raw_parts(*at as *const [f32; 4], (2 * CELLS + 1) as usize);
            let (cx, cy) = (64usize, 36usize);
            let mut light = String::new();
            let mut far = String::new();
            for y in 0..cy {
                let (mut sum, mut z) = (0.0f32, 0.0f32);
                for x in 0..cx {
                    let c = v[y * cx + x];
                    sum += 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                    z += v[(cx * cy + 1) + y * cx + x][2];
                }
                light += &format!(" {:.3}", sum / cx as f32);
                far += &format!(" {:.0}", z / cx as f32);
            }
            tracing::info!("cell rows: light{light}; depth{far}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings() {
        assert_eq!(parse(""), Set::Off);
        assert_eq!(parse("off"), Set::Off);
        assert_eq!(parse("0"), Set::Off);
        assert_eq!(parse("0.8"), Set::Estimate(0.8));
        assert_eq!(parse("constant:0.3"), Set::Constant(0.3));
        assert_eq!(parse("constant:nan"), Set::Off);
    }

    #[test]
    fn roles_by_name() {
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_a911b49c_Wrapped.."), Some(Role::Resolve));
        assert_eq!(role(b"..CS_CacheScreenSpaceRadiance_eed2fc35.."), Some(Role::Radiance));
        assert_eq!(role(b"CS_AccumulateLocalLightInscatteringVolume_7e2f5eef"), Some(Role::Air));
        assert_eq!(role(b"CS_UpdateHistory_1234"), Some(Role::Reflect));
        assert_eq!(role(b"..indirect_light_probes:CS_SpatialFilterAlpha_08e7839f_Wrapped.."), Some(Role::Alpha));
        assert_eq!(role(b"..CS_VarianceFilterAlpha_b92710bc_Wrapped.."), None);
        assert_eq!(role(b"CS_TemporalResolve"), None);
    }

    /// The passes compile with the system's compiler and the host takes them.
    #[test]
    fn the_passes_build() {
        let Some(host) = host() else {
            return;
        };
        make(&host.device, |bytes| host.uav_buffer(bytes)).expect("the passes");
    }
}
