# Progress

Status only. Working notes are kept privately.

| Date | Where it stands |
|---|---|
| 2026-12-09 | 4K output from a 1440p render, no frame generation: 23.4 fps over an 8-minute drive, no crashes. The title's own dynamic resolution works as on the console (option). DLSS frame generation: ~56 shown from ~25 rendered. Frame-generation smears fixed. |
| 2026-12-08 | Moving play (boat drive), no frame generation: 27.4 fps rendered on the Series X profile and 29.4 on Series S, with the title's memory kept on the graphics card (option, +18% while driving). |
| 2026-12-07 | Console-style baseline: 17.5 fps rendered, Series X profile with the title's dynamic resolution from 720 lines, no frame generation. |
| 2026-12-06 | The title's graphics heap is fed from its own write notices: +4.6% rendered, about 4.6 GB less RAM. Default frame cap 20 rendered. |
| 2026-12-01 | A steady 30 fps on screen (15 rendered, FSR 3 frame generation), measured with PresentMon; cinematic bars steady in cutscenes; Update under Play in the menu, a desktop icon after the first build. |
| 2026-11-30 | About 30 fps on screen on the boat ride with DLSS and FSR 3 frame generation (on by default); the game renders about 15 to 18. Pools of water and the sky draw right. Played to the safe house in a 95-minute run without a crash. |
| 2026-11-29 | Moved to Leonida's Direct3D 12 runtime. The prologue plays, through the hero's boat chase; shaders are prepared ahead, so the intro plays without stutter. |
| 2026-11-27 | The opening cinematic draws its world: sky, clouds, sun, city lights, and now buildings, poles and ground. Runs last 15-40 minutes without crashing. Shaders are prepared up front behind a loading screen. Now working on frames that flash white or black. |
| 2026-11-26 | First full 15-minute run without a crash; the title gets past its loading screens into loading the world. Several loading crashes fixed. Now working on a graphics card hang at the start of the world load. No world picture yet. |
| 2026-11-25 | The recompiled title boots, draws its own screens, takes controller input, goes through its first-run setup and reaches its loading screens. It stops after about 4-5 minutes of loading. |
| 2026-11-24 | The title runs steadily in a window. |

Nothing from the game (files, shader output, offsets) is published in this repository.
