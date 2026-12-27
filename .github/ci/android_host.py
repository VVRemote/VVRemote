"""Run the whole JNI test suite and locate the non-test cdylib built for doctests."""

import json
import shutil
import subprocess
import sys
from pathlib import Path


LIBRARY = "libeasytier_android_jni.so"


def regular_library(event):
    if event.get("reason") != "compiler-artifact" or event["profile"]["test"]:
        return None
    target = event["target"]
    if target["name"] != "easytier_android_jni" or "cdylib" not in target["crate_types"]:
        return None
    return next((Path(name) for name in event["filenames"] if Path(name).name == LIBRARY), None)


def main():
    # cargo test builds both the test harness and the unmodified release library.
    # Select Cargo's exact path, never an arbitrary file in a cached target/.
    args = ["--locked", "--release", "-p", "easytier-android-jni"]
    shared = None
    with subprocess.Popen(
        ["cargo", "test", *args, "--message-format=json-render-diagnostics"],
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    ) as proc:
        for line in proc.stdout:
            try:
                event = json.loads(line)
            except ValueError:
                print(line, end="", flush=True)
                continue
            if isinstance(event, dict):
                shared = regular_library(event) or shared
        status = proc.wait()
    if status:
        sys.exit(status)

    # Cargo versions or crate settings without a normal cdylib still build it explicitly.
    if shared is None or not shared.is_file():
        subprocess.run(["cargo", "build", *args], check=True)
        shared = Path("target/release") / LIBRARY
    else:
        print("Using the release cdylib from cargo test", shared)
    dest = Path(__file__).resolve().parents[2] / "_jni/host-jni"
    dest.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(shared, dest / LIBRARY)


if __name__ == "__main__":
    main()
