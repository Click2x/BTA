//! Game patches after ZiZc3's VI-Patch (<https://github.com/ZiZc3/VI-Patch>), a patch set for the PS5 build of
//! the title: the same changes, made to the Xbox Series executable. `docs/vi_patch.md` lists them all, with the
//! ones that are not here and why.
//!
//! VI-Patch has no licence, so nothing of it is copied. Its patches are addresses and bytes of the PS5
//! executable, which are of no use here anyway: taken is what a patch does (its README says), and each place
//! below was found in the Xbox executable by what the code there does. The bytes are this file's own.
//!
//! A place is named by a short pattern of its bytes (`??`: any byte, for the displacements another build of the
//! title changes) and is found by it: at the offset known for the 1.0.2.1 executable if the pattern is there, or
//! by a search of the image's code that must find it exactly once. Nothing of a patch is written unless every
//! place of it is found. Only patterns and offsets are here, nothing of the title itself.
//!
//! The patterns, the table and the search are plain code for every host; writing into the mapped image is
//! `hooks::game_patches`, on Windows.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fmt;

/// `IMAGE_SCN_MEM_EXECUTE`: a section of code.
pub(crate) const SCN_MEM_EXECUTE: u32 = 0x2000_0000;

/// A run of bytes to look for; `None` is any byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pattern(Vec<Option<u8>>);

