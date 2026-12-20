#!/usr/bin/env python3
"""The launcher of BTA: the settings, the command lines and the lists behind it, and an older window.

Launcher.bat runs this file, which opens the launcher's page (launcher/serve.py, launcher/index.html). `--window` opens
the older Tkinter window instead. Both use the functions here.

The window's pages: Play (the PLAY button, the launcher's output and the state), Settings (game and data folders, the switches of
scripts/play-d3d12.ps1), Mods (the enabled switches of mods/*/mod.json), Tools (fetch NVIDIA's DLSS files, rebuild the
runtime, open folders) and About. Settings are kept in a JSON file under the user's config folder
(%APPDATA%\\Leonida\\launcher.json, ~/.config/leonida/launcher.json).

Standard library only (Tkinter for the window). It is Leonida's own design: no artwork of the game, no company logos;
the hero picture is the newest screenshot the user has made, read at run time, else a generated gradient.

    python -I tools/leonida_launcher.py           (Windows: Launcher.bat; switches of launcher/serve.py pass through)
    python -I tools/leonida_launcher.py --window  (the older window)
    python3 tools/leonida_launcher.py             (Linux)

The pure parts (settings, the command line, the mod list) have no Tkinter in them and are tested without a display
(tests/test_leonida_launcher.py).
"""
from __future__ import annotations

import ctypes
import importlib.util
import json
import os
import queue
import re
import runpy
import shutil
import signal
import subprocess
import sys
import threading
import time

EXPECTED_EXE = "game_scarlett_master.exe"
WINDOWS = os.name == "nt"
REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# Switches of scripts/play-d3d12.ps1 that the Settings page offers, with the value they have by default.
RESOLUTIONS = ("", "2160", "1440", "1080", "720", "540", "480")
DLSS_MODES = ("", "quality", "balanced", "performance", "ultra")
FRAME_GEN = (0, -1, 2, 3, 4, 5, 6)   # 0 = the script's own choice (2x where the card can), -1 = off
PRESENT_SCALES = ("", "fit", "stretch")
BACKDROPS = ("", "picture")
# The Tools buttons that fetch a maker's own files, and the script in d3d12/ each one runs.
FETCH = {"get_dlss": "Get-NVIDIA-DLSS.cmd", "get_dlssg": "Get-DLSS-FrameGen-RTX20-30.cmd", "get_fsr": "Get-AMD-FSR.cmd"}
ASPECT = re.compile(r"^(auto|\d+(\.\d+)?([:x/]\d+(\.\d+)?)?)$")   # the script's own pattern for -Aspect
ADAPTER = re.compile(r"^[\w #.()+-]{0,64}$")                         # part of a card's name, or #<index>
DEFAULTS: dict = {
    "game_dir": "",
    "data_dir": "",
    "mods_dir": "",
    "dlss": True,            # off = -NoDlss
    "ray_tracing": False,    # -RayTracing
    "real_gpu_time": False,  # -RealGpuTime
    "smooth_motion": False,  # -SmoothMotion
    "precompile": True,      # off = -NoPrecompile
    "series_x": False,       # -SeriesX
    "quality": False,        # -Quality
    "resolution": "",        # -Resolution <height>, empty = the default path
    "capture": False,        # -Capture
    "log": False,            # -Log
    "addons": False,         # -Addons: Ultimate Edition extras answered owned
    "series_s": False,       # -SeriesS (the script's default is Series X)
    "dlss_mode": "",         # -Dlss <mode>, empty = the profile's own path
    "frame_gen": 0,          # -FrameGen <n>; 0 = the script's own choice (2x), -1 = -NoFrameGen
    "aspect": "",            # -Aspect <shape>, empty = 16:9
    "present_scale": "",     # -PresentScale, with -Aspect; empty = the script's default (fit)
    "adapter": "",           # -Adapter <part of the card's name, or #index>
    "backdrop": "",          # behind the page: "" = the drawn sunset, "picture" = the game's key art, fetched once
    "background": "",        # a picture of the player's own behind the page, before either of those
}
# The options with a fixed set of values, and the others whose text has to match a pattern.
CHOICES: dict = {"resolution": RESOLUTIONS, "dlss_mode": DLSS_MODES, "frame_gen": FRAME_GEN,
                 "present_scale": PRESENT_SCALES, "backdrop": BACKDROPS}
PATTERNS: dict = {"aspect": ASPECT, "adapter": ADAPTER}


# ---------------------------------------------------------------- presets

# The ready choices of the Play page. `set` is laid over the settings; every other option stays as the player has it.
# Named levels picked by PC are the idea of Leila (dev.tshado.leila v2.0.0, GPL-3.0-or-later). What differs is the console
# profile and the height, which were seen to count. The game's own settings.xml is left alone: with grass 0, draw distance
# 0.2 and the softest surfaces in it the game drew the same picture at the same speed (9 Dec 2026, docs/launcher.md).
# No preset uses a -Dlss mode: on Series X the world is not lit with one.
_SAME = {"dlss": True, "dlss_mode": "", "frame_gen": 0, "ray_tracing": False, "quality": False, "smooth_motion": False}
_TWICE = "Two frames shown for each one the game draws"
PRESETS = (
    {"id": "low", "name": "Low", "gives": "The fastest, and uses the least memory.", "changes": [
        "Series S picture: 720 lines, taken to 1080 (by DLSS on RTX cards, stretched on others)",
        "About 2 more frames a second than Medium while moving",
        "Needs about 2 GB less RAM and 1 GB less on the graphics card than Medium", _TWICE],
     "set": {"series_s": True, "series_x": False, "resolution": "", **_SAME}},
    {"id": "medium", "name": "Medium", "gives": "Series X, as the console plays it.", "changes": [
        "Series X picture: 720 to 1440 lines, the game picks by how busy the card is",
        "Sharper than Low", _TWICE],
     "set": {"series_s": False, "series_x": True, "resolution": "", **_SAME}},
    {"id": "high", "name": "High", "gives": "Series X at its sharpest.", "changes": [
        "Series X picture, always 1440 lines",
        "Sharper than Medium when a lot is going on, and more work for the card",
        "Needs about 2 GB more on the graphics card than Medium", _TWICE],
     "set": {"series_s": False, "series_x": True, "resolution": "1440", **_SAME}},
)


def processor() -> dict:
    """{name, threads} of this PC's processor: the name Windows keeps for it ("" where it is not read), and the threads
    the system runs at once."""
    name = ""
    if WINDOWS:
        import winreg
        try:
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as key:
                name = str(winreg.QueryValueEx(key, "ProcessorNameString")[0]).strip()
        except OSError:
            name = ""
    return {"name": re.sub(r"\s+", " ", name), "threads": os.cpu_count() or 0}


def processor_tier(cpu: dict | None) -> str:
    """"slow", "mid" or "strong" by a rule of thumb (19 Dec 2026): on a PC like a Ryzen 7 1700X the game's own
    processor work sets the pace (RAS WATCH, 14-15 Dec), so 8 threads or fewer, Ryzen 1000 and 2000, and Intel Core
    to the 8th generation count as slow; 12 threads or more of a later one as strong. "" when nothing was read."""
    if not cpu or not (cpu.get("name") or cpu.get("threads")):
        return ""
    name, threads = cpu.get("name", "").upper(), cpu.get("threads") or 0
    old = bool(re.search(r"RYZEN \d+ (PRO )?[12]\d{3}", name) or re.search(r"\bI[3579]-[2-8]\d{3}", name)
               or re.search(r"\bI[3579]-[2-9]\d{2}\b", name))
    if old or (threads and threads <= 8):
        return "slow"
    return "strong" if threads >= 12 else "mid"


def suggest_preset(cards: list[dict], ram_gb: float | None, adapter: str = "", cpu: dict | None = None,
                   commit_gb: float | None = None) -> dict:
    """{id, why, warn, ray_tracing, frames} for this PC: cards as graphics_cards() gives them, cpu as processor() does. A
    rule of thumb after README.md's table of what to expect (the game wants about 14 GB of card memory, and more further
    in) and two PCs measured (an RTX 3090 with a 16-thread processor; a Ryzen 7 1700X with an RTX 3070), not a
    measurement of this one. commit_gb is what Windows can hand out in all, RAM and page file (commit_limit_gb)."""
    chosen = [c for c in cards if adapter and adapter.lower() in c["name"].lower()] or cards
    tier = processor_tier(cpu)
    cpu_text = ""
    if cpu and cpu.get("name"):
        cpu_text = f"{cpu['name']} ({cpu.get('threads') or '?'} threads)"
    if not chosen or not max(c["memory_gb"] or 0 for c in chosen):
        return {"id": "low", "why": "The graphics card could not be read, so this is the careful choice.", "warn": "",
                "ray_tracing": False, "frames": ""}
    card = max(chosen, key=lambda c: c["memory_gb"] or 0)
    memory = card["memory_gb"]
    ram = ram_gb or 0
    parts = [p for p in (cpu_text, f"{card['name']}, {memory:.0f} GB", f"{ram_gb:.0f} GB of RAM" if ram_gb else "") if p]
    pc = ", ".join(parts)
    # A card or a PC reports a little under its nominal size. High is never suggested: it costs a fifth of the frames.
    pick = "medium" if memory >= 9.5 and ram >= 22 else "low"
    notes = []
    if tier == "slow":
        # On such a processor the game's own work holds the frame: the lighter profile is the one that helps.
        pick = "low"
        notes.append("Your processor sets the pace here: lower picture settings add little"
                     + (", frame generation helps most." if card_kind(chosen) in ("rtx", "rtx-old") else "."))
    warn = ""
    if memory < 9.5 or (ram_gb and ram_gb < 17):
        warn = ("This PC is under what the game needs to run well: 10 GB or more on the graphics card and more than "
                "16 GB of RAM. It may start, but expect it to be slow.")
    # Hitches on a tester's PC (17 Dec 2026, 32 GB of RAM) came with 4-6 GB left to hand out: the game holds about
    # 26 GB, so RAM and page file together under ~40 GB leave it short. A page file Windows grows fixes that.
    if commit_gb and commit_gb < COMMIT_WANTED_GB:
        notes.append(f"Windows can hand out {commit_gb:.0f} GB in all (RAM and page file), under the {COMMIT_WANTED_GB:.0f} GB the game "
                     "is happy with: expect hitches. Let Windows manage the page file size (System, About, Advanced system "
                     "settings, Performance, Virtual memory), and close browsers and other big apps while playing.")
    # Ray tracing: an RTX 30 or newer with room for it, and a processor that keeps up (it costs processor time too).
    rtx_new = bool(re.search(r"RTX\s*[3-9]0\d\d", card["name"].upper()))
    rt = rtx_new and memory >= 11.5 and ram >= 22 and tier == "strong"
    if rt:
        notes.append("Ray tracing should run well here: turn it on in Settings if you want it.")
    elif rtx_new:
        notes.append("Ray tracing is left off: it needs " + ("a faster processor" if tier != "strong" else "12 GB or more on the card and 24 GB of RAM") + " to run well.")
    kind = card_kind([card])
    frames = {"rtx": "Frame generation: built into your card's DLSS.", "rtx-old": "Frame generation: the DLSS mod for RTX 20 and 30 cards.",
              "other": "Frame generation needs an RTX card: on this one the game shows the frames it draws."}.get(kind, "")
    why = pc + ("." if pc else "") + ("" if not notes else " " + " ".join(notes))
    return {"id": pick, "why": why, "warn": warn, "ray_tracing": rt, "frames": frames}


