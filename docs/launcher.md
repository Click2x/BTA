# The launcher

`Launcher.bat` opens BTA's launcher: PLAY, the presets, a viewer for saves and checkpoints, mods,
captures, tools and settings. It needs Python 3.12 or newer and nothing else (standard library only). On Linux:
`python3 tools/leonida_launcher.py`.

It is a page (`launcher/index.html`) with a small server behind it (`launcher/serve.py`, on 127.0.0.1 only), opened in a
window of its own (Edge or Chrome in app mode, else the default browser). The settings, the command lines and the
lists are functions of `tools/leonida_launcher.py`. `Launcher.bat --window` opens the older Tkinter window instead.

## Play

- **Where to start**: Continue (the latest save), New game, or a checkpoint of the library: the same three as the
  guided menu (`Leonida.bat`). PLAY runs `bta_play.py` like the menu does, which brings the build up to date, shows
  the progress window and runs `scripts\play-d3d12.ps1` with the options of Settings. Before a new game or a
  checkpoint the saves are also copied to a ZIP (`save-backups`): the checkpoint library keeps only its last ten
  automatic copies, the ZIPs stay.
- **First run**: until the game folder is chosen and the runtime is built, the page lists the steps. If the guided menu
  knows the game folder already, one click takes it over. The files offered are those of this PC's card: NVIDIA's DLSS
  files (RTX), the frame generation mod (RTX 20 and 30), AMD's FSR 3 files (the others). Nothing is downloaded without
  a second click.
- Stop ends the game and everything it started, after a question.

## Presets

| | Low | Medium | High |
|---|---|---|---|
| Picture | Series S: 720 lines, to 1080 by DLSS (RTX) or stretched | Series X: 720 to 1440 lines, the game picks | Series X, always 1440 lines |
| Switches | `-SeriesS` | `-SeriesX` (the default start) | `-SeriesX -Resolution 1440` |
| Frame generation | 2x | 2x | 2x |
| Frames shown a second | 44 | 40 | 42 |
| Slowest 1% (ms) | 49 | 50 | 44 |
| RAM of the game | 21.4 GB | 22.9 GB | 24.2 GB |
| Card memory of the game | 8.5 GB | 9.4 GB | 11.5 GB |
| Card load | 84% | 81% | 91% |

- **The numbers** are one run of 40 seconds each after a first one that still prepared shaders, standing still at one spot, on
  one PC (RTX 3090 24 GB, 64 GB of RAM, 9 Dec 2026). The three speeds are too close to rank: what differed for certain is the
  memory and, for High, the card's load. A card with less memory holds less of the game and may use less than these.
- No preset uses a `-Dlss` mode: on Series X the world is not lit with one.
- **The title's own detail settings are left alone.** Grass, draw distance and surface detail in its settings file changed neither
  the picture nor the speed in our tests (9 Dec 2026), so no preset touches them.
- **The in-game F1 menu wins**: what it saved (`d3d12\leonida-settings.txt`) is laid over the launcher's options. The
  page says when it holds something a preset decides, and can set that file aside (renamed, not deleted).
- **The suggestion** is a rule of thumb, not a measurement: Medium from 10 GB on the card and 24 GB of RAM, Low below. High is
  never suggested: it needs the most memory and works the card hardest.
- **Credit**: named levels picked by PC are the idea of Leila (dev.tshado.leila v2.0.0, GPL-3.0-or-later).

## Saves

A viewer: nothing on the page changes a save. The only button that writes is Back up, which makes a ZIP beside the
saves.

- **Read**: from the plain header of each save its title, which names the story point, whether it is an autosave, and the
  time the game saved it; the size and slot from the files. The same for every checkpoint of the library.
- **Not decoded**, and so not shown: play time, money and progress in percent. They are in the packed part of a story save
  (below).
