#!/bin/bash
# tools/try-app.sh <disk image>: installs RustyObs as a user would, starts it, quits it as the Dock does, and removes it
# again with everything that it kept. Only for a Mac that nobody uses RustyObs on, such as that of GitHub.
set -euo pipefail
app=/Applications/RustyObs.app
kept="$HOME/Library/Application Support/RustyObs"
[ ! -e "$app" ] && [ ! -e "$kept" ] || { echo "There is a RustyObs already."; exit 1; }
shown=$(mktemp -d)
hdiutil attach -quiet -nobrowse -mountpoint "$shown" "$1"
cp -R "$shown/RustyObs.app" /Applications/
hdiutil detach -quiet "$shown"
trap 'pkill -x rustyobs || true; rm -rf "$app" "$kept"' EXIT
codesign --verify --strict --verbose=2 "$app"
open "$app"
wait_for() {
    for _ in $(seq 100); do
        if eval "$2"; then return; fi
        sleep .3
    done
    echo "Not in 30 seconds: $1"
    cat "$kept"/Logs/* || true
    exit 1
}
wait_for "it starts" 'pgrep -xq rustyobs'
# How many windows of it are on the screen.
windows='ObjC.import("CoreGraphics"); ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0))).filter(w => w.kCGWindowOwnerName === "RustyObs" && w.kCGWindowLayer === 0).length'
wait_for "its window opens" '[ "$(osascript -l JavaScript -e "$windows")" -ge 1 ]'
osascript -l JavaScript -e 'ObjC.import("AppKit"); $.NSRunningApplication.runningApplicationsWithBundleIdentifier("io.github.midnightkingg.RustyObs").js[0].terminate'
wait_for "it ends" '! pgrep -xq rustyobs'
cat "$kept"/Logs/*
grep -q "RustyObs ended" "$kept"/Logs/*
echo "It starts, and it ends as it should."
