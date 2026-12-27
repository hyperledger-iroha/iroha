"""Unit tests for the fail-closed Kotodama documentation fence checker."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "check_kotodama_docs", ROOT / "scripts" / "check_kotodama_docs.py"
)
assert SPEC is not None and SPEC.loader is not None
DOCS = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = DOCS
SPEC.loader.exec_module(DOCS)


class KotodamaDocsTests(unittest.TestCase):
    """Exercise inventory validation, Markdown extraction, and compilation."""

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def write_document(self, relative: str, contents: str) -> Path:
        """Create a UTF-8 Markdown fixture below the temporary repository."""

        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")
        return path

    def write_manifest(self, contents: str) -> Path:
        """Create a documentation inventory fixture."""

        path = self.root / "docs.json"
        path.write_text(contents, encoding="utf-8")
        return path

    def test_extracts_backtick_and_tilde_sources_with_modes(self) -> None:
        text = """# Sources

```kotodama
seiyaku Plain {}
```

~~~~ko zk
seiyaku Private {}
~~~~

```sh
koto check ignored.ko
```
"""
        fences = DOCS.extract_source_fences(Path("specs/demo.md"), text)

        self.assertEqual(len(fences), 2)
        self.assertEqual(fences[0].source, "seiyaku Plain {}\n")
        self.assertFalse(fences[0].zk)
        self.assertEqual(fences[0].opening_line, 3)
        self.assertTrue(fences[1].zk)
        self.assertEqual(fences[1].source_line, 8)

    def test_rejects_unknown_empty_and_unterminated_source_fences(self) -> None:
        invalid = (
            ("```Kotodama\ncontract A {}\n```\n", "must be lowercase"),
            ("```kotodama ignore\ncontract A {}\n```\n", "unknown"),
            ("```ko zk zk\ncontract A {}\n```\n", "duplicate"),
            ("```kotodama\n\n```\n", "empty"),
            ("```kotodama\ncontract A {}\n", "unterminated"),
        )
        for text, message in invalid:
            with self.subTest(message=message), self.assertRaisesRegex(
                DOCS.DocumentationCheckError, message
            ):
                DOCS.extract_source_fences(Path("specs/demo.md"), text)

    def test_rejects_missing_misspelled_aliased_and_nested_labels(self) -> None:
        invalid = (
            ("```\nseiyaku Missing {}\n```\n", "no language label"),
            ("```\nseiyaku {\n```\n", "apparent Kotodama"),
            ("```kotodma\nseiyaku Misspelled {}\n```\n", "non-canonical"),
            ("```koto\nseiyaku Aliased {}\n```\n", "non-canonical"),
            ("```{.kotodama}\nseiyaku ClassAlias {}\n```\n", "non-canonical"),
            ("```text kotodama\nseiyaku Nested {}\n```\n", "first info-string"),
            ("```rust\nmodule WrongLanguage {}\n```\n", "apparent Kotodama"),
        )
        for text, message in invalid:
            with self.subTest(text=text), self.assertRaisesRegex(
                DOCS.DocumentationCheckError, message
            ):
                DOCS.extract_source_fences(Path("specs/demo.md"), text)

    def test_extracts_ko_heredocs_without_treating_them_as_mislabeled(self) -> None:
        text = """```sh
cat > target/demo.ko <<'KO'
seiyaku ShellDemo {}
KO
```

```kotodama
seiyaku ExplicitDemo {}
```
"""

        fences = DOCS.extract_source_fences(Path("docs/demo.md"), text)

        self.assertEqual(len(fences), 2)
        self.assertEqual(fences[0].source, "seiyaku ShellDemo {}\n")
        self.assertEqual(fences[0].source_line, 3)
        self.assertEqual(fences[1].source, "seiyaku ExplicitDemo {}\n")

        with self.assertRaisesRegex(
            DOCS.DocumentationCheckError, "unterminated Kotodama heredoc"
        ):
            DOCS.extract_source_fences(
                Path("docs/demo.md"),
                "cat > demo.ko <<'KO'\ncontract Demo {}\n",
            )

    def test_unrelated_fences_remain_legal_but_cannot_hide_source(self) -> None:
        text = """```rust
mod demo {}
```

```text
module names do not require braces in this prose
```

```ebnf
seiyaku = keyword, identifier, body;
```

````markdown
```kotodama
this is a literal Markdown example, not source
```
````

```bash
echo 'an unrelated unterminated shell example'
"""
        self.assertEqual(
            DOCS.extract_source_fences(Path("docs/demo.md"), text),
            (),
        )

        hidden = """```sh
