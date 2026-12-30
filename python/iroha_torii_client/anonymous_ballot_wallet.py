"""Local, offline Parliament credential and ballot preparation through the installed Rust wallet."""

from __future__ import annotations

import json
import os
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from typing import Any, Generic, Literal, TypeVar

from ._account_id import _native_account_codec

__all__ = ["AnonymousBallotJobV1", "AnonymousBallotWalletV1", "AnonymousCredentialDraftV1"]
_Result = TypeVar("_Result")


@dataclass(frozen=True, slots=True, repr=False)
class AnonymousCredentialDraftV1:
    """Public inputs for the account-authenticated credentials draft request."""

    instruction: Mapping[str, Any]
    expected_frame: bytes


def _registration(instruction: bytes, frame: bytes | None) -> AnonymousCredentialDraftV1:
    if not frame:
        raise RuntimeError("missing native credential instruction frame")
    return AnonymousCredentialDraftV1(json.loads(instruction), frame)


def _envelope(envelope: bytes, frame: bytes | None) -> bytes:
    if frame is not None or not 0 < len(envelope) <= 262_144:
        raise RuntimeError("unexpected native ballot output")
    return envelope


class AnonymousBallotJobV1(Generic[_Result]):
    """A one-use native operation. Dropping an unfinished job cancels it and joins its worker."""

    __slots__ = ("_job", "_unpack")

    def __init__(self, job: Any, unpack: Callable[[bytes, bytes | None], _Result]):
        self._job = job
        self._unpack = unpack

    def cancel(self) -> bool:
        """Return true if publication is suppressed. A running proof may still complete."""
        return self._job.cancel()

    def finish(self) -> _Result:
        """Wait for cleanup and publish once. Cancellation and failure raise RuntimeError."""
        return self._unpack(*self._job.finish())


class AnonymousBallotWalletV1:
    """One local seat on a selected network. The Rust owner retains secrets and choice locks.

    Use a private directory per seat, an authenticated body and an independently authenticated
    seal. This interface never contacts a peer. Pass only a prepared envelope to the separate
    account-free ballot client. A public board alone cannot establish eligibility or finality.
    """

    __slots__ = ("_directory", "_network", "_native")

    def __init__(self, directory: str | os.PathLike[str], *, network: str):
        self._directory = os.fspath(directory)
        self._network = network
        native = _native_account_codec()
        if not all(
            callable(getattr(native, name, None))
            for name in (
                "start_parliament_registration_v1",
                "parliament_ballot_disclosure_v1",
                "start_parliament_ballot_v1",
            )
        ):
            raise RuntimeError("install the matching iroha-native wheel with the Parliament wallet")
        self._native = native

    def start_registration(
        self, *, account: str, body: bytes, assignment: str
    ) -> AnonymousBallotJobV1[AnonymousCredentialDraftV1]:
        """Enroll the I105 account for its authenticated body frame and assignment hex."""
        job = self._native.start_parliament_registration_v1(
            self._directory, self._network, account, body, assignment
        )
        return AnonymousBallotJobV1(job, _registration)

    def disclosure(self, *, seal: bytes, board: bytes) -> str:
        """Return the exact disclosure to display before the voter chooses and confirms."""
        return self._native.parliament_ballot_disclosure_v1(self._network, seal, board)

    def start_ballot(
        self,
        *,
        seal: bytes,
        board: bytes,
        choice: Literal["aye", "nay", "abstain"],
        acknowledgement: str,
    ) -> AnonymousBallotJobV1[bytes]:
        """After affirmative consent, pass the displayed text unchanged to lock and prove."""
        job = self._native.start_parliament_ballot_v1(
            self._directory, self._network, seal, board, choice, acknowledgement
        )
        return AnonymousBallotJobV1(job, _envelope)
