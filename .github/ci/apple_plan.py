"""Only omit an Apple target if every changed path is known to be unrelated."""
from fnmatch import fnmatchcase
import json
import os
from pathlib import Path
import subprocess

BOTH = ("macos", "ipad")

VERSION_FILE = "desktop/src-tauri/tauri.conf.json"
ANDROID_JNI = "core/easytier-v2.7.2/easytier-contrib/easytier-android-jni"
UNRELATED = {
    "README.md", "README.zh-CN.md", "AGENTS.md", ".github/dependabot.yml",
    ".github/workflows/android-apk.yml", ".github/workflows/ci.yml", ".github/workflows/quality.yml",
    ".github/workflows/publish.yml", ".github/workflows/preview-retention.yml",
    ".github/ci/expand_verified_sdk.ps1", ".github/ci/test_windows_sdk.ps1",
    ".github/ci/quality.py", ".github/ci/quality_tokens.py", ".github/ci/test_quality.py",
    ".github/ci/pin_actions.py", ".github/ci/test_pin_actions.py", ".github/ci/test_apple_plan.py",
    ".github/ci/test_easytier_cache.py", ".github/ci/verify_contracts.py", ".github/ci/verify_localization.py",
    ".github/ci/preview_completion.py", ".github/ci/test_preview_completion.py",
    ".github/ci/release.py", ".github/ci/test_release.py", ".github/ci/prune.cjs", ".github/ci/prune.test.cjs",
    ".github/ci/preview_retention.cjs", ".github/ci/preview_retention.test.cjs",
    f"{ANDROID_JNI}/build.sh", f"{ANDROID_JNI}/README.md",
}
UNRELATED_PREFIXES = ("mobile/moonlight-android/", "docs/", "release-notes/", f"{ANDROID_JNI}/kotlin/")
CI_ONLY = {
    ".github/ci": ("android_*", "desktop_*", "desktop*.py", "test_workflow*.py",
                   "test_android*.py", "test_desktop*.py"),
    ".github/workflows": ("desktop-*.yml",),
}
IPAD_DIRS = ("mobile/apple/Sources/", "mobile/apple/Resources/", "mobile/apple/Tests/",
             "mobile/apple/Assets.xcassets/")
IPAD_FILES = {"mobile/apple/Info.plist", "mobile/apple/project.yml",
              ".github/ci/apple_tablet.sh", ".github/ci/check_apple_metal.swift"}
MAC_DIRS = ("desktop/ui-workspace/", "desktop/stage-worker/", "desktop/src-tauri/")
SERVER_DIRS = ("server/Vibepollo/src/", "server/Vibepollo/tests/")


def platforms(paths):
    selected = set()
    for path in paths:
        # The macOS job also links the iPad bridge and runs its real loopback.
        if path == "mobile/apple/Tests/Session/loopback.cc":
            return BOTH
        if path in UNRELATED or path.startswith(UNRELATED_PREFIXES):
            continue
        directory, _, name = path.rpartition("/")
        # Cargo resolves workspace manifests and the JNI library entry point,
        # but Apple links easytier-ffi without the Android implementation.
        if directory == f"{ANDROID_JNI}/src" and name.endswith(".rs") and name != "lib.rs":
            continue
        if any(fnmatchcase(name, pattern) for pattern in CI_ONLY.get(directory, ())):
            continue
        if path.startswith(IPAD_DIRS) or path in IPAD_FILES:
            selected.add("ipad")
        elif path.startswith(MAC_DIRS) or path == ".github/ci/apple_desktop.sh":
            selected.add("macos")
        elif path.startswith(SERVER_DIRS) and path.endswith(".cpp"):
            # iPad uses the shared FFI headers, not the desktop server objects.
            selected.add("macos")
        else:
            # Includes shared core, Vibepollo, bridge headers, packaging, CI and licenses.
            return BOTH
    return tuple(lane for lane in BOTH if lane in selected)


def plan(env, run=subprocess.check_output):
    if env.get("GITHUB_EVENT_NAME") == "pull_request":
        return ()
    if env.get("GITHUB_EVENT_NAME") == "workflow_dispatch":
        requested = env.get("REQUESTED_PLATFORM")
        return (requested,) if requested in BOTH else BOTH
    before = env.get("BEFORE_SHA", "")
    if (env.get("GITHUB_EVENT_NAME") != "push"
            or env.get("GITHUB_REF_TYPE") != "branch" or not before or before == "0" * 40):
        return BOTH
    try:
        # Compare the entire push. Include both sides of moves out of an Apple target.
        diff = run(["git", "diff", "--name-only", "-z", "--no-renames", before, env["GITHUB_SHA"], "--"])
        paths = [path for path in os.fsdecode(diff).split("\0") if path]
        # The Ubuntu job has already verified the six manifests. Only a product
        # version change affects both bundles regardless of the files edited.
        if VERSION_FILE in paths:
            previous = json.loads(run(["git", "show", f"{before}:{VERSION_FILE}"]))
            if previous["version"] != env["VV_PRODUCT_VERSION"]:
                return BOTH
    except (subprocess.CalledProcessError, ValueError, KeyError, TypeError):
        # An unavailable baseline or unreadable previous version is inconclusive.
        return BOTH
    return platforms(paths)


if __name__ == "__main__":
    targets = plan(os.environ)
    print("Apple builds:", targets)
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf8") as out:
        print("targets=" + json.dumps(targets, separators=(",", ":")), file=out)
