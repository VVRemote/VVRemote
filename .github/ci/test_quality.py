"""Exercise the quality gates in disposable repositories, without making commits."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import quality
from quality_tokens import check_tokens


class RepositoryTest(unittest.TestCase):
    def setUp(self):
        # Never inherit a hook's alternate index or an outer repository.
        environment = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        environment.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        isolated = patch.dict(os.environ, environment, clear=True)
        isolated.start()
        self.addCleanup(isolated.stop)
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.git("init", "--quiet", "--template=")

    def git(self, *args):
        return quality.git(self.root, *args).decode().strip()

    def write(self, name, content, *, stage=True):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)
        if stage:
            self.git("add", "--", name)

    def test_token_scope_and_redaction(self):
        paths = [
            "mobile/moonlight-android/App.java", "server/source.cpp", "core/lib.rs",
            "docs/guide.md", "mobile/apple/App.swift", ".github/ci/file.py",
            "desktop/config.json", "README.md", "script.sh", "data.bin",
        ]
        marker = b"synthetic" * 4
        prefixes = [b"github_pat_", b"ghp_", b"gho_", b"ghr_", b"ghu_", b"ghs_"]
        for index, path in enumerate(paths):
            self.write(path, b"\0" + prefixes[index % len(prefixes)] + marker)
        self.write("ghp_" + marker.decode(), b"ghp_" + marker)
        for staged in (True, False):
            with self.assertRaises(SystemExit) as error:
                check_tokens(self.root, staged=staged)
            message = str(error.exception)
            self.assertFalse(marker.decode() in message)
            for path in paths:
                self.assertIn(path, message)

    def test_worktree_and_index_are_separate(self):
        token = b"ghp_" + b"x" * 30
        self.write("docs/guide.md", b"clean\n")
        self.write("docs/guide.md", token, stage=False)
        self.write("docs/local.md", token, stage=False)
        check_tokens(self.root, staged=True)
        with self.assertRaises(SystemExit) as error:
            check_tokens(self.root, staged=False)
        self.assertNotIn("local.md", str(error.exception))
        self.write("docs/guide.md", token)
        self.write("docs/guide.md", b"clean\n", stage=False)
        check_tokens(self.root, staged=False)
        with self.assertRaises(SystemExit):
            quality.check(self.root, None, False)

    def test_lints_only_added_lines_of_staged_version(self):
        name = "folder/file with spaces.tsx"
        self.write(name, b"debugger;\nconst value = 1;\n")
        base = self.git("write-tree")
        self.write(name, b"debugger;\nconst value = 2;\n")
        self.write(name, b"debugger;\ndebugger;\n", stage=False)
        quality.check(self.root, base, False)
        self.write(name, b"debugger;\nconst value = 2;\ndebugger;\n")
        self.write(name, b"clean\n", stage=False)
        with self.assertRaises(SystemExit) as error:
            quality.check(self.root, base, False)
        self.assertIn('spaces.tsx":3:', str(error.exception))
        self.assertNotIn('spaces.tsx":1:', str(error.exception))

    def test_rename_delete_and_invalid_base(self):
        self.write("old file.java", b"error.printStackTrace();\n")
        self.write("removed.py", b"breakpoint()\n")
        base = self.git("write-tree")
        self.git("mv", "old file.java", "new file.java")
        self.git("rm", "-q", "-f", "removed.py")
        quality.check(self.root, base, False)
        with self.assertRaises(SystemExit):
            quality.check(self.root, "missing-ref", False)

    def test_rename_into_language_checks_entire_file(self):
        self.write("example.txt", b"debugger;\n")
        base = self.git("write-tree")
        self.git("mv", "example.txt", "example.ts")
        with self.assertRaisesRegex(SystemExit, "debugger"):
            quality.check(self.root, base, False)

    def test_first_push_scans_the_whole_index(self):
        self.write("example.ts", b"debugger;\n")
        base = quality.ci_base(self.root, "push", "0" * 40)
        self.assertEqual(self.git("ls-tree", base), "")
        with self.assertRaisesRegex(SystemExit, "debugger"):
            quality.check(self.root, base, False)

    def test_ci_does_not_replace_a_bad_base_with_the_last_parent(self):
        for event in ("pull_request", "push"):
            for sha in ("", "HEAD^", "a" * 39, "a" * 40 + "\n"):
                with self.subTest(event=event, sha=sha), self.assertRaisesRegex(SystemExit, "invalid"):
                    quality.ci_base(self.root, event, sha)
            with self.assertRaisesRegex(SystemExit, "unavailable"):
                quality.ci_base(self.root, event, "f" * 40)
        with self.assertRaisesRegex(SystemExit, "invalid"):
            quality.ci_base(self.root, "pull_request", "0" * 40)

    def test_ci_checks_the_exact_event_commit(self):
        for event in ("pull_request", "push"):
            sha = "a" * 40
            with patch("quality.subprocess.run", return_value=subprocess.CompletedProcess([], 0)) as run:
                self.assertEqual(quality.ci_base(self.root, event, sha), sha)
                self.assertEqual(run.call_args.args[0], ["git", "cat-file", "-e", sha + "^{commit}"])

    def test_manual_comparison_uses_first_parent_or_empty_tree(self):
        first, second = "a" * 40, "b" * 40
        merge = f"parent {first}\nparent {second}\n\nmessage".encode()
        with patch("quality.git", return_value=merge):
            with patch("quality.subprocess.run", return_value=subprocess.CompletedProcess([], 0)):
                self.assertEqual(quality.ci_base(self.root, "workflow_dispatch", ""), first)
            # A shallow checkout of a non-root commit must not compare against an empty tree.
            with self.assertRaisesRegex(SystemExit, "unavailable"):
                quality.ci_base(self.root, "workflow_dispatch", "")
        root = f"tree {self.git('write-tree')}\n\nparent {first}\n".encode()
        empty = quality.ci_base(self.root, "push", "0" * 40)
        with patch("quality.git", side_effect=[root, empty.encode()]):
            self.assertEqual(quality.ci_base(self.root, "workflow_dispatch", ""), empty)

    def test_windows_swift_parses_staged_bytes_and_removes_temp_files(self):
        staged = b"let value = 42\n"
        self.write("Example.swift", staged)
        self.write("Example.swift", b"broken local change\n", stage=False)
        _, language, source, added, lines = next(quality.changed_sources(self.root, []))
        checked = []

        def parse(command, *, cwd, capture_output):
            path = Path(command[-1])
            checked.append(path)
            self.assertEqual(command[:-1], ["swiftc", "-frontend", "-parse"])
            self.assertTrue(capture_output)
            self.assertEqual(path.parent, Path(cwd))
            self.assertFalse(path.is_relative_to(quality.ROOT))
            self.assertEqual(path.suffix, ".swift")
            self.assertEqual(path.read_bytes(), staged)
            if len(checked) == 3:
                raise FileNotFoundError
            return subprocess.CompletedProcess(command, len(checked) - 1, stderr=b"private source")

        with patch("quality.sys.platform", "win32"), patch("quality.subprocess.run", side_effect=parse):
            self.assertEqual(list(quality.native_checks(language, source, added, lines)), [])
            self.assertEqual(list(quality.native_checks(language, source, added, lines)),
                             [(1, "swiftc failed to parse source")])
            with self.assertRaises(FileNotFoundError):
                list(quality.native_checks(language, source, added, lines))
        for path in checked:
            self.assertFalse(path.parent.exists())

    def test_line_endings_and_conflict_markers(self):
        self.write("example.cpp", b"int value = 4;\r\n")
        quality.check(self.root, None, False)
        self.write("example.cpp", b"<<<<<<< branch\r\n")
        with self.assertRaisesRegex(SystemExit, "conflict"):
            quality.check(self.root, None, False)

    def test_no_source_lines_in_diagnostics(self):
        self.write("note.txt", b"private test content   \n")
        self.write("invalid.py", b"print('private test content'\n")
        with self.assertRaises(SystemExit) as error:
            quality.check(self.root, None, False)
        message = str(error.exception)
        self.assertIn("note.txt", message)
        self.assertIn("invalid.py", message)
        self.assertNotIn("private test content", message)


class LanguageTest(unittest.TestCase):
    def test_windows_swift_rejects_temp_directory_in_worktree(self):
        with patch("quality.sys.platform", "win32"), patch("tempfile.gettempdir", return_value=str(quality.ROOT)):
            with self.assertRaisesRegex(SystemExit, "outside the repository"):
                list(quality.native_checks("swift", b"let value = 42\n", True, {1}))

    def test_new_findings_per_language(self):
        samples = {
            "cpp": b"using namespace std;", "rust": b"dbg!(x);",
            "typescript": b"debugger;", "java": b"error.printStackTrace();",
            "swift": b"debugPrint(value)", "python": b"breakpoint()", "shell": b"set -eux",
        }
        self.assertEqual(set(samples), set(quality.LANGUAGES))
        for language, line in samples.items():
            with self.subTest(language=language):
                source = line + b"\n"
                self.assertTrue(list(quality.portable_checks(language, source, {1})))
                self.assertFalse(list(quality.portable_checks(language, source, set())))

    def test_indentation_and_final_line(self):
        issues = list(quality.portable_checks("java", b"\tclass Test {}", {1}))
        self.assertEqual(len(issues), 2)

    def test_shellcheck_uses_line_and_code_only(self):
        clean = subprocess.CompletedProcess([], 0)
        findings = subprocess.CompletedProcess([], 1, stdout=(
            b'[{"line":1,"code":2155},{"line":2,"code":2034,"message":"private"}]'
        ))
        with patch("quality.subprocess.run", side_effect=[clean, findings]):
            issues = list(quality.native_checks("shell", b"", False, {2}))
        self.assertEqual(issues, [(2, "ShellCheck SC2034")])

    def test_new_rust_file_requires_rustfmt(self):
        result = subprocess.CompletedProcess([], 0, stdout=b"fn main() {}\n")
        with patch("quality.subprocess.run", return_value=result):
            issues = list(quality.native_checks("rust", b"fn main(){}\n", True, {1}))
        self.assertEqual(len(issues), 1)


if __name__ == "__main__":
    unittest.main()
