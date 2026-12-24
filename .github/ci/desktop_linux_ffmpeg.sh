#!/usr/bin/env bash
set -euo pipefail
# Upstream FFmpeg n9.1 + x264, x265, Opus, dav1d and SVT-AV1.
# The SDK is used for linking only. No bundled executables run during the build.
version=v2026.1207.15500
file=Linux-x86_64-ffmpeg.tar.gz
sha=12fec0d8ef20dddf32cca2a6d5bd12abdfb1a5a0f0339c5ed138129496ceccb7
base="https://github.com/LizardByte/build-deps/releases/download/$version"
cache="$1"
sdk="$2"
mkdir -p "$cache" "$sdk"
check_sdk() { echo "$sha  $cache/$file" | sha256sum --check --status; }
if [[ ! -s "$cache/$file" ]] || ! check_sdk; then
  curl --fail --silent --show-error --location --proto '=https' --retry 3 --output "$cache/$file" "$base/$file"
fi
check_sdk
tar -xzf "$cache/$file" -C "$sdk" --strip-components=1 --no-same-owner \
  ffmpeg/include ffmpeg/lib ffmpeg/share/licenses
test -s "$sdk/lib/libavcodec.a"
grep -Fq 'FFMPEG_VERSION "n9.1"' "$sdk/include/libavutil/ffversion.h"
{
  echo "Static media libraries for VV Remote on Linux"
  echo "$base/$file"
  echo "SHA-256  $sha"
  echo "Source revisions: https://github.com/LizardByte/build-deps/blob/$version/package-lock.cmake"
  echo "Build scripts and patches: https://github.com/LizardByte/build-deps/tree/$version"
  cd "$sdk/share/licenses"
  while IFS= read -r -d '' lic; do
    printf '\n----- %s -----\n' "$lic"
    cat "$lic"
  done < <(find . -type f -print0 | LC_ALL=C sort -z)
} > "$sdk/FFmpeg-licenses.txt"
