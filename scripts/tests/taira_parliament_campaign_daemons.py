#!/usr/bin/env python3
"""Build the ordinary and single-local-genesis daemons for the Parliament integration test."""
import argparse
from contextlib import contextmanager
import fcntl
import difflib
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import time
from pathlib import Path

PIN_FILE = Path("crates/iroha_core/src/runtime/sorafs_repair.rs")
TEST_CHAIN = "00000000-0000-0000-0000-000000000000"
RELEASE_CHAIN = "fc56984b-2be7-431d-840e-21514d1883f0"
RELEASE_NETWORK = "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91"
# Both daemons are local builds of a commit plus candidate patches, from an export without
# .git, so build-support cannot read a revision and would compile "unknown", which irohad
# refuses at startup. Name the explicit development identity instead of claiming the commit.
LOCAL_BUILD_IDENTITY = "local-fast-build"


def rebind(original: str, chain: str, network: str) -> str:
    """Replace the two exact, reviewed constants for the disposable test network."""
    if chain != TEST_CHAIN or not re.fullmatch("[0-9a-f]{64}", network):
        raise ValueError("expected the test-network chain and its 32-byte genesis identity")
    if network in (RELEASE_NETWORK, "0" * 64):
        raise ValueError("expected a distinct disposable genesis")
    pattern = r"(pub\(super\) const TAIRA_NETWORK: \[u8; 32\] = \[)([^\]]+)(\];)"
    matches = list(re.finditer(pattern, original))
    if len(matches) != 1:
        raise ValueError("expected one reviewed TAIRA_NETWORK definition")
    match = matches[0]
    values = re.findall(r"0x([0-9a-f]{2})", match[2])
    if "".join(values) != RELEASE_NETWORK or re.sub(r"0x[0-9a-f]{2}|[\s,]", "", match[2]):
        raise ValueError("unexpected source of the release genesis pin")
    body = iter(bytes.fromhex(network))
    replacement = re.sub(r"0x[0-9a-f]{2}", lambda _: f"0x{next(body):02x}", match[2])
    result = original[:match.start(2)] + replacement + original[match.end(2):]
    declaration = f'pub(super) const TAIRA_CHAIN: &str = "{RELEASE_CHAIN}";'
    if result.count(declaration) != 1:
        raise ValueError("unexpected source of the release chain pin")
    return result.replace(declaration, declaration.replace(RELEASE_CHAIN, chain))


def digest(path: Path) -> str:
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def inventory(root: Path) -> dict:
    """Hash bytes, symlink targets, and executable bits throughout the exported source."""
    entries = {}
    def fail(error):
        raise error

    for base, directories, files in os.walk(root, followlinks=False, onerror=fail):
        for name in [*directories, *files]:
            path = Path(base, name)
            info = path.lstat()
            key = path.relative_to(root).as_posix()
            if stat.S_ISLNK(info.st_mode):
                entries[key] = ["link", os.readlink(path)]
            elif stat.S_ISDIR(info.st_mode):
                entries[key] = ["directory"]
            elif stat.S_ISREG(info.st_mode):
                # Git records only whether a file is executable, read from the owner bit. The
                # group and other bits come from the umask of whichever process extracted the
                # archive, so they are not part of the source identity.
                entries[key] = [0o111 if info.st_mode & stat.S_IXUSR else 0, digest(path)]
            else:
                raise ValueError(f"unsupported source entry {key}")
    return entries


def inventory_digest(entries: dict) -> str:
    return hashlib.sha256(json.dumps(entries, separators=(",", ":"), sort_keys=True).encode()).hexdigest()


def patch_inputs(patches):
    """Read once so the exact bytes hashed for this candidate are the bytes applied."""
    result = []
    for patch in patches:
        contents = Path(patch).read_bytes()
        result.append((hashlib.sha256(contents).hexdigest(), contents))
    return result


def _populate(repo: Path, source: Path, commit: str, inputs):
    with subprocess.Popen(["git", "--no-replace-objects", "archive", "--format=tar", commit], cwd=repo,
                          stdout=subprocess.PIPE) as archive:
        subprocess.run(["tar", "-xf", "-", "-C", str(source)], stdin=archive.stdout, check=True)
        if archive.wait() != 0:
            raise ValueError("git archive failed")
    # The exported tree may itself live inside a different project. Apply only to
    # this tree, without discovering any enclosing Git worktree or index.
    env = dict(os.environ, GIT_CEILING_DIRECTORIES=str(source.parent))
    for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
        env.pop(key, None)
    for _, contents in inputs:
        subprocess.run(["git", "apply", "--whitespace=error", "-"], cwd=source, env=env,
                       input=contents, check=True)


