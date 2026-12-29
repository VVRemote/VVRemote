"""Release only a verified signed tag, with matching successful push builds from this repository."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import zipfile

from build_version import build_number

REPO = "VVRemote/VVRemote"
BASE = "repos/" + REPO
TAG = re.compile(r"v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-preview\.([1-9]\d*))?", re.ASCII)
WORKFLOWS = {"desktop": "ci.yml", "android": "android-apk.yml", "apple": "apple.yml"}
ASSETS = {
    "windows": ("desktop", "windows-x64-setup.exe"),
    "deb": ("desktop", "linux-amd64.deb"),
    "rpm": ("desktop", "linux-x86_64.rpm"),
    "android": ("android", "android-arm64-v8a.apk"),
    "macos": ("apple", "macos-arm64.dmg"),
    "ipad": ("apple", "ipados-resign-required.ipa"),
}
ENVIRONMENT = "stable-release"
CHECKSUMS = "SHA256SUMS.txt"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def parse_tag(tag):
    match = TAG.fullmatch(tag)
    require(match, "Expected vX.Y.Z or vX.Y.Z-preview.N")
    a, b, c, n = match.groups()
    return (int(a), int(b), int(c), int(n) if n else None)


def gh(*args, body=None):
    return subprocess.check_output(["gh", *args], input=body)


def api(path, payload=None, method="GET"):
    args = ["api", BASE + path, "--method", method]
    if payload is not None:
        args.extend(["--input", "-"])
    output = gh(*args, body=json.dumps(payload).encode() if payload is not None else None)
    return json.loads(output) if output else None


def all_pages(path, key=None):
    for page in range(1, 101):
        result = api(path + ("&" if "?" in path else "?") + f"per_page=100&page={page}")
        rows = result[key] if key else result
        yield from rows
        if len(rows) < 100:
            return
    raise ValueError("Too many result pages")


def verified_target(tag):
    parse_tag(tag)
    ref = api("/git/ref/tags/" + tag)
    require(ref["ref"] == "refs/tags/" + tag and ref["object"]["type"] == "tag", "Signed tag required")
    annotated = api("/git/tags/" + ref["object"]["sha"])
    require(annotated["verification"]["verified"] and annotated["tag"] == tag
            and annotated["object"]["type"] == "commit", "Unverified tag or indirect target")
    sha = annotated["object"]["sha"]
    require(re.fullmatch(r"[a-f0-9]{40}", sha), "Bad tag target")
    comparison = api(f"/compare/{sha}...main?per_page=1")
    require(comparison["status"] in ("identical", "ahead") and
            comparison["merge_base_commit"]["sha"] == sha, "Tag does not point into main history")
    # A branch with the same name must never stand in for the release tag.
    branches = api("/git/matching-refs/heads/" + tag)
    require(not any(b["ref"] == "refs/heads/" + tag for b in branches), "Ambiguous tag/branch name")
    return sha


def push_source(run, tag, sha):
    return (run["event"] == "push" and run["head_branch"] == tag and run["head_sha"] == sha
            and (run.get("head_repository") or {}).get("full_name") == REPO
            and run["repository"]["full_name"] == REPO)


def tag_runs(tag, sha, source):
    # The platform calls workflow_dispatch as its last job. Wait for GitHub to
    # mark that same attempt complete before testing the three-run barrier.
    if source:
        require(re.fullmatch(r"[1-9][0-9]*\.[1-9][0-9]*", source), "Invalid source run")
    for attempt in range(61):
        runs = list(all_pages(f"/actions/runs?head_sha={sha}&event=push", "workflow_runs"))
        if not source:
            return runs
        origin = next((r for r in runs if f"{r['id']}.{r['run_attempt']}" == source), None)
        require(origin and push_source(origin, tag, sha) and
                origin["path"] in {".github/workflows/" + path for path in WORKFLOWS.values()},
                "Missing or mismatched source build")
        if origin["status"] == "completed":
            require(origin["conclusion"] == "success", "Source build failed")
            return runs
        if attempt < 60:
            time.sleep(3)
    raise ValueError("Source build did not complete")


PREVIEW_WAIT = ("macOS 和 iPad 版本正在构建，完成后会添加到本页。\n\n"
                "The macOS and iPad builds will be added to this page when ready.\n\n")


def deferred_body(body):
    return PREVIEW_WAIT + body


def build_set(runs, tag, sha, *, defer_apple=False):
    require(not defer_apple or parse_tag(tag)[3], "Only a preview may defer Apple builds")
    found = {}
    for platform, filename in WORKFLOWS.items():
        if platform == "apple" and defer_apple:
            continue
        matching = [r for r in runs if push_source(r, tag, sha)
                    and r["path"] == ".github/workflows/" + filename]
        if not matching:
            return None
        run = max(matching, key=lambda r: r["id"])
        if run["status"] != "completed" or run["conclusion"] != "success":
            return None
        found[platform] = {"run": run["id"], "number": run["run_number"], "attempt": run["run_attempt"]}
    return found


def expected_archives(builds, tag):
    n = builds["desktop"]["number"]
    required = [
        ("desktop", f"vv-remote-windows-latest-r{n}", ("windows",)),
        ("desktop", f"vv-remote-ubuntu-latest-r{n}", ("deb", "rpm")),
        ("android", f"vv-remote-signed-{tag}", ("android",)),
    ]
    if "apple" not in builds:
        return required
    a = builds["apple"]["number"]
    return required + [
        ("apple", f"VVRemote-macos-{a}", ("macos",)),
        ("apple", f"VVRemote-ipad-{a}", ("ipad",)),
    ]


def archives(builds, tag, sha):
    catalog = {source: list(all_pages(f"/actions/runs/{run['run']}/artifacts", "artifacts"))
               for source, run in builds.items()}
    selected = []
    for source, name, outputs in expected_archives(builds, tag):
        run = builds[source]["run"]
        matches = [a for a in catalog[source] if a["name"] == name and not a["expired"]]
        require(len(matches) == 1, f"Missing or ambiguous artifact: {name}")
        art = matches[0]
        require(art["workflow_run"]["id"] == run and art["workflow_run"]["head_sha"] == sha
                and 0 < art["size_in_bytes"] <= 900_000_000 and
                re.fullmatch("sha256:[0-9a-f]{64}", art.get("digest") or ""), f"Untrusted artifact: {name}")
        selected.append({"id": art["id"], "digest": art["digest"], "size": art["size_in_bytes"],
                         "outputs": outputs, "build": build_number(builds[source]["number"])})
    return selected


def file_hash(path):
    state = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            state.update(chunk)
    return state.hexdigest()


def matches_package(key, name, tag, build):
    version = tag[1:].split("-preview.")[0]
    if key == "android":
        return name == f"VVRemote-{tag}-android-arm64-v8a.apk"
    if key == "windows":
        return name.endswith("-setup.exe") and version + "+" + str(build) in name
    if key == "macos":
        return name == "VVRemote-macOS-arm64.dmg"
    if key == "ipad":
        return name == "VVRemote-iPadOS-resign-required.ipa"
    return version in name and name.endswith("." + key)


def unpack(package, arc, tag, out):
    require(package.stat().st_size == arc["size"] and "sha256:" + file_hash(package) == arc["digest"],
            "Archive digest mismatch")
    with zipfile.ZipFile(package) as z:
        entries = [e for e in z.infolist() if not e.is_dir()]
        sums = {}
        for item in entries:
            if item.filename.rsplit("/", 1)[-1].startswith("SHA256SUMS"):
                require(item.file_size < 64_000, "Unexpected checksum manifest size")
                for row in z.read(item).decode("utf-8-sig").splitlines():
                    digest, name = row.split(None, 1)
                    name = name.lstrip("*")
                    require(sums.setdefault(name, digest) == digest, "Inconsistent manifest")
        for key in arc["outputs"]:
            hits = [f for f in entries if matches_package(key, f.filename.rsplit("/", 1)[-1], tag, arc["build"])]
            require(len(hits) == 1 and 0 < hits[0].file_size < 650_000_000, f"Expected one {key} installer")
            item = hits[0]
            name = item.filename.rsplit("/", 1)[-1]
            # Never unpack executable paths or run a program from a build artifact.
            dest = out / f"VVRemote-{tag}-{ASSETS[key][1]}"
            with z.open(item) as src, dest.open("xb") as dst:
                while block := src.read(1024 * 1024):
                    dst.write(block)
            require(dest.stat().st_size == item.file_size and sums.get(name) == file_hash(dest),
                    f"Installer manifest mismatch: {key}")
            yield dest.name, arc["build"]


def download(plan, root):
    files = {}
    for item in plan["artifacts"]:
        source = root / "build.zip"
        with source.open("wb") as output:
            subprocess.run(["gh", "api", BASE + f"/actions/artifacts/{item['id']}/zip"],
                           stdout=output, check=True, timeout=360)
        files.update(unpack(source, item, plan["tag"], root))
        source.unlink()
    expected = plan["published_packages"] if "published_packages" in plan else release_files(plan).keys() - {CHECKSUMS}
    require(files.keys() == set(expected), "Missing platform downloads")
    lines = [f"{file_hash(root / path)}  {path}\n" for path in sorted(files)]
    (root/CHECKSUMS).write_text("".join(lines), encoding="ascii", newline="\n")
    files[CHECKSUMS] = None
    return files


def release_files(plan):
    require("published_packages" not in plan, "Publishing requires a complete platform set")
    platforms = set(WORKFLOWS)
    if plan.get("defer_apple"):
        require(plan["preview"] and parse_tag(plan["tag"])[3], "Only previews may defer Apple builds")
        platforms.remove("apple")
    require(set(plan["builds"]) == platforms, "Unexpected platform set")
    files = {f"VVRemote-{plan['tag']}-{suffix}": build_number(plan["builds"][source]["number"])
             for source, suffix in ASSETS.values() if source in platforms}
    files[CHECKSUMS] = None
    return files


def asset_hashes(root, files):
    require({p.name for p in root.iterdir()} == set(files) and
            all((root/name).is_file() and not (root/name).is_symlink() for name in files),
            "Unexpected release directory contents")
    return {name: file_hash(root/name) for name in files}


def prepare(plan):
    root = Path(tempfile.mkdtemp(prefix="vv-release-", dir=os.environ["RUNNER_TEMP"]))
    files = download(plan, root)
    require(files == release_files(plan), "Incorrect release packages or build numbers")
    digest = fingerprint(asset_hashes(root, files))
    require(fingerprint(generate_plan(plan["tag"], plan["sha"])) == fingerprint(plan),
            "Release inputs changed while staging files")
    # Attest every package and the manifest itself.
    output(directory=root, digest=digest, subjects=",".join(str(root/name) for name in sorted(files)))


def verify_provenance(root, files):
    hashes = asset_hashes(root, files)
    require(fingerprint(hashes) == os.environ["ASSET_DIGEST"], "Release files changed after preparation")
    require(os.environ.get("ATTESTATION_ID") and os.environ.get("ATTESTATION_BUNDLE"),
            "Missing GitHub build provenance")
    # The signing workflow runs on the pinned main commit. The signed version
    # tag and the upstream build commits are checked separately by plan.
    result = json.loads(gh(
        "attestation", "verify", str(root/CHECKSUMS), "--repo", REPO,
        "--bundle", os.environ["ATTESTATION_BUNDLE"], "--deny-self-hosted-runners",
        "--signer-workflow", REPO + "/.github/workflows/publish.yml",
        "--source-ref", "refs/heads/main", "--source-digest", os.environ["GITHUB_SHA"],
        "--predicate-type", "https://slsa.dev/provenance/v1", "--format", "json"))
    require(len(result) == 1, "Expected one verified provenance bundle")
    subjects = result[0]["verificationResult"]["statement"]["subject"]
    require(len(subjects) == len(hashes) and
            {s["name"]: s["digest"]["sha256"] for s in subjects} == hashes,
            "Provenance subjects do not match the exact release files")
    return hashes


def notes_for(tag, sha, previous):
    """Use human-written bilingual fragments in this version, with no internal commit messages."""
    a, b, c, n = parse_tag(tag)
    group = f"v{a}.{b}.{c}"
    data = api(f"/contents/release-notes?ref={sha}")
    changes = []
    for meta in sorted(data, key=lambda m: m["name"]):
        filename = meta["name"]
        if not re.fullmatch(re.escape(group) + r"-[a-z0-9-]+\.json", filename):
            continue
        require(meta["type"] == "file" and 0 < meta["size"] <= 16_384, "Invalid note fragment")
        import base64
        item = api(f"/contents/release-notes/{filename}?ref={sha}")
        pairs = json.loads(base64.b64decode(item["content"]))
        require(isinstance(pairs, list), "Expected an array of release notes")
        for pair in pairs:
            require(isinstance(pair, list) and len(pair) in (2, 4) and
                    all(isinstance(s, str) and 0 < len(s.strip()) <= 350
                        and "\n" not in s and "\r" not in s for s in pair) and
                    (len(pair) == 2 or (pair[2] in SECTIONS and pair[3] in PLATFORMS)),
                    "Expected Chinese, English and optional section and platform identifiers")
            if pair not in changes:
                changes.append(pair)
    return format_notes(tag, changes, previous)


SECTIONS = {"improvements": ("优化", "Improvements"), "fixes": ("修复", "Fixes"),
            "updates": ("更新", "Updates")}
PLATFORMS = {"general": ("通用", "General"), "desktop": ("桌面端", "Desktop"), "windows": ("Windows", "Windows"),
             "linux": ("Linux", "Linux"), "macos": ("macOS", "macOS"), "android": ("安卓", "Android"),
             "ipad": ("iPad", "iPad")}


def previous_bullets(previous):
    """Index historical bullets by language, keeping their device and section."""
    groups = ({}, {})
    language, section, platform = None, "updates", "general"
    sections = {s: key for key, labels in SECTIONS.items() for s in labels}
    platforms = {s: key for key, labels in PLATFORMS.items() for s in labels}
    for raw in ((previous or {}).get("body") or "").splitlines():
        line = raw.strip()
        if line.startswith("#"):
            heading = line.lstrip("#").strip()
            if heading in {"安装说明 · Installation", "验证下载来源 · Verify downloads"}:
                break
            if heading in sections:
                section, platform = sections[heading], "general"
            else:
                language = {"简体中文": 0, "English": 1}.get(heading)
                section, platform = "updates", platforms.get(heading, "general")
        elif line.startswith("**") and line.endswith("**"):
            platform = platforms.get(line[2:-2], "general")
        elif line.startswith("- ") and (item := line[2:].strip()):
            # Preview 1–4 listed Chinese and English together without language headings.
            group = language if language is not None else int(not re.search(r"[\u3400-\u9fff]", item))
            groups[group].setdefault(item, (section, platform))
    return groups


def format_notes(tag, changes, previous):
    a, b, c, n = parse_tag(tag)
    name = f"{a}.{b}.{c}"
    title = f"VV Remote {name}" + (f" Preview {n} · VV远程 {name} 预览版 {n}" if n else f" · VV远程 {name}")
    prior = previous_bullets(previous)
    lines = []
    for index, heading in enumerate(("## 简体中文", "## English")):
        items = {row[index].strip(): tuple(row[2:]) or ("updates", "general")
                 for row in changes if row[index].strip() not in prior[index]}
        items.update(prior[index])
        lines.extend([heading, ""])
        for section, titles in SECTIONS.items():
            if not any(pair[0] == section for pair in items.values()):
                continue
            lines.extend(["### " + titles[index], ""])
            for platform, labels in PLATFORMS.items():
                notes = [text for text, pair in items.items() if pair == (section, platform)]
                if notes:
                    lines.extend(["**" + labels[index] + "**", ""])
                    lines.extend("- " + text for text in notes)
                    lines.append("")
    if not changes and not any(prior):
        lines.append(f"[查看版本内容 · View changes](https://github.com/{REPO}/commits/{tag}/)")
    marker = "## 安装说明 · Installation\n"
    verify = (f"gh attestation verify ./{CHECKSUMS} --repo {REPO} "
              f"--signer-workflow {REPO}/.github/workflows/publish.yml "
              "--source-ref refs/heads/main --deny-self-hosted-runners")
    lines.extend([
        marker, "Windows 和安卓可覆盖安装。macOS 包采用临时签名，未经公证。iPad 安装包需自行重新签名。",
        "", "Windows and Android support in-place updates. The Mac app is ad hoc signed and has not been "
        "notarized. The iPad package requires your own signing identity.",
        "", "## 验证下载来源 · Verify downloads", "",
        f"在下载目录运行以下 GitHub CLI 命令，验证 `{CHECKSUMS}` 的来源。将文件名换成安装包名称，即可直接验证安装包。",
        "", f"Run this GitHub CLI command in your download folder to verify the origin of `{CHECKSUMS}`. "
        f"To verify an installer directly, replace `{CHECKSUMS}` with the installer’s file name.",
        "", "```sh", verify, "```",
    ])
    result = "\n".join(lines).strip()
    require(len(result.encode()) < 120_000 and len(result) <= 100_000, "Release notes too long")
    return title, result


def find_previous(tag, releases):
    a, b, c, n = parse_tag(tag)
    matches = []
    for release in releases:
        name = release.get("tag_name") or ""
        if name == tag or release.get("draft") or not TAG.fullmatch(name):
            continue
        x, y, z, old = parse_tag(name)
        if old is None:
            require((x, y, z) < (a, b, c), "An equal or newer stable version is already public")
        elif release.get("prerelease"):
            if n:
                require((x, y, z, old) < (a, b, c, n), "Cannot supersede a newer preview")
            if (x, y, z) == (a, b, c):
                matches.append((old, release))
    return max(matches, key=lambda pair: pair[0])[1] if matches else None


def existing_set(plan, live):
    """Audit an already published subset, e.g. a Windows and Android preview.
    Only the explicit read-only path may accept a partial platform list."""
    tag = plan["tag"]
    uploaded = {a["name"]: a for a in live["assets"] if a["name"] != CHECKSUMS}
    selected = []
    for artifact in plan["artifacts"]:
        keys = [k for k in artifact["outputs"] if f"VVRemote-{tag}-{ASSETS[k][1]}" in uploaded]
        if keys:
            selected.append(dict(artifact, outputs=keys))
    require(selected and sum(len(a["outputs"]) for a in selected) == len(uploaded), "Unknown public package")
    return dict(plan, artifacts=selected, published_packages=uploaded,
                title=live["name"], body=live.get("body") or "")


def generate_plan(tag, required_sha, dry_run=False, source=None):
    version = parse_tag(tag)
    defer = os.getenv("DEFER_APPLE") == "true"
    require(not defer or (version[3] and not source), "Deferral requires a manual preview run")
    sha = verified_target(tag)
    if required_sha:
        require(sha == required_sha, "Tag no longer points at the original build")
    releases = list(all_pages("/releases"))
    exists = next((r for r in releases if r["tag_name"] == tag), None)
    public = exists and not exists["draft"]
    pending = public and not defer and version[3] and exists["prerelease"] and (
        exists.get("body") or "").replace("\r\n", "\n").startswith(PREVIEW_WAIT)
    if public and not dry_run and not pending:
        print(f"{tag} is already published. Leaving it untouched.")
        return None
    runs = tag_runs(tag, sha, source)
    builds = build_set(runs, tag, sha, defer_apple=defer)
    if not builds:
        print(f"{tag} is waiting for the required platform builds at {sha}.")
        return None
    if source:
        require(any(f"{b['run']}.{b['attempt']}" == source for b in builds.values()),
                "Source build was superseded")
    plan = {"tag": tag, "sha": sha, "preview": bool(version[3]), "builds": builds,
            "artifacts": archives(builds, tag, sha)}
    if dry_run and public:
        return existing_set(plan, exists)
    prior = find_previous(tag, releases)
    # The previous public preview may now be a draft. Keep the cumulative
    # notes from this exact release, and remove only our pending notice.
    title, body = notes_for(tag, sha, exists if pending else prior)
    if pending:
        require(exists["target_commitish"] == sha and exists["name"] == title
                and exists["body"].replace("\r\n", "\n") == deferred_body(body),
                "Deferred preview no longer matches its signed build")
        return dict(plan, title=title, body=body,
                    completion={"id": exists["id"], "body": deferred_body(body)})
    if defer:
        return dict(plan, defer_apple=True, title=title, body=deferred_body(body))
    return dict(plan, title=title, body=body)


def approved(reviews):
    return any(review.get("state", "").lower() == "approved" and
               any(env.get("name") == ENVIRONMENT for env in review.get("environments", []))
               for review in reviews)


def fingerprint(plan):
    return hashlib.sha256(json.dumps(plan, sort_keys=True).encode()).hexdigest()


def verify_uploaded(entry, path, stamp, digest=None):
    require(entry["state"] == "uploaded" and entry["size"] == path.stat().st_size and
            entry.get("digest") == "sha256:" + (digest or file_hash(path)) and
            (stamp is None or entry.get("label") == f"{path.name} (build {stamp})"),
            f"Unexpected upload or updater label: {path.name}")


def publish(plan, root, files):
    tag = plan["tag"]
    require(files == release_files(plan), "Publishing requires a complete platform set")
    hashes = verify_provenance(root, files)
    entries = list(all_pages("/releases"))
    find_previous(tag, entries)
    release = next((r for r in entries if r["tag_name"] == tag), None)
    if "completion" in plan:
        import sys
        from preview_completion import complete
        require(release is not None, "Original preview was removed")
        return complete(sys.modules[__name__], plan, root, files, hashes, release)
    if release is None:
        release = api("/releases", {"tag_name": tag, "target_commitish": plan["sha"],
                                    "name": plan["title"], "body": plan["body"],
                                    "draft": True, "prerelease": plan["preview"]}, "POST")
    path = "/releases/" + str(release["id"])

    def read_draft():
        live = api(path)
        require(live["draft"] and live["tag_name"] == tag and live["target_commitish"] == plan["sha"]
                and live["prerelease"] == plan["preview"] and live["name"] == plan["title"]
                and live["body"].replace("\r", "") == plan["body"], "Refusing to modify an unrelated draft")
        assets = {a["name"]: a for a in live["assets"]}
        require(assets.keys() <= files.keys() and len(assets) == len(live["assets"]), "Unexpected files in draft")
        for name, entry in assets.items():
            verify_uploaded(entry, root/name, files[name], hashes[name])
        return assets

    present = read_draft()
    for name, stamp in files.items():
        if name not in present:
            upload = str(root / name) + (f"#{name} (build {stamp})" if stamp else "")
            gh("release", "upload", tag, upload, "--repo", REPO)
    require(read_draft().keys() == files.keys(), "Incomplete draft")
    require(verified_target(tag) == plan["sha"], "Tag moved before publishing")
    result = api(path, {"draft": False, "prerelease": plan["preview"],
                        "make_latest": "false" if plan["preview"] else "true"}, "PATCH")
    require(not result["draft"] and result["prerelease"] == plan["preview"], "Unexpected release state")
    print("Published", result["html_url"])


def output(**values):
    if os.getenv("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as handle:
            for key, value in values.items():
                print(f"{key}={value}", file=handle)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["plan", "verify", "prepare", "publish"])
    args = parser.parse_args()
    require(os.environ.get("GITHUB_REPOSITORY") == REPO, "Unexpected repository")
    require(os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
            os.environ.get("GITHUB_REF") == "refs/heads/main", "Publisher must run on main")
    require(args.action == "verify" or os.environ.get("DRY_RUN") == "false",
            "Publishing requires explicitly disabling dry run")
    tag = os.environ["RELEASE_TAG"]
    source = os.getenv("SOURCE_RUN")
    if args.action == "plan" and os.environ.get("GITHUB_ACTOR") == "github-actions[bot]":
        require(source, "Build notification requires a source run")
    plan = generate_plan(tag, os.environ.get("SOURCE_SHA"), args.action == "verify", source)
    if not plan:
        require(args.action == "plan" and source, "No publishable tag build")
        return
    digest = fingerprint(plan)
    print(tag, plan["sha"], digest)
    if args.action == "plan":
        output(ready="true", channel="preview" if plan["preview"] else "stable",
               digest=digest, target=plan["sha"])
        if os.getenv("GITHUB_STEP_SUMMARY"):
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf8") as f:
                print(f"## {tag} · {plan['sha']}\n", file=f)
                for platform, run in plan["builds"].items():
                    print(f"- [{platform} {build_number(run['number'])}](https://github.com/{REPO}/actions/runs/{run['run']})", file=f)
                print("\n" + plan["body"], file=f)
        return
    if args.action in ("prepare", "publish"):
        require(digest == os.environ["PLAN_DIGEST"], "Build set changed. Review a new plan.")
        if not plan["preview"]:
            require(approved(api(f"/actions/runs/{int(os.environ['GITHUB_RUN_ID'])}/approvals")),
                    "A human must approve the stable-release deployment")
        if args.action == "prepare":
            prepare(plan)
        else:
            publish(plan, Path(os.environ["RELEASE_DIR"]), release_files(plan))
        return
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        files = download(plan, root)
        for name, entry in plan.get("published_packages", {}).items():
            verify_uploaded(entry, root/name, files[name])
        print("Dry run. No release was created.")
        print((root/CHECKSUMS).read_text())


if __name__ == "__main__":
    main()
