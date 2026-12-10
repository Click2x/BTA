"""BTA: starts the game on the Direct3D 12 runtime with a progress window.

    python -I bta_play.py --game <folder with game_scarlett_master.exe> [--series-x] [--log] [--no-build]
                          [--play-args "<more PowerShell arguments for scripts/play-d3d12.ps1>"]

A window opens at once and follows what happens before the game's own window appears: building the runtime
(d3d12/scripts/build-nvidia.ps1: seconds when it is up to date), checking the game's shaders, preparing the opening's
shaders for this graphics card, starting the game. It closes when the game's window is on screen and stays open with
the message when something fails. Everything the scripts print goes to this console and to a log
(%LOCALAPPDATA%\\Leonida\\logs\\bta-play-<time>.log). Standard library only (tkinter).

The scripts mark their steps with lines of their own: `@@stage <id> <text>`, `@@shaders <done>` and
`@@pipelines <done> <total>`; the human lines beside them are read too.
"""
import argparse
import ctypes
import os
import queue
import re
import subprocess
import sys
import threading
import time
import gc
import tkinter as tk

ROOT = os.path.dirname(os.path.abspath(__file__))
SHADERS_TOTAL = 25675  # the shader archive's programs that translate (2026-11-29); only the bar's scale
BANNER = os.path.join(ROOT, "docs", "banana", "progress_banner.png")
BG, PANEL, YELLOW, PINK, TEXT, DIM = "#1a1524", "#241d33", "#ffd23f", "#ff5caa", "#ececf0", "#a0a0aa"

STAGES = {
    "build": "Building the runtime",
    "shaders": "Checking the game's shaders",
    "pipelines": "Preparing the opening's shaders for your graphics card",
    "starting": "Starting the game",
}


def game_window_up():
    """Whether the game's own window is on screen (its title starts with "Americas | Leonida")."""
    if os.name != "nt":
        return False
    from ctypes import wintypes
    u = ctypes.windll.user32
    found = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)
    def cb(h, _):
        n = u.GetWindowTextLengthW(h)
        if n and u.IsWindowVisible(h):
            buf = ctypes.create_unicode_buffer(n + 1)
            u.GetWindowTextW(h, buf, n + 1)
            if buf.value.startswith("Americas | Leonida"):
                found.append(h)
                return False
        return True

    u.EnumWindows(cb, 0)
    return bool(found)


class Progress:
    """What the window shows; filled by the reader thread through a queue."""

    def __init__(self):
        self.stage = "build"
        self.text = STAGES["build"]
        self.done = None
        self.total = None
        self.started = time.time()
        self.stage_started = time.time()
        self.error = None
        self.last_line = ""


def read_line(line, pr):
    """Updates `pr` from one line of the scripts' output."""
    line = line.strip()
    if not line:
        return
    pr.last_line = line
    m = re.match(r"@@stage (\S+) (.*)", line)
    if m:
        pr.stage, pr.text = m.group(1), m.group(2)
        pr.done = pr.total = None
        pr.stage_started = time.time()
        return
    m = re.match(r"@@shaders (\d+)", line)
    if m:
        pr.done, pr.total = int(m.group(1)), SHADERS_TOTAL
        return
    m = re.match(r"@@pipelines (\d+) (\d+)", line)
    if m:
        pr.done, pr.total = int(m.group(1)), int(m.group(2))
        return
    m = re.search(r"(\d+) to make", line)
    if m and pr.stage == "pipelines":
        pr.done, pr.total = 0, int(m.group(1))
        return
    if line.startswith("Compiling ") or line.startswith("   Compiling "):
        pr.text = STAGES["build"] + ": " + line.split()[1]
    if (re.search(r"(?i)\berror\b|\bfailed\b|No build and no cargo", line)
            and not line.lstrip().startswith(("warning", "Compiling"))):
        pr.error = pr.error or line


def run(cmds, env, log, q, after_cmd=None, after=None):
    """Runs the commands one after the other, passing each output line to the queue and the log; `after()` once
    `after_cmd` has gone through."""
    for cmd in cmds:
        try:
            p = subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                 text=True, encoding="utf-8", errors="replace", bufsize=1)
        except OSError as e:
            q.put(("fail", str(e)))
            return
        for line in p.stdout:
            sys.stdout.write(line)
            log.write(line)
            log.flush()
            q.put(("line", line))
        code = p.wait()
        if code != 0:
            q.put(("fail", "stopped with code %d" % code))
            return
        if cmd is after_cmd:
            after()
    q.put(("end", None))


