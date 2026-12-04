@echo off
REM ---------------------------------------------------------------------------
REM  LittleThing - single-file Windows x64 build (GNU/MinGW toolchain)
REM
REM  Produces: dist-tauri\LittleThing-<version>-x64.exe   (standalone, ~3.4 MB)
REM
REM  Requirements:
REM    - Node.js 20+ (npm) - builds the TypeScript frontend into frontend\dist
REM    - Rust stable, host = x86_64-pc-windows-gnu
REM        rustup toolchain install stable-x86_64-pc-windows-gnu
REM        rustup default stable-x86_64-pc-windows-gnu
REM    - MinGW-w64 gcc/binutils (Windows resource file + the CRT shim)
REM        e.g. MSYS2: pacman -S mingw-w64-x86_64-gcc
REM
REM  Env vars you may override:
REM    MINGW_BIN   path to the mingw64 bin dir   (default: auto-detected, see below)
REM    MSYS_BIN    path to the msys2 usr bin dir (default: auto-detected, see below)
REM    CARGO_HOME  cargo home dir               (default: %USERPROFILE%\.cargo)
REM
REM  Where the toolchain is looked up (first hit wins):
REM    1. the MINGW_BIN / MSYS_BIN environment variables
REM    2. %MSYS2_ROOT%            (set by the MSYS2 installer)
REM    3. the usual install locations (%ProgramFiles%\msys64, C:\msys64, C:\mingw64, ...)
REM    4. whatever gcc.exe is already on PATH
REM
REM  Nothing here is hardcoded to one machine: the toolchain can live
REM  anywhere, and a wrong guess is a "gcc.exe not found" error instead of
REM  a mysterious link failure.
REM
REM  Two platform quirks are handled here:
REM    1. On windows-gnu, webview2-com links WebView2Loader dynamically, so the
REM       exe would need a side-by-side DLL.  The loader is switched to the
REM       static variant so the result is a single file.
REM    2. The static loader was built with MSVC and needs a few MSVC CRT
REM       symbols that MinGW does not export (/GS cookie, thread_local init,
REM       nothrow operator new).  shim.c / shim_cxx.S provide them.
REM ---------------------------------------------------------------------------
setlocal enabledelayedexpansion

set ROOT=%~dp0..
set SRC=%ROOT%\src-tauri
set SUPPORT=%~dp0

REM --- toolchain discovery -------------------------------------------------
REM     The MinGW toolchain can live anywhere.  Try, in order:
REM       the MINGW_BIN / MSYS_BIN env vars  ->  %MSYS2_ROOT%  ->  the usual
REM       install dirs  ->  gcc.exe on PATH.
if not defined MINGW_BIN call :probe_mingw
if not defined MSYS_BIN call :probe_msys
if not defined CARGO_HOME set CARGO_HOME=%USERPROFILE%\.cargo

if not defined MINGW_BIN (
  echo   ! ERROR: MinGW-w64 gcc.exe not found.
  echo           Install MSYS2 from https://www.msys2.org/ and then run:
  echo               pacman -S mingw-w64-x86_64-gcc
  echo           or point MINGW_BIN at the mingw64\bin dir that holds gcc.exe.
  goto :err
)
echo   using MinGW: %MINGW_BIN%

set PATH=%CARGO_HOME%\bin;%MINGW_BIN%;%MSYS_BIN%;%PATH%

REM --- 0. version ----------------------------------------------------------
REM     Read it out of Cargo.toml instead of hardcoding it. The version used to
REM     be baked into this script in five places, so every release bump had to
REM     edit the script too - and one missed spot silently shipped the
REM     previous build under the new name.
set VER=
for /f "tokens=2 delims== " %%V in ('findstr /b /c:"version" "%SRC%\Cargo.toml"') do set VER=%%~V
if not defined VER (
  echo   ! ERROR: cannot read the version from %SRC%\Cargo.toml
  goto :err
)
set OUT_EXE=%ROOT%\dist-tauri\LittleThing-%VER%-x64.exe
echo Building LittleThing %VER% (windows-gnu, single file)

REM --- 1. frontend -----------------------------------------------------------
REM     The frontend is TypeScript + Vite now (frontend\src -> frontend\dist).
REM     tauri-build embeds frontend\dist into the exe at COMPILE time, so it has
REM     to exist before cargo runs - a missing directory is a compile error.
REM     Always rebuilt (under 2 seconds) so a stale dist can never be shipped.
echo [1/6] building frontend...
where npm.cmd >nul 2>&1
if errorlevel 1 (
  echo   ! ERROR: npm.cmd not found on PATH.
  echo           Install Node.js 20 or newer from https://nodejs.org/ and retry.
  goto :err
)
pushd "%ROOT%"
if not exist "node_modules\vite" (
  echo       installing node dependencies...
  call npm ci || goto :err
)
call npm run build || goto :err
popd

REM --- 2. MSVC CRT compatibility shim ---------------------------------------
REM     built under %TEMP% because RUSTFLAGS cannot carry a path with spaces
set SHIMDIR=%TEMP%\littlething-build-shim
if not exist "%SHIMDIR%" mkdir "%SHIMDIR%"
echo [2/6] building MSVC compatibility shim...
call "%MINGW_BIN%\gcc.exe" -c -O2 -o "%SHIMDIR%\shim_c.o" "%SUPPORT%shim.c" || goto :err
call "%MINGW_BIN%\gcc.exe" -c    -o "%SHIMDIR%\shim_cxx.o" "%SUPPORT%shim_cxx.S" || goto :err
call "%MINGW_BIN%\ar.exe" rcs "%SHIMDIR%\shim.a" "%SHIMDIR%\shim_c.o" "%SHIMDIR%\shim_cxx.o" || goto :err