impl Pattern {
    /// From text like `"8B 86 ?? ?? 00 00"`: two hexadecimal digits a byte, `??` any byte. A pattern with no
    /// byte to look for is none.
    pub(crate) fn parse(text: &str) -> Option<Pattern> {
        let bytes = text
            .split_ascii_whitespace()
            .map(|token| match token {
                "??" => Some(None),
                t if t.len() == 2 && t.bytes().all(|c| c.is_ascii_hexdigit()) => {
                    u8::from_str_radix(t, 16).ok().map(Some)
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        bytes.iter().any(Option::is_some).then_some(Pattern(bytes))
    }

    /// Whether `bytes` begins with the pattern.
    pub(crate) fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() >= self.0.len()
            && self
                .0
                .iter()
                .zip(bytes)
                .all(|(want, have)| want.is_none_or(|w| w == *have))
    }

    /// The offsets in `code` the pattern is at, in order, `limit` of them at most.
    pub(crate) fn find(&self, code: &[u8], limit: usize) -> Vec<usize> {
        let mut found = Vec::new();
        // The first byte that is not `??` leads the search.
        let Some((lead, byte)) = self
            .0
            .iter()
            .enumerate()
            .find_map(|(i, b)| b.map(|b| (i, b)))
        else {
            return found;
        };
        let mut from = lead;
        while found.len() < limit && from < code.len() {
            let Some(step) = code[from..].iter().position(|&b| b == byte) else {
                break;
            };
            let start = from + step - lead;
            if self.matches(&code[start..]) {
                found.push(start);
            }
            from += step + 1;
        }
        found
    }

    /// The `len` bytes of the pattern from `at`, if they are in it and none of them is `??`.
    pub(crate) fn fixed(&self, at: usize, len: usize) -> Option<Vec<u8>> {
        self.0
            .get(at..at.checked_add(len)?)?
            .iter()
            .copied()
            .collect()
    }
}

/// One place a patch changes.
pub(crate) struct Site {
    /// What the change is, for the log.
    pub(crate) what: &'static str,
    /// The bytes there before the change ([`Pattern::parse`]).
    pub(crate) pattern: &'static str,
    /// Where in the pattern the changed bytes begin.
    pub(crate) at: usize,
    /// The bytes written, over as many of the pattern's (which are the bytes expected there).
    pub(crate) new: &'static [u8],
    /// The pattern's offset in the image of the 1.0.2.1 executable.
    pub(crate) rva: usize,
}

/// A game patch: its places, and the switch it is behind.
pub(crate) struct GamePatch {
    pub(crate) name: &'static str,
    /// The environment variable that turns it on (`=1`); none: always on.
    pub(crate) env: Option<&'static str>,
    pub(crate) sites: &'static [Site],
}

impl GamePatch {
    /// Whether this run wants the patch.
    pub(crate) fn wanted(&self) -> bool {
        self.env
            .is_none_or(|var| std::env::var_os(var).is_some_and(|v| v == "1"))
    }
}

/// `mov eax, 60`, then a one-byte `nop`: over the six bytes of a `mov eax, [register + disp32]`.
const SIXTY: &[u8] = &[0xB8, 60, 0, 0, 0, 0x90];

/// 60 frames a second, always on.
///
/// The title's video settings hold a frame-rate limit. Two functions that work on those settings turn it into the
/// frame interval, with the same code: load the limit, bound it to 1000 (0, no limit, is 1000 too), store
/// 1 000 000 / limit as the interval in microseconds. From that interval come the frames a second the title asks for, its frame lock (output refresh
/// / rate, 4 at most), the length it gives `SetFrameIntervalX` (a table by output refresh and frame lock: 16 667
/// or 33 333 at 60 Hz) and the wait of its own limiter on the game side. Untouched it asks for 33 333, 30 frames
/// a second. Here the load of the limit becomes `mov eax, 60` in both places, so every one of those follows: 60
/// at a 60 Hz output (frame lock 1) and at a 120 Hz one (frame lock 2).
///
/// That code (the two bounds of 1000 and the division into 1 000 000) is in the executable twice, these two.
pub(crate) const FPS_60: GamePatch = GamePatch {
    name: "60 fps",
    env: None,
    sites: &[
        Site {
            what: "60 fps: the frame limit the video settings set (first of two places)",
            pattern: "8B 86 10 02 00 00 BA E8 03 00 00 C5 FA 10 0D ?? ?? ?? ?? B9 E8 03 00 00 3D E8 03 00 00",
            at: 0,
            new: SIXTY,
            rva: 0x224359a,
        },
        Site {
            what: "60 fps: the frame limit the video settings set (second of two places)",
            pattern: "8B 87 10 02 00 00 BA E8 03 00 00 C5 FA 10 0D ?? ?? ?? ?? B9 E8 03 00 00 3D E8 03 00 00",
            at: 0,
            new: SIXTY,
            rva: 0x1e0fc62,
        },
    ],
};

/// `mov eax, 59`, then `ret`: over the first six bytes of the function that tells the scripts the frame rate.
const FIFTY_NINE: &[u8] = &[0xB8, 59, 0, 0, 0, 0xC3];

/// With [`FPS_60`], the scripts told 59 frames a second, not 60. Always on, as [`FPS_60`] is.
///
/// The function at +0x3eaf5d0 tells the title's scripts the frame rate: one million over the frame interval in
/// microseconds (+0x98f84ac), truncated. With [`FPS_60`] the interval is 1 000 000 / 60 = 16 666 (an integer
/// division) and the answer 60, and from 60 on the title halves a per-frame count it hands the scripts
/// (+0x234490: 1.0 below 60, 0.5 from 60), made for twice the frames it draws here. Told 59 the count is the
/// title's own. After trustno1-coder/VIctory-NVIDIA PR #65 (59 told, 0.985 of real time measured at 30 to 36 frames
/// a second) and kylepelham/El1xr's `sim_target.rs` (GPL-3.0), whose notes describe the halving; the function's
/// bytes and the interval it reads are checked here against the 1.0.2.1 executable.
pub(crate) const SCRIPTS_59: GamePatch = GamePatch {
    name: "60 fps: the scripts told 59",
    env: None,
    sites: &[Site {
        what: "60 fps: the frame rate the scripts are told",
        pattern: "8B 05 D6 8E A4 05 C5 FA 10 0D ?? ?? ?? ?? C4 E1 FA 2A C0 C5 F2 5E C0 C4 E1 FA 2C C0 C3",
        at: 0,
        new: FIFTY_NINE,
        rva: 0x3eaf5d0,
    }],
};

/// Environment variable of [`NO_VIGNETTE`].
pub(crate) const NO_VIGNETTE_ENV: &str = "LEONIDA_VIPATCH_NO_VIGNETTE";

/// No dark corners when aiming or driving fast.
///
/// The title blends exposure ("spot meter") profiles, looked up by the `joaat` of their names, in one function:
/// a profile for each state that is on, the default one last. VI-Patch's notes name the two that darken the
/// corners, `SPOTMETER_aiming` and `SPOTMETER_fast`; their hashes (of the lower-cased names: `0x1791bd90`,
/// `0xf2b6fe6c`) are each in the executable once, in that function, each after a conditional jump over its
/// lookup and blend. Both jumps (`jne`, `75`) become unconditional (`jmp`, `EB`), so the two profiles are never
/// blended in and the others stay.
pub(crate) const NO_VIGNETTE: GamePatch = GamePatch {
    name: "no vignette",
    env: Some(NO_VIGNETTE_ENV),
    sites: &[
        Site {
            what: "no vignette: the exposure profile for aiming is skipped",
            // cmp byte [aiming], 1; jne +27h; lea rcx, [profiles]; mov edx, joaat("spotmeter_aiming")
            pattern: "80 3D ?? ?? ?? ?? 01 75 27 48 8D 0D ?? ?? ?? ?? BA 90 BD 91 17",
            at: 7,
            new: &[0xEB],
            rva: 0x496aaf,
        },
        Site {
            what: "no vignette: the exposure profile for fast driving is skipped",
            // test cl, 1; jne +43h; mov ecx, hash; xor edx, edx; call; test al, al; mov eax, hash;
            // mov edx, joaat("spotmeter_fast")
            pattern: "F6 C1 01 75 43 B9 ?? ?? ?? ?? 31 D2 E8 ?? ?? ?? ?? 84 C0 B8 ?? ?? ?? ?? BA 6C FE B6 F2",
            at: 3,
            new: &[0xEB],
            rva: 0x496b4e,
        },
    ],
};

/// The store of the sun's shadow cascades at +0x5705b63: `mov dword [rip+disp32], 4`. The places of the cascade
/// count and of the shadow map's size below were found by ReTerryDavis/ReVictory (`victory-loader` `detail.rs`,
/// `VICTORY_SHADOW_CASCADES`, `VICTORY_LOW_SHADOWS`, GPL-3.0-or-later); checked here against the 1.0.2.1
/// executable, the bytes written are this file's own.
/// (Its displacement and the next store's opcode are in the pattern: the store alone is far from unique.)
const CASCADES_PATTERN: &str = "C7 05 CB 72 DD 02 04 00 00 00 C7 05 ?? ?? ?? ?? 33 33 B3 3F";

/// Quality knob, off by default: the sun's shadow drawn in 3 cascades, not the title's 4 (the farthest is left
/// out). 7 Dec: the cascade shadow draws were the heaviest group of card time at 1440p to 4K (about 3.8 ms a frame
/// of 52).
pub(crate) const SHADOW_CASCADES_3: GamePatch = GamePatch {
    name: "shadow cascades 3",
    env: Some("LEONIDA_VIPATCH_SHADOW_CASCADES_3"),
    sites: &[Site {
        what: "shadow cascades 3: the count of the sun's shadow cascades",
        pattern: CASCADES_PATTERN,
        at: 6,
        new: &[3],
        rva: 0x5705b63,
    }],
};

/// As [`SHADOW_CASCADES_3`] with 2 cascades. With both switches on, this one is applied last and wins.
pub(crate) const SHADOW_CASCADES_2: GamePatch = GamePatch {
    name: "shadow cascades 2",
    env: Some("LEONIDA_VIPATCH_SHADOW_CASCADES_2"),
    sites: &[Site {
        what: "shadow cascades 2: the count of the sun's shadow cascades",
        pattern: CASCADES_PATTERN,
        at: 6,
        new: &[2],
        rva: 0x5705b63,
    }],
};

/// Quality knob, off by default: each cascade of the sun's shadow map 1024 pixels square. The function at
/// +0x1ce8bb0 starts with `mov esi, 400h` (1024, its answer for a quality its table lacks), then `cmp edx, 3 ;
/// ja` over `mov eax, edx ; lea r10, [table] ; mov esi, [r10+rax*4]` (the table by quality: 1536, 1280, 2048,
/// 4096). Here the `cmp` becomes `jmp` over the lookup (`EB 10`, then the rest of the `cmp` as a `nop`), so 1024
/// stays.
pub(crate) const SHADOW_MAP_1024: GamePatch = GamePatch {
    name: "shadow map 1024",
    env: Some("LEONIDA_VIPATCH_SHADOW_MAP_1024"),
    sites: &[Site {
        what: "shadow map 1024: the size of a cascade of the sun's shadow map",
        pattern: "56 57 53 48 83 EC 20 BE 00 04 00 00 83 FA 03 77 0D 89 D0 4C 8D 15 ?? ?? ?? ?? 41 8B 34 82",
        at: 12,
        new: &[0xEB, 0x10, 0x90],
        rva: 0x1ce8bb0,
    }],
};

/// `mov ecx, 0 ; nop`: in place of `mov ecx, [rsi+disp32]`, a quality read from the live settings, so the setter
/// called next gets the lowest tier.
const ECX_ZERO: &[u8] = &[0xB9, 0x00, 0x00, 0x00, 0x00, 0x90];

/// Comparison knob, off by default (7 Dec, to run our build as JustCity's play mode draws the title): the lowest
/// tier of grass shadows, volumetric raymarching and lighting, trees, foliage distance, tessellation and deep
/// surfaces; no alpha-tinted or particle shadows; the small volumetric/reflection map. The places, in
/// `CSettingsManager::ApplySettings` (+0x22434a0) and the shadow settings (+0x5ad0a00), were found by
/// JustNowaa/JustCity and Darner (`darner-loader` `detail.rs`, GPL-3.0-or-later); checked here against the 1.0.2.1
/// executable, the bytes written are this file's own. Each call's displacement is in its pattern: the load alone is
/// far from unique.
pub(crate) const LOW_DETAIL: GamePatch = GamePatch {
    name: "low detail",
    env: Some("LEONIDA_VIPATCH_LOW_DETAIL"),
    sites: &[
        Site {
            what: "low detail: volumetric raymarch quality 0",
            pattern: "8B 8E 94 01 00 00 C5 F8 77 E8 CB 44 C9 03",
            at: 0,
            new: ECX_ZERO,
            rva: 0x22436c7,
        },
        Site {
            what: "low detail: volumetric lighting quality 0",
            pattern: "8B 8E 90 01 00 00 E8 D0 44 C9 03 8B 46 44",
            at: 0,
            new: ECX_ZERO,
            rva: 0x22436d5,
        },
        Site {
            what: "low detail: grass shadows off",
            pattern: "8B 8E 54 01 00 00 E8 11 81 68 03 8B 8E 78",
            at: 0,
            new: ECX_ZERO,
            rva: 0x22436f4,
        },
        Site {
            what: "low detail: tree quality 0 (first setter)",
            pattern: "8B 8E 78 01 00 00 E8 66 41 C7 03 8B 8E 80",
            at: 0,
            new: ECX_ZERO,
            rva: 0x22436ff,
        },
        Site {
            what: "low detail: foliage distance tier 0",
            pattern: "8B 8E 80 01 00 00 E8 BB 41 C7 03 8B 8E 78",
            at: 0,
            new: ECX_ZERO,
            rva: 0x224370a,
        },
        Site {
            what: "low detail: tree quality 0 (second setter)",
            pattern: "8B 8E 78 01 00 00 E8 70 82 C7 03 C5 FA 10",
            at: 0,
            new: ECX_ZERO,
            rva: 0x2243715,
        },
        Site {
            what: "low detail: tessellation and deep surfaces 0 (`mov ecx, 0 ; nop ; mov edx, 0 ; nop`)",
            pattern: "8B 8E 80 00 00 00 8B 96 B8 00 00 00 E8 B7 42 3C 00",
            at: 0,
            new: &[0xB9, 0x00, 0x00, 0x00, 0x00, 0x90, 0xBA, 0x00, 0x00, 0x00, 0x00, 0x90],
            rva: 0x2243738,
        },
        Site {
            what: "low detail: no alpha-tinted shadows (`mov cl, 0`)",
            pattern: "8A 8E 50 01 00 00 E8 F2 4E 53 FA 88 05 A1 C3 A0 02 45 31 C9 8A 86 59 01 00 00 88 05",
            at: 0,
            new: &[0xB1, 0x00, 0x90, 0x90, 0x90, 0x90],
            rva: 0x5ad0a73,
        },
        Site {
            what: "low detail: no particle shadows (`mov al, 0`)",
            pattern: "8A 8E 50 01 00 00 E8 F2 4E 53 FA 88 05 A1 C3 A0 02 45 31 C9 8A 86 59 01 00 00 88 05",
            at: 20,
            new: &[0xB0, 0x00, 0x90, 0x90, 0x90, 0x90],
            rva: 0x5ad0a73,
        },
        Site {
            what: "low detail: the small volumetric/reflection map (its `setg al` left out)",
            pattern: "31 C0 85 C9 B9 80 00 00 00 C6 05 ?? ?? ?? ?? 01 0F 9F C0 C4 E2 79 F7 C9",
            at: 16,
            new: &[0x90, 0x90, 0x90],
            rva: 0x1c9bea0,
        },
    ],
};

/// The load of the sun shadow's far distance setting in the shadow settings (+0x5ad09f0), after its first call:
/// `vmovss xmm0, [rsi+1C4h]`, then the load of 1.0 it is held under (`vmovss xmm1, [rip+disp32]`). The code after
/// holds the value in 0..1 and blends two pairs of the title's own ends by it.
const SHADOW_FAR_PATTERN: &str = "E8 F3 00 00 00 C5 FA 10 86 C4 01 00 00 C5 FA 10 0D CB 64 4F 00 C5 E8 57 D2";
/// The load of the distance setting of the four cascades in the same function, `vmovss xmm0, [rsi+0BCh]`, and the
/// call of the function (+0x5ad0b50) that holds it in 0..1 and blends the cascades' pairs by it.
const SHADOW_NEAR_PATTERN: &str = "C5 FA 10 86 BC 00 00 00 E8 DD 00 00 00 8A 8E 50 01 00 00";
/// `vxorps xmm0, xmm0, xmm0`, then a four-byte `nop`: 0.0 in place of an eight-byte `vmovss xmm0, [rsi+disp32]`.
const XMM0_ZERO: &[u8] = &[0xC5, 0xF8, 0x57, 0xC0, 0x0F, 0x1F, 0x40, 0x00];

/// TEST knob, off by default (BTA, 15 Dec 2026): both of the sun shadow's distance settings read as 0.0, the
/// short end of the title's own blends, whatever the settings hold. The places were found by JustNowaa/JustCity
/// (`DARNER_SHADOW_DIST`, GPL-3.0-or-later; read from its site table, what it writes is not known); checked here
/// against the 1.0.2.1 executable, the bytes written are this file's own. Not with [`SHADOW_DIST_HALF`].
pub(crate) const SHADOW_DIST_MIN: GamePatch = GamePatch {
    name: "shadow distance min",
    env: Some("LEONIDA_VIPATCH_SHADOW_DIST_MIN"),
    sites: &[
        Site {
            what: "shadow distance min: the far distance setting",
            pattern: SHADOW_FAR_PATTERN,
            at: 5,
            new: XMM0_ZERO,
            rva: 0x5ad09f8,
        },
        Site {
            what: "shadow distance min: the cascades' distance setting",
            pattern: SHADOW_NEAR_PATTERN,
            at: 0,
            new: XMM0_ZERO,
            rva: 0x5ad0a66,
        },
    ],
};

/// As [`SHADOW_DIST_MIN`] with 0.5, halfway along the title's blends. The first place takes the load of 1.0 too:
/// `mov eax, 3F000000h ; vmovd xmm0, eax ; vmovaps xmm1, xmm0 ; nop` (`eax` is free after the call before; the
/// `vminss` and the mask that follow leave 0.5). At the second place `xmm0` still holds that 0.5 (the code between
/// only reads it), so its load becomes an eight-byte `nop`.
pub(crate) const SHADOW_DIST_HALF: GamePatch = GamePatch {
    name: "shadow distance half",
    env: Some("LEONIDA_VIPATCH_SHADOW_DIST_HALF"),
    sites: &[
        Site {
            what: "shadow distance half: the far distance setting",
            pattern: SHADOW_FAR_PATTERN,
            at: 5,
            new: &[0xB8, 0x00, 0x00, 0x00, 0x3F, 0xC5, 0xF9, 0x6E, 0xC0, 0xC5, 0xF8, 0x28, 0xC8, 0x0F, 0x1F, 0x00],
            rva: 0x5ad09f8,
        },
        Site {
            what: "shadow distance half: the cascades' distance setting",
            pattern: SHADOW_NEAR_PATTERN,
            at: 0,
            new: &[0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00],
            rva: 0x5ad0a66,
        },
    ],
};

/// TEST knob, off by default (BTA, 15 Dec 2026): the population settings (`rage__fwPopulationSettings`, the
/// `<population>` section of the settings: `pedDensity`, `vehicleDensity`) are made with both at Low (0), not High
/// (2). Their constructor at +0x5812b10 is `mov rax, rcx ; lea r8, [vtable] ; mov rdx, 200000002h ; mov dword
/// [rcx+8], 0 ; mov [rax], r8 ; mov [rax+10h], rdx ; ret`: the eight bytes of the `mov rdx`'s value become zero.
/// Found here in the 1.0.2.1 executable (the structure by its name's hash in the parser's tables). Whether the
/// title reads the two values is not known; settings that name them still win.
pub(crate) const DENSITY_LOW: GamePatch = GamePatch {
    name: "density low",
    env: Some("LEONIDA_VIPATCH_DENSITY_LOW"),
    sites: &[Site {
        what: "density low: the population settings' ped and vehicle density as they are made",
        pattern: "48 BA 02 00 00 00 02 00 00 00 C7 41 08 00 00 00 00 4C 89 00 48 89 50 10 C3",
        at: 2,
        new: &[0, 0, 0, 0, 0, 0, 0, 0],
        rva: 0x5812b1a,
    }],
};

/// `mov edx, 30 ; mov ecx, edx`: the two numbers (base, boost) the title's pick at +0x4e4bcc0 takes, both 30.
const BOTH_30: [u8; 7] = [0xBA, 30, 0, 0, 0, 0x89, 0xD1];

/// TEST of a detail cut, off by default (BTA, 15 Dec 2026): the traffic and parked-car density multipliers are 0.30,
/// whatever the game configuration holds. The vehicle population's set-up at +0x5bb1390 takes the configuration
/// (`[[+0xabbeef0]+20h]`), loads `VehicleAmbientDensityMultiplier` (+7Ch base, +80h boost) and
/// `VehicleParkedDensityMultiplier` (+88h, +8Ch), has +0x4e4bcc0 pick of each pair, and stores the pick times 0.01
/// (+0xa4a7d2c, +0xa4a7d30). Both pairs of loads become 30. Found here in the 1.0.2.1 executable, by the member
/// names' hashes in the parser's tables (`CGameConfig`, its `ConfigPopulation` at +48h).
pub(crate) const TRAFFIC_30: GamePatch = GamePatch {
    name: "traffic 30",
    env: Some("LEONIDA_VIPATCH_TRAFFIC_30"),
    sites: &[
        Site {
            what: "traffic 30: the ambient vehicle density multiplier",
            pattern: TRAFFIC_MOVING_PATTERN,
            at: 4,
            new: &[BOTH_30[0], BOTH_30[1], BOTH_30[2], BOTH_30[3], BOTH_30[4], BOTH_30[5], BOTH_30[6], 0x66, 0x90],
            rva: 0x5bb13a2,
        },
        Site {
            what: "traffic 30: the parked vehicle density multiplier",
            pattern: TRAFFIC_PARKED_PATTERN,
            at: 8,
            new: &[BOTH_30[0], BOTH_30[1], BOTH_30[2], BOTH_30[3], BOTH_30[4], BOTH_30[5], BOTH_30[6], 0x0F, 0x1F, 0x44, 0x00, 0x00],
            rva: 0x5bb13c4,
        },
    ],
};

/// The loads of `VehicleAmbientDensityMultiplier` in the vehicle population's set-up: `mov rsi, [rax+20h] ; mov edx,
/// [rsi+7Ch] ; mov ecx, [rsi+80h] ; call pick`. Moving traffic.
const TRAFFIC_MOVING_PATTERN: &str = "48 8B 70 20 8B 56 7C 8B 8E 80 00 00 00 E8 0C A9 29 FF";
/// The loads of `VehicleParkedDensityMultiplier` there: `vmovss [ambient], xmm0 ; mov edx, [rsi+88h] ; mov ecx,
/// [rsi+8Ch] ; call pick`. Parked cars.
const TRAFFIC_PARKED_PATTERN: &str = "C5 FA 11 05 ?? ?? ?? ?? 8B 96 88 00 00 00 8B 8E 8C 00 00 00 E8 E3 A8 29 FF";

/// TEST of a detail cut, off by default (BTA, 15 Dec 2026): as [`TRAFFIC_30`] for moving traffic alone, 0.30; parked
/// cars as the game configuration has them. One of the moving switches at most (a second one finds the bytes changed).
pub(crate) const TRAFFIC_MOVING_30: GamePatch = GamePatch {
    name: "traffic moving 30",
    env: Some("LEONIDA_VIPATCH_TRAFFIC_MOVING_30"),
    sites: &[
        Site {
            what: "traffic moving 30: the ambient vehicle density multiplier",
            pattern: TRAFFIC_MOVING_PATTERN,
            at: 4,
            new: &[0xBA, 30, 0, 0, 0, 0x89, 0xD1, 0x66, 0x90],
            rva: 0x5bb13a2,
        },
    ],
};

/// As [`TRAFFIC_MOVING_30`] with 0.50.
pub(crate) const TRAFFIC_MOVING_50: GamePatch = GamePatch {
    name: "traffic moving 50",
    env: Some("LEONIDA_VIPATCH_TRAFFIC_MOVING_50"),
    sites: &[
        Site {
            what: "traffic moving 50: the ambient vehicle density multiplier",
            pattern: TRAFFIC_MOVING_PATTERN,
            at: 4,
            new: &[0xBA, 50, 0, 0, 0, 0x89, 0xD1, 0x66, 0x90],
            rva: 0x5bb13a2,
        },
    ],
};

/// TEST of a detail cut, off by default (BTA, 15 Dec 2026): parked cars alone at 0.50 (the configuration read 50 base,
/// 100 boost, and the boost is what the pick answers); moving traffic as the configuration has it. Not with [`TRAFFIC_30`].
pub(crate) const TRAFFIC_PARKED_50: GamePatch = GamePatch {
    name: "traffic parked 50",
    env: Some("LEONIDA_VIPATCH_TRAFFIC_PARKED_50"),
    sites: &[
        Site {
            what: "traffic parked 50: the parked vehicle density multiplier",
            pattern: TRAFFIC_PARKED_PATTERN,
            at: 8,
            new: &[0xBA, 50, 0, 0, 0, 0x89, 0xD1, 0x0F, 0x1F, 0x44, 0x00, 0x00],
            rva: 0x5bb13c4,
        },
    ],
};

/// `push 20 ; pop rdx ; mov ecx, edx ; nop`: over `mov edx, [rax+58h] ; mov ecx, [rax+5Ch]`, six bytes.
const BOTH_20: &[u8] = &[0x6A, 20, 0x5A, 0x89, 0xD1, 0x90];

/// TEST of a detail cut, off by default (BTA, 15 Dec 2026): the configuration's `MaxTotalPeds` (+58h base, +5Ch
/// boost) reads as 20 at the three places that load it for the pick at +0x4e4bcc0. A fixed number, not half: the
/// six bytes of the two loads have no room for a division, and the file's own value is not known.
pub(crate) const PEDS_CAP: GamePatch = GamePatch {
    name: "peds cap",
    env: Some("LEONIDA_VIPATCH_PEDS_CAP"),
    sites: &[
        Site {
            what: "peds cap: the most peds, where it is held against a count",
            pattern: "49 8B 40 20 8B 50 58 8B 48 5C E8 88 B6 E0 04 39 F0 0F 4C F0",
            at: 4,
            new: BOTH_20,
            rva: 0x40629,
        },
        Site {
            what: "peds cap: the most peds, where the room left is worked out",
            pattern: "48 8B 40 20 8B 50 58 8B 48 5C E8 26 00 00 00 89 C1 E8 FF F2 1E FB",
            at: 4,
            new: BOTH_20,
            rva: 0x4e4bc8b,
        },
        Site {
            what: "peds cap: the most peds, the third reader",
            pattern: "48 8B 40 20 8B 50 58 8B 48 5C E8 46 29 FF FF 89 C1 48 83 C4 28",
            at: 4,
            new: BOTH_20,
            rva: 0x4e5936b,
        },
    ],
};

/// `cvttss2si eax, xmm0 ; sar eax, 1 ; xor ecx, ecx ; test eax, eax ; cmovs eax, ecx ; nop`: over
/// `cvttss2si eax, xmm0 ; mov ecx, eax ; sar ecx, 31 ; andn eax, ecx, eax`, fourteen bytes. Still never below zero.
const HALF_COUNT: &[u8] = &[0xC5, 0xFA, 0x2C, 0xC0, 0xD1, 0xF8, 0x31, 0xC9, 0x85, 0xC0, 0x0F, 0x48, 0xC1, 0x90];

/// TEST of a detail cut, off by default (BTA, 15 Dec 2026): half the number of peds the population asks for. The
/// two functions that work it out (+0x40610 and its sister by kind at +0x4e592d0) end the same way: the most peds
/// (configuration, pool size, a floor by kind) less the reserved ones, times the density (+0x40580: the zone's and
/// the scripts' multipliers), to a whole number that is not below zero. The patch halves that whole number, so the
/// floor that undid `PEDS_CAP` cannot undo this.
pub(crate) const PEDS_HALF: GamePatch = GamePatch {
    name: "peds half",
    env: Some("LEONIDA_VIPATCH_PEDS_HALF"),
    sites: &[
        Site {
            what: "peds half: the number of peds wanted",
            pattern: "C5 FA 2A F6 E8 0B FF FF FF C5 FA 59 C6 C5 F8 28 74 24 20 C5 FA 2C C0 89 C1 C1 F9 1F C4 E2 70 F2 C0 48 83 C4 30 5E C3",
            at: 19,
            new: HALF_COUNT,
            rva: 0x4066c,
        },
        Site {
            what: "peds half: the number of peds wanted, by kind",
            pattern: "C5 FA 2A F7 E8 6D 72 1E FB C5 FA 59 C6 C5 F8 28 74 24 20 C5 FA 2C C0 89 C1 C1 F9 1F C4 E2 70 F2 C0 48 83 C4 30 5B",
            at: 19,
            new: HALF_COUNT,
            rva: 0x4e5930a,
        },
    ],
};

/// Every patch, in the order they are applied.
pub(crate) const PATCHES: &[&GamePatch] = &[
    &FPS_60,
    &SCRIPTS_59,
    &NO_VIGNETTE,
    &SHADOW_CASCADES_3,
    &SHADOW_CASCADES_2,
    &SHADOW_MAP_1024,
    &LOW_DETAIL,
    &SHADOW_DIST_MIN,
    &SHADOW_DIST_HALF,
    &DENSITY_LOW,
    &TRAFFIC_30,
    &TRAFFIC_MOVING_30,
    &TRAFFIC_MOVING_50,
    &TRAFFIC_PARKED_50,
    &PEDS_CAP,
    &PEDS_HALF,
];

/// One change to make: `new` over `expect` at `rva` of the image.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Write {
    pub(crate) what: &'static str,
    pub(crate) rva: usize,
    pub(crate) expect: Vec<u8>,
    pub(crate) new: &'static [u8],
}

/// Why a patch is not applied; each names the place.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Miss {
    /// The table's entry is wrong (a pattern that does not read, changed bytes outside it or `??` among them).
    Entry(&'static str),
    /// The pattern is nowhere in the image's code: another build of the title.
    NotFound(&'static str),
    /// The pattern is there more than once, so it does not name a place.
    Several(&'static str),
}

impl fmt::Display for Miss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Miss::Entry(what) => write!(f, "{what}: the patch table's entry is wrong"),
            Miss::NotFound(what) => write!(f, "{what}: its code is not in this executable"),
            Miss::Several(what) => {
                write!(f, "{what}: its code is in this executable more than once")
            }
        }
    }
}

