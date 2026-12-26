#!/bin/sh
# Builds Umbercast. On Linux it makes a package for Debian, Ubuntu and their relatives, and an archive for the others. On a
# Mac it makes an app, and a disk image with it.
# It changes nothing outside of this folder, apart from what Cargo downloads for itself.
set -eu
cd "$(dirname "$0")"

fail() {
    echo "$1" >&2
    exit 1
}
command -v cargo >/dev/null || fail "Rust is not installed yet. Get it from https://rustup.rs and run this again."
mac=
[ "$(uname)" != Darwin ] || mac=1
[ -n "$mac" ] || for need in clang pkg-config; do
    command -v $need >/dev/null || missing=1
done
[ -n "$mac" ] || { [ -z "${missing-}" ] && pkg-config --exists libpipewire-0.3 openssl || fail "Something that the build needs is missing. On Debian and Ubuntu:
    sudo apt install build-essential pkg-config clang libpipewire-0.3-dev libssl-dev"; }

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
out=${CARGO_TARGET_DIR:-target}/release
echo "Building Umbercast $version. The first time takes some minutes."
# The oldest macOS that it runs with. Linux takes no notice.
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo build --release --locked -p umbercast

if [ -n "$mac" ]; then
    root=$out/image
    app=$root/Umbercast.app/Contents
    rm -rf "$root"
    mkdir -p "$app/MacOS" "$app/Resources" "$out/Umbercast.iconset"
    cp "$out/umbercast" "$app/MacOS/"
    cp LICENSE THIRD-PARTY.txt "$app/Resources/"
    sed "s/VERSION/$version/" assets/mac/Info.plist >"$app/Info.plist"
    for size in 16 32 128 256 512; do
        sips -z $size $size assets/logo.png --out "$out/Umbercast.iconset/icon_${size}x$size.png" >/dev/null
        [ $size = 512 ] || sips -z $((size * 2)) $((size * 2)) assets/logo.png --out "$out/Umbercast.iconset/icon_${size}x$size@2x.png" >/dev/null
    done
    iconutil -c icns "$out/Umbercast.iconset" -o "$app/Resources/Umbercast.icns"
    # Signed by nobody: that needs an account that Apple is paid for. It still shows whether somebody changed it.
    codesign --force --sign - --options runtime --entitlements assets/mac/rights.plist "$root/Umbercast.app"
    ln -s /Applications "$root/Applications"
    name=Umbercast-$version-Mac-$(uname -m).dmg
    hdiutil create -quiet -ov -volname Umbercast -srcfolder "$root" -format UDZO "$out/$name"
    echo
    echo "Done. In the folder $out you find:"
    echo "  image/Umbercast.app    the program"
    echo "  $name    the same to give to others"
    exit
fi

# As it lies in a system.
root=$out/package
rm -rf "$root"
install -D "$out/umbercast" "$root/usr/bin/umbercast"
install -Dm644 assets/umbercast.desktop "$root/usr/share/applications/umbercast.desktop"
install -Dm644 assets/logo.svg "$root/usr/share/icons/hicolor/scalable/apps/umbercast.svg"
install -Dm644 assets/logo.png "$root/usr/share/icons/hicolor/512x512/apps/umbercast.png"
install -Dm644 LICENSE "$root/usr/share/doc/umbercast/copyright"
install -Dm644 THIRD-PARTY.txt "$root/usr/share/doc/umbercast/THIRD-PARTY.txt"
name=Umbercast-$version-Linux-x86_64
tar -C "$root" --owner=0 --group=0 -czf "$out/$name.tar.gz" usr
if command -v dpkg-deb >/dev/null; then
    mkdir "$root/DEBIAN"
    # Only systems with a new AppArmor ask for this, and older ones cannot read it.
    if [ -e /etc/apparmor.d/abi/4.0 ]; then
        install -Dm644 assets/umbercast.apparmor "$root/etc/apparmor.d/umbercast"
        echo /etc/apparmor.d/umbercast >"$root/DEBIAN/conffiles"
        cat >"$root/DEBIAN/postinst" <<'END'
#!/bin/sh
set -e
if [ "$1" = configure ] && aa-enabled --quiet 2>/dev/null; then
    apparmor_parser -r -T -W /etc/apparmor.d/umbercast || true
fi
END
        chmod 755 "$root/DEBIAN/postinst"
    fi
    # The glibc of the system that builds it is the oldest that it runs with.
    cat >"$root/DEBIAN/control" <<END
Package: umbercast
Version: $version
Architecture: amd64
Maintainer: Umbercast <227062874+MidnightKingg@users.noreply.github.com>
Homepage: https://github.com/MidnightKingg/Umbercast
Section: video
Priority: optional
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= $(getconf GNU_LIBC_VERSION | cut -d' ' -f2)), libgcc-s1, libpipewire-0.3-0t64 | libpipewire-0.3-0, libssl3t64 | libssl3, libvulkan1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, ffmpeg
Recommends: mesa-vulkan-drivers, pipewire-pulse | pulseaudio, xdg-desktop-portal, xdg-utils, gnome-keyring | org.freedesktop.secrets, libwebkit2gtk-4.1-0, gstreamer1.0-libav, pkexec, kmod
Suggests: v4l2loopback-dkms
Description: Streams to several platforms at once while it records
 A free studio for streams and recordings, written from scratch in Rust.
END
    dpkg-deb --root-owner-group --build "$root" "$out/$name.deb" >/dev/null
fi

echo
echo "Done. In the folder $out you find:"
echo "  umbercast    the program"
(cd "$out" && ls "$name".*) | sed 's/^/  /'
