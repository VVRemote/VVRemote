#!/usr/bin/env bash
# Build precisely the same JNI sources that the app and CI consume.
set -euo pipefail

APP_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$APP_ROOT/../.." && pwd)"
CORE="$ROOT/core/easytier-v2.6.4"
DEST="$APP_ROOT/app/src/main/jniLibs"
ABIS="${ABIS:-arm64-v8a}"
cd "$CORE"
command -v protoc >/dev/null
cargo ndk --version
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384"
READELF="${READELF:-readelf}"
check="$(mktemp)"
trap 'rm -f "$check"' EXIT

for abi in ${ABIS//,/ }; do
    case "$abi" in
        arm64-v8a)   target=aarch64-linux-android ;;
        armeabi-v7a) target=armv7-linux-androideabi ;;
        x86_64)      target=x86_64-linux-android ;;
        x86)         target=i686-linux-android ;;
        *) echo "Unsupported ABI $abi" >&2; exit 1 ;;
    esac
    rustup target add "$target"
    cargo ndk -t "$abi" --platform 21 build --release --locked -p easytier-android-jni
    so="${CARGO_TARGET_DIR:-target}/$target/release/libeasytier_android_jni.so"
    "$READELF" --wide --dyn-syms "$so" >"$check"
    python3 "$ROOT/.github/ci/android_exports.py" "$check"
    if grep -Eq 'UND[[:space:]]+(collect_network_infos|run_network_instance|parse_config|retain_network_instance|get_error_msg|free_string|set_tun_fd)$' "$check"; then
        echo "Unresolved EasyTier symbols in $abi" >&2
        exit 1
    fi
    mkdir -p "$DEST/$abi"
    cp "$so" "$DEST/$abi/"
done
