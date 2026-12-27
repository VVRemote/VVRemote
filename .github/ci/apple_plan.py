"""Only omit an Apple target if every changed path is known to be unrelated."""
import json
import os
from pathlib import Path
import subprocess

BOTH = ("macos", "ipad")


def platforms(paths):
    selected = set()
    for path in paths:
        # The macOS job also links the iPad bridge and runs its real loopback.
        if path in ("mobile/moonlight-android/app/build.gradle", "mobile/apple/project.yml",
                    "mobile/apple/Tests/Session/loopback.cc", "desktop/ui-workspace/package.json",
                    "desktop/src-tauri/Cargo.toml", "desktop/src-tauri/tauri.conf.json",
                    "desktop/stage-worker/CMakeLists.txt"):
            return BOTH
        if path.startswith(("mobile/moonlight-android/", "docs/", "release-notes/")) or path in (
                "README.md", "README.zh-CN.md", "AGENTS.md"):
            continue
        if path.startswith(("mobile/apple/Sources/", "mobile/apple/Resources/")):
            selected.add("ipad")
        elif path.startswith(("desktop/ui-workspace/", "desktop/stage-worker/", "desktop/src-tauri/")):
            selected.add("macos")
        else:
            # Includes shared core, Vibepollo, bridge headers, packaging, CI and licenses.
            return BOTH
    return tuple(lane for lane in BOTH if lane in selected)


def plan(env, run=subprocess.check_output):
    before = env.get("BEFORE_SHA", "")
    if env.get("GITHUB_EVENT_NAME") != "push" or env.get("GITHUB_REF_TYPE") != "branch" or not before:
        return BOTH
    try:
        diff = run(["git", "diff", "--name-only", "-z", "--no-renames", before, env["GITHUB_SHA"], "--"])
    except subprocess.CalledProcessError:
        # A multi-commit push can put the base outside the shallow checkout.
        return BOTH
    return platforms(path for path in os.fsdecode(diff).split("\0") if path)


if __name__ == "__main__":
    targets = plan(os.environ)
    print("Apple builds:", targets)
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf8") as out:
        print("targets=" + json.dumps(targets, separators=(",", ":")), file=out)
