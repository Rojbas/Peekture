@echo off
rem Start SnapCraft for testing.
rem   run.cmd          -> start the last build immediately (no compiling)
rem   run.cmd build    -> incremental rebuild (only changed crates), then start
setlocal
cd /d "%~dp0"
set "PATH=%USERPROFILE%\tools\mingw64\bin;%USERPROFILE%\.cargo\bin;%PATH%"
if /i "%1"=="build" (
    cargo build --workspace -j 3 || goto :eof
)
if not exist "target\debug\snapcraft.exe" (
    echo No build found yet - building once, this takes a few minutes...
    cargo build --workspace -j 3 || goto :eof
)
start "" "target\debug\snapcraft.exe" %2 %3 %4
