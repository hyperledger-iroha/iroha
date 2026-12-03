# Follow a Rust Iroha 3 store from Makoto

Run this local diagnostic alongside a Rust writer with a fully resident, append-only
Kura history. It takes no validator key, opens no network connection and never
writes the store. Its output describes the last observed header. Treat it as
an interoperability check only. It cannot establish finality or serve State.

## Build and reproduce

Use sibling `iroha` and `makoto` checkouts on the checked native target
(arm64 macOS). From the Iroha root, build the toolchain and follower.

```sh
cargo build --manifest-path ../makoto/Cargo.toml --locked -p kamotsu
../makoto/target/debug/kamotsu --package makoto/iroha3_shadow build
```

The [comparison](../../tests/interop/makoto/check_shadow.py) starts a Rust
[BlockStore writer](../../crates/iroha_core/examples/makoto_shadow_history.rs)
and one Makoto process. Rust decodes and republishes the three canonical blocks
[captured from four validators](../../fixtures/core/first_release_history/README.md)
in a new temporary store. Makoto checks each publication against the pinned
manifest. The runner also exercises rejection on disposable copies and confirms
that unpublished journal entries cannot advance the reported tip.

```sh
scripts/cargo_fast.sh --stable-local-metadata --incremental -- build --locked -p iroha_core --example makoto_shadow_history
python3 -B tests/interop/makoto/check_shadow.py
```

To inspect the same capture manually, keep a disposable store and run the
one-shot command. The pin below applies only to this fixture.

```sh
KURA_DIRECTORY="$(mktemp -d)/blocks"
GENESIS_HEADER_HASH=b6fbb15d1ca0259dcdbd5f55b06687c3e36665e3a11de9aa13f1c55871c6cb99
printf '\n\n\n' | target/debug/examples/makoto_shadow_history "$KURA_DIRECTORY"
python3 -B makoto/iroha3_shadow/follow.py --store "$KURA_DIRECTORY" --genesis "$GENESIS_HEADER_HASH"
```

The expected height is 3 and the hash is
`9d19c1607f16bb4187c19b2020784fc460a9ebfd5bae11847b0ae930cee879f3`.

## Observe a local store

Supply the directory containing `blocks.count.norito` and an independently
obtained 64-digit hexadecimal genesis **header hash** for this chain. Omit
`--follow` for one publication. With it, the bridge polls once per second.

```sh
python3 -B makoto/iroha3_shadow/follow.py --store "$KURA_DIRECTORY" --genesis "$GENESIS_HEADER_HASH" --follow
```

The Python bridge provides read-only file ranges and checks the previous
journal tip. Makoto decodes the publication marker and index, consumes each
versioned Norito `SignedBlockWire`, checks its schema, lengths and CRC64-XZ,
and reconstructs the external entrypoint Merkle root and consensus header hash.
It checks the presence and compact payload hashes of the DA proof policy,
NPoS effects, threshold beacon pulse and execution context against the header.
It checks the pinned genesis, heights, parents, journal and published tip before
printing `observed_header height=… hash=…`. A poll can span multiple blocks.
Only the tip of a complete publication is printed. Restart scans from genesis.

The reader supports compact V1 frames with up to 64 MiB of frame payload and
resident slots. It stops on unsupported entrypoint variants, missing bodies,
detected journal changes or inconsistent markers. Use a stable copy during
compaction, repair or replacement. Reading multiple open files provides no
atomic snapshot across rewrites. The checked executable uses Makoto's
`read_byte()` input effect and flushed line replies. This input path remains
outside the current release proof profile.

The transaction projection hashes the embedded compact payload bytes in order.
Typed validation, signature and committee verification, execution results,
DA commitment and pin-intent trees, signed availability, execution, durable
recovery and peer transport remain open. A party
able to rewrite the store can construct a self-consistent history. Keep this
diagnostic out of signing, settlement and checkpoint selection.
