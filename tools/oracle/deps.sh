#!/bin/bash
# Builds the few third-party libraries libslic3r needs for FFF slicing, as static arm64 archives, into
# .reference/oracle-build/prefix. Versions and hashes come from Orca's own deps/. Source and build trees are deleted.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
ORCA=$ROOT/.reference/orca-v2.5.4
OUT=$ROOT/.reference/oracle-build
PREFIX=$OUT/prefix
WORK=$OUT/work
JOBS=${JOBS:-8}
FLAGS="-O3"
mkdir -p "$PREFIX" "$WORK"

# fetch <name> <sha256> <url>: download, verify, unpack into $WORK/<name>
fetch() {
    local name=$1 sha=$2 url=$3 archive=$WORK/$1.archive
    curl -fsSL --retry 3 -o "$archive" "$url"
    echo "$sha  $archive" | shasum -a 256 -c - >/dev/null
    rm -rf "${WORK:?}/$name" && mkdir -p "$WORK/$name"
    tar -xf "$archive" -C "$WORK/$name" --strip-components 1
    rm "$archive"
}
cm() {
    local name=$1; shift
    cmake -S "$WORK/$name" -B "$WORK/$name-build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_OSX_DEPLOYMENT_TARGET=12.0 -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DCMAKE_C_FLAGS_RELEASE="$FLAGS -DNDEBUG" -DCMAKE_CXX_FLAGS_RELEASE="$FLAGS -DNDEBUG" \
        -DCMAKE_INSTALL_PREFIX="$PREFIX" -DCMAKE_PREFIX_PATH="$PREFIX" -DBUILD_SHARED_LIBS=OFF \
        -DCMAKE_IGNORE_PREFIX_PATH="/opt/homebrew;/usr/local" "$@"
    cmake --build "$WORK/$name-build" -j "$JOBS" --target install
    rm -rf "${WORK:?}/$name-build" "${WORK:?}/$name"
}
step() { # step <name> <function>: run once
    [ -f "$PREFIX/.done-$1" ] && return
    echo "== $1"
    "build_$1" >"$OUT/$1.log" 2>&1 || { tail -40 "$OUT/$1.log"; echo "FAILED: $1 (see $OUT/$1.log)"; exit 1; }
    touch "$PREFIX/.done-$1"
    rm -f "$OUT/$1.log"
}

