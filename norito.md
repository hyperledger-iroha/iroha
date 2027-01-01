# Norito Format (v1)

This document is the source of truth for Norito's on-wire encoding in the
Iroha workspace. It defines the header, flags, and the canonical length and
string layouts used across components.

Norito's first-release Rust implementation targets `std` only. There is no
WASM/no-`std` codec branch, panic containment is always active at fallible
decode boundaries, and build features do not weaken those safety rules.

Rust bare payload writers use the object-safe `SerializePayload` contract.
`NoritoSerialize` adds typed frame ownership. Borrowed field adapters can
implement or derive `SerializePayload` without acquiring a root-frame identity;
generic frame writers require `NoritoSerialize` explicitly. This separation
does not change the V1 header, payload layout, checksum or signed bytes.
`core::PayloadRef` forwards an existing field's binary and JSON serialization,
length hints, and errors without inserting a wrapper field. It has no decoder
or frame identity; its containing record retains the canonical schema.
For generic payload-only fields, use `PayloadRef(&value)` to retain the original
owner while forwarding its bytes; a plain `&T` is not a payload adapter. Executor
V1 validation encodes this adapter inside the bare `Validate` payload and prepends
the existing fixed `u64` total-length prefix. Owned and borrowed targets
therefore produce identical executor input bytes and decode through the existing
owned target. This does not equate generic nominal frame identities or add a
borrowed decoder.

`DeserializePayload<'a>` owns `deserialize` and `try_deserialize` within the
active bounded payload context. Both typed frame directions are blanket
implementations over the corresponding payload trait and `NoritoSchema`.
`NoritoSchema::static_nominal_name()` may expose a complete literal nominal
identity without copying it. `schema::identity::nominal_name::<T>()` borrows that
literal or retains the existing owned generic composition. Derives expose a
literal only when there are no type, const, or erased lifetime arguments. This
changes no identity bytes, frame projection, payload layout, or schema hash.
Derives also expose `static_frame_name()` for a complete literal root identity:
the explicit `frame` declaration, or the complete nominal literal when there
is no projection. Dynamic generic and erased lifetime names remain composed
unless a fixed root projection is explicitly declared. Frame hashes and bytes
are unchanged; generic-name and serializer resource admission remain separate
obligations.

`NoritoSchema` declares one nominal identity and one root-frame projection;
`schema::identity::frame_hash` computes the fixed digest used by every typed
reader and writer. Neither direction has an independent hash method.
Codec derives emit payload implementations; use `#[derive(NoritoSchema)]` with
`#[norito_schema(name = "...")]` for a framed owner. A field-only payload
needs no frame identity. The retired `#[norito(schema_name = "...")]`
attribute is rejected.

Bare `Decode` requires `for<'de> DeserializePayload<'de> + SerializePayload`.
Canonical field/container decoders use those payload contracts for
reconstruction and byte comparison; exact slice helpers use `DeserializePayload`
with `DecodeFromSlice`. They do not require a frame identity. Typed frame callers
explicitly require the appropriate `NoritoSerialize`/`NoritoDeserialize`
contracts. Option fields use the same
canonical child decoder as other owned fields, preserving advertised layout
flags and field, allocation and nesting limits. Option, tuple and result slice
decoders reject unread bytes inside a declared child field with a typed length
error in every build profile; bytes after the complete outer value remain
available to a prefix-decoding caller.

The executed block wire hash streams the version prefix and the canonical frame.
The framing checksum pass supplies the payload length for archive admission before
the writer receives the first byte. Bounded codec work still charges the separate
size pass. The output pass checks the measured length, checksum and layout.

The opt-in `core::with_prepaid_validation` scope joins the cumulative decoder
controls to an original reservation from the same allocation pool before typed
transient validation. The reservation covers the entire allocation allowance
and stays alive until decoded values, serializer scratch and owned errors retire;
nested or foreign-pool scopes are refused. `with_enclosing_depth` carries a
borrowed parser's enclosing depth into the same original counters. `try_box_for_decode`
admits a typed box before fallible allocation. `with_bounded_encode_work` shares
one cumulative serializer allowance with exact-payload comparison or streaming
semantic hashes. `EncodeWorkBudget` and `with_cumulative_encode_work` retain and
debit a root-wide allowance across successive bounded calls, including unwind;
per-frame and recursion ceilings remain enforced. A fixed native recipe may use `write_canonical_payload_with_identity`
with a separately audited literal equal to the original type's frame identity;
this retains the original alignment and checked two-pass writer without permitting
dynamic identity construction in ordinary bounded writers.
The lifecycle Action scanner uses these scopes for individual dynamic
instructions and complex filters. Its crate-private validator scope selects
static built-in decoding without exposing that semantic switch through the public
prepaid allocation capability. Encoding, including bounded lifecycle semantic
hashes, always honors the installed instruction registry; only a cold uninstalled
registry uses the identical built-in encoding inventory. This does not alter ordinary codec behavior,
any frame or payload layout, or any schema identity. The scopes establish
resource custody, not activation, authorization or authenticated coverage.

`Decode`/`NoritoDeserialize` and `DeserializePayload` derives accept
`#[norito(validate = "path")]` for fallible owner validation. The function
consumes the reconstructed value and returns `Result<Self, norito::Error>`;
typed errors propagate unchanged. Each successful reconstruction invokes the
hook once, including generated slice decoders and unit records. Serializers
and JSON decoders do not invoke this binary hook. Validation must preserve
canonical fields rather than normalize external input.

`MultisigPolicy` and `MultisigMember` use this hook to call their existing
checked constructors directly. Their private field carriers serve strict JSON
decoding only; binary decoding retains the public owners' declared identities
and does not cast archived values to a second wire type.

## KAGEMUSHA ledger verifier installation

