# First-release IVM host profiles

All artifacts use [header 1.1](../ivm_header.md), the [same 58 opcodes](../../crates/ivm/docs/opcodes.md),
32 registers, one 24-bit `SCALL` and one gas schedule. The caller supplies gas.
Only ZK mode declares a nonzero trace length. The committed pipeline policy
bounds that length. Host acceleration has no effect on the result or charge.

`Compiler::new()`, ordinary artifact verification and `IVM::load_program` use
`iroha.ivm.c10.v1`. The compiler puts the exact descriptor hash in the header
and in the contract interface. Admission checks both before executing code.
A manifest binds that same ABI hash and the hash of the whole artifact.
Recompile source and sign a new manifest when changing the ABI.

## Host selection

The [profile registry](../../crates/ivm_abi/src/profile.rs) maps each named policy
to its descriptor. Runtime lifecycle and generic carrier operations require
the corresponding committed selection. The lifecycle host requires a deployable
contract with a `CNTR` interface. The generic carrier host accepts only raw
programs without `CNTR` or `DBG1`. Kotodama test harnesses use the ordinary
host. A declared hash alone grants no permission.
A nested call requires the same policy at both ends. A prepared cache entry for
a different policy cannot satisfy a request, even on an identical code hash.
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
