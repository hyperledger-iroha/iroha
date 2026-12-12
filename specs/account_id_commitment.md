# Account ID commitments

**Status:** Approved target, not implemented. Owner decisions of 2026-12-09:
Taira's fresh genesis (section 9.2) and Minamoto's re-keying adoption import
(section 9.3). The code still implements the embedded-controller layout of
[`account_structure.md`](account_structure.md). At the cutover this record
replaces that document's sections 2.3 to 2.7 and section 5, and the code,
fixtures and SDKs move to it in the landing order of section 9.4. The
key-extraction inventory of
2026-12-09 settled the surfaces in sections 6 and 7, and the independent review
of the same day settled the layout, admission order, fees and registration
rules; the items still **OPEN** are listed in section 11. This revision is
frozen for the first implementation package.

**Audience:** data model, Core admission and execution, Torii, Connect,
KAGEMUSHA, IVM and Kotodama, SCCP, SDK and deployment owners.

## 1. Decision

An `AccountId` stops embedding its controller. It becomes a commitment to the
controller with one fixed 50-byte layout for every class:
`header (1) · curve_id (1) · BLAKE2b-384 digest (48)`.

| Class | ID bytes | I105 for `sora` |
| --- | --- | --- |
| Single key | `0x04` · `curve_id` (non-zero) · digest | 69 characters |
| Multisig | `0x0C` · `0x00` · digest | 69 characters |
| Protocol (keyless) | `0x14` · `0x00` · digest | 70 characters |

Every signed object whose verifier needs the controller carries it as a
**controller witness**. Admission stays stateless: the verifier checks limits
and the witness's structure, recomputes the ID from the witness, compares it
with the authority ID byte for byte, and only then decodes keys and checks
algorithms and signatures (section 5).

Unchanged:

- `AccountId` is the canonical, domainless account identity
  ([universal accounts guide](universal_accounts_guide.md)). Aliases, UAIDs and
  domain-owned state stay outside it.
- A different controller is a different `AccountId`. Rekeying and multisig
  membership changes keep their current semantics and produce a new ID
  (section 7.3).
- `AccountId::new(public_key)` and `AccountId::new_multisig(policy)` keep their
  signatures and compute the commitment.
- The I105 text codec (sentinel, base-105 alphabet, Bech32m `snx` checksum) is
  unchanged; it now encodes the 50 ID bytes.

Why: an ML-DSA-65 account ID is 1,957 bytes and 2,341 I105 characters today,
ML-DSA-87 is 2,597 bytes, and a 2-of-3 ML-DSA-65 multisig is 5,878 bytes. Every
reference to an account (balances, permissions, asset IDs, events, instruction
arguments, storage keys) repeats those bytes, and no ML-DSA account literal fits
in any QR code. ML-DSA-65 is the default signing algorithm of every SDK.

## 2. ID layout

### 2.1 Header byte

The header keeps the bit layout of `account_structure.md` §2.1:
`version << 5 | class << 3 | norm_version << 1 | ext`.

| Field | Value |
| --- | --- |
| `version` (bits 7–5) | `0` |
| `class` (bits 4–3) | `0` single key, `1` multisig, `2` protocol; `3` is unassigned |
| `norm_version` (bits 2–1) | `2`: commitment form. `1` (the embedded-controller form) is retired |
| `ext` (bit 0) | `0` |

So the only valid headers are `0x04`, `0x0C` and `0x14`. A literal of the
retired layout (headers `0x02`, `0x0A`) fails at its first byte with
`ERR_INVALID_NORM_VERSION`, so wallets can tell a pre-cutover address from a
corrupted one without a compatibility decoder.

### 2.2 Classes

Every class has the same 50 bytes: `header:u8` · `curve_id:u8` ·
`digest:[u8; 48]`. Codecs can hold an ID as `[u8; 50]`.

**Single key**: header `0x04`, `curve_id` non-zero. The curve identifier is in
clear so that implicit receive and crypto admission can read the algorithm
without a witness (section 7.3). Its values are the existing registry in
`crates/iroha_data_model/src/account/curve.rs`, listed with the `PublicKey` wire
tags they must not be confused with in section 3.2. (The table in
`account_structure.md` §2.3.1 omits `0x11`.) `0x00` is reserved and never
assigned.

**Multisig**: header `0x0C`, `curve_id` `0x00`. Member algorithms are not in
clear.

**Protocol**: header `0x14`, `curve_id` `0x00`. A protocol account is a
deterministic identity owned by protocol logic (custody, vaults, escrow, keyless
roles). It has no controller, and no witness can match it, so it can never
authorize a signed object. It replaces today's
`AccountId::new(derive_non_signing_ed25519_public_key(domain, fields))`
(`crates/iroha_crypto/src/protocol_key.rs`; every non-test use wraps the
derived point in `AccountId::new`). Reasons for a class
rather than keeping derived-key commitments:

- The derived Ed25519 point's safety rests on the discrete-log assumption. A
  quantum adversary can compute a private key for it and sign as a custody
  account. A separate class makes "cannot sign" a property of the ID bytes,
  independent of any algorithm or admission policy.
- Every SDK or explorer that displays a protocol account then needs only
  BLAKE2b, not Edwards point decompression and rejection sampling.
- Since an ID no longer holds a controller, the class costs no new controller
  variant: `AccountId::protocol(domain, fields)` replaces the call sites
  mechanically, and `derive_non_signing_ed25519_public_key` is deleted with
  them. Every Rust consumer wraps the derived point in `AccountId::new`
  directly or through a local variable; the only SDK mirror is JavaScript
  `bond.js`, which ports to the protocol class.

Implementation requirement: every protocol domain constant lives in one
registry in the data model (`iroha_data_model::account::protocol_domains`), each
entry naming its owner. The constants keep today's strings byte for byte, so no
ID changes before the cutover. Today's owners are escrow custody
(`isi/escrow.rs`), VPN lease custody (`isi/vpn.rs`), bond vaults
(`iroha_data_model/src/bond.rs`), the profile protocol custody and keyless-role
accounts (`iroha_config/src/profile.rs`), game custody, NFT custody, native AMX
custody (`sumeragi/amx/native.rs`), FX corridor escrow (`isi/settlement.rs`),
SCCP route escrow (`iroha_data_model/src/sccp/escrow.rs`), deployment gas
custody (one entry: `iroha_deploy` `localnet` and `sora_network.rs` derive the
same account), the localnet stream-token reserve custody and treasury, and
contract subjects (section 6.10). A unit test checks that the constants are
pairwise distinct and each carries a version segment, `:v<n>` or `-v<n>`; it
ends the domain except in SCCP route escrow's `iroha:sccp:v1:route-escrow`,
where it precedes the last label. `AccountId::protocol` takes a
`ProtocolDomain`, which only the registry can construct, so a call whose domain
is not a registry constant does not compile. Test-only domains live in
`protocol_domains::test_only`, compiled for tests and the `test-fixtures`
feature.

### 2.3 Binary parser

A parser accepts exactly one ID and checks, in this order:

1. Empty input: `ERR_INVALID_LENGTH`.
2. Header: `ext = 1` gives `ERR_UNEXPECTED_EXTENSION_FLAG`; `class = 3` gives
   `ERR_UNKNOWN_ADDRESS_CLASS`; `version ≠ 0` gives
   `ERR_INVALID_HEADER_VERSION`; `norm_version ≠ 2` gives
   `ERR_INVALID_NORM_VERSION`. This is the current `AddressHeader::decode` order.
3. Length: exactly 50 bytes, otherwise `ERR_INVALID_LENGTH`.
4. Curve byte: non-zero for class 0, `0x00` for classes 1 and 2, otherwise
   `ERR_INVALID_CURVE_BYTE` (new).

Nothing else is validated. The digest is opaque, and the parser consults no
algorithm registry and no cryptographic implementation: a single-key ID with
any non-zero `curve_id`, assigned or not (for example `0x06`), parses. Whether
the curve is assigned and its algorithm admitted is decided where it matters,
from the committed `CryptoAdmissionPolicyV1`: at implicit receive and
registration (section 7.3) and at transaction admission (section 5.3, steps W4
and A; no witness can bind an unassigned curve).

The parser's errors are therefore `ERR_INVALID_LENGTH`,
`ERR_UNEXPECTED_EXTENSION_FLAG`, `ERR_UNKNOWN_ADDRESS_CLASS`,
`ERR_INVALID_HEADER_VERSION`, `ERR_INVALID_NORM_VERSION` and
`ERR_INVALID_CURVE_BYTE`; the text decoders add `ERR_CHECKSUM_MISMATCH`,
`ERR_UNEXPECTED_NETWORK_PREFIX`, `ERR_UNSUPPORTED_ADDRESS_FORMAT`,
`ERR_MISSING_I105_SENTINEL`, `ERR_I105_TOO_SHORT`, `ERR_INVALID_I105_CHAR`,
`ERR_INVALID_HEX_ADDRESS` and `ERR_DECODE_RESOURCE_LIMIT` as today (an I105
payload longer than 16,384 symbols is refused with `ERR_DECODE_RESOURCE_LIMIT`
before base conversion). A numeric sentinel is read with each canonical
sentinel of one to five digits, and the bound applies to every reading before
any is converted. Every reading whose payload has at most 66 symbols (the
longest ID literal payload, section 2.4) is converted; of the longer readings,
which never yield an ID, only one is: the reading under the expected chain
discriminant when the caller names one and the literal carries it, otherwise
the first that passes the alphabet check. Without a successful reading, the
error is the expected reading's text error, else the first parser error of a
converted reading, else the first reading's text error. Today's decoder
converts every reading, so a literal longer than an ID that has two or more
long readings, the true one not first, and no expected discriminant now gives
the first reading's `ERR_CHECKSUM_MISMATCH` where today's gives the later
reading's parser error (for example `ERR_INVALID_NORM_VERSION` for a retired
literal). No literal reads as an ID under two sentinels: two readings differ
by one payload symbol, so one has 66 symbols and is a protocol ID, whose first
digit is 1, and its other 59 digits spell a number with header byte `0x02` or
`0x03`. `ERR_UNSUPPORTED_ADDRESS_FORMAT` stays the refusal for that case. The
canonical hex decoder decodes only a 100-digit form; any other digit count
gives the parser's error for that many bytes (empty input, header, length)
without decoding them. The public `AccountId` text entry point keeps today's
result for a numeric sentinel with a leading zero (`n0753…`): the commitment
decoder reports `ERR_MISSING_I105_SENTINEL`, while `AccountAddress::parse_encoded`
keeps `ERR_UNSUPPORTED_ADDRESS_FORMAT` and `AccountId::parse_encoded` keeps
`AccountIdParseError::InvalidFormat`. The codes
`ERR_UNKNOWN_CURVE`, `ERR_UNSUPPORTED_IMPLEMENTATION`,
`ERR_UNKNOWN_CONTROLLER_TAG`, `ERR_INVALID_PUBLIC_KEY`,
`ERR_KEY_PAYLOAD_TOO_LONG`, `ERR_MULTISIG_MEMBER_OVERFLOW`,
`ERR_INVALID_MULTISIG_POLICY` and `ERR_UNEXPECTED_TRAILING_BYTES` leave the ID
parser. Section 3.2's preimages are built in `account/commitment.rs`
(`single_key_preimage`, `multisig_preimage`), which reports a key or policy that
breaks a shape rule as `CommitmentInputError`; the address-side
controller-payload codec is deleted at the flip (section 4). A malformed witness
is reported as in section 5.3.

Because an unassigned curve parses, reading the algorithm is fallible:
`AccountId::single_key_algorithm()` returns `Result<Algorithm,
AccountAlgorithmError>` with `NotSingleKey` and `UnassignedCurve(u8)`, and
`CurveId::algorithm()`, which today ends in `unreachable!` for an unknown
identifier (`curve.rs`), becomes `CurveId::try_algorithm() -> Option<Algorithm>`.
No path from ID bytes may reach a panic.

Norito encodes an `AccountId` as a byte string of its 50 ID bytes: the
`AccountId` payload is exactly the payload of a `Vec<u8>` holding them, with no
field prefix, tag or header of its own (today's `AccountId` is likewise
transparent over its controller's payload). Under `norito.md`'s byte-sequence
rule that payload is the count followed by the raw bytes: an 8-byte
little-endian count in the minor-0 layouts, with or without `COMPACT_LEN`, and
a shortest-form varint in the dense layout. The count is always 50 (`0x32`); it
is there because every byte string carries its count, not because the length
varies. A decoder reads the counted bytes under the active decode limits and
passes them to this parser, so any other count gets the parser's error for
those bytes. Where an `AccountId` sits inside another value, that value frames
it as it frames any other child: a record field, an `Option` payload, a
sequence element, a tuple member and a map key or value each put the active
layout's per-value length prefix in front of it, and an `Option` puts its
one-byte tag before that prefix. A map keyed by `AccountId` orders its entries
by the ID bytes (`Ord` below). For V1 of section 10 (ID bytes
`0401e8e8…486e10`, written `ID`):

| Position | Default layout (`COMPACT_LEN`) | Fixed prefixes (flags `0x00`) | Dense (minor 1) |
| --- | --- | --- | --- |
| Bare payload | `32 00 00 00 00 00 00 00` ID, 58 bytes | the same, 58 bytes | `32` ID, 51 bytes |
| Record field, sequence element, tuple member, map key | `3a` then the bare payload, 59 bytes | `3a 00 00 00 00 00 00 00` then the bare payload, 66 bytes | `33` then the dense payload, 52 bytes |
| `Option<AccountId>` field, `Some` | `3c 01 3a` then the bare payload, 61 bytes | `43 00 00 00 00 00 00 00 01 3a 00 00 00 00 00 00 00` then the bare payload, 75 bytes | `35 01 33` then the dense payload, 54 bytes |
| `Option<AccountId>` field, `None` | `01 00` | `01 00 00 00 00 00 00 00 00` | `01 00` |

A sequence or map adds its count before its elements (8 bytes little-endian in
the minor-0 layouts, a varint in the dense one). A complete frame of an
`AccountId` (`norito::encode_canonical`) is the 40-byte Norito header followed
by the bare payload, with no padding between them, since 40 is a multiple of the
type's alignment. The header's schema hash is that of the declared frame name,
today `iroha_data_model::account::model::AccountId`; whether the flip changes
that name is section 11 item 29. Its flags byte is `0x00`, not `0x02`: Norito
sets `COMPACT_LEN` in a header only when the payload wrote a per-value length
prefix (`norito` `finalized_encode_flags`), and a bare `AccountId` writes none,
so its complete frame is the same 98 bytes in both minor-0 layouts. A value that
holds an ID writes the ID's prefix and keeps `COMPACT_LEN`. SDKs must not assume
`0x02`. For V1, under today's frame name (measured by the flip lane's codec test
in box `flp`; the checksum recomputed independently):

| Field | V1 bytes |
| --- | --- |
| Magic | `4e 52 54 30` (`NRT0`) |
| Major, minor | `00 00` |
| Schema hash | `60e81473aed0a1276f1c5776d0f69c38` |
| Compression | `00` (none) |
| Payload length | `3a 00 00 00 00 00 00 00` (58) |
| CRC64-XZ of the payload | `c1 a9 f4 0e cf 42 a4 99` |
| Flags | `00` |
| Payload | `32 00 00 00 00 00 00 00` ID |

The JSON form, as a value and as an object key, stays the I105 literal
(`canonical_i105`). Every other byte carrier (Torii hex headers, off-chain
envelopes, SCCP codec 3, IVM pointer-ABI payloads) uses the 50 bytes alone, with
no count. The vectors of section 10 do not pin these frames yet (section 11 item
10).

A `PublicKey` is framed differently, and its bytes depend on the frame around
it. Its bare payload (`iroha_crypto` `PublicKeyCompact`) is a `ConstVec<u8>` of
the algorithm tag followed by the key bytes, and `ConstVec` frames every element
in the layout of the enclosing frame (`iroha_primitives` `const_vec.rs`, through
`write_element_slice`, which reads the active layout flags). In the minor-0
layouts that is the 8-byte count, then each byte as `[len = 1][byte]`, whose
prefix is `01` under `COMPACT_LEN` and `01 00 00 00 00 00 00 00` under flags
`0x00`; only the dense layout writes the bytes raw after a varint count. An
Ed25519 key (tag `0x00`, 33 elements) therefore has a 74-byte payload under
`COMPACT_LEN` (8 + 33 × 2; `21 00 00 00 00 00 00 00 01 00 01 d7 01 5a …` for
V1's key) and a 305-byte payload under flags `0x00` (8 + 33 × 9). The same key
has different bytes in different carriers, and one Connect approval holds two of
them:

| Carrier | Layout | Key bytes |
| --- | --- | --- |
| Connect approval preimage, `account_public_key` (section 6.4) | `norito::encode_canonical`, which encodes under `COMPACT_LEN` whatever layout is active around it: the complete frame, the 40-byte header (flags `0x02`; schema hash `b6b01d0a3d2b9cfe06ff97af6ba0f622` of frame name `iroha_crypto::PublicKey`), then the payload | 114 for Ed25519 (40 + 74); 3,954 for ML-DSA-65 (40 + 8 + 1,953 × 2) |
| Connect `Approve` control frame, `account_public_key` field (section 6.4) | Connect's zero-flag layout (`connect.rs`: `CONNECT_LAYOUT_FLAGS = 0`, `encode_field`): the control body writes the field's 8-byte little-endian length, then the bare payload with 8-byte element prefixes | for Ed25519, the field length `31 01 00 00 00 00 00 00`, then the 305-byte payload: `21 00 00 00 00 00 00 00`, then `01 00 00 00 00 00 00 00` and one key byte, 33 times |
| Oracle `Observation`'s `provider_key` (section 6.2), its last record field | the layout that the frame carrying the observation declares; in the current layout a `SubmitOracleObservation` instruction is a complete frame of its own (`norito.md`, "Transaction Payload Layout"), so its header's flags decide | under `COMPACT_LEN`, the field prefix `4a`, then the 74-byte payload, which therefore ends the observation's encoding (the data-model test `observation_with_a_noncanonical_provider_key_does_not_decode`); under another layout, that layout's rules above |

The witness's `key` (section 5.2) is a `Vec<u8>` and an `AccountId` a byte
string, so both write their bytes raw after the count, in every layout.

`Ord` on `AccountId` is lexicographic order of the ID bytes: single-key IDs sort
before multisig IDs, which sort before protocol IDs.

### 2.4 Text forms

**I105** is unchanged: `sentinel` · base-105 digits of the ID bytes (most
significant first, one `0` digit per leading zero byte) · the six Bech32m
checksum values over hrp `snx` and the ID bytes regrouped into five-bit values,
each written with the I105 alphabet (`crates/iroha_data_model/src/account/address.rs`
`encode_i105_literal`, `I105_SYMBOLS`). The checksum covers the ID bytes, not the
sentinel; the parser compares the sentinel with the expected chain discriminant
as today. After base-105 decoding, the bytes go through section 2.3.

Because the header and length are fixed, the digit count is fixed:

| Class | Digits | Characters, 4-character sentinel (`sora`, `test`) | First symbol after the sentinel |
| --- | --- | --- | --- |
| Single key | 59 | 69 | `Q` for curves `0x01`–`0x05`, `R` for `0x0A`–`0x11` (`Q` to `W` over all non-zero bytes) |
| Multisig | 59 | 69 | always `ｶ` (half-width katakana, three UTF-8 bytes) |
| Protocol | 60 | 70 | always `2` |

The first-symbol column is informative; parsers must not rely on it. Other
sentinels (`dev`, `n<decimal>`) change only the sentinel length.

**Canonical hex** (`0x` and lowercase hex of the ID bytes; 102 characters) stays
the ASCII transport form for `X-Iroha-Account` and diagnostics. It is not a
runtime literal for parsers that take I105. The decoder accepts only that form:
a missing `0x`, an odd digit count or an uppercase digit is
`ERR_INVALID_HEX_ADDRESS` (vector N21).

## 3. Commitment function

### 3.1 BLAKE2b parameters

Unkeyed BLAKE2b (RFC 7693) with:

| Parameter | Value |
| --- | --- |
| digest length | 48 for every class |
| key length | 0 (no key block is processed) |
| salt | 16 zero bytes |
| personalization | the 16 ASCII bytes `iroha:acct:id:v1` (no padding needed) |
| fanout, depth | 1, 1; leaf length, node offset, node depth, inner length 0 |

Reference: Python `hashlib.blake2b(preimage, digest_size=48, person=b"iroha:acct:id:v1")`.
The digest length is a BLAKE2b parameter, so a 48-byte output is not a prefix
of a 64-byte one and is unrelated to a 32-byte one; never truncate.

This digest has **no empty-key MAC block**. `MultisigPolicy::try_digest_blake2b256`
(`crates/iroha_data_model/src/account/controller.rs`) feeds 128 zero bytes before
its input to preserve a quirk of `blake2` 0.10; the account commitment must not
do that. In Rust use the unkeyed constructor with personalization (for `blake2`
0.11, `Blake2bMac::<N>::new_with_salt_and_personal(None, &[], b"iroha:acct:id:v1")`
with no extra update), and check it against section 10. Do not use
`iroha_crypto::Hash`, which is a different construction.

### 3.2 Preimages

The first preimage byte is the ID's header byte, so classes and future
normalizations are domain-separated inside one personalization.

**Single key:** `0x04` · the existing single-key controller payload:

- key of at most 255 bytes: `0x00` · `curve_id:u8` · `key_len:u8` · `key`;
- longer key: `0x02` · `curve_id:u8` · `key_len:u16 BE` · `key`.

`key` is the algorithm's canonical public-key encoding (`PublicKey::to_bytes`),
validated as today (Ed25519 canonical and not small-order, secp256k1 33-byte
compressed SEC1, ML-DSA-65 1,952 bytes, ML-DSA-87 2,592 bytes, SM2 with its
distinguishing-identifier prefix).

**Curve identifiers are not wire tags.** The ID and its preimage use the
account `curve_id`; the witness and every `PublicKey` Norito or JSON form use
the `PublicKey` wire tag (the `Algorithm` discriminant,
`crates/iroha_crypto/src/algorithm.rs`). The two numberings differ for every
algorithm:

| Algorithm (canonical name) | Account `curve_id` | `PublicKey` wire tag | Key payload bytes |
| --- | --- | --- | --- |
| `ed25519` | `0x01` | 0 | 32 |
| `ml-dsa` (ML-DSA-65) | `0x02` | 4 | 1,952 |
| `bls_normal` | `0x03` | 2 | 48 |
| `secp256k1` | `0x04` | 1 | 33 |
| `bls_small` | `0x05` | 3 | 96 |
| `gost3410-2012-256-paramset-a` | `0x0A` | 5 | 64 |
| `gost3410-2012-256-paramset-b` | `0x0B` | 6 | 64 |
| `gost3410-2012-256-paramset-c` | `0x0C` | 7 | 64 |
| `gost3410-2012-512-paramset-a` | `0x0D` | 8 | 128 |
| `gost3410-2012-512-paramset-b` | `0x0E` | 9 | 128 |
| `sm2` | `0x0F` | 10 | 67 to 8,258 (section 5.7) |
| `ml-dsa-87` | `0x10` | 11 | 2,592 |
| `aigis-sig2-sm3` | `0x11` | 12 | 1,312 |

`AccountController::account_id()` maps a key's `Algorithm` to its curve
identifier with `CurveId::from_algorithm` (`curve.rs`), never by casting the
tag. A tag used as a curve identifier yields a different, valid-looking ID that
no witness binds: Ed25519's tag 0 is the reserved curve byte, ML-DSA-65's tag 4
is secp256k1's curve and secp256k1's tag 1 is Ed25519's curve. Value sent to
such an ID is unspendable, so section 10 pins these confusions as negative
vectors.

**Multisig:** `0x0C` · the existing multisig controller payload:
`0x01` · `version:u8` (=1) · `threshold:u16 BE` · `member_count:u16 BE` ·
per member `curve_id:u8` · `weight:u16 BE` · `key_len:u16 BE` · `key`.
Members appear in `MultisigPolicy`'s canonical order: ascending by the
algorithm's canonical name in ASCII bytes (`"aigis-sig2-sm3"`, `"ed25519"`,
`"ml-dsa"`, `"ml-dsa-87"`, `"secp256k1"`, ...; a name sorts before any longer
name it prefixes), then by key bytes, with no duplicates (`controller.rs`
`policy_key`). `PublicKey`'s own `Ord` follows the wire tag and must not be used
for this order. The policy must pass `MultisigPolicy::validate_canonical_members`
(version 1, 1 to 65,535 members, non-zero threshold and weights, strictly
increasing members, threshold at most the total weight).

These are the payloads every SDK already encodes for I105 today; the section 10
generator reproduces the 31 retired-layout encodings in
`fixtures/account/address_vectors.json` and `fixtures/account/multisig_wire_v1.json`
(21 I105 literals and 10 controller payloads, among them an eleven-algorithm
policy) from them.

**Protocol:** `0x14` · `frame(domain)` · `field_count:u64 BE` · `frame(field)`
for each field in order, where `frame(x)` is `len(x):u64 BE` · `x`. `domain` is
the existing unique versioned constant of each owner (for example
`iroha:bond:vault:v1`) and the fields are its existing derivation inputs, so
the framing matches `protocol_key.rs` without its transcript label and counter.

### 3.3 Security

Every class uses a 48-byte digest and needs **collision** resistance. Finding
any two controllers with one ID costs about 2^192 BLAKE2b evaluations
classically; collision search on a 384-bit digest is NIST category 4 by
definition. Quantum collision search (Brassard–Høyer–Tapp, about 2^128 queries)
needs 2^128 quantum-accessible memory and is not cheaper than parallel classical
search under realistic cost models. An outsider who targets an existing ID
needs a second preimage: about 2^384 evaluations classically and 2^192 Grover
iterations, divided by T and √T when T accounts are searched at once.

Who could exploit a collision:

- **Multisig:** a member who builds the policy could prepare two policies with
  one ID, an honest-looking `P` that co-signers and depositors accept and a `P'`
  that the member alone controls, and then sign with `P'`.
- **Single key, jointly generated keys:** threshold, MPC and aggregated keys
  (for example BLS) come from several participants. A participant who
  contributes last, or can grind its contribution, chooses both sides of the
  comparison: it searches for a joint key whose ID equals the ID of a key it
  holds alone. That is a collision search, not a second preimage.
- **Single key, keys attested for one particular key:** KAGEMUSHA intake
  (section 6.5) and off-chain signing-key records
  ([`account_signing_keys.md`](account_signing_keys.md)) bind evidence to one
  key. A party that prepared two keys with one ID could have one attested and
  sign with the other.
- **Protocol:** derivation fields can carry participant-chosen values, so one
  party could try to alias two protocol identities.

FIPS 204 sizes ML-DSA-65's commitment hash `c̃` at 48 bytes, so a 48-byte ID
matches the default signature algorithm. A 32-byte digest would give 2^128
collision resistance, NIST category 2 by definition, below the category 3 of
ML-DSA-65.

Key exposure: ledger state does not show a single-key controller until the
account's first signed object reveals it and section 7.1 records it. This is
not a confidentiality property. Every peer and relay that sees a signed object
before it commits (gossip, mempool) learns the key, as does anyone the owner
showed it off-chain (Connect, KAGEMUSHA intake, wallet exports). Nothing in
this design relies on a key staying hidden.

### 3.4 Determinism

The commitment is a pure function of bytes: no floating point, no
hardware-dependent path, no randomness, no state. SIMD or other accelerated
BLAKE2b implementations must produce identical output; the section 10 vectors
pin it. Kotodama computes commitments of literal keys at compile time with the
same function.

## 4. API

- `AccountId::new(PublicKey)` and `AccountId::new_multisig(MultisigPolicy)` keep
  their signatures and compute the commitment; `AccountId::protocol(domain,
  fields)` is new.
- `AccountController` stays the controller type (`Single(PublicKey)`,
  `Multisig(MultisigPolicy)`) for fully validated controllers: the controller
  record (section 7.1) and the section 6.2 witnesses whose verifiers check a
  signature as soon as they decode them. It gains
  `account_id() -> Result<AccountId, CommitmentInputError>`, the ID of
  `commitment_id_bytes()`. The accessor is fallible and has no panicking form: a
  key wiped by `zeroize_for_confidential_discard` has no commitment, and no
  accessor reachable from decoded input may panic (section 2.3).
  `AccountId::is_bound_to` answers `false` for such a controller.
- `AuthorityWitness` (owned) and `AuthorityWitnessRef<'_>` (borrowed) are new:
  the transaction witness of section 5.2, a controller as algorithm-tagged key
  bytes that decoding never turns into keys. Its `Single` variant is also the
  key witness of signed queries and sealed commitments (sections 5.5 and 5.6). `AuthorityWitness` gains
  `account_id()` over those bytes. A transaction's witness is read through the
  checked accessors below, never directly. Consumers check a binding with
  `witness.binds(&authority)` (a controller: `authority.is_bound_to(&controller)`)
  and never compare `commitment_id_bytes()` with an ID. Step A of section 5.3
  has one conversion into keys: `AuthorityWitnessRef::single_public_key()` and,
  for a member of a policy view, `CommitmentMember::public_key()`, each
  `-> Result<PublicKey, WitnessKeyError>`. `WitnessKeyError` separates
  `NotSingleKey` (a multisig witness), `UnsupportedImplementation` and
  `MalformedKey`, and the decoded key's payload equals the witness bytes.
- A carried witness is untrusted input until steps W1 to W4 of section 5.3
  pass, so no API on `SignedTransaction` yields a key, an algorithm or a policy
  member before they do. The accessors (`transaction/signed.rs`, re-exported
  from `iroha_data_model::transaction`):

  | Accessor | Checks | Yields |
  | --- | --- | --- |
  | `SignedTransaction::bound_authority_witness() -> Result<BoundAuthorityWitness<'_>, TransactionSignatureError>` | W1, W2, W2b, W3 and W4, in that order; decodes no key | the bound witness |
  | `BoundAuthorityWitness::view() -> AuthorityWitnessRef<'_>` | none further | the witness, whose keys and members are the authority's own |
  | `BoundAuthorityWitness::authorizing_keys() -> Result<AuthorizingKeys<'_>, TransactionSignatureError>` | for multisig, the section 5.4 bundle checks in their order; decodes no key | `AuthorizingKeys::Single { algorithm, key }`, or `AuthorizingKeys::Multisig { policy, members }` with the member each bundle entry names, in bundle order: the keys step A admits |
  | `SignedTransaction::carried_authority_witness() -> CarriedAuthorityWitness<'_>` | none | the bare encoding (`encode()`) and its length (`encoded_len()`), for encoding, size accounting (section 5.8) and diagnostics; no key, algorithm or member accessor |

  `SignedTransaction::authority_witness()` is removed.
  `SignedTransaction::verify_signature` is built on `bound_authority_witness()`
  and `authorizing_keys()`, so Core does not copy the checks. The reason is the
  forgery input: a payload naming the authority of one account, with the
  witness and signature of another key. A key read from the carried witness
  without W4 verifies that signature, and the transaction is accepted under the
  first account's authority. Section 5.3 lists the paths that must take their
  key from the checked accessor.
- `AccountId` gains `class()`, `curve_id() -> Option<u8>` (the clear byte of a
  single-key ID), the fallible `single_key_algorithm()` of section 2.3 and
  `is_bound_to(&AccountController) -> bool`.
- `AccountId` holds its 50 bytes inline (`size_of::<AccountId>() == 50`) and,
  like `AccountAddress`, derives `Clone` but not `Copy` at the flip: `Copy`
  would turn every existing `.clone()` of an ID into a `clippy::clone_on_copy`
  finding, so both allow `missing_copy_implementations` with that reason, and a
  later commit may derive `Copy` together with the clone sweep. An enum whose
  variant holds an inline ID outgrows its siblings; it allows
  `variant_size_differences` with a reason rather than boxing the ID, which
  would allocate per value for no wire or semantic gain.
- `AccountAddress` keeps its JSON at the flip: the writer emits the canonical
  hex of section 2.4, and the reader accepts an I105 literal or that exact hex
  form and no other hex spelling. `AccountId`'s JSON is I105 alone. Whether
  `AccountAddress` keeps a JSON form of its own is open item 39.
- An ID cannot produce a controller, so these are deleted (use counts from the
  2026-12-09 inventory, repository-wide, tests included):

  | Deleted | Uses | Replacement |
  | --- | --- | --- |
  | `AccountId::try_signatory()` | 251 in 163 files | The witness of the object being verified (section 6.2), the executing transaction's bound witness or the controller record for the execution readers of section 7.1, or the comparison `AccountId::new(key) == id` where the caller already holds the key |
  | `AccountId::expect_single_signatory()` | 197 in 81 files (4 production) | Tests and fixtures keep the `KeyPair` that made the ID and use its public key; the 4 production uses compare `AccountId::new(key)` (section 6.10) |
  | `AccountId::multisig_policy()` | 41 in 23 files | The controller record, the single stored source of a multisig policy (section 7.3), or a policy witness (section 6.2) |
  | `AccountId::controller()` | account uses among 158 `.controller()` call sites | As for `try_signatory()` |
  | `AccountId::set_signatory()`, `AccountId::signatory_matches()` | 0 callers each | Nothing; `signatory_matches` becomes `AccountId::new(key) == id` |
  | `Account::try_signatory()`, `Account::expect_single_signatory()`, `Account::controller()` | forwarders | As above |
  | `AccountAddress::to_account_controller()`, `ControllerPayload::to_account_controller()` (`account/address.rs`) | 6 uses in 1 file | Nothing: the address decoder yields only the ID. The address-side controller-payload codec (`account/address/decode.rs` and its encoder) is deleted at the flip: section 3.2's preimages are built in `account/commitment.rs`, which never used it, and the adoption import crate carries its own `predecessor_…` copies (section 9.3.6) |
  | Module `account::prepared_decode` (`ChargedAccount`, `AccountDestination`, `ControllerCustody`, its JSON decoder) | 33, 25 and 32 uses; 68 production uses in 8 to 9 files | Plain bounded `AccountId` decoding. The flip commit deletes the whole module, with no reduced form kept for its consumers: they decode an ID with `AccountId`'s own Norito decoder under the active decode limits, its JSON decoder or `AccountId::parse_encoded`, and drop their account custody and allocation terms rather than report zero. The module exists to charge embedded keys during decode, and an ID is now 50 bytes |

- The admission-clone helpers shrink: `AccountId::for_each_admission_clone_layout`
  (`account.rs`) reports one fixed-size layout instead of walking keys, the
  account layouts in `block/consensus/root_fees/exemptions.rs` follow it, and
  the transaction witness is charged by the same helper on `AuthorityWitness`
  in place of `AccountController::for_each_admission_clone_layout`
  (`account/controller.rs`).
- The `TransactionBuilder` signing APIs (`transaction/signed.rs`) that survive
  take the witness: `try_sign_multisig_with_policy` (and its panicking form
  `sign_multisig_with_policy`) takes the policy, and `try_build_with_signature`
  takes the public key for an external single-key signature. Signing with a
  private key (`sign`) derives the witness from the key. The client builder
  follows. `build_with_signature(signature)`, `try_sign_multisig(signers)` and
  `sign_multisig(signers)` read the controller out of the ID. Preparation moves
  every caller whose surviving form needs nothing the series adds; the series
  commit that adds what a remaining caller needs moves it. They are deleted at
  the flip (section 9.4). From series step 1 until then, `try_sign_multisig`
  attaches the policy it reads from the ID and names each signer by its member
  index, so it refuses at construction what admission used to refuse later:
  a single-key authority with `AuthorityPolicyMismatch`, and a signer that is
  not a member of the policy with `UnknownMultisigSigner`. `sign_multisig`
  panics at the same points. Tests pin both outcomes.
- `TransactionBuilder::try_build_with_multisig_signatures(policy, signatures)`
  is new: it builds a multisig transaction from external signatures, as
  `try_build_with_signature` does for one key. In order:
  1. The authority must be `AccountId::new_multisig(policy)`, or
     `AuthorityPolicyMismatch`.
  2. It merges any bundle attached with `with_multisig_signatures` and sorts
     the entries by member.
  3. It runs the section 5.4 checks in the order verification uses:
     `NoSignatures`, then `NonCanonicalMultisigSignatures` for a duplicate
     member, then `UnknownMultisigSigner` for an index past the members.
  4. It takes the first entry's signature as the primary signature and
     attaches the policy as the witness.

  It verifies no signature and runs no payload-state check, as
  `try_build_with_signature`.
- New errors join the enum of their nearest siblings (paths below
  `crates/`):

  | Error | Enum | File | Raised |
  | --- | --- | --- | --- |
  | `ProtocolAuthority`, `AuthorityWitnessMismatch`, `MalformedAuthorityWitness` | `TransactionSignatureError` | `iroha_data_model/src/transaction/signed.rs` | steps W1, W2 and W4, W3 and A (section 5.3); the sealed-commitment order and `try_sign` (section 5.6) |
  | `AuthorityPolicyMismatch` | `TransactionSignatureError`; the temporary `MultisigSigningError` is deleted | `iroha_data_model/src/transaction/signed.rs` | the builder only: `TransactionBuilder::try_sign_multisig_with_policy` (section 5.2) and `try_build_with_multisig_signatures` (above); admission never raises it |
  | `AuthorityWitnessMismatch` | `SignatureRejectionCode` | `iroha_core/src/tx.rs` | rejection code of W2 and W4 |
  | `AuthorityKeyMismatch` | `SignedQueryValidationError` | `iroha_data_model/src/query/mod.rs` | witness variant and binding of a signed query (section 5.5) |
  | `MultisigRegistrationRequired`, `AccountControllerConflict` | `AccountAdmissionError`, reported at execution start as `ValidationFail::InstructionFailed(InstructionExecutionError::AccountAdmission(_))` | `iroha_data_model/src/isi/mod.rs` | execution start (section 7.1, order); `MultisigRegistrationRequired` also at implicit receive (section 7.3) |
  | `AccountControllerMismatch`, `AccountControllerRequired`, `InvalidAccountController`, `ProtocolAccountRegistration`, `ProtocolAccountNotCreated`, `UnassignedCurve` | `AccountAdmissionError`, inside `InstructionExecutionError::AccountAdmission` | `iroha_data_model/src/isi/mod.rs` | registration, implicit receive and the clear-curve check (section 7.3) |
  | `ProtocolIssuer`, `IssuerControllerUnrevealed` | `AxtIssuerResolutionError` | `iroha_core/src/nexus/space_directory.rs` | AXT issuer binding (section 7.1) |
  | `AccountController(AccountId)` | `FindError` | `iroha_data_model/src/query/error.rs` | a section 7.1 reader finds no record |
  | Object binding errors | the enum section 6.2 names for each object | the object's file | section 6.2 |

  `MalformedAuthorityWitness(String)` carries diagnostic text, as
  `CryptoError(String)` does. `TransactionSignatureError` derives no codec
  (`Debug, Clone, PartialEq, Eq, Error`), so the text is never stored, hashed
  or emitted as an event. Core maps each new variant to a fixed code in
  `signature_rejection_code` (`iroha_core/src/tx.rs`); the first three rows are
  the codes of the section 5.3 table:

  | Variant | `SignatureRejectionCode` | Code |
  | --- | --- | --- |
  | `ProtocolAuthority` | `UnsupportedAuthority` (existing) | `PRTRY:TX_UNSUPPORTED_AUTHORITY` |
  | `AuthorityWitnessMismatch` | `AuthorityWitnessMismatch` (new) | `PRTRY:TX_AUTHORITY_WITNESS_MISMATCH` |
  | `MalformedAuthorityWitness` | `MalformedSignature` (existing) | `PRTRY:TX_SIGNATURE_MALFORMED` |
  | `AuthorityPolicyMismatch` | `AuthorityWitnessMismatch` | `PRTRY:TX_AUTHORITY_WITNESS_MISMATCH` |

  `AuthorityPolicyMismatch` is raised only by the builder. Every total map over
  `TransactionSignatureError` that needs a rejection code gives it
  `AuthorityWitnessMismatch`'s code. The diagnostic text survives only in
  `SignatureVerificationFail.detail`,
  which has no codec either. No projection carries it into a serializable
  value: where an admission failure becomes an execution rejection
  (`tx.rs` `execution_attempt_from_admission_failure`, used by network
  execution in `state/output_network.rs`), the
  `TransactionRejectionReason::Validation(ValidationFail::NotPermitted(..))` it
  builds holds fixed text for `MalformedAuthorityWitness`, never `detail`, so
  two W3 diagnostics never give two rejection reasons. Torii returns the text
  to the submitter in the HTTP
  error envelope beside the `x-iroha-reject-code` header
  (`lib_pipeline_handlers.rs` `accept_transaction_metadata`), and logs it. MCP's
  `signature_error_code` (`iroha_torii/src/mcp/transaction_artifacts.rs`) maps
  every variant to a closed `SignatureFailureCode` and echoes no diagnostics.
  It gains `protocol_authority`, `authority_witness_mismatch` and
  `malformed_authority_witness`, one per new admission variant, as it names the
  existing ones, and maps `AuthorityPolicyMismatch` to
  `authority_witness_mismatch`.

## 5. Controller witness

### 5.1 Binding rule

A witness `W` binds to an ID when `W.account_id()` equals the ID byte for byte.
That one comparison covers the class, the clear curve identifier and the
digest. Verifiers never compare a witness with a stored controller instead.

No producer emits an object whose witness does not bind the account it names.
The transaction builder (section 5.2), `SignedSealedTransactionCommitment::try_sign`
(section 5.6), the Connect approval encoder (section 6.4) and every `try_sign`
constructor of a section 6.2 object refuse such a witness before they sign or
encode. Two exceptions. Query signing attaches the key and leaves the refusal
to `verify_signature` (section 5.5). The data model's DA ingest and pin-scope
signers (`da/ingest.rs` `try_sign`, `try_add_signature` and
`try_add_pin_scope_signature`, from unit B3) refuse a key that does not bind a
single-key owner and every key for a protocol owner, but sign with any key for
a multisig owner: from the flip the owner's ID carries no policy, so a member
cannot be told from a stranger there. Torii and Core check membership against
the owner's controller record before any signature work (section 6.2, open
item 22; section 11, the review of B3).

### 5.2 Transactions

`SignedTransaction` (`crates/iroha_data_model/src/transaction/signed.rs`) gains
a fourth and last field:

```rust
pub struct SignedTransaction {
    signature: TransactionSignature,
    payload: TransactionPayload,                    // payload.authority is the 50-byte ID
    multisig_signatures: Option<MultisigSignatures>,
    authority_witness: AuthorityWitness,            // new: the witness
}

pub enum AuthorityWitness {
    Single { algorithm: Algorithm, key: Vec<u8> },  // key: PublicKey::to_bytes payload
    Multisig(AuthorityWitnessPolicy),
}

pub struct AuthorityWitnessPolicy {
    version: u8,
    threshold: u16,
    members: Vec<AuthorityWitnessMember>,           // in the order encoded
}

pub struct AuthorityWitnessMember {
    algorithm: Algorithm,
    key: Vec<u8>,
    weight: u16,
}
```

The witness is the controller as algorithm-tagged key bytes. Its Norito
decoder checks the framing and the `Algorithm` wire tag and validates no key,
so decoding a transaction never decodes a point; step W3 checks the witness's
structure and step A builds a `PublicKey` only for the keys the transaction
uses (section 5.3). `AccountController` is not the transaction witness: its
`PublicKey` members decode points as they are decoded.
`SignedTransaction::bound_authority_witness()` returns the witness only after
steps W1 to W4, and `carried_authority_witness()` yields its encoding and no
key (section 4). `AuthorityWitness::account_id()` hashes the bytes as encoded.

Norito encoding. `AuthorityWitness`, `AuthorityWitnessPolicy` and
`AuthorityWitnessMember` (`account/witness.rs`) derive the codec in the layout
of `norito.md` "Derived Record Layout": fields in declaration order, each
framed as `[len][payload]`, `Single` with tag 0 and `Multisig` with tag 1.
`algorithm` is `iroha_crypto::Algorithm`, a derived fieldless enum, so its
payload is its wire tag as a little-endian `u32` in the minor-0 layouts (a
varint in the dense layout), framed like any other field. It is not the
one-byte algorithm tag that leads a `PublicKey`'s bytes. `key` is a `Vec<u8>`:
an 8-byte count, then the bytes. In the default compact layout the bare
payload of V1's Ed25519 single-key witness is 50 bytes: the 4-byte variant
tag, the 5-byte `algorithm` field and the 41-byte `key` field. Each Ed25519
member of a multisig witness takes 50 bytes, and V5's witness is 171 bytes.
`account/witness/codec_tests.rs` pins V1, V2 (51 bytes) and V5 byte for byte,
and `tests/account_id_commitment_vectors.rs` pins the length and BLAKE2b-256
of every witness in the vectors.

JSON form. A witness's JSON is the JSON form of `AccountController`:
`{"kind":"Single","payload":"<key>"}` or `{"kind":"Multisig","payload":
{"version":1,"threshold":<t>,"members":[{"public_key":"<key>","weight":<w>},
...]}}`, where `<key>` is the `PublicKey` text spelling
(`account/witness/json.rs`). The decoder reads each key's algorithm and bytes
from that text (`iroha_crypto::public_key_text_parts`) without decoding the
key, and leaves the structure to step W3. It refuses an unknown field at
every level: the witness envelope (`kind`, `payload`), the policy and each
member. It inherits the `PublicKey` text cap
of `MAX_PUBLIC_KEY_PAYLOAD_BYTES` (8,258 payload bytes), which the Norito
decoder does not apply. Every witness that passes step W3 fits under the cap;
a W3-invalid key longer than the cap encodes to JSON but does not decode from
it.

The witness is:

- **outside the signed payload**: signatures still cover
  `HashOf<TransactionPayload>`;
- **outside the transaction identifier**: `SignedTransaction::hash` and the
  entrypoint hash still project only the payload;
- **inside** the envelope hash `HashOf<SignedTransaction>`, the
  `TransactionEntrypoint` wire, block bodies and `max_tx_bytes` accounting.

Malleability argument. The payload signs `authority`, and the ID binds the
controller. A relay that substituted another witness would need a second
preimage of the 384-bit digest that is also a controller it can sign with. Only
a party who prepared a collision before the account existed (a policy builder,
or a participant in a jointly generated key; section 3.3) could present another
controller, and that party could sign under it whether or not the witness were
signed. The witness's encoding is canonical (structurally valid keys, sorted
members, canonical Norito), so it cannot be re-encoded either. Placing it inside
the signature would therefore add nothing, and placing it outside the
identifier keeps the existing rule that the identifier commits to the signed
intent and that no authorization proof (signature, multisig bundle, witness)
creates a second identity. A `SealedTransactionReveal` commits to the full
signed transaction bytes, witness included.

What commits to the witness. The block header's Merkle root covers an external
transaction through `TransactionEntrypoint::hash`, which for an external
transaction is `hash_as_entrypoint`, a projection of the payload
(`block/payload.rs` `set_external_entrypoints`; `transaction/signed.rs`
`TransactionEntrypoint::hash`). The Merkle root and the inclusion proofs built
from it therefore cover the payload and not the witness, as they already do not
cover signatures. The witness is committed with the rest of the block body by
Sumeragi's `payload_hash`, `H(TAG_PAY ‖ payload)` over the block payload bytes,
which `block_hash` binds (`iroha_sumeragi/src/preimage.rs`), and by the executed
block's `executed_block_wire_hash`. Inclusion proofs need not cover it: the
witness authenticates itself against `payload.authority` (section 5.1), so a
holder of a payload proof checks a candidate witness by recomputing the ID.

Execution and fee metering read no unsigned part of the executing transaction's
envelope except its bound witness. The primary signature and the multisig
bundle are admission inputs only; per-byte fees bill the payload and the
witness (section 5.8). Code that today tests the executing transaction's
`multisig_signatures().is_some()` (for example the reputation-journal exemption
in `executor.rs`) tests the authority class instead, which step W2b makes
equivalent. A signed transaction carried inside an instruction
(`executor/generic_carrier.rs`) is a separate object and passes section 5.3,
W2b included, as its own verification: its check (`verify_source_signature`)
applies step L with the executing State's limits and step A with the committed
`CryptoAdmissionPolicyV1`, as admission does, and keeps admission's deferral
when this build lacks the source key's implementation. A source signed under an
algorithm that governance disallows is refused even where this build implements
it.

`TransactionBuilder` attaches the witness when signing: for a single key it
checks `AccountId::new(signing_public_key) == payload.authority` (existing
`AuthorityKeyMismatch`); for multisig, `try_sign_multisig_with_policy` takes the
policy with the bundle and checks `AccountId::new_multisig(policy) == payload.authority`
(new `AuthorityPolicyMismatch`).

### 5.3 Admission order and errors

The checks run in stateless `accept` (`crates/iroha_core/src/tx.rs`
`validate_with_now_and_signature_check`), in this order, on every path: the
ordinary path, the single-Ed25519 fast paths (`has_single_ed25519_signature`,
`parsed_single_ed25519_key`), `verify_signature_for_check` and the batch
prechecks, each of which applies steps L to A before it adds a transaction to a
batch. No path skips or reorders a step.

| Step | Check | `TransactionSignatureError` | Rejection code |
| --- | --- | --- | --- |
| L | Limits: signature count as `SignedTransaction::signature_count` reports it at most `max_signatures`; envelope length, witness included, at most `max_tx_bytes` | the existing limit errors | as today |
| W1 | Authority class is single key or multisig | `ProtocolAuthority` (new) | `PRTRY:TX_UNSUPPORTED_AUTHORITY` (`SignatureRejectionCode::UnsupportedAuthority`) |
| W2 | Witness variant matches the class | `AuthorityWitnessMismatch` (new) | `PRTRY:TX_AUTHORITY_WITNESS_MISMATCH` (new `SignatureRejectionCode::AuthorityWitnessMismatch`) |
| W2b | Bundle presence matches the class: absent for single key, present for multisig | `UnexpectedMultisigSignatures` / `MissingMultisigSignatures` (existing, moved here) | as today |
| W3 | Witness structure, decoding no key. Single key: the key bytes pass the algorithm's structural envelope (`iroha_crypto::validate_public_key_structure(algorithm, payload)`: exact length for every fixed-length algorithm; for SM2 the identifier prefix, UTF-8 identifier, length and SEC1 tag; section 5.7). Multisig: version 1, 1 to 65,535 members, canonical encoded length at most `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` (section 7.1; `MultisigPolicyError::PolicyTooLarge`), members strictly increasing in canonical order, non-zero weights, non-zero threshold at most the total weight, every member key structurally valid | `MalformedAuthorityWitness` (new) | `PRTRY:TX_SIGNATURE_MALFORMED` |
| W4 | `authority_witness.account_id() == payload.authority`, a hash over the canonical bytes with no key decoding | `AuthorityWitnessMismatch` | `PRTRY:TX_AUTHORITY_WITNESS_MISMATCH` |
| A | For each key the transaction uses (the single key; for multisig, the members the bundle references, after the bundle checks of section 5.4): the algorithm is in the committed `CryptoAdmissionPolicyV1`; this build implements it; the key decodes canonically | `AlgorithmNotPermitted`; `UnsupportedImplementation`; `MalformedAuthorityWitness` | as today; `PRTRY:TX_SIGNATURE_MALFORMED` for the last |
| S | Signature verification (existing; multisig per 5.4) | as today | as today |

Notes:

- **L moves first.** Today `ensure_signature_limit` and the `max_tx_bytes`
  check run after signature verification, at the end of
  `validate_with_now_and_signature_check`. They move first so that no hashing,
  key decoding or verification is spent on an oversized transaction.
- **Fee payment intent.** The envelope checks that precede the table today keep
  their place before L: `validate_common` (network domain, clock drift, and the
  fee payment intent in `validate_common_envelope`), then the TTL and expiry
  checks. None of them hashes or decodes a key.
  `SignedTransaction::verify_signature` also checks the fee payment intent
  (`TransactionPayload::validate_fee_payment_intent`) first, before W1.
- **Before the flip.** W1 refuses nothing: until the flip `AccountId::class`
  derives the class from the embedded controller, so a protocol account reports
  `SingleKey`. Step A cannot meet a malformed bound key: W4 compares the witness
  with the embedded controller (`AuthorityWitnessRef::binds`), which was
  decoded with the ID, so a key that binds decodes. Both refusals become
  reachable at the flip.
- **Step A's placement.** Today Core's algorithm admission
  (`ensure_signing_allowed`, `tx.rs`) runs before `verify_signature_for_check`,
  ahead of every witness check, and reads every policy member. It runs after
  W1 to W4 and the section 5.4 bundle checks instead: Core calls
  `bound_authority_witness()`, then `authorizing_keys()` (section 4), and
  admits exactly the keys `AuthorizingKeys` returns. Verification then decodes
  those keys and runs S.
- **Checked accessor on every fast path.** A path that accepts without the full
  `verify_signature` takes its key from the checked accessor
  (`bound_authority_witness()`, then `authorizing_keys()`), never from the
  carried witness. The paths:

  | Path | Site |
  | --- | --- |
  | Core's prechecked single-Ed25519 path | `tx.rs` `verify_signature_for_check`, `SignatureCheck::PrecheckedSingleEd25519` with `has_single_ed25519_signature`, which returns before verification |
  | The prepared-key path | `tx.rs` `parsed_single_ed25519_key`, stored as `PreparedTransactionMetadata::single_ed25519_key` and read by `verify_signature_for_check`'s batch verification, `single_ed25519_precheck_parts`, block `verify_ed25519_groups` and gossip `verify_ingress_ed25519_batches` |
  | Signature-check overrides | `SignatureCheck::Override`, which carries a precheck's verdict into admission (`validate_with_now_with_signature_result_and_prepared_metadata`; `validate_entrypoint_with_signature_check` with `signature_prechecked`) |
  | The block BLS batch precheck | `block.rs` `precheck_bls_transaction_signatures` |
  | Torii's Ed25519 batch precheck | `lib.rs` `precheck_transaction_batch_ed25519`, then `into_accepted_after_single_ed25519_precheck` |

  Each path has a test with the forgery input of section 4: authority `V`,
  the witness `Single { Ed25519, Ka }` of another key `Ka`, and `Ka`'s
  signature over the payload hash. The test expects refusal at W4
  (`AuthorityWitnessMismatch`) and no admission.

  The rule covers cached evidence too. Block validation's signature-evidence
  cache (`tx/signature_evidence.rs`, `Ed25519EvidenceContext::get_single`, read
  by `block.rs`) returns a parsed key, an equation, an encoded length and a
  cache key. It compares the candidate's whole `StatelessValidationCacheKey`,
  which covers the full envelope, witness and bundle included, before it
  returns any part of a record, as its writer already does; a match on the
  payload hash (`hash_as_entrypoint`) alone would hand one envelope's evidence
  to another with the same payload and signature and a different witness. Step
  L measures the candidate's own length, never a cached one, so a warm and a
  cold validation of one envelope give the same verdict.
- **Preparation follows L and A.** Work that a path does once to reuse later
  (identity hashes, `parsed_single_ed25519_key`, allocation for the referenced
  members) runs only after the envelope checks, L, W1 to W4 and step A's
  algorithm check. Torii decode, gossip preparation and block preparation
  (`tx.rs`) separate framing and length measurement, which L needs, from that
  work. This follows from "L moves first" (no hashing, key decoding or
  verification is spent on an oversized transaction) and from step A's
  placement (no key of a disallowed algorithm is parsed). Series step 1 lands
  the part the witness touches (no key decode, signature verification, use of
  cached evidence or allocation proportional to the witness before L and A),
  and unit 1b, before series step 2, moves the rest behind L and A: identity
  framing and hashes, metadata JSON depth parsing and the evidence lookup,
  which precede L on Torii decode and on shared, gossip and block preparation
  as they do at the base commit (section 9.4; open item 32).
- **Batch prechecks.** No batch path applies L to A before batching today:
  block validation (`block.rs` `precheck_bls_transaction_signatures` and
  `verify_ed25519_groups`), gossip ingress (`gossiper.rs`
  `verify_ingress_ed25519_batches`, called by `admit_transaction_gossip_entries`)
  and Torii (`lib.rs` `precheck_transaction_batch_ed25519`). Each applies L to
  A to a transaction before it adds the transaction to a batch.

  Batch selection and individual admission run one pre-signature validator with
  one reference time: the envelope checks that precede L (`validate_common`,
  TTL and expiry), then L to A. A batch's negative verdict (a failed Ed25519 or
  BLS batch, a per-input precheck rejection) is carried to step S and reported
  there, so the error of an earlier step keeps its precedence and a transaction
  gets the same verdict whether it arrives alone or in a batch. No path returns
  a batch verdict directly (Torii `routing.rs`, gossip `gossiper.rs`, block
  `verify_ed25519_groups`). A failed batch gives a member a negative verdict
  only for a failing equation that bisection or an individual check
  established; when none is established (a local refusal inside the batch
  verifier), every member stays unverified and is verified individually at the
  captured context (series step 1). Gossip deduplicates byte-identical frames
  early but claims a transaction's intent identity only after its envelope
  passes, so an invalid envelope with the same intent never displaces a valid
  one.
- **Torii's own checks come after.** Torii's registered-multisig guard
  (`routing.rs` `reject_direct_multisig_signing`, on both submission paths) and
  the application routes that build or receive a transaction and verify it
  before submitting (detached transfer, contract call, multisig actions and
  recovery in `routing.rs`, including the prepared-wire verifier; SoraFS
  moderation and repair in `sorafs/api.rs`; `sorafs/reserve_api.rs`), and the
  private-settlement bundle route (`private_settlement.rs`
  `handler_bundle_submit`, whose sponsor, signer-count, frame and network
  checks follow the pre-signature checks from series step 1), run after the
  steps of this table and the envelope checks before them. Their refusals
  never mask an earlier step's error: a registered multisig authority without a
  bundle gets `MissingMultisigSignatures` (W2b), not the guard's
  `UnsupportedAuthority`, and a disallowed algorithm gets
  `AlgorithmNotPermitted`, not a route's own error. Inspection that submits
  nothing stays independent of live policy.
- **Which Torii routes are admission paths.** A Torii route is an admission
  path, bound by this table's order and by "preparation follows L and A", when
  the signed-transaction bytes it holds are client-supplied, or not yet
  authenticated as server-authored, at the point where it would hash them. It
  then derives no identity (envelope, intent, payload or entrypoint hash) before
  the envelope checks, L, W1 to W4, bundle presence and A. The routes fall into
  these classes, as the above-Core lane traced them for the unit 1b review:
  - server-authored and authenticated before any hash, so not admission paths:
    prepared onboarding and faucet submit, which verify the server's signature
    over the prepared envelope, binding its wire SHA-256 and hash, before
    `decode_canonical_prepared_transaction` and `prepared_submit_outcome` hash
    it, and the SoraFS runtime forwarders, which sign with the node's own
    signer;
  - client-signed, with Core's pre-signature checks
    (`submission_pre_signature_checks`) before the first hash: the contract-call
    routes (`prepare_contract_call_request` builds the transaction only after
    the checks and the signature), the multisig propose, approve and cancel
    routes with their contract-call forms, the account recovery mutations, the
    SoraFS routes that take a caller-signed transaction (pin register, capacity
    declaration and telemetry, reserve, moderation, repair and orderbook) and
    the private-settlement bundle route;
  - routes that hash nothing in Torii and hand the transaction to Core
    (`accept_transaction_for_ingress`): `/v1/pipeline/transaction-entrypoints`,
    the Torii proxy's `SubmitTransaction`, the anonymous ballot route and, from
    unit 1b (section 9.4, D4), the single and batch submission handlers;
  - one exception, the exact-replay reconciliation of `POST /v1/assets/transfer`
    (next note).

  Transaction inspection (MCP) hashes a client artifact for display and submits
  nothing, so it is not an admission path.
- **The exact replay of a detached transfer (open item 40).**
  `POST /v1/assets/transfer` (`routing.rs` `submit_asset_transfer_request`, its
  Submit state) answers an exact replay of a transaction that the node already
  holds or has committed with that transaction's outcome, so a client whose
  applied transfer lost its response, and who retries after the TTL, hears that
  it was applied; a refusal as expired would invite a second payment. This is
  the one named exception to "preparation follows L and A", and it is narrow. It
  applies only when the envelope checks refuse the transaction for its time
  window alone (`TransactionExpired`). The route then runs L, W1 to W4, bundle
  presence and A, and only if all pass derives the identity and looks up the
  exact replay. A known transaction is reported after its signature verifies
  (S); an unknown one, or one that any of those checks refuses, gets the
  envelope checks' refusal. The order of the refusals the route reports is
  unchanged, and no identity is derived for an input that L, W1 to W4 or A would
  refuse. The proof Core returns for this case permits the replay lookup only:
  never admission, never the signature-evidence cache, and never skipping S. In
  every other case the route derives the identity only after the checks pass, as
  every admission path does. Until `1b-torii-handler-work` lands (section 9.4)
  the route hashes the transaction before the checks, as at the base commit.
- **Lane certification defers.** A lane's intrinsic signature check
  (`sumeragi/lanes/global.rs` `StatelessChecks`) maps `UnsupportedImplementation`
  to the existing local deferral (`sumeragi/lanes/mod.rs`), never to a
  rejection, because a missing local implementation says nothing about the
  transaction (structure before decoding, below). Certification checks only
  network and intrinsic signatures; global merge (`lanes/merge.rs`) applies the
  committed limits and policy before execution. A test pins the distinction.
- **What L counts.** L counts signatures as `signature_count` does: 1 for a
  single-key or protocol authority, the bundle length for a multisig authority,
  whose primary signature is the first entry's (section 5.4). A bundle attached
  to a single-key transaction is not counted; the envelope length in L bounds
  it, and W2b refuses it. This is today's count.
- **W2b before A.** Today both bundle-presence refusals run after step A's
  algorithm admission (`ensure_signing_allowed`, which covers the authority's
  keys and the bundle's signers). `verify_signature_for_check` (`tx.rs`), which
  every path reaches, refuses a bundle on a single-key transaction
  (`UnexpectedMultisigSignatures`) before any verdict, but
  `validate_with_now_and_signature_check` calls it after
  `ensure_signing_allowed`. A multisig transaction without a bundle is refused
  (`MissingMultisigSignatures`) only in the data model's
  `SignedTransaction::verify_signature`, also after step A. The cutover moves
  both to W2b, before A, on every path. A copy that a relay makes by attaching a
  bundle to someone's single-key transaction, which the queue's payload-hash
  deduplication cannot tell apart, therefore never reaches algorithm admission,
  the queue, or the handlers that treat a bundle as disqualifying
  (`executor/generic_carrier.rs`, the reputation-journal exemption in
  `executor.rs`).
- **Structure before decoding.** W3 and W4 need no cryptographic
  implementation, so every node computes and checks the binding of a policy
  whose members include algorithms it does not implement. `AuthorityWitness`
  keeps keys as algorithm-tagged bytes checked only by
  `validate_public_key_structure`, and step A constructs a `PublicKey` (point
  decoding included) only for the keys the transaction uses. A build that lacks an algorithm's
  implementation reports `UnsupportedImplementation` for a used key, never
  `MalformedAuthorityWitness`, and nothing for an unused one.
- **Change to today's rule.** Today algorithm admission rejects a multisig
  transaction when any member's algorithm is disallowed. Step A checks only the
  keys the bundle references. A multisig account whose policy contains a member
  whose algorithm governance later disallows therefore keeps working through
  its other members while their weight reaches the threshold; the disallowed
  member can no longer sign. A policy is validated in full once, at
  registration (section 7.3), and the controller record holds only fully
  validated policies.
- **W3's interface.** `AuthorityWitnessRef::check_structure` (and
  `AuthorityWitness::check_structure`, `account/witness.rs`) is step W3. It
  returns `WitnessStructureError`: `MalformedKey` for a key outside its
  algorithm's envelope, and `Policy` for a policy shape rule. Admission maps
  both to `MalformedAuthorityWitness`. A single key is checked with
  `validate_public_key_structure`. A multisig witness is checked first with
  the commitment's shape rules (`account/commitment.rs` `check_multisig`), then
  each member key with `validate_public_key_structure`. The shape rules
  include a member key of at most 65,535 bytes, as the preimage's
  `key_len:u16` requires (section 3.2). That rule decides no verdict, because
  every structurally valid key is at most 8,258 bytes (section 5.7); it only
  makes an oversized key a `Policy` error instead of `MalformedKey`.

### 5.4 Multisig bundle

`MultisigSignature { signer: PublicKey, signature }` repeats member keys that
the witness already carries. It becomes:

```rust
pub struct MultisigSignature {
    member: u16,                                    // index into the witness policy's canonical member list
    signature: SignatureOf<TransactionPayload>,
}
```

`verify_multisig_signatures` keeps its order with indices in place of keys.
Missing bundle (`MissingMultisigSignatures`) is step W2b. Then, before step A:
empty bundle (`NoSignatures`), strictly increasing `member`
(`NonCanonicalMultisigSignatures`), the primary `signature` equal to the first
entry's signature (`NonCanonicalMultisigSignatures`), every index below the
member count (`UnknownMultisigSigner`). Step A then admits and decodes the
referenced members' keys, and step S verifies each entry under its member's key,
then checks `InsufficientMultisigWeight`.

### 5.5 Signed queries

`SignedQuery` (`crates/iroha_data_model/src/query/mod.rs`) gains
`authority_key: AuthorityWitness` after `payload`, outside
`QueryRequestWithAuthority` and so outside the signed bytes. Queries stay
single-key only: the field is the witness of section 5.2 restricted to its
`Single` variant, and the order below refuses a `Multisig` value with a named
error before anything else is read from it.

The field is the raw witness, not a `PublicKey`, because a `PublicKey` field
validates and decodes its key while the query is Norito-decoded, before any
check below could run; the raw form keeps the transaction's order of
structure, binding, then decoding (section 5.3). It is `AuthorityWitness`
rather than a narrower single-key type because that gives a single-key witness
one canonical encoding, Norito and JSON, wherever it appears (transactions,
queries, sealed commitments and the Musubi release envelope), with one
decoder, one structural check and one commitment function; a narrower type
would give the same key a second wire form. The `Multisig` variant is not a
second encoding of a single-key witness: it never binds a single-key ID.

Its JSON forms (`SignedQueryJson`, `SignedQueryCanonicalJson`) gain the same
field in the `AuthorityWitness` JSON form (section 5.2; section 11, item 10), which for a
single key is the `PublicKey` spelling read without decoding the key.
`SignedQuery::verify_signature` checks, in order: authority class single key
(`AuthorityNotSingleKey`); witness variant `Single` (`AuthorityKeyMismatch`,
new); key structurally valid for its algorithm
(`iroha_crypto::validate_public_key_structure`; `InvalidSignatureMaterial`);
`authority_key.account_id() == payload.authority`, decoding no key
(`AuthorityKeyMismatch`); the key decodes canonically, which fails for an
algorithm this build does not implement (`InvalidSignatureMaterial`); then the
signature (`InvalidSignature`). `SignedQuery::authority_key()` returns the
borrowed `AuthorityWitnessRef<'_>` once the class, variant, structure and
binding checks pass; the verifier then decodes it with
`AuthorityWitnessRef::single_public_key()`.

The field is `pub(super)`, private to the `query` module.
`SignedQuery::new(signature, payload, authority_key)` assembles the three fields
unchecked, as a decoder does. `SignedQuery::authority_key()` is the only source
of the key, and it yields the key only after the class, variant, structure and
binding checks. `SignedQuery::carried_authority_key() ->
CarriedAuthorityWitness<'_>` yields the field's canonical encoding (`encode()`)
and its length (`encoded_len()`) only, for encoding, size limits (section 5.7)
and diagnostics, and no key or algorithm, as
`SignedTransaction::carried_authority_witness()` does (section 4).
`SignedSealedTransactionCommitment` has the same two accessors (section 5.6).
The reason is the forgery input of section 4: a key read from the field without
the binding check verifies a query whose authority names another account.

Signing attaches the key. `QueryRequestWithAuthority::try_sign` attaches the
signing key pair's public key as the `Single` witness. It does not refuse a key
that does not bind `payload.authority`, and its error type stays
`iroha_crypto::Error`; `verify_signature` refuses such a query with
`AuthorityKeyMismatch`. Today a query signed with a key that does not bind its
authority is refused as `InvalidSignature`; from series step 2 (section 9.4) it
is refused as `AuthorityKeyMismatch`. A bound key with a foreign signature
stays `InvalidSignature`. Torii's signed-query execution
(`iroha_torii/src/routing/signed_query_execution.rs`) maps
`AuthorityKeyMismatch` to `ValidationFail::NotPermitted` with a fixed reason,
as it maps `AuthorityNotSingleKey`.

### 5.6 Sealed commitments

`SignedSealedTransactionCommitment` gains `authority_key: AuthorityWitness` as
its last field, restricted to the `Single` variant as in section 5.5 and for the
same reasons. Sealed commitments stay single-key only. The commitment's
entrypoint hash is `HashOf` of the whole entrypoint, so it includes the
witness, as it already includes the signature. Order: protocol class
(`ProtocolAuthority`), multisig class (`UnsupportedMultisigAuthority`), witness
variant `Single` (`AuthorityWitnessMismatch`, as step W2), key structure
(`MalformedAuthorityWitness`), binding
`authority_key.account_id() == payload.authority` (`AuthorityWitnessMismatch`),
algorithm admission and implementation (`AlgorithmNotPermitted`,
`UnsupportedImplementation`), key decoding (`MalformedAuthorityWitness`),
signature. `SignedSealedTransactionCommitment::authority_key()` returns the
borrowed `AuthorityWitnessRef<'_>` once the class, variant, structure and
binding checks pass.

Signing attaches the witness. `SignedSealedTransactionCommitment::try_sign`
derives the public key of the signing key, attaches it as the `Single` witness
and, before it signs, refuses with `AuthorityWitnessMismatch` when that witness
does not bind `payload.authority`; no single key binds a multisig or protocol
authority, so those are refused the same way. Its error type becomes
`TransactionSignatureError`, which already converts the signing backend's
`iroha_crypto::Error`, and `sign` panics where `try_sign` refuses. Today
`try_sign` signs any payload without this check, so the refusal is a behaviour
change made at the cutover.

### 5.7 Size limits

- A single-key witness has the length the algorithm's structural envelope
  fixes (table in section 3.2). Every algorithm has one exact length except
  SM2, whose payload is a two-byte identifier length `d` with `d ≤ 8,191`,
  `d` bytes of UTF-8 distinguishing identifier and a 65-byte SEC1 point
  starting `0x04`: 67 to 8,258 bytes (`iroha_crypto::validate_public_key_structure`). Any other
  length or shape fails W3 (or the query and sealed-commitment equivalents).
  In the preimage an SM2 payload of at most 255 bytes (`d ≤ 188`) takes the
  `0x00` form with a one-byte length and a longer one (`d ≥ 189`) the `0x02`
  form with a two-byte length; vectors V9 and V10 pin both sides.
- A multisig witness is bounded by the policy limits above and by the governed
  `max_tx_bytes`, which counts the whole envelope (step L). Its policy is at
  most `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` (262,144) encoded bytes, a fixed
  constant, and parameter validation keeps `max_tx_bytes` at or above 1 MiB, so
  every stored policy fits a transaction with every member's signature (section
  7.1, open item 45). `max_signatures` is unchanged.
- Decoding is bounded by the enclosing frame's Norito limits; no witness is
  decoded outside a bounded frame.

The authority's controller bytes move from the payload to the witness, so a
transaction's size is about unchanged for its authority, and every other
account reference it carries becomes 50 bytes.

### 5.8 Fee basis

The Nexus per-byte fee bills `canonical_frame_len(payload)` plus the canonical
Norito length of `authority_witness`. That length is the bare encoding of the
`AuthorityWitness` value (`norito::codec::encode_adaptive`), as
`WITNESS_PAYLOAD_PINS` (`tests/account_id_commitment_vectors.rs`) pins it: 50
bytes for an Ed25519 single key. It has no Norito header and excludes the
envelope's length prefix for the field. `fee_metered_bytes` adds the term at
the flip (section 9.4), when the payload stops containing the controller.
Before the flip `payload.authority` embeds the controller, so billing the
carried witness as well would bill the key twice. Step L's envelope bound
(section 5.3) does count the controller twice from series step 1 until the
flip: once in the payload and once in the witness field. Every billing site (fee
admission and the generic carrier's fee bound, settlement, the execution fee
meter and the Nexus fee receipt check) bills one function, the data model's
`fee_metered_bytes(&SignedTransaction)` (`iroha_data_model::transaction`, the
single owner since `a85641095e`), and a draft quote bills
`fee_metered_draft_bytes`, so admission, the meter and settlement bill the same
number. The primary signature and the multisig bundle stay
unbilled per byte, as today. Without this the witness, whose key has up to
8,258 raw bytes for a single key and whose policy has up to 262,144 canonical
bytes (section 7.1), would travel free while the
payload shrinks. The controller-record write is metered as gas (section 7.1).
Both are declared under `execution_semantics` (section 9.1).

A quote of an unsigned draft (`quote_nexus_fee_admission_draft`, the
`FeeQuoteSubject::Draft` arm in `executor.rs`) takes the witness the signer will
attach, or its canonical Norito length, as an explicit input with no default,
and bills the draft's canonical frame length plus that length. A draft carries
no witness, so a quote without it would set charge limits below the signed
transaction's charge, and fee admission would refuse the signed transaction.
Torii's public quote route must therefore learn from the client which witness it
will attach: from the flip, `FeeQuoteRequest` carries a required
`authority_witness` (open item 37, option (a), in effect).

## 6. Other surfaces

### 6.1 Rule

In order of preference:

1. A signed wire object carries its signer's key (where only single keys are
   allowed) or controller (where multisig is allowed) next to its signature,
   and its verifier checks it statelessly: it recomputes the ID from the
   witness, compares it with the named ID byte for byte, and only then checks
   algorithms and signatures, as in section 5.3. An object whose signer list
   already carries member keys gains only the multisig policy.
2. Only execution reads the controller record (section 7.1), and only for an
   account that is named but did not sign the enclosing transaction and whose
   object cannot carry a witness, or as the single stored source of a multisig
   account's policy (section 7.3).

Verifiers never fall back from one source to another: a missing witness is an
error, never a lookup.

### 6.2 Witnesses by object

Normative. "Signed bytes" says whether the witness is inside the bytes the
signature covers. Every binding failure is reported before any signature is
verified, and never counts as evidence of signer misbehaviour (no slashing or
penalty path is reached by a binding failure). The raw `AuthorityWitness` is
used by the transaction witness, the Musubi compact release envelope that
rebuilds a transaction, and the single-key witnesses of signed queries and
sealed commitments (only the `Single` variant), whose orders check a key's
structure and binding before decoding it (sections 5.5 and 5.6). Every other
object carries `PublicKey`, `MultisigPolicy` or `AccountController`, which
validate keys as they decode, because its verifier checks a signature
immediately.

| Object (owner file) | Witness field | Type | Position | Signed bytes | Checks, in order | Error |
| --- | --- | --- | --- | --- | --- | --- |
| `SignedTransaction` (`transaction/signed.rs`) | `authority_witness` | `AuthorityWitness` (section 5.2) | fourth, last | no (in the envelope hash) | section 5.3 | section 5.3 |
| `SignedQuery` (`query/mod.rs`) | `authority_key` | `AuthorityWitness`, `Single` variant only (section 5.5) | after `payload` | no | section 5.5 | section 5.5 |
| `SignedSealedTransactionCommitment` | `authority_key` | `AuthorityWitness`, `Single` variant only (section 5.6) | last | no (in the entrypoint hash) | section 5.6 | section 5.6 |
| Oracle `Observation` (`oracle/mod.rs`), verified by Core at submission (`isi/oracle.rs`); the copies that conversion attempts and allocations retain as reference observations are re-verified through `FeeEvidenceWindowProofV1::verify` (`fee_evidence.rs`) by the window-proof query (`query/native_receipts.rs`) and the offline verifier (`validation_fee_rewards_evidence_verify.rs`) | `provider_key` | `PublicKey` | third, after `signature` | no: the signature, `Observation::hash()` and `ReportEntry.observation_hash` cover `ObservationBody` only, and nothing covers the key | provider class single key; key canonical; `AccountId::new(provider_key) == body.provider_id`; signature over `body` | Core: the existing oracle signature error, "oracle providers must use single-signature controllers" for the class and "oracle provider key does not match the provider" for the binding, without slashing; fee-evidence verifiers: "reference provider has no single signing controller" and "reference provider key does not match the provider" |
| DeFi oracle attestation (`isi/oracle.rs`) | none: `signer_public_key` already present | | | | `AccountId::new(signer_public_key) == provider` replaces the comparison with the provider's controller | existing "DeFi oracle signer must match provider account controller" error |
| `TicketEnvelopeV1` (`soranet/ticket.rs`) | `issuer_key` | `PublicKey` | after `signature` | no (`TicketSignaturePayloadV1` unchanged) | commitment (existing); issuer class single key; `AccountId::new(issuer_key) == body.issuer_id`; signature | `TicketSignatureError::IssuerKeyMismatch`, "ticket issuer key does not match the issuer", for the class and the binding (replaces `MissingIssuerSignatory`) |
| `RelayBandwidthProofV1` (`soranet/incentives.rs`) | `verifier_key` | `PublicKey` | after `signature` | no (`RelayBandwidthProofPayloadV1` unchanged) | verifier class single key; `AccountId::new(verifier_key) == verifier_id`; signature | `RelayBandwidthProofSignatureError::VerifierKeyMismatch`, "relay bandwidth proof verifier key does not match the verifier", for the class and the binding (replaces `MissingVerifierSignatory`) |
| `VpnSignedQuoteV1` (`soranet/vpn.rs`) | `operator_key` | `PublicKey` (Ed25519) | after `signature` | no | operator class single key (`MultisignatureOperator`); clear curve `0x01` (`NonEd25519Operator`); `AccountId::new(operator_key) == body.operator_account_id` (`OperatorKeyMismatch`, new); signature (existing) | `VpnQuoteSignatureError`; `OperatorKeyMismatch` reads "VPN quote operator key does not match the operator account" |
| `AliasAttestation` (`alias/mod.rs`, verifier in Core `alias/mod.rs`) | `attester_key` | `PublicKey` | last, after `context` | no (preimage over record and attester unchanged) | alias and context (existing); attester class single key; `AccountId::new(attester_key) == attester`; signature | `AliasError::InvalidAttestation("attester key does not match the attester")` |
| `MusubiNamespaceDelegationV1` (`musubi.rs`), `MusubiSeedIngressReceiptV1` and `MusubiProviderBundleVerificationAttestationV1` (`musubi/archive_validation.rs`) | `signer_policy` | `Option<MultisigPolicy>` | after `approvals` | no (payload signature domains unchanged) | approvals bounded, sorted, unique (existing); the approving account (delegation owner, ingress broker, the binding's completion signer) is single key and `signer_policy` absent, with exactly one approval and `AccountId::new(approval.public_key) == account`; or multisig and `signer_policy` present with `AccountId::new_multisig(policy) == account`, every approval key a member; protocol class refused; signatures; weight at least the threshold | the existing Musubi `ParseError` reasons, plus "Musubi approval policy does not bind the account" |
| `MusubiPublicationRuntimeAuthorizationV1` (`iroha_musubi_service/src/lib.rs`; verified by `verify_with_clock_skew`, signed through `MusubiPublicationRuntimeAuthorizationSigningProviderV1`) | `signer_policy` | `Option<MultisigPolicy>` | after `approvals` | no (the payload signature domain `AUTH_DOMAIN_V1` is unchanged) | payload, clock, operation and request binding (existing); approvals bounded, sorted, unique (existing); the publisher is not protocol class and `signer_policy` is absent for a single-key publisher, present for a multisig one with `AccountId::new_multisig(policy) == publisher`; the approval geometry of the bound policy fits one bounded approval set (`policy_fits_publication_approval_bound`, over the policy that `signer_policy()` reads from the ID until series step 3); single key: exactly one approval and `AccountId::new(approval.public_key) == publisher`; multisig: every approval key a member of the policy; signatures; weight at least the threshold. The signer attaches `signer_policy`: absent for the software single-key signer, which binds its key with `AccountId::bind_signer_key`, and the publisher's policy for a multisig provider | the existing `MusubiPublicationRuntimeTransportErrorV1` codes (`MUSUBI_RUNTIME_AUTHORIZATION_APPROVALS_INVALID`, `MUSUBI_RUNTIME_AUTHORIZATION_CONTROLLER_UNSUPPORTED`, `MUSUBI_RUNTIME_AUTHORIZATION_KEY_MISMATCH`, `MUSUBI_RUNTIME_AUTHORIZATION_SIGNATURE_INVALID`, `MUSUBI_RUNTIME_AUTHORIZATION_THRESHOLD_UNMET`; at signing `MUSUBI_RUNTIME_MULTISIG_AUTH_PROVIDER_REQUIRED` and `MUSUBI_RUNTIME_SIGNER_MISMATCH`), plus `MUSUBI_RUNTIME_AUTHORIZATION_POLICY_MISMATCH` (new) for class, presence and binding |
| Musubi compact release envelope (`musubi/src/publish.rs`) | `authority_witness` | `AuthorityWitness` | after `multisig_signatures` | no | the rebuilt `SignedTransaction` passes section 5.3 | `PublicationError::InvalidEvidence` |
| Private-settlement manifest and intent sponsor (`nexus/private_settlement.rs`; checked by `validate_private_settlement_sponsor_v1`), and the priced settlement intent (`PricedSettlementIntentV1`, `nexus/private_swap/intent.rs`, added on main by `523a7ca5e0`), whose ordinary material carries it: series step 3 gives `PricedSettlementIntentV1::new` the `sponsor_policy` argument and makes Core's priced gates (`private_swap/carrier.rs`, `planner.rs`, `isi/private_swap.rs`) call the material's `validate_sponsor`, as the ordinary carrier does | `sponsor_policy` | `Option<MultisigPolicy>` | after `sponsor` | yes (manifest digest, carrier transaction payload, and the bundle ID and proof binding digest through `PrivateSettlementBundleIdMaterialV1`, which carries it) | sponsor not protocol class; policy present exactly when the sponsor is multisig; `AccountId::new_multisig(policy) == sponsor`; carrier-signer geometry within `PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1` | `PrivateSettlementValidityErrorV1::SponsorWitness` (new) for class, presence and binding; `SponsorQuorum` (existing) for geometry |
| `PrivateSettlementAuditPayerAuthorizationV1`, `PrivateSettlementAuditViewKeyAuthorizationV1` (`nexus/private_settlement.rs`; verified in `iroha_core_privacy` `atomic_private_settlement/relation.rs`) | `account_policy` | `Option<MultisigPolicy>` | after `signatures` | no (`body` is signed) | authorized account not protocol class; policy present exactly when multisig; single key: one entry with `AccountId::new(entry.signer) == account`; multisig: binding, signers sorted and unique, members; signatures; weight | `AtomicPrivateSettlementRelationErrorV1::InvalidAuditMaterial` |
| `StreamTokenGatewayPolicyV1` (`sorafs/stream_token_gateway/native.rs`) | `operators`, `observers` become `BTreeMap<AccountId, AccountController>` | map values | in place of the sets | yes (policy digest) | after the existing bounded shape and digest checks (the 16-entry bound first), in this order: every entry binds (`id.is_bound_to(controller)`, the section 4 form of `controller.account_id() == id`); account disjointness; key disjointness over the controllers (as today); this validation also carries the Check's key disjointness (next row) | `StreamTokenGatewayAdmissionErrorV1::BindingMismatch` |
| `StreamTokenGatewayCheckV1` (`sorafs/stream_token_gateway/native/check.rs`) | none: membership in the current policy's maps stands in for a witness | | | | stateless `validate_binding`: `expected_operator != expected_observer` only, key disjointness dropped; then Core `roles()`: both IDs members of the current policy's maps (gateway Check rule below) | stateless: `StreamTokenGatewayAdmissionErrorV1::BindingMismatch`; `roles()`: Core `TransitionError::BindingMismatch` |
| `SignerPurposeBindingV1::MusubiProviderAttestation` (`sorafs_manifest/src/signer/protocol.rs`; irohad `external_software_signer/musubi_subject.rs`, `musubi_attestation.rs`) | `provider_owner_controller`, `completion_signer_controller` | `Vec<u8>`, canonical Norito `AccountController` | each after its account field | yes (governed policy digest) | non-empty and within `MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1` (8 KiB; `sorafs_manifest`'s `validates_role`, which has no data-model dependency, writes the literal `8 * 1024`), the bound `validate_musubi_account_id_v1` already applies to a Musubi account identity, which today embeds the controller, so it refuses no controller Musubi admits today; canonical decode; `account_id()` equals the account bytes; all before any private-key operation or endpoint probe; member weights and thresholds then read from these controllers, and the attestation's carried `signer_policy` (the `MusubiProviderBundleVerificationAttestationV1` row above) is the bound completion controller's policy | the daemon's existing invalid-binding refusal |
| Provider attestation journal (`sorafs_node/src/provider_attestation_journal.rs`) | none | | | | the adapter qualification names the completion signer's `AccountId`, compared byte for byte with the completion evidence's signer; `musubi_provider_attestation_controller_policy_digest_v1`, its digest domain and the qualification's `controller_policy_digest` are deleted, because the ID already commits to the controller; the native adapter's approval pin is replaced as below the table | `MusubiProviderAttestationApprovalErrorV1::InvalidSignerQualification` in the journal; `MusubiProviderAttestationSignerErrorV1::Rejected` in irohad's provider-ingest runtime |
| `AccountOnboardingPlanReceiptV1` (`iroha/src/client.rs`, Torii `AccountOnboardingPlanReceiptDto`; also the wallet's `verify_trusted_issuer`, `iroha_wallet/src/onboarding.rs`, and Python `PythonAccountOnboardingPlanReceiptV1` with `verify_python_account_onboarding_receipt_v1`, `iroha_python_rs/src/lib.rs`; every SDK parser of the receipt from series step 3, section 6.7) | `authority_public_key` | `PublicKey` | after `signature` | no | `body.authority` equals the pinned authority; `AccountId::new(authority_public_key) ==` pinned authority; signature | the existing receipt verification failure |
| Prepared onboarding and prepared transaction payloads signed by the server authority (Torii `routing.rs` `account_onboarding_receipt_signature_is_valid`, `prepared_transaction_payload_signature_is_valid`; client `verify_account_onboarding_prepared_transaction_v1`, `verify_account_faucet_prepared_transaction_v1`, `verify_account_onboarding_proof_required_result_v1` and the SDK mirrors) | none: every verifier already holds the key | | | | Torii: its configured onboarding or faucet signer key, bound with `bind_signer_key`; clients: the `authority_public_key` of the plan receipt they verified first (onboarding prepared and proof-required results) or of the retained faucet advertisement (faucet), bound to the same authority; then the server signature | existing verification failures |
| `AccountFaucetAdvertisement` (`iroha_torii_shared/src/account_faucet_policy.rs`) | `authority_public_key` | `PublicKey` | after `authority` | not signed: clients retain the advertisement and pin the authority ID | `AccountId::new(authority_public_key) ==` pinned faucet authority, at discovery and in `AccountFaucetPolicyV1::try_new` (below the table); the prepared claim envelope's signature then verifies under that key | discovery's "faucet policy authority key is invalid"; then the existing prepared-envelope verification failure |
| POS manifest in the example apps (`examples/android/retail-wallet/.../PosManifest.kt`, `examples/ios/NoritoDemo/Sources/PosManifest.swift`) | `operator_public_key` | 32-byte Ed25519 key | next to the operator signature | no | `AccountId::new(key) ==` operator ID; signature | the example parser's error |
| JavaScript contract deployment manifest (`smartContractDeployment.js` `authorityDetails`, `smartContractDeploymentSubmit.js` `buildSignedManifestRegistrationStep`) | `signerPublicKey` | Ed25519 key in the deployment input | next to the manifest signature | no | `AccountId.new(key) ==` authority; manifest signature; provenance signer equals the key | the existing deployment-input error |
| Torii canonical requests | `X-Iroha-Public-Key` or the multisig policy in `X-Iroha-Witness` | | headers | no | section 6.3 | section 6.3 |
| Iroha Connect approval | `account_public_key` | `PublicKey` | after `account_id` | **yes** | section 6.4 | section 6.4 |
| KAGEMUSHA enrollment and account authorization | `account_public_key` | `PublicKey` (Ed25519) | after `account` | **yes** (originals digest) | section 6.5 | section 6.5 |
| DA ingest and pin authorizations (`DaIngestAuthorizationV1`) | none: signer entries already carry keys | | | | single-key owner: one entry with `AccountId::new(signer) == owner`; multisig owner: execution reads the record (section 7.1); Torii ingest compares the signers with the keys canonical auth verified (section 6.3), and for a multisig owner authenticated by an off-chain signing key reads the owner's record from committed State from series step 4 (open item 22) | section 7.1 |

Only tests verify `TicketEnvelopeV1` and `AliasAttestation` signatures.
Core's stream-ticket registration checks the commitment only (`streaming.rs`
`register_stream_ticket`). `verify_alias_attestation` (Core `alias/mod.rs`) is
`#[cfg(test)]`, and only tests construct `AliasService`. Their rows bind any
verifier that is added.

**Musubi ingress broker.** The publication service binds its configured ingress
broker when it is constructed (`MusubiPublicationPrivateServiceV1::new`): the
broker's signing provider supplies its policy (absent for a single-key broker,
whose key the provider binds), which must bind the broker account
(`IdentityMismatch`) and fit one bounded approval set
(`policy_fits_publication_approval_bound`), and the service attaches it to every
receipt it signs. The service configuration and the journal binding carry the
bound policy, and `controller_fits_publication_approval_bound`, which reads the
controller from the ID, is deleted. This is series step 3 work for the 3b owner,
not the flip's: the flip leaves no caller that reads a controller from an ID
(section 9.4).

**Gateway Check rule.** At the cutover the stateless
`StreamTokenGatewayCheckV1::validate_binding` keeps only
`expected_operator != expected_observer` and drops the disjointness of the two
accounts' keys: it runs inside `StreamTokenGatewayRequestV1::validate()` before
any policy is read, and an ID no longer yields its controller. The property is
carried by the stateful path, because every Check route in Core
(`evaluate_check` and `evaluate_current_rows`,
`query/stream_token_gateway/check.rs`) reads the current policy right after
the stateless validation, `roles()` refuses with `BindingMismatch` unless the
expected observer is in the policy's `observers` and the expected operator in
its `operators`, and `StreamTokenGatewayPolicyV1::validate()`, run when a
policy is configured and whenever a stored policy is read back, refuses a key
shared between the two maps. No controller is carried in the Check, no second
copy is stored, and `roles()` gains no check.

- Observable change: a Check naming two different accounts that share a key
  (for example a single-key operator and a threshold-one multisig observer over
  that key) is refused today by the stateless check:
  `StreamTokenGatewayRequestV1::validate()` returns
  `StreamTokenGatewayAdmissionErrorV1::BindingMismatch`, which Core maps to
  `TransitionError::Invalid` before it reads the policy, so the instruction fails
  with `InvalidParameter(SmartContract("stream-token gateway rejected:
  Invalid"))`. After the cutover the stateless check accepts the pair and Core
  refuses it at `roles()` with `TransitionError::BindingMismatch` ("stream-token
  gateway rejected: BindingMismatch"), or earlier with whichever stateful
  refusal precedes `roles()` on that route (execution binding, floor or network
  `BindingMismatch`, `Unavailable` for a missing policy, `Conflict` for a stale
  policy revision or digest). The rejection reason is part of the transaction
  result, so this is declared under `execution_semantics` (section 9.1). The
  other callers of `request.validate()`, `iroha_wallet` gateway setup and
  irohad's native gateway runtime, validate only Configure and Admit actions
  and see no change.
- Tests at the cutover: the data-model test
  `gateway_check_rejects_distinct_accounts_with_shared_controller_keys`
  (`native/request/tests/check.rs`) is inverted, and renamed
  `gateway_check_compares_role_ids_and_leaves_shared_keys_to_the_policy`, to
  assert that the stateless check accepts such a pair and still refuses equal
  IDs. `iroha_core` gains one
  test that such a Check is refused through the policy route (`evaluate_check`
  against an installed valid policy, refused with `TransitionError::BindingMismatch`
  by `roles()`) and one that a policy whose `operators` and `observers` share a
  key cannot be installed (its Configure is refused through
  `StreamTokenGatewayPolicyV1::validate()`), so the argument is pinned by
  tests, not by reading.

Objects whose verifier already holds the key only change the comparison to
`AccountId::new(key) == id`: configuration parsers that pair an account with a
configured key pair (`iroha_config` VPN operator, account-onboarding and faucet
signers), irohad's stream-token runtimes, which load the operator and observer
keys from the credential paths that `iroha_config` holds
(`signer_operation/stream_token/native/runtime.rs` and `transactions.rs`,
`sorafs_stream_token_gateway_runtime/native/transactions.rs`), `iroha_wallet`
configuration, SoraFS provider-ingest signer qualification, the client
direct-signer guards
(`iroha/src/client/kagemusha/finality.rs`, `client/data_availability.rs`) and
validator-to-peer lookups (section 6.10).

The final-promotion observer signer
(`irohad/src/signer_operation/final_promotion/observer_transaction.rs`
`FinalPromotionObserverTransactionsV1`) verifies the provider's signature
against `self.observer.try_signatory()`. The observer ID comes from
`FinalPromotionCheckExpectedV1.observer`
(`iroha_core/src/query/final_promotion_authority/observation.rs`), an input the
caller trusts. No configuration item or provider holds the key today: the only
implementation of the signer trait `FinalPromotionObserverCheckSignerV1` is a
test type, nothing outside tests constructs `FinalPromotionCurrentCheckRuntimeV1`
or calls `observer_transactions`, and `iroha_config` has no final-promotion
section. Rule: `FinalPromotionObserverTransactionsV1::new` takes the observer's
Ed25519 public key and binds it once with `bind_signer_key`, before any key
I/O; `sign` verifies against that key. The factory that constructs it,
`PreparedFinalPromotionAccountTransactionV1::observer_transactions`
(`account_transaction.rs`), takes the same key and passes it through. Production
wiring, when it exists, takes
the key from configuration in the shape of the stream-token observer's
`authority.public_key` (`iroha_config` `SorafsStreamTokenAuthorityConfig`).

Carried fields. A witness field is required on the wire unless its absence is
a legitimate state of the object, and no absent field means "derive from the
ID" (section 6.1). The field is private, set by `::new` and read through its
checked accessor, with no public setter that skips the binding, and producers
bind at construction (section 5.1). How the `Option` fields of series steps 3b
and 3c apply this is settled in step 3's compile phase (section 11, decided
during implementation, 2026-12-11).

Musubi compact release envelope. Its rebuilt transaction passes section 5.3,
where only the keys the transaction uses are decoded (structure before
decoding). The envelope therefore checks the carried witness's structure (W3)
and binding (W4) before it decodes any key, refusing with
`PublicationError::InvalidEvidence` ("compact release envelope witness does not
bind the publisher"), and rebuilds the transaction from the carried
`AuthorityWitness` itself, through a data-model builder that takes the witness
and the bundle and runs section 5.4's bundle checks. It never converts the
witness to a `MultisigPolicy`, which decodes every member, so a member whose
algorithm this build does not implement is refused only if the bundle
references it, with `UnsupportedImplementation`, as in admission. The
envelope's durable form changes (section 9.2).

Native provider-attestation adapter. The deleted controller digest also served
the native dedicated-key adapter (irohad
`sorafs_provider_ingest_runtime/native_attestation.rs`), as its
`adapter_policy_digest` and as the digest pinned for its approval handle
(`iroha_config` `approval_signer_policy_digest_hex`, computed by `iroha_deploy`
`managed/generated_service_runtime/config.rs`). It is replaced by
`native_provider_attestation_approval_policy_digest_v1(&AccountId)`
(`sorafs_node` `provider_attestation_native.rs`): a domain hash over the
canonical completion-signer `AccountId`, never a controller, under
`sorafs.musubi.provider-attestation.native-approval-policy.v1\0`; an encoding
failure or an all-zero digest is `InvalidQualification`. The pin names the
approver the deployment trusts, so changing the completion signer changes it.
The clock and inventory handles keep the journal policy digest, which covers
settings that stay fixed across a signer rotation, and the journal's byte
comparison of `AccountId`s binds the qualification to the evidence. Recorded
for owner review in section 11.

Stream-token gateway roles in generated deployments. `iroha_deploy`'s
generated provider gateway policy (`managed/service_policies.rs`) writes each
role as `AccountController::single(<role key>)`. That restricts no deployment
that works today: irohad's native gateway runtime already refuses roles that
are not distinct single-key Ed25519 accounts whose credentials hold the key
that binds them (`sorafs_stream_token_gateway_runtime/native/transactions.rs`
`NativeTransactions::new`; `signer_operation/stream_token/native/runtime.rs`),
because it signs for them with those keys. The gateway Check rule does not
require it, and the policy admits any controller, so a policy written by hand
or by the wallet may name a multisig role. Until the flip the generator reads
the key out of the role's ID; from the flip it takes it from the role's
generated credential, as must the deploy test helpers that read
`AccountId::controller()` (`service_setup/tests.rs`,
`gateway_setup_native_tests.rs`).

Account onboarding receipt and faucet advertisement. Torii's
`AccountOnboardingPlanReceiptDto::try_new(body, authority_public_key,
private_key)` and its faucet advertisement producer bind the key before they
sign or publish (section 5.1). Torii's
`validate_onboarding_prepared_receipt_context` runs the signer pin (version,
authority, network) before `verify()`, as the wallet's `verify_trusted_issuer`
and Python already do; a receipt that fails both now returns
`alias.onboarding.receipt_context_mismatch` instead of `receipt_invalid`. The
shared vector (`fixtures/norito_rpc/alias_setup_v1/alias_setup_v1.json`)
carries the key only inside `receipt_json`, after `signature`, as the receipt's
JSON form puts it; no top-level vector field is added, and the signature does
not change, because `plan_hash` covers the body only.
`AccountFaucetPolicyV1::try_new(authority, authority_public_key, asset,
amount)` binds the key at construction, so the client's `faucet_policy`
discovery refuses an advertisement whose key does not bind ("faucet policy
authority key is invalid") before it retains it. The prepared claim verifier
still binds the key before the envelope signature, with the existing
prepared-envelope failure. Recorded for owner review in section 11.
Producers take the faucet key from the input that already pins the faucet
authority. The test network's beacon fixture and the public reset's runtime
clients take it from the generated `client.toml` (`[account].public_key`),
assuming that the localnet operator there is the generated faucet authority
(`sora_network` renders `torii.faucet.authority` from that identity). The
assumption is to be confirmed by a run; if a profile differs, those paths fail
closed with the binding error instead of accepting a wrong key.

### 6.3 Torii

- **`X-Iroha-Public-Key`** (new) is required on every request that carries
  `X-Iroha-Signature`: single-key accounts, accounts that have a controller
  record, accounts with an off-chain signing key (the header carries that
  signing key, and Torii checks it equals the registered key) and unregistered
  authorities on the fee-quote route (`app_auth.rs`, caller in `lib.rs`).
  Torii never derives a key from an ID or reads the controller record to
  authenticate.
- Value: strict padded base64 (RFC 4648 section 4, no line breaks) of the
  algorithm's canonical public-key bytes (section 3.2) without an algorithm tag.
  The algorithm is the ID's clear curve identifier, or the registered signing
  key's algorithm. Bound: 11,012 characters, the base64 length of
  `MAX_PUBLIC_KEY_PAYLOAD_BYTES` (8,258 bytes, an SM2 key with the longest
  distinguishing identifier). For reference, ML-DSA-87 (2,592 bytes) needs
  3,456 characters, ML-DSA-65 (1,952) 2,604 and Ed25519 44. A decoded length
  that is not a valid key of the algorithm is refused as invalid signature
  material before verification.
- **Before the requirement** (phase 1, section 9.4) the header is optional.
  Canonical HTTP auth neither reads nor refuses it:
  `validate_canonical_request_singleton_headers` (`app_auth.rs`) names five
  headers (`X-Iroha-Account`, `X-Iroha-Signature`, `X-Iroha-Timestamp-Ms`,
  `X-Iroha-Nonce`, `X-Iroha-Witness`), and nothing refuses an unknown one. MCP
  does refuse it: the target authentication header map admits only those five
  names (`mcp.rs` `is_canonical_account_auth_header`; "unexpected ... in target
  authentication header map") until that list names it. Clients and SDK
  transports outside a browser may send the header before Torii reads it; the
  Rust client does (`canonical_request_public_key_header_value`,
  `client/canonical_request_auth.rs`). A browser transport (for example
  JavaScript `toriiBrowserClient.js`) sends it only once the CORS allow-lists
  listed below name `x-iroha-public-key` and are deployed: a browser sends a
  custom header only after a preflight whose `Access-Control-Allow-Headers`
  names it, and today's lists do not, so the request fails at the preflight.
  The Taira edge answers the preflight itself (`return 204` for `OPTIONS`, with
  its own list), so the edge list and Torii's `[torii.cors]` list must both
  name it (section 9.2).
- **Multisig:** `CanonicalRequestWitnessV1` (`soracloud/schema.rs`) gains
  `policy: MultisigPolicy`, and its signature entries become
  `{member: u16, signature}`; `X-Iroha-Signature` and `X-Iroha-Public-Key` are
  absent. Each bound counts one quantity (the spec lane's S6-Q3 ruling):
  `X-Iroha-Witness` is at most 1,048,576 characters of strict padded base64;
  `CANONICAL_REQUEST_WITNESS_MAX_DECODED_BYTES_V1` (768 KiB, 786,432) bounds the
  decoded frame, its 40-byte header included, and cannot rise, because its
  base64 is the largest configurable head (1 MiB); the 64-signature cap stays;
  and the policy is bounded by the stored-policy bound
  `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` (262,144; section 7.1, open item 45),
  counted as the `policy` field's payload in the canonical layout
  (`encoded_len_exact`), where every key and signature byte costs two bytes. The
  policy's own canonical decode enforces that bound: Torii decodes the field as
  `MultisigPolicy` (`app_auth.rs` `BoundedCanonicalRequestWitnessWireV1`), whose
  decode runs `CanonicalPolicyValidation` and refuses `PolicyTooLarge` before
  the binding and before any key is decoded, and Torii maps that refusal, as any
  other decode refusal, to the existing `NotPermitted` ("invalid canonical
  request witness payload"). Torii and the client keep no separate policy check
  and no second constant; the step 6 lane deletes theirs once every
  `MultisigPolicy` constructor passes `CanonicalPolicyValidation`. Pinned sizes
  (`iroha_torii_shared`
  `canonical_request_witness::tests::witness_size_arithmetic_is_pinned`): an
  ML-DSA-87 policy is 16 + 5,201 N bytes from four members (50 members, 260,066
  bytes), an ML-DSA-65 member 3,921 bytes (66 members) and an Ed25519 member 79
  (about 3,318); one entry is 9,269 bytes for ML-DSA-87, 6,633 for ML-DSA-65 and
  143 for Ed25519; the fixed part with a 50-byte subject is 404 bytes with a
  256-byte nonce. The 50-member ML-DSA-87 witness with every member signing is
  723,934 bytes (965,248 in base64). Over every account algorithm, with the
  policy at exactly 262,144 bytes and up to 64 entries each naming its own
  member, the largest frame is 733,586 bytes (36 ML-DSA-87 and 28 Aigis-Sig2-SM3
  signers, entries 471,024), so the one constant serves both surfaces; 262,144
  plus 64 ML-DSA-87 entries cannot occur, because 64 such signers need 64
  members, 332,864 bytes of policy. Between series step 6 and the flip the
  subject ID still embeds the policy, so the header witness of an
  embedded-policy account reaches 983,951 bytes for 50 all-signing ML-DSA-87
  members, and Torii refuses header witnesses for such accounts beyond about 39
  all-signing ML-DSA-87 members, at the decoded-size cap; this is transitional
  within the series, no network runs that state, no second cap value is
  introduced, and the flip removes it (coordinator ruling (a), 2026-12-11). The
  default `max_header_bytes` (64 KiB) admits about 48 KB of decoded witness; a
  2-of-3 ML-DSA-65 witness with two signatures and a 16-byte nonce is 25,218
  bytes (33,624 in base64). Larger witnesses need an operator-raised head budget
  or the body form, which carries the same fields (open item 28).
- **Proxies in front of Torii.** Torii's head budget is
  `torii.transport.http.max_header_bytes` (`iroha_config`
  `defaults::torii::transport::http::MAX_HEADER_BYTES`, 64 KiB, configurable
  from 8 KiB to 1 MiB). It bounds the whole HTTP/1 request head, and Taira's
  `config.toml` keeps the default. A proxy that admits less refuses requests
  Torii would admit. nginx's default `large_client_header_buffers 4 8k` limits
  one header field, name included, to one 8 KiB buffer and answers 400 above
  it. The repository's Taira edge configuration and its renderer set neither
  `large_client_header_buffers` nor `client_header_buffer_size`, and the edge
  hosts' main `nginx.conf` is not in the repository. Against 8 KiB:
  - `X-Iroha-Public-Key`: Ed25519, ML-DSA-65 and ML-DSA-87 values fit. Values
    above about 8,170 characters do not: an SM2 key whose distinguishing
    identifier exceeds about 6,060 bytes, up to the 11,012-character bound.
  - `X-Iroha-Witness`: a witness above 6,129 decoded bytes does not fit (8,172
    base64 characters, what an 8 KiB field buffer leaves after the
    `X-Iroha-Witness: ` name). Today's witness with two ML-DSA-65 signatures
    already exceeds it: each entry carries the signer key and the signature,
    each byte framed as two, so the two entries alone are 21,092 bytes (28,124
    base64 characters) before the subject account adds the policy it embeds.
    After the cutover two ML-DSA-65 entries alone are 13,266 bytes (17,688
    characters), and the 2-of-3 ML-DSA-65 witness above is 33,624 characters.

  Every proxy on the path to Torii therefore needs a header buffer of at least
  Torii's `max_header_bytes` for those requests to reach Torii (section 9.2
  for Taira).
- **Witness layout and order.** `policy` is the last field, after
  `signatures`, as policy witnesses are in section 6.2. The signing preimage
  (`iroha_torii_shared/src/canonical_request_witness.rs`
  `encode_signing_message`) is unchanged: version, subject account, timestamp,
  nonce and canonical request hash. It excludes `signatures` and `policy`; the
  policy is bound through `subject_account`, as the transaction witness is
  through the payload's authority (section 5.2). Torii's bounded decoder
  mirror (`app_auth.rs` `BoundedCanonicalRequestWitnessWireV1`, with the schema
  wrapper `BoundedCanonicalRequestWitnessV1`) gains the field in the same
  position. Canonical auth checks, in order: the subject account is multisig
  (single-key accounts use `X-Iroha-Signature`); the binding
  `AccountId::bind_signer_policy(Some(&policy))`, before any signature; the
  entries as a bundle's (section 5.4): at least one, at most 64, `member`
  strictly increasing and below the member count; each signature under its
  member's key; the weight at least the threshold. Refusals use the existing
  canonical-auth `NotPermitted` errors.
- `app_auth` hands handlers the keys it verified (`VerifiedCanonicalRequest`:
  `account`, `signer`, `verified_signers`, `offchain_signing_key`), not a
  controller. DA ingest (`da/ingest.rs` `authenticate_da_ingest_request`)
  requires every DA authorization signer to be one of `verified_signers`, which
  works for both classes. For an owner authenticated by its off-chain signing
  key it instead requires each signer to be a member of the owner's controller
  (`is_controller_member`), which for a multisig owner reads the policy from the
  ID until series step 4 and from the owner's controller record in the committed
  State view from step 4, so the request carries nothing new and needs nothing
  after the flip (open item 22).
- **Account inspection** (`POST /v1/accounts/inspect`, `account_inspection.rs`)
  returns `account_id` (I105), `account_id_hex` (`0x` hex of the ID bytes; it
  replaces `canonical_hex`), `kind` (`single_key`, `multisig` or `protocol`,
  from the header; it replaces `controller.kind`, `single` or `multisig`),
  `curve_id` and `algorithm` (from the clear curve byte; `null` unless single
  key, and `algorithm` also `null` for an unassigned curve) and `controller`,
  which replaces `controller.algorithm` and `controller.public_key_hex`.
  `controller` is required and never `null`: it is an object whose `status`
  takes one of three values, a closed set (a client refuses any other):
  - `{"status": "recorded", "record": …}`: the committed record exists, and the
    whole response with it fits `MAX_RESPONSE_BYTES` (64 KiB); `record` is its
    `AccountController` JSON;
  - `{"status": "absent"}`: no controller record exists for the ID (section
    7.1);
  - `{"status": "too_large"}`: a record exists, but the response with it would
    exceed `MAX_RESPONSE_BYTES`; the record is read with `FindAccountController`
    (next item).

  A multisig record of about twelve ML-DSA-87 members already exceeds the bound.
  Torii serializes the response with the record through its bounded JSON writer
  (`json_with_limit`) and, only when that bound refuses it, answers with
  `too_large`, which always fits; any other refusal keeps the route's existing
  error. The answer depends only on the record and the bound, a large controller
  never reads as `null`, and the other fields survive (open item 23). The
  `controller` field makes the endpoint read State: the handler reads the record
  from the committed State view, and the module documentation, which says the
  endpoint never queries ledger data, is amended to name the record as its one
  read.
- **`FindAccountController`** (new in series step 6) is a singular query
  `FindAccountController { id: AccountId }` that returns the record's
  `AccountController`, read from `WorldReadOnly::account_controller` (series
  step 4). With no record it refuses with `FindError::AccountController(id)`
  (series step 4), never with an empty or default controller. It travels through
  the ordinary query route in Norito, so inspection's 64 KiB does not bound it.
  Its response bound admits every record State can hold: each is at most
  `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` (262,144) encoded bytes (section
  7.1).
- `iroha tools address convert --format public-key` (`iroha_cli/src/address.rs`)
  is removed.

Caps flagged by the inventory:

| Cap | Today | After | Why |
| --- | --- | --- | --- |
| `SIGNED_TRANSACTION_ENVELOPE_RESERVE_BYTES_V1` (`iroha_config/src/parameters/defaults.rs`) | 4 KiB | 12 KiB | It is measured after the unsigned completion transaction, which no longer contains the completion signer's controller; the witness, bounded by `COMPLETION_ACCOUNT_ID_MAX_CANONICAL_BYTES_V1` (8 KiB), moves into the reserve |
| `ACCOUNT_FAUCET_POLICY_MAX_BYTES` (`iroha_torii_shared/src/account_faucet_policy.rs`) | 4,096 | 24,576 | The advertisement gains `authority_public_key`, whose JSON form reaches about 16.5 KB for the SM2 ceiling |
| `MAX_TRANSACTION_SIGNER_BYTES` and `MAXIMAL_ACTION_TRANSACTION_FRAMING_BYTES` (`parameter/system/resource_coherence.rs`) | 19,666 and 9,829 | 17,085 and 10,169 (9,852 inline plus 317 for signed X.509 framing) while the ID still embeds the controller (step 1). Re-measure when it no longer does | Pinned as the measured worst case by `maximal_action_context_constants_are_the_measured_worst_case` (`tests/maximum_proof_transport_v1.rs`) and in `specs/zk_resource_contract.json`; member keys move into the witness policy once and bundle entries carry indices, so both values change and are re-measured, not chosen. Per ML-DSA-87 signer the largest step goes from 4pk + 2sig + 44 to 3pk + 2sig + 55; the largest signature cap the default transaction cap admits goes from 39 to 45 |

These stay: `CANONICAL_REQUEST_MAX_ACCOUNT_LITERAL_BYTES_V1` (36 KiB, Torii and
client; the client's per-controller size walk in `canonical_request_auth.rs` is
deleted because the ID has a fixed size), the MCP `X-Iroha-Account` schema
bound, `ASSET_TRANSFER_MAX_ACCOUNT_LITERAL_BYTES` (512; see section 7.2),
account-inspection `MAX_ACCOUNT_BYTES` (32 KiB), `EXPLORER_CURSOR_MAX_KEY_BYTES`
(1,024), `ACCOUNT_ONBOARDING_CURRENT_STATE_RESPONSE_MAX_BYTES` and
`ACCOUNT_ALIAS_ABSENCE_MAX_BYTES` (4 KiB; no key is added),
`ADDRESS_INPUT_MAX_LINE_BYTES_V1` (4 KiB; its comment is updated),
`MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1`,
`COMPLETION_ACCOUNT_ID_MAX_CANONICAL_BYTES_V1` and
`MAX_PROVIDER_INGEST_ACCOUNT_BYTES_V1` (8 KiB; the Musubi bound also bounds
the binding's controller fields, section 6.2, and the completion bound the
completion's controller witness, counted at its section 5.8 length and checked
by the runtime; provider ingest bounds no controller),
`MAX_BILLING_ACCOUNT_ID_BYTES` (512),
`ACTIVE_ENTRY_CANONICAL_OVERHEAD_BYTES_V1` (64 KiB) and the KAGEMUSHA bounds of
section 6.5. Caps pinned in `specs/zk_resource_contract.json` may be tightened
later only together with that contract.

`X-Iroha-Public-Key` is threaded through, by file:

- Torii: header constants and `validate_canonical_request_singleton_headers`
  (singleton list) and `canonical_request_replay_binding` (the key is bound) in
  `app_auth.rs`; `CANONICAL_CONTENT_AUTH_VARY` in `content.rs`; the fee-quote
  path in `lib.rs`; `amx_approval_proof.rs`, `sorafs/api.rs`,
  `sorafs/hedging_billing_api.rs`; MCP `canonical_auth` schemas and header
  constants in `mcp.rs` (`canonical_signature_tuple_headers_schema`,
  `vpn_canonical_auth_account_header_value`,
  `is_canonical_account_auth_header`); the OpenAPI security requirements
  generated into `crates/iroha_torii/assets/openapi/torii.json`,
  `artifacts/openapi/torii.json` and `artifacts/openapi/versions/current/torii.json`.
- CORS allow-lists: `configs/soranexus/taira/config.toml` (`[torii.cors]`
  `allowed_headers`), `configs/soranexus/taira/taira-explorer.nginx.conf`,
  `scripts/render_taira_edge_nginx_conf.py` (`PUBLIC_TORII_CORS_HEADERS`).
- Rust client: `account_signed_request` and its call sites in
  `iroha/src/client.rs`, `client/canonical_request_auth.rs`,
  `client/operator_request_auth.rs`, and the request builders in `client/nexus.rs`,
  `client/resource_names_state.rs`, `client/data_availability.rs`,
  `client/kagemusha.rs`, `client/kagemusha/enrollment.rs`, `client/musubi.rs`,
  `client/state_rows.rs`, `client/anonymous_ballot.rs`; examples
  `makoto_ledger_block.rs`, `makoto_transfer_state.rs`.
- Hand-built headers: `iroha_cli` (`soracloud.rs`, `taira.rs`,
  `commands/da_common.rs`, `commands/sorafs/toolkit/provision/request.rs`,
  `gov/anonymous_parliament/wallet/draft.rs`); irohad
  (`sorafs_provider_ingest_runtime/native_source.rs`, `sorafs_repair_source.rs`);
  `sorafs_orchestrator/src/bin/sorafs_cli.rs`;
  `iroha_storage_client/src/musubi_archive_fetch/account_registry.rs`;
  `musubi/src/registry.rs`; `tools/soranet-relay/src/bin/soranet_vpn_settlement.rs`;
  the mock verifier `mochi/mochi-integration/src/mock_stream_auth.rs`.
- SDKs: Kotlin `CanonicalRequestSigner.kt`, `OperatorRequestSigner.kt`,
  `TransportSecurity.kt`, `transport/TransportRequest.kt`,
  `AnonymousBallotApiV1.kt`, `ToriiCanonicalRequestAuth.kt`,
  `HttpClientTransport.kt`, `DaToriiClient.kt`, `ConfidentialAssetToriiClient.kt`,
  `MusubiToriiClientV1.kt`, `AtomicPrivateSettlementToriiClientV1.kt`,
  `stream/ToriiEventStreamClient.kt`; Swift
  `CanonicalRequest.swift`, `ToriiCanonicalRequest.swift`, `ToriiClient.swift`,
  `TransportSecurity.swift`, `MusubiToriiClientV1.swift`,
  `AtomicPrivateSettlementToriiClientV1.swift`; JavaScript `canonicalRequest.js`
  and `canonical-request.d.ts`, `canonicalPublicKeyHeader.js`, `operatorRequest.js`,
  `operatorRequest.browser.js`, `applicationPostAuth.js`,
  `atomicPrivateSettlement.js`, `toriiClient.js`, `toriiBrowserClient.js`;
  Python `iroha_torii_client/canonical_transport.py`, `canonical_request_v1.py`,
  `client.py`, `parliament_api.py`, `iroha_python/client.py`, `tx.py`,
  `connect_transport.py`, `torii_client_iso20022.py`; C# `Http/CanonicalRequestHeaders.cs`,
  `CanonicalRequest.cs`, `CanonicalRequest.ExactPath.cs`, `Torii/ToriiClient*.cs`;
  the `java/iroha_android` duplicates follow `specs/jvm_consolidation_inventory.md`.

### 6.4 Iroha Connect

`ConnectControlV1::Approve` (`iroha_torii_shared/src/connect.rs`) gains
`account_public_key: PublicKey` immediately after `account_id`. The control body
writes it as it writes every Approve field: an 8-byte little-endian length, then
the bare payload in Connect's zero-flag layout, with an 8-byte prefix before
every element (section 2.3; 305 bytes for an Ed25519 key).
`connect_sdk::build_approve_preimage` adds
`push_tagged(b"account_public_key", <the key's canonical Norito frame>)`
immediately after the `account_id` field, so the key is inside the signed
preimage. The frame is `norito::encode_canonical(&account_public_key)`, the
40-byte Norito header followed by the bare payload with one-byte element
prefixes (section 2.3; 114 bytes for an Ed25519 key). One approval thus carries
the same key in two encodings: the preimage takes the canonical frame of the
decoded key, never the control field's bytes, and an SDK that copies the field
into the preimage produces a signature no verifier accepts. The frame is the
same byte string the native bridge takes (below). `push_tagged` writes the tag's
length as a little-endian `u16`, the tag, the value's length as a little-endian
`u64` and the value. Verification (relay `connect.rs`, then
`connect_sdk::verify_wallet_approval_signature`) checks, in order: the account
literal parses and is single key; the key is canonical (it is decoded with the
frame); the app key and the wallet ciphertext are valid; the `sig_wallet`
algorithm equals the key's algorithm
(`connect_wallet_signature_algorithm_mismatch`);
`AccountId::new(account_public_key) == account`
(`connect_wallet_account_key_mismatch`); the signature over the preimage
(`connect_wallet_signature_invalid`). This is the code's order: both middle
checks act on an already canonical `PublicKey`, so no key is decoded before the
binding, and the stable error codes keep their precedence. Multisig accounts
cannot approve a session, as today.

The key field makes an ML-DSA-87 approval larger: in Connect's layout the field
alone is 8 + 9 × (1 + 2,592) = 23,345 bytes, and the approval frame no longer
fits the relay's default `torii.connect.frame_max_bytes` of 64,000
(`iroha_config` `defaults::connect::FRAME_MAX_BYTES`), so a default relay would
refuse ML-DSA-87 wallets. Series step 6 raises the default to 96,000 bytes
in Torii and every SDK that quotes it (rulings 18 and 27, open item 51,
coordinator defaults of 2026-12-12 that the owner may overturn). Ruling 18
supersedes ruling 10. Setting the default equal to the P2P Connect cap of
131,072 bytes would allow a frame that fits locally to exceed the cap once
wrapped for relay.

Step 6 tests both bounds. The largest measured single-key Approve frame must
fit the default. A measurement above 87,000 bytes reopens the ruling. A frame
at the default plus the relay envelope and broadcast framing must fit the P2P
Connect cap. The step 6 draft reserves 1,024 bytes for that overhead and checks
operator values at load time. With Connect broadcast relay enabled, the node
refuses a configuration if `torii.connect.frame_max_bytes` plus that allowance
exceeds `network.max_frame_bytes_connect`. The `local_only` strategy sends no
relay frame and is exempt.

Encoders and decoders: Rust `connect.rs`; bridge
`connect_norito_encode_control_mlkem768_approve_with_alg`, a new
`connect_norito_decode_control_approve_public_key`,
`connect_norito_connect_approval_preimage` and `connect_norito_connect_verify_approval`;
Kotlin `ConnectFrameCodec.kt`, `ConnectCrypto.kt`; Swift `ConnectFrames.swift`
(`ConnectApprove`), `ConnectCrypto.swift`; JavaScript `connect.browser.js`
(`decodeConnectControl`, `buildApprovalPreimage`, `verifyApproval`) and
`nexusApp.js`; Python `connect.py` (`ConnectControlApprove`) and
`iroha_python_rs/src/connect_key_bindings.rs`.

At the native bridge the key is one canonical Norito `PublicKey` frame, passed
right after `account_id`. The encoder
`connect_norito_encode_control_mlkem768_approve_with_alg` refuses, before it
produces a frame, a key frame that is not canonical (`-3`, its account-input
code), a key that does not bind `account_id` and an `alg` that is not the key's
algorithm (both `ERR_CONNECT_APPROVAL`, `-411`), and writes the decoded key into
the control body in Connect's zero-flag layout. The verifier keeps its own
checks in the order above. `connect_norito_decode_control_approve_public_key`
returns the key of an Approve frame as its canonical frame, re-encoded from the
decoded key, never the field's zero-flag bytes: `-1` for a null input, `-2` for
a frame that does not decode, `-3` for an allocation failure and `-4` for a
frame that is not Approve. No code number is new.

### 6.5 KAGEMUSHA

The wallet presents its Ed25519 public key as an additional original.
`PreKeyDispatchV1` (`kagemusha_wallet_enrollment_v1/prekey.rs`) and
`RequestBodyV1` (`carrier.rs`) gain `account_public_key: PublicKey` after
`account`, and `kagemusha_enrollment_permit_originals_digest_v1` takes eight
frames, the key frame immediately after the account frame, so the key is bound
into the originals digest. Account authorization (`kagemusha_wallet_intake_v1.rs`
`authorize_account`, enrollment `owner.rs` `authorize`,
`issuer_worker_protocol.rs`, the Spartan wallet's `begin_account` and
`authorize_account`) checks, in order: account class single key; clear curve
`0x01`; key canonical Ed25519; `AccountId::new(key) == account`; then the
64-byte signature over the challenge. Failures use the existing
`Error::Authority("existing single Ed25519 account")` and
`Error::Original("existing account")`.

Each native export that reaches account authorization takes the 32-byte key and
runs these checks itself (section 6.7). The open finish and Spartan authorize
calls also refuse a key that differs from the one their pending challenge
retained from begin, with the same errors; neither trusts the retained key
alone. The objects, the eight-frame originals digest, the runtime methods and
the five exports land in series step 3 with the object witnesses of section 6.2
(section 9.4).

Details the series step fixes:
- **Key frame bound.** In the originals digest the key frame is bounded at
  1,024 bytes, as the asset scope is (`ASSET_SCOPE_ORIGINAL_MAX_BYTES_V1`).
  That is not a general key bound, and it refuses no key a KAGEMUSHA account
  can have: every KAGEMUSHA account is a single-key Ed25519 account, because
  the account original's decoder refuses any other before intake
  (`kagemusha_wallet_intake_v1.rs` `account`:
  `single_key_algorithm() != Ok(Algorithm::Ed25519)` gives "existing single
  Ed25519 account") and the checks above require class single key, curve
  `0x01` and a canonical Ed25519 key before the frame is encoded. A canonical
  Ed25519 `PublicKey` frame is far below the bound. If KAGEMUSHA ever admits
  another algorithm, the bound becomes the frame of `MAX_PUBLIC_KEY_PAYLOAD_BYTES`
  (section 5.7).
- **Enrollment selectors.** `connect_norito_kagemusha_wallet_enrollment_v1`
  multiplexes selectors (`kagemusha_wallet_ffi/enrollment.rs`). The key is
  required exactly on those that reach account authorization or the native
  open begin: 0 (begin, with the account original), 1 (authorize, the
  account signature), 5 (retain E5, the account signature), 8 (`BeginOpen`,
  the open begin from the retained E5/E6 originals) and 12 (`BeginResult`,
  the open begin from an enrollment result and the account original). Both 8
  and 12 call the runtime's open begin, whose pending challenge open finish
  checks against. Every other selector reaches neither and refuses a key (a
  null pointer with length 0 is required, else `-1`, the bridge's `INVALID`).
- **Challenge after a key refusal.** A refused key leaves each flow's challenge
  as an invalid signature leaves it, so a key refusal gives a caller no retry
  that a bad signature would not. Enrollment authorize consumes its challenge in
  both cases (`prekey_owner.rs`, `pending.take()`). E5 retain keeps its pending
  request in both cases: the key check returns before anything is touched, an
  invalid signature fails while the request is still held, and only success
  clears it (`owner.rs` `retain_request`). Open finish and Spartan authorize
  keep their pending challenge in both cases (`open.rs` `finish_with_start`
  takes the admission only on success). Keeping a challenge gives nothing away:
  a refused key is refused before any use, and whether a key binds an account is
  public, since anyone can check it from the key and the account ID, so retrying
  keys learns nothing; and a failed Ed25519 verification reveals nothing that
  helps forge a signature over the same challenge.
- **Retry after promotion.** A finish retry for a runtime already promoted
  returns the opened wallet without reading the key (or the signature): it
  authorizes nothing and consumes no challenge, because the account
  authorization ran once, in this order, when the runtime was promoted
  (`kagemusha_wallet_ffi/open.rs` `finish`, "without reopening custody or
  consuming account authorization again"). Section 6.5's order governs every
  account authorization; a retry is not one.
- **Revision and names.** `connect_norito_kagemusha_wallet_revision_v1` stays 1
  through the series, and the bridge ABI stays 33 until step 6, so during steps
  3 to 5 neither tells the changed C layouts and the two changed signatures from
  the old ones. Their names do: step 3 renames the five exports, the two request
  structs and the five JNI methods, with no alias (section 6.7, open item 42). A
  caller built against the other layout then fails at link time or at symbol
  resolution instead of passing arguments the callee reads differently. From
  step 6 the ABI number tells them apart as well.

The circuits bind only the 32-byte `kagemusha_wallet_account_digest_v1` of the
canonical account frame, so their shapes are unchanged and only digest values
move (section 9.1, `proof`). `ACCOUNT_ORIGINAL_MAX_BYTES_V1` (4,096), the
2,048-byte account companion, the 4,096-byte beneficiary bound and the
593,952-byte signed suffix wire bound stay: the Ed25519 key moves from the
payload to the witness.

### 6.6 IVM and Kotodama

- Pointer types are unchanged: `AccountId` (0x0001) and `AssetId` (0x0007)
  payloads carry the 50-byte ID. No pointer type is added, so
  `pointer_type_ids_golden.rs` and `is_type_allowed_for_policy` do not change.
- `ACCOUNT_RECOVERY_PROPOSE` (0x01_0210): r11 becomes
  `&NoritoBytes(AccountController)`, the canonical Norito controller. The host
  decodes it with `decode_tlv_typed` (`iroha_core/src/smartcontracts/ivm/host.rs`)
  and queues `ProposeAccountRecovery { new_controller }`, whose handler validates
  the controller. Two failures, in this order: a pointer of any other type in
  r11, `&AccountId` or an un-normalized `Blob` included, is
  `VmTrap::NoritoInvalid` (`decode_pointer_tlv` compares the TLV type first);
  a `NoritoBytes` payload that is not a canonical controller frame is
  `VmTrap::DecodeError`. A local refusal of that decode (an allocator refusal
  or an enclosing decode budget) is no verdict: from unit B8 it returns
  `VMError::Deferred` and the block is retried, as for every typed decode
  (section 11); until B8 lands, `decode_tlv_typed` folds it into the same trap.
  r11 accepts no `Blob`: the strict pointer ABI names `NoritoBytes`, and the
  normalizer below is the one conversion. `NoritoBytes` is the existing carrier
  of structured syscall
  arguments, and the instruction already takes a controller. The Kotodama
  builtin `AccountRecoveryPropose` (`ledger::account::recovery::propose`)
  changes its source signature from `(string, AccountId, int)` to
  `(string, bytes, int)`; `bytes` is the source spelling of a `&NoritoBytes`
  argument, as in `AxtTouch`'s `(DataSpaceId, bytes)`. Kotodama has no
  controller constructor, so a contract receives the controller bytes as an
  entrypoint argument from its caller. An entrypoint `bytes` argument
  arrives as a `Blob` pointer (`ivm_abi/src/arguments.rs`), and the generic
  direct-helper lowering passes registers through untyped, so the host's typed
  decode of r11 would refuse it. The builtin's lowering in `ir.rs`
  (`Builtin::AccountRecoveryPropose`) therefore emits two direct-helper
  syscalls: `SYSCALL_NORMALIZE_NORITO_BYTES` on r11, then the call; the
  generation stays argument 2. `compiler.rs` does not change. Unlike
  `PresentX509` and `VrfVerify`, dedicated `Instr` variants that
  `compiler.rs` lowers by publishing the payload (`INPUT_PUBLISH_TLV`) and then
  normalizing it, the recovery operand is already a public TLV (an entrypoint
  argument, a literal or a heap value), which the normalizer's `public_tlv`
  accepts, so nothing is published. The normalizer is metered, so the call's
  gas grows by its charge: one `SCALL`, `HOST_BYTE_GAS_BASE` (16) plus 1 per
  byte of the controller frame, and the register moves. No metering record
  changes (section 9.1).
  Files: the syscall row in `crates/ivm/spec/syscalls.toml`, the signature in
  `kotodama_surface/src/builtins.rs`, the diagnostic in
  `kotodama_lang/src/semantic.rs`, the lowering in `kotodama_lang/src/ir.rs`,
  the sources that call it
  (`kotodama_lang/src/compiler/fixtures/v1/c110.ko` and `c114.ko`,
  `kotodama_lang/src/ir/test_sources/recovery_syscalls_lower_generation_as_checked_unsigned_scalar_1.ko`;
  their `AccountId replacement` parameters become `bytes replacement`), and
  the tests in `kotodama_lang/src/compiler/tests.rs` that hold the old
  signature: the expected diagnostic for `c114.ko`, the call-form case with
  `replacement: account`, and `native_control_and_recovery_builtins_emit_typed_syscalls`,
  which compiles `c110.ko`.
- `ADD_SIGNATORY`, `REMOVE_SIGNATORY` and `SET_ACCOUNT_QUORUM` (0x17 to 0x19)
  keep their arguments. The host (`iroha_core/src/smartcontracts/ivm/host.rs`)
  only decodes them and queues the instruction; it reads no controller. The
  handlers (`smartcontracts/isi/multisig.rs`, through `multisig_spec_strict`)
  take the current policy from the multisig account's controller record
  (section 7.3).
- `compute_abi_hash` is built from names, IDs and signature strings and binds
  no pointer payload layout. So the payload change alone would leave the hash
  unchanged; it moves here only because the `ACCOUNT_RECOVERY_PROPOSE`
  signature string changes. That move is what this cutover needs: every
  artifact compiled before it fails manifest `abi_hash` admission, and the fresh
  genesis carries no contracts. A later payload-only change would not move the
  hash; that limitation belongs to the IVM owner, not to this record.
- Goldens that move: the baseline ABI hash `7531b45d…` (to
  `9efc1799b241b87b11ae2a8670a13ae62ae56fefb47efdb3dd51c1c553963623`, computed
  by re-encoding the baseline descriptor with the new argument string, a method
  that reproduces `7531b45d…` from the unchanged descriptor, and confirmed by a
  build of step 5 in box `s3`) and the C10 profile hashes, pinned in
  `ivm_abi/src/syscalls.rs`,
  `baseline.rs`, `profile.rs`, `ivm_abi/tests/fixtures/axt_golden.rs`,
  `ivm/src/prebuilt_fixtures.rs`, `ivm/tests/baseline_v1_fixtures.rs`,
  `ivm/tests/baseline_v1_differential.rs`, `ivm/tests/fixtures/baseline_v1/`
  (README, `manifest.json`, `descriptors/frozen_values.json`,
  `descriptors/abi_v1.descriptor.bin`, whose hash is the ABI hash,
  `descriptors/host_profile_abi_v1.descriptor.bin`, the `.to.bin` artifacts
  under `artifacts/` whose headers carry the hash, and `oracle/oracle.jsonl`;
  `descriptors/gas_schedule_v1.descriptor.bin` does not move),
  `iroha_data_model/tests/fixtures/abi_v1_hash.rs`,
  `iroha_core/src/release_identity.rs`,
  `iroha_core/src/snapshot/byte_accounting_tests.rs`,
  `scripts/ivm_baseline_v1/capture.py`, `ivm/docs/syscalls.md` (ABI Evolution
  section and table) and `ivm/docs/opcodes.md`, the specs that quote it
  (`ivm_header.md`, `samples/runtime_abi_hash.md`,
  `runtime/ivm_baseline_and_c10_profiles.md`, `ironwood_runtime_transition.md`,
  `live_runtime_upgrades.md`, `first_release_history_cutover.{md,json}`), SDK
  fixtures (`specs/sdk/android/generated/fixtures/smart_contract_code_executor_hashes.json`,
  `javascript/iroha_js/test/fixtures/current_rust_contract_artifact.json`),
  `fixtures/sumeragi/native-finality/c10-mixed/README.md` and `status.md`.
  `ivm/tests/abi_hash_versions.rs` is re-run for stability and version
  separation; `abi_syscall_list_golden.rs` is unchanged (no number changes).
  `syscalls_doc_gen.rs` holds the signature string, not the hash, and moves
  with `syscalls.toml`. The admission test that names the retired hash
  `7531b45d…` as a literal stays: it proves no alias for a former hash
  survives (section 11, decided during implementation).
- C10 carriers. The C10 ABI V1 hash (`iroha.ivm.c10.v1`) and
  `iroha.ivm.runtime_lifecycle.v1` are computed over the full ABI V1 syscall
  list, and the generic carrier `iroha.ivm.generic_carrier.v1` embeds that
  list's descriptor whole: `ivm_abi/src/syscalls/generic_carrier.rs`
  `descriptor()` appends `build_abi_surface_descriptor(AbiV1)`, so it binds the
  signature of 0x010210 although its own five syscalls exclude it. All three
  move. A build of step 5 in box `s3` (base `17ab820444`) measured the C10 ABI
  V1 hash `bdd5188f…` to
  `53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5`,
  `runtime_lifecycle` `76f057f2…` to
  `cc25d2003769746ef7968ac4456a8953cc65473077be378b08daf45d97fd696d` and the
  generic carrier `38889ce9…` to
  `1f351d6530e7ae18c79f000a677539d081b365d9d733122b1283f89f657f8f47`. Their
  carriers: `ivm_abi/tests/runtime_upgrade_abi_fixture.rs`
  `C10_ABI_V1_HASH_GOLDEN`, `first_release_history_cutover.json`
  `declared_profile_abi_hashes` and the same hash in
  `first_release_history_cutover.md`, the five emission captures
  `fixtures/kotodama/{compact_emission,frame_emission,local_emission,numeric_zero,private_single_use}/native_v1.tsv`,
  the predecoder artifacts `ivm/tests/fixtures/predecoder/mixed/artifacts/*.to`,
  and the `runtime_lifecycle` and `generic_carrier` rows of
  `specs/ivm_header.md`, which `gen_abi_hash_doc --write` renders and which is
  the only pin of the generic carrier hash. Two readers check moved bytes:
  `ivm/tests/repository_ivm_artifacts.rs`, which compares every artifact header
  in `scripts/ivm_artifacts.tsv` with the profile hash, and `iroha_core`
  `runtime/sorafs_repair/tests.rs`, which reads the baseline catalog pin.
- The hash also sits, by class, in:
  - the generator input `crates/ivm/spec/syscalls.toml`, which
    `gen_syscalls_doc` renders into `syscalls_doc_gen.rs` and
    `ivm/docs/syscalls.md`;
  - two byte-array pins: `iroha_core/src/runtime/catalog.rs`
    `BASELINE_HOST_PROFILE_ABI_HASH`, which builds the baseline HostProfile,
    and `iroha_core/src/state/trigger_lifecycle_tests.rs`, which also pins the
    release wire identity `6dd75f60…` (its `wire_schema_hash` binds
    `compute_abi_hash(AbiV1)`, so it moves at series step 5 and again with the
    account schema at the flip), as `release_identity.rs` and
    `snapshot/byte_accounting_tests.rs` do;
  - five manifests that write it in uppercase hex
    (`demo/{authority_probe,irohaswap,ivm_smoke,prediction_market}.manifest.json`,
    `crates/iroha/tests/fixtures/contract_code_readback/code_readback.manifest.json`);
  - 356 binaries that carry its 32 raw bytes: the 296 baseline_v1 artifacts,
    the HostProfile descriptor, `defaults/executor.to` (the genesis executor,
    generated by `ivm_fixture_export`) and the 58 Kotodama goldens listed in
    `scripts/ivm_artifacts.tsv` (generated by
    `scripts/regenerate_kotodama_goldens.py`, with the manifests above).

  The HostProfile id `d50c38a8…` moves with the hash, and the baseline selection
  `56c23286…` moves with the hash and the account layout. Both depend on the
  whole tree, so they are re-derived when step 5 is integrated, not pinned from
  a lane box (section 9.4). Core pins them in `runtime/catalog/tests.rs`,
  `smartcontracts/ivm/profile.rs`, `runtime/catalog/ivm_c10/tests.rs` and
  `runtime/catalog/parliament_runtime_enactment.rs`. The fixture readers
  `kotodama_lang/tests/baseline_v1_corpus.rs` and `ivm_artifact_admission`
  (`baseline_profile_tests`) read moved bytes.
- `scripts/ivm_baseline_v1/capture.py` cannot regenerate the baseline_v1 set
  at a later commit by changing `ANCHOR` and `EXPECTED`. It patches the
  anchor's `ivm_abi/src/syscalls.rs` (`anchor_accessors.patch`), builds its
  capture program (`capture/*.rs`) against the anchor's APIs, and extracts
  `pub(crate) fn validate_header_policy(` from the anchor's Core, which this
  tree no longer has. Regenerating at a later commit means porting the capture
  program. What moves among the 499 oracle cases:
  - 493 through the ABI hash. The 251 assembler cases that run change only in
    the artifact hash, the code hash and the code hash quoted in fault frames
    (and `asm/sys_scall_execution_summary` in its output, which returns its own
    summary), because the header that holds the hash lies outside the loaded
    code region `artifact[49..]`. The 26 assembler load refusals change in the artifact
    hash, and 2 refusals quote the runtime hash. The 214 Kotodama cases change
    also in their memory roots, because their contract-interface section,
    which holds the hash, is loaded into memory, so they must be re-executed.
  - 56 to 58 of those also through account bytes.
  - 6 are untouched.

  How the evidence is carried through the cutover is open item 25.
- Kotodama has no literal form built from a key: account literals are I105
  only, and compile to the 50-byte ID. The test driver's raw-key form
  (`kotodama_toolchain/src/koto_test_driver.rs` `parse_account_literal`) keeps
  calling `AccountId::new`, which now computes the commitment. Code hashes,
  access-hint strings and state-map paths (`ivm/src/host.rs`
  `canonical_state_map_path`, `canonical_typed_state_map_path`) of artifacts
  with account literals change value; their fixtures regenerate.
- Retired-layout account literals in the IVM toolchain regenerate as
  commitment IDs: the `ACCOUNT` constant that `ivm/src/core_host.rs` returns
  for `SYSCALL_GET_AUTHORITY` and `SYSVAR_AUTHORITY`, `DEFAULT_CALLER` in
  `kotodama_toolchain/src/koto_test_driver.rs`, the account in
  `ivm/examples/entrypoint_argument_record_v1_fixture.rs` with its checked
  output `fixtures/kotodama/entrypoint_argument_record_v1.json` (listed in
  `generated-files.toml`), and the account in `ivm/examples/dump_syscalls.rs`.

### 6.7 Native bridges and SDKs

`PRIVACY_BRIDGE_ABI_VERSION_V1` (`iroha_data_model/src/privacy/protocol.rs`,
exported as `CONNECT_NORITO_BRIDGE_ABI_VERSION`) moves from 33 to 34, with every
loader check, packaging script and README that names ABI 33 (about 160 files).
It moves once, at series step 6. Each export below changes in the series step
that needs it to compile, and by step 6 at the latest (section 9.4).

**Changing an existing export.** A commit that changes the signature or the
argument layout of an existing C export, or the parameter list of a JNI native
method, either moves the bridge ABI number in the same commit or renames the
export, with no alias, wrapper or `#define` for the old name. A library and a
caller built from different commits then fail at load or symbol resolution
(`dlsym` gives nil, JNI raises `UnsatisfiedLinkError`) rather than call with
arguments the callee reads differently, which in C and JNI is undefined
behaviour: a write through a garbage pointer or a read past the caller's struct.
Nothing else tells such builds apart: the header check
(`ci/check_connect_norito_bridge_header.sh`) proves only that Rust and the C
header agree within one commit, `scripts/check_kotlin_jni.py` checks export
names only, and the ABI and KAGEMUSHA wallet-revision handshakes pass for any
two builds with equal numbers. The rule covers local builds, which pair a
library with sources from another commit (`target/norito-bridge-local`, a
host-native library under `IROHA_NATIVE_LIBRARY_PATH`), as well as releases.
Applied to the series: the exports that change at step 6 (the Connect approval
encoder, preimage and verify exports and the read-permission multisig exports,
with their JNI forms) change in the commit that moves the ABI to 34, which
satisfies the rule, so they keep their names; the five KAGEMUSHA exports, their
two request structs and their five JNI methods change at step 3 and are renamed
there (open item 42, names below). The committed-query finalize export and its
JNI method gain the authority key at step 2 without an ABI move, so step 2
renames them, with no alias, to
`connect_norito_committed_transaction_query_finalize_with_authority_key_v1` and
`nativeFinalizeCommittedTransactionQueryWithAuthorityKey` (coordinator ruling,
2026-12-11). New exports, such as the key-admission exports, need neither. Every
JNI method renamed under this rule is exported only under its JNI long name,
which carries the parameter descriptor, and never under the short name, so a
Kotlin declaration with other parameters fails to link (`UnsatisfiedLinkError`)
instead of binding the short name: the five KAGEMUSHA methods at step 3 (long
names below) and `nativeFinalizeCommittedTransactionQueryWithAuthorityKey` at
step 2, under its signature-mangled long name (coordinator ruling, 2026-12-11).
A renamed C export keeps its entry in `NoritoBridgeRetention.c` in the
code-point order that the retention test
(`swift_native_export_retention_test.py`) checks; `3dc591ce9b` restored that
order after an earlier in-place rename. The Python and JavaScript native modules
check their arguments at the call, so a mismatch there is refused, not misread.

`NATIVE_SIGNER_JNI_CONTRACT_REVISION` (`connect_norito_bridge/src/lib.rs`) stays
7: it counts JNI descriptor changes that neither the bridge-wide ABI nor a new
name distinguishes, and every change below is distinguished by one of them.
Exports and native functions that gain a parameter:

| Export | Gains |
| --- | --- |
| `connect_norito_committed_transaction_query_finalize_v1` and JNI `nativeFinalizeCommittedTransactionQuery` | the authority public key, encoded as the single-key witness `SignedQuery.authority_key`; renamed in series step 2, with no alias, to `connect_norito_committed_transaction_query_finalize_with_authority_key_v1` and JNI `nativeFinalizeCommittedTransactionQueryWithAuthorityKey` (rule above) |
| `connect_norito_connect_approval_preimage`, `connect_norito_connect_verify_approval`, `connect_norito_encode_control_mlkem768_approve_with_alg` | the account public key, one canonical Norito `PublicKey` frame after `account_id` (section 6.4) |
| `connect_norito_account_read_permission_multisig_finalize`, its payload-hash export `connect_norito_account_read_permission_multisig_payload_hash` and JNI `nativeFinalizeAccountReadPermissionMultisig`, `nativeAccountReadPermissionMultisigPayloadHash` | the authority policy, one canonical Norito `MultisigPolicy` frame right after `authority` (C `authority_policy`, `authority_policy_len`; JNI `authorityPolicy`), and no signer key: the signer is the policy's member at index 0 |
| `connect_norito_encode_account_read_permission_multisig_signed_transaction` and its `_alg` form | the authority policy, in the same place; the private key's public key must equal the policy's member at index 0 |
| Python native `TransactionBuilder.build_with_signature` (`python/iroha_python/iroha_python_rs/src/lib.rs`) | the signer public key, and it builds with `try_build_with_signature`; `PyAccountId.public_key_hex` (Python `AccountId.public_key_hex`) and its helper `require_single_signatory` are removed, and its callers in `iroha_python/client.py` (`_verify_prepared_transaction_authentication_v1`, `_copy_account_onboarding_proof_required_v1`) take the key that section 6.2 names for prepared payloads |
| `connect_norito_kagemusha_spartan_begin_account_v1`, `connect_norito_kagemusha_spartan_authorize_account_v1` (JNI `NativeSpartanBridge` `beginAccount`, `authorizeAccount`), `connect_norito_kagemusha_wallet_open_begin_v1`, `connect_norito_kagemusha_wallet_open_finish_v1`, `connect_norito_kagemusha_wallet_enrollment_v1` (JNI `KagemushaWalletNativeV1` `openBegin`, `openFinish`, `enrollment`) | the 32-byte Ed25519 account public key: a struct field after the account pair where a request struct carries the account (open begin, Spartan begin, enrollment on the selectors of section 6.5), otherwise a parameter before the signature (open finish, Spartan authorize); every key refusal (null pointer, length other than 32, checked before any owner lookup or challenge use, a key that does not bind, a key other than the retained one) returns `-1`; each call runs the section 6.5 checks, and open finish and Spartan authorize refuse a key other than the one begin retained (series step 3). The JNI forms read exactly 32 bytes; Kotlin's finish and retry pass the key explicitly, so Native compares it with the retained one, rather than re-reading it from the originals. Swift's open-finish and Spartan-authorize declarations and request structs follow in the same step, so IrohaSwift and `examples/ios` change in the step 3 commit, not at step 6; the Android device probe's manifest gains an `accountPublicKey` pin (a manifest value, not a per-command input). Each export, its request struct and its JNI method is renamed in the same step, with no alias (names below) |
| Python native Connect glue (`iroha_python_rs/src/connect_key_bindings.rs` `build_connect_approve_preimage`, `verify_connect_approval_signature`) | the account public key frame after `account_id`, decoded and bound before the preimage or the signature, in place of `require_single_signatory`; the Approve dict glue in `iroha_python_rs/src/lib.rs` carries `account_public_key` both ways (section 6.4) |

The KAGEMUSHA names from step 3 insert `with_account_key` before the `_v1`
suffix, and the old names are removed (open item 42; the names are the s3k
lane's):

| Before step 3 | From step 3 |
| --- | --- |
| `connect_norito_kagemusha_wallet_open_begin_v1` | `connect_norito_kagemusha_wallet_open_begin_with_account_key_v1` |
| `connect_norito_kagemusha_wallet_open_finish_v1` | `connect_norito_kagemusha_wallet_open_finish_with_account_key_v1` |
| `connect_norito_kagemusha_spartan_begin_account_v1` | `connect_norito_kagemusha_spartan_begin_account_with_account_key_v1` |
| `connect_norito_kagemusha_spartan_authorize_account_v1` | `connect_norito_kagemusha_spartan_authorize_account_with_account_key_v1` |
| `connect_norito_kagemusha_wallet_enrollment_v1` | `connect_norito_kagemusha_wallet_enrollment_with_account_key_v1` |
| `connect_norito_kagemusha_wallet_open_request_v1` (typedef) | `connect_norito_kagemusha_wallet_open_request_with_account_key_v1` |
| `connect_norito_kagemusha_wallet_enrollment_request_v1` (tag and typedef) | `connect_norito_kagemusha_wallet_enrollment_request_with_account_key_v1` |
| JNI `KagemushaWalletNativeV1` `openBegin`, `openFinish`, `enrollment` | `openBeginWithAccountKey`, `openFinishWithAccountKey`, `enrollmentWithAccountKey`, exported only as `Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletNativeV1_openBeginWithAccountKey__J_3B_3B_3B_3B_3B`, `Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletNativeV1_openFinishWithAccountKey__J_3B_3B` and `Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletNativeV1_enrollmentWithAccountKey__JI_3B_3B_3B_3B_3_3B` |
| JNI `NativeSpartanBridge` `beginAccount`, `authorizeAccount` | `beginAccountWithAccountKey`, `authorizeAccountWithAccountKey`, exported only as `Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_beginAccountWithAccountKey__J_3B_3B_3B_3B_3B` and `Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_authorizeAccountWithAccountKey__J_3B_3B` |

The item and result structs
(`connect_norito_kagemusha_wallet_enrollment_item_v1`,
`connect_norito_kagemusha_wallet_result_v1`) and every other KAGEMUSHA export
keep their names. Every binding by name changes in the same commit:
`NoritoBridgeRetention.c`, the header check's lists, the export-retention tests,
and Swift's `resolveNativeSymbol` and `dlsym` strings. The five renamed JNI
methods are exported under the long names in the table only, as the rule for
changing an existing export requires.

Swift calls the Connect approval encoder (`NativeBridge.swift`
`encodeControlApproveFrame`), so its `ConnectApprove` gains `accountPublicKey`,
and its Approve decoder (`decodeControlApproveFrame`) reads the key through
`connect_norito_decode_control_approve_public_key`. No SDK calls the preimage
or verify exports.

Single-key exports that sign with a private key derive the witness from it and
gain no parameter; a multisig export also takes the policy, which a private key
does not give. The read-permission exports share
`account_read_permission_multisig_builder`, which binds the policy with
`authority.bind_signer_policy(Some(&policy))` before it builds and admits only
a threshold-1 policy with one member; the member key comes from that policy,
not the ID. The signer is the policy's member at index 0, and no export takes a
separate signer key, which would only be another input that can disagree with
the bound policy. If the builder is widened beyond 1-of-1 policies, the caller
names the signing member's index, not a key, and the key is the policy's member
at that index. The policy frame is at most 4,096 bytes, a bound that covers the
only shape these exports can complete (1-of-1 with an Ed25519 member): the
finalize export refuses any other member algorithm (`UnsupportedAlgorithm`). The
frame of a 1-of-1 policy with one Ed25519 member is 133 bytes. A 1-of-1 policy
whose member is an SM2 key longer than 2,012 bytes (a distinguishing identifier
above 1,945 bytes; SM2 keys reach 8,258 bytes, section 5.7) exceeds the bound,
so the payload-hash export refuses it with `-4`; no export of this bridge could
finalize that transaction. Every check runs before
any signature, and no code number is new:
- a null policy gives `-1`;
- an empty, oversized or non-canonical policy frame, an authority that is not a
  multisig account and a policy that is not 1-of-1 give `ERR_AUTHORITY_PARSE`
  (`-4`);
- a policy that does not bind the authority gives `ERR_TRANSACTION_SIGN`
  (`-32`), the code the single-key signing exports give a private key that does
  not control the authority (`transaction_layout::sign_builder` maps the
  builder's `AuthorityKeyMismatch` to it);
- in the signing forms, a private key that is not the policy's member at index
  0 gives `-32` as well, for the same reason (today it gives `-4`).

The JavaScript host (`crates/iroha_js_host`) gains two inputs:
`JsAccountFaucetPreparedVerification` (`settlement_lifecycle.rs`) gains
`policy_authority_public_key`, the retained faucet advertisement's
`authority_public_key`, which `verify_account_faucet_prepared_transaction_v1`
(`iroha/src/client.rs`) binds to `policy_authority` before it verifies the
envelope (section 6.2, series step 3); and `accountPublicKeyAdmit`, the
key-admission export below (`c02ed690ee`). Its transaction finalizers gain
nothing: `finalize_signed_transaction` already receives the signer's
`publicKey`, which becomes the witness, and it and
`build_transfer_asset_payload` and `transaction_signing_algorithm` take the
algorithm from the authority's clear curve byte and the binding from
`AccountId::new` in place of `try_signatory`.

Every SDK parser of the onboarding receipt gains `authority_public_key` with the
section 6.2 receipt, in series step 3, and binds `AccountId::new(key)` to the
pinned authority before the signature: the Python mirror
(`iroha_python_rs/src/lib.rs` `PythonAccountOnboardingPlanReceiptV1`) and the
pure-Python wrapper in front of it (`iroha_python/client.py`), Swift
(`ToriiClient.swift`), C# (`Torii/ToriiModels.cs`), Kotlin
(`AccountOnboardingModels.kt`), the Java duplicate
(`AccountOnboardingJsonParser.java`) and `scripts/taira_devnet.py` with its test
receipt. Each requires the old three-key set or refuses unknown fields today, so
it would refuse every receipt from step 3 until it changed; an SDK that refuses
valid receipts for three steps is a break with no benefit (coordinator ruling,
2026-12-11). The Python faucet path in the same module takes the advertisement's
`authority_public_key`, not a key read from the ID.

**SDK Musubi codecs.** The SDK mirrors of the three section 6.2 Musubi objects
gain `signer_policy` after `approvals` in series step 3, with the Rust objects
(coordinator ruling, 2026-12-11): Swift `MusubiInstructionsV1.swift` (the
receipt, attestation and delegation encoders), `MusubiModelsV1.swift` and
`MusubiVerificationModelsV1.swift` (their JSON key sets); Kotlin
`MusubiInstructionsV1.kt`, `MusubiModelsV1.kt` and `MusubiJsonV1.kt`; and the
Java duplicates of those three (`java/iroha_android`). An SDK that writes two
fields builds frames the node refuses at decode, and one whose JSON parser
requires exactly `{payload, approvals}` refuses the Torii attestation route. The
SDK fixture tests read `fixtures/musubi/instructions_v1.json` and
`fixtures/musubi/sdk_v1.json`, which stay red from step 3b until phase 4
regenerates them, so the tests are red over the same steps (section 9.1); no
fixture forces a later step. JavaScript, Python and C# have no Musubi codec.

**Key admission.** `CurveId::admit_public_key(self, key: &[u8]) ->
Result<PublicKey, AccountAddressError>` (`iroha_data_model/src/account/curve.rs`)
admits a key for a curve without building an account: the curve's algorithm
must implement public-key parsing, then the key decodes canonically, at most
`MAX_PUBLIC_KEY_PAYLOAD_BYTES`, as the account codec's private
`decode_public_key` does. From the flip its tests compare admission with
`AccountId::new(key)`, since no ID carries a key. It landed in preparation
(`91d5d0841d`). Its exports
are C `connect_norito_account_public_key_admit_v1(curve_id, key)` (0 when
admitted, `-1` for a null key, otherwise `ERR_ACCOUNT_ADDRESS`, `-200`, with
the address error JSON), JNI `nativeAdmitAccountPublicKey` and the JavaScript
host's `accountPublicKeyAdmit`, whose refusals keep the `CODE: ` prefix that
`address.js` parses. The JavaScript export landed additively in `c02ed690ee`;
the C and JNI exports land at series step 6, when the SDKs start calling
them. They replace every SDK use of account construction as a key validator:
- Swift `ValidatorStakingNoritoV1`, `ToriiSumeragiModels`,
  `TransactionFeePaymentValidation`;
- Kotlin `AccountAddressNative.validateSingle`;
- JavaScript `address.js` `assertNativePublicKey`, which wraps each key in a
  retired `0x02` address for the native renderer to admit (through
  `validatePublicKeyForCurve`, eight call sites in five modules), and
  `sumeragiTyped.js`, which builds an account to admit a key;
- Python `address.py`, through a function of its own native module
  (`iroha_python_rs`) over `CurveId::admit_public_key`.

C# has no such use.

SDK multisig types carry the policy: Kotlin `MultisigSpec.kt`, JavaScript
`buildRegisterMultisigInstruction` (the ID is derived from the policy), Swift,
Python and C# builders. APIs that return keys or policies from an ID are
removed: Swift `AccountAddress.singleControllerInfo` and `multisigPolicyInfo`,
JavaScript `AccountAddress.controllerInfo` and `multisigPolicyInfo` and the
`AccountAddressControllerInfo` type, C# `AccountAddress.GetMultisigPolicy`,
Python `_multisig_account_id_archive`. Account ordering helpers (Swift
`musubiNormalizedAccountV1`, `musubiMaintainerAccountOrderKey`; JavaScript
`noritoStakingCodecs.accountOrder`; Python `validator_staking._account_order`)
use ID byte order. BLAKE2b with personalization and 48-byte output exists in
Kotlin (`Blake2b.digest(message, outLen, personalization)`) and Swift (the
public `Blake2b.hash384(_:personal:)`); C# needs it (`Norito/Blake2b.cs` is
unkeyed and 32-byte only).

**SDK canonical-request auth.** The request's auth object carries the signer's
public key, and the signer stays a pure signing callback. No SDK reads the key
from the account literal. In Python (`ToriiCanonicalRequestAuth.public_key`,
`iroha_torii_client/client.py`) and Kotlin (`ToriiCanonicalRequestAuth.publicKey`)
the key is optional until series step 6 and required for single-key requests
after it. Every SDK classes `X-Iroha-Public-Key` as it classes
`X-Iroha-Account`: the same reserved, credentialed and precomputed-header lists,
and refusal on multisig witness requests. The Rust client and the JavaScript
Node `ToriiClient` send the header. Python and Kotlin send it when the auth
object holds the key. Remaining SDK items:

1. JavaScript atomic private settlement (`atomicPrivateSettlement.js`
   `SPONSOR_HEADER_NAMES`): the caller's sponsor header provider returns
   exactly four headers, and a fifth is refused. It admits
   `x-iroha-public-key` as a fifth header: strict padded base64 of 1 to 8,258
   bytes, optional until series step 6 and required after it. The module also
   runs in browsers, so its browser use waits for item 3.
2. JavaScript signing callbacks: `buildCanonicalJsonRequest({ sign })`
   (`canonicalRequest.js`) and `ToriiBrowserClient`'s
   `canonicalRequestAuth: { accountId, sign }` gain an optional `publicKey`
   (canonical key bytes) beside `sign`. It becomes required for single-key
   requests at series step 6. The `privateKey` paths derive the key and change
   no API.
3. JavaScript browser transports send the header once Taira's CORS allow-lists
   name it and are deployed (section 9.2). They are `toriiBrowserClient.js`,
   `applicationPostAuth.js`, `atomicPrivateSettlement.js`, and direct browser
   callers of `buildCanonicalRequestHeaders`, whose `includePublicKeyHeader`
   defaults to false. Then `buildCanonicalJsonRequest` sends it, and the
   `includePublicKeyHeader` switch is removed, so the header is unconditional
   for single-key requests.
4. Swift: `ToriiCanonicalRequest.buildHeaders` and every list that names
   `X-Iroha-Account` gain the header, with the ABI 34 bridge build (series step
   6). `CanonicalRequest.signingHeaders` sends the canonical key bytes. For SM2
   `SigningKey.publicKey()` returns only the 65-byte point, so the private
   `AccountAddress.canonicalPublicKeyPayload` (identifier length, identifier,
   point) is exposed internally for it.
5. C#: `CanonicalRequestHeaders` gains the key and `ToDictionary` the header
   (`Http/CanonicalRequest.cs`, `CanonicalRequest.ExactPath.cs`,
   `CanonicalRequestHeaders.cs`, `Torii/ToriiClient*.cs`). `BuildHeaders` holds
   the Ed25519 seed and derives the key, so no API changes.
6. Python and Kotlin: the key becomes required for single-key requests at
   series step 6. Python's own call sites (SoraFS reputation, hedging billing,
   onboarding current state) pass the auth object's key, and the fee quote
   (`iroha_python/tx.py`) passes the key pair's. Kotlin builds no auth object
   itself; applications pass the key. Its KAGEMUSHA enrollment request
   (`HttpClientTransport.kt` `buildKagemushaWalletEnrollmentRequestV1`) takes
   the key from `ToriiCanonicalRequestAuth.publicKey`, not from the account.

**SDK hand codecs.** Every SDK writes or reads `SignedTransaction` and the
Norito `AccountId` itself, without the native bridge. The site list, with line
numbers, is the SDK inventory of 2026-12-10 (`flip-sdk-inventory.md`, kept with
the cutover working notes outside this repository); this section names the
modules. Rules:

1. A hand encoder of `SignedTransaction` writes the witness as the fourth and
   last field (section 5.2) and the bundle in the section 5.4 layout, and
   writes only a witness that binds the authority (section 5.1). A hand decoder
   reads the witness before it requires the end of the frame. Every such
   decoder is strict today, so until it changes it refuses a transaction that a
   node or an ABI 34 bridge built.
2. A hand codec of the Norito `AccountId` writes and reads the controller enum
   (`AccountController`), built from the controller it reads out of the ID,
   until the flip, and the 50 ID bytes from the flip (section 2.3).
3. After a native parse an SDK reads nothing more out of the ID bytes. The
   controller decode that follows today's native parse becomes the exact
   50-byte parse at the flip; until then it refuses every commitment ID.
4. The `SignedTransaction` codecs change at series step 6 with the native
   bridge build, and the `AccountId` codecs and parses at the flip.

| SDK | `SignedTransaction` | Norito `AccountId` | Controller decode after the native parse |
| --- | --- | --- | --- |
| Kotlin (`core-jvm`, under `org/hyperledger/iroha/sdk/`) | `tx/norito/SignedTransactionEncoder.kt`, `tx/TransactionBuilder.kt`, `tx/MultisigSignature.kt`, `tx/SignedTransactionHasher.kt`; the prepared-transaction intake of `alias/AccountOnboardingPreparedVerifier.kt` and `alias/AccountFaucetPreparedVerifier.kt` | `tx/norito/TransactionPayloadAdapter.kt` (`AccountIdAdapter`); `core/model/instructions/TransferWirePayloadEncoder.kt` (`encodeAccountIdPayload`, `decodeAccountIdPayload`, shared by about 12 files); `offline/KagemushaWalletAccountOriginalV1.kt` | `address/AccountAddress.kt`, after `AccountAddressNative.validateCanonical` |
| Swift (`IrohaSwift/Sources/IrohaSwift/`) | `TransactionEncoder.swift` (`encodeSignedTransaction`), `InstructionTransactionV1.swift`, `ToriiCanonicalTransactionDraft.swift` (`finalize`, `inspectSignedTransaction`) | `AccountAddress.swift` (`noritoAccountControllerPayload` and the compact decoder, 12 call sites); `CanonicalNoritoEncoding.swift` (`encodeAccountId`, 64 call sites); `KagemushaWalletAccountOriginalV1.swift` | `AccountAddress.swift` `fromCanonicalBytes`, `parseCanonicalI105` |
| JavaScript (`javascript/iroha_js/src/`) | the browser `transactionCodec.js` (`bareSignedTransaction`, `signedTransactionParts`) | `noritoValueCodecs.js` (`encodeAccountIdValue`, `decodeAccountIdValue`, public API); `transactionCodec.js` (`accountArchive`, `validateAccountArchive`); `toriiClient.js` (`identifierAccountIdPayload`) | `address.js` `fromCanonicalBytes`, `fromI105`, `fromAccountId`, `parseEncoded` |
| Python | a decoder only: `iroha_python/privacy_exact12.py` (`_validate_signed_transaction_v1`) | `iroha_torii_client/identifier_receipts.py` (`_identifier_account_id_payload`); `iroha_python/validator_staking.py` (`_account_encode`, `_account_decode`); `iroha_torii_client/client.py` (`_multisig_account_id_archive`, removed above) | none |
| C# (`csharp/src/Hyperledger.Iroha.Sdk/`) | `Transactions/TransactionWireCodec.cs` (`EncodeSignedTransaction`, `DecodeSignedTransaction`); `Transactions/SignedTransactionEnvelope.cs` (`ValidateSignedTransactionFields`, `FromNativeSignedBytes`); `Torii/ToriiClient.cs` (`ValidatePreparedWire`) | `Transactions/TransactionWireCodec.cs` (`EncodeAccountController`, `DecodeAccountController`); `Transactions/TransactionEncodingContext.cs` (`ToWireController`) | none |

**Preparation in the SDKs.** The SDKs prepare as the Rust crates do (section
9.4, phase 1), with every byte unchanged before the flip:
- One module per SDK owns account ID encoding and every read out of an ID
  (class, curve, key, policy); the hand codecs above and every other reader call
  it. At the flip it moves to the SDK's 50-byte codec: Kotlin
  `AccountIdCommitment.kt`, Swift `AccountIdCommitment.swift`, JavaScript
  `accountIdCommitment.js` and Python `iroha_torii_client/account_id_commitment.py`
  exist today and are unused; C# gains one.
- A check whose meaning would invert at the flip without failing moves to that
  module's class accessor. JavaScript `governanceProposalV1.js` and Python
  `iroha_torii_client/governance_proposals.py` test byte 1 of each reference
  provider account as the single-key controller tag. From the flip byte 1 is
  the curve identifier, non-zero for a single key and `0x00` for multisig and
  protocol IDs, so the same test would refuse every single-key provider and
  admit multisig and protocol IDs. The class accessor tests byte 0 for `0x04`
  from the flip.

**C# hand encoders.** Beyond the table, the C# SDK writes these frames itself
(`csharp/src/Hyperledger.Iroha.Sdk/`):

- `Queries/SignedQueryBuilder.cs` and `Queries/SignedIterableQueryBuilder.cs`
  (`BuildSigned`) write the `signature` and `payload` fields of `SignedQuery`.
  They add `authority_key` after `payload`: the `Single` witness (section 5.2)
  of the seed's Ed25519 public key (`Ed25519Signer.GetPublicKey`).
- `Queries/SignedQueryEnvelope.cs` (`ValidateSignedQueryFields`) reads
  `signature` and `payload`, then requires the end of the frame. It reads
  `authority_key` before the end.
- `Transactions/TransactionWireCodec.cs` (`EncodeSignedTransaction`) writes the
  signature, the payload and an absent multisig bundle. It adds the transaction
  witness (section 5.2).
- `Transactions/TransactionEncodingContext.cs`:
  `EnsureAuthorityMatchesPrivateKey` compares the seed's key with the key it
  reads from the authority (`AccountAddress.PublicKey`); it compares
  `AccountAddress.FromPublicKey(key)` with the authority instead.
  `ToWireController`, through which the encoder writes every account, rebuilds
  the controller from the ID (`GetMultisigPolicy`, removed above); from the
  flip it writes the 50 ID bytes (section 2.3).

The query and transaction frames change at series step 6, with the other SDK
changes. Until then the SDK frames lack the witnesses; no series commit is
deployable (section 9.4). The account encoding changes at the flip.

Pre-existing defect fixed on the way: C# `CurveId`
(`csharp/src/Hyperledger.Iroha.Sdk/Address/CurveId.cs`) lacks identifiers
`0x10` (ML-DSA-87) and `0x11` (AIGIS-sig2-SM3). Python's multisig curve table
(`python/iroha_torii_client/client.py`) lists every assigned curve. Kotlin
`Signer.publicKey()` returns the algorithm's canonical key bytes (32 raw bytes
for Ed25519), the bytes a witness carries.

### 6.8 SCCP

Codec 3 carries the 50-byte ID, so every account fits. `MAX_TAIRA_ACCOUNT_BYTES`
(1,024), its Solidity and Tolk mirrors and the TON fee budgets do **not** change
in this cutover; the SCCP workstream owns them. Only vectors that embed account
bytes regenerate: `fixtures/sccp/payload_v1.json` (codec-3 recipients embed the
retired single-key encoding `020120‖key`) and the other SCCP fixtures that
contain it (`evm_calldata_v1.json`, `native_transfer_event_v1.json`,
`ton_stateinit_v1.json`, `commitment_tree_v1.json`), with their mirrors under
`contracts/evm/sccp/test/`. The SCCP route-escrow IDs
(`sccp_route_escrow_account_id_v1`) and contract subjects
(`ContractAddress::subject_id`, section 6.10) are protocol commitments from the
flip, whose tests compare each with an independently computed commitment; phase
4 pins their bytes with these vectors. Core recipient classification follows
section 7.3. The CLI burn guard (`iroha_cli/src/sccp/transfers/burn_guard.rs`)
checks a single-key recipient's clear curve and, for a multisig recipient,
refuses one for which Torii reports no controller record, because the chain
would bounce it.

Follow-up for the SCCP owner: tighten codec 3 to exactly 50 bytes with the
section 2.3 header and curve-byte validation, and adjust the mirrors and fee
budgets, before any route is installed.

### 6.9 Off-chain signing keys

[`account_signing_keys.md`](account_signing_keys.md) envelopes carry the 50 ID
bytes; reservations are keyed by `AccountId::new(key)`. They need no
witness, because the record holds the key. `offchain_signing_vectors.json`
regenerates.

### 6.10 Derived identities and records

- `AccountRekeyRecord` (`account/rekey.rs`) drops `active_signatory` and
  `previous_signatories` (read only by tests and `tiered.rs`); it keeps the old
  and new IDs, whose controllers are in the records.
- `AccountControllerReplaced` (`events/data/events.rs`) drops
  `previous_controller`; `previous_account` remains, and its record resolves the
  controller (records are never removed, section 7.1).
- `ContractAddress::derive` (`smart_contract.rs`) hashes the deployer's ID
  bytes, so addresses change value. `ContractAddress::subject_id` becomes
  `AccountId::protocol(b"iroha:contract-subject:v1", &[<contract address text>])`,
  whose field is the UTF-8 bytes of the canonical Bech32m literal
  (`ContractAddress::as_str`), the form the hash-to-point derivation and the
  contract state prefix already hash, not the decoded payload;
  the hash-to-point derivation (`CONTRACT_SUBJECT_HASH_TO_POINT_TAG_V1`),
  `try_subject_key_bytes` and its work-admission callback are deleted, with the
  SDK mirrors (Kotlin `ContractAddressValidator.kt`, Swift
  `ContractAddressV1.swift`). JavaScript has no subject mirror; its
  `deriveContractAddress` (`smartContractDeployment.js`) mirrors
  `ContractAddress::derive` and changes value with the ID bytes.
- Genesis: `authenticate_genesis_block_intents` (`iroha_core/src/block.rs`)
  keeps its `genesis_account: &AccountId` parameter, and no public signature on
  its path changes. Today it reads the genesis key from that account
  (`try_signatory`). After the cutover it takes the key from the first genesis
  transaction's single-key authority witness, after checking that the witness
  binds the configured genesis account, and verifies the block signature under
  that key. A multisig or protocol genesis authority is refused with the
  existing `InvalidGenesisError::GenesisAuthorityNotSingleKey`. The data
  model's genesis authenticator follows the same rule:
  `sumeragi_finality/genesis.rs` `authenticated_genesis` (through
  `authenticate_with_policy`) takes the signer from the first transaction's
  bound witness (`bound_authority_witness()`, then `view().single_public_key()`,
  section 4) and checks every genesis
  authority with `bind_signer_key`, and `authenticate_signed_genesis_v1`
  checks every authority with `bind_signer_key` against its pinned genesis
  key. The node's trust input stays the configured genesis account, which
  irohad derives as `AccountId::new(config.genesis.public_key)` (`main.rs`,
  `startup_preparation.rs`, `replay_check.rs`); because the ID commits to the
  key, a witness that binds that account carries that key. The one observable
  difference: for a genesis that is invalid in two ways at once, no
  transactions or a first authority other than the genesis account together
  with a bad block signature, the reported error can change from
  `InvalidSignature` to `BadTransactionsAmount` or `UnexpectedAuthority`,
  because the key now comes from the first transaction, which today is
  examined only after the block signature.
  `genesis_public_key_from_genesis_block` (irohad `main.rs`) compares
  `AccountId::new(genesis_key) == genesis authority`, as do the bridge
  (`kagemusha_wallet_ffi/installed/selection.rs`, `selection/universal.rs`,
  `kagemusha_wallet_artifacts.rs`) and `iroha_contract_deploy/src/expiry.rs`.
  Genesis transactions carry the witness like any other.
- Validator-to-peer lookups compare `AccountId::new(peer public key) ==
  validator` instead of extracting a key from the validator ID (for example
  `izanami/src/instructions.rs`, `sorafs_node/src/bin/sorafs-node.rs`,
  `iroha_test_network`).
- The hand-rolled address encoders in
  `iroha_core/src/smartcontracts/isi/sorafs_orderbook/orderbook_current_memory.rs`
  and `sorafs_pop_registry.rs` switch to the data-model encoder.
- The multisig CTAP2 policy encoding and `MultisigPolicy::digest_blake2b256`
  (with `references/multisig_policy_schema.md`) are deleted: their only
  consumers are `iroha multisig inspect` and the compliance-vector generator.
  SDK mirrors (JavaScript `encodeMultisigPolicyCbor`, Swift
  `encodeMultisigPolicyCTAP2`) go with them. The flip deletes the
  compliance-vector generator (section 9.4). The encoding does not depend on the
  ID representation, so the flip leaves it, and phase 4 deletes it in one
  commit: `MultisigPolicy::encode_ctap2`, `try_encode_ctap2`,
  `digest_blake2b256` and `try_digest_blake2b256` with their CBOR helpers and
  tests (`account/controller.rs`), the CTAP2 fields of `iroha multisig inspect`,
  the reference and both SDK mirrors.

## 7. State

### 7.1 Account rows and the controller record

`world.accounts` rows are keyed by the 50-byte ID and store no controller. A new
consensus storage definition `world.account_controllers: AccountId →
AccountController` records a revealed controller. It is written by execution,
deterministically:

1. at genesis, for every account genesis registers with a controller;
2. by `Register<Account>` when `NewAccount` carries `controller:
   Option<AccountController>`; it must bind to the ID (new instruction error
   `AccountControllerMismatch`) and is required for the multisig class
   (section 7.3);
3. for a single-key transaction authority that has no record, from its bound
   witness, at the start of the transaction's execution and before its
   instructions;
4. by rekey instructions, for the new ID (section 7.3).

Write 3 follows the fee debit of a failed transaction. The execution fee basis
is retained across business rollback and charged in a fresh overlay
(`crates/iroha_core/src/executor_execution_fee.rs`; a rejected live batch still
pays its fee, `block/rejected_live_batch_fee_tests.rs`). So: when the
transaction succeeds, the record persists with its effects; when its
instructions fail and the transaction is recorded and charged a rejection fee,
the record is written again in the rejection-settlement overlay together with
that fee and persists; when the failure is uncharged (an `Exempt` body, or an
`ExemptOnSuccess` body whose fee intent does not cover the fee or whose payer
cannot pay it), nothing persists, the record included. A multisig authority
never reaches write 3: it has a record from registration, and a multisig
authority without one is unregistered and is rejected at the start of execution
with `MultisigRegistrationRequired`.

When the authority has a record, execution requires the bound witness to equal
it (canonical Norito bytes) before any instruction, and otherwise rejects the
transaction with `AccountControllerConflict` (new). Two different controllers
bound to one ID would be a BLAKE2b-384 collision, so the check does not fail in
practice; it makes the single-source rule checked rather than assumed.

Order. A transaction passes stateless admission (section 5.3), then stateful
admission (`StateBlock::validate_stateful_admission`, `tx.rs`) unchanged,
including its refusal of a multisig authority's transaction other than a
Propose, Approve or Cancel envelope (`MULTISIG_DIRECT_SIGN_REJECTION`). Then
`execute_transaction_body` (`executor.rs`), right after
`begin_execution_fee_meter` and before the executor's own multisig direct-sign
refusal and any instruction, checks in order:

1. a multisig authority without a record: `MultisigRegistrationRequired`;
2. an authority with a record that its bound witness does not equal:
   `AccountControllerConflict`;
3. a single-key authority without a record: write 3.

`take_execution_fee_settlement` (`executor_execution_fee.rs`) charges a failure
only after instructions or the VM have recorded work. Write 3's gas joins the
fee basis but is not recorded work, so refusals 1 and 2 and any refusal between
write 3 and the first instruction stay uncharged, as such refusals are today,
and persist nothing, the record included. Stateful admission lets an
unregistered authority sign some shapes (`allows_unregistered_authority_with_selection`
in `tx/authority_admission.rs`: a transaction that registers its own authority,
and Propose, Approve and Cancel envelopes); for a multisig authority without a
record, check 1 refuses them.

Writes 2 to 4 are metered as gas `BASE_ACCOUNT_CONTROLLER_RECORD +
PER_BYTE_ACCOUNT_CONTROLLER_RECORD × len(canonical controller)`, new constants
in `crates/iroha_core/src/gas.rs` set to 64 (the `BASE_SET_KV` key-value write)
and 1 (the rate of `PER_BYTE_JSON` and `PER_BYTE_SEALED_COMMITMENT`); genesis
writes are fee-free like the rest of genesis. Write 3's gas is charged before
the instructions and joins the retained fee basis, so a charged rejection that
keeps the record also pays for it. The schedule is declared under
`execution_semantics` (section 9.1).

Instruction gas stays a function of instruction payloads. Write 3's charge is
not instruction gas: it is a transaction-level executor charge, outside the
per-instruction schedule, that depends on whether the authority has a record.
The `gas.rs` module documentation's goal "Independent of WSV contents (only
instruction payloads are considered)" is amended to name this charge as the
one State-dependent component. A fee quote (`evaluate_nexus_fee_admission_payload`,
which reads the State it quotes against) adds the charge to the gas it prices
when the authority is single key and that State has no record for it. Records
are never removed, so a record written between the quote and execution only
leaves the charge below the quoted bound. Write 2 by `Register<Account>` takes
the controller from `NewAccount`, and write 4 by `ReplaceAccountController` from
its payload; both are instruction gas. Two kinds of write depend on State and
are charged at transaction level, like write 3, in the open fee meter:
- write 2 inside `MultisigRegister`, an executor custom instruction priced by
  its payload bytes, because whether it writes depends on State (an identical
  existing registration reconciles and writes nothing);
- write 4 by `AddSignatory`, `RemoveSignatory`, `SetAccountQuorum` (from the
  record) and `FinalizeAccountRecovery` (from the stored proposal), whose new
  controller is computed from State, so its gas is not a function of the
  payload.

That level is the coordinator's provisional ruling and Codex's recommendation
(open item 21, option (b)), not an owner decision, and so is counting record gas
toward `gas_limit_per_block`: `enforce_transaction_gas_fits_block` keeps its
existing base check first, then checks prior block usage, the caller's gas and
outstanding record gas as separate `u128` components. Open item 21 also asks
whether it is intended that record writes outside a signed fee meter (a data,
time or by-call trigger running `AddSignatory`, which runs after the meter
closes) reserve and pay nothing for record gas.

Every multisig account therefore has a record (none is created implicitly),
protocol accounts never have one, and a single-key account lacks one only while
it was created implicitly or registered without a controller and has never
signed. A record is never
overwritten or removed: `Unregister<Account>` removes the account row and leaves
the record, and a rekey writes a record for the new ID and leaves the old one.
A bound controller is unique to its ID, so a record stays correct after its
account is rekeyed or unregistered, and reads of a former ID (rekey events,
historical multisig proposals) resolve through it. Admission never reads it.
From series step 6 Torii exposes it as account inspection's `controller` object
(section 6.3) and through the `FindAccountController` query, so wallets and
explorers can show keys and multisig members. Every account read carries the
same required object, `recorded`, `absent` or `too_large`, decided per row
against the route's own byte bound by the same bounded writer, and never `null`,
which would read as no record (the coordinator's ruling, 2026-12-11):
`GET /v1/accounts` and `POST /v1/accounts/query` (`AccountRow`),
`GET /v1/accounts/{account_id}` (`AccountReadResponse`),
`GET /v1/explorer/accounts`, `POST /v1/explorer/accounts/query` and
`GET /v1/explorer/accounts/{account_id}` (`ExplorerAccountDto`), and the trusted
internal `/v1/internal/accounts/{account_id}` (`InternalAccountReadResponse`),
which the App API's fan-out merges. On `GET /v1/accounts/{account_id}` and the
internal read the route's bound is node configuration (Torii's proxy response
bound, set from `torii.max_content_len`), so two peers configured with different
bounds can answer `recorded` and `too_large` for the same record, and the
fan-out, which compares the peers' canonical bytes, answers
`409 route_conflict`, as for any other answer that depends on a bound; a test
pins it (coordinator default, 2026-12-12; the owner may overturn it; open item
52). A `select` projection that leaves the field out omits it, as it omits any
field. The MCP account tools forward to these routes.

**Stored policy bound** (spec lane ruling at the coordinator's request,
2026-12-11; open item 45). No controller record exists whose policy cannot be
carried, together with a bundle of every member's signature, after the flip in a
transaction's authority witness under every `max_tx_bytes` that parameter
validation admits, and in a canonical-request witness (section 6.3). The bound
is a fixed protocol constant, `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` = 262,144
(`iroha_data_model::account`): the length of the policy's canonical Norito
payload under the default encode flags, as `encoded_len_exact` counts it, the
quantity the canonical-request bound counts (section 6.3; the same constant). It
is not derived from the `max_tx_bytes` in force at a write, which governance can
lower later. Instead parameter validation refuses a `max_tx_bytes` below
`MAX_TX_BYTES_FLOOR_V1` = 1,048,576 (`iroha_data_model::parameter::system`), at
genesis and at every parameter change, and the existing coherence rule
(`max_tx_bytes` plus the 64 KiB block reserve at most `max_block_bytes`) carries
the floor to the block budgets. Under the default flags every key and signature
byte costs two bytes (section 2.3). A maximal ML-DSA-87 policy (2,592-byte keys,
4,627-byte signatures) is 16 + 5,201 N bytes from four members: 50 members,
260,066 bytes; one bundle entry is 9,269 bytes, so every member signing adds
463,450. Over every account algorithm, with no limit on the number of entries,
the largest policy and bundle is BLS normal's (111-byte members, 207-byte
entries), about 751 KB. With the primary signature and the envelope's fixed
fields such a transaction stays under about 760 KB, so the floor leaves more
than 250 KB for the payload (the s4 lane's end-to-end test measures the
transaction frame), and in bytes a quorum of any size fits one transaction; in
count a direct bundle stays limited by `max_signatures` and a canonical request
by 64 entries, and a policy that needs more signers acts through
`MultisigPropose` and `MultisigApprove`, which read the record, as at the base
commit.

The bound limits the multisig class, which the ID admits up to 65,535 members
(pinned by `iroha_torii_shared`
`canonical_request_witness::tests::witness_size_arithmetic_is_pinned`):

| Algorithm | Key bytes | Encoded member | Members within 262,144 |
| --- | --- | --- | --- |
| Ed25519 | 32 | 79 | about 3,318 |
| ML-DSA-65 | 1,952 | 3,921 | 66 |
| ML-DSA-87 | 2,592 | 5,201 | 50 |

Every write meets the bound at two sites. Policy construction
(`CanonicalPolicyValidation`, under `MultisigPolicy::new` and every canonical
decode of a policy) refuses with `MultisigPolicyError::PolicyTooLarge` after the
version and member-count checks and before any member key is compared or
decoded: decode takes the length from the field's extent, construction sums the
members' encoded lengths. `record_account_controller` re-checks it before the
insert (`AccountAdmissionError::InvalidAccountController`). So registration with
a controller, `MultisigRegister`, `ReplaceAccountController`, `AddSignatory`,
`RemoveSignatory`, `SetAccountQuorum`, `FinalizeAccountRecovery`, their fee
quotes, genesis (Taira's fresh genesis included) and snapshot restore all meet
it, and a transaction's witness meets it at step W3 (section 5.3). Consequences:
`/v1/multisig/spec` and `FindAccountController` answer at most 262,144 encoded
bytes (about 330 KB of JSON); inspection's 64 KiB is still smaller than the
largest record, so `too_large` stays reachable (section 6.3); each rekey writes
at most 262,144 bytes and pays record gas for each, so growth by single
additions stays quadratic but priced (about 430 MB over about 3,318 paid
additions for the largest Ed25519 policy); and Minamoto's import refuses a
larger existing policy as an adoption blocker (section 9.3.3, I6).

**Fee quote and charge** (spec lane ruling at the coordinator's request,
2026-12-11; open item 21). The byte and instruction terms of the fee do not
change. For every executable kind the quote's gas term is the largest gas term
execution can charge, and execution can reach it: a lower quote would admit a
transaction that then fails on fees, and a higher one would refuse a cap or a
payer balance that suffices. Below, `w` is write 3's gas when the authority is
single key and the quoted State has no record for it, and 0 otherwise, and `L`
is the declared gas limit. The authoritative quote runs in
`execute_transaction_body` before the fee meter opens, on the State the
transaction starts from; a queue-time quote is only a pre-filter.
- Native instructions (`Instructions`, and a `Batch` with no contract call): the
  quote is the instruction gas, plus `w`, plus the record gas of every
  transaction-level write the instructions make, found by simulating them in
  order over the State's records (`quoted_controller_record_gas`):
  `MultisigRegister` from its policy; `AddSignatory`, `RemoveSignatory` and
  `SetAccountQuorum` from the named account's record as earlier instructions
  leave it; `FinalizeAccountRecovery` from the stored request of its generation;
  and a `MultisigApprove` from the stored proposal's instructions, only when
  that approval executes them (the hash matches, the proposal has not expired at
  the block's timestamp, and the recorded approvals with this one reach the
  threshold). A `MultisigPropose` stores its instructions and executes none, so
  it adds nothing. A write counts only when its record is missing, as execution
  reserves only then. Execution reserves the same writes, so the charge equals
  the quote when every instruction succeeds, and a failure charges the work and
  the reservations made before it. `L` bounds the instruction gas only; record
  gas is on top of it.
- Contract code (`Ivm`, `IvmProved`, `ContractCall`, a `Batch` with a contract
  call, and a generic carrier, whose quote also prices `L`): the quote is
  `L + w`. `L` bounds the recorded work and the instruction-level record gas
  together: a reservation that would take the work recorded so far plus the
  instruction-level record gas, itself included, above `L` is refused
  (`NotPermitted`) and fails the transaction. Every VM path records its work
  before it applies the artifacts that reserve, so the check sees that work. A
  later contract call of a batch runs with `L` less the work and
  instruction-level record gas so far, and with the block's remaining gas less
  every reservation, write 3 included; the batch's native items count as work
  from its start. Write 3 stays outside `L`, so the charge (work, plus `w`, plus
  instruction-level record gas) is at most `L + w`, and a cap signed as `L`
  times the rate suffices exactly when `w` is 0.

The transaction's fee payer (its authority or its sponsor program) pays write 3
and every record write reserved under its open meter, including those queued by
a contract and those of a proposal its approval executes. A record that a
contract's queued `Register<Account>` or `ReplaceAccountController` writes is
instruction gas, which the VM meters per queued instruction as part of its work,
so it is inside `L` too. The rule reads the State, the signed transaction,
consensus parameters and the block's timestamp, and nothing node-local.

Worked examples, gas term only (`g` is instruction gas, `r` a record's gas):
- `Instructions` [`MultisigRegister`] from a single-key authority without a
  record: the quote and the charge are `g + w + r`, with `r` the gas of the
  policy's record; if that account is already registered with the identical
  policy, registration writes nothing and both drop `r`. A `Batch` with no
  contract call is the same.
- `Ivm` with `L` = 100 and an authority with a record (`w` = 0): the quote is
  100; the VM works 70 and the contract queues an `AddSignatory` with `r` = 30,
  so 70 + 30 = 100 is admitted and charged; with `r` = 31 the reservation is
  refused, and the charged rejection bills 70. `IvmProved`, whose replay work is
  recorded before its queued effects apply, and `ContractCall` are the same.
- `Batch` [`AddSignatory` with `g` = 10 and `r` = 20, then a contract call] with
  a limit `L` of 100 and `w` = 0: the quote is 100. Work is 10 from the start,
  the reservation checks 10 + 20 ≤ 100, and the call runs with 70; if it works
  60, its queued writes may reserve 10 more.
- A generic carrier with `L` = 100: the quote is `100 + w`; its native and
  engine gas share `L` with any reservation its artifacts make.

`contract_code_work_and_record_gas_share_the_declared_gas_limit`
(`executor_execution_fee.rs`) pins the shared limit at the meter (70 + 30
admitted, one more refused), and `isi_gas_fees` pins the quote at `L` for
authorities that have records. Step 4 adds tests for the rest: an `Ivm` first
transaction quoting `L + w`, a batch's later-call limit, the charge after a
refused reservation, the approval and proposal quotes, the generic carrier, and
a quote at least the charge for one transaction of each kind.

The record is consensus state. Execution reads it only for an account that is
named but did not sign the enclosing transaction and whose object cannot carry
a witness (section 6.1); the transaction's own authority is read from its bound
witness, which step 3 has recorded. Each reader handles a missing record with a
deterministic typed error, never a fallback:

| Reader | Account | Behaviour |
| --- | --- | --- |
| AXT issuer binding (`iroha_core` `nexus/space_directory.rs` `resolve_axt_issuer_binding`; callers `smartcontracts/ivm/host.rs`, `state.rs`, `state/axt_spend_issuer.rs`) | the UAID-bound issuer | Class multisig: `AxtIssuerResolutionError::MultisigIssuer` (existing, no read). Class protocol: `ProtocolIssuer` (new, no read). Single key: the record's key; no record: `IssuerControllerUnrevealed` (new) |
| DA pin authorizations of multisig owners (`block.rs` `validate_da_proposal_pins`; `da/mod.rs` `validate_pin_intent_authorizations`, `witnesses_satisfy_controller`) | the pin owner | Single-key owner: no read; exactly one signer with `AccountId::new(signer) == owner`, else `DaPinIntentValidationError::UnauthorizedOwner`. Multisig owner: the record; none (the owner is unregistered): `UnknownOwner`. Protocol owner: `UnauthorizedOwner` |
| Soracloud audit signer (`isi/soracloud.rs` `single_signatory_authority`, 25 call sites) | the executing authority when it is a trigger or contract authority that did not sign | Transaction signer: its bound witness. Other single-key authority: the record; none: `FindError::AccountController(id)` (new). Multisig or protocol authority: the existing "Soracloud provenance requires a single-signatory transaction authority" refusal, decided from the class |
| Manifest signer authority (`isi/world.rs` `ensure_manifest_signer_authority`, both C10 code registration paths) | the executing authority | Single key: `AccountId::new(provenance.signer) == authority`, no read. Multisig: `provenance.signer` is a member of the authority's policy, taken from its bound witness when it signed the transaction and otherwise from the record; none: `FindError::AccountController(id)`. Protocol: the existing "manifest signer is not authorised" refusal. The function, which takes no State today, gains the state transaction |
| Streaming overlay metadata (`pipeline/overlay.rs` `resolve_streaming_metadata`; callers `executor.rs`, `state.rs`, `pipeline/overlay.rs`), node-local and outside the State root | the transaction authority | Single key: the peers whose `AccountId::new(peer key)` equals the authority, no read. Multisig: the peers whose key is a member of the record's policy; an executing multisig authority always has one (section 7.1, order). Protocol: no candidate peer |
| Off-chain signing key (`isi/account_signing_key/execute.rs` `SetAccountSigningKeyV1`, `controller_contains`) | the account whose signing key is set | Single key: refused when `AccountId::new(signing key) == account`, no read. Multisig: refused when the key is a member of the record's policy; none: `FindError::AccountController(id)`. Protocol: no member to compare |

Rekey and recovery events no longer read a controller (section 6.10), Musubi
quorum checks use the records' policy witness (section 6.2), and multisig
handlers read the policy from the record (section 7.3); syscalls 0x17 to 0x19
only queue those handlers. The other execution sites that inspect an
authority's controller today read only its class or clear curve byte, compare
`AccountId::new(key)` with the ID, or use the carried transaction witness, and
read no record.

The frozen relation specifications that charge work by account controller
geometry (`frozen_account_identity_relation.md`, `frozen_account_alias_relation.md`,
`frozen_account_rekey_occurrence_relation.md`, `borrowed_controller_work::prepay_account_id`)
become constant-size and their arithmetic is recomputed at the cutover.

### 7.2 Ordering and asset IDs

Every map keyed by `AccountId` or by a type containing it takes the new byte
order (section 2.3). `AssetId { account, definition, scope }` embeds the short
ID, so asset IDs of ML-DSA accounts shrink by about 1.9 KB, and their text forms
shrink with the account literal. Torii's `ASSET_TRANSFER_MAX_ACCOUNT_LITERAL_BYTES`
(512) can fall to 202, the longest literal in UTF-8 (a six-character
`n<decimal>` sentinel, the protocol class's ASCII first symbol and 65 three-byte
symbols).

### 7.3 Registration, implicit receive and rekey

- **Unregistered multisig and protocol IDs are never created implicitly.** A
  multisig ID without a record is refused wherever a policy would be needed and
  none is supplied; a protocol ID is created only by genesis or its owner. A
  registered account of either class receives normally. "Clear-curve check"
  below means: the clear curve is assigned (`AccountAdmissionError::UnassignedCurve`,
  new) and its algorithm is in the committed `CryptoAdmissionPolicyV1`
  (`AccountAdmissionError::AlgorithmNotAllowed`). Each path checks exactly:

  | Path | Registered destination | Unregistered single key | Unregistered multisig | Unregistered protocol |
  | --- | --- | --- | --- | --- |
  | Implicit receive (`account_admission.rs` `ensure_receiving_account`) | no admission check, as today | clear-curve check | refused before any fee: `AccountAdmissionError::MultisigRegistrationRequired` (new) | refused before any fee: `AccountAdmissionError::ProtocolAccountNotCreated` (new) |
  | `Register<Account>` (`domain/asset_alias_scope.rs` `precheck_register_account` and the handler) | existing duplicate refusal (`Repetition`), before any controller check (order below) | without a controller: clear-curve check; with one: binding (`AccountControllerMismatch`, new), then key validation and algorithm admission | without a controller: `AccountControllerRequired` (new); with one: the multisig registration checks below | refused outside the initial genesis (`ProtocolAccountRegistration`, new); a controller never binds (`AccountControllerMismatch`) |
  | ZK-AMS provisioning target (`isi/privacy.rs`) | refused, as today (target must not exist) | clear-curve check | refused before any state change: "ZK-AMS provisioning target must not be multisig" | refused before any state change: "ZK-AMS provisioning target must not be a protocol account" |
  | SCCP recipient (`isi/sccp/recipients.rs` `classify_account`) | single key: clear-curve check (`InadmissibleController`); multisig and protocol: creditable, no controller check | clear-curve check, then the registration precheck | `UnregistrableRecipient` (the registration precheck refuses it) | `UnregistrableRecipient` (the registration precheck refuses it) |
| SCCP refund sender (`isi/sccp/settle.rs` `refund`, open item 43) | credited as today; a movement refusal keeps the refund pending | the clear-curve check, then the registration precheck; registered without a controller | re-registered from its kept record: the binding, validation, algorithm and implementation checks of a multisig registration, with no implicit-creation fee or count, as a single-key sender's registration has none, and no record write, because the identical record exists; a retired rekey predecessor is refused by the existing prechecks and strands, as for every class; `specs/sccp.md` section 4.16 gains the matching sentence in the same commit | `UnregistrableRecipient`: the amount strands |

  `Register<Account>` checks, in order: reserved native metadata; the
  duplicate (`Repetition`), so a registered destination reports the duplicate
  whatever controller it names; the controller checks of the row above
  (`ensure_registration_controller`); the existing prechecks (retired rekey,
  FX corridor and SCCP escrow, UAID); for a multisig ID, the registration
  limits and fees below; the record write, just before the `Created` event.
  Today the controller policy check (`ensure_account_controller_policy`) runs
  before the duplicate check, so the refusal a registration of an existing ID
  reports can change; the order is declared under `execution_semantics`
  (section 9.1).

  Escrow recipients keep bouncing first. A registered multisig account's
  member algorithms were admitted at registration, and its spends are admitted
  per transaction for the members they use (section 5.3, step A). Implicit
  admission writes no controller record.
- **Protocol accounts and implicit receive.** No caller depends on a user
  funding a protocol account that does not exist yet. Protocol logic creates
  its custody before moving value into it (`ensure_custody_account` in
  `isi/helpers.rs`, called by escrow, bond, VPN lease, atomic settlement and
  native AMX; game and NFT custody insert their rows), and embedded protocol
  movements require an existing destination
  (`NumericAssetDestinationAdmissionPolicy::ExistingAccount` in `isi/asset.rs`
  `embedded_user`). Only user-authored transfers (`transaction_user`), NFT and
  RWA transfers reach `ensure_receiving_account`. `ensure_custody_account` keeps
  accepting an existing row, which now only genesis or the owner can have
  created. Genesis validation gains a check, which no code makes today, that
  every profile custody and keyless-role account a profile names
  (`iroha_config/src/profile.rs` `protocol_custody_account` and
  `keyless_role_account`, already `AccountId::protocol` IDs) is registered in
  that genesis, so no profile role relies on implicit receive.
- **Multisig registration is permissionless.** Anyone may register a multisig
  account by presenting a policy that binds to its ID:
  - Instruction: `Register<Account>` with `NewAccount { id, controller:
    Some(AccountController::Multisig(policy)), .. }`. The executor's
    `MultisigRegister { account, home_domain, spec, uaid }`
    (`iroha_executor_data_model/src/isi.rs`) builds that `NewAccount` from
    `spec.policy`, executes it, and stores the multisig account state below.
  - Permission rule: no permission token, and the registering authority need
    not be a member. Today the initial executor already lets any authority
    execute `Register<Account>`, refusing only reserved native metadata
    (`executor_initial_permission_authority.rs`). `MultisigRegister`
    (`isi/multisig.rs` `execute_register`) checks that an existing account's
    state matches; only when the root's selection contains the successor
    registration definition (`runtime::multisig_registration::selected`) does
    it also refuse a named ID other than the one its spec derives. Under the
    baseline selection it registers the named ID and then rekeys it to the
    derived ID (the foreign-anchor path). From series step 4 the binding below
    refuses every named ID that the policy does not commit to, under every
    selection, with `AccountControllerMismatch` before registration writes
    anything, and the foreign-anchor path and its rekey are deleted, so no
    registration rekeys. The successor selection keeps only its TTL rule
    (below). Deleting the path changes no definition that a running network
    keeps: no series commit is deployable to Taira's current chain, Taira takes
    a fresh genesis and Minamoto adopts this layout at its import (sections 9.2
    to 9.4). `CanRegisterAccount { domain }` stays the
    domain-scoped token it is and is not consulted.
  - Tests at series step 4: the baseline expectation that a foreign anchor's
    lease moves to the derived ID (handler, executor and certified-chain
    activation tests) is replaced. Under both selections a foreign anchor is
    refused, its lease keeps its owner, and neither the anchor nor the derived
    ID gains an account row or a record from the failed registration; a
    non-member registers the derived ID, and an identical replay reconciles.
    The TTL tests that tell an outsider's change from the account's own stay,
    and the Lean foreign-anchor refusal property extends to both selections.
    This is the spec lane's ruling with Codex's recommendation, for owner
    review (section 11).
  - Checks, in order: binding, `policy.account_id() == id`
    (`AccountControllerMismatch`); full policy validation,
    `validate_canonical_members` and every member key decoded canonically
    (`InvalidAccountController`, new); every member's algorithm in the
    committed `CryptoAdmissionPolicyV1` (`AlgorithmNotAllowed`) and implemented
    by the build (a node without the implementation defers the transaction
    locally with `ExecutionDeferral::CryptoImplementationUnavailable`, as
    execution does for every missing implementation, and never rejects it);
    then the limits and fees of implicit
    creation: the implicit-creation fee charged to the registering authority
    (`apply_implicit_creation_fee`), the per-transaction creation count
    (`max_implicit_creations_per_tx`) and the record write's gas (section 7.1).
  - An already registered ID keeps today's behaviour: `Register<Account>`
    refuses the duplicate, and `MultisigRegister` reconciles only an identical
    policy. Under the successor selection only the account itself may change
    the transaction TTL; under the baseline selection any authority may.
- **Rekey** keeps its semantics: `ReplaceAccountController`
  (`iroha.account.controller.replace`) carries the new controller, and the new
  ID is its commitment. `AccountRekeyRecord` keeps linking old and new IDs
  (section 6.10).
- **One stored source for a multisig policy: the controller record.** Today
  the policy is stored twice: in `MultisigAccountState`, kept in
  `world.smart_contract_state` under `multisig_account_state_key`, and as a copy
  of the spec in the account's metadata under `spec_key()`
  (`isi/multisig.rs` `persist_multisig_account_state`), and handlers read the
  stored spec (`AddSignatory`, `RemoveSignatory`, `SetAccountQuorum`, through
  `multisig_spec_strict`). After the cutover:
  - The record (`world.account_controllers`) holds the `MultisigPolicy`
    (member keys, weights, threshold). It is the only stored copy.
  - `MultisigAccountState` keeps `account_id`, `home_domain` and
    `transaction_ttl_ms` and loses `signatories`, `quorum` and any policy. The
    `spec_key()` metadata copy is deleted, and its readers
    (`multisig_fee_proposal.rs`, `isi/account.rs`, `tx.rs`, `iroha_cli`
    `main_shared.rs`) read the record.
  - `MultisigSpec { policy, transaction_ttl_ms }` remains as the instruction,
    query and Torii shape: registration takes it, and reads assemble it from
    the record and the state. `MultisigSpec::account_id()` becomes infallible.
  - The signatory index (`multisig_signatory_index_key`, maintained by
    `sync_multisig_signatory_index`) maps `AccountId::new(member key)` to the
    live multisig accounts that have the member: those with a
    `MultisigAccountState`. It is derived from those accounts' records, not
    from every multisig record, because records persist after a rekey or an
    unregistration (section 7.1) while the old ID's state and memberships are
    removed. It is written in the same step as the state, and a
    state-invariant test checks that it equals its derivation from the records
    of the accounts that have a `MultisigAccountState`.

  Consequences:
  - Registration takes the spec and registers the account with
    `controller: Multisig(policy)`, writing the record (checks above).
  - `AddSignatory`, `RemoveSignatory` and `SetAccountQuorum` (and syscalls
    0x17 to 0x19, which only queue them) compute the new policy from the record
    and the given key or quorum; the result is a new ID, so they rekey as
    today, writing the new ID's record.
  - Fee proposals (`multisig_fee_proposal.rs`) and proposal approvals compare
    approver IDs with the derived member IDs.
  - Torii's spec binding (`routing.rs` `validate_multisig_spec_account_binding`)
    becomes `spec.account_id() == account`. Historical approvals
    (`validate_historical_multisig_proposal_approvals`) read the policy of the
    proposal's account from the controller record, which survives rekey.
  - From series step 4, Torii's `/v1/multisig/spec` (`MultisigSpecResponseDto`)
    returns `resolved_multisig_account_id` and `spec`, the data model's
    `MultisigSpec` JSON `{policy, transaction_ttl_ms}` with the `MultisigPolicy`
    JSON as `policy`, in place of `{signatories, quorum, transaction_ttl_ms}`.
    Its loader (`routing.rs` `load_multisig_spec_from_world`) keeps its first
    three checks (the account exists, its `MultisigAccountState` decodes, and
    the state names the account), takes the policy from the controller record
    and the TTL from the state, and keeps the binding above, so a missing,
    single-key or misbound record is the internal inconsistency error
    (`conversion_error`), not a wrong answer. Every write binds the record to
    its ID and restore re-checks every record (section 7.1); that is why the
    binding never fires, not a reason to remove it. The comparison with the
    `multisig/spec` metadata is deleted: the committed controller record is the
    only source of the policy, and the key stays reserved and unwritten (section
    11). Torii's approval routes read the same spec (member IDs
    `AccountId::new(member key)`, weights summed against the threshold). The
    OpenAPI schema `MultisigSpecPayload`, which `MultisigSpecResponse.spec`
    references, changes in the same commit in all three copies of `torii.json`
    (`crates/iroha_torii/assets/openapi/`, `artifacts/openapi/` and
    `artifacts/openapi/versions/current/`), and an OpenAPI manifest refresh
    follows the step 4 commit, as `51f0ae129e` followed unit B7. The response
    carries the whole policy, which clients need to sign: the stored-policy
    bound (section 7.1, open item 45) limits it to 262,144 encoded bytes, about
    330 KB of JSON, so no route bound refuses it. Open item 23's bound is
    account inspection's and does not apply to this route. The above-Core lane
    owns these Torii changes.
  - SDK readers of the route move at series step 6 (section 6.7). Only
    JavaScript (the Node and browser clients) and Swift read it, and both return
    `spec` as untyped JSON, so the step 4 response decodes unchanged; no SDK
    source reads `spec.quorum` or `spec.signatories`. Swift's typed
    `MultisigSpecPayload`, into which no reader decodes, and the old-shape mocks
    of both test suites (stale, not red) move at step 6. The known gap between
    the two steps: an application that reads `spec.quorum` or `spec.signatories`
    from the untyped value gets nothing, and a fetched spec fed into the
    JavaScript instruction builders fails loudly ("quorum is required"). Kotlin,
    Java, Python and C# have no reader. The Rust client's `MultisigSpecResponse`
    holds the data model's `MultisigSpec` and changes with it at step 4.
  - `iroha multisig inspect` (`iroha_cli/src/main_shared.rs`) fetches the
    controller through Torii and checks `policy.account_id() == id` before
    printing members and threshold; it no longer prints a CTAP2 digest.
  - `TransactionBuilder::try_sign_multisig_with_policy` and the client builder
    take the policy (section 4); the SDK multisig types follow (section 6.7).

## 8. Display and QR

This section replaces `account_structure.md` §5 at the cutover.

- **I105 is the QR payload.** A QR code encodes the I105 literal as UTF-8 in
  byte mode. At the explorer's error-correction level M
  (`ACCOUNT_QR_ERROR_CORRECTION` in `crates/iroha_torii/src/explorer.rs`):

  | Class | UTF-8 bytes (range, typical) | QR version at M (range, typical) |
  | --- | --- | --- |
  | Single key | 67–199, about 126 | 5–10, about 8 |
  | Multisig | 69–201, about 128 | 5–10, about 8 |
  | Protocol | 68–202, about 128 | 5–10, about 8 |

  Ranges run from a two-character sentinel (`n1` to `n9`) with ASCII symbols
  to a six-character sentinel (`n10000` to `n65535`) with three-byte symbols;
  "typical" is the
  `sora` sentinel with the alphabet's average of 1.9 bytes per symbol. Every
  class, ML-DSA included, needs about version 8. Today an Ed25519 literal
  (52 characters, about 94 bytes) needs about version 6, and an ML-DSA-65
  literal (about 4,400 UTF-8 bytes) exceeds version 40 at every level, so
  ML-DSA accounts have no QR code at all.
- **Display:** wallets show the I105 literal with a resolved alias when one
  exists. The alias may change; the I105 literal is the stable identity.
- **Input:** Torii and SDKs accept canonical I105 IDs only, as today. Inputs
  accept exactly the 105 I105 symbols, including the half-width katakana and
  `ヰ`/`ヱ`. They must not apply width or NFKC normalization (it maps half-width
  katakana to full-width and breaks the checksum), and they warn on symbols
  outside the alphabet, such as full-width katakana typed through an IME. The
  "ASCII-only entry" guidance in `account_structure.md` §5 contradicts the
  alphabet and is replaced.
- **Curve support:** parsing an ID needs no cryptographic implementation and has
  no curve-support switch. SDKs sign with ML-DSA-65 by default.
- Screen-reader grouping, truncation and safe-sharing guidance carry over from
  `account_structure.md` §5 unchanged.

## 9. Cutover

### 9.1 Declaration

Per [`first_release_history_cutover.md`](first_release_history_cutover.md):

| Surface | Cutover | What changes |
| --- | --- | --- |
| `wire` | `fresh_genesis` | `AccountId` bytes in every transaction, entrypoint, query and block; the `SignedTransaction`, `MultisigSignature`, `SignedQuery` and `SignedSealedTransactionCommitment` layouts |
| `state_layout` | `fresh_genesis` | Every storage, event and instruction definition containing `AccountId` (including `world.accounts`, so the pinned baseline `specs/runtime_baseline_catalog.json` is regenerated), the new `world.account_controllers`, `NewAccount`, and `MultisigAccountState` and `MultisigSpec` without stored policy fields (section 7.3) |
| `execution_root` | `fresh_genesis` | World keys, order and root |
| `genesis` | `fresh_genesis` | Signed genesis manifests and profile literals name accounts by I105 |
| `execution_semantics` | `fresh_genesis` | Account work geometry in the frozen relations (section 7.1); the per-byte fee basis, payload plus witness (section 5.8); the controller-record gas (section 7.1); the admission order and its multisig member rule (section 5.3); the refusal of implicit protocol and multisig creation and of permissionless multisig registration, the removal of `MultisigRegister`'s foreign-anchor rekey, and the `Register<Account>` refusal order (section 7.3); the stream-token gateway Check's refusal of two accounts that share a key, moved from the stateless check (`Invalid`) to `roles()` (`BindingMismatch`) (section 6.2, gateway Check rule) |
| `abi` | `contract_redeployment`, inside Taira's fresh genesis and Minamoto's adoption (section 9.3.3, I10) | Pointer-ABI `AccountId`/`AssetId` payloads, Kotodama literals, the `ACCOUNT_RECOVERY_PROPOSE` signature and so the ABI hash (section 6.6); native bridge ABI 33 to 34 (section 6.7) |
| `proof` | `fresh_genesis_when_stored` | KAGEMUSHA account digests and enrollment originals digests change value, circuit shapes unchanged (section 6.5); FASTPQ public transfer statements and balance keys encode `AccountId` (`fastpq_prover` `gadgets/public_transfer_statement.rs` `balance_key` and `digest.rs`, through `iroha_data_model::fastpq::transfer_balance_key`), so their values change |

Regenerate in phase 4 (section 9.4), except the carriers of the ABI hash,
which regenerate in series step 5: `fixtures/account/address_vectors.json` (format
version 2) and `multisig_wire_v1.json`, `offchain_signing_vectors.json`, SDK
fixtures and bindings, the provider literals of `fixtures/oracle/` (the price
and twitter-follow fixtures by the ignored `regenerate_follow_reference_fixtures`
in `iroha_data_model/tests/oracle_reference_fixtures.rs`, the social-follow
fixtures by hand), `norito.md` where it shows account bytes, schema
identities and OpenAPI, the pinned baseline catalog, the pinned first-release
history and its `history_sha256`, deployment genesis files and profile literals,
Kotodama goldens and fixtures, the ABI hash goldens and carriers of section 6.6
(in series step 5), the SCCP
vectors of section 6.8, FASTPQ transfer-statement and balance-key fixtures, the
Core gas goldens (the `gas.rs` unit tests and `iroha_core/tests/isi_gas_fees.rs`;
the IVM schedule hashes, `ivm::gas::schedule_hash_for` with
`baseline_gas_schedule_descriptor` `af5a27f5…` and `c10_schedule_hash`, bind
the opcode table, the formula parameters, the staged-phase names and tags and
the per-syscall metering registry, but no argument string, and no metering
record changes, so they do not move, nor do `BASELINE_HOST_PROFILE_METERING`,
`gas_schedule_v1.descriptor.bin` and `gas_schedule_hash.rs`), the re-measured
transaction constants, the account byte limits
that change and are pinned in `specs/zk_resource_contract.json`
(`ACCOUNT_FAUCET_POLICY_MAX_BYTES`, `MAX_TRANSACTION_SIGNER_BYTES` and
`MAXIMAL_ACTION_TRANSACTION_FRAMING_BYTES`; section 6.3 lists the limits that
stay; `MAX_TAIRA_ACCOUNT_BYTES` stays with the SCCP owner, section 6.8), checked
with `scripts/check_zk_resource_contract.py`, the retired-layout account
literals in `iroha_config/src/parameters/defaults.rs`
(`pipeline::GAS_TECH_ACCOUNT_ID`, which `nexus::fees::FEE_SINK_ACCOUNT_ID`
reuses, and `nexus::fees::SPONSOR_VAULT_CUSTODY_ACCOUNT_ID`), the Lean
instruction catalog anchors for changed handlers (`scripts/formal/isi_catalog.py`),
and `specs/sumeragi.md` Appendix E. Section 9.2's inventory lists what else
Taira's fresh genesis invalidates.

Two of these are also inputs. `fixtures/account/address_vectors.json` and
`multisig_wire_v1.json` (written by `kotlin-fixture-gen multisig-accounts-v1`)
hold retired-layout IDs written by the Rust codec, and three programs read them:
- `scripts/account_id_commitment_vectors.py` takes two section 10 keys from the
  members of the `all-eleven-algorithms` policy of `multisig_wire_v1.json`, each
  pinned by SHA-256, and before it writes anything reproduces the 31
  retired-layout encodings of both files (section 10);
- `scripts/account_rekey_vectors.py` takes the 21 retired-layout IDs of both
  files as `R` inputs (section 10);
- `kotlin-fixture-gen fastpq-balance-keys-v1` (`src/fastpq_balance_keys.rs`)
  compiles `multisig_wire_v1.json` in, decodes each `account_id_frame_hex` as an
  `AccountId` and writes `fixtures/fastpq/balance_key_v1.json` from them.

Regenerated in the commitment layout, the two files fail the first program's
retired-layout self-check, and so both programs' `--check`. The pinned keys
survive only if regeneration keeps the policy members byte for byte, which the
pins detect. The balance-key generator writes the regenerated balance keys once
`multisig_wire_v1.json` is regenerated, so it runs after it. Deleting either
file instead stops both programs, and deleting `multisig_wire_v1.json` stops
`kotlin-fixture-gen` from compiling. Open item 31 asks how the two programs keep
their retired-layout inputs.

Pinned frames that fail from the series step that changes their layout until
phase 4 regenerates them (section 9.4). For step 1 the second column names the
tests measured red at step 1 (the data-model, Core, Torii and client lanes'
runs), then, after "Not run at step 1", readers that no lane ran then; more reds
are expected there. Rows and moves for steps 3 to 5 and the flip come from the
lanes' drafts and say "drafted, not yet measured" until the lane has run the
checker on its drafted step; a measured row names the box and base it ran on:

| Artifact | Checked by | Fails from | Generator |
| --- | --- | --- | --- |
| `fixtures/norito_rpc/transaction_fixtures.manifest.json` | `iroha_data_model/tests/norito_chain_layout.rs` `independent_storage_records_restore_signed_rpc_frames`; `iroha_data_model/src/transaction/dense_fixture_tests.rs` `every_fixture_transaction_round_trips_in_the_dense_layout` and `signed_norito_rpc_fixture_tests.rs` `norito_rpc_fixture_manifest_roundtrips`; `connect_norito_bridge/src/transaction_layout/tests.rs`, with the dense file (next row); `iroha_js_host` `transaction_codec::tests::all_current_and_dense_fixtures_roundtrip_through_typed_native_json_and_signing` and `explicit_formats_reject_wrong_layout_unknown_minor_truncation_and_suffix` ("length mismatch" on the signed transactions; measured on main `5e19589ef1`, where the JavaScript host passes 251 and fails these 2). Not run at step 1: `iroha_python_rs` `transaction_codec/tests.rs`; the JS, Python, Kotlin, Java, Swift and C# SDK tests | series step 1 (the witness field and the `MultisigSignature` layout) | `norito_codegen_exporter` (`tools/norito_codegen_exporter/src/norito_rpc.rs`), run through `xtask/src/norito_rpc.rs` (section 11, item 10) |
| `fixtures/norito_rpc/transaction_fixtures.dense.json` (`signed_base64`) | `connect_norito_bridge` `transaction_layout/tests.rs` `every_dense_fixture_decodes_typed_reencodes_hashes_and_signs` and `archives_refuse_truncation_suffixes_unknown_selectors_and_keep_the_caller_layout`. Not run at step 1: `iroha_js_host` and `iroha_python_rs` `transaction_codec/tests.rs`; the JS, Python, Kotlin, Swift and C# SDK tests | series step 1 | `norito_codegen_exporter`, which writes it with the manifest (section 11, item 10) |
| `fixtures/norito_rpc/iroha_compact_hash_vector.properties` (a signed `transfer_asset` transaction and its compact hash) | `iroha_data_model/src/transaction/signed_norito_rpc_fixture_tests.rs` `compact_external_entrypoint_golden_matches_native_hash_and_rejects_alias_encodings`; the six Torii tests in `mcp/transaction_artifacts.rs` that decode its transaction (`prepare_returns_exact_padded_external_signing_artifact`, `payload_inspection_roundtrips_without_an_authorization_proof`, `signed_inspection_verifies_fixture_and_returns_canonical_identities`, `signed_inspection_reports_invalid_signature_without_echoing_diagnostics`, `prepare_and_inspect_reject_wrong_network_and_noncanonical_tails`, `structural_summary_caps_wire_ids_and_omits_instruction_content`) | series step 1 | `norito_codegen_exporter`, as the manifest row |
| `fixtures/privacy/exact12_typed_fixture_bundle_v1.norito.b64` | `iroha_data_model` `privacy/tests/protocol_and_proofs.rs` `exact12_checked_in_fixture_bundle_is_canonical_and_current`; the ten `connect_norito_bridge` `zk_x509_transaction_ffi::tests` that load it through `fixture()`. Not run at step 1: `iroha_python_rs` `privacy_x509_transaction.rs`; the JS, Python, Kotlin (with its Java-source consumer), Swift and C# SDK tests | series step 1 | `privacy_exact12_fixtures` (`iroha_data_model/src/bin/privacy_exact12_fixtures.rs`), which writes it with the other four Exact12 files (section 11, item 10) |
| `fixtures/prepared_transactions/prepared_transaction_signature_v1.json` (`signed_transaction_wire_hex`) | the seven `iroha` `client::tests` that verify a prepared onboarding or faucet operation; `iroha_torii` `routing.rs` `prepared_transaction_signature_fixture_is_current`; the ten `iroha_cli` `taira::tests::prepared_*` tests and `taira_public_reset_host.rs`; `iroha_js_host` `settlement_lifecycle.rs`; `iroha_wallet` `onboarding_tests.rs`; the Python, JS, Kotlin, Java, Swift and C# SDK tests | series step 1, until the owner's `5e19589ef1` regenerated the file on main with the step 1 wire: both prepared vectors carry the four-field `SignedTransaction`, and their transaction hashes, which cover the payload alone, did not move. On main the seven `iroha` tests pass (the `iroha` library passes 1,510 of 1,510) and so does `settlement_lifecycle.rs`, both measured; the Torii, CLI, reset host and `iroha_wallet` tests and the native-backed JavaScript and Python readers are predicted green. Their next red is the flip (account bytes). Reversed, predicted and not run: the SDK tests that decode the wire with a managed three-field codec, green at step 1 against the stale file, are red on main from `5e19589ef1` until that SDK's codec reads the witness at series step 6 (section 6.7): Kotlin `PreparedTransactionSignatureFixtureTest` (`SignedTransactionEncoder.decodeVersioned`), Java `PreparedTransactionSignatureFixtureTests` (`AccountFaucetPreparedVerifier`) and Swift `PreparedTransactionSignatureV1Tests` (`inspectSignedTransaction` requires nothing to remain after three fields). C# `ToriiPreparedTransactionV1Tests` hashes the wire as opaque bytes and is unaffected. Series step 3 adds the onboarding receipts' `authority_public_key` (section 6.2) to the file by hand, which moves no digest or signature and which the strict receipt parsers of the Kotlin, Java, Swift, C# and Python SDK fixture tests refuse until those SDKs read the key (drafted, not yet measured) | Torii's `print_prepared_transaction_signature_fixture`, in the same module (section 11, item 10) |
| `fixtures/zk/signed_attachments_v1/vectors.json` | `iroha_data_model` `transaction/signed/ordered_intent_tests.rs` `tracked_signed_attachment_vectors_are_the_current_generator_output`. Not run at step 1: the JS and Kotlin SDK tests. `iroha_js_host` `transaction_attachment_context/tests.rs` reads only payload rows, so it is green (measured on main `5e19589ef1`; its first red is predicted at the flip) | series step 1 | the ignored `capture_signed_attachment_vectors` in the same file, which writes to `IROHA_CAPTURE_SIGNED_ATTACHMENT_VECTORS_DIR` |
| `fixtures/sumeragi/native-finality/genesis-checkpoint.nrt` and `height-2-checkpoint.nrt`, with the identity and artifact entries of `capture.json` | `iroha_data_model` `sumeragi_finality/test_fixtures.rs` `tracked_native_checkpoint_fixtures_are_the_current_exporter_output`. Not run at step 1: `sorafs_orchestrator` `tests/sorafs_cli.rs`; `integration_tests` `sccp_lanes` (compiled only) | series step 1 | the ignored `capture_native_checkpoint_fixtures` in the same file, which prints both frames as hex |
| `fixtures/sumeragi/native-finality/c10-mixed/` (six `.nrt` files; its README names the wire identity `6dd75f60…`) | `iroha_data_model` `sumeragi_finality/compact/inclusion/tests.rs` `certified_c10_and_ordinary_payments_keep_independent_input_and_output_coordinates`. Not run at step 1: `iroha_python_rs` `ironwood_payment.rs` and `lib.rs` | series step 1 | none: the test computes each file's bytes and compares them, and no capture writes them |
| `fixtures/kagemusha/ordinary_load_npos_schedule_v1.json`, `ordinary_load_receipt_v1.json` and `ordinary_first_load_receipt_v1.json` | `iroha_data_model` `events/data/kagemusha/tests.rs` `npos_schedule_proof_bytes_match_independent_native_capture`, `canonical_receipt_and_event_proof_bytes_match_independent_native_capture` and `first_load_receipt_and_event_match_independent_native_capture`. Not run at step 1: `iroha_kagemusha_proof` `tests/common/ordinary_load_receipt.rs` and `a_relation/load_receipt/tests.rs`; the `iroha_core_zk` wallet state and preparation tests | series step 1 | the same three tests with `IROHA_UPDATE_KAGEMUSHA_WALLET_VECTORS=1`, which rewrite the files |
| `iroha_data_model/tests/fixtures/model_generic_identity_frames.json` and its SHA-256 in the fixture's `.md` | `generic_identity_tests.rs` `public_generic_identity_frames_match_capture` | series step 1 | the ignored `capture_current_generic_identity_frames` in the same file |
| `iroha_data_model/tests/fixtures/query_generic_full_identity_frames.json` and its SHA-256 in `query_generic_identity_frames.md` | `query/generic_identity_tests.rs` `complete_query_frames_match_current_canonical_fixtures` | series step 1 | the ignored `capture_query_identity_frames_for_first_release_migration` in the same file |
| `iroha_data_model/tests/fixtures/model_concrete_identity_frames.json` and `block_message_send_identity_frame.json`, with their SHA-256 in `model_concrete_identity_frames.md` | `concrete_identity_tests.rs` with `--features http`: `concrete_identity_frames_match_capture`, `concrete_stream_block_header_and_signature_match_capture` and `block_message_send_identity_projection_matches_capture` | series step 1 | the ignored `capture_current_concrete_identity_frames` (`--features http`), which prints both |
| `fixtures/core/first_release_history/` (its block frames hold `SignedTransaction`), with the manifest's `history_sha256` | `iroha_core` `sumeragi/node/tests/history_cutover_tests.rs` `pinned_history_of_an_earlier_build_replays_to_its_pinned_state`; `iroha_data_model/tests/norito_chain_layout.rs` `independent_storage_records_restore_captured_block_wire`. Not run at step 1: `iroha_data_model/examples/block_archive.rs` `verifies_historical_records_and_rejects_gaps` (needs `--examples` and `norito/compression`) | series step 1; series step 4 moves it again: replay writes controller records, charges record gas and the World gains a table (drafted, not yet measured) | the ignored `capture_pinned_first_release_history` in the same file; the regeneration commit records the new `history_sha256` (the section 9.1 declaration) |
| The release wire identity, `release_identity::wire_schema_hash`, pinned as `6dd75f60…` | `iroha_core` `snapshot/byte_accounting_tests.rs` `snapshot_accounting_keeps_release_wire_and_abi_pins` and `state/trigger_lifecycle_tests.rs` `lifecycle_compact_wire_identity_and_unchanged_ivm_abi` | already red at HEAD, independently of this cutover (it computes `20f46b…`); series step 1 moves it again (`db734b…`), series step 2 again (block roots contain `SealedCommitment` entrypoints), and series step 4 again if `NewAccount` is reachable from the block root's schema through `InstructionBox`, which the printed value shows (drafted, not yet measured) | none: both tests print the computed value, which is re-pinned by hand in step 5's compile phase, re-derived at integration because it depends on the whole tree (section 9.4), and again in phase 4 |
| `iroha_core/tests/fixtures/sorafs_pin_registry/snapshot.json` (I105 account literals in its alias, manifest and order records, and finalized block hashes) | `iroha_core` `iroha_core_group_04` `pin_registry::pin_registry_snapshot_matches_fixture` | already red before the series, independently of this cutover: the test chain's genesis signs `default_genesis_confidential_policy_hash`, whose SCCP input gained `ton_testnet` in f3bebe5cdd. Its account literals move again at the flip, so it is regenerated once, in phase 4 | the same test with `UPDATE_FIXTURES=1` (`--features iroha-core-tests`), which writes the file and then fails |
| `iroha_core/tests/fixtures/taira_world_continuity/genesis.block.nrt` (historical signed bytes, never rewritten) | `iroha_core` `state/world_state_accumulator_tests.rs` `retired_schema_genesis_does_not_bind_the_current_empty_world`, which now fails at decode, before the property it tests; `iroha_data_model/tests/norito_chain_layout.rs` `independent_storage_records_restore_captured_block_wire` | series step 1 | none: the bytes are history and are not regenerated. Phase 4 resolves the readers (open item 34; provisional ruling: delete the test) |
| `specs/references/schema.json` | `scripts/tests/consistency.sh` `check_schema` | series step 1, closed on main by the owner's merge `561cb12646`, which wrote the step 1 types into the file (`SignedTransaction.authority_witness`, `MultisigSignature.member`, `AuthorityWitness`, `AuthorityWitnessPolicy`, `AuthorityWitnessMember`; predicted green, `kagami` was not run); series step 2 moves it again (`SignedQuery` and `SignedSealedTransactionCommitment` gain a field), series step 3 again (the section 6.2 types that gain a key or policy, which its drafts edit by hand and only the generator confirms), and series step 4 again (`NewAccount`, `MultisigSpec`, `MultisigAccountState`, eight new `AccountAdmissionError` variants and `FindError::AccountController`), and series step 6 again (the `FindAccountController` query, section 6.3) (steps 3, 4 and 6 drafted, not yet measured) | `kagami advanced schema` |
| `iroha_data_model/tests/fixtures/query_manual_identity_frames.json`, the signed-query rows, and its SHA-256 in `public_frame_owner_identities.md` (which no test checks) | `tests/manual_frame_identity/query_time.rs` `public_query_and_time_frames_match_capture` | series step 2. Step 2 turns no client test red: no client-crate test checks a step 2 row. Measured in box `low`, on step 2 with B5 and B3 (2026-12-11) and again on main `5e19589ef1` with step 2, B3's lower half and the step 3b client consumers (2026-12-12): the `iroha` library 1,511 passed and 0 failed (on 2026-12-11, 1,418 and 7, the seven step 1 reds of `prepared_transaction_signature_v1.json` that `5e19589ef1` closed); the JavaScript host 251 passed and 2 failed, the two `transaction_codec` reds of the manifest row; the JavaScript codec 135 passed (2026-12-11). The bridge's and the Python binding's step 2 tests run only where `iroha_core` compiles with step 2, in the box that integrates the step 2 commit, because both take `iroha_core` as a dev-dependency | the ignored `capture_current_query_and_time_identity_frames` |
| `fixtures/queries/contract_artifact_query_v1.json` | C# `ContractArtifactQueryFixtureTests.cs`, its only checker, which compares it with C#'s own codec | series step 6 (the C# codec change); the file is stale from series step 2, which no test detects | `iroha_data_model/examples/contract_artifact_query_fixture.rs` |
| `iroha_data_model/tests/fixtures/instruction_record_generated_identity_frames.json`: its oracle observation and VPN lease escrow rows (step 3a), its Musubi archive registration and provider bundle attestation registration rows (3b), and its `AbortAtomicPrivateSettlementV1`, `FinalizeAtomicPrivateSettlementV1` and `RegisterAtomicPrivateSettlementPrepareV1` rows (the settlement manifest gains `sponsor_policy`); later section 6.2 objects and the flip change more; and its SHA-256 in the fixture's `.md` | `iroha_data_model/src/isi/generated_record_identity_tests.rs`, which pins the SHA-256 and decodes every captured frame in the per-record tests. Red at 3a and 3b: the inventory tests `oracle_submit_oracle_observation`, `vpn_open_vpn_lease_escrow`, `musubi_register_musubi_archive_v1` and `musubi_register_musubi_provider_bundle_attestation_v1`; `native_capture::sorafs_values::current_completion_records_keep_full_governed_and_signed_canonical_frames` (its provider bundle attestation row); and `populated_record_values_preserve_the_original_capture` | series step 3: 3a and 3b measured in box `low` on step 2 plus 3a and 3b; the private settlement rows drafted, not yet measured | the ignored `print_native_record_capture_v1` (`isi/generated_record_inventory.rs`), through `native_capture::print_all`, which first needs `current_constructors()` entries for the oracle and VPN records |
| The priced private-settlement identities pinned in `iroha_data_model` `nexus/private_swap/tests.rs` (each role layout's bundle ID `B` and proof binding digest `I`, observed from the implementation) | `priced_identity_vectors` | series step 3, when `PrivateSettlementBundleIdMaterialV1` gains `sponsor_policy` (section 6.2); predicted by the s3 lane, not yet measured | none: step 3 re-pins the observed values in the test by hand |
| `fixtures/kagemusha/wallet_enrollment_worker_exchange_v1.json` (the E5 account signatures and `request_sha256`, which the account key changes); `fixtures/kagemusha/wallet_v1_vectors.json` stays green until the flip | `iroha_core_zk` `kagemusha_wallet_enrollment_v1/issuer_worker_protocol_tests.rs` `private_prepared_exchange_shared_vectors_match_native_packets` | series step 3 (drafted, not yet measured); the only KAGEMUSHA fixture that step 3 turns red | the ignored `regenerate_private_prepared_exchange_shared_vectors` in the same file |
| `specs/runtime_baseline_instruction_layouts.tsv`, rows `iroha.instruction.v1::oracle::SubmitOracleObservation` and `iroha.instruction.v1::vpn::OpenVpnLeaseEscrow` (3a), `iroha.musubi.v1.archive.register`, `iroha.musubi.v1.provider_bundle_attestation.register` and `iroha.musubi.v1.release.publish` (3b), and `iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway` (the gateway policy's maps, section 6.2); the flip changes every row whose layout contains `AccountId` | `iroha_data_model` `isi/registry.rs` `baseline_instruction_layouts_stay_frozen` | series step 3: the 3a and 3b rows measured in box `low` on step 2 plus 3a and 3b; the gateway row drafted, not yet measured; every re-pin falls under open item 41 | the ignored `print_baseline_instruction_layouts` in the same module, which prints to stdout (section 9.2 inventory) |
| `fixtures/musubi/instructions_v1.json` (case 13) and `fixtures/musubi/sdk_v1.json` (`/routes/2/response/attestation` lacks `signer_policy`) | `iroha_data_model` grouped target `iroha_data_model_group_02`: `musubi_instruction_fixture` `shared_musubi_instruction_fixture_matches_its_typed_owner` and `musubi_sdk_fixture` `shared_musubi_sdk_fixture_matches_its_typed_owner`; `iroha_core` `smartcontracts/isi/musubi/rejection_allocation_tests.rs`, which reads `sdk_v1.json` (two tests, `MissingField` `signer_policy`, measured by the s3 lane) | series step 3b, measured in box `low` on step 2 plus 3a and 3b | `iroha_data_model` `src/bin/musubi_fixtures.rs`, which renders both files |
| The SDK Musubi fixture tests, which read the two files above: Swift `MusubiInstructionsV1Tests` and `MusubiSdkV1Tests`, Kotlin `MusubiInstructionsV1FixtureTest` and `MusubiSdkV1FixtureTest`, Java `MusubiInstructionsV1FixtureTests` and `MusubiSdkV1FixtureTests` | the tests themselves | series step 3, when the SDK codecs and JSON parsers gain `signer_policy` (section 6.7) and the committed files still lack it; the Swift tests run from step 6 (section 9.4); drafted, not yet measured | none of their own: they pass once phase 4 regenerates the two files |
| `iroha_musubi_service/tests/fixtures/musubi_publication_frames.json`, its `SeedIngress.authorization` and `optional_authorization` frames (the publisher authorization carries its signer policy, section 6.2) | `iroha_musubi_service` `src/tests/wire_fixtures.rs` `publication_wire_frames_match_v1_goldens` | series step 3 (drafted, not yet measured) | the ignored `regenerate_publication_wire_frames_v1` in the same file |
| `iroha_data_model/tests/fixtures/instruction_box_generated_identity_frames.json`, its `RegisterBox` `Account` case (the `NewAccount` frame gains `controller`), and its SHA-256 in the fixture's `.md` | `isi/generated_box_identity_tests.rs` `register_box_preserves_captured_variants`, which decodes the captured root frame | series step 4, measured in box `s4` on `a85641095e` plus step 4: "decode captured instruction box: LengthMismatch" | none maintained: the `.md` records one-time captures, and the 2026-10-13 recapture used a temporary capture test, so the case is recaptured the same way |
| `iroha_kagami/samples/codec/account.json` and `account.bin` (`NewAccount`) | `iroha_kagami` `src/codec.rs` `successful_json_conversion_replaces_output_after_conversion`, `json_norito_roundtrip` and `norito_to_rust_decodes_checked_in_framed_sample`; `tests/codec.rs` `account_roundtrip` | series step 4: the JSON lacks the required `controller` and the binary lacks the field. measured in box `s4` on `a85641095e` plus step 4, all four red: "missing field `controller`" in the two JSON tests, "length mismatch" in the framed sample, and `account_roundtrip` | `"controller": null` added to the JSON by hand, then the ignored `tests/codec.rs` `regenerate_codec_samples`, which writes the `.bin` |
| The native World schema hash `BEFAAB6E…` and the empty-World root `487F1544…` | `iroha_core` `state/world_state_accumulator_tests.rs` `current_world_schema_and_empty_predecessor_match_the_canonical_inventory` | series step 4: `world.account_controllers` joins the selection schema. Measured in box `s4` on `abe64704d0` plus step 4 alone: the schema hash is red, built as `0B851280…`; the empty-World root is asserted after the hash, so it stays unmeasured until the hash is re-pinned from the integrated tree | none: re-pinned by hand from the test's failure output |
| `specs/runtime_baseline_catalog.json`, a new `Storage` row for `world.account_controllers` (`ivm/tests/fixtures/baseline_v1/descriptors/runtime_baseline_catalog.json`, the anchor's historical copy, is not affected) | `iroha_core` `runtime/catalog/tests.rs` `the_baseline_matches_its_pinned_inventory` | series step 4, measured in box `s4` on `a85641095e` plus step 4 without the generator run: the selection moves from `56c23286…` (pinned) to `edd6e546…` (built), which also turns the Taira selection pins red (below). It stays red until step 4's compile phase or step 5 rewrites the file; the flip moves it again (the `state_layout` row) | the ignored `regenerate_runtime_baseline_catalog` in the same file. Step 5 runs it for its HostProfile row and selection (section 9.4), which also writes this row; running it in step 4's compile phase keeps step 5's diff to its own rows |
| `iroha_data_model/tests/fixtures/instruction_record_generated_identity_frames.json`, its `Register<Account>` row (the `NewAccount` frame gains `controller`), and its SHA-256 in the fixture's `.md` | `iroha_data_model` `isi/generated_record_identity_tests.rs` `inventory::register_account` | series step 4, measured in box `s4` on `a85641095e` plus step 4: "decode captured Register<Account>: length mismatch" | none maintained for this row: it is recaptured with a temporary capture test, as the box frames' `Account` case is |
| `specs/runtime_baseline_instruction_layouts.tsv`, rows `iroha.register` and `iroha.instruction.v1::smart_contract_code::RegisterSmartContractCode` | `iroha_data_model` `isi/registry.rs` `baseline_instruction_layouts_stay_frozen`, which hashes each payload's whole schema closure | series step 4, measured in box `s4` on `a85641095e` plus step 4: both rows changed. `iroha.register` reaches `NewAccount`. `RegisterSmartContractCode` reaches the appended error variants through its manifest's trigger filters: `ContractManifest` → `EntrypointDescriptor` → `TriggerDescriptor` → `EventFilterBox` → `PipelineEventFilterBox` → `TransactionEventFilter` → `TransactionStatus` → `TransactionRejectionReason` → `ValidationFail` → `InstructionExecutionError` → `AccountAdmissionError`, and `TransactionRejectionReason` → `FindError`. The appended variants change no existing encoding, but the pin hashes the closure, so both are expected red from step 4 (open item 41) | the ignored `print_baseline_instruction_layouts` in the same module. No separate owner acceptance is needed before step 4. Re-pin both rows in a phase 4 fixture-repair commit and include the two-row diff in the final report (ruling 21, coordinator default of 2026-12-12, which the owner may overturn) |
| The Taira selection pins: `iroha_data_model::runtime::taira_read_scope::{KEYED_PREDECESSOR, SCOPED_SUCCESSOR}`, the live chain's certified selections | `iroha_cli` library: three `taira_parliament_bootstrap::tests` and seven `taira_read_scope::tests`; `iroha_core` library: twelve tests in `runtime::taira_activation`, `runtime::taira_keyed_state`, `runtime::catalog::parliament_runtime_enactment`, `runtime::ironwood` and `query::native_receipts::lifecycle`, among them `this_release_reconstructs_the_selection_taira_runs`, which compare the selections this release rebuilds from `release_catalog()` with the ones Taira runs | series step 4, measured in box `s4` on `a85641095e` plus step 4, 10 CLI and 12 Core tests: the baseline selection moves (the catalog and layout rows above), so every rebuilt selection differs (`SCOPED_SUCCESSOR` built as `b63614fc…`, pinned `108d5cfd…`; the reconstruction built as `4def57ab…` against `f4f73c12…`, keyed `eb8182bf…` against `fa2c1273…`). Expected red from step 4 (coordinator ruling, open item 26) | none: the constants name the live chain's selections. Phase 4 re-derives them from Taira's fresh genesis once it is qualified locally, or retires them there if the owner decides open item 26 that way (section 9.2) |
| `ivm/tests/fixtures/baseline_v1/` (`abi_v1.descriptor.bin`, `host_profile_abi_v1.descriptor.bin`, `frozen_values.json`, `runtime_baseline_catalog.json`, `manifest.json`, README, the 296 artifacts, `oracle/oracle.jsonl`) | `ivm/tests/baseline_v1_fixtures.rs`, `baseline_v1_differential.rs`, `kotodama_lang/tests/baseline_v1_corpus.rs`, `ivm_artifact_admission` `baseline_profile_tests` | series step 5 (drafted, not yet measured), until open item 25 is decided | none that runs at a later commit: `scripts/ivm_baseline_v1/capture.py` targets the anchor (section 6.6); open item 25 decides what replaces it |
| `fixtures/kagemusha/wallet_v1_vectors.json`, `wallet_enrollment_worker_configuration_v1.json` and `wallet_account_check_code_v1.json`, and the retained hundred-payer run (`output/merchant-hundred-payers-20261024`, outside the tree) | `iroha_data_model` `kagemusha_wallet_v1/vectors_tests.rs` `kagemusha_wallet_v1_vectors_file_matches_the_generated_vectors` and the vectors' other Rust, Swift and Kotlin readers; `iroha_core_zk` `issuer_worker_configuration_tests.rs` `private_configuration_shared_data_vectors_match_native_projection` and Python `test_native_wallet_worker_configuration.py`; Kotlin `KagemushaWalletAccountCheckCodeV1Test` and Swift `KagemushaWalletAccountCheckCodeV1Tests`; `iroha_core_zk` `tests/kagemusha_suffix_corpus.rs` | the flip; series step 3 leaves them unchanged (drafted, not yet measured). `ordinary_load_receipt_v1.json` and `ordinary_first_load_receipt_v1.json`, which step 3 also leaves unchanged, are red from step 1 (measured; their row above) | `IROHA_UPDATE_KAGEMUSHA_WALLET_VECTORS=1` for the wallet vectors (`vectors_tests.rs`); the ignored `regenerate_private_configuration_shared_data_vectors` for the configuration; none in the tree for the check codes, whose account frames come from `multisig_wire_v1.json`, or for the retained run |
| `fixtures/connect/session_vectors.json` (`approval`: `approve_preimage_hex` and the signature over it) and `fixtures/connect/relay_frames_v1.json` | `iroha_torii_shared` `connect_sdk::approve_preimage_tests::canonical_approval_fixture_verifies_end_to_end` and `tests/connect_relay_frame_layout.rs`; the Swift, JS, Kotlin and Python Connect fixture tests | series step 6, when the Approve preimage gains the account key's canonical frame after `account_id` (section 6.4): the first test measured in box `s6` (its preimage assertion), the relay frames drafted by the sdk-jspy lane, not yet measured. Expected red from step 6 (the coordinator's ruling on the s6 lane's Q-S6-6, 2026-12-12) | unit `regen-connect-vector-producer` adds a Rust producer with `--check` for both files in its own regeneration commit after step 6. Neither file is recaptured by hand (Q-S6-6b, ruling 19, coordinator default of 2026-12-12, which the owner may overturn). At `0ebc906a0e`, `xtask nexus-connect-fixture` writes only `fixtures/sdk/nexus_connect_transfer_v1.json` |
| `crates/iroha_torii/tests/fixtures/bounded_request_witness_frame_identity.v1.json`, a captured `BoundedCanonicalRequestWitnessV1` frame in the entry layout without `policy`, and its sha256 (`8c5690e6…`) in the test and in `scripts/panic_recovery_boundaries.inventory` | `iroha_torii` `app_auth` `bounded_witness_frame_identity_matches_original_observations` | series step 6, when the multisig canonical-request witness gains `policy` (section 6.3): `LengthMismatch`, measured in box `s6`. Expected red from step 6 (Q-S6-6, as above) | this frame remains a recaptured observation outside `regen-connect-vector-producer` (ruling 19 above). Update its SHA-256 in the test and inventory with the capture |

Series step 5 regenerates every carrier of the ABI hash in its own commit, so
none of them is on this list (section 9.4, step 5). A build of step 5 in box
`s3` (base `17ab820444`) measured the moved profile hashes, which are the same
on any tree that holds step 5: the ABI hash `9efc1799…` (as predicted), the C10
ABI V1 hash `53704f53…`, `runtime_lifecycle` `cc25d200…` and the generic carrier
`1f351d65…` (section 6.6). The values that depend on the whole tree are
re-derived at integration rather than taken from a lane box: the release wire
identity, the HostProfile id, the baseline selection,
`specs/runtime_baseline_catalog.json` and the JavaScript contract artifact
fixture's `source_provenance` closure hash. Among the carriers is the
`ivm/tests/abi_hash_versions.rs` golden, which reads `ABI_V1_HASH_GOLDEN` from
`iroha_data_model/tests/fixtures/abi_v1_hash.rs`. No gas golden moves at step 5:
the IVM schedule hashes bind no argument string and no metering record changes
(above). Step 4's compile phase runs the ignored
`regenerate_state_table_inventory` for `specs/state_table_inventory.json`, whose
row and counts its draft writes by hand, so that file is not expected red; box
`s4` measured it green on `a85641095e` plus step 4, where the hand row equals
the generator's.

Source pins are refreshed in the commit that edits the pinned file, not in phase
4, because they pin source text, which a series commit fixes: the Lean
instruction catalog anchors (`scripts/formal/isi_catalog.py --check`, then
`--refresh` after the model is re-reviewed). Each series step's commit carries
the re-review of the models its handlers change and the refreshed anchors. One
exception, a coordinator ruling (2026-12-11):
`scripts/panic_recovery_boundaries.inventory`, whose whole-file SHA-256 rows
cover the Torii recovery-boundary source closure and the irohad files the
section 6.2 objects touch (checked by
`python3 scripts/check_panic_recovery_boundaries.py`; `--print-inventory` prints
the observed rows, digest and counts for review and there is no write flag, so
the rows are replaced from that output). It is already stale on main, by more
than 900 lines, for reasons unrelated to this cutover, so no series commit can
make its guard pass. It is re-pinned once, in phase 4, after a check that the
staleness hides no new unreviewed boundary. Until then each series step's lane
names, in its handback, every new panic-recovery boundary its step introduces,
so that the check starts from a list (step 4's `executor_controller_record.rs`,
a `#[path]` module of the pinned `executor.rs`, is a candidate).

Not affected although their sources change at series step 3:
`fixtures/sdk/frame_identity_observations.v1.json` and its SHA-256 pin in
`fixtures/sdk/frame_identity_assertions.rs`. `assert_direction` compares only
the nominal name, the frame name and `norito::schema::identity::frame_hash`,
which hashes the frame name and not the layout, so a field added to
`AccountOnboardingPlanReceiptV1` changes no checked column. The rows'
`item_sha256`, `source_sha256` and line columns go stale; no test reads them.

The defaults themselves are built from keys, so they take the build's layout:
`pipeline::gas_tech_account()` (from `governance::bond_escrow_account()`),
`nexus::fees::fee_sink_account()` (the same account), which
`governance::sorafs_pin_fee::treasury_account()` and `Gas::default` read, and
`nexus::fees::sponsor_vault_custody_account_id()`. The three literals remain as
retired-layout values with named readers.
`account_defaults_built_from_keys_are_the_retired_literals`
(`defaults_tests.rs`) pins each one against its built default. Only tests read
`FEE_SINK_ACCOUNT_ID` and `SPONSOR_VAULT_CUSTODY_ACCOUNT_ID`.
`GAS_TECH_ACCOUNT_ID` is still read in `iroha_core` (`kiso.rs`, `state.rs`,
`state/deserialize_world.rs`, `pipeline/overlay.rs`,
`pipeline_gas_policy/gas_admission.rs`) and `iroha_torii` (`test_utils.rs`).
Those readers move to `gas_tech_account()`. The literals and the pin go with
the regeneration.

Networks:

| Network | Foundation today | Cutover for this change | Pending |
| --- | --- | --- | --- |
| Taira (testnet) | adopted at its upgrade checkpoint (a660d601da) | fresh genesis, entering the foundation by genesis (section 9.2) | open items 25 and 26 |
| Minamoto (mainnet) | not adopted | adopts the foundation and this layout together; its one-time adoption import re-keys its State, and its history up to the checkpoint stays predecessor history (section 9.3) | open items 13 to 17, 19, 20, 24, 27, 46 and 47 |

### 9.2 Owner decision and Taira

**Decision (owner, 2026-12-09):** implement this design (scoping option A) in
the first release, and give Taira a fresh genesis for this cutover. Rationale
(this record): `AccountId` appears in nearly every interface, storage and wire definition of
the frozen baseline that Taira's live selection contains. Under
[`live_runtime_upgrades.md`](live_runtime_upgrades.md) a definition in a live
selection never changes, so on the running chain the change could only ship as
a parallel definition and migration for each of them, which the first-release
policy forbids as a compatibility path. A fresh genesis keeps one layout.

Consequences:

- The change cannot be deployed to the current Taira chain. It lands together
  with Taira's fresh genesis, which enters the foundation directly by genesis
  (`first_release_history_cutover.md`, "Live-upgrade foundation"). Taira's
  adoption record, checkpoint and history become an obsolete history kept as
  evidence, never as executable input.
- This record amends the statement that Taira does not reset in
  `live_runtime_upgrades.md` §13 for this cutover only; the exception is
  recorded there.
- **Ordering constraint:** the cutover lands, and Taira's fresh genesis runs,
  before Minamoto adopts the foundation (`live_runtime_upgrades.md` §14). After
  Minamoto adopts, `AccountId` is part of its live selection and cannot change
  for that network's lifetime except through new definitions for everything
  that names it.

Taira deployment requirements, in the order they are needed. Both are
additive, deployable to the current chain, and live in Taira's node
configuration and edge renderer:

1. **Proxy header buffers, now.** Every nginx server on the path to Torii (the
   public edge and the listeners that `render_validator_listeners_conf` and
   `render_private_backend_listeners_conf` emit) admits one header field of
   Torii's `max_header_bytes` (section 6.3). Today's canonical requests with a
   multisig witness carrying two ML-DSA-65 signatures already exceed nginx's
   default 8 KiB buffer, and after the cutover so do larger witnesses and the
   longest SM2 keys in `X-Iroha-Public-Key`.
2. **CORS allow-lists, before any browser transport sends
   `X-Iroha-Public-Key`.** Torii's `[torii.cors]` `allowed_headers`
   (`configs/soranexus/taira/config.toml`) and the edge's
   `Access-Control-Allow-Headers` (`taira-explorer.nginx.conf`, rendered from
   `PUBLIC_TORII_CORS_HEADERS` in `scripts/render_taira_edge_nginx_conf.py`)
   name `x-iroha-public-key` and are deployed (section 6.3). This is at the
   latest before the fresh genesis, from which Torii requires the header.

Inventory: what Taira's fresh genesis invalidates beyond the regeneration
list of section 9.1, and the decision each needs. Nothing here is decided by
the owner; one coordinator ruling is in effect (the selection pins, below).

| Item | Why it is affected | Decision needed |
| --- | --- | --- |
| `specs/runtime_baseline_storage_layouts.tsv` (generator `capture_runtime_baseline_storage_layouts`, which refuses to overwrite, so the file is removed first) and `specs/runtime_baseline_instruction_layouts.tsv` (`print_baseline_instruction_layouts`, which prints to stdout) | pinned by `baseline_storage_layouts_stay_frozen` and `baseline_instruction_layouts_stay_frozen`; layouts containing `AccountId` change at the flip, and the instruction layout of `MutateSorafsStreamTokenGateway` already at series step 3, when the gateway policy's account sets become maps to controllers (section 6.2; section 9.1 lists the row) | regenerate; the instruction layout rows under open item 41; the storage layout rows, red on main before the cutover and moved again at step 4 (`world.account_controllers`, the `NewAccount` controller) and the flip, under open item 44 |
| `specs/runtime_ironwood_catalog.json` (`regenerate_ironwood_catalog_identity`) | its predecessor is the baseline selection `56c23286…` | regenerate, or retire with the Ironwood transition if that is Taira-only history |
| Code and tests for the current chain's one-time certified steps: `iroha_core` `runtime::taira_activation`, `taira_keyed_state`, `taira_parliament_bootstrap`, `sorafs_repair` and the data-model `runtime::taira_*` and `isi::taira_*` with their CLI, irohad rehearsal and campaign counterparts | they act only on the current chain | retire, or keep as history that no test executes (open item 26) |
| The live-selection reconstruction tests (`this_release_reconstructs_the_selection_taira_runs` in `taira_activation` and `taira_keyed_state`) and the other Taira selection pins (`taira_read_scope::{KEYED_PREDECESSOR, SCOPED_SUCCESSOR}`; 10 CLI and 12 Core tests in all, section 9.1) | they rebuild the current chain's selections from this release's catalog, so they fail from series step 4, which moves the baseline selection from `56c23286…` to `edd6e546…` (measured in box `s4`), not first at the fresh genesis | coordinator ruling (2026-12-11), in effect unless the owner decides open item 26 otherwise: they are expected reds from step 4 with their section 9.1 row, and phase 4 re-derives them from the fresh genesis once it is qualified locally, or retires them there if the owner decides item 26 that way. They are not retired at step 4, which would pre-empt item 26, and step 4's table and layout changes do not ship as release additions to keep the selection still, which would be a compatibility path for a chain the owner has decided to restart |
| The network-identity gates: `runtime/sorafs_repair.rs` `TAIRA_NETWORK` (today's genesis hash), `taira_activation.rs` `is_taira`, `keyed_state.rs` `is_taira_time_ironwood` | a `NetworkId` is the genesis hash, so they never match the new chain | as the row above |
| Continuity fixtures and their readers: `iroha_core/tests/fixtures/taira_world_continuity/genesis.block.nrt`, `iroha_data_model/tests/fixtures/taira_20261022_nexus_amx_context_v1.bin` | their readers decode retired-layout account bytes | keep the bytes as history that no test executes; retire or rewrite the readers (open item 34 for the World accumulator's test) |
| The baseline record's gates (`runtime/ivm_baseline_and_c10_profiles.md`, phase 4 and step 6: both `taira_activation` reconstruction tests and unchanged `7531b45d…` and `d50c38a8…` goldens) | they cannot hold after the cutover | amend the baseline record |
| `scripts/taira_constants.py`, `configs/soranexus/taira/explorer.runtime-config.json` and `taira-canary-client.example.toml` (checked by `scripts/tests/taira_public_identity_defaults_test.py`) | they already name an older genesis, `0466da18…`, not today's `4978d0bd…` | update to the new genesis |
| Pins that hold only the chain id `fc56984b-2be7-431d-840e-21514d1883f0` (`sorafs_repair.rs` `TAIRA_CHAIN`, the BOI tenant registry) | survive only if the fresh genesis keeps the chain id | whether the chain id is kept (open item 25) |
| Node-local durable stores that a genesis does not clear: Musubi release journals (`PublicationReleaseSubmissionIntentV1.envelope`, `musubi/src/publish.rs`, whose compact release envelope gains `authority_witness` at series step 3) and Musubi software custody directories (their persisted `SignerPurposeBindingV1::MusubiProviderAttestation` binding gains two controller fields at series step 3) | written before the change, they no longer decode: a release intent in flight is lost, and a custody directory fails to reopen | none (first-release rule: no decoder for the old forms is kept); operators discard in-flight release intents and re-provision Musubi software custody before running the cutover build |
| Deployment pins derived from changed bindings: every Musubi adapter's configured `expected_policy_digest` (it hashes the encoded bindings) and the native `approval_signer_policy_digest_hex` (section 6.2, native provider-attestation adapter) | they change value | none; `iroha_deploy` regenerates its configurations, and hand-written node configurations need the new values |

### 9.3 Minamoto

**Decision (owner, 2026-12-09):** Minamoto's State is re-keyed in its one-time
foundation adoption import (`live_runtime_upgrades.md` §13), and version 1
SORA 2 burn remarks resolve to the new addresses. The requirement behind it,
also the owner's: people claim Minamoto XOR by burning XOR on SORA 2 through
Polkaswap with their Minamoto address in the burn's remark, and the cutover must
not lose any claim, whether already made or still unmade.

#### 9.3.1 Adoption with re-keying

Minamoto is a live mainnet that has not adopted the foundation. It adopts it
once, at a checkpoint `H` of its own chain that becomes its trust anchor, and
only after this cutover and Taira's fresh genesis for it (section 9.2,
`live_runtime_upgrades.md` §14). Its adoption release therefore brings the
foundation and this record's layout together: no Minamoto block or State ever
exists in an intermediate layout, and Minamoto takes no fresh genesis.

The `fresh_genesis` declarations of section 9.1 apply to Minamoto as the
foundation's own `fresh_genesis` declaration applies to a running network
(`first_release_history_cutover.md`, the declared cutover of 2026-10-30 and
"Live-upgrade foundation"). The new binary makes no claim to replay Minamoto's
history. Blocks at or below `H` are the predecessor's history, verified only
with the archived predecessor releases. State crosses the boundary only through
the import.

The import follows §13, with one amendment to its mapping:

1. **Proof, unchanged.** The import reads the predecessor's State at `H`,
   written by the release Minamoto runs then. It proves the World against block
   `H`'s certified World root under that release's root rule. The proof covers
   the retired-layout bytes.
2. **Mapping, amended.** §13 maps every predecessor field onto a storage
   definition of the baseline catalog. Each field still maps onto exactly one
   baseline definition, but its values pass through the re-keying function `R`
   (section 9.3.2):
   - every account named in a typed key or value is replaced by its new ID;
   - every key or digest computed from account bytes is recomputed;
   - section 9.3.3 lists the values that are not simply carried.

   The baseline is the regenerated one of section 9.1, so it already holds the
   new `AccountId` and `world.account_controllers`.
3. **Controller records.** The import writes a controller record (section 7.1)
   for every single-key and multisig ID it maps, whether or not the account has
   a row, because the old ID reveals the controller. Like genesis writes, these
   are fee-free.
4. **Refusals.** If any condition in sections 9.3.2 to 9.3.4 holds, the import
   refuses and adoption does not happen. It never drops a value silently.

The adoption record's imported-State root (`AdoptionRecordV1`, §13 item 2)
commits to the re-keyed State: new IDs in every key and value, the controller
records, and the recomputed keys and digests. Nothing under it is in the retired
layout. The record's predecessor World root still names the State in the old
layout, so the record binds the two. Each validator recomputes the import and
the table `T` (section 9.3.2) from its own store before signing its statement.
The record that authorizes Minamoto's adoption names `T`'s digest.

The amendment needs three code changes beyond the mapping:

- The import decodes every table that holds an account with the predecessor's
  types, and proves the World under the predecessor's root rule, both
  reproduced in the adoption import crate (section 9.3.6).
- `AdoptionRecordV1.authorization` (`iroha_data_model/src/runtime/lifecycle.rs`)
  names the governance record that authorizes Minamoto's adoption.
  `adoption_record` (`iroha_core/src/runtime/checkpoint.rs`) sets it to zero
  today, as a network authorized by node configuration alone (Taira) requires.
- `attest_anchor` (same file) refuses a record whose `authorization` is not
  zero; it must accept Minamoto's.

Whether `T`'s digest is named through the authorizing record or through a new
`AdoptionRecordV1` field is open (open item 24).

§13 says accounts, assets, contracts and block history survive. On Minamoto:

- **Accounts** keep their controllers, balances, permissions, roles, aliases,
  metadata and sequence numbers, but their IDs change. An alias
  (`merchant@banka.paynet`) keeps resolving, now to the new ID.
- **Assets** keep their definitions and balances. Each asset ID changes with
  its account.
- **Contracts** do not survive as executable code. The `abi` surface changes
  (section 9.1), so contracts are redeployed (section 9.3.3, I10).
- **Block history** survives as evidence. Blocks at or below `H` keep their
  certificates and their retired-layout literals, and only archived predecessor
  releases verify them.
- **Signed transactions** do not carry. Every transaction signed before
  adoption names a retired authority, so it is refused at decode. Queued
  transactions are dropped, and pre-signed envelopes must be signed again.
- **Signed queries** under a retired ID read nothing: the ID is refused at
  decode (section 2.1); every Torii signed-query path refuses a 50-byte ID
  without an account row (Core query validation, `executor.rs`
  `validate_builtin_native_query_permission`, repeated for a stored cursor on
  every continuation, and the transaction-details read,
  `lib_pipeline_handlers.rs` `pipeline_transaction_details_response`); and the
  key of a retired single-key ID binds only that key's commitment, the
  account's new ID (section 9.3.2), except for a derived account, whose key no
  one can sign with.
- **Node-local Musubi stores** do not carry: release intents in flight and
  software custody directories written by the predecessor no longer decode, so
  operators discard the intents and re-provision custody with the adoption
  release, and adapter digests and native approval pins take their new values
  (section 9.2 inventory).

Adoption is blocked by three separate things. Each must be cleared before
adoption, and none stands in for another:

1. **Access to the claim application** (open items 13 and 20). Its source and
   consumed-burn store, how it verifies a burn against SORA 2, whether it can
   stop at an announced height and load a consumed set, who operates it and
   holds its signing key, Minamoto's live
   `successful_claim_fee_exempt_authorities`, and the claim transactions
   themselves. Public routes do not expose them; they need operator access, with
   blocks 1 to `H` read by the archived `00583776df` release to produce the
   consumed set and reconcile it with the application's store (section 9.3.5,
   plan step 3). The application must also durably reserve a burn's normalized
   hash before it signs the mint that pays it, and reconcile a retried request
   against that reservation before it issues another mint; the claim path's
   reference decision decides a request but cannot make paying it atomic (the
   Codex review of the Minamoto units, F1; coordinator default, 2026-12-12; the
   owner may overturn it).
2. **The checkpoint State inventory at `H`** (open items 14 to 17 and 19). A
   read-only State dump at `H`, taken by the adoption owner with operator
   access and Minamoto's build `00583776df`: the account IDs occurring
   anywhere in State, the rows of each `D` domain, the native
   `smart_contract_state` keys, the untyped account values of I11 and I12, and
   whether each store of section 9.3.4 is empty. The import's reference code
   (`iroha_data_model` `account/adoption_rekey.rs`, in the adoption import
   crate from the flip, section 9.3.6) consumes exactly these inputs, which
   the offline program of blocker 3 must feed it.
3. **Unresolved owner and operator decisions** (open items 14, 17, 20, 24, 27
   and 47, and `T`'s format, section 9.3.2): the claim pause height and the
   version 1 issuance end; where adoption names `T`'s digest; the derived
   accounts without a State source; the code-default accounts; what
   `AdoptionRecordV1` carries for the readers of blocks at or below `H`; for
   each store found non-empty, its remedy; and who writes and who runs the
   offline program that reads blocker 2's State dump and feeds its rows to the
   adoption import crate, which takes rows as plain bytes and has no reader of
   its own. No file names either (open item 47). Each of the others is a
   choice between options this record writes down (section 11).

#### 9.3.2 Re-keying function and table

`R` maps a retired-layout ID (`account_structure.md` §2.3) to a 50-byte ID.

- **Derived protocol accounts, first.** For every domain in
  `protocol_domains::ALL`, the import enumerates from State at `H` the
  derivation fields of every account its owner derived, using the sources in
  the table below. For each, it computes two IDs:
  - the old ID, as the predecessor derived it:
    `AccountId::new(derive_non_signing_ed25519_public_key(domain, fields))`,
    or, for contract subjects, the hash-to-point derivation of section 6.10;
  - the new ID, the adoption release's owner function applied to the imported
    row, that is, to the row's fields after `R`, encoded with the adoption
    release's codec. The owner function calls `AccountId::protocol(domain,
    fields)`. In today's tree `AccountId::protocol` still returns the old ID,
    and `AccountIdBytes::protocol` (`account/commitment.rs`) computes the new
    one.

  These pairs form the derived table `D`, and `R(old) = D(old)` for every old ID
  in `D`. A derived ID cannot be recognized from its bytes: it is an ordinary
  single-key ID of a derived point. Only this enumeration finds it.

- **Single key and multisig, otherwise.** `R(old)` validates the controller
  that the old ID carries, under the rules of section 3.2, and returns its
  commitment:
  - the header `0x04` or `0x0C`;
  - the curve byte (`0x00` for multisig);
  - BLAKE2b-384 over the new header followed by the old ID's bytes after its
    header.

  This works because section 3.2's preimages are the existing controller
  payloads. This step reads no State. `R` is total on controllers that pass
  that validation, but the retired decoder validates a key with its
  algorithm's implementation and reports `UnsupportedImplementation` in a
  build without it. The adoption release, and every program that recomputes
  `T` or the recipient table of section 9.3.5, therefore builds the data model
  with `pqc`, `bls`, `gost` and `sm` (its default `application-model`
  feature).

`D`'s sources, read from Minamoto's build `00583776df`. At that build each
owner holds its own domain literal, equal byte for byte to its
`protocol_domains::ALL` entry:

| Domain (`protocol_domains`) | Owner function at `00583776df` | Fields, in order | State source at `H` |
| --- | --- | --- | --- |
| `ESCROW_CUSTODY` | `iroha_core` `isi/escrow.rs` `escrow_custody_account_id` | network ID, escrow ID hash, asset definition text | `asset_escrows` (`AssetEscrowRecord`, which stores `custody`). It holds every escrow: openings, partitions, orderbook locks, conditional escrows and contract-controlled locks |
| `VPN_LEASE_CUSTODY` | `isi/vpn.rs` `vpn_lease_custody_account_id` | network ID, lease ID, asset definition text | `vpn_leases` (`VpnLeaseRecordV1`, which stores `custody_account_id`, not the network) |
| `BOND_VAULT` | `iroha_data_model` `bond.rs` `bond_vault_account_id` | bond asset definition bytes; no network | `bonds` keys |
| `PROFILE_PROTOCOL_CUSTODY` | `iroha_config` `profile.rs` `protocol_custody_account` | profile ID text | None. Candidates: the 3 compiled `ProfileId`s |
| `PROFILE_KEYLESS_ROLE` | `profile.rs` `keyless_role_account` | profile ID text, role configuration key | None. Candidates: 3 profiles × the 7 `KeylessRole`s |
| `GAME_CUSTODY` | `isi/game.rs` `game_custody_account_v1` | network ID, session hash, asset definition text | `game_sessions` (`GameSessionRecordV1`, which stores the fields and `custody`) |
| `NFT_CUSTODY` | `isi/nft_custody.rs` `nft_custody_account_v1` | network ID, reservation ID, Norito purpose, Norito NFT ID | `nft_custody_records` (`NftCustodyRecordV1`, which stores the fields and `custody`) |
| `NATIVE_AMX_CUSTODY` | `sumeragi/amx/native.rs` `custody` | network ID | `sumeragi_amx_participant` (`canonical().custody`), installed only by a private data space root's signed genesis |
| `FX_CORRIDOR_ESCROW` | `iroha_data_model` `isi/settlement.rs` `fx_corridor_escrow_account_id_v1` | network ID, Norito `FxCorridorId`, Norito asset definition ID | Custom parameter `iroha:fx_corridor_policies`. A corridor's identity and owner never change, and no path removes a policy |
| `SCCP_ROUTE_ESCROW` | `iroha_data_model` `sccp/escrow.rs` `sccp_route_escrow_account_id_v1` | network ID, route ID, asset ID text | None. Candidates: the 3 routes of `SCCP_ROUTE_NETWORKS_V1` with asset `xor` |
| `LOCALNET_GAS_CUSTODY` | `iroha_deploy` `localnet/genesis.rs` `gas_account_id` and `sora_network.rs` `localnet_gas_account_id` | genesis public key text | None: State does not hold the genesis key (open item 14) |
| `LOCALNET_STREAM_TOKEN_RESERVE_CUSTODY`, `LOCALNET_STREAM_TOKEN_RESERVE_TREASURY` | `iroha_deploy` `localnet/service_authorities.rs` `reserve_accounts` | `norito::encode_canonical` of the reserve operations account | The SoraFS reserve policy (`ReserveAuthorityPolicyV1`: `operations_authority`, `custody_account`, `treasury_account`) under the `smart_contract_state` prefix `sorafs_reserve_`. Core stores these accounts and never derives them |
| `CONTRACT_SUBJECT` | `iroha_data_model` `smart_contract.rs` `ContractAddress::subject_id`, by hash-to-point; the domain is used only by the new ID | the contract address text (the UTF-8 bytes of the canonical Bech32m literal) for both: the old ID hashes it to a point, the new ID is its protocol commitment (section 6.10) | `contract_subject_bindings`, kept for every address ever activated (stores `subject`) |

- The network ID is State's `network_id`, which equals `AdoptionRecordV1.network`.
- The import reads the persisted tables. The indexes `bond_vaults`,
  `game_custody_by_account`, `nft_custody_by_nft`, `nft_custody_owner_refs` and
  `contract_subject_addresses` are `#[norito(skip)]` and rebuilt at load.
- No production path removes rows from `asset_escrows`, `vpn_leases`, `bonds`,
  `game_sessions`, `nft_custody_records` or `contract_subject_bindings`, so
  these tables name every account their owners derived.
- For a domain with no State source, the import computes every candidate and
  enters in `D` those whose old ID occurs in State.
- Test-only domains (`iroha:sorafs:test-reserve-custody:v1`,
  `iroha:sorafs:client-reserve-custody-test:v1`,
  `iroha:localnet:service-manifest-codec-test:v1`) have no `D` entry.

The new ID comes from the adoption release's owner function because these
owners recompute a derived account from stored fields and refuse on mismatch:

- `isi/escrow.rs` (orderbook locks and partitions);
- `isi/asset.rs` (escrow funding and partitions, game, VPN and FX corridor
  movements);
- `ivm/host/controlled_asset_locks.rs` (the contract subject);
- `sumeragi/amx/native.rs` `original`;
- `iroha_deploy` `localnet/service_authorities.rs` and
  `managed/provider_capacity.rs` (the reserve accounts).

After adoption these run on the adoption release, so the imported State passes
their checks only if `D` uses their function. The two forms differ where a
field is a Norito encoding (NFT custody, FX corridor escrow), where a field is
an account (the reserve accounts: `encode_canonical(R(operations))`, open item
14) and for contract subjects (the new domain). The reserve accounts' field
needs `R` of the operations account, the single-key or multisig step, which
reads no State, so the import computes it inline and derived accounts still
come first.

The import refuses adoption, and lists each case, when:

- an old ID's controller fails the validation of section 3.2;
- an owner cannot recover from State the derivation fields of an account it
  derived (open item 14);
- a row's stored derived account differs from the old ID derived from its
  fields;
- `R` is not injective over the IDs in State, meaning two old IDs map to one new
  ID. Once the first condition has refused every controller that fails
  validation, distinct old IDs have distinct preimages (headers `0x02` and
  `0x0A` map one-to-one to `0x04` and `0x0C` over the same remaining bytes), so
  only a BLAKE2b-384 collision, or a `D` entry whose old ID an owner enumerates
  with two different field sets, can cause this. The import keeps the check.

The table `T` lists:

- for every ID in the predecessor State, its old literal, new literal and class,
  and, for a derived account, its owner, domain and fields;
- for every value recomputed under section 9.3.4, its old and new digest;
- the free-form values of I12.

Its account rows are in the byte order of the new ID, as the import's reference
code emits them (`AdoptionRekey::account_table`), which also makes the
injectivity check. `T`'s serialization and digest are not fixed yet; they go
with open item 24, because the record that names the digest fixes its type.
Proposed (spec lane, for owner review): `T` is one canonical Norito value of a
versioned table type whose sections (accounts, recomputed digests, free-form
values) appear in that order, each sorted by its key, and its digest is
`H(<T domain> ‖ canonical bytes)` under a new domain, as
`AdoptionRecordV1`'s own identity is computed.

`T` is a pure function of the predecessor State at `H`, computed by the import's
own code. It is published with the adoption release: first for an announced
height below `H`, for review, then for `H`. Anyone can recompute it from a
node's store, using the archived predecessor release and the adoption release,
and the validators check it as described in section 9.3.1.

#### 9.3.3 What the import maps

Normative. "Typed" means that the predecessor schema decodes the value as
`AccountId` or as a type containing one: `AssetId`, instructions, event filters,
parameters and records. In today's code, 42 `WorldData` fields are typed with
`AccountId` and 6 with `AssetId`. Occurrences nested inside record types count
as well.

- **I1. Account rows and keyed tables.** These tables map their keys through
  `R` and are rebuilt in the new key order (section 7.2):
  - `world.accounts`;
  - every table keyed by an account or asset: assets and asset metadata,
    `tx_sequences`, `account_permissions`, role grants, `account_signing_keys`
    and their reservations, and custody and reference-count tables;
  - ownership indexes (domains, asset definitions, NFTs, RWAs, escrows, repo
    agreements), staking and validator tables, and citizenship and Parliament
    records.
- **I2. Asset IDs.** `AssetId { account, definition, scope }` maps its account.
  Asset definition IDs are not derived from accounts and keep their values;
  their owners map.
- **I3. Permissions and roles.** A permission payload is JSON whose structure
  the executor data model defines. The import decodes each payload with that
  type and maps its account and asset fields. A permission with no type in the
  executor data model refuses adoption. Role definitions and grants map the same
  way.
- **I4. Aliases and UAIDs.** These map their account values:
  - alias bindings and `account_aliases_by_account`;
  - the account scope directory;
  - SNS leases;
  - `uaid_accounts`.

  Alias names, SNS names and UAIDs keep their values.
- **I5. Triggers.** A trigger's authority, instruction executables and event
  filters map. A trigger whose executable is IVM bytecode follows I10.
- **I6. Multisig.** For every multisig ID, the policy decoded from the old ID
  becomes its controller record. The policy fields of the predecessor's
  `MultisigAccountState` and `MultisigSpec` must equal that policy, or adoption
  is refused. Those fields are then dropped (section 7.3). A policy whose
  canonical encoding exceeds `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` (section
  7.1) is not imported: adoption is refused, and the import lists every such
  account with its encoded length, an adoption blocker for the owner (open item
  45).

  Pending proposals carry. Their instructions and approver sets map, and their
  state keys, which hash account frames, are recomputed. Approvals are recorded
  by account, not as stored signatures, so nothing signed breaks.

  Multisig signatory role IDs embed the member's canonical I105 literal, or its
  hash when the literal is longer than 128 characters (`isi/multisig.rs`
  `multisig_role_for`). They are keys computed from account bytes, so the
  import recomputes them with that function, with the roles' grants.
- **I7. Rekey records.** Both IDs of each `AccountRekeyRecord`, and of its
  by-account index, map. The old ID's controller record (section 9.3.1, step 3)
  keeps its controller resolvable (section 6.10).
- **I8. Derived protocol accounts.** Every record that names a derived account
  maps it through `D`, so these accounts keep their balances under their
  protocol IDs:
  - escrow custody and VPN lease custody;
  - bond vaults;
  - profile custody and keyless-role accounts;
  - game, NFT and native AMX custody;
  - FX corridor escrow and SCCP route escrow;
  - deployment gas custody;
  - contract subjects.
- **I9. Parameters.** Chain parameters that name accounts map, for example the
  root fee policy's fee sink, its sponsor vault custody and its
  `successful_claim_fee_exempt_authorities`, and the staking and governance
  parameters. A parameter that names a derived account maps through `D`.
- **I10. Contracts and IVM bytecode.** Contract code, manifests and instances
  are not carried as executable, and neither is IVM bytecode held by triggers.
  Their ABI hash and pointer-ABI payloads change (`abi`, section 9.1), and
  contracts are redeployed after adoption. Contract state is not carried.

  Adoption is refused while any contract instance, or its protocol subject
  account, holds a balance or non-empty state, so nothing is stranded. Owners
  drain and export these before `H` (open item 19).

  A contract's state is its rows under `sc/<hex(H(contract address text))>/`
  (`ivm/host.rs` `durable_state_scope_prefix`) that are not native rows of
  I11. Validation-fee reward rows are native rows under a contract's prefix,
  `sc/<digest>/ValidationFeeRewards/<scope>/<leaf>`, where `<scope>` hashes
  the treasury and reward-pool accounts (`validation_fee_rewards.rs`
  `validation_fee_reward_state_key`). They follow I11, not I10.
- **I11. Native rows in `smart_contract_state`.** Native subsystems keep typed
  rows under their own path prefixes in this opaque table. Examples are oracle
  reference observations, multisig, the stream-token gateway, retail fees and
  asset-UID enrollments.
  - Each row is decoded with its owner's types and mapped.
  - Its path is re-derived wherever the path hashes account bytes.

  Telling native rows from contract rows needs a registry of native prefixes,
  which the code does not have (open item 15). The import refuses any row that
  is neither a registered native row nor contract state.
- **I12. Free-form values.** Metadata (the `Json` values on accounts, assets,
  definitions, domains, NFTs and triggers) and other untyped bytes are carried
  unchanged. The import never searches untyped data for account literals,
  because that would be a heuristic decoder. Instead, `T` lists every free-form
  JSON string that is exactly a valid retired literal, with its mapped ID. Owners
  then update those values with ordinary transactions after adoption. Some
  untyped values cannot wait for that, because execution decodes them as
  accounts and snapshot load checks them; open item 15 lists them.

#### 9.3.4 Signed and digested records

Re-keying changes the bytes under every signature or digest that covers an
account. The import keeps each such record verifiable, re-derives it, drains it
before `H`, or keeps it as predecessor evidence. Predecessor evidence is carried
re-keyed, and nothing after `H` verifies its signature. Where this record
proposes a separate storage definition for such evidence, no verifier reads that
definition, so no verifier gains a branch.

| Record (State) | Account bytes under a signature or digest | After re-keying | Import |
| --- | --- | --- | --- |
| Oracle observations: open windows (`oracle_observations`), history (`oracle_history`), retained reference observations (`smart_contract_state` oracle rows, `ValidationFeeRewardAllocation`) | `ObservationBody.provider_id` under the provider's signature; the oracle row keys hash the account text | Not verifiable. Every conversion attempt and allocation after `H` copies the retained reference observations of its binding's providers (`validation_fee_rewards.rs` `reference_observations`), and `FeeEvidenceWindowProofV1::verify` checks each copy's signature (`fee_evidence.rs` `verify_reference_observation`), so a re-keyed retained observation makes every window that holds such an attempt unprovable. A carried `provider_key` taken from the old single-key ID binds the new ID, but the signature still covers the old body | Drain the open windows: adoption waits until every window has aggregated (`isi/oracle.rs`). Retained allocations become predecessor evidence. Proposed: the retained reference observations (the `Oracle/` rows) are not carried; the import deletes them, and `reference_minimum` yields no minimum until providers resubmit. Until the owner authorizes that deletion, a checkpoint that holds such rows refuses the import (the Codex review of the Minamoto units, F8; coordinator default, 2026-12-12; the owner may overturn it); on main the data model's `store_verdict` lists them for deletion and proceeds. Window proofs are built from Kura's native-context archive (`query/native_receipts.rs`), and `fee_evidence_window_proof` reads every block from the opening checkpoint, so windows ending at or below `H` are proved only with the archived release, and a window that contains `H` by neither. Open item 16 |
| `AliasAttestation` | attester and record | Not in State | Nothing to import: `AliasStorage` (Core `alias/mod.rs`) is in memory, and only tests construct it. Alias bindings follow I4 |
| Musubi provider-bundle attestations (`musubi_provider_bundle_attestations`, immutable) | the signed binding's `completed_by`, `provider_owner` and `completion_signer` | Not verifiable. Snapshot load recomputes each record's digest (`iroha_data_model` `musubi/archive_validation.rs`), and its live phase (`state/deserialize_world_musubi_live.rs`) verifies the signatures of the attestations at non-retired locations, as the instruction (`isi/musubi.rs`, through `isi/musubi/attestation_records.rs`) and the query (`isi/musubi/query_execution.rs`) do | Cannot be drained: nothing removes the rows. Proposed: predecessor evidence in its own storage definition, with provider owners re-attesting under their new IDs. On Minamoto's build, rows need a provider owner, which only bootstrap configuration (`governance.sorafs_provider_owners`) or a provider-governance proposal sets, because `RegisterProviderOwner` is retired. Open item 16 |
| Musubi seed-ingress receipts (`musubi_archives`, `staging_receipt`) | `publisher`, `ingress_broker` | Verifiable as used | The signature is checked only at registration. Later checks are on shape and on `publisher == registered_by`, which still hold once both fields are re-keyed by `R`. Carried |
| Musubi namespace delegations | owner, delegate | Not in State | These are instruction arguments only |
| Stream-token gateway policies (`smart_contract_state`, gateway scope: policy record, head, mutation chain) | `operators`, `observers`; `instruction_digest` covers the authority | Verifiable after re-derivation | Re-keyed. The policy, record and chain digests are recomputed in order. `instruction_digest` values are kept, because nothing recomputes them. `T` publishes the new policy digests, and `iroha_deploy` (`managed/service_policies.rs`) and every client that pins `expected_policy_digest` re-pin |
| Private-settlement receipts (`private_settlement_receipts`, permanent) and staged bundles | the manifest's `sponsor`; `bundle_id` (the table key) hashes it; committee certificates sign it | Not verifiable. Snapshot load verifies every receipt and checks that the finalization references held by nullifiers, outputs and the recipient index name an existing receipt by `bundle_id` and `receipt_digest` (`private_settlement/global_state.rs` `validate_private_settlement_persisted_state_v1`) | Drain: adoption waits until `private_settlement_staged_locks` is empty. Finalized receipts are permanent, and predecessor evidence in a separate storage definition does not work: the references that load checks would no longer resolve. The recipient index's keys (`PrivacyRecipientIdV1`) and note commitments hold no account bytes. Open item 16 |
| KAGEMUSHA wallet (`kagemusha_wallet_ledger`; credentials held by wallets) | `kagemusha_wallet_account_digest_v1` (Norito `AccountId`) in issuer-signed credentials, ZK statements and ledger records | Not verifiable. Snapshot load recomputes each row's account digests and compares them with the signed bodies (`iroha_core` `kagemusha_wallet_v1/storage.rs` `validate_snapshot`, `validate_row`), as `ledger.rs` does | No production path removes ledger rows, so under today's load validation any row at `H` blocks adoption, whatever is drained. Outstanding offline value must be unloaded before `H` in any case, and issuers re-issue credentials for the new IDs. Open item 16 |
| VPN leases (`vpn_leases`, permanent) | the stored `VpnSignedQuoteV1` body's `client_account_id` and `operator_account_id` under the operator's signature; `lease_id` and `session_id` hash the client's ID (`derive_vpn_lease_id_v1`, `derive_vpn_session_id_v1`), and the custody account hashes the lease ID | Not verifiable. `put_vpn_lease` and snapshot load (`rebuild_vpn_lease_indexes`, called from `state/deserialize_world.rs`) re-check each lease's static quote and operator signature (`state/vpn_lease_validation.rs` `validate_vpn_lease_quote_projection`) | No production path removes rows, so under today's load validation any lease at `H` blocks adoption, whatever is drained. Open item 16 |
| Asset-UID enrollments, multisig state, retail fees (`smart_contract_state`) | keys from the account's text digest or `HashOf<AccountId>`; no signature | Verifiable after re-derivation | Re-keyed, and their keys re-derived (`state/asset_uid_enrollment.rs` `validate_persistence` rebuilds them from the stored account) |
| DA pin intents (`da_pin_intents_by_ticket`) | the `DaIngestAuthorizationV1` signing digest covers the owner | Not re-verified in State | Verified only when an intent enters a block (`da/mod.rs`). Carried re-keyed, with the stored signatures kept as predecessor evidence. Exported State no longer verifies them offline |
| FASTPQ balance keys and transfer digests | `transfer_balance_key(asset, account)` | Not in State | Per-block proofs in Kura's sidecar are predecessor history |
| Rows checked against transactions in pre-`H` blocks | final promotion authority rows compare a digest over the source transaction's authority (`query/final_promotion_authority/observation/reserved_source.rs`, `completed_source.rs`), as do the stream-token sources (`query/stream_token_gateway/observation/history.rs`, `query/stream_token_authority/historical_execution.rs`); provider admission re-reads the genesis block (`query/provider_admission/originals.rs`, `provider_admission.rs`) | Not verifiable: the foundation release does not decode predecessor blocks | Open item 17 |
| SCCP outbound records (`sccp_outbound_messages`) and the SCCP history (`sccp_block_leaves`, `sccp_block_commitments`, `sccp_history`, `sccp_history_leaves`) | `SccpOutboundMessageRecordV1.sender`: `sender_bytes` (`isi/sccp/outbound.rs`) puts its canonical account bytes into the transfer payload (`iroha_sccp` `v1/payload.rs`), whose hash reaches the message ID, the transfer leaf, the block commitment (`isi/sccp/commitment.rs`) and the `history_root` of signed certified results | Not verifiable: past certified results sign the history root | Refused unless the outbound and leaf tables are empty and the history is at its initial value. On Minamoto's build, `RegisterRoute` is refused (`parliament_binding_ballot_available` and `sccp_reconciliation_available` are `const false`) and an outbound message needs a route, so the tables are expected empty (open item 19) |
| Parliament anonymous-ballot records (`state/parliament_anonymous_tables.rs`) | `AssignmentId::derive_v1` hashes the member's `AccountId` (`governance/types.rs`); the roster root hashes the members, and the board record's `roster_root`, `body_instance_id` and `registration_mapping_digest` carry it (`anonymous_ballot/board_record.rs`); the credential's `auth` binds the member's account (`iroha_parliament_ballot_proof`) | Not verifiable. `auth` and the nullifier need the member's secret key, so the import cannot recompute them | Refused unless empty. Expected empty on Minamoto, which has no proposal and no citizen (open item 19) |
| Validation-fee policy registry (custom parameter `iroha:validation_fee_policy_registry_v1`, canonical JSON of `ValidationFeePolicyRegistryV1`) | each entry's `parliament_authorization.proposal_fingerprint` hashes `proposal_operator` and the policy, which names accounts (`iroha_data_model` `validation_fee.rs`) | Not verifiable. Snapshot load re-checks every fingerprint (`validation_fee.rs` `validate_persisted_policy_registry_governance_v1`) | The registry is typed and maps under I9, but its fingerprints and the Parliament records they bind stop matching. An entry needs an enacted Parliament proposal, so a chain with no proposal has no entry. The validation-fee reward rows are reported to need one too (unconfirmed). Open item 16 |
| Retail DAY identity attestations (`smart_contract_state`, `retail_daily_limit_state.rs`) | the issuer-signed body's `account_id`; the row key is derived from it | Not verifiable. Snapshot load verifies each attestation against its policy (`validate_persistence`) | Open item 16 |
| SoraFS orderbook orders (`sorafs_orderbook.rs`) | the owner-signed canonical order, which carries the owner's literal | Not verifiable. `read_order` verifies the stored signature and compares the signed literal with the record's owner | Proposed: drain; orders expire. Open item 16 |
| SoraFS repair certificate (`smart_contract_state` `sorafs/repair/certificate`) | four committee signatures over the repair plan, whose bootstrap payload names `compliance_operators` (`runtime/sorafs_repair.rs`, `sorafs/bootstrap.rs`) | Not verifiable | Open item 16 |
| Pending sealed transaction commitments (`smart_contract_state` `sealed_tx_commitment_`) | the stored payload's `authority`; the commitment hashes a sealed transaction that names its authority | Not revealable: the reveal is a transaction signed before adoption, which section 9.3.1 refuses | Proposed: drain; adoption waits until every pending commitment's `reveal_deadline_height` has passed. Open item 16 |
| Further records reported and not yet re-read: retail fee receipts (`intent_hash`), FI receipts (`uid_policy_hash`), SoraFS moderation commitments and PoP bindings, multisig terminal-execution and approval-outcome keys (`tx_call_hash`), fee-sponsor allocations, reward exposure archives and journals | reported to hash account bytes | Unconfirmed | Open item 16 |
| Faucet claim markers (`smart_contract_state` `faucet_claim_consumed_v1/<hex(H(domain ‖ Norito(authority) ‖ semantic hash))>`, domain `iroha.faucet.claim.consumed.key.v1\0`; `iroha_core` `tx.rs` `faucet_claim_consumption_marker`, the same in Minamoto's `00583776df`) | the row key hashes the authority's Norito bytes, and the value `FaucetClaimConsumptionRecordV1` carries `authority` | Verifiable after re-derivation. A row carried with its old key no longer matches its account, so the faucet claim it records could be made once more | Re-keyed: the value's `authority` maps through `R` and the key is re-derived from the re-keyed authority (I11), the coordinator's ruling (2026-12-12); two markers that re-derive to the same key make the import refuse. Dropping the rows instead, which lets each consumed faucet claim be replayed once, stays an owner option (open item 46) |
| Settlement receipts, Soracloud runtime receipts, citizenship records | no signature or digest over account bytes | Unaffected | Re-keyed |

Accumulators:

- The World root is recomputed as the imported-State root.
- Private-settlement note commitments and nullifier keys do not contain account
  bytes. The finalization references stored with nullifiers name receipts by
  `bundle_id` and `receipt_digest`, which do (see the table).
- KAGEMUSHA circuit shapes stay unchanged; their statements bind the new
  account digests (section 6.5).

#### 9.3.5 SORA 2 burn claims

**How claims work today** (repository evidence; the sibling checkouts were read
only):

- **The burn.** On SORA 2, Polkaswap's burn page submits `utility.batchAll` with
  an XOR `assets.burn` and a `system.remark` whose text is
  `{"type":"soraNexusXorClaim","version":1,"recipient":"<I105 literal>"}`.
  Sources: `polkaswap-exchange-web` `src/utils/soraNexusAccount.ts` and
  `src/components/pages/Burn/BurnDialog.vue`; `polkaswap-indexer`
  `src/worker/chain.ts`.
  - From SORA 2 block 25,867,650, each burned XOR reserves one Minamoto XOR.
  - The page's validator, `normalizeSoraNexusAccountId`, accepts only
    retired-layout single-key and multisig literals. It rejects every
    commitment-form literal: in a single-key ID it reads the curve byte as a
    controller tag and refuses every value except `0x00` and `0x02`, and it
    reads `0x02` (ML-DSA-65's curve) as the extended tag and refuses it on the
    length check (vector RL9); in a multisig ID the second byte is `0x00`, not
    `0x01`; and the protocol class is refused.
  - It reads only the extension bit and the class of the header, validates no
    key, and skips the multisig policy version and checks no policy rule (it
    accepts a policy with no members). It accepts the curves `0x01`, `0x02`,
    `0x04` and `0x0A` to `0x0F`, so it refuses BLS (`0x03`, `0x05`),
    ML-DSA-87 (`0x10`) and AIGIS-sig2-SM3 (`0x11`) recipients. Remarks
    written outside the page can carry those recipients, and `R` maps them
    (vectors R8, R9, R20, R25 and R28).
  - The indexer's version 1 parser takes the recipient string without
    validating it.
- **The claim.** On Minamoto, an authority listed in the root fee policy's
  `successful_claim_fee_exempt_authorities` submits one `Mint` of the network
  XOR to the recipient, with transaction metadata `sora_v2_claim_tx_hash` and
  `sora_nexus_claim_recipient`. Execution exempts it from fees when the mint's
  destination equals the parsed recipient (`crates/iroha_core/src/executor.rs`,
  `successful_claim_fee_exempt_instructions`).
  - `metadata_string` requires each value to be a JSON string and trims it
    with Rust's whitespace set (`str::trim`). The hash is 64 hex digits of
    either case after an optional lowercase `0x` (`is_sora_v2_tx_hash_literal`),
    so one SORA 2 transaction has several accepted spellings.
  - The recipient is an I105 literal or an account alias resolved at block time
    (`parse_account_id_literal`, through `block.rs`
    `parse_account_literal_with_world` and `resolve_active_account_alias`).
  - A claim names only the SORA 2 transaction hash, not a burn within it.
  - Minamoto's build (`00583776df`, open item 19) reads claims with the same
    functions as this tree.
  - The claim application signs claims, not the recipient.
  - The repository's Nexus genesis template lists no exempt authority
    (`configs/soranexus/nexus/genesis.template.json`). Minamoto's live list is
    not readable through its public routes (open item 19).
- **What is not on chain.** The chain does not verify the SORA 2 burn, its
  amount or its remark, and it does not refuse a second claim of the same SORA 2
  transaction. Consumed burns are therefore recorded only as claim transactions
  in Minamoto's block history and in whatever store the claim application keeps.
- **The claim application's source was not found.** The application
  (`https://minamoto.sora.org/claim`) is not in this repository or in the sibling
  SORA, Polkaswap and Iroha checkouts searched. Open item 13.

**Plan of record:**

1. **Version 1 remarks.** Every version 1 recipient is a retired literal, and
   `R` maps it, so the same keys control the new ID.
   - The claim path resolves a version 1 remark with a parser of that remark
     format. The parser is selected by the remark's explicit `version` and used
     for nothing else. It decodes the literal as `account_structure.md` §2.3
     defines it, validates the controller and applies `R`.
   - These are listed for manual review and not paid automatically:
     - a recipient in `D`, which is a derived account and maps to a protocol ID
       that nobody can spend from;
     - a remark the parser refuses. The page lets through a non-canonical
       header, an invalid key and a multisig policy that breaks section 3.2.
       An unassigned curve, a malformed literal and a commitment-form literal
       are possible only in remarks written outside the page;
     - a version 1 literal longer than 65,536 I105 symbols after its chain
       sentinel, or than 65,542 in all, as a resource refusal
       (`resource_limit`) before any symbol is decoded, because the retired
       decoder's work grows with the square of a literal's length. The bound
       admits about 53 KiB of ID bytes, a policy of about twenty ML-DSA-87
       members;
     - a multisig recipient whose policy's canonical encoding exceeds
       `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` (section 7.1, open item 45): from
       series step 4 its ID cannot be registered, so it is never paid. Its
       literal is longer than the bound above, so that bound already sends it
       to review;
     - a SORA 2 transaction with several burns, because a claim names only the
       transaction hash.
   - A claim request whose SORA 2 transaction holds no burn is refused
     (`ClaimRefusal::NoBurn`), neither paid nor reviewed.
   - The literal bound, the review of an oversize multisig recipient and the
     refusal of a request with no burn are the coordinator's rulings
     (2026-12-12, open item 20). Unit `minamoto-claim-properties` adds the
     bound, in the data model's claim path and in
     `scripts/sora2_claim_recipient_table.py`, and the refusal; on main neither
     path bounds a literal with a named sentinel. `decide_claim` takes the
     burn count and recipient from its caller and can pay a zero-count request
     if the hash is unconsumed and the recipient resolves. Unit A
     (`minamoto-claim-properties`) must address the first review's F1 to F5
     and F9 (coordinator default of 2026-12-12, which the owner may overturn).

     - F1: `decide_claims` derives the burn count, the recipient and the amount
       from the verified burns, indexed by normalized hash, and from the
       consumed set;
     - F2: a burn before SORA 2 block 25,867,650, where the one-for-one
       reservation starts, is not paid automatically until its eligibility and
       amount are established;
     - F3: the Python table publishes no payable version 1 row without the
       complete derived-account set `D`;
     - F4: a claim applied after the checkpoint, or a discrepancy with the claim
       application's store that is not yet resolved, makes the row ineligible
       for payment, and the historical consumed flag is kept;
     - F5: reconciliation reads the mint's destination, as the Rust path does,
       and amounts are written from exact digits, independently of decimal
       context;
     - F9: the Rust path, the Python mirror and the import agree on every
       literal through one shared vector file.
   - **Second review of unit A.** F1 for well-formed history and F2 are closed.
     All remaining findings are required in `minamoto-claim-properties`, with
     a third review before landing (coordinator default of 2026-12-12, which
     the owner may overturn).

     - Require evidence that `D` matches the complete inventory at `H` before
       marking a version 1 row payable (F3). For reconciliation decode mint
       destinations in the predecessor layout through `H` and the adopted
       layout thereafter (F4). Keep the comparison ID even on a row held for
       review, so a wrong destination is reported (F5). The Python resolver
       itself must refuse unknown remark versions (F9).
     - Require typed transaction hashes in verified SORA 2 burn history or
       withhold decisions until unreadable burn records are reconciled. Two
       spellings of one hash must never hide a second burn.
       Reject duplicate JSON evidence keys, so a second `claimed` field
       cannot erase a hold.
     - Both `decide_claims` and Python's `claim_refusal` require current
       payment exclusions. Preserve the consumed set at `H` as history and
       also exclude later payments and unresolved store holds. Only eligible
       requests reserve a burn within a batch. A wrong recipient cannot block
       a correct request in either order, repeated missing burns still give
       `NoBurn`, and at most one request can pay a given burn. The external
       reservation of section 9.3.1 still applies across calls.
     - Preserve the exact source amount. Payment requires a nonnegative
       `XorQuantity` representable at nine decimal places. Python checks the
       range after stripping leading zeros, independently of the interpreter's
       integer digit limit. Document its narrower syntax (ASCII digits with
       an optional fraction, no sign or exponent, at most 1,024 characters)
       and correct the unit message's baseline claims about `NoBurn` and the
       bound for named sentinels.
     - Python uses a set for consumed lookups, bounds JSON nesting and sends
       an excessively nested remark to review. Python checks lengths before
       copying numeric-sentinel suffixes. Both Rust and Python check version 1
       length before whitespace.
     - Pin row identities, exact amounts and eligibility independently of the
       Python generator. A resolved destination alone cannot establish
       eligibility. Order rows sharing a hash by burn index in both languages.
       The zero-burn test varies the request itself.
   - A multisig recipient without a controller record is first registered with
     its policy (permissionless, section 7.3). This needs its own transaction,
     because the claim exemption covers exactly one mint.
2. **Version 2 remarks.** The format is
   `{"type":"soraNexusXorClaim","version":2,"recipient":"<commitment-form I105 literal>"}`.
   The recipient is single-key or multisig only, and section 2's parser reads it
   with Minamoto's chain discriminant (`sora`, 753).
   Version 2 differs from version 1 only in the recipient's layout. Listed for
   manual review, not paid automatically: a literal section 2's parser refuses;
   a literal that parses but is not the canonical spelling the parser's own
   encoder writes (a defensive check: section 2.4 admits one spelling); a
   protocol ID; and a single-key ID whose curve is unassigned, which implicit
   receive would refuse (section 7.3).
   - In either version, a recipient with surrounding whitespace goes to manual
     review. The burn page never writes one, and the claim path's own trimming
     of transaction metadata (`str::trim`) does not apply to a remark.
3. **Consumed burns carry over.** Claims committed at or below `H` are in
   predecessor history, which the import does not read.
   - Before adoption, the claim application stops submitting claims at an
     announced Minamoto height below `H`.
   - The consumed set is every applied claim transaction at or below `H` with
     `sora_v2_claim_tx_hash` metadata, with its SORA 2 hash, recipient and
     amount; rejected claim transactions are listed separately (open item 20
     asks whether that conservative reading stands). It is extracted from the
     certified blocks with the archived predecessor release and published with
     `T`. It is keyed by the normalized hash: trimmed, without `0x`, 64
     lowercase hex digits, read as the executor reads it (`metadata_string`,
     then `is_sora_v2_tx_hash_literal`). Its recipient is the mint's
     destination account, not the metadata string. Claims whose metadata
     recipient is an alias are listed as well, for resolution against State at
     `H` (open item 20).
   - An applied claim whose hash value the executor does not accept (for
     example an uppercase `0X` prefix) names no burn the set can key; the
     executor did not treat it as a claim, so it paid fees. It is listed for
     reconciliation with the claim application's store, never dropped
     (`ConsumedBurns::unreadable_claims`).
   - The consumed set is reconciled with the claim application's own store, and
     any SORA 2 hash claimed twice is listed.
   - After adoption, the claim application refuses any hash in that set or
     claimed after `H`.
   - An unclaimed burn retains its claim after `H`, subject to eligibility,
     reconciliation and the current payment exclusions in plan step 1.
4. **Recipient table.** The remarks are public and finite. The table of every
   version 1 remark is produced from SORA 2's and Minamoto's histories and
   checked before adoption, like `T`. Each entry gives:
   - the SORA 2 hash, block and amount;
   - the old recipient;
   - the new recipient or the reason for review;
   - whether the burn is consumed.
5. **Polkaswap.** Before adoption, Polkaswap ships the following, tested against
   section 10's vectors:
   - a commitment-form validator in `soraNexusAccount.ts`: header `0x04` with a
     curve of section 3.2, or header `0x0C`; 50 bytes; protocol class refused;
   - creation and parsing of version 2 remarks;
   - version 2 in the indexer's `parseSoraNexusRecipient`.

   From adoption, the page writes version 2 for a commitment-form literal. For
   a retired literal it keeps writing version 1 until an announced SORA 2
   height, the version 1 issuance end. After that height it refuses retired
   literals and points to the address lookup. Between adoption and that height
   the page writes both versions, and the claim path accepts both from adoption
   on. A version 2 burn made before adoption becomes claimable at adoption.
6. **Ending the parser.** At the version 1 issuance end, after SORA 2
   finality, the recipient table is frozen with every version 1 remark up to
   that height.
   - Claims of those burns then resolve by lookup in the frozen table, a
     published data artifact.
   - The version 1 parser is deleted, and those burns stay claimable without it.
   - A version 1 remark made after the issuance end is possible only outside the
     page. It goes to manual review (open item 20).
7. **Users.** Every published `sora…` address of a Minamoto account changes. A
   user can learn the new one in three ways:
   - from an updated wallet, which computes it from the keys it holds
     (`AccountId::new`, `AccountId::new_multisig`);
   - from the published `T`, which Polkaswap's burn page, the claim application
     and explorers can show as old address to new;
   - from an alias, which keeps resolving.

   After adoption, no Minamoto node, Torii route or SDK accepts a retired
   literal (`ERR_INVALID_NORM_VERSION`), so the lookup is static published data.
   Exchanges and services re-publish their deposit addresses and QR codes, and
   holders of pre-signed transactions sign them again.

#### 9.3.6 Policy fit

- The flip deletes the data model's retired-layout decoder, its adoption module
  (`account/adoption_rekey.rs` with `sora2_claim`, its `remark_v1` parser, and
  `stores`) and `tests/account_rekey_vectors.rs`, and in the same commit moves
  that code into the adoption import crate (open item 38). The Minamoto lane has
  drafted that crate as `iroha_adoption_import`
  (`crates/iroha_adoption_import`); it lands in the flip commit, as the move,
  and never before. The move keeps the tested re-keying and claim code in the
  repository from the flip to Minamoto's adoption, and only one Rust
  implementation exists at any time: the review of the lane's drafts found the
  crate and the data model already disagreeing on numeric sentinels (F10;
  coordinator default, 2026-12-12; the owner may overturn it). The crate's draft
  for the flip must also contain the review's F6 to F8: the import builds the
  complete validated account table before it rebuilds any store, refuses
  collisions across stores and maps nested account fields; it refuses adoption
  for an existing account whose policy exceeds 262,144 encoded bytes, as section
  9.3.3 I6 requires, with a test on an actual oversized policy; and it refuses a
  checkpoint that holds retained `Oracle/` rows until the owner authorizes their
  deletion (section 9.3.4, open item 16).
- The crate is self-contained. It carries its own decoder of retired-layout
  bytes, under `predecessor_…` names; the claim path; and the re-keying vectors
  test against `fixtures/account/rekey_vectors.json`
  (`scripts/account_rekey_vectors.py`), generated before the cutover. The
  retired-name pattern `COMPATIBILITY_NAME` of
  `scripts/check_first_release_history.py` does not match the `predecessor_…`
  names. No node, Torii route, SDK or other workspace crate depends on it. That
  decoder, the import's old derivation functions (for example `protocol_key.rs`
  and the contract-subject hash-to-point) and the predecessor types exist only
  in that crate and the adoption release built with it. They are deleted after
  adoption, as `AGENTS.md` requires of every bridge or import used up to and
  including adoption.
- The version 1 remark parser decodes the retired layout after adoption. The
  rule against fallback decoders (`first_release_history_cutover.md`,
  "Deliberately incompatible change", rule 1, and `AGENTS.md`) is why it is
  fenced in:
  - it is selected by the remark's explicit version, never by inspecting bytes;
  - it reads a SORA 2 record, not a Minamoto address;
  - no node, Torii route or SDK resolves a retired literal through it, so it is
    neither an alias nor a fallback;
  - it lives in the claim path, outside the node, and only until the version 1
    issuance end (plan step 6). The frozen table then replaces it.

  If the claim path ever moves into this repository, the parser is one module
  named for the remark version and called only by the claim path. It carries a
  deletion `TODO:` tied to step 6.
- Until the flip the parser's only Rust home is the data model, next to the
  retired-layout decoder it needs: `account/adoption_rekey/sora2_claim/remark_v1.rs`,
  private to the claim module, which is the claim path's reference
  implementation over the data model's codecs. No node, Torii route or SDK calls
  it, and `scripts/sora2_claim_recipient_table.py` mirrors it. At the flip it
  moves with the retired decoder into the adoption import crate (first bullet).
  Keeping a retired-layout decoder in this repository after adoption needs the
  owner to amend `AGENTS.md`, whose first-release rule removes retired layouts
  and fallback decoders. The claim path needs the parser until the version 1
  issuance end (section 9.3.5, plan step 6), so after adoption it lives in the
  claim tool outside this repository unless the owner amends `AGENTS.md`.
- The frozen table maps literals that appear in SORA 2 records. It is not an
  account alias, and no Minamoto component reads it.

### 9.4 Landing order

Every commit compiles, and its logic tests pass, except the SDK suites that
need a native bridge built from the commit, which run from series step 6
(native bridge, below). The pinned-byte fixtures and goldens of section 9.1
cannot pass throughout: the transaction frame changes at series step 1, when
the witness field is added, and again at the flip, and they regenerate once, in
phase 4. Each is expected to fail from the series step that changes its layout
(section 9.1 lists the transaction and query frames) until regeneration, and no
series commit is deployable. One exception: the carriers of the ABI hash
regenerate in series step 5 (below), because two of them are runtime inputs.
The cutover lands in four phases.

1. **Preparation.** Additive changes, each deployable to Taira's current chain:
   - consumers move off the APIs that section 4 deletes wherever the
     replacement needs nothing the series adds. This includes every caller of
     `build_with_signature(signature)`, `try_sign_multisig(signers)` and
     `sign_multisig(signers)` that can use `try_build_with_signature`,
     `try_sign_multisig_with_policy` or `sign_multisig_with_policy`, which
     exist today. A remaining caller moves in the series commit that adds what
     it needs, for example `try_build_with_multisig_signatures` (series step
     1);
   - `AuthorityWitness`, `AuthorityWitnessPolicy` and
     `AuthorityWitnessMember` gain their Norito codec, schema and JSON form
     (section 5.2), and `AuthorityWitnessRef::check_structure` gives step W3
     (section 5.3). `AuthorityWitnessRef` is a borrowed view with no codec of
     its own. The section 6.2 object fields arrive with their objects in
     phase 2, step 3;
   - the Core fee sites bill `fee_metered_bytes` (section 5.8);
   - Torii accepts an optional `X-Iroha-Public-Key` (section 6.3): canonical
     HTTP auth already ignores it, and the MCP target-header list names it.
     Clients and SDK transports outside a browser may send it from this
     phase; a browser transport sends it only once Taira's CORS allow-lists
     name it and are deployed (section 9.2);
   - `CurveId::admit_public_key` admits a key without building an account
     (section 6.7, key admission), and the JavaScript host's
     `accountPublicKeyAdmit` export over it landed in `c02ed690ee`;
   - in each SDK one module owns account ID encoding and every read out of an
     ID, and the two reference-provider checks that would invert move to its
     class accessor (section 6.7, preparation in the SDKs).
2. **Cutover series.** A declared series of compiling commits carries and
   checks every witness while the ID still embeds the controller. The binding
   helpers (`account/signer_binding.rs` `bind_signer_key`, `bind_signer_witness`
   and `bind_signer_policy`; `account/witness.rs` `binds`;
   `AccountId::is_bound_to`) compare a witness with the embedded controller
   until the flip and with the commitment after it, so every check in the
   series is enforced before the flip. In order:
   1. the transaction witness and the admission order (sections 5.2 to 5.4;
      the fee basis gains its witness term at the flip, section 5.8),
      followed, before step 2, by unit 1b, which moves the remaining
      preparation behind L and A (below);
   2. the query and sealed-commitment witnesses (sections 5.5 and 5.6);
   3. the object witnesses of section 6.2 and the KAGEMUSHA account key of
      section 6.5 (its objects and the originals digest), with the native inputs
      they need (the five KAGEMUSHA exports, renamed; the JavaScript host's
      faucet key input; and the Python onboarding receipt mirror) and the SDK
      parts that read or write those objects: every SDK parser of the onboarding
      receipt and the Python faucet path, the JavaScript contract deployment
      manifest (`smartContractDeployment.js`,
      `smartContractDeploymentSubmit.js`) and faucet advertisement
      (`accountFaucet.js`), and the SDK Musubi codecs (sections 6.2 and 6.7);
   4. the controller record, with registration, rekey, the multisig single
      source and the stored-policy bound with its `max_tx_bytes` floor
      (sections 7.1 and 7.3, open item 45);
   5. the IVM ABI change (section 6.6);
   6. the Torii header requirement and the controller reads (the
      `FindAccountController` query, account inspection's `controller` object
      and the same object on every account read, section 7.1), with Connect
      (section 6.4), the native bridge ABI's one move to 34
      (`PRIVACY_BRIDGE_ABI_VERSION_V1`, from which the bridge constant derives),
      the C and JNI key-admission exports (the JavaScript host's landed in
      preparation, `c02ed690ee`) and the SDKs, including their hand codecs of
      `SignedTransaction` and C#'s of `SignedQuery` (sections 6.3 and 6.7).

   Series step 1 is one commit, `bab0e101d3`. It spans the data model (the
   carried witness and `SignedTransaction::verify_signature`), Core's steps W1
   to W4 on every admission path of section 5.3, and the consumers that the
   changed types break at compile time. It cannot be split. Once the
   transaction carries a witness, an admission path that uses the witness
   without the binding check verifies the signature under a key the sender
   chose, so the sender could name any authority. The single-Ed25519 fast paths
   (`has_single_ed25519_signature`, `parsed_single_ed25519_key`), for example,
   verify without calling `verify_signature`. Each takes its key from the
   checked accessor of section 4 (section 5.3, checked accessor on every fast
   path).

   Unit 1b is its own commit after series step 1 and before step 2; a
   local-refusal unit may land between step 1 and it (the coordinator's
   provisional ruling, open item 32). It moves the work that precedes L at
   the base commit behind L and A on every ingress:
   - D1: preparation splits into framing with the counting length, which L
     needs, and identities (envelope, intent and payload hashes, the entrypoint
     frame, metadata JSON depths), computed lazily. One owner type per candidate
     holds the candidate and its prepared metadata, so S reads the message, and
     L the length, of the candidate that owns them. A proof that the
     pre-signature checks ran is bound to the candidate it was produced for.
     Identities, depths and Ed25519 equation receipts are readable only through
     the owner, so no proof unlocks another candidate's metadata. The
     block-input proof borrows the inputs it gated, and the genesis proof exists
     only on the genesis-authority path;
   - D2: block validation runs the per-input gate (the envelope checks, L, W1 to
     W4, the bundle checks and A) over every external input immediately before
     the first operation that reads any input's identity, metadata depths or
     evidence. Every check that reads no input keeps its position, and no
     outcome flips between acceptance and rejection. A rejection before unit 1b
     becomes a deferral in three cases only. Each requires a fault in the block
     and a local deferral (ruling 13, coordinator default of 2026-12-12, which
     the owner may overturn).

     - (a) The input's held refusal is itself a local deferral and the same
       input has an alignment, history or duplicate fault. Before unit 1b the
       node rejects the block or, for a length the caller's Norito budget
       cannot count, panics at the alignment hash.
     - (b) The refused input has its own alignment fault and a later check
       that reads no input defers.
     - (c) Above height 2, an input is refused, the header's Merkle root
       differs from the root of the block's inputs, and a later check defers
       before that input's admission (the parent-service QC or its signers,
       lane expansion or a validation check). Before unit 1b the driver's
       parent-service comparison rejects the foreign root first. It needs the
       refused input's hash, so unit 1b gates first and the block defers.

     The unit 1b review must check all three cases. Once the local cause
     clears, each block must be rejected and none may be accepted. Otherwise
     the only observable change is the reason a block reports when a refused
     input coexists with a fault that a check reading inputs finds. Under an
     active Norito decode-limit or encode-work scope, the gate's L measurement
     and the metadata depth parse run on the caller's thread under its budget,
     so B2's inherited decode allowance applies to the parse.
   - D3: gossip keeps byte-identical frame deduplication first and moves the
     entrypoint known-status and intent lookups after the gate. Every entrypoint
     kind (external, sealed commitment, sealed reveal, anonymous ballot) passes
     at least L before any hash, and a sealed reveal's inner signed transaction
     passes its gate before its identity is derived. One change is accepted: a
     re-gossiped transaction that this node already holds or committed, and that
     the gate now refuses (it expired, or the limits or policy changed), is no
     longer skipped as known; ordinary admission refuses and logs it, and a
     local deferral there retains the gossip job;
   - D4: Torii decode returns framing only, and unit 1b carries two Torii edits:
     the ingress handler (`lib.rs`) compares the decoded transaction with the
     submitted one by value over the whole envelope (payload, signature, bundle
     and witness), before acceptance and after it, and hashes the submission
     nowhere, taking every hash it reports from the accepted transaction. This
     is stricter than the intent-hash comparison it replaces, which a change
     outside the payload passed. `tests/transaction_crypto_decode.rs` takes the
     hash from the accepted transaction;
   - the evidence lookup: since step 1 an evidence-cache hit
     (`tx/signature_evidence.rs` `get_single`, called from block preparation)
     serializes the whole envelope and hashes its canonical identities before
     L, because the comparison of those digests is what binds a record to the
     candidate (section 5.3, cached evidence). Unit 1b keeps the comparison and
     measures the candidate's L, a count only, before that derivation.

   Under D2 a block with a refused input and a fault that a check reading inputs
   finds (for example `DuplicateTransactions`) reports the input's refusal (for
   example the limit error) where it reported the block-level one. Outside the
   three cases in D2 the block is refused either way, and every honest node
   reports the same error. Regression evidence: per-ingress counters (Torii
   decode, shared and queue preparation, gossip, block) of identity hashes,
   metadata depth parses and evidence lookups, each zero for an envelope one
   byte over governed L and for a correctly bound input with a policy-denied
   algorithm. Each zero has a positive control on the same path, where the same
   input within L and the policy counts at least one, and the counters see raw
   hash calls on the input (`SignedTransaction::hash`, `hash_as_entrypoint`, an
   entrypoint hash), not only the derivation helpers' sites, so a direct hash
   added before L fails them. Further evidence: the real Torii single submission
   handler, in the follow-up unit `1b-torii-handler-work`, which lands after
   unit 1b and before step 2; warm and cold evidence; blocks with two faults,
   each reporting the first error D2 chooses; and blocks that pair a refused or
   locally deferring input with each fault that a check reading no input finds,
   each keeping the outcome, rejection or deferral, that it had before unit 1b,
   except the three cases in D2.

   `1b-torii-handler-work` also brings `POST /v1/assets/transfer` under section
   5.3 with its one exception (open item 40). For an input that the envelope
   checks refuse for its time window alone and that passes L, W1 to W4, bundle
   presence and A, Core returns a proof bound to that input (D1) that permits
   the exact-replay lookup only. It never admits the transaction, never reads or
   writes the signature-evidence cache, and never lets the route skip S. That
   proof is its own Core unit, `1b-replay-proof`, which lands directly after
   unit 1b and before `1b-torii-handler-work` (the coordinator, 2026-12-11).

   The units that make local refusals defer (B1 to B16 and A8, section 11,
   decided during implementation on 2026-12-11 and 2026-12-12) are each their
   own commit and may land as soon as each compiles after step 1, in the order
   their dependencies (below) allow, before or after unit 1b. None of them
   changes a witness rule. Landed since step 1: the crypto allocation unit B1
   (`17603744fb`); the test repairs `23d1676eed`, `ef3dfb8075`, `8a37a888a1`,
   `87a9f99668`, `0b94af1905` and `17ab820444`; the JavaScript host's
   `accountPublicKeyAdmit` export (`c02ed690ee`, section 6.7); Minamoto's claim
   recipient table (`add50b9816`: `sora2_claim::recipient_table` and
   `adoption_rekey::commitment_of_controller`, sections 9.3.5 and 9.3.6); the
   carried-witness transaction builder (`eb2868d512`,
   `TransactionBuilder::try_build_with_carried_witness`, which binds the witness
   as steps W1 to W4 and the bundle checks of sections 5.3 and 5.4 do); the
   single owner of the fee basis (`a85641095e`, section 5.8); the SoraFS
   forwarders' local-refusal unit B6 (`31c9ed637b`); the test repair
   `020a705115`; unit B7 (`c819f34aed`), which documents the deferred-admission
   503 on the twelve operations that admit transactions; the OpenAPI manifest
   refresh `51f0ae129e`, generated at `c810a3e1d5`, whose OpenAPI inputs equal
   B7's; the identity probe `7fd378d759`, a test-only count of
   `SignedTransaction` identity work, with its census classification
   `75dd787437` and its dependency budget refresh `3feaabf418`; the clippy
   cleanup below Core `770e781400` and the JavaScript host's default-algorithm
   fix `36ed9c53f6`, neither of which changes behaviour; `3dc591ce9b`, which
   restores the code-point order of the Swift bridge retention table; the
   encode-refusal unit B5 (`152f4721a9`); the test repair `14f8695cbc`, which
   runs the SoraFS attestation journal tests on paused Tokio time; `14b2cfbf3f`,
   which gives the native bridge's ABI artifacts and checks version-free names,
   so that step 6's ABI move changes only numbers; and the test-only storage
   layout printer `2dad89d8a1` (open item 44). The owner's merge `561cb12646`
   and `5e19589ef1` also wrote the step 1 types into `schema.json` and
   regenerated the prepared-transaction fixture with the step 1 wire (section
   9.1). Two changes prepare the four-validator QR proof below. Unit
   `net-qr-roundtrip-http-refusal` (`5282628538`) reports a route refusal
   with its HTTP status and body. Unit `net-qr-proof-evidence` (`99997db82e`)
   checks key algorithms before registration and records each peer’s
   transaction status and balances.

   The following preparation units land separately (rulings 24 to 26, each a
   coordinator default of 2026-12-12 that the owner may overturn).

   - (24) `prep-kotlin-jni-generic-long-names` (P0, scripts only) passed on
     main alone and landed as `0ebc906a0e` before step 2. For methods exported
     only under their JNI long names, `scripts/check_kotlin_jni.py` derives
     those names from the compiled descriptors. This covers step 2's renamed
     query method and step 3's KAGEMUSHA methods (section 6.7, item 42).
   - (25) `fix-mobile-sdk-artifacts-check-test` repairs the existing failure
     in `scripts/check_mobile_sdk_artifacts_test.sh`. Commit `64c916d716`
     split Android and Apple export checks while the test still expected
     `check_binary_symbols`. The repair tests the Android checker with
     synthetic symbol lists. It stays scripts only, with no native build,
     download or decision from another workstream. If that scope proves
     insufficient, include the cause and originating commit in the hand-back
     for the final report.
   - (26) `prep-openapi-cargo-lock-repin` lands before step 4 so the OpenAPI
     manifest refresh after step 4 can verify its input (section 7.3).
     Regenerate the byte count and SHA-256 in
     `release/openapi-cargo-lock-v1.txt` from the committed `Cargo.lock`.
     The pin expects 281,535 bytes against 281,679 at `0ebc906a0e`. Name the
     commits that moved the lock without updating the pin in the unit's
     message. Make the pin check the unit’s `.cmd` or landing gate. Repeat
     the re-pin and check if the lock moves before landing. Stop for a
     decision if a download is needed.

   Still to land before step 2: unit 1b, `1b-replay-proof` and
   `1b-torii-handler-work`, in that order; and the local-refusal units B2, B3,
   B4, B8, B9, B10, B13, B15 and A8. Their dependencies: B10 before B8; B15
   after B8 and before B13; B9 after B3 (and after B5, which is on main). Unit
   1b lands after B3, on whose block validation it is cut (coordinator default,
   2026-12-12; the owner may overturn it). Lane ivm's units and series step 5
   land in the order B10, B8, B15, B13, step 5, B16. Four local-refusal units
   gate network qualification but not step 2 (section 11): B11 and B12, after
   B9; B14, after `1b-torii-handler-work`; and B16, after B13 and step 5. Step 2
   and B5 both edit `transaction/signed.rs`, so step 2 is prepared on top of B5,
   which is now on main.

   B3's Core consumer covers DA as well (independent review of series step 3's
   objects, DA1 and DA2, both required before B3 lands). DA1: Core's DA checks
   (`da/mod.rs` pin-intent and pin-scope validation, `da/proposal_queue.rs`
   `matches`) map a missing verifier
   (`iroha_crypto::Error::UnsupportedImplementation`) in block validation to the
   crypto deferral (`AcceptTransactionFail::CryptoImplementationUnavailable`,
   which becomes a `BlockValidationError`), never to
   `InvalidAuthorizationSignatures`, `UnauthorizedOwner` or
   `InvalidPinScopeSignatures`; the proposal queue keeps "unpaired" apart from
   "cannot verify"; and State apply and World preparation
   (`sanitize_pin_intents_with_lane_check`) never drop a committed intent for a
   missing implementation. DA2: `validate_pin_intent_authorizations`, after the
   tuple, scope, network and payload checks, resolves the owner rule
   (registration; the record for a multisig owner) and checks it on the signer
   keys alone. Both the authorization and pin-scope sets must pass before any
   signature work. Each needs distinct signer keys. A single-key owner needs
   exactly one witness passing `bind_signer_key`. For a multisig owner every
   signer must be a member and their weight must reach the threshold. A
   protocol owner is refused. Core then verifies each set once per validation
   (section 11, B3 second review). Today it verifies both sets twice and binds
   last, so a non-binding witness would be deferred on a node without
   the verifier and refused with `UnauthorizedOwner` on another; a regression
   signs with a non-binding key and an invalid signature and expects
   `UnauthorizedOwner`.

   What apply does on a missing implementation after validation passed: dropping
   the intent would make this node's State differ from the others', the
   divergence the sealed-reveal reader's accepted limit avoids by stopping the
   node (section 11). Ruling (i) (the coordinator, 2026-12-11), in effect
   unless a caller that reads an uncertified body is found: apply and World
   preparation apply the committed intent without re-verifying its signatures,
   keeping the State-dependent owner checks, because the signature verdict is
   the certified block's and depends on no State. Unlike the sealed-reveal
   case, the verdict it would recompute is not State-dependent, so the node
   need not stop. Lane b3 confirmed on B3 that the sanitizer's other callers
   (World preparation, Kura and checkpoint replay) read committed blocks only,
   and the review's F7 makes native Kura replay refuse a body whose DA bundle
   hashes differ from its header (section 11). In shipped nodes the
   missing-implementation path never runs, because every build containing
   `iroha_core` has every backend (section 11). The rest of that review is in
   B3 too: DA4 (the data model's DA signers refuse a non-binding key before
   signing, section 5.1), DA5 (the client's `da.rs` and the CLI's
   `da_common.rs` say that this build cannot verify instead of "invalid") and
   DA6 (Torii verifies each submitted set once through finalization). Core
   independently verifies both sets on enqueue (section 11, ruling 20).

   Main also gained `c5c1d6b55e`, a Sumeragi mutation registration that is not a
   cutover unit. A rehearsal stack in box `flp`, on main `c5c1d6b55e`, applied
   every lane export for B5, B3 and steps 2 to 5 in landing order with no
   textual conflict; unit 1b was not yet exported. The JavaScript host's part of
   step 6, its key-admission export, is already on main as `c02ed690ee`
   (preparation, above), and step 6's Rust side (Torii, Connect and the bridge
   ABI move, sections 6.3, 6.4 and 6.7) is drafted by its own lane in box `s6`
   on the rehearsal stack.

   In series step 2, `SignedQuery::authority_key()` and
   `SignedSealedTransactionCommitment::authority_key()` bind the carried field
   with `bind_signer_witness`. The crate-private
   `AccountId::embedded_signer_witness`, whose last users they were, is
   deleted. `embedded_signer_key` stays until the flip for the other section
   6.2 accessors. Step 2 also carries the standalone sealed commitment's one
   observable diagnostic change: Core's `SignerKeyError::KeyMismatch` branch
   for it (today unreachable from an ordinarily encoded step 1 input) reports
   the dedicated binding refusal once the object carries its own witness. Step
   1 leaves that branch as it is.

   Series step 4 uses `series4-da3-on-B3.patch` for Torii's DA owner check,
   re-cut against B3's final export because B3 lands first (ruling 23,
   coordinator default of 2026-12-12 that the owner may overturn). The
   OpenAPI lock re-pin precedes step 4. The manifest refresh follows it.
   The two instruction layout rows wait for phase 4 (section 9.1, item 41).

   In series step 5 the ABI hash moves, once (section 6.6), and the same
   commit regenerates every carrier of it. Two carriers are runtime inputs, so
   the step's logic tests cannot pass without them:
   `iroha_core/src/runtime/catalog.rs` `BASELINE_HOST_PROFILE_ABI_HASH`, which
   admission compares with every contract's hash (left at `7531b45d…`, every
   baseline registration and dispatch fails with `ManifestAbiHashMismatch`),
   and `defaults/executor.to`, whose header the engine checks at load
   (`ArtifactAbiHashMismatch`). The history guard
   (`scripts/check_first_release_history.py`, `declared_abi_cutover`) also
   requires the hash to be recorded in the inventory and every carrier to be
   regenerated in the same change. So the step 5 commit carries the literal
   re-pins (`ivm_abi/src/syscalls.rs`, `profile.rs`, `baseline.rs`,
   `iroha_data_model/tests/fixtures/abi_v1_hash.rs`, `ivm/src/prebuilt_fixtures.rs`,
   `release_identity.rs`, `snapshot/byte_accounting_tests.rs`,
   `state/trigger_lifecycle_tests.rs`, `ivm/docs/syscalls.md`,
   `ivm/docs/opcodes.md`), the specs that quote the hash (`ivm_header.md`,
   `samples/runtime_abi_hash.md`, `first_release_history_cutover.{md,json}`),
   and, from its compile phase, the generated carriers: the 58 Kotodama
   goldens and their manifests (`scripts/regenerate_kotodama_goldens.py`),
   `defaults/executor.to` (`ivm_fixture_export`), the JavaScript artifact
   fixture (`scripts/regenerate_current_rust_contract_artifact.py`),
   `ivm_abi/tests/fixtures/axt_golden.rs` (`print_golden_vectors`), the C10
   carriers (section 6.6; the `native_pairs` capture tests,
   `ivm_fixture_export -- --write`, `gen_abi_hash_doc -- --write`), and the
   values that only a build computes, which the compile phase re-pins from
   printed output. Three are the same on any tree that holds step 5, and a build
   of step 5 in box `s3` (base `17ab820444`) measured them, with the ABI hash
   `9efc1799…` confirmed: the C10 hash `bdd5188f…` to `53704f53…`,
   `runtime_lifecycle` `76f057f2…` to `cc25d200…` and the generic carrier
   `38889ce9…` to `1f351d65…` (section 6.6). The compile phase re-confirms them
   on steps 2 to 4; they move again only if those steps change a descriptor
   input, and none is known to. The others depend on the whole tree, so they are
   re-derived at integration and never pinned from a lane box: the HostProfile
   id `d50c38a8…`, the baseline selection `56c23286…`, the release wire identity
   `6dd75f60…`, the rows of `specs/runtime_baseline_catalog.json`, and the
   `source_provenance` closure hash and file count of the JavaScript contract
   artifact fixture, which hash the worktree. The baseline_v1 evidence alone
   stays red from step 5 (section 9.1) until open item 25 is decided, which it
   must be before phase 4.

   Native bridge. An export's signature changes in the series step that needs it
   to compile: the committed-query finalize export and its JNI form (section
   6.7) in step 2, when `SignedQuery` gains its field, renamed, with the SDK
   callers that bind it by name (IrohaSwift's
   `CommittedTransactionInclusionV1.swift`, `NativeBridge.swift` and
   `NoritoBridgeRetention.c`, and Kotlin's committed-query reader), and the five
   KAGEMUSHA exports and their JNI forms in step 3, with the runtime methods
   they call and the consumers that must compile against them: Kotlin's
   `kagemusha-wallet-android`, IrohaSwift and `examples/ios` (the Swift
   declarations of open finish and Spartan authorize change), and the Android
   probe manifest. Every other change in the section 6.7 table lands in step 6.
   The ABI constant (`PRIVACY_BRIDGE_ABI_VERSION_V1`) moves from 33 to 34 once,
   at step 6, so ABI 34 names one set of exports. Until then a bridge built from
   a series commit reports ABI 33 as the base commit's does, although its
   transaction frames differ from step 1 and its exports from step 2. The export
   names tell such builds apart until the ABI number does: each export whose
   signature or argument layout changes before step 6 is renamed, with its JNI
   form, in the step that changes it (section 6.7, open item 42), so a library
   and a caller from different commits fail at symbol resolution, and the strict
   SDK decoders refuse the changed frames (section 6.7, hand codecs). No ABI 33
   artifact is released from a series commit, but local builds are, and the
   names protect them. The SDK suites that load the bridge (the native-dependent
   Kotlin `core-jvm` tests, the Android host-native tests and the Swift package
   tests) need one built from the commit under test, so they run from step 6.
   Their pinned-byte fixtures fail until phase 4, as the others do. From step 4
   until step 6 the SDK multisig builders (Kotlin `MultisigSpec.kt`, Swift
   `MultisigSpecBuilder.swift`, the JavaScript instruction builders, and the
   Python and C# builders) still emit
   `{signatories, quorum, transaction_ttl_ms}`, which a node from step 4
   refuses, so SDK multisig registration is knowingly broken for those two
   steps: the builders move at step 6 with the other SDK multisig types (section
   6.7), no series commit is deployable, and the suites that would exercise them
   against the bridge run from step 6. The step 6 builder API break is
   accepted without aliases (section 11, ruling 27).

   The first series commit adds the section 9.1 declaration to
   `first_release_history_cutover.md` and `first_release_history_cutover.json`.
   No series commit is deployable to Taira's current chain.
3. **Flip.** One change swaps the `AccountId` representation for the 50-byte
   commitment (section 2), switches the accessors that derive a controller from
   the ID to the carried witness or the controller record, and deletes the
   embedded layout. In the same change `fee_metered_bytes` adds the witness term
   (section 5.8), `build_with_signature(signature)`,
   `try_sign_multisig(signers)` and `sign_multisig(signers)` are deleted
   (section 4), and the data model's adoption code moves into the adoption
   import crate (section 9.3.6). It also deletes `account::prepared_decode`
   whole (section 4), and `xtask address-vectors` with `compliance_vectors`, the
   format-1 generator of `address_vectors.json`, which stays committed as it is
   until phase 4 (section 9.1). It deletes the crate-private
   `embedded_signer_key` and `embedded_signer_policy`: steps 2 and 3 have given
   every section 6.2 object its carried field, so neither has a caller left, and
   a caller that remains is a step 3 gap to close before the flip, never a
   stand-in. A flip draft made on an earlier base (box `flp` on step 1 content)
   refuses where a later step brings the carried field, for example the
   stream-token gateway's key disjointness of step 3c; such stand-ins do not
   reach the flip commit. `fee_metered_draft_bytes` takes the witness as a
   required argument, and Torii's public quote route takes it from a required
   `FeeQuoteRequest.authority_witness` (open item 37). The flip commit also
   removes the ignores from step 4's two policy-bound tests and restores the
   ML-DSA-87 test's entry in `specs/zk_resource_contract.json` (section 11,
   series step 4). The commit directly after the flip moves `DATA_MODEL_VERSION`
   from 4 to 5 together with every SDK constant and nothing else, so it can be
   reverted alone (open item 29).
4. **Regeneration and deletion.** The fixtures, goldens and pinned values of
   section 9.1 regenerate, the deleted APIs and the retired-layout code are
   removed, except the adoption import crate, which stays until Minamoto's
   adoption (section 9.3.6), and Taira takes its fresh genesis (section 9.2).
   Of the ABI carriers that step 5 regenerated, phase 4 re-runs only the
   generators whose output embeds account bytes (Kotodama artifacts with
   account literals, the baseline selection and the release wire identity,
   which move again with the account layout); the others stay as step 5 left
   them.

   Phase 4 also removes what the flip leaves vacuous or needlessly fallible,
   none of which can go earlier, because before the flip an ID still embeds its
   controller: the `Result` of the ID encoders that can no longer fail
   (`AccountId::to_account_address`, `canonical_i105`,
   `to_i105_for_discriminant` and `to_canonical_hex`;
   `AccountAddress::{to_i105, canonical_bytes, canonical_hex, to_account_id}`);
   the retired parser's JSON literal reservation of 18 times the literal's
   length (`reserve_account_literal_json_decode`), re-derived with the JSON
   budget tests; and the account checks that every 50-byte ID now passes
   (`validate_musubi_account_id_v1`,
   `validation_fee_rewards::validate_reward_identity` with
   `MAX_REWARD_IDENTITY_BYTES`, and the AMX permission matcher's scratch
   accounting). `MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1` stays: it also bounds
   the Musubi binding's controller fields, which still vary in size (section
   6.2). Phase 4 deletes the multisig CTAP2 encoding (section 6.10) and adds a
   format-2 generator for `address_vectors.json` over the commitment codec
   (section 11 item 10).

   **Four-validator QR proof after the flip.** Run `account_qr_proof` after
   the flip once all network-qualification prerequisites in section 11 have
   landed. Rulings 14 and 15 are coordinator defaults of 2026-12-12 that the
   owner may overturn.

   - (14) Build the daemon with
     `cargo build --profile local-release -p irohad --bin iroha3d`. Keep
     the integration test binary in the debug profile.
   - (15) For the Sumeragi owner, the pre-flip `n65535` rehearsal on debug
     binaries under load saw six proposals for block 14 (`MultisigRegister`)
     about 90 seconds apart. All four validators verified custody, but the
     block did not commit within 600 seconds. Execution and voting may have
     outlasted the maximum view timeout (`T_max_eff` in `sumeragi.md`,
     section 9.1). In the `sora` and `test` runs, the time from custody
     verification to application was 17 to 27 seconds for registration and
     about 2 seconds for a transfer. The embedded multisig literal of about
     13 KB may contribute. Measure the same registration block's execution
     time again after the flip. This cutover leaves Sumeragi unchanged.
     The rehearsal evidence is in
     `lanes2/net/REHEARSAL.md` and `work/net/runs/main-n65535/net/` in the
     cutover notes.

## 10. Test vectors

Normative. Provenance: `scripts/account_id_commitment_vectors.py`, a Python 3
program written from this record's text using only the standard library
(it began as the drafting session's independent generator
`account_id_vectors_v2.py`, SHA-256
`c3be9993827a22e4635ed68645fb4ae6b9f10c5a960c1d7184695772da6ef1c1`, whose
values it reproduces), writes these vectors to
`fixtures/account/id_commitment_vectors.json`, the machine-readable form that
the Rust and SDK tests consume. Its `--check` mode fails when that file, this
section or the section 3.2 identifier table differs from a fresh computation, or
when an input key changes; `pytests/scripts/account_id_commitment_vectors_test.py`
runs it and also recomputes every vector with Appendix A. The independent review
recomputed the first revision's vectors with its own program and found them
correct.

The QR code of each literal is pinned as well (section 8).
`fixtures/account/id_commitment_qr_vectors.json` holds the symbol that the
in-tree encoder renders at level M for every literal below under five
sentinels (its `sentinels` field): the named `sora`, `test` and `dev`, and the
shortest and longest numeric sentinels `n1` and `n65535`. The checksum does not
cover the sentinel, so each sentinel keeps the literal's body; the 50 literals
have 67 to 72 characters and 109 to 129 UTF-8 bytes, and no sentinel moves a
literal to another version. `account_id_qr_vectors_match_the_fixture` in
`crates/iroha_torii_shared/src/qr.rs` writes and checks it, and requires the
version of every symbol, under every sentinel, to equal the one stated here;
regenerate it with `IROHA_REGENERATE_ACCOUNT_QR_VECTORS=1` when the vectors
change. `scripts/account_qr_roundtrip.py`, a standard-library reader that shares
no code with the encoder, decodes each symbol back to the exact UTF-8 bytes of
its literal, which `pytests/scripts/account_qr_roundtrip_test.py` recomputes
under every sentinel with this section's generator. The same program
checks a running node: `--torii URL --account LITERAL` fetches
`GET /v1/explorer/accounts/{account_id}/qr` and compares the decoded bytes, the
version and the level with the response.

The re-keying function `R` of section 9.3.2 has its own vectors.
`scripts/account_rekey_vectors.py` writes `fixtures/account/rekey_vectors.json`
and its `--check` mode fails when that file differs from a fresh computation:
30 `R` vectors, 23 refusals with their `ERR_*` codes and section 9.3.2 or 9.3.5
reasons, and 4 `D` pairs. `pytests/scripts/account_rekey_vectors_test.py`
recomputes every re-keyed ID from the sentence of section 9.3.2 and from
Appendix A. `crates/iroha_data_model/tests/account_rekey_vectors.rs` recomputes
every vector with the Rust codec: today's retired-layout decoder and the
commitment module. The flip commit moves that test with the retired-layout
decoder into the adoption import crate (section 9.3.6).

Before producing these the generator reproduced the 31 retired-layout
encodings of `fixtures/account/address_vectors.json` and
`fixtures/account/multisig_wire_v1.json` (21 I105 literals and 10 controller
payloads, among them the eleven-algorithm `all-eleven-algorithms` policy), which
checks the unchanged I105 codec and the mixed-algorithm member order against
fixtures written by the Rust codec. Keys come from RFC 8032 §7.1 and from
repository fixtures as of commit `49fb3c7ff2`. Check values for the function:
`BLAKE2b-384(b"abc", person=b"iroha:acct:id:v1")` =
`94288dad9e877de98eb3311679e8c0bdb01ad58327c85972194263470731b4f997b5b20818ab26a410564a1fbfc189c4`;
the 32-byte output, which must never appear, is
`f2798486c175159fbe724098203a8de4b3302f18bc93dbbd9bf648d14cc996ed`. Norito
frames are not covered (section 2.3). Every literal below has 69 characters
(V7: 70); the UTF-8 length and QR version at level M follow each.

**V1 Single key, Ed25519.** Key: RFC 8032 TEST 1
`d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a`.
- Preimage: `04000120d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a`
- ID: `0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10`
- I105: `soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1` (127 bytes, version 8)

**V2 Single key, secp256k1.** Key: `fixtures/account/secp256k1_public_key.hex`
`0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc`.
- Preimage: `040004210312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc`
- ID: `0404f518be6bbb69a8173171d36cff3b973785a39493868465ea03853a92cc25f79e05fcef4484e50d9dbff09b1004517b11`
- I105: `soraQﾒﾄkﾖsﾑvmｦｾC8ﾓﾕfｵ13CｷAﾏEJeﾕvN2rｹ6rjyﾀﾆヰfｴQｱJﾌ3RVVｹVejsHﾜaN9W1NXUV` (111 bytes, version 7)

**V3 Single key, ML-DSA-65.** Key: `fixtures/account/ml_dsa_public_key.hex`
(1,952 bytes, starts `3136bf12807f283b`).
- Preimage: 1,957 bytes, `04` `02` `02` `07a0` key; its plain BLAKE2b-256 is
  `525fbbd9502dcfad11b1ec310da1de02006dc0cfd38a19c89d5343d8862f140b`
- ID: `0402ce43b807f9926971d789b38865a76980d6e81aa92c8c60a6f049e8e6be2c227b741513530f81b6db55ae3e008b4c27a3`
- I105: `soraQﾃeﾂ1ivｳ6ｿnnDPｲnｷzGﾎﾌｾYﾋSｶfﾄTWﾁjヱｽｹKﾕpZ9jaNﾗﾄfﾋﾃﾔJﾗaﾀzVEbヰCAME7PF` (119 bytes, version 7)

**V4 Single key, ML-DSA-87.** Key: `fixtures/soranet_pq/pq_kat.json`, entry
`mldsa87`, `pk` (2,592 bytes, starts `ec28c346b5701663`).
- Preimage: 2,597 bytes, `04` `02` `10` `0a20` key; plain BLAKE2b-256
  `ae3de7a522535453f91170b648f644ef502fa6829aac753c76635bfa12119238`
- ID: `0410cc883724eb873e98ba5fa3592b2eb5ec3c1a3571a62cc1451e91bca8c045e1f14d0706b3d3c069c6a2f75dda0b06eb88`
- I105: `soraRNxﾆnﾐﾅ7CﾗｼﾋﾜnｼNubﾐFvﾙRBｴ3ﾎﾚﾖcFﾌVﾒｵx6ﾒｺ1JｱjﾎﾂﾖﾚﾊCﾉ2ﾌiQﾑ2ﾘjbTW9PU5` (127 bytes, version 8)

**V5 Multisig 2-of-3 Ed25519**, weights 1. Members: RFC 8032 TEST 1, 2 and 3
public keys, canonical order `3d40…`, `d75a…`, `fc51…`.
- Preimage (118 bytes):
  `0c01010002000301000100203d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c0100010020d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a0100010020fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025`
- ID: `0c00b291ae61e5412a137f0f10381d4fb2e2c7c42357d7148425d204c390042ce0d4d67682b13a50d03649f1ff5a86b7cc92`
- I105: `soraｶqQｺmJﾊVｼｸﾒxPwﾎmceｴｼ43ｹ1gWﾚdﾄXｦjｾizﾚﾉ2jﾀMzNFPﾓﾂBﾆkｶTXUseAUヱ694ABA` (113 bytes, version 7)

**V6 Multisig 2-of-3 ML-DSA-65**, weights 1. Members, in canonical order:
`fixtures/account/ml_dsa_public_key.hex` (`3136bf…`); the `ml-dsa` case of
`fixtures/account/multisig_wire_v1.json`, `canonical_address_hex` from byte 5
(`55df4d…`); `fixtures/soranet_pq/pq_kat.json` entry `mldsa65` `pk` (`577792…`).
- Preimage: 5,878 bytes, `0c 01 01 0002 0003` then three `02 0001 07a0` key
  entries; plain BLAKE2b-256
  `1df6acce48a402984a0e8057e71d62179541655c592e8bd06da5a348660b843b`
- ID: `0c0009803ed467c94cd539215a50f8feb8af5db400ab44a8a1bf4d264a47fd890773894c084f65ef09fff43ad572fc2e2709`
- I105: `soraｶoﾄxzﾜﾏ8eMﾑdﾉmgZ1ﾍ2s6xｲﾅLﾇｵﾎDｱQﾍﾓﾈｱwfﾍｷ6CﾂyYﾙｼ5DﾚsPGｱｻｵawｼｺK5QHNN` (125 bytes, version 8)

**V7 Protocol.** Domain `iroha:test:protocol-account:v1`, fields `alpha`,
`beta` (the inputs of the `protocol_key.rs` unit test).
- Preimage: `14000000000000001e69726f68613a746573743a70726f746f636f6c2d6163636f756e743a763100000000000000020000000000000005616c706861000000000000000462657461`
- ID: `1400c43571be6a78de4d2fc273cc6718008f0d8d55896059944e7ee646c33ac42f2b05d98e4091debef1a984af56fb1dfed3`
- I105: `sora2FAkNjｱｱﾏaﾒ1mA5ﾉﾁヰ4eGﾊwpﾚﾊEuﾉｼｷcﾉCkﾃｿﾈﾌvvRﾇtﾈﾐfﾐヱ3ﾛTS3ﾆｵV1ヰﾎHWDX8Q` (126 bytes, version 8)

**V8 Multisig, mixed algorithms**, threshold 3. Members: `ml-dsa-87` weight 2
(the V4 key), `ml-dsa` weight 1 (the V3 key), `ed25519` weight 1 (the V1 key),
`aigis-sig2-sm3` weight 1 (the first 1,312 bytes of
`crates/iroha_aigis/tests/fixtures/empty-context.bin`, the public key that
`iroha_aigis` derives from seed bytes 0 to 31, starts `6918336b26adebdf`).
Canonical order: `aigis-sig2-sm3`, `ed25519`, `ml-dsa`, `ml-dsa-87`.
- Preimage: 5,915 bytes, starts `0c 01 01 0003 0004 11 0001 0520 6918336b`;
  plain BLAKE2b-256 `0a98fb7270bc96e8fac8c3b2d3845c604b6428ae8e0e80eaf1bfbfcaa7bd6d8a`
- ID: `0c002246fd50fca90181487c943eaa6f8e389ef7b319b52b9fbc74d9447b43d3674b686c804b23f73b00144a87fe8c163ee7`
- I105: `soraｶoﾌdEjﾙPBDMﾋﾈ4ﾏｦﾓaｦJｸﾙﾂ7gNﾄﾂﾖUﾈ9NzarkﾆﾖogｲfｻﾓrsﾙqMｼﾁヱｶfｺｴKAWUWX2Y` (125 bytes, version 8)

**V9 and V10 Single key, SM2 at the payload-form boundary.** Key payload:
identifier length (u16 BE) · the identifier, `d` ASCII `a` bytes · the SEC1
point of the `sm2` case of `fixtures/account/multisig_wire_v1.json` (65 bytes,
starts `04c2d1279ab6af2c`).
- V9, `d = 188`, payload 255 bytes: preimage 259 bytes, starts
  `04 00 0f ff 00bc 6161`; plain BLAKE2b-256
  `07f70045c6d2011cc6407fcd2e05797f1e5a69357bbfc2fa49d80d5012435d9f`
  - ID: `040fdeaa3cac66b2495ea19cd8398dabdc37d26df417435bcad8b573f29d1bdc4a6cb2d4f469ec80ba25304e6cb0056db2ec`
  - I105: `soraRLUdiDyｳｦﾄﾖ8ﾖヱﾋjaｲｾPｺCaH89Q7ﾁG7tﾑﾈﾓｿVｵ9mSﾕﾐﾌV7ヱHｺﾐﾑｺﾕWﾗcJﾆﾇ15T714` (125 bytes, version 8)
- V10, `d = 189`, payload 256 bytes: preimage 261 bytes, starts
  `04 02 0f 0100 00bd 61`; plain BLAKE2b-256
  `228aaf71ae3827260e1b2b30c350d50601f4860472adde77434bc4ea64835842`
  - ID: `040f3e2e63b1c0f3c702031bf58dd58381fa37f9ddeb310b0c3ced1df3135ef9eb4d3f94740d71174f7983f3e47f9460d80e`
  - I105: `soraRJﾂﾄWﾘﾅZ11ﾚﾃj6pｱﾜZｼFsNUfﾊdﾖmﾉﾇﾀiｹﾘｾ6ヰR88ﾄ8ｿLｱDPｸiﾇKvSKeZﾗGﾖH5FVQ8` (119 bytes, version 7)

With sentinel `test` each literal keeps the same body (for example V1 is
`testQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1`).

Negative vectors. The fixture holds 22 cases: N1 to N21, with N2 split into
N2a and N2b. ID bytes are V1's unless stated (`0401e8e8…6e10`); `V1[k:]`
means V1's bytes from offset `k`.

| Case | Input | Expected |
| --- | --- | --- |
| N1 | Empty input | `ERR_INVALID_LENGTH` |
| N2 | N2a: V1 with its last byte removed (49 bytes); N2b: V1 with a zero byte (`0x00`) appended (51 bytes) | `ERR_INVALID_LENGTH` |
| N3 | Header `0x05` · `V1[1:]` (`ext` set) | `ERR_UNEXPECTED_EXTENSION_FLAG` |
| N4 | Header `0x06` · `V1[1:]` (`norm_version` 3) | `ERR_INVALID_NORM_VERSION` |
| N5 | Header `0x24` · `V1[1:]` (`version` 1) | `ERR_INVALID_HEADER_VERSION` |
| N6 | Header `0x1C` · `V1[1:]` (class 3) | `ERR_UNKNOWN_ADDRESS_CLASS` |
| N7 | V1's key in the retired embedded layout (`account_structure.md` §2.3, header `0x02`), I105 `sorauﾛ1PｺfMﾇﾘｾﾄoﾂﾊﾔH7ZdﾘhﾚmAｸdnｳu1ｱﾄ1ｺﾋuSﾑﾀﾇﾐuHEB5DP` | `ERR_INVALID_NORM_VERSION` |
| N8 | `04 00` · `V1[2:]` (single key, reserved curve byte) | `ERR_INVALID_CURVE_BYTE` |
| N9 | `0c 01` · `V5[2:]` (multisig, non-zero curve byte) | `ERR_INVALID_CURVE_BYTE` |
| N10 | `04 06` · `V1[2:]` (unassigned curve) | parses; implicit receive and registration refuse it with `UnassignedCurve`; no witness binds it (W4) |
| N11 | V1 with the plain Bech32 checksum (constant 1) in place of Bech32m: `soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂBCX7U3` | `ERR_CHECKSUM_MISMATCH` |
| N12 | Wire tag as curve: the V1 key hashed with curve byte `0x00` (Ed25519's tag), ID `0400eca3f275e92bb703ef0df290e5929a40743d5f5baa5467cb5e402076787c0ce9146f85a1f32b04c948998187737a2d78` | `ERR_INVALID_CURVE_BYTE` |
| N13 | Wire tag as curve: the V3 key hashed with curve `0x04` (ML-DSA-65's tag, secp256k1's curve), ID `0404ebb90d24c2eb9773ef4d351bd0832eb31afd3fdcc437c7138cdeb881a8dfa533450e7f00d262c203ea1c4fa62b4bec95` | parses as a secp256k1 ID; a transaction with the V3 key as witness fails W4 (`AuthorityWitnessMismatch`) |
| N14 | Wire tag as curve: the V2 key hashed with curve `0x01` (secp256k1's tag, Ed25519's curve), ID `0401cd62a52feae5f8ae1fb3593d060882aa46ed9b8ca05df5558c599235027bbeded067b99626a799f8a88d4969fb98a881` | parses as an Ed25519 ID; a transaction with the V2 key as witness fails W4 |
| N15 | V8's members in wire-tag order (`ed25519`, `ml-dsa`, `ml-dsa-87`, `aigis-sig2-sm3`) as a witness, with a bundle; the commitment over that order would be `0c00c5dbb35be5dbc7a6e30846b17587e682eb5a303f50e65894c891f2ec8fbec5d4256f90b062574deecba9b69c9f122e39`, which must never be produced | W3 (`MalformedAuthorityWitness`: members not in canonical order) |
| N16 | Transaction with authority V7 (protocol), V1's key as witness and no bundle | W1 (`ProtocolAuthority`) |
| N17 | Transaction with authority V1, V5's policy as witness and no bundle | W2 (`AuthorityWitnessMismatch`) |
| N18 | Transaction with authority V1, its own key as witness and a one-entry bundle, submitted through the ordinary path, the single-Ed25519 fast paths and the batch precheck | W2b (`UnexpectedMultisigSignatures`) on every path, before any signature check |
| N19 | Transaction with authority V5, V5's policy as witness and no bundle | W2b (`MissingMultisigSignatures`) |
| N20 | Transaction with authority V1, the RFC 8032 TEST 2 key as witness and no bundle | W4 (`AuthorityWitnessMismatch`) before any signature check |
| N21 | V1's canonical hex with uppercase digits, `0x0401E8E885793CF8F8C9B48B2C06414CCADC8CA9490ABE2FAD797C796E0104E177536156D6A62D923013882C2307BC486E10` | `ERR_INVALID_HEX_ADDRESS` |

No public builder assembles a transaction whose witness does not bind (section
4), and none is added for tests: `tests/account_id_commitment_vectors.rs` builds
the transactions of N13 to N20 by editing a signed transaction's JSON.

## 11. Open items

Closed by the 2026-12-09 inventory revision:

1. Key-extraction inventory: sections 4, 6 and 7; no protocol account signs.
2. Torii header bounds and multisig head budget: section 6.3.
3. Connect approval field: section 6.4.
4. KAGEMUSHA circuits, receipts and account authorization: section 6.5.
5. IVM `abi_hash` and syscalls 0x17/0x18: section 6.6.
6. Kotodama literal forms built from keys: none (section 6.6).
8. Structured controller authorizations: section 6.2.
9. CTAP2 policy digest and `protocol_key.rs`: deleted (sections 2.2 and 6.10).
11. `world.account_controllers` stays consensus state (section 7.1).

Closed by the 2026-12-09 review revision: the fixed 50-byte layout and 48-byte
digest for every class (sections 2 and 3), the registry-free parser (2.3), the
admission order with W2b on every path (5.3), the fee basis and record gas (5.8,
7.1), record persistence on failed transactions (7.1), permissionless multisig
registration and the record as the single policy source (7.3), the refusal of
implicit protocol creation (7.3) and the negative vectors (10).

Closed by the owner's Minamoto decision of 2026-12-09: 12, Minamoto's State is
re-keyed in its adoption import (section 9.3).

Closed by the 2026-12-10 code reading: 18, SCCP outbound records and
Parliament anonymous-ballot records commit to account bytes, in the SCCP
history leaves behind the signed history root and in the assignment IDs, roster
root and credential authorization (section 9.3.4).

Owner decisions are recorded where they apply, in the owner's words: the
scoping and Taira's fresh genesis (section 9.2, 2026-12-09) and Minamoto's
re-keying with its claim requirement (section 9.3, 2026-12-09). Everything in
the "Decided during implementation" lists below was ruled by the coordinator, a
lane or this record's spec lane, is applied provisionally, and awaits the
owner's review; where Codex was consulted, its answer is recorded as a
recommendation. None of it is an owner decision.

Decided during implementation (2026-12-10), for owner review:

- L counts signatures as `signature_count` does (section 5.3).
- Both bundle-presence refusals move before step A on every path (section 5.3).
- Draft fee quotes take the witness or its length as an explicit input
  (section 5.8).
- The record checks run at execution start after the fee meter opens and before
  the executor's direct-sign refusal; write 3's gas is not recorded work, so
  refusals before the first instruction stay uncharged (section 7.1, order).
- Write 3's gas is a transaction-level executor charge, priced by quotes from
  the State they read (section 7.1).
- The homes of the new errors (section 4).
- Torii's prepared-payload verifiers keep their configured signer keys, and
  clients take the server key from the plan receipt or faucet advertisement
  they verified first; the prepared envelopes gain no key (section 6.2).
- The multisig canonical-request witness: `policy` last, outside the signing
  preimage, and its check order (section 6.3).
- Account inspection's renamed fields and its record read (section 6.3).
- Multisig registration binds the named ID under every selection, and the TTL
  rule stays selection-dependent (section 7.3).
- Genesis validation checks that every profile custody and keyless-role
  account is registered (section 7.3).
- Three more record readers: manifest signer authority, streaming overlay
  metadata and off-chain signing keys (section 7.1).
- The final-promotion observer signer takes and binds the observer's public key
  (section 6.2).
- A SORA 2 transaction with several burns goes to manual review (section
  9.3.5, plan step 1).
- The Kotodama recovery-propose builtin passes r11 through
  `SYSCALL_NORMALIZE_NORITO_BYTES`, as `PresentX509` does, rather than the host
  accepting a `Blob` for r11 unlike every other `&NoritoBytes` row (section
  6.6).
- Core genesis authentication takes the genesis key from the first genesis
  transaction's witness, bound to the configured genesis account, instead of
  threading the key (section 6.10). Threading it would change the public
  signatures of `validate_genesis_block`, `validate_signed_genesis`,
  `check_genesis_block`, `check_genesis_block_intents` and
  `with_authenticated_genesis_crypto_policy`, which kagami, deploy,
  `iroha_test_network`, the CLI, irohad and the integration tests call, and the
  `genesis_account` fields of `PrepareInputs`, `NodeInputs` and
  `ReplayCheckInputs`, for no gain in what is verified.
- The claim consumed set is keyed by the normalized SORA 2 hash and records the
  mint destination as the recipient (section 9.3.5).
- The retired-layout decoder leaves the data model at the flip and, in the
  same commit, moves into the adoption import crate under `predecessor_…`
  names (section 9.3.6, open item 38).
- The witness follows its types as written (section 5.2): `algorithm` is the
  derived `Algorithm` enum, a framed four-byte tag that takes 5 bytes with its
  length prefix, where an unframed one-byte curve identifier would take 1. That
  costs 4 bytes per key, so 4 bytes for a single-key transaction and 4 per
  member for a multisig one, which section 5.8's per-byte fee bills.
- `D`'s new ID is the adoption release's owner function applied to the
  imported row, and a row whose stored derived account differs from the
  predecessor derivation of its fields refuses adoption. Domains with no State
  source enter the code-constant candidates whose old ID occurs in State
  (section 9.3.2).
- Native rows under a contract's prefix, such as validation-fee reward rows,
  are not that contract's state for I10, and the import refuses a
  `smart_contract_state` row that is neither a registered native row nor
  contract state (section 9.3.3).
- Multisig signatory role IDs are recomputed as keys computed from account
  bytes (section 9.3.3, I6).
- The SCCP outbound and history tables and the Parliament anonymous-ballot
  tables must be empty at `H` (section 9.3.4).
- The multisig read-permission exports take the bound policy and no separate
  signer key; the signer is the policy's member at index 0, as the builder
  admits only 1-of-1 policies, and a wider builder takes a member index, not a
  key (section 6.7). The policy is one canonical Norito `MultisigPolicy` frame
  right after `authority` (C and JNI), at most 4,096 bytes, which covers the
  only admitted shape (1-of-1 with an Ed25519 member). A policy that does not
  bind gives `ERR_TRANSACTION_SIGN` (`-32`), the code the single-key signing
  exports give a private key that does not control the authority, and so does a
  signing key that is not member 0 (today `-4`); malformed, oversized and
  not-1-of-1 inputs give `ERR_AUTHORITY_PARSE` (`-4`). No code number is new
  (section 6.7).
- The fee basis's witness term is the bare canonical Norito length of the
  `AuthorityWitness` value (50 bytes for an Ed25519 single key), without the
  envelope's field prefix. `fee_metered_bytes` adds it at the flip, and step
  L's envelope bound counts the controller twice from series step 1 until the
  flip (section 5.8).
- The fee payment intent check keeps its place before L and W1 (section 5.3).
- The surviving signing APIs are `try_sign_multisig_with_policy` (with
  `sign_multisig_with_policy`) and `try_build_with_signature`.
  `build_with_signature`, `try_sign_multisig` and `sign_multisig` are deleted
  at the flip. Preparation moves every caller whose surviving form needs
  nothing the series adds, and the series commit that adds what a remaining
  caller needs moves it (sections 4 and 9.4).
- `MalformedAuthorityWitness` carries diagnostic text, which no stored, hashed
  or event output contains. MCP gains one closed code per new admission
  variant of `TransactionSignatureError` (section 4).
- Logic tests pass at every commit, except the SDK suites that need a native
  bridge built from the commit. Each pinned-byte fixture and golden fails from
  the series step that changes its layout until regeneration; section 9.1
  lists the transaction and query frames with their generators. Series step 1
  is one commit across the data model, Core's W1 to W4 on every path and the
  compile-time consumers (section 9.4).
- No API on `SignedTransaction` yields a key, an algorithm or a policy member
  before W1 to W4 pass. `authority_witness()` is removed for
  `bound_authority_witness()`, `BoundAuthorityWitness::authorizing_keys()` and
  `carried_authority_witness()`, which yields only the encoding and its length.
  Every fast path that accepts without full verification takes its key from
  the checked accessor, and a test with the forgery input pins each one
  (sections 4 and 5.3).
- Core's algorithm admission (step A) runs after W1 to W4 and the bundle
  checks, on the keys `authorizing_keys()` returns (section 5.3).
- `try_build_with_multisig_signatures(policy, signatures)` builds a multisig
  transaction from external signatures. It runs the section 5.4 bundle checks,
  attaches the policy and verifies no signature (section 4).
- `AuthorityPolicyMismatch` is raised only by the builder. A total map that
  needs a rejection code gives it `AuthorityWitnessMismatch`'s code (section
  4).
- The witness JSON decoder refuses an unknown field in the envelope, the policy
  and each member (section 5.2).
- Query signing attaches the signing key and does not refuse a key that does
  not bind the authority. A query signed with such a key is refused as
  `AuthorityKeyMismatch` rather than `InvalidSignature` (section 5.5). Series
  step 2 deletes the crate-private `AccountId::embedded_signer_witness`
  (section 9.4).
- The carried query key is private to the `query` module, and
  `SignedQuery::new` assembles a query unchecked, as a decoder does.
  `authority_key()` is the key's only source, and `carried_authority_key()`
  yields only its encoding and length, on `SignedQuery` and
  `SignedSealedTransactionCommitment` alike (section 5.5).
- An export of the native bridge changes in the series step that needs it to
  compile (the committed-query finalize export in step 2, the KAGEMUSHA exports
  in step 3), and every other section 6.7 change lands in step 6. The ABI
  constant moves to 34 once, at step 6; an export changed before then is renamed
  in its step, so names tell series builds apart until the ABI does (section
  6.7, open item 42). The SDK suites that load the bridge run from step 6
  (sections 6.7 and 9.4).
- The SDK canonical-request auth object carries the public key and the signer
  stays a signing callback. The key is optional until series step 6 and
  required for single-key requests after it, and every SDK classes
  `X-Iroha-Public-Key` as it classes `X-Iroha-Account` (section 6.7).
- The SDK hand codecs of `SignedTransaction` (every SDK) and of `SignedQuery`
  (C#) gain the witnesses at series step 6, and the SDK hand codecs of the
  Norito `AccountId` change at the flip (sections 6.7 and 9.4).
- Nothing covers an `Observation`'s carried `provider_key`, and nothing needs
  to: only one key binds a provider, so a substituted key fails
  `provider_key()` before any signature is read, and on submission the
  provider is the transaction authority, whose signature covers the
  instruction bytes (section 6.2).
- The new binding errors read "ticket issuer key does not match the issuer",
  "relay bandwidth proof verifier key does not match the verifier" and "VPN
  quote operator key does not match the operator account". The ticket and
  relay variants also report a multisig or protocol signer (section 6.2).
- No producer emits an object whose witness does not bind: transactions,
  sealed commitments, Connect approvals and the section 6.2 objects with a
  `try_sign`. Query signing is the one exception (sections 5.1 and 5.5).
- The Connect approval key is one canonical Norito `PublicKey` frame after
  `account_id`. The encoder refuses a key that does not bind `account_id` or
  whose algorithm differs from `alg` before it produces a frame, the verifier
  keeps its own checks, and a new export returns the key of an Approve frame
  (sections 6.4 and 6.7).
- Key admission is `CurveId::admit_public_key`, which lands in preparation.
  The JavaScript host's `accountPublicKeyAdmit` calls it since `c02ed690ee`,
  and C `connect_norito_account_public_key_admit_v1` and JNI
  `nativeAdmitAccountPublicKey` call it from series step 6 (section 6.7).
- The five KAGEMUSHA exports take the 32-byte key, and each runs the section 6.5
  checks itself; open finish and Spartan authorize also refuse a key other than
  the one their pending challenge retained. The section 6.5 objects and
  originals digest land in series step 3 with the other object witnesses, and
  the five exports change there because they must to compile, and are renamed
  there with their request structs and JNI methods (sections 6.5 and 9.4, open
  item 42).
- `NATIVE_SIGNER_JNI_CONTRACT_REVISION` stays 7, because ABI 34 or a new name
  distinguishes each changed descriptor (section 6.7).
- The JavaScript host's faucet key input and the Python onboarding receipt
  mirror are section 6.2 objects and land in series step 3;
  `PRIVACY_BRIDGE_ABI_VERSION_V1` moves from 33 to 34 at step 6 with the bridge
  constant (sections 6.7 and 9.4).
- The SDKs prepare as the Rust crates do: one module per SDK owns account ID
  encoding and every read out of an ID, with bytes unchanged before the flip,
  and the two reference-provider checks that would invert silently move to its
  class accessor in preparation (section 6.7).

Decided during implementation (2026-12-11), for owner review. Each entry names
who ruled.

The coordinator's provisional rulings:

- Series step 4 (the s4 lane's questions):
  1. Open item 21: write 3, write 2 inside `MultisigRegister` and the
     State-computed write 4 are transaction-level charges in the fee meter
     (option (b)), and record gas counts toward `gas_limit_per_block`:
     `enforce_transaction_gas_fits_block` keeps its base check first, then
     checks prior block usage, the caller's gas and outstanding record gas as
     separate `u128` components. This is Codex's form; the step 4 draft
     switches the count with one constant,
     `CONTROLLER_RECORD_GAS_COUNTS_TOWARD_BLOCK` in
     `executor_execution_fee.rs`.
  2. Write 3 runs after the fee meter opens and before the effect budget, so
     the record is not an effect-budget entry (section 7.1).
  3. The revealed key's implementation check uses
     `CryptoOperation::ParsePublicKey` and defers when this build lacks the
     algorithm.
  4. A charged rejection whose fee is zero persists no write-3 record.
  5. `NewAccount`'s JSON requires `"controller"` (`null` allowed); genesis JSON
     treats it as optional.
  6. `iroha multisig inspect`, which can no longer read the policy TTL from
     account metadata, reads it through a Torii multisig-state read added with
     the step that needs it; until then it reports that none was found.
  7. `multisig/spec` stays a reserved metadata key through the first release,
     so nothing can pose as a policy copy.

  The two tests the step 4 draft deletes (`tx.rs`
  `multisig_account_direct_signing_rejected_in_validation` and
  `multisig_signatories_must_be_single_accounts`) get replacements that
  assert the same property through the record.
- Series step 5 (the s5 lane's questions):
  1. Step 5 regenerates every carrier of the ABI hash in its own commit, and
     phase 4 re-runs only the generators whose output embeds account bytes
     (section 9.4).
  2. Step 5 carries the literal re-pins and the specs that quote the hash;
     the values only a build computes are re-pinned in its compile phase
     (section 9.4).
  3. Open item 25 stays open (below).
  4. The admission test that names the retired hash `7531b45d…` stays
     (section 6.6).
  5. r11 accepts no `Blob` (section 6.6).
- Series step 3c (the S3C lane's questions):
  - A witness field is required on the wire unless its absence is a
    legitimate state of the object itself; no absent field means "derive from
    the ID". The series 3b fields that default to `None` are re-examined on
    that rule in step 3's compile phase (section 6.2, carried fields).
  - Witness fields are private, with `::new` and a carried accessor, and no
    public setter skips the binding. This settles private settlement's
    `set_sponsor`: `sponsor` and its policy are set together.
  - Producers bind at construction (section 5.1):
    `AccountFaucetPolicyV1::try_new` binds its key. Assumption to confirm:
    the localnet operator in the generated `client.toml` is the generated
    faucet authority, so the test network and public-reset producers take the
    faucet key from it (section 6.2).
  - Call sites outside the drafts are fixed by their owning lanes in the
    compile phase.
- Series step 3, KAGEMUSHA (the S3K lane's questions): the key is a C struct
  field where a request struct carries the account and otherwise a parameter
  before the signature; a refused key leaves each challenge as an invalid
  signature does (enrollment authorize consumes it, E5 retain keeps its request,
  as corrected after the independent review of step 3); the wallet revision
  stays 1, and the changed exports, request structs and JNI methods are renamed
  instead (open item 42); the enrollment selectors 0, 1, 5, 8 and 12 carry the
  key; the Android device probe's key is a manifest pin; Kotlin's finish and
  retry take the key explicitly; the Swift lane changes IrohaSwift and
  `examples/ios` in the step 3 commit; the excluded
  `experiments/kagemusha-spartan` crate is patched only if step 3's compile
  phase can compile it, and is otherwise left alone and recorded (sections 6.5
  and 6.7). The draft's 1,024-byte key-frame bound was not accepted until it was
  shown to admit every key a KAGEMUSHA account can have (next list).
- Series step 1, after Codex's round 3A review: the remainder of section 5.3's
  preparation rule lands as unit 1b, after step 1 and before step 2, with D2.
  That is open item 32, an owner decision this ruling only anticipates.
- Local refusals defer (units after step 1). Codex's round 3A review found
  defects that exist at the base commit `303b8e59ba` independently of the
  witness: its findings 1, 2, 3, 4 and 7, and the positive-override part of
  finding 6. Each turns a node-local failure into a completed verdict, or lets
  an internal caller assert a verified signature without an equation receipt:
  - B1 (finding 1): a failed scratch reservation in Ed25519 batch
    verification (`iroha_crypto` `try_reserve`) becomes `BadSignature`. It
    becomes a typed local-resource error.
  - B2 (finding 2): a local refusal of the metadata JSON parser (allocation or
    the inherited decode allowance) becomes a cached `TransactionLimitError`.
    The refusal is classified while the parser scope is live, and only
    completed depths are cached.
  - B3 (finding 3): an unavailable implementation becomes a rejection in lane
    wire decode of an embedded controller (`AdmissionError::Encoding`, then
    `Invalid`), in genesis (`InvalidSignature`, `InvalidTransactionSignature`)
    and in the two DA boolean signature helpers; the other mappers Codex lists
    lose the cause too. Each preserves the typed crypto failure, as gossip does
    with `crypto_public_key_decode_deferred`. Its Core consumer includes DA's
    checks (section 9.4, DA1 and DA2), and the review of its export added six
    required fixes (below).
  - B4 (finding 4): a failed read of a sealed reveal's pending record becomes
    replay non-membership, a `u64::MAX` sort key or a completed
    `InternalError`. One fallible lookup serves all three callers; it is absent
    only on a real miss and defers on a local read failure.
  - B5 (finding 7): `expect`s and panics under an exhausted encode budget
    (cold block identity preparation, the preparation count, `HashOf::new` in
    single and multisig S, accepted-frame caching, sealed-reveal commitment
    encoding, the generic carrier's outer hash, and the fee quote, fee
    execution and receipt validation) become fallible and defer. Step 1 itself
    fixes the new L adapter's classification.
  - A8 (finding 6): `SignatureCheck::Override(Ok(()))` from
    `signature_prechecked` and `PrecheckedSingleEd25519` become constructible
    only from a verifier result bound to its message, key and signature. The
    pairing of a candidate with its own prepared metadata is unit 1b's D1.

  Round 3B added two, each its own commit right after step 1:
  - B6: five SoraFS server-side submitters (the orderbook runtime
    `orderbook_runtime.rs`, the reserve runtime `reserve_runtime.rs`, and
    appeal finance, proof outcome and repair in `sorafs/api.rs`) durably mark
    an honest operation rejected or dead-lettered on any admission error, the
    node-local deferral (`TransactionAdmissionDeferred`) included. Only a
    completed `AcceptTransaction` rejection may do that, as the moderation
    runtime (`moderation_runtime.rs`) already maps it. Present at base for the
    existing deferral sources (crypto admission policy or implementation
    unavailable, allocation failure); step 1 adds one source,
    `LengthUnmeasured`, where a failed count was a panic at base.
  - B7: OpenAPI documents no `transaction_admission_deferred` code and no 503
    on the batch, pin, multisig, contract-call multisig and recovery routes,
    although each can return 503 with `Retry-After`.

  The independent review of step 5 added one, confirmed by the s5 lane:
  - B8: CoreHost syscalls turn a decoder's local refusal (an allocator refusal,
    or an enclosing decode budget: `VmDeferral::DecodeDeferred`) into a
    deterministic trap, and fallback readings take the next reading on such a
    refusal, so a node-local failure becomes a result that a node with the
    memory does not reach. The sites: `decode_tlv_typed`
    (`smartcontracts/ivm/host.rs`, which maps every error of
    `decode_canonical_norito` to `VmTrap::DecodeError`) and every sibling
    pointer-ABI, JSON, metadata and query-page decode; the AXT proof-envelope
    decodes, in the host and in block validation, which also record a `Proof`
    reject; and the STARK open-proof decode behind `ZK_VERIFY_BATCH`'s
    `ERR_DECODE` status. Each becomes a deferral through `VMError::Deferred`,
    which block validation reports as `ExecutionDeferred` and retries; malformed
    bytes still trap with the same code on every node. Step 5's
    recovery-controller decode adds a caller of `decode_tlv_typed` (section
    6.6). It lands before step 2.

    The unit as re-cut by lane ivm (2026-12-12, not landed) puts the rule in
    one host module, `host::decode_refusal`. An ivm codec failure keeps its
    deferral; a Norito or JSON failure goes through Core's Norito rule (JSON
    through B10's, below); and a fallback reading treats only bytes that are
    not the value as "not this reading", so a refused first reading defers the
    block instead of taking the next reading. The data model's base64 JSON
    forms of `Trigger`, `Action`, `TimeTriggerRetryPolicy` and the event types
    keep an inner decode's resource error typed
    (`json::Error::from_decode_resource`, as `InstructionBox` does) instead of
    turning it into a message. A public-input registry that this node cannot
    decode defers `SYSCALL_GET_PUBLIC_INPUT` instead of answering from an
    empty registry. An AXT proof envelope's refusal defers before any `Proof`
    reject is recorded, in the host and in block validation
    (`map_axt_proof_envelope_error`). `ZK_VERIFY_BATCH` returns
    `VMError::Deferred` instead of a per-proof `ERR_DECODE` status. The
    module states the rule that keeps every deferral node-local: a bound that
    every node derives from the transaction, the block or State belongs to
    the decode and traps, and is never installed as a scope around a syscall.
    B8 needs B10. Its host JSON callers do decode nested archives. For each
    caller, `B8-decode-refusal-defers` must say in its commit message whether
    the completed error's detail reaches committed bytes. Where it does, B8
    commits one ceiling-independent reason until B16 and tests the production
    caller under both ceilings (rulings 16 and 17, coordinator defaults of
    2026-12-12 that the owner may overturn).

  B8's audit (lane ivm, 2026-12-12) added one, which lands before B8:
  - B10: Core's JSON rule, `execution_attempt::json_decode_attempt_error`,
    defers every JSON resource limit that reaches it unscoped
    (`DecodeResource` with an archive, sequence, field, element or allocation
    limit, and `DecodeResourceLimit`), whatever set the limit. Three hand
    copies (`executor.rs` `read_permission_payload`, the trigger-argument
    value in `state.rs`, `alias/mod.rs` `permission_target`) and the
    address-resource arm of `block.rs` `parse_account_literal_with_world` do
    the same. A nested decoder can derive a limit from its own input and
    retire it before it returns: `InstructionBox`'s base64 JSON form decodes
    its frame under `canonical_decode_limits` of that frame. Every node
    reaches that refusal for the same bytes, so a deferral there would make
    every honest node retry the block that carries it, forever. B10 makes the
    JSON rule the Norito rule (`norito_decode_attempt_error`, through
    `json::Error::into_core_error`):
    - an allocator refusal defers;
    - a scoped refusal defers only if it belongs to the current observer's
      enclosing scope;
    - an unscoped limit defers only if a scope that is still live where the
      caller classifies has exactly that ceiling;
    - everything else, `DecodeResourceLimit` included, is the caller's
      completed error.

    A live budget owned by the observer can also change a verdict. On main
    exhaustion can deny a valid grant. B10 defers it and the grant succeeds
    when the budget recovers. Trigger and SNS internal errors can likewise
    become deferrals. None of B10's five edited callers decodes a nested
    archive from its production inputs. None of the five edited callers can
    receive a configured archive-ceiling error from production input.
    `MultisigPropose`'s instructions already reach the Norito rule through
    `into_core_error`.

  The Codex Astra 6.2 review of B10's export (2026-12-12; three blocking and
  three should-fix findings and a note) and the coordinator's rulings on it,
  each a coordinator default of 2026-12-12 that the owner may overturn:
  - B10 does not land as exported. It must also contain the review's F6 and F7:
    the AMX initialization test checks a bare `DecodeResourceLimit`, a completed
    `ForeignGenesis`, apart from a genuine live-budget refusal, which defers;
    the Sumeragi mutation gate's pytest guard
    (`pytests/scripts/test_sumeragi_mutation_gate.py`) recognizes the new
    delegation; each classifier assertion pins the specific limit and its value;
    a test covers the changed allocator reason; and `queue/router.rs`
    `account_matches_literal_or_encoded`, which maps every address resource
    error to `ActiveMemoryCapacity`, goes through the rule.
  - F1, the configured archive ceiling: Norito's slice decoders check the
    node-configured archive ceiling (`norito::core::max_archive_len`, which
    `irohad`'s `apply_norito_config` sets) before they check that the declared
    payload exists. A short frame that declares a length between two nodes'
    ceilings therefore completes `ArchiveLengthExceeded` on one node and a
    length mismatch on the other. B10 keeps that refusal a completed error,
    because a deferral would let one short forged frame stall every node that
    runs the same ceiling, the default included. The second review below sets
    B10's landing condition. A genuine payload between the ceilings cannot
    fit inside a block already decoded under the smaller one. An operator
    could still lower the ceiling below a value already in State.
  - `B16-norito-existence-before-configured-cap` (lane ivm, after B13 and series
    step 5): the seven slice decoders (`core.rs` `from_bytes`, `from_bytes_view`
    and `from_compressed_bytes`; `framed_decode.rs` `decode_from_bytes` and
    `decode_storage_bytes_bounded`; `lib.rs`
    `checked_frame_payload_with_archive_limit`; `core/fixed_frame.rs`) run
    **every input-derived check** before the node-configured ceiling (ruling
    16 widens B16). That includes payload existence and the frame-derived
    expansion allowance for compressed data. No completed error may depend on
    the node's configuration. Streaming readers return a distinct error
    because they cannot check existence in advance. Once the input checks
    pass, a configured ceiling refusal defers. `norito.md` changes in the
    same unit. B16 does not gate step 2 and is decided before any network
    qualification. Open item 50 records the alternative protocol bound.
  - F2 and F4 form `B15-multisig-recognizers-carry-refusals` (lane ivm, after B8
    and before B13; it lands before step 2). The multisig recognizers
    (`tx/authority_admission.rs`
    `instructions_allow_multisig_envelope_authority_with_selection`,
    `executor.rs` `execute_multisig_custom_instruction_if_present`) bypass the
    classifier: an allocator refusal during their JSON parse reads as "no
    multisig envelope", so a valid proposal from an authorized signatory without
    an account row is refused with `AccountDoesNotExist`, and in a user-provided
    executor the proposal falls through to ordinary custom-instruction
    rejection, where a node with the memory recognizes and executes it. The data
    model's `decode_instruction_envelope` (`iroha_data_model` `isi/mod.rs`)
    classifies its tolerant inner decode after its observer has closed. B15's
    recognizers return an attempt result that carries a deferral, under one
    observer over the whole multisig parse.
  - F3 goes to B12 (below).
  - F5 is an instance of open item 48: an instruction frame of length L whose
    nested sequence count exceeds its own canonical ceiling of 8L defers on a
    node whose unobserved outer sequence ceiling is also 8L, while a node with a
    wider ceiling rejects it. B13 fixes it at the source with one shared Norito
    helper for every base64 form, which observes the nested decode before it
    installs the limits the input derives, keeps an enclosing refusal matchable
    and keeps an inner one retired, and with an equal-ceiling control.

  **Second review of `B10-input-decided-json-refusal-is-a-verdict`.** F6 is
  closed. All four corrections are required before B10 lands (rulings 16 and
  17, coordinator defaults of 2026-12-12 that the owner may overturn). The
  third review covers the changes since this review.

  - F1 requires one short frame declaring 64 MiB plus one byte, tested in an
    isolated child process under 64 MiB and 128 MiB ceilings. Exercise
    the production `read_permission_payload::<InstructionBox>` and four
    production handlers, `state::trigger_args_json_refusal`,
    `alias::alias_permission_json_refusal`, `block::account_literal_refusal`
    and `queue::router::account_pattern_refusal`. Each must take the same
    branch and yield the same verdict class under both ceilings. Compare
    committed bytes for the executor, block and router for exact equality.
    Pin the differing trigger and SNS internal diagnostics under `TODO(B16)`.
    One test build must revert all five callers together and show that the
    test detects all five reversions.
  - Ruling 17 adopts P1. Delete `completed_json_error`. B10 normalizes
    nothing. The JSON classifier sees the error without the bytes, so even
    ruling 16's narrower proposal to normalize only a missing payload cannot
    work there. `ArchiveLengthExceeded` can also reflect an explicit caller
    bound or compressed expansion. A wider decoder may report
    `TotalAllocationExceeded` instead of `LengthMismatch`. The decoder
    ordering change stays in B16.
  - Finish F7 by checking the exact resource cause and ceiling in both
    the observed and unrelated-scope cases. `Rejected(_)` alone is too weak.
  - B10's message must describe the changed grant, trigger and SNS outcomes,
    distinguish the short outer frame from nested decoding and name the
    production callers the tests exercise.

  B5's export leaves two sites that read a local encode refusal
  (`EncodeRefusal::Allocation` or `EncodeWork`) as a verdict; the spec lane's
  ruling at the coordinator's request (2026-12-11):
  - B9, a further local-refusal unit: the genesis checks map every
    `verify_signature` error to an invalid signature, so a node that runs out
    of memory reports a valid genesis invalid. Each keeps the typed cause, as
    B3 does for an unavailable implementation at the same sites: a local
    refusal defers (genesis is not recorded as invalid and is retried), and
    `NoCanonicalEncoding`, which every node finds, stays the invalid
    signature. It needs B5's typed refusal (landed, `152f4721a9`). The Core
    sites, `block.rs` `AuthenticatedGenesisOutputSource::transaction_for` and
    `authenticate_genesis_block_intents`, are in B3, which edits them anyway.
    B9 is its own commit on top of B3 (`B9-genesis-refusal-typed-cause`, lane
    b3, not landed): the data model's genesis readers keep a local encode
    refusal as `GenesisReadError::MessageUnencoded`, through
    `GenesisReadError::from_transaction_signature` (which B3 adds) and
    `authenticate_signed_genesis_v1`, including that function's re-encode of
    the block wire; and their consumers keep it: Core's
    `genesis_read_attempt_error`, the genesis child runtime, startup's
    `apply_genesis_with_fastpq_target` (the review's finding F2, below), the
    irohad AMX ledger and private settlement. B9 lands before step 2
    (ordering below).
  - Corrected 2026-12-12 (ruling R-b3-1, the coordinator): B9 leaves the two
    provider-admission genesis checks (`query/provider_admission.rs`
    `authenticate_genesis_record`, `provider_admission/originals.rs`
    `read_matching_originals`) unchanged; batch 13 placed them in B9. Both map
    every failure into the module's one error, the unit
    `ProviderAdmissionErrorV1` ("native provider admission unavailable"), into
    which the module already maps every other local refusal (the allocation
    reservation, the decode-limit scope, Kura reads), so no caller can tell an
    invalid record from a read this node could not finish, and typing the cause
    at the two sites alone changes no answer. Some consumers read that error as
    a refusal, for every admission read failure: Core's `provider_ingest_source`
    answers rejected, Torii's storage-token issuance answers 403, and Torii's
    `AdmissionRegistry::entry` and `retains_identity` answer "not admitted". The
    fix is a later unit, `B11-provider-admission-typed-refusal`: the module's
    error tells a completed rejection from a deferral, and those consumers
    answer the route's deferral for the second. No block verdict depends on it,
    so B11 does not gate step 2; it lands before any network qualification
    (coordinator default, 2026-12-12; the owner may overturn it).
  - Ruling R-b3-2 (the coordinator, 2026-12-12):
    `authenticate_genesis_block_intents` hashes the entrypoint Merkle root and
    the DA proof-policy bundle with `HashOf::new`, which panics on a refused
    encode (it is an `expect` over `HashOf::try_new`). Both become
    `HashOf::try_new` mapped to the typed local cause, inside B9 if the change
    stays within those two sites and their direct callers, and otherwise in
    B12. It does not stay there (lane b3, checked against the code): the
    function's first encoding under a caller's encode-work scope is the block
    hash its genesis signature check reads (`SignedBlock::hash`, then
    `BlockHeader::hash_consensus_projection`, an unmemoized `HashOf::new`),
    and the DA bundle commitments follow, so a test that shows the deferral
    needs a fallible header hash in the data model. The change is therefore in
    B12, and B9 leaves these sites alone. The hazard is latent: lane b3 found
    no production caller that runs genesis authentication under a metered
    encode scope.
  - An accepted limit: the sealed-reveal replay-membership reader (`tx.rs`
    `sealed_reveal_authenticated_at_block_start`) stops the node on such a
    refusal. Reading it as "unauthenticated" would make this node commit a
    replay membership other nodes do not; the panic stops the node before it
    commits anything, and a restart retries the block. The membership's funded
    append already stops the node on the same condition, so a deferral at the
    reader alone would change nothing: both would have to carry one through
    block-start replay membership, a change to that path rather than to a
    mapper. The refusal is node-local: this node lacks the memory or encode-work
    allowance to re-encode a reveal its block already holds. B5's export marks
    the site with a `TODO(account-id cutover)` naming the limit.

  The Codex Astra 6.2 review of B3's export (2026-12-12, four blocking and five
  should-fix findings) and the coordinator's rulings on it:
  - B3 does not land as exported. It must also contain:
    - F4: Torii's DA ingest (`authenticate_da_ingest_request`) checks the
      ingest and pin-scope signer sets against Core's owner rule
      (`check_pin_owner_witnesses`) before it persists anything. A 2-of-2
      owner's request that only one member signed was persisted and then
      refused by Core on every retry, which Torii answered 503. Torii now
      refuses it first (403). After a completed queue refusal, Torii releases
      the stored pin intent before answering 422. Transient queue failures
      remain retryable (503). The second review below covers failed release.
    - F5a: a pin whose verifier this node lacks carries its crypto deferral
      past every check that the node can still decide (the proof policy, the
      confidential digest, the time, the signatures), so the node reports
      `ProofPolicyHashMismatch` as a node with the verifier does.
    - F5b: block validation checks a pin's network before its owner, the
      order of section 9.4.
    - F7: native Kura replay (`state/da_hydration.rs`) refuses a body whose
      DA bundle hashes differ from its header before projecting it, as
      portable replay does. This is the precondition of ruling (i) (section
      9.4): apply may skip a committed intent's signatures only because every
      caller reads a certified body.
    - F8: the review found that the probes counted calls to Torii's and Core's
      wrappers only, and that finalization verified authenticated witnesses
      again. Finalization now uses the witnesses it authenticated
      (`VerifiedPinIntent`) without verifying them again; the World and Kura
      tests use corrupted signatures, so any verifier call, counted or not,
      would drop the pin; and the lane classifier gets a capability seam, so its
      deferral arm runs in a build that has every backend.
    - F9: pairing each pin with its commitment is linear for canonical
      bundles (`PairedRecords`) and keeps the first-match error order for
      malformed ones.
  - F2 moves to B9 (above).
  - F1 and F3 form a new unit, `B12-unavailable-implementation-residual` (lane
    b3, after B9):
    - F1: where a public key is decoded, a build without that algorithm's
      parser reports a valid object malformed (`sumeragi/payload.rs`
      `decode_prepared`; the keys a genesis registers, in
      `authenticate_signed_genesis_v1`), returns `InvalidData` (the proposal
      queue's `Loaded::open` and `accept_relayed_da_proposal_candidate`),
      answers 400 (Torii's `JsonOnly<DaIngestRequest>`), or on a cold read
      marks valid storage corrupt (`kura.rs` `get_block_inner`). Each boundary
      classifies the original refusal with
      `UnsupportedImplementation::from_public_key_decode_error` first.
    - F3: a signature or key whose length the protocol fixes is refused on
      that length before a backend is required (`signature/mldsa.rs`
      `verify_with_context`, `public_key_decode.rs` `validate`), so a build
      without the backend does not defer forever on bytes every build
      refuses.
    - R-b3-2's change (above): `HashOf::try_new` for the entrypoint Merkle
      root and the proof-policy hash, a fallible consensus hash of the block
      header for this caller and fallible DA bundle commitments, with a test
      that sweeps the encode-work allowance.
    - The second B3 review's note (ruling 20, coordinator default of
      2026-12-12, which the owner may overturn) extends B12's commitment work
      to `da_hydration.rs`. The Merkle calls in `build_da_indexes_from_kura`
      reach leaf encoders that use `expect`. Make those encoders fallible so
      local encode exhaustion can defer the rebuild.
    - The B10 review's F3: `sccp/governance.rs` `operator_account` refuses a
      valid genesis operator whose key parser this build lacks (it returns
      `UnsupportedFeature`, which the JSON classifier completes as an invalid
      operator), and `block.rs` `parse_account_literal_with_world` reads
      `UnsupportedImplementation` as absence. Both keep the typed
      `CryptoImplementationUnavailable` deferral (coordinator default,
      2026-12-12; the owner may overturn it).

    Every build containing `iroha_core` has every backend (below), so F1 and
    F3 are defence in depth. B12 does not gate series step 2; it lands before
    any network qualification.
  - F6 is not required. The data model's DA signers sign with any key for a
    multisig owner (section 5.1). The review read the policy from the owner's
    ID, which the ID still carries on main; from the flip it carries none, so
    no signer can tell a member's key from a stranger's there. Torii (F4) and
    Core (DA2, section 9.4) check membership against the owner's controller
    record before any signature work, so a stranger's signature is refused
    before it is verified.

  **Second review of `B3-crypto-unavailable-genesis-da`.** F5a, F5b, F7 and
  F9 are closed. F4 and F8 remain partly open. Ruling 20 requires (a) to (g)
  before B3 lands, subject to the exception in (g). Each is a coordinator
  default of 2026-12-12 that the owner may overturn. The separate Merkle
  note goes to B12 above.

  - (a) In `da/proposal_queue.rs`, classify two failures as completed
    refusals so Torii releases the stored pin. One is a different record
    settling the same primary-lane tuple (unmarked `AlreadyExists`). The
    other is an offer that alone exceeds the 1 MiB journal limit
    (`Loaded::replace` returns `WouldBlock` even on an empty queue).
    Changeable policy, gaps and occupied capacity remain retryable. An exact
    retry of a committed record succeeds.
  - (b) Torii's `finalize_duplicate_da_pin_intent` checks the stored owner's
    binding before comparing retry identities. Release a definitively invalid
    pin even if stored before B3, so a corrected A+B retry for a 2-of-2 owner
    does not get 409 against a stored A-only signer set.
  - (c) Construct `VerifiedPinIntent` from the verified witnesses and bind it
    to their commitment digest. Empty copyable tokens cannot establish that
    binding. Count actual signature verifier calls through finalization.
    Torii checks each submitted set once. B3's message must identify Core's
    independent recheck on enqueue in `State::enqueue_da_proposal_candidate`
    through `validate_da_proposal_pins`.
  - (d) Core's `witnesses_satisfy_controller` requires distinct keys within
    each of the two sets before either signature check. Scope `[A,A]` cannot
    count A twice for a 2-of-2 owner. Torii applies Core's single-key rule
    too. An empty primary set fails owner binding (403).
  - (e) Serialize writers and `release_da_pin_intent` per slot. Compare and
    unlink under the same lock, then sync the directory. Retry a failed
    unlink without reporting the pin released.
  - (f) Publish the Taikai readiness marker only after successful enqueue.
  - (g) Torii's `authenticate_da_ingest_request` carries a missing-backend
    deferral through scope adjudication so an invalid scope receives 401 on
    every build. If that change cannot stay within this function, B3 must
    state the known limit and move the work to
    `B11-provider-admission-typed-refusal`.
    B3's message must also distinguish differing completed diagnostics from
    differing verdicts. For example, builds can disagree on which signature
    set failed while both reject.

  Lane ivm found a further state-derived scope while re-cutting B8:
  - `B13-state-derived-scope-refusal-is-a-verdict` (lane ivm, after B15): a
    decode scope whose ceiling comes from committed State is the same on every
    node, so exceeding it is a verdict, never a deferral. The first site is
    `smartcontracts/isi/asset_fi_context.rs` `within_limits`: it installs a
    decode scope whose limits derive from the frozen FASTPQ output ceiling
    (`asset_fi::assertion_encoding_ceiling`, read from
    `fastpq_source_policy`), and Core's rule classifies that scope's refusal
    as an enclosing budget, a local deferral. If an FI assertion can exceed
    the ceiling, which nobody has shown either way, every node would defer it
    forever. That contradicts the rule B8's module states.
  - Open item 48: a parse that no observer watches, under a node-local outer
    scope whose ceiling equals the inner one, can have a forged inner length
    absorbed by the outer layer. It stays open (coordinator default, 2026-12-12;
    the owner may overturn it): B13 fixes the instance the B10 review found (F5,
    above); lane ivm then lists every unobserved parse under a node-local outer
    scope that installs an inner scope derived from its input; and the
    coordinator decides the rest before any network qualification.
  - Lane ivm's two query notes, outside the consensus path, form
    `B14-query-decode-resource-classification` (the above-Core lane, after
    `1b-torii-handler-work`; it gates network qualification, not step 2;
    coordinator default, 2026-12-12; the owner may overturn it): Torii's JSON
    resource mappers (`lib.rs`, `explorer.rs`, `utils.rs`) answer every JSON
    `DecodeResource` with `GasBudgetExceeded` (429), also a limit the input
    decides; and Core's FX corridor registry (`world.rs`) and the
    ordinary-iterable asset queries map `is_decode_resource_limit()` to
    `CapacityLimit` after their own scope has closed. Both are query answers,
    never block verdicts.
  - `ParseError::UnsupportedImplementation` depends on the build's algorithm
    set and is no resource refusal, so it is not in B8.

  They land as separate commits stacked after series step 1, not in the
  witness commit, each with a regression on the real refused input and a
  statement of what two honest nodes then do. The call-site part of finding 1
  is in step 1: a failed batch with no established failing equation gives no
  member a negative verdict (section 5.3, batch prechecks). Core established
  that every build containing `iroha_core` has every crypto backend:
  `iroha_core` depends on `ivm` unconditionally, `ivm` enables `iroha_crypto`'s
  `node-crypto` and `sm`, and `node-crypto` is `application` (with `pqc`),
  `consensus` (with `bls`), `gost` and `sm`. In shipped nodes, therefore, the
  unavailable-implementation paths of B3 are defence in depth. For the owner:
  Codex's verdict counted these findings as blocking series step 1, and the
  coordinator ruled otherwise.

  Ordering, adopted from round 3B: every local-refusal unit and unit 1b land
  before any network qualification (the four-validator proof, Taira's genesis
  qualification). The units that can change a block verdict include B2 (a
  node-local JSON parser refusal becomes a committed transaction-limit verdict),
  B5 (panics under an exhausted encode budget in block preparation), B8 (a
  node-local decode refusal becomes a committed IVM trap) and B15 (an allocator
  refusal in a multisig recognizer becomes a committed refusal). B10 corrects
  both kinds of error. It defers live-budget refusals and, like B13, turns a
  deferral every node would reach into a completed verdict. A local-refusal
  unit may land after step 1 as its dependencies allow, also before unit 1b.
  Unit 1b and the local-refusal units land before step 2 (section 9.4 gives
  the reason for B5) with four exceptions. These gate network qualification
  (coordinator defaults, 2026-12-12; the owner may overturn them): B11 and B14,
  which change route and query answers and no block verdict; B12, defence in
  depth; and B16, which follows step 5. Dependencies: B9 after B5 and B3; B10
  before B8; B11 and B12 after B9; B15 after B8; B13 after B15; B14 after
  `1b-torii-handler-work`; B16 after B13 and series step 5; unit 1b after B3.
- Series step 1, round 3B: the pre-commit review of the compiled step 1 was
  done by two independent Opus 5.5 reviewers, one for Torii, the daemon, the
  CLI and the clients and one for the Core and data-model delta, not by
  Codex, which was unavailable for this round. Both found that step 1 can
  land. Their findings are B6, B7, unit 1b's evidence-lookup site, open item
  33 and the private-settlement route of section 5.3.
- Unit 1b, review of the exported candidate (an independent Opus 5.5 reviewer,
  2026-12-11) and the coordinator's rulings on it, recorded in sections 5.3 and
  9.4:
  - F1: the candidate did not implement D1's owner pairing. Its identity, depth
    and receipt accessors trusted the caller to pair a proof with the matching
    candidate's metadata, and the block-input proof was copyable and could be
    minted anywhere in the crate. No production path was found to mispair them.
    Ruled: the rework implements D1 as written.
  - F2: the candidate's block gate also preceded checks that read no input (the
    DA proof policy, the confidential feature digest, the parent's time and the
    time floor). A block with such a fault and a locally deferring input was
    deferred where it had been rejected, and one with an unavailable parent
    history and a refused input was rejected where it had been deferred. Ruled:
    the gate runs immediately before the first read of an input's identity,
    depths or evidence. No outcome flips between acceptance and rejection.
    Ruling 13 adds D2(c), a foreign header Merkle root above height 2, to
    D2(a) and (b) (coordinator default of 2026-12-12, which the owner may
    overturn). Only those three cases allow rejection to become deferral.
    Unit 1b's review checks that all three resolve to rejection when the local
    cause clears.
  - F3: under Norito metering the candidate ran the depth parse and the L
    measurement on pool workers, outside the caller's budget. Ruled: on the
    caller's thread (D2).
  - F4 and F6: accepted changes, recorded in D3 (a refused re-gossip of a known
    transaction) and D4 (value equality over the whole envelope).
  - F5: gossip hashed sealed and ballot entrypoints before any check. Ruled: L
    first for every entrypoint kind, and a sealed reveal's inner transaction
    gated before its identity is derived (D3).
  - F7: the counters saw only the derivation helpers, and three of the four
    paths had no positive control. Ruled: the regression standard of section
    9.4.
  - F8: Torii routes beyond the two submission handlers. Ruled: the route scope
    of section 5.3, with one exception, open item 40.
- Series step 3, after the independent reviews of its object witnesses and of
  KAGEMUSHA (2026-12-11), the coordinator's rulings:
  - Every SDK parser of the onboarding receipt, the Python faucet path, the
    JavaScript contract deployment manifest and the SDK Musubi codecs change in
    step 3 with the objects they read or write (sections 6.7 and 9.4).
  - The Musubi publication service binds its ingress broker's policy at
    construction in step 3, and its configuration and journal binding carry it
    (section 6.2).
  - The changed KAGEMUSHA exports, request structs and JNI methods are renamed
    at step 3: open item 42.
- Series step 4, compiled and tested in box `s4` (2026-12-11), and the rulings
  on it:
  - The fee quote and charge for record gas (section 7.1): the spec lane's
    ruling at the coordinator's request. The draft's rule for contract code
    stands; the draft must quote a `MultisigApprove` only when it executes the
    proposal, quote nothing for a `MultisigPropose`, and give the generic
    carrier the same bound as the other contract code.
  - The Taira selection pins fail from step 4: the coordinator's ruling (a) of
    open item 26, recorded in sections 9.1 and 9.2.
  - The baseline instruction layout rows that the cutover alone moves (series
    steps 3 and 4 and the flip): the coordinator's ruling of open item 41.
  - `/v1/multisig/spec` assembles the spec from the controller record and the
    multisig state; its loader keeps the binding `spec.account_id() == account`
    and drops the `multisig/spec` metadata comparison, and the SDK readers
    follow at step 6 (section 7.3): the coordinator's ruling, with the
    above-Core lane as Torii's owner and the independent review of step 4.
  - A refund to an SCCP sender without an account row re-registers a multisig
    sender from its kept record: open item 43, the spec lane's ruling at the
    coordinator's request after the independent review of step 4.
  - The panic-recovery inventory, stale on main for other reasons, is re-pinned
    once in phase 4, and each step's lane names the new boundaries it adds; the
    Lean anchors are refreshed in each step's commit (section 9.1). The
    coordinator's ruling.
  - The SDK multisig builders are knowingly behind from step 4 to step 6, and
    the controller reads (`FindAccountController`, the inspection and account
    `controller`) land at step 6 (section 9.4).
  - Every account read carries account inspection's three-state `controller`
    object, decided per row and never `null` (section 7.1): the coordinator's
    ruling on the step 6 lane's question.
  - The baseline storage layouts, red on main before the cutover moves them:
    open item 44, the coordinator's ruling for the local candidate; the drift
    already on main is the owner's decision.
  - The stored multisig policy bound, 262,144 encoded bytes, with a 1 MiB floor
    on `max_tx_bytes`: open item 45, the spec lane's ruling at the coordinator's
    request; it lands with step 4.
  - DA ingest by an off-chain signing key for a multisig owner reads the owner's
    controller record from committed State from step 4: open item 22, the spec
    lane's ruling at the coordinator's request.
  - Rulings 21 to 23 on step 4 are coordinator defaults of 2026-12-12 that
    the owner may overturn.

    - (21) `iroha.register` and `RegisterSmartContractCode` are expected red
      from step 4. The fixture repair and two-row diff belong to regeneration
      and the final report respectively (section 9.1, item 41).
    - (22) Step 4 may add `World::insert_account_controller_for_testing`
      only under `cfg(any(test, feature = "iroha-core-tests"))`. It must call
      the production `record_account_controller`, document that fact and
      have a test that refuses a record over the stored-policy bound.
    - (23) Use the DA3 variant based on B3's final export (section 9.4).
  - Two of step 4's policy-bound tests (`multisig/tests/policy_bound.rs`, which
    grow an ML-DSA-87 and an Ed25519 policy to the bound) ran for more than 95
    minutes in box `s4` without finishing: before the flip a multisig ID embeds
    its policy, and every rekey renders the ID of about 260 KB as I105 text (the
    role suffix, the permission JSON and the retail-fee digest). Step 4 ships
    both with `#[ignore = "TODO(account-id cutover)…"]` (coordinator default,
    2026-12-12; the owner may overturn it) under four conditions: the flip
    commit removes both ignores and restores the ML-DSA-87 test's entry in
    `specs/zk_resource_contract.json`, whose checker refuses an ignored test;
    the regeneration ledger lists both as ignored at step 4 and restored at the
    flip; step 4's commit message says so under Testing; and one small Ed25519
    multisig rekey test in the same file runs at step 4.
- Series step 6 (Q-S6-5 to Q-S6-8 and the SDKs). Each ruling is a coordinator
  default of 2026-12-12 that the owner may overturn.
  1. Q-S6-5: on `GET /v1/accounts/{account_id}` and the internal
     `/v1/internal/accounts/{account_id}`, the `controller` status is decided
     against the route's own bound, which is node configuration. Two peers with
     different bounds can answer `recorded` and `too_large` for the same record,
     and the App API's fan-out then answers `409 route_conflict`, which a test
     pins (section 7.1). The alternative is a protocol constant for these two
     routes (open item 52).
  2. Q-S6-6: section 9.1 gets the Connect fixture rows, expected red from step
     6: `fixtures/connect/session_vectors.json`,
     `fixtures/connect/relay_frames_v1.json` and Torii's captured witness frame
     `bounded_request_witness_frame_identity.v1.json`. Q-S6-6b (ruling 19)
     assigns both Connect files to `regen-connect-vector-producer`, a
     separate Rust fixture producer with `--check` after step 6. Only the
     Torii observation is recaptured.
  3. Q-S6-8 (ruling 18) revises Q-S6-7 option (a). Step 6 raises
     `torii.connect.frame_max_bytes` from 64,000 to 96,000 bytes. Tests
     check that the largest single-key Approve fits and that the default
     plus relay overhead fits the P2P Connect cap (section 6.4, item 51).
  4. Ruling 27 accepts the step 6 SDK multisig builder API break with no
     alias. JavaScript's `MultisigSpecBuilder` (JS-37) takes a threshold
     and weighted public keys through `setThreshold` and `addMember`, with
     `removeMember`, `hasMember` and `setTransactionTtlMs`. Remove
     `setQuorum`, `addSignatory` and `removeSignatory`. Every SDK reference
     to the Connect frame default, including tests, uses 96,000 bytes.
- What step 1 cannot regression-test, and why: "unavailable, then denied, in
  one bundle" and the lane executor's missing-backend case cannot be
  constructed, because every build that contains `iroha_core` has every
  crypto backend (above). The order was checked by reading:
  `ensure_signing_allowed` refuses on policy for every referenced member
  before it checks any implementation.

The spec lane's rulings in this revision, with Codex's recommendation where it
was asked:

- The `MultisigRegister` foreign-anchor path and its rekey are deleted at
  series step 4, under every selection (section 7.3). Codex recommends the
  same: section 9.4 assigns registration to step 4, the embedded controller
  already lets the named ID be checked before the flip, and neither Taira's
  fresh genesis nor Minamoto's one-time import needs the old behaviour.
- The native provider-attestation adapter's approval pin becomes a domain
  hash of the completion signer's `AccountId` (section 6.2). Codex recommends
  the same: the pin names the approver the deployment trusts, so a change of
  approver must change it, while the journal policy digest covers settings
  that stay fixed across a signer rotation. Codex also agrees that
  `observer_transactions` takes the observer's key.
- The Musubi compact release envelope rebuilds its transaction from the
  carried witness through a data-model builder that decodes no unused member.
  That follows from section 5.3; it is not a new rule (section 6.2).
- Generated stream-token gateway roles are single-key accounts; that follows
  from irohad's runtime rule and adds no restriction (section 6.2).
- The client's faucet discovery refusal stays, and the onboarding receipt's
  shared vector carries the key only inside `receipt_json` (section 6.2).
- New size bounds admit every key or policy their accounts can have: the
  KAGEMUSHA key frame (1,024 bytes; KAGEMUSHA accounts are single-key Ed25519 by
  an existing rule, section 6.5), the bridge's 4,096-byte policy frame (only a
  1-of-1 Ed25519 policy can be finalized, section 6.7), the Musubi binding's
  controller fields (8 KiB, the bound Musubi already applies to an account
  identity that embeds its controller, section 6.2) and
  `ACCOUNT_FAUCET_POLICY_MAX_BYTES` (24 KiB, the SM2 ceiling, section 6.3).
  Torii's canonical-request policy bound is the stored-policy bound (256 KiB,
  open item 45), so it admits every policy a record can hold.
- A finish retry of a promoted KAGEMUSHA runtime reads no key, because it
  authorizes nothing (section 6.5).
- Minamoto, from the Minamoto lane's choices (commit `d8bac65972`): `T`'s
  account rows are in new-ID order; a version 2 recipient that is not the
  canonical spelling, a protocol ID or a single-key ID with an unassigned
  curve goes to review; so does a recipient with surrounding whitespace; an
  applied claim with an unreadable hash is listed, never dropped; only applied
  claims count as consumed (open item 20 keeps the question); the adoption
  release builds with `pqc`, `bls`, `gost` and `sm`; the contract-subject field
  is the address text; the version 1 parser lives in the data model until the
  flip (sections 6.10 and 9.3).
- Minamoto, from the Codex Astra 6.2 review of the Minamoto lane's two units
  (2026-12-12, ten findings; neither lands as exported) and the coordinator's
  rulings on it (coordinator default, 2026-12-12; the owner may overturn it):
  the adoption import crate lands only in the flip commit, as the move of
  section 9.3.6, never on main before it; unit `minamoto-claim-properties` must
  also contain the review's F1 to F5 and F9 (section 9.3.5). The crate's
  draft for the flip must contain F6 to F8 (sections 9.3.4 and 9.3.6). The
  claim application must durably reserve a burn before it pays it (section
  9.3.1, blocker 1). The second review of
  `minamoto-claim-properties` requires all fixes in section 9.3.5, plan step
  1, including current exclusions in both claim paths, and a third review
  before landing (coordinator default of 2026-12-12, which the owner may
  overturn).
- Corrections that record behaviour the design already required: section
  6.6's lowering, trap and C10 carrier statements; section 9.1's gas schedule
  wording; section 7.3's signatory index and `Register<Account>` order; and
  the section 5.3 rules from the series 1 review (cached evidence, preparation
  after L and A, one pre-signature validator for batches, Torii's checks after
  the common ones, the generic carrier's L and policy, fixed rejection text,
  lane deferral).

The spec lane's rulings on the flip draft's open points (2026-12-11,
`flip-open-points.md` section A), for owner review; open item 39 holds the one
that needs the owner:

- `account::prepared_decode` goes whole in the flip commit, not reduced. The
  reduced module the flip draft kept (a unit `ControllerCustody` that always
  belongs, budget parameters it ignores, an error variant nothing raises) is a
  compatibility shim over the plain decoder, which `AGENTS.md` excludes, and the
  flip already edits every consumer crate (section 4).
- `AccountController::account_id()` returns
  `Result<AccountId, CommitmentInputError>`; the draft's `expect` for a wiped
  key was a panic in a data-model accessor (section 4).
- Confirmed from the draft: `AccountId` and `AccountAddress` are not `Copy` at
  the flip, and enums that hold an ID allow `variant_size_differences` (section
  4); section 3.2's preimages need no address-side controller codec, so it is
  deleted at the flip (sections 2.3 and 4); a bare `AccountId` frame carries
  flags `0x00` (section 2.3); the encoders that can no longer fail, the JSON
  literal reservation, the account checks every ID passes and the CTAP2 encoding
  go in phase 4 (sections 6.10 and 9.4); the flip commit contains no signer
  stand-in (section 9.4); key-admission tests compare with `AccountId::new(key)`
  (section 6.7); phase 4 pins the contract-subject and route-escrow bytes
  (section 6.8); tests forge a non-binding witness through JSON (section 10).
- Corrected from the draft's recommendation: the Musubi account bound cannot go
  in step 3b, because before the flip a Musubi identity still embeds its
  controller, and `MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1` stays as the bound
  of the binding's controller fields (section 9.4, phase 4).
- Corrected from a build of step 5 in box `s3`: the generic carrier hash moves
  at step 5, because its descriptor embeds the ABI V1 surface descriptor whole;
  sections 6.6 and 9.4 said it did not, from a count of the carrier's own
  syscalls.

Owner decisions still needed. One entry each; the numbered items after this
list hold the evidence.

- **Item 32, "Preparation follows L and A": where it lands.**
  - Question: whether the rest of section 5.3's preparation rule lands inside
    series step 1, directly after it, or not at all.
  - Facts: after Codex's round 3A review, the step 1 patch set performs no
    key decode, signature verification, evidence use or allocation
    proportional to the witness before L and A; Core's admission-work probe
    tests and the data model's counting-allocator target
    (`iroha_data_model/tests/authority_witness_allocations.rs`) pin that.
    Identity framing and hashing, metadata JSON depth parsing and the evidence
    lookup still precede L on Torii-facing decode and on shared, gossip and
    block preparation, exactly as at the base commit. Moving them is a reorder
    of about 1,000 to 1,500 lines (unit 1b's D1 to D4, section 9.4). Codex
    re-graded this remainder from High to Low resource hardening, found no
    input on which two honest nodes differ because of it, and found that it
    bypasses neither witness binding nor bundle presence.
  - Options, with the risk Codex states for each: (a) inside step 1, which
    meets the written order at once but adds the reorder's review risk to the
    witness cutover; (b) its own commit after step 1, which keeps the
    reorder reviewable on its own, at the risk that the interim deviation from
    section 5.3 becomes permanent (step 1 must still refuse a foreign witness
    and a wrong bundle on every fast path); (c) narrow the section 5.3 bullet
    to what step 1 does, which keeps a bounded pre-authentication cost
    indefinitely and needs a canonical-frame cap proven on every eligible
    path, CPU and peak-heap measurements for metadata-heavy inputs, and
    counters proving no early evidence lookup, witness-key decode, signature
    verification or witness-proportional scratch (shared hashing materializes
    the witness and bundle buffers today). For blocks, D2 (the per-input gate
    before block-level checks, as section 5.3 reads) or D2' (block-level
    identities first, which needs an explicit exception in section 5.3).
  - Recommended: (b) with D2, by Codex, which says step 1 may land first on
    this finding.
  - Provisional ruling (coordinator, for owner review): (b) with D2, as unit
    1b after series step 1 and before step 2, with local-refusal units free
    to land in between (section 9.4). Under D2 a block with two
    faults can report the per-input refusal (for example the limit error)
    where it reported a block-level one (for example `DuplicateTransactions`).
    Only D2(a) to (c) allow a rejection to become a deferral, which must
    resolve to rejection (unit 1b review, F2 above).
  - Blocks: nothing under the provisional ruling; under (a), the landing of
    series step 1; under (c), the section 5.3 text and its evidence.
  - Meanwhile: step 1 lands the part of the rule that the witness touches,
    and unit 1b is designed (D1 to D4).
- **Item 21, record gas for writes that depend on State.**
  - Question: how write 2 inside `MultisigRegister` and the State-computed
    write 4 are charged; whether record gas counts toward
    `gas_limit_per_block`; and whether it is intended that record writes
    outside a signed fee meter (a data or time trigger running `AddSignatory`)
    reserve and pay nothing for record gas, as under the step 4 draft.
  - Options: (a) a payload-independent bound per instruction; (b) a
    transaction-level charge like write 3's. Separately: count record gas in
    the block check, or not.
  - Recommended: (b), with record gas counted in the block check as separate
    `u128` components, by Codex, the coordinator (applied provisionally) and
    the spec lane: transaction size and member limits bound aggregate work
    only coarsely (a short `SetAccountQuorum` can write a policy close to
    `max_tx_bytes`, and several fit in one block). None recorded for
    triggers.
  - Blocks: the form of `enforce_transaction_gas_fits_block` and the step 4
    gas goldens.
  - Meanwhile: step 4 is drafted with (b) and record gas counted toward the
    block as separate components; `CONTROLLER_RECORD_GAS_COUNTS_TOWARD_BLOCK =
    false` (`executor_execution_fee.rs`) would stop the count and skip the
    reservation's block check, leaving the fee basis unchanged.
  - Quote and charge: ruled in section 7.1 (spec lane, at the coordinator's
    request, 2026-12-11); the declared gas limit is the bound for writes made by
    contract code.
- **Item 25, the `baseline_v1` evidence.**
  - Question: how the anchor-captured corpus is carried through the ABI move.
  - Options: (i) hybrid substitution and re-execution with an allowlist;
    (ii) full recapture from the cutover commit; (iii) retire the baseline
    engine at the fresh genesis.
  - Recommended: (i), by the coordinator and Codex; (ii) by the s5 lane.
    Codex's reason: (ii) makes the whole oracle a regression pin, so a cutover
    bug could become the expected answer, while (i) keeps independent
    expectations wherever a change can be derived; (iii) needs separate
    decisions on C10 qualification, genesis authority, raw IVM execution,
    Kotodama's default target and the BOI lab network.
  - Blocks: the baseline_v1 rows, red from series step 5, and phase 4.
  - Meanwhile: step 5 lands with those rows red and the frozen fixtures,
    capture script and anchor assertions untouched.
- **Item 14, derived accounts without a State source.**
  - Question: gas custody's field (the genesis key), the reserve accounts'
    field, and the oracle reward pool and slash receiver.
  - Options: gas custody (a) the key from block 1, authenticated against the
    predecessor's trust anchor, or (b) adoption blocked; reserve field
    `encode_canonical(R(operations))` or the predecessor encoding; oracle
    accounts (A) stay unsignable single-key IDs or (B) become protocol
    accounts of two new domains.
  - Recommended: the reserve field `encode_canonical(R(operations))`, by the
    spec lane, because section 9.3.2's rule and the owners that recompute it
    after adoption use it. None recorded for gas custody or the oracle
    accounts.
  - Blocks: `D`'s entries, so adoption (section 9.3.1, blocker 3).
  - Meanwhile: the import's reference code enters State-sourced and candidate
    rows.
- **Item 15, untyped account values and native rows.**
  - Question: for each value set at `H`, how it crosses.
  - Options: decode it with its owner's type and re-key it, as a named
    exception to I12; or remove it before `H` and set it again after adoption.
  - Recommended: none until the State inventory (item 19) shows which are set.
  - Blocks: adoption.
  - Meanwhile: nothing depends on it before the State dump.
- **Item 16, stored records that stop verifying.**
  - Question: the remedy for every class of section 9.3.4 found non-empty.
  - Options: the remedies section 9.3.4's table proposes per class.
  - Recommended: those proposals, by the spec lane.
  - Blocks: adoption. The import refuses while a remedy is open, and it refuses
    a checkpoint that holds retained `Oracle/` rows until the owner authorizes
    their deletion (the ruling on the Codex review's F8, section 9.3.4); on main
    the data model's `store_verdict` refuses the classes whose rule is open and
    lists the `Oracle/` rows for deletion.
  - Meanwhile: the State inventory.
- **Item 17, readers of blocks at or below `H`.**
  - Question: what `AdoptionRecordV1` carries for them.
  - Options: the record carries the epoch context, instance, root scope,
    schedule, crypto policy and consensus mode, or each reader takes them from
    State.
  - Recommended: the proposal in item 17, by the spec lane.
  - Blocks: the adoption release's reader changes.
  - Meanwhile: the series and the flip.
- **Item 20, the claim plan.**
  - Question: the claim pause height, the version 1 issuance end, how manual
    review runs, version 1 remarks after the issuance end, and whether claim
    consumption becomes consensus state.
  - Options: as listed in item 20.
  - Recommended: the claim tool's conservative calls, by the Minamoto lane,
    until the owner decides. None recorded for the heights or a registry.
  - Ruling (the coordinator, 2026-12-12), in effect unless the owner decides
    otherwise: a version 1 multisig recipient whose policy exceeds
    `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` goes to manual review, never to
    payment; the 65,536-symbol bound on a version 1 literal stays on the claim
    path, so a longer literal is a `resource_limit` review; and a claim
    request whose SORA 2 transaction holds no burn is refused (section 9.3.5,
    plan step 1).
  - Blocks: adoption (blockers 1 and 3) and Polkaswap's release timing.
  - Meanwhile: the claim tool, the recipient table and the module; unit
    `minamoto-claim-properties` (not landed) adds the bound and the refusal.
- **Item 22, DA ingest by an off-chain key for a multisig owner.**
  - Options: Torii reads the owner's record from committed State; the request
    carries the policy; or such ingest is refused.
  - Ruling: Torii reads the record, from series step 4, by the spec lane at
    the coordinator's request (2026-12-11), in effect unless the owner
    decides otherwise.
  - Blocks: nothing under the ruling; Torii changes in step 4.
  - Meanwhile: until step 4 Torii reads the policy from the ID.
- **Item 23, account inspection response size.**
  - Options: a bound that fits the largest record, or a large controller only
    through `FindAccountController`.
  - Recommended: the second, by the spec lane: a record can reach 262,144
    encoded bytes (open item 45), four times the response bound.
  - Ruling: the second, by the spec lane at the coordinator's request
    (2026-12-11), in effect unless the owner decides otherwise. Inspection
    answers with the fields that always fit and `controller.status` `too_large`;
    series step 6 adds `FindAccountController` for the full record (section
    6.3).
  - Blocks: nothing under the ruling.
  - Meanwhile: the ruling's response shape (section 6.3).
- **Item 24, `T`'s digest and format.**
  - Options: the digest named through the authorizing governance record, or a
    new `AdoptionRecordV1` field; `T`'s serialization with it.
  - Recommended: none recorded for the place; the spec lane proposes the
    format in section 9.3.2.
  - Blocks: adoption; `adoption_record` and `attest_anchor` change either way.
  - Meanwhile: `T`'s computation, in new-ID order.
- **Item 26, code that exists only for the current Taira chain.**
  - Options: retire it with the fresh genesis, or keep it as history no test
    executes.
  - Recommended: none recorded.
  - Measured: the Taira selection pins already fail from series step 4, which
    moves the baseline selection (sections 9.1 and 9.2).
  - Coordinator ruling for those pins (2026-12-11), in effect unless the owner
    decides otherwise: expected reds from step 4, re-derived from the fresh
    genesis in phase 4 or retired there under this item.
  - Blocks: phase 4's deletions.
  - Meanwhile: the series, with the selection pins red from step 4.
- **Item 27, code-default accounts with no recorded derivation.**
  - Options: they stay single-key IDs, or become protocol or profile accounts;
    and the sponsor-vault key's provenance.
  - Recommended: none recorded.
  - Blocks: phase 4's genesis files, and adoption if Minamoto's genesis
    committed them.
  - Meanwhile: the retired literals keep named readers (section 9.1).
- **Item 28, large canonical-request witnesses.**
  - Options: specify a body form, or require deployments to size proxies and
    Torii's head budget for the largest witness they admit.
  - Recommended: none recorded. Every stored policy fits the policy bound
    (open item 45); without a body form a witness above about 48 KB needs a
    raised head budget and proxies sized for it.
  - Blocks: canonical requests of large multisig accounts at step 6.
  - Meanwhile: the header form.
- **Item 29, signalling the wire change to SDKs.**
  - Options: bump `DATA_MODEL_VERSION` at the flip with every SDK constant, or
    not; change the declared frame names of the changed types, or not.
  - Ruling: the bump from 4 to 5, once, with every SDK constant, as its own
    commit directly after the flip so that it can be reverted alone; the
    declared frame names stay (coordinator default, 2026-12-12; the owner may
    overturn it).
  - Blocks: the commit after the flip.
  - Meanwhile: the series and the flip.
- **Item 30, the key that signs a query for an account with an off-chain
  signing key.**
  - Options: (a) controller only; (b) also the registered signing key.
  - Recommended: (a), by the spec lane: it matches section 5.5's stateless
    rule, and (b) would make query verification read State.
  - Blocks: the edit to `account_signing_keys.md`; nothing in the series.
  - Meanwhile: everything.
- **Item 31, retired-layout inputs after regeneration.**
  - Options: the proposal in item 31, or a frozen retired-layout copy of the
    two files.
  - Recommended: the proposal, by the spec lane.
  - Blocks: phase 4's regeneration of `address_vectors.json` and
    `multisig_wire_v1.json`.
  - Meanwhile: the series and the flip.

- **Item 33, attribution of a Torii batch refusal (low).**
  - Question: whether a refused batch names the refused input.
  - Facts: a refusal of `/v1/pipeline/transactions/batch` is atomic and
    carries no input index (`lib_pipeline_handlers.rs:96-106`), so the
    honest neighbours of a refused input get its verdict. Present at base
    and unchanged by step 1.
  - Options: leave it as it is for the first release, or add the index; a
    per-input outcome body is a public API change.
  - Recommended: none recorded.
  - Blocks: nothing in the series.
  - Meanwhile: the batch route keeps today's semantics.
- **Item 34, the retired-schema genesis test.**
  - Question: what becomes of
    `retired_schema_genesis_does_not_bind_the_current_empty_world`
    (`iroha_core` `state/world_state_accumulator_tests.rs`), whose fixture
    `genesis.block.nrt` stops decoding at series step 1 (section 9.1).
  - Options: (a) a regenerated retired-schema fixture; (b) assert the decode
    refusal as the new reason the bytes do not bind; (c) delete the test with
    the reader.
  - Provisional ruling (spec lane, for owner review): (c), in phase 4. The
    alternative left to the owner is (b); (a) is not available (open item 34
    below gives the reasons).
  - Blocks: phase 4's handling of the continuity fixture's readers.
  - Meanwhile: the test is expected red from series step 1 (section 9.1).
- **Item 35, runtime-validity census differences (outside the cutover).**
  - Question: how the census and the code are reconciled for Parliament's
    bootstrap purpose and the KAGEMUSHA predecessor-release count.
  - Facts: item 35; Taira's fresh-genesis qualification runs under the
    compiled bootstrap authorization with no ballot qualification.
  - Recommended: none recorded.
  - Blocks: nothing in the series.
  - Meanwhile: the five differences stay unrefreshed.
- **Item 36, two SoraFS stream-token test lifetimes (low; outside the
  cutover).**
  - Question: whether to lengthen the two tests' record and token
    lifetimes, or give them a fixed block clock.
  - Facts: item 36. Present at base; both fail intermittently under load.
  - Recommended: none recorded.
  - Blocks: nothing in the series.
  - Meanwhile: both tests can fail on a loaded host.
- **Item 37, the witness of a public fee quote (flip).**
  - Question: how Torii's public quote route learns the witness the client
    will attach, so that the quote bills the bytes that admission, settlement
    and the meter bill after the flip (section 5.8).
  - Options: (a) a required `authority_witness` in `FeeQuoteRequest`; (b) the
    key or policy that authenticated the canonical request.
  - Recommended: (a), by the spec lane: it serves every account class,
    off-chain signing keys and large policies included.
  - Ruling: (a), by the coordinator (2026-12-11), in effect unless the owner
    decides otherwise; the flip lane implements it.
  - Blocks: the flip's quote route and the SDKs that send `FeeQuoteRequest`.
  - Meanwhile: before the flip a quote bills no witness.
- **Item 38, where the adoption code lives from the flip to adoption.**
  - Options: (a) the flip commit moves it into the fenced adoption import
    crate; (b) the flip deletes it and the adoption release recreates it from
    the module as of `add50b9816`.
  - Ruling: (a), by the coordinator (2026-12-11), in effect unless the owner
    decides otherwise.
  - Blocks: the flip commit's data-model deletions.
  - Meanwhile: the code stays in the data model until the flip.
- **Item 39, `AccountAddress` after the flip.**
  - Question: whether `AccountAddress` keeps a JSON form of its own, canonical
    hex, now that it and `AccountId` hold the same 50 bytes with the same Norito
    payload.
  - Options: (a) keep canonical hex, written and read alone; (b) I105, written
    and read as `AccountId`'s, leaving phase 4 to decide whether the type stays.
  - Recommended: (b), by the spec lane: one JSON form for account bytes, as
    section 2.4 intends.
  - In effect: the flip draft's, canonical hex written, an I105 literal or the
    exact canonical hex form read.
  - Blocks: nothing in the series or the flip; phase 4's SNS fixtures and the
    SDK SNS models.
- **Item 40, an expired exact replay on `POST /v1/assets/transfer`.**
  - Question: whether the detached-transfer route may look up an exact replay of
    a known transaction whose TTL has passed, which needs the transaction's
    identity, although section 5.3 derives no identity before the checks.
  - Options: (a) all checks first, so an expired exact replay reports
    `TransactionExpired` as an unknown one does; (b) when the envelope checks
    refuse for the time window alone, run L, W1 to W4, bundle presence and A,
    and only if all pass derive the identity and look up the replay; an unknown
    transaction, or any of those checks refusing, reports the envelope checks'
    refusal.
  - Ruling: (b), by the coordinator (2026-12-11), in effect unless the owner
    decides otherwise: a client whose applied transfer lost its response and
    retries after the TTL must hear that it was applied, since "expired" invites
    a second payment.
  - Blocks: `1b-torii-handler-work`.
  - Meanwhile: the route hashes before the checks, as at the base commit, until
    that unit lands.
- **Item 41, re-pinning baseline instruction layout rows.**
  - Question: `baseline_instruction_layouts_stay_frozen` re-pins a row only for
    "a change the owner accepts into the baseline"; series steps 3 and 4 and the
    flip move rows (section 9.1).
  - Ruling: by the coordinator (2026-12-11), in effect unless the owner decides
    otherwise: the owner's decision for the commitment account ID and the
    brief's instruction to complete the section 9.1 regeneration cover every row
    of `specs/runtime_baseline_instruction_layouts.tsv`, and of any other pin
    whose test admits "a change the owner accepts into the baseline", that moves
    solely because of the cutover (series steps 2 to 6 and the flip). The
    regeneration commit lists each such row with its step and cause; a row that
    moves for any other reason is not covered and stops the regeneration.
  - Blocks: phase 4's regeneration of
    `specs/runtime_baseline_instruction_layouts.tsv`.
  - Meanwhile: each row is expected red from the step that moves it. The two
    step 4 rows need no separate acceptance before step 4 (ruling 21,
    coordinator default of 2026-12-12 that the owner may overturn).
- **Item 42, telling the changed KAGEMUSHA exports apart before step 6.**
  - Question: during series steps 3 to 5 old and new bridge builds both report
    ABI 33 and wallet revision 1, so a caller built against the old header or
    JNI declarations that loads a library from those steps, or a stale local
    library, writes through a garbage pointer or reads past its struct
    (independent review of step 3, F1).
  - Options: (a) wallet revision 2 at step 3; (b) new names, with no alias, for
    every C export whose signature or argument struct changes at step 3, the two
    structs and the JNI methods; (c) only the procedural guarantee.
  - Ruling: (b), by the coordinator (2026-12-11), in effect unless the owner
    decides otherwise; the bridge ABI still moves once, to 34, at step 6, and
    the wallet revision stays 1. Section 6.7 states the general rule.
  - Blocks: series step 3.
  - Meanwhile: nothing has landed; the names are in section 6.7.
- **Item 43, SCCP refunds to a sender without an account row.**
  - Question: from series step 4 an unregistered multisig ID cannot be
    registered without its controller, so `refund` would strand a voided
    transfer whose multisig sender was unregistered, or rekeyed without an
    alias, after sending; the base commit re-registered it (independent review
    of step 4, F5).
  - Options: (a) follow `AccountRekeyRecord` to the live ID; (b) re-register the
    sender from its kept record; (c) accept stranding.
  - Ruling: (b), by the spec lane at the coordinator's request (2026-12-11), in
    effect unless the owner decides otherwise: it returns all the value the base
    commit returned and needs no new stored state (section 7.3).
  - Blocks: series step 4.
  - Meanwhile: nothing has landed.
- **Item 44, the baseline storage layouts already drifting on main.**
  - Question: `baseline_storage_layouts_stay_frozen` is red on main (135 rows)
    before series step 4 and the flip move it again, and its own text forbids
    regenerating it to conceal drift, so item 41's ruling does not reach it.
  - Options: accept the drift already on main into the baseline; or preserve
    each drifting row's codec, or publish a governed storage successor and
    migration for it.
  - Ruling: for the local candidate only, by the coordinator (2026-12-11): the
    regeneration phase re-derives the baseline from source and lists moved rows
    in two tables; the second table, the drift already on main, is the owner's
    decision.
  - Blocks: adoption by any network that keeps State (Minamoto's checkpoint
    State inventory); not a fresh genesis.
  - Meanwhile: the test stays red. Its 135 drifting rows are exactly the layouts
    that reach `Algorithm`, which gained `MlDsa87` (`c4fcdb2710`) and
    `AigisSig2Sm3` (`0c4b976d5e`) after the pin; one of them, the
    `world.asset_definitions` value, also reaches `MintabilityTokens`, whose
    count became a `NonZeroU32` (`51ca3d92fe`). The printer that lists them
    landed (`2dad89d8a1`, item 44).
- **Item 45, the stored multisig policy bound.**
  - Question: a policy built from State (`AddSignatory`,
    `FinalizeAccountRecovery`) had no byte bound below 65,535 members (about 170
    MB of ML-DSA-87 keys), and after the flip a policy larger than a transaction
    can never be carried as a witness (the above-Core lane's finding).
  - Options: a fixed constant on the policy's encoded bytes, equal to the
    canonical-request policy bound; a larger stored constant, with large
    accounts kept off header-authenticated routes; a bound derived from
    `max_tx_bytes` at the write.
  - Ruling: the first, 262,144 bytes, with a 1 MiB floor on `max_tx_bytes`, by
    the spec lane at the coordinator's request (2026-12-11), in effect unless
    the owner decides otherwise (section 7.1).
  - Blocks: series step 4, which must land with it.
  - Meanwhile: nothing has landed; the largest multisig falls from 65,535
    members to about 3,318 for Ed25519 and 50 for ML-DSA-87.
- **Item 46, Minamoto's faucet claim markers.**
  - Question: each marker's State key hashes the authority's Norito bytes, so
    re-keying changes it (section 9.3.4).
  - Options: re-derive each key from the re-keyed authority at adoption; or
    drop the rows and accept that each consumed faucet claim can be made once
    more.
  - Ruling: the first, by the coordinator (2026-12-12), in effect unless the
    owner decides otherwise; two markers that re-derive to the same key make
    the import refuse. Dropping the rows stays an owner option.
  - Blocks: nothing under the ruling; the import re-derives the keys.
  - Meanwhile: nothing to land before the import is written.
- **Item 47, the program that feeds checkpoint State to the import.**
  - Question: who writes, and who runs, the offline program that reads the
    State dump of adoption blocker 2 and feeds its rows to the adoption
    import crate, which takes rows as plain bytes and reads no State itself.
  - Options: none written down; no file names an owner.
  - Ruling: none. The coordinator (2026-12-12) records it as an adoption
    blocker under operator decisions (section 9.3.1, blocker 3).
  - Blocks: adoption.
  - Meanwhile: the import crate is drafted (section 9.3.6).
- **Item 49, downloads for the SDK suites.**
  - Question: whether this machine may download the .NET SDK 10.0.403 that
    `csharp/global.json` pins, and the Android SDK with the Maven artifacts that
    `:client-android` and `:kagemusha-wallet-android` need. Every download needs
    the owner's yes.
  - Options: allow either download, both or neither.
  - Ruling: none; it is the owner's.
  - Blocks: the C# suites under the pinned SDK and the Android modules' builds
    and tests, for series steps 2 to 6 and the flip; not the Rust series.
  - Meanwhile: the installed SDK (10.0.203) runs the C# suites under a scratch
    `global.json`, and the Kotlin JVM modules run without a native library.
- **Item 50, the configured archive ceiling in consensus decoding.**
  - Question: how a refusal at the node-configured Norito archive ceiling is
    classified, given that two nodes with different ceilings complete different
    errors for the same short frame (the B10 review's F1, section 11).
  - Option (a) puts all input-derived checks before the configured ceiling
    in B16's slice decoders. Option (b) sets a protocol archive bound for
    consensus decoding and keeps the configured ceiling for operational
    readers.
  - Rulings 16 and 17 (coordinator defaults of 2026-12-12 that the owner may
    overturn) keep the refusal a completed error in B10 without normalization.
    B8 accounts for committed error detail per caller. B16 implements (a).
  - Blocks: network qualification, before which B16 is decided; not step 2.
  - B10's second review above gives the five-caller test under two ceilings.
- **Item 51, Connect's default frame bound.**
  - Question: whether a relay with the default `torii.connect.frame_max_bytes`
    carries an ML-DSA-87 approval from series step 6 (section 6.4).
  - Option (a) raises the default from 64,000 to 96,000 bytes in step 6,
    including SDK references, leaving room for relay overhead. Option (b)
    keeps 64,000, so ML-DSA-87 wallets need an operator-raised bound.
  - Rulings 18 and 27 adopt (a) as the coordinator default of 2026-12-12,
    which the owner may overturn.
  - Blocks: series step 6.
  - Meanwhile: nothing has landed.
- **Item 52, the controller status in the App API's fan-out.**
  - Question: whether `GET /v1/accounts/{account_id}` and the internal account
    read decide the controller status against the node-configured route bound
    (section 7.1).
  - Options: the node-configured bound, so that differently configured peers
    answer `409 route_conflict` in the fan-out; or a protocol constant for these
    two routes.
  - Ruling: the first, pinned by a test (coordinator default, 2026-12-12; the
    owner may overturn it).
  - Blocks: series step 6.
  - Meanwhile: nothing has landed.

Open work and evidence that need no owner decision: items 7 (SCCP workstream),
10 (Norito frame vectors), 13 (access to the claim application, adoption blocker
1) and 19 (the State inventory at `H`, adoption blocker 2). Item 48 (a
decode-scope question from lane ivm) stays open for the coordinator: B13 fixes
the instance the B10 review found, lane ivm sizes the rest after B13, and the
coordinator decides it before any network qualification.

The open items in detail:

7. SCCP codec 3 exact-length tightening, owned by the SCCP workstream (section
   6.8); it must land before any SCCP route is installed.
10. Norito frame vectors: section 10 pins ID bytes and I105 text only. The
    regenerated `address_vectors.json` must add the Norito frames of the
    `AccountId` and of the witness-bearing objects, produced by the Rust codec.
    The `AccountId` frame is fixed in section 2.3: the payload of a `Vec<u8>`
    of the 50 ID bytes. A fixed `[u8; 50]` was the alternative. It would
    save the count, one byte in the dense layout, but the default layout
    frames each element of a byte array as `[len = 1][byte]`, so the bare
    payload would grow from 58 to 100 bytes; the byte string is also how the
    witness carries its keys (section 5.2). SDK codecs keep the frame in one
    function each, so the vectors can confirm it.
    JSON spelling is settled: witness fields use their Rust names
    (`authority_witness`, `authority_key`, ...) and the existing JSON forms
    of `PublicKey`, `AccountController` and `MultisigPolicy`.
    `AuthorityWitness` uses the JSON form of `AccountController`, and its
    decoder reads each key's algorithm and bytes without decoding the key.
    Phase 4 also regenerates the Rust-produced transaction fixtures of
    section 9.1 with these commands:
    - `transaction_fixtures.manifest.json` and `transaction_fixtures.dense.json`:
      `cargo run --locked -p xtask --features dev-tools --bin xtask --
      norito-rpc-fixtures --output-root <absent absolute directory>`, run at
      two independent roots whose trees must be byte-identical, then
      `cargo run --locked -p xtask --features dev-tools --bin xtask --
      norito-rpc-verify` (`fixtures/norito_rpc/README.md`);
    - `exact12_typed_fixture_bundle_v1.norito.b64`: `cargo run --locked -p
      iroha_data_model --features dev-tools,privacy-exact12-conformance --bin
      privacy_exact12_fixtures -- --write --output-root <existing absolute
      directory outside the workspace>`, which writes all five Exact12 files
      there, then the same command with `--check --output-root <repository
      root>`;
    - `prepared_transaction_signature_v1.json`:
      `IROHA_PRINT_PREPARED_TRANSACTION_SIGNATURE_FIXTURE=1 cargo test -p
      iroha_torii --lib --
      routing::prepared_transaction_signature_fixture_tests::print_prepared_transaction_signature_fixture
      --exact --nocapture`, which prints the file's JSON; its Rust readers
      embed the file at compile time and must be rebuilt
      (`fixtures/prepared_transactions/README.md`).
13. The SORA 2 claim application (`https://minamoto.sora.org/claim`): its
    source is not in this repository or the sibling SORA, Polkaswap and Iroha
    checkouts. Still to establish: where consumed burns are recorded and
    checked (execution does not refuse a repeated `sora_v2_claim_tx_hash`,
    `iroha_core/src/executor.rs` `successful_claim_fee_exempt_instructions`),
    how the burn and its remark are verified against SORA 2, which authority
    signs claims (Minamoto's live `successful_claim_fee_exempt_authorities`),
    and whether the application can pause at a height and load the consumed
    set (section 9.3.5). The read-only inventory of 2026-12-10T02:52Z (open
    item 19) could not read the exempt-authority list or the claim
    transactions: they need operator access.
14. Derived accounts (section 9.3.2). Settled from the tree: the owner function,
    fields and State source of every domain (the table in section 9.3.2), and
    the owners that recompute a derived account and compare it.
    Needs Minamoto's State (open item 19): which domains have instances
    (escrows, VPN leases, bonds, game sessions, NFT custody, FX corridor
    policies, SCCP initialisation, the native AMX participant, the reserve
    policy, contract subject bindings, profile and keyless-role accounts, gas
    custody), and whether the current reserve policy's `operations_authority`
    is the account its custody and treasury accounts derive from. Native AMX
    custody exists only on a private data space root, and Minamoto reports only
    `universal` and `nexus`, so none is expected (unconfirmed until State is
    read). Decisions needed:
    - Gas custody (`LOCALNET_GAS_CUSTODY`): its field, the genesis public key,
      is not in State. Block 1 carries it as the genesis signer, and node
      configuration as `genesis.public_key`; Minamoto's build authenticates
      block 1 in `CertifiedChain` (`authenticate_genesis`). In State the
      account appears as values, for example the staking policy's
      `stake_escrow_account_id` and `slash_sink_account_id` (`sora_network.rs`).
      Options: (a) the import takes the key from block 1, authenticated
      against the predecessor's trust anchor, and enters gas custody in `D`
      only if the derived old ID occurs in State; (b) gas custody blocks
      adoption. Unconfirmed: whether the genesis account,
      `AccountId::new(<genesis public key>)` at that build, occurs in State, in
      which case `R` already reads the key from its old ID.
    - Reserve custody and treasury: whether the new ID's field is
      `encode_canonical(R(operations))`, the re-keyed operations account, as
      section 9.3.2's rule gives and as `iroha_deploy` recomputes after
      adoption (`localnet/service_authorities.rs`,
      `managed/provider_capacity.rs`), or the predecessor's encoding. Core
      stores these accounts in the policy and never derives them. If a policy
      revision changed `operations_authority`, State no longer holds the field
      and the import refuses (unconfirmed).
    - Oracle reward pool and slash receiver
      (`iroha_config/src/parameters/defaults.rs` `oracle`): each is
      `AccountId::new` of a public-only key, the first canonical prime-order
      Ed25519 point of `SHA-256(<tag> || counter_le_u32)` (counter 12 for
      `REWARD_POOL_PUBLIC_KEY`, 0 for `SLASH_RECEIVER_PUBLIC_KEY`). That is not
      the `derive_non_signing_ed25519_public_key` transcript, so `D`'s old-ID
      formula does not produce them. They reach State as
      `state.oracle.economics` (`OracleEconomicsV1`, part of
      `execution_policy_digest_v1`), and the oracle and asset instructions
      move value through them. (A) They stay single-key IDs that no one can
      sign for: no code change, `R` maps them by the single-key rule, W1 and
      `ProtocolAccountNotCreated` do not apply, and they are an explicit
      exception to section 2.2, resting on the discrete-log assumption that
      section 2.2 gives as the reason for the protocol class. (B) They become
      protocol accounts of two new domains with no fields, owned by
      `defaults.rs` `oracle`: the two `*_PUBLIC_KEY` constants and their test
      go, `D` needs two named entries whose old IDs are the predecessor's
      `AccountId::new(<constant>)`, the accounts must exist before value moves
      into them (section 7.3), and operator configurations that set either key
      change. `execution_policy_digest_v1` changes under both.
15. Native `smart_contract_state` rows and untyped account values (I11, I12).
    Settled from the tree:
    - No registry of native prefixes exists. Partial lists are `ivm/host.rs`
      `OPAQUE_SYSTEM_CONTRACT_STATE_PREFIXES`, `contract_state_namespace.rs`,
      `validation_fee.rs` `is_consensus_fee_state_key` and
      `state_table_inventory_domains.rs`. Reported, not re-read: the native
      families and owners are multisig (`isi/multisig.rs`), validation-fee
      rewards (under a contract's prefix, section 9.3.3 I10), retail fees and
      retail DAY limits, asset UID, FI, escrow and lock keys
      (`state/asset_context_keys.rs`), the SoraFS market, authority and
      custody rows, and `faucet_claim_consumed_v1`, `sealed_tx_commitment_`,
      `da_ingest_quota_v1`, fee-sponsor allocations, `sns/records/`, `lc/` and
      `runtime/taira_*` certificates; several prefixes are reserved with no
      writer.
    - Untyped stored values that execution reads as accounts. The first three
      make snapshot restore fail after a re-key, not only execution:
      - Data-trigger scope grantee: a JSON string with the I105 literal under
        trigger metadata `__data_scope_authorization_grantee_v1`, beside the
        mode key `__data_scope_authorization_v1`. `isi/triggers/mod.rs`
        `decode_data_trigger_scope_authorization` decodes it with
        `.try_into_any_norito::<AccountId>().ok()?`, so a retired ID makes the
        whole authorization absent. The trigger then never
        fires, snapshot load refuses it in both the current and the
        predecessor trigger images (`isi/triggers/set.rs`,
        `state/deserialize_world.rs`), and a re-key must rewrite both images.
      - IVM gas technical account: custom parameter `ivm_gas_tech_account_id`,
        a JSON string, parsed at parameter ingress
        (`pipeline_gas_policy/gas_admission.rs`), which snapshot restore runs
        (`state/deserialize_core.rs` `take_parameters_cell`). When the
        parameter is absent, ingress uses the code default
        `GAS_TECH_ACCOUNT_ID` (open item 27).
      - SoraFS provider owner: `sorafs.owner_account_id` in the capacity
        declaration record's metadata and in its canonical
        `CapacityDeclarationV1` entry, which must stay equal
        (`isi/sorafs.rs` `validate_stored_capacity_declaration`). Restore
        compares it as a string with the typed `provider_owners` entry
        (`state/deserialize_core.rs` `validate_capacity_declarations`).
        `RecordCapacityTelemetry` is refused; `RegisterCapacityDeclaration`
        builds a fresh record from the new declaration's metadata and is not.
      - Further values that the import would carry unchanged as strings or
        free-form metadata, read: the lane policy's `routes[].account`
        (`SumeragiLanePolicy`, a custom parameter; a pattern that does not
        parse never matches, `queue/router.rs`
        `account_matches_literal_or_encoded`, so routing changes silently),
        the account metadata `multisig/spec` (a JSON copy of `MultisigSpec`,
        `isi/multisig.rs` `spec_key`), asset metadata
        `iroha:asset_issuer_usage_policy_v1` (`AssetIssuerUsagePolicyV1`,
        keyed by account) and the subscription metadata keys
        (`subscription_plan`, `subscription`, `subscription_invoice`,
        `subscription_ref`; `iroha_data_model` `subscription.rs`).
    - The validation-fee policy registry is not untyped: it is canonical JSON
      of `ValidationFeePolicyRegistryV1` and maps under I9. Its Parliament fingerprints are a digested record (section 9.3.4).

    Needs Minamoto's State (open item 19): whether any of these values is set.
    Decision needed for each value: the import decodes it with its owner's
    type and re-keys it, as a named exception to I12, or it is removed before
    `H` and set again after adoption. Before `H` the chain parses only retired
    literals, so removal is the only rewrite available then.
16. Stored records that stop verifying (section 9.3.4). Settled from the tree:
    what load and read verify for each class and which account bytes they
    cover (the table in section 9.3.4). Musubi attestations, KAGEMUSHA
    ledger rows and VPN leases are permanent; private-settlement predecessor
    evidence does not work without changing load validation; KAGEMUSHA value
    must be unloaded before `H` in any case; retained oracle reference
    observations are re-verified by every later window proof that copies
    them, so the table proposes deleting them at import. Reported, not re-read: `ActivatePrivateSettlementPoolV1`
    needs genesis or `CanEnactGovernance` rather than a proposal, and
    `CanManageKagemushaWallet` is granted by an asset definition's owner, so
    both classes are reachable without Parliament.
    Needs Minamoto's State (open item 19): whether each class is empty. The
    reads are `musubi_archives`, `musubi_provider_bundle_attestations`,
    `private_settlement_governance` (no pool implies no receipts),
    `private_settlement_staged_locks`, `governance_proposals`,
    `parliament_attempts`, the validation-fee registry parameter and any
    `ValidationFeeRewards` keys, `kagemusha_wallet_ledger`, `vpn_leases`, the
    retail DAY identity rows, orderbook orders, `sorafs/repair/certificate`
    and pending sealed commitments. Bound: at 2026-12-10T02:52Z Minamoto had 44 blocks
    and 54 approved transactions, so at most 54 signed inputs created any of
    these rows; Musubi rows can also come from bootstrap configuration.
    Decision needed for every class found non-empty: its remedy. The
    unconfirmed row of the section 9.3.4 table needs re-reading first.
17. Readers of blocks at or below `H` and of the signed genesis. Section 9.3.1
    keeps those blocks in the retired layout, so an adoption-release reader
    that decodes one fails. Settled from the tree:
    - `CertifiedChain` (`sumeragi/certified_chain.rs`): `from_source` reads
      block 1 and `authenticate_genesis` returns its epoch context, instance
      and root scope. Production readers include snapshot restore
      (`state/deserialize_world.rs`), keyed-state recovery, validator
      committee and native execution tip reads, signer finality and the
      signer-check walk, provider admission, runtime retirement, snapshot
      floors and the checkpoint history behind `adoption_record` and
      `attest_anchor` (`runtime/checkpoint.rs`).
    - Kura's startup audit (`kura.rs` `validate_committed_block_prefix`)
      decodes every committed block.
    - Final promotion authority sources (`reserved_source.rs`,
      `completed_source.rs`, through `query/signer_check.rs`; at most 4,096
      blocks back) and the stream-token sources
      (`stream_token_gateway/observation/history.rs`,
      `stream_token_authority/historical_execution.rs`).
    - Provider admission originals, at startup
      (`query/provider_admission/originals.rs`) and at query time
      (`provider_admission.rs`, whose genesis instruction digest covers the
      providers' owners).
    - irohad's startup genesis checks (`startup_preparation.rs`
      `read_stored_genesis_block`, the trust-anchor check and
      `require_authenticated_genesis_crypto_implementations`) and the replay
      check.

    Needs Minamoto's State (open item 19): pending final-promotion and
    stream-token rows at `H`, and whether Minamoto's genesis ran
    `InitializeSorafsProviderAdmissionV1`.
    Decision needed, with open item 24: what `AdoptionRecordV1` carries. It
    has `network`, `height`, `block_hash`, `predecessor_world_root`,
    `imported_state_root`, `committee`, `selection` and `authorization`. It
    lacks the epoch context, instance and root scope that
    `authenticate_genesis` returns, and the schedule, crypto policy and
    consensus mode. Either it carries them, or each reader takes them from
    State. Proposed, not decided: `CertifiedChain` authenticates the adoption
    record against the configured trust anchor in place of block 1, and its
    certificate prefix starts at `H`; Kura does not decode bodies at or below
    `H`; startup compares the durable hash of block 1 with
    `genesis.expected_hash` and reads the crypto policy from State; adoption
    waits until no final-promotion or stream-token row references a block at
    or below `H`; providers are re-admitted before `H`, or the record carries
    the provider-admission projection.
19. Minamoto's inventory at `H`, taken read-only by the adoption owner: the
    release Minamoto runs (the import is written against its types and root
    rule); its contract instances, their balances and state (I10; typed atoms
    in `ivm_abi/src/state_value.rs`, map keys from `ivm/src/host.rs`
    `canonical_state_map_path` and `canonical_typed_state_map_path`); IVM
    triggers; whether it runs a user-provided executor;
    and which classes of section 9.3.4 are non-empty. A read-only inventory at
    2026-12-10T02:52Z established from `GET https://minamoto.sora.org/status`:
    release `2.0.0-rc.2.0`, commit `00583776dff70713c1549aec1233cbb96f7eff01`
    (an ancestor of this branch, with the same claim path as this tree), 44
    blocks, 54 approved and 0 rejected transactions, last block
    2026-12-08T04:06:28Z, data spaces `universal` and `nexus`, and zero
    governance proposals and manifest admissions. `/v1/mcp` and
    `/v1/sumeragi/status` return 404, so the exempt-authority list, contracts,
    triggers, the executor and the claim transactions were not readable and
    need operator access. Open items 14 to 17 list the further reads they
    need, and section 9.3.4 expects the SCCP and anonymous-ballot tables to be
    empty.
20. Owner decisions for the claim plan (section 9.3.5): the claim pause height,
    the version 1 issuance end, how manual review is carried out, the
    treatment of version 1 remarks made after the issuance end, and whether
    claim consumption becomes consensus state (a registry keyed by SORA 2
    transaction hash). Also the four calls the claim tool
    (`scripts/sora2_claim_recipient_table.py`) makes conservatively until the
    owner decides: only applied claim transactions at or below `H` count as
    consumed, and rejected ones are listed separately; malformed remarks always
    go to review; BLS, GOST and SM2 recipients went to review until their keys
    were confirmed with the Rust codec, which the data model's reference code
    now does (`adoption_rekey` maps every positive re-keying vector's
    controller, BLS, GOST and SM2 included, in a build with all four
    algorithm features), so the tool can follow it; and how alias recipients
    are resolved at `H`.
21. Write-4 gas for instructions that compute the new controller from State:
    `AddSignatory`, `RemoveSignatory` and `SetAccountQuorum` (from the record)
    and `FinalizeAccountRecovery` (from the stored proposal). Section 7.1's
    per-byte record gas would make their instruction gas depend on State, which
    `gas.rs` excludes for instruction gas. Decision needed: a
    payload-independent bound for these instructions, or a transaction-level
    charge like write 3's. The same question covers write 2 inside
    `MultisigRegister`, whose write depends on State (section 7.1), and whether
    record gas counts toward `gas_limit_per_block`. Codex's recommendation
    (2026-12-11), beyond option (b): extend the quote to price registration from
    the supplied policy and a rekey from the source record or the
    generation-bound recovery proposal (a record inserted in between only lowers
    the charge, because records persist); quote a conservative bound where a
    write depends on earlier or nested execution; in
    `enforce_transaction_gas_fits_block`, keep the existing base check first
    with its error and total, then check prior block usage, the caller's gas and
    outstanding record gas as separate components with
    `gas_components_fit_block_limit` (a `u128` total, zero still unlimited);
    reserve each charge before the record is inserted and deduct it from later
    execution budgets; and carry the reservation once into the completed output
    for success and accountable rejection, independent of fee exemption. The
    coordinator's provisional ruling adopts that form, and the step 4 draft
    implements it. The quote and charge, including that bound, are stated in
    section 7.1 (spec lane ruling at the coordinator's request, 2026-12-11): for
    contract code the declared gas limit bounds the work and the nested record
    writes together, and native instructions are quoted exactly. Owner question
    found while drafting: record writes outside a signed fee meter (a data or
    time trigger running `AddSignatory`) reserve nothing and pay nothing for
    record gas, as they pay nothing today. Is that intended?
22. DA ingest by an off-chain signing key for a multisig owner (section 6.3):
    `da/ingest.rs` `authenticate_da_ingest_request` checks that every DA
    authorization signer is a member of the owner's controller
    (`is_controller_member`), which it reads from the ID today; after the
    cutover the request carries no policy. Facts that bear on the decision: the
    off-chain signing key signs only the canonical HTTP request, which canonical
    auth has verified before this function runs; each DA authorization entry is
    signed by a controller member and carries its signer's key, and
    `request.verify_signatures()` checks each entry against its own key; so the
    membership check authorizes entries of an already authenticated request
    rather than authenticating it. The handler (`handler_post_da_ingest`) holds
    `app.state`. Options: Torii reads the owner's record from the committed
    State view for this membership check, with no wire change, a missing or
    non-multisig record giving the existing 403; the request carries the owner's
    policy, bound with `bind_signer_policy`; or off-chain-key ingest is refused
    for multisig owners. Ruling (spec lane at the coordinator's request,
    2026-12-11; the coordinator recommended it), in effect unless the owner
    decides otherwise: the first, from series step 4, when the record enters
    committed State. In that step's Torii part (the above-Core lane)
    `handler_post_da_ingest` reads `account_controller(owner)` from the
    committed State view; a missing or non-multisig record gives the existing
    403, and each signer's membership is a lookup in the policy's canonical
    member order instead of a linear scan over up to 65,535 members. The read is
    of committed State only, never of pending State: an ingest submitted before
    the block that registers the owner's record commits gets the 403, and the
    client retries after that block commits. The request carries nothing new, so
    the flip needs nothing for this route. Not the second: it adds a wire field
    that only repeats committed State. Not the third: it removes a capability
    the record already supports. Owner decision: confirm, or choose another
    option.
23. Account inspection response size (section 6.3): a multisig controller's
    `AccountController` JSON can exceed `MAX_RESPONSE_BYTES` (64 KiB). Decision
    needed: a bound that fits the largest record, or a response that returns a
    large controller only through `FindAccountController`. A record is at most
    262,144 encoded bytes, about 330 KB of JSON (open item 45), far above 64
    KiB: a multisig of about twelve ML-DSA-87 members already exceeds the
    response bound. The step 6 lane weighed refusing the whole inspection
    through the bounded response against answering with the fields that always
    fit and an explicit indication. Ruling (spec lane, at the coordinator's
    request, 2026-12-11), in effect unless the owner decides otherwise: the
    second option, with the indication. The response reports `controller.status`
    `too_large`, distinct from `absent`, and never writes the controller as
    `null`, which would read as no record; `FindAccountController`, added in
    series step 6, returns the record (section 6.3).
 Account reads carry the same object (section 7.1).
24. Where Minamoto's adoption names `T`'s digest (section 9.3.1): through the
    governance record that `AdoptionRecordV1.authorization` names, or a new
    `AdoptionRecordV1` field. Either way `adoption_record` and `attest_anchor`
    (`iroha_core/src/runtime/checkpoint.rs`) change, because both require
    `authorization` to be zero today. `T`'s serialization and digest function
    are decided with it; section 9.3.2 fixes the row order and records the spec
    lane's proposal.
25. How the frozen `baseline_v1` evidence (`crates/ivm/tests/fixtures/baseline_v1/`,
    captured at anchor `77600a4840`) is carried through the cutover (section
    6.6). Options:
    - (i) Hybrid. A deterministic substitution rewrites the hash where only the
      hash moves (the hand-assembled artifacts and their records). The
      Kotodama cases and the cases that read account bytes are re-executed on
      the cutover tree's baseline engine, and each re-executed record must
      equal the anchor record in every field outside an allowlist (memory
      roots, code hash, artifact hash, fault-site hash; the account cases
      differ freely). Provenance is recorded per record. Keeps: the 6
      untouched cases verbatim, the assembler records equal to the anchor up
      to an auditable substitution, and a one-time anchor check of every
      non-allowlisted field of the account-free Kotodama cases. Costs: the 56
      to 58 account cases and the 9 recompiled literal artifacts become
      regression pins of the cutover engine, and the README's claim that
      nothing is generated from the in-tree interpreter is qualified.
    - (ii) Full recapture from the cutover commit by a ported capture program.
      Keeps the tests' shape. Costs: the oracle then records the in-tree engine
      and is a self-referential regression pin, not anchor evidence; the
      anchor capture survives only in git history.
    - (iii) The fresh genesis selects the C10 profile only and the baseline
      engine is retired. The question disappears, but it is blocked by the
      open baseline-retirement question
      (`runtime/ivm_baseline_and_c10_profiles.md`), unfinished C10
      qualification, the activation and bootstrap authority for a genesis
      selection, raw `Executable::Ivm` being baseline-bound, the Kotodama
      default target being the baseline, and the BOI lab network recorded in
      `specs/boi_independent_canary_commission.md` as founded on the current
      selection `56c23286…`.

    The coordinator's recommendation, for owner review, not decided: (i).
    The s5 lane recommends (ii), because it matches section 6.6 as written and
    needs no new protocol decision. Codex (2026-12-11) recommends (i): the
    differential test shows, on 499 recorded cases, that the reconstructed
    baseline reproduces the pre-C10 implementation's admission decisions,
    gas, faults, host effects, state commitments and traces, and (ii) would
    turn the whole oracle into a regression pin. Codex's cheaper form of (i):
    reuse the existing differential runner, keep the anchor capture
    immutable, replay the cutover inputs, compare by case ID, derive the
    predictable hash changes independently, require equality everywhere else,
    and store only reviewed differences with their provenance; the Kotodama
    memory roots need replay because Kotodama loads its embedded ABI hash into
    memory, and the changed recovery syscall gets its own positive and
    negative tests.
    Owner questions beside it: whether an oracle partly generated in-tree is
    acceptable; whether Taira's fresh genesis keeps the chain id
    `fc56984b-2be7-431d-840e-21514d1883f0` (section 9.2 inventory); and
    whether the BOI lab network is a root that blocks deleting the baseline
    engine (`live_runtime_upgrades.md` §7.4).
26. Retiring the code, tests and fixtures that exist only for the current Taira
    chain (section 9.2 inventory): retire them with the fresh genesis, or keep
    them as history that no test executes. Owner decision. Measured in box `s4`
    (2026-12-11): the selection pins, the `taira_read_scope` constants and the
    live-selection reconstruction tests (10 CLI and 12 Core tests), fail from
    series step 4, not first at the fresh genesis as this record assumed,
    because step 4's storage table and instruction layouts move the baseline
    selection from `56c23286…` to `edd6e546…`. Coordinator ruling, in effect
    unless the owner decides otherwise: (a) they are expected reds from step 4
    with a section 9.1 row, and phase 4 re-derives them from the fresh genesis
    once it is qualified locally, or retires them there if the owner decides
    this item that way. Not (b), retiring them at step 4, which pre-empts this
    decision, and not (c), shipping step 4's table and layout changes as release
    additions so that the selection does not move, which is a compatibility path
    for a chain the owner has decided to restart.
27. Owner question, not a defect report: code-default accounts with no
    recorded protocol derivation. `GAS_TECH_ACCOUNT_ID`
    (`iroha_config/src/parameters/defaults.rs` `pipeline`), which
    `FEE_SINK_ACCOUNT_ID` reuses and parameter ingress uses when
    `ivm_gas_tech_account_id` is absent (`pipeline_gas_policy/gas_admission.rs`),
    is the single-key ID of the published sample key (`iroha_test_samples`
    ALICE), as are the code defaults of the keyless roles (the `KeylessRole`
    documentation in `iroha_config/src/profile.rs`). The `iroha-dev-v1` profile
    uses the same ID as its fee sink, stake escrow and slash sink.
    `SPONSOR_VAULT_CUSTODY_ACCOUNT_ID` (`defaults.rs` `nexus::fees`, and
    `sponsor_vault_custody_account_id()`) is a single-key ID whose key appears
    nowhere else in the tree and whose derivation is not recorded; the same ID
    is the `iroha-dev-v1` profile's sponsor-vault custody and appears in
    `configs/soranexus/nexus/genesis.template.json`. None of these equals a
    profile protocol custody or keyless-role account. Questions: should these
    defaults become protocol or profile accounts, and what is the sponsor-vault
    key's provenance? Which of them Minamoto's genesis committed needs State
    (open item 19).
28. The body form of the canonical-request witness (section 6.3) is not
    specified, and Torii has none: `app_auth.rs` reads the witness only from
    `X-Iroha-Witness`, and the canonical request hash covers the body. A witness
    above about 6.1 KB reaches Torii only through proxies whose header buffers
    are raised (section 9.2), and one above about 48 KB only with a raised
    `max_header_bytes`. The policy bound is the stored-policy bound (open item
    45), so it refuses no stored policy, and a full bundle of the largest one
    fits the 64-entry and 768 KiB caps; what a large witness lacks is head
    budget. Decision needed: specify a body form, or drop it and require every
    deployment to size its proxies and Torii head budget for the largest witness
    it admits, with or without a smaller limit at the public edge.
29. Nothing signals the wire change to SDKs. `DATA_MODEL_VERSION`
    (`iroha_data_model/src/lib.rs`) stays 4. Torii advertises it in
    `GET /v1/node/capabilities` (`runtime.rs` `NodeCapabilitiesResponse`) and
    in the governance capabilities (`gov.rs`). The clients compare it with
    their own constant:
    - Rust `evaluate_node_compatibility` (`iroha/src/client.rs`);
    - Kotlin `ToriiTransactionCompatibility.EXPECTED_DATA_MODEL_VERSION`
      (`ToriiTransactionCompatibility.kt`);
    - JavaScript `EXPECTED_DATA_MODEL_VERSION` (`toriiCompatibility.js`);
    - Python `iroha_python/client.py` `DATA_MODEL_VERSION` and
      `parliament_api.py`;
    - Swift `ToriiNodeCapabilities.expectedDataModelVersion`
      (`ToriiClient.swift`);
    - C# `ToriiNodeCapabilities.ExpectedDataModelVersion`
      (`Torii/ToriiNodeCapabilities.cs`).

    The same response's `signed_transaction_schema_hash_hex` is
    `norito::schema::identity::frame_hash::<SignedTransaction>()`, a hash of
    the declared frame name (`norito.md`, "Schema Hash Details"). Neither the
    added witness field nor the changed layout of the types that contain
    `AccountId` changes it. The Rust client, Kotlin, Swift and JavaScript
    `smartContractDeployment.js` compare it. Kotlin
    (`EXPECTED_SIGNED_TRANSACTION_SCHEMA_HASH_HEX`), Swift
    (`expectedSignedTransactionSchemaHashHex`) and C#
    (`ExpectedSignedTransactionSchemaHashHex`, `ToriiNodeCapabilities.cs`) pin
    its value, so a changed frame name changes those constants too. `norito.md`
    also says a frame name must not be reused for a different layout. No peer
    handshake reads either value. The handshake binds the `NetworkId` and the
    host profiles (`first_release_history_cutover.md`). Taira's fresh genesis
    changes its `NetworkId`; Minamoto keeps its `NetworkId` through the
    adoption. Ruling (coordinator default, 2026-12-12; the owner may overturn
    it): `DATA_MODEL_VERSION` goes from 4 to 5 once, together with every SDK
    constant, so that an SDK and a node from opposite sides of the flip refuse
    each other. The bump is its own commit directly after the flip, so that it
    can be reverted alone, and the declared frame names of the changed types
    stay. Owner decision: confirm, or choose no bump or new frame names.
30. Owner question: which key signs a query for an account with an off-chain
    signing key. Today, for such an account and for a multisig account:
    - Signed queries take only the controller key, because the carried witness
      must bind the authority (section 5.5; today `verify_signature` in
      `query/mod.rs` verifies under the key the ID embeds). A registered
      signing key never binds, and a multisig account cannot sign a query
      (`AuthorityNotSingleKey`).
    - Sealed commitments take only the controller key of a single-key account
      (section 5.6). They commit a transaction.
    - Torii canonical requests take only the registered signing key, over the
      off-chain envelope. Controller signatures and witnesses are refused,
      multisig accounts included (`app_auth.rs` `verify_account_signature`,
      `verify_multisig_witness_authorization`). Without a signing key, a
      single-key account signs with its controller and a multisig account
      presents a member witness.
    - MCP checks no key itself. It dispatches into Torii's router, so
      `iroha.queries.submit` follows the signed-query rule and the
      `canonical_auth` tools follow the canonical-request rule.
    - Connect: the controller signs the approval, and a multisig account cannot
      approve (section 6.4). The signing key signs `SignRequestRaw`, which the
      dApp checks against committed State
      (`connect_sdk::verify_raw_request_signature`). The transaction key signs
      `SignRequestTx`. No Connect request asks for a query signature.

    `account_signing_keys.md` opens with "An account's controller ... signs
    only transactions". Its follow-up list says that signed queries and
    Connect approvals stay with the controller. The query rule agrees with the
    follow-up list and contradicts the opening sentence. Options:
    - (a) Queries stay controller-only. The opening sentence of
      `account_signing_keys.md` is corrected to match its follow-up list.
    - (b) Queries also accept the registered signing key. The verifier then
      reads the key and its generation from State before the signature check,
      so the check is no longer stateless. Today Torii checks a query's
      signature and consumes its nonce before any State access
      (`signed_query_execution.rs` `verify_signed_query_request`). The signing
      key signs only off-chain envelopes, so a query would need an envelope
      purpose of its own, and its witness would not bind by commitment.

    Option (a) matches the settled rule of section 5.5: a query carries a raw
    single-key witness, bound to its authority before the key is decoded,
    with no State read. Under either option a multisig account signs no
    query. A key that a rekey replaced still binds its old ID statelessly.
    Core refuses a query for that ID because the rekey removed its account
    row (`isi/multisig.rs` `rekey_account_id`; section 9.3.1). If someone
    re-creates the old ID by implicit receive (section 7.3), the old key reads
    as that new, empty account. Decision needed: (a) or (b). The edit to
    `account_signing_keys.md` is outside this record.
31. Retired-layout inputs after regeneration (section 9.1). Phase 4
    regenerates `address_vectors.json` and `multisig_wire_v1.json`, which
    `scripts/account_id_commitment_vectors.py` and
    `scripts/account_rekey_vectors.py` read as retired-layout inputs, while the
    re-keying vectors stay pinned until Minamoto's adoption (section 9.3.6).
    Proposed (spec lane, for owner review):
    - the regenerated `multisig_wire_v1.json` keeps the members of the
      `all-eleven-algorithms` policy byte for byte, so the SHA-256 pins hold,
      and section 10's V6 names that policy member as its key source in place
      of byte 5 of the `ml-dsa` case;
    - the self-check moves to the controllers and I105 literals of the
      regenerated files, as its `TODO(account-id cutover)` says, and section 10
      and the check output stop counting 31 retired-layout encodings;
    - `account_rekey_vectors.py` reads its 21 retired-layout inputs from the
      `retired_id_hex` and `retired_i105` of the committed `rekey_vectors.json`,
      which every `R` vector records, and is deleted with the adoption import.

    Decision needed: this, or a frozen retired-layout copy of the two files.
32. Where the rest of "Preparation follows L and A" (section 5.3) lands. What
    precedes L at the base commit and in the step 1 patch set, per ingress:
    - Torii-facing decode
      (`DecodedVersionedSignedTransaction::from_verified_payload`) builds the
      external entrypoint frame, hashes the signed envelope (the stateless
      cache key), the entrypoint and the payload, and parses metadata JSON;
    - shared preparation (`prepare_signed_metadata`, used by the queue, block
      validation and the gossip fallback) computes the same identities and the
      JSON depth trees;
    - gossip computes the entrypoint identity for its known-status check, then
      prepares hashes and JSON before the gate;
    - block validation hashes every external entrypoint for execution-context
      alignment, reads those hashes in the Merkle, duplicate and committed
      checks, and prepares every input (`prepare_external_transactions`), all
      before the per-input gate;
    - the evidence lookup (`Ed25519EvidenceContext::get_single`) computes the
      candidate's canonical identities.

    `PreparedTransactionMetadata` is read field by field at about 90 sites
    each for `entrypoint_hash` and `payload_hash` and about 130 for
    `entrypoint_bytes`, which is why lazy identities are a pipeline reorder.
    Codex's estimates of the extra digest input for one cold set of
    identities, about the envelope bytes plus twice the payload bytes: about
    192 MB per 64,000,000-byte Torii binary request, about 51 MiB per 17 MiB
    gossip frame, about 48 MiB per 16 MiB block proposal, and about 30 MiB
    for a shared-preparation candidate just over the default 10 MiB L. It
    found no unbounded amplification. The options and the provisional
    ruling are in the entry above; unit 1b and its evidence are in section
    9.4.
33. Attribution of a Torii batch refusal (found by round 3B). Torii's batch
    handler (`lib_pipeline_handlers.rs`) admits the inputs in a loop and
    fails the whole request at the first refusal, with that input's status
    and code and no input index; the Rust client reports the whole batch as
    failed with every hash. Section 5.3's batch rule holds for the refused
    input, whose own verdict keeps its precedence; its honest neighbours
    receive that verdict instead of their own. Present at base, and step 1
    leaves it unchanged. Options: leave it for the first release, or return
    the index, for example as a per-input outcome body before any dispatch,
    which changes the public API. Owner question, low.
34. The retired-schema genesis test (found by the Core lane's full run of
    step 1). `retired_schema_genesis_does_not_bind_the_current_empty_world`
    decodes Taira's historical genesis block
    (`iroha_core/tests/fixtures/taira_world_continuity/genesis.block.nrt`,
    signed bytes that are never rewritten) with the current decoder, checks
    that its signed parent World root is not the current empty World's root,
    and re-encodes it byte for byte: a negative control showing that a decoded
    retired predecessor cannot become a current World root. From series step 1
    the frame no longer decodes, because `SignedTransaction` carries the
    witness, so the test fails at decode and never reaches the property.
    Section 9.2 leaves the readers of this fixture open. Options:
    - (a) Regenerate a retired-schema fixture. Not available: the fixture's
      point is that it is the historical signed block. A regenerated one is a
      newly signed block in the current layout, not a retired predecessor, and
      writing retired-layout bytes needs a retired encoder, which the
      first-release rule deletes.
    - (b) Assert the decode refusal as the new reason the bytes do not bind.
      That keeps a test that executes the historical bytes. It proves only
      that the layout changed, which the cutover's own negative vectors
      (section 10) and the history guard's obsolete-layout rejection tests
      already pin, by named cause.
    - (c) Delete the test with the reader in phase 4, keep the bytes as
      history that no test executes (section 9.2), and drop the fixture from
      the other readers that decode it (the history loop of
      `iroha_data_model/tests/norito_chain_layout.rs` and the
      `iroha_data_model/benches/chain_wire.rs` bench).

    Provisional ruling (spec lane, for owner review): (c). The property the
    test guards concerns what the World accumulator does with a decoded
    retired predecessor; once no retired frame decodes, nothing reaches the
    accumulator, so the property holds by construction and no test can
    exercise it. `current_certified_genesis_binds_the_current_empty_world`
    keeps the positive side. The first-release rule (`AGENTS.md`) deletes
    retired layouts and their readers rather than keeping them. The test is
    not in the history inventory (`first_release_history_cutover.json`), so
    deleting it changes no guard entry. The alternative for the owner is (b).
35. Runtime-validity census differences left unrefreshed (facts for the
    owner, no ruling; outside the cutover, listed because Taira's
    qualification touches them). The census commit 534afd3b6d left five
    differences that `scripts/check_zk_runtime_validity.py` still reports.
    Four come from 09fb4c9460, since which a recognised `NetworkBootstrap`
    purpose counts as production
    (`iroha_data_model/src/governance/anonymous_ballot/purpose.rs:192-198`,
    `:225`, `:271`), while the census entry
    `voting.anonymous_ballot_qualification` still has production purpose,
    certification and enactment require `PARLIAMENT_BALLOT_QUALIFICATION_V1`,
    which is `None`, and the census pytest
    `test_parliament_purpose_validation_keeps_production_qualification_open`
    fails. Taira's fresh-genesis qualification (section 9.2) therefore runs
    under the compiled bootstrap authorization with no ballot qualification.
    The fifth is the KAGEMUSHA predecessor-release count from 0c8b387b86:
    `iroha_core_zk` `kagemusha_wallet_enrollment_v1/owner/prekey_owner.rs` has
    seven `release` sites where the census records two.
36. Two SoraFS stream-token tests whose time budget is shorter than their
    commits on a loaded host (found by the contracts lane's run of the
    failures present at base; outside the cutover). Both are in `irohad`
    `signer_operation/stream_token/native/`.
    `tests/checked_reservation/expiry.rs`
    `expired_local_record_rejects_after_successful_finalized_before_provider`
    gives its record 8 s (`EXPIRING_RECORD_LIFETIME_MS`), which must cover
    enrolment, Current and Reserve while one commit takes 1 to 6 s under
    load. `tests.rs`
    `native_production_issuer_releases_verifiable_cid_token_and_rechecks_revocation`
    issues a 60 s token (`default_ttl_secs`); its 26 phases took 57.4 s
    against an expiry 59.2 s after the first block. Both fail intermittently
    under load. Options: longer lifetimes, or a fixed block clock in the
    tests. The owner decides.
37. The witness of a public fee quote (found by the step 5 lane; a flip change).
    From the flip a transaction's fee basis is its payload frame plus its bare
    witness, and a draft quote takes the witness as an explicit input (section
    5.8). Torii's public quote route (`handler_fee_quote`, `lib.rs`) receives
    `FeeQuoteRequest { payload }` alone, so the client must also say which
    witness it will attach: its single key or its multisig policy. Without it
    the quote's charge limits fall below the signed transaction's charge, and
    fee admission refuses the transaction. Options: (a) `FeeQuoteRequest` gains
    a required `authority_witness: AuthorityWitness` after `payload` (JSON: the
    `AccountController` form, section 5.2); the route checks that it binds
    `payload.authority` (recompute and compare, section 6.1), refuses it
    otherwise with `InvalidFeeIntent`, as it refuses a payload whose authority
    is not the caller, and passes it to the draft quote; (b) the route takes the
    witness from the canonical authentication: the key in `X-Iroha-Public-Key`
    for a single key, the policy in `X-Iroha-Witness` for multisig.
    Recommendation (spec lane, for owner review): (a). For an account with an
    off-chain signing key the authenticating key is the signing key, not the
    transaction's witness (section 6.3), and a policy in a header is bounded by
    item 28, while a body field carries every policy the class admits. Since
    only one controller binds an ID, the body witness and an authenticating
    controller cannot differ. The field enters the wire at the flip, with the
    basis it serves; SDKs that send `FeeQuoteRequest` add it then (no SDK was
    found to estimate the bytes itself). Ruling (coordinator, 2026-12-11), in
    effect unless the owner decides otherwise: (a); the flip lane implements it,
    with the client and SDK lanes for their senders.
38. Where the adoption code lives from the flip to Minamoto's adoption (found by
    the flip lane). The flip deletes the data model's `account/adoption_rekey`
    module (with `sora2_claim`, its `remark_v1` parser, and `stores`), the
    retired-layout decoder it uses and `tests/account_rekey_vectors.rs`; until
    this ruling no file or crate was named to receive them, and none existed.
    Options: (a) the flip commit moves the code into the adoption import crate,
    which the Minamoto lane creates and names: self-contained, with its own
    `predecessor_…` decoder over bytes, the claim path and the re-keying vectors
    test, and depended on by no node, Torii route, SDK or other workspace crate.
    The tested code never leaves the repository before adoption. Taira's
    fresh-genesis candidate then builds from a workspace that carries a crate no
    Taira binary links, so no Taira component can reach a retired layout through
    it, and the history guard sees only `predecessor_…` names there. (b) the
    flip deletes the code, and the adoption release recreates it from the module
    as of `add50b9816`. Taira's candidate then carries no adoption code, but the
    code is untested from the flip until it is recreated, and the recreation
    must be checked against the re-keying vectors again. Ruling (coordinator,
    2026-12-11), in effect unless the owner decides otherwise: (a). Under either
    option the code is deleted after adoption, as `AGENTS.md` requires. The
    claim path's version 1 parser, which the claim path needs until the version
    1 issuance end, then lives outside this repository unless the owner amends
    `AGENTS.md` (section 9.3.6).
39. `AccountAddress` after the flip (found by the flip lane). The flip makes
    `AccountAddress` a wrapper of the same `AccountIdBytes` as `AccountId`, with
    the same Norito payload (`Vec<u8>` of the 50 bytes), but the two keep
    different JSON: `AccountId` writes and reads I105 (section 2.4), while
    `AccountAddress` writes the canonical hex and reads an I105 literal or that
    hex (`account/address.rs` `account_address_from_json_str`, which tries I105
    first). Its JSON reaches on-chain records through SNS
    `NameControllerV1.account_address`; its other uses (Torii, the native
    bridges, the JavaScript codec, configuration) are encoding helpers. Section
    2.4 calls canonical hex the transport form for `X-Iroha-Account` and
    diagnostics, and says no parser that takes I105 accepts it, which this
    reader does. Options: (a) keep canonical hex as the type's JSON, written and
    read alone; (b) write and read I105, as `AccountId` does, so account bytes
    have one JSON form, and let phase 4 decide whether the type then stays apart
    from `AccountId`. Under (b) the SNS JSON and its fixtures change from hex to
    I105, and so do the SDK SNS models. Recommendation (spec lane, for owner
    review): (b). In effect meanwhile: the flip draft's form, which is today's
    minus its lenient hex spellings (a bare or `0X` prefix). Neither option
    changes a series step or the flip's ID layout.
40. An expired exact replay on `POST /v1/assets/transfer` (found by the
    above-Core lane's trace of Torii routes for the unit 1b review, F8). In its
    Submit state the route builds the transaction from the server's quoted
    payload and the client's detached signature and key, then takes
    `transaction.hash()`, `HashOf::new(payload)` and `hash_as_entrypoint()`
    before `submission_pre_signature_checks`, so that it can reconcile an exact
    replay of a known transaction without live policy.
    `exact_applied_replay_survives_expiry_but_unknown_expired_transaction_fails`
    pins that an expired exact replay reconciles as applied. Every other Torii
    route that holds client-supplied bytes runs the checks before its first
    hash, the two submission handlers from unit 1b (section 5.3). Options: (a)
    all checks first, so an expired exact replay reports `TransactionExpired` as
    an unknown one does; (b) when the envelope checks refuse for the time window
    alone, run L, W1 to W4, bundle presence and A, and only if all pass derive
    the identity and look up the exact replay; an unknown transaction, or any of
    those checks refusing, reports the envelope checks' refusal. Under (a) the
    test's applied case becomes a refusal; under (b) it stands, and cases are
    added for a replay that L, a witness check or A refuses. Ruling
    (coordinator, 2026-12-11), in effect unless the owner decides otherwise:
    (b). A client whose applied transfer lost its response and retries after the
    TTL must hear that it was applied; "expired" invites a second payment.
    Section 5.3 states the exception and its limits. Core's lookup-only proof
    lands in `1b-replay-proof` and the route's change in
    `1b-torii-handler-work` (section 9.4).
41. Re-pinning baseline instruction layout rows (section 9.1).
    `specs/runtime_baseline_instruction_layouts.tsv` pins each baseline
    instruction's whole schema closure, and its test re-pins a row only for "a
    change the owner accepts into the baseline"; any other change ships under
    new wire IDs. Today it is the only test with that wording; the storage
    layout pin, whose test forbids regeneration, is open item 44. The cutover
    moves rows at three points, each listed in section 9.1: series step 3 (the
    oracle and VPN rows of 3a, the three Musubi rows of 3b and the stream-token
    gateway row, whose objects gain their witnesses); series step 4
    (`iroha.register`, whose payload reaches `NewAccount`, and
    `RegisterSmartContractCode`, whose manifest's trigger filters reach the
    transaction status and its rejection reason, and through them the appended
    `AccountAdmissionError` variants and `FindError::AccountController`, which
    change no existing encoding); and the flip (every row whose layout contains
    `AccountId`). Coordinator ruling (2026-12-11), in effect unless the owner
    decides otherwise: the owner's decision for the commitment account ID and
    the brief's instruction to complete the section 9.1 regeneration cover the
    re-pin of every row of this file, and of any other pin whose test admits "a
    change the owner accepts into the baseline", that moves solely because of
    the cutover, in series steps 2 to 6 or the flip. The regeneration commit
    lists each such row with the step and the cause, so that the owner sees
    exactly what entered the baseline. A row that moves for any other reason is
    not covered and stops the regeneration. Under ruling 21 (coordinator
    default of 2026-12-12 that the owner may overturn), step 4 proceeds
    without separate acceptance of `iroha.register` and
    `RegisterSmartContractCode`. Re-pin them in a phase 4 fixture-repair
    commit and show the two-row diff in the final report. The owner may
    confirm this approach or require new wire IDs.
42. Telling the changed KAGEMUSHA exports apart before step 6 (independent
    review of series step 3, F1). Step 3 changes five C exports, two of their
    argument structs and five JNI methods (sections 6.5 and 6.7), while the
    bridge ABI stays 33 until step 6 and the wallet revision stays 1, so the
    handshakes pass for old and new builds alike, and the header check proves
    only that Rust and the header agree within one commit. A caller built
    against the old declarations that loads a library from steps 3 to 5 calls
    open finish and Spartan authorize with four arguments where the callee reads
    six, and the callee writes its result through a garbage register; open begin
    and Spartan begin read the caller's eight-word struct as ten words, past its
    end; enrollment reads its certificate pointer and count from beyond the
    struct; and an old Kotlin enrollment call passes eight JNI arguments where
    the method reads nine. Releases are not exposed, but local builds pair a
    library with sources from another commit (`target/norito-bridge-local`, a
    host-native library under `IROHA_NATIVE_LIBRARY_PATH`), which is how the
    lanes run host-native tests. Options: (a) move the wallet revision to 2 at
    step 3, with every SDK check; (b) rename every C export whose signature or
    argument struct changes at step 3, the two structs and the changed JNI
    methods, with no alias, so a mismatched pairing fails at link time or symbol
    resolution; (c) keep only the procedural guarantee and land steps 3 to 6 in
    one push. Coordinator ruling (2026-12-11), in effect unless the owner
    decides otherwise: (b); the bridge ABI still moves once, to 34, at step 6,
    and the wallet revision stays 1. Not (a), which reverses the section 11
    ruling that the revision stays 1 and puts a second revision into a first
    release, and not (c), which accepts undefined behaviour in a monetary
    wallet's FFI to save a rename. Section 6.7 lists the names and states the
    general rule: a commit that changes the signature or argument layout of an
    existing C export, or a JNI method's parameters, either moves the ABI number
    in the same commit or renames the export. Step 6's changes satisfy it by
    moving the ABI: the Connect approval encoder's signature changes in the
    commit that moves the ABI to 34. The same rule renames step 2's
    committed-query finalize export and its JNI method (section 6.7). Owner
    decision: confirm, or choose (a) or (c).
43. SCCP refunds to a sender without an account row (independent review of
    series step 4, F5). SCCP refunds a voided outbound transfer to the record's
    sender, registering it if it is absent (`specs/sccp.md` section 4.16, with
    settlement steps 3, 5 and 6); a sender that can never be credited strands
    the amount until Parliament's `ReleaseStranded`. From step 4 registering an
    unregistered multisig ID needs its controller (section 7.3), so `refund`
    (`isi/sccp/settle.rs`), which classifies the sender as an inbound recipient,
    would strand the refund of a multisig sender that was unregistered, or
    rekeyed without an alias, after sending, where the base commit re-registered
    it from its embedded controller. Options: (a) follow `AccountRekeyRecord` to
    the live ID; (b) re-register the sender from its kept controller record; (c)
    accept stranding. Ruling (spec lane at the coordinator's request,
    2026-12-11), in effect unless the owner decides otherwise: (b). Records are
    never removed (section 7.1), so every multisig sender keeps the record of
    the controller it sent under, and (b) returns exactly what the base commit
    returned with no new stored state. Not (a): a rekey record exists only for
    an aliased account, it would credit an account other than the sender, and it
    changes SCCP's refund rule rather than the cutover's; not (c), which strands
    value the protocol can return. Section 7.3 states what `refund` does in each
    sender state. What still strands: a sender whose identity is a retired rekey
    predecessor (an aliased or retail rekey), of any class, which
    `specs/sccp.md` names a permanent identity refusal, and a sender whose
    controller uses an algorithm the committed policy no longer admits, both as
    at the base commit; an unregistered protocol account, which only the initial
    genesis registers; and the escrow of a voided bounce, by SCCP's design. Each
    is recoverable through `ReleaseStranded`, which can pay the live ID a rekey
    record names. Inbound recipients keep their bounce, which returns the value
    to the source chain. Series step 4's commit adds the matching sentence to
    `specs/sccp.md` section 4.16, its only change to that file, because it
    changes what `refund` does. Owner decision: confirm, or choose (a) or (c).
44. The baseline storage layouts (section 9.1):
    `specs/runtime_baseline_storage_layouts.tsv`, pinned by `iroha_core`
    `baseline_storage_layouts_stay_frozen`. Unlike item 41's pins, it is already
    red on main: 135 rows drift, the layouts that reach `Algorithm` among them,
    for reasons that predate the cutover (measured in box `sbx` at `fa03c3bd69`,
    with the message main gives). Series step 4 moves it again
    (`world.account_controllers`, the `NewAccount` controller), and so does the
    flip (every row whose layout holds `AccountId`). Its message asks to
    preserve the codec or publish a governed storage successor and migration,
    and says the fixture "must not be regenerated to conceal drift". The only
    source that writes the file, the ignored
    `capture_runtime_baseline_storage_layouts`, creates it only when it is
    absent and reports no moved rows, so it cannot give the tables below. Ruling
    by the coordinator (2026-12-11), in effect for the local candidate only: the
    regeneration phase re-derives the baseline with a printer that exists as
    source (`2dad89d8a1`, below), and the regeneration commit lists every moved
    row in two separate tables: rows that the cutover alone moved, each with its
    step and cause, and rows that were already drifting at main, each with the
    commit that moved it (the contracts lane supplies these). No ruling accepts
    the second table. It is an owner decision, and an adoption blocker for any
    network that keeps State (Minamoto's checkpoint State inventory, item 19),
    not for a fresh genesis. Owner decision: accept the second table into the
    baseline, or require each of its rows to keep its codec or move to a
    governed storage successor with a migration.

    The origin of the drift on main is measured (the formal lane, 2026-12-12;
    the decision stays with the owner). The pin, 458 rows, was last written by
    `f3bebe5cdd` (2026-11-27). Since then `iroha_crypto::algorithm::Algorithm`
    gained two variants: `MlDsa87` (`c4fcdb2710`, 2026-11-30) and `AigisSig2Sm3`
    (`0c4b976d5e`, 2026-12-02; not `b5344f425c`, the commit the contracts lane
    named). Exactly the 135 rows whose layout reaches `Algorithm` drift: 112
    through `AccountId`, 14 through `PublicKey` without `AccountId` or `PeerId`,
    8 through `PeerId` and 1 directly; 131 under `world.` and 4 under
    `triggers.`; 26 key layouts and 109 value layouts. With both variants
    removed, the printer reproduces the pin for 134 of them. The 135th, the
    `world.asset_definitions` value, also reaches `MintabilityTokens`, whose
    count became a `NonZeroU32` (`51ca3d92fe`, 2026-12-09); no other change on
    main moved a row. The printer landed as `2dad89d8a1` (test-only,
    `state/authority_registry/storage_layout.rs`): the ignored
    `print_baseline_storage_layouts` and `print_baseline_storage_layout_types`
    print the pinned table and the types each row reaches, and a test checks
    that it reproduces every pinned row outside the types changed since the pin,
    which it names (`Algorithm` and `MintabilityTokens`).
45. The stored multisig policy bound (section 7.1; the above-Core lane's finding
    on series step 4). Creation carries the controller in the transaction, so
    `max_tx_bytes` (committed, 10 MiB by default) bounds it, but `AddSignatory`
    adds one member per instruction and `FinalizeAccountRecovery` rekeys from
    State, `ensure_controller_policy` checks only algorithms, record gas prices
    a record without capping it, and `MultisigPolicy::new` stops only at 65,535
    members: about 170 MB of ML-DSA-87 keys per record and about 340 MB of JSON
    on `/v1/multisig/spec`. Every rekey keeps the old record, so single
    additions store about n²/2 member entries, and after the flip a policy
    larger than a transaction can never be carried as a witness again, which
    ends direct signing and header-authenticated routes for that account.
    Options: (a) a fixed constant on the canonical encoding of the policy, equal
    to the canonical-request policy bound, so that every stored policy works on
    every surface, with a floor on `max_tx_bytes` in parameter validation; (b) a
    larger stored constant, with such accounts able to transact but not to use
    header-authenticated routes; (c) a bound derived from `max_tx_bytes` at the
    time of the write. Ruling (spec lane at the coordinator's request,
    2026-12-11), in effect unless the owner decides otherwise: (a),
    `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` = 262,144 and `MAX_TX_BYTES_FLOOR_V1`
    = 1,048,576, with the arithmetic, the member counts per algorithm and the
    check sites in section 7.1. Not (c): governance can lower `max_tx_bytes`
    later and strand records that were valid when written. Not (b): one constant
    keeps every stored account on every route, and a larger one would only admit
    policies that still fit no header. The single constant stands: an exhaustive
    check over every account algorithm, with the policy at exactly 262,144 bytes
    and up to 64 entries each naming its own member, gives a largest header
    witness frame of 733,586 of 786,432 bytes (36 ML-DSA-87 and 28
    Aigis-Sig2-SM3 signers, entries 471,024; section 6.3). The bound is a
    product limit: the largest multisig falls from 65,535 members to about 3,318
    for Ed25519, 66 for ML-DSA-65 and 50 for ML-DSA-87. It must land with series
    step 4. Owner decision: confirm, or choose (b) with its stored constant.
46. Minamoto's faucet claim markers (section 9.3.4; the Minamoto lane,
    2026-12-12). `iroha_core` `tx.rs` records each consumed faucet claim in
    `smart_contract_state` under the prefix `faucet_claim_consumed_v1/` followed
    by the hex of H(domain ‖ Norito(authority) ‖ semantic hash), with the domain
    `iroha.faucet.claim.consumed.key.v1\0` and the value
    `FaucetClaimConsumptionRecordV1 { authority, .. }`; Minamoto's release
    `00583776df` has the same marker code. The key changes with the authority's
    bytes, so a row carried with its old key no longer matches its account, and
    the claim it records could be made once more. Options: (a) re-derive each
    key from the re-keyed authority at adoption (I11) and map the value's
    `authority` through `R`; (b) drop the rows and accept one replay of each
    consumed faucet claim. Ruling (coordinator, 2026-12-12), in effect unless
    the owner decides otherwise: (a); two markers that re-derive to the same key
    make the import refuse. Owner decision: confirm (a), or choose (b).
47. The offline program that feeds checkpoint State to the adoption import (the
    Minamoto lane, 2026-12-12). The adoption import crate (section 9.3.6) takes
    State rows as plain bytes and reads no store itself, so a separate offline
    program must read the State dump that adoption blocker 2 calls for and
    hand the crate its rows. No file names who writes that program or who runs
    it. The coordinator (2026-12-12) records it as an adoption blocker under
    outstanding operator decisions (section 9.3.1, blocker 3), separate from
    access to the claim application (blocker 1) and from the State inventory
    itself (blocker 2). Decision needed: an author and an operator.
48. An unobserved parse under a node-local outer decode scope (lane ivm,
    2026-12-12, while re-cutting B8; section 11). Where no observer watches a
    parse, and a node-local outer scope has the same ceiling as an inner scope
    that the parse derives from its input, the outer layer can absorb a forged
    inner length: the refusal then matches the live outer scope and is
    classified as local, so that node defers what other nodes reject. It stays
    open (coordinator default, 2026-12-12; the owner may overturn it). The B10
    review found one instance (its F5, section 11): an instruction frame whose
    nested sequence count exceeds its own canonical ceiling defers on a node
    whose outer ceiling coincides and is rejected by a node with a wider one.
    B13 fixes it at the source, with a shared Norito helper that observes the
    nested decode before installing the limits the input derives, and an
    equal-ceiling control. Lane ivm then lists every unobserved parse under a
    node-local outer scope that installs an inner scope derived from its input,
    and the coordinator decides the rest before any network qualification.
49. Downloads for the SDK suites (the sdk-ks lane, 2026-12-12).
    `csharp/global.json` pins the .NET SDK 10.0.403; this machine has 10.0.203,
    so the lane's C# runs used a scratch `global.json`. The Android modules
    `:client-android` and `:kagemusha-wallet-android` need the Android SDK and
    Maven artifacts that are not on this machine. Each download needs the
    owner's yes. Decision needed: which downloads to allow.
50. The configured archive ceiling in consensus decoding (the B10 review's F1,
    section 11). Norito's slice decoders check the node-configured archive
    ceiling before they check that a declared payload exists, so a short frame
    that declares a length between two nodes' ceilings completes different
    errors on the two. In option (a),
    `B16-norito-existence-before-configured-cap` moves all input-derived
    checks, including payload existence and the frame's expansion allowance,
    ahead of the configured ceiling in every slice decoder. Streaming readers
    return a distinct error. A configured ceiling refusal after those checks
    defers. Option (b) sets a protocol bound for consensus decoding and keeps
    the configured ceiling for operational readers.

    Rulings 16 and 17 (coordinator defaults of 2026-12-12 that the owner may
    overturn) adopt (a) after B13 and series step 5, before any network
    qualification. Until then B10 keeps the error distinct and completed.
    Its two-ceiling test requires equal branches and verdict classes at all
    five callers, byte-identical committed results at the executor, block and
    router, and explicit pins for the differing internal trigger and SNS
    diagnostics. B8 must show per host JSON caller whether detail reaches
    committed bytes and use one ceiling-independent reason wherever it does.
51. Connect's default frame bound (Q-S6-7 and Q-S6-8, section 6.4). From
    series step 6 an ML-DSA-87 approval carries a key field of 23,345 bytes and
    no longer fits the pre-step 6 default of 64,000 bytes.
    The P2P Connect cap of 131,072 bytes includes the relay envelope, so
    using that cap for the bare frame would allow local delivery to succeed
    while relay fails. Option (a) raises the step 6 default to 96,000 bytes
    throughout Torii and the SDKs. Test the largest single-key approval
    against the default and the default plus overhead against the P2P cap.
    Option (b) keeps 64,000, so ML-DSA-87 wallets need an operator-raised
    bound and the default test uses ML-DSA-65. Rulings 18 and 27 adopt (a)
    as the coordinator default of 2026-12-12, which the owner may overturn.
    A measured approval above 87,000 bytes reopens the ruling.
52. The controller status in the App API's fan-out (the s6 lane's Q-S6-5,
    section 7.1). `GET /v1/accounts/{account_id}` and
    `/v1/internal/accounts/{account_id}` decide the `controller` status against
    the route's own bound, which is node configuration, so two peers with
    different bounds can answer `recorded` and `too_large` for the same record,
    and the fan-out answers `409 route_conflict`. Ruling (coordinator default,
    2026-12-12; the owner may overturn it): accepted, as for any other answer
    that depends on a bound, and pinned by a test; identically configured peers
    agree. The alternative is a protocol constant for these two routes. Owner
    decision: confirm, or choose the constant.

## Appendix A. Reference algorithm

```python
import hashlib

PERSON = b"iroha:acct:id:v1"
# Account curve identifiers by canonical algorithm name (subset; never wire tags).
CURVE = {"ed25519": 0x01, "ml-dsa": 0x02, "secp256k1": 0x04, "sm2": 0x0F,
         "ml-dsa-87": 0x10, "aigis-sig2-sm3": 0x11}
SYMBOLS = ("123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
           "ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽ")

def digest(preimage):
    return hashlib.blake2b(preimage, digest_size=48, person=PERSON).digest()

def single_id(algorithm, key):  # 50 bytes: 0x04 | curve | digest
    c = CURVE[algorithm]
    payload = (bytes([0x00, c, len(key)]) if len(key) <= 255
               else bytes([0x02, c]) + len(key).to_bytes(2, "big")) + key
    return bytes([0x04, c]) + digest(b"\x04" + payload)

def multisig_id(threshold, members):  # members: [(algorithm, weight, key)]
    members = sorted(members, key=lambda m: (m[0].encode(), m[2]))
    payload = bytes([0x01, 0x01]) + threshold.to_bytes(2, "big") + len(members).to_bytes(2, "big")
    for algorithm, weight, key in members:
        payload += bytes([CURVE[algorithm]]) + weight.to_bytes(2, "big") + len(key).to_bytes(2, "big") + key
    return b"\x0c\x00" + digest(b"\x0c" + payload)

def protocol_id(domain, fields):
    frame = lambda b: len(b).to_bytes(8, "big") + b
    pre = b"\x14" + frame(domain) + len(fields).to_bytes(8, "big") + b"".join(map(frame, fields))
    return b"\x14\x00" + digest(pre)

def checksum(data):  # Bech32m over hrp "snx"
    gen = [0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3]
    values, acc, bits = [3, 3, 3, 0, 19, 14, 24], 0, 0  # expanded "snx"
    for byte in data:
        acc, bits = (acc << 8) | byte, bits + 8
        while bits >= 5:
            bits -= 5
            values.append((acc >> bits) & 31)
            acc &= (1 << bits) - 1
    if bits:
        values.append((acc << (5 - bits)) & 31)
    chk = 1
    for v in values + [0] * 6:
        top, chk = chk >> 25, ((chk & 0x1FFFFFF) << 5) ^ v
        for i in range(5):
            chk ^= gen[i] if (top >> i) & 1 else 0
    chk ^= 0x2BC830A3
    return [(chk >> (5 * (5 - i))) & 31 for i in range(6)]

def i105(data, sentinel="sora"):
    zeros = len(data) - len(data.lstrip(b"\0"))
    n, digits = int.from_bytes(data, "big"), []
    while n:
        n, r = divmod(n, 105)
        digits.append(r)
    digits = [0] * zeros + digits[::-1] + checksum(data)
    return sentinel + "".join(SYMBOLS[d] for d in digits)
```
