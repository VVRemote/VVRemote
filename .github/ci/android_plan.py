"""Normalize the requested APK splits before passing them to runners."""
import json
import os
import re
import subprocess
from pathlib import Path

TARGETS = {
    "arm64-v8a": "aarch64-linux-android",
    "armeabi-v7a": "armv7-linux-androideabi",
    "x86_64": "x86_64-linux-android",
    "x86": "i686-linux-android",
}


def matrix(value):
    requested = list(dict.fromkeys(abi.strip() for abi in value.split(",")))
    if not requested or any(abi not in TARGETS for abi in requested):
        raise ValueError("Unsupported ABI list. Choose from " + ", ".join(TARGETS))
    # EasyTierIntegrationTest independently inspects the arm64 ELF even
    # when a manual dispatch requests just a different split.
    checks = list(dict.fromkeys([*requested, "arm64-v8a"]))
    native = [{"abi": "host", "target": "x86_64-unknown-linux-gnu"}]
    native += [{"abi": abi, "target": TARGETS[abi]} for abi in checks]
    return ",".join(requested), json.dumps({"include": native}, separators=(",", ":"))


def tree(path):
    return subprocess.check_output(["git", "rev-parse", "HEAD:" + path], text=True).strip()


if __name__ == "__main__":
    abis, jobs = matrix(os.environ.get("ABI_FILTER") or "arm64-v8a")
    run = int(os.environ["GITHUB_RUN_NUMBER"])
    sha = os.environ["GITHUB_SHA"][:8]
    tag = os.environ.get("GITHUB_REF_NAME", "") if os.environ.get("GITHUB_REF_TYPE") == "tag" else ""
    app = Path("mobile/moonlight-android/app/build.gradle").read_text(encoding="utf-8")
    release_name = json.loads(Path("desktop/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["version"]
    if tag and (tag != f"v{release_name}" or not re.fullmatch(r"v\d+\.\d+\.\d+", tag)):
        raise SystemExit("Use the matching stable vMAJOR.MINOR.PATCH tag")
    if f': "{release_name}"' not in app:
        raise SystemExit("Desktop and Android release versions differ")
    release_code = int(re.search(r"computedVersionCode = .* : (\d+)", app)[1])
    values = {
        "abi_list": abis,
        "abi_key": abis.replace(",", "-"),
        "matrix": jobs,
        "version_code": release_code if tag else 1000 + run,
        "version_name": release_name if tag else f"{release_name}-ci.{run}-{sha}",
        "tree_sha": tree("core/easytier-v2.6.4"),
        "jni_c_sha": tree("mobile/moonlight-android/app/src/main/jni")[:16],
    }
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as stream:
        for key, value in values.items():
            print(f"{key}={value}", file=stream)
