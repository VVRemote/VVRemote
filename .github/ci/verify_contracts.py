"""Shared source contracts. Run before dependency installation on a clean checkout."""
from pathlib import Path
import re

from android_exports import app_symbols, java_code
from pin_actions import run as check_action_pins
from quality_tokens import check_tokens

root = Path(__file__).resolve().parents[2]
check_tokens(root, staged=False)
if check_action_pins(root / ".github"):
    raise SystemExit("Review the GitHub Actions references in .github/ci/pin_actions.py")

for p in sorted((root / "desktop/ui-workspace/src").rglob("*")):
    if p.is_file() and p.suffix in {".ts", ".tsx"}:
        n = len(p.read_text(encoding="utf-8").splitlines())
        assert n < 400, f"{p}: {n} lines (>= 400)"

for rel in [
    "desktop/stage-worker/src/vsp_stream_transport.cpp",
    "desktop/stage-worker/src/imgui_stage_hud.cpp",
    "desktop/stage-worker/src/stage_ipc_main.cpp",
    "desktop/stage-worker/src/vsp_stream_transport.h",
    "desktop/stage-worker/src/imgui_stage_hud.h",
    "desktop/stage-worker/src/secure_memory.h",
    "desktop/stage-worker/tests/test_stage_worker_contracts.cpp",
]:
    n = len((root / rel).read_text(encoding="utf-8").splitlines())
    assert n < 600, f"{rel}: {n} lines (>= 600)"

for p in (
    list((root / "desktop/src-tauri/src").rglob("*.rs"))
    + list((root / "desktop/src-tauri/tests").rglob("*.rs"))
    + list((root / "desktop/stage-worker/src").glob("*.cpp"))
    + list((root / "desktop/stage-worker/src").glob("*.h"))
    + [
        root / "desktop/src-tauri/build.rs",
        root / "server/Vibepollo/src/main.cpp",
        root / "server/Vibepollo/src/vsp_local_ipc_protocol.h",
        root / "server/Vibepollo/src/vsp_local_ipc_server.h",
        root / "server/Vibepollo/src/vsp_local_ipc_server.cpp",
        root / "server/Vibepollo/tests/unit/test_vsp_local_ipc_server.cpp",
    ]
):
    n = len(p.read_text(encoding="utf-8").splitlines())
    assert n < 1000, f"{p}: {n} lines (>= 1000)"

ts = (root / "desktop/ui-workspace/src/generated/vspConstants.ts").read_text(encoding="utf-8")
cpp_ffi = (root / "server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h").read_text(encoding="utf-8")
cpp_pol = (root / "server/Vibepollo/src/vsp_network_policy.h").read_text(encoding="utf-8")
# The official shared node is a single public endpoint, never a room/credential.
seed = (root / "core/easytier-v2.7.2/easytier-contrib/vv_mesh_seed.inc").read_text(encoding="utf-8").strip()
assert re.fullmatch(r'"udp://[a-z0-9.-]+:11010"', seed), "Invalid VV Remote mesh seed"
assert f"DEFAULT_EASYTIER_BOOTSTRAP_PEER = '{seed[1:-1]}' as const" in ts
assert "vv_mesh_seed.inc" in cpp_pol and "vv_mesh_seed.inc" in (root / "mobile/moonlight-android/app/build.gradle").read_text(encoding="utf-8")
assert "DEFAULT_VSP_QUIC_PORT = 47999" in ts and "47999U" in cpp_pol
assert "WEAK_NET_MIGRATION_PROBE_BYTES = 376" in ts and "376U" in cpp_pol
assert "VSP_CONNECT_ERR_SECURITY_PIN_REJECTED = -403" in ts and "-403" in cpp_ffi
assert "VSP_CONNECT_ERR_SELF_LOOPBACK = -409" in ts and "-409" in cpp_ffi
assert "VSP_PERM_ALL_DEFAULT = 0xBF" in ts

# Check the shared Android/PC media contract even on mobile-only changes.
rust_dir = root / "core/easytier-v2.7.2/easytier-contrib/vibe-quic-core/src"
java_dir = root / "mobile/moonlight-android/app/src/main/java/com/limelight/vibe"
wire = (rust_dir / "protocol.rs").read_text(encoding="utf-8")
android = (java_dir / "VibeProtocolConstants.java").read_text(encoding="utf-8")
def wire_bits(src, prefix):
    pairs = re.findall(r"\b" + prefix + r"((?:VIDEO_FLAG|PERM)_[A-Z_]+)(?:: u\d+)?\s*=\s*(0x[0-9A-Fa-f]+|1 << \d+)", src)
    return {k: 1 << int(v[5:]) if v.startswith("1 << ") else int(v, 16) for k, v in pairs}
