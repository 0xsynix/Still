:; # ---- Linux / sh section (cmd treats ":;" lines as labels and skips them) ----
:; set -e
:; base="https://github.com/syrrnight/Still/releases/latest/download"
:; case "$(uname -m)" in x86_64|amd64) ;; *) echo "Still: only x86_64 Linux builds are published." >&2; exit 1;; esac
:; [ "$(uname -s)" = "Linux" ] || { echo "On macOS, use the .dmg for your Mac from the Releases page." >&2; exit 1; }
:; bin="$HOME/.local/share/still"; mkdir -p "$bin" "$HOME/.local/bin" "$HOME/.local/share/applications"
:; dl() { if command -v curl >/dev/null; then curl -fL --proto '=https' -o "$2" "$1"; else wget -O "$2" "$1"; fi; }
:; dl "$base/Still-linux-x64" "$bin/Still.new"; chmod +x "$bin/Still.new"; mv "$bin/Still.new" "$bin/Still"
:; dl "$base/Still.png" "$bin/Still.png" || true
:; ln -sf "$bin/Still" "$HOME/.local/bin/still"
:; printf '[Desktop Entry]\nType=Application\nName=Still\nComment=System Care\nExec=%s/Still\nIcon=%s/Still.png\nCategories=Utility;System;\nTerminal=false\n' "$bin" "$bin" > "$HOME/.local/share/applications/still.desktop"
:; echo "Still installed. Launch it from your app menu or run: still"
:; exit 0
@echo off
rem ---- Windows section ----
setlocal
set "base=https://github.com/syrrnight/Still/releases/latest/download"
set "dir=%LOCALAPPDATA%\Programs\Still"
if not exist "%dir%" mkdir "%dir%"
echo Downloading Still...
powershell -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference='Stop'; [Net.ServicePointManager]::SecurityProtocol='Tls12'; Invoke-WebRequest '%base%/Still.exe' -OutFile '%dir%\Still.new' -UseBasicParsing; Move-Item -Force '%dir%\Still.new' '%dir%\Still.exe'; $s=(New-Object -ComObject WScript.Shell).CreateShortcut([IO.Path]::Combine([Environment]::GetFolderPath('Programs'),'Still.lnk')); $s.TargetPath='%dir%\Still.exe'; $s.Save()"
if errorlevel 1 (echo Install failed. & exit /b 1)
echo Still installed. Find it in the Start menu.
start "" "%dir%\Still.exe"
endlocal
