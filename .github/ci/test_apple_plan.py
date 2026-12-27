import subprocess
import unittest

from apple_plan import BOTH, plan, platforms


class ApplePlanTests(unittest.TestCase):
    def test_unknown_shared_and_versioned_files(self):
        for path in ("server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h", "core/Cargo.lock",
                     "mobile/apple/Bridge/VVBridge.cpp", "mobile/apple/Tests/Session/loopback.cc",
                     "mobile/moonlight-android/app/build.gradle", "desktop/stage-worker/CMakeLists.txt",
                     "LICENSE", ".github/ci/apple_core.sh", "new/input"):
            self.assertEqual(platforms(["docs/build.md", path]), BOTH)

    def test_independent(self):
        desktop = "desktop/stage-worker/src/host.cpp"
        swift = "mobile/apple/Sources/Session/VVPlayback.swift"
        self.assertEqual(platforms([desktop]), ("macos",))
        self.assertEqual(platforms([swift]), ("ipad",))
        self.assertEqual(platforms([desktop, swift]), BOTH)
        self.assertEqual(platforms(["docs/BUILD_VALIDATION.md", "mobile/moonlight-android/app/src/Test.java"]), ())

    def test_releases_and_missing_bases_run_both(self):
        event = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="branch", BEFORE_SHA="1", GITHUB_SHA="2")
        def missing(_):
            raise subprocess.CalledProcessError(1, "git")
        self.assertEqual(plan(event, missing), BOTH)
        self.assertEqual(plan(event, lambda _: b"docs/a\0"), ())
        for args in (dict(GITHUB_REF_TYPE="tag"), dict(GITHUB_EVENT_NAME="workflow_dispatch"),
                     dict(GITHUB_EVENT_NAME="pull_request")):
            self.assertEqual(plan({**event, **args}, lambda _: b"docs/a\0"), BOTH)


if __name__ == "__main__":
    unittest.main()
