# Checking comments and documentation against the implementation

The review covered non-vendored Markdown and searched source comments and
configuration for stale paths, commands, identifiers and protocol terminology.
The implementation checks focused on the areas below. Link checks, source
searches and Cargo metadata cannot establish the meaning of every comment,
the behavior of a deployed service or the validity of a historical receipt.

## Where to verify a claim

| Claim | Implementation and checks |
| --- | --- |
| Cargo package, target or feature | Use `cargo metadata --locked --no-deps --format-version 1`. Check target `required-features`, feature dependencies and the owning crate's grouped test harness. |
| Consensus and integration tests | [Sumeragi](../crates/iroha_sumeragi/src/lib.rs), [specification tests](../crates/iroha_sumeragi/tests/spec.rs) and [network test registration](../integration_tests/Cargo.toml). Unit and simulator coverage alone cannot qualify a multi-peer deployment. |
| IVM calls and pointer types | Compare [syscall definitions](../crates/ivm_abi/src/syscalls.rs), [pointer IDs](../crates/ivm_abi/src/pointer_abi.rs) and [AXT types](../crates/ivm_abi/src/axt.rs) with the [Core host](../crates/iroha_core/src/smartcontracts/ivm/host.rs). |
| Serialization and client requests | Check the [Norito layout](../norito.md), the route's [request extractor and response negotiation](../crates/iroha_torii/src/utils.rs) and the [SDK client references](../specs/torii/norito_rpc.md#11-client-support-matrix). |
| SoraFS commands | Compare each subcommand with its parser and the [fixture inputs](../fixtures/sorafs_manifest/replication_order/README.md). The [quickstart](../specs/sorafs/developer/overview.md) separates local packaging from signed submission. |
| Settlement | The [quote engine](../crates/iroha_core/src/settlement/mod.rs) computes quotes and classifies a supplied buffer. A quote receipt alone cannot establish payment. |

## Checks for examples and generated references

- [Syscall signatures](../crates/ivm/docs/syscalls.md#reading-the-generated-abi-table)
  use `&Name` for parameter names and contract aliases. A contract address
  uses `&NoritoBytes(ContractAddress)`. The [specification](../crates/ivm/spec/syscalls.toml)
  records the two immutable ABI V1 descriptor strings separately so callers
  and tooling can use the typed arguments without changing the ABI hash.
- In [conditional transfer](../crates/ivm/examples/conditional_transfer.rs),
  insufficient funds branch to `ABORT`. The host requests an abort, and both
  balances remain unchanged. Run `cargo test -p ivm --example conditional_transfer`
  to check the funded, exact-balance and insufficient-funds cases.
- The [iOS demo](../examples/ios/NoritoDemoXcode/README.md#disposable-wallet-approval-keys)
  uses Kagami to publish a disposable key pair in a fresh directory. The
  [shell tests](../pytests/scripts/shell_entrypoints_test.py) cover command
  selection, refused destinations and conversion for the demo.

## Historical evidence

The [validation guide](README.md#archived-validation-records) explains how
to locate archived Parliament files. The [experiment index](../experiments/kagemusha-spartan/LOCAL_ARTIFACTS.md)
records original paths for local outputs excluded from Git. The [Lean findings](../formal/lean/findings/README.md)
distinguish tracked regression tests from missing historical logs.
The [October 18–23 citation](../specs/kagemusha_evidence_gate.md#captured-component-checks-2026-10-1823)
still identifies the initial reporting window within the expanded component checks.
