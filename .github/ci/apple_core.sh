#!/usr/bin/env bash
# Build the exact same VSP implementation as Android and desktop. Only the host
# needs the node runtime. The iPad links VSP directly through its C ABI.
set -euo pipefail
cd "$(dirname "$0")/../../core/easytier-v2.7.2"
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
case "${1:-}" in
  macos)
    unset IPHONEOS_DEPLOYMENT_TARGET
    export MACOSX_DEPLOYMENT_TARGET=15.0
    cargo build --locked --release --target aarch64-apple-darwin -p easytier-ffi
    ;;
  ipad)
    unset MACOSX_DEPLOYMENT_TARGET
    export IPHONEOS_DEPLOYMENT_TARGET=17.0
    lib_args=()
    for target in aarch64-apple-ios aarch64-apple-ios-sim; do
      cargo rustc --locked --release --target "$target" -p vibe-quic-core --lib --crate-type staticlib
      lib_args+=(-library "$PWD/target/$target/release/libvibe_quic_core.a")
    done
    out="$PWD/../../mobile/apple/Build"
    mkdir -p "$out"
    xcodebuild -create-xcframework "${lib_args[@]}" -output "$out/VVCore.xcframework"
    ;;
  *) echo "usage: $0 macos|ipad" >&2; exit 2 ;;
esac