@contextmanager
def _locked(path: Path):
    with path.open("a+b") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        yield


def _check_tree(source: Path, expected: dict | str):
    observed = inventory(source)
    if isinstance(expected, str):
        if inventory_digest(observed) != expected:
            raise ValueError(f"source inventory mismatch at {source}")
    elif observed != expected:
        changed = sorted(k for k in observed.keys() | expected.keys() if observed.get(k) != expected.get(k))
        raise ValueError(f"unexpected source differences at {source}: {changed[:20]}")


def _source_directory(cache, commit, identities):
    identity = hashlib.sha256(json.dumps(identities, separators=(",", ":")).encode()).hexdigest()
    return cache / f"{commit[:12]}-{identity[:12]}"


def _read_marker(path, selection):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"incomplete source cache at {path}")
    record = json.loads(path.read_bytes())
    _validate_marker(record, selection, path)
    return record


def _validate_marker(record, selection, path):
    if (not isinstance(record, dict) or set(record) != {*selection, "source_sha256"}
            or any(record[key] != selection[key] for key in ("format", "kind"))
            or not isinstance(record["commit"], str) or not re.fullmatch("[a-f0-9]{40}", record["commit"])
            or not isinstance(record["ordered_patch_sha256"], list)
            or any(not isinstance(h, str) or not re.fullmatch("[a-f0-9]{64}", h)
                   for h in record["ordered_patch_sha256"])
            or not isinstance(record["source_sha256"], str)
            or not re.fullmatch("[a-f0-9]{64}", record["source_sha256"])):
        raise ValueError(f"source marker mismatch at {path}")


def _verify_physical_directory(directory, harness, selection):
    """Trace a migrated harness to its initial commit- and patch-addressed directory."""
    cache = directory.parent
    def original(record):
        return _source_directory(cache, record["commit"], record["ordered_patch_sha256"]) == directory

    if original(harness):
        return
    parents = {}
    for path in directory.glob("harness-history-*.json"):
        if path.is_symlink() or not path.is_file():
            raise ValueError("invalid source migration history")
        event = json.loads(path.read_bytes())
        if (path.name != f"harness-history-{inventory_digest(event)}.json"
                or event.get("physical_source") != str(directory / "harness")):
            raise ValueError("invalid source migration history")
        before, after = event["before"], event["after"]
        _validate_marker(before, selection, path)
        _validate_marker(after, selection, path)
        parents.setdefault(inventory_digest(after), []).append(before)
    queue, seen = [harness], set()
    while queue:
        record = queue.pop()
        if original(record):
            return
        key = inventory_digest(record)
        if key not in seen:
            seen.add(key)
            queue.extend(parents.get(key, []))
    raise ValueError("no authenticated source history connects the marker to the physical directory")


def _verify_base(repo, old, new):
    if old == new:
        return
    if os.environ.get("TAIRA_PARLIAMENT_REUSE_BASE") != old:
        raise ValueError("base migration requires TAIRA_PARLIAMENT_REUSE_BASE to match the previous commit")
    cmd = ["git", "--no-replace-objects", "merge-base", "--is-ancestor", old, new]
    if subprocess.run(cmd, cwd=repo, check=False).returncode:
        raise ValueError(f"requested commit {new} is not a verified Git descendant of {old}")


def _old_inputs(identities):
    folder = Path(os.environ.get("TAIRA_PARLIAMENT_REUSE_INPUTS", ""))
    if not folder.is_absolute() or not folder.is_dir() or folder.is_symlink():
        raise ValueError("migration requires the absolute frozen previous input directory")
    sums = folder / "SHA256SUMS"
    if sums.is_symlink() or not sums.is_file():
        raise ValueError("missing frozen SHA256SUMS")
    patches = {}
    names = set()
    for line in sums.read_text().splitlines():
        match = re.fullmatch(r"([a-f0-9]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)", line)
        if not match or match[2] in names:
            raise ValueError("invalid or duplicate frozen manifest entry")
        expected, name = match.groups()
        names.add(name)
        path = folder / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"missing frozen input {name}")
        contents = path.read_bytes()
        if hashlib.sha256(contents).hexdigest() != expected:
            raise ValueError(f"frozen input digest mismatch at {name}")
        if name.endswith(".patch"):
            patches[expected] = contents
    if sorted(identities) != sorted(patches):
        raise ValueError("frozen patch inventory differs from previous source marker")
    return [(h, patches[h]) for h in identities]


