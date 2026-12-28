#!/usr/bin/env bash
# Compile and test both macOS sidecars, then package them with the workbench.
set -euo pipefail
cd "$(dirname "$0")/../.."
root="$PWD"
# The static FFmpeg SDK and its codec archives all target macOS 15.
unset IPHONEOS_DEPLOYMENT_TARGET
export MACOSX_DEPLOYMENT_TARGET=15.0 VIBE_REQUIRE_REAL_STAGE_WORKER=1
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
lib="$root/core/easytier-v2.7.2/target/aarch64-apple-darwin/release/libeasytier_ffi.a"
[[ -s "$lib" ]] || bash .github/ci/apple_core.sh macos
build="$root/build/apple"
sdk="$build/sdk"
mkdir -p "$sdk" desktop/src-tauri/binaries
version=v2026.1207.15500
file=Darwin-arm64-ffmpeg.tar.gz
sha=b0f936d78f0dc3b1436d1269d1d111a317d1998a7e037b86f86b4421d3b6d413
base="https://github.com/LizardByte/build-deps/releases/download/$version"
check() { echo "$sha  $build/$file" | shasum -a 256 -c -; }
if [[ ! -s "$build/$file" ]] || ! check; then
  curl -fsSL --proto '=https' --retry 3 "$base/$file" -o "$build/$file"
fi
check
tar -xzf "$build/$file" -C "$sdk" --strip-components=1 ffmpeg/include ffmpeg/lib ffmpeg/share/licenses
compile_flags=(-DCMAKE_BUILD_TYPE=Release)
if [[ "${VV_USE_SCCACHE:-0}" == 1 ]]; then
  compile_flags+=(-DCMAKE_C_COMPILER_LAUNCHER=sccache -DCMAKE_CXX_COMPILER_LAUNCHER=sccache
                  -DCMAKE_OBJC_COMPILER_LAUNCHER=sccache -DCMAKE_OBJCXX_COMPILER_LAUNCHER=sccache)
fi
cmake -S desktop/stage-worker -B "$build/native" -G Ninja "${compile_flags[@]}" \
    -DFFMPEG_ROOT="$sdk" -DEASYTIER_FFI_STATIC_LIB="$lib" -DCMAKE_OSX_DEPLOYMENT_TARGET="$MACOSX_DEPLOYMENT_TARGET" \
    -DVIBE_STAGE_BUILD_TESTS=ON -DVIBE_BUILD_HOST_DAEMON=ON -DVIBE_BUILD_VIBEPOLLO_IPC_AND_E2E_TESTS=ON
cmake --build "$build/native" --parallel 4 -- -k 0
if [[ "${VV_USE_SCCACHE:-0}" == 1 ]]; then
  sccache --show-stats --stats-format=json > "$build/sccache.json"
  sccache --stop-server
fi
# Exercise the tablet adapter against an actual VSP server with no pairing or screen access to a user device.
xcrun --sdk macosx clang++ -target "arm64-apple-macos$MACOSX_DEPLOYMENT_TARGET" -std=c++20 \
    mobile/apple/Bridge/VVBridge.cpp mobile/apple/Tests/Session/loopback.cc "$lib" \
    -framework CoreFoundation -framework SystemConfiguration -framework Security -framework Foundation \
    -framework Network -framework IOKit -lresolv -o "$build/tablet-loopback"
test_status=0
"$build/tablet-loopback" || test_status=1
ctest --test-dir "$build/native" --output-on-failure --timeout 90 --no-tests=error || test_status=1
for bin in vv-host-daemon vv-stage-worker; do
  install -m 755 "$build/native/$bin" "desktop/src-tauri/binaries/$bin-aarch64-apple-darwin"
done
(cd desktop/ui-workspace && npm ci --prefer-offline --no-fund --no-audit && npm test && npm run build)
(
  cd desktop/src-tauri
  cargo test --locked --release
  if ((test_status)); then echo "Native tests failed, skipping the app bundle." >&2; exit 1; fi
  node ../ui-workspace/node_modules/@tauri-apps/cli/tauri.js build --ci --bundles app \
    --config '{"build":{"beforeBuildCommand":""}}' -- --locked
)
app="$root/desktop/src-tauri/target/release/bundle/macos/VV Remote.app"
resources="$app/Contents/Resources"
mkdir -p "$resources/licenses"
cp -R "$sdk/share/licenses/." "$resources/licenses/"
printf '%s\n%s\n' "$base/$file" "https://github.com/LizardByte/build-deps/tree/$version" >"$resources/licenses/FFmpeg-source.txt"
for bin in vv-stage-worker vv-host-daemon vv-remote; do
  tool="$app/Contents/MacOS/$bin"
  if [[ ! -x "$tool" || -L "$tool" ]]; then
    echo "Missing bundled executable: $bin" >&2
    exit 1
  fi
  lipo "$tool" -verify_arch arm64
  if [[ "$bin" != vv-remote ]]; then "$tool" --version; fi
  # otool prints the inspected binary's absolute path before its indented
  # install names. Only the latter describe runtime dependencies.
  libraries="$(otool -L "$tool")"
  printf '%s\n' "$libraries"
  if grep -E '^[[:space:]]+/(opt/homebrew|usr/local|Users)/' <<<"$libraries"; then
    echo "Unexpected external library in $bin" >&2
    exit 1
  fi
  codesign --force --sign - "$tool"
done
if [[ -n "${VV_BUILD_NUMBER:-}" ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VV_BUILD_NUMBER" "$app/Contents/Info.plist"
fi
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
if [[ -n "${VV_PRODUCT_VERSION:-}" ]]; then
  test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")" = "$VV_PRODUCT_VERSION"
  test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$app/Contents/Info.plist")" = "$VV_BUILD_NUMBER"
fi
ditto -c -k --keepParent "$app" "$build/VVRemote-macOS-arm64.zip"

# The Mac updater accepts disk images. Package the same tested app on release tags.
if [[ "${GITHUB_REF_TYPE:-}" == tag ]]; then
  staging="$(mktemp -d "$RUNNER_TEMP/vv-dmg.XXXXXXXX")"
  ditto "$app" "$staging/VV Remote.app"
  codesign --verify --deep --strict "$staging/VV Remote.app"
  ln -s /Applications "$staging/Applications"
  image="$build/VVRemote-macOS-arm64.dmg"
  hdiutil create -volname "VV Remote" -srcfolder "$staging" -format UDZO -fs HFS+ "$image"
  hdiutil verify "$image"
  (cd "$build" && shasum -a 256 "VVRemote-macOS-arm64.dmg" > SHA256SUMS-macos.txt && shasum -a 256 -c SHA256SUMS-macos.txt)
fi
