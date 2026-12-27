#!/usr/bin/env python3
"""Count how often a compiled canonical worker runs each cryptographic kernel.

Prerequisites: Python 3.11+, Xcode's llvm-objdump and dyld_info, macOS on Apple
silicon, a finished worker executable, the compiled `site_counter.c` library that
is kept beside the worker's source, and public fixture directories. Nothing is
built. Each run is a fresh supervised worker and changes no file but --output.

The executable is searched as a whole for AES, Keccak, SHA-256 and carry-less
multiplication kernels. Hardware breakpoints count their basic blocks on a
separate worker invocation per group of sites. Counts are checked against the
fixture and reviewed source. Portable AES reports fixslice calls. Scalar
field products count verified loop bodies independently of vector PMULL.

    parliament_ballot_site_counts.py --worker W --mode accel --counter LIB \\
        --fixture DIR [--fixture DIR ...] --output NEW_FILE
"""
from __future__ import annotations

import argparse
from collections import Counter
from dataclasses import asdict, dataclass
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile

if __package__:
    from . import (check_parliament_ballot_canonical_resources as probe,
                   check_parliament_ballot_resource_accounting as model,
                   parliament_ballot_field_products as field_products,
                   parliament_ballot_scalar_sites as scalar,
                   parliament_ballot_worker_image as worker_image,
                   parliament_ballot_worker_refusals as refusals,
                   parliament_ballot_worker_shapes as worker_shapes)
else:
    import check_parliament_ballot_canonical_resources as probe
    import check_parliament_ballot_resource_accounting as model
    import parliament_ballot_field_products as field_products
    import parliament_ballot_scalar_sites as scalar
    import parliament_ballot_worker_image as worker_image
    import parliament_ballot_worker_refusals as refusals
    import parliament_ballot_worker_shapes as worker_shapes

MAGIC, SLOTS = 0x31455449534C5250, 6
SCHEMA = "parliament-ballot-site-counts-v2"
PROOF_START = 443        # Offset of the proof in every canonical V1 envelope.
AES_FIPS = {"aese", "aesd", "aesmc", "aesimc"}
KECCAK = {"bcax", "rax1"}  # Only the SHA-3 extension kernel uses both.
SOFT_AES = re.compile(r"^aes::(?:backends::)?soft::fixslice::aes(128|192|256)::(encrypt|key_schedule|decrypt)\b")
SOFT_KECCAK = re.compile(r"keccak::(?:backends::)?soft|keccak::keccak_p|keccak::f1600")
VERIFY = re.compile(r"^iroha_zkp_vole::proof::verify::<")
require = worker_image.require


@dataclass(frozen=True)
class Site:
    """One counted instruction and the work that each of its executions stands for."""
    address: int
    function: str
    depth: int
    units: dict[str, int]


def family(op: str) -> str:
    """The kernel family of an instruction, or an empty string."""
    base = op.partition(".")[0]
    if base in AES_FIPS or base in KECCAK:
        return base
    if base in ("pmull", "pmull2"):
        require(op in (base, base + ".1q"), "unexpected polynomial multiplication width")
        return "clmul64"
    return "sha256" if base == "sha256h" else ""


