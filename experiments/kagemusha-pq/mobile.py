#!/usr/bin/env python3
"""Stage the pinned mobile proof backend and a separate wallet copy, entirely offline."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile


EXPERIMENT = Path(__file__).resolve().parent
PACKAGE = "qp-plonky2-1.6.0"
SHA256 = "deab078ff1652d1197e95795445eb4a95f418bd36af90a7faa66f950321130d4"


GOLDILOCKS = "p3-goldilocks-0.8.0"
GOLDILOCKS_SHA256 = "325a854e1232dd1ce270245d9c978b71897c286f072d2fa31740956a800e70c5"


def registry():
    home = os.environ.get("CARGO_HOME") or "~/.cargo"
    return (Path(home).expanduser() / "registry").resolve()


def archive_bytes(archive, *, package=None, checksum=None):
    package = PACKAGE if package is None else package
    checksum = SHA256 if checksum is None else checksum
    if archive is None:
        candidates = sorted((registry() / "cache").glob(f"*/{package}.crate"))
        if len(candidates) != 1:
            hint = " Select it explicitly with --archive" if package == PACKAGE else ""
            raise ValueError(f"Expected one cached crate for {package}.{hint}")
        archive = candidates[0]
    if not archive.is_file():
        raise ValueError("Expected a local .crate file")
    # Hash the exact buffer that will be unpacked, without reopening the archive.
    data = archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != checksum:
        raise ValueError(f"Wrong SHA-256 for {package}")
    return data


def unpack(data, backend, package=None):
    """The pinned crate contains only ordinary files, all below its package root."""
    package = PACKAGE if package is None else package
    backend.mkdir(mode=0o700)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for member in archive:
            parts = member.name.split("/")
            if (len(parts) < 2 or parts[0] != package
                    or any(p in ("", ".", "..") or p.lower() == ".git"
                           or "\\" in p or ":" in p for p in parts)
                    or member.type not in (tarfile.REGTYPE, tarfile.AREGTYPE)
                    or member.issparse()):
                raise ValueError("Unexpected crate member")
            dest = backend.joinpath(*parts[1:])
            dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with archive.extractfile(member) as src, dest.open("xb") as out:
                shutil.copyfileobj(src, out)


def source(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Expected a regular source file at {path}")
    return path.read_bytes()


def write_new(path, data):
    with path.open("xb") as out:
        out.write(data)


def copy_sources(src, dest):
    if src.is_symlink() or not src.is_dir():
        raise ValueError(f"Expected a source directory at {src}")
    dest.mkdir(mode=0o700)
    for item in sorted(src.iterdir()):
        if item.is_dir():
            copy_sources(item, dest / item.name)
        else:
            write_new(dest / item.name, source(item))


def wallet_cargo():
    """Retain the entire resolution except the pinned backend's source and checksum."""
    manifest = source(EXPERIMENT / "Cargo.toml").decode()
    lock = source(EXPERIMENT / "Cargo.lock").decode()
    dependency = 'plonky2 = { package = "qp-plonky2", version = "=1.6.0",'
    relative = 'norito = { path = "../../crates/norito",'
    if manifest.count(dependency) != 1 or manifest.count(relative) != 1 or "[patch." in manifest:
        raise ValueError("Unexpected wallet manifest")
    norito = (EXPERIMENT / "../../crates/norito").resolve(strict=True)
    if not (norito / "Cargo.toml").is_file():
        raise ValueError("Missing local Norito crate")
    # A quoted string with escaped backslashes and quotes is also a TOML basic string.
    absolute = "norito = { path = " + json.dumps(str(norito), ensure_ascii=False) + ","
    manifest = manifest.replace(relative, absolute)
    manifest += f'\n[patch.crates-io]\nqp-plonky2 = {{ path = "../{PACKAGE}" }}\n'
    name = '[[package]]\nname = "qp-plonky2"\n'
    local = name + 'version = "1.6.0"\n'
    locked = (local + 'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
              + f'checksum = "{SHA256}"\n')
    if lock.count(name) != 1 or lock.count(locked) != 1:
        raise ValueError("Wallet lock does not match the pinned backend")
    return manifest.encode(), lock.replace(locked, local).encode()