expected = wire_bits(wire, "")
assert "NOTICE_HOST_PRIVACY_STATE: u32 = 9;" in wire
assert "VSP_NOTICE_HOST_PRIVACY_STATE = 9U" in cpp_ffi and "NOTICE_HOST_PRIVACY_STATE = 9;" in android
for index, name in enumerate(("PRIVACY_LOCKED", "PRIVACY_UNSUPPORTED", "CURTAIN_REPORTED",
                              "CURTAIN_VISIBLE", "CURTAIN_REQUESTED", "DISPLAY_WAIT"), 48):
    assert f"VSP_HOST_{name} = 1ULL << {index};" in cpp_ffi
    assert f"HOST_{name} = 1L << {index};" in android
assert expected["PERM_RESERVED"] == 0x40 and "VSP_PERM_RESERVED = 0x40" in ts
assert all(v != 0x40 for k, v in expected.items() if k.startswith("PERM_") and k != "PERM_RESERVED")
assert len(expected) >= 16 and expected == wire_bits(cpp_ffi, "VSP_") == wire_bits(android, ""), "VSP video flags or permission bits differ"
def formats(src):
    return dict(re.findall(r"\b((?:CODEC|CHROMA)_[A-Z0-9_]+)(?:: u32)?\s*=\s*(\d+);", src))
codecs = formats((rust_dir / "media_caps.rs").read_text(encoding="utf-8"))
android_codecs = formats((java_dir / "VibeMediaCapCatalog.java").read_text(encoding="utf-8"))
assert len(android_codecs) >= 7 and android_codecs.items() <= codecs.items(), "Android codec or chroma IDs differ from Rust"

# HID button bits, legacy mouse packet indices and Win32 button IDs use different orders.
native = root / "desktop/stage-worker/src"
bridge = (root / "server/Vibepollo/src/vsp_session_bridge.h").read_text(encoding="utf-8")
mouse = (java_dir / "VibeMouseButtons.java").read_text(encoding="utf-8")
packet = (java_dir.parent / "nvstream/input/MouseButtonPacket.java").read_text(encoding="utf-8")
stage = (native / "stage_live_window.cpp").read_text(encoding="utf-8")
def integer_array(src, label):
    match = re.search(label + r"\s*=?\s*\{([\d,\s]+)\}", src)
    assert match, f"{label} not found"
    return [int(v) for v in re.findall(r"\d+", match[1])]
host_ids = integer_array(bridge, "kHidBitToHostMouseButton")
packet_ids = {k:int(v,0) for k,v in re.findall(r"BUTTON_(\w+)\s*=\s*(0x[0-9a-fA-F]+|\d+)", packet)}
android_masks = {k:int(v) for k,v in re.findall(r"public static final int (\w+)\s*=\s*(\d+)", mouse)}
mapped = dict(re.findall(r"case MouseButtonPacket\.BUTTON_(\w+):\s*return (\w+);", mouse))
sdl = {k:int(v) for k,v in re.findall(r"case SDL_BUTTON_(\w+):\s*return \(1U << (\d+)U\);", stage)}
for bit, button in enumerate(["LEFT", "RIGHT", "MIDDLE", "X1", "X2"]):
    assert host_ids[bit] == packet_ids[button] and sdl[button] == bit
    assert android_masks[mapped[button]] == 1 << bit, f"Incorrect HID bit for {button}"

windows_scale = (native / "host_display_scale.h").read_text(encoding="utf-8")
android_scale = (java_dir / "HostScaleState.java").read_text(encoding="utf-8")
assert integer_array(windows_scale, "steps") == integer_array(android_scale, "STEPS"), "Windows scale options differ"