def inventory(image: worker_image.Image, mode: str, *, registration_worker: bool = False,
              signed_registration: bool = False) -> list[Site]:
    """List every kernel block of the executable and refuse an unreviewed provider.

    A run of instructions without a branch or a call executes as a whole, so its
    first kernel instruction counts the others. The checksum kernels of the codec
    use the same multiplication instruction and are reported under their own unit.
    """
    require(mode in ("accel", "portable"), "unknown build mode")
    sites, keccak, verify = [], [], []
    for function in image.functions.values():
        soft = SOFT_AES.search(function.name)
        require(not SOFT_KECCAK.search(function.name), "software Keccak is not a reviewed provider here")
        if soft:
            # The accelerated build links this fallback too. `compare` lets it run in
            # the portable build only.
            require(function.name[soft.end():] in ("", "::<u64>"), "unexpected software AES word size")
            sites.append(Site(function.start, function.name, 0, {f"soft_aes{soft[1]}_{soft[2]}": 1}))
        if VERIFY.search(function.name):
            verify.append(function)
        products = scalar.sites(image, function)
        if products:
            levels = worker_image.repeated(function)
            for head, address in products.items():
                sites.append(Site(address, function.name, levels[head], {"scalar_clmul64": 1}))
        found = []
        for head, members in function.blocks.items():
            kernels = []
            for address in members:
                op = image.code[address][0]
                if family(op):
                    kernels.append(address)
                elif op in ("bl", "blr") and kernels:
                    # A call can end by unwinding. Count what follows it on its own.
                    found.append((head, kernels))
                    kernels = []
            if kernels:
                found.append((head, kernels))
        if not found:
            continue
        depth = worker_image.repeated(function)
        whole = Counter(family(image.code[address][0]) for _, kernels in found for address in kernels)
        for head, kernels in found:
            units = Counter(family(image.code[address][0]) for address in kernels)
            if whole["bcax"] and whole["rax1"]:
                require(set(units) <= KECCAK, "mixed Keccak kernel")
                units = Counter(keccak_round_bcax=units["bcax"], keccak_round_rax1=units["rax1"])
                keccak.append(function)
            elif "clmul64" in units and any("crc64" in name for name in
                                             [function.name, *callee_names(image, function)]):
                require(set(units) == {"clmul64"}, "mixed checksum kernel")
                units = Counter(checksum_clmul64=units["clmul64"])
            if set(units) & AES_FIPS:
                require(mode == "accel" and not {"aesd"} & set(units), "unexpected AES instructions")
            sites.append(Site(kernels[0], function.name, depth[head], {k: v for k, v in sorted(units.items()) if v}))
    require(len({function.start for function in keccak}) == 1, "expected one compiled Keccak kernel")
    sites.append(Site(keccak[0].start, keccak[0].name, 0, {"keccak_f1600": 1}))
    prefix = "iroha_zkp_vole::proof::verify::<iroha_zkp_vole::field::Gf256, iroha_parliament_ballot_proof::"
    registration, vote = prefix + "registration::RegistrationRelation>", prefix + "vote::VoteRelation>"
    require(not (registration_worker and signed_registration), "ambiguous registration worker")
    if registration_worker:
        # resource_contract links both generic instantiations. Require each
        # exactly once. A registration must never count a vote as its proof.
        roles = {registration: "proof_verifications", vote: "unexpected_vote_verifications"}
        require(len(verify) == 2 and {f.name for f in verify} == roles.keys(),
                "expected distinct registration and vote verifiers")
        for function in verify:
            sites.append(Site(function.start, function.name, 0, {roles[function.name]: 1}))
    else:
        require(len(verify) == 1 and verify[0].name == (registration if signed_registration else vote),
                "expected one compiled verifier for the correct proof role")
        sites.append(Site(verify[0].start, verify[0].name, 0, {"proof_verifications": 1}))
    names = Counter(unit for site in sites for unit in site.units)
    provider = ("aesmc", "aese") if mode == "accel" else ("soft_aes256_key_schedule", "soft_aes256_encrypt")
    require(all(names[unit] for unit in provider), "the reviewed AES provider is absent")
    require(mode != "portable" or names["scalar_clmul64"], "the reviewed scalar provider is absent")
    # Two sites can share an address, such as a function whose first block is a kernel.
    merged: dict[int, Site] = {}
    for site in sites:
        old = merged.get(site.address)
        merged[site.address] = site if old is None else Site(
            site.address, site.function, max(old.depth, site.depth), {**old.units, **site.units})
    return [merged[address] for address in sorted(merged)]


def callee_names(image: worker_image.Image, function: worker_image.Function) -> list[str]:
    """Names of the direct callees, which identify an inlined checksum dispatcher."""
    return [image.functions[target].name for target in image.callees(function) if target in image.functions]


def check_addresses(addresses: list[int]) -> None:
    """Match the observer's slots and aligned ARM64 instruction addresses."""
    require(1 <= len(addresses) <= SLOTS
            and all(type(a) is int and 0 < a < 1 << 64 and a % 4 == 0 for a in addresses)
            and len(set(addresses)) == len(addresses), "invalid breakpoint set")


def page(addresses: list[int]) -> bytes:
    """Encode the control page of one run."""
    check_addresses(addresses)
    raw = struct.pack("<QQ", MAGIC, len(addresses)) + b"".join(struct.pack("<QQ", address, 0) for address in addresses)
    return raw.ljust(os.sysconf("SC_PAGESIZE"), b"\0")