REM --- 1b. a short path for the shim ----------------------------------------
REM     RUSTFLAGS is split on spaces, so a temp path containing a space would
REM     turn into two arguments and break the link. The 8.3 short name has no
REM     spaces. If the volume has 8.3 names disabled we cannot build at all.
REM
REM     NOTE: the space test must not use `findstr /c:" "` - cmd strips the
REM     quotes before findstr sees them, so it ends up searching for an empty
REM     string and matches EVERY line (errorlevel is always 0). Comparing the
REM     value against a copy with all spaces removed is the reliable way.
for %%I in ("%SHIMDIR%") do set SHIMSHORT=%%~sI
set "SHIMNOSPACE=!SHIMSHORT: =!"
if not "!SHIMNOSPACE!"=="!SHIMSHORT!" (
  echo   ! ERROR: the temp path has spaces and no usable 8.3 short name:
  echo           !SHIMSHORT!
  echo           Set TEMP to a path without spaces and try again.
  goto :err
)

REM --- 2. fetch the cargo dependencies ---------------------------------------
REM     Step 3 looks for WebView2LoaderStatic.lib inside the cargo registry
REM     source tree. A fresh CI runner has an empty registry, so that search
REM     would fail before the build ever started. cargo fetch downloads AND
REM     unpacks the crate sources, which is all the search needs.
echo [3/6] fetching cargo dependencies...
pushd "%SRC%"
call cargo fetch --locked || goto :err
popd

REM --- 3. make the WebView2 loader static -----------------------------------
REM     webview2-com-sys copies <arch>\WebView2Loader.dll.lib into OUT_DIR and
REM     the linker resolves -lWebView2Loader.dll against it.  Replacing that
REM     import library with the static one makes the loader land inside the exe.
echo [4/6] switching WebView2 loader to static linking...
set PATCHED=0
for /f "delims=" %%F in ('powershell -NoProfile -ExecutionPolicy Bypass -Command "Get-ChildItem -Path '%CARGO_HOME%\registry\src' -Recurse -Filter 'WebView2LoaderStatic.lib' -ErrorAction SilentlyContinue | ForEach-Object { $d = Join-Path $_.DirectoryName 'WebView2Loader.dll.lib'; Copy-Item -Force $_.FullName $d; (Get-Item $d).LastWriteTime = Get-Date; $d }"') do (
  echo       %%F
  set PATCHED=1
)
if "!PATCHED!"=="0" (
  echo   ! ERROR: webview2-com-sys sources not found in the cargo registry.
  echo           Did step 2 fail? Is CARGO_HOME right?
  goto :err
)

REM --- 4. build -------------------------------------------------------------
REM     rust-lld is used as the linker, so no MSVC toolchain is required.
REM     The cargo fingerprints of webview2-com-sys and of the app are dropped
REM     so that (a) the loader build script re-copies the patched static
REM     library and (b) the final link really runs.
set RUSTFLAGS=-C linker=rust-lld -C link-arg=%SHIMSHORT%\shim.a
echo [5/6] cargo build --release...
pushd "%SRC%"
powershell -NoProfile -ExecutionPolicy Bypass -Command "foreach ($p in 'webview2-com-sys','littlething-cat-desktop') { Get-ChildItem -Path (Join-Path 'target\release\build' $p) -Directory -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item -Recurse -Force (Join-Path $_.FullName 'fingerprint') -ErrorAction SilentlyContinue } }"
REM --- 4b. tauri-build reads target\release\build\build (os error 3 if missing) ---
REM     The Tauri build script copies WebView2Loader.dll out of that directory.
REM     A fresh target/ does not have it, and read_dir on a missing directory
REM     aborts the build with "The system cannot find the path specified.".
REM     Create it so the copy step finds an (empty) directory instead of failing.
if not exist "%SRC%\target\release\build\build" mkdir "%SRC%\target\release\build\build"
call cargo build --release --locked || goto :err
popd

REM --- 5. publish -----------------------------------------------------------
echo [6/6] publishing...
if not exist "%ROOT%\dist-tauri" mkdir "%ROOT%\dist-tauri"
copy /y "%SRC%\target\release\littlething-cat-desktop.exe" "%OUT_EXE%" >nul
REM NOTE: a failed copy must be a hard error. When the target exe is locked
REM (a previous run left it open) the copy fails, but the script used to carry
REM on, print Done! and exit 0 -- leaving the PREVIOUS build in dist, which
REM looks like a successful build but has none of the current changes.
if errorlevel 1 goto :err
if not exist "%OUT_EXE%" goto :err
echo.
echo Done! Output: dist-tauri\LittleThing-%VER%-x64.exe
exit /b 0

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
REM     usr\bin carries the MSYS2 runtime (sh.exe, sed.exe, ...).  Optional:
REM     if it cannot be found we simply do not add it to PATH.
if not defined MSYS_BIN if exist "%MSYS2_ROOT%\usr\bin" set "MSYS_BIN=%MSYS2_ROOT%\usr\bin"
if not defined MSYS_BIN if exist "%ProgramFiles%\msys64\usr\bin" set "MSYS_BIN=%ProgramFiles%\msys64\usr\bin"
if not defined MSYS_BIN if exist "%ProgramData%\msys64\usr\bin" set "MSYS_BIN=%ProgramData%\msys64\usr\bin"
if not defined MSYS_BIN if exist "C:\msys64\usr\bin" set "MSYS_BIN=C:\msys64\usr\bin"
goto :eof

:err
echo.
echo BUILD FAILED
popd
exit /b 1
