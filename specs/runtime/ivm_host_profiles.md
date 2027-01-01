# First-release IVM host profiles

All installed profiles use [header 1.1](../ivm_header.md), the [same 58 opcodes](../../crates/ivm/docs/opcodes.md),
32 registers and one 24-bit `SCALL`. Each profile binds its gas schedule.
The caller supplies gas.
Only ZK mode declares a nonzero trace length. The committed pipeline policy
bounds that length. Host acceleration has no effect on the result or charge.

`Compiler::new()`, ordinary artifact verification and `IVM::load_program` use
`iroha.ivm.c10.v1`. The compiler puts the exact descriptor hash in the header
and in the contract interface. Admission checks both before executing code.
A manifest binds that same ABI hash and the hash of the whole artifact.
Recompile source and sign a new manifest when changing the ABI.

## Host selection

The [profile registry](../../crates/ivm_abi/src/profile.rs) maps each named policy
to its descriptor. Each host requires the corresponding committed selection.
The lifecycle and AXT pair hosts require a deployable contract with a `CNTR`
interface. The generic carrier host accepts only raw
programs without `CNTR` or `DBG1`. Kotodama test harnesses use the ordinary
host. A declared hash alone grants no permission.
A nested call requires the same policy at both ends. A prepared cache entry for
a different policy cannot satisfy a request, even on an identical code hash.

A network may retain contracts admitted by a retired release. Their headers carry one of
the exact stamps in [`retired_host_profile`](../../crates/iroha_core/src/runtime/retired_host_profile.rs),
for which no policy exists, so every execution path refuses them. The stored bytes, manifest,
binding and state stay readable. The owner of a bound contract may replace it in place with
`ActivateContractInstance`. The replacement passes ordinary admission in full. The retired
program is only identified by its stamp, and is never compared, verified or run.

Manifest registration and instance activation recheck the current ZK trace
ceiling even if an earlier block accepted the upload. Nested calls and deployed
views check the ceiling and backend availability on every invocation, including
when the code is already cached.

The governed `iroha.runtime.ivm_c10.v1` service supplies separate registration,
storage, event and certified result definitions. It shares the ordinary host
and instruction set. The registered manifest and committed selection determine
the applicable signing and result types. A node never infers that selection from
an instruction stream or retries a rejection under a different layout.
Closing registration preserves the signed manifest and its captured binding.
New registrations and activations under this service require the selected
implementation and must satisfy the restrictions in effect at execution height.
This includes both direct trigger registration and callbacks installed by a
manifest. Both trigger families use the same ABI V1 program checks. In a
transaction that mixes them, the failing registration instruction determines
how its admission error is reported.

At block start Core checks committed output capacity against the selected
terminal layouts at maximum permitted trigger growth. C10 terminal capacity
remains necessary while a registered C10 contract or trigger can execute,
including after closure. An unsupported node stops before publishing the
block. This check leaves the governed outcome and the committed limits intact.

## Paired AXT spending

