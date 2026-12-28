"""Select Android builds and normalize the requested APK splits."""
from fnmatch import fnmatchcase
import json
import os
import re
import subprocess
from pathlib import Path
from typing import NamedTuple

from build_version import build_number, product_version, release_version

ANDROID = "mobile/moonlight-android"
CORE = "core/easytier-v2.7.2"

# Gradle copies these notices into assets and reads the seed into BuildConfig.
GRADLE_INPUTS = {
    "LICENSE", "NOTICE", "THIRD_PARTY.md", "TRADEMARKS.md",
    f"{CORE}/LICENSE", f"{CORE}/easytier-contrib/vv_mesh_seed.inc",
    ".github/workflows/android-apk.yml", ".github/ci/build_version.py",
    ".gitattributes", ".gitmodules", "mobile/.gitattributes",
}
CHECKS_ONLY = {
    ".github/ci/android_plan_test.py", f"{ANDROID}/README.md",
    f"{ANDROID}/EASYTIER_INTEGRATION_GUIDE.md", f"{ANDROID}/android_test_setup.md",
    f"{CORE}/easytier/README.md", f"{CORE}/easytier/README_CN.md",
    f"{CORE}/easytier-contrib/easytier-android-jni/README.md",
}

TARGETS = {
    "arm64-v8a": "aarch64-linux-android",
    "armeabi-v7a": "armv7-linux-androideabi",
    "x86_64": "x86_64-linux-android",
    "x86": "i686-linux-android",
}


class Selection(NamedTuple):
    should_build: bool
    gradle_unchanged: bool


FULL = Selection(True, False)
REUSE_GRADLE = Selection(True, True)
VALIDATE = Selection(False, True)


def select(paths):
    selection = VALIDATE
    for path in paths:
        if (path in CHECKS_ONLY or path.startswith(f"{ANDROID}/.github/")
                or fnmatchcase(path, f"{CORE}/easytier/docs/*.md")):
            continue
        if path in GRADLE_INPUTS or path.startswith((f"{ANDROID}/", ".github/ci/android")):
            return FULL
        if (path.startswith(("core/", ".cargo/")) or fnmatchcase(path, ".github/actions/*easytier/*")
                or path in (".github/ci/easytier_cache.py", "rust-toolchain", "rust-toolchain.toml")):
            # Rust changes still require all JNI and Gradle tests and APK packaging.
            # Only the Gradle cache upload can be skipped.
            selection = REUSE_GRADLE
    return selection


def plan(env, run=subprocess.check_output):
    before = env.get("BEFORE_SHA", "")
    after = env.get("GITHUB_SHA", "")
    if (env.get("GITHUB_EVENT_NAME") not in ("push", "pull_request")
            or env.get("GITHUB_REF_TYPE") != "branch"
            or any(not re.fullmatch(r"[0-9a-f]{40}", sha) or sha == "0" * 40 for sha in (before, after))):
        return FULL
    try:
        # Compare both trees directly. A rename out of Android must count as a deletion.
        diff = run(["git", "diff", "--name-only", "-z", "--no-renames", before, after, "--"])
    except subprocess.CalledProcessError:
        print("::notice::Cannot compare both commits. Building all requested Android variants.")
        return FULL
    return select(path for path in os.fsdecode(diff).split("\0") if path)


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
    # Cross-platform version manifests must agree even on a validation-only run.
    release_name = product_version()
    if tag:
        release_name = release_version(release_name, tag)
    selection = plan(os.environ)
    print("Android build:", selection)
    values = {
        "should_build": str(selection.should_build).lower(),
        "gradle_unchanged": str(selection.gradle_unchanged).lower(),
        "abi_list": abis,
        "abi_key": abis.replace(",", "-"),
        "matrix": jobs,
        "version_code": build_number(run),
        "version_name": release_name if tag else f"{release_name}-ci.{run}-{sha}",
        "tree_sha": tree(CORE),
        "jni_c_sha": tree(f"{ANDROID}/app/src/main/jni")[:16],
    }
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as stream:
        for key, value in values.items():
            print(f"{key}={value}", file=stream)
