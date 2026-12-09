@echo off
rem DLSS frame generation on NVIDIA RTX 20 and 30 cards. Downloads sdli1995's dlssg_for_sm86 (MIT, about 60 MB, from
rem its author's GitHub; the release BTA was tested with, checked by SHA-256) and puts it beside the game's exe.
rem With it, the launcher uses DLSS frame generation 2x instead of FSR 3. Run it once, after the first build.
rem RTX 40 and 50 cards have DLSS frame generation built in and don't need it. To remove it: add -Remove.
rem Needs NVIDIA driver R580 or newer and hardware-accelerated GPU scheduling on in Windows' graphics settings.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\get-dlssg-mod.ps1" %*
echo.
pause
