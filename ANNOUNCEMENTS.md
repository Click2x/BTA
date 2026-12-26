# 🍌 BTA announcements

What we've posted to the community, newest first. Status only: what changed and what's next.

💬 Join the Part Time Heroes on Discord: https://discord.gg/ppNRZDSda
📂 Code: https://github.com/Click2x/BTA · How we got here: [DEVLOG.md](DEVLOG.md)

---

## 26 Dec 2026: car panels fixed, fewer long stutters

- 🚗 **Fixed: car panels that were black or missing.** Doors, hoods and other parts now show as they should
- 🛠️ **Fixed: a rare crash while the game starts**
- ⏱️ **Fewer long stutters**, such as when the view suddenly changes. In three test starts in the same street, set up like a PC with an 8 GB graphics card, stutters longer than a tenth of a second went from 62 to 35. Some are still there and we're still on them
- ℹ️ The frame rate itself stays about the same
- 🔄 **How to get it:** press Update in the launcher

---

## 23 Dec 2026: faster on older processors

- 🚀 **Fixed a slowdown we caused ourselves on 18 December.** On ras's PC (Ryzen 7 1700X, RTX 3070) the same spot went from about 10 to 15-16 fps
- 🖥️ **Who gains:** most likely PCs with older processors. Newer ones may see little change
- 🔄 **How to get it:** press Update in the launcher
- 🙏 Thanks to **ras**, whose test runs found it and proved the fix

---

## 22 Dec 2026: a freeze during long sessions, fixed

- ❄️ **Fixed:** in longer sessions the game could freeze for several seconds while it saved its prepared shaders. On a tester's PC one save took almost 11 seconds. The saves made while you play now take a few milliseconds
- 💾 **New shaders survive a crash**, so they don't have to be prepared again
- ℹ️ This is about freezes, not a higher frame rate. Shorter stutters while driving have other causes, and we're still on those

---

## 20 Dec 2026 (night): working on a character creator

- 🧍 **A character creator** is in the works: new faces, hair, clothes and full outfits, picked from the in-game menu, with a picture of each choice
- 📸 Posted a first look at some of the faces in the Discord

---

## 20 Dec 2026 (evening): what we are working on

- 🎛️ **The in-game menu (F4)** now wears BTA's colours and is being filled out
- 🚗 **Spawning vehicles by name** from that menu, with a picture of each one
- 🚀 **Launcher:** an Update button, plain help when the game stops by itself, and a cleaner banner

---

## 20 Dec 2026: the full build is done

- 🏁 **This is the final full-resource build.** On a high-end PC the game now runs about as fast as our layer can make it, so from here the work moves to lower-end PCs
- ✅ **Town street at noon, 720p lowest (RTX 3090, i7-12700K):** 29 fps rendered / 58 shown with 2x frame gen, up from 23 / 46 on 16 Dec. With ray tracing: 23 rendered on the street, 29-30 on the boat
- 💾 **Smaller graphics cards are fine:** on a big card the game spreads out to 14-20 GB because the room is there, but on smaller cards it scales itself down. Simulated with the Low preset on a boat drive: an 8 GB card ran at 32.5 fps and a 6 GB card at 30.0, against 36.0 on the full 24 GB card
- 💾 **16 GB of RAM works:** simulated 16 GB ran at 29.6 fps against 33.3 at 24 GB, with no long freezes, as long as Windows manages the page file and it sits on an SSD
- 🖥️ **What you need, without ray tracing:** at least an 8 GB card (RTX 3060 Ti / 3070 class), 6 modern cores, 16 GB RAM with the page file set to system-managed, an NVMe SSD. Recommended: a 12 GB+ card (RTX 4070 Super / 3090 / 4080 / 4090), 8+ modern cores, 32 GB RAM
- 🖥️ **With ray tracing:** an RTX 30 or newer with 12 GB or more, 8 modern cores, 32 GB RAM; recommended an RTX 4070 Super / 3090 / 4080 / 4090
- ℹ️ Your processor matters more than your card. An older 8-thread chip (Ryzen 1000/2000, Intel 8th gen and before) holds the game in the low teens whatever the card. AMD and Intel graphics cards are still untested, so tell us what you get
- 🧠 Next: lower-end PCs. Hitching, weaker processors, a Low preset, then an in-game overlay

---

## 19 Dec 2026 (evening): faster on weaker processors