def window(q, pr):
    root = tk.Tk()
    root.title("BTA")
    root.configure(bg=BG)
    root.resizable(False, False)
    try:
        img = tk.PhotoImage(file=BANNER)
        tk.Label(root, image=img, bg=BG, bd=0).pack()
        root._img = img
    except tk.TclError:
        tk.Label(root, text="BTA", font=("Segoe UI Black", 26), fg=YELLOW, bg=BG).pack(pady=16)
    tk.Frame(root, height=4, bg=YELLOW).pack(fill="x")
    body = tk.Frame(root, bg=PANEL, padx=28, pady=20)
    body.pack(fill="both")
    stage = tk.Label(body, font=("Segoe UI Semibold", 15), fg=TEXT, bg=PANEL, anchor="w", width=56)
    stage.pack(fill="x")
    bar = tk.Canvas(body, height=22, bg="#3a3150", highlightthickness=0, width=660)
    bar.pack(fill="x", pady=(12, 6))
    detail = tk.Label(body, font=("Segoe UI", 11), fg=DIM, bg=PANEL, anchor="w")
    detail.pack(fill="x")
    note = tk.Label(body, font=("Segoe UI", 10), fg=DIM, bg=PANEL, anchor="w", justify="left", wraplength=660,
                    text="The first start after an update prepares more; later starts take a minute or two.")
    note.pack(fill="x", pady=(10, 0))
    state = {"end": False, "closing_at": None, "pulse": 0}

    def tick():
        while True:
            try:
                kind, value = q.get_nowait()
            except queue.Empty:
                break
            if kind == "line":
                read_line(value, pr)
            elif kind == "fail":
                pr.error = pr.error or value
            elif kind == "end":
                state["end"] = True
        w = bar.winfo_width() or 660
        bar.delete("all")
        if pr.error:
            stage.config(text="Something went wrong", fg=PINK)
            detail.config(text=pr.error[:110])
            note.config(text="The full output is in this console and in the log. Close this window when done.")
            bar.create_rectangle(0, 0, w, 22, fill=PINK, width=0)
        else:
            stage.config(text=pr.text)
            elapsed = time.time() - pr.stage_started
            if pr.total:
                frac = min(1.0, (pr.done or 0) / max(1, pr.total))
                bar.create_rectangle(0, 0, int(w * frac), 22, fill=YELLOW, width=0)
                eta = ""
                if pr.done and frac < 1 and elapsed > 5:
                    left = elapsed / frac * (1 - frac)
                    eta = "   about %d:%02d left" % (left // 60, left % 60)
                detail.config(text="%s of %s%s" % (format(pr.done or 0, ","), format(pr.total, ","), eta))
            else:
                state["pulse"] = (state["pulse"] + 12) % (w + 160)
                x = state["pulse"] - 160
                bar.create_rectangle(max(0, x), 0, min(w, x + 160), 22, fill=YELLOW, width=0)
                detail.config(text="%d:%02d" % (elapsed // 60, elapsed % 60))
            if game_window_up():
                if state["closing_at"] is None:
                    state["closing_at"] = time.time() + 2
                    stage.config(text="The game is on screen. Have fun!")
            if state["closing_at"] and time.time() >= state["closing_at"]:
                root.destroy()
                return
            if state["end"] and not pr.error and state["closing_at"] is None:
                root.destroy()
                return
        root.after(150, tick)

    root.after(150, tick)
    root.mainloop()
    # Let the banner image go here, on the thread that owns Tk: if the garbage collector frees it later on the worker
    # thread, Tcl aborts the whole launcher ("Tcl_AsyncDelete: async handler deleted by the wrong thread") and the
    # game loses its console pipe.
    root._img = None
    img = None
    gc.collect()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--game", required=True, help="the folder with game_scarlett_master.exe")
    ap.add_argument("--series-x", action="store_true", help="the Series X profile (sharper, much slower)")
    ap.add_argument("--log", action="store_true", help="the game writes its log too (play-d3d12.ps1 -Log)")
    ap.add_argument("--no-build", action="store_true", help="skip the runtime build step")
    ap.add_argument("--data", default="", help="another data folder (play-d3d12.ps1 -Data); its saves and checkpoints are used")
    ap.add_argument("--play-args", default="", help="more arguments for scripts/play-d3d12.ps1, as PowerShell text")
    start = ap.add_mutually_exclusive_group()
    start.add_argument("--checkpoint", help="start from this checkpoint of the save library (bta_saves.py list)")
    start.add_argument("--new-game", action="store_true", help="start the story from the beginning (saves set aside)")
    a = ap.parse_args()
    if ROOT not in sys.path:
        sys.path.insert(0, ROOT)  # `python -I` leaves the script's own folder out
    import bta_saves
    if a.data:
        bta_saves.use(a.data)
    # The saves as they are now go into the library first (the last 10 are kept), then the start point is set.
    try:
        if os.path.isdir(bta_saves.saves_dir()) and not (a.checkpoint or a.new_game):  # those two copy them first themselves
            try:
                bta_saves.snapshot("before play", auto=True)
            except (OSError, RuntimeError) as e:  # a plain start is not held up by a failed safety copy (a stuck leonida.exe, a full disk)
                print("saves: the copy before play was not made (starting anyway):", e)
        if a.checkpoint:
            bta_saves.restore(a.checkpoint)
        elif a.new_game:
            bta_saves.new_game()
    except (OSError, RuntimeError) as e:
        print("saves: not done:", e)
        return 1

    # BTA's own folder, apart from other Leonida-based builds' logs (2026-12-01).
    logs = os.path.join(os.environ.get("LOCALAPPDATA", ROOT), "BananaTheftAuto", "logs")
    os.makedirs(logs, exist_ok=True)
    log = open(os.path.join(logs, "bta-play-%s.log" % time.strftime("%m%d-%H%M%S")), "w", encoding="utf-8", newline="\n")
    env = os.environ.copy()
    if a.new_game:  # only a run from the beginning sets the order shaders are prepared in
        env["LEONIDA_RUN_START"] = "new"
    elif a.checkpoint:
        env.setdefault("LEONIDA_RUN_START", "save: " + a.checkpoint)
    try:  # the build id the game window's title shows, as the menu shows it ("2026.11.29-88d982e1f")
        import bta_update
        env.setdefault("LEONIDA_BUILD_ID", bta_update.build_id(ROOT))
    except Exception:
        pass
    cargo_bin = os.path.join(os.path.expanduser("~"), ".cargo", "bin")
    if os.path.isdir(cargo_bin):
        env["PATH"] = cargo_bin + os.pathsep + env.get("PATH", "")
    ps = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass"]
    cmds = []
    if not a.no_build:
        cmds.append(ps + ["-Command", "Write-Host '@@stage build Building the runtime'; & '%s'" %
                          os.path.join(ROOT, "d3d12", "scripts", "build-nvidia.ps1")])
    game = a.game.replace("'", "''")
    data = "-Data '%s'" % a.data.replace("'", "''") if a.data else ""
    play = "& '%s' -Game '%s' %s %s %s %s" % (os.path.join(ROOT, "scripts", "play-d3d12.ps1"), game, data,
                                               "-SeriesX" if a.series_x else "-SeriesS", "-Log" if a.log else "", a.play_args)
    cmds.append(ps + ["-Command", play])

    q = queue.Queue()
    pr = Progress()
    # BTA: the desktop icon that opens the menu, once the runtime's first build has gone through (bta_shortcut.py).
    def icon():
        try:
            import bta_shortcut
            made = bta_shortcut.make()
            if made:
                q.put(("line", "Made the desktop icon: " + made + "\n"))
        except Exception:
            pass
    worker = threading.Thread(target=run, args=(cmds, env, log, q, None if a.no_build else cmds[0], icon), daemon=True)
    worker.start()
    window(q, pr)
    worker.join()  # the game runs on; this console shows its output until it ends
    log.close()
    return 1 if pr.error else 0


if __name__ == "__main__":
    sys.exit(main())
