<p align="center"><img src="docs/banana/banner.svg" alt="Banana Theft Auto" width="100%"></p>
<p align="center"><a href="https://discord.gg/ppNRZDSda"><img src="docs/banana/discord_banner.svg" alt="Watch the dev live: join the Part Time Heroes on Discord (discord.gg/ppNRZDSda)" width="100%"></a></p>

# Banana Theft Auto

A standalone project built on **Leonida**, which runs the Xbox Series version of Grand Theft Auto VI (package 1.0.2.1) on a
Windows PC from your own copy, and which is itself a continuation of an earlier project (see Credits). Since 29 Nov 2026 it plays
on **Leonida's Direct3D 12 runtime** (`d3d12/`, which grew from VIctory). This repository adds a guided Windows menu that finds
your own copy of the game, checks your PC, offers the tools it needs (asking first), builds the runtime and starts the game, plus
our own additions (shaders prepared ahead in the background while you play). It does not contain, download or share any game files.

> [!TIP]
> **Watch the build live: join the Part Time Heroes on Discord → https://discord.gg/ppNRZDSda**
> It's the community where the Banana Theft Auto build is streamed, with progress posted as it happens.

> **Status (2026-12-01): a steady 30 fps on screen.** On the author's PC (RTX 3090, Series S profile) the game now
> renders 15 frames a second and AMD's FSR 3 frame generation shows 30, evenly paced (measured with PresentMon on the boat
> ride: 29.4 frames a second on the display, 33 ms apart typically). That's on by default with DLSS and frame generation,
> and it uses about a quarter less CPU than running uncapped. To be exact: the game reacts at the rendered 15. The story
> plays from the prison to the safe house, and the pools of water, the sky and the cinematic bars now look right.

### What we're working on now

- **Speed.** A steady 30 shown; the next goal is 30 *rendered*. The remaining short hitches come first.
- **Picture faults.** Specks on skin and hair in some scenes, a police light that's too red, a frosted cell window,
  and a rare one-frame tint flash.
- **Further into the story**, past the safe house.

### What to expect next

- **Smoother frames**, then a higher rendered frame rate.
- **Then our own menus and controls** on top.
- **No dates.** We post progress here as it's measured, not before.

How we got here, problem by problem: **[DEVLOG.md](DEVLOG.md)**. Community updates: **[ANNOUNCEMENTS.md](ANNOUNCEMENTS.md)**. Tools we use: **[TOOLS.md](TOOLS.md)**.

<p align="center">
<img src="docs/banana/journey.svg" width="49%" alt="Where we are: boots, first picture, menus, loading screens, the world picture, a clean picture and the playable prologue done; further and faster now; 30 fps ahead">
<img src="docs/banana/fps_goal.svg" width="49%" alt="Road to 30 fps: about 30 on screen with frame generation; the game renders 17.5 on the Series X profile">
</p>

<p align="center">
<img src="docs/screenshots/2026-11-29-cell-window.png" width="98%" alt="The prologue: Lucia at her prison cell window, looking out at the yard in low sun">
</p>
<p align="center"><sub>2026-11-29: the prologue on the Direct3D 12 runtime. Lucia at her cell window.</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-29-boat-chase.png" width="49%" alt="Jason's speedboat chase in daylight under a bridge">
<img src="docs/screenshots/2026-11-29-corridor.png" width="49%" alt="Lucia walked through the prison corridors by a guard">
<img src="docs/screenshots/2026-11-29-common-room.png" width="49%" alt="Inmates in the prison common room">
<img src="docs/screenshots/2026-11-29-shore.png" width="49%" alt="Jason standing on the shore">
</p>
<p align="center"><sub>2026-11-29: the boat chase, the corridors, the common room and the shore.</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-27-player-in-the-street.png" width="98%" alt="The player character standing in a daytime street, with buildings, poles and a tower">
</p>
<p align="center"><sub>2026-11-27: the first in-game view. The player stands in a daytime street. Lighting still blows out to white within seconds.</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-27-skyline-and-trees.png" width="49%" alt="Opening scene: a figure, trees and the city lights on the skyline">
<img src="docs/screenshots/2026-11-27-rooftop-credits.png" width="49%" alt="Opening credits over a rooftop at night">
<img src="docs/screenshots/2026-11-27-city-at-night.png" width="49%" alt="A figure on a rooftop above the city at night">
<img src="docs/screenshots/2026-11-27-cloudy-sky.png" width="49%" alt="Opening credits under a cloudy sky with poles on the horizon">
</p>
<p align="center"><sub>2026-11-27: the opening credits scenes now draw much more fully.</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-27-first-character.png" width="98%" alt="The opening credits with the first character drawn in the world">
</p>
<p align="center"><sub>2026-11-27: the first character on screen, during the opening credits. Lighting is still far too bright.</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-27-ground-and-buildings.png" width="98%" alt="The opening scene with buildings, poles and ground drawing">
</p>
<p align="center"><sub>2026-11-27: buildings, poles and ground now draw in the opening scene. Still rough: speckles over the sky.</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-26-first-world.png" width="98%" alt="First world render: the opening cinematic's night skyline over water, with the credits">
</p>
<p align="center"><sub>2026-11-26: the first 3D world render, the opening cinematic. Frames still alternate with white and black ones.</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-26-first-hud.png" width="98%" alt="First in-game HUD: the minimap with its north marker and player arrow">
</p>
<p align="center"><sub>2026-11-26: the first in-game frame. The HUD's minimap is drawn; the world behind it is not yet (brightened to show it).</sub></p>

