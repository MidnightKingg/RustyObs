#!/bin/sh
# Runs a command as macOS runs an app: tools/as-app.sh <command> [arguments]
# What a helper in the background starts, as that of GitHub does, is woken up to 150 ms late, so that the Mac saves energy.
# Umbercast is not used that way, and no picture is in time then.
set -eu
folder=$(mktemp -d)
app=$folder/Tests.app
mkdir -p "$app/Contents/MacOS"
cat > "$app/Contents/Info.plist" <<'END'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>run</string>
<key>CFBundleIdentifier</key><string>io.github.midnightkingg.Umbercast.tests</string>
<key>CFBundleName</key><string>Tests</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSCameraUsageDescription</key><string>Without it, a web page cannot even ask.</string>
<key>NSMicrophoneUsageDescription</key><string>Without it, a web page cannot even ask.</string>
</dict></plist>
END
quoted() {
    for word; do printf "'%s' " "$(printf '%s' "$word" | sed "s/'/'\\\\''/g")"; done
}
{
    echo '#!/bin/sh'
    export -p
    # Not echo, which makes something else of each \ here.
    printf 'cd %s\n' "$(quoted "$PWD")"
    printf '%s > %s 2>&1\n' "$(quoted "$@")" "$(quoted "$folder/said")"
    printf 'echo $? > %s; mv %s %s\n' "$(quoted "$folder/ended.new")" "$(quoted "$folder/ended.new")" "$(quoted "$folder/ended")"
} > "$app/Contents/MacOS/run"
chmod +x "$app/Contents/MacOS/run"
: > "$folder/said"
tail -f "$folder/said" &
open -n "$app"
until [ -f "$folder/ended" ]; do sleep 1; done
sleep 1
kill $!
code=$(cat "$folder/ended")
rm -rf "$folder"
exit "$code"
