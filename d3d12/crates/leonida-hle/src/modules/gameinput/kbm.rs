//! Leonida: the keyboard and mouse as the title's pad, in a common PC action-game layout.
//!
//! The title reads an Xbox pad only, and a pad button means different things on foot and in a vehicle: the right
//! trigger shoots on foot and accelerates in a car, the left trigger aims and brakes. One table of keys cannot be
//! a PC layout then (W would have to be the left stick and the right trigger at once), so there are two, one on
//! foot and one in a vehicle (the shared actions with the on-foot or the vehicle ones, `ACTIONS`), and which one counts follows what
//! the player is in ([`PlayerContext`]): told from outside with [`set_player_context`] (the runtime reads it from
//! the title), and while nobody tells, the on-foot table with Caps Lock as the switch to the driving one by hand
//! (only then: Caps Lock is GTA V's special ability, and a press out of habit must not change the keys).
//!
//! The keys are a common PC action game's defaults (its Settings > Key Bindings, as listed in BisectHosting's and
//! StrategyWiki's control guides); the pad button of each action is the title's own default pad layout as far as
//! it is known (`docs/gameinput.md`). A GTA V key whose action has no known pad button here is left out.
//!
//! The hand-over rule, when the table changes: a key whose pad input differs between the tables and that is down
//! at that moment gives nothing until it has been let go and pressed again, and no such key gives anything for
//! a short pause (`Config::settle`) after the change. So the left mouse button, held on foot to shoot, never
//! becomes the accelerator, and W, held to accelerate, never becomes a shot. A key that is the same pad input in
//! both tables (A and D, Space, F) carries over, as the button of a real pad would.
//!
//! `LEONIDA_KBM=classic` brings back the single table of before ([`super::fallback`]);
//! `LEONIDA_KBM_DRIVE=on|off|auto` forces the driving table on or off (a test), `auto` being the default;
//! `LEONIDA_KBM_SETTLE_MS` (400; 0..3000) is the pause after a change.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::{
    A, B, DOWN, KeyState, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP,
    VIEW, VK_MOUSE_LEFT, VK_MOUSE_RIGHT, X, Y,
};

const VK_BACK: u8 = 0x08;
const VK_TAB: u8 = 0x09;
const VK_RETURN: u8 = 0x0D;
const VK_CAPITAL: u8 = 0x14;
const VK_ESCAPE: u8 = 0x1B;
const VK_SPACE: u8 = 0x20;
const VK_LEFT: u8 = 0x25;
const VK_UP: u8 = 0x26;
const VK_RIGHT: u8 = 0x27;
const VK_DOWN: u8 = 0x28;
const VK_NUMPAD4: u8 = 0x64;
const VK_NUMPAD5: u8 = 0x65;
const VK_NUMPAD6: u8 = 0x66;
const VK_NUMPAD8: u8 = 0x68;
const VK_LSHIFT: u8 = 0xA0;
const VK_LCONTROL: u8 = 0xA2;
const VK_LMENU: u8 = 0xA4;
const VK_RMENU: u8 = 0xA5;

/// The key that enters and leaves a vehicle (Y on the pad, in both tables).
const VK_ENTER_EXIT: u8 = b'F';
/// Keys that give nothing while an Alt key is down: with it they are shortcuts of Windows.
const WITH_ALT: [u8; 4] = [VK_TAB, VK_RETURN, VK_SPACE, VK_ESCAPE];

/// What the player is in, as far as the runtime can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerContext {
    /// Nobody has told, or not for [`STALE`]: the on-foot table, and Caps Lock switches by hand.
    Unknown = 0,
    OnFoot = 1,
    InVehicle = 2,
}

/// A context that was not set again for this long is unknown: 500 ms, in the clock of [`super::now`].
const STALE: u64 = 500_000;
/// And the stand-in pad only lets go of a known context once it has seen it unknown for this long (100 ms): after
/// a stall of the whole process the poll may run before whoever sets the context does.
const UNKNOWN_AFTER: u64 = 100_000;

/// The context and when it was set, in one word: no lock between the thread that sets it and the poll.
pub(super) struct Shared(AtomicU64);

impl Shared {
    pub(super) const fn new() -> Shared {
        Shared(AtomicU64::new(0))
    }

    /// `now`: microseconds ([`super::now`]).
    pub(super) fn set(&self, context: PlayerContext, now: u64) {
        self.0.store((now << 2) | context as u64, Ordering::Relaxed);
    }

    pub(super) fn get(&self, now: u64) -> PlayerContext {
        let word = self.0.load(Ordering::Relaxed);
        if now.saturating_sub(word >> 2) > STALE {
            return PlayerContext::Unknown;
        }
        match word & 3 {
            1 => PlayerContext::OnFoot,
            2 => PlayerContext::InVehicle,
            _ => PlayerContext::Unknown,
        }
    }
}

static CONTEXT: Shared = Shared::new();
/// Whether the driving table is the one in use now (what the stand-in pad last decided).
static DRIVING: AtomicBool = AtomicBool::new(false);

/// Tells the stand-in pad what the player is in. It holds for half a second, so whoever knows says it again and
/// again (once a frame); a context nobody renews becomes [`PlayerContext::Unknown`]. Lock-free; any thread.
pub fn set_player_context(context: PlayerContext) {
    CONTEXT.set(context, super::now());
}

/// The context last set, [`PlayerContext::Unknown`] once it is stale.
pub fn player_context() -> PlayerContext {
    CONTEXT.get(super::now())
}

/// Whether the keyboard and mouse are on the driving table now (W accelerates, the left mouse button shoots from
/// the vehicle): the measured context, or Caps Lock, or `LEONIDA_KBM_DRIVE`. For whoever shows key prompts.
pub fn driving_controls() -> bool {
    DRIVING.load(Ordering::Relaxed)
}

/// Whether the stand-in pad follows the player's context at all: not with `LEONIDA_KBM=classic` nor with
/// `LEONIDA_KBM_DRIVE=on|off`. Whoever would measure the context need not when this is false.
pub fn player_context_wanted() -> bool {
    let config = Config::from_env();
    config.layout == Layout::GtaV && config.drive == Drive::Auto
}

/// What a key does to the pad.
#[derive(Clone, Copy, Debug, PartialEq)]
enum To {
    Button(u32),
    LeftTrigger,
    RightTrigger,
    /// A push of the left stick: -1 or 1 (x right, y up).
    LeftX(f32),
    LeftY(f32),
    RightX(f32),
    RightY(f32),
}

type Bind = (u8, To);

/// Which table an action belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// The same in both tables.
    Shared,
    /// On foot.
    Foot,
    /// In a vehicle.
    Vehicle,
}

/// One thing the player can do: its name (what `keys.ini` calls it), the table it is in, what it does to the pad,
/// and GTA V's keys for it. The keys of an action are what a player rebinds; what it does to the pad is fixed.
struct Action {
    name: &'static str,
    scope: Scope,
    to: To,
    keys: &'static [u8],
}

