"""Offline native SDK exercise. Pass the compiled scripts/tests/parliament_sdk_board.rs driver.

Use the matching optimized iroha-native wheel for the full 28-bit stamp search.
The driver receives only the public credential instruction and ballot envelope.
"""

import argparse
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
from time import monotonic, sleep

from iroha_torii_client import AnonymousBallotWalletV1


def main() -> None:
    import json

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("board_driver", type=Path)
    parser.add_argument(
        "--cancel-only", action="store_true", help="Stop after confirmed cancellation"
    )
    args = parser.parse_args()
    driver = args.board_driver.resolve(strict=True)
    fixture = Path(__file__).resolve().parents[3] / "fixtures/governance/anonymous_ballot_http_v1"
    owner = json.loads((fixture / "wallet.json").read_text(encoding="utf-8"))
    with TemporaryDirectory() as root:
        public = Path(root)
        private = public / "seat"
        wallet = AnonymousBallotWalletV1(private, network=owner["network"])
        draft = wallet.start_registration(
            account=owner["account"],
            assignment=owner["assignment"],
            body=(fixture / "body.nrt").read_bytes(),
        ).finish()
        registration = public / "registration.nrt"
        registration.write_bytes(draft.expected_frame)
        board = subprocess.check_output([driver, "seal", registration])
        text = wallet.disclosure(seal=board, board=board)
        print("Verified fresh registration and three-seat fixture", flush=True)

        # A blocked finish must release the GIL for a second Python thread. Request
        # cancellation only once proving has an irrevocable, persisted choice.
        job = wallet.start_ballot(seal=board, board=board, choice="aye", acknowledgement=text)
        with ThreadPoolExecutor(max_workers=1) as pool:
            result = pool.submit(job.finish)
            deadline = monotonic() + 60
            while not (private / "ballot-intent.nrt").is_file():
                if result.done() or monotonic() > deadline:
                    job.cancel()
                    raise AssertionError("could not observe a pending durable intent")
                sleep(0.001)
            if not job.cancel():
                raise AssertionError("cancellation lost the publication decision")
            try:
                result.result()
            except RuntimeError as error:
                if "operation cancelled" not in str(error):
                    raise
            else:
                raise AssertionError("a cancelled job published an envelope")
        if (private / "ready-ballot.nrt").exists():
            raise AssertionError("a cancelled job saved an envelope")
        reopened = AnonymousBallotWalletV1(private, network=owner["network"])
        try:
            reopened.start_ballot(
                seal=board, board=board, choice="nay", acknowledgement=text
            ).finish()
        except RuntimeError as error:
            if "confirmed choice" not in str(error):
                raise
        else:
            raise AssertionError("the durable choice changed after cancellation")
        print(
            "Cancelled while joining, zero published bytes, conflicting choice rejected", flush=True
        )
        if args.cancel_only:
            return

        envelope = reopened.start_ballot(
            seal=board, board=board, choice="aye", acknowledgement=text
        ).finish()
        if (
            wallet.start_ballot(
                seal=board, board=board, choice="aye", acknowledgement=text
            ).finish()
            != envelope
        ):
            raise AssertionError("relay changed the published envelope")
        board_file, vote_file = public / "board.nrt", public / "ballot.nrt"
        board_file.write_bytes(board)
        vote_file.write_bytes(envelope)
        subprocess.run([driver, "check", board_file, vote_file], check=True)
        vote_file.write_bytes(envelope[:-1])
        if (
            subprocess.run([driver, "check", board_file, vote_file], capture_output=True).returncode
            != 1
        ):
            raise AssertionError("the driver did not reject a truncated envelope")
        print("Exact relay verified, truncated ballot rejected", flush=True)


if __name__ == "__main__":
    main()
