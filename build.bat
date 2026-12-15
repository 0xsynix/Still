@echo off
rem One-click release build of Still for Windows. Output: target\release\Still.exe
cd /d "%~dp0"

where cargo >nul 2>nul || (
    echo Rust is not installed. Get it from https://rustup.rs and run this again.
    pause
    exit /b 1
)

echo Building Still (release)...
cargo build --release || (
    echo.
    echo Build failed. If it says "Access is denied", close Still first: the running exe is locked.
    pause
    exit /b 1
)

echo.
echo Done: %cd%\target\release\Still.exe
pause
