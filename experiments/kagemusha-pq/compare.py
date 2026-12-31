#!/usr/bin/env python3
"""Check retained USB experiment evidence. This tool never runs a device or executable.

The operator must preserve log provenance separately. Hashes detect changes
to retained files. They cannot authenticate timing or the physical handset.
Strict Spartan captures must record workers=4 immediately after the handset line.
"""

import argparse
from copy import copy
from dataclasses import dataclass
from pathlib import Path
import re
from statistics import median

import pixel


CAP = 10_034
# Uncompressed IPM1, wallet wire V1 §6. The PQ experiment exports signed
# records alone. Reserve both companions when projecting a maximum handoff.
IPM1_HEADER = 84
WALLET_PREFIX = 16
MAX_ACCOUNT = 4_096
MAX_PAYER = 2_048
POSITIVE = r"([1-9][0-9]{0,17})"
REPLAY = "reserve=100 payout_0=94 payout_1=5 fee_retained=1 replay_rejected=true"
INSTALL = ("asset_scope install_payer install_receiver issue_payer bootstrap_payer "
           "certify_load load issue_receiver bootstrap_receiver").split()
EXCHANGE = ("issue_request verify_request send_witness send verify_incoming_payment "
            "receive_witness receive encode_credit_status verify_outgoing_payment "
            "verify_credit_status").split()
CONTROL_INPUTS = ("first-leg", "parameter-manifest.norito", "parameter-signature.bin",
                  "program-bundle.norito")


def check(ok, message):
    if not ok:
        raise ValueError(message)


class Log:
    """Consume complete records in runner order. Never pick a subset of matching rows."""

    def __init__(self, path):
        check(path.is_file() and not path.is_symlink() and path.stat().st_size <= 1 << 20,
              f"Expected bounded log {path}")
        self.path = path
        self.lines = [line for line in path.read_text(encoding="utf-8").splitlines() if line]
        self.index = 0
        self.peak = 0

    def next_is(self, prefix):
        return self.index < len(self.lines) and self.lines[self.index].startswith(prefix)

    def take(self, pattern):
        match = self.index < len(self.lines) and re.fullmatch(pattern, self.lines[self.index])
        check(match, f"{self.path} record {self.index + 1} expected {pattern}")
        self.index += 1
        return match.groups()

    def exact(self, line):
        self.take(re.escape(line))

    def stage(self, name):
        duration, peak = self.take(f"stage={name} wall_us={POSITIVE} vm_hwm_kib={POSITIVE}")
        self.peak = max(self.peak, int(peak))
        return int(duration)

    def finish(self):
        check(self.index == len(self.lines), f"Unexpected trailing records in {self.path}")


@dataclass
class Measurements:
    times: list                # synchronous first leg, microseconds
    peak: int                  # maximum process VmHWM, bytes
    frames: list               # request, payment, credit for each leg
    verifier_peak: int = 0     # separate fresh verifier process, bytes
    prepare_us: int = 0        # open setup and prepare prover
    verify_open_us: int = 0    # open setup in a separate process
    audit_us: int = 0          # two transfers and two exits, including public columns
    cached_peak: int = 0       # optional second fresh verifier process, bytes
    cached_open_us: int = 0
    install_us: int = 0
    cached_audit_us: int = 0
    geometry: tuple = ()


def pq_round(log, number):
    log.exact(f"round={number}")
    elapsed = sum(log.stage(s) for s in ("issue", "verify_grant", "bootstrap_0", "bootstrap_1", "load"))
    frames = []
    for leg in (1, 2):
        inner = sum(log.stage(s) for s in ("request", "send", "receive", "acknowledge"))
        sizes = log.take(f"request_bytes={POSITIVE} payment_bytes={POSITIVE} credit_bytes={POSITIVE}")
        frames.append(tuple(map(int, sizes)))
        check(max(frames[-1]) <= pixel.MAX_PUBLIC, "Invalid PQ record size")
        duration = log.stage(f"leg_{leg}")
        check(duration >= inner, "PQ leg shorter than its stages")
        if leg == 1:
            first = duration
        elapsed += duration
    elapsed += sum(log.stage(s) for s in ("redeem_0", "redeem_1", "settle_0", "settle_1"))
    log.exact(REPLAY)
    check(log.stage("round") >= elapsed, "PQ round shorter than its stages")
    return first, frames


