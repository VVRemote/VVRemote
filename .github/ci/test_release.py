import hashlib
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import release as app

TAG = "v1.1.1-preview.6"
SHA = "b" * 40
RUNS = [
    dict(id=i, path=".github/workflows/" + name, head_branch=TAG, head_sha=SHA,
         head_repository={"full_name": app.REPO}, repository={"full_name": app.REPO}, run_number=74+i,
         run_attempt=1, status="completed", conclusion="success", event="push")
    for i, name in enumerate(app.WORKFLOWS.values(), start=1)
]


class PublisherTests(unittest.TestCase):
    def test_tag_channels(self):
        self.assertEqual(app.parse_tag(TAG), (1, 1, 1, 6))
        self.assertEqual(app.parse_tag("v1.1.1"), (1, 1, 1, None))
        for tag in ("v1.1.1-preview.0", "main", "v1.1", "v1.1.1-rc.1", "v1.1.1-preview.1\n", "v1.1.1/../main"):
            with self.assertRaises(ValueError):
                app.parse_tag(tag)

    def test_only_successful_tag_runs_from_the_same_project_and_commit(self):
        found = app.build_set(RUNS, TAG, SHA)
        self.assertEqual(set(found), {"desktop", "android", "apple"})
        self.assertEqual(len(app.expected_archives(found, TAG)), 5)
        for changes in ({"event": "pull_request"}, {"head_branch": "main"}, {"head_sha": "d"*40},
                        {"head_repository": {"full_name": "elsewhere/repo"}},
                        {"status": "queued"}, {"conclusion": "cancelled"}, {"conclusion": "failure"}):
            self.assertIsNone(app.build_set([dict(RUNS[0], **changes), *RUNS[1:]], TAG, SHA))
        self.assertIsNone(app.build_set([*RUNS, dict(RUNS[1], id=10, conclusion="failure")], TAG, SHA))

    def test_newer_versions_cannot_be_replaced(self):
        prev = dict(tag_name="v1.1.1-preview.5", prerelease=True, draft=False, body="earlier")
        self.assertEqual(app.find_previous(TAG, [prev]), prev)
        self.assertIsNone(app.find_previous(TAG, [dict(prev, draft=True)]))
        for other in ["v1.1.1-preview.7", "v1.1.1", "v1.2.0"]:
            with self.assertRaises(ValueError):
                app.find_previous(TAG, [dict(prev, tag_name=other)])

    def test_notes_are_bilingual_and_cumulative_without_duplicates(self):
        notes = [["第一项", "First change"]]
        _, old = app.format_notes(TAG, notes, None)
        _, now = app.format_notes("v1.1.1", notes + [["第二项", "Second change"]],
                                  dict(tag_name=TAG, body=old))
        for label in ["第一项", "First change", "第二项", "Second change", "## 安装说明", "v1.1.1-preview.6"]:
            self.assertEqual(now.count(label), 1)
        self.assertLess(now.index("Second change"), now.index("First change"))

    def test_missing_manual_approval_fails_closed(self):
        env = {"name": "stable-release"}
        for reviews in [[], [dict(state="rejected", environments=[env])],
                        [dict(state="approved", environments=[{"name": "test"}])]]:
            self.assertFalse(app.approved(reviews))
        self.assertTrue(app.approved([dict(state="approved", environments=[env])]))
        with patch.dict(app.os.environ, GITHUB_REPOSITORY=app.REPO, GITHUB_REF="refs/heads/main",
                        RELEASE_TAG="v1.1.1", GITHUB_RUN_ID="7", PLAN_DIGEST="same"), \
                patch("sys.argv", ["release.py","publish"]), \
                patch.object(app, "generate_plan", return_value={"preview":False, "sha":SHA}), \
                patch.object(app, "fingerprint", return_value="same"), \
                patch.object(app, "api", return_value=[]), patch.object(app,"download") as download:
            with self.assertRaisesRegex(ValueError, "human"):
                app.main()
            download.assert_not_called()

    def test_actual_package_layouts(self):
        names = {
            "windows": "VV Remote_1.1.1+10075_x64-setup.exe",
            "deb": "VV Remote_1.1.1_amd64.deb", "rpm": "VV Remote-1.1.1-10075.x86_64.rpm",
            "android": "VVRemote-" + TAG + "-android-arm64-v8a.apk",
            "ipad": "VVRemote-iPadOS-resign-required.ipa", "macos": "VVRemote-macOS-arm64.dmg",
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for _, _, keys in app.expected_archives(app.build_set(RUNS, TAG, SHA), TAG):
                path = root/"artifact.zip"
                with zipfile.ZipFile(path, "w") as z:
                    sums = []
                    for key in keys:
                        data = names[key].encode()
                        z.writestr("verified/" + names[key], data)
                        sums.append(hashlib.sha256(data).hexdigest() + "  " + names[key])
                    z.writestr("verified/SHA256SUMS.txt", "\n".join(sums))
                arc = {"digest": "sha256:" + app.file_hash(path), "size": path.stat().st_size,
                       "outputs": keys, "build": 10075}
                self.assertEqual(len(list(app.unpack(path, arc, TAG, root))), len(keys))
                with self.assertRaisesRegex(ValueError, "digest"):
                    list(app.unpack(path, dict(arc, digest="wrong"), TAG, root))
            self.assertEqual(len(list(root.glob("VVRemote-*"))), 6)

    def test_reject_bad_manifest_and_build_label(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root/"archive.zip"
            name = "VVRemote-" + TAG + "-android-arm64-v8a.apk"
            with zipfile.ZipFile(path, "w") as z:
                z.writestr(name, b"test")
                z.writestr("SHA256SUMS.txt", ("0"*64)+"  "+name)
            arc = dict(digest="sha256:" + app.file_hash(path), size=path.stat().st_size,
                       outputs=["android"], build=10076)
            with self.assertRaisesRegex(ValueError, "manifest"):
                list(app.unpack(path, arc, TAG, root))
            file = root/name
            entry = dict(digest="sha256:"+app.file_hash(file), size=file.stat().st_size,
                         state="uploaded", label=f"{name} (build 10076)")
            app.verify_uploaded(entry, file, 10076)
            with self.assertRaises(ValueError):
                app.verify_uploaded(entry, file, 10077)

    def test_dry_run_can_only_reduce_platforms_for_verifying_public_assets(self):
        name = f"VVRemote-{TAG}-android-arm64-v8a.apk"
        subset = app.existing_set({"tag":TAG,"artifacts":[{"outputs":["windows"]},{"outputs":["android"]}]},
                                  {"assets":[{"name": name}],"name":"Android"})
        self.assertEqual(len(subset["artifacts"]), 1)
        with self.assertRaisesRegex(ValueError, "complete platform"):
            app.publish(subset, None, {})

    def test_preview_publish_stable_publish_and_approval_pin(self):
        for tag, preview in ((TAG, True), ("v1.1.1", False)):
            plan = {"tag":tag, "preview":preview, "sha":SHA, "title":"Sample", "body":"notes"}
            calls = []
            store = {}
            def api(path, payload=None, method="GET"):
                if method == "POST":
                    self.assertTrue(payload["draft"])
                    store.update(payload, id=1, assets=[])
                if method == "PATCH":
                    calls.append(payload)
                    store.update(payload)
                return dict(store, html_url="https://github.com/VVRemote/VVRemote")
            def upload(*args):
                file, _, label = args[3].partition("#")
                path = Path(file)
                store["assets"].append(dict(name=path.name, size=path.stat().st_size,
                    digest="sha256:" + app.file_hash(path), state="uploaded", label=label))
            with tempfile.TemporaryDirectory() as tmp, patch.object(app, "api", side_effect=api), \
                    patch.object(app,"gh",side_effect=upload), patch.object(app,"all_pages",return_value=[]), \
                    patch.object(app,"verified_target",return_value=SHA) as verify:
                root = Path(tmp)
                files = {f"VVRemote-{tag}-{suffix}": 10076 for _, suffix in app.ASSETS.values()}
                files["SHA256SUMS.txt"] = None
                for name in files:
                    (root/name).write_bytes(b"test")
                with self.assertRaisesRegex(ValueError, "complete platform"):
                    app.publish(plan, root, {"sample.apk": 10076})
                verify.return_value = "a" * 40
                with self.assertRaises(ValueError):
                    app.publish(plan, root, files)
                self.assertTrue(store["draft"])
                verify.return_value = SHA
                app.publish(plan, root, files)
                self.assertEqual(calls, [dict(draft=False, prerelease=preview,
                                              make_latest="false" if preview else "true")])

    def test_notes_document_bilingual_attestation_verification(self):
        cmd = f"gh attestation verify <file> --repo {app.REPO}"
        _, old = app.format_notes(TAG, [["第一项", "First change"]], None)
        _, now = app.format_notes("v1.1.1", [["第一项", "First change"], ["第二项", "Second change"]],
                                  dict(tag_name=TAG, body=old))
        self.assertEqual(now.count(cmd), 2)
        self.assertIn("验证安装包或 `SHA256SUMS.txt`", now)
        self.assertIn("Verify any downloaded installer or `SHA256SUMS.txt`", now)

    def test_main_stages_all_seven_files_only_after_publish_succeeds(self):
        expected = {*(f"VVRemote-{TAG}-{suffix}" for _, suffix in app.ASSETS.values()), "SHA256SUMS.txt"}
        plan = {"tag": TAG, "preview": True, "sha": SHA, "title": "Sample", "body": "notes"}

        def fake_download(_plan, root):
            staged = {}
            for name in sorted(expected):
                (root / name).write_bytes(f"payload:{name}".encode())
                staged[name] = None if name == "SHA256SUMS.txt" else 10076
            return staged

        for use_env in (False, True):
            with tempfile.TemporaryDirectory() as tmp:
                stage = Path(tmp) / "release-assets"
                env = dict(GITHUB_REPOSITORY=app.REPO, GITHUB_REF="refs/heads/main",
                           RELEASE_TAG=TAG, PLAN_DIGEST="same")
                argv = ["release.py", "publish"]
                if use_env:
                    env["RELEASE_STAGE_DIR"] = str(stage)
                else:
                    argv.extend(["--stage-dir", str(stage)])
                with patch.dict(app.os.environ, env, clear=False), \
                        patch("sys.argv", argv), \
                        patch.object(app, "generate_plan", return_value=plan), \
                        patch.object(app, "fingerprint", return_value="same"), \
                        patch.object(app, "download", side_effect=fake_download), \
                        patch.object(app, "publish") as publish:
                    app.main()
                    publish.assert_called_once()
                self.assertEqual({p.name for p in stage.iterdir()}, expected)
                for name in expected:
                    self.assertEqual((stage / name).read_bytes(), f"payload:{name}".encode())

    def test_main_does_not_stage_files_on_failed_checks_or_verify_dry_run(self):
        expected = {*(f"VVRemote-{TAG}-{suffix}" for _, suffix in app.ASSETS.values()), "SHA256SUMS.txt"}
        plan = {"tag": TAG, "preview": True, "sha": SHA, "title": "Sample", "body": "notes"}

        def fake_download(_plan, root):
            staged = {}
            for name in sorted(expected):
                (root / name).write_bytes(b"payload")
                staged[name] = None if name == "SHA256SUMS.txt" else 10076
            return staged

        # 1. Verify dry run must never write to the staging directory.
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp) / "verify-stage"
            with patch.dict(app.os.environ, {"GITHUB_REPOSITORY": app.REPO, "RELEASE_TAG": TAG}, clear=False), \
                    patch("sys.argv", ["release.py", "verify", "--stage-dir", str(stage)]), \
                    patch.object(app, "generate_plan", return_value=plan), \
                    patch.object(app, "fingerprint", return_value="same"), \
                    patch.object(app, "download", side_effect=fake_download):
                app.main()
            self.assertFalse(stage.exists())

        # 2. Failed post-download fingerprint re-check must leave staging directory untouched.
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp) / "recheck-fail"
            with patch.dict(app.os.environ, {"GITHUB_REPOSITORY": app.REPO, "GITHUB_REF": "refs/heads/main",
                                             "RELEASE_TAG": TAG, "PLAN_DIGEST": "same"}, clear=False), \
                    patch("sys.argv", ["release.py", "publish", "--stage-dir", str(stage)]), \
                    patch.object(app, "generate_plan", return_value=plan), \
                    patch.object(app, "fingerprint", side_effect=["same", "changed"]), \
                    patch.object(app, "download", side_effect=fake_download), \
                    patch.object(app, "publish") as publish:
                with self.assertRaisesRegex(ValueError, "Release inputs changed"):
                    app.main()
                publish.assert_not_called()
            self.assertFalse(stage.exists())

        # 3. Failed publish() must leave staging directory untouched.
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp) / "publish-fail"
            with patch.dict(app.os.environ, {"GITHUB_REPOSITORY": app.REPO, "GITHUB_REF": "refs/heads/main",
                                             "RELEASE_TAG": TAG, "PLAN_DIGEST": "same"}, clear=False), \
                    patch("sys.argv", ["release.py", "publish", "--stage-dir", str(stage)]), \
                    patch.object(app, "generate_plan", return_value=plan), \
                    patch.object(app, "fingerprint", return_value="same"), \
                    patch.object(app, "download", side_effect=fake_download), \
                    patch.object(app, "publish", side_effect=ValueError("Tag moved before publishing")):
                with self.assertRaisesRegex(ValueError, "Tag moved"):
                    app.main()
            self.assertFalse(stage.exists())

        # 4. Non-empty staging directory must fail closed before downloading.
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            (stage / "stale.bin").write_bytes(b"stale")
            with patch.dict(app.os.environ, {"GITHUB_REPOSITORY": app.REPO, "GITHUB_REF": "refs/heads/main",
                                             "RELEASE_TAG": TAG, "PLAN_DIGEST": "same"}, clear=False), \
                    patch("sys.argv", ["release.py", "publish", "--stage-dir", str(stage)]), \
                    patch.object(app, "generate_plan", return_value=plan), \
                    patch.object(app, "fingerprint", return_value="same"), \
                    patch.object(app, "download") as download:
                with self.assertRaisesRegex(ValueError, "empty"):
                    app.main()
                download.assert_not_called()


if __name__ == "__main__":
    unittest.main()
