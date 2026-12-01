#!/usr/bin/env bash
# Cross-compiles the minimal GPL ffmpeg.exe that WE-Grab ships (Windows x64, static, no DLLs) from pinned sources
# (ci/ffmpeg/versions.env), and packs the exact sources and the license texts of everything linked in.
#
#   bash ci/ffmpeg/build.sh
#
# Needs Ubuntu 24.04 (or similar) with:
#   sudo apt-get install -y mingw-w64 nasm pkg-config cmake make git curl xz-utils binutils-mingw-w64-x86-64
# Writes to $OUT (default ./ffmpeg-out):
#   ffmpeg.exe                       stripped, static
#   ffmpeg-sources-<version>.tar.xz  the sources that were built, the build scripts, license texts, BUILD-INFO.txt
#   BUILD-INFO.txt                   versions, commits, hashes, toolchain and configure lines
#   licenses/                        the license texts of ffmpeg, x264, libvpx, libwebp and zlib
# $WORK (default /tmp/wegrab-ffmpeg) is scratch space. Its path ends up in the configure lines on purpose, so the
# same inputs give the same binary wherever the script runs.
set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=versions.env
. "$HERE/versions.env"

WORK=${WORK:-/tmp/wegrab-ffmpeg}
OUT=${OUT:-$PWD/ffmpeg-out}
JOBS=${JOBS:-$(nproc)}
TRIPLE=x86_64-w64-mingw32
DL=$WORK/dl STAGE=$WORK/stage BUILD=$WORK/build PREFIX=$WORK/prefix
export SOURCE_DATE_EPOCH TZ=UTC LC_ALL=C

die() { echo "error: $*" >&2; exit 1; }
step() { echo; echo "=== $*"; }
join() { local IFS=,; echo "$*"; }

rm -rf "$STAGE" "$BUILD" "$PREFIX" "$OUT"
mkdir -p "$DL" "$STAGE" "$BUILD" "$PREFIX/lib/pkgconfig" "$OUT/licenses"
OUT=$(cd "$OUT" && pwd)

# ---------------------------------------------------------------------------------------------------------------
# Sources: download, verify, unpack pristine into $STAGE. Everything below is built from copies of these folders.
# ---------------------------------------------------------------------------------------------------------------
fetch_tar() { # <dir name inside the archive> <url> <sha256>
    local dir=$1 url=$2 sha=$3 file="$DL/$(basename "$2")"
    if [ ! -f "$file" ] || ! echo "$sha  $file" | sha256sum -c --status -; then
        curl -fsSL --retry 5 --retry-all-errors -o "$file" "$url"
    fi
    echo "$sha  $file" | sha256sum -c - || die "SHA-256 mismatch for $url"
    tar -xf "$file" -C "$STAGE"
    [ -d "$STAGE/$dir" ] || die "$file does not contain $dir/"
}

fetch_git() { # <dir name> <url> <commit> [tag]
    local dir=$1 url=$2 commit=$3 tag=${4:-} tmp="$WORK/git-$1" got
    rm -rf "$tmp"
    git init -q "$tmp"
    if [ -n "$tag" ]; then
        git -C "$tmp" fetch -q --depth 1 "$url" "refs/tags/$tag"
    else
        git -C "$tmp" fetch -q --depth 1 "$url" "$commit"
    fi
    got=$(git -C "$tmp" rev-parse 'FETCH_HEAD^{commit}')
    [ "$got" = "$commit" ] || die "$url ${tag:-$commit} is commit $got, expected $commit"
    git -C "$tmp" archive --format=tar --prefix="$dir/" "$commit" | tar -x -C "$STAGE"
    rm -rf "$tmp"
}

