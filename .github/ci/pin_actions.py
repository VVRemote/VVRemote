"""Check or pin GitHub Actions offline, preserving comments and workflow formatting.

Run python3 -B .github/ci/pin_actions.py --write after reviewing a new release.
Use --check in CI. Both commands reject unreviewed refs before changing files.
"""
import argparse
from pathlib import Path
import re
import sys
from typing import NamedTuple


GITHUB = Path(__file__).resolve().parents[1]

# Compare the release and major tags at https://github.com/OWNER/REPO.git with
# git ls-remote <url> "refs/tags/vN*" (use refs/heads/stable for rust-toolchain).
# Use the peeled ^{} commit for annotated tags. Compare the SHA in the runner's
# "Download action repository" log when available, e.g. VVRemote/VVRemote 7f029d7.
PINS = {
    ("actions/attest", "v4"): ("v4.2.2", "1e69f48acb82d1966a394da916b4c1698aa569d6"),
    ("actions/attest-build-provenance", "v4"): ("v4.2.2", "4d101475d8b20a2381f78447822ac1eab6504dd8"),
    ("actions/cache", "v4"): ("v4.3.0", "0057852bfaa89a56745cba8c7296529d2fc39830"),
    ("actions/cache", "v5"): ("v5.1.0", "caa296126883cff596d87d8935842f9db880ef25"),
    ("actions/cache", "v6"): ("v6.1.0", "55cc8345863c7cc4c66a329aec7e433d2d1c52a9"),
    ("actions/checkout", "v4"): ("v4.4.0", "11d5960a326750d5838078e36cf38b85af677262"),
    ("actions/checkout", "v6"): ("v6.1.0", "d23441a48e516b6c34aea4fa41551a30e30af803"),
    ("actions/checkout", "v7"): ("v7.0.1", "3d3c42e5aac5ba805825da76410c181273ba90b1"),
    ("actions/download-artifact", "v8"): ("v8.0.2", "9000827ccba6bdab643e8b6fd33ac0654aef8333"),
    ("actions/github-script", "v9"): ("v9.0.0", "3a2844b7e9c422d3c10d287c895573f7108da1b3"),
    ("actions/setup-java", "v5"): ("v5.7.0", "b6effb05e454b25005698d916606bdc6ffcbf961"),
    ("actions/setup-java", "v6"): ("v6.3.0", "d1374f8ac74474200d16ef8ecee22c7ae7a51880"),
    ("actions/setup-node", "v6"): ("v6.5.0", "249970729cb0ef3589644e2896645e5dc5ba9c38"),
    ("actions/setup-node", "v7"): ("v7.2.0", "8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce"),
    ("actions/setup-python", "v6"): ("v6.3.0", "ece7cb06caefa5fff74198d8649806c4678c61a1"),
    ("actions/setup-python", "v7"): ("v7.1.0", "6d4fd22b20465ccc0f7354476588e8df7c9ca0e0"),
    ("actions/upload-artifact", "v4"): ("v4.6.2", "ea165f8d65b6e75b540449e92b4886f43607fa02"),
    ("actions/upload-artifact", "v7"): ("v7.0.2", "cf430e030ddbb5b0abf93d22962f4752f3646cd9"),
    ("dtolnay/rust-toolchain", "stable"): ("stable", "e3de266d830a87de7ef0d2a8fd0427848d6e58f1"),
    ("gradle/actions/setup-gradle", "v5"): ("v5.0.2", "0723195856401067f7a2779048b490ace7a47d7c"),
    ("gradle/actions/setup-gradle", "v6"): ("v6.5.0", "e8fca55a592a1b6a1217db26eec54c8faaf5aceb"),
    ("Swatinem/rust-cache", "v2"): ("v2.9.3", "d1527c8f67ef9af357290475d4af4b0fab8f12e0"),
    ("taiki-e/install-action", "v2"): ("v2.91.11", "b36b4e6350e00acc48a8ae693c5e5a637a0b4786"),
}


def resolve(target):
    name, _, ref = target.partition("@")
    action = "actions/cache" if name in ("actions/cache/restore", "actions/cache/save") else name
    for (path, alias), (release, sha) in PINS.items():
        if action == path and ref in (alias, release, sha) and re.fullmatch("[0-9a-f]{40}", sha):
            return name + "@" + sha, release
    raise ValueError(f"unreviewed action or ref {target!r} (update PINS after checking upstream)")


