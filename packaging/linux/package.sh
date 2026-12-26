#!/usr/bin/env bash
# Makes the Linux packages out of a built binary.
#
#   packaging/linux/package.sh <binary> <version> <output folder>
#
# Runs on Debian or Ubuntu, with dpkg-dev, rpm, wget and file installed.
set -euo pipefail

BIN=$(readlink -f "$1")
VERSION=$2
OUT=$(mkdir -p "$3" && readlink -f "$3")
cd "$(dirname "$(readlink -f "$0")")/../.."
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# The files as they lie on a system, the same in every package.
ROOT=$WORK/root
install -Dm755 "$BIN" "$ROOT/usr/bin/scythe"
ln -s scythe "$ROOT/usr/bin/scythe-daemon"
ln -s scythe "$ROOT/usr/bin/scythe-ui"
install -Dm644 packaging/linux/scythe-daemon.service "$ROOT/usr/lib/systemd/user/scythe-daemon.service"
install -Dm644 packaging/scythe.desktop "$ROOT/usr/share/applications/com.scythe.Scythe.desktop"
install -Dm644 assets/logo/scythe-256.png "$ROOT/usr/share/icons/hicolor/256x256/apps/scythe.png"
install -Dm644 assets/logo/scythe.svg "$ROOT/usr/share/icons/hicolor/scalable/apps/scythe.svg"

echo "== tarball"
TAR=$WORK/scythe-linux-x86_64
mkdir "$TAR"
cp "$BIN" "$TAR/scythe"
ln -s scythe "$TAR/scythe-daemon"
ln -s scythe "$TAR/scythe-ui"
cp install.sh packaging/scythe.desktop packaging/linux/scythe-daemon.service assets/logo/scythe.svg assets/logo/scythe-256.png LICENSE NOTICE.md "$TAR/"
tar -czf "$OUT/scythe-linux-x86_64.tar.gz" -C "$WORK" scythe-linux-x86_64

echo "== deb"
DEB=$WORK/deb
cp -a "$ROOT" "$DEB"
install -Dm644 LICENSE "$DEB/usr/share/doc/scythe/copyright"
install -Dm644 NOTICE.md "$DEB/usr/share/doc/scythe/NOTICE.md"
# dpkg-shlibdeps reads the libraries off the binary, and wants a source tree.
mkdir -p "$WORK/debian"
echo "Source: scythe" > "$WORK/debian/control"
DEPENDS=$(cd "$WORK" && dpkg-shlibdeps -O "$ROOT/usr/bin/scythe" | sed 's/^shlibs:Depends=//')
mkdir "$DEB/DEBIAN"
cat > "$DEB/DEBIAN/control" << C
Package: scythe
Version: $VERSION
Section: video
Priority: optional
Architecture: amd64
Maintainer: oiupoyt
Homepage: https://github.com/oiupoyt/scythe
Depends: $DEPENDS
Recommends: libpipewire-0.3-0, libwayland-client0, libwayland-egl1, libxkbcommon0, libegl1, libgles2, libva2, libva-drm2, libdrm2, va-driver-all | va-driver, pulseaudio-utils, xdg-desktop-portal
Description: Screen recorder with instant replay
 Records the screen on Wayland and X11, encodes on the GPU where it can, and
 saves the last minutes on a key press.
C
cat "$DEB/DEBIAN/control"
dpkg-deb --root-owner-group --build "$DEB" "$OUT/scythe_${VERSION}_amd64.deb"

echo "== rpm"
RPM=$WORK/rpm
mkdir -p "$RPM"
REQUIRES=$(objdump -p "$BIN" | awk '/NEEDED/ {print $2}' | grep -vE '^(libc|libm|libdl|libpthread|librt|ld-linux.*|libgcc_s)\.so' | sed 's/.*/Requires: &()(64bit)/')
cat > "$RPM/scythe.spec" << S
Name: scythe
Version: $VERSION
Release: 1
Summary: Screen recorder with instant replay
License: GPL-3.0-only
URL: https://github.com/oiupoyt/scythe
BuildArch: x86_64
AutoReqProv: no
$REQUIRES
$(printf 'Recommends: %s()(64bit)\n' libpipewire-0.3.so.0 libwayland-client.so.0 libwayland-egl.so.1 libxkbcommon.so.0 libEGL.so.1 libGLESv2.so.2 libva.so.2 libva-drm.so.2 libdrm.so.2)
Recommends: pulseaudio-utils
Recommends: xdg-desktop-portal

%description
Records the screen on Wayland and X11, encodes on the GPU where it can, and
saves the last minutes on a key press.

%install
cp -a $ROOT/. %{buildroot}/
install -Dm644 $PWD/LICENSE %{buildroot}/usr/share/licenses/scythe/LICENSE
install -Dm644 $PWD/NOTICE.md %{buildroot}/usr/share/licenses/scythe/NOTICE.md

%files
%defattr(-,root,root,-)
/usr/bin/scythe
/usr/bin/scythe-daemon
/usr/bin/scythe-ui
/usr/lib/systemd/user/scythe-daemon.service
/usr/share/applications/com.scythe.Scythe.desktop
/usr/share/icons/hicolor/256x256/apps/scythe.png
/usr/share/icons/hicolor/scalable/apps/scythe.svg
/usr/share/licenses/scythe
S
rpmbuild --quiet --define "_topdir $RPM" --define "_build_id_links none" --define "_rpmfilename %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm" -bb "$RPM/scythe.spec"
cp "$RPM"/RPMS/*.rpm "$OUT/"
rpm -qp --requires "$OUT"/*.rpm

echo "== AppImage"
APP=$WORK/AppDir
cp -a "$ROOT" "$APP"
rm -r "$APP/usr/lib"
cat > "$APP/AppRun" << 'A'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/scythe" "$@"
A
chmod +x "$APP/AppRun"
cp assets/logo/scythe-256.png "$APP/scythe.png"
ln -s scythe.png "$APP/.DirIcon"
ln -s usr/share/applications/com.scythe.Scythe.desktop "$APP/com.scythe.Scythe.desktop"
wget -q https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage -O "$WORK/appimagetool"
chmod +x "$WORK/appimagetool"
ARCH=x86_64 "$WORK/appimagetool" --appimage-extract-and-run "$APP" "$OUT/scythe-x86_64.AppImage"
ls -la "$OUT"
