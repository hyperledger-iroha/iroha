# Taira adoption archive

The public endpoint `https://taira.sora.org/v1/bridge/finality/{height}`
served these decisions on 16 December 2026. The isolated
`iroha_adoption_import` exporter copied the signed proposal and execution
fields byte for byte and framed the original BLS aggregate in the current
certificate container. Height 1 has no aggregate and is unchanged.

Operators retain the four proofs outside the checkout. Run
`python3 scripts/replay_adoption_archive.py /absolute/archive --suite model`
with `1.norito`, `2.norito`, `3.norito` and `31.norito` in that directory.
The model tests verify each file's length and SHA-256 before using any proof.
Use `--suite import` with the same directory to check the transition
authority, open elections and stake obligations against the signed history.

Heights 1, 2 and 3 test continuity, exact original signed policy and
failure atomicity. Height 31 tests reconstruction of a lane expansion.
It cannot extend height 3. These samples carry no execution votes and
cannot authorize a Stock payment or a restored World snapshot.
