# Payment request QR V1

An [account QR](account_id_commitment.md#8-display-and-qr) shares the complete
I105 address as UTF-8. Use it when the payee supplies no payment fields. A
payment request carries at least one field and scans as ASCII digits. Select
the reader by the intended operation. A failed payment scan must never be
retried as an address or as a transfer.

A request is unsigned. It supplies values for review and grants no authority.
The wallet must check the configured network, resolve the asset definition
and check its precision, select the payer's balance and scope, and obtain
approval of the recipient, asset, amount and fees before signing. Show the
description separately as untrusted text. Never use it for routing.

## Frame

The frame is at most 512 bytes, including the checksum. Its fixed fields
use raw bytes. Norito JSON occupies the entire remaining region before the
checksum. No length, padding or terminator appears between fields.

| Byte offset | Length | Value |
| --- | --- | --- |
| 0 | 4 | ASCII `IPAY` |
| 4 | 1 | `01` |
| 5 | 32 | `NetworkId.as_bytes()`, the exact genesis header hash |
| 37 | 50 | Canonical account commitment including header and curve byte |
| 87 | 1–417 | One canonical UTF-8 JSON object |
| Last 8 | 8 | Norito CRC-64/XZ over all preceding bytes, little-endian |

Use the trusted network ID and chain discriminant from the same wallet
configuration. At creation, verify the recipient's I105 sentinel, checksum and
canonical spelling against that discriminant. At scan time require an exact
network ID match and a valid 50-byte commitment before rendering its I105 with
the configured discriminant. A network prefix alone cannot identify a genesis.
The CRC detects accidental edits. It does not authenticate the payee.

## Fields

Emit the present keys in the order below. Omit absent keys. Reject empty
objects, other keys, duplicate keys, nulls, numbers and noncanonical encodings.
Require the input to match the re-encoded bytes exactly. Use compact JSON
without a BOM or whitespace outside strings. Escape only double quotes and
backslashes. Preserve Unicode bytes without normalization.

| Key | Required value when present |
| --- | --- |
| `amount` | Positive canonical Quantity string, with `assetDefinitionId` present. Use `"12.5"` for a displayed 12.50. |
| `assetDefinitionId` | Canonical Base58 asset definition. The payer's account and scope are selected locally. |
| `description` | 1–128 UTF-8 bytes, excluding U+0000–001F, U+007F–009F, U+061C, U+200E–200F, U+2028–202E and U+2066–2069. |

## Scanner text

Read each successive pair of frame bytes as an unsigned big-endian integer
and emit exactly five decimal digits, padding on the left with zeros. For an
odd final byte emit three digits. For example, bytes `00 01 FF` give
`00001255`. Keep the result as a string. Reject non-ASCII digits, more than
1,280 digits, lengths other than 0 or 3 modulo 5, groups above 65535, and a
three-digit tail above 255.

Render one numeric segment at error correction level M with a quiet zone
of four modules. Use the smallest version that fits, starting at version 10.
The minimum avoids a reproduced ZXing 3.5.4 detection failure on the Unicode
fixture at version 9-M. The version floor affects rendering only.

The [shared vectors](../fixtures/sdk/payment_qr_v1.json) use the genesis hash,
recipient and asset definition from the [ML-DSA-65 transfer fixture](../fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json).
The recipient is that fixture's authority. Rust, Kotlin, Swift and JavaScript
must reproduce every valid string exactly and refuse every invalid string.
Each entry in `modules` is a hexadecimal row of the Rust symbol, packed most
significant bit first without the quiet zone. On macOS, run
`swift scripts/swift/check_account_qr.swift` from the repository root to
scan both fixture sets with Vision and Core Image. The Android sample's
`AccountQrTest` scans the same matrices with ZXing at 192, 384 and 576 pixels.