catalog = (root / "desktop/ui-workspace/src/features/host/performanceExperiments.ts").read_text(encoding="utf-8")
policy = (native / "performance_features.h").read_text(encoding="utf-8")
switches = re.findall(r"key:\s*'(vsp_perf_\w+)',\s*bit:\s*(\d+)", catalog)
# Wire bit 4 belongs to the regular codec dropdown. Seven user switches
# keep their old bit values, including in the live Android and SDL editors.
features = re.findall(r'"(vsp_perf_\w+)"', policy)
assert len(set(features)) == len(features) == 8 and features[4] == "vsp_perf_codec_auto"
indices = (0, 1, 2, 3, 5, 6, 7)
bits = [1 << i for i in indices]
assert [int(bit) for _, bit in switches] == bits
assert [key for key, _ in switches] == [features[i] for i in indices]
dialog = (java_dir.parent / "StreamExperimentDialog.java").read_text(encoding="utf-8")
assert integer_array(dialog, "BITS") == bits
stage_editor = (native / "stage_controls.cpp").read_text(encoding="utf-8")
stage_bits = re.search(r"constexpr int bits\[\]\s*=\s*\{([^}]+)\}", stage_editor)
assert stage_bits
stage_names = re.findall(r"xp::(\w+)", stage_bits[1])
assert ["vsp_perf_" + name for name in stage_names] == [key for key, _ in switches]
for path in (java_dir.parent).rglob("*.java"):
    assert len(path.read_text(encoding="utf-8").splitlines()) < 760, f"Too many lines in {path}"

# Double-click upgrades must opt into Tauri's in-place path before PageReinstall.
# The installer also supports /S, where the MUI callbacks are not invoked.
tauri = root / "desktop/src-tauri"
assert '"installerHooks": "./nsis-hooks.nsh"' in (tauri / "tauri.conf.json").read_text(encoding="utf-8")
hooks = (tauri / "nsis-hooks.nsh").read_text(encoding="utf-8")
assert "!define MUI_CUSTOMFUNCTION_GUIINIT VVDetectUpdate" in hooks
assert "!define MUI_PAGE_CUSTOMFUNCTION_LEAVE VVContinueUpdate" in hooks
detect = hooks.split("Function VVDetectUpdate", 1)[1].split("FunctionEnd", 1)[0]
assert '"Publisher"' in detect and '"UninstallString"' in detect and '"DisplayVersion"' in detect
assert detect.index("nsis_tauri_utils::SemverCompare") < detect.index("StrCpy $UpdateMode 1")
confirm = hooks.split("Function VVContinueUpdate", 1)[1].split("FunctionEnd", 1)[0]
assert confirm.index("$VVInPlace == 1") < confirm.index("StrCpy $PassiveMode 1")
pre = hooks.split("!macro NSIS_HOOK_PREINSTALL", 1)[1].split("!macroend", 1)[0]
assert "Call VVDetectUpdate" in pre and "StrCpy $PassiveMode 0" in pre
assert pre.index('begin $VVUpdatePid') < pre.index('!insertmacro VIBE_NOTIFY_UPGRADE') < pre.index('sc.exe stop')
assert 'MB_DEFBUTTON2' in pre and '/SD IDNO' in pre and 'begin-open $VVUpdatePid' in pre
post = hooks.split("!macro NSIS_HOOK_POSTINSTALL", 1)[1].split("!macroend", 1)[0]
# NSIS is Unicode. Piping the path through cmd converts it to the OEM code page.
assert 'DetailPrint "$(VVInstallFolder)"' in post
assert 'StrStrIW' in post and not re.search(r"(?im)cmd\.exe[^\n]*\$INSTDIR", post)
for lang in ("2052", "1033"):
    assert re.search(rf'LangString VVInstallFolder {lang} "[^"\n]*\$INSTDIR"', hooks)
assert post.index("sc.exe start") < post.index("finish $VVUpdatePid")
assert "!insertmacro VV_UPDATE_FINISH_PAGE" in hooks.split("!macro NSIS_HOOK_PREFINISHPAGE", 1)[1].split("!macroend", 1)[0]
assert post.index("finish $VVUpdatePid") < post.index("IfErrors vv_restore_failed") < post.index("StrCmp $0 0 0 vv_restore_failed")
assert post.index("StrCmp $0 0 0 vv_restore_failed") < post.index("StrCpy $VVUpdateRestored 1") < post.index("vv_restore_failed:")
assert post.index('MessageBox MB_OK|MB_ICONEXCLAMATION "$VVDriverNotice"') < post.index("!insertmacro VV_UPDATE_AUTO_CLOSE")
assert hooks.count("StrCpy $VVUpdateRestored 1") == 1
assert hooks.count("Call RunMainBinary") == 1
assert not re.search(r"(?i)uninstall\.exe|sc\.exe\s+delete|DeleteRegKey", pre)