def _publish(path, record):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as stream:
        temp = Path(stream.name)
        try:
            json.dump(record, stream, sort_keys=True)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        except BaseException:
            temp.unlink()
            raise
    try:
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)


def _replace_entry(destination, staged, row, temp):
    if row == ["directory"]:
        destination.mkdir(mode=0o700)
        return
    old_stamp = destination.lstat().st_mtime_ns if os.path.lexists(destination) else 0
    if row[0] == "link":
        temp.symlink_to(os.readlink(staged))
    else:
        shutil.copy(staged, temp)
    stamp = max(time.time_ns(), old_stamp + 1)
    os.utime(temp, ns=(stamp, stamp), follow_symlinks=False)
    if temp.lstat().st_mtime_ns < stamp:
        raise ValueError(f"could not set fresh timestamp at {destination}")
    temp.replace(destination)


def _transition(repo, source, marker, selection, inputs):
    """Authenticate both exports, then journal and roll forward individual source changes."""
    directory = source.parent
    live = _read_marker(marker, selection)
    journal_path = directory / f"{source.name}-transition.json"
    if journal_path.is_symlink():
        raise ValueError("invalid source migration journal")
    pending = json.loads(journal_path.read_bytes()) if journal_path.exists() else None
    old = pending["before"] if pending else live
    _validate_marker(old, selection, marker)
    _verify_base(repo, old["commit"], selection["commit"])
    previous_inputs = _old_inputs(old["ordered_patch_sha256"])
    with tempfile.TemporaryDirectory(prefix=".migration-", dir=directory) as tmp:
        work = Path(tmp)
        previous, proposed = work / "previous", work / "proposed"
        previous.mkdir()
        proposed.mkdir()
        _populate(repo, previous, old["commit"], previous_inputs)
        old_rows = inventory(previous)
        if inventory_digest(old_rows) != old["source_sha256"]:
            raise ValueError("previous independently staged source differs from marker")
        _populate(repo, proposed, selection["commit"], inputs)
        new_rows = inventory(proposed)
        new = dict(selection, source_sha256=inventory_digest(new_rows))
        observed = inventory(source)
        if live != old and (not pending or live != new):
            raise ValueError("migration marker does not match the recorded transaction")
        changed = sorted(key for key in old_rows.keys() | new_rows.keys()
                         if old_rows.get(key) != new_rows.get(key))
        for key in changed:
            a, b = old_rows.get(key), new_rows.get(key)
            if a and b and (a == ["directory"]) != (b == ["directory"]):
                raise ValueError(f"directory type change requires a fresh cache: {key}")
        # A prior interrupted attempt can only have installed a subset of exact new
        # entries. Any difference outside the authenticated delta is foreign.
        for key in observed.keys() | old_rows.keys() | new_rows.keys():
            actual = observed.get(key)
            if actual != old_rows.get(key) and (not pending or actual != new_rows.get(key)):
                raise ValueError(f"source inventory mismatch at {source / key}")
        transaction = dict(before=old, after=new, physical_source=str(source), changed_paths=changed)
        if pending and pending != transaction:
            raise ValueError("pending migration differs from requested candidate")
        if not pending:
            _publish(journal_path, transaction)
        for key in sorted(changed, key=lambda k: k.count("/"), reverse=True):
            if key not in new_rows and key in observed:
                path = source / key
                if old_rows[key] == ["directory"]:
                    path.rmdir()
                else:
                    path.unlink()
        for key in sorted(changed, key=lambda k: k.count("/")):
            if key in new_rows and observed.get(key) != new_rows[key]:
                _replace_entry(source / key, proposed / key, new_rows[key], work / "replacement")
        _check_tree(source, new_rows)
        history = directory / f"{source.name}-history-{inventory_digest(transaction)}.json"
        if history.exists():
            if history.is_symlink() or json.loads(history.read_bytes()) != transaction:
                raise ValueError("conflicting source migration history")
        else:
            _publish(history, transaction)
        _publish(marker, new)
        journal_path.unlink()
        return new


