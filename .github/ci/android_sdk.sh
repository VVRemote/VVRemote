#!/usr/bin/env bash
set -euo pipefail
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/usr/local/lib/android/sdk}}"
ndk=27.0.12077973
build_tools=36.0.0
missing=()
[[ -x "$sdk/ndk/$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf" ]] || missing+=("ndk;$ndk")
if [[ "$1" == app ]]; then
  [[ -s "$sdk/platforms/android-36/android.jar" ]] || missing+=("platforms;android-36")
  [[ -x "$sdk/build-tools/$build_tools/apksigner" ]] || missing+=("build-tools;$build_tools")
fi
if (( ${#missing[@]} )); then
  manager="$sdk/cmdline-tools/latest/bin/sdkmanager"
  [[ -x "$manager" ]] || manager="$(command -v sdkmanager)"
  # Only adjust the parent directories of missing components.
  for component in "${missing[@]}"; do
    parent="$sdk/${component%%;*}"
    if [[ ! -w "$parent" ]]; then
      sudo install -d -o "$USER" -g "$(id -gn)" "$parent"
    fi
  done
  yes | "$manager" --sdk_root="$sdk" --licenses >/dev/null || true
  "$manager" --sdk_root="$sdk" "${missing[@]}"
fi
test -x "$sdk/ndk/$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf"
{
  echo "ANDROID_SDK_PATH=$sdk"
  echo "ANDROID_NDK_PATH=$sdk/ndk/$ndk"
  echo "ANDROID_NDK_HOME=$sdk/ndk/$ndk"
  echo "ANDROID_BUILD_TOOLS=$sdk/build-tools/$build_tools"
} >> "$GITHUB_ENV"
echo "$sdk/ndk/$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin" >> "$GITHUB_PATH"