The first-release `KagemushaWalletLedgerActionV1` includes the closed
`InstallVerifierPack { asset: [u8; 32], manifest_digest: [u8; 32], pack: Vec<u8> }`
action. The enclosing instruction retains its original exact scheme identity.
These fields carry an installation request, not a native proof verdict. Core
requires the real registered reserve account and asset permission, independently
pins the signed manifest identity, authenticates every native original, and
stores one immutable canonical World row. The row's fixed key tag is 14; its
value schema and bounds are specified in
[`kagemusha_wallet_wire_v1.md`](specs/kagemusha_wallet_wire_v1.md#310-ledger-native-verifier-installation).
Existing proof-consuming actions use that same-overlay installed owner and
retain native proof quotas and complete accumulator decisions. No alternative
or compatibility action accepts retired artifact layouts.

## Contract error presentation metadata

The V1 `EmbeddedContractInterfaceV1` payload appends `error_messages` after
`error_types`. Each entry is the ordered record `(error_type: String, code:
u32, message: String)`. The catalog is sorted uniquely by UTF-8 identity and
numeric code, references declared variants, and limits each nonblank message
to 4096 UTF-8 bytes. `ContractManifest` and its signature payload carry the
optional catalog between `error_types` and `kotoba`; empty compiler catalogs
are represented as `None` there. `ContractRejection` appends `message:
Option<String>`, resolved from the originating authenticated interface.
Presentation text does not enter nominal error descriptors or their schema
hashes. It remains covered by the complete artifact hash and manifest signature.

## Header

A Norito frame includes the header below, which identifies the schema and
payload layout and carries the checksum. A bare payload omits this header.
Its enclosing protocol must specify the layout explicitly.

| Field | Size (bytes) | Notes |
| --- | --- | --- |
| Magic | 4 | ASCII `NRT0` |
| Major | 1 | `VERSION_MAJOR = 0` |
| Minor | 1 | `VERSION_MINOR = 0x00` (current layout) or `VERSION_MINOR_DENSE = 0x01` ([dense layout](#dense-layout-header-minor-1)) |
| Schema hash | 16 | First 16 bytes of a domain-separated SHA-256 schema digest |
| Compression | 1 | `0 = None`, `1 = Zstd` |
| Payload length | 8 | Uncompressed payload length (u64, little-endian) |
| CRC64 | 8 | CRC64-XZ (ECMA polynomial, reflected, init/xor all ones) over the payload |
| Flags | 1 | Layout flags (see below) |

Total header size: 40 bytes.

Alignment padding:
- In uncompressed minor-0 frames, typed writers, readers and exact comparisons
  use the precise number of zero bytes required between the header and payload.
  A type with 128-byte alignment requires 88 bytes after the 40-byte header.
- An untyped archive view accepts at most 64 zero bytes of padding. Decoding
  through that view checks the exact padding once the type is known.
- Dense frames and compressed payloads have no alignment padding.

In-memory archived handles:
- `Archived<T>` is a zero-sized, byte-aligned address marker. It never contains
  a Rust `T`, so unvalidated wire bytes are not exposed as a typed Rust value.
- Payload footprint and alignment are separate properties exposed by
  `archived_payload_size::<T>()` and `archived_payload_align::<T>()`. Framing
  uses those properties, so making the marker opaque does not alter padding or
  the v1 wire layout.
- Retagging an archived marker changes only the decoder type at the same byte
  address. Every decoder must obtain bytes through an active payload context
  and validate the requested range; a marker alone never authorizes a read
  (see "Payload context and borrowed bytes" below). An enclosing payload never
  widens a nested field's active context, so a field cannot consume sibling
  bytes. Missing context, truncated scalar ranges, invalid Boolean tags, and
  invalid Unicode scalar values are decode errors.
- Because markers are byte-aligned and every read is a bounds-checked byte
  copy, decoders borrow frames, fields, tuple/result/array/heap children and
  prepared slices in place at any address. No alignment copy or zero padding
  beyond the logical payload is made or charged, and acceptance of a frame never
  depends on the input buffer's address. The wire padding rules above are
  unchanged.

### Payload context and borrowed bytes

Decoders reach their bytes through the payload context: a per-thread record of
the byte slice the running decoder may read, with the frame schema and layout
flags. The Rust API keeps three rules, so that safe code can never obtain
payload bytes that outlive their buffer:

1. **Contexts are closure-scoped.** `core::with_payload_ctx(bytes, || ..)`,
   `with_payload_ctx_flags` and `with_payload_ctx_schema_and_flags` install
   `bytes` for exactly the duration of the closure and restore the previous
   context when it returns or unwinds. The frame handles decode the same way:
   `from_bytes` returns an `ArchivedFrame` (and `from_compressed_bytes` an
   `ArchivedBox`) whose `try_deserialize()`/`deserialize()` install the frame's
   payload, schema and flags only while the decoder runs, and
   `ArchivedRef::try_deserialize()` installs its slice. Validating a frame
   installs nothing, and the handles do not dereference to `Archived<T>`.
   There is no public guard type: a guard value could be leaked with
   `mem::forget` or dropped out of order, and either would leave a context
   installed over freed bytes. The codec's own guard is crate-private, borrows
   its slice for its lifetime and is always dropped in LIFO order.
2. **Markers come only from borrowed bytes.** An `Archived<T>` exists only by
   reference; it has no public constructor and is neither `Clone` nor `Copy`.
   `Archived::start_of(bytes)`, `archived_from_slice` and the frame handles
   place the marker at the first byte of a non-empty slice, borrowing it. Every
   empty slice maps to one shared dangling marker that locates no bytes. Its own
   address could be one past the end of a buffer, which may be the first byte
   of an unrelated adjacent payload.
3. **Bytes live as long as the marker.** `core::payload_slice(&'a Archived<T>)`
   returns the active payload from the marker to its end, and
   `core::payload_range(&'a Archived<T>, len)` exactly `len` bytes there
   (recorded as read), both as `&'a [u8]`. Without a context they return
   `Error::MissingPayloadContext`; for a marker outside the context,
   `Error::LengthMismatch`. A marker at the context's end and the empty marker
   yield only empty slices. A marker strictly inside the context lies strictly
   inside its own source slice too. Two live allocations never overlap, so both
   slices belong to one allocation, and the marker's borrow keeps that
   allocation's owner frozen for `'a`: safe code can neither free nor mutate any
   of its bytes, including the ones past the marker's own source slice that the
   accessor returns.

`core::payload_ctx()` reports the context's base address and length as plain
integers for diagnostics and state checks; it carries no borrow, and code must
not turn it back into a slice. Derive-generated and hand-written field decoders
pass the marker itself to `decode_context_field_canonical`,
`decode_context_byte_array`, `decode_context_framed_byte_array`,
`finish_context_fields`, `with_context_fields` and `trace_struct_decode`; no
generated decoder handles a raw pointer. The former raw-pointer accessors
(`payload_slice_from_ptr`, `payload_range_from_ptr`, the unsafe `read_len_dyn`
and `read_seq_len_ptr`), the unguarded setters (`set_payload_ctx`,
`clear_payload_ctx`, `set_decode_root`) and the unused root-span record are
removed. `crates/norito_derive/tests/ui/fail/payload_ctx_guard_dangling_slice.rs`
and `payload_slice_outlives_buffer.rs` pin that the old dangling-slice program
and its closure-based equivalent no longer compile. None of this changes wire
bytes.

Schema and resource enforcement:
- Typed decoders must reject payloads whose header schema hash does not match
  the expected type. `ArchiveView::decode` performs this check; use
  `ArchiveView::decode_unchecked` only for raw inspection tools. Both methods,
  plus `decode_exact`, always install payload-derived resource limits and
  require the value decoder to consume the complete checksummed payload.
  Zero-filled bytes are valid only as the exact alignment padding between the
  header and payload; a zero-filled logical tail is not a second encoding.

### Fixed framed payloads

`core::FixedFrameLayout<T: NoritoSerialize>` retains one type-derived schema
identity, explicit flag set, fixed payload length and the existing type-derived
alignment padding. Construction checks flags, archive-length policy and length
arithmetic before resolving the schema name once. The original caller must fund
that construction and retain the layout with its backing buffer and I/O owner.

After construction, `write` and borrowed `payload` validation allocate no codec
storage on success or malformed-frame errors. They share the existing bare-frame
header/CRC writer; the V1 bytes do not change. Validation rejects the wrong schema,
flags, compression, length, padding, checksum, truncation or suffix. Input buffer
alignment is irrelevant because returned bytes are borrowed without archived
casts, typed deserialization or a decoder-budget allocation. Both operations
retain the fixed layout and ignore ambient flags. A slice read also checks the
current configured ceiling after validating the complete frame.

The schema owner still defines and validates the fixed fields, discriminants and
reserved bytes. This API does not infer that schema from a payload or accept a
caller-provided schema digest. Writer allocations/errors and partial output remain
with the original I/O owner. Codec success grants no allocation credit, storage
lease, durability or root-publication authority; those require the enclosing
funded storage protocol. Generic decoder limits are not a substitute for funding.

## Header Flags

The final header byte carries the layout flags. V1 defines one flag:

| Flag | Hex | Meaning |
| --- | --- | --- |
| `COMPACT_LEN` | `0x02` | Per-value length prefixes are compact varints. |

All other bits (`0x01`, `0x04`, `0x08`, `0x10`, `0x20`, `0x40`, `0x80`) are
reserved and rejected in headers. In Rust, `WireLayout::code()` identifies
the layout in memory. The dense context code is never a header flag byte.

`COMPACT_LEN` affects per-value length prefixes only. Sequence and map entry
counts remain fixed 8-byte little-endian `u64` headers in both minor-0 layouts. A dense
frame (minor `1`) has no flags; see [Dense layout](#dense-layout-header-minor-1).

The default minor-0 encoder uses compact per-value lengths. It records
`COMPACT_LEN` (`flags = 0x02`) when a compact prefix was emitted and clears
the flag when no such prefix was needed, as for a standalone `u64`. An
explicit fixed-width encoding also carries `flags = 0x00`. Decoders use
the declared minor version and flags without inspecting payload bytes to
guess the layout.
Nested tuple and metadata-entry serializers inherit that exact selection.
They do not merge defaults into an active layout: changing length formats
after an enclosing field has been written would make the frame internally
inconsistent. Defaults apply only when no layout context is active.

### Connect journal records

`ConnectJournalRecordV1` uses minor 0, no compression, fixed-width lengths
(`flags = 0x00`), and the standard CRC64-XZ payload checksum. The 61-byte
payload prefix holds direction (`u8`), sequence, receipt and expiry times in
milliseconds (three little-endian `u64` values), ciphertext length (little-endian
`u32`) and the 32-byte BLAKE3 digest of the ciphertext. The ciphertext must
occupy exactly the remaining payload. A second record begins after the entire
frame. The [shared SDK fixture](fixtures/sdk/connect_journal_record_v1.hex)
encodes app-to-wallet sequence 1, receipt time 0, expiry 60000 and the twelve
UTF-8 bytes of `payload-hash`.

### rANS table V1 checksum

`RansTablesV1.checksum_sha256` is SHA-256 of the complete uncompressed Norito
frame for `RansTablesBodyV1`, including its canonical schema identity and
header, with fixed-width per-value lengths (`flags = 0x00`).
`RansTablesBodyV1::checksum_sha256` owns this domain for both the native table
producer and the runtime loader. Ambient layout guards and the default compact
layout do not change this checksum; the loader accepts only this V1 domain.
This checksum checks the table body, not its optional manifest signature.

## Dense layout (header minor 1)

The dense layout is the second V1 payload layout. A frame declares it with header
`Minor = 1` and flags `0x00`. The current layout (minor `0` with flags `0x00` or
`0x02`) is unchanged and stays in use. A protocol owner selects one layout explicitly:
- an Interface or Storage definition names `<major>.<minor>.<flags>` in its codec;
- a headerless wire names it through its version byte.

Nothing infers a layout from payload bytes. Encoders produce the current compact
layout unless a caller passes `WireLayout::Dense`.

Shared vectors: `fixtures/norito_dense/vectors.json` pins each rule's bare and
framed bytes next to the current compact bytes, and
`fixtures/norito_rpc/transaction_fixtures.dense.json` carries the Norito RPC
fixture transactions in the dense layout, each signed over its dense payload hash
with the same fixture key.

TODO(dense-activation): no ledger definition selects dense yet. Activation needs
the kernel and interface definitions and the specification amendment described in
`specs/live_runtime_upgrades.md`.

Header:
- The 40-byte header keeps every field and offset. `Minor` is `1`.
- The flags byte must be `0x00`, because dense has no layout flags. Any other value
  with minor `1` is rejected.
- There is no alignment padding. The payload starts at byte 40 for every type,
  compressed or not. Decoders reject leading padding in a dense frame.

Payload rules (anything not listed follows the current layout):
1. Every per-value length prefix is an unsigned LEB128 varint in shortest form. This
   covers fields, sequence elements, strings, blobs and map keys and values.
2. Every sequence, map and set count is a varint in the same form. The current layout
   writes a fixed little-endian `u64`.
3. Byte sequences use `[count][raw bytes]`. This includes `Vec<u8>`, `&[u8]`,
   `ConstVec<u8>`, deques, linked lists, sets and heaps of `u8`. Sets and heaps
   retain canonical sort order. Repeated bytes in a heap have no extra framing.
   `SmallVec`, which no transaction or block type uses, keeps per-element framing
   with varint count and prefixes.
4. A fixed `[u8; N]` is exactly `N` raw bytes wherever it appears: an `Option`
   payload, a sequence element, a tuple member or a map key. A record field keeps its
   own field prefix. Dense has no per-byte `[len = 1][byte]` framing for arrays or
   sequences of `u8`.
5. An enum discriminant is its `u32` tag as a varint, which is one byte below 128.
   `Option`, `Result` and `bool` keep their one-byte tags. Fixed-width scalars are
   unchanged.
6. A frame embedded in a dense payload is itself dense. The instruction envelope's
   owner (`iroha_data_model::isi`) specifies its dense form: the wire ID and a
   length-prefixed bare dense payload, with no nested header.

Dense leaves these unchanged:
- field order;
- the positions of per-value prefixes (every derived field and generic sequence element
  stays length-prefixed);
- the `Option`, `Result` and `bool` encodings;
- fixed-width scalars;
- the formats this document fixes explicitly: the `BigInt` `u32` length, Kotodama
  numeric frames and the rANS checksum domain;
- schema hashes and CRC64.

Each value has exactly one dense encoding: shortest varints, flags `0x00`, no
padding and no trailing bytes. A minor-0 frame never decodes as dense, and a minor-1
frame never decodes as the current layout.

## Length Prefixes

The advertised layout determines every length prefix.

- In minor 0, `COMPACT_LEN` selects unsigned varints for fields, elements,
  strings and blobs. With the flag clear, prefixes use 8-byte little-endian
  `u64` values. Dense always uses shortest-form varints.
- Sequence length headers are fixed 8-byte little-endian u64 in minor-0 layouts and
  shortest-form varints in the dense layout.
- The first-release standalone election finalization instruction, retained
  `ElectionState`, Torii tally response, and IVM `VoteGetTallyResponse` encode
  each option weight as canonical `u128`. Proof public-input limbs are 32-byte
  little-endian values whose upper 16 bytes must be zero; no `u64` tally layout
  or fallback decoder is admitted.
- `Vec<u8>` and borrowed `&[u8]` use `[count][raw bytes]` in all layouts.
  Borrowed slices stream without copying their backing bytes.
  In JSON, byte slices and vectors serialize as arrays of numbers. Fixed-size
  `[u8; N]` values serialize as uppercase hexadecimal strings.
- Other sequences use `[len][payload]` for each element, except for the
  [dense byte sequences](#dense-layout-header-minor-1) described above.
  `write_element_slice` reads byte runs directly from the source slice.
  Dense writes them raw. Minor 0 frames up to 256 bytes per write, using
  the same length-one prefixes, write boundaries and charges as the iterator.
  A full run includes the charge for the next byte when one is available.
  `SmallVec` always frames its elements, with fixed-width prefixes in both
  minor-0 layouts and varints in dense.

Encoders never trust a declared length and never retain a second copy of the
encoded payload. How a length-delimited field obtains its length depends on the
destination:

- Growable byte buffers and fixed scratch serialize an unmeasured child
  once, then fill in the number of bytes written. They reserve eight bytes
  for a fixed prefix and normally one for a compact prefix. A preallocated
  frame can reserve three bytes for up to 16 leading compact prefixes when
  at least 16,387 bytes remain. This avoids moving bodies from 16 KiB through
  2 MiB minus one byte, and limits extra work for sequences of small fields.
  If the actual width differs, the encoder shifts the body once to fit the
  canonical prefix. If the wider prefix cannot fit in scratch, the entire
  staged field is discarded, even if the serializer ignores the error.
  For a fixed outer prefix, `encode_canonical_with_prefix` reserves room for
  that prefix and the Norito header before serializing. Kura's signed block
  version byte uses this path. `core::to_bytes_in_with_prefix` uses the active
  layout and lets the caller supply the output buffer. The P2P writer reserves
  the complete record, including the authentication tag, before writing the
  canonical inner frame. Only the payload contributes to the frame CRC.
- A length-only destination adds the child's bytes to its own total and then
  the prefix they require, again in one pass.
- An exact comparison (`decode_canonical`, `verify_exact_frame`,
  `verify_exact_canonical_frame`, `codec::verify_exact_payload`, prepared and
  nominal-text frame checks, and the canonical field fallback) reads each
  child's length from the expected bytes instead of measuring the child. The
  child is then compared within exactly that length. The bytes match exactly
  when the declared prefix decodes canonically to `L`, the child writes exactly
  `L` bytes, and those bytes match; canonical varint decoding admits only the
  shortest encoding, so this is the measured path's verdict without its
  measuring pass. A top-level frame compares its payload first, then the header
  those payload bytes determine. Comparison allocates nothing. The signed block
  wire decoder checks its version prefix and canonical size, then uses this
  same verifier on the complete Norito frame. Versioned signed transaction and
  entrypoint decoders compare their measured V1 wire against the input in
  place, charging the full measured wire extent to the admission budget.
- Both the certificate-free and complete stored block hashes can retain up
  to 128 nested lengths on the stack during a counting pass. Counting reserves
  each position before visiting its children and fills it with the actual byte
  count on return.
  When a subtree exceeds the table, its recorded ancestors still include
  every descendant. A measured field of up to 2 KiB fills one shared stack
  slice and reaches the digest writer in one write. A recorded child starts
  after its exact prefix, so a wide compact length needs no payload shift.
  The encoder checks the actual byte count of each recorded child against
  its own length, even when changes to siblings would cancel out. The complete
  field must also match its measurement. If a serializer replaces the
  destination of a measured field in scratch, the enclosing write fails
  with `LengthMismatch` even if the serializer ignores the error. Larger fields stream
  through their measured bounds. Once the table fills, an unrecorded
  descendant can still use the shared slice. Its emitted byte count supplies
  the length prefix, and both prefix and payload must fit the enclosing
  measurement. On overflow the writer measures that child again before
  emitting any part of it. Each pass owns its scratch space.
  For one immutable signed block projection, `core::RepeatedImmutablePayload`
  can carry up to 16 lengths from the checksum pass into the output pass.
  The table covers outer fields and nested fields larger than the scratch
  buffer. The second pass still checks the emitted lengths. Small children
  can supply their own prefixes from their scratch bytes. Layout changes
  discard the table. Exhaustion resumes ordinary measurement. Enclosing
  decode, count and work limits retain the ordinary traversals.
- Field framing borrows the thread's layout, budget and compact length
  marker together. Nested encoders save and restore the marker separately
  from layout and payload scopes.
- For repeatable immutable sources, `codec::encode_adaptive_into_scratch`
  frames a single bare V1 value directly into caller-owned storage. Only a
  complete encoding exposes a length. Exhaustion, including a wider prefix
  that no longer fits, discards the entire attempt. Active decode, count or
  work scopes decline before visiting the source. Callers use ordinary
  encoding on a miss, so the scratch size sets no wire limit.
  Without a length table, immutable scratch can frame an embedded value
  around the payload emitted in one pass. During length replay the streaming
  path keeps the embedded fields out of the enclosing table.
- `core::try_canonical_frame_into_scratch` reserves the V1 header and
  alignment padding before the same bare encoding. On success it fills the
  header with the schema identity, actual compact-length usage, payload
  length and CRC64, and zeroes the padding. The same repeatability and
  accounting constraints apply. Only the returned prefix of the destination
  is a complete canonical frame.
- `core::unmetered_encode_root` also checks that no enclosing value has
  consumed any of the nesting limit. Code reusing a complete constant frame
  or its length must establish the layout and fixed shape independently.
  `core::copy_encoded_bytes` uses the same exact, fallible allocation as
  bounded encoding and charges the enclosing allocation budget. It does
  not check the contents.
- Other streaming destinations (a writer or a checksum) must emit the length
  first. It measures the child with a counting pass, then constrains the write
  to that length and fails with a length mismatch if a stateful serializer
  changes between the two passes.
- A bounded work or count scope (`with_bounded_encode_work`,
  `encoded_payload_len_bounded`) fixes the charge of every measurement and
  write, so every destination measures first while one is active.

All of these produce identical bytes and verdicts. Allocation failures in temporary codec
buffers are returned as errors rather than using infallible `Vec` growth.
The field writer takes only its destination and value. Generated serializers
and manual callers do not construct per-field scratch buffers.

The length-only encoder has its own counting destination. Core field and
container helpers measure each child once during that pass, then add its measured
length without replaying its body. This prevents nested count/write pairs from
doubling work at every level. Only a helper that owns the measurement may do this;
caller-supplied lengths and optional length hints remain untrusted. Byte writers,
checksum writers, canonical comparisons, and separately constructed nested
buffers always receive actual bytes. Count overflow remains an error even if a
custom serializer ignores an individual failed write.
For a length-prefixed child the counter records the starting offset, visits the
child, then adds the prefix width for the observed difference. A fixed array can
advance an unbounded counter by its width. Exact scopes and active work or count
limits still see each write through the ordinary accounting path. Typed and
untyped Iroha hashes both write their original 32 marked bytes directly.

`core::SequencePayloadLength` retains exact generic element-sequence lengths
incrementally. Each append counts its supplied element once under a validated,
frozen layout; snapshots and reads use constant-size counters. It includes the
sequence count and element prefixes, and rejects overflow.
This is an observation of the supplied elements, not a serializer or a promise
about later bytes: callers must preserve their values and serialization behavior.
This counter excludes raw byte sequences, including `Vec<u8>` in every layout
and `ConstVec<u8>` in dense.

Embedded instruction frames retain the counting destination through a
codec-owned prefix writer. A size-only pass measures the concrete payload and
adds the fixed header/alignment overhead; it does not construct a checksum writer.
A byte buffer appends the payload once, reads its length, checksum and layout
flags from those bytes, appends the prefix, header and padding, and rotates them
in front of the payload without scratch storage. An exact comparison counts the
payload once, compares the prefix and header (a matching payload's checksum is
the checksum of the expected bytes it must match), then compares the payload
within its counted length. Other streaming output still computes and checks
length, checksum, and finalized flags across two passes. The prefix runs in the
enclosing layout context and receives the frame's destination; it is
higher-ranked over that destination's lifetime. A prefix must append to the
supplied destination. An incompatible destination or invalid frame extent
fails with `NonCanonicalEncoding`.

Buffered frame encoders compute the payload CRC64 once over the finished bytes;
streaming frame writers batch small serializer writes before each checksum
update. Bare payloads carry no checksum and compute none. Element-framed
sequences and arrays of `u8` emit each `[len = 1][byte]` element from a stack
block instead of a nested measurement per byte, preserving the layout check,
count allowance and compact-length marker of the per-element path. Their
decoders accept canonical `[len = 1][byte]` runs in one pass with the same
checks and charges in the original order; any other input takes the
per-element decoder and its original rejection. The bytes are unchanged.

Unmetered buffers and unbounded streams batch length-prefixed fields into
fixed stack storage for vectors, arrays and borrowed element slices of
other built-in fixed-width scalars.
Each scalar uses its little-endian wire width, including eight bytes for
pointer-sized integers. The encoder checks the total extent before issuing a
fallible buffer reservation. An unbounded counter can use that extent directly.
Arrays still omit the count. Exact scopes, recorded child lengths, scratch
destinations, comparisons and metered work retain individual field writes.

Element sequences of derived records whose only encoded field is a `[u8; N]`,
`N <= 126`, emit their `[len = N + 1][len = N][N raw bytes]` elements from a
stack block in the layouts with compact lengths. Bounded work and count scopes
keep the per-element path, which charges every element. The bytes are unchanged.

The signature decoder admits the sequence once and inspects every one-byte
prefix under the declared layout. For an exact run, one stateless field
ceiling check covers the entire run and the last prefix records the furthest
access. A malformed run or insufficient ceiling takes the ordered element walk,
preserving its first failure and any bytes already written.

`Metadata` projects borrowed entry views into the same element-sequence writer
as `ConstVec`, preserving its sequence-of-tuples layout without collecting entries.
The writer derives cardinality from an exact-size iterator, measures and writes
each element in a single pass, and rejects an iterator whose yielded element
count differs from its reported length.

Varint encodings must fit in `u64` and use the shortest (canonical) encoding;
overflow or overlong encodings are rejected.

## Binary Sequence Span Planning

Slice readers for standard collections and prepared sequences parse the count
once per attempt. They keep the count and prefix width with the original slice
and layout. Before reserving storage, they check for enough bytes to hold
one length prefix per framed element or two per map entry. A raw byte
sequence must have room for the declared byte count.
A caller-supplied count is checked against the input. A retained plan checks
its source binding and charges the current scope again on each preparation.

Inspection enforces the per-sequence limit without charging cumulative
elements. The slice readers for maps, sets, queues, lists and heaps reserve
the destination before charging cumulative elements. Vector readers validate
all framed element spans before reserving the destination. A zero charge
still checks its layer limit.
Raw and element-framed byte vectors, fixed-width scalar vectors, deques and
binary heaps request exact destination capacity for the declared count.
This avoids spare slots for short collections without changing the order or
size of budget charges.

For framed fixed-width scalars in vectors, deques, linked lists, sets and
binary heaps, the slice reader checks every declared length before decoding
values or inserting entries. A late framing error therefore precedes a
duplicate set entry. Uniform prefixes let the reader compute field positions
by stride. A single budget can admit the field bytes in one atomic charge.
Nested budgets, tight limits and irregular framing use the ordered field
walk so the first error and partial charges stay the same. Both paths retain
the logical span charge without allocating a table of offsets. Diagnostic
tracing still uses the general planner.

Sequence plans follow the declared layout.

- Minor 0 uses a little-endian `u64` count followed by fixed or compact
  element lengths. Dense uses a canonical varint for both count and lengths.
  Raw byte sequences have no per-element length prefixes.
- The plan returns element byte ranges in original sequence order and the total
  bytes consumed from the sequence payload. Semantic decode and validation still
  happen on CPU and must report failures in original index order.
- Each declared element span is authoritative. A zero-length span is valid only
  when that element type's canonical encoding is empty; it is never treated as
  a missing length whose payload can be recovered from following bytes.
- Planning is scalar and deterministic. Decoders do not dispatch sequence span
  planning to GPU helpers.

### Counted length framing and encode depth

A streaming destination sizes every length-delimited field by running its
serializer against a counting sink (buffers and length-only destinations frame
each child from its actual output instead; see [Length Prefixes](#length-prefixes)).
Norito then emits that measured length and constrains the output
pass to the same byte count. Nested counted children share the original encoder
and an active exact-length scope: successful writes advance one offset, and
scopes enforce the smaller child/enclosing end before forwarding bytes. This
avoids routing each emitted byte through a separate writer for every ancestor.
Overruns remain sticky even when a serializer suppresses an I/O error; short
successful writes fail the final exact-length check. The arbitrary-writer
`serialize_to_writer_exact` seam still verifies actual output separately.
`codec::verify_exact_payload` compares the fixed V1 bare encoding with retained
source bytes and rejects byte drift, overrun and trailing suffixes. It creates no
second output buffer and restores the ambient encode context. Custom serializers
still own their scratch allocations. Native lane batch decoding borrows its
original payload directly; this removes redundant input/output copies but does
not establish complete decoded-graph resource funding.

`encoded_len_hint` and `encoded_len_exact` are optional diagnostics; canonical encoding never trusts them for framing,
admission, or buffer reservation. This prevents a recursive or incorrect
length oracle from exhausting the stack, forcing a payload-sized speculative
allocation, or understating the bytes accepted by the output pass.

Unit-record size hints use the same zero-field layout calculation as other
structures. A unit record's payload is empty in every layout; both length
diagnostics report zero. Canonical framing continues to measure actual
serialization rather than trust either hint.

Use `canonical_frame_len` to count the exact uncompressed V1 frame emitted by
`encode_canonical`, including for resource admission and length-prefixed hashes.
Both ignore ambient layout guards and restore the caller's guard on return.
The lower-level `core::encoded_frame_len` follows the active layout, matching
the corresponding layout-aware encoder.

Fixed-width scalar fields (`u8`..`u128`, `i8`..`i128`, `usize`, `isize`,
`bool`, `char`, `f32`, `f64`, and the `NonZero` integers) are decoded in place
from their declared span. The decoder applies the same per-field ceiling,
nesting-level check, exact-width requirement and access record as the general
field decoder, in the same order, without installing a nested payload context.
A differential test holds the two decoders to identical results and errors.
A general nonempty canonical field framed inside an active parent propagates
its observed range when leaving the nested context. If that range covers the
field exactly, the parent needs no second access record. Partial consumption,
prefix boundaries and independently supplied slices still reconcile the
decoded value with the original bytes as before.

Derive-generated serializers and length diagnostics also enforce
`MAX_VALUE_NESTING_DEPTH`. Recursive in-memory values therefore return a
typed `NestingDepthExceeded` error through fallible encoding APIs before native
stack exhaustion. The guard changes no accepted wire bytes or field ordering.

### Decode-scoped resource limits

The Torii resource-names reader applies its protocol's 128 MiB wire ceiling to the
outer archive with `canonical_frame_payload_with_archive_limit`. It bounds the
decoded graph with `native_resource_names_state_decode_limits`, preserves stricter
enclosing budgets, and requires the decoded value to re-encode to the exact frame.
The default archive ceiling for other readers remains 64 MiB.

Both `canonical_frame_payload` and `canonical_frame_payload_with_archive_limit`
take a `WireLayout::code()` value. They compare it with the layout declared by
the minor version and flags together. Fixed and dense frames both carry zero
flags. The explicit bound changes only the archive ceiling for that call.

Slice decoders validate the envelope before refusing the configured ceiling.
They check the schema and layout available to the reader, the payload's exact
extent, allowed alignment padding and checksum. Compressed slices charge their
expansion against the frame-derived allowance or the caller's explicit decode
budget first. Before allocating the output, the slice decoder checks that a
single zstd frame spans the body and that any embedded content size agrees
with the Norito header. A failed extent or size check returns `LengthMismatch`.
The decoder borrows the compressed input and reads directly into the output
in chunks of up to 64 KiB. Above the configured ceiling it hashes chunks in
a fixed buffer without retaining the expanded payload. Both paths require
the exact declared expansion, complete input consumption and a matching
checksum. A missing payload, damaged frame or excessive expansion therefore
has the same error at different configured ceilings.

`core::from_bytes` borrows the validated payload without an allocation charge.
For uncompressed input, `core::from_compressed_bytes` charges the payload length
to enclosing budgets after envelope validation and before copying the bytes
into its owned archive. Header and padding bytes are excluded.

Only a verified envelope can produce `ConfiguredArchiveLimit`. This local
refusal survives nested binary and JSON decoding and defers execution.
The envelope check makes no claim about the payload's type-specific semantics.
A stream cannot establish that the payload exists before admitting a read.
It reports `ArchiveLengthExceeded` for an excessive declaration. That
error also denotes explicit per-call bounds and encoder size checks and
cannot authorize a local retry.

Archive byte limits do not bound collection reservations: an eight-byte
sequence header can advertise an element count far larger than the containing
payload, while nested length-delimited fields can amplify otherwise modest
archives. The root and `core` byte-slice `decode_from_bytes` entry points,
exact-slice decoders, and all `ArchiveView` decode methods therefore install
`canonical_decode_limits(frame_or_payload_len)` automatically. This also
charges a compressed frame's declared uncompressed length before reserving or
decompressing it, so a tiny frame cannot request an allocation up to the global
archive ceiling.

The exact-slice helpers isolate their fixed-layout decoder state and restore
the caller's flags, payload context and schema on both success and
failure. This isolation does not reset enclosing resource counters: nested or
repeated decodes continue charging the original caller's budget, and a refusal
retains its original scope identity.

`core::with_decode_depth_scope` lets a schema-directed dynamic container enter
the same existing nested-value guard as a typed field decoder. It preserves
the original budget's refusal and restores depth on success or failure; it
neither resets cumulative counters nor grants schema or allocation authority.
The new, unselected [generic carrier codec](specs/runtime/generic_carriers_v1.md)
uses it for its explicitly defined container grammar. No native Norito layout
changes through this scope helper.

`ArchiveView::decode_exact_with<T, R, F>` keeps `T` as the original wire
schema and padding owner while permitting a callback to return a different
result `R`, such as a borrowed payload view with prepaid field allocations.
The same scoped flags, payload-derived limits, stricter outer limits and exact
consumption checks apply. The callback must still validate its field structure;
framing alone grants no canonical-value or finality authority. This API changes
no wire bytes or layout.

`core::borrow_canonical_text<T: NominalText>` borrows the single UTF-8 payload
of an explicitly declared nominal text type. The original type supplies its
literal frame identity, alignment and model byte ceiling. Existing header,
checksum, length and exact-consumption checks are followed by the same canonical
streaming frame writer, with no owned string, aligned copy or decode-scope
allocation. Outer field limits remain active. This establishes only canonical
framing: model syntax and exact NFC validation remain separate, with scratch
admitted before normalization. Name and StatePath share the payload reader and
canonical NFC predicate with their owned decoders. This changes no wire layout.

Hosts decoding untrusted data with narrower semantic bounds must additionally
use `decode_from_bytes_with_limits` (or `decode_from_reader_with_limits`) and an
explicit `DecodeLimits` value. The explicit byte-slice APIs enter a private
decoder directly instead of recursing through the default, so trusted
high-compression callers can select a larger but still finite expansion budget.
Nested scopes compose by selecting the stricter member in every dimension. The
budget specifies a per-sequence element count, a per-field/blob byte length,
cumulative element and allocation-byte totals, and a maximum nesting depth.
A sequence within the tightest active per-sequence ceiling meets every
stateless count limit. A larger count takes the ordered walk to identify
the original refusal. Cumulative element charges still precede metadata
allocation charges, each in protocol order over the same active layers.
Norito validates declared bodies against the bytes remaining before allocating
temporary storage and returns typed resource-limit errors on violation.
Resource-limit and allocation errors are terminal. The V1 decoder never retries
the same bytes through an alternate layout after a budget has rejected them;
the header flags select the only layout used for that frame.

An execution boundary that preserves local retry outcomes must inspect the
original error after inner decoder scopes unwind. The hidden
`core::decode_error_matches_active_limits` helper requires the recorded field,
sequence, cumulative element or allocation ceiling to match a surviving scope.
A decode-budget nesting refusal also requires an exact surviving caller depth
that is narrower than `MAX_VALUE_NESTING_DEPTH`. An unrelated wider scope cannot
turn an inner format limit into local pressure. A validated archive-cap
refusal needs no surviving scope. Canonical nesting, explicit archive bounds
and unverified stream declarations remain terminal. This query
adds no wire data, allocation owner or release notification, and does not retry
the decoder.

Canonical frame decoding retains one typed output slot while header, checksum,
field-consumption and resource-scope wrappers return only their check result.
`decode_canonical_for_admission_into` consumes that value after exact canonical
comparison and after the decoder's private limits, layout/context guards and
admission observer have retired. This avoids repeated large by-value return
slots without a new heap owner or wire layout. Consumer work retains the caller's
original ambient context and returns its own semantic result independently.
Length-prefixed record fields likewise decode into their own typed slot, avoiding
an additional full-value return through the generic field wrapper. The parent
offset advances only after complete canonical field validation; rejected decoded
values are dropped by that same slot, without adding allocation charges.

Canonical artifact admission uses `decode_canonical_for_admission` for the complete
single decode and exact canonical-byte comparison. Its opaque result distinguishes
a decoder-reported allocator failure, a local ceiling refusal (an enclosing
admission budget or a verified archive cap), and invalid input. Canonical/default/schema budgets are checked before enclosing operational budgets
at each resource check. The original emitting layer, counter family and process-unique
observer root/boundary are carried privately in the Rust error, so equal numeric ceilings,
cumulative consumption and nested attempts do not guess provenance. Direct JSON parsers
and checked writers retain the actual refusing caller layer even without an inner framed
scope. Immediate descendant errors can return to their active parent; an earlier direct
attempt, an earlier sibling or another thread cannot acquire a later boundary, including
under the same shared counters after a fresh refusal was swallowed. Reconstructing a
resource error from copied fields also cannot establish current local origin. Observer
identities never wrap; after finite identity exhaustion, later budget-layer errors fail
local classification closed. The counter context and prepared attempt sequence are unchanged.
The numeric active-limit helper never relabels a carried protocol error. Canonical
re-encoding failures without decoder provenance remain invalid input. This adds no wire
fields, second decode, allocation-pool owner or release notification. IVM `CNTR` and
`DBG1` parsing preserve these local refusals as unmetered execution deferrals; whole-image
and schema limits remain deterministic artifact rejections. The JSON parser and bounded
canonical writer preserve the same opaque refusal across binary `Json` fields, including
trigger metadata; copying diagnostic fields or formatting JSON errors cannot replace its
scope identity. Unscoped binary/JSON conversions retain the complete `DecodeResourceError`
fields in `json::Error::DecodeResource`; only `ScopedDecodeResource` carries private observer
provenance. The fieldless `DecodeResourceLimit` remains an anonymous checked-bound or fieldless-owner
category, never a substitute for an actual recorded decoder refusal. Non-resource core
errors remain terminal JSON diagnostics and cannot become allocator refusals. JSON body,
intrinsic nesting, and arithmetic-overflow bounds remain protocol failures.

`decode_nested_attempt` runs a decoder that installs limits derived from its own input,
such as a canonical frame carried in a base64 JSON string, under a fresh observer. A
refusal by those limits returns scoped to that observer after it retires, so no live
caller ceiling, equal or not, can adopt it as a local refusal: the same input is the same
verdict on every node. A refusal by a caller scope that was live before the call keeps the
form it has without the observer (scoped under an enclosing observer, plain otherwise);
allocator failures and other errors pass through unchanged. Every base64 JSON form that
keeps a nested decoder refusal typed decodes through it.

`DecodeAttemptError::into_local_refusal` moves a captured local cause into
`DecodeLocalRefusal`; `local_refusal` retains the same cause for a borrowed caller.
The opaque owner stores either the original allocator byte demand or the original
scoped resource error. Extraction and cloning allocate nothing and preserve the
existing counter control, attempt, emitting layer and observer identity after scope
retirement, including any original prepared-control charge until its final owner
drops. Invalid bytes, protocol limits, reconstructed numeric budget errors and
stale scoped errors cannot produce a local owner. Returning its scoped error to
a later decoder attempt does not create fresh provenance. Kind and resource-field
getters are diagnostics; they cannot construct an owner or an allocation-pool
release source. The allocator branch preserves the existing trust boundary:
public `Error::AllocationFailed` reports are accepted by `classify_decode_attempt`,
so retained bytes do not prove an unforgeable physical allocator origin. This
non-wire ownership API changes no encoding, layout or protocol validity rule.

`DecodeAttemptError::refused_by_enclosing_layer` reports whether the refusing
budget layer was already live when the attempt's observer was entered: a caller's
scope or the canonical budget of a frame that carries the attempt's input. A nested
observer inherits the outermost observer's protocol boundary, so under an outer
observer such a carrying frame's limit is classified `Invalid`, like the attempt's
own protocol limits; the kind alone cannot tell the two apart. A tolerant decoder
that keeps an invalid input opaque must propagate an attempt for which this
accessor is true: the carrying frame failed, whether or not an outer observer
encloses the decode. The accessor is false for the allocator and for a layer the
attempt installed itself, and `into_local_refusal` preserves it. The answer is
the same on every node for a limit derived from the bytes (a frame's canonical
budget); a refusal by a caller's scope depends on the limits that caller set,
and the kind of such a refusal is `EnclosingLimit` only below the root's
protocol boundary.

A frame's own limits judge its bytes first. When a budget walk is refused by a
layer that was live before the current attempt began, the attempt's own layers
that the walk has not reached are checked without charging, and the first of
them that would refuse the same operation is reported instead. A frame invalid
in itself is therefore the attempt's own `Invalid` refusal under any observer,
also when the frame that carries it would refuse the same operation; only a
refusal its own limits admit is reported as the enclosing layer's. The check
charges nothing: the layers the walk charged before the refusal keep that
charge, as they do without it.


Closed named and tuple records can opt into `#[norito(decode_fields)]`. Their ordinary
`DeserializePayload` and caller-prepared destination then use one generated
positional field walk. Tuple slice decoding keeps its original whole-input
archived contract; named slice decoding keeps its existing prefix contract.
Fixed byte-array fields retain their raw-field framing;
other fields use the canonical child decoder relationship. Generic, skipped,
and flattened records are rejected rather than silently changing their contracts.
No schema or V1 bytes change.

Closed enums and records with an original consuming whole-value validation hook
can also opt into `decode_fields`. They expose `DecodeValueFields` materialization,
not the `()`-capable `DecodeRecordFields` contract. Every destination returns the
actual declared field type. The sole generated traversal completes original
framing, calls the original hook exactly once, and returns its actual, possibly
normalized value; ordinary owning decoding delegates this same traversal. An enum
retains its original u32 tag mapping, raw framing for direct byte-array fields,
and normal canonical child framing for other fields. Unknown tags fail before
variant callbacks. Hooked records preserve
the record raw-array specialization and their original named-prefix/tuple-archived
slice contracts. Span-only destinations cannot produce a validated value, and
these types cannot enter the old workspace that discards tuple field results.

This materialization API does not authenticate a complete canonical frame, fund a
whole graph, or retain partially consumed values through an arbitrary hook. A hook
may consume, normalize, allocate or fail: callers must retain the original source,
account for the actual returned value, and establish their own complete physical
custody/refill contract. External structural or authority validators stay at their
original positions after complete canonical frame checking; this opt-in does not
move them into reconstruction hooks.
The sole enum traversal returns each already materialized actual child through
the required typed `DecodeVariantField::restore_variant_field` method when a
later sibling returns an error. Final payload framing failure instead returns
the constructed actual enum through `DecodeValueDestination::restore_value`,
preserving that enum's own `Drop` and field destruction order. The original
error is preserved; no clone, replacement source or new ledger is made.
Sibling failure restores reverse local order. `OwnedFields` explicitly drops
each returned child or the complete enum on the corresponding path.
Retaining destinations must use existing admitted storage without allocating or
panicking. This covers `Result` failures before a consuming whole-value hook;
it cannot restore children consumed by a failed hook or certify panic custody.
An enum with no hook may retain its returned actual value privately through
complete frame verification. Complete graph funding and prepared enum workspace
integration remain explicit caller obligations.
The shared positional and Option prefix kernels bound and borrow each declared
payload without charging its byte length as an allocation. Slice and archived
decoders select the same byte-array decoder only for the exact type `[u8; N]`.
Compact and Fixed check canonical element prefixes and copy the bytes into
stack storage in one pass. Dense reads exactly `N` raw bytes. Each path records
just the consumed prefix and needs no heap allocation. Other arrays use their
encoder's element framing. Explicit raw fields and nominal raw-byte types
retain their fixed-width decoders. Input length never selects an array layout.
Manual record walks use `framed_byte_array_field` for direct byte-array fields,
and prepared destinations honor the decoder selected by that field constructor.
Optional and sequence-element arrays keep the generic element-framed value
format; raw record-field bytes cannot be passed to that value decoder.
Archived generic arrays decode each element in place without a copy or its
charge. Their owning element decoder also requires `SerializePayload`: partial or
unreported child access uses the same allocation-free canonical byte comparison
as other fields, without imposing an additional deserialization lifetime bound.
Owned child storage retains its own allocation charges; field, flags, bounds,
depth and complete-consumption checks remain active.

`ChargedElementSequence` constructs exact span backing from the original finite
pool during that same sequence walk. It borrows the original input and exposes
the existing prepared element visitor without a second framing pass. Crypto's
`PreparedPublicKeyDecode::try_decode_payload` and the numeric
`PreparedQuantityDecode::try_decode_payload` similarly admit their final compact
key or native-digit backing at the canonical field's allocation point. Later
field failures destroy that backing before returning physical credit; consumed
logical decode work is never reset or refunded. These owners cover their stated
allocations only. Enclosing source, diagnostics and retained execution through
worker refusal remain separate obligations. V1 bytes and validation order are
unchanged.

`PreparedDecodeWorkspace` preadmits its two reusable physical counter controls
from an explicit original `iroha_allocation` reservation. Active scopes borrow
synchronous stack nodes; every reused attempt has a new checked identity, so a
retained old refusal cannot acquire the new attempt's provenance. The workspace
owns no input, graph or alignment copy. `decode_canonical_into` resets destination
validity, runs the shared header/field kernels, then compares the complete filled
payload against the original frame through the existing streaming canonical
writer. It preserves original codec/resource causes separately from local
prepared-destination failures; neither is retried through an owning decoder.

Prepared record and value decoders can reuse the verified CRC64 only after
the serializer matches every byte of the original borrowed payload at the
same address and length. The comparison still regenerates the header and
padding. Bounded work and count traversals retain their original checks.

`validate_canonical_header` exposes the identical header-policy check before a
caller admits immutable raw source storage. Success checks header syntax,
compression and flags only; it authenticates neither schema, payload extent,
padding, checksum nor field canonicality. The subsequent canonical prepared
decoder remains mandatory and owns the complete validation decision.

`PreparedDecodeWorkspace::decode_canonical_into_with_owned_controls` provides
header-first admission for prepared record destinations: it checks the same
canonical header before reserving either control, then runs the existing derived
field walk and streaming frame comparison with those original controls. The
caller retains an `Option<PreparedDecodeWorkspace>` across refusal and retry;
completed controls cannot refund their own late leaf-capacity refusal or be
replaced by equal-limit foreign controls. Finish/cancellation retires the original
workspace explicitly. `OwnedPreparedDecodeError` separates original pool admission from the existing
canonical, destination, or physical-control errors. Destinations still own their
actual graph backing; no ordinary owned-decoder fallback is used. The native UID
binding destination uses the existing account controller destination and retains
its real compact keys, multisig members, key ledger and retry spans. Its complete
value stays paired with the original controller charges. UID policy rosters,
State lookup keys and accounting maps remain separate ownership obligations.

`decode_canonical_with_owned_controls` funds the existing
`PreparedCanonicalDecode` default and schema counter controls from the caller's
original finite allocation pool. It checks the ordinary canonical header before
admission, then runs the same canonical decoding kernel. Its
`CanonicalDecodeControlError` keeps the original `AllocationRefusal`,
`PrepaidSharedError`, or `DecodeAttemptError` distinct, including release and
enclosing-scope provenance. Each actual counter retains its charge until its last
owner retires; partial construction refunds only retired controls and unused
reservation credit. This entry owns neither decoded graph storage nor custom
serializer scratch. Those allocations still require separate original-pool
custody. Canonical bytes and protocol-limit classification are unchanged.

`PreparedDecodeWorkspace::decode_canonical` lends the same two originally
funded controls to successive ordinary canonical values. Each call checks header
policy before advancing the checked attempt identity, then uses the same payload,
field and complete-frame comparison kernel as the one-shot entry. The explicit
schema scope still retires before streaming verification; the canonical default
scope encloses that verification. Different types, frame lengths and schema limits
need no replacement controls or scope backing. An old captured refusal retains
its original family, attempt identity and classification even while later calls
reuse the physical counters; it cannot acquire a later attempt's provenance.
`CanonicalDecodeControlError::Scope` keeps local workspace invariants separate
from original canonical failures. Cancellation refunds each control only after
its last workspace or captured-error owner retires. This API owns controls only;
decoded policy graphs, input rows and serializer scratch remain separate custody
obligations.

`decode_canonical_value_into` uses that same canonical-field entry for the
actual enum or validated-record value produced by `DecodeValueFields`. The
unchanged generated traversal owns discriminants, fields and consuming hooks;
complete consumption and streaming comparison precede return. A failed final
check restores the exact materialized value through its original destination,
then clears validity while retaining admitted backing. This does not fund a graph
or recover a value consumed by a failing validation hook. Prepared producers must
audit each field and hook. Opted-in positional records may skip cache fields:
skipped members have no wire callback or bytes, retain the ordinary `Default`
reconstruction, and do not renumber the declared coordinates of other callbacks.

The prepared entry preserves the caller's original owning boundary. The canonical
field entry keeps its whole-payload field-length check and record depth before the
first child. `decode_canonical_archive_into`, used by the prepared SignedBlock
reader, instead follows `ArchiveView::decode`: it authenticates the frame and type,
installs the original schema/layout flags, derives limits from the payload length,
and enters the generated record without an extra whole-record field or depth.
The first field and every child still use the sole bounded framing kernels. Both
entries share the positional walk, destination/refusal custody and exact complete
canonical frame comparison; neither introduces another V1 representation, a
scratch archived decoder or a limit override.

Prepared sequence destinations supply initialized `SequenceSpan` scratch and
initialized output storage. The existing scalar sequence walker validates the
complete span plan before any element callback, preserving late-framing error
precedence. In minor 0, `ConstVec<u8>` frames each byte and `Vec<u8>` stores
raw bytes. In dense, both use raw bytes. Prepared dense `BTreeSet<u8>` decoding
checks strict byte order directly without allocating element spans.
Logical sequence/storage limits still apply; they do not fund physical backing.
Callers must admit every buffer and crypto leaf before the operation, validate
intrinsic type/length bounds separately from local bank geometry, retain input
and destination custody on refusal, and transfer initialized children only after
the complete canonical frame succeeds. This API alone does not fund a caller's
whole decoded graph or secret-consuming workflow.

Rust error adapters retain these refusals through
`core::Error::decode_resource_error` and the copyable `core::DecodeResourceError`.
Conversion back to `Error` preserves every resource field without allocating a
diagnostic, but deliberately does not recreate private admission-scope provenance. Sumeragi's native codec and the model evidence decoder
preserve this category, so a scoped refusal is not reported as malformed evidence.
This error representation changes no V1 frame, schema or signed bytes.

Standard-library B-tree ownership uses the pinned toolchain's node geometry.
A known tree of at most eleven entries charges one complete leaf, including a
conservative bound for every possible field order and alignment. Larger trees
and aggregate distributions retain the largest internal-node bound. The
allocator census checks actual insertion requests through the split boundary,
multiple insertion orders and over-aligned keys/values; outer allocation scopes
still refuse before insertion when the full charge does not fit. This changes
neither the query ceiling nor canonical wire bytes.

Both `Ok` and `Err` branches of the result slice decoder enter the shared
nesting guard before decoding their bounded child. The guard restores the
previous depth on success, child error or consumed-length rejection, including
when another decode follows inside the same active limit scope.

Canonical field/frame decoding of derived records validates the complete
boundary: every length-prefixed field must consume exactly its declared span,
and the record must end exactly at the end of its enclosing field or frame
payload. A valid checksum does not make trailing bytes part of a structure. A
unit record's canonical payload is empty, so any byte inside its span is
rejected. Explicit prefix-field decoding reports only the bytes belonging to
that field so the enclosing decoder can read its following fields.

Nested decode scopes may tighten but never relax an outer budget. Binary value
decoding is sequential in V1, so its budget counters stay in the calling decode
scope. Application-defined deserializers that create threads must pass a
bounded decode operation explicitly. Lazy callers must use
`stream_seq_iter_with_limits`, `StreamSeqIter::new_with_limits`, or the bounded
`StreamMapIter` constructors so the iterator owns a cloneable budget context.
Each read applies the frame's layout and the iterator's budget for that call
and restores the caller's context before returning.

Streaming sequence and map readers bound counts, length prefixes and bodies
by the header's declared uncompressed payload length. A truncated prefix
returns `LengthMismatch` at that boundary. On an uncompressed stream it
cannot consume bytes from the next frame. A compressed payload must come from
one zstd frame that expands to exactly the declared length. The decoder may
buffer compressed input ahead of the current read.

Streaming follows the same byte layout as slice decoding. `Vec<u8>` stores
raw bytes after the count in every layout. Byte deques, lists and sets use
raw bytes only in dense layout. Count inspection checks the declared count
and minimum extent without validating the elements or checksum. Collectors
charge the same destination storage as slice decoders and reject duplicate
set elements and map keys. Each decoded field must consume its entire span.
The byte vector collector reads directly into its exact-sized destination,
initializing it in bounded chunks. Streaming maps reuse separate key and
value buffers. Each starts at the first nonempty field's size. A replacement
can double the previous capacity for reuse, with spare capacity bounded by
the field limit and the bytes left after this field. The full new capacity
counts against the cumulative allocation budget before reading the body.

A sequence can continue after an invalid value if the reader consumed its
complete body. An incomplete body, malformed prefix or failed map field ends
iteration. Call `finish()` to drain unread fields and verify framing and
checksum, including for an empty map. Draining checks field limits and
charges declared field bytes without decoding values or allocating field
storage. One fixed-size buffer suffices for all unread bodies.

Explicitly unbounded low-level decode scopes remain an internal trusted-data
concern; public byte-slice framed and exact-slice boundaries retain their
payload-derived defaults. Reader-based decoding cannot derive a budget from a
complete frame slice, so untrusted readers must use the explicit-limit reader
API. A host must choose cumulative budgets with enough headroom for container
metadata; accounting is intentionally conservative and may charge a declared
field body that a decoder then borrows in place.

All public framed, reader, compressed, and bare-value decoders converge on the
same exact payload boundary. A decoded value must consume the complete
checksummed payload; a Rust type's in-memory size is never used as evidence of
wire consumption. Instrumented decoders report consumption directly, while a
custom decoder that does not report complete access uses an allocation-free
canonical byte comparison. Equal-length but byte-different payloads are rejected.

## Bounded data-model text leaves

The first-release `ChainId`, `Name`, and `Json` wrappers enforce their semantic
and resource invariants on every safe construction and decode path. A
`ChainId` is exact, case-sensitive ASCII, is 1–128 bytes, begins and ends with
an ASCII alphanumeric, and otherwise permits only alphanumerics plus `.`, `_`,
`:`, and `-`. Its decoder rejects an oversized declared string length before
reading or allocating the body. A `Name` is
NFC-normalized, is at most 255 UTF-8 bytes, and rejects whitespace, Unicode
control characters (including NUL), Unicode bidirectional controls, and the
reserved `@`, `#`, and `$` delimiters.

`Name` normalization is consensus-critical and uses the exact ICU4X NFC
algorithm and compiled-data profile pinned by `iroha_data_model`. Construction
and decoding fail closed unless the compiled normalization tables match the
reviewed semantic fingerprint. Updating either the pinned normalizer or that
fingerprint is therefore a protocol change and requires a reviewed regression
corpus update.

A `Json` value is exactly one well-formed Norito JSON document with no
duplicate object keys or trailing tokens. Its UTF-8 representation is at most
1,048,576 bytes and its structural depth is at most
`norito::json::MAX_JSON_VALUE_NESTING_DEPTH`. The fixed type-level limits apply
before any lower ledger or application-specific metadata limit. Norito
decoders inspect the nested string length before allocating its backing
storage; malformed, oversized, or over-depth wire values never become a
`Json`. Raw JSON producers use the fallible `Json::from_raw_json`, while plain
text that should become a JSON string uses `Json::new` or `Json::from`.
Each generic or tape-first typed document entry point preflights the complete
document's maximum value depth with an allocation-free, quote-aware scalar
scan before generated `JsonDeserialize` or custom `FastFromJson` recursion
begins. Fast entry checks depth before allocating the Stage-1 tape and gives
the walker that same depth for its cached guard. A standalone
`TapeWalker::new` computes its own depth once.
Generic-to-tape adapters may validate the exact next subtree again to
find its boundary, but construct their tape over only that non-overlapping
slice and never rescan unrelated enclosing bytes. The security bound is
independent of the selected hardware Stage-1 tape, so every node reaches the
same decision. Unknown fields then use the same strict iterative subtree
grammar, so an individually valid subtree cannot exceed the global limit by
hiding beneath a typed outer object or array.

Lexical preflight keeps one fixed-stack entry per open array or object. The
native `Value` parser retains the first 64 container counts in opening order
and refills this fixed buffer at the next unrecorded subtree. Refills count
direct separators outside strings in the already validated input. For up to
four nested refills, the parser also caches the count of the longest container
of at least 4 KiB at each depth to avoid repeated scans of large subtrees. It
charges each count immediately before reserving that container's storage. Document
and single-value scans reject trailing commas immediately. When counting
entries for a typed visitor, the scanner leaves that error to the visitor
to report on the next entry request or when the visitor finishes.
Preflight, the token reader and native value parsing share the number
grammar. Range checks happen during conversion, so a reader can return
the original spelling of a number outside the native range.

Outside a decode scope, `json::to_value` can construct built-in integer and
boolean values directly. It chooses the same number variant as parsing the
decimal spelling. Custom writers, floating-point values and conversions under
active decode limits still use the JSON parser.

Rust `validate_json` and `Parser::skip_value` reuse the checked value boundary
when there are no object entries and every number is an integer spelled in
at most 19 bytes. Such integers fit even with a leading minus sign. Decimals,
exponents and longer integers still pass through the native number parser.
The semantic walk borrows plain object keys, decodes escaped keys once and
compares their exact decoded text after each complete child. Up to four keys
per object fit in its traversal frame. Wider objects use a fallibly reserved
hash set. Under `DecodeLimits`, the frame stack and each table allocation
are charged before reservation. Both borrowed and escaped keys retain the
decoded byte charge and field limit.

JSON decoding also enforces every active `DecodeLimits` nesting budget against
the complete structure before allocating decoder storage. The iterative native
`Value` parser and semantic skip use that peak check throughout the walk.
Neither invokes user decoders or changes the inherited depth. The root requires no
additional depth: a scalar or empty container fits a zero-depth budget, while
each nested value consumes one level. A peak check preserves the original
scope, relative depth and refusal provenance without advancing depth or
resetting counters. The fixed JSON depth ceiling is checked first. Conversion
from an existing `Value` uses a bounded, allocation-free borrowed traversal
before cloning or serializing it, and the consuming conversion retains its
iterative cleanup path on refusal. Transparent `Box` ownership does not add a
JSON structural level; its separate fixed recursion guard remains enforced.

Native `Value` and collection conversions charge each array or object entry
against the active per-sequence and cumulative element budgets before reserving
destination storage or converting children. A native `Value` copy uses the same
charged string, vector and map owners, including copied object keys and nested
values. The original scope owns these additional allocations; already owning
the input does not fund a second copy. Scalar and empty native `Value` variants
need no element or heap charge. Transparent `Option` and `Box` conversions do
not duplicate collection counts; `Box` still charges its own storage.

The built-in `Value` copier checks the entire tree's depth before charging
storage and then copies the admitted children without rescanning subtrees.
Scalar and empty roots check depth directly. Generic typed conversions keep
their own depth checks.

The default `JsonDeserialize::json_from_value` adapter renders native numbers,
booleans and null into a checked 39-byte stack buffer. Other values use the
count-first bounded writer. Both paths charge the exact temporary JSON length
to the active decode scope before typed parsing. The typed parser retains that
scope and independently charges its destination owners. The complete temporary
document has no per-string field limit.

The checked writers for native `Value` trees and already validated JSON text
both admit an empty array or object at structural depth 33. A populated
container needs another level for its children. The text writer preserves
whitespace inside empty containers. Every successful container entry has a
matching exit, including when the sink refuses a write.

Owned `Parser` strings, `Parser`/`TapeWalker` string-reference and key readers,
and native string/map conversions check decoded UTF-8 field bytes against the
active `max_field_bytes` limit.
Escapes count their decoded bytes, including object keys and hexadecimal string
fields; quoting and escape spelling do not add field bytes. The original scope
and error provenance are retained. Existing owned-string allocation charges
remain single charges.

URL values and owned URL keys check the field limit and charge the decoded
UTF-8 length once before URL parsing. Plain text borrows the source.
Escaped text uses an exact temporary string. Map readers separately charge
the escaped key spelling they retain for duplicate diagnostics. The URL
charge measures input bytes and excludes URL normalization and internal
parser storage.

JSON durations normalize excess nanoseconds into seconds. An addition that
would exceed `Duration::MAX` returns a decode error.

The JSON parser decodes fixed-size hexadecimal arrays from the validated
string directly into the array. It preserves the logical string charge and
checks the decoded length before interpreting digits, including across escape
boundaries. A length mismatch needs no input-sized temporary string.

Arena and inline tape string readers borrow plain text. For escaped text
they count decoded bytes before reserving space, then write
directly into the reusable arena. Key hashing and exact field matching consume
the same decoded UTF-8 chunks without allocating a string. This field check does
not replace arena allocation accounting
or add a field policy to lexical-only skipping APIs or raw `Reader` token slices.

Owned JSON cleanup threads parent ownership through existing child slots and
releases only leaves or empty containers with ordinary drop. It therefore uses
constant native stack space and allocates no cleanup storage, including for
manually constructed branching trees beyond the parser's fixed depth ceiling.
The native parser checks for a duplicate object key after decoding its
complete value. On a duplicate, it reuses the stored key in the error and
releases both the original and incoming subtrees iteratively.

Checked JSON writers stream into the original `JsonWriteSink`. Every container
they successfully enter is released when the write returns, including byte,
depth and unsupported-leaf refusals. A refused entry never releases an inherited
level. Partial bytes and the exact original error remain with the sink owner;
cleanup does not retry through an unbounded string or grant allocation credit.
The built-in counter admits complete base64 and uppercase hexadecimal blocks
by encoded length. The exact writer fills the admitted range directly. The
ordinary string writer batches up to 256 ASCII bytes on the stack. Custom
sinks still receive individual digits by default. All paths preserve the
accepted prefix on refusal, including a cutoff inside a block. The streaming
writers retain the first sink refusal even if the binary serializer ignores
the I/O error. They stop before any further digits, padding or closing quote.
Generated empty tuple enum variants retain their tuple pattern and canonical
tag/content bytes.

The primitive signed BigInt slice decoder validates the borrowed canonical
two's-complement payload before constructing native digits. It charges the
inherited decode allocation scope once for the native magnitude. Zero needs
no backing. A single native digit fits inline and retains its full decode
charge. Larger magnitudes use one fallible allocation. Prepared quantities
retain their separately admitted backing. Negative values use fixed bounded
scratch instead of an additional byte vector. Signed-byte minimality,
domain limits, advertised field layout and canonical wire bytes are unchanged.
The archived BigInt adapter forwards the original typed decoder error so local
allocation refusals retain their captured origin through enclosing records.

An already classified canonical decode error retains the original attempt's
admission outcome after its caller scope retires. Introducing its underlying
error into a new canonical observer does not establish a new local origin;
copied resource-limit numbers cannot establish one either. Portable checkpoint
adapters consume the original captured classification without inventing a pool
release owner or treating valid source bytes as a completed proof rejection.

JSON field dispatch uses one key hash implementation for compile-time constants,
the scalar parser, and the tape parser. With `crc-key-hash`, the portable
Castagnoli byte update and runtime-detected ARM CRC or x86 SSE4.2 update use
the same raw register seeded with `0xffffffff`, without a final complement,
before the fixed 64-bit avalanche. Without that feature they
all use FNV-1a. These hashes select JSON fields internally; they do not alter
the serialized JSON or binary schema hashes. Key comparisons still guard
against hash collisions.

Typed JSON floating-point values must be finite. Norito rejects literals whose
decimal exponent overflows `f64`; finite values are rendered with Ryu's
locale-independent shortest-roundtrip representation, preserving their exact
IEEE-754 bits when decoded again.

## Transaction Payload Layout

`TransactionPayload` is the nine-field canonical first-release struct. Its fields are encoded
in this exact order, with the active per-field length-prefix rules:

```text
domain
authority
creation_time_ms
instructions
time_to_live_ms
nonce
fee_payment
metadata
attachments
```

`domain` is either the exact deployment `NetworkId` or the genesis-only marker.
`fee_payment` is required and immediately precedes `metadata` on wire. It contains either an authority payer or one exact sponsor
program and immutable revision, followed by canonically ordered charge limits
and the optional positive executable gas bound. The retired transaction
metadata keys `fee_sponsor`, `gas_asset_id`, and `gas_limit` are not alternate
encodings of this field and are rejected by transaction construction and
admission. Native queue admission is the sole transaction path; the retired
`admission_intent` field has no wire slot or decoder.
`attachments` is `Option<SignedAttachmentsV1>`: the ordered intent descriptor
and the signed inline attachment occurrences described under
[Signed attachments and ordered intent](#signed-attachments-and-ordered-intent).
It remains part of the signed transaction identity. A transaction without
attachments encodes the field as the single `None` byte `0x00`; that encoding
is unchanged. The former proof-attachment list is not a transaction field and
is not decoded there: a payload that carries it fails to decode. SDK encoders
and fixture exporters must emit this nine-field V1 layout. Missing fields,
retired extra slots, and unknown JSON fields fail closed; there is no
metadata-marker or legacy payload fallback.
`time_to_live_ms` retains its canonical option discriminant so a malformed
signed payload can be decoded into a typed admission rejection, but
first-release transactions must encode `Some(positive milliseconds)`. Safe
builders assign `100_000` ms when no explicit lifetime is selected, and
stateless admission also enforces the governed
`transaction.max_time_to_live_ms` ceiling.

The `instructions` field contains the sole first-release `Executable` enum.
Its canonical variant tags are:

```text
0  Instructions(ConstVec<InstructionBox>)
1  ContractCall(ContractInvocation)
2  Ivm(IvmBytecode)
3  IvmProved(IvmProved)
4  Batch(ConstVec<ExecutableBatchItem>)
```

`Batch` is the flat ordered form for atomically interleaving native ISIs and
deployed-contract calls. Each `ExecutableBatchItem` uses tag `0` for
`Instruction(InstructionBox)` and tag `1` for
`ContractCall(ContractInvocation)`. Raw IVM bytecode and nested batches are not
batch-item variants. Nodes reject an empty `Batch`; SDKs should reject one
before signing. Instruction-only transactions use `Executable` tag `0`.

Dynamic `InstructionBox` and erased `QueryBox` payloads carry a registry wire
identifier plus the concrete Norito payload. In the current layout an instruction
envelope is the tuple `(wire_id, frame)`, where `frame` is a complete Norito frame of
the concrete instruction. In the dense layout it is the tuple `(wire_id, payload)`
encoded with dense rules, where `payload` is the instruction's bare dense payload:
there is no nested header, checksum or padding, and the wire ID alone selects the
decoder. An opaque envelope keeps its bytes and re-encodes only in the layout it was
decoded from. First-release built-ins use
explicit, frozen identifiers: instruction IDs are inventoried in
`crates/iroha_data_model/src/isi/registry/wire_ids.rs`, and query IDs are pinned
by `crates/iroha_data_model/tests/fixtures/query_wire_ids_v1.txt`. Iterable
query IDs use the path-independent `iroha.query.v1::iterable::<domain>::<item>`
namespace. Encoders emit those identifiers rather than deriving new values
from the current Rust module layout. The golden checks bind each built-in type
label to its identifier, so swapping two otherwise valid identifiers is also a
wire-contract failure.
Registries are direction-separated: concrete Rust type names are internal
encoding keys, while decoders accept only the registered frozen wire IDs. There
is no type-name decode alias and no unregistered type-name encoding fallback.
Instruction framing helpers also accept only canonical wire IDs. Instruction
registrations reject a wire ID equal to any concrete type name, a concrete type
name equal to any registered wire ID, duplicate types, and duplicate wire IDs.
For queries, the built-in inventory is complete; an application registry may
add only new concrete types with unique explicit IDs and may not re-register a
built-in type under an alternate ID. New built-ins must add a unique identifier
and update the corresponding golden inventory; an existing V1 identifier must
not be renamed or reused for a different layout.

Public-lane candidate admission uses the explicit instruction wire ID
`iroha.staking.register_public_lane_candidate`. Its canonical fields are the
registration, exact activation height, BLS proof of possession, and typed peer
signature. The peer authorization includes a fixed protocol domain and the
genesis-derived network identity. The current rebind layout carries an explicit
optional peer-consent signature, whose message binds network, lane, account,
activation height, previous peer, and replacement peer. Both optional-signature
tags use the ordinary advertised Norito layout; there is no retired-layout
decoder. Generated-record frame fixtures cover candidate admission and both
rebind consent forms.

Torii advertises `DATA_MODEL_VERSION = 5` at `GET /v1/node/capabilities`.
SDKs require that value before submission. The Norito frame name and schema
identity alone cannot distinguish the account layout. Norito encodes
`AccountId` as a byte sequence containing the [50-byte commitment](specs/account_id_commitment.md).
`SignedTransaction` carries the authority witness outside the signed payload.
The envelope hash covers the witness, while the transaction ID covers the payload.

Validation-fee policy and payout-lifecycle proposal
preimages bind the canonical `proposal_operator`; policy proposals also bind
the exact payout-lifecycle proposal when a payout binding is present. Enacted
authorization retains the operator, native proposal fingerprint, canonical
certificate id, complete `GovernanceCertificateV1`, and exact enacted height.
Admission validates and derives those bindings rather than accepting a
validation-fee-specific electorate, snapshot, window, or finalization-evidence
layout. Proposal-owned `u64` values encoded as JSON numbers are bounded by
`9,007,199,254,740,991`; canonical decimal-string fields retain the full `u64`
range.

Admission schedules a mixed batch as one global live-state barrier. Items run
in canonical input order against the same transaction view, and failure of any
item rolls back every staged state change. A signed transaction containing a
contract-call item binds one gas limit in `fee_payment`; explicit native-ISI gas
and contract-call gas consume that shared limit, and fee settlement happens
once for the transaction rather than once per item. Trigger actions may store
the same `Batch` form. One trigger invocation executes the items atomically and
shares its deterministic trigger gas budget across the complete sequence.

### Signed attachments and ordered intent

Owner: `crates/iroha_data_model/src/transaction/signed_attachments.rs`
(schema, bounds, validation) and
`crates/iroha_data_model/src/transaction/signed/ordered_intent.rs` (projection,
digests, binding to the payload). Shared vectors:
`fixtures/zk/signed_attachments_v1/vectors.json`.

All records below are ordinary derived records (see
[Derived Record Layout](#derived-record-layout)): fields in declaration order,
each `[len][payload]`; an enum is its little-endian `u32` tag followed by the
variant's fields; a 32-byte digest is one `[u8; 32]` field.

```text
SignedAttachmentsV1
  actions      Vec<ActionIntentV1>               1..=16, action_index == position
  occurrences  Vec<SignedAttachmentOccurrenceV1> 0..=16, index == position

ActionIntentV1
  action_index          u32
  operation             ActionOperationV1
  role                  ActionRoleV1
  authority             ActionAuthorityBindingV1
  invocation            ActionInvocationBindingV1
  public_inputs_digest  [u8; 32]
  statement_digest      [u8; 32]
  attachments           Vec<AttachmentReferenceV1>

AttachmentReferenceV1
  index         u32
  kind          AttachmentKindV1
  role          AttachmentRoleV1
  length        u64
  content_hash  [u8; 32]

SignedAttachmentOccurrenceV1
  index         u32
  kind          AttachmentKindV1
  length        u64
  content_hash  [u8; 32]
  bytes         Vec<u8>
```

Variant tags, in declaration order from `0`:

```text
AttachmentKindV1           0 Proof  1 KeyMaterial
AttachmentRoleV1           0 ActionProof  1 VerifyingKey  2 LanePrivacyProof  3 ExecutionProof
ActionOperationV1          0 NativeInstruction(String wire id)  1 TransactionProof  2 IvmProvedExecution
ActionRoleV1               0 ProofEffect  1 ProofVerification  2 Administrative  3 Effect
ActionAuthorityBindingV1   0 TransactionAuthority  1 ContractSubject(AccountId)  2 Account(AccountId)
ActionInvocationBindingV1  0 Transaction  1 Direct { instruction_index: u32 }
                           2 Contract { root_index: u32, call_path: Vec<u32> }
```

`content_hash` is `BLAKE3(bytes)` and `length` is the byte length of `bytes`.
A `Proof` occurrence is generated after the ordered intent exists;
`KeyMaterial` is supplied independently. `TransactionProof` and
`IvmProvedExecution` carry one `Proof` occurrence whose bytes are the canonical
Norito frame of one `ProofAttachment`; every other operation carries the
registered canonical encoding of its own proof, a ceiling-sized native proof as
raw proof bytes.

Bounds (all inclusive): 9,437,184 bytes per occurrence (a wrapper counts toward
it), 16 occurrences, 16 actions, 32 child ordinals in a contract call path, 128
bytes of printable ASCII in an instruction wire id, and 9,502,720 bytes for the
complete canonical frame of `SignedAttachmentsV1` (the 40-byte header,
alignment padding and the bare payload). The frame bound is one ceiling-sized
occurrence plus a 64 KiB aggregate allowance, so sixteen maximal occurrences do
not fit. The decoder checks the frame size, both sequence counts and each
declared byte count before it allocates. Each action also checks its wire-id
length, call-path count and reference count before decoding owned fields; its
reference count cannot exceed the 16-occurrence transaction bound. Borrowed
field spans do not consume the allocation budget; owned decoders account for
their materialized values. The complete signed transaction is
still measured against the committed `transaction.max_tx_bytes`, and the sum of
occurrence bytes against `transaction.max_decompressed_bytes`.

Decoding and admission apply the same typed checks
(`SignedAttachmentErrorV1`). Independent of the rest of the payload: at least
one action; contiguous positional ordinals of actions and occurrences
(reorder); each occurrence's declared length and hash equal those of its bytes;
no two `Proof` occurrences with identical bytes; the references enumerate the
occurrences exactly once and in order (omission, duplication, unused
declaration, reorder); each reference agrees with its occurrence in type,
length and hash (substitution) and declares a role its type can play; non-zero
digests; and the closed rules of each operation (role class, authority,
invocation binding, attachment count and roles). Against the payload: a named
instruction wire id is registered; a `Direct` binding names an instruction of
that wire id in the instruction list or batch, at most one action per
instruction; a `Contract` binding names a contract root; an execution carrier
is declared at most once and only for an `IvmProved` executable; each wrapped
carrier decodes as one canonical, structurally valid `ProofAttachment` whose
role agrees with its lane privacy witness and whose proof-free digest equals
`public_inputs_digest`; and each `statement_digest` equals the value derived
below. A node additionally refuses an operation no executor route consumes;
today that is every `NativeInstruction` action.

The JSON form of the field is the canonical padded standard base64 of the
complete canonical frame.

Hashing order. The transaction signature covers the complete canonical payload,
every occurrence byte included. A proof binds only the *ordered intent*, which
excludes generated values:

1. Normalize the payload: clear every occurrence's `bytes`; for every `Proof`
   occurrence and every reference to one set `length = 0` and `content_hash` to
   32 zero bytes; set every `statement_digest` to 32 zero bytes; apply the
   per-submission privacy normalization to each direct `SubmitPrivacyProofV1`;
   for an `IvmProved` executable clear the overlay and set both output
   commitments to the zero hash. `KeyMaterial` lengths and hashes and every
   other field stay as signed.
2. `intent_digest = BLAKE3("iroha.transaction.ordered-intent-digest.v1" ||
   u64le(len) || frame)`, where `frame` is the canonical Norito frame of the
   normalized payload.
3. For action `k`, `statement_digest = BLAKE3(
   "iroha.transaction.action-statement-digest.v1" || u64le(len) || frame)`
   over the canonical frame of `ActionStatementV1 { intent_digest,
   action_index, operation, role, authority, invocation,
   public_inputs_digest }`. The proof of action `k` is generated for this
   statement.
4. Record each occurrence's bytes with its exact length and hash, in the
   occurrence and in its reference.
5. Sign the complete canonical payload.

For a wrapped carrier, `public_inputs_digest = BLAKE3(
"iroha.transaction.proof-carrier-public-inputs-digest.v1" || u64le(len) ||
frame)` over the canonical frame of the `ProofAttachment` with its proof bytes
cleared and its envelope hash removed.

Descriptor checks reject a stale or foreign binding before any proof is
verified. Cryptographic replay rejection requires verifying the proof against
the recomputed statement; the preverification of a `TransactionProof` carrier
does not establish that binding.

## Block execution context

The first-release `BlockExecutionContextBundle` (version 1) encodes, in order,
`version`, `external` (routing contexts aligned with the block's external
entrypoints) and the required nullable
`lane_merge: Option<SumeragiLaneMergeSection>`, which names the lane blocks the
global block merges (`specs/sumeragi_lanes.md` §4.2). Omitted slots and unknown
fields are rejected; there is no compatibility decoder.

No economic result, settlement, replay alias, FASTPQ output claim, applying
header copy, or execution-prefix write root belongs in this proposal field.
Execution uses the actual carrier header; proposal construction cannot depend
on outputs that themselves persist that header's hash. `BlockHeader` no longer
carries the generic result Merkle root. Attaching outputs preserves its bytes,
hash and signatures; the CommitQC-certified execution result `R`
(`specs/sumeragi.md` §4.1) authenticates the complete executed wire and state
transition. State's private execution seals
are not additional proposal claims or a second finality authority.

Sumeragi encodes each [signature and quorum signature](crates/iroha_sumeragi/src/types/signatures.rs)
as a Norito sequence length followed by that many raw bytes. A BLS signature
or aggregate occupies 96 payload bytes. An ML-DSA-65 signature occupies 3,309
payload bytes. An ML-DSA-65 quorum bundle concatenates signatures in signer
order, with at most 31 signatures. Verification checks the committee's suite
and the exact signer count. This framing also applies inside stored CommitQCs.

The complete network-input projection comes from physical external inputs,
with no synthetic Time inputs. Physical `external_*` APIs keep their named
payload-field semantics. The header input Merkle root remains physical external
only; merged lane blocks are bound by `execution_context_hash` through
`lane_merge`. Network input and execution-output counts
are independent. A SealedReveal's outer entrypoint owns its network input proof,
while the actual transcript key and each `TransferTranscript.batch_hash` retain
the inner execution-call hash.

`TransactionEntrypoint` uses explicit tags 0 (`External`), 1
(`SealedCommitment`), 2 (`SealedReveal`) and 4 (`AnonymousBallot`). Retired tag
3 is rejected. The anonymous variant carries the checked
`CanonicalAnonymousBallotEnvelopeV1` with its exact envelope frame; it does not
introduce an authority or an alternate signed-transaction decoder. Its outer
entrypoint hash is also its execution-call hash. The corresponding Network
output permits only an empty success or rejection tag 5
(`AnonymousBallotRejectionV1`: 0 for outside the casting window, 1 for duplicate
nullifier), with no triggers, completions, fees, batch receipts or emissions.
Repeated identical anonymous envelopes may have separate Network outputs under
their distinct ordered input indices; their common execution-call hash is retained.
Every other execution-call hash remains unique, including cross-kind collisions.
Ordinary and internal outputs cannot carry those ballot rejections. These are
encoding and result-shape rules, not proof verification or production activation.

`BlockResult` contains, in order, `outputs`, `output_merkle`,
`committed_fragment_count`, `fastpq_transcripts`, `axt_envelopes`,
`axt_policy_snapshot`, and `axt_transitioned_dataspaces`. All seven fields are
required. The retired lane-finality-statement field is absent from both the
canonical binary layout and JSON; trailing old fields are rejected, with no
fallback decoder. Native finality authenticates the actual execution through
its canonical result and complete executed wire. `outputs` is the sole
`Vec<ExecutionOutputV1>`: Network rows precede Pipeline rows, followed by Time
rows. Each owns its complete `TransactionResult` (including independent-batch
receipts) and its actual callback completions. Network rows explicitly join an input
index; Pipeline and Time rows carry invocation descriptors and no input leaf.
An internal trigger-use descriptor contains only the bounded trigger ID, its
registration height and the canonical action hash. That hash commits to the
actual use-time authority together with the persistent action; authority is not
copied into the descriptor. Execution must authenticate and use the same action
under its exclusive State owner. The retired parallel authority field is rejected
in both JSON and binary decoding. Authority size therefore does not enlarge a
terminal descriptor; hashing/allocation of the action still requires its own bound.
Rejected Network inputs retain no callback completions. Rejected internal
invocations retain exactly one callback-zero Failure naming the root, representing
the whole invocation; rolled-back nested successes cannot survive as completions.
The output Merkle cache covers each complete typed row, including its source.
The actual committed-fragment count remains execution-owned; leaf counts do not
infer how many State fragments applied. Old parallel input/result/completion
vectors and `TransactionEntrypoint::Time` have no compatibility decoder.

`set_execution_outputs` receives the complete outputs and all execution metadata
in one operation. It checks immutable proposal commitments, source/phase order,
exact Network coverage, transcript structure, policy, row and aggregate costs,
and complete canonical SignedBlockWire length before mutation. No result-metadata
setter can enlarge a checked candidate afterward. Signatures remain mutable;
`validate_execution_outputs` must check final complete bytes before publication.
These structural checks cannot infer which outputs execution should produce or
authenticate transcript source custody. Core must verify its actual capture
inventory, including legitimate nested/protocol owners.

`BlockParameters` now encodes, in order, `max_transactions`, the independent
`max_time_trigger_invocations`, and the atomic `execution_output` policy. Both
new JSON fields are required whenever the block object is present; the retired
one-field payload has no compatibility decoder. `BlockParameter` adds the
`MaxTimeTriggerInvocations` and `ExecutionOutput` variants. The latter carries
seven ordered fields: `max_outputs`, `max_output_bytes`,
`max_total_output_bytes`, `max_executed_wire_bytes`, `max_pipeline_triggers`,
`max_time_triggers`, and `max_time_invocations`. Core permits replacing this
capacity envelope only during genesis; later active Time-count changes must fit
that envelope. Total Pipeline/Time registrations include disabled and depleted
actions. Zero Pipeline capacity disables registration, while Time capacities
remain positive. These are consensus parameters, with no node-local override.

The ordinary candidate selector caps Network count using terminal capacity under
the maximum permitted future Pipeline/Time growth before queue selection/signing.
State captures actual policy, active Time count and total Pipeline registrations
after its constructor's start effects, then retains one terminal plan bound to
the applying source before ordinary/native Network execution. One complete native
group occupies one Network row regardless of route count. State retains a
Reserved, Running, Retained or Poisoned owner throughout its private producer
continuation; none of these states yet authorizes publication. Its private
Network owner freezes routes, validation instants and reveal order before work,
then runs actual admission, execution and callback capture. Successful business
changes apply only after the complete receipt/trace/completion row fits. Healthy
output overflow rolls back State, events, witness and ZK deduplication while
retaining accountable completed work. Actual rejection drops the business
attempt, applies any prevalidated rejection penalty, then settles eligible fees;
a later fee failure does not roll back the penalty. Economic eligibility uses
the original typed error before bounded diagnostic projection. Output slots are
allocated before work and retain original source order independently of execution
order. The actual callback journal owns nested by-call and data-trigger traces.
Actual Pipeline and Time invocations share the same pre-apply row-fit and rollback
owner. Pipeline derives signed-input events from retained Network dispositions and
frozen routes, then BlockApproved; original source/candidate positions survive
skips. Event route data does not authorize callback write routing. A real Pipeline
failure rolls back its business effects and disables the same authenticated action
in a separate transaction; Time failure preserves the existing retry/removal policy.
Healthy output overflow does neither. Root-repeat ordering remains Pipeline-before-DFS
and Time-after-DFS, guarded against self-replacement. The sole canonical driver,
genesis, source/host admission and complete common sealing tail still need integration. This
isolated migration does not enable a production native path. Registration
and parameter instruction guards do not yet qualify privileged mutation,
restoration predecode or complete source/host admission.

`ExecutionOutputLimits` is the explicit non-wire projection of the agreed policy,
with no default or unlimited values. Internally derived terminal ceilings use
canonical encoding of bounded maximum descriptors, never caller byte estimates. The linear `ExecutionOutputBudget` reserves bounded terminal
rows for every prospective invocation before phase execution. Unused slots can
be released only by the execution owner after eligibility checks. An oversized
actual output selects its already-reserved typed OutputLimit terminal; the
execution owner must first roll back the invocation and every side channel.
Actual rejected Network execution uses `finish_network_rejection` after its
independent economic disposition. If its full error does not fit, the reserved
string storage retains `execution rejected; diagnostic omitted` in a `LimitCheck`
rejection. This fixed diagnostic is distinct from healthy OutputLimit and carries
no callback completions or business receipts. It cannot determine fee eligibility,
misconduct, or work charges; deterministic replay must execute the original source.
Actual rejected Pipeline/Time rows use `finish_internal_rejection`; an oversized
failure diagnostic reuses both reserved reason strings for `callback failed;
diagnostic omitted` and `TriggerFailureRootV1::OmittedAfterRejection`. The exact
row has no business receipts and one callback-zero root Failure completion.
`DeclaredInstructionProjection` means the root failed; `ReturnedBeforeRollback`
means the root returned before a chained failure. Both describe rolled-back work.
Core bounds diagnostic formatting and checks program payload sizes before copying
oversized failure projections. The original execution outcome determines quarantine
or retry; this bounded wire diagnostic cannot change that policy.
Allocator/encoding failures remain local refusals, not canonical execution
errors. Model arithmetic does not reserve host memory, authenticate the plan,
or bound source, signature and execution-metadata growth. Complete Core admission,
mutation coverage and producer integration remain open in this isolated migration;
late attachment refusal alone does not establish liveness.

`CommittedTransaction` and execution receipt proofs carry the full typed Network
output, its hash and its output-tree proof, separately from the input proof.
Finality anchors require an independently trusted target HeightContextId, checked
before BLS verification. A context copied from an unverified artifact cannot
establish trust; an authenticated successor uses its own target context rather
than the initial predecessor pin. Anchors verify exact executed-wire hash and length, recompute the
complete input/output commitments and validate the Network index join. Internal
Pipeline/Time outputs use an output-only finality anchor. No synthetic input
grants authority. A structurally valid replacement row
still fails the original finalized executed-wire commitment. The existing
32-MiB full-proof carrier cap and 256-MiB consensus wire ceiling are unchanged;
admission/proof delivery policy must reconcile them before activation.

## Sumeragi consensus messages

Votes, certificates, timeout votes and evidence are specified with their signing
preimages in [`specs/sumeragi.md`](specs/sumeragi.md) §3; `crates/iroha_sumeragi`
owns their Norito encoding.

The executable release wire identity includes the compiled layouts of
`WireMessage` and native `Evidence`, including every `Defect` discriminant,
and a separate root for the canonical compact `ExecutionResultCommitment` payload.
`IntoSchema` describes composite enum variants through schema-only payload
identities: ordered tuple fields or ordered named fields under the owning enum.
These descriptions add no wire wrapper and do not change Norito frame identities.
The release identity therefore changes when an evidence field or defect tag
changes, even though block effects carry the canonical evidence frame as bytes.

The current `SafetyRecord` layout includes mandatory `prepare_signature:
Option<Signature>` immediately after its optional `(view, block_hash, result)` Prepare
reservation. `None` records an unsigned reservation; `Some` contains the exact signature
successfully produced for that reservation. The canonical `SafetyRecordEnvelope` checksum
covers this field together with the complete record and release identities. Decode and
restore verify a present signature against the retained key and exact instance, epoch,
height, view, block hash and result before reuse. An unsigned reservation retains its
sign-once constraint but cannot authorize a first signature after restart. There is no
fallback decoder for a record missing this field. Application `ExecutionAdmission` owners
are local, source-bound custody and have no Norito wire representation.

## Hidden RAM-FHE program encoding

The private program tape uses the declared frame identity
`iroha_crypto::ram_lfe::HiddenRamFheProgramV1` and the canonical default Norito
flags. Its payload contains length-delimited version (`u8`, exactly 1), register
count (`u16`, exactly 4), memory-lane count (`u16`, exactly 32), and tape fields.
The tape is a byte sequence with a fixed `u64` byte count. Each instruction is six
little-endian `u64` words: one opcode, its operands, and zero-filled unused words.
The decoder rejects unknown opcodes, oversized indices, nonzero unused words,
incorrect profile metadata, trailing bytes, and invalid program semantics before
returning a program. The tape is limited to 256 instructions; the complete frame
is bounded by `RAM_LFE_HIDDEN_PROGRAM_MAX_BYTES`.

Decoded instructions share one clearing allocation across program clones; the
last owner clears its complete backing storage. Explicit encoded bytes use a
clearing owner too. The previous instruction-vector layout is not decoded.

## Hardware Acceleration Validation

Norito hardware acceleration is performance-only. Accelerated paths must either
produce the same semantic result as the scalar path or fall back:

- GPU CRC64 helpers must pass registration checks covering large payloads and
  chunk boundaries. Norito compares the first four successful calls and every
  257th call with portable CRC64-XZ. On mismatch the CPU computes the checksum
  and the helper stays disabled for the process. A transient helper error
  uses the CPU for that call and leaves the registered helper available.
- CPU SIMD CRC64 candidates are selected only after startup parity checks against
  the portable fallback. Targets whose SIMD kernel fails the check use the
  portable slicing-by-16 tables instead. PMULL and PCLMULQDQ fold complete
  16-byte blocks at any input alignment, with eight independent accumulators
  per 128-byte group. The portable tail processes eight bytes together when available.
- Metal and CUDA generate chunk-local matches. The shared host encoder checks
  every match against the input before assembling the frame. Both plugin
  decoders accept a single self-contained Zstd frame and respect the caller's
  output capacity. Dictionary-trained archives use a separate path.
- Norito reads compressed archives with the same bounded CPU decoder even
  when GPU compression is enabled. Reading does not initialize the compression
  helper. The archive must contain one frame that expands to the declared
  payload length and matches the header CRC64.
- GPU zstd compression is validated by requiring sampled GPU output to be a
  single zstd frame, decoding it on CPU, and comparing the uncompressed bytes to
  the original payload. GPU helpers may emit different valid single-frame zstd
  byte streams from CPU zstd; the canonical Norito payload remains the decoded
  bytes plus the header `Payload length` and CRC64. A sampled frame-shape or
  decode mismatch disables the GPU backend and falls back to CPU compression.
  Consensus-critical code must not hash or sign public Norito compressed bytes
  unless that callsite fixes its own compression implementation.
- JSON Stage-1 GPU registration compares offsets with the scalar reference.
  Every SIMD and GPU index must have strictly increasing, in-bounds offsets
  pointing to quotes or structural punctuation. With `stage1-validate`, debug
  builds also compare these indexes with the scalar result up to 256 KiB.
  Failed checks use the scalar result. Parallel scans compose chunk boundaries
  in order, preserving whether the next byte is outside a string, inside a
  string or escaped.

## String Encoding

`String` and `&str` values are encoded as:

```
[len][utf8-bytes]
```

`len` uses the per-value prefix rules above (`COMPACT_LEN`). Decoders must not
apply nested-length heuristics or reinterpret string payloads based on their
contents.

Owning `String` slice and archived decoders share their length/body/UTF-8 kernel
with `core::borrow_canonical_string` and `core::decode_string_into`. Prepared
decoding borrows the original payload or fills initialized caller storage without
allocating another string. It preserves the original logical byte charge before
body/UTF-8 validation and the `InvalidUtf8` cause. A short destination is a local
storage error. These payload operations do not admit physical storage or verify a
complete frame: the enclosing field retains its flags/depth checks, and its owner
still requires exact consumption and canonical full-frame comparison.

### Checksummed text literals

`norito::literal` formats UTF-8 text as `tag:body#HHHH`. The checksum is
CRC-16/IBM-3740 of the UTF-8 bytes of `tag:body` (polynomial `0x1021`,
initial value `0xFFFF`, most significant bit first, final XOR zero).
Both Rust parse entry points require a nonempty body and exactly four ASCII
checksum digits from `0–9` and `A–F`. The final `#` delimits the checksum,
so the body may contain `#`. For example, the canonical literal for tag `x`
and body `6` is `x:6#01FE`. A sign in place of the leading zero is invalid.

## Asset balance identifiers

A compact global `AssetId` has a 97-byte payload. Its three one-byte field
lengths are 58, 32 and 4. The account starts with an eight-byte little-endian
byte count followed by the 50-byte account ID. Each of the 16 UUID bytes
has a one-byte length of 1. The scope is the four-byte global enum tag.
For both global and data space scopes the unmetered compact writer groups
the first two fields into one write. Scope framing stays with the standard
encoder. Other layouts and metered calls use ordinary framing throughout.

## Numeric and BigInt

`BigInt` encodes as:

```
[len_u32][twos_complement_le_bytes]
```

`len_u32` is a 4-byte little-endian length of the following payload. The bytes
are the unique minimal little-endian two's-complement representation; zero has
an empty payload. The value is bounded to the signed 4,096-bit domain
`-2^4095..=2^4095-1`, so the canonical payload is at most 512 bytes. Values
outside that signed domain and redundant sign-extension bytes are rejected.

`Numeric` encodes as a struct `(mantissa, scale)`:
- `mantissa` is a `BigInt` containing the raw integer value (no decimal scale
  is embedded in the integer).
- `scale` is a `u32` count of fractional digits (e.g., `1.88` is mantissa `188`,
  scale `2`).

For a compact `Quantity` with a mantissa that fits in a `u64`, the unmetered
encoder writes these same two fields together. The signed payload width
`n` is zero for zero and `1 + floor(bit_length(mantissa) / 8)` otherwise.
The two one-byte field lengths are `4 + n` and `4`. The largest case uses
nine signed bytes, including the high zero byte. Other layouts, larger
values and codec accounting scopes use the general field encoder.

The V1 Kotodama `decimal` profile uses `Numeric` with scale `0..=28`; its
canonical pointer representation removes fractional trailing zeroes and stores
zero at scale zero. `quantity` applies the same canonical representation and
additionally requires a non-negative mantissa. Arithmetic never rounds unless
an explicitly rounded operation supplies a scale and rounding mode.

In JSON, `BigInt`, `Numeric` and their V1 wrappers use quoted canonical
decimal text. The decoder compares the decoded string with the exact decimal
spelling, including its sign and fractional digits. For example, `"1.25"`
is a valid decimal, while `"1.250"`, `"+1.25"` and `"-0"` are rejected.

Kotodama V1 numeric pointers carry one complete, uncompressed, schema-bound
Norito frame. Numeric frames always use header flags `0`, compression `None`,
and no alignment padding. Their payloads are:

```text
IntValueV1      := byte_len_u32_le || mantissa_twos_complement_le
DecimalValueV1  := byte_len_u32_le || mantissa_twos_complement_le || scale_u8
QuantityValueV1 := byte_len_u32_le || mantissa_twos_complement_le || scale_u8
```

`byte_len_u32_le` is fixed-width (never a compact varint), is at most 64, and
must consume the payload exactly (apart from the required scale byte in the two
scaled forms). The signed-byte and decimal canonicality rules above are checked
after the frame checksum, schema, declared length, compression, and flags have
been validated. In particular, an empty mantissa is the only zero encoding;
`[00]`, redundant `00`/`ff` sign extension, zero at nonzero scale, a nonzero
scaled mantissa divisible by ten, scale 29 or greater, and a negative quantity
are invalid.

The normative nominal schema names and type-name hashes are:

| Type | Schema name | 16-byte schema hash (hex) | Maximum frame bytes |
|---|---|---:|---:|
| `int` | `iroha.numeric.IntValueV1` | `07c039457363b9e1d36bbd31d93dec4a` | 108 |
| `decimal` | `iroha.numeric.DecimalValueV1` | `ba2ffed52e4d8ee16f17efefe1828524` | 109 |
| `quantity` | `iroha.numeric.QuantityValueV1` | `e4769984c81ce0e8b678f2eb06274ee3` | 109 |

Including the 39-byte pointer-TLV envelope, the corresponding hard maxima are
147, 148, and 148 bytes. Lengths beyond those caps must be rejected before any
allocation based on the declared length.

Exact decimal arithmetic is defined over conceptual unbounded integer
intermediates. The exact mathematical result is normalized first; only its
canonical mantissa and scale are checked against the value domain. Exact
division first reduces the mathematical fraction and classifies its denominator.
A remaining prime factor other than 2 or 5 is a repeating decimal. Otherwise,
the larger multiplicity of 2 or 5 is the proven minimum output scale; a value
above 28 is an exact-division scale overflow. A representable quotient performs
exactly one quotient/remainder attempt at that proven scale. Implementations
must expose deterministic charge points before each denominator-classification
division, scale construction, quotient/remainder, and normalization division;
an out-of-gas decision occurs at that charge point before the arithmetic work
begins.

## Native STARK field carriers

Native STARK digest payloads contain exactly six canonical little-endian
Goldilocks words (48 bytes). The ZK-ACE identity-commitment and replay-nullifier
wrappers delegate to that payload codec without adding a struct-field prefix.
Native STARK and FASTPQ Fp4 payloads contain exactly four canonical little-endian
Goldilocks coefficients (32 bytes), in coefficient order. A coefficient greater
than or equal to `2^64 - 2^32 + 1` is rejected rather than reduced at the wire
boundary. Struct-framed field coefficients are not an alternate encoding.

These are value payloads: the containing Norito archive still has its mandatory
schema-bound header and normal enclosing field framing. Bounded slice decoders
consume exactly 48 or 32 bytes; complete archive decoders additionally reject
trailing bytes. These fixed carriers do not depend on ambient layout flags.
FASTPQ ordering commitments and Fiat--Shamir initialization explicitly select
the canonical V1 layout when encoding their structured metadata.

## Kotodama V1 Schema-Bound Aggregates

Kotodama values crossing an entrypoint or durable-state boundary use canonical
Norito records bound to an exact recursive schema. The schema and record are
wire data; compiler-owned VM handles and their heap layouts are not.

For entrypoints, `EntrypointValueTypeV1` contains one flat preorder node tape.
A `List<T, N>` is represented by `EntrypointValueTypeNodeV1::List`; that node
stores the compile-time capacity `N`, and the complete element subtree follows
it immediately in the same tape. Struct field counts, tuple arities, and the
fixed Option/Result/List child counts make every subtree boundary
deterministic. This representation preserves recursive type structure without
building a recursively owned Rust value, so binary/JSON decoding, validation,
cloning, comparison, and destruction do not consume native stack per aggregate
level. State values use the analogous recursive `StateValueNodeV1::List` node.
Both profiles require `1 <= N <= 64`, permit nested lists and structured
elements, and reject records whose logical length exceeds the schema capacity.
An entrypoint value schema is limited to 256 nodes and aggregate depth 256.
`EntrypointValueTypeV1` validates the complete tape during binary and JSON
deserialization, so truncated trees, trailing trees, over-limit depths, and
otherwise invalid schemas are never returned as decoded values.
The logical 256-level schema remains flat on wire and therefore does not consume
one JSON parser frame per logical type level. The dynamic JSON `Value` parser
admits 33 structural levels, including one boundary-envelope level, while
recursively owned typed JSON decoders enforce the codec's 32-level limit.
The built-in `QueryPage<View>` product uses the canonical nominal schema name
`QueryPage`; its `items` list child is followed by the exact `View`
specialization, so
generic source punctuation never becomes part of an ABI identifier and the
five projection schemas remain structurally distinct. `QueryPage` and those
five projection names are reserved ABI nominals: a decoder rejects schemas
whose ordered fields, leaf kinds, list capacity, or continuation type differ
from their declared V1 shapes. Canonical public type strings retain those
nominals (`AccountView`, `Option<AccountView>`, and
`QueryPage<AccountView>`), while ordinary user structs retain the explicit
`struct Name` rendering.
The exact encoded schema is domain-separated and hashed into its argument,
return, or state record; a decoder must reject a record whose schema hash or
flat schema-delimited atom tape does not match.

An empty nominal struct has a zero-field schema and contributes no atoms to
the canonical record. Its VM representation is one initialized public zero
word, including inside lists, sums, and other products; this does not turn its
nominal schema into Unit. KSV1 permits zero arity for Struct nodes, while tuple
arity remains at least two. KRV1 permits an empty atom stream at the root or
inside a list element when the bound schema describes an empty product.

On wire, a list starts with one flat `List(u8)` atom containing its active
element count. The count is followed immediately in the record's single atom
tape by one schema-delimited atom stream for each active element, in order.
The count must not exceed the schema capacity. Unused capacity, recursive
per-list containers, end markers, and placeholder elements are not serialized.
`Option` and `Result` likewise encode one boolean tag followed by atoms for
only the selected branch (`some`/`ok` when true, `none`/`err` when false); the
inactive branch is supplied by the schema and contributes no record atoms.
This rule applies recursively inside products, lists, options, and results.

After schema validation and Norito decoding, the VM materializes different,
VM-local layouts:

- A list handle names one contiguous owned-heap allocation
  `[len: u64][capacity: u64][capacity * element_words]`. The allocation reserves
  the schema capacity up front, while only the `len` active slots have semantic
  values. The element width comes from the schema and is never inferred from
  heap bytes.
- An option/result handle names one owned-heap allocation
  `[tag: u64][max(branch_words) payload capacity]`. Only the selected branch
  payload is materialized; inactive payload bytes have no semantic value.

These raw handles are neither pointer-ABI TLVs nor Norito wire values. They
must never be persisted or transmitted directly. Crossing another boundary
requires re-encoding the active logical value into its schema-bound canonical
Norito record.

## Map Encoding

Maps encode deterministically with the same active layout flags:

- Entry count uses a fixed 8-byte little-endian u64 header (a varint in the dense
  layout).
- Each entry is `[key_len][key_payload][value_len][value_payload]`, with
  key/value lengths encoded via `COMPACT_LEN`.
- `HashMap` encodes entries in sorted key order for deterministic output;
  `BTreeMap` uses its natural ordering.

`core::write_ordered_map_entries` exposes the same binary kernel for borrowed,
strictly increasing entries without constructing a staging map. It rejects
duplicate or descending keys and declared-count mismatches, and preserves field
measurement and destination errors. Its output is identical to `BTreeMap` under
the selected layout flags; an error requires discarding partial output.

JSON objects have a separate key contract. `JsonObjectKey` supplies canonical,
unquoted text; the map writer adds quotes and applies the same escaping as JSON
strings. `JsonObjectKeyOwned` parses that text directly when decoding. Numeric
and boolean keys therefore use quoted decimal and `true`/`false` spellings.
Byte-array keys use uppercase hexadecimal. Arbitrary JSON values, optional
values, tuples, and collections are not object keys; their ordinary value
serializers cannot establish an unambiguous key identity.

Bounded writers visit key text through the checked contract, including through
borrowed keys, and stop on the first conversion or output-limit error. Streaming
formatters must preserve that error even if a formatter ignores a failed write.
Key decoders retain duplicate-key rejection and the active decode resource
limits. This JSON contract does not change the binary map layout above.

Persisted MV maps use the distinct `norito::json::JsonKeyCodec` contract: its
writer emits a complete quoted JSON key and its decoder receives unquoted text.
Norito owns the single trait and primitive/tuple implementations; domain types
own their implementations and MV owns only map serialization. Tuple components
use the unit separator (U+001F). In `(K, u64, u64)` the first component is the
complete quoted JSON key for `K`, escaped inside the outer string. The checked
writer streams it directly. The ordinary writer buffers only that component
so it can use a key that implements only ordinary output.


## Heap Encoding

`BinaryHeap<T>` uses the ordinary element-sequence layout. Minor 0 writes a
fixed-width little-endian `u64` count. Dense writes a shortest-form varint
count. Each element has a length prefix except in a dense `BinaryHeap<u8>`,
which stores one raw byte per element, including repetitions.

Elements appear in ascending `Ord` order. Within an equal-`Ord`
group, their active-layout payload bytes appear in lexicographic order.
Equality under `Ord` does not imply identical payloads; the encoded order must
therefore be independent of heap backing, insertion history and reconstruction.
Equal payloads retain every element and its multiplicity.

The encoder admits the sorted-reference array through the original cumulative
codec context before allocation. Uniquely ordered heaps and dense byte heaps
use only that array, since equal bytes always have identical payloads.
For other heaps, the encoder identifies contiguous equal-priority groups
before calling any element serializer. Each tied element uses three `usize`
values for the group's first position and the start and end of its payload
in one packed byte arena. The encoder admits the metadata and arena separately.
It appends each payload under its measured bound and checks the arena's
actual length against the end of that range before accepting the key. All keys
must be complete before the sequence count is written. The encoder sorts each
group's ranges by their borrowed bytes and emits those bytes in the group's
original positions. Framed `u8` ties keep the same storage and skip the sort because
their payloads are identical. Singletons need no metadata or arena space.

Every real reference, metadata, key-arena and nested element allocation joins
the original context, including each separate framing pass. Releasing local
scratch does not reset cumulative charges. Where the encoder needs tie keys,
length-only measurement constructs the same keys. Nested measurements
needed for those writes consume the same finite count-work allowance. The
codec incorporates its already measured keys without counting their payloads
again. No additional layout flag, frame identity or alternate decoder is used.

## MV JSON Snapshot Undo

The first-release MV JSON schema retains exact current and predecessor presence.
For Cell, `revert:null` means there is no retained predecessor; a present
predecessor is `revert:{"value":PREVIOUS}` even when `PREVIOUS` itself is null.
For Storage, the undo object omits untouched keys; a key's null undo means its
preimage was absent, while `{"value":PREVIOUS}` means its preimage was present.
The current `blocks` values keep their ordinary JSON representation. The
streaming decoder requires exactly one `value` member and rejects retired
unwrapped undo values rather than guessing from a payload token. Object keys
still use `JsonKeyCodec`; binary Norito and signed block wire formats do not
change. Explicit native execution-tip records and compound encoded-blob
snapshot records keep their existing separate schemas.


## MerkleTree Derived-Cache Encoding

`iroha_crypto::MerkleTree<T>` never serializes its breadth-first internal-node
cache or cached root. Its V1 payload is the tuple
`(hash_scheme: u8, leaves: Vec<HashOf<T>>)`, using the ordinary tuple and
sequence layouts selected by the header flags. `leaves` contains canonical
leaf-node hashes in left-to-right order and is limited to 65,536 entries.

The V1 hash-scheme discriminants are:

- `1`: application Merkle V1, with the versioned application internal-node
  domain;
- `2`: SHA-256 V1, where parents are `SHA-256(left || right)` and a missing
  right child promotes the left child.

Decoders reject unknown schemes or oversized leaf sets, retain the declared
scheme as part of the private tree invariant, and deterministically rebuild
every internal node and the root from the leaves. Encoders reconstruct using
that retained scheme and reject an in-memory tree whose cached nodes do not
match it. This also preserves the explicit scheme for empty and singleton
trees, whose node caches alone are ambiguous. There is no decoder fallback for
the retired full-node-vector layout. JSON uses the equivalent object
`{"hash_scheme": <u8>, "leaves": [<HashOf<T>>, ...]}` and follows the same
reconstruction and bounds.

## NCB Columnar (internal)

NCB readers enforce the following rules.
- Alignment padding between NCB columns must be zero-filled.
- Bitset padding bits (flags and presence) must be zero.
- Offsets start at zero and never decrease. Every string offset, including
  those in dictionaries and optional columns, must be a UTF-8 character
  boundary. Equal adjacent offsets encode an empty field.
- Trailing bytes after the NCB payload are rejected.

Integer columns use little-endian words. Rust views borrow fixed-width
columns as byte arrays at any input alignment, including after the adaptive
tag. `ids_slice()` exposes a native integer slice only for aligned fixed IDs
on little-endian hosts. Indexed views store expanded delta columns.

For `(u64, u32, bool)` blocks the Rust reader checks header padding, the
minimum extent of both columns and the trailing flag bitmap before allocating. It
keeps the flags outside the varint input. Owned decoding writes both columns
directly into one row vector and charges only that storage and the row count.
The decoder still checks each signed addition and the destination width.
With a tight budget, an invalid bitmap fails before the row reservation,
while a row-budget refusal can precede an invalid delta.

Rust optional and enum blocks enforce `MAX_CACHE_ROWS` before expanding
deltas. Indexed optional views cache the number of present values before
each 256-row chunk. Sequential decoding consumes one dense value per set
presence bit and skips that cache. The same row limit applies to both paths.

Under `DecodeLimits`, Rust NCB decoders charge expanded integer columns,
presence and tag indexes, the owned row vector and the bytes copied into
its strings or byte vectors before each allocation. Reading the view charges
the string blob separately. A borrowed dictionary stores each distinct name
once. Materialization counts the UTF-8
bytes of every occurrence, including repeated names in enum rows. The
per-field limit applies to the encoded blob and the cumulative allocation
limit covers the expanded result. Calling `materialize_ncb` on an existing
view uses the allocation budget active at the time of the call.
Four-column string views check dictionary codes on access. Owned decoding
checks every code before allocating rows or copying names, including when
no decode budget is active.

Delta columns start with a fixed-width base when nonempty. Each following
value stores its signed difference from the previous unsigned value as a
ZigZag-encoded, shortest-form `u64` varint. An ID gap outside the `i64`
range requires fixed-width IDs for the whole block, even when deltas were
requested. Decoders reject a step outside the destination's unsigned range.
The Rust writer counts the base and varints before allocating the block.
Automatic selection keeps fixed width as soon as the delta size reaches
the fixed size. Empty columns, single values and ties use fixed width.
Explicit delta selection can increase the size.

Optional strings and integers begin with one presence bit per row, low bit
first. Pad that bitmap to a multiple of four bytes relative to the start of
the optional column, even if delta IDs end mid-word. Only present rows
contribute values. Strings have one more `u32` offset than present rows,
followed by their UTF-8 bytes. A present empty string repeats an offset.
The Rust adaptive writer uses AoS if the combined string bytes exceed `u32`.

Enum rows store one byte per tag after the IDs, with `0` for `Name` and
`1` for `Code`. Each variant stores its values in row order in a separate
four-byte-aligned column. Code deltas span intervening `Name` rows. The
Rust writer reads both variants directly from the input. After validating
all tags, sequential decoding consumes the next name or code in row order.
Only indexed views allocate and charge a name mask and preceding name count
per 64 tags. Row lookups and filtered scans share that index.

Rust AoS and NCB views both return `EnumBorrow` from `payload(i)`. A name
borrows the input bytes, so callers can drop the view and pass the payload
directly to either encoder. Use `RowEnumOwned::from(payload)` to keep the
value after releasing the input.

Rust string and enum views expose double-ended row and column iterators.
Borrowed scans such as `view.iter_names_flag_true_fast().rev()` traverse
the input in reverse without allocating. The enum methods ending in
`_fast_rev()` return owned results that can outlive the view and its input.
The string views' `name(i)` and the enum view's `name_k(k)` return
`Error::LengthMismatch` for an out-of-range index. Four-column string views
also check dictionary codes on access.

For Rust NCB rows `(u64, &str, u32, bool)` and `(u64, Name | Code, bool)`,
automatic name encoding compares the existing offsets and dictionary layouts.
Let `n` be the number of names (only `Name` variants for enum rows), `d` the
distinct name count, `B` the total UTF-8 byte length and `U` the UTF-8 byte
length of the distinct names. Including padding before the following u32
column, offsets cost `n + 1 + ceil(B/4)` four-byte words.
A dictionary costs `n + d + 2 + ceil(U/4)` words, including its entry count,
offsets and row codes. Ties use offsets. The encoder assigns codes in order
of first occurrence. During hash lookup, consecutive references to the same
string slice reuse its code. Equal text in distinct slices still gets the
same code by content. The four-column shape has a 1,024-entry dictionary cap
for automatic and explicit selection. Enum rows allow any representable
dictionary size and also support explicitly forcing either layout. Their
adaptive encoder can use a dictionary when the repeated names exceed the
32-bit offset range, or AoS when neither column representation fits.
The descriptor records the chosen column layout.

For Rust three-column `(u64, &str, bool)` rows, the dictionary descriptor requires
fixed-width IDs. Let `S` be the bytes saved by eligible delta IDs, including
the alignment before the name offsets. The plain blob has no trailing padding
before the flag bitset. A dictionary wins exactly when
`4 * (d + 1) + 4 * ceil(U/4) < B - S`. Ties use offsets. A repeated name
blob that exceeds the u32 offset range can still use a representable dictionary.
Tagged adaptive encoding falls back to AoS if neither representation fits.

For three-column `(u64, &[u8], bool)` rows, the Rust NCB encoder sizes the
body and writes offsets and borrowed fields directly into its output. The
adaptive encoder uses AoS if the NCB row count or byte offsets exceed `u32`.

For four-column string rows, an overflowing plain name blob can still use
a dictionary if its offsets fit. The tagged adaptive helper can use AoS
when neither NCB representation fits. Lookups scan up to four distinct
labels of at most eight UTF-8 bytes before building a hash table.

For Rust four-column `(u64, &[u8], u32, bool)` rows, the adaptive encoder
compares the existing AoS and NCB bodies at every row count. Up to 64 rows
the size probe chooses AoS on ties. Above 64 rows the encoder calculates
the sizes before writing and keeps NCB on ties. If the count or concatenated
byte blob exceeds the NCB `u32` limit, the adaptive encoder uses AoS.
For a byte field of length `L`, the AoS body pays its active length prefix
in addition to the payload. When AoS wins above 64 rows, its tag and body share
one allocation. The encoder reuses the size comparison's upper bound, counting
exact field-prefix widths only when that bound reaches the NCB size.
The NCB body aligns the ID column to eight bytes and the offsets
and values to four bytes. It packs the flags into bits and writes offsets and
borrowed payloads directly into the sized output buffer.

## AoS Ad-hoc (Adaptive Columnar)

The `norito::aos` helpers used by adaptive columnar encoders follow the same
length prefix rules and honor the active `COMPACT_LEN` flag, so embedded AoS
payloads stay consistent with their parent Norito headers.
The row count precedes a version byte (`0x01`) except in enum bodies, where
the rows immediately follow the count. Owned decoders require an exact body.
Borrowed views consume the declared rows from a prefix and validate UTF-8
when the caller requests a name.
For `(u64, u32, bool)` the Rust decoder admits the row-storage budget, then
checks the exact body extent before allocating. It reads each 13-byte row
as two little-endian integers and a flag.

The Rust writer sizes each standalone AoS body before allocating it. The size
includes the active length prefixes, discriminants and present fields. A small
adaptive probe compares that size with the planned NCB body size. It writes
the tag and the winning body directly into one output buffer. AoS wins ties.
NCB alignment is relative to the body after the tag. The probe counts the AoS
length prefix toward the enclosing frame's compact-length flag in either case.
When the row count exceeds the NCB `u32` limit, adaptive writers use AoS.

The Python and Kotlin helpers use compact lengths. They check the row count
against the remaining body before allocating rows, bound each variable-length
field and reject malformed UTF-8 in names. Rust charges row-vector storage
for both views and owned rows under `DecodeLimits`. Each field prefix charges
its declared bytes once. The owned three- and four-column plain string
decoders validate names while reading rows. After invalid UTF-8 they skip
further name copies and finish checking the body so structural and budget
errors retain precedence.

Compact field lengths below 128 occupy one byte, which the row writer appends
directly. The count prefix already records the body's compact-length use.
Three- and four-column byte and string decoders can step through consecutive
equal short fields using their common row width. They check and account for
each row's own prefix.

## Derived Record Layout

Derive-generated structs and tuple structs encode their fields in declaration
order. The record adds no header, field count, offset table or presence bitset:

- Each non-flattened field is `[len][payload]`, where `len` is the field
  payload length encoded per `COMPACT_LEN` (a compact varint when set, a fixed
  8-byte little-endian `u64` otherwise).
- A `[u8; N]` field is `[len = N][N raw bytes]`, with no per-byte prefixes.
  The derive macro goes by the type as it is written. A field declared through an
  alias, such as `RelayId` for `[u8; 32]`, has the generic array form instead: one
  element prefix before each byte in minor-0 layouts, and raw bytes only in the
  dense layout. Replacing an alias by its type therefore changes the encoding.
- A `#[norito(flatten)]` field is inlined with no prefix of its own, and its
  nested fields follow the frame's layout flags. Flattening never switches a
  frame to compact lengths: a `0x00` frame containing a flattened field carries
  header flags `0x00`.
- `#[norito(skip)]` fields are omitted from the payload.
- Unit and field-less records have an empty payload.
- An enum variant is its `u32` tag followed by the variant's fields, each
  length-prefixed as above; a unit variant is the tag alone. The tag is a
  little-endian `u32` in minor-0 layouts and a varint in the dense layout.

Field payloads use the frame's layout flags when encoding nested collections or
string/blob values. Every derive-generated field is decoded canonically and
must consume exactly its declared span; fixed byte arrays use an equivalent
exact-length copy. Trailing bytes inside a declared field are rejected; there is
no archived-value retry that can accept another field encoding or consume
following fields.

Fields annotated with `#[norito(default)]` or a custom default remain mandatory
ordinary binary fields and consume their declaration-order field frame. Those
attributes supply values only for absent JSON fields. A missing or malformed
binary field is rejected; binary decoding never synthesizes an omitted
positional value.

Every derive-generated enum tag is a canonical little-endian `u32` in minor-0
layouts and a shortest-form varint of the same value in the dense layout. An explicit
Rust discriminant selects the wire tag, and subsequent implicit variants follow
Rust's incrementing discriminant sequence. `#[codec(index = N)]` may pin an
otherwise implicit variant; when used alongside an explicit Rust discriminant,
the two values must agree. Effective tags must be unique. The encode, decode,
and schema derives reject disagreements and duplicates at compile time and use
the same effective tag set.

### Derive attribute contract

The `#[norito(...)]` namespace is closed: derive entry points validate every
container, enum variant, and field before code generation. Unknown keys,
malformed helper paths, valued flag attributes, and duplicate options are
compile-time errors. Representation keywords that Norito does not implement,
including `transparent` and `untagged`, are rejected rather than ignored.
Tuple newtypes therefore keep the ordinary tuple layout; changing that layout
requires a deliberately specified and tested wire-format change.

For named structs without flattened fields, `JsonDeserialize` checks the
object's resource limits before visiting its keys in input order. With at least
two decoded fields, the derive stores distinct names in declaration order in
one UTF-8 string. Each table entry holds a 16-bit end offset and a 16-bit index
into declaration order for lexical lookup. The reader first compares the decoded
key to the next declared name, then uses binary search on a miss. This accepts
arbitrary input order, including escaped names. Smaller records and records
exceeding 65,535 fields or total name bytes use direct string comparisons.
Indexed records use one bit per distinct wire name to reject a second
occurrence before reading its value.

Lexical preflight, string readers and writers share a scan for quotes,
backslashes and ASCII control bytes. The portable scan checks eight bytes
at a time. NEON and AVX2 can skip plain blocks of 16 and 32 bytes respectively.
Preflight limits each scan to the first byte that could exceed the decoded
string budget, preserving the exact refusal offset and byte count.
The parser measures a quoted string once before choosing its destination.
Plain keys borrow the original UTF-8. Escaped keys and owned values use
the measured decoded length to reserve their destination before writing.
The ordinary string writer and both passes of the bounded writer process UTF-8
runs up to the next ASCII escape, including in object keys.
Controls without a short escape use a fixed six-byte lowercase Unicode escape.
On a byte-limit refusal, the bounded writer preserves the same partial escape
or UTF-8 prefix as scalar writes. `bounded_json_value_len_at_depth` uses this
counter to size a native value inside an envelope, including the envelope's
already occupied nesting levels.
The exact boxed sink appends whole UTF-8 slices or encoded characters, so the
release writer can return the completed buffer without a UTF-8 validation pass.
Integer writers share a decimal formatter that emits two digits per division
by 100. Checked writers send a leading minus sign separately, write zero as
a single character, and send each nonzero magnitude as a single string.

Named enum fields honor `#[norito(json = "module")]` and
`#[norito(with = "module")]` in `JsonDeserialize`, matching their serializers.
That derive also provides the only `FastFromJson` reader of an enum; the
explicit `FastJson` derive accepts only structs with named fields. A
helper-owned field does not require its type to implement the default JSON
trait. Missing, duplicate and trailing-field checks still apply to the enclosing
enum, as does unknown-field rejection when `deny_unknown_fields` is selected.
Helper selection does not change binary layouts or schema identities.

## Compression Selection and Validation

The header `Compression` byte identifies the payload encoding:

- `0 = None`: payload bytes follow the header (with optional alignment padding).
- `1 = Zstd`: payload bytes are compressed with Zstandard.

`Payload length` and `CRC64` always describe the uncompressed payload. For
compressed payloads, the encoded byte stream begins immediately after the
header with no alignment padding. Decoders must reject unknown compression
values or unsupported algorithms; builds without the `compression` feature
accept only `None`.

Encoders choose compression explicitly (`to_compressed_bytes`) or via the
adaptive helper (`to_bytes_auto`). The helper uses size thresholds to decide when
to try zstd, then compares the two frame lengths. The common header cancels out.
Zstd wins when its body is shorter than the plain payload plus required alignment
padding. Equal lengths select plain bytes. The header records the result.

The adaptive CPU encoder uses a known-size zstd input for bodies up to one
zstd block (128 KiB). For bodies through 1 KiB it uses the double-fast match
finder with a six-byte minimum search length. Medium bodies below 32 KiB use a
4,096-slot hash table, and bodies from 32 KiB through 128 KiB use a four-byte
minimum search length. Larger inputs use streaming compression to limit the
encoder's output-buffer reservation. Every compressed body is an independent
standard zstd frame. The Norito header supplies its uncompressed length.

For separately addressable storage records, `norito::to_storage_bytes` selects
the dense layout (header minor 1). With compression enabled it tries CPU zstd
level 6 on payloads of at least 32 bytes and keeps the smaller representation,
with plain bytes winning ties. Inputs through 128 KiB use a known-size
compressor. Larger inputs stream. Each record carries its own complete Norito
header and can be decoded with `norito::decode_from_bytes` from that record's
bytes alone. The normal schema, checksum and decode limits apply.
`decode_storage_bytes_bounded` reads one dense storage record with an explicit
ceiling on the stored and expanded frame sizes and a separate zstd window
ceiling. The stored size still bounds the cumulative allocation allowance.
Trusted high-expansion records can use `decode_from_bytes_with_limits` with a
finite budget supplied by their owner. To reproduce
the signed wire, encode the restored value with its canonical model encoder.
Kura uses the canonical `SignedBlockWire` for block persistence and distribution.

### Indexed wire archives

The optional Rust `norito::wire_archive` storage container accepts complete wire
records in ordinal order. For a byte-exact block export, supply each block's
`encode_wire()` bytes. A lookup returns the original version byte, header,
payload and signatures. The container uses the `compression` feature.

The file contains the stored extents, a canonical uncompressed dense Norito
frame of type `norito.wire_archive.RecordDirectoryV1`, and the frame's
length as a little-endian `u64`. Its `table: Vec<u8>` field begins with three
widths for the stored extent length, frame content length and expanded wire
length. Each uses the smallest whole-byte width for the largest value in
that column. All-zero stored and frame columns use one byte. An all-zero
expanded column uses zero bytes. Each fixed-stride row contains the three
unsigned little-endian lengths, CRC64-XZ of the original bytes and one encoding
tag. Adding stored lengths in row order gives the exclusive end offsets.

A zero expanded length selects the exact frame content. A nonzero value
selects a reversible packed record and declares the original signed wire
length. It must exceed the frame content length and be at most twice that
length. Dictionary rows always have zero expanded length. The frame content
of a packed record begins with the byte length of its descriptor stream,
then the descriptors, then the literals and packed values in wire order.
Each descriptor contains two canonical unsigned LEB128 integers. The first
is the number of literals to copy. The second is twice the number of packed
bytes plus a one-bit kind. Kind zero restores each byte `b` as `[0x01, b]`.
Kind one restores the two lowercase ASCII hexadecimal digits of each byte,
high nibble first. Each run contains at least eight packed bytes. After
consuming every descriptor, copy the remaining literals. Restoration must
produce exactly the declared expanded length and match the original CRC.
The Rust reader checks the caller's original-length ceiling before fetching
the dictionary or allocating the record.

The following tags define the extent encodings. Tag 0 stores plain bytes.
Tag 1 stores one independent zstd frame. Tag 2 stores a zstd frame using
the record's group prefix as raw history. Tag 3 stores a zstd frame using
the first group's dictionary in the record's window. Tag 4 declares that
dictionary to be a formatted zstd dictionary with shared entropy tables.
Tags 5 and 6 store a raw or formatted dictionary, respectively, compressed
against the file's first dictionary. The first dictionary is independent.
Tags 7, 8 and 9 store the block stream of a zstd record using the same
history as tags 1, 2 and 3, respectively. The writer omits a header only
when its actual bytes exactly equal the checksum-free single-segment zstd
header for the declared frame content length and dictionary ID. The reader rebuilds
that header in the input buffer. The frame content size uses its shortest
field and the 2-byte size encodes the length minus 256. Raw history and
independent records use ID zero. A trained dictionary supplies its verified
ID. Other valid compressed records retain their complete zstd frame.
The first extent starts at zero and the last ends at the directory.

A group starts with one prefix extent followed by 1–16 user records. A window
contains four consecutive groups, starting at group ordinals 0, 4, 8, and so
on. Only the final group or window can be short. Tags 0 and 1 on a prefix
extent declare raw dictionary content, including when its bytes begin with
zstd dictionary magic. Tag 4 is valid only on the first prefix extent of a
window, with a decoded length greater than 8 KiB and at most 88 KiB.
Equal stored and decoded lengths declare a verbatim dictionary. A smaller
positive stored length declares an independent zstd frame containing the
dictionary. A group dictionary for tag 2 is at most 8 KiB uncompressed. The first
prefix in a window can hold up to 88 KiB for tag 3. If it exceeds 8 KiB, the
other prefix extents in its window must be empty. Tags 5 and 6 are valid
only in dictionary slots after the first window, with a nonempty first
dictionary and a stored length strictly below the decoded length. Tag 6
has the same position and size constraints within its window as tag 4.
An empty archive has an empty directory.

The writer scans records up to 1 MiB for eligible runs and uses the packed
representation when it is smaller. It trains and compresses using those
representations. For each group of at least two records, it measures two dictionary
candidates. One contains the first half of the second record, capped at 8 KiB.
For the other, it ranks records by independent stored size, breaking ties by
ordinal, and samples the record at zero-based rank `floor(3(n−1)/4)`.
It scans up to 64 KiB of that record, skipping spans of at least 48 bytes that
match bytes already in the dictionary, until it fills 8 KiB or exhausts the
sample.

For windows longer than 16 records, the writer tries three shared dictionaries.
The first uses five records ranked by independent stored size, at
`floor(q(n−1)/4)` for `q = 3, 1, 2, 4, 0`. It scans at most 64 KiB per
exemplar, skips verified matches of at least 48 bytes, and retains up to
32 KiB. The other two take at most 16 KiB from each sampled record. They
visit the midpoint, then the two quarter points, the four eighth points and
the eight sixteenth points. The first retains up to 56 KiB and skips
verified repeats of at least 80 bytes.

The second skips repeats of at least 128 bytes. Its byte limit is
`clamp(floor(2 MiB / W), 56 KiB, 88 KiB)`, where `W` is the number of
64-record windows in the complete file. When the window has at least 32
records and the limit exceeds 56 KiB, it also samples the sixteen odd
thirty-second points. Each fractional point `q/d` selects the zero-based
ordinal `floor((n−1)q/d)` in a window of `n` records. The midpoint contributes its
first 16 KiB. For each later exemplar of the 128-byte-repeat candidate,
skip `min(floor(length/32), 512)` leading bytes and
`min(floor(length/16), 1536)` trailing bytes, then take up to 16 KiB from
the remaining interval. The 80-byte-repeat candidate uses the leading
16 KiB of every exemplar.

The writer uses zstd level 6 for independent records and dictionaries up to
8 KiB, and level 9 for records encoded against larger shared dictionaries.
It reuses zstd’s prepared match tables across independent frames using the
same dictionary.

Each candidate's net saving is the sum of its positive savings over the
independent records, less its own stored size. The first candidate wins
ties between dictionaries of the same scope. Before comparing the best
shared plan with the group plans, the writer also tries level 18 on the
winning shared dictionary itself if it exceeds 8 KiB. It credits any
additional saving once and emits the smaller dictionary frame. A shared
dictionary replaces the group dictionaries only if its net savings are greater. Each
record uses the prefix only if its frame gets smaller. These comparisons use
complete frames. The writer omits eligible record headers during emission. All encoding tags
occupy the same directory space.

If the selected shared dictionary exceeds 8 KiB, the writer can also train
zstd entropy tables on the first 16 KiB of each record, up to 1 MiB of
sample data per window. The formatted dictionary fits within the selected
raw dictionary's length. Its ID is 32768 plus the low 15 bits of the
original dictionary's CRC64-XZ. Tag 3 frames using it carry the same ID.
The writer prices level-15 frames against the independent records and
charges the complete stored dictionary. Tag 4 wins only on a strict net
saving over the selected raw plan. The writer can reuse up to 512 KiB of
measured trained frames and their slot index during final emission.
Training is skipped when the archive's
windows, each charged its prefix limit plus 32 KiB for prepared tables,
would exceed the 2 MiB cache.

When all windows fit the trained-dictionary cache budget and the first
dictionary is nonempty, the writer can compress a later window’s dictionaries
against it at zstd level 19. A window with a majority of packed records uses
independent dictionaries so its first lookup requires at most one donor.
A first window with such a majority also skips preparing a cross-window donor. It selects tag 5 or 6
only when the stored dictionary shrinks. A file using either tag reserves
the first window's slot in the same cache. There is at most one dependency
between dictionaries.

Opening reads the footer and directory. A lookup on a cache hit reads only
the requested extent. A miss reads its dictionary and, if that dictionary
uses tag 5 or 6 and the first dictionary is absent from cache, the file's
first dictionary. Each is at most 88 KiB. The Rust reader bounds decoded
prefix storage at 2 MiB. It sizes its directly mapped cache
from the largest prefix declared in the directory, budgeting at least 32 KiB
per window for four local dictionaries. For a trained dictionary it also
allows 32 KiB for decoder tables. The first lookup uses the decoded
dictionary bytes directly. After a successful read it keeps those bytes.
On a second lookup it prepares the dictionary once, charges the allocation
and checks the prepared size against the dictionary length plus the table
allowance. Each selected frame must identify its declared trained dictionary. The cache holds every window of a
writer-produced archive with up to 36 windows. Longer archives use at most
56 KiB per window. A cache hit reads only the selected extent.

Opening validates the directory schema, layout, CRC, canonical vector
lengths, row widths and tags. The row count follows from the byte-vector
length and fixed stride. A partial row, a nonminimal width or an overflowing
sum of stored lengths is invalid. The final end offset must be the start of
the directory. The Rust reader expands the rows to offsets once on open.
Under a decode or encode-work budget it also uses the canonical typed
decoder to account for the byte vector. Large indexes share one allocation
budget across the vector and the expanded rows. The reader lazily allocates
a zstd decoder and reuses it across point reads. Each frame uses only its
declared prefix. The reader checks the length and checksum of each extent
it restores. The caller supplies
a maximum wire length per lookup.

### Streaming media compression

Kaigi’s video encoder losslessly compresses the plane records of each frame
when Zstandard reduces the transmitted byte count. Bit 7 of the frame flags
advertises this encoding. [Video chunk payload](specs/norito_streaming.md#video-chunk-payload)

At nonzero quantizers, the video encoder can refresh all planes within a
segment when prediction from the previous decoded frame increases texture energy.
Video quantization favors zero at equal error, and luma RDO ranks
coefficients by reconstruction gain per block record. A centered-energy bound
lets the encoder emit the DC delta and end marker directly when every AC
level must quantize to zero. It computes the residual sums and squared sums
for one row of blocks at a time. The forward transform folds the block into four
reflection groups. Within each group it evaluates frequencies in order of quantization weight
and stops when the remaining levels are provably zero. Integer dot products
produce the retained coefficients directly from the source and predictor rows,
with reference-order evaluation at ambiguous binary64 rounding boundaries. On
AArch64, bounded eight-bit dot products can certify four low-magnitude levels
at a time. At Q16, a block whose energy permits only zero or unit AC levels
can use signed-byte projections directly on its source rows. The encoder stops
when the remaining energy cannot support the next frequency. The transform carries the positions of surviving AC levels directly
into the run/level writer. Prediction
reuses the reference pixels when all residual levels quantize to zero.
The bundled entropy recorder counts repeated low-frequency patterns and neutral
zero suffixes by multiplicity. A suffix starts once the occupied coefficients
can no longer affect a neighbor or preceding-level context. The recorder
tabulates singleton context IDs and accounts for a suffix once per tile and
frame class. Unmapped sparse prefixes with the same occupied
AC positions share their context sequence across signs. On a fresh report the
recorder fills singleton zero symbols together and expands runs of DC blocks
with equal significance from contiguous periods of eight tiles. Matching aligned spans in successive reports
reuse both the records and their projected symbols. The encoder writes luma
and chroma run/level records directly into the frame buffer.
Reconstruction sums the contributions of the nonzero coefficients in raster
order. The native audio encoder scores step
sizes against the receiver's reconstructed samples.
[Streaming quantization and rate model](specs/norito_streaming_math_notes.md#encoder-decisions)

## Schema Hash Details

The 16-byte frame hash is the first 16 bytes of
`SHA-256("norito:v1:type-name\0" || NoritoSchema::frame_name())`.
The historical domain separator remains part of V1; the name bytes now come
only from an explicit protocol declaration. Rust source paths and compiler
`type_name` output do not select the active frame identity. Typed readers and
writers memoize each type's digest per thread, keyed by its monomorphized digest
function; the memo returns the same bytes, so declared names must be constant.

`#[derive(NoritoSchema)]` requires `#[norito_schema(name = "protocol.name")]`.
An optional `frame = "protocol.root"` declares a root projection, such as a
borrowed signing view sharing its owned record's frame. Generic constructors
compose their arguments' nominal identities in declared order; they never
substitute a child's root projection. Payload field types do not need identities
unless they participate in a nominal generic argument or are independently framed.
A name must not be reused for different layouts. Moving a Rust owner between
modules leaves its declared identity and encoded bytes unchanged.

The `schema-structural` feature exposes schema-inspection hashes using
`SHA-256("norito:v1:structural-schema\0" || canonical JSON schema)`.
It does not change frame headers or typed decoder selection. The type-name
hash helper likewise serves inspection and source-capture tooling only.

Typed decoders must reject payloads whose header schema hash does not match the
expected type. `ArchiveView::decode` enforces this check; `decode_unchecked`
is reserved for tooling that explicitly opts out of schema validation. Schema
opt-out never disables the payload-derived resource budget.

### Enum slice boundaries

A derived enum with `#[norito(decode_from_slice)]` decodes one payload prefix and
returns the exact consumed byte count, including its discriminant. Named, tuple
and unit variants share the bounded payload decoder; bytes belonging to the
caller remain unread. Nested fields and complete-frame/exact-slice APIs still
reject trailing bytes. The advertised layout, validation hook, field/count
bounds and enclosing allocation budget apply to the prefix operation. This
changes no wire bytes, frame identities or protocol version.

### Fixed JSON object schema metadata

`FastJsonWrite::json_object_field_order()` reports the exact field order for
derived named structs with a value-independent object shape, applying the same
renaming and skipped-field rules as serialization. Conditional omissions and
flattened objects return `None`. Snapshot readers use this metadata without
constructing a default World or serializing its stores; this changes no bytes.

### Retail phone identifier attestation

`IdentifierResolutionReceipt` now encodes three derived-struct fields in
order: `payload`, `attestation`, and
`Option<PhoneRetailCanonicalityAttestationV1>`. The option is part of the
Norito payload even when absent for a non-phone receipt. The phone attestation
encodes its signed `PhoneRetailCanonicalityPayloadV1` followed by the
signature. The payload fixes the field order as exact `NetworkId`, policy ID,
program ID, input ciphertext hash, output ciphertext hash, opened output
hash, canonical phone nullifier, UAID, account ID, issue time, and expiry
time. The signed payload's schema identity is
`iroha_data_model::identifier::PhoneRetailCanonicalityPayloadV1`; the
attestation's is
`iroha_data_model::identifier::PhoneRetailCanonicalityAttestationV1`.

### Sumeragi certified result envelope

A native `CommitCertificate.result_preimage` is exactly `X ‖ body`: a fixed 221-byte
`SccpFinalityHeaderV1` followed by the canonical Norito `ExecutionResultCommitment` body.
The complete preimage is at most 65,536 bytes, so its body is at most 65,315 bytes.
`CertifiedResultV1` is the sole reader of this envelope; a body frame alone is not a
certificate preimage. It checks header/body height, network, committee and rotation bindings,
then callers holding the original block check its height and timestamp. The scope comes from
original signed genesis or independently registered authority, never from the offered header.
AMX tracker state explicitly encodes `result_scope` with no missing-field default.

`SumeragiParameters` includes the mandatory `due_work_max_lag_ms: NonZeroU64`
after `max_clock_drift_ms`. Its JSON field is required. Programmatic genesis defaults
use 60,000 ms; committed validation checks the exact `2 × drift + 4 × cadence`
minimum with checked arithmetic. `SumeragiParameter::DueWorkMaxLagMs` is the
current typed setter, and signed native genesis explicitly includes all eight
settable Sumeragi parameters. Retired seven-parameter genesis layouts are rejected.

`AmxDebitApprovalV1` canonically binds Global network, participant network and
instance, dataspace, complete transaction digest and exact debited asset bucket.
Its direct `CanPrepareAmx` permission payload is the single JSON object
`{ "approval": <AmxDebitApprovalV1> }`. `AmxDebitApprovalProofV1` contains one
complete `WorldStateSnapshotV1` followed by the relay's direct `Permissions` row.
The borrowed proof encoder uses the same nominal/frame identity and byte layout.
Neither decoded object grants debit authority; verification requires independently
selected private finality and execution rechecks the current direct grant.

The certificate result is raw `SHA-256(RESULT_TAG ‖ X ‖ D_body)`, where
`D_body = H_iroha(RESULT_BODY_TAG ‖ body)`. Raw `R` remains `Hash32`; marker-setting Iroha
hash conversions are prohibited. See `specs/sumeragi.md` §4.1.1 and `specs/sccp.md` §3.6–3.7.
Lane results retain their separate lane contract. This first-release envelope has no fallback
decoder or parallel body-only result hash.

### Sumeragi execution-result schedule projection

The sole `iroha_data_model::sumeragi_finality::ExecutionResultCommitment` frame
contains `height`, `execution`, `schedule`, `beacon`, and `native_lanes` in that
order. Its schedule contains `height`, the complete `current` epoch context,
the optional complete `boundary` (including its next context and frozen
preparation), then `next` and `after_next`. Each successor is either
`Ready { height, params }` (tag 0), or
`PendingBoundary { height, boundary_height, predecessor_context_id, params }`
(tag 1). A ready successor derives its epoch from `boundary.next` when a
boundary exists, otherwise from `current`; no duplicate epoch bytes occur in
the successor slots. The encoder rejects an owned successor whose epoch differs
from that exact source before writing the frame. The decoder reconstructs the
complete owned graph, charging every additional roster, public-key and proof
allocation to the inherited decode budget, and the result reader validates the
complete graph. The result's `IntoSchema` projection describes these exact wire
fields. The 64 KiB result-preimage/shared-witness limit is unchanged, including
31-member boundaries with frozen preparations. The standalone `ScheduleOutcome`
codec still represents its full owned graph; it is not the result frame's
schedule codec. There is no decoder for the repeated-successor result layout.

## Finite count-first source traversal

`core::encoded_payload_len_bounded` and `encoded_frame_len_bounded` share a finite
byte allowance across nested count writers. Real leaf and framing writes consume
that allowance once; incorporating an already measured child neither repeats its
traversal nor charges it twice. An exceeded allowance stays rejected even if the
serializer ignores the write error. The framed helper includes the canonical
header and alignment padding. Arbitrary work before a serializer emits bytes
remains subject to the caller's source-specific work checks. Wire layouts and
canonical comparisons are unchanged.

### Complete callable schema body

`ivm_abi::call::CallSchemaV1` has one CS1 body: magic `43533100`, a fixed
little-endian `u64` count, then complete preorder nodes. The Norito header
advertises the layout flags used by child strings, string vectors and the
length-prefixed complete error descriptor; the decoder does not guess flags.
Node tags are Struct=0, Tuple=1, Option=2, Result=3, List=4, Leaf=5, Unit=6,
Error=7, StateCursor=8, StateRoot=9, Pointer=10 and SecretNumeric=11. Struct
payloads are canonical String followed by Vec<String> in declaration order;
Tuple uses `u32`, List uses `u8`, Leaf/StateCursor use one-byte public kind
ordinals 0..13, and Pointer/SecretNumeric use `u16`. Zero-field nodes have no
payload. Inline children retain all nominal identities, roles and constraints.

The borrowed writer does not construct a second encoded graph. The decoder
charges the original sequence/cumulative-element budget and the actual node
Vec layout before reserving it, charges capacity excess, and uses the original
canonical String, Vec<String> and error decoders with their active allocation,
UTF-8, field and nesting limits. It validates the complete bounded forest before
publication. Native allocator refusal remains distinct from malformed wire.
Generic per-node enum wrappers and the previous vector body are retired; no
alternate decoder remains. This changes the authenticated V1 semantic ABI hash,
so all native artifact captures and generated ABI hash material must be produced
from the changed compiler before their mandatory consumers pass.


The JSON parser's `parse_string_with_buffer`, `parse_array_with` and typed
map/sequence callbacks share ordinary parsing, framing and logical-quota kernels.
A caller can admit an exact original-pool destination before copying without
replacing a resource refusal with syntax. `validate_canonical_json_with_buffer`
uses those same string/container/number kernels and checked scalar writers to
compare emitted bytes with the original input. Its bounded iterative visitor
state retains only the previous object key; caller-owned string scratch replaces
an owned Value tree or rewritten document. Duplicate or descending object keys,
alternate number/string spellings, whitespace and trailing bytes are rejected.
The decoder context and original refusal observer are never reset.

The data model's `CustomParameters` has one sorted contiguous representation;
keys are derived from each stored value's identity. Its canonical map field
layout rejects duplicate, descending or mismatched key/value identities. Ordinary
codecs construct authoring values. Direct JSON admission funds entry/identifier
backing and preserves each Json leaf's original text/control charge through all
shared clones. Immutable State publication must check the original pool and bind
the exact predecessor; these collection APIs alone do not fund enclosing State,
source bytes, other projection validation scratch or retained retry state.
Actual schema and SDK artifacts must be regenerated when the first-release
nominal collection identity is adopted. No alternate legacy map decoder exists.


### Private pool public context cut

The complete World hash list exposes unrelated row identities and permits dictionary
recovery of low-entropy values. Its current context route requires all-ledger read
authority; selected-dataspace permissions are insufficient. This wire format is not
a privacy-preserving scoped context or complete-State recovery proof.

The sole canonical public private-settlement table records are Model-owned
`nexus::{PrivateSettlementPoolKeyV1, PrivateSettlementNullifierKeyV1,
PrivateSettlementOutputKeyV1, PrivateSettlementPoolGovernanceRevisionV1,
PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolStateV1}`.
Their nominal schema roots use `iroha_data_model::nexus::<Type>`. The first-release
move preserves each ordered field list, removes the Core definitions and retired
nominal identities, and changes the affected native World schema commitment.
Snapshot map keys use one exact uppercase canonical Norito frame; alternate case,
trailing data and another nominal owner are rejected. Core retains native pool
frontier mathematics and governance transitions through internal extension traits.

`PrivateSettlementPoolCutProofV1` encodes `(world, governance, pool)` in that order.
`PrivateSettlementPoolCutProofRefV1` borrows these exact originals and has the same
nominal frame. Its finite complete-World bound remains 32 MiB; publication retains
the original World allocation owner and separate request/output charges. Only
independent finality plus the caller-selected network, native schema, pool key and
Global height at least two can construct `VerifiedPrivateSettlementPoolCutV1`.
The opaque token authenticates historical public rows and exact nullifier/output
absence. It grants no current reservation, restricted policy opening, committee
assignment, note ownership, proof-generation capability or complete-State recovery.

`PrivateSettlementContextRequestV1` is the bounded ordered unique `pools` vector
(1..255 entries, canonical frame at most 64 KiB). The sole current-cut endpoint
returns `PrivateSettlementContextsProofV1 { contexts }`. Each ordered member is
`PrivateSettlementContextProofV1 { pool, lanes, committee_keys }`; the latter four
entries are `PrivateSettlementCommitteeKeyProofV1 { index, record }`. Borrowed
writers share their owned nominal schemas and retain the original World values.
All members must reconstruct the same independently certified World and exact
native-lane cell. The entire batch, including repeated preimages, remains within
the existing 32 MiB complete-World cap. Decode grants no verified context.

`PrivateSettlementProofIntentV1 { version, bundle_id, public_fee_intent, material }`
contains the existing bundle-ID projection before any proof, ciphertext, delta or
availability digest exists. It cannot be used as a Register/Finalize manifest.
The consuming native finalizer joins produced artifacts before constructing the
provisional manifest; availability certification then uses the existing phase.
The original bundle-ID/proof-binding domains and projected field order stay with
their existing owner.

The SDK's private context and prepared artifact files are canonical closed
payloads encrypted with caller-held AEAD keys and distinct context/prepared AAD
purposes binding request, round and ordinal. One all-leg context file is durable
before wallet reservation; every prepared artifact binds its exact digest. The
codec has no plaintext witness, note secret or membership-path field. Workflow
journals retain only bounded public digests and references; local decoded files
must be independently reverified before they can yield a settlement receipt.
