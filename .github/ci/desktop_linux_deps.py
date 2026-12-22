"""Generate package dependencies from the two tested Linux sidecars."""
import argparse
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
PROGRAMS = ("vv-host-daemon", "vv-stage-worker")


def required_sonames(binaries):
    names = set()
    for binary in binaries:
        dynamic = subprocess.check_output(["readelf", "-dW", binary], text=True)
        names.update(re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", dynamic))
    for prefix in ("libavcodec.so.", "libavutil.so.", "libswscale.so.", "libSDL2-2.0.so.",
                   "libX11.so.", "libXtst.so.", "libpulse.so.", "libpng"):
        if not any(name.startswith(prefix) for name in names):
            raise RuntimeError(f"Linux release missing runtime dependency {prefix}")
    return names


def debian_dependencies(binaries):
    # Ask dpkg for the package names and minimum symbol versions of this build.
    # Hardcoding FFmpeg SONAMEs would break when the runner's distribution changes.
    with TemporaryDirectory() as folder:
        control = Path(folder) / "debian/control"
        control.parent.mkdir()
        control.write_text(
            "Source: vv-remote\n\nPackage: vv-remote\nArchitecture: any\n"
            "Description: VV Remote desktop host and player\n", encoding="utf8")
        result = subprocess.check_output(
            ["dpkg-shlibdeps", "-O", *map(str, binaries)], cwd=folder, text=True)
    dependencies = next(line.removeprefix("shlibs:Depends=") for line in result.splitlines()
                        if line.startswith("shlibs:Depends="))
    parsed = [name.strip() for name in dependencies.split(",") if name.strip()]
    for family in ("libavcodec", "libavutil", "libswscale", "libsdl2", "libpulse", "libpng"):
        if not any(name.startswith(family) for name in parsed):
            raise RuntimeError(f"dpkg cannot resolve {family}")
    return parsed


def build_config(binaries):
    # The native file dialogs invoke zenity. Tauri appends its own tray and
    # WebKit dependencies when merging this configuration.
    rpm = sorted(f"{name}()(64bit)" for name in required_sonames(binaries))
    deb = debian_dependencies(binaries)
    return {
        "build": {"beforeBuildCommand": ""},
        "bundle": {"linux": {"deb": {"depends": [*deb, "zenity"]},
                             "rpm": {"depends": [*rpm, "zenity"]}}},
    }


def verify(config, bundle):
    deb, = (bundle / "deb").glob("*.deb")
    rpm, = (bundle / "rpm").glob("*.rpm")
    actual_deb = subprocess.check_output(["dpkg-deb", "-f", deb, "Depends"], text=True)
    actual_rpm = subprocess.check_output(["rpm", "-qp", "--requires", rpm], text=True)
    linux = config["bundle"]["linux"]
    for fmt, actual in (("deb", actual_deb), ("rpm", actual_rpm)):
        declared = actual.replace(", ", "\n").splitlines()
        missing = sorted(set(linux[fmt]["depends"]).difference(declared))
        if missing or "webkit2gtk" not in actual:
            raise RuntimeError(f"Incomplete {fmt} dependencies {missing}")
        print(f"Verified {len(declared)} {fmt} runtime dependencies")
    subprocess.run(["apt-get", "-s", "install", str(deb.resolve())], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("config", type=Path)
    parser.add_argument("--verify", type=Path, metavar="BUNDLE_DIR")
    args = parser.parse_args()
    if args.verify:
        verify(json.loads(args.config.read_text(encoding="utf8")), args.verify)
    else:
        programs = [ROOT / "_native" / name for name in PROGRAMS]
        artwork = (ROOT / "desktop/src-tauri/icons/interface.png").read_bytes()
        if artwork not in programs[1].read_bytes():
            raise RuntimeError("Missing transparent Linux player icon")
        args.config.write_text(json.dumps(build_config(programs)), encoding="utf8")