<p align="center">
<img src="docs/screenshots/2026-11-25-sign-in-screen.png" width="49%" alt="Sign-in screen">
<img src="docs/screenshots/2026-11-25-legal-notices.webp" width="49%" alt="Legal notices screen">
<img src="docs/screenshots/2026-11-25-finish-setup.webp" width="49%" alt="Finish setup screen">
<img src="docs/screenshots/2026-11-25-navigation-options.webp" width="49%" alt="Navigation options screen">
</p>
<p align="center"><sub>Drawn by the recompiled title itself on Windows/Vulkan (2026-11-25). Captured from the presenter or the game window.</sub></p>

## Progress tracker

| | Milestone | State |
|---|---|---|
| ✅ | Game executable loads and runs its startup code | done |
| ✅ | Title runs steadily in a window | done |
| ✅ | Graphics pipelines and shaders | done |
| ✅ | **First picture**: the title's own sign-in screen | done 2026-11-25 |
| ✅ | Controller input | done 2026-11-25 |
| 🧪 | PlayStation 4 / 5 controllers (DualShock 4, DualSense): supported in the build, rumble and lightbar included. **Needs testers** | testing |
| ✅ | First-run screens and logo | done 2026-11-25 |
| ✅ | Loading screens with their artwork | done 2026-11-25 |
| ✅ | Banana window with a live fps counter | done 2026-11-25 |
| ✅ | A full 15-minute run without a crash | done 2026-11-26 |
| ✅ | Past the loading screens, into the world load | done 2026-11-26 |
| ✅ | Through the world load, no graphics card hang | done 2026-11-26 |
| ✅ | **First world picture**: the opening cinematic | done 2026-11-26 |
| ✅ | Shaders prepared up front behind a loading screen | done 2026-11-26 |
| ✅ | Buildings, poles and ground drawing | done 2026-11-27 |
| ✅ | First character on screen, 30-minute run with no crash | done 2026-11-27 |
| ✅ | Opening credits scenes drawing (rooftops, skyline, interiors) | done 2026-11-27 |
| ✅ | **First in-game view**: the player in a daytime street | done 2026-11-27 |
| ✅ | World drawing up to 5× faster (the heaviest world shaders; up to ~40× for some) | done 2026-11-27 |
| ✅ | Moved to Leonida's Direct3D 12 runtime: lit night intro, no white-out | done 2026-11-29 |
| ✅ | **The prologue plays**: the cell, the cellmate, the corridors, leaving the prison | done 2026-11-29 |
| ✅ | Jason's daylight boat chase reached | done 2026-11-29 |
| ✅ | Shaders prepared ahead: the whole intro plays without stutter (2 s of waiting in 12 minutes) | done 2026-11-29 |
| ✅ | The boat chase and the shootout without a crash | done 2026-11-29 |
| ✅ | Through the shootout and the plane to the safe house, 95 minutes without a crash | done 2026-11-30 |
| ✅ | Pools of water and the sky drawn right | done 2026-11-30 |
| ✅ | **About 30 fps on screen** (DLSS and FSR 3 frame generation, on by default) | done 2026-11-30 |
| ✅ | A steady 30 on screen (15 rendered), cinematic bars steady under frame generation | done 2026-12-01 |
| ⬜ | Further into the story | next |
| ⬜ | 30 fps rendered, without frame generation | next |
| ⬜ | Audio | later |

