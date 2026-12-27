"""Exercise checksum-bound archive citations without rewriting the sources."""

import hashlib
import importlib.util
import sys
from pathlib import Path

import pytest


SPEC = importlib.util.spec_from_file_location(
    "check_md_links", Path(__file__).resolve().parents[1] / "check_md_links.py"
)
links = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(links)


def test_front_matter_requires_a_complete_leading_header():
    header = "\n<!-- notice -->\n<!--\nmore\n-->\n---\nid: old\nid: 'new'\nslug: x:y\n"
    assert links.extract_front_matter(header + "---\n") == {"id": "new", "slug": "x:y"}
    assert links.extract_front_matter(header) == {}
    assert links.extract_front_matter("body\n" + header + "---\n") == {}


def test_document_ids_prefer_relative_then_global_then_leaf(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    root = Path("docs")
    nested = root / "guide"
    page = nested / "README.md"
    nested.mkdir(parents=True)
    page.write_text("---\nid: ../alias\nslug: /api/page\n---\n")
    other = root / "other.mdx"
    other.write_text("---\nid: alias\n---\n")
    mapping = links.build_doc_id_map(root)
    assert set(mapping) == {"guide/README", "guide", "guide/alias", "alias", "api/page", "other"}
    assert mapping["alias"] == page  # The .md declaration takes precedence over .mdx.
    assert links.normalize_doc_id(r'"..\a\..\b"') == "b"
    assert links.resolve_relative_doc_id("../../alias", "guide") == "alias"
    assert links.find_doc_root(page, [root, nested]) == nested

    maps = {root: {"guide/a/link": page, "a/link": other, "link": root / "leaf.md"}}
    resolve = links.resolve_doc_id_target
    assert resolve(page, "a/link", [root], maps) == page
    assert resolve(page, "/a/link", [root], maps) == other
    assert resolve(page, "b/link", [root], maps) == root / "leaf.md"
    assert resolve(page, "./link.md", [root], maps) is None


@pytest.fixture
def archive(tmp_path, monkeypatch):
    docs = tmp_path / "docs"
    package = docs / "validation/parliament_ballot_example"
    package.mkdir(parents=True)
    record = package / "README.md"
    record.write_text("[script](task.py) and [receipt](receipt.json)\n")
    script = package / "task.py.template"
    script.write_text("# retained bytes\n")
    receipt_hash = hashlib.sha256(b"original receipt").hexdigest()
    (package / "SHA256SUMS").write_text(
        f"{hashlib.sha256(record.read_bytes()).hexdigest()}  README.md\n"
        f"{hashlib.sha256(script.read_bytes()).hexdigest()}  {script.relative_to(tmp_path)}\n"
        f"{receipt_hash}  receipt.json\n"
    )
    index = docs / "parliament_ballot_evidence_links.md"
    index.write_text(
        f"| [report]({record.relative_to(docs)}) | `task.py` | [file]({script.relative_to(docs)}) |\n"
        f"| [report]({record.relative_to(docs)}) | `receipt.json` | [missing](#missing-original) |\n"
        f"## Missing original\n\n`receipt.json` has digest {receipt_hash}\n"
    )
    monkeypatch.setattr(links, "ROOT", tmp_path)
    monkeypatch.setattr(links, "DOC_ROOTS", (docs,))
    monkeypatch.setattr(sys, "argv", ["check_md_links.py"])
    return package, index


def test_index_resolves_both_manifest_layouts_and_reports_loss(archive, capsys):
    links.main()
    report = capsys.readouterr().out
    assert "Verified 1 relocated archive" in report
    assert "Missing archived original" in report and "receipt.json" in report
    sys.argv.append("--require-archived-originals")
    with pytest.raises(SystemExit, match="1"):
        links.main()
    assert "missing-archived-original" in capsys.readouterr().out


@pytest.mark.parametrize("name", ["README.md", "task.py.template", "SHA256SUMS"])
def test_archive_rejects_modified_or_unbound_files(archive, name):
    package, _ = archive
    (package / name).write_bytes(b"modified")
    with pytest.raises(ValueError, match="archiv"):
        links.archive_references(links.ROOT)


@pytest.mark.parametrize("change", ["unmapped", "unrelated", "broken-index"])
def test_unrelated_broken_links_still_fail(archive, change, capsys):
    _, index = archive
    text = index.read_text()
    if change == "unmapped":
        text = text.split("\n", 1)[1]
    elif change == "unrelated":
        (index.parent / "guide.md").write_text("[same spelling](task.py)")
    else:
        text += "\n[unrelated](task.py)\n"
    index.write_text(text)
    with pytest.raises(SystemExit, match="1"):
        links.main()
    assert "missing-file" in capsys.readouterr().out


@pytest.mark.parametrize(
    "old,new",
    [
        ("`task.py`", "`unknown.py`"),
        ("`task.py`", "`receipt.json`"),
        ("`task.py`", "task.py"),
        ("task.py.template", "../../outside"),
        ("## Missing original", "## Wrong heading"),
        ("`receipt.json` has digest", "`another.json` has digest"),
    ],
)
def test_rejects_invalid_archive_index(archive, old, new):
    _, index = archive
    index.write_text(index.read_text().replace(old, new))
    with pytest.raises(ValueError):
        links.archive_references(links.ROOT)


def test_unverified_copy_cannot_replace_a_missing_original(archive):
    package, _ = archive
    (package / "receipt.json").write_text("other receipt")
    with pytest.raises(ValueError, match="Recheck"):
        links.archive_references(links.ROOT)


def test_archive_rename_needs_matching_source_and_destination_checksums(archive):
    package, index = archive
    renamed = package / "helper.py"
    renamed.write_bytes((package / "task.py.template").read_bytes())
    digest = hashlib.sha256(renamed.read_bytes()).hexdigest()
    manifest = package / "SHA256SUMS"
    manifest.write_text(manifest.read_text() + f"{digest}  helper.py\n")
    index.write_text(index.read_text().replace("task.py.template", "helper.py"))
    with pytest.raises(ValueError, match="Unverified archive rename"):
        links.archive_references(links.ROOT)
    manifest.write_text(manifest.read_text() + f"{digest}  task.py\n")
    references = links.archive_references(links.ROOT)
    assert references[package / "README.md", "task.py"].endswith("/helper.py")


def test_repository_archive_destinations_have_evidence():
    references = links.archive_references(links.ROOT)
    assert sum(destination != "#missing-original" for destination in references.values()) == 28
    assert [original for (_, original), dest in references.items() if dest == "#missing-original"] == [
        "build/build-receipt.json"
    ]
