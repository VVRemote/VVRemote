"""Generate package dependencies from the two tested Linux sidecars."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
PROGRAMS = ("vv-host-daemon", "vv-stage-worker")


def required_sonames(binaries):
    names = set()
    for binary in binaries:
        dynamic = subprocess.check_output(["readelf", "-dW", binary], text=True)
        names.update(re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", dynamic))
    if any(re.match(r"lib(avcodec|avformat|avutil|swscale|swresample|x264|x265|dav1d|SvtAv1Enc|opus)\.so", n)
           for n in names):
        raise RuntimeError(f"Unexpected dynamic media dependency: {sorted(names)}")
    for prefix in ("libSDL2-2.0.so.",
                   "libX11.so.", "libXtst.so.", "libpulse.so.", "libpng"):
        if not any(name.startswith(prefix) for name in names):
            raise RuntimeError(f"Linux release missing runtime dependency {prefix}")
    return names


def debian_dependencies(binaries):
    # Ask dpkg for the package names and minimum symbol versions of this build.
    # Never reintroduce the distro's versioned FFmpeg packages.
    with TemporaryDirectory() as folder:
        control = Path(folder) / "debian/control"
        control.parent.mkdir()
        control.write_text(
            "Source: vv-remote\n\nPackage: vv-remote\nArchitecture: any\n"
            "Description: VV Remote desktop host and player\n", encoding="utf8")
        # Analyze the tested files inside a Debian package build tree. Keep
        # the originals intact for Tauri and verify package metadata below.
        tree = Path("debian/vv-remote")
        (Path(folder) / tree / "DEBIAN").mkdir(parents=True)
        bindir = tree / "usr/bin"
        (Path(folder) / bindir).mkdir(parents=True)
        staged = []
        for binary in binaries:
            target = bindir / binary.name
            try:
                os.link(binary, Path(folder) / target)
            except OSError:
                shutil.copy2(binary, Path(folder) / target)
            staged.append(str(target))
        result = subprocess.check_output(
            ["dpkg-shlibdeps", "-O", *staged], cwd=folder, text=True)
    dependencies = next(line.removeprefix("shlibs:Depends=") for line in result.splitlines()
                        if line.startswith("shlibs:Depends="))
    parsed = [name.strip() for name in dependencies.split(",") if name.strip()]
    for family in ("libc6 ", "libsdl2", "libpulse", "libpng"):
        if not any(name.startswith(family) for name in parsed):
            raise RuntimeError(f"dpkg cannot resolve {family}")
    return parsed


def build_config(binaries):
    # File selection uses the same GTK runtime as the workbench. Tauri appends tray and
    # WebKit dependencies when merging this configuration.
    rpm = sorted(f"{name}()(64bit)" for name in required_sonames(binaries))
    deb = debian_dependencies(binaries)
    return {
        "build": {"beforeBuildCommand": ""},
        "bundle": {
            "resources": {"../../_native/FFmpeg-licenses.txt": "licenses/FFmpeg-licenses.txt"},
            "linux": {
                "deb": {"depends": [*deb, "xdg-utils"]},
                "rpm": {"depends": [*rpm, "xdg-utils"], "release": os.environ.get("VV_BUILD_NUMBER", "1")},
            },
        },
    }


def verify(config, bundle):
    deb, = (bundle / "deb").glob("*.deb")
    rpm, = (bundle / "rpm").glob("*.rpm")
    version = os.environ.get("VV_PRODUCT_VERSION")
    stamp = os.environ.get("VV_BUILD_NUMBER")
    if version and stamp:
        expected = f"{version}-{stamp}"
        built = subprocess.check_output(["dpkg-deb", "-f", deb, "Version"], text=True).strip()
        if built == version:
            with TemporaryDirectory() as folder:
                root = Path(folder) / "deb"
                subprocess.run(["dpkg-deb", "--raw-extract", deb, root], check=True)
                control = root / "DEBIAN/control"
                text = control.read_text(encoding="utf8")
                text, replaced = re.subn(r"^Version: .*", f"Version: {expected}", text, flags=re.MULTILINE)
                if replaced != 1:
                    raise RuntimeError("Debian version field missing or ambiguous")
                control.write_text(text, encoding="utf8")
                subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "-z4",
                                "--build", root, deb], check=True)
        for check in (["dpkg-deb", "-f", deb, "Version"], ["rpm", "-qp", "--qf", "%{VERSION}-%{RELEASE}", rpm]):
            value = subprocess.check_output(check, text=True).strip()
            if value != expected:
                raise RuntimeError(f"Package version mismatch {value} vs {expected}")
        print(f"Both Linux packages use version {expected}")
    actual_deb = subprocess.check_output(["dpkg-deb", "-f", deb, "Depends"], text=True)
    actual_rpm = subprocess.check_output(["rpm", "-qp", "--requires", rpm], text=True)
    linux = config["bundle"]["linux"]
    for fmt, actual in (("deb", actual_deb), ("rpm", actual_rpm)):
        declared = actual.replace(", ", "\n").splitlines()
        missing = sorted(set(linux[fmt]["depends"]).difference(declared))
        if re.search(r"lib(avcodec|avformat|avutil|swscale|swresample|x264|x265|dav1d)", actual):
            raise RuntimeError(f"Unexpected {fmt} codec dependency: {actual}")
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
