from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import easytier_cache as cache


class EasyTierArtifacts(unittest.TestCase):
    def test_input_boundaries(self):
        for name in ("easytier/src/lib.rs", "easytier-core/src/lib.rs", "easytier-proto/proto/common.proto"):
            self.assertEqual(cache.input_kind(name), "upstream")
        for name in ("Cargo.lock", "Cargo.toml", ".cargo/config.toml", "easytier-contrib/vibe-quic-core/Cargo.toml"):
            self.assertEqual(cache.input_kind(name), "dependency")
        self.assertEqual(cache.input_kind("easytier-contrib/vibe-quic-core/src/media.rs"), "product")

    def test_fingerprint_tracks_compiler_profile_target_and_inputs(self):
        files = {"easytier/src/lib.rs": "a", "Cargo.lock": "c"}
        with (
            patch.object(cache, "inputs", return_value=(files, {})),
            patch.object(cache, "command", return_value="tool-1") as cmd,
        ):
            first = cache.fingerprint("desktop", {})[0]
            self.assertNotEqual(cache.fingerprint("desktop", {"CARGO_PROFILE_RELEASE_OPT_LEVEL": "2"})[0], first)
            self.assertNotEqual(cache.fingerprint("desktop", {"ET_BUILD_RECIPE": "other"})[0], first)
            self.assertNotEqual(cache.fingerprint("android-host", {})[0], first)
            cmd.return_value = "tool-2"
            self.assertNotEqual(cache.fingerprint("desktop", {})[0], first)
            cmd.return_value = "tool-1"
            files["easytier/src/lib.rs"] = "b"
            self.assertNotEqual(cache.fingerprint("desktop", {})[0], first)
            files["easytier/src/lib.rs"] = "a"
            files["Cargo.lock"] = "d"
            self.assertNotEqual(cache.fingerprint("desktop", {})[0], first)

    def test_never_reuse_application_code_or_bundles(self):
        for p in ("deps/libvibe_quic_core-0.rlib", "deps/libeasytier_ffi.a", "deps/easytier_ffi.dll.lib",
                  "deps/libeasytier_android_jni.so", "deps/libeasytier_android_jni-xyz.rlib",
                  ".fingerprint/easytier-ffi-ab/run", ".fingerprint/vibe-quic-core-abc/test",
                  "incremental/example", "deps/transport.exe", "deps/transport-test"):
            self.assertFalse(cache.keep(Path(p).parts), p)
        for p in ("deps/libeasytier-001.rlib", "deps/libeasytier_core.rlib", "deps/libeasytier_proto-001.rmeta",
                  "build/easytier-proto-001/out/common.rs", ".fingerprint/easytier-001/lib-easytier"):
            self.assertTrue(cache.keep(Path(p).parts), p)

    def test_restore_both_ios_profiles_without_touching_changed_product_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            staging = root / "staged"
            profiles = ["release", "aarch64-apple-ios/release", "aarch64-apple-ios-sim/release"]
            for profile in profiles:
                p = root/"build"/profile/"deps"
                p.mkdir(parents=True)
                (p/"libeasytier-abcdef.rlib").write_bytes(b"ok")
                (p/"libvibe_quic_core-123.rlib").write_bytes(b"excluded")
            result = cache.snapshot(root/"build", staging/"target")
            self.assertEqual(result, (3, 6))
            src = root/"easytier/src/lib.rs"
            src.parent.mkdir(parents=True)
            src.write_text("example")
            current = int(src.stat().st_mtime)
            info = {"easytier/src/lib.rs": current-3600}
            (staging / "inputs.json").write_text(cache.json.dumps({"key": "one", "times": info}))
            with self.assertRaises(ValueError):
                cache.restore(staging, root/"target", root, "two", info)
            self.assertEqual(int(src.stat().st_mtime), current)
            cache.restore(staging, root/"target", root, "one", info)
            self.assertEqual(int(src.stat().st_mtime), current-3600)
            for profile in profiles:
                self.assertEqual(len(list((root/"target"/profile/"deps").iterdir())), 1)


if __name__ == "__main__":
    unittest.main()
