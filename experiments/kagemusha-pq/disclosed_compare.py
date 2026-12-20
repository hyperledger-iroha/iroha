#!/usr/bin/env python3
"""Compare three retained disclosed-history Pixel 6 trials with three Spartan controls.

This validates capture structure, arithmetic and export hashes offline. It cannot
authenticate a handset, attest elapsed time or replace independent proof replay.
"""

import argparse
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
import re
from statistics import median

import compare
from compare import CAP, POSITIVE, Log, check
from disclosed_pixel import ANCHORS, BOUNDS, DISCLOSED, Profile
import pixel


MODEL = "Pixel 6"
MEMORY = 512 * 1024**2
KINDS = ("request", "payment", "credit")
STRESS = [(0, 1), (1, 2), (2, 3), (3, 0)] * 2 + [(0, 1), (2, 3)]


def geometry(initial, pairs):
    """Count exact V1 bytes for these fixed fixtures from each carried history."""
    # A row begins with Boot and optionally Load. A receipt combines both
    # causal prefixes before appending Receive. Every nonempty row has one
    # 1,124-byte LM-OTS signature. Flags, framing and ML-DSA add 3,367 bytes
    # to every proof here. The 113-byte quote uses a shorter length prefix.
    def size(row):
        return 3367 + 4 + sum(n + 1124 for n in row if n)

    wallets = [[n if i == j else 0 for j in range(len(initial))]
               for i, n in enumerate(initial)]
    frames = []
    for src, dst in pairs:
        sender = wallets[src]
        sender[src] += 65
        merged = list(map(max, sender, wallets[dst]))
        merged[dst] += 33
        wallets[dst] = merged
        frames.append((3479, size(sender), size(merged)))
    return frames, tuple(size(row) + 1 for row in wallets)


@dataclass(frozen=True)
class Study:
    """Byte accounting and fixture topology are fixed by the comparison script."""

    profile: Profile
    geometry: Callable
    stress: tuple
    label: str

    def ordinary_cases(self):
        return self.geometry([2, 1], [(0, 1), (1, 0)])

    def stress_cases(self):
        return self.geometry([2] * 4, self.stress)


HISTORY = Study(DISCLOSED, geometry, tuple(STRESS), "Disclosed public history.")


def exports(log, folder, legs, exits):
    check(folder.is_dir() and not folder.is_symlink()
          and {p.name for p in folder.iterdir()} == set(BOUNDS), "Expected exactly 11 public exports")
    lengths = {f"{kind}{i}.bin": n for i, leg in enumerate(legs, 1) for kind, n in zip(KINDS, leg)}
    lengths.update({f"exit{i}.bin": n for i, n in enumerate(exits)})
    hashes = {}
    for name, (low, high) in BOUNDS.items():
        path = folder / name
        check(path.is_file() and not path.is_symlink(), f"Invalid export {name}")
        size = path.stat().st_size
        check(low <= size <= high and lengths.get(name, size) == size, f"Wrong size for {name}")
        hashes[name] = pixel.sha256(path)
        log.exact(f"verified public/{name} bytes={size} sha256={hashes[name]}")
    return tuple(hashes[name] for name in ANCHORS)