const fn act(name: &'static str, scope: Scope, to: To, keys: &'static [u8]) -> Action {
    Action { name, scope, to, keys }
}

const VK_NUMPAD0: u8 = 0x60;

/// Every action and its default keys (a common PC action game's, as listed in the module's documentation). With no
/// `keys.ini` the tables built from this are the ones of before it existed, entry for entry.
const ACTIONS: &[Action] = &[
    // Move, steer (the left stick's x in a vehicle).
    act("move_left", Scope::Shared, To::LeftX(-1.0), &[b'A']),
    act("move_right", Scope::Shared, To::LeftX(1.0), &[b'D']),
    // Jump and climb on foot, the handbrake in a vehicle: the title's A.
    act("jump", Scope::Shared, To::Button(A), &[VK_SPACE]),
    // Enter a vehicle, leave it: the title's Y.
    act("enter_exit", Scope::Shared, To::Button(Y), &[VK_ENTER_EXIT]),
    // Reload (melee too): the title's X.
    act("reload", Scope::Shared, To::Button(X), &[b'R']),
    // The weapon wheel: the title's loadout wheel (hold), holster (tap).
    act("weapon_wheel", Scope::Shared, To::Button(LEFT_SHOULDER), &[VK_TAB]),
    // Look behind; zoom while aiming.
    act("look_behind", Scope::Shared, To::Button(RIGHT_STICK), &[b'C']),
    act("pause", Scope::Shared, To::Button(MENU), &[VK_ESCAPE, b'P']),
    // The map (the title's View button).
    act("map", Scope::Shared, To::Button(VIEW), &[b'M']),
    // The phone (up) and its menus; down is the title's HUD and objective, left its radio menu, right its partner menu.
    act("phone", Scope::Shared, To::Button(UP), &[VK_UP]),
    act("hud_objective", Scope::Shared, To::Button(DOWN), &[VK_DOWN, b'Z']),
    act("radio_menu", Scope::Shared, To::Button(LEFT), &[VK_LEFT]),
    act("partner_menu", Scope::Shared, To::Button(RIGHT), &[VK_RIGHT]),
    // Phone and menus: accept, back.
    act("accept", Scope::Shared, To::Button(A), &[VK_RETURN]),
    act("back", Scope::Shared, To::Button(B), &[VK_BACK]),
    // Not in GTA V's or FiveM's defaults (the mouse is the right stick): unbound until a player binds them. The
    // layout before had Y, I, K, J and L here.
    act("button_y", Scope::Shared, To::Button(Y), &[]),
    act("look_up", Scope::Shared, To::RightY(1.0), &[]),
    act("look_down", Scope::Shared, To::RightY(-1.0), &[]),
    act("look_left", Scope::Shared, To::RightX(-1.0), &[]),
    act("look_right", Scope::Shared, To::RightX(1.0), &[]),
    // On foot.
    act("move_forward", Scope::Foot, To::LeftY(1.0), &[b'W']),
    act("move_back", Scope::Foot, To::LeftY(-1.0), &[b'S']),
    act("shoot", Scope::Foot, To::RightTrigger, &[VK_MOUSE_LEFT]),
    act("aim", Scope::Foot, To::LeftTrigger, &[VK_MOUSE_RIGHT]),
    // Sprint: the title runs on a click of the left stick.
    act("sprint", Scope::Foot, To::Button(LEFT_STICK), &[VK_LSHIFT]),
    // GTA V's stealth: the title's crouch.
    act("crouch", Scope::Foot, To::Button(B), &[VK_LCONTROL]),
    act("cover", Scope::Foot, To::Button(RIGHT_SHOULDER), &[b'Q']),
    // GTA V's context action: the title interacts with Y.
    act("interact", Scope::Foot, To::Button(Y), &[b'E']),
    // In a vehicle.
    act("accelerate", Scope::Vehicle, To::RightTrigger, &[b'W']),
    act("brake_reverse", Scope::Vehicle, To::LeftTrigger, &[b'S']),
    // Lean forward and back on a bike, the nose of an aircraft: the left stick's y. Num 4 and 6 roll.
    act("lean_forward", Scope::Vehicle, To::LeftY(1.0), &[VK_LSHIFT, VK_NUMPAD8]),
    act("lean_back", Scope::Vehicle, To::LeftY(-1.0), &[VK_LCONTROL, VK_NUMPAD5]),
    act("roll_left", Scope::Vehicle, To::LeftX(-1.0), &[VK_NUMPAD4]),
    act("roll_right", Scope::Vehicle, To::LeftX(1.0), &[VK_NUMPAD6]),
    act("horn", Scope::Vehicle, To::Button(LEFT_STICK), &[b'E']),
    // Shoot from the vehicle.
    act("vehicle_shoot", Scope::Vehicle, To::Button(RIGHT_SHOULDER), &[VK_MOUSE_LEFT]),
    // Duck; the headlights.
    act("duck_lights", Scope::Vehicle, To::Button(B), &[b'X', b'H']),
    // GTA V's radio wheel: the title's radio menu.
    act("radio_wheel", Scope::Vehicle, To::Button(LEFT), &[b'Q']),
];

/// The key a name stands for (`W`, `F5`, `Space`, `LShift`, `Num4`, `MouseLeft`, or `vk:0x41`), or none.
pub(super) fn key_named(name: &str) -> Option<u8> {
    let n = name.trim().to_ascii_lowercase();
    let n = n.as_str();
    if let Some(hex) = n.strip_prefix("vk:") {
        let hex = hex.trim();
        return match hex.strip_prefix("0x") {
            Some(h) => u8::from_str_radix(h, 16).ok(),
            None => hex.parse::<u8>().ok(),
        }
        .filter(|vk| *vk != 0);
    }
    if let [c] = n.as_bytes() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            return Some(c.to_ascii_uppercase());
        }
    }
    if let Some(f) = n.strip_prefix('f') {
        if let Ok(k @ 1..=12) = f.parse::<u8>() {
            return Some(0x70 + k - 1);
        }
    }
    if let Some(d) = n.strip_prefix("num") {
        if let Ok(k @ 0..=9) = d.parse::<u8>() {
            return Some(VK_NUMPAD0 + k);
        }
    }
    Some(match n {
        "space" => VK_SPACE,
        "tab" => VK_TAB,
        "enter" | "return" => VK_RETURN,
        "esc" | "escape" => VK_ESCAPE,
        "backspace" | "back" => VK_BACK,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "lshift" | "shift" => VK_LSHIFT,
        "rshift" => 0xA1,
        "lctrl" | "ctrl" | "control" => VK_LCONTROL,
        "rctrl" => 0xA3,
        "lalt" | "alt" => VK_LMENU,
        "mouseleft" | "mouse1" => VK_MOUSE_LEFT,
        "mouseright" | "mouse2" => VK_MOUSE_RIGHT,
        _ => return None,
    })
}