- ✅ **About 11% more fps on a weaker processor** (live now): with the game held to 6 processor threads, a boat drive went from about 17.8 to 19.8 fps, and the slowest frames got shorter (100 ms down to 83 ms)
- 📍 On a fast PC nothing is lost: without ray tracing it's the same or about 1 fps better, with ray tracing it's even
- ℹ️ What changed: some of the game's own threads ask for top priority and keep the processor busy while they wait. We now run them at normal priority, so the rest of the game and our translation get their turn
- ℹ️ Faces in cutscenes checked, with and without ray tracing: they look the same
- 🧠 Next: more of the low-end plan. On a weak processor the frame mostly waits on the game's own threads, so that's where we're looking

---

## 19 Dec 2026 (morning): less processor work per frame

- ✅ **Our translation work is about 9% lighter** (live now): the threads that turn the game's drawing commands into PC ones use about 15 ms less processor time per frame
- 📍 On a fast PC that shows as **+1-2 fps** without ray tracing; with ray tracing the frame rate is unchanged. Slower processors should gain more, since that's where this time hurts
- ℹ️ Faces in cutscenes and ray-traced scenes checked: they look the same
- 🧠 Next: more cuts to the same work, one at a time, each measured the same way

---

## 19 Dec 2026 (night): ray-traced objects no longer drop out, and the launcher suggests settings for your PC

- ✅ **Fixed** (live now): on long drives with ray tracing on, objects could drop out of reflections and shadows. On a 6-minute boat drive the dropped objects went to **zero**, and the speed is unchanged
- ✅ **The launcher now suggests settings from your processor** as well as your graphics card and RAM. On older or 8-thread processors it suggests Low and says the processor sets the pace. Ray tracing is suggested only where it should run well (RTX 30 or newer, 12 GB or more, a recent processor)
- ℹ️ The suggestions are a rule of thumb from two PCs so far. Your numbers make them better
- 🧠 Next: measuring where the game's own processor time goes, for the low-end plan

---

## 19 Dec 2026: where we are, and the plan for low-end PCs

- ✅ **Ray tracing frames about 2 ms faster** (live now): we cut about 3.5 ms of our own processor work per frame
- 📍 Boat drive with ray tracing: about **28-31 fps rendered** (RTX 3090, 720p upscaled), about **47-53 fps on screen** with frame generation
- 🔧 Known issue: on long drives with ray tracing on, a few objects can drop out of reflections and shadows for a moment. Found tonight, fix in progress
- 🧠 **Low-end plan (RAS WATCH):** first, measure where the game's own processor time goes, system by system (world detail, people and traffic, animation, streaming). The detail settings we tried so far barely moved the number, so no more guessing
- 🔧 Then turn down what costs the most for the least you'd notice. Anything that changes the look (fewer people or cars, shorter view distance) will be an option you choose
- 🔧 Move work to the graphics card where it fits: on most PCs the card sits idle for a big part of each frame
- 🎯 Hitching comes first for low-end players. A hitch log from a real low-end PC shows us what the long frames are made of
- ℹ️ This week's processor savings should help slower processors more than they help ours

---

## 18 Dec 2026 (evening): ray tracing frames about 2 ms faster

- ✅ With ray tracing on, **each frame is about 2 ms faster** (boat drive, RTX 3090, 720p upscaled): we cut about 3.5 ms of our own processor work per frame
- 🧠 Measured over three test runs, frame time checked on and off every 20 seconds; the picture is unchanged
- ℹ️ Slower processors should gain more, since this is processor work. More ray tracing processor cuts are next

---

## 18 Dec 2026: ray tracing about 50% faster, with frame generation