### Compared with other projects

<p align="center"><img src="docs/banana/compare.svg" width="100%" alt="How far the GTA VI PC projects have got, on PortWatch&#39;s milestone ladder: Banana Theft Auto, now on Leonida&#39;s Direct3D 12 runtime, has reached Playable (the prologue); 12 compatibility-layer projects also report Playable"></p>

Stages come from [PortWatch](https://github.com/4lwayz/portwatch-vi) ([gta6port.app](https://gta6port.app/)), where each
project's own developers report how far they've got. PortWatch doesn't list Banana Theft Auto, so we placed it using
PortWatch's published milestone rules. Since 29 Nov it plays on Leonida's Direct3D 12 runtime, a compatibility layer like
the projects in the lower group.

## For helpers

Ask the owner for the setup guide. Nothing from the game (files, shader output, offsets) goes into this repository, and
upstream Leonida is only merged after review (the last time: 29 Nov 2026, for the Direct3D 12 runtime).

## What this repository adds

- `Leonida.bat` and `leonida_menu.py`: the guided menu. Details and screenshots: **[README_MENU.md](README_MENU.md)**.
- **Play** in the menu: builds the Direct3D 12 runtime from this folder (seconds when nothing changed) and starts the game.
- **Shaders prepared ahead** (`d3d12/`): the game's pipelines are remembered in the order it first needs them; the opening is
  prepared before the window opens and the rest in the background while you play.
- **Update** in the menu (`bta_update.py`): checks your copy against this repository, lists what's new, updates it
  safely (your own edits are kept) and rebuilds only what changed.
- `docs/banana/`, `docs/menu/` and `docs/screenshots/`: artwork and pictures.
- Our own runtime and build changes. Everything else is Leonida, with its full history.

## Quick start

<p align="center"><img src="docs/banana/install.svg" width="90%" alt="How to install: 1, open Terminal (not as administrator) and go to a drive with space; 2, git clone --recursive https://github.com/Click2x/BananaTheftAuto; 3, cd BananaTheftAuto then .\Leonida.bat, and choose Play"></p>

```powershell
git clone --recursive https://github.com/Click2x/bananatheftauto
```

Then double-click `Leonida.bat` and choose **Play**. Without Python 3.12 or newer it offers to install it for you (your
user account only, no admin), and the menu then offers Rust and the C++ build tools when they're missing. The first start builds the runtime and translates the shaders (about 10 minutes); later starts
take a minute or two.

For DLSS and frame generation, double-click these once (each fetches its maker's own files; without
them the game runs all the same):
- `d3d12\Get-NVIDIA-DLSS.cmd`: NVIDIA's DLSS files (about 70 MB, from NVIDIA's GitHub). NVIDIA RTX cards.
- `d3d12\Get-AMD-FSR.cmd`: AMD's FSR 3 frame generation files (about 30 MB, from AMD's GitHub). With them, frame
  generation is on by default on cards without DLSS frame generation (RTX 20 and 30); `-NoFrameGen` turns it off.

To get the latest version later, choose **Update** in the menu (step by step: **[UPDATING.md](UPDATING.md)**). A copy downloaded as a ZIP can't update itself; clone it
with git once, as above.

## What it uses on your PC

Measured on 2026-11-29 and 30 on the author's PC while playing (the Series S profile: 1280x720 rendered, DLSS to
the screen), on Jason's boat ride and in a 95-minute run on to the safe house:

