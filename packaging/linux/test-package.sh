#!/bin/sh
# Installs the packages that fit this distribution, and records with them.
#
#   packaging/linux/test-package.sh <folder with the packages> [bare]
#
# With "bare" it hides the libraries of Wayland, PipeWire and the GPU, and
# checks that X11 is recorded all the same.
#
# For a throwaway container: it installs software as root.
set -eu
DIST=$(readlink -f "$1")
cd "$(dirname "$(readlink -f "$0")")/../.."

if command -v apt-get >/dev/null; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get install -y ffmpeg python3 procps
    apt-get install -y --no-install-recommends "$DIST"/*.deb
elif command -v dnf >/dev/null; then
    dnf install -y ffmpeg-free python3 procps-ng util-linux
    dnf install -y --setopt=install_weak_deps=False "$DIST"/*.rpm
elif command -v zypper >/dev/null; then
    zypper --non-interactive install ffmpeg python3 procps util-linux
    zypper --non-interactive install --allow-unsigned-rpm --no-recommends "$DIST"/*.rpm
else
    # No package here: what the tarball and the AppImage need from the system.
    pacman -S --noconfirm --needed ffmpeg python procps-ng libxcb alsa-lib
fi

if [ "${2:-}" = bare ]; then
    apt-get install -y xvfb dbus python3-dbus python3-gi
    # The tools that check the result need some of them, so they are hidden
    # and not deleted.
    mkdir /opt/hidden
    find /usr/lib /lib -xdev \( -name 'libwayland-*.so*' -o -name 'libpipewire-*.so*' -o -name 'libxkbcommon*.so*' -o -name 'libva*.so*' \
        -o -name 'libdrm*.so*' -o -name 'libEGL*.so*' \) -exec mv -t /opt/hidden {} +
    ldconfig
    ls /opt/hidden
    for tool in ffmpeg ffprobe Xvfb; do
        printf '#!/bin/sh\nLD_LIBRARY_PATH=/opt/hidden exec /usr/bin/%s "$@"\n' "$tool" > "/usr/local/bin/$tool"
        chmod +x "/usr/local/bin/$tool"
    done
    bash tests/launch.sh /usr/bin/scythe
    exit
fi

check() { # check <name> <program>
    echo "=== $1"
    "$2" --version
    bash tests/e2e_mock.sh "$2"
}

if [ -x /usr/bin/scythe ]; then
    test -f /usr/lib/systemd/user/scythe-daemon.service
    test -f /usr/share/applications/com.scythe.Scythe.desktop
    check package /usr/bin/scythe
fi

T=$(mktemp -d)
tar xzf "$DIST/scythe-linux-x86_64.tar.gz" -C "$T"
HOME=$T/home bash "$T/scythe-linux-x86_64/install.sh"
check tarball "$T/home/.local/bin/scythe"

# Containers have no FUSE, so the image is unpacked instead of mounted.
(cd "$T" && cp "$DIST/scythe-x86_64.AppImage" . && chmod +x scythe-x86_64.AppImage && ./scythe-x86_64.AppImage --appimage-extract >/dev/null)
check AppImage "$T/squashfs-root/AppRun"
