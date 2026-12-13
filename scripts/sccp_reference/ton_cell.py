"""Structural TON burn admission, independent of the Acton builder (§5.3.2/§5.3.4)."""

from __future__ import annotations

from dataclasses import dataclass

from .common import SccpError
from .payload import is_taira_account

TON_SNAKE_CHUNK_BYTES = 127
TON_BURN_TO_TAIRA_OP = 0x53434254


@dataclass(frozen=True)
class TonCell:
    """Raw message-cell shape; exotic cells stay explicit and are never resolved."""

    bits: str
    refs: tuple[TonCell, ...] = ()
    exotic: bool = False


def snake_bytes(data: bytes) -> TonCell:
    """Build the unique ordinary snake for a nonempty byte string."""
    if not data:
        raise SccpError("BadSnake")
    chunks = [data[i:i + TON_SNAKE_CHUNK_BYTES] for i in range(0, len(data), TON_SNAKE_CHUNK_BYTES)]
    tail = None
    for chunk in reversed(chunks):
        tail = TonCell("".join(f"{byte:08b}" for byte in chunk), () if tail is None else (tail,))
    assert tail is not None
    return tail


def parse_taira_recipient(root: TonCell) -> bytes:
    """A commitment occupies exactly one ordinary cell with no references."""
    bits = len(root.bits)
    if root.exotic or set(root.bits) - {"0", "1"}:
        raise SccpError("BadSnake")
    if len(root.refs) == 1 and bits == TON_SNAKE_CHUNK_BYTES * 8:
        raise SccpError("BadRecipient")
    if root.refs or not 8 <= bits <= TON_SNAKE_CHUNK_BYTES * 8 or bits % 8:
        raise SccpError("BadSnake")
    data = int(root.bits, 2).to_bytes(bits // 8, "big")
    if not is_taira_account(data):
        raise SccpError("BadRecipient")
    return data


def burn_to_taira_payload(recipient: bytes) -> TonCell:
    """Build an ordinary wrapper and its 50-byte recipient."""
    if not recipient:
        raise SccpError("BadSnake")
    if not is_taira_account(recipient):
        raise SccpError("BadRecipient")
    return TonCell(f"{TON_BURN_TO_TAIRA_OP:032b}", (snake_bytes(recipient),))
