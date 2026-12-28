"""Check resource IDs and format arguments before starting native builds."""

from collections import Counter
import json
from pathlib import Path
import re
from xml.etree import ElementTree

root = Path(__file__).resolve().parents[2]
resources = root / "mobile/moonlight-android/app/src/main/res"


def android(folder):
    strings = {}
    for path in sorted((resources / folder).glob("*.xml")):
        for item in ElementTree.parse(path).getroot().findall("string"):
            if item.get("translatable") == "false":
                continue
            key = item.attrib["name"]
            assert key not in strings, f"Repeated string {key} in {folder}"
            strings[key] = ("".join(item.itertext()), item.get("formatted") != "false")
    return strings


def arguments(resource):
    value, formatted = resource
    if not formatted:
        return Counter()
    fields = re.findall(r"%(?:(\d+)\$)?[-+0,(#]*\d*(?:\.\d+)?([a-zA-Z])", value.replace("%%", ""))
    return Counter((int(index) if index else i, kind) for i, (index, kind) in enumerate(fields, 1))


# Legacy translations may be partial. They must still have unique keys
# within each configuration or Android's resource merger will reject the APK.
for configuration in sorted(resources.glob("values-*")):
    if configuration.is_dir():
        android(configuration.name)

base = android("values")
simplified = {**android("values-zh"), **android("values-zh-rCN")}
for key, resource in base.items():
    assert key in simplified, f"Missing Simplified Chinese resource {key}"
    assert arguments(resource) == arguments(simplified[key]), f"Android placeholder drift in {key}"
assert not simplified.keys() - base.keys(), "Orphan translated Android resource"

FORBIDDEN_ANDROID_TERMS = (
    ("moonlight-docs", re.compile(r"moonlight-docs", re.I)),
    ("ClassicOldSong", re.compile(r"ClassicOldSong", re.I)),
    ("Apollo", re.compile(r"\bApollo\b", re.I)),
    ("Sunshine", re.compile(r"\bSunshine\b", re.I)),
    ("GameStream", re.compile(r"GameStream", re.I)),
    ("GFE", re.compile(r"(?<![a-zA-Z])GFE(?![a-zA-Z])")),
    ("GeForce Experience", re.compile(r"GeForce\s+Experience", re.I)),
    ("NVIDIA Control Panel", re.compile(r"NVIDIA\s+Control\s+Panel", re.I)),
    ("NVIDIA SHIELD", re.compile(r"NVIDIA\s+SHIELD", re.I)),
    ("Route A+", re.compile(r"Route\s*A\+", re.I)),
    ("VSP/1", re.compile(r"VSP/1", re.I)),
    ("RFC 8899", re.compile(r"RFC\s*8899", re.I)),
    ("birthday-paradox", re.compile(r"birthday[-\s]*paradox|生日悖论", re.I)),
)


def check_android_terminology():
    violations = []
    for path in sorted(resources.glob("values*/*.xml")):
        document = ElementTree.parse(path).getroot()
        if (document.text or "").strip() or any((child.tail or "").strip() for child in document):
            violations.append(f"{path.relative_to(root)}: unexpected text outside resource entries")
        if path.parent.name not in ("values", "values-zh", "values-zh-rCN", "values-zh-rTW"):
            continue
        for item in document.findall("string"):
            key = item.attrib["name"]
            text = "".join(item.itertext())
            for label, pattern in FORBIDDEN_ANDROID_TERMS:
                if pattern.search(text):
                    violations.append(f"{path.relative_to(root)}:{key} contains forbidden term '{label}'")

    scan_files = [
        resources / "xml/preferences.xml",
        root / "mobile/moonlight-android/app/src/main/java/com/limelight/utils/HelpLauncher.java",
    ]
    for path in scan_files:
        for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            for label, pattern in FORBIDDEN_ANDROID_TERMS:
                if pattern.search(line):
                    violations.append(f"{path.relative_to(root)}:{lineno} contains forbidden term '{label}'")

    assert not violations, "Android terminology/help-URL lint failed:\n  " + "\n  ".join(violations)


check_android_terminology()