# Limit edits to block-mapping keys. A shell script or multiline input can itself
# contain YAML and must never be rewritten as a workflow step.
KEY = re.compile(r"""^( *(?:- +)?)([\w-]+|'[\w-]+'|"[\w-]+")[ \t]*:[ \t]*(.*)$""")
VALUE = re.compile(r"""(['"]?)([\w./@-]+)\1(?:[ \t]+(?:#.*)?)?""")


class Field(NamedTuple):
    line: int
    column: int
    item: bool
    key: str
    value: str


def fields(lines):
    block = None
    for index, raw in enumerate(lines):
        line = raw.removeprefix("\ufeff").rstrip("\r\n")
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if block is not None and len(line) - len(line.lstrip()) > block:
            continue
        block = None
        match = KEY.match(line)
        if not match or match[3].startswith(("{", "[")):
            if re.search(r"""[{,]\s*['"]?uses['"]?\s*:""", line):
                raise ValueError(f"line {index + 1} requires a block-style uses key")
        if not match:
            continue
        prefix, key, value = match.groups()
        if re.match(r"^(?:&\S+\s+)?[|>]", value):
            block = len(prefix)
        yield Field(index, len(prefix), "-" in prefix, key.strip("'\""), value)


def rust_inputs(lines, keys, position):
    """Insert the stable input only in the step containing the Rust action."""
    action = keys[position]
    start = position
    while start and not (keys[start].item and keys[start].column == action.column):
        if keys[start - 1].column < action.column:
            break
        start -= 1
    end = position + 1
    while end < len(keys) and keys[end].column >= action.column:
        if keys[end].item and keys[end].column == action.column:
            break
        end += 1
    step = keys[start:end]
    inputs = [f for f in step if f.column == action.column and f.key == "with"]
    indent = " " * action.column
    if not inputs:
        after = action
        additions = [indent + "with:", indent + "  toolchain: stable"]
    else:
        after = inputs[0]
        if len(inputs) != 1 or (after.value and not after.value.startswith("#")):
            raise ValueError("Rust action requires a single block-style with mapping")
        values = []
        for field in step[step.index(after) + 1:]:
            if field.column <= after.column:
                break
            values.append(field)
        existing = [f for f in values if f.key == "toolchain"]
        if existing:
            match = VALUE.fullmatch(existing[0].value)
            if len(existing) != 1 or not match or match[2] != "stable":
                raise ValueError("conflicting Rust toolchain input")
            return
        column = values[0].column if values else after.column + 2
        additions = [" " * column + "toolchain: stable"]
    original = lines[after.line]
    style = original if original.endswith("\n") else lines[0]
    newline = "\r\n" if style.endswith("\r\n") else "\n"
    suffix = newline if original.endswith("\n") else ""
    lines[after.line] = newline.join([original.rstrip("\r\n"), *additions]) + suffix


def pin(source):
    lines = source.splitlines(keepends=True)
    keys = list(fields(lines))
    for position, key in enumerate(keys):
        if key.key != "uses":
            continue
        match = VALUE.fullmatch(key.value)
        if not match:
            raise ValueError(f"line {key.line + 1} requires a literal uses reference")
        target = match[2]
        if target.startswith("./"):
            continue
        pinned, release = resolve(target)
        if target != pinned:
            original = lines[key.line]
            text = original.rstrip("\r\n")
            label = "" if "#" in key.value else " # " + release
            lines[key.line] = text.replace(target, pinned, 1) + label + original[len(text):]
        if target.startswith("dtolnay/rust-toolchain@"):
            rust_inputs(lines, keys, position)
    return "".join(lines)


def run(github, write=False):
    changes = {}
    errors = []
    for path in sorted(github.rglob("*")):
        if path.suffix.lower() not in (".yml", ".yaml"):
            continue
        try:
            if path.is_symlink() or not path.resolve().is_relative_to(github):
                raise ValueError("expected a regular file under .github")
            original = path.read_bytes()
            updated = pin(original.decode("utf-8")).encode("utf-8")
            if updated != original:
                changes[path] = updated
        except (OSError, ValueError) as exc:
            errors.append(f"{path.relative_to(github.parent)}: {exc}")
    if errors:
        print(*errors, sep="\n", file=sys.stderr)
        return 2
    for path, updated in changes.items():
        if write:
            path.write_bytes(updated)
        print("Updated" if write else "Needs pinning", path.relative_to(github.parent))
    if changes and not write:
        print("Run python3 -B .github/ci/pin_actions.py --write", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="report missing or unreviewed action pins")
    mode.add_argument("--write", action="store_true", help="pin reviewed action versions in place")
    sys.exit(run(GITHUB, write=parser.parse_args().write))
