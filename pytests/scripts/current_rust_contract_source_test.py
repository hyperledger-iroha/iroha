"""Check the SDK fixture's transitive inputs without building the compiler."""

from contextlib import closing
from pathlib import Path
import tempfile
import unittest

from scripts import regenerate_current_rust_contract_artifact as generator


class CurrentRustContractSourceTests(unittest.TestCase):
    def test_fixture_binds_current_compiler_and_parser_sources(self) -> None:
        fixture = generator._load_json_strict(
            generator.REPOSITORY_ROOT / generator.FIXTURE_PATH, "current Rust fixture"
        )
        git = generator._snapshot_file(generator._default_git_path(), "Git", executable=True)
        with tempfile.TemporaryDirectory() as directory, closing(
            generator._bind_directory(Path(directory).resolve(), "fixture check")
        ) as stage:
            closure = generator._source_closure(git, generator._hermetic_environment(stage))
        self.assertEqual(
            fixture["source_provenance"],
            generator._source_provenance(closure),
            "Regenerate the JavaScript fixture with a fresh koto using "
            "scripts/regenerate_current_rust_contract_artifact.py.",
        )
