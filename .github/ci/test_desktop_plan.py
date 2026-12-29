"""Check build selection, the per-platform graph and the delivery boundary."""
import os
from pathlib import Path
import subprocess
import unittest
from unittest.mock import Mock

from desktop_plan import TARGETS, needs_build, plan


WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"
CALLER = (WORKFLOWS / "ci.yml").read_text(encoding="utf8")
DESKTOP = (WORKFLOWS / "desktop-platform.yml").read_text(encoding="utf8")
BASE = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="branch",
            BEFORE_SHA="a" * 40, GITHUB_SHA="b" * 40)


def job(name):
    section = DESKTOP.split(f"\n  {name}:\n", 1)[1]
    return section.split("\n\n  ", 1)[0]


class DesktopPlanTests(unittest.TestCase):
    def test_validation_only(self):
        paths = ["README.md", "docs/QUALITY.md", "AGENTS.md", ".githooks/pre-commit",
                 "mobile/apple/project.yml", "mobile/moonlight-android/app/build.gradle",
                 ".github/workflows/notify-publish.yml", ".github/workflows/publish.yml",
                 ".github/ci/preview_retention.test.cjs", ".github/ci/prune.cjs",
                 ".github/ci/test_release.py", ".github/ci/preview_completion.py",
                 ".github/ci/test_preview_completion.py", "release-notes/v1.1.1-example.json"]
        self.assertFalse(needs_build(paths))
        for test in ("test_release.py", "prune.test.cjs", "preview_retention.test.cjs",
                     "test_desktop_plan.py", "verify_localization.py", "verify_contracts.py"):
            self.assertIn(".github/ci/" + test, CALLER)
        self.assertNotIn("    paths:", CALLER)

    def test_native_and_unclassified_paths_build(self):
        for path in ("desktop/ui-workspace/package.json", "desktop/src-tauri/src/lib.rs",
                     "server/Vibepollo/src/video.cpp", "core/easytier-v2.7.2/Cargo.lock",
                     ".github/ci/desktop_plan.py", ".github/ci/desktop_stage.sh",
                     ".github/actions/diff-base/action.yml", ".github/workflows/ci.yml",
                     ".github/workflows/desktop-platform.yml", ".github/ci/easytier_cache.py",
                     "THIRD_PARTY.md", "NOTICE", "LICENSE", "TRADEMARKS.md", "new/input"):
            self.assertTrue(needs_build(["docs/build.md", path]), path)

    def test_diff_covers_large_pr_renames_and_multi_commit_push(self):
        for event in ("push", "pull_request"):
            env = dict(BASE, GITHUB_EVENT_NAME=event)
            large = b"docs/readme.md\0" * 400 + os.fsencode("desktop/a\nb.cpp") + b"\0"
            diff = Mock(return_value=large + b"docs/moved.txt\0")
            self.assertTrue(plan(env, diff))
            diff.assert_called_once_with(["git", "diff", "--no-renames", "--name-only", "-z",
                                          BASE["BEFORE_SHA"], BASE["GITHUB_SHA"], "--"])
            self.assertFalse(plan(env, Mock(return_value=b"docs/a.md\0")))
            self.assertTrue(plan(env, Mock(side_effect=subprocess.CalledProcessError(1, "git"))))

    def test_manual_tags_and_unknown_base_do_not_skip_builds(self):
        self.assertEqual(TARGETS["all"], TARGETS["linux"] + TARGETS["windows"])
        for inputs in (dict(GITHUB_REF_TYPE="tag"), dict(GITHUB_EVENT_NAME="workflow_dispatch"),
                       dict(BEFORE_SHA=""), dict(BEFORE_SHA="0" * 40), dict(BEFORE_SHA="bad"),
                       dict(GITHUB_SHA="")):
            diff = Mock()
            self.assertTrue(plan({**BASE, **inputs}, diff))
            diff.assert_not_called()

    def test_frontend_and_protocol_do_not_delay_native_jobs(self):
        self.assertIn("needs: changes", CALLER.split("\n  desktop:\n")[1].split("\n  cleanup:")[0])
        self.assertNotIn("needs:", job("web"))
        for os_id, target in (("linux", "ubuntu-latest"), ("windows", "windows-latest")):
            for stage in ("core", "native", "deps"):
                independent = job(f"{os_id}-{stage}")
                self.assertNotIn("needs:", independent)
                self.assertIn(f"contains(fromJSON(inputs.platforms), '{target}')", independent)
            package = job(f"{os_id}-package")
            self.assertIn(f"needs: [web, {os_id}-native, {os_id}-deps]", package)
            self.assertIn(f"needs.{os_id}-deps.outputs.key", package)
            self.assertIn(f"PLATFORM: {target}", package)

    def test_publish_requires_protocol_and_installers_from_this_run(self):
        gate = job("publish")
        self.assertIn("!cancelled()", gate)
        for os_id, target in (("linux", "ubuntu-latest"), ("windows", "windows-latest")):
            self.assertIn(f"needs.{os_id}-core.result == 'success' && needs.{os_id}-package.result == 'success'", gate)
            self.assertIn(f"!cancelled() && env.{os_id.upper()}_READY == 'true'", gate)
            for previous in ("download", "verify"):
                self.assertIn(f"!cancelled() && steps.{os_id}_{previous}.outcome == 'success'", gate)
            self.assertIn('internal-bundles-${{ github.run_id }}-' + target, gate)
            self.assertIn("vv-remote-" + target + "-r${{ github.run_number }}", gate)
        self.assertLess(gate.index("sha256sum --check --strict"), gate.index("actions/upload-artifact@"))
        self.assertNotIn("actions: write", DESKTOP)


if __name__ == "__main__":
    unittest.main()
