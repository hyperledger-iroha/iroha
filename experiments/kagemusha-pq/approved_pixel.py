#!/usr/bin/env python3
"""Run the bounded, per-event approval experiment on one USB Android phone.

This profile discloses monetary history. Use only fresh test allocations.
"""

import signal
import sys

import disclosed_pixel


APPROVED = disclosed_pixel.Profile(
    "approved", "profile=event_approvals private=false workers=4",
    "profile=event_approvals_v1 workers=4 private_proof=false",
)


def main(argv=None):
    return disclosed_pixel.main(argv, profile=APPROVED, description=__doc__)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    signal.signal(signal.SIGHUP, signal.default_int_handler)
    sys.exit(main())
