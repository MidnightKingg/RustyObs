#!/bin/bash
# tools/world.sh <command…>: runs it with a display, a session, a sound server and a keyring of their own. The tests
# need these, and must not touch yours. It wants xvfb, openbox, dbus, pipewire-pulse, wireplumber, pulseaudio-utils
# and gnome-keyring.
# The first folder is not in /tmp: the pages of the tests are there, and what is beside a page can only be read by the engine.
export DISPLAY=:77 XDG_RUNTIME_DIR=$(mktemp -d -p ~) XDG_DATA_HOME=$(mktemp -d) XDG_STATE_HOME=$(mktemp -d)
unset WAYLAND_DISPLAY
trap 'rm -rf "$XDG_RUNTIME_DIR" "$XDG_DATA_HOME" "$XDG_STATE_HOME"' EXIT
dbus-run-session -- bash -c '
    Xvfb $DISPLAY -screen 0 1280x720x24 -nolisten tcp >/dev/null 2>&1 &
    pipewire >/dev/null 2>&1 &
    wireplumber >/dev/null 2>&1 &
    pipewire-pulse >/dev/null 2>&1 &
    for i in $(seq 100); do
        pactl info >/dev/null 2>&1 && [ -S /tmp/.X11-unix/X77 ] && break
        sleep .1
    done
    pactl load-module module-null-sink sink_name=speakers >/dev/null
    pactl set-default-sink speakers
    printf test | gnome-keyring-daemon --unlock --components=secrets >/dev/null 2>&1
    openbox >/dev/null 2>&1 &
    "$@"
    code=$?
    kill $(jobs -p)
    exit $code' _ "$@"