def capture(directory, digest, *, study=HISTORY):
    check(not directory.is_symlink(), "Unexpected replay directory link")
    log = Log(directory / "pixel.log")
    profile = tuple(map(int, log.take(rf"Pixel 6 api=([1-9][0-9]{{1,2}}) MemTotal={POSITIVE} kB")))
    log.exact(study.profile.wrapper)
    log.exact(f"executable_sha256={digest}")
    times, peaks = {}, {}

    def begin(name):
        log.exact(f"{name}_begin=true")
        log.exact(study.profile.native)
        log.peak = 0

    def end(name):
        log.exact(f"{name}_ok=true")
        log.exact(f"{name}_exit_status=0")
        check(0 < log.peak <= profile[1] and log.peak * 1024 <= MEMORY, f"{name} memory exceeds limit")
        peaks[name] = log.peak

    def exchange(name, expected):
        duration = log.stage(name)
        labels = ("request_us", "send_us", "receive_us", "acknowledge_us",
                  "request_bytes", "payment_bytes", "credit_bytes")
        values = tuple(map(int, log.take(f"exchange={name} " + " ".join(
            f"{key}={POSITIVE}" for key in labels))))
        check(sum(values[:4]) <= duration, f"{name} shorter than its components")
        check(max(values[4:]) < CAP and values[4:] == expected, f"{name} frame length mismatch")
        times[name] = duration
        if name == "leg_1":
            times.update((key[:-3], us) for key, us in zip(labels[:4], values))

    begin("run")
    legs, exits = study.ordinary_cases()
    times["prepare"] = log.stage("prepare")
    exchange("leg_1", legs[0])
    times["through_first_ack"] = log.stage("through_first_ack")
    exchange("leg_2", legs[1])
    log.exact(compare.REPLAY)
    times["all_money"] = log.stage("all_money")
    check(times["through_first_ack"] >= times["prepare"] + times["leg_1"]
          and times["all_money"] >= times["through_first_ack"] + times["leg_2"],
          "Invalid cumulative interval")
    end("run")
    anchors = exports(log, directory / "public", legs, exits)
    begin("verify")
    log.exact("verified_leg=1")
    log.exact("verified_leg=2")
    log.exact(compare.REPLAY)
    times["verify_public"] = log.stage("verify_public")
    end("verify")

    begin("stress")
    stress, redemptions = study.stress_cases()
    for i, sizes in enumerate(stress, 1):
        exchange(f"stress_{i}", sizes)
    maximum = max(max(redemptions), max(map(max, stress)))
    check(maximum < CAP and max(exits) < CAP, "Frame at or over cap")
    # Four funded wallets each bootstrap, load and exit. Each exchange adds
    # a Send and Receive and retains one unit of fee.
    count = len(stress)
    log.exact(f"wallets=4 events={12 + 2 * count} transfers={count} reserve={2**128 - 1} retained={count} "
              f"payment_peak_bytes={max(row[1] for row in stress)} frame_peak_bytes={maximum} "
              f"exit_peak_bytes={max(redemptions)}")
    times["stress"] = log.stage("stress")
    check(times["stress"] >= sum(times[f"stress_{i}"] for i in range(1, count + 1)), "Short stress interval")
    end("stress")
    log.exact("Removed temporary handset files.")
    log.exact("exit_status=0")
    log.finish()
    return profile, anchors, times, peaks


def report(base, binary, *, study=HISTORY):
    digest = pixel.executable_digest(binary)
    runs = [capture(base / f"replay-{i}", digest, study=study) for i in (1, 2, 3)]
    profiles, anchors, rows, peaks = zip(*runs)
    check(len(set(profiles)) == 1, "Changed handset profile")
    check(all(len(set(values)) == 3 for values in zip(*anchors)), "Repeated grant, scope or issuer set")
    controls = []
    for i, row in enumerate(rows, 1):
        path = base / f"spartan-{i}.log"
        control = compare.spartan(path, MODEL, profiles[0])
        prepared, peak, sizes, hashes, workers = control
        check(workers and hashes and 0 < peak <= min(MEMORY, profiles[0][1] * 1024)
              and 0 < min(sizes) and max(sizes) <= 12182, "Invalid Spartan control")
        controls.append(control)
        row["spartan_prepared"] = prepared
        # compare.spartan validated the unique total and every nested stage.
        row["spartan_full"] = int(re.search(
            r"^spartan_first_leg stage=total wall_us=(\d+) ", path.read_text(), re.M)[1])
    check(len({c[:2] for c in controls}) == 3, "Repeated Spartan control")
    check(len({c[3] for c in controls}) == 1, "Inconsistent Spartan input hashes")

    api, ram = profiles[0]
    print(f"{MODEL} API {api} MemTotal={ram} KiB workers=4")
    print(f"{study.label} No private recursive proof or physical 4 GB qualification.")
    for stage in rows[0]:
        values = [r[stage] for r in rows]
        print(f"{stage} wall_us={','.join(map(str, values))} median_us={median(values)}")
    ratio = median(r["leg_1"] for r in rows) / median(r["spartan_prepared"] for r in rows)
    print(f"prepared_median_ratio={ratio:.6f}")
    for name in peaks[0]:
        print(f"{name} max_vm_hwm_kib={max(p[name] for p in peaks)}")
    print(f"spartan max_vm_hwm_bytes={max(c[1] for c in controls)} process_budget_mib=512")
    legs, exits = study.ordinary_cases()
    stress, redemptions = study.stress_cases()
    for name, cases, peak in (("first", legs[:1], exits[0]), ("reverse", legs[1:], exits[1]),
                              ("stress", stress, max(redemptions))):
        sizes = " ".join(f"{k}_max_bytes={max(ns)}" for k, ns in zip(KINDS, zip(*cases)))
        print(f"{name} {sizes} exit_max_bytes={peak}")
    largest = max(max(exits), max(redemptions), max(map(max, legs + stress)))
    print(f"{study.profile.program}_largest_bytes={largest} strictly_below={CAP}")
    compare.size_distribution("Spartan IPM1", [c[2] for c in controls])


def main(argv=None, *, study=HISTORY, description=__doc__):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("base_dir", type=Path)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args(argv)
    try:
        report(args.base_dir, args.binary, study=study)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
