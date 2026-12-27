"""Warm Robolectric's Maven cache for API 28, 33 and 34, checking restored files too."""

import hashlib
import shutil
from http.client import HTTPException
from pathlib import Path
from urllib.request import urlopen

MODULE = "org/robolectric/android-all-instrumented"
REPOSITORIES = (
    "https://repo.maven.apache.org/maven2",
    "https://maven-central.storage-download.googleapis.com/maven2",
)


def verified(path, expected):
    if not path.is_file():
        return False
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha512").hexdigest() == expected


def prepare(root, relative, expected):
    dest = root / relative
    dest.parent.mkdir(parents=True, exist_ok=True)
    if not verified(dest, expected):
        part = dest.with_name(dest.name + ".part")
        for repo in REPOSITORIES:
            try:
                with urlopen(f"{repo}/{MODULE}/{relative}", timeout=45) as response, part.open("wb") as out:
                    shutil.copyfileobj(response, out)
                if not verified(part, expected):
                    raise ValueError("SHA-512 mismatch")
                part.replace(dest)
                break
            except (HTTPException, ValueError, OSError) as exc:
                print(f"{repo}: {dest.name}: {exc}", flush=True)
            finally:
                part.unlink(missing_ok=True)
        else:
            raise RuntimeError(f"No verified copy of {relative}")
    checksum = dest.with_name(dest.name + ".sha512")
    if not checksum.exists() or checksum.read_bytes() != expected.encode("ascii"):
        checksum.write_text(expected, encoding="ascii")
    print(f"Verified {dest.name}", flush=True)


if __name__ == "__main__":
    cache = Path.home() / ".m2/repository" / MODULE
    for line in Path(__file__).with_suffix(".sha512").read_text(encoding="ascii").splitlines():
        digest, name = line.split()
        prepare(cache, name, digest)
