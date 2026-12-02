@echo off
REM ---------------------------------------------------------------------------
REM  LittleThing - run the Rust unit tests
REM
REM  Usage:
REM    build-support\test.bat
REM
REM  Why this wrapper exists instead of a plain "cargo test":
REM
REM    The crate is a Tauri app, so even a unit test links the whole app -
REM    including the WebView2 loader. On the GNU (MinGW) toolchain the static
REM    loader is an MSVC-built object file that needs a few MSVC CRT symbols
REM    (/GS cookie, thread_local init, nothrow operator new) that MinGW does
REM    not export. build-windows-gnu.bat already solves that with
REM    shim.c / shim_cxx.S; this script reuses the same trick, so the tests
REM    link on a machine that has no Visual Studio.
REM
REM    With Visual Studio present there is nothing to do: the MSVC toolchain
REM    links the tests directly.
REM
REM  Environment:
REM    MINGW_BIN   path to the mingw64 bin dir  (default: auto-detected)
REM    MSYS_BIN    path to the msys2 usr bin dir (default: auto-detected)
REM    CARGO_HOME  cargo home dir (default: %USERPROFILE%\.cargo)
REM ---------------------------------------------------------------------------
setlocal enabledelayedexpansion

set SUPPORT=%~dp0
set SRC=%SUPPORT%..

REM --- 1. cargo on PATH ------------------------------------------------------
if not defined CARGO_HOME set CARGO_HOME=%USERPROFILE%\.cargo
if exist "%CARGO_HOME%\bin\cargo.exe" (
  set "PATH=%CARGO_HOME%\bin;%PATH%"
) else (
  echo [test] ERROR: cargo not found at "%CARGO_HOME%\bin\cargo.exe"
  echo [test]        Install Rust from https://rustup.rs/ and retry.
  exit /b 1
)

REM --- 2. toolchain detection ------------------------------------------------
set HAVE_VS=0
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
  for /f "usebackq tokens=*" %%V in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do (
    if not "%%V"=="" set HAVE_VS=1
  )
)

if "%HAVE_VS%"=="1" goto :msvc

REM --- 2a. GNU route: build the MSVC CRT shim ---------------------------------
if not defined MINGW_BIN call :probe_mingw
if not defined MSYS_BIN call :probe_msys
if not defined MINGW_BIN (
  echo [test] ERROR: MinGW-w64 gcc.exe not found.
  echo [test]        Install MSYS2 from https://www.msys2.org/ and then run:
  echo [test]            pacman -S mingw-w64-x86_64-gcc
  echo [test]        or point MINGW_BIN at the mingw64\bin dir that holds gcc.exe.
  exit /b 1
)
set PATH=%MINGW_BIN%;%MSYS_BIN%;%PATH%

set SHIMDIR=%TEMP%\littlething-build-shim
if not exist "%SHIMDIR%" mkdir "%SHIMDIR%"
echo [test] building MSVC compatibility shim...
call "%MINGW_BIN%\gcc.exe" -c -O2 -o "%SHIMDIR%\shim_c.o" "%SUPPORT%shim.c" || goto :err
call "%MINGW_BIN%\gcc.exe" -c    -o "%SHIMDIR%\shim_cxx.o" "%SUPPORT%shim_cxx.S" || goto :err
call "%MINGW_BIN%\ar.exe" rcs "%SHIMDIR%\shim.a" "%SHIMDIR%\shim_c.o" "%SHIMDIR%\shim_cxx.o" || goto :err

REM     RUSTFLAGS is split on spaces, so the shim path must not contain any.
for %%I in ("%SHIMDIR%") do set SHIMSHORT=%%~sI
set "SHIMNOSPACE=!SHIMSHORT: =!"
if not "!SHIMNOSPACE!"=="!SHIMSHORT!" (
  echo [test] ERROR: the temp path has spaces and no usable 8.3 short name:
  echo [test]        !SHIMSHORT!
  exit /b 1
)
set RUSTFLAGS=-C linker=rust-lld -C link-arg=%SHIMSHORT%\shim.a

REM --- 3. tauri-build reads target\<profile>\build\build (os error 3) ---------
REM     The Tauri build script copies WebView2Loader.dll out of that directory.
REM     A fresh target\ does not have it, and read_dir on a missing directory
REM     aborts the build with "The system cannot find the path specified.".
if not exist "%SRC%\src-tauri\target\debug\build\build" mkdir "%SRC%\src-tauri\target\debug\build\build"

echo [test] running cargo test (GNU toolchain + CRT shim)...
pushd "%SRC%\src-tauri"
call cargo test
set RC=!ERRORLEVEL!
popd
exit /b !RC!

:msvc
echo [test] running cargo test (MSVC toolchain)...
pushd "%SRC%\src-tauri"
call cargo test
set RC=!ERRORLEVEL!
popd
exit /b !RC!

:probe_mingw
REM     %MSYS2_ROOT% is set by the MSYS2 installer and points at the msys64 root.
if not defined MINGW_BIN if exist "%MSYS2_ROOT%\mingw64\bin\gcc.exe" set "MINGW_BIN=%MSYS2_ROOT%\mingw64\bin"
if not defined MINGW_BIN if exist "%ProgramFiles%\msys64\mingw64\bin\gcc.exe" set "MINGW_BIN=%ProgramFiles%\msys64\mingw64\bin"
if not defined MINGW_BIN if exist "%ProgramData%\msys64\mingw64\bin\gcc.exe" set "MINGW_BIN=%ProgramData%\msys64\mingw64\bin"
if not defined MINGW_BIN if exist "%ProgramData%\mingw64\mingw64\bin\gcc.exe" set "MINGW_BIN=%ProgramData%\mingw64\mingw64\bin"
if not defined MINGW_BIN if exist "C:\mingw64\bin\gcc.exe" set "MINGW_BIN=C:\mingw64\bin"
REM     last resort: whatever gcc.exe is already on PATH
if not defined MINGW_BIN for /f "delims=" %%G in ('where gcc.exe 2^>nul') do (
  for %%H in ("%%G") do set "MINGW_BIN=%%~dpH"
  goto :eof
)
goto :eof

:probe_msys
if not defined MSYS_BIN if exist "%MSYS2_ROOT%\usr\bin" set "MSYS_BIN=%MSYS2_ROOT%\usr\bin"
if not defined MSYS_BIN if exist "%ProgramFiles%\msys64\usr\bin" set "MSYS_BIN=%ProgramFiles%\msys64\usr\bin"
if not defined MSYS_BIN if exist "%ProgramData%\msys64\usr\bin" set "MSYS_BIN=%ProgramData%\msys64\usr\bin"
if not defined MSYS_BIN if exist "C:\msys64\usr\bin" set "MSYS_BIN=C:\msys64\usr\bin"
goto :eof

:err
echo.
echo TEST FAILED
popd
exit /b 1