/// Where `pattern` is in `code`, the image's executable sections (offset in the image, bytes): at `hint` if it
/// is there, else the only place a search finds.
fn locate(
    what: &'static str,
    pattern: &Pattern,
    hint: usize,
    code: &[(usize, &[u8])],
) -> Result<usize, Miss> {
    let at_hint = code.iter().any(|&(start, bytes)| {
        hint.checked_sub(start)
            .and_then(|offset| bytes.get(offset..))
            .is_some_and(|b| pattern.matches(b))
    });
    if at_hint {
        return Ok(hint);
    }
    let mut found = Vec::new();
    for &(start, bytes) in code {
        found.extend(
            pattern
                .find(bytes, 2 - found.len())
                .into_iter()
                .map(|offset| start + offset),
        );
        if found.len() > 1 {
            return Err(Miss::Several(what));
        }
    }
    found.first().copied().ok_or(Miss::NotFound(what))
}

/// The changes `patch` makes to an image whose executable sections are `code` (offset in the image, bytes):
/// one for each of its places, or the first place that cannot be changed.
pub(crate) fn plan(patch: &GamePatch, code: &[(usize, &[u8])]) -> Result<Vec<Write>, Miss> {
    patch
        .sites
        .iter()
        .map(|site| {
            let pattern = Pattern::parse(site.pattern).ok_or(Miss::Entry(site.what))?;
            let expect = pattern
                .fixed(site.at, site.new.len())
                .ok_or(Miss::Entry(site.what))?;
            let rva = locate(site.what, &pattern, site.rva, code)?;
            Ok(Write {
                what: site.what,
                rva: rva + site.at,
                expect,
                new: site.new,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(text: &str) -> Pattern {
        Pattern::parse(text).expect("a pattern")
    }

    #[test]
    fn patterns_read_bytes_and_wildcards() {
        assert_eq!(
            pattern("8B 86 ?? 0a").0,
            [Some(0x8B), Some(0x86), None, Some(0x0A)]
        );
        assert_eq!(pattern("  75\t27 ").0.len(), 2);
        for wrong in [
            "", "??", "?? ??", "8", "8B8", "8B 86 ?", "GG", "+1", "8B,86",
        ] {
            assert_eq!(Pattern::parse(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn a_pattern_matches_at_the_start_only_and_needs_all_its_bytes() {
        let p = pattern("10 ?? 30");
        assert!(p.matches(&[0x10, 0x20, 0x30]));
        assert!(p.matches(&[0x10, 0xFF, 0x30, 0x40]));
        assert!(!p.matches(&[0x10, 0x20, 0x31]));
        assert!(!p.matches(&[0x00, 0x10, 0x20, 0x30]));
        assert!(!p.matches(&[0x10, 0x20]));
        assert!(!p.matches(&[]));
    }

    #[test]
    fn find_gives_every_place_in_order_up_to_the_limit() {
        let code = [0x10, 0x10, 0x20, 0x30, 0x00, 0x10, 0x55, 0x30, 0x10, 0x20];
        let p = pattern("10 ?? 30");
        assert_eq!(p.find(&code, usize::MAX), [1, 5]);
        assert_eq!(p.find(&code, 1), [1]);
        assert!(p.find(&code, 0).is_empty());
        // Overlapping places are all found, and one that would run past the end is none.
        assert_eq!(
            pattern("10 10").find(&[0x10, 0x10, 0x10], usize::MAX),
            [0, 1]
        );
        assert_eq!(pattern("10 20 ??").find(&code, usize::MAX), [1]);
        assert!(p.find(&[], usize::MAX).is_empty());
    }

    #[test]
    fn find_with_wildcards_first_starts_before_its_leading_byte() {
        let p = pattern("?? ?? 30 40");
        assert_eq!(
            p.find(&[0x30, 0x40, 0x30, 0x40, 0x30, 0x40], usize::MAX),
            [0, 2]
        );
        // The leading byte too near the start for the wildcards before it.
        assert!(p.find(&[0x00, 0x30, 0x40], usize::MAX).is_empty());
    }

    #[test]
    fn fixed_bytes_are_none_with_a_wildcard_or_past_the_end() {
        let p = pattern("10 ?? 30 40");
        assert_eq!(p.fixed(2, 2), Some(vec![0x30, 0x40]));
        assert_eq!(p.fixed(0, 2), None);
        assert_eq!(p.fixed(3, 2), None);
        assert_eq!(p.fixed(usize::MAX, 2), None);
    }

    const TWO: GamePatch = GamePatch {
        name: "test",
        env: None,
        sites: &[
            Site {
                what: "first",
                pattern: "A1 ?? A3 A4",
                at: 2,
                new: &[0xB3, 0xB4],
                rva: 0x1002,
            },
            Site {
                what: "second",
                pattern: "C1 C2 ??",
                at: 0,
                new: &[0xD1],
                rva: 0x9999,
            },
        ],
    };

    #[test]
    fn a_plan_takes_the_known_offset_or_the_only_place_found() {
        // "first" is at its known offset (and once more, which the known offset settles); "second" is not at
        // its own and is found by the search, in the other section.
        let text = [0, 0, 0xA1, 0x77, 0xA3, 0xA4, 0xA1, 0x00, 0xA3, 0xA4];
        let more = [0xC1, 0xC2, 0x00];
        let code = [(0x1000, &text[..]), (0x3000, &more[..])];
        let writes = plan(&TWO, &code).expect("both places");
        assert_eq!(
            writes,
            [
                Write {
                    what: "first",
                    rva: 0x1004,
                    expect: vec![0xA3, 0xA4],
                    new: &[0xB3, 0xB4]
                },
                Write {
                    what: "second",
                    rva: 0x3000,
                    expect: vec![0xC1],
                    new: &[0xD1]
                },
            ]
        );
    }

    #[test]
    fn a_plan_is_all_of_a_patch_or_nothing() {
        let text = [0, 0, 0xA1, 0x77, 0xA3, 0xA4];
        assert_eq!(
            plan(&TWO, &[(0x1000, &text[..])]),
            Err(Miss::NotFound("second"))
        );
        // Twice with no known offset to settle it: not a place. Across two sections too.
        let twice = [0xC1, 0xC2, 0x00, 0xC1, 0xC2, 0x01];
        assert_eq!(
            plan(&TWO, &[(0x1000, &text[..]), (0x3000, &twice[..])]),
            Err(Miss::Several("second"))
        );
        let once = [0xC1, 0xC2, 0x00];
        let code = [
            (0x1000, &text[..]),
            (0x3000, &once[..]),
            (0x5000, &once[..]),
        ];
        assert_eq!(plan(&TWO, &code), Err(Miss::Several("second")));
        assert_eq!(plan(&TWO, &[]), Err(Miss::NotFound("first")));
    }

    #[test]
    fn a_wrong_entry_is_refused() {
        const WILD: GamePatch = GamePatch {
            name: "test",
            env: None,
            sites: &[Site {
                what: "wild",
                pattern: "A1 ?? A3",
                at: 1,
                new: &[0],
                rva: 0,
            }],
        };
        const LONG: GamePatch = GamePatch {
            name: "test",
            env: None,
            sites: &[Site {
                what: "long",
                pattern: "A1 A2",
                at: 1,
                new: &[0, 0],
                rva: 0,
            }],
        };
        let text = [0xA1, 0xA2, 0xA3];
        assert_eq!(plan(&WILD, &[(0, &text[..])]), Err(Miss::Entry("wild")));
        assert_eq!(plan(&LONG, &[(0, &text[..])]), Err(Miss::Entry("long")));
    }

    #[test]
    fn every_entry_of_the_table_changes_bytes_its_pattern_names() {
        let mut switches = Vec::new();
        for patch in PATCHES {
            assert!(!patch.sites.is_empty(), "{}", patch.name);
            for site in patch.sites {
                let pattern = Pattern::parse(site.pattern)
                    .unwrap_or_else(|| panic!("{}: its pattern", site.what));
                // The bytes replaced are bytes of the pattern (none `??`), as many as the new ones, and differ.
                let expect = pattern
                    .fixed(site.at, site.new.len())
                    .unwrap_or_else(|| panic!("{}: its bytes", site.what));
                assert!(!site.new.is_empty(), "{}", site.what);
                assert_eq!(expect.len(), site.new.len(), "{}", site.what);
                assert_ne!(expect, site.new, "{}", site.what);
                // Enough fixed bytes to name a place.
                assert!(pattern.0.iter().flatten().count() >= 12, "{}", site.what);
                // A plan over the pattern's own bytes (the wildcards as zeros) finds it wherever it lies.
                let bytes: Vec<u8> = pattern.0.iter().map(|b| b.unwrap_or(0)).collect();
                let lone = GamePatch {
                    name: patch.name,
                    env: None,
                    sites: std::slice::from_ref(site),
                };
                let writes = plan(&lone, &[(0x4000, &bytes[..])]).expect("found");
                assert_eq!(writes[0].rva, 0x4000 + site.at);
                assert_eq!(writes[0].expect, expect);
            }
            if let Some(var) = patch.env {
                assert!(var.starts_with("LEONIDA_VIPATCH_"), "{var}");
                assert!(!switches.contains(&var), "{var} twice");
                switches.push(var);
            }
        }
        // The frame-rate patch has no switch, and neither has the rate the scripts are told, which goes with it.
        assert!(FPS_60.env.is_none() && FPS_60.wanted());
        assert!(SCRIPTS_59.env.is_none() && SCRIPTS_59.wanted());
    }

    /// The function that tells the scripts the frame rate answers 59 at once: `mov eax, 59; ret` over its load of
    /// the frame interval (`mov eax, [rip + disp32]`), which with [`FPS_60`]'s interval of 16 666 gave 60.
    #[test]
    fn the_scripts_are_told_fifty_nine() {
        let site = &SCRIPTS_59.sites[0];
        let old = pattern(site.pattern).fixed(0, 6).expect("the load");
        assert_eq!((old[0], old[1]), (0x8B, 0x05), "mov eax, [rip + disp32]");
        assert_eq!(site.new, [0xB8, 59, 0, 0, 0, 0xC3]);
        // One million over the interval, truncated as `vcvttss2si` does: 60 at FPS_60's interval, 59 told instead.
        assert_eq!((1_000_000f32 / (1_000_000 / 60) as f32) as i32, 60);
        // The interval at +0x98f84ac: the load's displacement counts from the next instruction.
        assert_eq!(0x3eaf5d0 + 6 + 0x05a4_8ed6, 0x98f84ac);
    }

    #[test]
    fn the_frame_rate_patch_loads_sixty() {
        for site in FPS_60.sites {
            // A six-byte `mov eax, [register + 210h]` becomes `mov eax, 60; nop`.
            let pattern = pattern(site.pattern);
            let old = pattern.fixed(0, 6).expect("the load");
            assert_eq!(
                (old[0], old[1] >> 6, old[1] >> 3 & 7),
                (0x8B, 0b10, 0),
                "{}",
                site.what
            );
            assert_eq!(site.new, [0xB8, 60, 0, 0, 0, 0x90]);
            assert_eq!(u32::from_le_bytes(site.new[1..5].try_into().unwrap()), 60);
        }
        assert_eq!(FPS_60.sites.len(), 2);
    }

    /// Jenkins one-at-a-time of the lower-cased name: the title's hash of names.
    fn joaat(name: &str) -> u32 {
        let mut h = 0u32;
        for c in name.to_ascii_lowercase().bytes() {
            h = h.wrapping_add(u32::from(c));
            h = h.wrapping_add(h << 10);
            h ^= h >> 6;
        }
        h = h.wrapping_add(h << 3);
        h ^= h >> 11;
        h.wrapping_add(h << 15)
    }

    #[test]
    fn the_vignette_patch_skips_the_two_named_profiles() {
        assert_eq!(joaat("a"), 0xca2e9442);
        for (site, name) in NO_VIGNETTE
            .sites
            .iter()
            .zip(["SPOTMETER_aiming", "SPOTMETER_fast"])
        {
            let pattern = pattern(site.pattern);
            // The pattern ends with `mov edx, <the profile's hash>`.
            let len = pattern.0.len();
            let tail = pattern.fixed(len - 5, 5).expect("the hash");
            assert_eq!(tail[0], 0xBA, "{}", site.what);
            assert_eq!(
                u32::from_le_bytes(tail[1..].try_into().unwrap()),
                joaat(name),
                "{name}"
            );
            // A short `jne` becomes a short `jmp` with the same distance, which lands at the pattern's end or after.
            assert_eq!(pattern.fixed(site.at, 1), Some(vec![0x75]));
            assert_eq!(site.new, [0xEB]);
            let distance = pattern.fixed(site.at + 1, 1).expect("the distance")[0] as usize;
            assert!(site.at + 2 + distance >= len, "{}", site.what);
        }
        assert_eq!(NO_VIGNETTE.env, Some("LEONIDA_VIPATCH_NO_VIGNETTE"));
    }

    #[test]
    fn the_shadow_distance_patches_put_a_constant_for_the_two_loads() {
        for patch in [&SHADOW_DIST_MIN, &SHADOW_DIST_HALF] {
            assert_eq!(patch.sites.len(), 2);
            let (far, near) = (&patch.sites[0], &patch.sites[1]);
            // Both places begin at an eight-byte `vmovss xmm0, [rsi + disp32]`.
            for (site, disp) in [(far, 0x1C4u32), (near, 0xBC)] {
                let old = pattern(site.pattern).fixed(site.at, 8).expect("the load");
                assert_eq!(old[..4], [0xC5, 0xFA, 0x10, 0x86], "{}", site.what);
                assert_eq!(u32::from_le_bytes(old[4..].try_into().unwrap()), disp);
            }
            // The plan over both patterns at their known offsets: the writes begin at the loads.
            let a: Vec<u8> = pattern(far.pattern).0.iter().map(|b| b.unwrap()).collect();
            let b: Vec<u8> = pattern(near.pattern).0.iter().map(|b| b.unwrap()).collect();
            let writes = plan(patch, &[(0x5ad09f8, &a[..]), (0x5ad0a66, &b[..])]).expect("both");
            assert_eq!((writes[0].rva, writes[1].rva), (0x5ad09fd, 0x5ad0a66));
            assert!(!patch.wanted() || std::env::var_os(patch.env.unwrap()).is_some());
        }
        assert_eq!(SHADOW_DIST_MIN.sites[0].new, SHADOW_DIST_MIN.sites[1].new);
        assert_eq!(XMM0_ZERO.len(), 8);
        // Half: the constant is 0.5, and the write ends where the load of 1.0 ends (two loads of eight bytes).
        let half = SHADOW_DIST_HALF.sites[0].new;
        assert_eq!(half.len(), 16);
        assert_eq!(f32::from_bits(u32::from_le_bytes(half[1..5].try_into().unwrap())), 0.5);
        assert_eq!(SHADOW_DIST_HALF.sites[1].new.len(), 8);
    }

    #[test]
    fn the_density_patch_zeroes_the_two_levels_the_constructor_stores() {
        let site = &DENSITY_LOW.sites[0];
        let p = pattern(site.pattern);
        // `mov rdx, imm64` with High (2) twice, stored whole at +10h just before the `ret`.
        assert_eq!(p.fixed(0, 2), Some(vec![0x48, 0xBA]));
        let old = p.fixed(site.at, 8).expect("the value");
        assert_eq!(u64::from_le_bytes(old.try_into().unwrap()), 0x2_0000_0002);
        assert_eq!(p.fixed(p.0.len() - 5, 5), Some(vec![0x48, 0x89, 0x50, 0x10, 0xC3]));
        assert_eq!(site.new, [0u8; 8]);
        let bytes: Vec<u8> = p.0.iter().map(|b| b.unwrap()).collect();
        let writes = plan(&DENSITY_LOW, &[(0x5812b1a, &bytes[..])]).expect("found");
        assert_eq!(writes[0].rva, 0x5812b1c);
    }

    #[test]
    fn the_traffic_and_ped_patches_put_a_number_for_both_loads_of_a_pair() {
        // Traffic: `mov edx, [rsi+disp] ; mov ecx, [rsi+disp+4]` of 9 and 12 bytes become `mov edx, 30 ; mov ecx, edx`.
        for (site, base, len) in [(&TRAFFIC_30.sites[0], 0x7Cu32, 9usize), (&TRAFFIC_30.sites[1], 0x88, 12)] {
            let p = pattern(site.pattern);
            let old = p.fixed(site.at, len).expect("the loads");
            assert_eq!(site.new.len(), len, "{}", site.what);
            assert_eq!(old[0], 0x8B, "{}", site.what);
            let boost = u32::from_le_bytes(old[len - 4..].try_into().unwrap());
            assert_eq!(boost, base + 4, "{}", site.what);
            assert_eq!(site.new[..7], BOTH_30);
            assert_eq!(u32::from_le_bytes(site.new[1..5].try_into().unwrap()), 30);
            // The call of the pick follows the loads.
            assert_eq!(p.fixed(site.at + len, 1), Some(vec![0xE8]), "{}", site.what);
        }
        // The switches for one of the two: the same places and bytes as `TRAFFIC_30`'s, with their own numbers.
        for (patch, of, number) in [(&TRAFFIC_MOVING_30, 0, 30), (&TRAFFIC_MOVING_50, 0, 50), (&TRAFFIC_PARKED_50, 1, 50)] {
            let (site, both) = (&patch.sites[0], &TRAFFIC_30.sites[of]);
            assert_eq!(patch.sites.len(), 1);
            assert_eq!((site.pattern, site.at, site.rva), (both.pattern, both.at, both.rva), "{}", patch.name);
            assert_eq!(site.new.len(), both.new.len(), "{}", patch.name);
            assert_eq!(u32::from_le_bytes(site.new[1..5].try_into().unwrap()), number, "{}", patch.name);
            assert_eq!((site.new[0], &site.new[5..]), (both.new[0], &both.new[5..]), "{}", patch.name);
        }
        // Peds: `mov edx, [rax+58h] ; mov ecx, [rax+5Ch]` at three places, then the call.
        assert_eq!(PEDS_CAP.sites.len(), 3);
        for site in PEDS_CAP.sites {
            let p = pattern(site.pattern);
            assert_eq!(p.fixed(site.at, 6), Some(vec![0x8B, 0x50, 0x58, 0x8B, 0x48, 0x5C]), "{}", site.what);
            assert_eq!(p.fixed(site.at + 6, 1), Some(vec![0xE8]), "{}", site.what);
            assert_eq!(site.new, [0x6A, 20, 0x5A, 0x89, 0xD1, 0x90]);
        }
        // Half the peds: the conversion stays, the fourteen bytes of the clamp become halve-and-clamp, the epilogue follows.
        assert_eq!(PEDS_HALF.sites.len(), 2);
        for site in PEDS_HALF.sites {
            let p = pattern(site.pattern);
            let old = p.fixed(site.at, 14).expect("the conversion and the clamp");
            assert_eq!(old, [0xC5, 0xFA, 0x2C, 0xC0, 0x89, 0xC1, 0xC1, 0xF9, 0x1F, 0xC4, 0xE2, 0x70, 0xF2, 0xC0], "{}", site.what);
            assert_eq!(site.new.len(), 14, "{}", site.what);
            assert_eq!(site.new[..4], old[..4], "{}", site.what);
            assert_eq!(site.new[4..6], [0xD1, 0xF8], "{}", site.what);
            assert_eq!(p.fixed(site.at + 14, 4), Some(vec![0x48, 0x83, 0xC4, 0x30]), "{}", site.what);
        }
    }

    /// With `LEONIDA_GAME_DIR` set to the folder of the Xbox package: every place's pattern is in the code of
    /// `game_scarlett_master.exe` exactly once, and for the 1.0.2.1 executable at the offset the table gives.
    #[test]
    fn every_place_is_in_the_retail_executable_once() {
        let Some(dir) = std::env::var_os("LEONIDA_GAME_DIR") else {
            eprintln!("SKIP: LEONIDA_GAME_DIR is not set");
            return;
        };
        let path = std::path::Path::new(&dir).join("game_scarlett_master.exe");
        let Ok(data) = std::fs::read(&path) else {
            eprintln!("SKIP: {} is not there", path.display());
            return;
        };
        // The 1.0.2.1 executable, by the hash `hooks.rs` knows it by.
        #[cfg(windows)]
        let known = crate::hooks::is_build_1_0_2_1(&blake3::hash(&data));
        #[cfg(not(windows))]
        let known = false;
        let info = leonida_pe::ImageInfo::parse(&data).expect("a PE image");
        let code: Vec<(usize, &[u8])> = info
            .sections
            .iter()
            .filter(|s| s.characteristics & SCN_MEM_EXECUTE != 0)
            .map(|s| {
                let len = s.file_size.min(s.virtual_size) as usize;
                (
                    s.rva as usize,
                    &data[s.file_offset as usize..s.file_offset as usize + len],
                )
            })
            .collect();
        for patch in PATCHES {
            for site in patch.sites {
                let pattern = pattern(site.pattern);
                let found: Vec<usize> = code
                    .iter()
                    .flat_map(|&(start, bytes)| {
                        pattern
                            .find(bytes, usize::MAX)
                            .into_iter()
                            .map(move |o| start + o)
                    })
                    .collect();
                eprintln!(
                    "{}: {} at {found:x?} (1.0.2.1 executable: {known})",
                    patch.name, site.what
                );
                assert_eq!(found.len(), 1, "{}", site.what);
                if known {
                    assert_eq!(found[0], site.rva, "{}", site.what);
                }
            }
            assert_eq!(plan(patch, &code).map(|w| w.len()), Ok(patch.sites.len()));
        }
    }
}
