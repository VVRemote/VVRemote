"""Only omit an Apple target if every changed path is known to be unrelated."""
import json
import os
from pathlib import Path
import subprocess

BOTH = ("macos", "ipad")

# build_version.py checks the product version against all of these manifests.
MANIFESTS = {
    "mobile/moonlight-android/app/build.gradle",
    "mobile/apple/project.yml",
    "desktop/ui-workspace/package.json",
    "desktop/src-tauri/Cargo.toml",
    "desktop/src-tauri/tauri.conf.json",
    "desktop/stage-worker/CMakeLists.txt",
}
UNRELATED = {
    "README.md", "README.zh-CN.md", "AGENTS.md", ".github/dependabot.yml",
    ".github/workflows/android-apk.yml", ".github/workflows/ci.yml", ".github/workflows/desktop-platform.yml",
    ".github/ci/expand_verified_sdk.ps1", ".github/ci/test_windows_sdk.ps1",
}
UNRELATED_PREFIXES = ("mobile/moonlight-android/", "docs/", "release-notes/",
                      ".github/ci/android_", ".github/ci/desktop_")
IPAD_DIRS = ("mobile/apple/Sources/", "mobile/apple/Resources/", "mobile/apple/Tests/",
             "mobile/apple/Assets.xcassets/")
MAC_DIRS = ("desktop/ui-workspace/", "desktop/stage-worker/", "desktop/src-tauri/")


def platforms(paths):
    selected = set()
    for path in paths:
        # The macOS job also links the iPad bridge and runs its real loopback.
        if path in MANIFESTS or path == "mobile/apple/Tests/Session/loopback.cc":
            return BOTH
        if path in UNRELATED or path.startswith(UNRELATED_PREFIXES):
            continue
        if path.startswith(IPAD_DIRS) or path in ("mobile/apple/Info.plist", ".github/ci/apple_tablet.sh"):
            selected.add("ipad")
        elif path.startswith(MAC_DIRS) or path == ".github/ci/apple_desktop.sh":
            selected.add("macos")
        else:
            # Includes shared core, Vibepollo, bridge headers, packaging, CI and licenses.
            return BOTH
    return tuple(lane for lane in BOTH if lane in selected)


def plan(env, run=subprocess.check_output):
    before = env.get("BEFORE_SHA", "")
    if (env.get("GITHUB_EVENT_NAME") not in ("push", "pull_request")
            or env.get("GITHUB_REF_TYPE") != "branch" or not before or before == "0" * 40):
        return BOTH
    try:
        # On PRs compare the base to the tested merge commit. Include both sides
        # of renames, even if the destination alone would skip an Apple target.
        diff = run(["git", "diff", "--name-only", "-z", "--no-renames", before, env["GITHUB_SHA"], "--"])
    except subprocess.CalledProcessError:
        # A force push can leave the previous tip unavailable.
        return BOTH
    return platforms(path for path in os.fsdecode(diff).split("\0") if path)


if __name__ == "__main__":
    targets = plan(os.environ)
    requested = os.environ.get("REQUESTED_PLATFORM")
    if os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and requested in BOTH:
        targets = (requested,)
    print("Apple builds:", targets)
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf8") as out:
        print("targets=" + json.dumps(targets, separators=(",", ":")), file=out)