def fresh_destination(output):
    # Resolve ancestor symlinks before checking the location. Never follow a
    # final symlink, even a dangling one, or reuse an existing empty directory.
    parent = output.parent.resolve(strict=True)
    if output.name in ("", ".", ".."):
        raise ValueError("Expected a fresh staging directory name")
    destination = parent / output.name
    protected = {registry(), EXPERIMENT.parents[1]}
    if destination in protected:
        raise ValueError("Stage outside all checkouts and the Cargo registry")
    for directory in (parent, *parent.parents):
        git = directory / ".git"
        bare = ((directory / "HEAD").is_file() and (directory / "objects").is_dir()
                and (directory / "refs").is_dir())
        if directory in protected or git.exists() or git.is_symlink() or bare:
            raise ValueError("Stage outside all checkouts and the Cargo registry")
    destination.mkdir(mode=0o700)
    return destination


def install_opening_study(wallet, backend):
    """Include the measured algebra in a separate, explicitly requested build."""
    target = backend / "src/plonk/prover"
    target.mkdir(mode=0o700)
    (target / "opening").mkdir(mode=0o700)
    for relative in ("opening.rs", "opening/product.rs", "opening/public.rs"):
        body = source(wallet / "tests" / relative)
        # The staged backend owns its own field and FRI types. Copy only
        # the shared code. Do not ship the dense test or private checker.
        body, marker, _ = body.partition(b"\n#[cfg(test)]\n")
        if not marker or b"use plonky2::" not in body:
            raise ValueError(f"Unknown opening study source layout in {relative}")
        if not body.endswith(b"\n"):
            body += b"\n"
        write_new(target / relative, body.replace(b"use plonky2::", b"use crate::"))


def apply_study_patch(target, patch, env):
    """Apply a regular, local patch inside the new private stage."""
    subprocess.run(
        ["git", "apply", "--no-index", "--whitespace=error", "-"],
        cwd=target, env=env, check=True, input=source(patch),
    )
    if any(path.is_symlink() for path in target.rglob("*")):
        raise ValueError("The study overlay introduced a symbolic link")


def install_fold_study(wallet, backend, env):
    """Check the joint evaluation through the original two FRI denominators."""
    src = EXPERIMENT / "mobile/fold"
    if src.is_symlink() or not src.is_dir():
        raise ValueError("Expected a regular fold overlay directory")
    apply_study_patch(backend, src / "backend.patch", env)
    apply_study_patch(wallet, src / "wallet.patch", env)
    plonk = backend / "src/plonk"
    write_new(plonk / "paired.rs", source(src / "paired.rs"))
    write_new(plonk / "tensor/rotated.rs", source(src / "rotated.rs"))
    write_new(plonk / "tensor/circuit/joint.rs", source(src / "circuit.rs"))
    write_new(wallet / "src/paired_gate_cases.rs", source(src / "gate_tests.rs"))


def install_packed_study(wallet, backend, env):
    """Add two packed Send arguments and the separate return Receive verifier."""
    src = EXPERIMENT / "mobile/packed"
    if src.is_symlink() or not src.is_dir():
        raise ValueError("Expected a regular packed overlay directory")
    apply_study_patch(backend, src / "backend.patch", env)
    apply_study_patch(wallet, src / "wallet.patch", env)
    dest = wallet / "src/recursive/packed"
    dest.mkdir(mode=0o700)
    for name in ("mod", "table", "tree", "fri", "wire", "circuit", "mask_test"):
        write_new(dest / f"{name}.rs", source(src / f"{name}.rs"))
    (dest / "circuit").mkdir(mode=0o700)
    write_new(dest / "circuit/top.rs", source(src / "top.rs"))


def install_mask_study(wallet, backend, env):
    """Add a host-only, post-verification calculation to the rotated fold."""
    src = EXPERIMENT / "mobile/mask"
    if src.is_symlink() or not src.is_dir():
        raise ValueError("Expected a regular mask overlay directory")
    apply_study_patch(backend, src / "backend.patch", env)
    apply_study_patch(wallet, src / "wallet.patch", env)
    write_new(wallet / "src/recursive/coverage.rs", source(src / "coverage.rs"))