# Per-machine upgrades may move a user's shortcut but never remove their
# previous installation, its uninstaller, or unrelated files in that folder.
def installer_macro(name):
    return hooks.split(f"!macro {name}", 1)[1].split("!macroend", 1)[0]


migrate = installer_macro("VV_MIGRATE_USER_SHORTCUTS")
repoint = installer_macro("VV_REPOINT_USER_LINK")
assert "!insertmacro VV_MIGRATE_USER_SHORTCUTS" in post
assert 'ReadRegStr $VVPreviousUserDir HKCU' in migrate and '"UninstallString"' in migrate
assert migrate.count("!insertmacro VV_REPOINT_USER_LINK") == 2
assert r'IsShortcutTarget "${LinkFile}" "$VVPreviousUserDir\${MAINBINARYNAME}.exe"' in repoint
assert repoint.index("IsShortcutTarget") < repoint.index("SetShortcutTarget")
assert not re.search(r"(?im)^\s*(?:RMDir|DeleteRegKey|Delete)\s", post + migrate + repoint)

# Verify bundled MIT SudoVDA virtual display driver completeness & zero bundled Valve proprietary binaries.
sudovda_dir = root / "server/Vibepollo/src_assets/windows/drivers/sudovda"
driver_setup = (sudovda_dir / "install.ps1").read_text(encoding="utf-8-sig")
assert "IsOutputRedirected" in driver_setup and "[System.Text.Encoding]::Unicode" in driver_setup
menu_license = root / "desktop/stage-worker/licenses/NotoSansSC.txt"
assert "SIL OPEN FONT LICENSE" in menu_license.read_text(encoding="utf-8")
assert "licenses/NotoSansSC.txt" in (tauri / "tauri.conf.json").read_text(encoding="utf-8")
for fname in ["SudoVDA.inf", "SudoVDA.dll", "SudoVDA.cat", "SudoVDA.cer", "nefconc.exe", "install.ps1"]:
    fpath = sudovda_dir / fname
    assert fpath.is_file() and fpath.stat().st_size > 0, f"Missing SudoVDA bundle file: {fpath}"
sudovda_license = root / "desktop/stage-worker/licenses/SudoVDA.txt"
assert sudovda_license.is_file() and "MIT License" in sudovda_license.read_text(encoding="utf-8")
win_tauri_cfg = (root / "desktop/src-tauri/tauri.windows.conf.json").read_text(encoding="utf-8")
assert "drivers/sudovda/" in win_tauri_cfg and "licenses/SudoVDA.txt" in win_tauri_cfg
for folder in ["desktop", "server", "mobile"]:
    for p in (root / folder).rglob("*"):
        if p.is_file():
            low = p.name.lower()
            assert low not in {
                "steamstreamingspeakers.sys",
                "steamstreamingspeakers.cat",
                "steamstreamingmicrophone.sys",
                "steamstreamingmicrophone.cat",
            }, f"Proprietary Valve binary must never be bundled in repository: {p}"

# Keep generated Xcode sources, packages and simulator outputs out of source checks.
apple_dir = root / "mobile/apple"
for folder in ("Sources", "Tests", "Bridge", "Resources"):
    for path in (apple_dir / folder).rglob("*"):
        if not path.is_file() or path.suffix not in {".swift", ".cpp", ".cc", ".h", ".strings"}:
            continue
        text = path.read_text(encoding="utf-8")
        limit = 500 if path.suffix == ".swift" else 600
        assert len(text.splitlines()) < limit, f"Too many lines in {path}"
for path in (apple_dir / "project.yml", apple_dir / "Info.plist"):
    assert path.is_file(), f"Missing Apple project input: {path}"
assert "vv_mesh_seed.inc" in (apple_dir / "Bridge/VVBridge.cpp").read_text(encoding="utf-8")


def code(path):
    return re.sub(r"/\*.*?\*/|//[^\n]*", "", path.read_text(encoding="utf-8"), flags=re.S)


# Check the bridging headers even on hosts without Xcode. The simulator host
# adds a second set of C entry points that the application itself must not use.
def apple_symbols(path):
    return set(re.findall(r"\b(vv_\w+)\s*\(", code(path)))


