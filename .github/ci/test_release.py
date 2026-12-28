import hashlib
import json
import subprocess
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
ENV = dict(GITHUB_REPOSITORY=app.REPO, GITHUB_REF="refs/heads/main", GITHUB_SHA="a"*40,
           GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_RUN_ID="7", DRY_RUN="false", RELEASE_TAG=TAG)


def release_plan(tag=TAG):
    return dict(tag=tag, preview=bool(app.parse_tag(tag)[3]), sha=SHA, title="Sample", body="notes",
                builds=app.build_set(RUNS, TAG, SHA))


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

    def test_defer_apple_only_on_manual_preview_with_both_non_apple_builds(self):
        self.assertIsNone(app.build_set(RUNS[:2], TAG, SHA))
        early = app.build_set(RUNS[:2], TAG, SHA, defer_apple=True)
        self.assertEqual(set(early), {"desktop", "android"})
        self.assertEqual(len(app.expected_archives(early, TAG)), 3)
        self.assertIsNone(app.build_set(RUNS[:1], TAG, SHA, defer_apple=True))
        self.assertIsNone(app.build_set(RUNS[1:], TAG, SHA, defer_apple=True))
        broken = [RUNS[0], dict(RUNS[1], head_sha="d"*40)]
        self.assertIsNone(app.build_set(broken, TAG, SHA, defer_apple=True))
        with self.assertRaises(ValueError):
            app.build_set(RUNS, "v1.1.1", SHA, defer_apple=True)
        with patch.dict(app.os.environ, dict(ENV, DEFER_APPLE="true"), clear=True), \
                patch.object(app, "verified_target", return_value=SHA), \
                patch.object(app, "all_pages", return_value=[]), \
                patch.object(app, "tag_runs", return_value=RUNS[:2]), \
                patch.object(app, "archives", return_value=[]), \
                patch.object(app, "notes_for", return_value=("Title", "Changes")):
            plan = app.generate_plan(TAG, SHA)
            self.assertEqual(plan["body"], app.deferred_body("Changes"))
            files = app.release_files(plan)
            self.assertEqual(len(files), 5)
            self.assertEqual(set(files.values()), {10075, 10076, None})
            self.assertFalse(any(name.endswith((".ipa", ".dmg")) for name in files))
            for bad in [dict(plan, tag="v1.1.1"), dict(plan, preview=False),
                        dict(plan, builds={"desktop": early["desktop"]}), dict(plan, defer_apple=False)]:
                with self.assertRaises(ValueError):
                    app.release_files(bad)
            with self.assertRaises(ValueError):
                app.generate_plan(TAG, SHA, source="1.1")

    def test_only_the_matching_deferred_preview_can_receive_apple_packages(self):
        prior = {"id": 11, "name": "Title", "tag_name": TAG, "target_commitish": SHA, "draft": False,
                 "prerelease": True, "body": app.deferred_body("Changes").replace("\n", "\r\n")}
        with patch.dict(app.os.environ, ENV, clear=True), \
                patch.object(app, "verified_target", return_value=SHA), \
                patch.object(app, "all_pages", return_value=[prior]), \
                patch.object(app, "tag_runs", return_value=RUNS[:2]) as latest, \
                patch.object(app, "archives", return_value=[]), \
                patch.object(app, "notes_for", return_value=("Title", "Changes")) as notes:
            self.assertIsNone(app.generate_plan(TAG, SHA))
            latest.return_value = RUNS
            plan = app.generate_plan(TAG, SHA, source="3.1")
            notes.assert_called_once_with(TAG, SHA, prior)
            self.assertEqual(plan["completion"], {"id": 11, "body": app.deferred_body("Changes")})
            self.assertEqual(len(app.release_files(plan)), 7)
            with patch.dict(prior, target_commitish="0"*40), self.assertRaises(ValueError):
                app.generate_plan(TAG, SHA)
            with patch.dict(prior, body=app.deferred_body("Edited")), self.assertRaises(ValueError):
                app.generate_plan(TAG, SHA)
            for change in (dict(prerelease=False), dict(body="Changes")):
                with patch.dict(prior, change):
                    self.assertIsNone(app.generate_plan(TAG, SHA))
            with patch.dict(app.os.environ, DEFER_APPLE="true"):
                self.assertIsNone(app.generate_plan(TAG, SHA))

    def test_same_commit_tags_and_retried_build_remain_separate(self):
        retried = [dict(RUNS[0], run_attempt=2), *RUNS[1:]]
        other = [dict(r, head_branch="v1.1.1", id=r["id"]+10) for r in RUNS]
        running = [dict(retried[0], status="in_progress", conclusion=None), *retried[1:]]
        with patch.object(app, "all_pages", side_effect=[running + other, retried + other]), \
                patch.object(app.time, "sleep") as sleep:
            runs = app.tag_runs(TAG, SHA, "1.2")
        sleep.assert_called_once()
        desktop = app.build_set(runs, TAG, SHA)["desktop"]
        self.assertEqual((desktop["run"], desktop["attempt"]), (1, 2))
        self.assertEqual(app.build_set(runs, "v1.1.1", SHA)["desktop"]["run"], 11)
        self.assertIsNone(app.build_set(runs[1:], TAG, SHA))

    def test_bad_source_attempt_never_authorizes_a_plan(self):
        for source in ("0.0", "1", "1.2", "1.1\n", "4.1"):
            with patch.object(app, "all_pages", return_value=RUNS), self.assertRaises(ValueError):
                app.tag_runs(TAG, SHA, source)
        for changes in ({"event": "pull_request"}, {"path": ".github/workflows/unrelated.yml"},
                        {"head_branch": "v1.1.1"}, {"head_sha": "d"*40}, {"head_repository": None},
                        {"repository": {"full_name": "elsewhere/repo"}}, {"conclusion": "failure"}):
            with patch.object(app, "all_pages", return_value=[dict(RUNS[0], **changes)]), \
                    self.assertRaises(ValueError):
                app.tag_runs(TAG, SHA, "1.1")
        with patch.object(app, "all_pages", return_value=[dict(RUNS[0], status="in_progress")]), \
                patch.object(app.time, "sleep"), self.assertRaisesRegex(ValueError, "did not complete"):
            app.tag_runs(TAG, SHA, "1.1")

    def test_publication_requires_an_explicit_request_from_main(self):
        for override in ({"GITHUB_REPOSITORY": "elsewhere/repo"}, {"GITHUB_REF": "refs/tags/" + TAG},
                         {"GITHUB_EVENT_NAME": "push"}, {"GITHUB_ACTOR": "github-actions[bot]"},
                         {"DRY_RUN": "true"}, {"DRY_RUN": ""}):
            with patch.dict(app.os.environ, dict(ENV, **override), clear=True), \
                    patch("sys.argv", ["release.py", "plan"]), patch.object(app, "generate_plan") as plan, \
                    self.assertRaises(ValueError):
                app.main()
            plan.assert_not_called()
        with patch.dict(app.os.environ, ENV, clear=True), patch("sys.argv", ["release.py", "plan"]), \
                patch.object(app, "generate_plan", return_value=None), patch.object(app, "output") as output:
            with self.assertRaisesRegex(ValueError, "No publishable"):
                app.main()
            app.os.environ["SOURCE_RUN"] = "1.1"
            app.main()  # A valid platform notification can arrive before the other two builds.
            output.assert_not_called()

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
        for label in ["第一项", "First change", "第二项", "Second change", "## 安装说明", "## 简体中文", "## English"]:
            self.assertEqual(now.count(label), 1)
        self.assertLess(now.index("Second change"), now.index("First change"))
        self.assertLess(now.index("第一项"), now.index("## English"))
        self.assertNotIn("preview.", now)

    def test_merge_legacy_bullets_by_language_without_nested_preview_headers(self):
        old = """### 简体中文
- 配对改进

### English
- Better pairing

## 此前的更新 · Earlier previews

### 1.1.1 预览版 2 · Preview 2
#### Windows
- 侧栏
#### 安卓
- 发现
#### Windows
- Sidebar
#### Android
- Discovery

### 1.1.1 预览版 1 · Preview 1
- 配对改进
- 缩放
- Better pairing
- Scaling

## 安装说明 · Installation
- Obsolete notice"""
        pairs = [["配对改进", "Better pairing"], ["新内容", "New VV远程 update"]]
        prior = dict(tag_name="v1.1.1-preview.5", body=old.replace("\n", "\r\n"))
        _, preview = app.format_notes(TAG, pairs, prior)
        cn, en = preview.split("## 安装说明", 1)[0].split("## English")
        for block, expected in [(cn, ["新内容", "配对改进", "缩放", "侧栏", "发现"]),
                                (en, ["New VV远程 update", "Better pairing", "Scaling", "Sidebar", "Discovery"])]:
            bullets = [line for line in block.splitlines() if line.startswith("- ")]
            self.assertEqual(len(bullets), len(expected))
            for line, item in zip(bullets, expected):
                self.assertIn(item, line)
        for removed in ["此前的更新", "Earlier previews", "Preview 2", "Obsolete notice"]:
            self.assertNotIn(removed, preview)
        _, stable = app.format_notes("v1.1.1", pairs, dict(tag_name=TAG, body=preview))
        self.assertEqual(preview, stable)

    def test_notes_keep_platforms_together_in_each_language_and_section(self):
        rows = [
            ["手机 A", "Phone A", "fixes", "android"],
            ["跨端", "Cross-platform", "updates", "general"],
            ["电脑", "Computer", "fixes", "desktop"],
            ["平板", "Tablet", "improvements", "ipad"],
            ["手机 B", "Phone B", "fixes", "android"],
        ]
        _, first = app.format_notes(TAG, rows, None)
        self.assertIn("### 修复\n\n**桌面端**\n\n- 电脑\n\n**安卓**\n\n- 手机 A\n- 手机 B", first)
        self.assertIn("### Fixes\n\n**Desktop**\n\n- Computer\n\n**Android**\n\n- Phone A\n- Phone B", first)
        for block in ("### 优化", "### 修复", "### 更新", "### Improvements", "### Fixes", "### Updates"):
            self.assertEqual(first.count(block), 1)
        prior = dict(tag_name=TAG, body=app.deferred_body(first))
        _, stable = app.format_notes("v1.1.1", [pair[:2] for pair in rows], prior)
        self.assertEqual(stable, first)
        _, next_body = app.format_notes("v1.1.1", [["手机 C", "Phone C", "fixes", "android"]], prior)
        self.assertIn("- Phone C\n- Phone A\n- Phone B", next_body)

    def test_old_bullet_substrings_do_not_suppress_new_notes(self):
        _, old = app.format_notes(TAG, [["添加文件", "Send files"]], None)
        _, body = app.format_notes("v1.1.1", [["文件", "Send"]], dict(tag_name=TAG, body=old))
        self.assertIn("- 文件\n- 添加文件", body)
        self.assertIn("- Send\n- Send files", body)

    def test_notes_include_one_verification_command_across_previews(self):
        _, preview = app.format_notes(TAG, [["改进", "Improvement"]], None)
        for newline in ("\n", "\r\n"):
            with self.subTest(newline=newline):
                _, stable = app.format_notes("v1.1.1", [], dict(tag_name=TAG, body=preview.replace("\n", newline)))
                self.assertEqual(stable.count("gh attestation verify "), 1)
                self.assertIn(f"gh attestation verify ./{app.CHECKSUMS} --repo {app.REPO} "
                              f"--signer-workflow {app.REPO}/.github/workflows/publish.yml "
                              "--source-ref refs/heads/main --deny-self-hosted-runners", stable)
                self.assertIn("直接验证安装包", stable)
                self.assertIn("verify an installer directly", stable)

    def test_missing_manual_approval_fails_closed(self):
        env = {"name": "stable-release"}
        for reviews in [[], [dict(state="rejected", environments=[env])],
                        [dict(state="approved", environments=[{"name": "test"}])]]:
            self.assertFalse(app.approved(reviews))
        self.assertTrue(app.approved([dict(state="approved", environments=[env])]))
        plan = release_plan("v1.1.1")
        for action in ("prepare", "publish"):
            with patch.dict(app.os.environ, dict(ENV, RELEASE_TAG=plan["tag"],
                            PLAN_DIGEST=app.fingerprint(plan)), clear=True), \
                    patch("sys.argv", ["release.py", action]), \
                    patch.object(app, "generate_plan", return_value=plan), \
                    patch.object(app, "api", return_value=[]), patch.object(app, "download") as download:
                with self.assertRaisesRegex(ValueError, "human"):
                    app.main()
                download.assert_not_called()

    def test_rebuild_after_review_stops_attestation_and_publication(self):
        plan = release_plan()
        rebuilt = release_plan()
        rebuilt["builds"]["apple"]["attempt"] += 1
        for action in ("prepare", "publish"):
            with patch.dict(app.os.environ, dict(ENV, PLAN_DIGEST=app.fingerprint(plan),
                            SOURCE_SHA=SHA), clear=True), patch("sys.argv", ["release.py", action]), \
                    patch.object(app, "generate_plan", return_value=rebuilt), \
                    patch.object(app, "prepare") as prepare, patch.object(app, "publish") as publish:
                with self.assertRaisesRegex(ValueError, "Build set changed"):
                    app.main()
                prepare.assert_not_called()
                publish.assert_not_called()

    def test_actual_package_layouts(self):
        names = {
            "windows": "VV Remote_1.1.1+10075_x64-setup.exe",
            "deb": "VV Remote_1.1.1_amd64.deb", "rpm": "VV Remote-1.1.1-10075.x86_64.rpm",
            "android": "VVRemote-" + TAG + "-android-arm64-v8a.apk",
            "ipad": "VVRemote-iPadOS-resign-required.ipa", "macos": "VVRemote-macOS-arm64.dmg",
        }
        plan = dict(release_plan(), artifacts=[])
        archives = {}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for source, _, keys in app.expected_archives(plan["builds"], TAG):
                path = root/"artifact.zip"
                with zipfile.ZipFile(path, "w") as z:
                    sums = []
                    for key in keys:
                        data = names[key].encode()
                        z.writestr("verified/" + names[key], data)
                        sums.append(hashlib.sha256(data).hexdigest() + "  " + names[key])
                    z.writestr("verified/SHA256SUMS.txt", "\n".join(sums))
                arc = {"id": len(archives)+1, "digest": "sha256:" + app.file_hash(path),
                       "size": path.stat().st_size, "outputs": keys,
                       "build": app.build_number(plan["builds"][source]["number"])}
                archives[arc["id"]] = path.read_bytes()
                plan["artifacts"].append(arc)
                self.assertEqual(len(list(app.unpack(path, arc, TAG, root))), len(keys))
                with self.assertRaisesRegex(ValueError, "digest"):
                    list(app.unpack(path, dict(arc, digest="wrong"), TAG, root))
            self.assertEqual(len(list(root.glob("VVRemote-*"))), 6)

            def fetch(cmd, *, stdout, check, timeout):
                self.assertTrue(check and timeout > 0)
                self.assertEqual(cmd[:2], ["gh", "api"])
                stdout.write(archives[int(cmd[2].split("/")[-2])])

            with patch.dict(app.os.environ, RUNNER_TEMP=tmp), patch.object(app, "output") as output, \
                    patch.object(app.subprocess, "run", side_effect=fetch) as downloads, \
                    patch.object(app, "generate_plan", return_value=plan) as review:
                app.prepare(plan)
                self.assertEqual(downloads.call_count, 5)
                staged = output.call_args.kwargs
                dest = staged["directory"]
                files = app.release_files(plan)
                self.assertCountEqual(staged["subjects"].split(","), [str(dest/name) for name in files])
                self.assertEqual(staged["digest"], app.fingerprint(app.asset_hashes(dest, files)))
                expected = "".join(f"{app.file_hash(root/name)}  {name}\n"
                                   for name in sorted(files) if name != app.CHECKSUMS)
                self.assertEqual((dest/app.CHECKSUMS).read_bytes(), expected.encode("ascii"))
                review.return_value = dict(plan, sha="d"*40)
                with self.assertRaisesRegex(ValueError, "changed while staging"):
                    app.prepare(plan)
                output.assert_called_once()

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

    def test_dry_run_never_prepares_signs_or_publishes(self):
        def download(plan, root):
            (root/app.CHECKSUMS).write_text("test")
            return {}

        with patch.dict(app.os.environ, dict(ENV, DRY_RUN="true"), clear=True), \
                patch.object(app, "generate_plan", return_value=release_plan()), \
                patch.object(app, "download", side_effect=download), patch.object(app, "gh") as gh, \
                patch.object(app, "prepare") as prepare, patch.object(app, "publish") as publish, \
                patch.object(app, "output") as output:
            with patch("sys.argv", ["release.py", "verify"]):
                app.main()
            for action in ("prepare", "publish"):
                with patch("sys.argv", ["release.py", action]), self.assertRaisesRegex(ValueError, "dry run"):
                    app.main()
            for forbidden in (gh, prepare, publish, output):
                forbidden.assert_not_called()

    def test_verified_bundle_must_cover_all_seven_final_files(self):
        plan = release_plan()
        files = app.release_files(plan)

        def download(plan, root):
            for name in files:
                (root/name).write_bytes(name.encode())
            return files

        def verified(subjects):
            return json.dumps([{"verificationResult": {"statement": {"subject": subjects}}}])

        with tempfile.TemporaryDirectory() as tmp, patch.dict(app.os.environ, dict(ENV, RUNNER_TEMP=tmp)), \
                patch.object(app, "download", side_effect=download), patch.object(app, "output") as output, \
                patch.object(app, "generate_plan", return_value=plan), \
                patch.object(app, "gh") as gh, patch.object(app, "all_pages") as releases:
            app.prepare(plan)
            staged = output.call_args.kwargs
            root = staged["directory"]
            self.assertEqual(len(files), 7)
            self.assertIn(app.CHECKSUMS, files)
            self.assertCountEqual(staged["subjects"].split(","), [str(root/name) for name in files])
            app.os.environ.update(ASSET_DIGEST=staged["digest"], ATTESTATION_ID="", ATTESTATION_BUNDLE="")
            with self.assertRaisesRegex(ValueError, "Missing GitHub"):
                app.publish(plan, root, files)
            gh.assert_not_called()
            app.os.environ.update(ATTESTATION_ID="123", ATTESTATION_BUNDLE="bundle.json")
            gh.side_effect = subprocess.CalledProcessError(1, "gh")
            with self.assertRaises(subprocess.CalledProcessError):
                app.publish(plan, root, files)
            gh.side_effect = None
            hashes = {name: app.file_hash(root/name) for name in files}
            subjects = [dict(name=name, digest={"sha256": digest}) for name, digest in hashes.items()]
            for bad in (subjects[:-1], subjects[1:], subjects + [subjects[0]],
                        [dict(subjects[0], name="build.zip"), *subjects[1:]],
                        [dict(subjects[0], digest={"sha256": "0"*64}), *subjects[1:]]):
                gh.return_value = verified(bad)
                with self.assertRaisesRegex(ValueError, "Provenance subjects"):
                    app.publish(plan, root, files)
            gh.return_value = verified(subjects[::-1])
            self.assertEqual(app.verify_provenance(root, files), hashes)
            call = gh.call_args.args
            self.assertEqual(call[:3], ("attestation", "verify", str(root/app.CHECKSUMS)))
            for flag, expected in (("--bundle", "bundle.json"), ("--source-digest", ENV["GITHUB_SHA"]),
                                   ("--source-ref", "refs/heads/main"), ("--repo", app.REPO),
                                   ("--signer-workflow", app.REPO + "/.github/workflows/publish.yml")):
                self.assertEqual(call[call.index(flag)+1], expected)
            (root/"build.zip").write_bytes(b"extra")
            with self.assertRaisesRegex(ValueError, "directory contents"):
                app.publish(plan, root, files)
            (root/"build.zip").unlink()
            (root/app.CHECKSUMS).write_bytes(b"replaced")
            with self.assertRaisesRegex(ValueError, "changed after preparation"):
                app.publish(plan, root, files)
            releases.assert_not_called()

    def test_preview_publish_stable_publish_and_approval_pin(self):
        for tag, preview in ((TAG, True), ("v1.1.1", False)):
            plan = release_plan(tag)
            calls = []
            store = {}
            def api(path, payload=None, method="GET"):
                if method == "POST":
                    self.assertFalse(store, "Expected to resume the previous draft")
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
                    patch.object(app,"gh",side_effect=upload) as upload_file, \
                    patch.object(app,"all_pages",side_effect=lambda _: [store] if store else []), \
                    patch.object(app,"verified_target",return_value=SHA) as verify, \
                    patch.object(app, "verify_provenance", side_effect=app.asset_hashes):
                root = Path(tmp)
                files = app.release_files(plan)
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
                self.assertEqual(upload_file.call_count, 7)
                self.assertEqual(calls, [dict(draft=False, prerelease=preview,
                                              make_latest="false" if preview else "true")])


if __name__ == "__main__":
    # CI and the publisher share this entry point.
    import test_preview_completion
    from unittest import defaultTestLoader
    suite = defaultTestLoader.loadTestsFromTestCase(PublisherTests)
    suite.addTests(defaultTestLoader.loadTestsFromModule(test_preview_completion))
    raise SystemExit(not unittest.TextTestRunner().run(suite).wasSuccessful())