COMMIT_WANTED_GB = 40.0


def commit_limit_gb() -> float | None:
    """What Windows can hand out in all, RAM and page file, in GB (the commit limit); None where it is not read."""
    if not WINDOWS:
        return None

    class Status(ctypes.Structure):
        _fields_ = [("length", ctypes.c_ulong), ("load", ctypes.c_ulong)] + [(f"f{i}", ctypes.c_ulonglong) for i in range(7)]
    status = Status()
    status.length = ctypes.sizeof(Status)
    if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
        return None
    return status.f2 / 2**30


def memory_gb() -> float | None:
    """This PC's RAM in GB; None where it is not read (not Windows)."""
    if not WINDOWS:
        return None

    class Status(ctypes.Structure):
        _fields_ = [("length", ctypes.c_ulong), ("load", ctypes.c_ulong)] + [(f"f{i}", ctypes.c_ulonglong) for i in range(7)]
    status = Status()
    status.length = ctypes.sizeof(Status)
    if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
        return None
    return status.f0 / 2**30


def graphics_cards() -> list[dict]:
    """[{name, memory_gb}] of the cards Windows has in use, from the display list and the driver's registry key (WMI's
    number stops at 4 GB). memory_gb is None when the driver does not say."""
    if not WINDOWS:
        return []
    import winreg

    class Device(ctypes.Structure):
        _fields_ = [("cb", ctypes.c_ulong), ("device", ctypes.c_wchar * 32), ("name", ctypes.c_wchar * 128),
                    ("flags", ctypes.c_ulong), ("id", ctypes.c_wchar * 128), ("key", ctypes.c_wchar * 128)]
    cards: dict = {}
    for index in range(64):
        device = Device()
        device.cb = ctypes.sizeof(Device)
        if not ctypes.windll.user32.EnumDisplayDevicesW(None, index, ctypes.byref(device), 0):
            break
        if device.name in cards or not device.id.startswith("PCI"):    # one entry per output; virtual screens are not PCI
            continue
        memory = None
        path = re.sub(r"^\\Registry\\Machine\\", "", device.key, flags=re.I)
        try:
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, path) as key:
                value = winreg.QueryValueEx(key, "HardwareInformation.qwMemorySize")[0]
                memory = (int.from_bytes(value, "little") if isinstance(value, bytes) else int(value)) / 2**30
        except (OSError, TypeError, ValueError):
            pass
        cards[device.name] = {"name": device.name, "memory_gb": memory}
    return list(cards.values())


def card_kind(cards: list[dict]) -> str:
    """Which maker's files frame generation needs here: "rtx" (40 and 50: built in), "rtx-old" (20 and 30: a mod),
    "other", or "" when no card could be read."""
    names = " ".join(c["name"].upper() for c in cards)
    if re.search(r"RTX\s*[2-3]0\d\d", names):
        return "rtx-old"
    if "RTX" in names:
        return "rtx"
    return "other" if cards else ""


# ---------------------------------------------------------------- settings

def config_dir() -> str:
    if WINDOWS:
        base = os.environ.get("APPDATA") or os.path.join(os.path.expanduser("~"), "AppData", "Roaming")
    else:
        base = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    return os.path.join(base, "Leonida")


def config_path() -> str:
    return os.path.join(config_dir(), "launcher.json")


def normalise(data: object) -> dict:
    """The defaults with every valid value of `data` laid over them; anything of the wrong type is dropped."""
    settings = dict(DEFAULTS)
    if not isinstance(data, dict):
        return settings
    for key, default in DEFAULTS.items():
        value = data.get(key, default)
        if key in CHOICES:   # the type is checked too: False == 0 would pass for frame_gen
            settings[key] = value if type(value) is type(default) and value in CHOICES[key] else default
        elif isinstance(default, bool):
            settings[key] = value if isinstance(value, bool) else default
        elif key in PATTERNS:
            settings[key] = value.strip() if isinstance(value, str) and PATTERNS[key].match(value.strip()) else default
        else:
            settings[key] = value if isinstance(value, str) else default
    if settings["series_s"]:
        settings["series_x"] = False
    return settings


def load_settings(path: str | None = None) -> dict:
    try:
        with open(path or config_path(), encoding="utf-8") as f:
            return normalise(json.load(f))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError):
        return normalise(None)


def save_settings(settings: dict, path: str | None = None) -> None:
    path = path or config_path()
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(normalise(settings), f, indent=2, ensure_ascii=False)
        f.write("\n")


def game_exe_present(folder: str) -> bool:
    return bool(folder) and os.path.isfile(os.path.join(folder, EXPECTED_EXE))


def mods_dir_of(settings: dict) -> str:
    return settings.get("mods_dir") or os.path.join(REPO, "mods")


# ---------------------------------------------------------------- the command line

def switch_args(settings: dict) -> list[str]:
    """The PowerShell switches the options stand for (scripts/play-d3d12.ps1)."""
    args: list[str] = []
    if settings["series_s"]:
        args.append("-SeriesS")
    if not settings["dlss"]:
        args.append("-NoDlss")
    elif settings["dlss_mode"]:
        args += ["-Dlss", settings["dlss_mode"]]
    if settings["frame_gen"] < 0:
        args.append("-NoFrameGen")
    elif settings["frame_gen"]:
        args += ["-FrameGen", str(settings["frame_gen"])]
    if settings["ray_tracing"]:
        args.append("-RayTracing")
    if settings["real_gpu_time"]:
        args.append("-RealGpuTime")
    if settings["smooth_motion"]:
        args.append("-SmoothMotion")
    if not settings["precompile"]:
        args.append("-NoPrecompile")
    if settings["series_x"] and not settings["series_s"]:
        args.append("-SeriesX")
    if settings["quality"]:
        args.append("-Quality")
    if settings["resolution"] and not (settings["dlss"] and settings["dlss_mode"]):
        args += ["-Resolution", settings["resolution"]]   # the script wants it left out with a DLSS mode
    if settings["aspect"]:
        args += ["-Aspect", settings["aspect"]]
        if settings["present_scale"]:
            args += ["-PresentScale", settings["present_scale"]]
    if settings["adapter"]:
        args += ["-Adapter", settings["adapter"]]
    if settings["capture"]:
        args.append("-Capture")
    if settings["log"]:
        args.append("-Log")
    if settings["addons"]:
        args.append("-Addons")
    return args


def play_command(settings: dict, repo: str = REPO, windows: bool = WINDOWS) -> list[str]:
    """The command PLAY runs. Raises ValueError when the game folder is not set."""
    game = settings["game_dir"].strip()
    if not game:
        raise ValueError("Choose the game folder in Settings first.")
    if windows:
        command = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                   os.path.join(repo, "scripts", "play-d3d12.ps1"), "-Game", game]
        if settings["data_dir"].strip():
            command += ["-Data", settings["data_dir"].strip()]
        return command + switch_args(settings)
    # scripts/play-linux.sh takes the executable and --series-x; the other options are Windows launcher switches.
    command = ["sh", os.path.join(repo, "scripts", "play-linux.sh"), os.path.join(game, EXPECTED_EXE)]
    if settings["series_x"]:
        command.append("--series-x")
    return command


def ps_text(args: list[str]) -> str:
    """Switches and their values as PowerShell text: the values in single quotes."""
    return " ".join(a if re.fullmatch(r"-[A-Za-z]+", a) else "'" + a.replace("'", "''") + "'" for a in args)


def start_command(settings: dict, start: str = "continue", checkpoint: str = "", repo: str = REPO,
                  windows: bool = WINDOWS, build: bool = True) -> list[str]:
    """What PLAY runs: on Windows bta_play.py, as the guided menu does (it copies the saves into the checkpoint
    library, sets where the story starts, brings the build up to date, shows the progress window and starts
    play-d3d12.ps1 with the same options play_command gives). `start` is continue, new or checkpoint."""
    if start not in ("continue", "new", "checkpoint") or (start == "checkpoint") != bool(checkpoint):
        raise ValueError("That is not a place to start from.")
    if not windows:
        if start != "continue":
            raise ValueError("On Linux the launcher can only continue from the latest save.")
        return play_command(settings, repo=repo, windows=False)
    play_command(settings, repo=repo, windows=True)   # the same refusals
    # -X utf8: what the scripts print is passed on as UTF-8 (python -I ignores PYTHONIOENCODING)
    command = [sys.executable, "-I", "-X", "utf8", "-u", os.path.join(repo, "bta_play.py"),
               "--game", settings["game_dir"].strip()]
    if not settings["series_s"]:
        command.append("--series-x")
    if settings["log"]:
        command.append("--log")
    if settings["data_dir"].strip():
        command += ["--data", settings["data_dir"].strip()]
    if not build:
        command.append("--no-build")
    rest = [a for a in switch_args(settings) if a not in ("-SeriesS", "-SeriesX", "-Log")]   # bta_play.py writes these
    if rest:
        command.append("--play-args=" + ps_text(rest))   # with "=": the text starts with a dash
    if start == "new":
        command.append("--new-game")
    elif start == "checkpoint":
        command.append("--checkpoint=" + checkpoint)
    return command


def tool_command(name: str, repo: str = REPO, windows: bool = WINDOWS) -> list[str]:
    """The command of a Tools button: one of FETCH, `update` or `build`. All but `update` are Windows scripts."""
    if name == "update":   # 20 Dec 2026: bta_update.py, fast-forward only
        return [sys.executable, "-I", "-X", "utf8", "-u", os.path.join(repo, "bta_update.py"), "--keep-local"]   # mod toggles edit mod.json
    if not windows:
        raise ValueError("This tool is a Windows script; on Linux see docs/linux.md.")
    runtime = os.path.join(repo, "d3d12")
    if name in FETCH:
        return ["cmd", "/c", os.path.join(runtime, FETCH[name])]
    if name == "build":
        return ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                os.path.join(runtime, "scripts", "build-nvidia.ps1")]
    raise ValueError(f"unknown tool {name}")


def state_for_line(state: str, line: str) -> str:
    """The state shown after a line of output (a heuristic over the scripts' own messages)."""
    text = line.strip()
    stage = re.match(r"@@stage (\S+) (.+)", text)   # the scripts' own marks, which bta_play.py reads too
    if stage:
        return "Running" if stage.group(1) == "starting" else stage.group(2)
    if "Building the layer" in text or text.startswith("Compiling "):
        return "Building the runtime"
    if "Precompiling" in text:
        return "Preparing shaders"
    if state == "Preparing shaders" and text and not line.startswith(" "):
        return "Running"
    if re.match(r"Series [SX], ", text):
        return "Running" if state != "Starting" else state
    return state


# ---------------------------------------------------------------- key bindings