available = set()
for folder, header, source in [
    ("Sources", "Bridge/VVBridge.h", "Bridge/VVBridge.cpp"),
    ("Tests", "Tests/Session/TestHost.h", "Tests/Session/TestHost.cpp"),
]:
    declared = apple_symbols(apple_dir / header)
    missing = declared - apple_symbols(apple_dir / source)
    assert declared and not missing, f"Missing Apple C implementations in {source}: {missing}"
    available.update(declared)
    used = set()
    for path in (apple_dir / folder).rglob("*.swift"):
        calls = apple_symbols(path)
        used.update(calls)
        unknown = calls - available
        assert not unknown, f"Undeclared Apple bridge symbols in {path}: {unknown}"
    if folder == "Sources":
        assert declared <= used, f"Apple bridge without a production Swift caller: {declared - used}"


# Registration, mocks and test harnesses are not product calls. Include nested
# Tauri modules, Java method references and the optional C++ weak-symbol table.
commands = code(tauri / "src/lib.rs").split(".invoke_handler(tauri::generate_handler![", 1)[1].split("])", 1)[0]
registered = set(re.findall(r"(?m)^\s*(?:\w+::)*(\w+)\s*,", commands))
ui_sources = "\n".join(code(p) for p in (root / "desktop/ui-workspace/src").rglob("*.ts*")
                      if "__tests__" not in p.parts and p.name != "tauriMockHandlers.ts")
invoked = set(re.findall(r"""\b(?:invokeDesktopCommand|invoke)(?:<[^()]*>)?\s*\(\s*['"](\w+)['"]""", ui_sources))
assert registered and registered == invoked, f"Tauri command registration/caller mismatch: {registered ^ invoked}"
rpc = set(re.findall(r'method\s*==\s*"(host\.\w+)"', code(native / "host_daemon_backend.h")))
host_calls = set(re.findall(r'"(host\.\w+)"', "\n".join(code(p) for p in (tauri / "src").rglob("*.rs"))))
assert rpc <= host_calls, f"Host extension without a workbench caller: {rpc - host_calls}"

# The upstream SDK runs a VPN. VVRemote builds the default zero-TUN variant.
jni = rust_dir.parent.parent / "easytier-android-jni/src"
bindings = "\n".join(code(p) for p in jni.glob("*.rs") if not p.name.startswith("test"))
entry = r'pub\s+(?:unsafe\s+)?extern\s+"(?:system|C)"\s+fn\s+(Java_\w+)\s*\('
jni_exports = set(re.findall(entry, bindings))
sdk_only = set(re.findall(r'#\[cfg\(feature = "kotlin-vpn"\)\]\s*#\[unsafe\(no_mangle\)\]\s*' + entry, bindings))
app = app_symbols(check_calls=True)
sdk = java_code(jni.parent / "kotlin/com/easytier/jni/EasyTierJNI.kt")
sdk_methods = {"Java_com_easytier_jni_EasyTierJNI_" + name
               for name in re.findall(r"\bexternal\s+fun\s+(\w+)\s*\(", sdk)}
assert sdk_only and sdk_only == sdk_methods - app, f"Kotlin SDK JNI mismatch: {sdk_only ^ (sdk_methods - app)}"
assert jni_exports - sdk_only == app, f"Android app JNI mismatch: {(jni_exports - sdk_only) ^ app}"


def vsp_symbols(text):
    return set(re.findall(r"\b(vibe_\w+)\s*\(", text))


server = root / "server/Vibepollo/src"
header = server / "vibe_quic/vibe_quic_ffi.h"
loader = header.with_name("vibe_quic_ffi_loader.h")
abi = vsp_symbols(code(header))
exports = set(re.findall(r'\bextern "C" fn (vibe_\w+)\s*\(', "\n".join(code(p) for p in rust_dir.rglob("*.rs"))))
assert abi and abi == exports, f"Rust/C VSP exports differ: {abi ^ exports}"
fields = dict(re.findall(r'out\.(\w+)\s*=\s*resolve_dynamic_ffi_symbol<\w+>\(\s*"(vibe_\w+)"', code(loader)))
source_types = {".h", ".cpp", ".rs", ".mm", ".m", ".hpp", ".cc"}
product = "\n".join(code(p) for folder in (jni, native, server, apple_dir / "Bridge")
                    for p in folder.rglob("*") if p.suffix in source_types and p not in (header, loader)
                    and not p.name.startswith("test"))
