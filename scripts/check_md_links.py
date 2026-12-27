#!/usr/bin/env python3
"""Validate repository Markdown links and checksum-bound archive citations."""
# Run with Python 3.11+ from a local checkout. No environment variables are
# required. This check reads local files and prints diagnostics only.
import argparse
import hashlib
import re
import sys
import unicodedata
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[1]

LINK_RE = re.compile(r"\[(?:[^\]]+)\]\(([^)]+)\)")
CODE_ANCHOR_RE = re.compile(r"^L\d+(?:C\d+)?(?:-L\d+(?:C\d+)?)?$")
DOC_HEADING_ID_RE = re.compile(r"\s*\{#([A-Za-z0-9_-]+)\}\s*$")
DOC_EXTS = (".md", ".mdx")

DOC_ROOTS = (ROOT / "docs", ROOT / "specs")

SKIP_DIRS = {
    ".cargo",
    ".git",
    ".idea",
    ".vscode",
    "artifacts",
    "build",
    "dist",
    "node_modules",
    "target",
    "target-codex",
    "target_codex",
    "target-snapshot",
    "target-wallet",
    "target_tmp_clippy",
    "target_tmp_sumeragi",
    "tmp",
    "vendor",
}

def should_skip_path(path: Path) -> bool:
    return any(part in SKIP_DIRS for part in path.parts)

def slugify(title: str) -> str:
    # GitHub-like slug: lowercase, remove diacritics, whitespace -> '-', then drop punctuation.
    title = title.strip().lower()
    title = unicodedata.normalize("NFKD", title)
    title = "".join(c for c in title if not unicodedata.combining(c))
    title = re.sub(r"\s+", "-", title)
    cleaned = "".join(c for c in title if c.isalnum() or c == "-")
    return cleaned.strip("-")

def extract_anchors(md: str):
    anchors = set()
    for line in md.splitlines():
        if line.lstrip().startswith('#'):
            # strip leading #'s and whitespace
            stripped = line.lstrip()
            h = stripped[stripped.find(' ') + 1:] if ' ' in stripped else ''
            h = h.strip()
            if h:
                explicit = DOC_HEADING_ID_RE.search(h)
                if explicit:
                    anchors.add(slugify(explicit.group(1)))
                else:
                    anchors.add(slugify(h))
        for match in re.findall(r'<a\s+(?:id|name)=["\']([^"\']+)["\']', line):
            anchors.add(slugify(match.strip()))
    return anchors

def is_external(url: str) -> bool:
    return url.startswith(("http://", "https://", "mailto:", "ftp:"))


def normalize_link(raw: str) -> str:
    raw = raw.strip()
    if raw.startswith("<") and raw.endswith(">"):
        raw = raw[1:-1].strip()
    return raw

def strip_quotes(value: str) -> str:
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
        return value[1:-1].strip()
    return value

def extract_front_matter(text: str) -> dict[str, str]:
    lines = iter(text.splitlines())
    in_comment = False
    for raw in lines:
        line = raw.strip()
        if in_comment or line.startswith("<!--"):
            in_comment = "-->" not in line
        elif line == "---":
            break
        elif line:
            return {}

    data = {}
    for line in lines:
        if line.strip() == "---":
            return data
        key, separator, value = line.partition(":")
        key = key.strip()
        if separator and key in {"id", "slug"}:
            data[key] = strip_quotes(value)
    # Discard partial metadata if the closing delimiter is missing.
    return {}


def _collapse_doc_path(path: PurePosixPath) -> str:
    """Collapse parent segments without walking above the documentation root."""
    parts = []
    for part in path.parts:
        if part == "..":
            if parts:
                parts.pop()
        elif part != "/":
            parts.append(part)
    return "/".join(parts)


def normalize_doc_id(value: str) -> str:
    return _collapse_doc_path(PurePosixPath(strip_quotes(value).replace("\\", "/")))


def resolve_relative_doc_id(path_part: str, base_dir: str) -> str:
    if not path_part:
        return ""
    return _collapse_doc_path(PurePosixPath(base_dir) / path_part)


def iter_md_files(root: Path):
    seen = set()
    for ext in DOC_EXTS:
        for path in root.rglob(f"*{ext}"):
            if should_skip_path(path):
                continue
            if path not in seen:
                seen.add(path)
                yield path

def find_doc_roots():
    return [root for root in DOC_ROOTS if root.is_dir()]

