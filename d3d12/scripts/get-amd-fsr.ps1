# Fetches AMD's two signed FSR 3 frame generation DLLs (about 30 MB) from AMD's own GitHub (FidelityFX SDK v2.4.0)
# into amd-sdk\FidelityFX\bin here (git-ignored), with AMD's licence beside them. They are AMD's, under AMD's
# licence (read it); this repository does not carry them, so each person gets them from AMD directly.
# With them, scripts\play-nvidia.ps1 turns FSR 3 frame generation on by itself (about twice the frames shown on
# cards without DLSS frame generation: RTX 20 and 30). -NoFrameGen leaves it off.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$dir = Join-Path $root 'amd-sdk\FidelityFX\bin'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$base = 'https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0'
foreach ($name in 'amd_fidelityfx_loader_dx12.dll', 'amd_fidelityfx_framegeneration_dx12.dll') {
    $out = Join-Path $dir $name
    Write-Host "  $name"
    Invoke-WebRequest -Uri "$base/Kits/FidelityFX/signedbin/$name" -OutFile $out -UseBasicParsing
    $sig = Get-AuthenticodeSignature $out
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Advanced Micro Devices') {
        Remove-Item $out -Force
        throw "$name is not validly signed by AMD: removed."
    }
}
Invoke-WebRequest -Uri "$base/docs/license.md" -OutFile (Join-Path $root 'amd-sdk\FidelityFX\license.md') -UseBasicParsing
Write-Host "Done: AMD's FSR 3 frame generation files are in $dir (licence: amd-sdk\FidelityFX\license.md)."
