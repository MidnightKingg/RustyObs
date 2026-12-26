#!/bin/bash
# tools/try-app.sh <disk image>: installs Umbercast as a user would, starts it, quits it as the Dock does, and removes it
# again with everything that it kept. Only for a Mac that nobody uses Umbercast on, such as that of GitHub.
set -euo pipefail
app=/Applications/Umbercast.app
kept="$HOME/Library/Application Support/Umbercast"
[ ! -e "$app" ] && [ ! -e "$kept" ] || { echo "There is a Umbercast already."; exit 1; }
shown=$(mktemp -d)
hdiutil attach -quiet -nobrowse -mountpoint "$shown" "$1"
cp -R "$shown/Umbercast.app" /Applications/
hdiutil detach -quiet "$shown"
trap 'pkill -x umbercast || true; rm -rf "$app" "$kept"' EXIT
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
wait_for "it starts" 'pgrep -xq umbercast'
# How many windows of it are on the screen.
windows='ObjC.import("CoreGraphics"); ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0))).filter(w => w.kCGWindowOwnerName === "Umbercast" && w.kCGWindowLayer === 0).length'
wait_for "its window opens" '[ "$(osascript -l JavaScript -e "$windows")" -ge 1 ]'
osascript -l JavaScript -e 'ObjC.import("AppKit"); $.NSRunningApplication.runningApplicationsWithBundleIdentifier("io.github.midnightkingg.Umbercast").js[0].terminate'
wait_for "it ends" '! pgrep -xq umbercast'
cat "$kept"/Logs/*
grep -q "Umbercast ended" "$kept"/Logs/*
echo "It starts, and it ends as it should."
