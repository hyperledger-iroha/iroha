#!/usr/bin/env python3
"""Check three retained event-approval captures against three Spartan controls.

This offline comparison checks capture structure, accounting and export hashes.
It cannot authenticate a handset, attest timing or replace native verification.
"""

from approved_pixel import APPROVED
import disclosed_compare


STRESS = ((0, 1), (1, 0), (2, 3), (3, 2))


def geometry(initial, pairs):
    """Reconstruct every carried row and approval length for these fixed fixtures."""
    # Boot and exact Load are single-byte events authorized by the grant.
    # Every Send, Receive and Exit retains its own 1,124-byte signature.
    signature = 1124

    def size(row, extra=0):
        # Four owner counts precede all rows. Only initial quotes have a
        # short body. Include the closing event before sizing each exit.
        body = 4 + sum(row) + extra
        return (3366 if body < 128 else 3367) + body

    wallets = [[n if i == j else 0 for j in range(len(initial))]
               for i, n in enumerate(initial)]
    frames = []
    for src, dst in pairs:
        sender, recipient = wallets[src], wallets[dst]
        request = size(recipient, 113)  # terms, prior head and nonce
        sender[src] += 65 + signature
        # Compatible rows always share a prefix, so the longer byte count
        # includes both histories without duplicating their common events.
        merged = list(map(max, sender, recipient))
        merged[dst] += 33 + signature
        wallets[dst] = merged
        frames.append((request, size(sender), size(merged)))
    return frames, tuple(size(row, 1 + signature) for row in wallets)


STUDY = disclosed_compare.Study(
    APPROVED, geometry, STRESS, "Disclosed history with per-event approvals.",
)


def capture(directory, digest):
    return disclosed_compare.capture(directory, digest, study=STUDY)


def report(base, binary):
    return disclosed_compare.report(base, binary, study=STUDY)


def main(argv=None):
    return disclosed_compare.main(argv, study=STUDY, description=__doc__)


if __name__ == "__main__":
    raise SystemExit(main())
