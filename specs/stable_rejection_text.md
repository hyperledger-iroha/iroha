# Rejection texts that do not depend on the build

A rejected transaction is committed in typed form: the block's result root
covers the Norito encoding of each `TransactionResult`, including every `String`
field of its `TransactionRejectionReason`. Such a string must therefore be a
function of the transaction and the State alone. It must not depend on the
compiler that built the node, on where its source was checked out, or on the
node's environment.

## Debug formatting of transaction-controlled values

Rust escapes a character in `str` and `char` `Debug` output according to the
Unicode tables of the compiler. Six characters differ between Rust 1.95 and
Rust 1.99.1, found by printing the `Debug` form of every scalar value under both:

| Character | Rust 1.95 | Rust 1.99.1 |
|---|---|---|
| U+115F, U+1160, U+3164, U+FFA0 | raw | `\u{…}` |
| U+FF9E, U+FF9F | `\u{…}` | raw |

Rust 1.88 and Rust 1.99.1 differ in 4,770 characters (the Unicode 16 update).

**Rule.** A committed rejection that formats a value with `Debug` writes the
value's `Debug` output with every non-ASCII character replaced by `\u{h}`, where
`h` is the lowercase hexadecimal form of the scalar value without leading zeros.
ASCII output is unchanged, so a value whose `Debug` text is ASCII is written as
before. Within a string this means: printable ASCII other than `"` and `\` as
itself; `\"`, `\\`, `\t`, `\n`, `\r` and `\0`; any other ASCII control as
`\u{h}`; every non-ASCII character as `\u{h}`. The output is ASCII and uses no
Unicode table. `crate::stable_debug::Ascii` implements it.

It applies at every committed site that formats free text a transaction or a
published manifest controls:

- `executor_initial_permission_authority.rs`: `{permission:?}: Unknown permission`
  and `{permission:?}: Invalid permission payload ({err:?})` (`NotPermitted`);
- `smartcontracts/isi/asset.rs`: the dataspace `DenyReason`, whose note is
  manifest text (`InvariantViolation`);
- the account-alias rejections of `account.rs` (account recovery,
  `InvalidParameter(SmartContract)`), `multisig.rs` (alias rekey), `kaigi.rs`
  (alias removal and relay resolution), `world.rs` (qualified alias domain) and
  `domain/asset_alias_scope.rs` (primary alias change);
- `domain/asset_alias_scope.rs`: the oracle observation window key, which holds a
  feed name.

`Debug` of enums, numbers and digests is ASCII under every compiler and is left
as it is.

## Executor migration failure

A rejected executor migration committed
`format!("{:?}", eyre!(error).wrap_err("Migration failed"))`. No eyre hook is
installed by `irohad` or by the tests, so eyre 0.6's default handler writes the
report. With its default `track-caller` feature that report ends with
`Location:` and the source file, line and column of the `eyre!` call, which
change with any edit of `world.rs` and with the path the crate is built from.
When `RUST_BACKTRACE` or `RUST_LIB_BACKTRACE` enables capture on a node, the
report also carries a stack backtrace with that node's addresses and paths.

**Rule.** The committed text is `Migration failed`, followed for each error in
the VM error's source chain, starting with the VM error itself, by `: ` and that
error's `Display` text. No location or backtrace is written.

These texts are part of the committed result and are frozen: the `Display`
text of every `VmTrap` variant, which `VMError::Trap` writes unchanged and the
source chain repeats for the trap inside `Metered`. `Upgrade` commits its own
literals for `ExecutorMigrationError::LiveCustody` (`executor migration would
strand live obligations`) and `LocalRefusalRetained` (`local executor migration
did not complete`) rather than the error's `Display` text; the `Display` texts
of `ExecutorMigrationError` are frozen as well, so that no caller can commit a
changed text. Changing any of them is a baseline change for a fresh genesis.
The tests `committed_display_tests` in `ivm_abi::error` and
`migration_display_tests` in `iroha_core::executor` pin each text, and their
exhaustive matches stop a new variant from compiling until its text is pinned.
Whether a `VmDeferral` text can reach a committed migration result has not been
traced, and those texts are not pinned.

## Consensus visibility

Both rules change committed results relative to the pinned reference
`c108684daf`: every rejected executor migration, and every listed rejection
whose formatted value contains a non-ASCII character. They are baseline changes
for a network that starts from a fresh genesis.
