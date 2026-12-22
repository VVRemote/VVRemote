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


base = android("values")
simplified = {**android("values-zh"), **android("values-zh-rCN")}
for key, resource in base.items():
    assert key in simplified, f"Missing Simplified Chinese resource {key}"
    assert arguments(resource) == arguments(simplified[key]), f"Android placeholder drift in {key}"
assert not simplified.keys() - base.keys(), "Orphan translated Android resource"

web = root / "desktop/ui-workspace/src/i18n"
en, zh = (json.loads((web / name).read_text(encoding="utf-8")) for name in ("en.json", "zh-CN.json"))
assert en.keys() == zh.keys(), "Desktop locale IDs differ"
for key, source in en.items():
    assert re.fullmatch(r"[a-z]\w*\.[a-z]\w*", key), f"Expected a semantic message ID, got {key}"
    assert Counter(re.findall(r"\{\d+\}", source)) == Counter(re.findall(r"\{\d+\}", zh[key])), key

native = root / "desktop/stage-worker/src/ui_messages.h"
pairs = re.findall(r'^VV_TRANSLATE\((\w+), L?"(.*?)", L?"(.*?)"\)', native.read_text(encoding="utf-8").replace("VV_TRANSLATE_WIDE(", "VV_TRANSLATE(wide_"), re.M)
assert pairs and len({key for key, _, _ in pairs}) == len(pairs)
for key, chinese, english in pairs:
    fmt = r"%[-+0-9.*hlz]*[a-zA-Z%]"
    assert re.findall(fmt, chinese) == re.findall(fmt, english), f"Native format drift in {key}"
print(f"Checked {len(base)} Android, {len(en)} web and {len(pairs)} native message IDs.")
