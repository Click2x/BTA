@echo off
rem Raises NVIDIA's shader heap for leonida.exe from the driver's 512 MB to 2048 MB, in the driver's own profile for
rem that one program. Try it when the game closes by itself with 0x887A0005 (device removed) on an NVIDIA card.
rem Windows asks for administrator rights: the driver keeps its profiles behind them.
rem   Set-NVIDIA-ShaderHeap.cmd           2048 MB
rem   Set-NVIDIA-ShaderHeap.cmd 1024      for cards with 8 GB or less
rem   Set-NVIDIA-ShaderHeap.cmd remove    back to the driver's own size
set "SIZE=%~1"
if "%SIZE%"=="" set "SIZE=2048"
set "PY=python"
where python >nul 2>nul || set "PY=py -3"
%PY% "%~dp0..\bta_nvheap.py" %SIZE%
echo.
pause
