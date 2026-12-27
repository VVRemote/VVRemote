"""Check tracked content without printing matches, source lines or Git errors."""

import json
from pathlib import Path
import re
import subprocess


TOKEN = re.compile(rb"github_pat_[A-Za-z0-9_]{20,}|gh[pousr]_[A-Za-z0-9_]{20,}")


def safe_path(path: bytes) -> str:
    name = TOKEN.sub(b"[redacted]", path).decode("utf-8", errors="replace")
    return json.dumps(name, ensure_ascii=False)


def check_tokens(root: Path, *, staged: bool) -> None:
    # git grep only reads tracked paths. -a also checks binary blobs, while
    # -lz returns NUL-separated names only, even for unconventional paths.
    command = [
        "git", "-c", "grep.fallbackToNoIndex=false", "grep",
        "--no-color", "--no-textconv", "--no-recurse-submodules",
        "--threads=2", "-a", "-lz", "-E", "-e", TOKEN.pattern.decode("ascii"),
    ]
    if staged:
        command.append("--cached")
    result = subprocess.run([*command, "--"], cwd=root, capture_output=True)
    if result.returncode == 1 and not result.stderr:
        return
    if result.returncode != 0:
        raise SystemExit("Could not check tracked Git files for tokens")
    paths = (safe_path(path) for path in result.stdout.split(b"\0") if path)
    raise SystemExit("Possible GitHub token in tracked content\n" + "\n".join(paths))
