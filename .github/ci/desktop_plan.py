"""Select expensive desktop work after the shared checks have run."""
import json
import os
from pathlib import Path
import re
import subprocess

from build_version import product_version


TARGETS = {
    "windows": ["windows-latest"],
    "linux": ["ubuntu-latest"],
    "all": ["ubuntu-latest", "windows-latest"],
}

# These files are verified by the lightweight jobs. Don't use a GitHub PR
# paths filter: the server truncates large file lists before matching paths.
CHECK_ONLY = {
    "AGENTS.md", "README.md", "README.zh-CN.md", ".github/dependabot.yml",
    ".github/workflows/quality.yml", ".github/workflows/android-apk.yml",
    ".github/workflows/apple.yml", ".github/workflows/notify-publish.yml",
    ".github/workflows/publish.yml", ".github/workflows/preview-retention.yml",
    ".github/ci/preview_retention.cjs", ".github/ci/preview_retention.test.cjs",
    ".github/ci/prune.cjs", ".github/ci/prune.test.cjs",
    ".github/ci/release.py", ".github/ci/test_release.py",
    ".github/ci/preview_completion.py", ".github/ci/test_preview_completion.py",
    ".github/ci/quality.py", ".github/ci/quality_tokens.py", ".github/ci/test_quality.py",
    ".github/ci/pin_actions.py", ".github/ci/test_pin_actions.py",
    ".github/ci/test_easytier_cache.py", ".github/ci/check_apple_metal.swift",
    ".github/ci/test_apple_plan.py", ".github/ci/test_desktop_plan.py",
    ".github/ci/verify_contracts.py", ".github/ci/verify_localization.py",
    "desktop/stage-worker/tests/test_benchmark_report.py",
}
CHECK_PREFIXES = (
    "docs/", "release-notes/", ".githooks/", ".github/ci/android_",
    ".github/ci/apple_", "mobile/moonlight-android/", "mobile/apple/",
)


def needs_build(paths):
    # New shared inputs default to a real build, including the lockfiles,
    # toolchains, installer notices and media SDK scripts.
    return any(p not in CHECK_ONLY and not p.startswith(CHECK_PREFIXES) for p in paths)


def plan(env, run=subprocess.check_output):
    before, after = env.get("BEFORE_SHA", ""), env.get("GITHUB_SHA", "")
    if (env.get("GITHUB_EVENT_NAME") not in ("push", "pull_request")
            or env.get("GITHUB_REF_TYPE") != "branch"
            or any(not re.fullmatch("[0-9a-f]{40}", ref) or ref == "0" * 40 for ref in (before, after))):
        return True
    try:
        # Compare the actual tested merge tree against the PR base, or the
        # entire push against the old main tip. Include both sides of renames.
        changed = run(["git", "diff", "--no-renames", "--name-only", "-z", before, after, "--"])
    except subprocess.CalledProcessError:
        return True
    return needs_build(p for p in os.fsdecode(changed).split("\0") if p)


def outputs(env):
    product_version()
    values = {
        "os_matrix": json.dumps(TARGETS[env.get("TARGET_OS") or "all"]),
        "should_build": str(plan(env)).lower(),
    }
    for name, paths in (("core_tree", ["core/easytier-v2.7.2"]),
                        ("cpp_tree", ["desktop/stage-worker", "server/Vibepollo"])):
        values[name] = "-".join(subprocess.check_output(
            ["git", "rev-parse", "HEAD:" + path], text=True).strip() for path in paths)
    return values


if __name__ == "__main__":
    selected = outputs(os.environ)
    print("Desktop build:", selected["should_build"], selected["os_matrix"])
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf8") as out:
        for key, value in selected.items():
            print(f"{key}={value}", file=out)