/// A rebinding: the action's name and its keys. Read from `keys.ini`, one per line: `jump = Space, V`. Blank lines
/// and lines starting with `#`, `;` or `[` are skipped; a name or key that is not known is skipped and reported, and
/// every other line still counts. An action with no keys after `=` (or `none`) is unbound.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Rebinds {
    pub(super) set: Vec<(&'static str, Vec<u8>)>,
    /// Lines that did not read, for the log.
    pub(super) problems: Vec<String>,
}

pub(super) fn parse_rebinds(text: &str) -> Rebinds {
    let mut out = Rebinds::default();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        let Some((name, keys)) = line.split_once('=') else {
            out.problems.push(format!("line {}: no '=' in \"{line}\"", number + 1));
            continue;
        };
        let name = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        let Some(action) = ACTIONS.iter().find(|a| a.name == name) else {
            out.problems.push(format!("line {}: no action called \"{name}\"", number + 1));
            continue;
        };
        let mut vks = Vec::new();
        let mut bad = false;
        for key in keys.split(',').map(str::trim).filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("none")) {
            match key_named(key) {
                Some(vk) => vks.push(vk),
                None => {
                    out.problems.push(format!("line {}: no key called \"{key}\"", number + 1));
                    bad = true;
                }
            }
        }
        if !bad {
            out.set.push((action.name, vks));
        }
    }
    out
}

/// The three tables with `rebinds` applied to the defaults.
struct Tables {
    shared: Vec<Bind>,
    foot: Vec<Bind>,
    vehicle: Vec<Bind>,
}

fn build(rebinds: &Rebinds) -> Tables {
    let mut tables = Tables { shared: Vec::new(), foot: Vec::new(), vehicle: Vec::new() };
    for action in ACTIONS {
        let keys: &[u8] = match rebinds.set.iter().rev().find(|(name, _)| *name == action.name) {
            Some((_, keys)) => keys,
            None => action.keys,
        };
        let into = match action.scope {
            Scope::Shared => &mut tables.shared,
            Scope::Foot => &mut tables.foot,
            Scope::Vehicle => &mut tables.vehicle,
        };
        into.extend(keys.iter().map(|&key| (key, action.to)));
    }
    tables
}

/// Where the player's bindings are: `LEONIDA_KEYS_FILE`, else `keys.ini` in the data folder (`LEONIDA_DATA_DIR`)
/// when there is one, else in `%LOCALAPPDATA%\BananaTheftAuto`.
fn keys_file() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("LEONIDA_KEYS_FILE") {
        return Some(path.into());
    }
    if let Some(dir) = std::env::var_os("LEONIDA_DATA_DIR") {
        let file = std::path::Path::new(&dir).join("keys.ini");
        if file.exists() {
            return Some(file);
        }
    }
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&base).join("BananaTheftAuto").join("keys.ini"))
}

fn tables() -> &'static Tables {
    static TABLES: std::sync::LazyLock<Tables> = std::sync::LazyLock::new(|| {
        let read = keys_file().and_then(|path| std::fs::read_to_string(&path).ok().map(|text| (path, text)));
        let rebinds = match read {
            Some((path, text)) => {
                let rebinds = parse_rebinds(&text);
                tracing::info!("key bindings: {} action(s) rebound from {}", rebinds.set.len(), path.display());
                for problem in &rebinds.problems {
                    tracing::warn!("key bindings: {problem} (skipped)");
                }
                rebinds
            }
            None => Rebinds::default(),
        };
        build(&rebinds)
    });
    &TABLES
}

/// The two tables: what is shared, then what is the context's own.
fn table(driving: bool) -> impl Iterator<Item = &'static Bind> {
    let t = tables();
    t.shared.iter().chain(if driving { &t.vehicle } else { &t.foot })
}

/// What `key` does in a table, in the table's order.
fn outputs(driving: bool, key: u8) -> impl Iterator<Item = To> {
    table(driving).filter(move |(k, _)| *k == key).map(|(_, to)| *to)
}

/// Whether `key` is another pad input in a vehicle than on foot: the keys the hand-over rule is about.
fn changes(key: u8) -> bool {
    !outputs(false, key).eq(outputs(true, key))
}

/// The pad of a table, with the keys `on` says are down.
fn pad_of(driving: bool, on: impl Fn(u8) -> bool) -> PadState {
    let mut pad = PadState::default();
    for &(key, to) in table(driving) {
        if !on(key) {
            continue;
        }
        match to {
            To::Button(bit) => pad.buttons |= bit,
            To::LeftTrigger => pad.left_trigger = 1.0,
            To::RightTrigger => pad.right_trigger = 1.0,
            To::LeftX(push) => pad.left_x += push,
            To::LeftY(push) => pad.left_y += push,
            To::RightX(push) => pad.right_x += push,
            To::RightY(push) => pad.right_y += push,
        }
    }
    for axis in [&mut pad.left_x, &mut pad.left_y, &mut pad.right_x, &mut pad.right_y] {
        *axis = axis.clamp(-1.0, 1.0);
    }
    pad
}