def install_hiding_study(wallet, backend, env, *, joint=False):
    """Build one of the isolated WHIR studies on the private tensor stage."""
    src = EXPERIMENT / "mobile/hiding"
    if src.is_symlink() or not src.is_dir():
        raise ValueError("Expected a regular hiding overlay directory")
    study = EXPERIMENT / "mobile/joint" if joint else src
    if study.is_symlink() or not study.is_dir():
        raise ValueError("Expected a regular joint overlay directory")
    gold = wallet.parent / GOLDILOCKS
    unpack(archive_bytes(None, package=GOLDILOCKS, checksum=GOLDILOCKS_SHA256), gold, GOLDILOCKS)
    overlays = [(backend, study / "backend.patch"), (wallet, study / "wallet.patch"),
                (gold, src / "goldilocks.patch")]
    for target, patch in overlays:
        apply_study_patch(target, patch, env)
    write_new(backend / "src/plonk/hiding.rs", source(study / "hiding.rs"))
    adapter = wallet / "hiding"
    adapter.mkdir(mode=0o700)
    copy_sources(src / "src", adapter / "src")
    if joint:
        circuit = backend / "src/plonk/tensor/circuit"
        write_new(circuit / "joint.rs", source(study / "circuit.rs"))
        write_new(wallet / "src/recursive/compact/joint.rs", source(study / "joint.rs"))
        apply_study_patch(adapter, study / "adapter.patch", env)
    norito = (EXPERIMENT / "../../crates/norito").resolve(strict=True)
    template = source(src / "Cargo.toml.in").decode()
    if template.count("@NORITO@") != 1:
        raise ValueError("Unexpected hiding manifest")
    write_new(adapter / "Cargo.toml", template.replace("@NORITO@", json.dumps(str(norito))).encode())
    with (backend / "Cargo.toml").open("a") as out:
        out.write('\n[dependencies.whir-adapter]\npath = "../wallet/hiding"\n')