def exports(log, folder, frames):
    check(not folder.is_symlink() and {p.name for p in folder.iterdir()} == set(pixel.PUBLIC),
          "Expected exactly ten exported records")
    for name in pixel.PUBLIC:
        path = folder / name
        check(path.is_file() and not path.is_symlink(), f"Invalid public file {name}")
        size = path.stat().st_size
        check(0 < size <= pixel.MAX_PUBLIC, f"Invalid length for {name}")
        log.exact(f"verified public/{name} bytes={size} sha256={pixel.sha256(path)}")
    # Only round one is exported. Later FRI multiproofs can have different lengths.
    for index, sizes in enumerate(frames[:2], 1):
        for kind, length in zip(("request", "payment", "credit"), sizes):
            check((folder / f"{kind}{index}.bin").stat().st_size == length,
                  f"First-round {kind} length differs from export")


def verifier(log, identity, *, cached):
    """Consume exactly one independent process and isolate its memory peak."""
    label = "cached_verifier" if cached else "verifier"
    log.peak = 0
    log.exact(f"{label}_begin=true")
    opened = log.stage("open_setup")
    installed = log.stage("install_columns") if cached else 0
    log.exact(identity)
    settlements = log.stage("settle_0") + log.stage("settle_1")
    log.exact(REPLAY)
    log.exact("verified_leg=1")
    log.exact("verified_leg=2")
    audit = log.stage("verify_public")
    check(audit >= settlements, "Invalid verifier interval")
    log.exact(f"{label}_exit_status=0")
    return log.peak * 1024, opened, installed, audit


def pq(args, *, fresh=False):
    log = Log(args.run / "pixel.log")
    api, ram = map(int, log.take(rf"{re.escape(args.model)} api={POSITIVE} MemTotal={POSITIVE} kB"))
    if log.next_is("handset_memtotal_limit_kib="):
        limit, = log.take(f"handset_memtotal_limit_kib={POSITIVE}")
        check(ram <= int(limit), "Handset exceeds logged memory limit")
    if not args.report_only:
        check(3 * 1024**2 < ram <= 4 * 1024**2, "Expected a physical 4 GB handset")
    digest = pixel.executable_digest(args.executable)
    rounds = int(log.take(f"executable_sha256={digest} rounds={POSITIVE}")[0])
    if fresh:
        check(rounds == 1, "Expected one round per fresh process")
    else:
        check(3 <= rounds <= 10, "Require 3 to 10 complete PQ rounds")
    setup = pixel.pinned_setup(args.setup, args.setup_sha384)
    log.exact(f"verified setup.bin bytes={len(setup)} sha384={args.setup_sha384}")
    columns = pixel.pinned_columns(args.columns, args.columns_sha384, setup, prover=args.prover_columns)
    if columns is not None:
        log.exact(f"verified columns.bin bytes={len(columns)} sha384={args.columns_sha384}")
    # Every process must match the single mode selected for this comparison.
    # Supplying columns for a fresh verifier alone leaves the prover unchanged.
    if args.prover_columns:
        log.exact("prover_columns=true")
    log.exact("Executable verified. Starting local proof run.")
    prepare_us = log.stage("open_setup") + log.stage("build_prover")
    rows, proof = log.take(rf"pin={args.pin} rows={POSITIVE} proof_bytes={POSITIVE} workers=4 gates=\[\]")
    check(int(rows) & (int(rows) - 1) == 0 and int(proof) <= pixel.MAX_PUBLIC,
          "Invalid circuit geometry")
    times, frames = [], []
    for number in range(1, rounds + 1):
        duration, pair = pq_round(log, number)
        times.append(duration)
        frames.extend(pair)
    peak = log.peak
    log.exact("program_exit_status=0")
    identity = f"pin={args.pin} rows={rows} proof_bytes={proof} workers=4 gates=[]"
    result = Measurements(times, peak * 1024, frames, prepare_us=prepare_us, geometry=(int(rows), int(proof)))
    result.verifier_peak, result.verify_open_us, _, result.audit_us = verifier(log, identity, cached=False)
    if columns is not None:
        (result.cached_peak, result.cached_open_us, result.install_us,
         result.cached_audit_us) = verifier(log, identity, cached=True)
    exports(log, args.run / "public", frames)
    if log.next_is("process=prover"):
        budget, = log.take(f"process=prover observed_process_vm_hwm_kib={peak} process_peak_limit_mib={POSITIVE}")
        check(peak <= int(budget) * 1024, "Logged prover budget exceeded")
    log.exact("Removed temporary handset files.")
    log.exact("exit_status=0")
    log.finish()
    return (api, ram), result