echo 'missing the closing fence'

```kotodama
seiyaku Hidden {}
```
"""
        with self.assertRaisesRegex(
            DOCS.DocumentationCheckError, "with 'sh'.*apparent Kotodama"
        ):
            DOCS.extract_source_fences(Path("docs/demo.md"), hidden)

        unterminated = """```text
seiyaku Hidden {}
"""
        with self.assertRaisesRegex(
            DOCS.DocumentationCheckError, "unterminated.*apparent Kotodama"
        ):
            DOCS.extract_source_fences(Path("docs/demo.md"), unterminated)

    def test_dash_heredoc_matches_shell_tab_stripping(self) -> None:
        fences = DOCS.extract_source_fences(
            Path("docs/demo.md"),
            "cat > demo.ko <<-'KO'\n"
            "\tmodule Demo {\n"
            "\t  fn helper() {}\n"
            "\t}\n"
            "\tKO\n",
        )

        self.assertEqual(len(fences), 1)
        self.assertEqual(
            fences[0].source,
            "module Demo {\n  fn helper() {}\n}\n",
        )

    def test_shell_fence_checks_nested_heredocs_and_unmarked_source(self) -> None:
        document = Path("shell.md")
        block = (
            "```sh\r\ncat > outer.ko <<OUTER\r\nmodule Outer {}\r\n"
            "cat > inner.ko <<-'IN'\r\n\tmodule Inner {}\r\n\tIN\r\nOUTER\r\n"
        )
        outer, inner = DOCS.extract_source_fences(document, block + "```\r\n")
        self.assertEqual((outer.opening_line, inner.opening_line), (2, 4))
        self.assertEqual(inner.source, "module Inner {}\r\n")
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "shell.md:1:.*apparent"):
            DOCS.extract_source_fences(document, block + "module Hidden {}\r\n```\r\n")

    def test_manifest_is_strict_and_binds_grammar_to_checked_documents(self) -> None:
        source = "```kotodama\nseiyaku A {}\n```\n"
        self.write_document("specs/grammar.md", source)
        self.write_document("specs/examples.md", source)
        manifest = self.write_manifest(
            json.dumps(
                {
                    "schema": 2,
                    "normative_grammar": "specs/grammar.md",
                    "source_roots": ["specs"],
                    "source_documents": [
                        "specs/grammar.md",
                        "specs/examples.md",
                    ],
                }
            )
        )

        document_set = DOCS.load_document_set(manifest, self.root)
        self.assertEqual(document_set.grammar, Path("specs/grammar.md"))
        required_only = DOCS.DocumentSet(
            grammar=document_set.grammar,
            documents=document_set.documents,
        )
        self.assertEqual(len(DOCS.collect_source_fences(required_only, self.root)), 2)

        payload = json.loads(manifest.read_text(encoding="utf-8"))
        payload["unexpected"] = True
        manifest.write_text(json.dumps(payload), encoding="utf-8")
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "unknown keys"):
            DOCS.load_document_set(manifest, self.root)

        payload.pop("unexpected")
        payload["schema"] = 2.0
        manifest.write_text(json.dumps(payload), encoding="utf-8")
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "schema must be"):
            DOCS.load_document_set(manifest, self.root)

    def test_manifest_rejects_duplicates_escape_and_unchecked_grammar(self) -> None:
        source = "```ko\nseiyaku A {}\n```\n"
        self.write_document("specs/grammar.md", source)
        self.write_document("specs/examples.md", source)

        duplicate = self.write_manifest(
            json.dumps(
                {
                    "schema": 2,
                    "normative_grammar": "specs/grammar.md",
                    "source_roots": ["docs"],
                    "source_documents": [
                        "specs/grammar.md",
                        "specs/grammar.md",
                    ],
                }
            )
        )
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "duplicate"):
            DOCS.load_document_set(duplicate, self.root)

        unchecked = self.write_manifest(
            json.dumps(
                {
                    "schema": 2,
                    "normative_grammar": "specs/grammar.md",
                    "source_roots": ["docs"],
                    "source_documents": ["specs/examples.md"],
                }
            )
        )
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "must also appear"):
            DOCS.load_document_set(unchecked, self.root)

        escaped = self.write_manifest(
            json.dumps(
                {
                    "schema": 2,
                    "normative_grammar": "../outside.md",
                    "source_roots": ["docs"],
                    "source_documents": ["../outside.md"],
                }
            )
        )
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "normalized"):
            DOCS.load_document_set(escaped, self.root)

    def test_history_cannot_supply_normative_or_required_examples(self) -> None:
        source = "```ko\nseiyaku Example {}\n```\n"
        self.write_document("docs/current.md", source)
        self.write_document("docs/history/2026-09-06/old.md", source)
        for grammar, documents, roots in (
            ("docs/history/2026-09-06/old.md", ["docs/history/2026-09-06/old.md"], ["docs"]),
            ("docs/current.md", ["docs/current.md", "docs/history/2026-09-06/old.md"], ["docs"]),
            ("docs/current.md", ["docs/current.md"], ["docs", "docs/history"]),
        ):
            with self.subTest(grammar=grammar, roots=roots):
                manifest = self.write_manifest(json.dumps({
                    "schema": 2, "normative_grammar": grammar,
                    "source_documents": documents, "source_roots": roots,
                }))
                with self.assertRaisesRegex(DOCS.DocumentationCheckError, "historical evidence"):
                    DOCS.load_document_set(manifest, self.root)

    def test_direct_required_document_set_cannot_bypass_history_ownership(self) -> None:
        historical = Path("docs/history/2026-09-06/old.md")
        self.write_document(historical.as_posix(), "```ko\nseiyaku Old {}\n```\n")
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "historical evidence"):
            DOCS.collect_source_fences(DOCS.DocumentSet(historical, (historical,)), self.root)

    def test_current_paths_cannot_alias_historical_inputs(self) -> None:
        historical = self.write_document("docs/history/old.md", "```ko\nseiyaku Old {}\n```\n")
        (self.root / "docs/current.md").symlink_to(historical)
        (self.root / "archived-source-root").symlink_to(historical.parent, target_is_directory=True)
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "historical evidence"):
            DOCS._inventory_path(self.root, "docs/current.md", "normative_grammar")
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "historical evidence"):
            DOCS._inventory_path(self.root, "archived-source-root", "source_roots[0]", directory=True)

    def test_change_detection_accepts_deletion_but_rejects_a_dangling_link(self) -> None:
        document = Path("docs/removed.mdx")
        source = "```ko\nseiyaku Removed {}\n```\n"
        grammar = self.write_document("docs/grammar.md", source)
        manifest = self.write_manifest(json.dumps({
            "schema": 2, "normative_grammar": "docs/grammar.md",
            "source_documents": ["docs/grammar.md"], "source_roots": ["docs"],
        }))
        changes = [document, Path("docs/history/old.md"), Path("other/unrelated.md")]
        with (
            mock.patch.object(DOCS, "_git_output", return_value=b"1" * 40),
            mock.patch.object(DOCS, "_git_document_text", return_value=source) as old,
        ):
            changed = DOCS.changed_executable_documents(changes, self.root, manifest)
            self.assertEqual(changed, (document,))
            old.assert_called_once_with(self.root, "1" * 40, document)
            (self.root / document).symlink_to(grammar.parent / "absent.md")
            with self.assertRaisesRegex(DOCS.DocumentationCheckError, "cannot read current"):
                DOCS.changed_executable_documents(changes, self.root, manifest)

    def test_full_scan_requires_the_current_document(self) -> None:
        required = Path("docs/grammar.md")
        with self.assertRaisesRegex(DOCS.DocumentationCheckError, "failed to read"):
            DOCS.collect_source_fences(DOCS.DocumentSet(required, (required,)), self.root)

    def test_manifest_requires_every_document_below_a_scanned_root(self) -> None:
        source = "```ko\nseiyaku A {}\n```\n"
        self.write_document("specs/grammar.md", source)
        self.write_document("examples/outside.md", source)
        manifest = self.write_manifest(
            json.dumps(
                {
                    "schema": 2,
                    "normative_grammar": "specs/grammar.md",
                    "source_roots": ["specs"],
                    "source_documents": [
                        "specs/grammar.md",
                        "examples/outside.md",
                    ],
                }
            )
        )

        with self.assertRaisesRegex(
            DOCS.DocumentationCheckError, "every source_document.*uncovered"
        ):
            DOCS.load_document_set(manifest, self.root)

    def test_each_inventoried_document_must_contain_source(self) -> None:
        grammar = self.write_document(
            "specs/grammar.md", "```kotodama\nseiyaku A {}\n```\n"
        )
        empty = self.write_document("specs/examples.md", "# No source\n")
        document_set = DOCS.DocumentSet(
            grammar=grammar.relative_to(self.root),
            documents=(grammar.relative_to(self.root), empty.relative_to(self.root)),
        )
        with self.assertRaisesRegex(
            DOCS.DocumentationCheckError, "contain no Kotodama source"
        ):
            DOCS.collect_source_fences(document_set, self.root)

    def test_compiler_checks_and_builds_every_deployable_source(self) -> None:
        fences = (
            DOCS.SourceFence(Path("grammar.md"), 4, 5, "seiyaku A {}\n", False),
            DOCS.SourceFence(Path("examples.md"), 8, 9, "誓約 B {}\n", True),
            DOCS.SourceFence(Path("modules.md"), 12, 13, "module Shared {}\n", False),
        )
        calls: list[tuple[list[str], str]] = []

        def run(
            command: list[str], **kwargs: object
        ) -> subprocess.CompletedProcess[str]:
            source = Path(command[-1]).read_text(encoding="utf-8")
            calls.append((command, source))
            return subprocess.CompletedProcess(command, 0, "checked", "")

        with mock.patch.object(DOCS.subprocess, "run", side_effect=run):
            DOCS.compile_source_fences(fences, Path("/bin/koto"), self.root, 5)

        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[0][0][1:2], ["build"])
        self.assertNotIn("--zk", calls[0][0])
        self.assertEqual(calls[1][0][1:2], ["build"])
        self.assertIn("--zk", calls[1][0])
        self.assertEqual(calls[1][1], "誓約 B {}\n")
        self.assertEqual(calls[2][0][1:2], ["check"])
        self.assertEqual(calls[2][1], "module Shared {}\n")

    def test_bundle_compiles_under_one_root_and_requires_every_companion(self) -> None:
        source = (
            "// file: app.ko\n"
            'seiyaku A { include "./parts/helper.ko"; }\n'
            "// file: parts/helper.ko\n"
            "fn answer() -> int { 42 }\n"
        )
        fences = DOCS.extract_source_fences(
            Path("bundle.md"), f"```kotodama bundle zk\n{source}```\n"
        )
        self.assertTrue(fences[0].bundle)
        self.assertTrue(fences[0].zk)
        calls = []

        def run(command: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
            source_root = Path(command[command.index("--source-root") + 1])
            self.assertEqual(Path(command[-1]), source_root / "app.ko")
            self.assertEqual(command[1], "build")
            self.assertIn("--zk", command)
            companion = source_root / "parts/helper.ko"
            present = companion.exists()
            if present:
                self.assertEqual(companion.read_text(), "fn answer() -> int { 42 }\n")
            calls.append(present)
            return subprocess.CompletedProcess(command, 0 if present else 1, "", "")

        with mock.patch.object(DOCS.subprocess, "run", side_effect=run):
            DOCS.compile_source_fences(fences, Path("/bin/koto"), self.root, 5)
        self.assertEqual(calls, [True, False])

    def test_bundle_rejects_hidden_unused_companions_and_failed_compiler_probes(self) -> None:
        source = "// file: app.ko\nseiyaku A {}\n// file: hidden.ko\ninvalid source\n"
        fence = DOCS.SourceFence(Path("bundle.md"), 1, 2, source, False, True)
        for missing_result, message in (
            (subprocess.CompletedProcess([], 0, "", ""), "outside the compiled"),
            (OSError("compiler unavailable"), "failed to verify bundle"),
            (subprocess.TimeoutExpired("koto", 5), "failed to verify bundle"),
        ):
            with self.subTest(message=message), mock.patch.object(
                DOCS.subprocess, "run", side_effect=[
                    subprocess.CompletedProcess([], 0, "", ""), missing_result,
                ],
            ), self.assertRaisesRegex(DOCS.DocumentationCheckError, message):
                DOCS.compile_source_fences([fence], Path("/bin/koto"), self.root, 5)

    def test_bundle_rejects_escaping_duplicate_empty_and_unmarked_sources(self) -> None:
        invalid = (
            "// file: ../escape.ko\nseiyaku A {}\n",
            "// file: /absolute.ko\nseiyaku A {}\n",
            "// file: nested/../escape.ko\nseiyaku A {}\n",
            "// file: nested//app.ko\nseiyaku A {}\n",
            "// file: C:\\app.ko\nseiyaku A {}\n",
            "// file: app.ko\nseiyaku A {}\n// file: app.ko\nmodule B {}\n",
            "// file: app.ko\n",
            "seiyaku Unmarked {}\n// file: app.ko\nseiyaku A {}\n",
        )
        for source in invalid:
            with self.subTest(source=source), self.assertRaises(DOCS.DocumentationCheckError):
                DOCS.extract_source_fences(Path("bundle.md"), f"```ko bundle\n{source}```\n")

    def test_compiler_deduplicates_identical_sources_by_execution_mode(self) -> None:
        fences = (
            DOCS.SourceFence(Path("one.md"), 1, 2, "seiyaku A {}\n", False),
            DOCS.SourceFence(Path("two.md"), 4, 5, "seiyaku A {}\n", False),
            DOCS.SourceFence(Path("zk.md"), 7, 8, "seiyaku A {}\n", True),
        )

        with mock.patch.object(
            DOCS.subprocess,
            "run",
            return_value=subprocess.CompletedProcess([], 0, "", ""),
        ) as run:
            DOCS.compile_source_fences(fences, Path("/bin/koto"), self.root, 5)

        self.assertEqual(run.call_count, 2)

    def test_execution_error_skips_bundle_probes_and_keeps_later_diagnostics(self) -> None:
        source = "// file: app.ko\nseiyaku A {}\n// file: lib.ko\nmodule Lib {}\n"
        fences = (
            DOCS.SourceFence(Path("one.md"), 1, 2, source, False, True),
            DOCS.SourceFence(Path("two.md"), 3, 4, source, False, True),
            DOCS.SourceFence(Path("last.md"), 5, 6, "module Last {}\n", False),
        )
        results = [OSError("unavailable"), subprocess.CompletedProcess([], 1, "", "")]
        with mock.patch.object(DOCS.subprocess, "run", side_effect=results), self.assertRaises(
            DOCS.DocumentationCheckError
        ) as caught:
            DOCS.compile_source_fences(fences, Path("/bin/koto"), self.root, 5)
        self.assertEqual(
            str(caught.exception),
            "one.md:1, two.md:3: failed to execute koto: unavailable\n\n"
            "last.md:5 (source starts at line 6) failed `koto check`:\nkoto produced no diagnostics",
        )

    def test_codegen_failures_are_aggregated_with_document_locations(self) -> None:
        fences = (
            DOCS.SourceFence(Path("grammar.md"), 4, 5, "seiyaku A {}\n", False),
        )

        def fail_build(
            command: list[str], **kwargs: object
        ) -> subprocess.CompletedProcess[str]:
            if command[1] == "build":
                return subprocess.CompletedProcess(
                    command, 1, "", "K5001: assembler rejected source"
                )
            return subprocess.CompletedProcess(command, 0, "", "")

        with mock.patch.object(
            DOCS.subprocess, "run", side_effect=fail_build
        ), self.assertRaises(DOCS.DocumentationCheckError) as caught:
            DOCS.compile_source_fences(fences, Path("/bin/koto"), self.root, 5)

        message = str(caught.exception)
        self.assertIn("grammar.md:4", message)
        self.assertIn("failed `koto build`", message)
        self.assertIn("K5001", message)

    def test_compiler_failures_are_aggregated_with_document_locations(self) -> None:
        fences = (
            DOCS.SourceFence(Path("grammar.md"), 4, 5, "bad one\n", False),
            DOCS.SourceFence(Path("examples.md"), 8, 9, "bad two\n", False),
        )

        def fail(
            command: list[str], **kwargs: object
        ) -> subprocess.CompletedProcess[str]:
            return subprocess.CompletedProcess(command, 1, "", "K1001: invalid source")

        with mock.patch.object(
            DOCS.subprocess, "run", side_effect=fail
        ), self.assertRaises(DOCS.DocumentationCheckError) as caught:
            DOCS.compile_source_fences(fences, Path("/bin/koto"), self.root, 5)

        message = str(caught.exception)
        self.assertIn("grammar.md:4", message)
        self.assertIn("examples.md:8", message)
        self.assertEqual(message.count("K1001"), 2)

    def test_checked_in_inventory_covers_all_current_v1_sources(self) -> None:
        document_set = DOCS.load_document_set(
            ROOT / DOCS.DEFAULT_MANIFEST, ROOT
        )
        fences = DOCS.collect_source_fences(document_set, ROOT)

        self.assertEqual(
            document_set.grammar, Path("specs/kotodama_grammar.md")
        )
        self.assertEqual(
            document_set.documents,
            (
                Path("specs/kotodama_grammar.md"),
                Path("specs/kotodama_examples.md"),
            ),
        )
        self.assertEqual(
            document_set.source_roots,
            (Path("docs"), Path("specs")),
        )
        fence_documents = {fence.document for fence in fences}
        self.assertEqual(
            fence_documents,
            {
                Path("specs/kotodama_grammar.md"),
                Path("specs/kotodama_examples.md"),
                Path("specs/kotodama_numeric_v1.md"),
                Path("specs/kotodama_verification.md"),
            },
        )
        self.assertTrue(set(document_set.documents).issubset(fence_documents))


if __name__ == "__main__":
    unittest.main()
