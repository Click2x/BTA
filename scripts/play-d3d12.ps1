# Starts the title on Leonida's D3D12 runtime (d3d12/, from trustno1-coder/VIctory-NVIDIA) on Windows.
# The Vulkan renderer stays scripts\play.ps1; Linux uses scripts\play-linux.sh (docs/linux.md).
#
#   powershell -ExecutionPolicy Bypass -File scripts\play-d3d12.ps1 -Game <folder with game_scarlett_master.exe>
#
# By default the game runs as on an Xbox Series X with a 2560x1440 output and its own dynamic resolution and temporal
# upscaler: it renders between 720 and 1440 lines by how long its frames take (-Lowest 720); -SeriesS runs the
# lighter Series S profile instead, where the game renders its own 720p picture and DLSS takes it to 1080p.
# -Resolution holds one rendered height instead (Series X: 1080 or 1440), -Lowest sets the lowest one. DLSS and DLSS
# frame generation need a few of NVIDIA's own files that no repository may carry: d3d12\Get-NVIDIA-DLSS.cmd fetches
# them from NVIDIA's GitHub once (about 70 MB). Without them the picture is stretched to the screen instead.
# In the game: F1 = settings (frame generation, frame-rate cap, DLSS preset ...), F3 = the numbers panel.
#
# -SmoothMotion  starts leonida_sm.exe, the copy NVIDIA's Smooth Motion profile is set for (scripts\smooth-motion.ps1
#                -State on sets it): the driver shows twice the frames the game renders (RTX 40 and 50). Not the
#                default: the one start made that way on 2026-11-27 ended 2.4 s in with the title's own breakpoint
#                (0x80000003 in its main loop), and the next start without it ran. Not looked into yet.
# -NoDlss        the picture is stretched instead of going through DLSS
# -Dlss          DLSS makes the output, on Series X too: quality (rendered at 1440 lines of the 2160), balanced
#                (1296), performance (1080) or ultra (720). Leave -Resolution out with it.
# -FrameGen      DLSS frame generation: 2 shows twice the frames rendered (up to 6 where the card does more). Left
#                out, d3d12\scripts\play-nvidia.ps1 turns 2x on by itself on either profile: DLSS's on RTX 40 and 50
#                cards (and 20 and 30 with d3d12\Get-DLSS-FrameGen-RTX20-30.cmd), else FSR 3 if its files are there.
# -NoFrameGen    no frame generation at all, the frames the game renders only
# -MotionBlur    the game's own motion blur (left out by default: at this frame rate it smears in blocks on turns)
# -FsrFrameGen   AMD's FSR 3 frame generation instead (2x), for cards without DLSS frame generation (RTX 20 and 30):
#                needs AMD's two signed FidelityFX DLLs in d3d12\amd-sdk\FidelityFX\bin
# -Aspect        the window's shape: 21:9, 32:9, 16:9, W:H or auto (the screen's). The game still draws 16:9, shown
#                centred with black bars (-PresentScale fit, the default with -Aspect) or stretched (stretch).
# -Resolution    the older path: the game renders at this height and the title's own upscaler does the rest
# -Lowest        the lowest height of the title's own dynamic resolution (720 by default on Series X): it renders
#                between this and 1440 lines. Same save, RTX 4060 Ti (2026-11-29): 57.0 and 59.6 ms a frame (median,
#                two series) against 66.0 and 67.9 at -Resolution 1440; the frames sat at 1080 there.
# -RealGpuTime   tells the title how long the graphics card really takes, as on the console: its dynamic resolution on
#                Series X goes by that. Off by default here; on and off measured the same, standing still (2026-12-10).
# -RayTracing    the title's real ray tracing (slower; shaders build for minutes the first time)
# -Capture       F9 in the game saves that frame and the pictures it drew
# -Addons        the game is told the Ultimate Edition extras are owned (LEONIDA_ADDONS_OWNED=1): for players who bought it
# -NoPrecompile  start at once: by default every shader is translated and the pipelines earlier runs drew with are
#                made before the title starts (minutes the first time, seconds after)
# -Log           the runtime's log goes to a file under %LOCALAPPDATA%\BananaTheftAuto\logs
# -DryRun        prints the settings this start would run with and stops: nothing is built or started
#
# Builds d3d12/ when it is missing (d3d12\scripts\build-nvidia.ps1: the diag profile, with DLSS when NVIDIA's files
# are there), keeps the caches under -Data and the game's saves under -Saves, and hands everything else to
# d3d12\scripts\play-nvidia.ps1:
# -SeriesX, -Quality, -Adapter and -More pass through. Nothing goes online.
param(
    [Parameter(Mandatory = $true)][string]$Game,
    [string]$Data = (Join-Path $env:LOCALAPPDATA "Leonida\d3d12"),
    # BTA: the game's saves (and its other stored data) in BTA's own folder, apart from other
    # Leonida-based builds on the same PC; with -Data alone, under it as before.
    [string]$Saves = '',
    [switch]$SeriesX,
    [switch]$SeriesS,
    [switch]$Quality,
    [ValidateSet('', '2160', '1440', '1080', '720', '540', '480')][string]$Resolution = '',
    [ValidateSet('', '1440', '1080', '720', '540', '480')][string]$Lowest = '',
    [ValidateSet('', 'quality', 'balanced', 'performance', 'ultra')][string]$Dlss = '',
    [ValidateSet(0, 2, 3, 4, 5, 6)][int]$FrameGen = 0,
    [switch]$NoFrameGen,
    [switch]$MotionBlur,
    [switch]$FsrFrameGen,
    [string]$Aspect = '',
    [ValidateSet('', 'fit', 'stretch')][string]$PresentScale = '',
    [string]$Adapter = '',
    [hashtable]$More = @{},
    [switch]$Rebuild,
    [switch]$SmoothMotion,
    [switch]$NoSmoothMotion,
    [switch]$NoDlss,
    [switch]$RayTracing,
    [switch]$RealGpuTime,
    [switch]$Capture,
    [switch]$Addons,
    [switch]$NoPrecompile,
    [int]$WarmFirst = -1,   # 0 = every known pipeline is made before the game shows (none beside it)
    [switch]$Log,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$runtime = Join-Path $repo "d3d12"
$exe = Join-Path $runtime "target\diag\leonida.exe"
$title = Join-Path $Game "game_scarlett_master.exe"
if (-not (Test-Path $title)) { throw "missing: $title" }
if (-not $DryRun -and ($Rebuild -or -not (Test-Path $exe))) {
    & (Join-Path $runtime "scripts\build-nvidia.ps1")
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
}
# A shader cache of its own: one filled before the renderer changed (cache\) does not fit its pipelines. The cache
# may be shared with other builds: each entry is kept under the build that made it.
if (-not $Saves) {
    $Saves = if ($PSBoundParameters.ContainsKey('Data')) { Join-Path $Data "data" } else { Join-Path $env:LOCALAPPDATA "BananaTheftAuto\data" }
}
# BTA (2026-12-01): the first start with a saves folder of its own takes a copy of the saves made before in the shared
# one (not its scratch folder): progress carries over, and other builds keep theirs as they were.
$shared = Join-Path $Data "data"
$empty = -not (Test-Path $Saves) -or -not (Get-ChildItem $Saves -Force -ErrorAction SilentlyContinue | Select-Object -First 1)
if (-not $DryRun -and $empty -and $Saves -ne $shared -and (Test-Path $shared)) {
    New-Item -ItemType Directory -Force $Saves | Out-Null
    Get-ChildItem $shared -Directory | ForEach-Object {
        $into = Join-Path $Saves $_.Name
        New-Item -ItemType Directory -Force $into | Out-Null
        Get-ChildItem $_.FullName | Where-Object { $_.Name -ne 'temp' } | Copy-Item -Destination $into -Recurse -Force
    }
    Write-Host "Saves: copied from $shared into BTA's own folder, $Saves (the originals are left as they were)."
}
New-Item -ItemType Directory -Force (Join-Path $Data "cache-2"), $Saves | Out-Null
$env:LEONIDA_GAME_DIR = (Resolve-Path $Game).Path
$env:LEONIDA_CACHE_DIR = Join-Path $Data "cache-2"
$env:LEONIDA_DATA_DIR = $Saves

# Leonida: Smooth Motion only with -SmoothMotion (it was the default for one start, which the title did not
# survive; -NoSmoothMotion is kept and means the same as leaving -SmoothMotion out).
$launch = @{ Exe = $title; Build = 'diag'; NoSmoothMotion = (-not $SmoothMotion); More = $More }
# Leonida: the Series X profile is the default (the user's call: 1080p-1440p as on the bigger consoles).
if (-not $SeriesS) {
    $launch.SeriesX = $true
    # 720 to 1440 lines by the title's own dynamic resolution and its own upscaler, unless a height is held
    # (-Resolution) or DLSS makes the output (-Dlss). BTA (2026-12-09): from 720, as the console goes
    # (how it picks: -RealGpuTime); with -FrameGen too, which alone held 1440 lines of a 4K output.
    if (-not $Resolution -and -not $Lowest -and -not $Dlss) { $Lowest = '720' }
}
if ($RealGpuTime -and -not $More.ContainsKey('LEONIDA_REAL_GPU_TIME')) { $More.LEONIDA_REAL_GPU_TIME = '1' }
if ($Addons -and -not $More.ContainsKey('LEONIDA_ADDONS_OWNED')) { $More.LEONIDA_ADDONS_OWNED = '1' }
if ($Dlss) { $launch.Dlss = $Dlss }
if ($FrameGen) { $launch.FrameGen = $FrameGen }
if ($Aspect) { $launch.Aspect = $Aspect }
if ($PresentScale) { $launch.PresentScale = $PresentScale }
if ($WarmFirst -ge 0) { $launch.WarmFirst = $WarmFirst }
foreach ($switch in 'Quality', 'NoDlss', 'NoFrameGen', 'MotionBlur', 'RayTracing', 'Capture', 'NoPrecompile', 'Log', 'DryRun', 'FsrFrameGen') {
    if ($PSBoundParameters[$switch]) { $launch[$switch] = $true }
}
if ($WarmFirst -ge 0) { $launch.WarmFirst = $WarmFirst }
if ($Resolution) { $launch.Resolution = $Resolution }
if ($Lowest) { $launch.Lowest = $Lowest }
if ($Adapter) { $launch.Adapter = $Adapter }
& (Join-Path $runtime "scripts\play-nvidia.ps1") @launch