| | Author's PC: Core i7-12700K (12 cores, 20 threads), 64 GB RAM, RTX 3090 24 GB |
|---|---|
| Frame rate | With DLSS and FSR 3 frame generation (the default): a steady 30 fps shown on the boat ride, from 15 rendered (since 1 Dec; uncapped it was about 35 shown from 15 to 18 rendered, less evenly). Without frame generation: 18 to 21 on the boat ride; 10 to 14 in the busier areas after it; 9 to 11 in the chases. Streaming with Discord at the same time costs about 2 to 3 fps |
| CPU | about half of it: 10 of 20 threads busy |
| RAM | 25 GB in use, 32 GB reserved by the game on the boat (the graphics driver's share included); the reserve grows to about 45 GB further into the story, then stays there |
| Graphics card | busy about 92% of the time; about 14 GB of video memory on the boat, about 20 GB further into the story |
| Disk | the game files (about 210 GB as dumped); our shader cache 1.4 GB; the graphics driver's own shader cache up to 20 GB, so set NVIDIA's *Shader Cache Size* to *Unlimited* |
| Start-up | a minute or two once the shaders are ready. The first start after an install or update builds the runtime and prepares the shaders on every CPU core; it hasn't been timed on a clean install yet |

Leonida's maintainer measures a smaller PC (Ryzen 5 7600X, RTX 4060 Ti 16 GB, 32 GB RAM) at 16 to 18 fps in the open
world with the Series X profile (*Where it stands* in the upstream README below).

### What to expect on other PCs

Estimates from the two PCs above, not measurements. If you run it on something else, tell us what you get.

| Your PC | What to expect |
|---|---|
| **RTX 3090, 4090 or another card with 20 GB+ video memory, 8+ core CPU, 64 GB RAM** | about what the author sees, 18 to 21 fps on the boat; more with a faster card |
| **16 GB of video memory (RTX 4060 Ti 16 GB, 4070 Ti Super, 4080), 6 to 8 cores, 32 GB RAM** | plays: Leonida's maintainer gets 16 to 18 fps. Further into the story the game wanted about 20 GB of video memory here, so expect it to slow down and stutter there. With 32 GB of RAM, close other programs and leave Windows' page file on |
| **10 to 12 GB of video memory (RTX 3080, 4070)** | should start, but the game wants about 14 GB even early on, so expect it to spill into system memory: slower, more stutter |
| **8 GB of video memory, or 16 GB of RAM** | not expected to run well enough to play |
| **AMD or Intel graphics** | untested here; our launch scripts are tuned for NVIDIA. Leonida itself supports AMD cards with shader model 6.6 and mesh shaders |
| **A hard drive instead of an SSD** | expect long loads and stutter as the world streams in |

What the runtime needs in any case (Windows 10 or 11 x64, AVX2, a Direct3D 12 card with shader model 6.6 and mesh
shaders) is under *What you need* below.

## Credits

This repository contains Leonida's complete git history, so every commit keeps its original author (`git shortlog -sn` lists the
716 names). The recompilation work belongs to them, not to this repository's additions.

