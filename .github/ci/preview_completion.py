"""Resume the Apple part of one previously approved, deferred preview."""

import hashlib
from pathlib import Path
import tempfile

NEXT = "SHA256SUMS-apple-next.txt"
BEFORE = "SHA256SUMS-before-apple.txt"


def _manifest(names, hashes):
    return "".join(f"{hashes[name]}  {name}\n" for name in sorted(names)).encode("ascii")


def _steps(original, apple, sums):
    # Each step starts with an exact asset set. A retry can recognize that
    # set after any failed response, including between the two manifest moves.
    expected = {name: name for name in original}
    expected[sums] = BEFORE
    staged = [(name + ".pending", name) for name in apple]
    for temporary, name in [*staged, (NEXT, sums)]:
        yield expected.copy(), ("upload", name, temporary)
        expected[temporary] = name
    for old, new in [*staged, (sums, BEFORE), (NEXT, sums)]:
        yield expected.copy(), ("rename", old, new)
        expected[new] = expected.pop(old)
    yield expected.copy(), ("delete", BEFORE, None)
    del expected[BEFORE]
    yield expected, ("finish", None, None)


def complete(r, plan, root, files, hashes, live):
    """Called only after release.py verifies the full build set and provenance."""
    tag, sha, sums = plan["tag"], plan["sha"], r.CHECKSUMS
    prior = plan.get("completion") or {}
    rid = prior.get("id")
    r.require(plan.get("preview") is True and r.parse_tag(tag)[3] and not plan.get("defer_apple")
              and type(rid) is int and rid > 0 and prior.get("body") == r.deferred_body(plan["body"])
              and prior["body"] != plan["body"], "Expected a deferred preview")
    r.require(files == r.release_files(plan) and len(files) == 7 and hashes.keys() == files.keys(),
              "Completion requires all six verified packages and checksums")
    apple = sorted(f"VVRemote-{tag}-{suffix}" for source, suffix in r.ASSETS.values() if source == "apple")
    original = files.keys() - {*apple, sums}
    r.require(len(apple) == 2 and len(original) == 4, "Unexpected preview platforms")
    old = _manifest(original, hashes)
    full = _manifest(files.keys() - {sums}, hashes)
    r.require((root/sums).read_bytes() == full and hashlib.sha256(full).hexdigest() == hashes[sums],
              "Incorrect complete checksum manifest")
    path = f"/releases/{rid}"
    pinned = {}

    def inspect(release):
        body = (release.get("body") or "").replace("\r\n", "\n")
        r.require(release.get("id") == rid and release.get("tag_name") == tag
                  and release.get("target_commitish") == sha and release.get("name") == plan["title"]
                  and release.get("draft") is False and release.get("prerelease") is True
                  and not release.get("immutable") and body in (prior["body"], plan["body"]),
                  "Refusing to edit an unrelated or immutable release")
        assets = {a["name"]: a for a in release["assets"]}
        ids = [a.get("id") for a in assets.values()]
        r.require(all(type(i) is int and i > 0 for i in ids)
                  and len(set(ids)) == len(assets) == len(release["assets"]), "Ambiguous preview assets")
        for expected, action in _steps(original, apple, sums):
            operation, _, target = action
            if assets.keys() != expected.keys():
                # A failed upload can leave an empty starter. Remove only
                # the next reserved staging name, never an installer.
                if operation != "upload" or assets.keys() != expected.keys() | {target}:
                    continue
                entry = assets[target]
                if entry["state"] != "starter":
                    continue
                r.require(entry.get("size") == 0 and not entry.get("digest"), "Invalid upload placeholder")
                action = ("delete", target, None)
            for name, source in expected.items():
                entry = assets[name]
                if source in original:
                    r.require(pinned.setdefault(name, entry["id"]) == entry["id"], "Original download ID changed")
                if source in (BEFORE, sums):
                    data = old if source == BEFORE else full
                    r.require(entry["state"] == "uploaded" and not entry.get("label")
                              and entry["size"] == len(data)
                              and entry.get("digest") == "sha256:" + hashlib.sha256(data).hexdigest(),
                              "Unexpected published checksums")
                else:
                    r.verify_uploaded(entry, root/source, files[source], hashes[source])
            if body == plan["body"]:
                r.require(operation == "finish", "Unmarked partial preview")
                return assets, None
            return assets, action
        raise ValueError("Unexpected preview assets or staging order")

    inspect(live)
    r.require(r.verified_target(tag) == sha, "Signed preview tag changed")
    steps = set()
    while True:
        assets, action = inspect(r.api(path))
        if action is None:
            print("Verified complete preview", tag)
            return
        r.require(action not in steps, "No progress completing preview")
        steps.add(action)
        operation, name, target = action
        if operation == "upload":
            with tempfile.TemporaryDirectory(dir=root.parent) as tmp:
                staged = Path(tmp)/target
                staged.hardlink_to(root/name)
                label = f"#{name} (build {files[name]})" if files[name] else ""
                r.gh("release", "upload", tag, str(staged) + label, "--repo", r.REPO)
        elif operation == "finish":
            r.require(r.verified_target(tag) == sha, "Signed preview tag changed")
            r.api(path, {"body": plan["body"], "make_latest": "false"}, "PATCH")
        else:
            asset = f"/releases/assets/{assets[name]['id']}"
            if operation == "rename":
                if target == apple[0]:
                    r.require(r.verified_target(tag) == sha, "Signed preview tag changed")
                fields = {"name": target}
                if target in apple:
                    fields["label"] = assets[name]["label"]
                r.api(asset, fields, "PATCH")
            else:
                r.api(asset, method="DELETE")
