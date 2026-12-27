"""Build IDs come from the current workflow. Re-running the same job is reproducible."""

import json
import os
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
BASELINE = 10_000  # Last manual Android versionCode (v1.0.0).


def build_number(run):
    if not 1 <= run <= 2_100_000_000 - BASELINE:
        raise ValueError("Invalid workflow run number")
    return BASELINE + run


def product_version():
    desktop = ROOT / "desktop"
    version = json.loads((desktop / "src-tauri/tauri.conf.json").read_text(encoding="utf8"))["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("Expected a stable product version")
    for rel, needle in [
        ("desktop/src-tauri/Cargo.toml", f'version = "{version}"'),
        ("desktop/ui-workspace/package.json", f'"version": "{version}"'),
        ("desktop/stage-worker/CMakeLists.txt", f"project(VibeStageWorker VERSION {version} "),
        ("mobile/moonlight-android/app/build.gradle", f'releaseSemver = "{version}"'),
        ("mobile/apple/project.yml", f"MARKETING_VERSION: {version}"),
    ]:
        if needle not in (ROOT / rel).read_text(encoding="utf8"):
            raise ValueError(f"Version must match {version}: {rel}")
    return version


def release_version(version, tag):
    """Allow a stable or numbered preview tag for the checked-in product."""
    if not re.fullmatch(rf"v{re.escape(version)}(?:-preview[.][1-9][0-9]*)?", tag):
        raise ValueError(f"Release tag must be v{version} or v{version}-preview.N")
    return tag[1:]


if __name__ == "__main__":
    stamp = build_number(int(os.environ["GITHUB_RUN_NUMBER"]))
    if stamp > 65535:
        raise ValueError("Windows build field would overflow")
    version = product_version()
    if os.environ.get("GITHUB_REF_TYPE") == "tag":
        release_version(version, os.environ.get("GITHUB_REF_NAME", ""))
    print(f"VV Remote {version} (build {stamp}, {os.environ['GITHUB_SHA'][:8]})")
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf8") as env:
        print(f"VV_BUILD_NUMBER={stamp}", file=env)
        print(f"VV_PRODUCT_VERSION={version}", file=env)
