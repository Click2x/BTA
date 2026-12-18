# Replacement shaders (BTA, off by default)

Compiled HLSL of our own in place of the translator's code for nine compute programs. Eight are ported
from **VODKA 0.7.0** (`shaders/replace` of skuza-oss/vodka, by skuza, with the work it carries from
larpcity/larp; GPL-3.0-or-later, as everything in this folder is); each of those files keeps VODKA's own
header under a note saying what was changed. One, `87bf9e3f2bf2f052`, was written here from the console
listing (18 Dec; VODKA has no form of it): its section is below.

```
LEONIDA_REPLACE=<hash>,<hash>   # these programs (16 hex digits as the log names shaders, or from 8 on)
LEONIDA_REPLACE=all             # every program below
LEONIDA_REPLACE_DIR=<folder>    # <hash>.compute.dxil files there come before the built-in ones
LEONIDA_REPLACE_UNSCRUBBED=1    # with LEONIDA_NAN_SCRUB on: also the six programs whose stores it scrubs
```

Unset, empty or `0`: nothing changes. The loader, and what it refuses: `crates/leonida-gpu/src/shader_replace.rs`.
A replaced program logs `shader replaced (LEONIDA_REPLACE)` once; a refused one `shader replacement refused`.

## What is replaced and what is not

Only the code. The program is translated as ever (the shader cache is not touched: no key and no entry
changes, with the switch set or not), the host builds its root signature, user data and views from the
translation, and the translation's DXIL is swapped for the compiled container. A replaced program's
pipeline is a new entry of the pipeline library (named by its code); nothing else is.

So a replacement must bind **our** translation's interface. VODKA's files bind VODKA's, which is another:

| | VODKA 0.7.0 | here |
|---|---|---|
| a table's user-data dword | byte offset of the table's slot list in `t252`, times 8 | the table's first view-heap slot, times 32 |
| the view of the descriptor at byte `b` | the slot in dword `(ud + b) / 32` of `t252`, clamped to 999,999 | slot `(ud + b) / 32`, clamped to the null slot: 999,999 (capped) or 2,097,151 (twins) |
| a raw buffer | that slot, begun on 16 bytes; the bytes before the console's start in `t253` | capped: the slot itself; twins: the slot's raw twin, slot \| 2,097,152; begun where the console's view is |
| a table's constants | raw bytes of the view at the slot, or of the heap view (slot 606,783) at an offset | the constant buffer view at the slot |
| typed buffers, textures, immediate samplers, user-data dword numbers | | the same |
| `Other(260)`, the first group of a part of a dispatch | a user-data dword | none (0): dispatches are not split |

`bta_views.hlsli` is that table as code: stand-ins for `t252` and `t253` (reading dword `d` of the list
gives `d`; a shift is 0) and `BtaBytes`, which reads a table's constants through the constant buffer
view and a raw buffer through the twin. A ported file's body is VODKA's text with `ByteAddressBuffer`
spelt `BtaBytes`; only its view helpers are rewritten, and what else differs is marked `BTA:` (one place,
in `a25ed0e3d4d521ba`). `scripts/replace-port.py` does it for the files
of VODKA's `t_tables` form; `b8f3f7979d6bbc50` (larp's hand-written form) was re-bound by hand, six lines.

The slot numbers are the host's, and there are two layouts (`descriptor::host::probe_view_limit`):

- **capped**: the card caps view heaps at 1,000,000 views. Null slot 999,999, no raw twins. **This is
  the dev PC's NVIDIA card and every normal run on it** (`host_settings` = `[32, 999999, 0, 0]`).
- **twins**: the card takes heaps of 2^22 views (and `LEONIDA_RAW_VIEWS` is not 0). Null slot 2,097,151,
  raw twins from 2,097,152.

