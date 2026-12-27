# Pointer-ABI V1 envelopes

The [pointer type](pointer_abi.md) determines how the receiving syscall
interprets the payload. Every type uses the same envelope.

| Field | Encoding |
| --- | --- |
| Type ID | Two bytes, big-endian |
| Version | One byte, `0x01` |
| Payload length | Four bytes, big-endian, counting only payload bytes |
| Payload | Exactly the declared number of bytes |
| Digest | The 32 bytes of `iroha_crypto::Hash::new(payload)` |

## Building an envelope

For a raw `Blob` containing `cursor`, the bytes before the digest are
`00 06 01 00 00 00 06 63 75 72 73 6f 72`. The helper appends the digest.

```rust
use ivm::{PointerType, pointer_abi::encode_tlv, validate_tlv_bytes};

let blob = encode_tlv(PointerType::Blob, b"cursor").unwrap();
let tlv = validate_tlv_bytes(&blob).unwrap();
assert_eq!(tlv.type_id, PointerType::Blob);
assert_eq!(tlv.payload, b"cursor");
```

A typed `Name` for the same text carries a complete canonical Norito frame.
Its length and digest cover the frame, including the Norito header.

```rust
use iroha_model_base::name::Name;
use ivm::{PointerType, pointer_abi::encode_tlv};
use ivm_abi::codec::encode_canonical_norito;

let name: Name = "cursor".parse().unwrap();
let payload = encode_canonical_norito(&name).unwrap();
let envelope = encode_tlv(PointerType::Name, &payload).unwrap();
assert_eq!(envelope.len(), 7 + payload.len() + 32);
```

Core also decodes `AccountId`, `AssetDefinitionId`, `AssetId`, `DomainId`,
`NftId` and `Json` from canonical typed frames. Parse textual identifiers
into their model types before encoding. For numeric pointers, use
[`encode_int`, `encode_decimal` or `encode_quantity`](../../ivm_abi/src/numeric_tlv.rs)
to produce the complete envelope.

## Checking a pointer

[`validate_tlv_bytes`](../../ivm_abi/src/pointer_abi.rs) checks the envelope's
exact length, version, digest and known type ID. A malformed envelope traps
with `VmTrap::NoritoInvalid`. The receiving syscall checks the expected type
and decodes its payload separately.

[`IVM::validate_tlv`](../src/ivm.rs) checks public memory and the active
profile's pointer policy. The complete envelope must lie in INPUT, in the
allocated portion of HEAP, or at the exact start of a loader-validated
literal in read-only code. Stack, OUTPUT and unused heap capacity are invalid.
Use `IVM::validate_input_tlv` when the caller requires INPUT specifically.
The lower-level [`Memory::validate_tlv`](../src/pointer_abi.rs) is also
INPUT-only.