def _materialize(repo, source, marker, selection, inputs, migrate):
    directory = source.parent
    if os.path.lexists(source) or os.path.lexists(marker):
        if source.is_symlink() or not source.is_dir():
            raise ValueError(f"incomplete source cache at {source}")
        marked = _read_marker(marker, selection)
        pending = os.path.lexists(directory / f"{source.name}-transition.json")
        if pending or any(marked[k] != v for k, v in selection.items()):
            if not migrate:
                raise ValueError(f"source marker mismatch at {source}")
            return _transition(repo, source, marker, selection, inputs)["source_sha256"]
        _check_tree(source, marked["source_sha256"])
        return marked["source_sha256"]
    if migrate and source.name == "harness":
        raise ValueError("explicit cache reuse requires a complete previous harness")
    with tempfile.TemporaryDirectory(prefix=f".prepare-{source.name}-", dir=directory) as tmp:
        staging = Path(tmp) / source.name
        staging.mkdir(mode=0o700)
        _populate(repo, staging, selection["commit"], inputs)
        wanted = inventory_digest(inventory(staging))
        staging.rename(source)
        _publish(marker, dict(selection, source_sha256=wanted))
    return wanted


@contextmanager
def stable_source(repo: Path, cache: Path, commit: str, patches: list[Path], kind: str):
    """Lease a verified source, optionally migrating one explicit physical cache in place."""
    if not re.fullmatch("[0-9a-f]{40}", commit) or kind not in ("harness", "daemon"):
        raise ValueError("expected a full immutable source commit and harness or daemon kind")
    if not Path(cache).is_absolute():
        raise ValueError("source cache path must be absolute")
    repo, cache = Path(repo), Path(cache).resolve()
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    inputs = patch_inputs(patches)
    identities = [item[0] for item in inputs]
    reuse = os.environ.get("TAIRA_PARLIAMENT_REUSE_SOURCE")
    directory = _source_directory(cache, commit, identities)
    if reuse:
        directory = Path(reuse)
        if (directory.parent != cache or directory.is_symlink() or not directory.is_dir()
                or not re.fullmatch(r"[a-f0-9]{12}-[a-f0-9]{12}", directory.name)):
            raise ValueError("expected an existing physical candidate directly inside the source cache")
    else:
        directory.mkdir(mode=0o700, exist_ok=True)
    source = directory / kind
    marker = directory / f"{kind}.json"
    selection = dict(format=1, commit=commit, ordered_patch_sha256=identities, kind=kind)
    with _locked(directory / f"{kind}.lock"):
        if reuse:
            harness_selection = dict(selection, kind="harness")
            harness = _read_marker(directory / "harness.json", harness_selection)
            _verify_physical_directory(directory, harness, harness_selection)
        if reuse and kind == "daemon":
            if (harness["commit"] != commit or harness["ordered_patch_sha256"] != identities
                    or os.path.lexists(directory / "harness-transition.json")):
                raise ValueError("select the corrected harness before the paired daemon")
        if reuse and kind == "harness":
            # A daemon lease can be nested under the harness lease during a run.
            # Hold both only while making the change, then release the daemon lock.
            with _locked(directory / "daemon.lock"):
                wanted = _materialize(repo, source, marker, selection, inputs, True)
                if os.path.lexists(directory / "daemon") or os.path.lexists(directory / "daemon.json"):
                    daemon = _materialize(repo, directory / "daemon", directory / "daemon.json",
                                          dict(selection, kind="daemon"), inputs, True)
                    if daemon != wanted:
                        raise ValueError("paired daemon source differs from the selected harness")
        else:
            wanted = _materialize(repo, source, marker, selection, inputs, False)
            if reuse and kind == "daemon" and wanted != harness["source_sha256"]:
                raise ValueError("paired daemon source differs from the selected harness")
        try:
            yield source
        finally:
            _check_tree(source, wanted)


def _write_pin(path: Path, contents: str):
    """Force a new source timestamp even when the release text already matches."""
    old = path.stat().st_mtime_ns
    path.write_text(contents)
    stamp = max(time.time_ns(), old + 1)
    os.utime(path, ns=(stamp, stamp))
    if path.stat().st_mtime_ns <= old:
        raise ValueError("pin file system did not preserve a fresh timestamp")


def _check_core_build(log: Path, source: Path):
    wanted = source / "crates/iroha_core/Cargo.toml"
    with log.open(encoding="utf-8", errors="replace") as lines:
        for line in lines:
            if not line.startswith("{"):
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if (msg.get("reason") == "compiler-artifact" and msg.get("fresh") is False
                    and msg.get("target", {}).get("name") == "iroha_core"
                    and msg.get("manifest_path") == str(wanted)):
                return
    raise ValueError(f"Cargo did not record a newly compiled iroha_core from {source}; see {log}")