def spartan(path, model, profile):
    log = Log(path)
    api, ram = profile
    log.take(rf"{re.escape(model)} (?:api=)?{api} MemTotal: +{ram} kB")
    workers = log.next_is("workers=")
    if workers:
        log.exact("workers=4")
    hashes = ()
    if log.next_is("verified "):
        hashes = tuple(log.take(rf"verified {re.escape(name)} sha256=([0-9a-f]{{64}})")[0]
                       for name in CONTROL_INPUTS)
    log.exact("running 1 test")
    log.exact("test native::device_fixture::tests::export_spartan_pq_exchange ... "
              "spartan_first_leg approvals=software_fixture proof_entropy=os wallets=2")
    elapsed = {}
    peak = 0
    for stage in INSTALL + EXCHANGE + ["total"]:
        if stage == "encode_credit_status":
            status, = log.take(r"Spartan CreditStatus Credited: canonical \d+ B, IPM1 (\d+) B, "
                               r"folded pair \d+ -> \d+ B, explicit siblings \d+, canonical cap \d+ B")
        row = f"spartan_first_leg stage={stage} wall_us={POSITIVE} process_vm_hwm_bytes={POSITIVE}"
        if stage in ("bootstrap_payer", "bootstrap_receiver", "load", "send", "receive"):
            row += r" prepare_us=(\d+) software_receipt_us=(\d+) finalize_us=(\d+)"
        duration, memory, *inner = map(int, log.take(row))
        check(duration >= sum(inner), f"Spartan {stage} shorter than its stages")
        elapsed[stage] = duration
        peak = max(peak, memory)
    total = elapsed.pop("total")
    check(total >= sum(elapsed.values()), "Spartan total shorter than its stages")
    sizes = log.take(f"spartan_first_leg credited=true request_bytes={POSITIVE} "
                     f"payment_bytes={POSITIVE} status_bytes={status}")
    for name, size in zip(("request.bin", "payment.bin", "credit-status.bin"), (*sizes, status)):
        log.exact(f"public Spartan original {name}: {size} B")
    log.exact(f"public Spartan original invalid-credit-status.bin: {status} B")
    for party in ("payer", "receiver"):
        log.exact(f"public Spartan original {party}.credential: 596 B")
    log.exact("ok")
    log.take(r"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; "
             r"finished in \d+\.\d+s")
    log.take(r"Temporary device files removed\.|Removed temporary shell files and directory")
    log.finish()
    sample = sum(elapsed[name] for name in EXCHANGE)
    return sample, peak, tuple(map(int, (*sizes, status))), hashes, workers


