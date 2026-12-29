"""Exercise preview recovery entirely in process, including lost API replies."""

from copy import deepcopy
import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import preview_completion as completion
import release as r


class CompletionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.plan = dict(tag="v1.1.1-preview.6", preview=True, sha="b"*40,
                         title="Preview 6", body="Final notes",
                         completion=dict(id=81, body=r.deferred_body("Final notes")),
                         builds={key: {"number": 75+i} for i, key in enumerate(r.WORKFLOWS)})
        self.files = r.release_files(self.plan)
        self.original = {f"VVRemote-{self.plan['tag']}-{suffix}" for source, suffix in r.ASSETS.values()
                         if source != "apple"}
        for name in self.files.keys() - {r.CHECKSUMS}:
            (self.root/name).write_bytes(name.encode())
        (self.root/r.CHECKSUMS).write_bytes(self.manifest(self.files.keys() - {r.CHECKSUMS}))
        self.hashes = r.asset_hashes(self.root, self.files)
        self.live = dict(id=81, tag_name=self.plan["tag"], target_commitish=self.plan["sha"],
                         draft=False, prerelease=True, name=self.plan["title"],
                         body=self.plan["completion"]["body"].replace("\n", "\r\n"), assets=[])
        self.serial = 100
        for name in sorted(self.original):
            self.add(name, (self.root/name).read_bytes(), f"{name} (build {self.files[name]})")
        self.add(r.CHECKSUMS, self.manifest(self.original))
        self.original_ids = {a["id"] for a in self.live["assets"] if a["name"] in self.original}
        self.before = deepcopy(self.live)
        self.actions = []
        self.interrupt = None
        for name, kwargs in [("api", dict(side_effect=self.api)), ("gh", dict(side_effect=self.upload)),
                             ("verified_target", dict(return_value=self.plan["sha"]))]:
            mock = patch.object(r, name, **kwargs)
            mock.start()
            self.addCleanup(mock.stop)

    def manifest(self, names):
        return "".join(f"{r.file_hash(self.root/name)}  {name}\n" for name in sorted(names)).encode()

    def add(self, name, data, label=""):
        self.serial += 1
        self.live["assets"].append(dict(id=self.serial, name=name, label=label, state="uploaded",
                                        size=len(data), digest="sha256:" + hashlib.sha256(data).hexdigest()))

    def record(self, method, name):
        self.actions.append((method, name))
        if self.interrupt == len(self.actions):
            raise ConnectionError("Response lost after successful write")

    def api(self, path, payload=None, method="GET"):
        if path == "/releases/81":
            if method == "GET":
                return deepcopy(self.live)
            self.assertEqual((method, payload), ("PATCH", dict(body=self.plan["body"], make_latest="false")))
            self.assertEqual({a["name"] for a in self.live["assets"]}, self.files.keys())
            self.live["body"] = payload["body"]
            self.record("body", path)
            return deepcopy(self.live)
        self.assertTrue(path.startswith("/releases/assets/"))
        ident = int(path.rsplit("/", 1)[1])
        self.assertNotIn(ident, self.original_ids)
        entry, = [a for a in self.live["assets"] if a["id"] == ident]
        if method == "DELETE":
            self.assertTrue(entry["name"] == completion.BEFORE or entry["state"] == "starter")
            self.live["assets"].remove(entry)
        else:
            self.assertEqual(method, "PATCH")
            self.assertNotIn(payload["name"], {a["name"] for a in self.live["assets"]})
            entry.update(payload)
        self.record(method, entry["name"])
        return deepcopy(entry)

    def upload(self, *args):
        self.assertEqual(args[:3], ("release", "upload", self.plan["tag"]))
        self.assertEqual(args[4:], ("--repo", r.REPO))
        path, _, label = args[3].partition("#")
        name = Path(path).name
        self.assertNotIn(name, {a["name"] for a in self.live["assets"]})
        self.add(name, Path(path).read_bytes(), label)
        self.record("upload", name)

    def complete(self):
        completion.complete(r, self.plan, self.root, self.files, self.hashes, deepcopy(self.live))

    def test_resume_after_every_committed_step_and_repeat_without_changes(self):
        for count in range(1, 10):
            self.interrupt = count
            with self.assertRaises(ConnectionError):
                self.complete()
            for old in self.before["assets"]:
                if old["id"] in self.original_ids:
                    self.assertIn(old, self.live["assets"])
        self.complete()
        self.assertEqual(len(self.actions), 9)
        self.assertEqual(sum(op == "upload" for op, _ in self.actions), 3)
        self.assertEqual(self.live["body"], self.plan["body"])
        self.assertEqual({a["name"] for a in self.live["assets"]}, self.files.keys())
        for entry in self.live["assets"]:
            name = entry["name"]
            r.verify_uploaded(entry, self.root/name, self.files[name])

    def test_reject_changed_metadata_unsigned_tags_and_unrelated_history(self):
        for changes in (dict(id=82), dict(body="Other notes"), dict(name="Older preview"),
                        dict(target_commitish="c"*40), dict(tag_name="v1.1.1-preview.5"),
                        dict(draft=True), dict(prerelease=False), dict(immutable=True),
                        dict(body=self.plan["body"])):
            self.live = dict(self.before, **changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.complete()
        self.live = deepcopy(self.before)
        for changes in (dict(tag="v1.1.1"), dict(preview=False), dict(completion={}),
                        dict(completion={"body": "Other notes", "id": 81}), dict(defer_apple=True)):
            with patch.dict(self.plan, changes), self.assertRaises(ValueError):
                self.complete()
        r.verified_target.return_value = "c"*40
        with self.assertRaises(ValueError):
            self.complete()
        self.assertFalse(self.actions)

    def test_refuse_different_originals_untrusted_checksums_and_unknown_extras(self):
        for index in range(5):
            for changes in (dict(digest="sha256:"+"d"*64), dict(label="fake (build 42)"),
                            dict(size=0), dict(state="starter")):
                self.live = deepcopy(self.before)
                self.live["assets"][index].update(changes)
                with self.subTest(index=index, changes=changes), self.assertRaises(ValueError):
                    self.complete()
        self.live = deepcopy(self.before)
        self.add("unrelated", b"keep me")
        with self.assertRaises(ValueError):
            self.complete()
        self.live = deepcopy(self.before)
        self.live["assets"].pop(2)
        with self.assertRaises(ValueError):
            self.complete()
        self.assertFalse(self.actions)

    def test_recheck_download_ids_and_staged_hashes_before_next_mutation(self):
        upload = self.upload

        def replace_original(*args):
            upload(*args)
            self.live["assets"][0]["id"] = 999

        r.gh.side_effect = replace_original
        with self.assertRaisesRegex(ValueError, "download ID"):
            self.complete()
        self.live["assets"][0] = self.before["assets"][0]
        self.live["assets"][-1]["digest"] = "sha256:"+"0"*64
        with self.assertRaises(ValueError):
            self.complete()
        self.assertEqual(len(self.actions), 1)

    def test_recheck_signed_target_after_large_uploads_before_renaming(self):
        r.verified_target.side_effect = [self.plan["sha"], "c"*40]
        with self.assertRaisesRegex(ValueError, "tag changed"):
            self.complete()
        self.assertEqual([op for op, _ in self.actions], ["upload"]*3)
        for asset in self.before["assets"]:
            self.assertIn(asset, self.live["assets"])

    def test_remove_only_an_empty_interrupted_upload_at_the_expected_step(self):
        self.interrupt = 1
        with self.assertRaises(ConnectionError):
            self.complete()
        failed = self.live["assets"][-1]
        failed.update(state="starter", digest=None)
        with self.assertRaises(ValueError):
            self.complete()
        failed["size"] = 0
        self.complete()
        self.assertEqual(self.actions[1], ("DELETE", failed["name"]))
        self.assertEqual(self.live["body"], self.plan["body"])


if __name__ == "__main__":
    unittest.main()
