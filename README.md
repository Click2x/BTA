<p align="center"><img src="docs/banana/banner.svg" alt="BTA" width="100%"></p>
<p align="center"><a href="https://discord.gg/ppNRZDSda"><img src="docs/banana/discord_banner.svg" alt="Watch the dev live: join the Part Time Heroes on Discord (discord.gg/ppNRZDSda)" width="100%"></a></p>

# BTA

**BTA** is a compatibility layer that runs an Xbox Series title natively on Windows from files you supply. It is built on
**Leonida** and its Direct3D 12 runtime (`d3d12/`, which grew from [VIctory](https://github.com/Marvisak/VIctory)); see
[Credits](#credits). On top of that runtime, BTA adds a guided Windows menu that finds your own copy, checks your PC, offers
the tools it needs (asking first), builds the runtime and starts it, along with our own speed and picture work.

**This repository contains no game files, code or assets.** You need your own copy. BTA is not affiliated with or endorsed
by the game's developer or publisher. Never share your game files or anything built from them.

> [!TIP]
> **Watch the build live: join the Part Time Heroes on Discord → https://discord.gg/ppNRZDSda**

## Where it stands

9 Dec 2026. Measured on the author's PC (Core i7-12700K, 64 GB DDR4-3200, RTX 3090 24 GB, Resizable BAR off), on a controlled boat
drive, with PresentMon counting the frames that reach the screen:

| Setting | Rendered fps | Shown fps |
|---|---|---|
| Series X profile, 720p rendered, card memory off | 23.3 | 23.3 (no frame generation) |
| Series X profile, 720p, card memory on (default) | 27.4 | 27.4 (no frame generation) |
| Series S profile, 720p, card memory on (default) | **29.4** | 29.4 (no frame generation) |
| **Series X, the title's own dynamic resolution from 720 (the default)**, card memory on (default) | ~25 | **~56** with DLSS frame generation 2x\* |
| Series X, **4K output from a 1440p render**, card memory on (default) | 23.4 (8-minute drive, no crashes) | 23.4 (no frame generation) |

\* **Frame generation defaults to DLSS 2x wherever it can run.** RTX 40 and 50 cards have it built in. On RTX 20 and 30
cards, the menu offers to download sdli1995's [dlssg_for_sm86](https://github.com/sdli1995/dlssg_for_sm86) (MIT, the exact
release we tested, checked by hash; BTA doesn't ship it), or run `d3d12\Get-DLSS-FrameGen-RTX20-30.cmd`. Other cards use FSR 3
frame generation.

- **The title's own dynamic resolution works the way it does on the console (default).** The title sees how long the
  graphics card really takes (its own in-game performance reader), so it picks its rendered height frame by frame, from 720
  lines up to 1440. Before this, it was told the card took no time.
- **More of the title's memory lives on the graphics card (default on cards with 20 GB or more to use)**: +18% while driving
  on an RTX 3090. It uses a lot of video memory (about 20 GB of 24 on the Series X profile). Smaller cards stay without it:
  on an RTX 4060 Ti even 1 GB of it made frames slower.
- **Frame generation is cleaner.** Smearing around moving people and objects on the Series X picture path is fixed.
- Earlier this week: the title's graphics heap is fed from its own write notices (+4.6% rendered), and its draw arguments
  are trusted where safe.

### Working on now

- **30 fps rendered** at Series X settings, without frame generation.
- **Picture faults**: dark ground under dense trees, and the rare one-frame flash.
- **Further into the story.**

How we got here, problem by problem: **[DEVLOG.md](DEVLOG.md)**. Status by date: **[PROGRESS.md](PROGRESS.md)**. Community
updates: **[ANNOUNCEMENTS.md](ANNOUNCEMENTS.md)**.

<p align="center">
<img src="docs/banana/journey.svg" width="49%" alt="Where we are: boots, first picture, menus, loading screens, the world picture, a clean picture and the playable opening done; further and faster now; 30 fps ahead">
<img src="docs/banana/fps_goal.svg" width="49%" alt="Road to 30 fps">
</p>

## Quick start

<p align="center"><img src="docs/banana/install.svg" width="90%" alt="How to install: 1, open Terminal (not as administrator) and go to a drive with space; 2, git clone --recursive https://github.com/Click2x/BTA; 3, cd BTA then .\Leonida.bat, and choose Play"></p>

```powershell
git clone --recursive https://github.com/Click2x/BTA
```

Then double-click `Leonida.bat` and choose **Play**. If you don't have Python 3.12 or newer, it offers to install it for your
user account only (no admin needed). The menu then offers Rust and the C++ build tools if they're missing. The first start builds the
runtime and translates the shaders, which takes about 10 minutes. Later starts take a minute or two.

For DLSS and frame generation, double-click these once. Each fetches its maker's own files, and the game runs without them:
- `d3d12\Get-NVIDIA-DLSS.cmd`: NVIDIA's DLSS files, about 70 MB from NVIDIA's GitHub. For NVIDIA RTX cards.
- `d3d12\Get-AMD-FSR.cmd`: AMD's FSR 3 frame generation files, about 30 MB from AMD's GitHub. With them, frame generation is
  on by default on cards that can't run DLSS's (AMD and GTX cards, and RTX 20 and 30 without the mod above). `-NoFrameGen`
  turns it off.

On an NVIDIA card, if the game closes by itself with error `0x887A0005`, double-click
`d3d12\Set-NVIDIA-ShaderHeap.cmd` once. It raises the driver's shader heap for `leonida.exe` from 512 MB to 2048 MB,
which other projects found to stop most of these crashes. Add `remove` to undo it.

To update later, choose **Update** in the menu (step by step: **[UPDATING.md](UPDATING.md)**). A copy downloaded as a ZIP
can't update itself, so clone it with git once, as above. Clones of the old address still update: GitHub forwards it here.

## What you need

- **Your own copy** of the Xbox Series package, version 1.0.2.1, with its files readable on disk.
- **Windows 10 or 11, x64**, a CPU with AVX2.
- **A Direct3D 12 graphics card with shader model 6.6 and mesh shaders.** 16 GB or more of video memory and 32 GB or more
  of RAM to play comfortably. Our launch settings are tuned for NVIDIA.
- **No BIOS changes.** Resizable BAR is not needed; all numbers above were measured with it off.

## What this repository adds

- `Leonida.bat` and `leonida_menu.py`: the guided menu (**[README_MENU.md](README_MENU.md)**).
- `Launcher.bat`: the launcher. Pick Low, Medium or High, start the title, and look through your saves
  (**[docs/launcher.md](docs/launcher.md)**).
- **Play**: builds the Direct3D 12 runtime from this folder (seconds when nothing changed) and starts the title.
- **Shaders prepared ahead**: the opening is prepared before the window opens, and the rest in the background while you play.
- **Update** (`bta_update.py`): checks your copy against this repository, lists what's new, updates it safely (your own
  edits are kept) and rebuilds only what changed.
- Our own runtime changes for speed and picture. Everything else is Leonida's, with its full history.

## Credits

This repository contains Leonida's complete git history, so every commit keeps its original author (`git shortlog -sn`).
The recompilation work belongs to them, not to this repository's additions.

- **[ubiquitarianism/leonida](https://github.com/ubiquitarianism/leonida)** and its contributors: the project this is built
  on, and its maintainers' continuation of the original Leonida by NotRexed and contributors.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its forks: the Direct3D 12 runtime.
  [d3d12/README.md](d3d12/README.md) lists every project whose work was taken, and each such commit names its source.
- **larp** by CNF: the graphics heap feed method, and the NVIDIA shader heap setting (from Darner).
- **[rpf9-explorer](https://github.com/breadbbbb/rpf9-explorer)** by breadbbbb (git submodule), Mesa, libHttpClient, LLVM
  and SPIRV-Tools.
- NVIDIA's DLSS/Streamline and AMD's FidelityFX files are fetched from their makers by the `Get-*.cmd` scripts under their
  own licences. This repository doesn't carry them.
- **The menu, artwork and BTA's own changes**: Click2x, written with the help of Claude (AI-assisted).

All trademarks belong to their owners. This is an unofficial project, not affiliated with or endorsed by the game's
developer or publisher.

## License

GPL-3.0-or-later, the same as Leonida. See [LICENSE](LICENSE). Third-party code keeps its own license.
