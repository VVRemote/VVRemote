"""Cache the compiled EasyTier graph, without caching VV binaries or test results.

The normal Cargo build still runs on every final-library miss. Only paths in
the exact input manifest may regain their original checkout mtimes.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
CORE = ROOT / "core/easytier-v2.7.2"
UPSTREAM = {"easytier", "easytier-core", "easytier-proto"}
WORKSPACE = {"easytier-ffi", "easytier-android-jni", "vibe-quic-core"}
CACHE = ROOT / ".vv-et-cache"
LAYERS = ("deps", ".fingerprint", "build")
VERSION = "et-v1"


def command(*args):
    return subprocess.check_output(args, cwd=CORE, text=True).strip()


def digest(obj):
    return hashlib.sha256(json.dumps(obj, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def input_kind(rel):
    path = Path(rel)
    if path.parts[0] in UPSTREAM:
        return "upstream"
    if path.name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml") or path.parts[0] == ".cargo":
        return "dependency"
    return "product"


def inputs():
    # Hash actual files as checked out (including platform line endings).
    listed = command("git", "ls-files", "-z", "--", ".").split("\0")
    result = {}
    stamps = {}
    for rel in sorted(filter(None, listed)):
        if input_kind(rel) == "product":
            continue
        file = CORE / rel
        if not file.is_file() or file.is_symlink():
            raise ValueError(f"Invalid build input {rel}")
        result[rel] = hashlib.sha256(file.read_bytes()).hexdigest()
        if input_kind(rel) == "upstream":
            stamps[rel] = int(file.stat().st_mtime)
    for package in UPSTREAM:
        if f"{package}/Cargo.toml" not in result:
            raise ValueError(f"Missing {package}")
    return result, stamps


def fingerprint(lane, env):
    files, stamps = inputs()
    version = digest({path: value for path, value in files.items() if input_kind(path) == "upstream"})[:12]
    data = {
        "lane": lane, "files": files, "rust": command("rustc", "-vV"), "cargo": command("cargo", "-V"),
        "flags": {k: v for k, v in env.items() if k.startswith("CARGO_PROFILE_RELEASE_")
                  or k in ("RUSTFLAGS", "CARGO_INCREMENTAL", "CARGO_BUILD_TARGET", "CARGO_ENCODED_RUSTFLAGS",
                           "SDKROOT", "IPHONEOS_DEPLOYMENT_TARGET", "MACOSX_DEPLOYMENT_TARGET", "ImageOS")},
        "root": str(CORE), "arch": platform.machine(), "system": platform.system(),
        "helper": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "recipe": env.get("ET_BUILD_RECIPE", ""),
    }
    if lane in ("macos", "ipad"):
        data["xcode"] = command("xcodebuild", "-version")
        data["spec"] = (ROOT / ".github/ci/apple_core.sh").read_text(encoding="utf8")
    elif lane.startswith("android-"):
        data["ndk"] = (ROOT / ".github/ci/android_sdk.sh").read_text(encoding="utf8")
    if shutil.which("protoc"):
        data["protoc"] = command("protoc", "--version")
    key = f"{VERSION}-{lane}-{env.get('RUNNER_OS', platform.system())}-{version}-{digest(data)[:24]}"
    return key, version, stamps


def keep(parts):
    # Only a subdirectory of a Cargo release profile is copied. Final link
    # products, secrets, application packages and incremental state stay out.
    if len(parts) < 2 or parts[0] not in LAYERS:
        return False
    name = parts[1].lower().replace("_", "-")
    for crate in WORKSPACE:
        if name.startswith((crate + "-", crate + ".", "lib" + crate + "-", "lib" + crate + ".")):
            return False
    if parts[0] == "deps":
        suffix = Path(parts[-1]).suffix.lower()
        if suffix in ("", ".pdb", ".exe", ".d", ".exp") or name.endswith(".dsym"):
            return False
    return True


def snapshot(target, destination):
    destination.mkdir(parents=True, exist_ok=False)
    total = count = 0
    # Include the host profile for build scripts and procedural macros on
    # cross builds, as well as both iPad device and simulator profiles.
    for profile in [target / "release", *target.glob("*/release")]:
        if not profile.is_dir():
            continue
        for layer in LAYERS:
            for file in (profile/layer).rglob("*"):
                if file.is_symlink() or not file.is_file() or not keep(file.relative_to(profile).parts):
                    continue
                out = destination / file.relative_to(target)
                out.parent.mkdir(parents=True, exist_ok=True)
                # Cargo may rebuild a different feature set during the test
                # jobs. Snapshot the production libraries before that happens.
                shutil.copy2(file, out)
                total += out.stat().st_size
                count += int(file.name.startswith("libeasytier") and file.suffix == ".rlib")
    if not count:
        raise ValueError("No compiled EasyTier libraries in the release target")
    return count, total


def restore(cache, target, core, key, stamps):
    manifest = json.loads((cache / "inputs.json").read_text("utf8"))
    if manifest["key"] != key or stamps.keys() != manifest["times"].keys():
        raise ValueError("Different SDK, upstream input, or build profile")
    # Only restore an exact, clean Cargo graph. Do not overwrite local builds.
    for profile in [target/"release", *target.glob("*/release")]:
        if any((profile/name).exists() for name in LAYERS):
            raise ValueError("A release build already exists here")
    for rel in stamps:
        path = core/rel
        if input_kind(rel) != "upstream" or ".." in Path(rel).parts:
            raise ValueError("Unexpected timestamp target")
        timestamp = manifest["times"][rel]
        if not isinstance(timestamp, int) or timestamp <= 0:
            raise ValueError("Invalid timestamp")
        os.utime(path, (timestamp, timestamp))
    for src in [cache/"target/release", *(cache/"target").glob("*/release")]:
        if not src.is_dir() or len(src.relative_to(cache/"target").parts) > 2:
            continue
        for layer in LAYERS:
            if (src/layer).is_dir():
                out = target / src.relative_to(cache/"target") / layer
                out.parent.mkdir(parents=True, exist_ok=True)
                os.replace(src/layer, out)


def emit(path, key, value):
    with open(os.environ[path], "a", encoding="utf8") as f:
        print(f"{key}={value}", file=f)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["key", "restore", "save"])
    parser.add_argument("lane")
    args = parser.parse_args()
    if not re.fullmatch(r"(?:desktop|macos|ipad|android-[a-z0-9_-]+)", args.lane):
        raise SystemExit("Unexpected target")
    key, version, stamps = fingerprint(args.lane, os.environ)
    if args.action == "key":
        emit("GITHUB_OUTPUT", "key", key)
        emit("GITHUB_ENV", "VV_EASYTIER_REVISION", version)
        print(f"EasyTier source {version} · {args.lane}")
        return
    if os.environ.get("ET_CACHE_KEY") != key:
        raise SystemExit("Inputs changed during the build. Refusing to mix different targets.")
    if args.action == "restore":
        restore(CACHE, CORE/"target", CORE, key, stamps)
        print(f"Restored compiled EasyTier {version} for {args.lane}")
    else:
        count, size = snapshot(CORE/"target", CACHE/"target")
        (CACHE / "inputs.json").write_text(json.dumps({"key": key, "times": stamps}), encoding="utf8")
        print(f"Cached {count} EasyTier libraries and dependencies ({size // 1048576} MiB uncompressed)")


if __name__ == "__main__":
    main()