called = vsp_symbols(product)
called.update(fields[n] for n in re.findall(r"Phase2ExtFfiTable::instance\(\)\.(\w+)", product))
# The runtime selects its start function by encoder capability before calling it.
called.update(re.findall(r"\b(vibe_server_start(?:_desktop)?)\b", product))
fixtures = "\n".join(code(p) for folder in (jni, rust_dir, native.parent / "tests", server.parent / "tests", apple_dir / "Tests")
                     for p in folder.rglob("*") if p.suffix in source_types
                     and (p.name.startswith("test") or folder not in (jni, rust_dir)))
test_only = abi - called
assert test_only <= vsp_symbols(fixtures), f"VSP exports without any consumer: {test_only - vsp_symbols(fixtures)}"
print(f"VSP C ABI: {len(abi - test_only)} product references, {len(test_only)} integration-test-only exports")


def swift_array(folder, name):
    for path in (apple_dir / "Sources" / folder).glob("*.swift"):
        match = re.search(r"\bstatic\s+let\s+" + name + r"(?:\s*:\s*\[\w+\])?\s*=\s*\[([\d,\s]+)\]", path.read_text(encoding="utf-8"))
        if match:
            return [int(v) for v in re.findall(r"\d+", match[1])]
    raise AssertionError(f"Missing iPad {name} array")


assert swift_array("Session", "steps") == integer_array(windows_scale, "steps"), "iPad Windows scale options differ"
assert swift_array("App", "experimentBits") == bits, "iPad experiment bits differ"

# Cross-layer export-usage gate: fail when exported FFI, JNI, host IPC, or Tauri handlers lack production callers.
def _collect_prod_texts(dirs, suffixes, exclude_names=()):
    out = {}
    for d in dirs:
        if not d.exists():
            continue
        for p in d.rglob("*"):
            if not p.is_file() or p.suffix not in suffixes:
                continue
            rel = p.relative_to(root).as_posix()
            if any(seg in rel for seg in ("target/", "node_modules/", "dist/", "build/", "/tests/", "/test/")):
                continue
            if p.name.startswith("test") or p.name.endswith("_test.rs") or p.name == "tests.rs":
                continue
            if p.name in exclude_names or "mock" in p.name.lower():
                continue
            out[rel] = p.read_text(encoding="utf-8", errors="ignore")
    return out


# 1. vibe-quic-core extern "C" exports
_TEST_HARNESS_FFI_ALLOWLIST = {
    "vibe_gcc_create",
    "vibe_gcc_mark_server_ltr",
    "vibe_gcc_step_burst",
    "vibe_gcc_destroy",
    "vibe_identity_generate",
    "vibe_client_connect_and_launch",
    "vibe_server_set_virtual_display_capable",
    "vibe_client_send_uplink_mic",
    "vibe_server_set_avc_sdr_only",
    "vibe_client_download_item_json",
    "vibe_server_set_performance_options",
}
_ffi_caller_texts = _collect_prod_texts(
    [
        root / "desktop/stage-worker/src",
        root / "desktop/src-tauri/src",
        root / "server/Vibepollo/src",
        root / "mobile/apple/Bridge",
        root / "mobile/apple/Sources",
        root / "core/easytier-v2.7.2/easytier-contrib/easytier-android-jni/src",
    ],
    {".rs", ".c", ".cpp", ".cc", ".h", ".hpp", ".swift", ".mm", ".m"},
    exclude_names=("vibe_quic_ffi.h",),
)
_ffi_caller_blob = "\n".join(_ffi_caller_texts.values())
_uncalled_ffi = []
for p in sorted(rust_dir.glob("*.rs")):
    if p.name.startswith("test") or p.name == "tests.rs":
        continue
    src = p.read_text(encoding="utf-8")
    for sym in re.findall(r'pub\s+(?:unsafe\s+)?extern\s+"C"\s+fn\s+(\w+)', src):
        if sym in _TEST_HARNESS_FFI_ALLOWLIST:
            continue
        if not re.search(r"\b" + re.escape(sym) + r"\b", _ffi_caller_blob):
            _uncalled_ffi.append(sym)
assert not _uncalled_ffi, f"Uncalled vibe-quic-core extern C exports: {_uncalled_ffi}"

