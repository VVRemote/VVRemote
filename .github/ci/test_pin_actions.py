"""Offline tests for the action pin policy and the narrowly scoped rewriter."""
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import unittest
from unittest.mock import patch

import pin_actions as pins


class ActionPins(unittest.TestCase):
    def test_reviewed_versions_and_immutable_commits(self):
        for (name, alias), (version, sha) in pins.PINS.items():
            with self.subTest(name=name, alias=alias):
                self.assertRegex(sha, "^[a-f0-9]{40}$")
                for ref in (alias, version, sha):
                    self.assertEqual(pins.resolve(f"{name}@{ref}"), (f"{name}@{sha}", version))

    def test_commit_instead_of_annotated_tag(self):
        target, _ = pins.resolve("actions/github-script@v9")
        self.assertEqual(target, "actions/github-script@3a2844b7e9c422d3c10d287c895573f7108da1b3")
        with self.assertRaises(ValueError):
            pins.resolve("actions/github-script@373c709c69115d41ff229c7e5df9f8788daa9553")

    def test_cache_subactions_share_a_commit_without_changing_the_action_path(self):
        for ref in ("v4", "v5", "v6"):
            version, sha = pins.PINS["actions/cache", ref]
            for subpath in ("", "/save", "/restore"):
                source = f'  - uses: "actions/cache{subpath}@{ref}"\r\n'
                expected = f'  - uses: "actions/cache{subpath}@{sha}" # {version}\r\n'
                self.assertEqual(pins.pin(source), expected)
                self.assertEqual(pins.pin(expected), expected)

    def test_preserve_local_calls_comments_scripts_and_newlines(self):
        head = (
            "\ufeffsteps:\r\n"
            "  # uses: ignored/example@main\r\n"
            "  - run: echo '{uses: ignored/example@main}'\r\n"
            "  - uses: ./.github/actions/restore-easytier\r\n"
            "  - uses: ./.github/workflows/desktop-platform.yml\r\n"
            "  - run: |-\r\n"
            "      cat <<EOF\r\n"
            "      - uses: example/script@main\r\n"
            "      EOF\r\n"
            "  - with:\r\n"
            "      script: >\r\n"
            "        uses: actions/checkout@v6\r\n"
        )
        source = head + "    'uses': 'actions/setup-node@v6'  # keep this"
        _, sha = pins.PINS["actions/setup-node", "v6"]
        self.assertEqual(pins.pin(source), head + f"    'uses': 'actions/setup-node@{sha}'  # keep this")

    def test_bom_and_final_rust_input_preserve_the_document_style(self):
        rust, _ = pins.resolve("dtolnay/rust-toolchain@stable")
        self.assertEqual(pins.pin("\ufeff- uses: dtolnay/rust-toolchain@stable\r\n"),
                         f"\ufeff- uses: {rust} # stable\r\n  with:\r\n    toolchain: stable\r\n")
        self.assertEqual(pins.pin(f"- name: rust\r\n  uses: {rust}"),
                         f"- name: rust\r\n  uses: {rust}\r\n  with:\r\n    toolchain: stable")

    def test_rust_with_targets_and_neighboring_steps(self):
        source = (
            "  - uses: dtolnay/rust-toolchain@stable\n"
            "    id: rust\n"
            "    with: # preserve\n"
            "      targets: aarch64-apple-ios,aarch64-apple-ios-sim\n"
            "  - name: Android\n"
            "    uses: dtolnay/rust-toolchain@stable\n"
            "  - uses: ./.github/actions/restore-easytier\n"
            "    with:\n"
            "      lane: desktop\n"
        )
        _, sha = pins.PINS["dtolnay/rust-toolchain", "stable"]
        expected = (source.replace("@stable", f"@{sha} # stable")
                    .replace("      targets:", "      toolchain: stable\n      targets:")
                    .replace("  - uses: ./", "    with:\n      toolchain: stable\n  - uses: ./"))
        self.assertEqual(pins.pin(source), expected)
        self.assertEqual(pins.pin(expected), expected)

    def test_rust_input_before_uses_and_already_pinned_action(self):
        rust, _ = pins.resolve("dtolnay/rust-toolchain@stable")
        source = f"  - with:\r\n      toolchain: 'stable'  # retained\r\n    uses: {rust}"
        self.assertEqual(pins.pin(source), source)
        self.assertEqual(pins.pin(f"  - uses: {rust}"), f"  - uses: {rust}\n    with:\n      toolchain: stable")
        with self.assertRaisesRegex(ValueError, "conflicting Rust"):
            pins.pin(source.replace("'stable'", "'nightly'"))

    def test_unreviewed_paths_refs_and_nonliteral_syntax_stop_the_rewrite(self):
        for ref in ("actions/checkout@main", "actions/cache/other@v5", "actions/setup-node@" + "0" * 40,
                    "other/setup-node@v6", "actions/github-script@3a2844b", ">\n    actions/checkout@v6"):
            with self.subTest(ref=ref), self.assertRaises(ValueError):
                pins.pin(f"- uses: {ref}\n")
        with self.assertRaises(ValueError):
            pins.pin("- {uses: actions/checkout@v6}\n")

    def test_check_and_write_preflight_without_writing_workflows(self):
        github = pins.GITHUB
        file = github / "actions/example/action.yaml"
        other = github / "workflows/example.yml"
        source = b"- uses: actions/checkout@v6\n"
        approved = pins.pin(source.decode()).encode()
        data = {file: source, other: approved}
        paths = [file, other, github / "ci/example.py"]
        with (patch.object(Path, "rglob", return_value=paths),
              patch.object(Path, "read_bytes", autospec=True, side_effect=data.__getitem__),
              patch.object(Path, "write_bytes", autospec=True, side_effect=data.__setitem__) as write,
              redirect_stderr(StringIO()), redirect_stdout(StringIO())):
            self.assertEqual(pins.run(github), 1)
            data[other] = b"uses: new/action@main"
            self.assertEqual(pins.run(github, write=True), 2)
            write.assert_not_called()
            data[other] = approved
            self.assertEqual(pins.run(github, write=True), 0)
            self.assertEqual(pins.run(github), 0)
            write.assert_called_once_with(file, approved)


if __name__ == "__main__":
    unittest.main()