def read_page(raw: bytes, addresses: list[int]) -> dict[int, int]:
    """Decode the counts after the worker ended."""
    check_addresses(addresses)
    require(len(raw) == os.sysconf("SC_PAGESIZE"), "site file has the wrong size")
    magic, count = struct.unpack_from("<QQ", raw)
    rows = [struct.unpack_from("<QQ", raw, 16 + 16 * index) for index in range(SLOTS)]
    armed, = struct.unpack_from("<Q", raw, 16 + 16 * SLOTS)
    require(magic == MAGIC and count == len(addresses) and [row[0] for row in rows[:count]] == addresses,
            "site file differs from its request")
    require(armed == 1, "site counter was not armed")
    require(not any(raw[16 + 16 * count:16 + 16 * SLOTS]) and not any(raw[24 + 16 * SLOTS:]),
            "unused site slots or reserved bytes changed")
    return dict(rows[:count])


def fixture(directory: Path) -> tuple[str, dict, list[probe.Case]]:
    """Load one public fixture and all campaign cases derived from it."""
    manifest = probe.strict_json((directory / "manifest.json").read_text())
    envelope, context = ((directory / name).read_bytes() for name in ("envelope.norito", "context.norito"))
    probe.validate_fixture(manifest, envelope, context)
    cases = probe.cases(envelope, context, manifest["variant"], manifest["alternate_network_id"])
    if manifest["variant"] == "valid":
        original, = (case for case in cases if case.name == "original")
        cases.extend(refusals.semantic_cases(original))
    return f"s{manifest['seats']}-{manifest['variant']}", manifest, cases


def run(worker: Path, library: Path, manifest: dict, case: probe.Case, addresses: list[int],
        timeout: float) -> tuple[bytes, dict]:
    """Preserve both control pages and child output before interpreting the result."""
    with tempfile.TemporaryDirectory(dir=worker.parent) as scratch:
        control, inputs = Path(scratch) / "sites.bin", []
        control.write_bytes(page(addresses))
        control.chmod(0o600)
        for name, content in (("envelope", case.envelope), ("context", case.context)):
            inputs.append("--borrowed-oversize" if content is None else str(Path(scratch) / name))
            if content is not None:
                (Path(scratch) / name).write_bytes(content)
        options = {"--network": manifest["network_id"], "--body": manifest["body_instance_id"],
                   **dict(zip(case.options[::2], case.options[1::2]))}
        additions = {"DYLD_INSERT_LIBRARIES": str(library.resolve()), "SITE_COUNTER_FILE": str(control)}
        require(not any(name in os.environ for name in additions), "another observer is active")
        os.environ.update(additions)
        try:
            result = probe.supervisor.run(
                [str(worker.resolve()), *inputs, *(part for pair in options.items() for part in pair)],
                input_bytes=sum(case.lengths), timeout=timeout)
        finally:
            for name in additions:
                del os.environ[name]
        return control.read_bytes(), result.supervisor_evidence


def raw_page(value: str) -> bytes:
    """Require an exact, canonical native page, including every reserved byte."""
    require(type(value) is str and len(value) == 2 * os.sysconf("SC_PAGESIZE"), "wrong page length")
    raw = bytes.fromhex(value)
    require(raw.hex() == value, "noncanonical page encoding")
    return raw


