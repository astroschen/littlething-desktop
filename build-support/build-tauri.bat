@echo off
REM ---------------------------------------------------------------------------
REM  LittleThing - Windows build entry point (Tauri)
REM
REM  Usage:
REM    build-support\build-tauri.bat            auto  (default)
REM    build-support\build-tauri.bat nsis      force the official route
REM    build-support\build-tauri.bat gnu        force the GNU route
REM
REM  Why this wrapper exists:
REM
REM    1. `tauri build` needs cargo on PATH. rustup normally adds
REM       %USERPROFILE%\.cargo\bin to PATH, but plenty of machines never got
REM       that (portable Rust install, a rebuilt system image, a PATH that got
REM       overwritten). The CLI then dies with:
REM           failed to run 'cargo metadata' command to get workspace directory:
REM           ... program not found
REM       So we put cargo on PATH ourselves before calling the CLI.
REM
REM    2. The official route (tauri build --bundles nsis) needs Visual Studio's
REM       C++ toolchain: the Rust MSVC target links the CRT dynamically and
REM       needs MSVC's link.exe + libs. Without VS that route cannot link at
REM       all -- it is not a "missing PATH" problem, it is a missing compiler.
REM       So:
REM         VS present -> official route  (NSIS installer)
REM         VS absent  -> build-windows-gnu.bat (single file exe, no installer)
REM       The two produce DIFFERENT artifacts; this script always says which
REM       one it took.
REM
REM  Artifacts:
REM    official -> src-tauri\target\release\bundle\nsis\*.exe  (installer)
REM    GNU     -> dist-tauri\LittleThing-<version>-x64.exe    (portable)
REM ---------------------------------------------------------------------------
setlocal enabledelayedexpansion

set SUPPORT=%~dp0

set MODE=%~1
if not defined MODE set MODE=auto

REM --- 1. cargo on PATH ------------------------------------------------------
if not defined CARGO_HOME set CARGO_HOME=%USERPROFILE%\.cargo
if exist "%CARGO_HOME%\bin\cargo.exe" (
  set "PATH=%CARGO_HOME%\bin;%PATH%"
) else (
  echo [build-tauri] ERROR: cargo not found at "%CARGO_HOME%\bin\cargo.exe"
  echo [build-tauri]        Install Rust from https://rustup.rs/ and retry.
  exit /b 1
)

REM --- 2. is Visual Studio available? ----------------------------------------
set HAVE_VS=0
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
  for /f "usebackq tokens=*" %%V in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do (
    if not "%%V"=="" set HAVE_VS=1
  )
)

if /i "%MODE%"=="gnu" goto :gnu
if /i "%MODE%"=="nsis" goto :nsis
if "%HAVE_VS%"=="1" goto :nsis

echo [build-tauri] Visual Studio not found -- the official route cannot link without it.
echo [build-tauri] Switching to the GNU route (single file exe, no installer).
goto :gnu

:nsis
where tauri >nul 2>&1
if errorlevel 1 (
  echo [build-tauri] ERROR: the Tauri CLI (tauri) is not on PATH.
  echo [build-tauri]        npm install -g @tauri-apps/cli@^2
  exit /b 1
)
echo [build-tauri] Using the official route: tauri build --bundles nsis
echo [build-tauri]   -^> NSIS installer in src-tauri\target\release\bundle\nsis\
tauri build --bundles nsis
exit /b !ERRORLEVEL!

:gnu
echo [build-tauri] Using the GNU route: build-windows-gnu.bat
echo [build-tauri]   -^> single file exe in dist-tauri\
call "%SUPPORT%build-windows-gnu.bat"
exit /b !ERRORLEVEL!