web = root / "desktop/ui-workspace/src/i18n"
en, zh = (json.loads((web / name).read_text(encoding="utf-8")) for name in ("en.json", "zh-CN.json"))
assert en.keys() == zh.keys(), "Desktop locale IDs differ"
for key, source in en.items():
    assert re.fullmatch(r"[a-z]\w*\.[a-z]\w*", key), f"Expected a semantic message ID, got {key}"
    assert Counter(re.findall(r"\{\d+\}", source)) == Counter(re.findall(r"\{\d+\}", zh[key])), key

native = root / "desktop/stage-worker/src/ui_messages.h"
pairs = re.findall(
    r'^VV_TRANSLATE\((\w+), L?"(.*?)", L?"(.*?)"\)',
    native.read_text(encoding="utf-8").replace("VV_TRANSLATE_WIDE(", "VV_TRANSLATE(wide_"),
    re.M,
)
assert pairs and len({key for key, _, _ in pairs}) == len(pairs)
for key, chinese, english in pairs:
    fmt = r"%[-+0-9.*hlz]*[a-zA-Z%]"
    assert re.findall(fmt, chinese) == re.findall(fmt, english), f"Native format drift in {key}"

apple_root = root / "mobile/apple"
apple_line_re = re.compile(r'^"((?:\\.|[^"\\])+)"\s*=\s*"((?:\\.|[^"\\])*)"\s*;\s*$')


def apple_strings(rel_dir, table):
    entries = {}
    path = apple_root / rel_dir / f"{table}.strings"
    for lineno, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        stripped = raw.strip()
        if not stripped or stripped.startswith("//"):
            continue
        match = apple_line_re.match(stripped)
        assert match, f"Malformed Apple .strings syntax at {path}:{lineno}"
        key, val = match.group(1), match.group(2)
        assert key not in entries, f"Duplicate Apple .strings key {key} in {path}"
        assert val.strip(), f"Empty Apple string {key} in {path}"
        entries[key] = val
    assert entries, f"Empty Apple translation table {path}"
    return entries


def apple_placeholders(text):
    fields = re.findall(r"%(?:(\d+)\$)?[-+0,(#]*\d*(?:\.\d+)?([@dDuUxXoOfeEgGcCsSp])", text.replace("%%", ""))
    return Counter((int(idx) if idx else i, kind) for i, (idx, kind) in enumerate(fields, 1))


apple_keys = {}
apple_total = 0
for folder, table in [
    ("Resources", "Localizable"),
    ("Resources", "InfoPlist"),
    ("Sources/Session", "Session"),
]:
    apple_en = apple_strings(f"{folder}/en.lproj", table)
    apple_zh = apple_strings(f"{folder}/zh-Hans.lproj", table)
    assert apple_en.keys() == apple_zh.keys(), f"Apple {table}.strings locale keys differ"
    for key, source in apple_en.items():
        assert apple_placeholders(source) == apple_placeholders(apple_zh[key]), (
            f"Apple placeholder drift in {table}:{key}"
        )
    apple_total += len(apple_en)
    apple_keys[table] = set(apple_en)

# Scope literal checks to localization calls, excluding preferences, account IDs
# and dispatch-queue labels even when they share a UI namespace.
ui_calls = re.compile(
    r"(?:\b(?:Text|Button|Toggle|Label|Menu|Section|TextField|SecureField|Picker|Link|"
    r"LabeledContent|accessibilityLabel|LocalizedStringKey|navigationTitle|alert|"
    r"confirmationDialog)\(\s*"
    r"|\bString\(\s*localized:\s*|\bNSLocalizedString\(\s*|\b(?:VVAppLocale|store)\.(?:string|format|tr)\(\s*)"
    r'"([a-z][A-Za-z0-9_]*(?:\.[A-Za-z0-9_]+)+)"'
)
for path in sorted((apple_root / "Sources").rglob("*.swift")):
    for key in ui_calls.findall(path.read_text(encoding="utf-8")):
        table = "Session" if key.startswith("session.") else "Localizable"
        assert key in apple_keys[table], f"Unknown Apple {table} key {key} in {path}"

print(f"Checked {len(base)} Android, {len(en)} web, {len(pairs)} native and {apple_total} Apple message IDs.")
