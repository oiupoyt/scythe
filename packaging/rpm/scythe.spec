Name:           scythe
Version:        0.2.24
Release:        1%{?dist}
Summary:        High-performance GPU hardware screen recorder and instant replay overlay

License:        GPL-3.0-only
URL:            https://github.com/oiupoyt/scythe
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  ffmpeg-devel
BuildRequires:  pipewire-devel
BuildRequires:  libva-devel
BuildRequires:  alsa-lib-devel
BuildRequires:  libxcb-devel
BuildRequires:  clang-devel
BuildRequires:  pkgconf-pkg-config
BuildRequires:  systemd-rpm-macros

Requires:       ffmpeg-free
Requires:       pipewire
Requires:       libva
Requires:       alsa-lib
Requires:       libxcb
Recommends:     pulseaudio-utils
Recommends:     xdg-desktop-portal

%description
High-performance GPU hardware screen recorder and instant replay overlay for Wayland and X11.

%prep
%autosetup

%build
cargo build --release

%install
rm -rf $RPM_BUILD_ROOT
install -D -m 0755 target/release/scythe %{buildroot}%{_bindir}/scythe
ln -sf %{_bindir}/scythe %{buildroot}%{_bindir}/scythe-daemon
ln -sf %{_bindir}/scythe %{buildroot}%{_bindir}/scythe-ui
install -D -m 0644 packaging/scythe.desktop %{buildroot}%{_datadir}/applications/com.scythe.Scythe.desktop
install -D -m 0644 packaging/linux/scythe-daemon.service %{buildroot}%{_userunitdir}/scythe-daemon.service
install -D -m 0644 assets/logo/scythe-256.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/scythe.png
install -D -m 0644 assets/logo/scythe.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/scythe.svg

%files
%license LICENSE NOTICE.md
%{_bindir}/scythe
%{_bindir}/scythe-daemon
%{_bindir}/scythe-ui
%{_datadir}/applications/com.scythe.Scythe.desktop
%{_userunitdir}/scythe-daemon.service
%{_datadir}/icons/hicolor/256x256/apps/scythe.png
%{_datadir}/icons/hicolor/scalable/apps/scythe.svg

%changelog
* Sun Dec 13 2026 oiupoyt - 0.2.24-1
- The portable Windows launcher no longer closes itself before unpacking
- Builds against FFmpeg 9.1
* Sun Nov 15 2026 oiupoyt - 0.2.23-1
- Recordings no longer freeze on their first frame after the daemon idles
- Stopping a recording keeps its last moments of audio; replay keeps all
  of its audio
- Stop, logout and systemctl stop finalize the recording instead of
  leaving an unplayable file
- Updates are verified against published SHA-256 checksums, and the
  tarball update now replaces the actual binary
- Config saves are atomic and private; settings changes no longer stall
  recording or restart the screen-share portal
* Tue Oct 21 2026 oiupoyt - 0.2.21-1
- Unified multicall binary: install scythe with the scythe-daemon, scythe-ui
  and compatibility symlinks
- Dropped the GTK 3 and GTK layer shell requirements, the GTK backend was
  retired
- Corrected the runtime dependency list against the actual build output
- Version tracked against Cargo.toml
* Wed Sep 02 2026 oiupoyt - 0.1.0-1
- Initial release of scythe
