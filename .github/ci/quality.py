"""Run the PR and pre-commit checks against the Git index, without fixing files."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import warnings
import xml.etree.ElementTree as ET

from quality_tokens import check_tokens, safe_path


ROOT = Path(__file__).resolve().parents[2]
LANGUAGES = {
    "rust": (".rs",),
    "typescript": (".ts", ".tsx", ".cts", ".mts"),
    "cpp": (".c", ".cc", ".cpp", ".cxx", ".h", ".hh", ".hpp", ".mm"),
    "java": (".java",),
    "swift": (".swift",),
    "python": (".py",),
    "shell": (".sh", ".bash"),
}
RULES = {
    "rust": (rb"(?:dbg|todo|unimplemented)!\s*[(\[{]", "debug or placeholder macro"),
    "typescript": (rb"debugger\b|//\s*@ts-(?:ignore|nocheck)\b", "debugger or unchecked type suppression"),
    "cpp": (rb"#\s*warning\b|using\s+namespace\s+std\s*;", "compiler warning or std namespace import"),
    "java": (rb"\w+\.printStackTrace\s*\(\s*\)|System\.(?:out|err)\.print", "direct console output"),
    "swift": (rb"(?:debugPrint|dump)\s*\(", "debug output"),
    "python": (rb"(?:breakpoint|(?:i?pdb\.)set_trace)\s*\(|except\s*:", "breakpoint or bare except"),
    "shell": (rb"set\s+-[A-Za-z]*x[A-Za-z]*(?:\s|$)", "shell tracing may disclose arguments"),
}


def git(root, *args):
    result = subprocess.run(["git", *args], cwd=root, capture_output=True)
    if result.returncode:
        raise SystemExit("Git could not read the requested baseline or index")
    return result.stdout


def language_of(path):
    if path == b".githooks/pre-commit":
        return "shell"
    suffix = Path(path.decode("utf-8", errors="replace")).suffix.lower()
    return next((lang for lang, exts in LANGUAGES.items() if suffix in exts), None)


def changed_sources(root, base):
    # Raw paths are NUL separated. Use blob IDs so partially staged files,
    # spaces, line breaks in names and symlink targets need no special quoting.
    raw = git(root, "diff", "--cached", "--raw", "-z", "--no-abbrev", "--find-renames",
              "--no-ext-diff", "--no-textconv", "--diff-filter=ACMRT", *base, "--")
    records = iter(raw.split(b"\0")[:-1])
    for meta in records:
        old_mode, mode, old, new, status = meta.split()
        old_path = next(records)
        path = next(records) if status.startswith((b"R", b"C")) else old_path
        language = language_of(path)
        added = not old_mode.startswith(b":100") or language_of(old_path) != language
        if not mode.startswith(b"100") or language is None or (old == new and not added):
            continue
        source = git(root, "cat-file", "blob", new.decode()).replace(b"\r\n", b"\n")
        if added:
            lines = range(1, source.count(b"\n") + 2)
        else:
            patch = git(root, "diff", "--no-ext-diff", "--no-textconv", "--no-color", "-U0",
                        old.decode(), new.decode(), "--")
            lines = set()
            for start, count in re.findall(rb"(?m)^@@ -[\d,]+ \+(\d+)(?:,(\d+))? @@", patch):
                lines.update(range(int(start), int(start) + int(count or 1)))
        yield path, language, source, added, lines


def portable_checks(language, source, lines):
    pattern, message = RULES[language]
    if b"\0" in source:
        yield 1, "unexpected NUL in source"
        return
    for number, line in enumerate(source.split(b"\n"), 1):
        if number not in lines:
            continue
        if re.match(rb"^ *\t", line):
            yield number, "indent with spaces"
        if re.match(pattern, line.lstrip()):
            yield number, message
    if source and not source.endswith(b"\n") and source.count(b"\n") + 1 in lines:
        yield source.count(b"\n") + 1, "missing final newline"
    if language == "python":
        with warnings.catch_warnings(record=True):
            try:
                compile(source, "<index>", "exec", dont_inherit=True)
            except SyntaxError as error:
                yield error.lineno or 1, "Python syntax error"


def native_checks(language, source, added, lines):
    # The runner has these tools preinstalled. Never execute the input or pass
    # through compiler snippets, which can contain private data.
    commands = {
        "rust": ["rustfmt", "--edition", "2024", "--emit", "stdout"],
        "swift": ["swiftc", "-frontend", "-parse", "-"],
        "shell": ["bash", "--noprofile", "--norc", "-n"],
        "cpp": ["clang-format", "--style=LLVM", "--assume-filename=input.cpp", "--output-replacements-xml"],
        "java": ["clang-format", "--style=Google", "--assume-filename=Input.java", "--output-replacements-xml"],
    }
    if language not in commands:
        return
    command = commands[language]
    result = subprocess.run(command, input=source, capture_output=True)
    if result.returncode:
        yield 1, f"{command[0]} failed to parse source"
    elif language == "rust" and added and result.stdout.replace(b"\r\n", b"\n") != source:
        yield 1, "run rustfmt --edition 2024 on the new file"
    elif language in {"cpp", "java"}:
        report = ET.fromstring(result.stdout)
        line = int(report.get("line", "1"))
        if report.get("incomplete_format") == "true" and (added or line in lines):
            yield line, "clang-format could not parse this region"
    elif language == "shell":
        result = subprocess.run(["shellcheck", "--norc", "--format=json", "--severity=warning", "-"],
                                input=source, capture_output=True)
        if result.returncode not in (0, 1):
            yield 1, "ShellCheck failed to inspect script"
            return
        for item in json.loads(result.stdout):
            if item["line"] in lines:
                yield int(item["line"]), f"ShellCheck SC{int(item['code'])}"


def check(root, ref, tools):
    check_tokens(root, staged=True)
    base = []
    if ref is not None:
        if not ref:
            raise SystemExit("A nonempty Git baseline is required")
        tree = git(root, "rev-parse", "--verify", "--end-of-options", f"{ref}^{{tree}}")
        base.append(tree.decode().strip())
    whitespace = subprocess.run(
        ["git", "-c", "core.whitespace=cr-at-eol", "diff", "--cached", "--check",
         "--no-color", "--no-ext-diff", "--no-textconv", *base, "--"],
        cwd=root, capture_output=True,
    )
    errors = []
    if whitespace.returncode:
        for path, line in re.findall(rb"(?m)^(?!\+)([^\n]+):(\d+): ", whitespace.stdout):
            errors.append(f"{safe_path(path)}:{int(line)}: whitespace or conflict marker")
        if not errors:
            raise SystemExit("Git could not validate whitespace and conflict markers")
    count = 0
    for path, language, source, added, lines in changed_sources(root, base):
        count += 1
        issues = list(portable_checks(language, source, lines))
        if tools and not issues:
            issues.extend(native_checks(language, source, added, lines))
        errors.extend(f"{safe_path(path)}:{line}: {message}" for line, message in issues)
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Checked all tracked files for tokens and {count} changed sources for quality")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--staged", action="store_true", help="compare the index to HEAD")
    target.add_argument("--base", help="compare the index to this Git ref")
    parser.add_argument("--tools", action="store_true", help="also require native CI tools")
    options = parser.parse_args()
    try:
        check(ROOT, options.base, options.tools)
    except FileNotFoundError as error:
        raise SystemExit(f"Required tool unavailable: {error.filename}") from None
