#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later

# Builds tools/sapd into:
#   build/android/sapd   (aarch64-linux-android, packaged as lib/arm64-v8a/libsapd.so)
#   build/host/sapd      (host executable, for local testing)
#
# Usage: scripts/build-sapd.sh [both|android|host]   (both by default)
#
# One plain cargo build, no native library, no build script, no download: the
# signer is the closed-form chain in tools/sapd/src/pure (tools/sapd/PURE_BACKEND.md).
# The only host tool needed is Rust.
set -eu

cd "$(dirname "$0")/.."
ROOT=$(pwd)

command -v cargo >/dev/null || { echo "build-sapd.sh: needs Rust cargo" >&2; exit 1; }

build_host() {
  mkdir -p "$ROOT/build/host"
  (cd tools/sapd && cargo build --release)
  cp tools/sapd/target/release/sapd "$ROOT/build/host/sapd"
  echo "built build/host/sapd"
}

build_android() {
  local sdk="${ANDROID_HOME:-$HOME/dev/env/android-sdk}"
  local ndk="${ANDROID_NDK:-$sdk/ndk/29.0.14206865}"
  local toolchain="$ndk/build/cmake/android.toolchain.cmake"
  [ -f "$toolchain" ] || { echo "build-sapd.sh: missing NDK cmake toolchain at $toolchain" >&2; exit 1; }

  local host_tag
  host_tag=$(ls "$ndk/toolchains/llvm/prebuilt" | head -1)
  local ndk_bin="$ndk/toolchains/llvm/prebuilt/$host_tag/bin"
  local cc_wrap="" cxx_wrap=""
  case "${IDROID_HOST_OS:-$(uname -s)}" in
    MINGW*|MSYS*|CYGWIN*|Windows_NT)
      cc_wrap="$ndk_bin/aarch64-linux-android29-clang.cmd"
      cxx_wrap="$ndk_bin/aarch64-linux-android29-clang++.cmd" ;;
    *)
      cc_wrap="$ndk_bin/aarch64-linux-android29-clang"
      cxx_wrap="$ndk_bin/aarch64-linux-android29-clang++" ;;
  esac
  [ -x "$cc_wrap" ] || { echo "build-sapd.sh: missing NDK compiler $cc_wrap" >&2; exit 1; }

  mkdir -p "$ROOT/build/android"
  (
    cd tools/sapd
    export CC_aarch64_linux_android="$cc_wrap"
    export CXX_aarch64_linux_android="$cxx_wrap"
    export AR_aarch64_linux_android="$ndk_bin/llvm-ar"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$cc_wrap"
    cargo build --release --target aarch64-linux-android
  )
  cp tools/sapd/target/aarch64-linux-android/release/sapd "$ROOT/build/android/sapd"
  echo "built build/android/sapd"
}

case "${1:-both}" in
  both) build_android; build_host ;;
  android) build_android ;;
  host) build_host ;;
  *)
    echo "usage: scripts/build-sapd.sh [both|android|host]" >&2
    exit 2
    ;;
esac