def build_doc_id_map(doc_root: Path):
    mapping = {}
    for doc_path in iter_md_files(doc_root):
        front = extract_front_matter(doc_path.read_text(encoding="utf-8", errors="ignore"))
        relative = doc_path.relative_to(doc_root).with_suffix("")
        parent = relative.parent.as_posix()
        doc_ids = {relative.as_posix()}
        if parent != "." and relative.name.lower() in {"index", "readme"}:
            doc_ids.add(parent)
        for key in ("id", "slug"):
            normalized = normalize_doc_id(front.get(key, ""))
            if normalized:
                if key == "id" and parent != ".":
                    doc_ids.add(f"{parent}/{normalized}")
                doc_ids.add(normalized)
        for doc_id in doc_ids:
            mapping.setdefault(doc_id, doc_path)
    return mapping


def find_doc_root(path: Path, doc_roots):
    roots = (root for root in doc_roots if path.is_relative_to(root))
    return max(roots, key=lambda root: len(root.parts), default=None)


def resolve_path_target(md_path: Path, path_part: str):
    base = (ROOT / path_part.lstrip("/")) if path_part.startswith("/") else (md_path.parent / path_part)
    base = base.resolve()
    if base.exists():
        return base, base
    if path_part.endswith("/"):
        for ext in DOC_EXTS:
            for name in ("index", "README"):
                candidate = base / f"{name}{ext}"
                if candidate.exists():
                    return candidate, base
    if Path(path_part).suffix == "":
        for ext in DOC_EXTS:
            candidate = base.with_suffix(ext)
            if candidate.exists():
                return candidate, base
        for ext in DOC_EXTS:
            for name in ("index", "README"):
                candidate = base / f"{name}{ext}"
                if candidate.exists():
                    return candidate, base
    return None, base

def resolve_doc_id_target(md_path: Path, path_part: str, doc_roots, doc_id_maps):
    normalized = normalize_doc_id(path_part)
    if not normalized or Path(normalized).suffix:
        return None

    # Prefer the document's own root, then try the other roots in their given order.
    doc_root = find_doc_root(md_path, doc_roots)
    roots = [doc_root] if doc_root else []
    roots.extend(root for root in doc_roots if root not in roots)
    relative = ""
    if doc_root and not path_part.startswith("/"):
        rel_dir = md_path.relative_to(doc_root).parent.as_posix()
        relative = resolve_relative_doc_id(path_part, rel_dir)
    candidates = dict.fromkeys(filter(None, (relative, normalized, normalized.rpartition("/")[2])))
    for root in roots:
        doc_map = doc_id_maps.get(root) or {}
        for candidate in candidates:
            if target := doc_map.get(candidate):
                return target
    return None

# Archived reports used paths relative to the original staging directories.
# Only exact source/link pairs in the reader's index may use this resolution.
ARCHIVE_INDEX = Path("docs/parliament_ballot_evidence_links.md")
ARCHIVE_ROW = re.compile(
    r"\| \[[^]]+\]\(([^)]+)\) \| `([^`]+)` \| \[[^]]+\]\(([^)]+)\) \|"
)


def archive_digest(path: Path, root: Path, original: str | None = None) -> str:
    """Find the recorded digest, supporting package- and repo-relative manifests."""
    validation = root / "docs/validation"
    if not path.is_relative_to(validation) or path.resolve() != path:
        raise ValueError(f"Invalid archived path {path}")
    for directory in path.parents:
        if directory == validation:
            break
        manifest = directory / "SHA256SUMS"
        if not manifest.is_file() or manifest.is_symlink():
            continue
        names = {path.relative_to(base).as_posix() for base in (root, directory)}
        lines = manifest.read_text(encoding="utf-8").splitlines()
        for line in lines:
            digest, _, name = line.partition("  ")
            if name in names and re.fullmatch("[0-9a-f]{64}", digest):
                # A different basename requires a manifest entry binding the
                # original source path to the same bytes as the retained copy.
                if original and path.name.removesuffix(".template") != Path(original).name:
                    source = original
                    while source.startswith("../"):
                        source = source[3:]
                    if f"{digest}  {source}" not in lines:
                        raise ValueError(f"Unverified archive rename {original} -> {path}")
                return digest
    raise ValueError(f"No archive checksum for {path}")


def checked_archive_file(path: Path, root: Path, original: str | None = None) -> str:
    """Require a regular archive member whose bytes match its recorded digest."""
    digest = archive_digest(path, root, original)
    if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError(f"Missing or changed archived file {path}")
    return digest


