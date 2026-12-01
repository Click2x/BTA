@echo off
rem Downloads AMD's two signed FSR 3 frame generation files (about 30 MB) from AMD's own GitHub (FidelityFX SDK)
rem and puts them where the launcher looks for them (amd-sdk\FidelityFX\bin in this folder). Run it once.
rem They are AMD's files under AMD's licence, which is saved beside them; this repository does not contain them.
rem With them, frame generation is on by default on cards without DLSS frame generation (RTX 20 and 30): about
rem twice the frames are shown. Without them the game runs all the same, showing only the frames it renders.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\get-amd-fsr.ps1" %*
echo.
pause