- **[ubiquitarianism/leonida](https://github.com/ubiquitarianism/leonida)** and its contributors: the project this is built on, and its
  maintainers' continuation of the original.
- **[NotRexed's Leonida](https://github.com/ItsNotRexed/Leonida)** and its contributors (NotRexed, Vonsek, Kam471, AlxcBTW, bbareth,
  bobcatchris, Luiz Neves, kotorvr, TreXito and many more): the original project and most of its history.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak, and its forks (trustno1-coder/VIctory-NVIDIA and the ones
  credited in `d3d12/README.md`): the Direct3D 12 runtime the game now plays on.
- **[rpf9-explorer](https://github.com/breadbbbb/rpf9-explorer)** by breadbbbb (git submodule), plus Mesa, libHttpClient, LLVM,
  SPIRV-Tools and the logo by SlyDevil: see upstream's Credits section below for what each is used for.
- **The menu, screenshots and Banana Theft Auto artwork**: Click2x, written with the help of Claude (AI-assisted).

Grand Theft Auto and all related names are trademarks of their owners. This is an unofficial fan project, not affiliated with or
endorsed by Rockstar Games or Take-Two. Never share your game files or anything built from them.

## License

GPL-3.0-or-later, the same as Leonida. See [LICENSE](LICENSE). Third-party code keeps its own license.

---

# Upstream README (Leonida, unmodified)

As of upstream `060c47160` (29 Nov 2026).

<h1 align="center">
  <br>
  <a>
  <img src="assets/logo.svg" alt="Leonida Continued" width="200">
</a>

  <br>
  <b>Leonida Continued</b>
  <br>
</h1>

<h4 align="center">Grand Theft Auto VI (Xbox Series) running on Windows, from your own copy.
</h4>

<p align="center">
  <a href="docs/i18n/README.md">Other languages</a> |
  <a href="#where-it-stands">Status</a> |
  <a href="#playing-it">Playing it</a> |
  <a href="#known-problems">Known problems</a> |
  <a href="#the-rest-of-the-repository">The rest of the repository</a> |
  <a href="#want-to-help">Want to help?</a> |
  <a href="#credits">Credits</a> |
  <a href="#license">License</a> |
  <a href="https://discord.gg/ETf4qj5acN">Discord</a> |
  <a href="https://t.me/mandyport">Telegram</a>
</p>

Leonida runs the Xbox Series version of Grand Theft Auto VI on a Windows PC. The console's CPU is x86-64 like a
PC's, so the game's own code is loaded and run natively; the console's system software is reimplemented, and its
graphics programs are translated for the PC's graphics card. You load a save and play in the open world.

The game is played on the **Direct3D 12 runtime in [`d3d12/`](d3d12/README.md)** (`leonida.exe`), which grew
from [VIctory](https://github.com/Marvisak/VIctory) and its forks. It builds itself on your PC and translates the
game's shaders itself: you need neither the large shader and asset build nor the second runtime described under
[*The rest of the repository*](#the-rest-of-the-repository).

> [!IMPORTANT]
> This repository **does not contain the game, keys or an executable**, and it does not explain how to get them. You
> need your own copy, with its files already readable on disk. Nothing here decrypts or works around any protection,
> and nothing goes online. Everything it creates (translated shaders, caches, extracted assets and your saves) comes
> from your game and stays on your PC. Never share those files.

> [!NOTE]
> **This is a continuation of [NotRexed's Leonida project](https://github.com/ProjectLeonida/Leonida).** The original
> author has left the project, and development continues here with its full commit history. Credit for the work up to
> that point belongs to NotRexed and the contributors listed in the history.

Discord: https://discord.gg/ETf4qj5acN · Telegram: https://t.me/mandyport

<a id="project-status"></a>

## Where it stands

**Playable in the open world, at about half the frame rate of the console.** Measured by the maintainer on
2026-11-28 (this project's own numbers, not quoted from another project):

| | |
|---|---|
| PC | Ryzen 5 7600X (6 cores), GeForce RTX 4060 Ti 16 GB (driver 616.64), 32 GB of RAM, Windows 11 |
| Settings | the defaults: Series X profile, 2560x1440 output, the game's own dynamic resolution (1080 to 1440 lines rendered) and its own upscaler |
| Rendered frame rate | **16 to 18 frames a second** standing at the test save's spot on 2026-11-29 (median frame 57 to 60 ms in two series, about 10,500 draws a frame): the game's own dynamic resolution sits at its 1080-line floor there. Held at 1440 lines (`-Resolution 1440`) the same series took 66 to 68 ms (about 15 frames a second). The graphics card is busy about 92% of the frame, and the thread that hands the game's work to it about 56 ms: both have to fall for 30 |
| With frame generation | on by default on RTX 40 and 50 cards: twice the frames are shown, held to 28 a second by NVIDIA Reflex and paced evenly. It looks smoother; the game still reacts at the rendered rate |
| Goal | a steady 30 rendered frames a second at Series X settings. **Not reached yet**: the frame rate is what most of the work goes into |
| What works | loading a save into the open world; walking, driving, the phone, the HUD, the map, the weapon wheel and the pause menu; sound; Xbox and PlayStation pads (with matching button prompts) and keyboard and mouse; saving |
| Not measured | how far the story plays, and how long a session lasts |

On 2026-11-27 the same spot measured 12 to 13 frames a second, and `main` of that morning about 10.

## Playing it

### What you need

- **Your own copy** of the Xbox Series package, version 1.0.2.1, with its files readable on disk (the folder that
  holds `game_scarlett_master.exe`).
- **Windows 10 or 11, x64**, with a CPU that has AVX2.
- **A Direct3D 12 graphics card with shader model 6.6 and mesh shaders**, NVIDIA or AMD. DLSS and frame generation
  need an NVIDIA RTX card (frame generation an RTX 40 or 50).
- **[Rust](https://rustup.rs/)** (rustup installs the pinned toolchain, 1.98.1, by itself) and **Visual Studio 2022
  Build Tools** with *Desktop development with C++*: the runtime is built on your PC the first time.
- **[Python 3.12+](https://www.python.org/downloads/)** for the launcher window (optional).

### Starting it

1. Download this repository: `git clone https://github.com/ProjectLeonida/mandy` (or the ZIP).
2. **NVIDIA cards:** double-click `d3d12\Get-NVIDIA-DLSS.cmd` once. It fetches the few NVIDIA files DLSS and frame
   generation need (about 70 MB, from NVIDIA's own GitHub) into `d3d12\nvidia-sdk\`. Without them the game runs
   all the same, without DLSS and frame generation.
3. **Windows 10 only:** double-click `d3d12\Get-D3D12.cmd` once. Windows 10's own Direct3D 12 stops at shader model
   6.5; this fetches Microsoft's newer runtime (the D3D12 Agility SDK) for the game to use.
4. Double-click **`Launcher.bat`** and press PLAY (settings, mods, saves and tools are on its other pages:
   [docs/launcher.md](docs/launcher.md)). Or from PowerShell:

   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\play-d3d12.ps1 -Game "D:\path\to\your\package"
   ```

The first start builds the runtime (a few minutes) and translates every shader of the game into a cache before the
game starts (longer the first time, seconds after). The caches and your saves are kept under
`%LOCALAPPDATA%\Leonida\d3d12` (`-Data` picks another folder).

Useful switches of `scripts\play-d3d12.ps1` (the launcher's Settings page has the same):

| Switch | Does |
|---|---|
| `-Resolution 1440` | hold the rendered height at 1440 lines (or 1080) instead of letting the game pick between 1080 and 1440: sharper, slower |
| `-Lowest 720` | the lowest height the game's own dynamic resolution may pick (1080 by default) |
| `-NoFrameGen` | no frame generation: only the frames the game renders |
| `-MotionBlur` | the game's own motion blur (off by default: at this frame rate it smears in blocks on camera turns) |
| `-FrameGen 2`…`6` with `-Dlss quality\|balanced\|performance\|ultra` | DLSS makes the output and frame generation shows 2 to 6 times the frames |
| `-SeriesS` | the lighter Series S profile (720p rendered, DLSS to 1080p) |
| `-RayTracing` | the game's real ray tracing: slower, shaders build for minutes the first time, not with frame generation |
| `-NoPrecompile` | start at once, without translating the shaders first |
| `-Capture` | F9 in the game saves that frame |
| `-Log` | the runtime's log goes to `%LOCALAPPDATA%\Leonida\logs` |
| `-DryRun` | print the settings a start would use, and stop |

In the game: **F1** settings (frame generation, frame-rate cap, DLSS and more; lines marked LIVE change at once),
**F3** the numbers panel, **F4** the trainer menu. The game's own 30 frames a second cap is lifted to 60 by the
loader (after [VI-Patch](docs/vi_patch.md)). Keyboard and mouse are laid out as in Grand Theft Auto V on PC: click in
the window to give it the mouse, Esc pauses and frees it; the full key table is in
[d3d12/README.md](d3d12/README.md#keyboard-and-mouse). Lua mods go in `mods\` ([docs/lua-modding.md](docs/lua-modding.md)).

On Linux the same runtime runs under Wine/Proton with VKD3D-Proton: `scripts/play-linux.sh` ([docs/linux.md](docs/linux.md)).
It has not been measured by the maintainer.

## Known problems

- **The frame rate**: 12 to 14 rendered frames a second at the default settings on an RTX 4060 Ti (above).
- **The picture**, reported and being worked on: one-frame flashes, and plants that flicker in and out (since
  2026-11-28 the runtime follows the game's sample mask, with which it fades between an object's levels of detail;
  before, both levels drew every pixel over each other. Whether that was the flicker is not confirmed yet). Fixed on
  2026-11-28: eyes that glowed white and wooden floors with an oily white sheen (reflections are held to half the
  room's light, `LEONIDA_REFLECT_MOST`); white specks all over rooms (the light of particles and dust is held to the
  light around, `LEONIDA_AMBIENT_ALPHA`); and the ghosting and blocky smears on camera turns, which were the game's
  own motion blur: it blurs by one frame's movement, so at this frame rate its smears were twice as long as at 30
  and broke into blocks. It is off by default; `-MotionBlur` brings it back.
- **Ray-traced light is stood in for** (with ray tracing off, every ray of the game misses): its stand-in estimates
  the light that bounces from what is on screen. Rooms lit mostly by bounced light (Jason's house, most interiors)
  were nearly black from 2026-11-27 because that stand-in had stopped running; it runs again since 2026-11-28
  ([details](d3d12/docs/fork-ray-tracing.md)).
- **Water is darker** than on the console: the transmission-volumetrics programs are left out.
- **Ray tracing and frame generation together do not work** (a white picture at about 0.1 frames a second); the
  launcher leaves frame generation off with ray tracing.
- **A short stutter the first time a place is seen**, while its pipelines are made (the precompile at start makes
  this rarer).
- **NVIDIA Smooth Motion** (`-SmoothMotion`) is not the default: the one start made with it ended 2.4 s in.

## The rest of the repository

Besides the playable runtime, the repository holds the original Leonida work: a build that carves and translates the
game's shaders and exports its assets, and a second, recompiled runtime. **None of it is needed to play.**

### Shader translation and asset export (`make_game.py`, `Build.bat`)

`Build.bat` (Linux and macOS: `./Build.sh`) finds your copy, checks it against the version manifest in `game/`, and
builds into `Documents\Leonida`; `python -I make_game.py --help` lists every option. A full build needs about 400 GB
of work space (the asset export alone about 370 GB), Python 3.12+, the .NET 8 SDK, the Vulkan SDK, LLVM 21+ with the
AMDGPU target for `llvm-mc` (`scripts\build_llvm_mc.ps1` builds one on Windows) and, for the runtime stage, Visual
Studio 2022 with the Windows SDK 10.0.26100 or newer; `--stages check,shaders,runtime` needs about 30 GB. Clone with
`git clone --recursive https://github.com/ProjectLeonida/mandy` for the `third_party/rpf9-explorer` submodule. [docs/design.md](docs/design.md) has the formats and the
translator's contract, [docs/linux.md](docs/linux.md) the Linux steps.

| Piece | Where it stands |
|---|---|
| Shaders: carve, unpack the native RDNA2 code, disassemble | all 26,503 |
| Shaders: RDNA2 → SPIR-V | **26,503 / 26,503 translated** (2,236 vertex, 12,101 pixel, 2,689 compute, 9,282 mesh, 195 geometry) and 26,503 / 26,503 passing `spirv-val`. 23,841 are wave64: exact on 64-wide subgroups (AMD); on 32-wide subgroups (NVIDIA, Intel) compute and mesh shaders are exact with wave64 emulation, cross-half wave operations in vertex, pixel and geometry shaders still approximate. The hand-written GPU tests ran on more than 30 GPU and driver combinations ([GPU test reports](gpu-test-results/)) |
| Models | exported as OBJ with names, UVs and material references: 382,781 recovered in a ten-archive scan, 343,327 of them from `levels.rpf` ([notes](docs/models.md)) |
| Textures | texture dictionaries and world texture pools exported as DDS; BCPack decoded for BC1-BC7 where the history it needs is known ([notes](docs/textures.md)) |
| Audio | AWC banks exported whole: Opus losslessly as Ogg Opus, PCM as WAV, XMA2 through ffmpeg; 1,589 music and radio records measured ([notes](docs/audio.md), [config](docs/audio_config.md)) |
| Map viewer | `viewer/` shows the exported world in a browser, served locally |

### The recompiled runtime (`runtime/`, `gta6rt`)

A PE loader that maps the game's executable, resolves its imports to shims (GDK, XMem, `d3d12_xs`) and runs its
graphics through a Direct3D 12 → Vulkan layer on the translated SPIR-V. It boots the game on native Windows and on
Linux through Proton: the launch movie, the first-run pages and the landing prompt work with a pad or the keyboard,
and the story load runs to its end into the world phase. It has not shown a world frame yet, so it is not the way to
play; the `d3d12/` runtime is. [First-run UI on Windows](docs/first_run_ui.md) has its build and launch steps,
[the Linux/Proton report](docs/linux_proton.md) where it stops, [docs/d3d12_vulkan.md](docs/d3d12_vulkan.md) the
Vulkan layer's plan, and [docs/bvh.md](docs/bvh.md) its ray-tracing structures.

`python -I tools/progress_dashboard.py --out <folder outside the repo>` builds an offline page of what passes in your
own checkout ([notes](docs/progress_dashboard.md)).

## How it fits together

| Piece | What it does | Where |
|---|---|---|
| Direct3D 12 runtime | loads the game's executable, reimplements the console's system software, translates its shaders for Direct3D 12 and runs it: the way to play | `d3d12/` (`leonida.exe`), `scripts/play-d3d12.ps1` |
| Launcher | a window with PLAY, settings, mods, saves and tools | `Launcher.bat`, `tools/leonida_launcher.py` |
| Version check | every package file's name, size and SHA-256 for the supported version | `game/`, `make_game.py` |
| Shader pipeline | carves the shader containers from `shaders.rpf`, unpacks the native RDNA2 code, disassembles it with LLVM and translates it to SPIR-V | `tools/shader_carve.py`, `fssm_unpack.py`, `shader_disasm.py`, `rdna2spirv.py` |
| Asset export | finds validated resources inside RPF9 archives and the `.ttpf` texture pools | `tools/rpf9dump` (on rpf9-explorer) |
| Recompiled runtime | PE loader, import shims, D3D12 → Vulkan layer | `runtime/` |

## Want to help?

The biggest open pieces:

- **The frame rate** of the `d3d12/` runtime: 16 to 18 rendered frames a second at Series X settings (dynamic
  resolution at its 1080-line floor) on an RTX 4060 Ti, where the goal is a steady 30. The graphics card (mostly the
  translated mesh and compute shaders) and the one thread that hands the game's work to it both take about 56 ms.
- **The picture faults** listed under [Known problems](#known-problems).
- **A first world frame on the recompiled runtime** ([where it stops](docs/linux_proton.md#where-it-stops)), and the
  wave64 cross-half code of vertex, pixel and geometry shaders on 32-wide subgroups.

Read [CONTRIBUTING.md](CONTRIBUTING.md) first: work is claimed before a pull request is opened. Never attach game
files, extracted assets, generated shaders or logs that quote them to issues or pull requests.

## Credits

- [Leonida](https://github.com/ItsNotRexed/Leonida) by NotRexed and contributors: the original project, which this
  repository continues.
- The Direct3D 12 runtime is a tree of other people's work: [VIctory](https://github.com/Marvisak/VIctory) by
  Marvisak and its contributors (the loader, the runtime services, the Direct3D 12 back end and the shader
  recompiler), [trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA),
  [avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX),
  [fxceless/victory-fork](https://github.com/fxceless/victory-fork), [DexNom/VIctory](https://github.com/DexNom/VIctory),
  [Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD), the cool_fox renderer, and more;
  [d3d12/README.md](d3d12/README.md#credits) lists them, and every commit taken from elsewhere names the commit and
  its author.
- Aki-Developer: `aki-gta6/aki-runtime` (GPL-3.0), a sister port shared with the project; what was taken from it is
  listed in [d3d12/README.md](d3d12/README.md) and each commit names the `aki-runtime` commit it is from.
- [rpf9-explorer](https://github.com/breadbbbb/rpf9-explorer) by breadbbbb: the RPF9 model, texture-pool and AWC
  decoders used by `tools/rpf9dump` (git submodule).
- [Mesa](https://gitlab.freedesktop.org/mesa/mesa) (MIT): the GFX10 resource-descriptor layout
  (`tools/gfx10_formats.json`) and the ACO/RADV rules used as reference for 16-bit results and shader system registers.
- [libHttpClient](https://github.com/microsoft/libHttpClient) (MIT) by Microsoft: the XTaskQueue/XAsync implementation
  in `third_party/xtaskqueue`, used by the offline `xgameruntime` shim.
- [LLVM](https://llvm.org/): the AMDGPU disassembler. [SPIRV-Tools](https://github.com/KhronosGroup/SPIRV-Tools):
  assembly and validation.
- NVIDIA's DLSS and Streamline files are fetched from NVIDIA's own repositories by `d3d12\Get-NVIDIA-DLSS.cmd`, under
  NVIDIA's licences; this repository does not carry them.
- AMD's FSR 3 frame generation files (FidelityFX SDK) are fetched from AMD's own repository by `d3d12\Get-AMD-FSR.cmd`,
  under AMD's licence; this repository does not carry them.
- Logo: ["Grand Theft Auto VI" icon by SlyDevil](https://www.steamgriddb.com/icon/122618) on SteamGridDB.

Grand Theft Auto and all related names are trademarks of their owners. This project is not affiliated with or
endorsed by them.

## License

GPLv3 (or any later version). See [LICENSE](LICENSE). Third-party code keeps its own license.
