"""Test data for checking SDK transaction fixtures with Python and pytest.

Build the frame header and checksum independently of the reader under test.
"""

from __future__ import annotations

import struct

from norito_fixture_frame import compact_length


def encode_field(value: bytes) -> bytes:
    return compact_length(len(value)) + value


def signed_transaction(payload: bytes, signature: bytes = b"signature") -> bytes:
    return (
        encode_field(signature)
        + encode_field(payload)
        + encode_field(b"\x00")
        + encode_field(b"witness")
    )


def _crc64_xz(data: bytes) -> int:
    crc = 0xFFFF_FFFF_FFFF_FFFF
    for value in data:
        crc ^= value
        for _ in range(8):
            crc = (crc >> 1) ^ 0xC96C_5795_D787_0F42 if crc & 1 else crc >> 1
    return crc ^ 0xFFFF_FFFF_FFFF_FFFF


def canonical_frame(payload: bytes, schema: bytes) -> bytes:
    return b"".join(
        (
            b"NRT0\x00\x00",
            schema,
            b"\x00",
            struct.pack("<Q", len(payload)),
            struct.pack("<Q", _crc64_xz(payload)),
            b"\x02",
            payload,
        )
    )


def charge_limit(
    kind: object = "nexus",
    max_amount: object = "1",
    *,
    asset_definition_id: object = "asset",
) -> dict:
    return {
        "asset_definition_id": asset_definition_id,
        "kind": {"kind": kind, "value": None},
        "max_amount": max_amount,
    }
