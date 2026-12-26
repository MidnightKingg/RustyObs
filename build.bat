@echo off
rem Builds Umbercast and its setup. Double-click it, or run it in a terminal.
rem It changes nothing outside of this folder, apart from what Cargo downloads for itself.
setlocal
cd /d "%~dp0"

where cargo >nul 2>nul
if errorlevel 1 (
    echo Rust is not installed yet. Get it from https://rustup.rs and say yes when it
    echo offers the Visual Studio build tools. Then run this again.
    goto failed
)

for /f "tokens=3" %%v in ('findstr /b /c:"version = " Cargo.toml') do set "version=%%~v"
echo Building Umbercast %version%. The first time takes some minutes.
cargo build --release --locked --workspace
if errorlevel 1 goto failed

rem The setup carries the program and the virtual camera behind itself.
cd target\release
copy /b /y umbercast-setup.exe + umbercast.exe + umbercast_camera.dll "Umbercast-%version%-Setup.exe" >nul
if errorlevel 1 goto failed

echo.
echo Done. In the folder target\release you find:
echo   umbercast.exe                 the program. Keep umbercast_camera.dll beside it.
echo   Umbercast-%version%-Setup.exe     the setup, which installs both.
if not defined CI pause
exit /b 0

:failed
echo.
echo Umbercast was not built. What went wrong is above.
if not defined CI pause
exit /b 1