- **Where**: the game's saves and its own settings are in `%LOCALAPPDATA%\BananaTheftAuto\data` (`-Saves` of
  `play-d3d12.ps1`), backups in `%LOCALAPPDATA%\BananaTheftAuto\save-backups`, the checkpoint library in
  `%LOCALAPPDATA%\Leonida\d3d12\checkpoints` (`bta_saves.py`), logs in `%LOCALAPPDATA%\BananaTheftAuto\logs`. With a data
  folder chosen in Settings: `<folder>\data`, `<folder>\save-backups`, `<folder>\checkpoints`. (Until 9 Dec 2026 the
  launcher looked for saves and logs under `Leonida`, where they were before 1 Dec.)
- The older window (`--window`) can also restore, duplicate, delete, export and import.

## Settings, Tools, Mods, Captures

- **Settings**: the folders and the switches of `play-d3d12.ps1`, saved as you change them in
  `%APPDATA%\Leonida\launcher.json` (Linux: `~/.config/leonida/launcher.json`). Unknown or mistyped keys are ignored. On
  Linux only the game folder and the console profile count.
- **Tools**: the dry run, the three downloads (`d3d12\Get-NVIDIA-DLSS.cmd`, `Get-DLSS-FrameGen-RTX20-30.cmd`,
  `Get-AMD-FSR.cmd`), rebuilding the runtime, the logs folder. One runs at a time.
- **Mods**: the `mods\*\mod.json` of the mods folder; a switch writes the enabled flag as `tools/leonida_mods.py` does.
- **Captures**: the F9 captures and the F4 menu's screenshots, read at run time.

## Looking at it without the game, and the tests

`python -I launcher/serve.py --no-run --no-window --stay --no-art --port 8771 --settings <a settings file>` serves the page
and starts nothing: PLAY and the tools print the command they would run. With a `data_dir` in that settings file, saves
and checkpoints are looked for there.

`python -I tests/test_leonida_launcher.py`, `tests/test_launcher_serve.py` and `tests/test_leonida_saves.py` cover the
settings, the presets, the command lines, the server and the save viewer, on made-up
files in temporary folders.

- Who may ask: a request must name this machine in Host and carry the token written into the page for that run (a
  header for `/api`, a cookie for pictures and the event stream). Mods, saves, checkpoints and captures are named by
  folder, name or index, never by path.
- Behind the pages is a sunset the page draws, unless Settings has a picture of your own or asks for the game's key art.
  That is fetched from rockstargames.com once, when asked for, and kept in `%APPDATA%\Leonida`; the request names a plain
  browser and nothing about you. It is never part of the repository.

## Saves: what the bytes are, and what is not edited

- **Layout.** A container's folder is its name with every byte but letters, digits, `-` and `_` written `%XX` (cut at
  100 characters), `~`, and the 64-bit FNV-1a of the exact name in 16 hex digits. Inside, the highest `v<N>` whose
  `manifest` parses is the container; the manifest is u32-LE-length-prefixed strings: container name, display name,
  then the blob names, and blob `i` is the file `i`. The runtime writes a new version as `v<N>.new` and one rename
  commits it, and drops older versions the next time it opens the container. Duplicate therefore writes a folder
  with the new name's hash and a manifest naming it; any change to a blob is written the same way, as a new `v<N+1>`
  beside the old one, after a backup.
- **Blobs.** Every container measured has two: `Save Game Data` and `Save Game Header` (296 bytes). `Save Game Data`
  is an `ASAV` file ([saves.md](saves.md)). The profile and settings containers are plain ASAV (mode 1: the body is
  the record or hash-keyed JSON text, entropy 0.4 to 4.6 bits per byte). The story-save containers are mode 3 and their
  body has an entropy of 8.00: compressed or encrypted, and no format note in `docs/` names an algorithm for it.
- **Editing.** The launcher shows a packed save as "this save is packed (compressed or encrypted); editing is not
  supported" and does not try to decode, decompress or work around it. For the plain ones the ASAV header carries a
  checksum at 0x160 whose algorithm is open (docs/saves.md), and the header blob repeats the size, so the launcher
  does not edit values: that would write saves the title may reject, on the strength of a guess. What the older window offers is
  replacing a whole blob with a file you changed yourself (export, change, import), with the backup and the new
  version described above; a changed size no longer matches the header blob, which the page warns about.
- Nothing from a real save is in the repository: `tests/test_leonida_saves.py` builds its own fake trees.
