#!/bin/sh
# Builds RustyObs for Linux, a package for Debian, Ubuntu and their relatives, and an archive for the others.
# It changes nothing outside of this folder, apart from what Cargo downloads for itself.
set -eu
cd "$(dirname "$0")"

fail() {
    echo "$1" >&2
    exit 1
}
command -v cargo >/dev/null || fail "Rust is not installed yet. Get it from https://rustup.rs and run this again."
for need in clang pkg-config; do
    command -v $need >/dev/null || missing=1
done
[ -z "${missing-}" ] && pkg-config --exists libpipewire-0.3 openssl || fail "Something that the build needs is missing. On Debian and Ubuntu:
    sudo apt install build-essential pkg-config clang libpipewire-0.3-dev libssl-dev"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
out=${CARGO_TARGET_DIR:-target}/release
echo "Building RustyObs $version. The first time takes some minutes."
cargo build --release --locked -p rustyobs

# As it lies in a system.
root=$out/package
rm -rf "$root"
install -D "$out/rustyobs" "$root/usr/bin/rustyobs"
install -Dm644 assets/rustyobs.desktop "$root/usr/share/applications/rustyobs.desktop"
install -Dm644 assets/logo.svg "$root/usr/share/icons/hicolor/scalable/apps/rustyobs.svg"
install -Dm644 assets/logo.png "$root/usr/share/icons/hicolor/512x512/apps/rustyobs.png"
install -Dm644 LICENSE "$root/usr/share/doc/rustyobs/copyright"
install -Dm644 THIRD-PARTY.txt "$root/usr/share/doc/rustyobs/THIRD-PARTY.txt"
name=RustyObs-$version-Linux-x86_64
tar -C "$root" --owner=0 --group=0 -czf "$out/$name.tar.gz" usr
if command -v dpkg-deb >/dev/null; then
    mkdir "$root/DEBIAN"
    # The glibc of the system that builds it is the oldest that it runs with.
    cat >"$root/DEBIAN/control" <<END
Package: rustyobs
Version: $version
Architecture: amd64
Maintainer: RustyObs <227062874+MidnightKingg@users.noreply.github.com>
Homepage: https://github.com/MidnightKingg/RustyObs
Section: video
Priority: optional
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= $(getconf GNU_LIBC_VERSION | cut -d' ' -f2)), libgcc-s1, libpipewire-0.3-0t64 | libpipewire-0.3-0, libssl3t64 | libssl3, libvulkan1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, ffmpeg
Recommends: mesa-vulkan-drivers, pipewire-pulse | pulseaudio, xdg-desktop-portal, gnome-keyring | org.freedesktop.secrets
Description: Streams to several platforms at once while it records
 A free studio for streams and recordings, written from scratch in Rust.
END
    dpkg-deb --root-owner-group --build "$root" "$out/$name.deb" >/dev/null
fi

echo
echo "Done. In the folder $out you find:"
echo "  rustyobs    the program"
(cd "$out" && ls "$name".*) | sed 's/^/  /'
