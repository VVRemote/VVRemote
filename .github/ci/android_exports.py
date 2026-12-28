"""Check VVRemote's two JNI bridges on every target, including cache hits."""
from pathlib import Path
import re
import sys

root = Path(__file__).resolve().parents[2]
JAVA = root / "mobile/moonlight-android/app/src/main/java"
BRIDGES = {
    "com.limelight.vibe.VibeQuicNativeBridge": {
        "nativeDisplayScale", "nativeWaitVideo", "nativePerformancePlan", "nativePatchPresented",
    },
    "com.easytier.jni.EasyTierJNI": {
        "startPeerPipeJson", "retainNetworkInstance", "refreshNetworkRoutes", "collectNetworkInfos",
    },
}
NATIVE = re.compile(r"\bnative\s+\w+(?:\[\])?\s+(\w+)\s*\(")


def java_code(path):
    # An example in Javadoc or a diagnostic string must not count as a call.
    return re.sub(r'''//[^\n]*|/\*.*?\*/|""".*?"""|"(?:\\.|[^"\\])*"''' r"|'(?:\\.|[^'\\])*'",
                  " ", path.read_text(encoding="utf-8"), flags=re.S)


def app_symbols(*, check_calls=False):
    expected = set()
    if check_calls:
        production = "\n".join(java_code(p) for p in JAVA.rglob("*") if p.suffix in {".java", ".kt"})
    for bridge, required in BRIDGES.items():
        name = bridge.rsplit(".", 1)[1]
        source = java_code(JAVA / (bridge.replace(".", "/") + ".java"))
        methods = set(NATIVE.findall(source))
        if not required <= methods:
            raise SystemExit(f"Missing required {name} declarations {sorted(required - methods)}")
        if check_calls:
            local = NATIVE.sub("", source)
            used = set(re.findall(r"(?<![\w.])(\w+)\s*\(", local))
            used.update(re.findall(rf"\b{name}\s*\.\s*(\w+)\s*\(", production))
            used.update(re.findall(rf"\b{name}\s*::\s*(\w+)", production))
            if methods - used:
                raise SystemExit(f"{name} has no app caller for {sorted(methods - used)}")
        prefix = "Java_" + bridge.replace(".", "_") + "_"
        expected.update(prefix + method.replace("_", "_1") for method in methods)
    return expected


def check_elf(lines):
    exported = set()
    for line in lines:
        cols = line.split()
        if len(cols) >= 8 and cols[3] == "FUNC" and cols[4] == "GLOBAL" and cols[6] != "UND":
            if cols[7].startswith("Java_"):
                exported.add(cols[7])
    expected = app_symbols()
    if exported != expected:
        raise SystemExit(f"JNI mismatch: missing {sorted(expected - exported)}, stale {sorted(exported - expected)}")
    print(f"Validated all {len(expected)} VSP and EasyTier JNI exports")


if __name__ == "__main__":
    check_elf(Path(sys.argv[1]).read_text(encoding="utf-8").splitlines())
