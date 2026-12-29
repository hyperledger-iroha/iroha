# IVM Bytecode Header


Magic
- 4 bytes: ASCII `IVM\0` at offset 0.

## Layout

All [host profiles](runtime/ivm_host_profiles.md) share this header.

<!-- BEGIN GENERATED HEADER LAYOUT -->
Every ABI V1 host profile uses a 48-byte header. Byte ranges exclude the end offset.

| Bytes | Field | Encoding |
|---|---|---|
| 0..4 | Magic | `IVM\0` |
| 4 | `version_major` | `u8` |
| 5 | `version_minor` | `u8` |
| 6 | `mode` | `u8` feature bits |
| 7..15 | `max_cycles` | Little-endian `u64` ZK trace bound |
| 15 | `abi_version` | `u8` |
| 16..48 | `abi_hash` | Iroha Hash v1 of the canonical host profile descriptor |
<!-- END GENERATED HEADER LAYOUT -->

Mode bits
- `ZK = 0x01` is the only defined bit.

Fields (meaning)
- `abi_version`: syscall table and pointer‑ABI schema version.
- `abi_hash`: authenticated Iroha Hash v1 commitment (Blake2b-256 with the
  final byte's least-significant bit set to 1) to the exact canonical ABI
  host descriptor selected by `abi_version` and the execution root's exact host
  profile; admission validates it before prefix or instruction decoding.
- `mode` enables privacy tags, private-memory tracking and trace padding when `ZK` is set.
- `max_cycles` bounds the ZK trace. A ZK program traps `ExceededMaxCycles` when its executed
  cycles reach it and pads a successful trace to exactly this length (one gas per padded cycle).
  It is nonzero exactly when `mode` has the `ZK` bit; a header without `ZK` must carry `0`. Gas is
  the execution budget. The caller supplies it and nested invocations draw from
  the parent's remaining gas. No header field converts into gas.

Notes
- [Program metadata](../crates/ivm_abi/src/metadata.rs) defines the fixed
  layout and endianness. Readers must reject unsupported versions.
- Hardware acceleration (SIMD/Metal/CUDA) is enabled by default when compiled and available. The runtime reads `AccelerationConfig` values from `iroha_config`: `enable_simd` forces scalar fallbacks when false, while `enable_metal` and `enable_cuda` gate their respective backends even when compiled in. These toggles are applied through `ivm::set_acceleration_config` before VM creation, and backend status only reports parity as OK after policy, hardware detection, and golden self-tests all pass.
- Mobile SDKs (Android/Swift) surface the same policy. `IrohaSwift.AccelerationSettings`
  calls `connect_norito_acceleration_config_set_v1` with the complete current record
  and its exact length; config/state readback uses `connect_norito_acceleration_config_get_v1`
  and `connect_norito_acceleration_state_get_v1`. Size-less exports are retired.
- Operator opt-outs and finite process ceilings come from `[accel]` and
  `[accel.resource_limits]` file configuration. Runtime environment variables do
  not select acceleration policy. Unsupported or unqualified devices use the
  deterministic CPU path; policy acceptance does not establish device qualification.

Durable state helpers and ABI surface
- The V1 ABI hash covers the durable State helper syscalls, canonical JSON/SCHEMA operations, and generic `POINTER_TO_NORITO`/`POINTER_FROM_NORITO` transport. Kotodama `int` uses canonical signed-512 `IntValueV1` frames.
- `POINTER_FROM_NORITO` checks the entire unsigned selector in `r11`. Zero accepts any registered inner type. Otherwise it must equal a registered type ID. A null input returns null only for zero or a nullable type. The exact numeric types `Int`, `Decimal` and `Quantity` reject null. An invalid selector traps with `NoritoInvalid`, including on null input.
- CoreHost wires STATE_{GET,SET,DEL} to WSV-backed durable smart-contract state; dev/test hosts may use overlays or local persistence but must preserve the same observable behavior.

Validation
- The fixed header `abi_hash` must equal the canonical 32-byte hash of the
  selected host descriptor. Each policy uses `abi_version = 1` and its own exact hash.
  Admission validates that hash against the execution root's selected policy
  before decoding `CNTR`, any other prefix section, or the instruction stream.
- For deployable artifacts, the required `CNTR` section carries the same ABI
  hash. Admission requires the header's `abi_version`/`abi_hash` and the
  embedded `CNTR.abi_hash` to resolve to the same runtime descriptor, so both
  the fixed header and `CNTR` bind the artifact to the ABI. The on-chain manifest
  must match too. The runtime lifecycle and paired AXT host profiles require deployable
  `CNTR` metadata. Generic programs and local test harnesses cannot claim either profile.
- Every first-release execution profile requires `version_major = 1` and
  `version_minor = 1`. Header `1.0` is rejected before section decoding. Generic
  programs and explicit local test harnesses share this header; CNTR presence and
  the test loader capability determine their admission profile.
- Deployable contract artifacts must embed a `CNTR` section immediately after
  the fixed header and are rejected if that section is missing or inconsistent
  with the executable stream. Embedded `DBG1` metadata is forbidden for
  deployable contracts; source maps and debug data belong in hash-keyed
  sidecars. The generic metadata parser may still locate a structurally valid
  `DBG1` section for low-level tooling.
- If a `LTLB` literal table is present after the fixed header, or after the
  required `CNTR` section in a deployable artifact,
  its post-table padding must be canonical for the section offset: at most three
  zero bytes, exactly the alignment length implied by the literal header,
  entries, and data.
- `LTLB` contains a 16-byte header (`"LTLB"`, `count: u32`, `post_pad: u32`,
  `data_len: u32`), followed by `count` little-endian `u64` descriptors, the
  packed literal data, and canonical zero padding. A descriptor's high byte is
  its kind (`0` = pointer TLV, `1` = signed `i64`) and its low 56 bits are an
  offset relative to the `LTLB` marker. ABI v1 permits at most 65,536 entries.
  Descriptor targets must begin at the first data byte, be strictly increasing,
  and partition the complete data range without gaps or aliases. Pointer entries
  must be one exact, checksum-valid ABI-v1 TLV; scalar entries must be exactly
  eight little-endian bytes. The loader rejects unknown kinds, malformed
  payloads, out-of-range indices, and `LDLIT`/`LDI64` kind confusion before
  execution. Pointer provenance accepts only exact validated pointer-entry
  starts; scalar values, instruction bytes, headers, and interior addresses are
  never pointer objects.
- All programs reject any mode bit other than `ZK`.
- `max_cycles` must be nonzero exactly when `ZK` is set. The committed
  `ivm_max_cycles_upper_bound` limits the trace length.
- Supported `abi_version` values: first release accepts only `1` (V1); other values are rejected at admission.

### Policy (generated)
The following policy summary is generated from the implementation and should not be edited manually.

<!-- BEGIN GENERATED HEADER POLICY -->
| Field | ABI V1 |
|---|---|
| version_major | 1 |
| version_minor | 1 |
| mode (known bits) | ZK=0x01 |
| max_cycles | Nonzero with ZK, zero otherwise. The caller supplies gas. |
| abi_version | 1 |
<!-- END GENERATED HEADER POLICY -->

### ABI Hashes (generated)
The following table is generated from the implementation and lists canonical `abi_hash` values for supported policies.

The hash binds indexed-literal opcode/kind/layout semantics, the sorted allowed
syscall numbers, their canonical argument and return signatures, each syscall's
conservative host-access class, the sorted allowed pointer-ABI type IDs, exact
numeric domains/rules/JSON grammars/fault ordering, and typed durable-state
schema identities, enum tags, layouts, pointer mappings, traversal rules, and
caps. It also binds the Generic-program discriminator, reserved transaction
metadata, exact contract-bound syscall denylist, and rejection phase. Gas
prices are deliberately excluded; `ivm::gas::schedule_hash()` commits
to the canonical gas schedule, including every staged-metering phase name and
tag, separately. The descriptor-format revision does not introduce ABI v2:
first-release artifacts still declare `abi_version = 1` and stale hashes fail
closed.

<!-- BEGIN GENERATED ABI HASHES -->
| Policy | abi_hash (hex) |
|---|---|
| ABI v1 | 53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5 |
| iroha.ivm.runtime_lifecycle.v1 | cc25d2003769746ef7968ac4456a8953cc65473077be378b08daf45d97fd696d |
| iroha.ivm.generic_carrier.v1 | 1f351d6530e7ae18c79f000a677539d081b365d9d733122b1283f89f657f8f47 |
| iroha.ivm.axt_pair.v1 | b56d20345a4d84a7c61a383dd2f9bdf0844b764264a617a8bdbf5d211db239f1 |
<!-- END GENERATED ABI HASHES -->

- ABI V1 fixes the instruction and pointer encodings for every policy. Its
  `LDLIT`, `LDI64`, `JAL`, `JMP`, and
  `JALS` extensions are unconditional rather than feature-gated. A future
  post-release encoding break requires an explicit protocol/ABI upgrade; it
  must not silently reinterpret ABI-v1 opcode space.
- Syscall ranges are stable; unknown for the active `abi_version` yields `E_SCALL_UNKNOWN`.
- Gas schedules are committed independently by `ivm::gas::schedule_hash_for_policy()` and
  require golden vectors on change.

Inspecting artifacts
- Use `ivm_tool inspect <file.to>` for a stable view of header fields.
- For development, examples/ include a small Makefile target `examples-inspect` that runs inspect over built artifacts.

Example (Rust): minimal magic + size check

```rust
use std::fs::File;
use std::io::{Read};

fn is_ivm_artifact(path: &std::path::Path) -> std::io::Result<bool> {
    let mut f = File::open(path)?;
    let mut magic = [0u8; 4];
    if f.read(&mut magic)? != 4 { return Ok(false); }
    if &magic != b"IVM\0" { return Ok(false); }
    let meta = std::fs::metadata(path)?;
    Ok(meta.len() >= 64)
}
```

Note: The exact header layout beyond the magic is versioned and implementation‑defined; prefer `ivm_tool inspect` for stable field names and values.
