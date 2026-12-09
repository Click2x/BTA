# BTA: DLSS frame generation on RTX 20 and 30 cards, through sdli1995's dlssg_for_sm86 (MIT; it carries NVIDIA's own
# unmodified DLSS-G runtime). Downloads the one release BTA was tested with from its author's GitHub, checks its
# SHA-256, and puts the proxy beside leonida.exe (target\diag). With it the launcher uses DLSS frame generation 2x on
# these cards instead of FSR 3. RTX 40 and 50 cards have DLSS frame generation built in and don't need it.
#   .\get-dlssg-mod.ps1            install
#   .\get-dlssg-mod.ps1 -Remove    remove (back to FSR 3 frame generation)
# Needs NVIDIA driver R580 or newer and Windows' hardware-accelerated GPU scheduling on (the mod's own requirements).
# leonida.exe imports winmm.dll, so the mod's winmm proxy is used (its default version.dll proxy never loads here).
param([switch]$Remove)
$ErrorActionPreference = 'Stop'
$tag = '0.4.3-bugfix2'
$name = "dlssg-release-$tag-x64.zip"
$url = "https://github.com/sdli1995/dlssg_for_sm86/releases/download/$tag/$name"
$sha256 = '032735C063D372D52961CA4583D449FA2F800BE74D5D6373DA3EE9B574BC0860'
$root = Split-Path -Parent $PSScriptRoot
$exeDir = Join-Path $root 'target\diag'
$keep = Join-Path $root 'nvidia-sdk\dlssg_for_sm86'

if (Get-Process leonida -ErrorAction SilentlyContinue) { throw 'Close the game first.' }

if ($Remove) {
    Remove-Item (Join-Path $exeDir 'winmm.dll'), (Join-Path $exeDir 'dlssg_sm86.ini') -ErrorAction SilentlyContinue
    Remove-Item (Join-Path $exeDir 'dlssg_sm86') -Recurse -ErrorAction SilentlyContinue
    Write-Host 'Removed: frame generation goes back to FSR 3 (if its files are here).' -ForegroundColor Green
    return
}

$card = try { (Get-CimInstance Win32_VideoController -ErrorAction Stop | ForEach-Object { $_.Name }) -join ';' } catch { '' }
if ($card -match 'RTX\s*(40|50)\d\d') { Write-Host "$card has DLSS frame generation built in: this mod isn't needed." -ForegroundColor Yellow; return }
if ($card -notmatch 'RTX\s*(20|30)\d\d') { Write-Host "This mod is for NVIDIA RTX 20 and 30 cards (found: $card)." -ForegroundColor Yellow; return }

New-Item -ItemType Directory -Force $keep, $exeDir | Out-Null
$zip = Join-Path $keep $name
if (-not (Test-Path $zip) -or (Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) {
    Write-Host "Downloading $name (about 60 MB) from github.com/sdli1995/dlssg_for_sm86 ..."
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest $url -OutFile $zip -UseBasicParsing
}
$got = (Get-FileHash $zip -Algorithm SHA256).Hash
if ($got -ne $sha256) { Remove-Item $zip; throw "The download's SHA-256 is ${got}, not the tested release's ${sha256}: not installed." }

$unpacked = Join-Path $keep 'unpacked'
if (Test-Path $unpacked) { Remove-Item $unpacked -Recurse -Force }
Expand-Archive $zip $unpacked
Remove-Item (Join-Path $exeDir 'version.dll') -ErrorAction SilentlyContinue
Copy-Item (Join-Path $unpacked 'alternatives\winmm.dll') $exeDir -Force
Remove-Item (Join-Path $exeDir 'dlssg_sm86') -Recurse -Force -ErrorAction SilentlyContinue
Copy-Item (Join-Path $unpacked 'dlssg_sm86') $exeDir -Recurse -Force
# Twice the frames shown (one generated per rendered frame), as tested.
$ini = Get-Content (Join-Path $unpacked 'dlssg_sm86.ini')
$ini = $ini -replace '^MaxGeneratedFrames=.*', 'MaxGeneratedFrames=1'
Set-Content (Join-Path $exeDir 'dlssg_sm86.ini') $ini -Encoding utf8
Write-Host "Installed dlssg_for_sm86 ${tag}: the next start uses DLSS frame generation 2x on $card." -ForegroundColor Green
Write-Host 'Its licence (MIT) and NVIDIA''s notices are in nvidia-sdk\dlssg_for_sm86\unpacked.'
