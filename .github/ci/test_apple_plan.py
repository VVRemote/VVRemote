from pathlib import Path
import subprocess
import unittest
from unittest.mock import Mock, patch

import build_version
from apple_plan import ANDROID_JNI, BOTH, VERSION_FILE, plan, platforms

PUSH = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="branch", BEFORE_SHA="a" * 40, GITHUB_SHA="b" * 40)
WORKFLOW = (build_version.ROOT / ".github/workflows/apple.yml").read_text(encoding="utf8")


class ApplePlanTests(unittest.TestCase):
    def test_unknown_and_shared_files(self):
        for path in ("server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h", "core/Cargo.lock",
                     "server/Vibepollo/src/easytier/easytier_ffi.h", "server/Vibepollo/src/new.inc",
                     f"{ANDROID_JNI}/Cargo.toml", f"{ANDROID_JNI}/src/lib.rs",
                     "core/easytier-v2.7.2/easytier-contrib/vibe-quic-core/src/lib.rs",
                     "mobile/apple/Bridge/VVBridge.cpp", "mobile/apple/Tests/Session/loopback.cc",
                     "LICENSE", ".github/ci/apple_core.sh", ".github/ci/easytier_cache.py",
                     ".github/actions/diff-base/action.yml", ".github/actions/restore-easytier/action.yml",
                     ".github/workflows/apple.yml", ".github/ci/build_version.py", "new/input",
                     ".github/ci/new_sdk.py", ".github/ci/desktop_tools/apple.py", ".github/workflows/new.yml"):
            with self.subTest(path=path):
                self.assertEqual(platforms(["docs/build.md", path]), BOTH)

    def test_independent(self):
        desktop = "desktop/stage-worker/src/host.cpp"
        swift = "mobile/apple/Sources/Session/VVPlayback.swift"
        for path in (desktop, ".github/ci/apple_desktop.sh", "desktop/src-tauri/src/lib.rs",
                     "server/Vibepollo/src/vsp_local_ipc_server.cpp", "server/Vibepollo/tests/test.cpp",
                     "desktop/ui-workspace/package-lock.json"):
            with self.subTest(path=path):
                self.assertEqual(platforms([path]), ("macos",))
        for path in (swift, "mobile/apple/Info.plist", ".github/ci/check_apple_metal.swift",
                     "mobile/apple/Assets.xcassets/Contents.json",
                     "mobile/apple/Tests/Session/TestHost.cpp", "mobile/apple/Tests/App/LiveControlsTests.swift",
                     "mobile/apple/Resources/en.lproj/InfoPlist.strings", ".github/ci/apple_tablet.sh"):
            with self.subTest(path=path):
                self.assertEqual(platforms([path]), ("ipad",))
        self.assertEqual(platforms([desktop, swift]), BOTH)

    def test_other_platforms_and_ubuntu_checks_do_not_require_apple_runners(self):
        unrelated = [
            "docs/BUILD_VALIDATION.md", ".github/dependabot.yml", "mobile/moonlight-android/app/src/Test.java",
            f"{ANDROID_JNI}/src/vibe_jni.rs", f"{ANDROID_JNI}/kotlin/Bridge.kt", f"{ANDROID_JNI}/build.sh",
            ".github/workflows/android-apk.yml", ".github/workflows/ci.yml", ".github/workflows/quality.yml",
            ".github/workflows/desktop-platform.yml", ".github/workflows/desktop-native.yml",
            ".github/ci/expand_verified_sdk.ps1", ".github/ci/test_windows_sdk.ps1", ".github/ci/desktop_windows.ps1",
            ".github/ci/desktop.py", ".github/ci/desktop_plan.py", ".github/ci/android_plan.py",
            ".github/ci/android_sdk.sh", ".github/ci/test_workflow_plan.py", ".github/ci/test_quality.py",
            ".github/ci/quality.py", ".github/ci/quality_tokens.py", ".github/ci/test_apple_plan.py",
            ".github/ci/verify_contracts.py", ".github/ci/verify_localization.py", ".github/ci/release.py",
            ".github/ci/preview_completion.py", ".github/ci/test_preview_completion.py",
        ]
        self.assertEqual(platforms(unrelated), ())
        self.assertEqual(platforms([*unrelated, "mobile/apple/Sources/App.swift"]), ("ipad",))
        self.assertEqual(platforms([*unrelated, ".github/actions/save-easytier/action.yml"]), BOTH)

    def test_manifests_are_verified_even_when_apple_builds_are_skipped(self):
        plan_job = WORKFLOW.split("  plan:\n", 1)[1].split("  apple:\n", 1)[0]
        for script in ("build_version.py", "verify_contracts.py", "verify_localization.py"):
            self.assertLess(plan_job.index(f"python3 -B .github/ci/{script}"), plan_job.index("- id: select"))
        version = build_version.product_version()
        read = Path.read_text
        for path, targets in (
            ("mobile/moonlight-android/app/build.gradle", ()),
            ("mobile/apple/project.yml", ("ipad",)),
            ("desktop/stage-worker/CMakeLists.txt", ("macos",)),
            ("desktop/src-tauri/Cargo.toml", ("macos",)),
            ("desktop/ui-workspace/package.json", ("macos",)),
            (VERSION_FILE, ("macos",)),
        ):
            with self.subTest(path=path):
                self.assertEqual(platforms([path]), targets)

                def mismatched(file, **kwargs):
                    original = read(file, **kwargs)
                    return original.replace(version, "999.888.777") if file == build_version.ROOT / path else original

                with patch.object(Path, "read_text", mismatched), self.assertRaises(ValueError):
                    build_version.product_version()

    def test_same_product_version_is_mac_only_but_changed_or_unknown_version_runs_both(self):
        env = dict(PUSH, VV_PRODUCT_VERSION="1.2.3")
        diff = (VERSION_FILE + "\0").encode()
        for prior, expected in ((b'{"version":"1.2.3"}', ("macos",)), (b'{"version":"1.2.2"}', BOTH),
                                (b"{}", BOTH), (b"invalid", BOTH), (subprocess.CalledProcessError(1, "git"), BOTH)):
            with self.subTest(prior=prior):
                run = Mock(side_effect=[diff, prior])
                self.assertEqual(plan(env, run), expected)
                run.assert_called_with(["git", "show", f"{env['BEFORE_SHA']}:{VERSION_FILE}"])
        self.assertEqual(plan(PUSH, Mock(side_effect=[diff, b'{"version":"1.2.3"}'])), BOTH)

    def test_main_compares_the_complete_push(self):
        diff = Mock(return_value=b"mobile/apple/Sources/file with\nnewline.swift\0docs/old.md\0")
        self.assertEqual(plan(PUSH, diff), ("ipad",))
        diff.assert_called_once_with(["git", "diff", "--name-only", "-z", "--no-renames",
                                      PUSH["BEFORE_SHA"], PUSH["GITHUB_SHA"], "--"])
        self.assertEqual(plan(PUSH, lambda _: b"desktop/src-tauri/build.rs\0docs/new.md\0"), ("macos",))
        self.assertEqual(plan(PUSH, lambda _: b"docs/build.md\0"), ())
        self.assertEqual(plan(PUSH, lambda _: b"mobile/apple/Bridge/VVBridge.h\0docs/new.md\0"), BOTH)
        self.assertEqual(plan(PUSH, lambda _: b"desktop/src-tauri/build.rs\0mobile/apple/Sources/a.swift\0"), BOTH)

    def test_prs_never_allocate_apple_runners(self):
        for before in ("", "0" * 40, PUSH["BEFORE_SHA"]):
            diff = Mock(return_value=b"core/Cargo.toml\0mobile/apple/Sources/Main.swift\0")
            self.assertEqual(plan(dict(PUSH, GITHUB_EVENT_NAME="pull_request", BEFORE_SHA=before), diff), ())
            diff.assert_not_called()
        self.assertIn("if: github.event_name != 'pull_request' && needs.plan.outputs.targets != '[]'", WORKFLOW)
        self.assertIn("runs-on: ubuntu-latest", WORKFLOW.split("\n  apple:\n", 1)[0])

    def test_manual_requests_are_explicit_and_do_not_override_tag_pushes(self):
        for requested, expected in (("all", BOTH), ("macos", ("macos",)), ("ipad", ("ipad",)), ("", BOTH)):
            with self.subTest(requested=requested):
                diff = Mock()
                manual = dict(PUSH, GITHUB_EVENT_NAME="workflow_dispatch", REQUESTED_PLATFORM=requested)
                for run in ("1", "2"):
                    self.assertEqual(plan(dict(manual, GITHUB_RUN_ID=run), diff), expected)
                self.assertEqual(plan(dict(manual, GITHUB_REF_TYPE="tag"), diff), expected)
                self.assertEqual(plan(dict(PUSH, GITHUB_REF_TYPE="tag", REQUESTED_PLATFORM=requested), diff), BOTH)
                diff.assert_not_called()

    def test_only_the_same_pr_is_superseded_and_platform_queues_keep_pending_jobs(self):
        header, jobs = WORKFLOW.split("\njobs:\n", 1)
        self.assertIn("github.event_name == 'pull_request' && github.ref || github.run_id", header)
        self.assertIn("cancel-in-progress: ${{ github.event_name == 'pull_request' }}", header)
        concurrency = jobs.split("  apple:\n", 1)[1].split("    concurrency:\n", 1)[1].split("    strategy:", 1)[0]
        self.assertIn("matrix.platform", concurrency)
        self.assertIn("github.event_name == 'push' && github.ref_type == 'tag' && 'release' || 'build'", concurrency)
        self.assertIn("queue: max", concurrency)
        self.assertIn("cancel-in-progress: false", concurrency)

    def test_releases_and_missing_bases_run_both(self):
        missing = Mock(side_effect=subprocess.CalledProcessError(1, "git"))
        self.assertEqual(plan(PUSH, missing), BOTH)
        for args in (dict(GITHUB_REF_TYPE="tag"), dict(GITHUB_EVENT_NAME="workflow_dispatch"),
                     dict(BEFORE_SHA="0" * 40), dict(BEFORE_SHA="")):
            with self.subTest(args=args):
                diff = Mock()
                self.assertEqual(plan({**PUSH, **args}, diff), BOTH)
                diff.assert_not_called()


if __name__ == "__main__":
    unittest.main()