def stage(output, archive=None, *, opening_study=False, path_study=False,
          direct_study=False, tensor_study=False, hiding_study=False, joint_study=False,
          fold_study=False, mask_study=False, packed_study=False, cycle_study=False,
          padded_study=False, functional_study=False, sealed_study=False, affine_study=False,
          setup_study=False, rank_two_study=False, line_study=False, power_study=False,
          power_sizing=False, monetary_study=False, monetary_sizing=False,
          point_study=False, point_sizing=False, column_study=False, column_sizing=False,
          gap_study=False, gap_sizing=False, quotient_study=False, quotient_sizing=False,
          twin_study=False, twin_sizing=False, route_study=False):
    if sum((path_study, opening_study, direct_study, tensor_study,
            hiding_study, joint_study, fold_study, mask_study, packed_study, cycle_study,
            padded_study, functional_study, sealed_study, affine_study, setup_study,
            rank_two_study, line_study, power_study, power_sizing, monetary_study, monetary_sizing,
            point_study, point_sizing, column_study, column_sizing, gap_study, gap_sizing,
            quotient_study, quotient_sizing, twin_study, twin_sizing, route_study)) > 1:
        raise ValueError("Select only one isolated study")
    twin_sizing = twin_sizing or route_study
    quotient_sizing = quotient_sizing or twin_study or twin_sizing
    gap_study = gap_study or quotient_study
    gap_sizing = gap_sizing or quotient_sizing
    point_study = point_study or column_study or gap_study
    point_sizing = point_sizing or column_sizing or gap_sizing
    manifest, lock = wallet_cargo()
    power_study = power_study or power_sizing
    line_study = line_study or power_study
    rank_two_study = rank_two_study or line_study
    setup_study = setup_study or rank_two_study
    affine_study = affine_study or setup_study
    sealed_study = sealed_study or affine_study
    padded_study = padded_study or functional_study or sealed_study
    cycle_study = cycle_study or padded_study
    packed_study = packed_study or cycle_study
    fold_study = fold_study or mask_study or packed_study
    tensor_study = tensor_study or hiding_study or joint_study or fold_study
    if hiding_study or joint_study:
        if manifest.count(b"[workspace]\n") != 1:
            raise ValueError("Unexpected standalone workspace")
        manifest = manifest.replace(b"[workspace]\n", b'[workspace]\nmembers = ["hiding"]\n')
        manifest += f'p3-goldilocks = {{ path = "../{GOLDILOCKS}" }}\n'.encode()
    data = archive_bytes(archive)
    overlay = EXPERIMENT / "mobile"
    patch = overlay / "backend.patch"
    if overlay.is_symlink() or patch.is_symlink() or not patch.is_file():
        raise ValueError("Missing regular mobile/backend.patch")
    cache = overlay / "cache.patch"
    prover = overlay / "prover.patch"
    source(cache)
    source(prover)
    leaf = overlay / "leaf.patch"
    source(leaf)
    patches = [patch, cache, leaf]
    if opening_study:
        diagnostic = overlay / "opening.patch"
        source(diagnostic)
        patches.append(diagnostic)
    if path_study:
        diagnostic = overlay / "paths.patch"
        source(diagnostic)
        patches.append(diagnostic)
    striped = source(overlay / "striped.rs")
    stripes_test = source(overlay / "stripes_test.rs")
    root = fresh_destination(output)
    try:
        backend = root / PACKAGE
        unpack(data, backend)
        # Do not let a caller's Git directory, index or checkout configuration
        # redirect the patch away from this new, non-repository directory.
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        subprocess.run(
            ["git", "apply", "--no-index", "--whitespace=error", *map(str, patches)],
            cwd=backend, env=env, check=True, stdin=subprocess.DEVNULL,
        )
        if any(path.is_symlink() for path in backend.rglob("*")):
            raise ValueError("The backend overlay introduced a symbolic link")
        write_new(backend / "src/fri/striped.rs", striped)
        # Prover and decoder must sample the exact same canonical words.
        # Only the backend imports its field types from crate::.
        leaf_source = source(EXPERIMENT / "src/multiproof/leaf.rs")
        write_new(backend / "src/fri/leaf.rs", leaf_source.replace(b"use plonky2::", b"use crate::"))
        wallet = root / "wallet"
        wallet.mkdir(mode=0o700)
        copy_sources(EXPERIMENT / "src", wallet / "src")
        copy_sources(EXPERIMENT / "tests", wallet / "tests")
        copy_sources(EXPERIMENT / "examples", wallet / "examples")
        subprocess.run(
            ["git", "apply", "--no-index", "--whitespace=error", str(prover)],
            cwd=wallet, env=env, check=True, stdin=subprocess.DEVNULL,
        )
        if direct_study or tensor_study:
            # These patches target the already staged compact prover and wallet.
            study = "tensor" if tensor_study else "direct"
            for target, name in ((backend, study + "-backend"), (wallet, study + "-wallet")):
                apply_study_patch(target, overlay / (name + ".patch"), env)
            if direct_study:
                copy_sources(overlay / "direct", wallet / "src/recursive/direct")
            else:
                tensor = overlay / "tensor"
                if tensor.is_symlink() or not tensor.is_dir():
                    raise ValueError("Expected a regular tensor overlay directory")
                plonk = backend / "src/plonk"
                (plonk / "tensor").mkdir()
                for name in ("mod.rs", "circuit.rs"):
                    write_new(plonk / "tensor" / name, source(tensor / name))
                write_new(plonk / "dot.rs", source(tensor / "dot.rs"))
                (wallet / "src/multiproof/initial").mkdir()
                write_new(wallet / "src/multiproof/initial/check.rs", source(tensor / "check.rs"))
                write_new(wallet / "tests/tensor_dot.rs", source(tensor / "dot_test.rs"))
        if any(path.is_symlink() for path in wallet.rglob("*")):
            raise ValueError("The prover overlay introduced a symbolic link")
        write_new(wallet / "tests/stripes.rs", stripes_test)
        if opening_study:
            install_opening_study(wallet, backend)
        if path_study:
            write_new(backend / "src/fri/paths.rs", source(overlay / "paths.rs"))
            write_new(wallet / "tests/paths.rs", source(overlay / "paths_test.rs"))
        write_new(wallet / "Cargo.toml", manifest)
        write_new(wallet / "Cargo.lock", lock)
        if joint_study or fold_study:
            apply_study_patch(backend, overlay / "root-pairs.patch", env)
            (backend / "src/plonk/tensor/circuit").mkdir(mode=0o700)
        if fold_study:
            install_fold_study(wallet, backend, env)
        if packed_study:
            install_packed_study(wallet, backend, env)
        if cycle_study:
            cycle = overlay / "cycle"
            if cycle.is_symlink() or not cycle.is_dir():
                raise ValueError("Expected a regular cycle overlay directory")
            apply_study_patch(wallet, cycle / "wallet.patch", env)
        if padded_study:
            padded = overlay / "padded"
            if padded.is_symlink() or not padded.is_dir():
                raise ValueError("Expected a regular padded overlay directory")
            apply_study_patch(backend, padded / "backend.patch", env)
            apply_study_patch(wallet, padded / "wallet.patch", env)
            if not affine_study:
                for name in ("padding.rs", "pad_circuit.rs"):
                    write_new(wallet / "src/recursive/packed" / name, source(padded / name))
        if sealed_study:
            sealed = overlay / "sealed"
            if sealed.is_symlink() or not sealed.is_dir():
                raise ValueError("Expected a regular sealed overlay directory")
            apply_study_patch(wallet, sealed / "wallet.patch", env)
            write_new(wallet / "src/recursive/packed/pair.rs", source(sealed / "pair.rs"))
        if affine_study:
            affine = overlay / "affine"
            if affine.is_symlink() or not affine.is_dir():
                raise ValueError("Expected a regular affine overlay directory")
            apply_study_patch(wallet, affine / "wallet.patch", env)
            for name in ("linear.rs", "opening.rs"):
                write_new(wallet / "src/recursive/packed" / name, source(affine / name))
            (wallet / "src/bin").mkdir()
            write_new(wallet / "src/bin/control-wallet.rs", source(affine / "control-wallet.rs"))
        if setup_study:
            setup = overlay / "setup"
            if setup.is_symlink() or not setup.is_dir():
                raise ValueError("Expected a regular setup overlay directory")
            apply_study_patch(wallet, setup / "wallet.patch", env)
            folder = wallet / "src/recursive/packed"
            write_new(folder / "setup.rs", source(setup / "setup.rs"))
            if rank_two_study:
                rank = overlay / "rank-two"
                if rank.is_symlink() or not rank.is_dir():
                    raise ValueError("Expected a regular rank-two overlay directory")
                apply_study_patch(wallet, rank / "wallet.patch", env)
                write_new(folder / "endpoint.rs", source(rank / "endpoint.rs"))
                if line_study:
                    line = overlay / "line"
                    if line.is_symlink() or not line.is_dir():
                        raise ValueError("Expected a regular line overlay directory")
                    apply_study_patch(wallet, line / "wallet.patch", env)
                    write_new(folder / "line.rs", source(line / "line.rs"))
                    (folder / "line").mkdir()
                    write_new(folder / "line/anchor.rs", source(line / "anchor.rs"))
                    write_new(folder / "line/fold.rs", source(line / "fold.rs"))
                    (folder / "line/anchor").mkdir()
                    write_new(folder / "line/anchor/tests.rs", source(line / "anchor_tests.rs"))
                    write_new(folder / "line/tests.rs", source(line / "tests.rs"))
                    if power_study:
                        power = overlay / "power"
                        if power.is_symlink() or not power.is_dir():
                            raise ValueError("Expected a regular power overlay directory")
                        apply_study_patch(wallet, power / "wallet.patch", env)
                        anchor = folder / "line/anchor"
                        write_new(anchor / "power.rs", source(power / "power.rs"))
                        (anchor / "power").mkdir()
                        for name in ("tree.rs", "sumcheck.rs", "transcript.rs", "tests.rs",
                                     "matrix.rs", "matrix_tests.rs"):
                            write_new(anchor / "power" / name, source(power / name))
                        if power_sizing:
                            apply_study_patch(root, power / "sizing.patch", env)
            else:
                write_new(folder / "endpoint.rs", source(setup / "endpoint.rs"))
                (folder / "endpoint").mkdir()
                write_new(folder / "endpoint/symbolic.rs", source(setup / "symbolic.rs"))
        if monetary_study or monetary_sizing or point_study or point_sizing:
            study = overlay / "monetary"
            if study.is_symlink() or not study.is_dir():
                raise ValueError("Expected a regular monetary overlay directory")
            apply_study_patch(wallet, study / "wallet.patch", env)
            relation = wallet / "src/relation"
            (relation / "direct").mkdir(parents=True)
            write_new(relation / "direct.rs", source(study / "direct.rs"))
            for name in ("kernel.rs", "graph.rs", "reduce.rs", "direct_lattice.rs", "tests.rs"):
                write_new(relation / "direct" / name, source(study / name))
            (wallet / "src/recursive").mkdir(exist_ok=True)
            write_new(wallet / "src/recursive/whole.rs", source(study / "whole.rs"))
            if monetary_sizing:
                apply_study_patch(wallet, study / "sizing.patch", env)
                folder = wallet / "src/recursive/whole"
                folder.mkdir()
                write_new(folder / "measure.rs", source(study / "measure.rs"))
        if point_study or point_sizing:
            point = overlay / "point"
            if point.is_symlink() or not point.is_dir():
                raise ValueError("Expected a regular point overlay directory")
            apply_study_patch(wallet, point / "wallet.patch", env)
            folder = wallet / "src/recursive/whole"
            folder.mkdir()
            for name in ("point.rs", "reference.rs"):
                write_new(folder / name, source(point / name))
            if point_sizing:
                write_new(folder / "measure.rs", source(overlay / "monetary/measure.rs"))
                apply_study_patch(wallet, point / "sizing.patch", env)
                for name in ("project.rs", "stride.rs"):
                    write_new(folder / name, source(point / name))
        if gap_study or gap_sizing:
            gap = overlay / "gap"
            if gap.is_symlink() or not gap.is_dir():
                raise ValueError("Expected a regular gap overlay directory")
            apply_study_patch(wallet, gap / "wallet.patch", env)
            folder = wallet / "src/recursive/whole"
            (folder / "gap").mkdir()
            write_new(folder / "gap.rs", source(gap / "gap.rs"))
            write_new(folder / "gap/reader.rs", source(gap / "reader.rs"))
            if gap_sizing:
                apply_study_patch(wallet, gap / "sizing.patch", env)
                write_new(folder / "gap/circuit.rs", source(gap / "circuit.rs"))
                write_new(folder / "monomial.rs", source(gap / "monomial.rs"))
            if quotient_study or quotient_sizing:
                quotient = overlay / "quotient"
                if quotient.is_symlink() or not quotient.is_dir():
                    raise ValueError("Expected a regular quotient overlay directory")
                apply_study_patch(wallet, quotient / "wallet.patch", env)
                write_new(folder / "gap/quotient.rs", source(quotient / "quotient.rs"))
                if quotient_sizing:
                    apply_study_patch(wallet, quotient / "sizing.patch", env)
                    write_new(folder / "known.rs", source(quotient / "known.rs"))
                    write_new(folder / "gap/boundary.rs", source(quotient / "boundary.rs"))
                else:
                    apply_study_patch(wallet, quotient / "study.patch", env)
            if twin_study or twin_sizing:
                twin = overlay / "twin"
                if twin.is_symlink() or not twin.is_dir():
                    raise ValueError("Expected a regular twin overlay directory")
                apply_study_patch(wallet, twin / "wallet.patch", env)
                for name in ("alignment.rs", "process.rs", "gap/public_reader.rs", "gap/residue.rs"):
                    write_new(folder / name, source(twin / Path(name).name))
                if twin_sizing:
                    apply_study_patch(wallet, twin / "sizing.patch", env)
                    write_new(folder / "successor.rs", source(twin / "successor.rs"))
                    if route_study:
                        routing = overlay / "route"
                        if routing.is_symlink() or not routing.is_dir():
                            raise ValueError("Expected a regular routing overlay directory")
                        apply_study_patch(wallet, routing / "sizing.patch", env)
                        for name in ("address.rs", "contract.rs", "route.rs", "layout.rs",
                                     "gap/routing_wire.rs", "gap/narrow.rs", "gap/rails.rs",
                                     "gap/orbit.rs", "gap/verify.rs", "gap/joint.rs",
                                     "gap/block_mask.rs", "gap/linear_form.rs", "gap/middle.rs",
                                     "gap/image.rs", "gap/inverse.rs", "gap/scalar.rs", "gap/shift.rs",
                                     "gap/functional.rs", "gap/span.rs", "gap/single.rs", "gap/tiled.rs",
                                     "support.rs", "hiding.rs",
                                     "sha_gates.rs", "source.rs"):
                            write_new(folder / name, source(routing / Path(name).name))
        if column_study or column_sizing:
            columns = overlay / "columns"
            if columns.is_symlink() or not columns.is_dir():
                raise ValueError("Expected a regular column overlay directory")
            apply_study_patch(wallet, columns / "wallet.patch", env)
            for name in ("reader.rs", "reader_suite.rs", "column_packet.rs"):
                write_new(wallet / "src" / name, source(columns / name))
            for name in ("columns.rs", "seven.rs"):
                write_new(wallet / "src/recursive/whole" / name, source(columns / name))
            if column_sizing:
                apply_study_patch(wallet, columns / "sizing.patch", env)
                write_new(wallet / "src/recursive/whole/scalar.rs", source(columns / "scalar.rs"))
        if functional_study:
            functional = overlay / "functional"
            if functional.is_symlink() or not functional.is_dir():
                raise ValueError("Expected a regular functional overlay directory")
            apply_study_patch(wallet, functional / "wallet.patch", env)
            write_new(wallet / "src/recursive/packed/terminal.rs", source(functional / "terminal.rs"))
        if mask_study:
            install_mask_study(wallet, backend, env)
        if hiding_study or joint_study:
            install_hiding_study(wallet, backend, env, joint=joint_study)
        return wallet
    except BaseException:
        # Only this invocation's successfully created directory can reach here.
        shutil.rmtree(root)
        raise


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("new_dir", type=Path, help="New directory outside all checkouts")
    parser.add_argument("--archive", type=Path, help=f"Local {PACKAGE}.crate instead of Cargo cache")
    study = parser.add_mutually_exclusive_group()
    study.add_argument("--path-study", action="store_true",
                       help="Study biased FRI nonce selection in a separate, experimental prover")
    study.add_argument("--opening-study", action="store_true",
                        help="Measure an extra in-memory FRI proof, unsuitable for baseline timings")
    study.add_argument("--direct-study", action="store_true",
                       help="Test a separate in-memory, non-FRI terminal opening on transfers")
    study.add_argument("--tensor-study", action="store_true",
                       help="Build a separately pinned two-parent tensor opening experiment")
    study.add_argument("--hiding-study", action="store_true",
                       help="Check separate public hiding WHIR records on the first tensor Send")
    study.add_argument("--joint-study", action="store_true",
                       help="Bind the WHIR statement in both parents and verify one opening in each Payment")
    study.add_argument("--fold-study", action="store_true",
                       help="Check the joint evaluation in both parents using the existing FRI commitments")
    study.add_argument("--packed-study", action="store_true",
                       help="Prove a return Receive over two additional four-lane Send proofs")
    study.add_argument("--cycle-study", action="store_true",
                       help="Use the packed verifier for both parents of every monetary proof")
    study.add_argument("--padded-study", action="store_true",
                       help="Check a masked eight-round reduction in both cyclic parents")
    study.add_argument("--functional-study", action="store_true",
                       help="Measure an extra scalar residue opening on the first padded Send")
    study.add_argument("--sealed-study", action="store_true",
                       help="Commit privately to both parents' ten checked targets in each child")
    study.add_argument("--affine-study", action="store_true",
                       help="Verify transposed PLONK and tensor openings in both parent slots")
    study.add_argument("--route-study", action="store_true",
                       help="Test a fixed circuit for two parent reductions and public wiring alongside FRI")
    study.add_argument("--twin-study", action="store_true",
                       help="Reconstruct both tensor queries from a bounded tape alongside FRI")
    study.add_argument("--twin-sizing", action="store_true",
                       help="Reduce the linked Receive with both parent transcripts private")
    study.add_argument("--quotient-study", action="store_true",
                       help="Check the shifted divisions and derive both joint reads alongside FRI")
    study.add_argument("--quotient-sizing", action="store_true",
                       help="Compare both parent reductions in the verified Receive test")
    study.add_argument("--gap-study", action="store_true",
                       help="Check two univariate identities for the private evaluation alongside FRI")
    study.add_argument("--gap-sizing", action="store_true",
                       help="Measure both parent reductions including the projection minors and identities")
    study.add_argument("--column-study", action="store_true",
                       help="Check an oversized path-free opening equation alongside FRI")
    study.add_argument("--column-sizing", action="store_true",
                       help="Prove both parent response ranges and scalar reconstructions in tests")
    study.add_argument("--point-study", action="store_true",
                       help="Check a masked one-point reduction alongside the two FRI parents")
    study.add_argument("--point-sizing", action="store_true",
                       help="Measure the two parent reductions and their projection costs in tests")
    study.add_argument("--monetary-sizing", action="store_true",
                       help="Measure two weighted query targets from actual parent transcripts in the wallet test")
    study.add_argument("--monetary-study", action="store_true",
                       help="Run routed monetary constraints and private reductions alongside both FRI parents")
    study.add_argument("--power-study", action="store_true",
                       help="Check the private power trace and matrix product alongside FRI")
    study.add_argument("--power-sizing", action="store_true",
                       help="Measure two parent transcript circuits with FRI still mandatory")
    study.add_argument("--line-study", action="store_true",
                       help="Check a masked sum over all three full oracles privately, without paths")
    study.add_argument("--rank-two-study", action="store_true",
                       help="Verify one masked two-point equation in both parent slots with a FRI control")
    study.add_argument("--setup-study", action="store_true",
                       help="Accumulate public column checks in both parents and audit one masked evaluation")
    study.add_argument("--mask-study", action="store_true",
                       help="Audit the fixed-challenge wire mask model on verified rotated fold records")
    args = parser.parse_args(argv)
    try:
        wallet = stage(args.new_dir, args.archive, opening_study=args.opening_study,
                       path_study=args.path_study, direct_study=args.direct_study,
                       tensor_study=args.tensor_study, hiding_study=args.hiding_study,
                       joint_study=args.joint_study, fold_study=args.fold_study,
                       mask_study=args.mask_study, packed_study=args.packed_study,
                       cycle_study=args.cycle_study, padded_study=args.padded_study,
                       functional_study=args.functional_study, sealed_study=args.sealed_study,
                       affine_study=args.affine_study, setup_study=args.setup_study,
                       rank_two_study=args.rank_two_study, line_study=args.line_study,
                       power_study=args.power_study, power_sizing=args.power_sizing,
                       monetary_study=args.monetary_study, monetary_sizing=args.monetary_sizing,
                       point_study=args.point_study, point_sizing=args.point_sizing,
                       column_study=args.column_study, column_sizing=args.column_sizing,
                       gap_study=args.gap_study, gap_sizing=args.gap_sizing,
                       quotient_study=args.quotient_study, quotient_sizing=args.quotient_sizing,
                       twin_study=args.twin_study, twin_sizing=args.twin_sizing,
                       route_study=args.route_study)
    except (OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as error:
        parser.error(str(error))
    print(f"Verified {PACKAGE} sha256={SHA256}")
    if args.hiding_study or args.joint_study:
        print(f"Verified {GOLDILOCKS} sha256={GOLDILOCKS_SHA256}")
    print(f"Staged wallet at {wallet}")


if __name__ == "__main__":
    main()
