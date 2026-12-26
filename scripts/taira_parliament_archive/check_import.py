"""Exercise the offline importer on private originals and tampered copies."""
import argparse
import os
from pathlib import Path
import stat
import subprocess
import tempfile


SOURCES = {
    "plan.bin": 47_928,
    "proposal-18071.bin": 448,
    "proposal-21669.bin": 4_676,
    "rows.norito": 225_971,
    "sccp.norito": 87_751,
    "destination.norito": 1_533,
}
TIP = {"tip.norito": 236_981, "immutable.norito": 482_086}


def require(value):
    if not value:
        raise ValueError("unexpected historical import result")


def exercise(binary, evidence, tip, head=None, following=None, last=None, policy=None, ton=None):
    def run(directories, accept):
        result = subprocess.run([binary, *directories], capture_output=True,
                                stdin=subprocess.DEVNULL, timeout=90, env={"RUST_BACKTRACE": "0"})
        if accept:
            require(result.returncode == 0 and not result.stderr)
            fields = dict(item.split("=", 1) for item in result.stdout.decode("ascii").split())
            require(fields["historical_decisions"] == "2" and fields["actions"] == "5"
                    and fields["tip_height"] == "22412" and fields["matched_records"] == "14"
                    and fields["tip_client_matches_suffix"] == "true"
                    and fields["immutable_wallet_originals"] == "2"
                    and fields["live_authority"] == fields["profile_v2_rules_verified"] == "false")
            if len(directories) >= 3:
                require(fields["continuation"] == "22413" and fields["selected"] == "26"
                        and fields["unchanged"] == "25" and fields["client_matches_suffix"] == "true")
            else:
                require("continuation" not in fields)
            if len(directories) >= 3:
                consecutive = min(5, len(directories)) - 2
                require(int(fields["verified_through"]) == 22412 + consecutive
                        and int(fields["consecutive_advances"]) == consecutive)
            else:
                require("verified_through" not in fields)
            if len(directories) == 7:
                require(fields["donor_height"] == "22416" and fields["donor_positions"] == "6"
                        and fields["donor_bond_floor"] == "1000000" and fields["donor_ton_sets"] == "3"
                        and fields["historical_policy_continuity"] == "false")
            else:
                require("donor_height" not in fields)
        else:
            require(result.returncode == 1 and not result.stdout
                    and result.stderr.startswith(b"refused historical replay: "))

    # The trusted build must check every original before creating private copies.
    inputs = [(evidence, SOURCES), (tip, TIP)]
    run([evidence, tip], True)
    if head is not None:
        inputs.append((head, TIP))
        run([evidence, tip, head], True)
        run([evidence, head, tip], False)
        run([evidence, tip, tip], False)
    if following is not None:
        require(head is not None)
        inputs.append((following, TIP))
        run([evidence, tip, head, following], True)
        run([evidence, tip, following], False)
        run([evidence, tip, head, head], False)
        run([evidence, tip, following, head], False)
    if last is not None:
        require(following is not None)
        inputs.append((last, TIP))
        run([evidence, tip, head, following, last], True)
        run([evidence, tip, head, last], False)
        run([evidence, tip, head, following, following], False)
        run([evidence, tip, head, last, following], False)
    if policy is not None or ton is not None:
        require(policy is not None and ton is not None and last is not None)
        inputs.extend([(policy, {"selection.norito": 43_185}), (ton, {"selection.norito": 16_372})])
        prefix = [evidence, tip, head, following, last]
        run([*prefix, policy, ton], True)
        run([*prefix, ton, policy], False)
        run([*prefix, policy, policy], False)
        run([evidence, tip, head, following, policy], False)
        run([evidence, tip, head, following, following, policy, ton], False)
    with tempfile.TemporaryDirectory(prefix="taira-offline-") as temp:
        root = Path(temp).resolve(strict=True)
        copies = []
        dirs = []
        for index, (directory, names) in enumerate(inputs):
            private = root / str(index)
            private.mkdir(mode=0o700)
            dirs.append(private)
            for name, size in names.items():
                path = directory / name
                meta = path.lstat()
                require(stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1
                        and stat.S_IMODE(meta.st_mode) == 0o600 and meta.st_size == size)
                with path.open("rb") as source:
                    raw = source.read(size + 1)
                require(len(raw) == size)
                child = private / name
                with child.open("xb") as target:
                    target.write(raw)
                copies.append((child, raw))
        run(dirs, True)
        for path, raw in copies:
            altered = bytearray(raw)
            altered[len(raw) // 2] ^= 1
            path.write_bytes(altered)
            run(dirs, False)
            path.write_bytes(raw[:-1])
            run(dirs, False)
            path.write_bytes(raw)
        run(dirs, True)
    print(f"Accepted originals and rejected {2 * len(copies)} altered or truncated frames.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("tip", type=Path)
    parser.add_argument("head", type=Path, nargs="?")
    parser.add_argument("following", type=Path, nargs="?")
    parser.add_argument("last", type=Path, nargs="?")
    parser.add_argument("policy", type=Path, nargs="?")
    parser.add_argument("ton", type=Path, nargs="?")
    args = parser.parse_args()
    os.umask(0o077)
    exercise(args.binary.resolve(strict=True), args.evidence.absolute(), args.tip.absolute(),
             args.head.absolute() if args.head is not None else None,
             args.following.absolute() if args.following is not None else None,
             args.last.absolute() if args.last is not None else None,
             args.policy.absolute() if args.policy is not None else None,
             args.ton.absolute() if args.ton is not None else None)