def _check_identity(binary: Path):
    """Refuse an executable whose embedded identity irohad would reject, before any validator starts."""
    shown = subprocess.check_output([str(binary), "--version"], text=True, timeout=120)
    if f"(source {LOCAL_BUILD_IDENTITY})" not in shown:
        raise ValueError(f"{binary.name} does not embed the {LOCAL_BUILD_IDENTITY} identity: {shown.strip()!r}")


def build(repo: Path, out: Path, commit: str, chain: str, network: str, patches: list[Path]) -> None:
    if not out.is_absolute() or not out.parent.is_dir() or out.exists():
        raise ValueError("choose a fresh absolute artifact directory under an existing private parent")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    jobs = int(os.environ.get("CARGO_BUILD_JOBS", "6"))
    if not target.is_absolute() or not target.is_dir() or not 1 <= jobs <= 6:
        raise ValueError("requires an absolute warm CARGO_TARGET_DIR and one to six jobs")
    cache = Path(os.environ["TAIRA_PARLIAMENT_SOURCE_CACHE"])
    out.mkdir(mode=0o700)
    env = dict(os.environ, RUSTC_WRAPPER="", CARGO_BUILD_RUSTC_WRAPPER="", CARGO_NET_OFFLINE="true",
               CARGO_BUILD_JOBS=str(jobs), CARGO_INCREMENTAL="0", VERGEN_GIT_SHA=LOCAL_BUILD_IDENTITY)
    # A sealed release marker cannot accompany the development identity.
    env.pop("IROHA_GIT_COMMIT_HASH", None)
    command = ["nice", "-n", "10", "cargo", "build", "--locked", "--offline", "--release",
               "--message-format=json-render-diagnostics", "-p", "irohad", "--bin", "iroha3d"]
    with stable_source(repo, cache, commit, patches, "daemon") as source, _locked(cache / "daemon-build.lock"):
        # Under the lease, bind the retained manifest to the marker's actual applied bytes.
        marked = json.loads((source.parent / "daemon.json").read_bytes())
        applied = [dict(name=Path(p).name, sha256=h) for p, h in zip(patches, marked["ordered_patch_sha256"], strict=True)]
        pins = source / PIN_FILE
        release = pins.read_text()
        fixture = rebind(release, chain, network)
        before = inventory(source)
        expected = dict(before)
        expected[PIN_FILE.as_posix()] = [before[PIN_FILE.as_posix()][0], hashlib.sha256(fixture.encode()).hexdigest()]
        manifest = dict(commit=commit, candidate_patches=applied, chain=chain, network=network, command=command,
                        source=str(source), release_incremental=0, release_source_sha256=marked["source_sha256"],
                        fixture_source_sha256=inventory_digest(expected), changed_path=str(PIN_FILE),
                        build_identity=LOCAL_BUILD_IDENTITY)
        try:
            for name, contents, wanted in [("release", release, before), ("fixture", fixture, expected)]:
                _write_pin(pins, contents)
                log_path = out / f"{name}-build.log"
                with log_path.open("xb") as log:
                    subprocess.run(command, cwd=source, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
                _check_core_build(log_path, source)
                _check_tree(source, wanted)
                binary = out / f"iroha3d-{name}"
                shutil.copy2(target / "release/iroha3d", binary)
                _check_identity(binary)
                manifest[f"{name}_sha256"] = digest(binary)
                manifest[f"{name}_iroha_core_recompiled"] = True
        finally:
            # On build failure restore only a pin the helper wrote. A foreign change
            # remains for diagnosis and the stable-source inventory refuses the cache.
            if pins.read_text() in (release, fixture):
                _write_pin(pins, release)
        if manifest["release_sha256"] == manifest["fixture_sha256"]:
            raise ValueError("identical executables cannot demonstrate the deployment control")
        (out / "identity.diff").write_text("".join(difflib.unified_diff(
            release.splitlines(keepends=True), fixture.splitlines(keepends=True),
            fromfile=f"a/{PIN_FILE}", tofile=f"b/{PIN_FILE}")))
        (out / "source-manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--chain", required=True)
    parser.add_argument("--network-hex", required=True)
    parser.add_argument("--source-patch", action="append", default=[], type=Path)
    args = parser.parse_args()
    build(args.repo, args.out, args.commit, args.chain, args.network_hex, args.source_patch)
