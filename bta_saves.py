"""BTA: a library of the game's own saves, for starting test runs at a story point.

The Direct3D 12 runtime keeps the game's saves under %LOCALAPPDATA%\\Leonida\\d3d12\\data\\<title>\\saves (the folder
scripts/play-d3d12.ps1 uses). This module only copies those folders whole: a checkpoint is a copy of the saves folder
as the game left it, with a name. It never opens, reads or changes what is inside a save.

    python -I bta_saves.py list
    python -I bta_saves.py snapshot "after the robbery"
    python -I bta_saves.py restore "after the robbery"
    python -I bta_saves.py new-game        # keeps the profile and settings, sets the story saves aside
    python -I bta_saves.py import <data folder> "name"   # another data folder's saves, e.g. an older test run

Every restore and new game first copies the current saves into the library (auto-...), so nothing is lost. Nothing
here runs while the game is running. Standard library only.
"""
import datetime as dt
import json
import os
import re
import shutil
import subprocess
import sys

TITLE = "7952987A"
BASE = os.path.join(os.environ.get("LOCALAPPDATA", os.path.expanduser("~")), "Leonida", "d3d12")
# BTA's own saves folder (scripts/play-d3d12.ps1, -Saves) since 2026-12-01.
DATA = os.path.join(os.environ.get("LOCALAPPDATA", os.path.expanduser("~")), "BananaTheftAuto", "data")
LIBRARY = os.path.join(BASE, "checkpoints")
AUTO_KEEP = 10
# Saves that are the player's profile and settings, not story progress (kept by a new game).
PROFILE = ("Player~", "SettingsProfileSettings~")


def use(folder):
    """Another data folder than the default (play-d3d12.ps1 -Data): its saves are in <folder>\\data, its library in
    <folder>\\checkpoints."""
    global BASE, DATA, LIBRARY
    BASE, DATA, LIBRARY = folder, os.path.join(folder, "data"), os.path.join(folder, "checkpoints")


def saves_dir(data=None):
    return os.path.join(data or DATA, TITLE, "saves")


def game_running():
    """Whether the runtime is running (copying saves under a running game could take a half-written one)."""
    if os.name != "nt":
        return False
    r = subprocess.run(["tasklist", "/FI", "IMAGENAME eq leonida.exe", "/NH"], capture_output=True, text=True)
    return "leonida.exe" in r.stdout.lower()


def _slots(folder):
    """The save folders inside a saves folder (their names, e.g. SARC0015~f3ad...)."""
    found = []
    for dirpath, dirnames, _files in os.walk(folder):
        for d in dirnames:
            if "~" in d:
                found.append((d, os.path.join(dirpath, d)))
        if any("~" in d for d in dirnames):
            dirnames[:] = [d for d in dirnames if "~" not in d]
    return found


def _newest(folder):
    newest = 0.0
    for dirpath, _d, files in os.walk(folder):
        for f in files:
            newest = max(newest, os.path.getmtime(os.path.join(dirpath, f)))
    return newest


def _safe_name(name):
    name = re.sub(r"[^\w .-]", "_", name).strip(" .")
    return name or "checkpoint"


def checkpoints():
    """[(name, info)] newest first; info has created, story_saved (when the game last wrote a story save), slots."""
    out = []
    if not os.path.isdir(LIBRARY):
        return out
    for name in os.listdir(LIBRARY):
        meta = os.path.join(LIBRARY, name, "checkpoint.json")
        if os.path.isfile(meta):
            with open(meta, encoding="utf-8") as f:
                out.append((name, json.load(f)))
    return sorted(out, key=lambda x: x[1].get("created", ""), reverse=True)


def snapshot(name, auto=False, data=None):
    """Copies the current saves (or those of another data folder) into the library under `name` (made unique).
    Returns the folder's name."""
    src = saves_dir(data or DATA)
    if not os.path.isdir(src):
        raise FileNotFoundError("no saves yet: " + src)
    if game_running():
        raise RuntimeError("close the game first")
    stamp = dt.datetime.now().strftime("%Y%m%d-%H%M%S")
    folder = ("auto-" if auto else "") + _safe_name(name) + "-" + stamp
    dst = os.path.join(LIBRARY, folder)
    shutil.copytree(src, os.path.join(dst, "saves"))
    slots = _slots(src)
    story = [s for s, _p in slots if not s.startswith(PROFILE)]
    story_time = max((_newest(p) for s, p in slots if not s.startswith(PROFILE)), default=0.0)
    info = {"name": name, "created": dt.datetime.now().isoformat(timespec="seconds"), "auto": auto,
            "story_saved": dt.datetime.fromtimestamp(story_time).isoformat(timespec="seconds") if story_time else "none",
            "slots": [s for s, _p in _slots(src)], "story_slots": story}
    with open(os.path.join(dst, "checkpoint.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(info, f, indent=1)
    if auto:
        prune_auto()
    return folder


def prune_auto(keep=AUTO_KEEP):
    autos = [n for n, i in checkpoints() if i.get("auto")]
    for n in autos[keep:]:
        shutil.rmtree(os.path.join(LIBRARY, n), ignore_errors=True)


def _replace_saves(with_folder):
    dst = saves_dir()
    if os.path.isdir(dst):
        shutil.rmtree(dst)
    shutil.copytree(with_folder, dst)


def restore(name):
    """Makes a checkpoint the current saves (the current ones go into the library first)."""
    folder = os.path.join(LIBRARY, name, "saves")
    if not os.path.isdir(folder):
        raise FileNotFoundError("no checkpoint called " + name)
    if game_running():
        raise RuntimeError("close the game first")
    if os.path.isdir(saves_dir()):
        snapshot("before restore", auto=True)
    _replace_saves(folder)


def new_game():
    """The next start begins the story: the profile and settings stay, story saves go into the library first."""
    if game_running():
        raise RuntimeError("close the game first")
    src = saves_dir()
    if not os.path.isdir(src):
        return
    snapshot("before new game", auto=True)
    for slot, path in _slots(src):
        if not slot.startswith(PROFILE):
            shutil.rmtree(path)


def main(argv):
    if not argv or argv[0] not in ("list", "snapshot", "restore", "new-game", "backup", "import"):
        print(__doc__)
        return 2
    cmd = argv[0]
    try:
        if cmd == "list":
            for name, info in checkpoints():
                print("%-45s story saved %s%s" % (name, info.get("story_saved", "?"), "  (auto)" if info.get("auto") else ""))
        elif cmd == "snapshot":
            print("saved as", snapshot(" ".join(argv[1:]) or "checkpoint"))
        elif cmd == "import":  # import <data folder> <name>: the saves of another data folder (an older test run)
            print("saved as", snapshot(" ".join(argv[2:]) or "imported", data=argv[1]))
        elif cmd == "backup":
            print("saved as", snapshot("before play", auto=True))
        elif cmd == "restore":
            restore(" ".join(argv[1:]))
            print("restored", " ".join(argv[1:]))
        elif cmd == "new-game":
            new_game()
            print("the next start begins a new game")
    except (OSError, RuntimeError) as e:
        print("not done:", e)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
