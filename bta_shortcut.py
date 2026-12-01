"""Banana Theft Auto: the desktop icon that opens the menu (Leonida.bat), made once after the first build.

Made by Play after the runtime has been built (bta_play.py), and from the menu's Settings on request. Once made it
is not made again by itself, so an icon you delete stays deleted. Windows only."""
import os
import subprocess

ROOT = os.path.dirname(os.path.abspath(__file__))
NAME = "Banana Theft Auto.lnk"


def marker():
    """The file that says the icon was made once (in the runtime's own folder, beside its logs)."""
    return os.path.join(os.environ.get("LOCALAPPDATA", ROOT), "Leonida", "desktop-icon-made")


def make(force=False):
    """Puts the icon on the desktop (the user's own, OneDrive's included). Returns its path, or None when it was made
    before (and `force` is not set), on other systems, or when Windows refused."""
    if os.name != "nt" or (not force and os.path.exists(marker())):
        return None
    q = lambda s: s.replace("'", "''")
    script = (
        "$d = [Environment]::GetFolderPath('Desktop'); $l = Join-Path $d '%s'; "
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($l); "
        "$s.TargetPath = '%s'; $s.WorkingDirectory = '%s'; $s.IconLocation = '%s,0'; "
        "$s.Description = 'Banana Theft Auto: play, update and settings'; $s.Save(); $l"
        % (q(NAME), q(os.path.join(ROOT, "Leonida.bat")), q(ROOT), q(os.path.join(ROOT, "docs", "banana", "bta.ico"))))
    try:
        out = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
                             capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return None
    path = out.stdout.strip().splitlines()[-1] if out.returncode == 0 and out.stdout.strip() else None
    if path and os.path.exists(path):
        os.makedirs(os.path.dirname(marker()), exist_ok=True)
        with open(marker(), "w", encoding="utf-8", newline="\n") as f:
            f.write(path + "\n")
        return path
    return None


if __name__ == "__main__":
    print(make(force=True) or "not made")
