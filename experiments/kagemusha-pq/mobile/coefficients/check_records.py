"""Replay the two actual openings after the signed extractor has checked both Sends."""
import argparse
from pathlib import Path
import subprocess
import tempfile


def replay(executable, statement, opening, groups, expected):
    result = subprocess.run(
        [executable, "verify-bound", statement, opening, groups],
        stdin=subprocess.DEVNULL, capture_output=True, text=True,
    )
    if expected is None:
        if result.returncode or "replay=accepted" not in result.stderr:
            raise RuntimeError(f"valid record rejected: {result.stderr}")
    elif result.returncode <= 0 or expected not in result.stderr:
        raise RuntimeError(f"unexpected rejection outcome: {result.stderr}")


def check(executable, public, proof2, proof3):
    with tempfile.TemporaryDirectory() as temp:
        for index, opening in enumerate((proof2, proof3), start=2):
            statement = public / f"payment{index}.le64"
            groups = public / f"payment{index}.groups"
            other = public / f"payment{5-index}.le64"
            if statement.stat().st_size != 2944 or groups.stat().st_size != 768:
                raise ValueError("signed extractor output shape")
            replay(executable, statement, opening, groups, None)
            # A valid frame must match both the evaluation statement and each
            # individual group, even if the other two groups are correct.
            replay(executable, other, opening, groups, "invalid joint opening")
            raw = groups.read_bytes()
            second = (public / f"payment{5-index}.groups").read_bytes()
            if len(second) != 768:
                raise ValueError("other group shape")
            alt = Path(temp) / "other.groups"
            for start in range(0, 768, 256):
                stop = start + 256
                alt.write_bytes(raw[:start] + second[start:stop] + raw[stop:])
                replay(executable, statement, opening, alt, "phase payload differs")
            print(f"payment={index} accepted=1 other_statement_rejected=1 other_groups_rejected=3")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("executable", "public", "proof2", "proof3"):
        parser.add_argument(key, type=Path)
    args = parser.parse_args()
    check(args.executable.resolve(), args.public, args.proof2, args.proof3)