/// The button a scripted key (`LEONIDA_KEYS`) presses on a real pad: the on-foot table's, or with
/// `LEONIDA_KBM=classic` the old table's.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn scripted_button(key: u8) -> Option<u32> {
    if Config::from_env().layout == Layout::Classic {
        return super::FALLBACK_BUTTONS.iter().find(|(k, _)| *k == key).map(|(_, bit)| *bit);
    }
    outputs(false, key).find_map(|to| match to {
        To::Button(bit) => Some(bit),
        _ => None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    GtaV,
    Classic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drive {
    Auto,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Config {
    pub(super) layout: Layout,
    pub(super) drive: Drive,
    /// Microseconds after a change of table in which no key that changes with it counts.
    pub(super) settle: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config { layout: Layout::GtaV, drive: Drive::Auto, settle: 400_000 }
    }
}

impl Config {
    /// From the values of `LEONIDA_KBM`, `LEONIDA_KBM_DRIVE` and `LEONIDA_KBM_SETTLE_MS`; what does not read is
    /// the default.
    pub(super) fn parse(kbm: Option<&str>, drive: Option<&str>, settle_ms: Option<&str>) -> Config {
        let default = Config::default();
        let word = |v: Option<&str>| v.map(|v| v.trim().to_ascii_lowercase());
        Config {
            layout: match word(kbm).as_deref() {
                Some("classic") => Layout::Classic,
                _ => Layout::GtaV,
            },
            drive: match word(drive).as_deref() {
                Some("on" | "1") => Drive::On,
                Some("off" | "0") => Drive::Off,
                _ => Drive::Auto,
            },
            settle: settle_ms
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map_or(default.settle, |ms| ms.min(3000) * 1000),
        }
    }

    pub(super) fn from_env() -> Config {
        static CONFIG: std::sync::LazyLock<Config> = std::sync::LazyLock::new(|| {
            let var = |name: &str| std::env::var(name).ok();
            Config::parse(
                var("LEONIDA_KBM").as_deref(),
                var("LEONIDA_KBM_DRIVE").as_deref(),
                var("LEONIDA_KBM_SETTLE_MS").as_deref(),
            )
        });
        *CONFIG
    }
}

/// A set of virtual keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Keys([u64; 4]);

impl Keys {
    fn of(keys: &[KeyState]) -> Keys {
        let mut set = Keys::default();
        for key in keys {
            set.0[usize::from(key.virtual_key >> 6)] |= 1 << (key.virtual_key & 63);
        }
        set
    }

    fn has(&self, key: u8) -> bool {
        self.0[usize::from(key >> 6)] & (1 << (key & 63)) != 0
    }

    fn both(&self, other: &Keys) -> Keys {
        Keys(std::array::from_fn(|i| self.0[i] & other.0[i]))
    }

    fn either(&self, other: &Keys) -> Keys {
        Keys(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    /// Those of the set `keep` says yes to.
    fn only(&self, keep: impl Fn(u8) -> bool) -> Keys {
        let mut set = Keys::default();
        for key in 0..=u8::MAX {
            if self.has(key) && keep(key) {
                set.0[usize::from(key >> 6)] |= 1 << (key & 63);
            }
        }
        set
    }
}

/// The stand-in pad's keyboard and mouse half: which table counts, and the hand-over between them.
#[derive(Debug)]
pub(super) struct Kbm {
    config: Config,
    /// The table in use.
    driving: bool,
    /// Caps Lock's say while no context is measured: the driving table, until Caps Lock again or F (which leaves
    /// the vehicle).
    by_hand: bool,
    /// The measured context as it counts (see [`UNKNOWN_AFTER`]).
    measured: PlayerContext,
    unknown_since: Option<u64>,
    /// The keys down at the last poll.
    down: Keys,
    /// Keys that were down when the table changed: nothing from them until they are let go.
    latched: Keys,
    /// Until then (microseconds) no key that changes with the table counts.
    settle_until: u64,
}

impl Kbm {
    pub(super) fn new(config: Config) -> Kbm {
        Kbm {
            config,
            driving: false,
            by_hand: false,
            measured: PlayerContext::Unknown,
            unknown_since: None,
            down: Keys::default(),
            latched: Keys::default(),
            settle_until: 0,
        }
    }

    /// The pad the keys held make, with the context measured now (`now`: microseconds).
    pub(super) fn pad(&mut self, keys: &[KeyState], measured: PlayerContext, now: u64) -> PadState {
        if self.config.layout == Layout::Classic {
            return super::fallback(keys);
        }
        let (mut down, was) = (Keys::of(keys), self.down);
        // With Alt down these are Windows' own (Alt+Tab, Alt+Enter, Alt+Space, Alt+Esc), not the game's.
        if down.has(VK_LMENU) || down.has(VK_RMENU) {
            down = down.only(|key| !WITH_ALT.contains(&key));
        }
        let pressed = |key: u8| down.has(key) && !was.has(key);
        let (wanted, why) = match self.config.drive {
            Drive::On => (true, "LEONIDA_KBM_DRIVE=on"),
            Drive::Off => (false, "LEONIDA_KBM_DRIVE=off"),
            Drive::Auto => {
                let measured = self.settled(measured, now);
                if measured != self.measured {
                    // What is measured counts; driving by hand is for when nothing is, and starts anew then.
                    self.measured = measured;
                    self.by_hand = false;
                }
                match self.measured {
                    PlayerContext::InVehicle => (true, "the player is in a vehicle"),
                    PlayerContext::OnFoot => (false, "the player is on foot"),
                    PlayerContext::Unknown if pressed(VK_CAPITAL) => {
                        self.by_hand = !self.by_hand;
                        (self.by_hand, "Caps Lock")
                    }
                    PlayerContext::Unknown if pressed(VK_ENTER_EXIT) && self.by_hand => {
                        // Driving by hand, and the player leaves the vehicle: W must not stay the right trigger.
                        self.by_hand = false;
                        (false, "F leaves the vehicle; Caps Lock is the driving keys")
                    }
                    PlayerContext::Unknown => (self.by_hand, "what the player is in is not known"),
                }
            }
        };
        if wanted != self.driving {
            self.driving = wanted;
            DRIVING.store(wanted, Ordering::Relaxed);
            self.latched = self.latched.either(&down.only(changes));
            self.settle_until = now + self.config.settle;
            tracing::info!(
                "keyboard and mouse: {} controls ({why})",
                if wanted { "driving" } else { "on-foot" }
            );
        }
        self.latched = self.latched.both(&down);
        self.down = down;
        let settling = now < self.settle_until;
        let latched = self.latched;
        pad_of(self.driving, |key| down.has(key) && !latched.has(key) && !(settling && changes(key)))
    }

    /// The measured context, an unknown one only once it has been unknown for [`UNKNOWN_AFTER`].
    fn settled(&mut self, measured: PlayerContext, now: u64) -> PlayerContext {
        if measured != PlayerContext::Unknown || self.measured == PlayerContext::Unknown {
            self.unknown_since = None;
            return measured;
        }
        let since = *self.unknown_since.get_or_insert(now);
        if now.saturating_sub(since) < UNKNOWN_AFTER { self.measured } else { measured }
    }
}

/// The context for the poll at `now`.
pub(super) fn measured(now: u64) -> PlayerContext {
    CONTEXT.get(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1000;
    const FOOT: PlayerContext = PlayerContext::OnFoot;
    const CAR: PlayerContext = PlayerContext::InVehicle;
    const UNKNOWN: PlayerContext = PlayerContext::Unknown;

    fn keys(held: &[u8]) -> Vec<KeyState> {
        held.iter().map(|&vk| KeyState { virtual_key: vk, ..Default::default() }).collect()
    }

    fn foot(held: &[u8]) -> PadState {
        pad_of(false, |key| held.contains(&key))
    }

    fn car(held: &[u8]) -> PadState {
        pad_of(true, |key| held.contains(&key))
    }

    fn button(bit: u32) -> PadState {
        PadState { buttons: bit, ..Default::default() }
    }

    fn kbm() -> Kbm {
        Kbm::new(Config::default())
    }

    /// Whether the pad pulls a trigger or presses the button that shoots from a vehicle.
    fn fires_or_drives(pad: &PadState) -> bool {
        pad.left_trigger != 0.0 || pad.right_trigger != 0.0 || pad.buttons & RIGHT_SHOULDER != 0
    }

    #[test]
    fn on_foot_is_gta_vs_layout() {
        // Movement is W A S D, and nothing else of them.
        assert_eq!(foot(b"W"), PadState { left_y: 1.0, ..Default::default() });
        assert_eq!(foot(b"S"), PadState { left_y: -1.0, ..Default::default() });
        assert_eq!(foot(b"A"), PadState { left_x: -1.0, ..Default::default() });
        assert_eq!(foot(b"D"), PadState { left_x: 1.0, ..Default::default() });
        assert_eq!(foot(b"WS"), PadState::default());
        // Shooting and aiming are the mouse, and nothing else of it.
        assert_eq!(foot(&[VK_MOUSE_LEFT]), PadState { right_trigger: 1.0, ..Default::default() });
        assert_eq!(foot(&[VK_MOUSE_RIGHT]), PadState { left_trigger: 1.0, ..Default::default() });
        for (key, bit) in [
            (VK_SPACE, A),
            (VK_LSHIFT, LEFT_STICK),
            (VK_LCONTROL, B),
            (b'Q', RIGHT_SHOULDER),
            (b'R', X),
            (b'F', Y),
            (b'E', Y),
            (VK_TAB, LEFT_SHOULDER),
            (b'C', RIGHT_STICK),
            (b'M', VIEW),
            (VK_ESCAPE, MENU),
            (b'P', MENU),
            (VK_UP, UP),
            (VK_DOWN, DOWN),
            (VK_LEFT, LEFT),
            (VK_RIGHT, RIGHT),
            (VK_RETURN, A),
            (VK_BACK, B),
            (b'Z', DOWN),
        ] {
            assert_eq!(foot(&[key]), button(bit), "key {key:#x}");
        }
        // GTA V keys whose action has no known pad button: nothing. So are the old layout's trigger keys and its
        // Y, I, J, K and L, which FiveM's defaults do not have either.
        for key in *b"VGXHOTBN1234567890YIJKL" {
            assert_eq!(foot(&[key]), PadState::default(), "key {}", key as char);
        }
        assert_eq!(foot(&[VK_CAPITAL, VK_NUMPAD8, VK_NUMPAD5, VK_LMENU, VK_RMENU]), PadState::default());
    }

    #[test]
    fn alt_tab_presses_nothing() {
        let mut k = kbm();
        // Alt, then Tab (or Enter, Space, Esc) with it: Windows' shortcuts, no button of the pad.
        assert_eq!(k.pad(&keys(&[VK_LMENU]), FOOT, 0), PadState::default());
        for key in [VK_TAB, VK_RETURN, VK_SPACE, VK_ESCAPE] {
            assert_eq!(k.pad(&keys(&[VK_LMENU, key]), FOOT, 8 * MS), PadState::default(), "key {key:#x}");
            assert_eq!(k.pad(&keys(&[VK_RMENU, key]), FOOT, 16 * MS), PadState::default(), "key {key:#x}");
        }
        // Other keys are not held back, and without Alt Tab is the weapon wheel.
        assert_eq!(k.pad(&keys(&[VK_LMENU, b'W']), FOOT, 24 * MS), PadState { left_y: 1.0, ..Default::default() });
        assert_eq!(k.pad(&keys(&[VK_TAB]), FOOT, 32 * MS), button(LEFT_SHOULDER));
    }

    #[test]
    fn in_a_vehicle_w_and_s_are_the_triggers_and_the_mouse_shoots() {
        // W accelerates, S brakes: the triggers, fully, and not the stick.
        assert_eq!(car(b"W"), PadState { right_trigger: 1.0, ..Default::default() });
        assert_eq!(car(b"S"), PadState { left_trigger: 1.0, ..Default::default() });
        assert_eq!(car(b"WS"), PadState { left_trigger: 1.0, right_trigger: 1.0, ..Default::default() });
        // A and D steer.
        assert_eq!(car(b"A"), PadState { left_x: -1.0, ..Default::default() });
        assert_eq!(car(b"D"), PadState { left_x: 1.0, ..Default::default() });
        // Bikes and aircraft: Shift and Ctrl (and the number pad) are the stick's other axis.
        assert_eq!(car(&[VK_LSHIFT]), PadState { left_y: 1.0, ..Default::default() });
        assert_eq!(car(&[VK_LCONTROL]), PadState { left_y: -1.0, ..Default::default() });
        assert_eq!(car(&[VK_LSHIFT, VK_NUMPAD8]), PadState { left_y: 1.0, ..Default::default() });
        assert_eq!(car(&[VK_NUMPAD5, VK_NUMPAD6]), PadState { left_x: 1.0, left_y: -1.0, ..Default::default() });
        assert_eq!(car(&[VK_NUMPAD4]), PadState { left_x: -1.0, ..Default::default() });
        // The left mouse button shoots from the vehicle, which is a button and no trigger. The right one has no
        // known button.
        assert_eq!(car(&[VK_MOUSE_LEFT]), button(RIGHT_SHOULDER));
        assert_eq!(car(&[VK_MOUSE_RIGHT]), PadState::default());
        for (key, bit) in [
            (VK_SPACE, A),
            (b'F', Y),
            (b'E', LEFT_STICK),
            (b'X', B),
            (b'H', B),
            (b'Q', LEFT),
            (b'R', X),
            (b'C', RIGHT_STICK),
            (VK_TAB, LEFT_SHOULDER),
            (b'M', VIEW),
            (VK_ESCAPE, MENU),
            (VK_UP, UP),
            (VK_RETURN, A),
            (VK_BACK, B),
        ] {
            assert_eq!(car(&[key]), button(bit), "key {key:#x}");
        }
        for key in *b"VGOTBN1234567890" {
            assert_eq!(car(&[key]), PadState::default(), "key {}", key as char);
        }
    }

    /// The two rules the layout stands on, read off the tables: no table makes a mouse button the accelerator or
    /// the brake, and no table makes W or S a shot.
    #[test]
    fn the_mouse_never_drives_and_w_never_shoots() {
        for mouse in [VK_MOUSE_LEFT, VK_MOUSE_RIGHT] {
            assert!(outputs(true, mouse).all(|to| !matches!(to, To::LeftTrigger | To::RightTrigger)));
            assert!(outputs(false, mouse).all(|to| matches!(to, To::LeftTrigger | To::RightTrigger)));
        }
        for key in *b"WASD" {
            assert!(outputs(false, key).all(|to| matches!(to, To::LeftX(_) | To::LeftY(_))), "{}", key as char);
            assert!(outputs(true, key).all(|to| to != To::Button(RIGHT_SHOULDER)), "{}", key as char);
        }
        // What changes with the table, and what does not.
        for key in [b'W', b'S', VK_MOUSE_LEFT, VK_MOUSE_RIGHT, VK_LSHIFT, VK_LCONTROL, b'Q', b'E', b'X', b'H'] {
            assert!(changes(key), "key {key:#x}");
        }
        for key in [b'A', b'D', VK_SPACE, b'F', b'R', b'C', VK_TAB, VK_ESCAPE, VK_UP, b'M', b'V'] {
            assert!(!changes(key), "key {key:#x}");
        }
        // No key is bound twice to the same thing, and the tables are not empty.
        for driving in [false, true] {
            let all: Vec<&Bind> = table(driving).collect();
            assert!(all.len() > 25);
            for (i, a) in all.iter().enumerate() {
                assert!(all[i + 1..].iter().all(|b| a != b), "{a:?} twice");
            }
        }
    }

    #[test]
    fn entering_a_vehicle_with_keys_held_neither_shoots_nor_accelerates() {
        let mut k = kbm();
        // On foot: walking forward and shooting.
        let held = keys(&[b'W', VK_MOUSE_LEFT, b'A']);
        let pad = k.pad(&held, FOOT, 0);
        assert_eq!(pad, PadState { left_x: -1.0, left_y: 1.0, right_trigger: 1.0, ..Default::default() });
        // The player is in a vehicle now, the keys still down: neither W nor the mouse button gives anything,
        // however long they stay down. A (the same stick push in both) carries over.
        for ms in [8, 100, 399, 400, 1000, 60_000] {
            let pad = k.pad(&held, CAR, ms * MS);
            assert_eq!(pad, PadState { left_x: -1.0, ..Default::default() }, "{ms} ms");
        }
        // The mouse button let go and pressed again: it shoots from the vehicle, and is still no accelerator.
        k.pad(&keys(&[b'W', b'A']), CAR, 60_008 * MS);
        let pad = k.pad(&held, CAR, 60_016 * MS);
        assert_eq!(pad, PadState { buttons: RIGHT_SHOULDER, left_x: -1.0, ..Default::default() });
        // W let go and pressed again: it accelerates.
        k.pad(&keys(&[]), CAR, 60_024 * MS);
        let pad = k.pad(&keys(b"W"), CAR, 60_032 * MS);
        assert_eq!(pad, PadState { right_trigger: 1.0, ..Default::default() });
    }

    #[test]
    fn leaving_a_vehicle_with_keys_held_neither_shoots_nor_walks() {
        let mut k = kbm();
        k.pad(&keys(&[]), CAR, 0);
        // Accelerating, steering, the handbrake on.
        let held = keys(&[b'W', b'D', VK_SPACE]);
        let pad = k.pad(&held, CAR, 1000 * MS);
        assert_eq!(pad, PadState { buttons: A, left_x: 1.0, right_trigger: 1.0, ..Default::default() });
        // On foot now with W still down: no trigger (it would be a shot), and no walking until W is pressed
        // again. D and Space are the same pad input in both.
        for ms in [1008, 1200, 1400, 5000] {
            let pad = k.pad(&held, FOOT, ms * MS);
            assert_eq!(pad, PadState { buttons: A, left_x: 1.0, ..Default::default() }, "{ms} ms");
        }
        k.pad(&keys(&[]), FOOT, 5008 * MS);
        assert_eq!(k.pad(&keys(b"W"), FOOT, 5016 * MS), PadState { left_y: 1.0, ..Default::default() });
    }

    #[test]
    fn a_key_pressed_right_after_the_change_waits_for_the_pause() {
        let mut k = kbm();
        k.pad(&keys(&[]), FOOT, 0);
        k.pad(&keys(&[]), CAR, 1000 * MS);
        // Pressed 50 ms after the change: nothing until 400 ms after it, then what the new table says.
        for ms in [1050, 1200, 1399] {
            assert_eq!(k.pad(&keys(&[b'W', VK_MOUSE_LEFT]), CAR, ms * MS), PadState::default(), "{ms} ms");
        }
        let pad = k.pad(&keys(&[b'W', VK_MOUSE_LEFT]), CAR, 1400 * MS);
        assert_eq!(pad, PadState { buttons: RIGHT_SHOULDER, right_trigger: 1.0, ..Default::default() });
        // A key that is the same in both tables does not wait.
        let mut k = kbm();
        k.pad(&keys(&[]), CAR, 0);
        k.pad(&keys(&[]), FOOT, 1000 * MS);
        assert_eq!(k.pad(&keys(b"F"), FOOT, 1008 * MS), button(Y));
        assert_eq!(k.pad(&keys(&[b'F', VK_MOUSE_LEFT]), FOOT, 1100 * MS), button(Y));
        // With no pause set, a fresh press counts at once; a held key still does not.
        let mut k = Kbm::new(Config { settle: 0, ..Config::default() });
        k.pad(&keys(b"S"), FOOT, 0);
        assert_eq!(k.pad(&keys(b"S"), CAR, 8 * MS), PadState::default());
        assert_eq!(k.pad(&keys(b"SW"), CAR, 16 * MS), PadState { right_trigger: 1.0, ..Default::default() });
    }

    /// Whatever is held when the table changes, in either direction: until a key is pressed anew, nothing pulls
    /// a trigger and nothing shoots from the vehicle.
    #[test]
    fn no_set_of_held_keys_fires_or_drives_across_a_change() {
        let changing = [b'W', b'S', VK_MOUSE_LEFT, VK_MOUSE_RIGHT, VK_LSHIFT, VK_LCONTROL, b'Q', b'E', b'X', b'H'];
        for (from, to) in [(FOOT, CAR), (CAR, FOOT), (UNKNOWN, CAR), (CAR, UNKNOWN)] {
            for mask in 0u32..1 << changing.len() {
                let held: Vec<u8> =
                    changing.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, k)| *k).collect();
                let held = keys(&held);
                let mut k = kbm();
                k.pad(&keys(&[]), from, 0);
                k.pad(&held, from, 1000 * MS);
                for ms in [1008, 1100, 1399, 1400, 1500, 9000] {
                    let pad = k.pad(&held, to, ms * MS);
                    // (An unknown context counts 100 ms late; until then the pad is the old table's.)
                    if to == UNKNOWN && ms < 1108 {
                        continue;
                    }
                    assert_eq!(pad, PadState::default(), "{from:?} to {to:?}, keys {mask:#b}, {ms} ms");
                    assert!(!fires_or_drives(&pad));
                }
            }
        }
    }

    #[test]
    fn caps_lock_switches_by_hand_while_the_context_is_unknown() {
        let mut k = kbm();
        // Unknown: on foot.
        assert_eq!(k.pad(&keys(b"W"), UNKNOWN, 0), PadState { left_y: 1.0, ..Default::default() });
        k.pad(&keys(&[]), UNKNOWN, 8 * MS);
        // Caps Lock: driving, once per press however long it is held.
        for ms in [16, 24, 500, 2000] {
            k.pad(&keys(&[VK_CAPITAL]), UNKNOWN, ms * MS);
            assert!(k.driving, "{ms} ms");
        }
        k.pad(&keys(&[]), UNKNOWN, 2008 * MS);
        assert_eq!(k.pad(&keys(b"W"), UNKNOWN, 2016 * MS), PadState { right_trigger: 1.0, ..Default::default() });
        // Caps Lock again, W still down: on foot, and W gives nothing until pressed again.
        assert_eq!(k.pad(&keys(&[b'W', VK_CAPITAL]), UNKNOWN, 3000 * MS), PadState::default());
        assert!(!k.driving);
        k.pad(&keys(&[]), UNKNOWN, 3008 * MS);
        // Driving by hand ends when F leaves the vehicle: W must not stay the trigger on foot.
        k.pad(&keys(&[VK_CAPITAL]), UNKNOWN, 4000 * MS);
        k.pad(&keys(&[]), UNKNOWN, 4008 * MS);
        assert!(k.driving);
        assert_eq!(k.pad(&keys(b"WF"), UNKNOWN, 5000 * MS), button(Y));
        assert!(!k.driving);
        // On foot F is just F.
        k.pad(&keys(&[]), UNKNOWN, 5008 * MS);
        k.pad(&keys(b"F"), UNKNOWN, 6000 * MS);
        assert!(!k.driving);
    }

    #[test]
    fn a_measured_context_wins_and_caps_lock_is_no_switch_then() {
        let mut k = kbm();
        // Driving by hand, then the runtime starts to tell: its word counts.
        k.pad(&keys(&[VK_CAPITAL]), UNKNOWN, 0);
        k.pad(&keys(&[]), UNKNOWN, 8 * MS);
        assert!(k.driving);
        k.pad(&keys(&[]), FOOT, 16 * MS);
        assert!(!k.driving);
        // Caps Lock (GTA V's special ability, pressed out of habit) does nothing on foot: W stays the stick.
        k.pad(&keys(&[VK_CAPITAL]), FOOT, 500 * MS);
        assert!(!k.driving);
        assert_eq!(k.pad(&keys(&[VK_CAPITAL, b'W']), FOOT, 600 * MS), PadState { left_y: 1.0, ..Default::default() });
        k.pad(&keys(&[]), FOOT, 700 * MS);
        // Nor in a vehicle, and F is just the Y button there.
        k.pad(&keys(&[]), CAR, 1000 * MS);
        assert!(k.driving);
        k.pad(&keys(&[VK_CAPITAL]), CAR, 2000 * MS);
        k.pad(&keys(b"F"), CAR, 2100 * MS);
        assert!(k.driving);
        k.pad(&keys(&[]), CAR, 2200 * MS);
        // The context is lost (nobody tells any more): on foot, not the driving by hand of before.
        k.pad(&keys(&[]), UNKNOWN, 3000 * MS);
        k.pad(&keys(&[]), UNKNOWN, 3100 * MS);
        assert!(!k.driving);
        // And Caps Lock is the switch again.
        k.pad(&keys(&[VK_CAPITAL]), UNKNOWN, 4000 * MS);
        assert!(k.driving);
    }

    #[test]
    fn a_context_nobody_renews_is_unknown() {
        let shared = Shared::new();
        assert_eq!(shared.get(0), UNKNOWN);
        assert_eq!(shared.get(10_000 * MS), UNKNOWN);
        shared.set(CAR, 1000 * MS);
        assert_eq!(shared.get(1000 * MS), CAR);
        assert_eq!(shared.get(1500 * MS), CAR);
        assert_eq!(shared.get(1501 * MS), UNKNOWN);
        shared.set(FOOT, 1600 * MS);
        assert_eq!(shared.get(1700 * MS), FOOT);
        shared.set(UNKNOWN, 1800 * MS);
        assert_eq!(shared.get(1800 * MS), UNKNOWN);
        // A reader whose clock is behind the writer's does not go wrong.
        shared.set(CAR, 5000 * MS);
        assert_eq!(shared.get(4000 * MS), CAR);
        // The stand-in pad lets go of a known context only after 100 ms of unknown, and then as on any change.
        let mut k = kbm();
        k.pad(&keys(&[]), CAR, 0);
        assert_eq!(k.pad(&keys(b"W"), CAR, 1000 * MS), PadState { right_trigger: 1.0, ..Default::default() });
        assert_eq!(k.pad(&keys(b"W"), UNKNOWN, 1010 * MS), PadState { right_trigger: 1.0, ..Default::default() });
        assert_eq!(k.pad(&keys(b"W"), UNKNOWN, 1100 * MS), PadState { right_trigger: 1.0, ..Default::default() });
        // Known again in time: nothing happened.
        assert_eq!(k.pad(&keys(b"W"), CAR, 1105 * MS), PadState { right_trigger: 1.0, ..Default::default() });
        assert_eq!(k.pad(&keys(b"W"), UNKNOWN, 2000 * MS), PadState { right_trigger: 1.0, ..Default::default() });
        assert_eq!(k.pad(&keys(b"W"), UNKNOWN, 2100 * MS), PadState::default());
        assert!(!k.driving);
    }

    #[test]
    fn the_switches_read() {
        assert_eq!(Config::parse(None, None, None), Config::default());
        assert_eq!(Config::default().layout, Layout::GtaV);
        assert_eq!(Config::default().drive, Drive::Auto);
        assert_eq!(Config::parse(Some("classic"), None, None).layout, Layout::Classic);
        assert_eq!(Config::parse(Some(" Classic "), None, None).layout, Layout::Classic);
        assert_eq!(Config::parse(Some("gta5"), None, None).layout, Layout::GtaV);
        assert_eq!(Config::parse(None, Some("on"), None).drive, Drive::On);
        assert_eq!(Config::parse(None, Some("OFF"), None).drive, Drive::Off);
        assert_eq!(Config::parse(None, Some("auto"), None).drive, Drive::Auto);
        assert_eq!(Config::parse(None, Some("what"), None).drive, Drive::Auto);
        assert_eq!(Config::parse(None, None, Some("0")).settle, 0);
        assert_eq!(Config::parse(None, None, Some("250")).settle, 250 * MS);
        assert_eq!(Config::parse(None, None, Some("99999")).settle, 3000 * MS);
        assert_eq!(Config::parse(None, None, Some("soon")).settle, 400 * MS);
    }

    #[test]
    fn the_forced_tables_and_the_classic_one() {
        // Forced on: driving whatever is measured, and Caps Lock is no switch.
        let mut k = Kbm::new(Config { drive: Drive::On, ..Config::default() });
        k.pad(&keys(&[]), FOOT, 0);
        assert_eq!(k.pad(&keys(b"W"), FOOT, 1000 * MS), PadState { right_trigger: 1.0, ..Default::default() });
        k.pad(&keys(&[VK_CAPITAL]), UNKNOWN, 2000 * MS);
        assert!(k.driving);
        // Forced off.
        let mut k = Kbm::new(Config { drive: Drive::Off, ..Config::default() });
        assert_eq!(k.pad(&keys(b"W"), CAR, 0), PadState { left_y: 1.0, ..Default::default() });
        k.pad(&keys(&[b'W', VK_CAPITAL]), CAR, 1000 * MS);
        assert!(!k.driving);
        // Classic: the table of before, whatever the context.
        let mut k = Kbm::new(Config { layout: Layout::Classic, ..Config::default() });
        for context in [UNKNOWN, FOOT, CAR] {
            let held = keys(&[b'W', b'V', b'Q', VK_MOUSE_RIGHT, VK_CAPITAL]);
            assert_eq!(k.pad(&held, context, 0), super::super::fallback(&held));
            assert_eq!(
                k.pad(&held, context, 0),
                PadState {
                    buttons: LEFT_SHOULDER,
                    left_y: 1.0,
                    left_trigger: 1.0,
                    right_trigger: 1.0,
                    ..Default::default()
                }
            );
        }
    }

    #[test]
    fn scripted_keys_press_the_on_foot_buttons() {
        assert_eq!(scripted_button(VK_RETURN), Some(A));
        assert_eq!(scripted_button(VK_ESCAPE), Some(MENU));
        assert_eq!(scripted_button(VK_BACK), Some(B));
        assert_eq!(scripted_button(VK_UP), Some(UP));
        assert_eq!(scripted_button(b'F'), Some(Y));
        // A stick or a trigger is no button; an unbound key is none.
        assert_eq!(scripted_button(b'W'), None);
        assert_eq!(scripted_button(VK_MOUSE_LEFT), None);
        assert_eq!(scripted_button(b'V'), None);
    }

    fn pad_with(rebinds: &Rebinds, driving: bool, held: &[u8]) -> PadState {
        let t = build(rebinds);
        let mut pad = PadState::default();
        for &(key, to) in t.shared.iter().chain(if driving { &t.vehicle } else { &t.foot }) {
            if held.contains(&key) {
                match to {
                    To::Button(bit) => pad.buttons |= bit,
                    To::RightTrigger => pad.right_trigger = 1.0,
                    To::LeftTrigger => pad.left_trigger = 1.0,
                    To::LeftY(p) => pad.left_y += p,
                    To::LeftX(p) => pad.left_x += p,
                    To::RightX(p) => pad.right_x += p,
                    To::RightY(p) => pad.right_y += p,
                }
            }
        }
        pad
    }

    #[test]
    fn no_file_leaves_the_default_layout() {
        for driving in [false, true] {
            let all: Vec<&Bind> = table(driving).collect();
            let built = build(&Rebinds::default());
            let from_built: Vec<&Bind> =
                built.shared.iter().chain(if driving { &built.vehicle } else { &built.foot }).collect();
            assert_eq!(all, from_built);
        }
        // A few of GTA V's keys, as before.
        assert_eq!(pad_with(&Rebinds::default(), false, &[VK_SPACE]).buttons, A);
        assert_eq!(pad_with(&Rebinds::default(), true, &[b'W']).right_trigger, 1.0);
        assert_eq!(pad_with(&Rebinds::default(), false, &[b'W']).left_y, 1.0);
    }

    #[test]
    fn key_names_read() {
        assert_eq!(key_named("w"), Some(b'W'));
        assert_eq!(key_named(" 7 "), Some(b'7'));
        assert_eq!(key_named("F5"), Some(0x74));
        assert_eq!(key_named("f12"), Some(0x7B));
        assert_eq!(key_named("F13"), None);
        assert_eq!(key_named("Num4"), Some(VK_NUMPAD4));
        assert_eq!(key_named("Space"), Some(VK_SPACE));
        assert_eq!(key_named("LShift"), Some(VK_LSHIFT));
        assert_eq!(key_named("MouseLeft"), Some(VK_MOUSE_LEFT));
        assert_eq!(key_named("vk:0x41"), Some(b'A'));
        assert_eq!(key_named("vk:65"), Some(b'A'));
        assert_eq!(key_named("vk:0"), None);
        assert_eq!(key_named("banana"), None);
    }

    #[test]
    fn a_rebinding_replaces_the_actions_keys_only() {
        let r = parse_rebinds("# mine\njump = V\n\nshoot = F, MouseLeft\n");
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        // V jumps now, Space no longer does.
        assert_eq!(pad_with(&r, false, &[b'V']).buttons, A);
        assert_eq!(pad_with(&r, false, &[VK_SPACE]).buttons, 0);
        // F shoots on foot as well as the mouse; the rest of the layout is as it was.
        assert_eq!(pad_with(&r, false, &[b'F']).right_trigger, 1.0);
        assert_eq!(pad_with(&r, false, &[b'W']).left_y, 1.0);
        // The other action that also presses A (accept) is untouched.
        assert_eq!(pad_with(&r, false, &[VK_RETURN]).buttons, A);
    }

    #[test]
    fn rebinding_a_vehicle_action_leaves_the_foot_one_alone() {
        let r = parse_rebinds("accelerate = Up\nshoot = none\n");
        assert_eq!(pad_with(&r, true, &[VK_UP]).right_trigger, 1.0);
        assert_eq!(pad_with(&r, true, &[b'W']).right_trigger, 0.0);
        // On foot W still walks, and with `none` the mouse no longer shoots.
        assert_eq!(pad_with(&r, false, &[b'W']).left_y, 1.0);
        assert_eq!(pad_with(&r, false, &[VK_MOUSE_LEFT]).right_trigger, 0.0);
    }

    #[test]
    fn bad_lines_are_skipped_and_reported_and_good_ones_still_count() {
        let r = parse_rebinds("jump = Space\nfly = Q\nreload = Banana\nnonsense\nmap = N\n\u{feff}");
        assert_eq!(r.set.len(), 2, "{:?}", r.set);
        assert_eq!(r.problems.len(), 3, "{:?}", r.problems);
        assert!(r.problems[0].contains("fly"));
        assert!(r.problems[1].contains("Banana") || r.problems[1].contains("banana"));
        assert!(r.problems[2].contains("no '='"));
    }

    #[test]
    fn names_are_forgiving_about_case_and_spaces() {
        let r = parse_rebinds("Move Forward = I\nLOOK-BEHIND = B\nlook up = I");
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        assert_eq!(r.set.len(), 3);
        // I walks and looks up once both are bound to it.
        let pad = pad_with(&r, false, &[b'I']);
        assert_eq!((pad.left_y, pad.right_y), (1.0, 1.0));
        // The unbound-by-default actions can be bound.
        assert_eq!(pad_with(&parse_rebinds("button_y = N"), false, &[b'N']).buttons, Y);
    }

    #[test]
    fn every_action_name_is_unique() {
        for (i, a) in ACTIONS.iter().enumerate() {
            assert!(ACTIONS[i + 1..].iter().all(|b| b.name != a.name), "{} twice", a.name);
        }
    }
}
