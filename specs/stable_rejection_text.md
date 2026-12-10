# Rejection texts that do not depend on the build

A rejected transaction is committed in typed form: the block's result root
covers the Norito encoding of each `TransactionResult`, including every `String`
field of its `TransactionRejectionReason`. Such a string must therefore be a
function of the transaction and the State alone. It must not depend on the
compiler that built the node, on where its source was checked out, or on the
node's environment.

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

## Consensus visibility

The rule changes the committed result of every rejected executor migration
relative to the pinned reference `c108684daf`, whose text always ended with the
location of the `eyre!` call. It is a baseline change for a network that starts
from a fresh genesis.