def controls(args, profile):
    check(len(args.spartan) >= 3, "Require at least three Spartan controls")
    runs = [spartan(path, args.model, profile) for path in args.spartan]
    times, peaks, frames, hashes, workers = zip(*runs)
    check(len(set(zip(times, peaks))) == len(runs), "Repeated Spartan evidence")
    check(len(set(filter(bool, hashes))) <= 1, "Different Spartan input checksums")
    if not all(workers) or not all(hashes):
        check(args.report_only, "Missing Spartan worker count or input checksums")
        if not all(workers):
            print("Some Spartan captures lack an observed worker count.")
        if not all(hashes):
            print("Some Spartan captures lack verified input checksums.")
    return Measurements(times, max(peaks), frames)


def size_distribution(label, frames):
    """Report every observed length in round order, separated by leg and record."""
    columns = [*zip(*frames), tuple(map(sum, frames))]
    for kind, sizes in zip(("request", "payment", "credit", "total"), columns):
        print(f"{label} {kind}_bytes={','.join(map(str, sizes))} "
              f"min={min(sizes)} median={median(sizes)} max={max(sizes)}")


def handoff_budget(frames, *, account=MAX_ACCOUNT, payer=MAX_PAYER):
    """Report measured record totals and the space remaining in each IPM1 message.

    Each triple is one exchange. The returned signed margins are projections
    for a common companion size across exchanges. No compression is assumed.
    """
    check(type(account) is int and 1 <= account <= MAX_ACCOUNT, "Invalid account size")
    check(type(payer) is int and 1 <= payer <= MAX_PAYER, "Invalid payer companion size")
    check(frames and all(len(row) == 3 and all(type(n) is int and 0 < n <= pixel.MAX_PUBLIC
                                               for n in row) for row in frames),
          "Expected bounded request, payment and credit sizes")
    # The maximum exchange must use three records from the same transfer.
    print(f"PQ largest observed exchange_bytes={max(map(sum, frames))} scope=signed_records")
    overheads = (IPM1_HEADER + WALLET_PREFIX + account,
                 IPM1_HEADER + WALLET_PREFIX + payer, IPM1_HEADER)
    margins = []
    for role, sizes, extra in zip(("request", "payment", "credit"), zip(*frames), overheads,
                                  strict=True):
        largest = max(sizes)
        limit = CAP - 1 - extra
        margins.append(limit - largest)
        print(f"PQ projected_ipm1 role={role} signed_bytes={largest} overhead_bytes={extra} "
              f"message_bytes={largest + extra} signed_limit={limit} margin_bytes={limit - largest}")
    return tuple(margins)


def fresh_processes(args):
    """Validate separate process captures without concatenating their transcripts."""
    paths = [args.run, *args.additional_run]
    check(3 <= len(paths) <= 10 and len(paths) == len(args.spartan),
          "Require 3 to 10 fresh processes per build")
    runs, grants = [], set()
    profile = None
    for path in paths:
        sample = copy(args)
        sample.run = path
        observed, data = pq(sample, fresh=True)
        check(not runs or (profile == observed and data.geometry == runs[0].geometry),
              "Fresh process profile changed")
        credential = pixel.sha256(path / "public" / "grant.bin")
        check(credential not in grants, "Repeated PQ allocation")
        grants.add(credential)
        profile = observed
        runs.append(data)
    return profile, runs


