# Makoto interoperability checks

For block histories, [build the Makoto follower](../../../makoto/iroha3_shadow/README.md) and run `check_shadow.py` with the Rust Kura writer.

## Transaction fixtures

From the Iroha checkout, point the runner at a Makoto checkout with a built
Kamotsu and its source libraries. The default checks the asset transfer.
Select a manifest name with `--fixture` or run the full corpus.

```sh
python3 tests/interop/makoto/check_transfer.py --makoto-root ../makoto
python3 tests/interop/makoto/check_transfer.py --makoto-root ../makoto --fixture all
```

The runner stages a temporary package with local Kamotsu dependencies. It runs
the interpreter and a checked native executable. Use `--backend interpreter`
outside the current arm64 macOS native target, or `--kamotsu` to select a build.

Python checks lengths and compares each published binary payload with its
Base64 copy in the [manifest](../../../fixtures/norito_rpc/transaction_fixtures.manifest.json).
The Makoto program independently decodes the signed envelope from Base64.
Its return codes identify the failing check.

| Code | Check |
| --- | --- |
| 1 | Derive the payload schema, open the compact frame, rebuild its header and compare every byte. Reject eight individual byte changes and a spurious padding byte. |
| 2 | Decode the signed envelope and perform the same frame checks with its own schema. |
| 3 | Reproduce the manifest’s hexadecimal `payload_hash` using Iroha’s marked BLAKE2b-256 over the complete payload frame. |
| 4 | Consume all nine field boundaries. Compare creation time, optional lifetime and optional nonce. Reject encoded zero for a present lifetime or nonce. |
| 5 | Parse the envelope boundaries and multisig option. Match the embedded payload byte for byte. Reject a changed payload even after resealing its frame with a valid checksum. |
| 6 | Reproduce the manifest’s `signed_hash` from the compact external-entrypoint encoding. This hashes variant zero and its length-prefixed payload, excluding authorization proofs. |
| 7 | Match the deployment hash against its canonical uppercase network ID and CRC-16. Reject a changed checksum. |

The interpreter runs each corpus entry as a separate test to stay within its
per-execution step budget. Test numbers follow manifest order starting at zero.
Use a single fixture name to isolate a failure.

Authority, instructions, fee payment, metadata, attachments and signature contents remain opaque. Authenticating
signatures, reconstructing typed instructions, executing transactions and
certifying the dependency closure remain open.