def canonical(value) -> bytes:
    """Distinguish integer counters and exit codes from booleans and floats."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def site_rows(sites: list[Site]) -> list[dict]:
    """Encode the binary-derived site table in canonical address order."""
    addresses = [site.address for site in sites]
    require(addresses and addresses == sorted(set(addresses)), "invalid site inventory")
    return [{**asdict(site), "address": f"{site.address:#x}"} for site in sites]


def batch_digest(data: dict, row: dict, case: probe.Case, sites: list[Site], index: int, batch: dict) -> str:
    """Checksum each observation together with its ordered request and build identity."""
    request = [data["schema"], data["mode"], data["worker_sha256"], data["counter_sha256"],
               row["fixture"], row["seats"], case.name, case.options, case.code,
               case.stage, case.outcome, row["envelope_sha256"], row["context_sha256"],
               index, [asdict(site) for site in sites]]
    return probe.digest(canonical([request, batch["page_hex"], batch["child"]]))


def verify_batch(data: dict, row: dict, case: probe.Case, sites: list[Site], index: int,
                 batch: dict) -> dict[int, int]:
    """Replay this exact child exit and debit before using any of its counts."""
    require(isinstance(batch, dict) and batch.keys() == {"page_hex", "child", "sha256"},
            "missing or extra batch evidence")
    counts = read_page(raw_page(batch["page_hex"]), [site.address for site in sites])
    child = batch["child"]
    require(isinstance(child, dict) and type(child.get("raw_exit")) is int
            and isinstance(child.get("raw_stdout"), str) and isinstance(child.get("raw_stderr"), str),
            "missing raw child output")
    process = subprocess.CompletedProcess([], child["raw_exit"], child["raw_stdout"], child["raw_stderr"])
    result = probe.supervisor.finish(process, raw_page(child.get("fatal_control_hex")), sum(case.lengths))
    require(canonical(child) == canonical(result.supervisor_evidence), "supervisor evidence differs")
    probe.validate(case, result)
    require(batch["sha256"] == batch_digest(data, row, case, sites, index, batch), "batch checksum differs")
    return counts


def verify_pages(row: dict, sites: list[Site], expected_case: probe.Case, data: dict) -> dict[int, int]:
    """Derive all counts from retained pages, the checked build identity, sites and case."""
    case = expected_case
    require(data.get("schema") == SCHEMA and data.get("mode") in ("accel", "portable")
            and all(isinstance(data.get(key), str) and re.fullmatch("[0-9a-f]{64}", data[key])
                    for key in ("worker_sha256", "counter_sha256")), "invalid site evidence identity")
    require(isinstance(row, dict) and row.keys() == {"fixture", "seats", "case", "outcome", "stage",
            "envelope_sha256", "context_sha256", "pages", "counts"}, "missing or extra case evidence")
    variant = "late-invalid" if case.stage == "proof" else "valid"
    require(type(row["seats"]) is int and row["seats"] in (3, 500, 1000)
            and row["fixture"] == f"s{row['seats']}-{variant}" and row["case"] == case.name
            and row["outcome"] == case.outcome and row["stage"] == case.stage,
            "counted case or outcome differs")
    for name, content in (("envelope", case.envelope), ("context", case.context)):
        require(row[name + "_sha256"] == (probe.digest(content) if content is not None else None),
                f"counted another {name}")
    require(canonical(data.get("sites")) == canonical(site_rows(sites)), "site inventory differs")
    pages = row["pages"]
    require(isinstance(pages, list) and len(pages) == (len(sites) + SLOTS - 1) // SLOTS,
            "missing or extra counter pages")
    counts = {}
    for index, batch in enumerate(pages):
        part = sites[index * SLOTS:(index + 1) * SLOTS]
        counts.update(verify_batch(data, row, case, part, index, batch))
    require(canonical(row["counts"]) == canonical({f"{address:#x}": n for address, n in counts.items()}),
            "retained counts differ from raw pages")
    return counts


def totals(sites: list[Site], counts: dict[int, int]) -> dict[str, int]:
    """Add the work of all counted blocks. Every site must have a count."""
    require(set(counts) == {site.address for site in sites}, "a kernel block was not counted")
    require(all(type(n) is int and 0 <= n < 1 << 64 for n in counts.values()), "invalid execution count")
    result = Counter()
    for site in sites:
        for unit, amount in site.units.items():
            result[unit] += amount * counts[site.address]
    return dict(result)


def hidden_leaves(challenge: bytes, tau: int, grind: int) -> list[int]:
    """Decode the third challenge into the heap positions of the hidden leaves."""
    bits = int.from_bytes(challenge, "little")
    short, long_count = divmod(8 * len(challenge) - grind, tau)
    require(len(challenge) == 32 and bits >> (256 - grind) == 0, "challenge has grinding bits set")
    half, leaves = 1 << short, (tau + long_count) << short
    result = []
    for vector in range(tau):
        depth = short + (vector < long_count)
        index, bits = bits & ((1 << depth) - 1), bits >> depth
        result.append(leaves - 1 + vector + (
            tau * index if index < half else tau * half + long_count * (index - half)))
    return result


def expected(envelope: bytes) -> dict[str, int]:
    """Cipher work for a canonical vote, whose proof follows the fixed V1 prefix."""
    return proof_cipher_work(envelope[PROOF_START:], "vote")


def proof_cipher_work(proof: bytes, role: str) -> dict[str, int]:
    """Exact cipher work of one candidate verification reaching the final comparison.

    Only the public hidden indices of the challenge matter. A tree node with a
    hidden leaf below it has no key, and every other internal node is expanded
    once. Each revealed leaf is keyed once for its commitment and once to fold.
    """
    require(role in ("registration", "vote"), "unknown proof role")
    tau, grind, _, _ = model.ROWS["candidate"]
    layout = model.proof_layout("candidate", role)
    position = 0
    for name, size in layout.items():
        if name == "challenge":
            break
        position += size
    challenge = proof[position:position + layout["challenge"]]
    hidden = hidden_leaves(challenge, tau, grind)
    parts = model.work_components("candidate", role)
    leaves = parts["leaf_slots"]
    parents = set()
    for node in hidden:
        while node:
            node = (node - 1) // 2
            parents.add(node)
    nodes, revealed = leaves - 1 - len(parents), leaves - tau
    width = parts["column_bytes"]
    calls = [(nodes, 64), (revealed, 144), (revealed, width)]
    calls = [(count, -(-size // 16)) for count, size in calls]
    blocks = sum(count * size for count, size in calls)
    return {"internal_nodes_expanded": nodes, "leaves_revealed": revealed,
            "aes256_keys": sum(count for count, _ in calls), "aes256_blocks": blocks,
            # The 64-bit fixsliced cipher takes four blocks at once. The cipher crate
            # encrypts what is left of a call block by block.
            "soft_aes256_encrypt": sum(count * (size // 4 + size % 4) for count, size in calls)}


def maximum() -> dict[str, int]:
    """Bound `expected` over every challenge.

    The root of the tree always has a hidden leaf below it, because every vector
    hides one leaf. At most the other internal nodes are expanded.
    """
    parts = model.work_components("candidate", "vote")
    leaves, revealed = parts["leaf_slots"], parts["reconstructed_leaves"]
    nodes = leaves - 2
    return {"aes256_keys": nodes + 2 * revealed,
            "aes256_blocks": 4 * nodes + revealed * (9 + -(-parts["column_bytes"] // 16)),
            "field_word_products": field_products.maximum("candidate", "vote")}


def compare(mode: str, measured: dict[str, int], wanted: dict[str, int]) -> dict[str, int]:
    """Convert counted instructions to scheduled work and require equality."""
    require(mode in ("accel", "portable"), "unknown build mode")
    require(all(type(n) is int and n >= 0 for n in (*measured.values(), *wanted.values())),
            "invalid kernel work")
    used = {unit: amount for unit, amount in measured.items() if amount}
    require(used.pop("proof_verifications", 0) == wanted["proof_verifications"], "number of proof verifications differs")
    permutations = used.pop("keccak_f1600", 0)
    # One compiled round has 25 BCAX and 5 RAX1. Every permutation has 24 rounds.
    require(used.pop("keccak_round_bcax", 0) == 24 * 25 * permutations
            and used.pop("keccak_round_rax1", 0) == 24 * 5 * permutations, "incomplete Keccak permutation")
    require(permutations == wanted["keccak_f1600"],
            f"{permutations} Keccak permutations differ from the scheduled {wanted['keccak_f1600']}")
    if mode == "accel":
        calls = 0
        mixes, rounds = used.pop("aesmc", 0), used.pop("aese", 0)
        blocks, remainder = divmod(mixes, 13)
        keys, rest = divmod(rounds - 14 * blocks, 13)
        require(remainder == rest == 0, "AES instructions do not form whole AES-256 operations")
    else:
        keys, calls = used.pop("soft_aes256_key_schedule", 0), used.pop("soft_aes256_encrypt", 0)
        require(calls == wanted["soft_aes256_encrypt"], "software AES batches differ from the schedule")
        blocks = wanted["aes256_blocks"]
    require((keys, blocks) == (wanted["aes256_keys"], wanted["aes256_blocks"]),
            f"{keys} AES-256 keys and {blocks} blocks differ from the schedule")
    products = used.pop("clmul64", 0)
    scheduled = wanted["field_word_products"] if mode == "accel" else 0
    require(products == scheduled, f"{products} carry-less products differ from the scheduled {scheduled}")
    scalar_products = used.pop("scalar_clmul64", 0)
    expected = wanted["scalar_word_products"] if mode == "portable" else 0
    require(scalar_products == expected,
            f"{scalar_products} scalar products differ from the scheduled {expected}")
    # The codec's checksum and the hashes of schema names are not proof work.
    other = {name: used.pop(name, 0) for name in ("checksum_clmul64", "sha256")}
    require(not used, f"unscheduled kernels ran: {sorted(used)}")
    return {"aes256_keys": keys, "aes256_blocks": blocks, "keccak_f1600": permutations,
            "field_word_products": products, "soft_aes256_encrypt": calls,
            "scalar_word_products": scalar_products,
            **other}


def required(case: probe.Case, permutations: dict[str, int]) -> dict[str, int]:
    """The exact schedule of one case. Only a proof that is checked runs the backend."""
    # The arena refuses the first request of a verification without a heap.
    stage = case.stage or "admission"
    backend = stage in ("complete", "proof")
    work = {"aes256_keys": 0, "aes256_blocks": 0, "soft_aes256_encrypt": 0, "field_word_products": 0,
            "scalar_word_products": 0}
    if backend:
        entries = worker_shapes.Context.read(case.context).commitments
        phases = field_products.verification("candidate", "vote", len(entries), b"".join(entries))
        work = {**expected(case.envelope), "field_word_products": field_products.word_products(phases),
                "scalar_word_products": field_products.scalar_word_products(phases)}
    return {**work, "proof_verifications": int(backend), "keccak_f1600": 0 if stage == "admission" else permutations[stage]}


def campaign(worker: Path, mode: str, library: Path, fixtures: list[Path], timeout: float,
             *, failure_output: Path | None = None) -> dict:
    """Count all kernel blocks. Preserve a partial, explicitly failed record on errors."""
    require(fixtures and 0 < timeout < float("inf"), "missing fixtures or invalid timeout")
    image = worker_image.Image.load(worker)
    sites = inventory(image, mode)
    data = {"schema": SCHEMA, "mode": mode, "worker_sha256": image.sha256,
            "counter_sha256": probe.digest(library.read_bytes()),
            "sites": site_rows(sites), "cases": []}
    seen = set()
    try:
        for directory in fixtures:
            name, manifest, cases = fixture(directory)
            require(cases and name not in seen and len({case.name for case in cases}) == len(cases),
                    "missing or duplicate campaign cases")
            seen.add(name)
            for case in cases:
                row = {"fixture": name, "seats": manifest["seats"], "case": case.name,
                       "outcome": case.outcome, "stage": case.stage,
                       "envelope_sha256": None if case.envelope is None else probe.digest(case.envelope),
                       "context_sha256": None if case.context is None else probe.digest(case.context),
                       "pages": [], "counts": {}}
                data["cases"].append(row)
                for index, first in enumerate(range(0, len(sites), SLOTS)):
                    part = sites[first:first + SLOTS]
                    raw, child = run(worker, library, manifest, case, [site.address for site in part], timeout)
                    batch = {"page_hex": raw.hex(), "child": child}
                    row["pages"].append(batch)
                    batch["sha256"] = batch_digest(data, row, case, part, index, batch)
                    counts = verify_batch(data, row, case, part, index, batch)
                    row["counts"].update({f"{address:#x}": n for address, n in counts.items()})
                print(name, case.name, "counted", flush=True)
        require(probe.digest(worker.read_bytes()) == image.sha256, "worker changed during the campaign")
        require(probe.digest(library.read_bytes()) == data["counter_sha256"], "counter changed during the campaign")
    except (ValueError, OSError, TypeError, KeyError) as error:
        if failure_output is not None:
            probe.save_json(failure_output, {**data, "schema": SCHEMA + "-failed", "failure": str(error)})
        raise
    return data


def main(argv: list[str] | None = None) -> int:
    """Run the campaign and retain the raw counts. The obligations module judges them."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--mode", choices=("accel", "portable"), required=True)
    parser.add_argument("--counter", type=Path, required=True, help="library built from site_counter.c")
    parser.add_argument("--fixture", type=Path, action="append", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=300)
    args = parser.parse_args(argv)
    if args.output.exists() or args.output.is_symlink():
        parser.error("output must be a fresh path")
    probe.save_json(args.output, campaign(args.worker, args.mode, args.counter, args.fixture, args.timeout,
                                          failure_output=args.output))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