step "Fetch and verify sources"
FFMPEG_DIR=ffmpeg-$FFMPEG_VERSION
X264_DIR=x264-${X264_COMMIT:0:12}
LIBVPX_DIR=libvpx-${LIBVPX_TAG#v}
LIBWEBP_DIR=libwebp-${LIBWEBP_TAG#v}
ZLIB_DIR=zlib-$ZLIB_VERSION
fetch_tar "$FFMPEG_DIR" "$FFMPEG_URL" "$FFMPEG_SHA256"
fetch_tar "$ZLIB_DIR" "$ZLIB_URL" "$ZLIB_SHA256"
fetch_git "$X264_DIR" "$X264_GIT" "$X264_COMMIT"
fetch_git "$LIBVPX_DIR" "$LIBVPX_GIT" "$LIBVPX_COMMIT" "$LIBVPX_TAG"
fetch_git "$LIBWEBP_DIR" "$LIBWEBP_GIT" "$LIBWEBP_COMMIT" "$LIBWEBP_TAG"

# Build in copies so $STAGE stays exactly what was downloaded.
for d in "$FFMPEG_DIR" "$ZLIB_DIR" "$X264_DIR" "$LIBVPX_DIR" "$LIBWEBP_DIR"; do cp -a "$STAGE/$d" "$BUILD/$d"; done

CFLAGS_COMMON="-O2 -ffile-prefix-map=$BUILD=/build -ffile-prefix-map=$PREFIX=/prefix"
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig" PKG_CONFIG_PATH=

# ---------------------------------------------------------------------------------------------------------------
# Libraries
# ---------------------------------------------------------------------------------------------------------------
step "zlib $ZLIB_VERSION"
(
    cd "$BUILD/$ZLIB_DIR"
    CHOST=$TRIPLE CFLAGS="$CFLAGS_COMMON" ./configure --static --prefix="$PREFIX"
    make -j"$JOBS"
    make install
)

step "x264 ${X264_COMMIT:0:12}"
(
    cd "$BUILD/$X264_DIR"
    ./configure --host=$TRIPLE --cross-prefix=$TRIPLE- --prefix="$PREFIX" \
        --enable-static --disable-cli --disable-opencl --disable-avs --disable-swscale --disable-lavf \
        --disable-ffms --disable-gpac --disable-lsmash --disable-bashcompletion --bit-depth=8 \
        --extra-cflags="$CFLAGS_COMMON"
    make -j"$JOBS"
    make install
)

step "libvpx $LIBVPX_TAG"
(
    cd "$BUILD/$LIBVPX_DIR"
    CROSS=$TRIPLE- ./configure --target=x86_64-win64-gcc --prefix="$PREFIX" \
        --enable-static --disable-shared --enable-vp9 --disable-vp8 \
        --disable-examples --disable-tools --disable-docs --disable-unit-tests \
        --disable-install-bins --disable-install-docs --disable-install-srcs \
        --extra-cflags="$CFLAGS_COMMON"
    make -j"$JOBS"
    make install
)

step "libwebp $LIBWEBP_TAG"
LIBWEBP_ARGS=(
    -G "Unix Makefiles"
    -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=x86_64
    -DCMAKE_C_COMPILER=$TRIPLE-gcc -DCMAKE_RC_COMPILER=$TRIPLE-windres
    -DCMAKE_BUILD_TYPE=Release "-DCMAKE_C_FLAGS=$CFLAGS_COMMON"
    "-DCMAKE_INSTALL_PREFIX=$PREFIX" -DCMAKE_INSTALL_LIBDIR=lib
    -DBUILD_SHARED_LIBS=OFF -DWEBP_BUILD_ANIM_UTILS=OFF -DWEBP_BUILD_CWEBP=OFF -DWEBP_BUILD_DWEBP=OFF
    -DWEBP_BUILD_GIF2WEBP=OFF -DWEBP_BUILD_IMG2WEBP=OFF -DWEBP_BUILD_VWEBP=OFF -DWEBP_BUILD_WEBPINFO=OFF
    -DWEBP_BUILD_WEBPMUX=OFF -DWEBP_BUILD_LIBWEBPMUX=OFF -DWEBP_BUILD_EXTRAS=OFF
)
(
    cmake -S "$BUILD/$LIBWEBP_DIR" -B "$BUILD/libwebp-cmake" "${LIBWEBP_ARGS[@]}"
    cmake --build "$BUILD/libwebp-cmake" -j"$JOBS"
    cmake --install "$BUILD/libwebp-cmake"
)

# ---------------------------------------------------------------------------------------------------------------
# FFmpeg: only what WE-Grab runs (src-tauri/src/ffmpeg.rs: stills, the lossless capture, the four clip encodes and the
# loop/GIF filter graphs; src-tauri/tests/live.rs also decodes the results). scripts/smoke-ffmpeg.ps1 runs every one
# of those command lines against the finished exe, so a missing component fails CI instead of the app.
# ---------------------------------------------------------------------------------------------------------------
ENCODERS=(png mjpeg gif ffv1 rawvideo libx264 libx264rgb libvpx_vp9 libwebp)
DECODERS=(rawvideo h264 vp9 ffv1 gif png mjpeg webp)
DEMUXERS=(rawvideo matroska mov gif image2 image2pipe)
MUXERS=(image2 image2pipe webp matroska mp4 webm gif rawvideo)
PARSERS=(h264 vp9 png mjpeg gif webp)
BSFS=(null extract_extradata vp9_superframe vp9_superframe_split h264_mp4toannexb)
PROTOCOLS=(file pipe)
FILTERS=(buffer buffersink null format scale crop trim setpts fps xfade fade concat split palettegen paletteuse
    setsar abuffer abuffersink anull aformat)

FFMPEG_ARGS=(
    --prefix=/ffmpeg --arch=x86_64 --target-os=mingw32 --cross-prefix=$TRIPLE-
    --pkg-config=pkg-config --pkg-config-flags=--static
    --enable-gpl --enable-version3 --enable-static --disable-shared
    --disable-everything --disable-autodetect --disable-network
    --disable-doc --disable-debug --disable-ffplay --disable-ffprobe --disable-avdevice
    --enable-libx264 --enable-libvpx --enable-libwebp --enable-zlib
    --enable-encoder="$(join "${ENCODERS[@]}")"
    --enable-decoder="$(join "${DECODERS[@]}")"
    --enable-demuxer="$(join "${DEMUXERS[@]}")"
    --enable-muxer="$(join "${MUXERS[@]}")"
    --enable-parser="$(join "${PARSERS[@]}")"
    --enable-bsf="$(join "${BSFS[@]}")"
    --enable-protocol="$(join "${PROTOCOLS[@]}")"
    --enable-filter="$(join "${FILTERS[@]}")"
    --extra-cflags="-I$PREFIX/include $CFLAGS_COMMON"
    --extra-ldflags="-L$PREFIX/lib -static -Wl,--no-insert-timestamp"
)

step "FFmpeg $FFMPEG_VERSION"
(
    cd "$BUILD/$FFMPEG_DIR"
    ./configure "${FFMPEG_ARGS[@]}" || { tail -n 60 ffbuild/config.log; exit 1; }
    make -j"$JOBS" ffmpeg.exe
)
cp "$BUILD/$FFMPEG_DIR/ffmpeg.exe" "$OUT/ffmpeg.exe"
$TRIPLE-strip --strip-all "$OUT/ffmpeg.exe"

step "Check the exe"
DLLS=$($TRIPLE-objdump -p "$OUT/ffmpeg.exe" | awk '/DLL Name:/ {print $3}' | sort -u)
echo "$DLLS"
# Only DLLs that ship with Windows may be imported: the build must be fully static.
if echo "$DLLS" | grep -Eiq 'libgcc|libwinpthread|libstdc|libx264|libvpx|libwebp|zlib|libz'; then
    die "ffmpeg.exe imports a DLL that is not part of Windows"
fi
ls -l "$OUT/ffmpeg.exe"

# ---------------------------------------------------------------------------------------------------------------
# License texts, BUILD-INFO.txt and the sources tarball
# ---------------------------------------------------------------------------------------------------------------
step "Licenses, BUILD-INFO.txt and sources tarball"
cp "$STAGE/$FFMPEG_DIR/COPYING.GPLv3" "$OUT/licenses/ffmpeg-LICENSE.txt"
cp "$STAGE/$X264_DIR/COPYING" "$OUT/licenses/x264-COPYING.txt"
cp "$STAGE/$LIBVPX_DIR/LICENSE" "$OUT/licenses/libvpx-LICENSE.txt"
cp "$STAGE/$LIBVPX_DIR/PATENTS" "$OUT/licenses/libvpx-PATENTS.txt"
cp "$STAGE/$LIBWEBP_DIR/COPYING" "$OUT/licenses/libwebp-COPYING.txt"
cp "$STAGE/$LIBWEBP_DIR/PATENTS" "$OUT/licenses/libwebp-PATENTS.txt"
cp "$STAGE/$ZLIB_DIR/LICENSE" "$OUT/licenses/zlib-LICENSE.txt"

tool_versions() {
    dpkg-query -W -f='  ${Package} ${Version}\n' gcc-mingw-w64-x86-64-win32 binutils-mingw-w64-x86-64 \
        mingw-w64-x86-64-dev nasm cmake 2>/dev/null || true
    echo "  $($TRIPLE-gcc --version | head -n1)"
}

{
    cat <<EOF
WE-Grab minimal FFmpeg build
============================

This is the exact source of the ffmpeg.exe shipped with WE-Grab, and how it was built. FFmpeg is licensed under the
GNU GPL version 3 (configured with --enable-gpl --enable-version3); the license texts are in licenses/.
WE-Grab runs ffmpeg.exe as a separate program and does not link it.

ffmpeg.exe sha256 : $(sha256sum "$OUT/ffmpeg.exe" | cut -d' ' -f1)
Target            : Windows x64 ($TRIPLE), static, no DLLs beyond Windows' own

Sources (unpacked under sources/, exactly as downloaded, built in copies)
-------------------------------------------------------------------------
FFmpeg   $FFMPEG_VERSION   sources/$FFMPEG_DIR
         $FFMPEG_URL
         sha256 $FFMPEG_SHA256 (release tag n$FFMPEG_VERSION = commit $FFMPEG_TAG_COMMIT)
x264     stable branch    sources/$X264_DIR
         $X264_GIT
         commit $X264_COMMIT
libvpx   ${LIBVPX_TAG#v}   sources/$LIBVPX_DIR
         $LIBVPX_GIT
         tag $LIBVPX_TAG = commit $LIBVPX_COMMIT
libwebp  ${LIBWEBP_TAG#v}   sources/$LIBWEBP_DIR
         $LIBWEBP_GIT
         tag $LIBWEBP_TAG = commit $LIBWEBP_COMMIT
zlib     $ZLIB_VERSION   sources/$ZLIB_DIR
         $ZLIB_URL
         sha256 $ZLIB_SHA256

Toolchain (Ubuntu packages on the build machine)
------------------------------------------------
$(tool_versions)

Configure lines
---------------
zlib    : CHOST=$TRIPLE CFLAGS="$CFLAGS_COMMON" ./configure --static --prefix=$PREFIX
x264    : ./configure --host=$TRIPLE --cross-prefix=$TRIPLE- --prefix=$PREFIX --enable-static --disable-cli
          --disable-opencl --disable-avs --disable-swscale --disable-lavf --disable-ffms --disable-gpac
          --disable-lsmash --disable-bashcompletion --bit-depth=8 --extra-cflags="$CFLAGS_COMMON"
libvpx  : CROSS=$TRIPLE- ./configure --target=x86_64-win64-gcc --prefix=$PREFIX --enable-static --disable-shared
          --enable-vp9 --disable-vp8 --disable-examples --disable-tools --disable-docs
          --disable-unit-tests --disable-install-bins --disable-install-docs --disable-install-srcs
          --extra-cflags="$CFLAGS_COMMON"
libwebp : cmake -S $LIBWEBP_DIR -B build $(printf ' %q' "${LIBWEBP_ARGS[@]}")
ffmpeg  : ./configure $(printf ' %q' "${FFMPEG_ARGS[@]}")

Rebuild
-------
On Ubuntu 24.04: sudo apt-get install -y mingw-w64 nasm pkg-config cmake make git curl xz-utils
then run  bash build-scripts/build.sh  (it downloads and verifies the sources above again; the copies in sources/ are
the same files). The binary's own configuration is printed by  ffmpeg -version  and  ffmpeg -buildconf.
EOF
} > "$OUT/BUILD-INFO.txt"

TAR_ROOT=ffmpeg-sources-$FFMPEG_VERSION
PACK=$WORK/pack
rm -rf "$PACK"
mkdir -p "$PACK/$TAR_ROOT/build-scripts" "$PACK/$TAR_ROOT/sources"
cp "$HERE/build.sh" "$HERE/versions.env" "$PACK/$TAR_ROOT/build-scripts/"
cp "$OUT/BUILD-INFO.txt" "$PACK/$TAR_ROOT/"
cp -a "$OUT/licenses" "$PACK/$TAR_ROOT/licenses"
for d in "$FFMPEG_DIR" "$ZLIB_DIR" "$X264_DIR" "$LIBVPX_DIR" "$LIBWEBP_DIR"; do cp -a "$STAGE/$d" "$PACK/$TAR_ROOT/sources/$d"; done
tar --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner -C "$PACK" -cf - "$TAR_ROOT" \
    | xz -T1 -9e > "$OUT/$TAR_ROOT.tar.xz"
rm -rf "$PACK"

ls -l "$OUT" "$OUT/licenses"
echo "done: $OUT"
