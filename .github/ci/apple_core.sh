#!/usr/bin/env bash
# Both Apple targets need the mesh runtime and the VSP transport from easytier-ffi.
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
      cargo rustc --locked --release --target "$target" -p easytier-ffi --lib --crate-type staticlib
      lib_args+=(-library "$PWD/target/$target/release/libeasytier_ffi.a")
    done
    out="$PWD/../../mobile/apple/Build"
    mkdir -p "$out"
    # A failed rebuild must leave the last usable framework intact.
    stage="$(mktemp -d "$out/vvcore.XXXXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    xcodebuild -create-xcframework "${lib_args[@]}" -output "$stage/VVCore.xcframework"
    test -s "$stage/VVCore.xcframework/Info.plist"
    if [[ -e "$out/VVCore.xcframework" ]]; then
      mv "$out/VVCore.xcframework" "$stage/previous.xcframework"
    fi
    if ! mv "$stage/VVCore.xcframework" "$out/VVCore.xcframework"; then
      if [[ -e "$stage/previous.xcframework" ]]; then
        mv "$stage/previous.xcframework" "$out/VVCore.xcframework"
      fi
      exit 1
    fi
    ;;
  *) echo "usage: $0 macos|ipad" >&2; exit 2 ;;
esac
