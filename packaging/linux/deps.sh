#!/usr/bin/env bash
# Builds what the released Linux binaries need on an old distribution: the
# FFmpeg that is linked into them, and newer PipeWire headers.
#
#   packaging/linux/deps.sh <prefix>
#
# Afterwards build with
#   PKG_CONFIG_PATH=<prefix>/lib/pkgconfig RUSTFLAGS="-L native=<prefix>/lib" \
#       cargo build --release --features bundled
#
# A binary linked to the FFmpeg of one distribution starts on that one only.
# This one has just what Scythe uses. libva stays on the system: it has to fit
# the GPU driver there. See optional.sh for what may be missing altogether.
#
# Needs nasm, make, meson, gcc, pkg-config, curl, git, and the development
# files of libva, libdrm, libpipewire, libxkbcommon, libopus and libssl.
set -euo pipefail

PREFIX=$(mkdir -p "$1" && readlink -f "$1")
FFMPEG=9.1
FFMPEG_SHA256=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
X264=b35605ace3ddf7c1a5d67a2eb553f034aef41d55
# Newer headers need newer NVIDIA drivers. These work from 522 on.
NV_HEADERS=451da99614412a7f9526ef301a5ee0c7a6f9ad76
PIPEWIRE=0.3.65
DAV1D=1.5.1

HERE=$(dirname "$(readlink -f "$0")")
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
cd "$WORK"

fetch() { # fetch <url> <commit> <folder>
    git init -q "$3"
    git -C "$3" fetch -q --depth 1 "$1" "$2"
    git -C "$3" checkout -q FETCH_HEAD
}

fetch https://github.com/FFmpeg/nv-codec-headers.git $NV_HEADERS nv
make -s -C nv install PREFIX="$PREFIX"

# The pipewire crate needs these headers. The library may be older: what they
# add is inline.
fetch https://github.com/PipeWire/pipewire.git refs/tags/$PIPEWIRE pipewire
mkdir -p "$PREFIX/include/spa-0.2" "$PREFIX/include/pipewire-0.3" "$PREFIX/lib/pkgconfig"
cp -r pipewire/spa/include/spa "$PREFIX/include/spa-0.2/"
cp -r pipewire/src/pipewire "$PREFIX/include/pipewire-0.3/"
sed "s/@PIPEWIRE_API_VERSION@/\"0.3\"/; s/@PIPEWIRE_VERSION_MAJOR@/0/g; s/@PIPEWIRE_VERSION_MINOR@/3/g; s/@PIPEWIRE_VERSION_MICRO@/${PIPEWIRE##*.}/g" \
    pipewire/src/pipewire/version.h.in > "$PREFIX/include/pipewire-0.3/pipewire/version.h"
for name in libpipewire-0.3 libspa-0.2; do
    sed "s|^includedir=.*|includedir=$PREFIX/include|" "$(pkg-config --variable=pcfiledir $name)/$name.pc" > "$PREFIX/lib/pkgconfig/$name.pc"
done

fetch https://code.videolan.org/videolan/x264.git $X264 x264
(cd x264 && ./configure --prefix="$PREFIX" --enable-static --enable-pic --disable-cli --disable-opencl)
make -s -C x264 -j"$(nproc)" install

# FFmpeg's own AV1 decoder needs a GPU.
fetch https://code.videolan.org/videolan/dav1d.git refs/tags/$DAV1D dav1d
meson setup dav1d/build dav1d --prefix="$PREFIX" --libdir=lib --buildtype=release --default-library=static -Denable_tools=false -Denable_tests=false
ninja -C dav1d/build install

# Static copies of these two, where nothing shared hides them.
for name in opus openssl libssl libcrypto; do
    dir=$(pkg-config --variable=libdir "$name")
    sed "s|^libdir=.*|libdir=$PREFIX/lib|" "$(pkg-config --variable=pcfiledir "$name")/$name.pc" > "$PREFIX/lib/pkgconfig/$name.pc"
done
cp "$dir"/libopus.a "$dir"/libssl.a "$dir"/libcrypto.a "$PREFIX/lib/"

curl -sSfL "https://ffmpeg.org/releases/ffmpeg-$FFMPEG.tar.xz" -o ffmpeg.tar.xz
echo "$FFMPEG_SHA256  ffmpeg.tar.xz" | sha256sum -c -
tar xJf ffmpeg.tar.xz
cd "ffmpeg-$FFMPEG"
PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig" ./configure --prefix="$PREFIX" \
    --enable-static --disable-shared --enable-pic --pkg-config-flags=--static \
    --disable-programs --disable-doc --disable-debug --disable-autodetect --disable-everything \
    --enable-gpl --enable-version3 \
    --enable-libx264 --enable-libdav1d --enable-libopus --enable-openssl --enable-libdrm --enable-vaapi --enable-ffnvcodec --enable-nvenc \
    --enable-encoder=h264_vaapi,hevc_vaapi,av1_vaapi,h264_nvenc,hevc_nvenc,av1_nvenc,libx264,libopus,aac \
    --enable-decoder=h264,hevc,libdav1d,vp8,vp9 \
    --enable-muxer=mp4,mov,matroska,webm,flv --enable-demuxer=mov,matroska \
    --enable-parser=h264,hevc,av1,vp8,vp9,aac,opus \
    --enable-bsf=h264_mp4toannexb,hevc_mp4toannexb,extract_extradata,aac_adtstoasc \
    --enable-protocol=file,tcp,tls,rtmp,rtmps \
    --enable-filter=buffer,buffersink,scale,format,crop,pad,hwupload,scale_vaapi,pad_vaapi \
    || { tail -30 ffbuild/config.log; exit 1; }
make -s -j"$(nproc)" install

"$HERE/optional.sh" va libva.so.2 "$PREFIX/lib"
"$HERE/optional.sh" va-drm libva-drm.so.2 "$PREFIX/lib"
"$HERE/optional.sh" drm libdrm.so.2 "$PREFIX/lib"
"$HERE/optional.sh" pipewire-0.3 libpipewire-0.3.so.0 "$PREFIX/lib"
"$HERE/optional.sh" xkbcommon libxkbcommon.so.0 "$PREFIX/lib"
