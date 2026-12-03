# Makoto transfer frame check

From the Iroha repository root, point the check at a Makoto checkout with a built
`kamotsu` and the `examples/norito` sources.

```sh
python3 tests/interop/makoto/check_transfer.py --makoto-root /path/to/makoto
```

The default runs the reference interpreter and the checked native executable.
On hosts outside Makoto's current arm64 macOS native target, select
`--backend interpreter`. Use `--kamotsu` to select an alternate build of the
tool from the supplied checkout. The runner stages the package in a temporary
directory and removes it on exit.

The inputs are the [Rust-produced transfer fixture](../../../fixtures/norito_rpc/transfer_asset.norito)
and its [publication manifest](../../../fixtures/norito_rpc/transaction_fixtures.manifest.json).
Python checks the published lengths and equality of the raw and base64 payload.
Makoto independently computes the two schema digests, opens the compact
`TransactionPayload` and `SignedTransaction` frames, and reconstructs each
header from the opaque body. It compares every output byte with the fixture.
Each frame also exercises eight single-byte corruptions and insertion of an
extra zero before the payload. The checked program returns 1 for a failed
payload case and 2 for a failed signed-envelope case.

This exercises outer Norito framing. Typed transfer fields, signatures, ledger
execution and release proofs each require separate checks.