def archive_references(root: Path) -> dict[tuple[Path, str], str]:
    """Validate the reader's index, including the provenance of any missing original."""
    index = root / ARCHIVE_INDEX
    text = index.read_text(encoding="utf-8")
    references = {}
    for row in text.splitlines():
        match = ARCHIVE_ROW.fullmatch(row)
        if not match:
            if row.startswith("| ["):
                raise ValueError(f"Malformed archive index row {row}")
            continue
        record, original, destination = match.groups()
        source = index.parent / record
        if not record.startswith("validation/parliament_ballot_") or source.suffix != ".md":
            raise ValueError(f"Expected a Parliament Markdown record, found {record}")
        checked_archive_file(source, root)
        key = (source, original)
        if key in references or original not in LINK_RE.findall(source.read_text(encoding="utf-8")):
            raise ValueError(f"Duplicate or stale archive index entry {key}")
        if destination == "#missing-original":
            # This is a citation to a documented loss, never a replacement receipt.
            missing = source.parent / original
            digest = archive_digest(missing, root)
            note = text.partition("## Missing original\n")[2]
            if missing.exists() or digest not in note or f"`{original}`" not in note:
                raise ValueError(f"Recheck missing archive receipt {missing}")
        else:
            digest = checked_archive_file(index.parent / destination, root, original)
            staged = source.parent / original
            if staged.exists() and checked_archive_file(staged.resolve(), root) != digest:
                raise ValueError(f"Conflicting staged and archived files for {key}")
        references[key] = destination
    return references


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--require-archived-originals",
        action="store_true",
        help="Fail if an archive citation has only a provenance note for a missing file.",
    )
    args = parser.parse_args()
    try:
        archived = archive_references(ROOT)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    doc_roots = find_doc_roots()
    md_files = [
        path
        for doc_root in doc_roots
        for path in iter_md_files(doc_root)
    ]
    doc_id_maps = {root: build_doc_id_map(root) for root in doc_roots}
    broken = []
    for md_path in md_files:
        text = md_path.read_text(encoding='utf-8', errors='ignore')
        # strip HTML comments to avoid checking commented-out links
        text = re.sub(r"<!--.*?-->", "", text, flags=re.S)
        # precompute anchors for same-file anchor-only links
        self_anchors = extract_anchors(text)
        for m in LINK_RE.finditer(text):
            raw = normalize_link(m.group(1))
            if is_external(raw):
                continue
            # strip query segment
            path_part, hash_part = (raw.split('#', 1) + [''])[:2] if '#' in raw else (raw, '')
            path_part = path_part.split('?', 1)[0]
            if path_part == '' and hash_part:
                # anchor-only
                if slugify(hash_part) not in self_anchors:
                    broken.append((md_path, raw, 'missing-anchor', f"#{hash_part}"))
                continue
            # Use the independently verified destination for this exact citation.
            # Unmapped links, including those in the same record, still resolve
            # relative to the document as usual.
            relocation = archived.get((md_path, raw))
            if relocation is not None:
                path_part, _, hash_part = relocation.partition("#")
                target, base_target = resolve_path_target(ROOT / ARCHIVE_INDEX, path_part or ARCHIVE_INDEX.name)
            else:
                target, base_target = resolve_path_target(md_path, path_part)
            if target is None:
                target = resolve_doc_id_target(md_path, path_part, doc_roots, doc_id_maps)
            if target is None:
                name = base_target.relative_to(ROOT) if base_target.is_relative_to(ROOT) else base_target
                broken.append((md_path, raw, 'missing-file', str(name)))
                continue
            if hash_part:
                # GitHub-style line anchors (e.g., #L123, #L10-L42, #L10C5) are not present in
                # the raw file contents, so treat them as always valid.
                if CODE_ANCHOR_RE.fullmatch(hash_part):
                    continue
                try:
                    ttext = target.read_text(encoding='utf-8', errors='ignore')
                except Exception:
                    broken.append((md_path, raw, 'unreadable-file', str(target)))
                    continue
                anchors = extract_anchors(ttext)
                if slugify(hash_part) not in anchors:
                    name = target.relative_to(ROOT) if target.is_relative_to(ROOT) else target
                    broken.append((md_path, raw, 'missing-anchor', f"{name}#{hash_part}"))
    unavailable = [key for key, target in archived.items() if target == "#missing-original"]
    print(f"Verified {len(archived) - len(unavailable)} relocated archive references.")
    for source, link in unavailable:
        note = f"{ARCHIVE_INDEX}#missing-original"
        print(f"Missing archived original {source.relative_to(ROOT)} -> {link}. See {note}.")
        if args.require_archived_originals:
            broken.append((source, link, "missing-archived-original", note))
    if broken:
        print('Broken links found:')
        for src, raw, kind, info in broken:
            print(f"- {kind}: {src}:{raw} -> {info}")
        sys.exit(1)
    else:
        print('All other local links resolved.' if unavailable else 'No broken local links found.')

if __name__ == '__main__':
    main()