build_cereal() {
    fetch cereal 71642cb54658e98c8f07a0f0d08bf9766f1c3771496936f6014169d3726d9657 https://github.com/USCiLab/cereal/archive/refs/tags/v1.3.0.zip
    cm cereal -DJUST_INSTALL_CEREAL=ON -DSKIP_PERFORMANCE_COMPARISON=ON -DBUILD_TESTS=OFF
}
build_eigen() {
    fetch eigen 0dbb1f9e3aaad66f352c03227d8c983f6f0b49e0b07e71a7300f4abcc01aee12 https://gitlab.com/libeigen/eigen/-/archive/5.0.1/eigen-5.0.1.zip
    cm eigen -DEIGEN_BUILD_TESTING=OFF -DBUILD_TESTING=OFF -DEIGEN_BUILD_BLAS=OFF -DEIGEN_BUILD_LAPACK=OFF -DEIGEN_BUILD_DOC=OFF
}
build_tbb() {
    fetch tbb 83ea786c964a384dd72534f9854b419716f412f9d43c0be88d41874763e7bb47 https://github.com/oneapi-src/oneTBB/archive/refs/tags/v2021.5.0.zip
    cm tbb -DTBB_BUILD_SHARED=OFF -DTBB_BUILD_TESTS=OFF -DTBB_TEST=OFF -DTBB_STRICT=OFF -DTBB_ENABLE_IPO=OFF \
        -DTBB_DISABLE_HWLOC_AUTOMATIC_SEARCH=ON
}
build_nlopt() {
    fetch nlopt c6dd7a5701fff8ad5ebb45a3dc8e757e61d52658de3918e38bab233e7fd3b4ae https://github.com/stevengj/nlopt/archive/v2.5.0.tar.gz
    cm nlopt -DNLOPT_PYTHON=OFF -DNLOPT_OCTAVE=OFF -DNLOPT_MATLAB=OFF -DNLOPT_GUILE=OFF -DNLOPT_SWIG=OFF -DNLOPT_TESTS=OFF
}
build_noise() {
    fetch noise 96ffd6cc47898dd8147aab53d7d1b1911b507d9dbaecd5613ca2649468afd8b6 https://github.com/SoftFever/Orca-deps-libnoise/archive/refs/tags/1.0.zip
    cm noise
}
build_png() {
    fetch png 6fd97a1e5e2ac55cec0a538a9800a351eb3844086736291844ebd12db72ba433 https://github.com/glennrp/libpng/archive/refs/tags/v1.6.59.zip
    cm png -DPNG_SHARED=OFF -DPNG_STATIC=ON -DPNG_TESTS=OFF -DPNG_TOOLS=OFF -DPNG_FRAMEWORK=OFF
}
build_jpeg() {
    fetch jpeg 1b4c2cb6cba1ca5e53b9e85eeeab02154cab4b70894c96e97a9c747a26d19d63 https://github.com/libjpeg-turbo/libjpeg-turbo/archive/refs/tags/3.2.0.zip
    cm jpeg -DENABLE_SHARED=OFF -DENABLE_STATIC=ON -DWITH_SIMD=OFF -DWITH_TURBOJPEG=OFF -DWITH_TOOLS=OFF -DWITH_TESTS=OFF -DCMAKE_INSTALL_LIBDIR=lib
}
autotools() {
    local name=$1; shift
    (cd "$WORK/$name" && ./configure --build=aarch64-apple-darwin --prefix="$PREFIX" \
        --disable-shared --enable-static --with-pic CC=clang CXX=clang++ \
        CFLAGS="$FLAGS -mmacosx-version-min=12.0" "$@" && make -j "$JOBS" && make install)
    rm -rf "${WORK:?}/$name"
}
build_gmp() {
    fetch gmp a3c2b80201b89e68616f4ad30bc66aee4927c3ce50e33929ca819d5c43538898 https://ftp.gnu.org/gnu/gmp/gmp-6.3.0.tar.xz ||
    fetch gmp a3c2b80201b89e68616f4ad30bc66aee4927c3ce50e33929ca819d5c43538898 https://github.com/SoftFever/OrcaSlicer_deps/releases/download/gmp-6.3.0/gmp-6.3.0.tar.xz
    autotools gmp
}
build_mpfr() {
    fetch mpfr 9ad62c7dc910303cd384ff8f1f4767a655124980bb6d8650fe62c815a231bb7b https://ftp.gnu.org/gnu/mpfr/mpfr-4.2.2.tar.bz2
    autotools mpfr --with-gmp="$PREFIX"
}
build_boost() {
    fetch boost 4d27e9efed0f6f152dc28db6430b9d3dfb40c0345da7342eaa5a987dde57bd95 https://github.com/boostorg/boost/releases/download/boost-1.84.0/boost-1.84.0.tar.gz
    cmake -DSOURCE_DIR="$WORK/boost" -P "$ORCA/deps/Boost/fix_locale_source_group.cmake"
    cm boost "-DBOOST_EXCLUDE_LIBRARIES=contract;fiber;numpy;stacktrace;wave;test;python;mpi;graph_parallel" \
        -DBOOST_LOCALE_ENABLE_ICU=OFF -DBUILD_TESTING=OFF -DBOOST_IOSTREAMS_ENABLE_BZIP2=OFF \
        -DBOOST_IOSTREAMS_ENABLE_ZSTD=OFF -DBOOST_IOSTREAMS_ENABLE_LZMA=OFF
}
build_cgal() {
    fetch cgal eebd737d9b7f0199647ba5c1f9f6c7a3d0651aacef9c2fd4dedc52da6c25edbe https://github.com/CGAL/cgal/releases/download/v6.2.1/CGAL-6.2.1.zip
    cm cgal
}

for lib in cereal eigen tbb nlopt noise png jpeg gmp mpfr boost cgal; do step $lib; done
rm -rf "$WORK"
du -sh "$PREFIX"
