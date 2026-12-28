#!/usr/bin/env bash
set -euo pipefail
(cd _native && sha256sum -c SHA256SUMS.txt)
mkdir -p desktop/src-tauri/binaries
if [ "${RUNNER_OS}" = "Windows" ]; then
  for BIN_BASE in vv-stage-worker vv-host-daemon; do
    SRC="_native/${BIN_BASE}.exe"
    DST="desktop/src-tauri/binaries/${BIN_BASE}-x86_64-pc-windows-msvc.exe"
    test -s "${SRC}"
    cp -f "${SRC}" "${DST}"
  done
  test -s _native/vv-update-guard.exe
  cp -f _native/vv-update-guard.exe desktop/src-tauri/binaries/
  mkdir -p desktop/src-tauri/win-deps
  cp -f _native/*.dll desktop/src-tauri/win-deps/
  test -s desktop/src-tauri/win-deps/SDL2.dll
else
  for BIN_BASE in vv-stage-worker vv-host-daemon; do
    SRC="_native/${BIN_BASE}"
    DST="desktop/src-tauri/binaries/${BIN_BASE}-x86_64-unknown-linux-gnu"
    test -s "${SRC}"
    cp -f "${SRC}" "${DST}"
    chmod +x "${DST}"
  done
fi
if [[ "$RUNNER_OS" == Windows ]]; then
  for library in avcodec avformat avutil swresample swscale; do
    compgen -G "desktop/src-tauri/win-deps/$library-*.dll" >/dev/null
  done
fi
test -s desktop/ui-workspace/dist/index.html