# (name in keys.ini, where it counts, what it does, default keys): the same list as the game's `ACTIONS`
KEY_ACTIONS = (
    ("move_forward", "on foot", "Walk forward", "W"), ("move_back", "on foot", "Walk back", "S"),
    ("move_left", "always", "Move / steer left", "A"), ("move_right", "always", "Move / steer right", "D"),
    ("jump", "always", "Jump, handbrake", "Space"), ("sprint", "on foot", "Sprint", "LShift"),
    ("crouch", "on foot", "Crouch", "LCtrl"), ("cover", "on foot", "Cover", "Q"),
    ("shoot", "on foot", "Shoot", "MouseLeft"), ("aim", "on foot", "Aim", "MouseRight"),
    ("interact", "on foot", "Interact", "E"), ("reload", "always", "Reload", "R"),
    ("enter_exit", "always", "Enter / leave a vehicle", "F"), ("weapon_wheel", "always", "Weapon wheel", "Tab"),
    ("look_behind", "always", "Look behind", "C"), ("pause", "always", "Pause", "Esc, P"),
    ("map", "always", "Map", "M"), ("phone", "always", "Phone", "Up"),
    ("hud_objective", "always", "HUD and objective", "Down, Z"), ("radio_menu", "always", "Radio menu", "Left"),
    ("partner_menu", "always", "Partner menu", "Right"), ("accept", "always", "Accept", "Enter"),
    ("back", "always", "Back", "Backspace"), ("button_y", "always", "Y button", "none"),
    ("look_up", "always", "Look up", "none"), ("look_down", "always", "Look down", "none"),
    ("look_left", "always", "Look left", "none"), ("look_right", "always", "Look right", "none"),
    ("accelerate", "vehicle", "Accelerate", "W"), ("brake_reverse", "vehicle", "Brake, reverse", "S"),
    ("lean_forward", "vehicle", "Lean / nose forward", "LShift, Num8"),
    ("lean_back", "vehicle", "Lean / nose back", "LCtrl, Num5"),
    ("roll_left", "vehicle", "Roll left", "Num4"), ("roll_right", "vehicle", "Roll right", "Num6"),
    ("horn", "vehicle", "Horn", "E"), ("vehicle_shoot", "vehicle", "Shoot from a vehicle", "MouseLeft"),
    ("duck_lights", "vehicle", "Duck, headlights", "X, H"), ("radio_wheel", "vehicle", "Radio wheel", "Q"),
)


def keys_ini_path() -> str:
    return os.path.join(local_data_dir(), "BananaTheftAuto", "keys.ini")


def read_keys(path: str | None = None) -> dict:
    """The player's bindings as {action: "Key, Key"}; only what differs from the defaults is in the file."""
    out: dict = {}
    try:
        with open(path or keys_ini_path(), encoding="utf-8-sig") as handle:
            for line in handle:
                line = line.strip()
                if not line or line[0] in "#;[" or "=" not in line:
                    continue
                name, keys = line.split("=", 1)
                out[name.strip().lower().replace(" ", "_").replace("-", "_")] = keys.strip()
    except OSError:
        pass
    return out


def write_keys(bindings: dict, path: str | None = None) -> None:
    """Writes `bindings` ({action: "Key, Key"}), only the actions that differ from the defaults."""
    defaults = {name: keys for name, _where, _what, keys in KEY_ACTIONS}
    lines = ["# BTA key bindings. One action per line: name = Key, Key",
             "# Keys: A-Z, 0-9, F1-F12, Space, Tab, Enter, Esc, Backspace, Up, Down, Left, Right, LShift, LCtrl,",
             "# Num0-Num9, MouseLeft, MouseRight, or vk:0x41. Use none to unbind an action."]
    for name, keys in bindings.items():
        if name in defaults and keys.strip().lower() != defaults[name].lower():
            lines.append(f"{name} = {keys.strip()}")
    target = path or keys_ini_path()
    os.makedirs(os.path.dirname(target), exist_ok=True)
    with open(target, "w", encoding="utf-8", newline="\n") as handle:
        handle.write("\n".join(lines) + "\n")


# ---------------------------------------------------------------- folders

def local_data_dir() -> str:
    if WINDOWS:
        return os.environ.get("LOCALAPPDATA") or os.path.join(os.path.expanduser("~"), "AppData", "Local")
    return os.environ.get("XDG_DATA_HOME") or os.path.join(os.path.expanduser("~"), ".local", "share")


def logs_dir() -> str:
    """Where bta_play.py and play-nvidia.ps1 -Log write (until 1 Dec 2026 it was Leonida\\logs)."""
    return os.path.join(local_data_dir(), "BananaTheftAuto", "logs")


# 20 Dec 2026: what a player is told when the game stops by itself (the launcher's log, and the Play page's state).
CRASH_CODES = {0xC0000005: "a memory access the game was not allowed", 0xC0000094: "a division by zero in the game",
               0xC0000409: "the game stopped itself (a check failed)", 0xC00000FD: "the game ran out of stack",
               0xC0000017: "the PC ran out of memory", 0x887A0005: "the graphics card was removed or its driver reset",
               0x887A0006: "the graphics card stopped answering"}


def crash_note(code: int) -> list[str]:
    """Lines for the launcher's log when the game ended with `code` (not 0, not a Stop): what it means where it is
    known, and what to send."""
    unsigned = code & 0xFFFFFFFF
    known = CRASH_CODES.get(unsigned)
    lines = [f"The game stopped by itself (code 0x{unsigned:08X}" + (f": {known})." if known else ").")]
    if unsigned == 0xC0000017:
        lines.append("Close other programs, and let Windows manage the page file size (System > About > Advanced system settings).")
    lines.append(f"Its log is the newest file in {logs_dir()} (Tools > Logs opens the folder).")
    lines.append("To get help, post that file in the BTA Discord with your graphics card, processor and RAM.")
    return lines


def captures_dir() -> str:
    return os.path.join(local_data_dir(), "Leonida", "captures")


def screenshot_dirs(repo: str = REPO) -> list[str]:
    """Where the runtime saves pictures: the F4 menu's screenshots (next to the exe) and F9 captures."""
    return [os.path.join(repo, "d3d12", "target", "diag", "screenshots"), captures_dir()]


def newest_picture(folders: list[str], limit: int = 2000) -> str | None:
    """The newest PNG under `folders` (read at run time; nothing is copied anywhere)."""
    best, best_time, seen = None, -1.0, 0
    for folder in folders:
        for root, _dirs, files in os.walk(folder):
            for name in files:
                if not name.lower().endswith(".png"):
                    continue
                seen += 1
                if seen > limit:
                    return best
                path = os.path.join(root, name)
                try:
                    stamp = os.path.getmtime(path)
                except OSError:
                    continue
                if stamp > best_time:
                    best, best_time = path, stamp
    return best


# ---------------------------------------------------------------- mods

