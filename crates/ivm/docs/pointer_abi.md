# Pointer‑ABI Types (IDs and Policies)

The table lists pointer types for the ordinary, runtime lifecycle and AXT pair ABI V1
[host profiles](../../../specs/runtime/ivm_host_profiles.md). The restricted
generic carrier profile admits only `NoritoBytes` (0x0009). Unlisted IDs,
including 0x000C, are invalid.

- Validation and policy mapping are centralized in `ivm::pointer_abi`.
- Unknown/forbidden types under a policy are rejected during TLV validation.

<!-- BEGIN GENERATED POINTER TYPES -->
| ID | Name | ABI v1 |
|---|---|---|
| 0x0001 | AccountId | OK |
| 0x0002 | AssetDefinitionId | OK |
| 0x0003 | Name | OK |
| 0x0004 | Json | OK |
| 0x0005 | NftId | OK |
| 0x0006 | Blob | OK |
| 0x0007 | AssetId | OK |
| 0x0008 | DomainId | OK |
| 0x0009 | NoritoBytes | OK |
| 0x000A | DataSpaceId | OK |
| 0x000B | AxtDescriptor | OK |
| 0x000D | ProofBlob | OK |
| 0x000E | SoracloudRequest | OK |
| 0x000F | SoracloudResponse | OK |
| 0x0010 | Quantity | OK |
| 0x0011 | Int | OK |
| 0x0012 | Decimal | OK |
| 0x0013 | AxtAnchoredSpendV1 | OK |
<!-- END GENERATED POINTER TYPES -->

Notes
- ABI v1 now includes the Soracloud and AXT pointer types shown above; further additions require a deliberate ABI surface change rather than an in-place runtime upgrade.
- TLV structure is enforced regardless of policy; type IDs gate which categories are accepted for host syscalls.
- AXT uses `DataSpaceId`, `AxtDescriptor` and `ProofBlob`. For one signed spend
  (`0xB5`), Kotodama's `AxtAnchoredSpendV1::parse(bytes)` takes a complete
  type `0x0013` TLV containing the canonical Norito spend. A handle is a field
  of that value and has no standalone TLV type or reusable-handle syscall.
- On `iroha.ivm.axt_pair.v1`, `0xB6` takes a `Blob` (`0x0006`) whose payload
  is the canonical Norito `AxtAnchoredSpendPairV1` frame directly. There is no
  inner TLV or new pointer ID. Core checks the finalized receipt, exact transfer
  occurrence, proof and current caller and issuer permissions for every spend
  before publishing any use.
- `SoracloudRequest` and `SoracloudResponse` carry Norito envelopes for the Soracloud runtime host ABI. They are only meaningful on the dedicated Soracloud syscall block and remain part of ABI v1.
- `Int`, `Decimal`, and `Quantity` are distinct canonical numeric pointer
  domains. `Quantity` is the nonnegative nominal ledger domain used for source
  `quantity` values; hosts reject cross-typed pointers rather than aliasing
  numeric domains.