- ✅ **Ray tracing** (`-RayTracing`) now runs through a new path of our own: the interview cutscene went from **about 16 to about 25 fps** rendered (RTX 3090, 720p upscaled)
- ✅ **Frame generation works with ray tracing on**: about **47 fps on screen** in the same scene
- ✅ **Series X profile + DLSS**: the see-through "second picture" (ghosting over walls and people) is fixed
- ✅ **Menus and HUD** keep their size at any screen resolution (after VODKA's HUD fix, GPL-3.0, credit to its authors)
- 🔧 Two of the game's lighting programs replaced with VODKA's rewrites (credit VODKA, GPL-3.0): a little faster, picture the same
- ℹ️ Ray tracing still costs a lot of processor time. That's the next thing we're working on

---

## 15 Dec 2026: RAS WATCH update, honest numbers

- 📍 We now test **looking down the street** at the gun shop, the busiest view there, so the counter shows the worst case: about **23.5 fps rendered** (the old 25 was looking at a wall)
- 🧠 On a PC like ras's, **the game's own processor work** holds the frame; our side is no longer the bottleneck
- 🧠 Processor tuning, shorter shadows and the low-detail options did not move the number
- 🚗 **Fewer cars**: about **+1 fps**, but car parks look empty
- 🚶 **Fewer people**: being measured, first runs about **+1 fps**
- ℹ️ 30 fps on a 1700X looks out of reach with settings alone. Crowd and traffic cuts would only ever be an option you choose. A real run from a 1700X still tells us the most

---

## 14 Dec 2026: RAS WATCH, 30 fps on a Ryzen 7 1700X + RTX 3070

- 🎯 New goal: **30 real frames a second** on a PC like tester ras's, a Ryzen 7 1700X with an RTX 3070, at 720p upscaled
- 📍 On a PC like that the **processor holds the game back, not the graphics card**: the card sits idle about 40% of the time
- 📍 Start: **25 fps rendered** on our stand-in for his PC, standing at the gun shop, no frame generation
- 🔧 Processor savings first, test by test; the RAS WATCH counter on stream updates after every result. Lower detail settings only if nothing else is left
- ℹ️ Numbers from a real 1700X are the ones that count, so we'll ask for runs when the counter moves

---

## 13 Dec 2026: past 30 fps, and still going

- ✅ Driving the boat at the default settings on an RTX 3090, BTA now renders **about 31 frames a second** with no frame generation. "30 rendered" was the next goal on 10 Dec
- ✅ With 2x frame generation: **about 54 on screen** (measured 12 Dec)
- ℹ️ One PC. Busy town streets still run slower
- 🔧 Working on now: more speed

---

## 13 Dec 2026: fewer stutters in new places

- ✅ **Twice as many shaders ready before you play.** A new install now prepares about 6,500 of the game's pipelines before it starts (was about 3,000, the opening only), so places past the opening don't stutter the first time you see them
- ✅ **Everything is prepared before the game shows**, nothing left building beside the game while you play
- ℹ️ The first start's preparation takes longer: about 9 minutes on our RTX 3090 (was about 6). Later starts take seconds
- ℹ️ Driving the boat at the default settings: 31.0 fps, the same as before

---

## 13 Dec 2026: rooms lit by day, cutscenes with their real shadows

- ✅ **Rooms are lit by daylight now.** Indoors by day the game used to look like night (a face measured 40 where real ray tracing gives 94 to 109); now about 91
- ✅ **Cutscenes keep their mood.** The prison interview shows its hard sunbeam in a dark room, as on the console, and the opening's dark scenes are no longer lifted to grey
- ✅ A room stays lit when its lamp or window leaves the view, and follows within seconds when the clock jumps to night
- ℹ️ Gameplay outside cutscenes is unchanged apart from the daylight indoors; no change to speed expected. To go back: `-More @{LEONIDA_CUTSCENE_FLOORS='0'}` (cutscenes) or `LEONIDA_AMBIENT_DAY='0'` (daylight indoors)
- 🔧 Working on now: real ray tracing as an option, for those who want it

---

## 13 Dec 2026: much faster on 6 and 8 GB graphics cards

- ✅ **Cards under 20 GB now keep more of the game's memory on the card**, as 24 GB cards already did. On our test PC set up like an **8 GB card**, the Low preset went from **28.0 to 31.6 fps** driving the boat; like a **6 GB card**, 29.5 fps. The picture is unchanged
- ✅ The game still only uses what fits: it stops adding when the card is nearly full
- ℹ️ Simulated on an RTX 3090 limited to 8 and 6 GB. Real 6 and 8 GB cards, please tell us your fps before and after. To turn it off, pass it as a play option: `-More @{LEONIDA_SMALL_CARD_WINDOWS='0'}` (setting it in your PowerShell window does nothing, the play script clears it). Cards under 6 GB keep the old setting
- 🔧 Working on now: confirming it on real 8 GB cards

---

## 13 Dec 2026: faster on processors with 20 or more threads

- ✅ **About 1 ms faster a frame** at the default settings on processors with 20 or more threads (for example an i7-12700K): more of the processor now prepares each frame's work for the graphics card
- ✅ Measured on an RTX 3090, Series X preset, 720p floor, no frame generation, driving the boat: **32.3 fps against 31.6 to 31.8** before, the picture unchanged
- ℹ️ Smaller processors keep the old setting, so the game's own threads aren't crowded. `LEONIDA_WIDE_HALF=0` turns it off, `=1` turns it on for any processor
- ℹ️ The idea of more helper threads comes from felicienradio/cold-project-vi (GPL-3.0-or-later), with thanks
- 🔧 Working on now: the remaining gap to other ports, measured like for like

---

## 10 Dec 2026: a 2 hour 25 minute play session

- ✅ Played **2 hours 25 minutes** straight, live on stream: the boat, the roads and the town. **0 crashes and 0 graphics faults**
- ✅ Speed (RTX 3090, 720p upscaled, 2x frame generation): about **21 fps rendered** in the middle of the session, at or above 15 for 90% of it, so roughly twice that on screen. The boat and quiet roads ran 24 to 28 rendered; the busiest town street dipped to 14 to 18 rendered (26 to 36 shown), where the graphics card and the processor both hold it back
- ✅ **Black parts repaired**: about one scene in three, single parts (bottles, a diner wall, a vent) drew solid black. Fixed in 8693bcafd
- ✅ **The glow in the interview scene is fixed** (10a01e672)
- ℹ️ One PC, one build, one session. If you have a spot that runs badly on yours, tell us
- 🔧 Working on now: dips in a couple of shots of the opening, and speed in busy streets

---

## 9 Dec 2026: the new launcher

- ✅ **New launcher**: double-click `Launcher.bat`, pick **Low**, **Medium** or **High**, and press **Play**. It suggests a level
  for your PC and shows what each one does
- ✅ **Save viewer**: your saves and checkpoints with their story point, time and size. Looking never changes a save, and one
  button backs them up to a ZIP
- ✅ Choose where to start: your last save, a new game or a checkpoint
- ✅ Measured on an RTX 3090, standing still, with 2x frame generation: about **40 to 44 fps** on all three. Low uses
  the least memory, High gives the sharpest picture
- ℹ️ The guided menu (`Leonida.bat`) is still there and works as before
- ℹ️ We've only measured on one PC. If you have an RTX 40 or 50, an AMD card, or 12 GB of card memory or less, tell us how it runs
- 🔧 Updating: **U**, then **Y**, then close the menu and open `Launcher.bat`: see [UPDATING.md](UPDATING.md)

---

## 9 Dec 2026: BTA, 4K tests and the console's own dynamic resolution

- 🏷️ **The project is now BTA**, at https://github.com/Click2x/BTA. The old address forwards here, so **Update** keeps working
- ✅ **4K output from a 1440p render, no frame generation: 23.4 fps** over an 8-minute drive on an RTX 3090, no crashes
- ✅ **The title's own dynamic resolution now works like the console's, on by default**: it sees its real graphics-card
  time and picks its height frame by frame, from 720 lines up. The Series X profile is now the default
- ✅ **The title's memory on the graphics card, on by default**: **+18%** while driving, **27.4 fps** rendered on the Series X
  profile and **29.4** on Series S at 720p, no frame generation. It uses up to about 20 GB of video memory; smaller cards keep
  the rest in PC memory and get part of the gain
- ✅ **Frame generation looks cleaner**: the smearing around moving people and objects is fixed
- ✅ **DLSS frame generation 2x by default wherever it runs**: built in on RTX 40/50; on RTX 20/30 the menu offers the
  community dlssg_for_sm86 mod (asks first, the tested release only). ~56 shown from ~25 rendered on an RTX 3090
- 🔧 Working on now: 30 rendered without frame generation, and dark ground under dense trees
- 🔧 Updating: **U**, then **Y**, then **Play**: see [UPDATING.md](UPDATING.md)

---

## 6 Dec 2026: In-between update: a faster graphics heap

- ✅ **The game's graphics heap now reaches the card the moment the game writes it**, from the game's own write notices
  instead of us searching for changes (the method is larp's and CNF's; credit to them). On by default
- ✅ Measured: **+4.6% rendered fps** with frame generation off (paired runs), and about **31 to 33 fps shown** at 720p
  upscaled with 2x frame generation, against 27 to 29 without it
- ✅ Shaders are prepared ahead of play, so fewer first-time hitches
- ✅ About **4.6 GB less RAM** used
- ✅ A steadier hand-off of work to the card (more threads, sent in order)
- ✅ The default frame cap is now 20 rendered (it was 15)
- ✅ Launcher: closing the game ends it cleanly, and a failed save copy no longer blocks play
- ℹ️ This is an in-between update: more to come
- 🔧 Updating: **U**, then **Y**, then **Play**: see [UPDATING.md](UPDATING.md)
- 🔧 Working on now: the rest of the game's buffers the same way, the bigger part of the remaining gap

---

## 1 Dec 2026: A steady 30, and a smoother menu

- ✅ **A steady 30 fps on screen:** the game renders 15 and FSR 3 frame generation shows 30, evenly paced (measured from
  outside the game with PresentMon: 29.4 a second, 33 ms apart typically), for about a quarter less CPU
- ✅ The cinematic bars no longer flicker in cutscenes
- ✅ Menu: **Update** sits right under **Play** and tells you straight away whether your build is current
- ✅ A **BTA** desktop icon after the first build
- ✅ Quieter runs: less logging work in the background
- ℹ️ The F4 trainer menu is off in this build
- 🔧 Updating: **U**, then **Y**, then **Play**: see [UPDATING.md](UPDATING.md)
- 🔧 Working on now: the remaining short hitches, then the rendered frame rate

---

## 30 Nov 2026 (evening): Milestone: about 30 fps on screen

<p align="center"><img src="docs/updates/2026-11-30-30fps-card.png" width="80%" alt="Milestone: about 30 fps on screen, with DLSS and frame generation on by default"></p>

- ✅ **About 30 fps on screen** on the boat ride (29 to 34), with DLSS and AMD's FSR 3 frame generation, now on by default
- ℹ️ To be exact: frame generation shows about twice the frames the game renders. The game itself renders about 15 to 18 a
  second there (18 to 21 without frame generation), and it reacts at that rate. 30 *rendered* is the next goal
- ✅ Pools of water now look right (they were dark)
- ✅ The blocks in the sky are gone, and so are the cloud patches drawn over faces
- ✅ More of the game's shaders now translate properly
- ✅ A fix from upstream Leonida for game time below 15 fps, tested in our own runs first
- 🔧 Updating: update as usual, then double-click `d3d12\Get-NVIDIA-DLSS.cmd` and `d3d12\Get-AMD-FSR.cmd` once: see [UPDATING.md](UPDATING.md)
- 🔧 Working on now: a few short hitches a second, then the rendered frame rate; specks on skin and hair

---

## 30 Nov 2026: All the way to the safe house

<p align="center"><img src="docs/updates/2026-11-30-update-card.png" width="80%" alt="All the way to the safe house: through the shootout and the plane"></p>

- ✅ Played on through the shootout and the plane to the safe house
- ✅ 95 minutes of play with no crashes
- ✅ Frame rate up: 18 to 21 fps on the boat ride (was about 10)
- ✅ Every shader the game is known to use is now prepared ahead of time
- ✅ README: what it uses on your PC, and what to expect on other PCs
- 🔧 Working on now: memory use on long trips across the map, a crash in the heavy chase scenes, then speed and picture fixes

---

## 29 Nov 2026: Through the prologue

<p align="center"><img src="docs/updates/2026-11-29-update-card.png" width="80%" alt="Through the prologue: the cell, the corridors, the hero's boat chase"></p>

- ✅ BTA now plays on Leonida's new Direct3D 12 runtime
- ✅ The prologue plays: the heroine's cell, Yolanda, the guard, the corridors, leaving the prison
- ✅ Reached the hero's daylight boat chase
- ✅ Night intro lit, and the white-out in the cell is gone; faces fixed (from upstream Leonida)
- ✅ Shaders now prepared ahead in the background (first test from a save went smoothly; a run from the very start is next)
- 🔧 Updating: see [UPDATING.md](UPDATING.md) (say **No** to the old rebuild, then choose **Play**)
- 🔧 Working on now: a crash during the boat chase, then speed (about 10 fps now, goal 30)

---

## 28 Nov 2026: Game time fixed at low frame rates

- ✅ Game time now follows real time at low frame rates, so the world no longer crawls in slow motion
- ✅ Found what holds each frame back: our runtime's own work before each GPU batch, not the graphics card
- ✅ A faster per-frame texture check, from upstream Leonida
- 🔧 Updating is a quick runtime rebuild, no shader work: see [UPDATING.md](UPDATING.md)
- 🔧 Working on now: one scene that washes out to white, and frame rate

---

## 27 Nov 2026 (evening): World drawing up to 5× faster

<p align="center"><img src="docs/updates/2026-11-27-5x-faster-card.png" width="80%" alt="World drawing up to 5x faster"></p>

- ✅ The heaviest world-drawing shaders now run up to 5× faster on the graphics card (measured in-game)
- ✅ Menu: **Update** now also checks your build after a power cut or crash, and every build has a build id
- 🔧 Next up: turning that into a higher frame rate

---

## 27 Nov 2026 (midday): First in-game view

<p align="center"><img src="docs/screenshots/2026-11-27-player-in-the-street.png" width="80%" alt="The player standing in a daytime street"></p>

- ✅ The first in-game view: the player standing in a daytime street, with buildings, poles and a tower
- ✅ Every world shader the game asks for is now in, with no crash in a 30-minute run
- ✅ New in the menu: **Update**, to get the latest version in a few clicks ([UPDATING.md](UPDATING.md))
- 🔧 Working on now: lighting that blows out to white within seconds, and sparkly characters

---

## 27 Nov 2026 (morning): The opening credits come to life

<p align="center">
<img src="docs/screenshots/2026-11-27-skyline-and-trees.png" width="49%" alt="A figure, trees and the skyline">
<img src="docs/screenshots/2026-11-27-rooftop-credits.png" width="49%" alt="Credits over a rooftop at night">
</p>

- ✅ The opening credits scenes now draw much more fully: rooftops, the skyline, trees, interiors, clouds
- ✅ Another 30-minute run without a crash
- 🔧 Working on now: bright lights that bloom until the frame turns white, and sparkly characters

---

## 27 Nov 2026 (morning): First character on screen

<p align="center"><img src="docs/screenshots/2026-11-27-first-character.png" width="80%" alt="The first character drawn during the opening credits"></p>

- ✅ The first character is drawn in the world, during the opening credits
- ✅ A 30-minute test run with no crash and no graphics card reset
- 🔧 Working on now: lighting that is far too bright, and frames that flash white or black

---

## 27 Nov 2026: Project update

<p align="center"><img src="docs/updates/2026-11-27-update-card.png" width="80%" alt="Project update card, 27 November 2026"></p>

**Status:** First world render ✅. Now testing water and ground.

**This week's milestones**
- ✅ The game boots, gets through its menus and loading screens, and plays its opening cinematic
- ✅ First real 3D scene: sky, clouds, the sun and the city lights on the horizon
- ✅ A new loading screen prepares shaders up front, so no more long black waits
- ✅ Far fewer crashes: runs now last 15–30 minutes without stopping
- ✅ A much bigger share of the game's drawing now gets through

**Working on now**
- 🔧 Water and ground in the opening scene
- 🔧 Frames that flash white or black

**Next up:** a fully drawn opening scene, then speed. The goal is 30 fps.

---

## 27 Nov 2026: Testing a big drawing fix

We're past the first world render: the opening cinematic is drawing a full sky, clouds, the sun and the city lights on
the horizon, and the image is much cleaner now. Tonight's fixes also unlocked a huge chunk of the game's drawing that
was being skipped before, and we're testing it right now. Water and ground are next on the list. Still slow and still
rough, but every run gets further.

---

## 26 Nov 2026: First world render!

Tonight the game drew its first real 3D scene: the opening cinematic, with a night city skyline across the water and
the credits rolling. It's still rough. Some frames blow out to white or go black, and it runs slowly, but the world is
on screen now. Shaders also load up front behind a new loading screen, so the long black waits are gone.

<p align="center"><img src="docs/screenshots/2026-11-26-first-world.png" width="80%" alt="First world render: the opening skyline"></p>

---

## 26 Nov 2026: Past the loading stalls

Big push today. We found what was causing the long load stalls that stopped the game, and we've been fixing it all
day. A fresh test run is going right now. If it holds up, we should get further past the loading screens than ever
before.