`iroha.ivm.axt_pair.v1` requires [separate activation after keyed AXT source
receipts](../live_runtime_upgrades.md#51-complete-state-selected-by-history).
Use `koto build --host-profile iroha.ivm.axt_pair.v1` or set Kotodama's
`CompilerOptions.host_policy` to `SyscallPolicy::AbiV1AxtPair`
for a contract that stages [two signed spends](../amx.md#remote-spend-availability)
with one shared proof. The header, `CNTR` and manifest must all bind the
pair profile's ABI hash.

The [descriptor](../../crates/ivm_abi/src/syscalls/axt_pair.rs) adds one
contract-only operation to the ordinary surface. `0xB6 AXT_STAGE_ANCHORED_PAIR`
reads a single `Blob` in `r10`. Its [gas schedule](../../crates/ivm/src/gas.rs)
charges the full argument record and materialization. For a prepared root with
one `bytes` argument, the interpreter reuses the validation of the freshly
installed Blob before any guest instruction runs. It charges the fixed pointer
cost for checking ownership, address, length, privacy and ABI policy. Captured
tables, nested calls and results still pay for full validation. Staging checks
the Blob again and charges 16 plus one per pair payload byte. Core checks output
capacity for both expanded spends before staging. It charges retained output
and binds the first caller only after both records pass. A refused pair leaves
the earlier spends and their charges intact. Exceeding the output limit still
blocks export. Existing profiles reject `0xB6`.

The [issuing steps](../amx.md#issuing-spends) write the argument for either
profile: one spend for `axt::stage_anchored_spend`, two for this operation.

## Oracle candidate gas

The ABI V1 Oracle candidate remains unavailable for selection. Its separate
`ivm::gas::schedule_hash_for_policy` binds the
[native prices](../../crates/ivm/src/gas/native.rs) used by Core, including
rates for charges smaller than the maximum reservation. Each of the 51
`NativeInstruction` rows (formula 18) appends the maximum native price as
a little-endian u64 and one document flag byte. Flag 0 ends the row. Flag 1
adds the argument register and gas per payload byte as two little-endian
u64s. A missing or extraneous native price prevents schedule construction.
Installed schedules retain their published encodings.

The candidate hashes the following bytes in order using Iroha `Hash::new`.

1. The ASCII domain `iroha.ivm.oracle-metering.v1` followed by one zero byte.
2. The 32-byte hash of the extended tariff descriptor above.
3. The 32-byte [prepared pricing hash](../../crates/ivm/src/gas/prepared.rs)
   rooted in the installed schedule. It commits the argument decoder, value
   utilities, numeric widths and the other named prepared-call inputs.
4. The extra [policy inputs](../../crates/ivm/src/gas.rs) in declaration
   order. Encode each ASCII name, one zero byte and a little-endian u64.
   The JSON construction and typed getter bases determine measured charges.
   The host TLV envelope size enters the pointer and input publication
   quotes. The JSON node, schema and literal limits and the Oracle reading
   word count are additional admission and memory bounds. The final two
   inputs bind the execution summary base (128) and rate per event (2).
   Its serialized payload uses the common byte rate.

Nested calls use the common schema base for argument and return capture,
materialization and each visited node. The completed table uses the call
word charge. Heap copies and pointer envelopes use the common byte rate.
These prices agree with the [nested call model](../../formal/lean/Kotodama/CallBudget.lean).
The [observer model](../../formal/lean/Kotodama/ObserverBudget.lean) assumes
the six event counts and encoded summary size are stable through publication.
Installed profiles retain their original schedule identity and charges.

The getter tests compare the quoted and measured Option allowance with
the prepared pricing input and the ABI layout. Utility tests check the
private schema limit and output envelope against the prepared bounds.
State-dependent pricing still requires the committed policy snapshot,
including confidential rates and public input descriptors.

This identity does not establish a per-call bound. The compiler's gas
analysis supports non-ZK C10 ABI V1 and C10 runtime lifecycle images.

The VM debits the reservation before dispatch. A flat-price document adds
64 gas per payload byte to the reservation and refunds all of it on success.
An absent optional document adds zero. A metadata write reserves 64 plus
the encoded payload length and charges 64 plus the stored JSON byte length.
Enabling a trigger charges 68 of 69 reserved units. Disabling it charges 69.
NFT minting reserves 380 and charges 200 plus 180 only when a transfer is
queued.

The candidate also binds the actual minimum for 29 Core operations that
reserve all available gas. The following groups refer to the
[Oracle overrides](../../crates/ivm/src/host.rs), after any descriptor checks.

| Minimum | Operations |
| --- | --- |
| 1 | Three asset controls, four account recovery calls, four AXT operations, public input, ZK roots and tally, instruction execution, bulk NFT creation, setting execution depth, value encoding, blob concatenation, UTF-8 validation, value formatting and both state value codecs |
| 16 | Batch application, lock opening and nested calls |
| 32 | Contract event emission |
| 4096 | Subscription billing and usage |

In the installed C10 and lifecycle definitions, Core accepts any positive
remaining gas for the first 17 operations in the one-gas row, through
setting execution depth. The registry lists 16 for public input, ZK roots,
tally, instruction execution, bulk NFT creation and setting depth. It lists
4,096 for the other eleven. For a registry minimum `m`, preparation in that
arm admits a smaller reserve exactly when `0 < remaining < m`. A successful
reservation says nothing about the later measured charge or final outcome.
The Oracle definition records one for all 17.

The Oracle definition checks the nested-call minimum after validating the
public descriptors. A depth or authorization refusal already costs 16.
The installed call rule accepts a nonempty reserve, so a refusal with
1–15 units can exceed it and cause a local deferral. Correcting that
rule on a running root requires a governed change.

Eleven further preflights have fixed or byte-linear prices. Batch begin
and end cost 16 each. An epoch seed lookup costs 24 on a miss and 56 on
a hit. AXT begin and the seven SoraCloud requests cost 16 plus one per
input payload byte. Core rejects a valid SoraCloud request with a metered
`NotImplemented` error. Malformed requests can trap during validation.

The three asset controls and account recovery calls charge 128. Finalizing
recovery adds 32768 for the bounded Kaigi read. Batch application costs 180
per transfer and lock opening costs 128 plus the full custody-account TLV
length. These nine native queues preflight their price. A shortfall after
reservation consumes the reserve and traps before queueing.
For installed C10 and lifecycle policies the batch keeps its conservative
reservation of 397312 plus 64 times the payload length. This covers 180 per
entry even at the weak lower bound of three encoded bytes per entry.
The generic carrier disallows batch application.

[NativeGas.lean](../../formal/lean/Kotodama/NativeGas.lean) proves that the
peak reservation is necessary and sufficient for a sequence of successful
native price rows, with exact net charge after refunds. It separately checks
reserve thresholds, the nine native preflights, initial debit failure, metered preparation errors,
metered and unmetered traps, and suppression of pending effects under an
atomic publication rule. Run `lake build Kotodama` and
`lake env leanchecker Kotodama.NativeGas` in `formal/lean`.

The model starts after each SCALL opcode debit. It assumes correct dispatch,
prices, error classification, no independent VM debit in these handlers,
a valid u64 budget and canonical JSON no larger than its u32-length payload.
Dynamic preflights assume the minimum was met and the other host checks pass.
For operations outside these nine queues the threshold theorem covers only
the initial reserve decision. It does not bound subsequent dynamic work.
The [Core fixtures](../../crates/iroha_core/src/smartcontracts/ivm/host/oracle_gas_tests.rs)
exercise these assumptions by comparing quoted and re-metered queued costs
with VM balance changes. Run `cargo test --locked -p iroha_core --lib oracle_gas_tests::`.
These comparisons are finite. The proof does not establish Rust refinement,
atomic ledger publication, fee settlement, or a bound for a complete compiled
program. The [prepared-call checker](../kotodama_verification.md#71-prepared-call-execution-gas)
has a separate scope.