def compare(args):
    check(re.fullmatch(r"[0-9a-f]{64}", args.pin), "Expected lowercase 32-byte circuit pin")
    check(args.peak_limit_mib > 0, "Expected positive peak limit")
    if getattr(args, "additional_run", None):
        profile, runs = fresh_processes(args)
    else:
        profile, single = pq(args)
        runs = [single]
    control = controls(args, profile)
    candidate = Measurements([t for run in runs for t in run.times], max(r.peak for r in runs),
                             [frame for run in runs for frame in run.frames])
    print(f"{args.model} API {profile[0]} MemTotal {profile[1]} KiB")
    if args.prover_columns:
        print("PQ prover_columns=true")
    for name, data in (("PQ", candidate), ("Spartan", control)):
        print(f"{name} first_exchange_us={','.join(map(str, data.times))} "
              f"median_s={median(data.times)/1e6:.6f} max_vm_hwm_mib={data.peak/2**20:.3f}")
    size_distribution("PQ leg_1", candidate.frames[::2])
    size_distribution("PQ leg_2", candidate.frames[1::2])
    size_distribution("Spartan leg_1", control.frames)
    slow = median(candidate.times) > median(control.times)
    over = any(max(run.peak, run.verifier_peak, run.cached_peak) > args.peak_limit_mib * 2**20
               for run in runs)
    maxima = tuple(map(max, zip(*candidate.frames)))
    largest = max(maxima)
    for index, run in enumerate(runs, 1):
        if len(runs) > 1:
            print(f"PQ fresh_process={index}")
        print(f"PQ prover preparation_us={run.prepare_us}")
        print(f"PQ fresh verifier max_vm_hwm_mib={run.verifier_peak/2**20:.3f} "
              f"open_setup_us={run.verify_open_us} verify_public_us={run.audit_us}")
        if run.cached_peak:
            total = run.cached_open_us + run.install_us + run.cached_audit_us
            print(f"PQ cached verifier max_vm_hwm_mib={run.cached_peak/2**20:.3f} "
                  f"open_setup_us={run.cached_open_us} install_columns_us={run.install_us} "
                  f"verify_public_us={run.cached_audit_us} total_us={total}")
    print(f"PQ process_budget_mib={args.peak_limit_mib} memory={'FAIL' if over else 'PASS'}")
    print(f"PQ/Spartan first exchange median ratio={median(candidate.times)/median(control.times):.6f}")
    print(f"PQ maximum request/payment/credit bytes={maxima}")
    handoff_budget(candidate.frames)
    print(f"PQ largest exchange envelope={largest} cap={CAP} overage_bytes={max(0, largest-CAP)} "
          f"envelope={'PASS' if largest <= CAP else 'FAIL'}")
    # Both directions count. An exactly full production frame still misses
    # the stricter private payment target by one byte.
    payment = maxima[1]
    print(f"PQ largest signed payment={payment} target_max={CAP-1} "
          f"overage_bytes={max(0, payment-CAP+1)} payment={'PASS' if payment < CAP else 'FAIL'}")
    if args.report_only:
        print("REPORT ONLY. No physical 4 GB performance verdict.")
        return 0
    print(f"Physical 4 GB speed={'FAIL' if slow else 'PASS'}")
    return int(slow or over or (args.require_envelope and (largest > CAP or payment >= CAP)))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="Output directory from pixel.py")
    parser.add_argument("--additional-run", type=Path, action="append",
                        help="Another independent one-round PQ output. Supply one directory per control.")
    parser.add_argument("spartan", type=Path, nargs="+", help="Three or more matching Spartan logs")
    parser.add_argument("--model", required=True)
    parser.add_argument("--pin", required=True, help="Independently supplied circuit pin")
    parser.add_argument("--setup", type=Path, required=True)
    parser.add_argument("--setup-sha384", required=True)
    parser.add_argument("--columns", type=Path, help="Exact public column file used in the cached run")
    parser.add_argument("--columns-sha384", help="Independent SHA-384 pin for --columns")
    parser.add_argument("--prover-columns", action="store_true",
                        help="Require all PQ runs to have used the pinned --columns for proving")
    parser.add_argument("--executable", type=Path, required=True, help="Exact stripped arm64 binary")
    parser.add_argument("--peak-limit-mib", type=int, default=768)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--confirmed-4gb-sku", action="store_true",
                      help="Operator has independently confirmed the physical handset SKU")
    mode.add_argument("--report-only", action="store_true", help="Research comparison without qualification")
    parser.add_argument("--require-envelope", action="store_true",
                        help="Require frames up to 10,034 bytes and payments strictly below 10,034")
    args = parser.parse_args(argv)
    if args.report_only and args.require_envelope:
        parser.error("--require-envelope requires --confirmed-4gb-sku")
    try:
        return compare(args)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())