def _mods_module():
    """tools/leonida_mods.py, loaded by path (`python -I` leaves this folder off sys.path)."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "leonida_mods.py")
    spec = importlib.util.spec_from_file_location("leonida_mods", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules.setdefault("leonida_mods", module)
    spec.loader.exec_module(module)
    return module


def list_mods(mods_dir: str) -> tuple[list[dict], list[str]]:
    """Every mods/*/mod.json as {folder, name, enabled, swaps, path}, and the errors of the ones that did not parse."""
    mods_module = _mods_module()
    mods, errors = mods_module.load_mods(mods_dir)
    rows = [{"folder": m.folder, "name": m.name, "enabled": m.enabled, "swaps": len(m.swaps),
             "path": os.path.join(mods_dir, m.folder, mods_module.MANIFEST)} for m in mods]
    return rows, errors


def set_mod_enabled(manifest_path: str, enabled: bool) -> None:
    """Writes `enabled` into the manifest the way the mod manager does (mods.ModsError on failure)."""
    _mods_module().set_enabled_in_manifest(manifest_path, enabled)


# ---------------------------------------------------------------- saves

def _saves_module():
    """tools/leonida_saves.py, loaded by path like the mod manager."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "leonida_saves.py")
    spec = importlib.util.spec_from_file_location("leonida_saves", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules.setdefault("leonida_saves", module)
    spec.loader.exec_module(module)
    return module


def data_root(settings: dict, windows: bool = WINDOWS) -> str:
    """The folder of the shader caches and the checkpoint library: the setting, else the default of
    scripts/play-d3d12.ps1 (-Data: <local>/Leonida/d3d12; play-linux.sh: <local>/leonida)."""
    default = os.path.join(local_data_dir(), "Leonida", "d3d12") if windows else os.path.join(local_data_dir(), "leonida")
    return settings.get("data_dir", "").strip() or default


def game_data_dir(settings: dict, windows: bool = WINDOWS) -> str:
    """Where the game keeps its saves and its own settings (LEONIDA_DATA_DIR, play-d3d12.ps1 -Saves): since 1 Dec 2026
    BTA's own folder, and not under the shader caches' one, unless a data folder is chosen."""
    if windows and not settings.get("data_dir", "").strip():
        return os.path.join(local_data_dir(), "BananaTheftAuto", "data")
    return os.path.join(data_root(settings, windows), "data")


def saves_dir(settings: dict) -> str:
    return os.path.join(game_data_dir(settings), _saves_module().TITLE_DIR, "saves")


def backups_dir(settings: dict) -> str:
    """The ZIP copies, beside the saves' folder."""
    return _saves_module().backups_dir(os.path.dirname(game_data_dir(settings)))


# ---------------------------------------------------------------- key bindings (BTA, 12 Dec 2026)
# The game's keyboard and mouse actions and their default keys, as in
# d3d12/crates/leonida-hle/src/modules/gameinput/kbm.rs (ACTIONS); tests/test_leonida_launcher.py compares the two.
# The game reads keys.ini at its start: one line an action, "jump = Space, V"; an action left out keeps its default.
# Groups: "both" is in either table, "foot" on foot only, "vehicle" in a vehicle only.
KEY_ACTIONS = (
    ("move_forward", "foot", "Move forward", ("W",)),
    ("move_back", "foot", "Move back", ("S",)),
    ("move_left", "both", "Move left / steer left", ("A",)),
    ("move_right", "both", "Move right / steer right", ("D",)),
    ("sprint", "foot", "Sprint", ("LShift",)),
    ("jump", "both", "Jump / climb (handbrake in a vehicle)", ("Space",)),
    ("crouch", "foot", "Crouch", ("LCtrl",)),
    ("cover", "foot", "Take cover", ("Q",)),
    ("interact", "foot", "Interact", ("E",)),
    ("shoot", "foot", "Shoot", ("MouseLeft",)),
    ("aim", "foot", "Aim", ("MouseRight",)),
    ("reload", "both", "Reload / melee", ("R",)),
    ("weapon_wheel", "both", "Weapon wheel (hold), holster (tap)", ("Tab",)),
    ("enter_exit", "both", "Enter / leave a vehicle", ("F",)),
    ("look_behind", "both", "Look behind / zoom while aiming", ("C",)),
    ("look_up", "both", "Look up", ()),
    ("look_down", "both", "Look down", ()),
    ("look_left", "both", "Look left", ()),
    ("look_right", "both", "Look right", ()),
    ("button_y", "both", "The pad's Y button", ()),
    ("accelerate", "vehicle", "Accelerate", ("W",)),
    ("brake_reverse", "vehicle", "Brake / reverse", ("S",)),
    ("horn", "vehicle", "Horn", ("E",)),
    ("vehicle_shoot", "vehicle", "Shoot from the vehicle", ("MouseLeft",)),
    ("duck_lights", "vehicle", "Duck / headlights", ("X", "H")),
    ("radio_wheel", "vehicle", "Radio wheel", ("Q",)),
    ("lean_forward", "vehicle", "Lean forward / nose down", ("LShift", "Num8")),
    ("lean_back", "vehicle", "Lean back / nose up", ("LCtrl", "Num5")),
    ("roll_left", "vehicle", "Roll left", ("Num4",)),
    ("roll_right", "vehicle", "Roll right", ("Num6",)),
    ("phone", "both", "Phone", ("Up",)),
    ("hud_objective", "both", "Objective and map info", ("Down", "Z")),
    ("radio_menu", "both", "Radio menu", ("Left",)),
    ("partner_menu", "both", "Partner menu", ("Right",)),
    ("map", "both", "Map", ("M",)),
    ("pause", "both", "Pause", ("Esc", "P")),
    ("accept", "both", "Accept (menus, phone)", ("Enter",)),
    ("back", "both", "Back (menus, phone)", ("Backspace",)),
)
# The names keys.ini takes (kbm.rs key_named), in the form the launcher writes them.
KEY_NAMES = (tuple(chr(c) for c in range(ord("A"), ord("Z") + 1)) + tuple(str(d) for d in range(10))
             + tuple(f"F{n}" for n in range(1, 13)) + tuple(f"Num{d}" for d in range(10))
             + ("Space", "Tab", "Enter", "Esc", "Backspace", "Up", "Down", "Left", "Right",
                "LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "MouseLeft", "MouseRight"))
_KEY_ALIASES = {"escape": "Esc", "return": "Enter", "back": "Backspace", "shift": "LShift", "ctrl": "LCtrl",
                "control": "LCtrl", "alt": "LAlt", "mouse1": "MouseLeft", "mouse2": "MouseRight"}
_KEY_LOOKUP = {name.lower(): name for name in KEY_NAMES} | _KEY_ALIASES
KEYS_MOST = 4   # keys one action may have in the launcher


def key_name(text: str) -> str | None:
    """The launcher's spelling of a key name keys.ini takes, or None (vk: codes are kept as written)."""
    t = text.strip()
    if t.lower().startswith("vk:"):
        return t
    return _KEY_LOOKUP.get(t.lower())


def keys_file(settings: dict, windows: bool = WINDOWS) -> str:
    """The keys.ini the game reads: keys.ini in its data folder when there is one (LEONIDA_DATA_DIR), else
    BananaTheftAuto\\keys.ini in the local data folder. A new one goes into the game's data folder."""
    in_data = os.path.join(game_data_dir(settings, windows), "keys.ini")
    beside = os.path.join(local_data_dir(), "BananaTheftAuto", "keys.ini")
    if os.path.isfile(in_data) or not os.path.isfile(beside):
        return in_data
    return beside


def parse_keys(text: str) -> tuple[dict, list]:
    """keys.ini as the game reads it (kbm.rs parse_rebinds): {action: [keys]} (the last line of an action wins) and
    the lines that did not read."""
    known = {a[0] for a in KEY_ACTIONS}
    found: dict = {}
    problems = []
    for number, line in enumerate(text.splitlines(), 1):
        line = line.strip().lstrip("\ufeff")
        if not line or line[0] in "#;[":
            continue
        if "=" not in line:
            problems.append(f"line {number}: no '=' in \"{line}\"")
            continue
        name, keys = line.split("=", 1)
        name = name.strip().lower().replace(" ", "_").replace("-", "_")
        if name not in known:
            problems.append(f"line {number}: no action called \"{name}\"")
            continue
        names, bad = [], False
        for key in (k.strip() for k in keys.split(",")):
            if not key or key.lower() == "none":
                continue
            spelled = key_name(key)
            if spelled is None:
                problems.append(f"line {number}: no key called \"{key}\"")
                bad = True
            else:
                names.append(spelled)
        if not bad:
            found[name] = names
    return found, problems


def read_keys(settings: dict) -> dict:
    """What the Keys page shows: every action with its keys now and its default, the file, what did not read."""
    path = keys_file(settings)
    try:
        with open(path, encoding="utf-8-sig") as f:
            found, problems = parse_keys(f.read())
    except FileNotFoundError:
        found, problems = {}, []
    except (OSError, UnicodeDecodeError) as err:
        found, problems = {}, [f"{path} could not be read: {err}"]
    actions = [{"name": name, "group": group, "label": label, "default": list(default),
                "keys": list(found.get(name, default))} for name, group, label, default in KEY_ACTIONS]
    return {"path": path, "exists": os.path.isfile(path), "actions": actions, "problems": problems}


def write_keys(settings: dict, change: dict) -> str:
    """Applies {action: [keys] or None} (None: back to its default) to keys.ini and writes it whole: only the
    actions that differ from their defaults, in the game's order. Returns what to tell the player."""
    known = {a[0]: a for a in KEY_ACTIONS}
    path = keys_file(settings)
    try:
        with open(path, encoding="utf-8-sig") as f:
            found, _problems = parse_keys(f.read())
    except FileNotFoundError:
        found = {}
    for name, keys in change.items():
        if name not in known:
            raise ValueError(f"There is no action called {name}.")
        if keys is None:
            found.pop(name, None)
            continue
        if not isinstance(keys, list) or len(keys) > KEYS_MOST:
            raise ValueError(f"An action takes at most {KEYS_MOST} keys.")
        spelled = []
        for key in keys:
            k = key_name(str(key))
            if k is None or k.lower().startswith("vk:") and not re.fullmatch(r"vk:(0x[0-9a-f]{1,2}|\d{1,3})", k.lower()):
                raise ValueError(f"The game does not know a key called {key}.")
            if k not in spelled:
                spelled.append(k)
        found[name] = spelled
    lines = ["# Key bindings for Banana Theft Auto, written by the launcher's Keys page.",
             "# One action a line: action = key, key. An action not here keeps its default; \"none\" unbinds it.",
             "# The game reads this file when it starts."]
    for name, _group, _label, default in KEY_ACTIONS:
        if name in found and found[name] != list(default):
            lines.append(f"{name} = {', '.join(found[name]) or 'none'}")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    temp = path + ".new"
    with open(temp, "w", encoding="utf-8", newline="\r\n" if WINDOWS else "\n") as f:
        f.write("\n".join(lines) + "\n")
    os.replace(temp, path)
    return "Keys saved. They take effect at the game's next start."


# ---------------------------------------------------------------- bringing keys and saves over from older builds (BTA, 12 Dec 2026)
# Builds before this one (and other copies of the runtime) kept the game's data in other folders: Leonida\d3d12\data
# until 1 Dec 2026, BananaTheftAuto\data since, or a data folder of the player's choosing. Nothing there is changed:
# what is brought over is copied into this build's folders, and the saves there are backed up first.
SEARCH_NAMES = re.compile(r"leonida|banana|bta|gta|grand.?theft|vodka|larp|justcity|leila|victory|darner|xbox", re.I)
SEARCH_SKIP = {"windows", "program files", "program files (x86)", "programdata", "$recycle.bin", "system volume information",
               "node_modules", ".git", "target", "cache", "cache-2", "shadercache", "temp", "tmp", "winsxs",
               "checkpoints", "save-backups", "restore.new"}
SEARCH_MOST_DIRS = 20000


def _data_places(base: str, depth: int, named: bool):
    """Folders under `base` down to `depth` levels; with `named`, only those whose path under `base` names something
    of the game or a runtime (SEARCH_NAMES)."""
    todo = [(base, 0)]
    seen = 0
    while todo and seen < SEARCH_MOST_DIRS:
        folder, level = todo.pop()
        seen += 1
        yield folder
        if level >= depth:
            continue
        try:
            entries = list(os.scandir(folder))
        except OSError:
            continue
        for e in entries:
            try:
                if not e.is_dir(follow_symlinks=False) or e.name.lower() in SEARCH_SKIP or e.name.startswith("."):
                    continue
            except OSError:
                continue
            if named and level == 0 and not SEARCH_NAMES.search(e.name):
                continue
            todo.append((e.path, level + 1))


def _search_bases(settings: dict, folder: str = "") -> list[tuple[str, int, bool]]:
    if folder:
        return [(folder, 6, False)]
    bases = [(local_data_dir(), 4, True)]
    chosen = settings.get("data_dir", "").strip()
    if chosen:
        bases.append((os.path.dirname(os.path.normpath(chosen)), 3, False))
    return bases


def find_save_folders(settings: dict, folder: str = "") -> list[dict]:
    """Saves folders (…\\7952987A\\saves) of other builds: under the local data folder in folders that name the game
    or a runtime, or anywhere under `folder`. This build's own is left out; each with its saves' rows."""
    saves = _saves_module()
    own = os.path.normcase(os.path.normpath(saves_dir(settings)))
    found, seen = [], set()
    for base, depth, named in _search_bases(settings, folder):
        if not os.path.isdir(base):
            continue
        for place in _data_places(base, depth, named):
            if os.path.basename(place).upper() != saves.TITLE_DIR:
                continue
            root = os.path.join(place, "saves")
            key = os.path.normcase(os.path.normpath(root))
            if key == own or key in seen or not os.path.isdir(root):
                continue
            seen.add(key)
            rows = [r for r in saves.player_rows(root) if not r.get("problem")]
            if rows:
                found.append({"root": root, "saves": rows, "newest": max((r.get("saved") or 0) for r in rows)})
    return sorted(found, key=lambda f: -f["newest"])


def find_key_files(settings: dict, folder: str = "") -> list[dict]:
    """keys.ini files of other builds (beside their data or in it), with how many actions each changes."""
    own = os.path.normcase(os.path.normpath(keys_file(settings)))
    found, seen = [], set()
    for base, depth, named in _search_bases(settings, folder):
        if not os.path.isdir(base):
            continue
        for place in _data_places(base, depth, named):
            path = os.path.join(place, "keys.ini")
            key = os.path.normcase(os.path.normpath(path))
            if key == own or key in seen or not os.path.isfile(path):
                continue
            seen.add(key)
            try:
                with open(path, encoding="utf-8-sig") as f:
                    keys, problems = parse_keys(f.read())
                when = os.path.getmtime(path)
            except (OSError, UnicodeDecodeError):
                continue
            changed = {n: k for n, k in keys.items() if k != list(next(a[3] for a in KEY_ACTIONS if a[0] == n))}
            found.append({"path": path, "changes": len(changed), "problems": len(problems), "modified": when})
    return sorted(found, key=lambda f: -f["modified"])


def import_keys(settings: dict, path: str) -> str:
    """Takes the bindings of another keys.ini into this build's (the actions it names; the others stay)."""
    with open(path, encoding="utf-8-sig") as f:
        keys, _problems = parse_keys(f.read())
    if not keys:
        return "That file changes no keys."
    write_keys(settings, dict(keys))
    return f"{len(keys)} key binding{'s' if len(keys) != 1 else ''} brought over. They take effect at the game's next start."


def import_save_folder(settings: dict, root: str, folders: list | None = None) -> str:
    """Copies saves from another build's saves folder `root` into this build's: every one, or the container folders
    named in `folders`. A save of the same name here is replaced; this build's saves are backed up first."""
    saves = _saves_module()
    dest = saves_dir(settings)
    if os.path.normcase(os.path.normpath(root)) == os.path.normcase(os.path.normpath(dest)):
        raise ValueError("Those are this build's own saves.")
    if os.path.basename(os.path.dirname(os.path.normpath(root))).upper() != saves.TITLE_DIR:
        raise ValueError("That is not a saves folder of the game.")
    chosen = [c for c in saves.scan(root) if not c.problem and (folders is None or c.folder in folders)]
    if not chosen:
        raise ValueError("There is nothing there to bring over.")
    before = saves.backup(dest, backups_dir(settings), label="before-import") if saves.scan(dest) else ""
    for c in chosen:
        target = os.path.join(dest, c.user, c.config, c.folder)
        staged = target + ".new"
        shutil.rmtree(staged, ignore_errors=True)
        os.makedirs(os.path.dirname(target), exist_ok=True)
        shutil.copytree(c.path, staged)
        if os.path.isdir(target):
            gone = target + ".gone"
            shutil.rmtree(gone, ignore_errors=True)
            os.replace(target, gone)
            os.replace(staged, target)
            shutil.rmtree(gone, ignore_errors=True)
        else:
            os.replace(staged, target)
    n = len(chosen)
    return (f"{n} save{'s' if n != 1 else ''} brought over." + (f" Your saves before were backed up to {before}." if before else ""))


# ---------------------------------------------------------------- ready-made saves shipped with the launcher (12 Dec 2026)
# launcher/starter-saves/<id>/7952987A/saves/...: story saves the owner played to, listed in index.json. Using one
# copies it in like a save of an older build (this build's saves backed up first, the same slot replaced).
STARTERS = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "launcher", "starter-saves")


def starter_saves(folder: str = STARTERS) -> list[dict]:
    """The ready-made saves: {id, label, note, point, saved} for each in index.json whose save can be read."""
    try:
        with open(os.path.join(folder, "index.json"), encoding="utf-8") as f:
            listed = json.load(f)
    except (OSError, ValueError):
        return []
    saves = _saves_module()
    out = []
    for entry in listed if isinstance(listed, list) else []:
        sid = str(entry.get("id", ""))
        if not re.fullmatch(r"[a-z0-9-]+", sid):
            continue
        rows = [r for r in saves.player_rows(os.path.join(folder, sid, saves.TITLE_DIR, "saves")) if r["kind"] == "story"]
        if rows:
            out.append({"id": sid, "label": str(entry.get("label", sid)), "note": str(entry.get("note", "")),
                        "point": rows[0]["point"], "saved": rows[0]["saved"],
                        "picture": os.path.isfile(os.path.join(folder, sid, "picture.jpg"))})
    return out


def use_starter(settings: dict, sid: str, folder: str = STARTERS) -> str:
    if sid not in [s["id"] for s in starter_saves(folder)]:
        raise ValueError("That ready-made save is not there.")
    message = import_save_folder(settings, os.path.join(folder, sid, _saves_module().TITLE_DIR, "saves"))
    return message.replace("1 save brought over.", "The save is in place: Continue starts from it.")


def checkpoints_dir(settings: dict) -> str:
    """The checkpoint library of bta_saves.py."""
    return os.path.join(data_root(settings), "checkpoints")


def menu_game_dir(path: str | None = None) -> str:
    """The game folder the guided menu (Leonida.bat) was told, when it still has the game in it; else ""."""
    try:
        with open(path or os.path.join(local_data_dir(), "Leonida", "settings.json"), encoding="utf-8") as f:
            game = json.load(f).get("game") or ""
    except (OSError, ValueError, AttributeError):
        return ""
    return game if isinstance(game, str) and game_exe_present(game) else ""


def game_running(windows: bool = WINDOWS) -> bool:
    """Whether a runtime process (leonida.exe or its Smooth Motion copy) is running, started here or not."""
    try:
        if windows:
            out = subprocess.run(["tasklist", "/FO", "CSV", "/NH"], capture_output=True, text=True,
                                 creationflags=subprocess.CREATE_NO_WINDOW, check=False).stdout.lower()
            return '"leonida.exe"' in out or '"leonida_sm.exe"' in out
        return subprocess.run(["pgrep", "-f", "leonida(_sm)?[.]exe"], capture_output=True, check=False).returncode == 0
    except OSError:
        return False


# ---------------------------------------------------------------- processes

def stop_tree(process: subprocess.Popen) -> None:
    """Ends the process and everything it started."""
    if process.poll() is not None:
        return
    if WINDOWS:
        subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True, check=False)
    else:
        try:
            os.killpg(os.getpgid(process.pid), signal.SIGTERM)
        except OSError:
            process.terminate()


def spawn(command: list[str], cwd: str) -> subprocess.Popen:
    kwargs: dict = {}
    if WINDOWS:
        kwargs["creationflags"] = subprocess.CREATE_NO_WINDOW
    else:
        kwargs["start_new_session"] = True
    return subprocess.Popen(command, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, **kwargs)


def open_folder(path: str) -> None:
    os.makedirs(path, exist_ok=True)
    if WINDOWS:
        os.startfile(path)  # noqa: S606 (a folder the user asked to see)
    elif sys.platform == "darwin":
        subprocess.Popen(["open", path])
    else:
        subprocess.Popen(["xdg-open", path])


# ---------------------------------------------------------------- the window

BG = "#0e1116"
PANEL = "#151a22"
NAV = "#0a0d12"
LINE = "#232b36"
TEXT = "#e6e9ee"
MUTED = "#8a94a3"
ACCENT = "#22c3b0"
ACCENT_DARK = "#159a8b"
DANGER = "#d9534f"

ABOUT = """Leonida is a compatibility runtime that runs your own copy of the Xbox Series build of the title on a PC: a \
loader that maps the game's executable and a Direct3D 12 layer that draws its frames on your graphics card. It is an \
unofficial, independent project. It is not made, endorsed or supported by the game's publisher, and it contains none of \
the game: you build it from a copy you own, and nothing goes online.

Built on the work of others (full credits in d3d12/README.md):
  - VIctory by Marvisak and its contributors: the loader, the runtime services, the Direct3D 12 back end, the shader \
recompiler
  - avatarmanz/VIctory-7900XTX, the fork this one started from
  - fxceless/victory-fork, DexNom/VIctory, Belobug/VIctory-Belobug-AMD, FQY55kai/ZJOU-VICTORY, myokex/victory-amd, \
and the people named in d3d12/README.md
  - NVIDIA's DLSS and Streamline, which you fetch yourself under NVIDIA's own licences

Licence: GPL-3.0-or-later (the LICENSE file in the repository). The launcher is part of it."""


def run_gui() -> int:
    try:
        import tkinter as tk
        from tkinter import filedialog, messagebox, ttk
    except ImportError:
        print("Tkinter is not installed; on Windows install Python from python.org with Tcl/Tk, "
              "on Linux the python3-tk package.", file=sys.stderr)
        return 1

    class Launcher:
        PAGES = ("Play", "Settings", "Keys", "Mods", "Saves", "Tools", "About")

        def __init__(self, root):
            self.root = root
            self.settings = load_settings()
            self.process: subprocess.Popen | None = None
            self.what = ""
            self.lines: queue.Queue = queue.Queue()
            self.state = "Ready"
            self.hero_image = None
            self.vars: dict = {}
            self.current = ""
            self.nav_buttons: dict = {}
            root.title("Leonida Launcher")
            root.configure(bg=BG)
            root.geometry("1100x700")
            root.minsize(900, 600)
            root.protocol("WM_DELETE_WINDOW", self.close)
            self.style()
            root.columnconfigure(1, weight=1)
            root.rowconfigure(0, weight=1)
            self.build_nav()
            self.content = tk.Frame(root, bg=BG)
            self.content.grid(row=0, column=1, sticky="nsew")
            self.content.columnconfigure(0, weight=1)
            self.content.rowconfigure(0, weight=1)
            self.pages = {name: tk.Frame(self.content, bg=BG) for name in self.PAGES}
            for page in self.pages.values():
                page.grid(row=0, column=0, sticky="nsew")
            self.build_play()
            self.build_settings()
            self.build_keys()
            self.build_mods()
            self.build_saves()
            self.build_tools()
            self.build_about()
            self.show("Play")
            self.pump()

        # ---- look
        def style(self):
            s = ttk.Style(self.root)
            try:
                s.theme_use("clam")
            except tk.TclError:
                pass
            s.configure(".", background=BG, foreground=TEXT, fieldbackground=PANEL, bordercolor=LINE,
                        lightcolor=PANEL, darkcolor=PANEL, troughcolor=PANEL, font=("Segoe UI", 10))
            s.configure("TFrame", background=BG)
            s.configure("TLabel", background=BG, foreground=TEXT)
            s.configure("Muted.TLabel", foreground=MUTED)
            s.configure("TCheckbutton", background=BG, foreground=TEXT)
            s.map("TCheckbutton", background=[("active", BG)], foreground=[("disabled", MUTED)])
            s.configure("TButton", background=PANEL, foreground=TEXT, padding=(14, 7), borderwidth=1)
            s.map("TButton", background=[("active", LINE), ("disabled", NAV)], foreground=[("disabled", MUTED)])
            s.configure("TEntry", insertcolor=TEXT, padding=5)
            s.configure("TCombobox", arrowcolor=TEXT, padding=4)
            s.map("TCombobox", fieldbackground=[("readonly", PANEL)], foreground=[("readonly", TEXT)])
            s.configure("Treeview", background=PANEL, fieldbackground=PANEL, foreground=TEXT, rowheight=28,
                        borderwidth=0)
            s.configure("Treeview.Heading", background=NAV, foreground=MUTED, relief="flat")
            s.map("Treeview", background=[("selected", ACCENT_DARK)])
            s.configure("Play.TButton", background=ACCENT, foreground="#04201c", font=("Segoe UI", 18, "bold"),
                        padding=(52, 14))
            s.map("Play.TButton", background=[("active", "#3ad8c5"), ("disabled", LINE)],
                  foreground=[("disabled", MUTED)])
            s.configure("Stop.TButton", background=DANGER, foreground="white", font=("Segoe UI", 12, "bold"),
                        padding=(24, 10))
            s.map("Stop.TButton", background=[("active", "#e2706c")])

        def build_nav(self):
            nav = tk.Frame(self.root, bg=NAV, width=190)
            nav.grid(row=0, column=0, sticky="ns")
            nav.grid_propagate(False)
            tk.Label(nav, text="LEONIDA", bg=NAV, fg=ACCENT, font=("Segoe UI", 17, "bold"),
                     anchor="w").pack(fill="x", padx=22, pady=(26, 0))
            tk.Label(nav, text="Launcher", bg=NAV, fg=MUTED, font=("Segoe UI", 10),
                     anchor="w").pack(fill="x", padx=22, pady=(0, 24))
            for name in self.PAGES:
                label = tk.Label(nav, text=name, bg=NAV, fg=MUTED, font=("Segoe UI", 12), anchor="w",
                                 padx=22, pady=11, cursor="hand2")
                label.pack(fill="x")
                label.bind("<Button-1>", lambda _e, n=name: self.show(n))
                label.bind("<Enter>", lambda _e, n=name: self.nav_hover(n, True))
                label.bind("<Leave>", lambda _e, n=name: self.nav_hover(n, False))
                self.nav_buttons[name] = label
            tk.Label(nav, text="Unofficial. Runs your own copy.", bg=NAV, fg=MUTED, font=("Segoe UI", 8),
                     anchor="w", wraplength=160, justify="left").pack(side="bottom", fill="x", padx=22, pady=16)

        def nav_hover(self, name, inside):
            if name != self.current:
                self.nav_buttons[name].configure(bg=PANEL if inside else NAV)

        def show(self, name):
            self.current = name
            self.pages[name].tkraise()
            for key, label in self.nav_buttons.items():
                label.configure(bg=PANEL if key == name else NAV, fg=TEXT if key == name else MUTED)
            if name == "Mods":
                self.refresh_mods()
            if name == "Saves":
                self.refresh_saves()
            if name == "Play":
                self.refresh_hero()

        # ---- Play
        def build_play(self):
            page = self.pages["Play"]
            page.columnconfigure(0, weight=1)
            page.rowconfigure(1, weight=1)
            self.hero = tk.Canvas(page, height=300, bg=NAV, highlightthickness=0)
            self.hero.grid(row=0, column=0, sticky="ew")
            self.hero.bind("<Configure>", lambda _e: self.draw_hero())
            self.play_button = ttk.Button(page, text="PLAY", style="Play.TButton", command=self.play)
            self.stop_button = ttk.Button(page, text="Stop", style="Stop.TButton", command=self.stop)
            self.hero_window = self.hero.create_window(40, 250, window=self.play_button, anchor="sw")
            self.status_var = tk.StringVar(value="Ready")
            bar = tk.Frame(page, bg=PANEL)
            bar.grid(row=2, column=0, sticky="ew")
            tk.Label(bar, textvariable=self.status_var, bg=PANEL, fg=TEXT, font=("Segoe UI", 10, "bold"),
                     anchor="w").pack(side="left", padx=18, pady=9)
            self.hint_var = tk.StringVar()
            tk.Label(bar, textvariable=self.hint_var, bg=PANEL, fg=MUTED, anchor="e").pack(side="right", padx=18)
            box = tk.Frame(page, bg=BG)
            box.grid(row=1, column=0, sticky="nsew", padx=24, pady=(16, 12))
            box.columnconfigure(0, weight=1)
            box.rowconfigure(1, weight=1)
            ttk.Label(box, text="Output", style="Muted.TLabel").grid(row=0, column=0, sticky="w")
            self.log = tk.Text(box, bg=NAV, fg=TEXT, insertbackground=TEXT, relief="flat", wrap="word",
                               font=("Consolas" if WINDOWS else "monospace", 9), state="disabled", height=8,
                               highlightthickness=1, highlightbackground=LINE)
            scroll = ttk.Scrollbar(box, orient="vertical", command=self.log.yview)
            self.log.configure(yscrollcommand=scroll.set)
            self.log.grid(row=1, column=0, sticky="nsew", pady=(4, 0))
            scroll.grid(row=1, column=1, sticky="ns", pady=(4, 0))
            self.refresh_hint()

        def refresh_hero(self):
            self.hero_image = None
            path = newest_picture(screenshot_dirs())
            if path:
                try:
                    image = tk.PhotoImage(file=path)
                    factor = max(1, image.width() // max(1, self.hero.winfo_width() or 1100))
                    self.hero_image = image.subsample(factor, factor) if factor > 1 else image
                except tk.TclError:
                    self.hero_image = None
            self.draw_hero()

        def draw_hero(self):
            canvas = self.hero
            canvas.delete("art")
            width = max(canvas.winfo_width(), 200)
            height = int(canvas["height"])
            if self.hero_image is not None:
                canvas.create_image(width // 2, height // 2, image=self.hero_image, tags="art")
                canvas.create_rectangle(0, 0, width, height, fill=NAV, stipple="gray50", outline="", tags="art")
            else:
                top, bottom = (0x0a, 0x2a, 0x33), (0x0e, 0x11, 0x16)
                for y in range(0, height, 3):
                    t = y / height
                    colour = "#%02x%02x%02x" % tuple(int(a + (b - a) * t) for a, b in zip(top, bottom))
                    canvas.create_rectangle(0, y, width, y + 3, fill=colour, outline="", tags="art")
            canvas.create_text(40, 56, text="the title", fill=TEXT, anchor="w", font=("Segoe UI", 44, "bold"),
                               tags="art")
            canvas.create_text(42, 112, text="on Leonida, an unofficial compatibility runtime", fill=MUTED,
                               anchor="w", font=("Segoe UI", 12), tags="art")
            canvas.tag_lower("art")

        def refresh_hint(self):
            if self.process is not None:
                self.hint_var.set("")
            elif not game_exe_present(self.settings["game_dir"]):
                self.hint_var.set("Choose your game folder in Settings")
            else:
                self.hint_var.set(self.settings["game_dir"])

        def append(self, text):
            self.log.configure(state="normal")
            self.log.insert("end", text)
            self.log.see("end")
            self.log.configure(state="disabled")

        def set_state(self, state):
            self.state = state
            self.status_var.set(state)

        def play(self):
            if self.process is not None:
                return
            self.collect_settings()
            if not game_exe_present(self.settings["game_dir"]):
                messagebox.showwarning("Game folder", f"{EXPECTED_EXE} is not in the game folder.\n"
                                       "Choose the folder of your own copy in Settings.")
                self.show("Settings")
                return
            try:
                command = play_command(self.settings)
            except ValueError as exc:
                messagebox.showwarning("Play", str(exc))
                return
            self.run(command, "the game", "Starting")

        def run(self, command, what, state):
            if self.process is not None:
                messagebox.showinfo("Leonida", "Something is already running. Stop it first.")
                return
            self.log.configure(state="normal")
            self.log.delete("1.0", "end")
            self.log.configure(state="disabled")
            self.append("> " + " ".join(f'"{c}"' if " " in c else c for c in command) + "\n")
            try:
                self.process = spawn(command, REPO)
            except OSError as exc:
                self.append(f"Could not start: {exc}\n")
                self.set_state("Could not start")
                return
            self.what = what
            self.set_state(state)
            self.play_button.state(["disabled"])
            self.hero.itemconfigure(self.hero_window, window=self.stop_button)
            self.hint_var.set("")
            process = self.process
            threading.Thread(target=self.read_output, args=(process,), daemon=True).start()

        def read_output(self, process):
            for raw in iter(process.stdout.readline, b""):
                self.lines.put(("line", process, raw.decode("utf-8", errors="replace")))
            code = process.wait()
            self.lines.put(("exit", process, code))

        def pump(self):
            try:
                while True:
                    kind, process, value = self.lines.get_nowait()
                    if process is not self.process:
                        continue
                    if kind == "line":
                        self.append(value)
                        if self.what == "the game":
                            self.set_state(state_for_line(self.state, value))
                    else:
                        self.append(f"\nExited with code {value}.\n")
                        self.set_state(f"Exited with code {value}")
                        self.process = None
                        self.play_button.state(["!disabled"])
                        self.hero.itemconfigure(self.hero_window, window=self.play_button)
                        self.refresh_hint()
                        self.refresh_hero()
            except queue.Empty:
                pass
            self.root.after(100, self.pump)

        def stop(self):
            if self.process is None:
                return
            if messagebox.askyesno("Stop", f"Stop {self.what}? Everything it started is ended."):
                stop_tree(self.process)
                self.append("\nStopping ...\n")

        def close(self):
            if self.process is not None:
                if not messagebox.askyesno("Leonida", f"{self.what.capitalize()} is still running. "
                                           "Stop it and close the launcher?"):
                    return
                stop_tree(self.process)
            self.collect_settings()
            self.root.destroy()

        # ---- Settings
        def folder_row(self, parent, row, title, key, note):
            ttk.Label(parent, text=title).grid(row=row, column=0, sticky="w", pady=(10, 0))
            var = tk.StringVar(value=self.settings[key])
            self.vars[key] = var
            ttk.Entry(parent, textvariable=var).grid(row=row, column=1, sticky="ew", padx=8, pady=(10, 0))
            ttk.Button(parent, text="Browse ...",
                       command=lambda: self.browse(var)).grid(row=row, column=2, pady=(10, 0))
            ttk.Label(parent, text=note, style="Muted.TLabel", wraplength=640).grid(
                row=row + 1, column=1, sticky="w", padx=8)

        def build_settings(self):
            page = self.pages["Settings"]
            page.columnconfigure(0, weight=1)
            inner = ttk.Frame(page, padding=(28, 22))
            inner.grid(row=0, column=0, sticky="nsew")
            inner.columnconfigure(1, weight=1)
            ttk.Label(inner, text="Settings", font=("Segoe UI", 20, "bold")).grid(row=0, column=0, columnspan=3,
                                                                                    sticky="w")
            self.folder_row(inner, 1, "Game folder", "game_dir",
                            f"The folder of your own copy, the one with {EXPECTED_EXE}.")
            self.game_check = tk.StringVar()
            ttk.Label(inner, textvariable=self.game_check).grid(row=3, column=1, sticky="w", padx=8)
            self.vars["game_dir"].trace_add("write", lambda *_: self.check_game())
            self.folder_row(inner, 4, "Data folder", "data_dir",
                            "Shader caches and saves. Empty: the defaults (%LOCALAPPDATA%\\Leonida\\d3d12, and the saves "
                            "in %LOCALAPPDATA%\\BananaTheftAuto).")
            self.folder_row(inner, 6, "Mods folder", "mods_dir", "Empty: the mods folder of this repository.")
            options = ttk.LabelFrame(inner, text="Options (the switches of scripts\\play-d3d12.ps1)", padding=12)
            options.grid(row=8, column=0, columnspan=3, sticky="ew", pady=(20, 0))
            options.columnconfigure(0, weight=1)
            options.columnconfigure(1, weight=1)
            checks = (("dlss", "DLSS (off = -NoDlss: the picture is stretched)"),
                      ("ray_tracing", "Ray tracing (-RayTracing, slower)"),
                      ("smooth_motion", "Smooth Motion (-SmoothMotion, RTX 40 and 50)"),
                      ("precompile", "Prepare shaders before starting (off = -NoPrecompile)"),
                      ("series_x", "Series X profile (-SeriesX, much slower)"),
                      ("quality", "Quality (-Quality, slower)"),
                      ("real_gpu_time", "Real graphics card time (-RealGpuTime)"),
                      ("capture", "Capture: F9 saves a frame (-Capture)"),
                      ("log", "Log to a file (-Log)"))
            for index, (key, text) in enumerate(checks):
                var = tk.BooleanVar(value=self.settings[key])
                self.vars[key] = var
                ttk.Checkbutton(options, text=text, variable=var).grid(row=index // 2, column=index % 2,
                                                                       sticky="w", pady=3)
            ttk.Label(options, text="Resolution (-Resolution)").grid(row=4, column=0, sticky="w", pady=(10, 0))
            res = tk.StringVar(value=self.settings["resolution"] or "default")
            self.vars["resolution"] = res
            ttk.Combobox(options, textvariable=res, state="readonly", width=12,
                         values=["default"] + [r for r in RESOLUTIONS if r]).grid(row=4, column=1, sticky="w",
                                                                                  pady=(10, 0))
            if not WINDOWS:
                ttk.Label(inner, text="On Linux the launcher starts scripts/play-linux.sh, which takes the "
                          "game folder and the Series X profile; the other options are for Windows.",
                          style="Muted.TLabel", wraplength=720).grid(row=9, column=0, columnspan=3, sticky="w",
                                                                     pady=(10, 0))
            buttons = ttk.Frame(inner)
            buttons.grid(row=10, column=0, columnspan=3, sticky="w", pady=(18, 0))
            ttk.Button(buttons, text="Save", command=self.save).pack(side="left")
            self.saved_var = tk.StringVar()
            ttk.Label(buttons, textvariable=self.saved_var, style="Muted.TLabel").pack(side="left", padx=12)
            self.check_game()

        def browse(self, var):
            chosen = filedialog.askdirectory(initialdir=var.get() or os.path.expanduser("~"))
            if chosen:
                var.set(os.path.normpath(chosen))

        def check_game(self):
            folder = self.vars["game_dir"].get().strip()
            if not folder:
                self.game_check.set("")
            elif game_exe_present(folder):
                self.game_check.set(f"Found {EXPECTED_EXE}.")
            else:
                self.game_check.set(f"{EXPECTED_EXE} is not in this folder.")

        def collect_settings(self):
            for key, var in self.vars.items():
                value = var.get()
                if key == "resolution":
                    value = "" if value == "default" else value
                self.settings[key] = value.strip() if isinstance(value, str) else value
            self.settings = normalise(self.settings)

        def save(self):
            self.collect_settings()
            try:
                save_settings(self.settings)
                self.saved_var.set("Saved to " + config_path())
            except OSError as exc:
                self.saved_var.set(f"Could not save: {exc}")
            self.refresh_hint()

        # ---- Keys
        def build_keys(self):
            page = self.pages["Keys"]
            page.columnconfigure(0, weight=1)
            page.rowconfigure(0, weight=1)
            inner = ttk.Frame(page, padding=(28, 22))
            inner.grid(row=0, column=0, sticky="nsew")
            inner.columnconfigure(0, weight=1)
            inner.rowconfigure(2, weight=1)
            ttk.Label(inner, text="Keys", font=("Segoe UI", 20, "bold")).grid(row=0, column=0, sticky="w")
            ttk.Label(inner, text="Pick an action, type the keys you want (for example V or Space, V), press Set, "
                                  "then Save. It applies the next time you press Play.",
                      style="Muted.TLabel", wraplength=760).grid(row=1, column=0, sticky="w", pady=(2, 10))
            self.keys_tree = ttk.Treeview(inner, columns=("what", "where", "keys"), show="headings",
                                          selectmode="browse")
            for column, title, width in (("what", "Action", 260), ("where", "Counts", 90), ("keys", "Keys", 260)):
                self.keys_tree.heading(column, text=title)
                self.keys_tree.column(column, width=width, anchor="w")
            self.keys_tree.grid(row=2, column=0, sticky="nsew")
            self.keys_tree.bind("<<TreeviewSelect>>", lambda _e: self.keys_pick())
            self.key_values = {name: keys for name, _w, _x, keys in KEY_ACTIONS}
            self.key_values.update({k: v for k, v in read_keys().items() if k in self.key_values})
            for name, where, what, _keys in KEY_ACTIONS:
                self.keys_tree.insert("", "end", iid=name, values=(what, where, self.key_values[name]))
            row = ttk.Frame(inner)
            row.grid(row=3, column=0, sticky="w", pady=(12, 0))
            self.key_entry = tk.StringVar()
            ttk.Entry(row, textvariable=self.key_entry, width=26).pack(side="left")
            ttk.Button(row, text="Set", command=self.keys_set).pack(side="left", padx=8)
            ttk.Button(row, text="Default", command=self.keys_default).pack(side="left")
            ttk.Button(row, text="Save", command=self.keys_save).pack(side="left", padx=(24, 0))
            ttk.Button(row, text="Reset all", command=self.keys_reset).pack(side="left", padx=8)
            self.keys_note = tk.StringVar(value="Names: A-Z, 0-9, F1-F12, Space, Tab, Enter, Esc, Backspace, arrows, "
                                                "LShift, LCtrl, Num0-9, MouseLeft, MouseRight.")
            ttk.Label(inner, textvariable=self.keys_note, style="Muted.TLabel", wraplength=760).grid(
                row=4, column=0, sticky="w", pady=(8, 0))

        def keys_pick(self):
            selected = self.keys_tree.selection()
            if selected:
                self.key_entry.set(self.key_values[selected[0]])

        def keys_show(self, name):
            what, where = self.keys_tree.item(name, "values")[:2]
            self.keys_tree.item(name, values=(what, where, self.key_values[name]))

        def keys_set(self):
            selected = self.keys_tree.selection()
            if not selected:
                return
            text = self.key_entry.get().strip()
            self.key_values[selected[0]] = text if text else "none"
            self.keys_show(selected[0])

        def keys_default(self):
            selected = self.keys_tree.selection()
            if not selected:
                return
            self.key_values[selected[0]] = dict((n, k) for n, _w, _x, k in KEY_ACTIONS)[selected[0]]
            self.keys_show(selected[0])
            self.key_entry.set(self.key_values[selected[0]])

        def keys_reset(self):
            for name, _where, _what, keys in KEY_ACTIONS:
                self.key_values[name] = keys
                self.keys_show(name)
            self.keys_note.set("All actions are back to the defaults. Press Save to keep that.")

        def keys_save(self):
            try:
                write_keys(self.key_values)
            except OSError as exc:
                messagebox.showerror("Keys", f"Could not save the keys: {exc}")
                return
            self.keys_note.set(f"Saved to {keys_ini_path()}. It applies the next time you press Play.")

        # ---- Mods
        def build_mods(self):
            page = self.pages["Mods"]
            page.columnconfigure(0, weight=1)
            page.rowconfigure(0, weight=1)
            inner = ttk.Frame(page, padding=(28, 22))
            inner.grid(row=0, column=0, sticky="nsew")
            inner.columnconfigure(0, weight=1)
            inner.rowconfigure(2, weight=1)
            ttk.Label(inner, text="Mods", font=("Segoe UI", 20, "bold")).grid(row=0, column=0, sticky="w")
            self.mods_note = tk.StringVar()
            ttk.Label(inner, textvariable=self.mods_note, style="Muted.TLabel").grid(row=1, column=0, sticky="w",
                                                                                      pady=(2, 10))
            self.tree = ttk.Treeview(inner, columns=("on", "folder", "name", "swaps"), show="headings",
                                     selectmode="browse")
            for column, title, width in (("on", "Enabled", 80), ("folder", "Folder", 200), ("name", "Name", 300),
                                         ("swaps", "Swaps", 70)):
                self.tree.heading(column, text=title)
                self.tree.column(column, width=width, anchor="w")
            self.tree.grid(row=2, column=0, sticky="nsew")
            self.tree.bind("<Double-1>", lambda _e: self.toggle_mod())
            row = ttk.Frame(inner)
            row.grid(row=3, column=0, sticky="w", pady=(12, 0))
            ttk.Button(row, text="Enable / disable", command=self.toggle_mod).pack(side="left")
            ttk.Button(row, text="Refresh", command=self.refresh_mods).pack(side="left", padx=8)
            ttk.Button(row, text="Open the mod manager", command=self.open_mod_manager).pack(side="left")
            self.mod_paths: dict = {}

        def refresh_mods(self):
            mods_dir = mods_dir_of(self.settings)
            self.tree.delete(*self.tree.get_children())
            self.mod_paths.clear()
            try:
                rows, errors = list_mods(mods_dir)
            except Exception as exc:  # a broken folder is shown, not raised
                rows, errors = [], [str(exc)]
            for index, mod in enumerate(rows):
                self.tree.insert("", "end", iid=str(index), values=("yes" if mod["enabled"] else "no",
                                 mod["folder"], mod["name"], mod["swaps"]))
                self.mod_paths[str(index)] = (mod["path"], mod["enabled"])
            note = f"{len(rows)} mod(s) in {mods_dir}"
            self.mods_note.set(note + (f"; {len(errors)} could not be read: " + errors[0] if errors else ""))

        def toggle_mod(self):
            selected = self.tree.selection()
            if not selected:
                return
            path, enabled = self.mod_paths[selected[0]]
            try:
                set_mod_enabled(path, not enabled)
            except Exception as exc:
                messagebox.showerror("Mods", str(exc))
            self.refresh_mods()

        def open_mod_manager(self):
            command = [sys.executable, "-I", os.path.join(REPO, "tools", "leonida_mods.py"),
                       "--dir", mods_dir_of(self.settings), "gui"]
            try:
                subprocess.Popen(command, cwd=REPO)
            except OSError as exc:
                messagebox.showerror("Mods", f"Could not open the mod manager: {exc}")

        # ---- Saves
        def build_saves(self):
            self.saves = _saves_module()
            page = self.pages["Saves"]
            page.columnconfigure(0, weight=1)
            page.rowconfigure(0, weight=1)
            inner = ttk.Frame(page, padding=(28, 22))
            inner.grid(row=0, column=0, sticky="nsew")
            inner.columnconfigure(0, weight=1)
            inner.rowconfigure(2, weight=1)
            ttk.Label(inner, text="Saves", font=("Segoe UI", 20, "bold")).grid(row=0, column=0, sticky="w")
            self.saves_note = tk.StringVar()
            ttk.Label(inner, textvariable=self.saves_note, style="Muted.TLabel", wraplength=800).grid(
                row=1, column=0, sticky="w", pady=(2, 10))
            self.stree = ttk.Treeview(inner, columns=("size", "modified", "version"), selectmode="browse")
            self.stree.heading("#0", text="Container / blob")
            self.stree.column("#0", width=330)
            for column, title, width in (("size", "Size", 90), ("modified", "Modified", 160),
                                         ("version", "Version", 70)):
                self.stree.heading(column, text=title)
                self.stree.column(column, width=width, anchor="w")
            self.stree.grid(row=2, column=0, sticky="nsew")
            self.stree.bind("<<TreeviewSelect>>", lambda _e: self.describe_selection())
            self.save_info = tk.StringVar()
            ttk.Label(inner, textvariable=self.save_info, style="Muted.TLabel", wraplength=800).grid(
                row=3, column=0, sticky="w", pady=(8, 0))
            rows = ((("Back up all", self.save_backup_all), ("Back up selected", self.save_backup_one),
                     ("Restore ...", self.save_restore), ("Duplicate ...", self.save_duplicate),
                     ("Delete", self.save_delete)),
                    (("Export blob ...", self.save_export), ("Import blob ...", self.save_import),
                     ("View bytes", self.save_view), ("Backups folder", self.save_open_backups),
                     ("Refresh", self.refresh_saves)))
            for number, buttons in enumerate(rows):
                row = ttk.Frame(inner)
                row.grid(row=4 + number, column=0, sticky="w", pady=(10 if number == 0 else 6, 0))
                for text, command in buttons:
                    ttk.Button(row, text=text, command=command).pack(side="left", padx=(0, 6))
            self.save_items: dict = {}

        def saves_paths(self):
            return data_root(self.settings), saves_dir(self.settings), backups_dir(self.settings)

        def refresh_saves(self):
            _data, root, _backups = self.saves_paths()
            self.stree.delete(*self.stree.get_children())
            self.save_items.clear()
            containers = self.saves.scan(root)
            for index, c in enumerate(containers):
                iid = f"c{index}"
                self.save_items[iid] = (c, None)
                self.stree.insert("", "end", iid=iid, open=True, text=c.name or c.folder,
                                  values=(self.fmt_size(c.size), self.fmt_time(c.modified),
                                          f"v{c.version}" if c.version else c.problem))
                for blob in c.blobs:
                    bid = f"{iid}b{blob.index}"
                    self.save_items[bid] = (c, blob)
                    self.stree.insert(iid, "end", iid=bid, text=blob.name,
                                      values=(self.fmt_size(blob.size), self.fmt_time(blob.modified),
                                              f"v{c.version}"))
            self.saves_note.set(f"{len(containers)} container(s) in {root}" if containers else
                                f"No saves found in {root}. They appear after the game has saved once.")
            self.save_info.set("")

        @staticmethod
        def fmt_size(n):
            return f"{n / 1024:.1f} KB" if n >= 1024 else f"{n} B"

        @staticmethod
        def fmt_time(t):
            return time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(t)) if t else ""

        def selected(self, want_blob=False):
            chosen = self.stree.selection()
            if not chosen:
                messagebox.showinfo("Saves", "Select a container or a blob first.")
                return None
            container, blob = self.save_items[chosen[0]]
            if want_blob and blob is None:
                messagebox.showinfo("Saves", "Select a blob (a row under a container).")
                return None
            return container, blob

        def describe_selection(self):
            chosen = self.stree.selection()
            if not chosen or chosen[0] not in self.save_items:
                return
            container, blob = self.save_items[chosen[0]]
            if blob is None:
                self.save_info.set(f"{container.name}: {len(container.blobs)} blob(s), newest version "
                                   f"v{container.version}, folder {container.folder}")
                return
            try:
                with open(blob.path, "rb") as f:
                    self.save_info.set(self.saves.explain(self.saves.describe(f.read())))
            except OSError as exc:
                self.save_info.set(str(exc))

        def guarded(self, action):
            """Runs a save action unless the game (or anything started here) is running."""
            if self.process is not None or game_running():
                messagebox.showwarning("Saves", "The game is running. Close it before changing saves.")
                return
            try:
                action()
            except (self.saves.SaveError, OSError) as exc:
                messagebox.showerror("Saves", str(exc))
            self.refresh_saves()

        def save_backup_all(self):
            def go():
                _d, root, backups = self.saves_paths()
                messagebox.showinfo("Saves", "Backed up to " + self.saves.backup(root, backups))
            self.guarded(go)

        def save_backup_one(self):
            def go():
                got = self.selected()
                if got:
                    _d, root, backups = self.saves_paths()
                    messagebox.showinfo("Saves", "Backed up to " + self.saves.backup(root, backups, [got[0]]))
            self.guarded(go)

        def save_restore(self):
            def go():
                _d, root, backups = self.saves_paths()
                zip_path = filedialog.askopenfilename(title="Restore from a backup",
                                                      initialdir=backups if os.path.isdir(backups) else None,
                                                      filetypes=[("Save backups", "*.zip")])
                if not zip_path:
                    return
                names = sorted(self.saves.zip_containers(zip_path))
                if not messagebox.askyesno("Restore", f"Restore {len(names)} container(s) from\n{zip_path}?\n\n"
                                           "The same containers now in your saves are replaced. The current "
                                           "saves are backed up first."):
                    return
                before = self.saves.restore(root, backups, zip_path)
                messagebox.showinfo("Saves", "Restored." + (f"\nPrevious state: {before}" if before else ""))
            self.guarded(go)

        def save_duplicate(self):
            def go():
                got = self.selected()
                if not got:
                    return
                from tkinter import simpledialog
                name = simpledialog.askstring("Duplicate", "Name of the copy (letters, digits, _ . -):",
                                              initialvalue=got[0].name + "_copy")
                if name:
                    self.saves.duplicate(self.saves_paths()[1], got[0], name.strip())
            self.guarded(go)

        def save_delete(self):
            def go():
                got = self.selected()
                if got and messagebox.askyesno(
                        "Delete", f"Delete {got[0].name}?\n\nIt is moved to the backups folder "
                        "(save-backups, deleted), not erased."):
                    messagebox.showinfo("Saves", "Moved to " + self.saves.delete(got[0], self.saves_paths()[2]))
            self.guarded(go)

        def save_export(self):
            def go():
                got = self.selected(want_blob=True)
                if got:
                    target = filedialog.asksaveasfilename(
                        initialfile=f"{got[0].name}-{got[1].name}.bin".replace(" ", "_"))
                    if target:
                        self.saves.export_blob(got[1], target)
            self.guarded(go)

        def save_import(self):
            def go():
                got = self.selected(want_blob=True)
                if not got:
                    return
                source = filedialog.askopenfilename(title="Blob file to import")
                if source and messagebox.askyesno(
                        "Import", f"Replace '{got[1].name}' of {got[0].name} with this file?\n\nThe container is "
                        "backed up first and the change is written as a new version. The header blob is not "
                        "changed: a size that no longer matches it can make the title reject the save."):
                    _d, root, backups = self.saves_paths()
                    number, _saved = self.saves.import_blob(root, backups, got[0], got[1], source)
                    messagebox.showinfo("Saves", f"Written as v{number}.")
            self.guarded(go)

        def save_view(self):
            got = self.selected(want_blob=True)
            if not got:
                return
            try:
                with open(got[1].path, "rb") as f:
                    data = f.read()
            except OSError as exc:
                messagebox.showerror("Saves", str(exc))
                return
            window = tk.Toplevel(self.root)
            window.title(f"{got[0].name} / {got[1].name} (read only)")
            window.configure(bg=BG)
            window.geometry("820x560")
            ttk.Label(window, text=self.saves.explain(self.saves.describe(data)), wraplength=780).pack(
                anchor="w", padx=12, pady=8)
            box = tk.Text(window, bg=NAV, fg=TEXT, relief="flat", font=("Consolas" if WINDOWS else "monospace", 9))
            box.pack(fill="both", expand=True, padx=12, pady=(0, 12))
            box.insert("end", self.saves.hexdump(data) + "\n\nStrings:\n" + "\n".join(self.saves.strings(data)))
            box.configure(state="disabled")

        def save_open_backups(self):
            self.open(self.saves_paths()[2])

        # ---- Tools
        def build_tools(self):
            page = self.pages["Tools"]
            inner = ttk.Frame(page, padding=(28, 22))
            inner.grid(row=0, column=0, sticky="nsew")
            ttk.Label(inner, text="Tools", font=("Segoe UI", 20, "bold")).grid(row=0, column=0, columnspan=2,
                                                                                sticky="w", pady=(0, 10))
            items = (("Fetch NVIDIA DLSS files", "Downloads about 70 MB from NVIDIA's GitHub, once.",
                      self.fetch_dlss),
                     ("Fetch RTX 20/30 frame generation", "DLSS frame generation 2x for these cards (a mod, about 60 MB).",
                      self.fetch_dlssg),
                     ("Rebuild the runtime", "d3d12\\scripts\\build-nvidia.ps1 (a few minutes).", self.rebuild),
                     ("Open the logs folder", logs_dir(), lambda: self.open(logs_dir())),
                     ("Open the screenshots folder", "The F4 menu's screenshots, else the F9 captures.",
                      self.open_screenshots))
            for row, (title, note, command) in enumerate(items, start=1):
                ttk.Button(inner, text=title, command=command, width=28).grid(row=row, column=0, sticky="w",
                                                                              pady=6)
                ttk.Label(inner, text=note, style="Muted.TLabel").grid(row=row, column=1, sticky="w", padx=14)

        def fetch_dlss(self):
            if not messagebox.askokcancel("Fetch NVIDIA DLSS files",
                                          "This downloads about 70 MB from NVIDIA's GitHub "
                                          "(DLSS and Streamline, under NVIDIA's own licences).\n\nContinue?"):
                return
            self.run_tool("get_dlss", "the DLSS download")

        def fetch_dlssg(self):
            if not messagebox.askokcancel("Fetch RTX 20/30 frame generation",
                                          "This downloads about 60 MB from GitHub: sdli1995's dlssg_for_sm86 (MIT), "
                                          "for RTX 20 and 30 cards only.\n\nContinue?"):
                return
            self.run_tool("get_dlssg", "the RTX 20/30 frame generation download")

        def fetch_fsr(self):
            if not messagebox.askokcancel("Fetch AMD FSR 3 files",
                                          "This downloads about 30 MB from AMD's GitHub (FidelityFX, under AMD's own "
                                          "licence).\n\nContinue?"):
                return
            self.run_tool("get_fsr", "the FSR 3 download")

        def rebuild(self):
            self.run_tool("build", "the runtime build")

        def run_tool(self, name, what):
            try:
                command = tool_command(name)
            except ValueError as exc:
                messagebox.showinfo("Tools", str(exc))
                return
            self.show("Play")
            self.run(command, what, what.capitalize())

        def open(self, path):
            try:
                open_folder(path)
            except OSError as exc:
                messagebox.showerror("Leonida", f"Could not open {path}: {exc}")

        def open_screenshots(self):
            shots = [d for d in screenshot_dirs() if os.path.isdir(d)]
            self.open(shots[0] if shots else screenshot_dirs()[-1])

        # ---- About
        def build_about(self):
            page = self.pages["About"]
            inner = ttk.Frame(page, padding=(28, 22))
            inner.grid(row=0, column=0, sticky="nsew")
            ttk.Label(inner, text="About", font=("Segoe UI", 20, "bold")).pack(anchor="w")
            ttk.Label(inner, text=ABOUT, wraplength=760, justify="left").pack(anchor="w", pady=(14, 0))

    root = tk.Tk()
    Launcher(root)
    root.mainloop()
    return 0


def main() -> int:
    page = os.path.join(REPO, "launcher", "serve.py")
    if "--window" in sys.argv[1:] or not os.path.isfile(page):
        return run_gui()
    sys.argv[0] = page
    runpy.run_path(page, run_name="__main__")   # ends with SystemExit
    return 0


if __name__ == "__main__":
    sys.stdout.reconfigure(errors="replace")
    raise SystemExit(main())