Every replacement is compiled once for each (`compiled/capped`, `compiled/twins`; the second with
`-D BTA_LAYOUT_TWINS`), checked against our translation under the same settings, and the loader picks by
the run's `host_settings`. Other settings (a wave that is not 32 lanes, a heap of 2^21 without twins),
or constants read raw (`LEONIDA_PORT_CBV`): refused, and the translation runs.

## The programs

Card times: the interview cutscene, 720p, 17 Dec (`tour-1217-1953-hud-rtc2-port`, ray tracing on; the same
within 0.03 ms with it off), per frame. IR lines and group barriers: our translation -> the replacement.

| hash | program | ms/frame | IR lines | barriers | what VODKA's version changes | how sure |
|---|---|---|---|---|---|---|
| `b8f3f7979d6bbc50` | CS_WriteRasterClassificationResults | 0.31 | 13,300 -> 1,907 | 418 -> 5 | one barrier per meeting of the console program instead of one per group-memory access of the 64-lane emulation; thread 0's clears and sums done by 800 and 25 threads | written from the console listing, address by address (its header); its own "Not established" list stands |
| `eae3498e6553afa8` | CS_CalcRasterClassificationListCounts | 0.25 | 13,413 -> 342 | 428 -> 3 | per-wave counts added atomically instead of the console's per-wave dwords and thread 0's serial sums; 25 threads write the 25 counts | read against the console listing here (below): same classes, same counts, same 25 stores, written only when thread 0's tile is live |
| `2dc364df5d3278b8` | CS_FinalGather_0_1_1_0 | 0.27 | 4,457 -> 2,070 | 0 | three copies of the probe loop, three SH evaluators and two specular samplers folded into loops; table and buffer loads coalesced | VODKA's rewrite, not read against the listing |
| `34fb51b8a0312e82` | CS_ScreenProbes_TemporalResolve_ReflectiveCaustics | 0.16 | 3,435 -> 1,795 | 0 | four reprojection taps as vectors; history gathers skipped when disoccluded; repeated loads read once | VODKA's rewrite, not read against the listing |
| `a25ed0e3d4d521ba` | CS_ProjectionIteration | 0.14 | 512 -> 269 | 7 -> 2 | one group barrier; `isnan` for the console's class tests | arithmetic read against the console listing here; the six neighbours are added in the console's order (one change to VODKA's code, marked) |
| `940c2635dc1312f4` | CS_FinalGather_1_1_1_0 | 0.05-0.10 | 5,920 -> 2,404 | 0 | as 2dc364, and the material tree as bit masks; drops a path it calls dead (table 0 +0x180 is no longer read) | VODKA's rewrite, not read against the listing |
| `f0c91b4d2578f5bf` | CS_GenerateMaterialMasks | 0-0.10 | 7,114 -> 2,882 | 2 -> 0 | quads reduced with wave reads instead of group memory; material switch as a table; rare paths deferred | VODKA's rewrite, not read against the listing |
| `87bf9e3f2bf2f052` | CS_BatchCullPreSkinnedMeshlets_ParaboloidShadows | 0.31 (22.6 dispatches) | 3,574 -> 1,749 | 15 -> 3 | written here, not VODKA's: the meshlet's box by atomic min and max instead of a seven-level tree in group memory; the depth test by thread 0 alone; threads past the last vertex idle; loads of four dwords | written from the console listing, address by address, and against our translation's forms (below); not run yet |
| `0908c3a85098c08c` | CS_CloudDensityField | not in this scene (0.09 at most, 14 Dec) | 789 -> 610 | 0 | each channel's blur samples only what it uses; two blur loops skipped by height | VODKA's rewrite, not read against the listing |

**Picture risk.** The two classification programs feed every tiled pass (wrong lists show as missing or
doubled tiles of lighting). The four "VODKA's rewrite" programs reorder float arithmetic and drop code
VODKA found dead: expect differences at rounding level in indirect light, and look at skin and foliage
(`940c`). `a25e` is the fluid pressure solve (smoke, water volumes). All are compiled with every float
operation strict (`-Gis`), which VODKA's build does not do: the translation's operations are strict too,
and `LEONIDA_FAST_FLAGS` has crashed this PC.
**`LEONIDA_NAN_SCRUB`.** The normal dev run sets it to 1 (`scripts/play-nvidia.ps1`): translations make a
NaN 0 in the floats they store to images. The translations of `b8f3`, `eae3` and `87bf` are the same bytes
with and without it; those of the other six are not, and their replacements store NaN as computed. So in a
run with the scrub those six are refused unless `LEONIDA_REPLACE_UNSCRUBBED=1` is set too, and then that
is the difference to look for (black patches that stay in the temporal history).
What a replacement ignores besides: other switches that change a program's translation
(`LEONIDA_FAST_FLAGS`, `LEONIDA_UNIFORM_LOADS`, ...). `LEONIDA_GROUP_PACK` changes the thread group: refused.

### eae3498e6553afa8 against the console listing
(`translate_cdxil`'s `.s`.) The tile: gid = group << 10 + thread (0x24); x, y by the console's division
(0x4c-0xbc; exact for a row width above 0; VODKA takes a width of 0 as 1). Live: 16 x < the float at byte
68 and 16 y < the float at byte 72 of table 1 +0x0 (0xc4-0xdc) and gid < count (0x104); the word is
element 2 count + gid of table 0 +0x780 (0x110-0x128). Classes as `b8f3` reads them (0x144-0x284).
Per class and console wave the count of live lanes (0xf48-0xfa4); thread 0, when live, sums the 16 waves
per class into dwords 800-824 (0xfbc-0x1028) and alone stores them at element `group`, stride 100, of table 1
+0x40 (0x103c-0x1238). VODKA's: the same counts added per host wave into 25 dwords, stored by threads 0-24
at byte 100 group + 4 c when thread 0's tile is live. The group-shared dwords are not read after the program.

### 87bf9e3f2bf2f052, written from the console listing
(`translate_cdxil`'s `.s`; wave64, 128 threads, 3,584 bytes of group memory, 15 barriers.) One group culls
one meshlet for a paraboloid shadow view. The batch word of the group (0x78) names a record of the batch
buffer and a meshlet; the record (0xa0, 0x12c) names the mesh buffer, the instance's transform, the vertex
format and buffer, and the place in the view's list. Thread t takes vertex min(t, last) (0x110-0x35c: 16-bit
index, then 12 bytes of floats, 8 bytes of 24, 24 and 16 bits, or 4 bytes of 10, 10 and 10 bits; all ones is
no vertex, 0), brings it through the transform and the view's two matrices (0x384-0x440), and tests it against
the view's sphere, its planes and the unit square (0x4b8-0x5e0, each behind a switch). If no vertex passes,
the group ends (0x5f4-0x618). With mesh bit 4, a seven-level min and max tree in group memory (0x778-0xcd8)
gives the box of the vertices after the divide, and the box is tested against at most 4 x 4 texels of the
depth pyramid at the level where it is that small (0xce4-0x10ac). With mesh bit 1, thread t below the
triangle count tests triangle t's facing on clip x, y, w (0x63c-0x734, 0x10c8-0x11c0). Then thread 0 adds 1
to a count (atomically, 0x1234) and stores the meshlet's number at the list's first place plus the count
before (0x1244).

The replacement keeps every load, the arithmetic in the console's order and in the translation's forms
(its header lists them), the two flags, and the atomic add and the store. What differs:
- **the box**: each thread gives its vertex's x, y and z to five group dwords by atomic min and max (once per
  host wave), as integers that order as the floats do with -0 below +0 and NaN left out, which is the order
  the translation's `min` and `max` make. Same box as the tree's, but for which NaN when every vertex is one
  (nothing later tells them apart). The tree's least z is never read and is not kept;
- **the depth test** is made by thread 0 alone (on the console all 128 threads make it from the same group
  values, and the `v_readfirstlane` values are the same in every lane), and the facing flag is gathered
  before it instead of after: thread 0 stores when visibility, depth and facing all pass, as there;
- **threads past the last vertex** compute nothing (on the console they repeat the last vertex; a triangle
  index past it reads the last vertex here);
- **3 barriers**: after thread 0's clears, after the visibility flag, before thread 0's verdict (the last
  only with mesh bit 1 or 4). Group memory is not read after the program; what it holds at the end differs.

**Views picked from the whole heap.** This program takes the batch buffer, the mesh buffer and the vertex
buffers from heap slots it is given or reads (console `ResourceHeap`), and the host's table of strides by
slot (`t255`, space 1) says whether a slot holds a buffer view or constants. The replacement reads it as the
translation does, and it is the one built-in replacement with a root view. `replace-check.py` reads such
views since this program: "the slot in user dword k", and "a slot read through [views]" for a slot loaded
from a buffer (clamped to the null slot, and compared with the translation's by those names).

**Picture risk.** A meshlet wrongly culled is a hole in a local light's shadow (paraboloid views: point
lights) on skinned things (peds, animals); wrongly kept only costs time. The order of a view's list differs
from run to run with or without the replacement (the atomic add).

## Not ported (of VODKA's 93 compute replacements)

- **59 ray-tracing programs** (they trace `t248`+). 13 already run on host ray queries here through the
  translator's site table (`LEONIDA_RT_PORT`), which is the same change kept in our binding model. Of the
  other 46 only `caf96a3229145fa6` (CollisionRaytraced) has shown up in our card times (3 lines of one run,
  14 Dec); each would need its structure views declared to the host (VODKA's `.views`), which the site table
  does for the 13.
- `191ecaed66eea3b1` CS_ShadowRenderTiledCascades (0.05 ms here, 0.46 at most): reads and marks the tile list
  as `R32_UINT` with an atomic OR; our translation types that view as floats, so the host's view would have to
  change with it. Its header also says rounding differs in the filter taps.
- `6697dff15287e544` CS_GatherRaymarchedLocalLightsClassified16 (0.10 ms; `volumetric_froxel_march.hlsli`, 1,950
  lines): picks cookie and shadow textures from the heap by indices it computes, clamped to VODKA's title
  limit; the clamp and the checker's reading of computed indices need work first. The next candidate.
- `2561af9577c47289` ptfx light atlas (0.03 ms; 10,036 lines made from VODKA's translation for correctness,
  not speed), `1aa247ed3653b616`, `136986812880cead`, `b1317a69b11072be` and the rest: under 0.1 ms in
  every run of ours, or never seen in a card-time list.
- The pixel, vertex and mesh replacements: not looked at (signatures must match the translation's).

## Rebuilding and checking

```
# our translations of the programs, per layout (once; the console containers are LEONIDA_SHADER_SAVE's)
INTERFACE_DXIL=<folder>/capped cargo run --release -p leonida-shader --example interface -- <hash>.compute.cdxil ...
INTERFACE_HOST=twins INTERFACE_DXIL=<folder>/twins cargo run --release -p leonida-shader --example interface -- ...
# port again from a VODKA tree (the script-ported seven)
python scripts/replace-port.py <vodka>/shaders/replace <hash> ...
# compile, check each against its translation, write compiled/ and compiled/MANIFEST
python scripts/build-replacements.py --translations <folder>
cargo test -p leonida-gpu --features diagnostics shader_replace
```

`scripts/replace-check.py <translation.dxil> <replacement.dxil> [--layout capped|twins]` reads both disassemblies and fails a
replacement whose thread group differs, or that reads a user-data dword, takes a view (table, descriptor,
slot or twin, kind), reads a constants row or pairs a sampler in a way the translation does not, or does
not write exactly the views the translation writes. All nine pass in both layouts. Two notes it prints stand: `2dc364` and
`940c` reach one constants view through a variable that starts at 0 on a path that returns before the read.
It cannot tell whether the code computes the same values: only a run can.
