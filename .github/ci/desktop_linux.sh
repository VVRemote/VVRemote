#!/usr/bin/env bash
set -euo pipefail
FFI_LIB="${GITHUB_WORKSPACE}/core/easytier-v2.7.2/target/release/libeasytier_ffi.a"
test -f "$FFI_LIB"
sdk="$RUNNER_TEMP/vv-static-media"
bash .github/ci/desktop_linux_ffmpeg.sh "$RUNNER_TEMP/vv-sdk-cache" "$sdk"

cmake -S desktop/stage-worker -B desktop/stage-worker/build -G Ninja \
  -DVV_STATIC_FFMPEG=ON -DFFMPEG_ROOT="$sdk" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_C_COMPILER_LAUNCHER=sccache \
  -DCMAKE_CXX_COMPILER_LAUNCHER=sccache \
  -DFETCHCONTENT_BASE_DIR="${GITHUB_WORKSPACE}/.cmake-fetchcontent-cache" \
  -DEASYTIER_FFI_STATIC_LIB="${FFI_LIB}" \
  -DVIBE_STAGE_BUILD_TESTS=ON \
  -DVIBE_BUILD_HOST_DAEMON=ON \
  -DVIBE_BUILD_VIBEPOLLO_IPC_AND_E2E_TESTS=ON
cmake --build desktop/stage-worker/build --parallel
sccache --show-stats --stats-format=json > desktop/stage-worker/build/sccache.json || true
sccache --stop-server || true
ctest --test-dir desktop/stage-worker/build --output-on-failure --verbose --no-tests=error
mkdir -p _native
cp "$sdk/FFmpeg-licenses.txt" _native/
for BIN_NAME in vv-stage-worker vv-host-daemon; do
  test -s "desktop/stage-worker/build/${BIN_NAME}"
  cp -f "desktop/stage-worker/build/${BIN_NAME}" _native/
done