# 2. easytier-android-jni Java_* exports and EasyTierJNI.java native declarations
_jni_dir = root / "core/easytier-v2.7.2/easytier-contrib/easytier-android-jni/src"
_java_prod = _collect_prod_texts(
    [root / "mobile/moonlight-android/app/src/main/java"],
    {".java", ".kt"},
)
_java_decl_lines = []
_java_call_lines = []
for txt in _java_prod.values():
    for line in txt.splitlines():
        if re.search(r"\bnative\b", line):
            _java_decl_lines.append(line)
        else:
            _java_call_lines.append(line)
_java_decl_blob = "\n".join(_java_decl_lines)
_java_call_blob = "\n".join(_java_call_lines)
_jni_exports = set()
_uncalled_jni = []
for p in sorted(_jni_dir.glob("*.rs")):
    if p.name.startswith("test") or p.name == "tests.rs":
        continue
    src = p.read_text(encoding="utf-8")
    for sym in re.findall(r'pub\s+(?:unsafe\s+)?extern\s+"(?:system|C)"\s+fn\s+(Java_\w+)', src):
        _jni_exports.add(sym)
        if sym in sdk_only:
            continue
        method = sym.split("_")[-1]
        has_decl = bool(re.search(r"\b" + re.escape(method) + r"\s*\(", _java_decl_blob))
        has_call = bool(re.search(r"(?:::|\b)" + re.escape(method) + r"(?:\s*\(|\b)", _java_call_blob))
        if not (has_decl and has_call):
            _uncalled_jni.append(sym)
assert not _uncalled_jni, f"Orphaned or uncalled Android JNI exports: {_uncalled_jni}"

_easytier_jni_java = (root / "mobile/moonlight-android/app/src/main/java/com/easytier/jni/EasyTierJNI.java").read_text(encoding="utf-8")
_bad_et_natives = []
for method in re.findall(r"\bnative\s+[\w<>\[\]]+\s+(\w+)\s*\(", _easytier_jni_java):
    expected_sym = f"Java_com_easytier_jni_EasyTierJNI_{method}"
    has_call = bool(re.search(r"\b" + re.escape(method) + r"\s*\(", _java_call_blob))
    if expected_sym not in _jni_exports or not has_call:
        _bad_et_natives.append(method)
assert not _bad_et_natives, f"EasyTierJNI.java native methods missing Rust export or Java caller: {_bad_et_natives}"

# 3. host_daemon_backend.h IPC methods
_hdb = (native / "host_daemon_backend.h").read_text(encoding="utf-8")
_ipc_callers = _collect_prod_texts(
    [root / "desktop/src-tauri/src", native],
    {".rs", ".cpp", ".h"},
    exclude_names=("host_daemon_backend.h",),
)
_ipc_caller_blob = "\n".join(_ipc_callers.values())
_uncalled_ipc = [m for m in re.findall(r'method\s*==\s*"([^"]+)"', _hdb) if f'"{m}"' not in _ipc_caller_blob]
assert not _uncalled_ipc, f"Uncalled host_daemon_backend.h IPC methods: {_uncalled_ipc}"

# 4. tauri::generate_handler! commands
_tauri_lib = (tauri / "src/lib.rs").read_text(encoding="utf-8")
_gh_match = re.search(r"tauri::generate_handler!\[(.*?)\n\s*\]", _tauri_lib, re.S)
assert _gh_match, "tauri::generate_handler! not found in desktop/src-tauri/src/lib.rs"
_tauri_cmds = []
for raw_line in _gh_match.group(1).splitlines():
    line = raw_line.split("//", 1)[0].strip().rstrip(",")
    if not line or line.startswith("#["):
        continue
    _tauri_cmds.append(line.split("::")[-1])
_ui_prod = _collect_prod_texts(
    [root / "desktop/ui-workspace/src"],
    {".ts", ".tsx"},
    exclude_names=("tauriMockHandlers.ts",),
)
_ui_prod_blob = "\n".join(_ui_prod.values())
_uncalled_tauri = [c for c in _tauri_cmds if (f"'{c}'" not in _ui_prod_blob and f'"{c}"' not in _ui_prod_blob)]
assert not _uncalled_tauri, f"Uncalled Tauri commands in generate_handler!: {_uncalled_tauri}"

print("Layout, shared protocol, HID, display scale, SudoVDA bundle, export usage and compliance gates verified")
