#!/usr/bin/env bash
set -euo pipefail
PKG_DIR="${RUNNER_TEMP}/pkg-desktop-${RUNNER_OS}"
mkdir -p "${PKG_DIR}"
shopt -s nullglob
if [ "${RUNNER_OS}" = "Windows" ]; then
  INSTALLERS=(desktop/src-tauri/target/release/bundle/nsis/*-setup.exe)
else
  deb=(desktop/src-tauri/target/release/bundle/deb/*.deb)
  rpm=(desktop/src-tauri/target/release/bundle/rpm/*.rpm)
  if (( ${#deb[@]} == 0 || ${#rpm[@]} == 0 )); then
    echo "Both Debian and RPM installers must be produced" >&2
    exit 1
  fi
  INSTALLERS=("${deb[@]}" "${rpm[@]}")
fi
if [ "${#INSTALLERS[@]}" -eq 0 ]; then
  echo "No desktop installer bundles found under desktop/src-tauri/target/release/bundle" >&2
  exit 1
fi
for f in "${INSTALLERS[@]}"; do
  test -s "${f}"
  cp -f "${f}" "${PKG_DIR}/"
done
if [ "${RUNNER_OS}" = "Windows" ]; then
  PLATFORM_SUMS="SHA256SUMS-windows.txt"
else
  PLATFORM_SUMS="SHA256SUMS-linux.txt"
fi
rm -f "${PKG_DIR}"/SHA256SUMS*.txt
(
  cd "${PKG_DIR}"
  sha256sum -- * > SHA256SUMS.txt
  sha256sum -c SHA256SUMS.txt
  cp -f SHA256SUMS.txt "${PLATFORM_SUMS}"
)
{
  echo '```'
  cat "${PKG_DIR}/SHA256SUMS.txt"
  echo '```'
} >> "${GITHUB_STEP_SUMMARY}"
echo "dir=${PKG_DIR}" >> "${GITHUB_OUTPUT}"
