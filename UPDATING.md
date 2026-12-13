# 🍌 How to update BTA

## Already have it (cloned with git)? One-time step to get the Update button

1. Open your BTA folder (the one with `Leonida.bat`).
2. Click the address bar, type `cmd` and press Enter. A command window opens in that folder.
3. Run:

   ```
   git pull
   git submodule update --init --recursive
   ```

4. Close the window and double-click `Leonida.bat`.

From now on you don't need the command window. Just open the menu and press **U (Update)**.

## Using Update

1. Double-click `Leonida.bat`.
2. Press **U**, then **Y** to check GitHub.
3. It shows your version, the latest version and the list of what's new.
4. Press **Y** to update. If you've changed files, it sets your changes aside and puts them back afterwards.
5. If the update needs a rebuild, press **Y** and it rebuilds only what changed.
6. Close the menu and open `Leonida.bat` again so you're running the newest menu.

## Your saves and logs (since 1 Dec)

BTA now keeps the game's saves and its logs in a folder of its own, so other Leonida-based builds on the
same PC don't touch them (and it doesn't touch theirs):

- Saves: `%LOCALAPPDATA%\BananaTheftAuto\data`. The first start after this update copies your existing saves there from
  the shared folder (`%LOCALAPPDATA%\Leonida\d3d12\data`), which is left as it was.
- Logs: `%LOCALAPPDATA%\BananaTheftAuto\logs`.
- The shader cache stays shared: each build keeps its own entries in it, and nothing has to be prepared again.

## Updating to the 2 Dec build (rebindable keys)

1. Update as usual (**U**, then **Y**), or run `git pull` in your folder. Close the launcher and open it again.
2. Choose **Play**. The first start rebuilds the runtime (a few minutes).

What is new:
- **Keys page in the launcher.** Pick an action, type the keys you want (for example `V` or `Space, V`), press **Set**, then **Save**.
  It applies the next time you press Play. **Default** puts one action back, **Reset all** puts every action back.
- **The defaults are GTA V's and FiveM's.** W, A, S, D, Left Shift to sprint, Space to jump, F to enter a vehicle, and so on.
  The extra keys Y, I, J, K and L, which are not in either, now start unbound; you can bind them again.
- The choices are saved in `%LOCALAPPDATA%\BananaTheftAuto\keys.ini`, one line per changed action (`jump = V`). Delete the file to go back
  to the defaults. A line the game cannot read is skipped and noted in the log; the rest still apply.

## Updating to the 1 Dec build (a steady 30 fps on screen)

1. Update as usual (**U**, then **Y**). **Play** rebuilds the runtime by itself.
2. Choose **Play**. After the build, a **BTA** icon is put on your desktop: it opens this menu.
   It's made once; if you delete it, it stays deleted.

What's new:
- **Update is now right under Play**, and says whether your build is current as soon as the menu opens.
- **15 rendered, 30 shown.** With FSR 3 frame generation the game renders 15 frames a second and 30 are shown, evenly
  paced. To choose another cap: `-More @{LEONIDA_FPS_CAP='60'}`.
- **The cinematic bars no longer flicker** in cutscenes with frame generation.
- **The F4 trainer menu is off in this build.** `-More @{LEONIDA_MENU='1'}` brings it back.
- **Quieter runs:** the runtime only writes warnings and errors unless you ask for its full log (`-Log`).

## Updating to the 30 Nov build (about 30 fps on screen)

1. Update as usual (**U**, then **Y**). **Play** rebuilds the runtime by itself.
2. Once, double-click these two in the `d3d12` folder (each fetches its maker's own files; this repository doesn't carry
   them):
   - `Get-NVIDIA-DLSS.cmd`: NVIDIA's DLSS files (about 70 MB). NVIDIA RTX cards.
   - `Get-AMD-FSR.cmd`: AMD's FSR 3 frame generation files (about 30 MB).
3. Choose **Play**. The first start translates a few shaders again (a few minutes), then the game starts with DLSS and
   frame generation on. The window's title shows both numbers, for example `16 fps (frame gen 33 fps)`.

Frame generation shows about twice the frames the game renders; the game still reacts at the rendered rate. To turn it
off, add `-NoFrameGen`.

## Updating to the 29 Nov build (the Direct3D 12 runtime)

This is a big one: the game now plays on Leonida's Direct3D 12 runtime instead of the older Vulkan one.

1. Update as usual (**U**, then **Y**). It's a large update (thousands of upstream changes), but it's still only code.
2. When the menu offers to **rebuild the shaders and runtime** afterwards, press **N**. That rebuild is for the older Vulkan
   runtime, which you no longer need.
3. Close the menu and open `Leonida.bat` again.
4. Choose **Play** (the first item). If Rust or the Visual Studio C++ build tools are missing, it offers to install them
   (asking first).
5. The first start builds the runtime and translates the game's shaders (about 10 minutes). After that, a start takes a minute
   or two, and **Play** rebuilds the runtime by itself after future updates.

Settings are in the launcher (the in-game F1 menu is gone). Settings you saved there are no longer used. In the game: **F2** = hide or show the FPS counter, **F3** = the numbers panel. Your old Vulkan build and its files are left as they are.

## Updating to the 28 Nov build

- **A runtime rebuild only, no shader work.** The menu rebuilds the runtime after the update (a few minutes). Your
  translated shaders and shader cache stay as they are.

## Which build do I have?

Every build has an id like `2026.11.27-c246593c9` (the date and the commit). You'll see it:
- at the top of the menu (`Leonida.bat`) and on the Update screen,
- in the game window's title bar, next to the fps,
- in the first line of a run's log (`[rt] BTA build ...`).

`+changes` after the id means files in your copy were edited. Quote the id when you report a problem.

## New here?

```
git clone --recursive https://github.com/Click2x/BTA
```

Then double-click `Leonida.bat` and choose **Play**. Without Python 3.12 or newer it offers to install it (no admin needed); the menu offers everything else.

## Downloaded as a ZIP?

A ZIP copy can't update itself. Clone it once with the command above, and Update works from then on.

## Lost power or crashed mid-build?

Nothing is lost: finished steps are kept. Open the menu and press **U (Update)**. After the update it checks your build: what is still good,
what is out of date and what was interrupted, and offers to clean up the leftovers. Then choose **Start** and the build
carries on from where it stopped.

## Problems?

- **"git is not recognized"**: install Git from https://git-scm.com, or run `winget install --id Git.Git -e`.
- **`git pull` says your local changes would be overwritten**: run `git stash`, then `git pull`, then `git stash pop`.
- Still stuck? Ask in the Discord: https://discord.gg/ppNRZDSda
