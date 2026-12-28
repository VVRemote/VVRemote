import json
import subprocess
import unittest
from unittest.mock import Mock, patch

from android_plan import FULL, REUSE_GRADLE, VALIDATE, matrix, plan, select


PUSH = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="branch", BEFORE_SHA="a" * 40, GITHUB_SHA="b" * 40)
APP = "mobile/moonlight-android/app"
CORE = "core/easytier-v2.7.2"


class AndroidPlanTests(unittest.TestCase):
    def test_product_inputs_allow_gradle_cache_updates(self):
        for path in (
            f"{APP}/build.gradle", f"{APP}/src/main/res/values/strings.xml",
            f"{APP}/src/test/java/com/limelight/Example.java", f"{APP}/src/main/jni/Android.mk",
            f"{APP}/src/main/assets/licenses/notice.md", "mobile/moonlight-android/gradle/wrapper/gradle-wrapper.jar",
            f"{CORE}/LICENSE", f"{CORE}/easytier-contrib/vv_mesh_seed.inc",
            "LICENSE", "NOTICE", "THIRD_PARTY.md", "TRADEMARKS.md", ".gitattributes",
            ".github/workflows/android-apk.yml", ".github/ci/build_version.py", ".github/ci/android_plan.py",
            ".github/ci/android_sdk.sh", ".github/ci/android_host.py", ".github/ci/android_exports.py",
            ".github/ci/android_robolectric.py", ".github/ci/android_robolectric.sha512",
        ):
            with self.subTest(path=path):
                self.assertEqual(select([f"{CORE}/Cargo.lock", "README.md", path]), FULL)
        self.assertTrue(FULL.should_build)
        self.assertFalse(FULL.gradle_unchanged)

    def test_native_changes_only_skip_gradle_cache_upload(self):
        for path in (
            f"{CORE}/easytier-contrib/easytier-android-jni/src/lib.rs",
            f"{CORE}/easytier-contrib/vibe-quic-core/src/protocol.rs", f"{CORE}/Cargo.lock",
            ".cargo/config.toml", ".github/ci/easytier_cache.py",
            ".github/actions/restore-easytier/action.yml", ".github/actions/save-easytier/action.yml",
        ):
            with self.subTest(path=path):
                self.assertEqual(select([path, "docs/BUILD_VALIDATION.md"]), REUSE_GRADLE)
        self.assertTrue(REUSE_GRADLE.should_build)
        self.assertTrue(REUSE_GRADLE.gradle_unchanged)

    def test_other_manifests_and_non_product_changes_only_validate(self):
        self.assertEqual(select([]), VALIDATE)
        self.assertEqual(select([
            "desktop/src-tauri/tauri.conf.json", "desktop/src-tauri/Cargo.toml",
            "desktop/ui-workspace/package.json", "desktop/stage-worker/CMakeLists.txt",
            "mobile/apple/project.yml", "mobile/moonlight-android/README.md",
            f"{CORE}/easytier-contrib/easytier-android-jni/README.md",
            f"{CORE}/easytier/docs/credential_peer.md", f"{CORE}/easytier/README.md",
            ".github/actions/diff-base/action.yml", ".github/workflows/notify-publish.yml",
            ".github/ci/prune.cjs", ".github/ci/android_plan_test.py", ".github/ci/verify_localization.py",
            "README.md", "docs/BUILD_VALIDATION.md", "release-notes/v1.0.0-change.json",
        ]), VALIDATE)
        self.assertFalse(VALIDATE.should_build)

    def test_push_and_pr_read_both_sides_of_renames_and_all_paths(self):
        for event in ("push", "pull_request"):
            with self.subTest(event=event):
                env = {**PUSH, "GITHUB_EVENT_NAME": event}
                docs = b"".join(f"docs/{i}.md\0".encode() for i in range(400))
                diff = Mock(return_value=docs + f"{APP}/src/old file\nname.java\0docs/new.md\0".encode())
                self.assertEqual(plan(env, diff), FULL)
                diff.assert_called_once_with(["git", "diff", "--name-only", "-z", "--no-renames",
                                              env["BEFORE_SHA"], env["GITHUB_SHA"], "--"])
                self.assertEqual(plan(env, lambda _: docs), VALIDATE)
                self.assertEqual(plan(env, lambda _: b"core/easytier-v2.7.2/Cargo.lock\0"), REUSE_GRADLE)

    def test_manual_tags_and_unavailable_commits_always_build(self):
        for override in (
            dict(GITHUB_EVENT_NAME="workflow_dispatch"), dict(GITHUB_REF_TYPE="tag"),
            dict(BEFORE_SHA=""), dict(BEFORE_SHA="0" * 40), dict(BEFORE_SHA="--stat"),
            dict(GITHUB_EVENT_NAME="pull_request", BEFORE_SHA=""), dict(GITHUB_SHA=""),
        ):
            with self.subTest(override=override):
                diff = Mock()
                self.assertEqual(plan({**PUSH, **override}, diff), FULL)
                diff.assert_not_called()
        for event in ("push", "pull_request"):
            missing = Mock(side_effect=subprocess.CalledProcessError(128, "git"))
            with self.subTest(event=event), patch("builtins.print"):
                self.assertEqual(plan({**PUSH, "GITHUB_EVENT_NAME": event}, missing), FULL)

    def test_manual_abis_preserve_host_and_arm64_checks(self):
        requested, jobs = matrix("x86_64, x86, x86_64,armeabi-v7a")
        self.assertEqual(requested, "x86_64,x86,armeabi-v7a")
        self.assertEqual([job["abi"] for job in json.loads(jobs)["include"]],
                         ["host", "x86_64", "x86", "armeabi-v7a", "arm64-v8a"])
        self.assertEqual(len(json.loads(matrix("arm64-v8a")[1])["include"]), 2)
        for value in ("", "host", "arm64-v8a,", "x86,unknown"):
            with self.assertRaises(ValueError):
                matrix(value)


if __name__ == "__main__":
    unittest.main()
