import subprocess
import unittest
from unittest.mock import Mock

from apple_plan import BOTH, plan, platforms

PUSH = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="branch", BEFORE_SHA="a" * 40, GITHUB_SHA="b" * 40)


class ApplePlanTests(unittest.TestCase):
    def test_unknown_shared_and_versioned_files(self):
        for path in ("server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h", "core/Cargo.lock",
                     "mobile/apple/Bridge/VVBridge.cpp", "mobile/apple/Tests/Session/loopback.cc",
                     "mobile/moonlight-android/app/build.gradle", "desktop/stage-worker/CMakeLists.txt",
                     "desktop/src-tauri/Cargo.toml", "desktop/ui-workspace/package.json", "mobile/apple/project.yml",
                     "desktop/src-tauri/tauri.conf.json", "LICENSE", ".github/ci/apple_core.sh",
                     ".github/actions/diff-base/action.yml", ".github/actions/restore-easytier/action.yml",
                     ".github/workflows/apple.yml", ".github/ci/build_version.py", "new/input"):
            with self.subTest(path=path):
                self.assertEqual(platforms(["docs/build.md", path]), BOTH)

    def test_independent(self):
        desktop = "desktop/stage-worker/src/host.cpp"
        swift = "mobile/apple/Sources/Session/VVPlayback.swift"
        for path in (desktop, ".github/ci/apple_desktop.sh", "desktop/src-tauri/src/lib.rs",
                     "desktop/ui-workspace/package-lock.json"):
            with self.subTest(path=path):
                self.assertEqual(platforms([path]), ("macos",))
        for path in (swift, "mobile/apple/Info.plist", "mobile/apple/Assets.xcassets/Contents.json",
                     "mobile/apple/Tests/Session/TestHost.cpp", "mobile/apple/Tests/App/LiveControlsTests.swift",
                     "mobile/apple/Resources/en.lproj/InfoPlist.strings", ".github/ci/apple_tablet.sh"):
            with self.subTest(path=path):
                self.assertEqual(platforms([path]), ("ipad",))
        self.assertEqual(platforms([desktop, swift]), BOTH)
        self.assertEqual(platforms(["docs/BUILD_VALIDATION.md", ".github/dependabot.yml",
                                    "mobile/moonlight-android/app/src/Test.java",
                                    ".github/workflows/android-apk.yml", ".github/workflows/ci.yml",
                                    ".github/ci/expand_verified_sdk.ps1", ".github/ci/test_windows_sdk.ps1",
                                    ".github/ci/desktop_windows.ps1", ".github/ci/android_plan.py"]), ())

    def test_push_and_pr_compare_the_complete_diff(self):
        for event in ("push", "pull_request"):
            env = {**PUSH, "GITHUB_EVENT_NAME": event}
            with self.subTest(event=event):
                diff = Mock(return_value=b"mobile/apple/Sources/file with\nnewline.swift\0docs/old.md\0")
                self.assertEqual(plan(env, diff), ("ipad",))
                diff.assert_called_once_with(["git", "diff", "--name-only", "-z", "--no-renames",
                                              env["BEFORE_SHA"], env["GITHUB_SHA"], "--"])
                self.assertEqual(plan(env, lambda _: b"desktop/src-tauri/build.rs\0docs/new.md\0"), ("macos",))
                self.assertEqual(plan(env, lambda _: b"docs/build.md\0"), ())
                self.assertEqual(plan(env, lambda _: b"mobile/apple/Bridge/VVBridge.h\0docs/new.md\0"), BOTH)

    def test_releases_and_missing_bases_run_both(self):
        for event in ("push", "pull_request"):
            missing = Mock(side_effect=subprocess.CalledProcessError(1, "git"))
            self.assertEqual(plan({**PUSH, "GITHUB_EVENT_NAME": event}, missing), BOTH)
        for args in (dict(GITHUB_REF_TYPE="tag"), dict(GITHUB_EVENT_NAME="workflow_dispatch"),
                     dict(BEFORE_SHA="0" * 40), dict(BEFORE_SHA=""),
                     dict(GITHUB_EVENT_NAME="pull_request", BEFORE_SHA="")):
            with self.subTest(args=args):
                diff = Mock()
                self.assertEqual(plan({**PUSH, **args}, diff), BOTH)
                diff.assert_not_called()


if __name__ == "__main__":
    unittest.main()
