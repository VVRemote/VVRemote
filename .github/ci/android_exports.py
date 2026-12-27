"""Require the current Java API on every JNI target, including cache hits."""

from pathlib import Path
import re
import sys

root = Path(__file__).resolve().parents[2]
source = root / "mobile/moonlight-android/app/src/main/java/com/limelight/vibe/VibeQuicNativeBridge.java"
names = set(re.findall(r"\bnative\s+\S+\s+(native\w+)\s*\(", source.read_text(encoding="utf-8")))
required = {"nativeDisplayScale", "nativeWaitVideo", "nativePerformancePlan", "nativePatchPresented"}
if not required <= names:
    raise SystemExit(f"Missing required JNI declarations {sorted(required - names)}")
prefix = "Java_com_limelight_vibe_VibeQuicNativeBridge_"
exported = set()
for line in Path(sys.argv[1]).read_text(encoding="utf-8").splitlines():
    cols = line.split()
    if len(cols) >= 8 and cols[3] == "FUNC" and cols[4] == "GLOBAL" and cols[6] != "UND":
        exported.add(cols[7])
actual = {name[len(prefix):] for name in exported if name.startswith(prefix)}
if actual != names:
    raise SystemExit(f"JNI mismatch: missing {sorted(names - actual)}, stale {sorted(actual - names)}")
print(f"Validated all {len(names)} VSP JNI exports")
