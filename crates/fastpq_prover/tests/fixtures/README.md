# FASTPQ final V1 fixtures

`v1_raw_transcript_64.bin` is the sole binary proof regression. It binds the
six-lane commitment/transcript construction and the exact 32-byte canonical
Fp4 codec. The mixed Transfer/MetaSet batch is raw cryptographic test material;
it does not claim state-transition validity or production qualification.

The encoded proof is 1,831,049 bytes. Its transfer rows use the canonical
`FastpqBalanceKeyV1` frames. The test retains the production verifier's 512 KiB
rejection, then applies a fixed 2 MiB diagnostic cap without relaxing the
cryptographic checks. The AXT 1 MiB
payload cap also excludes this raw fixture. The retired balanced proof files
have no current consumers and are removed.

Regenerate from the current prover, then run without the update variable to
decode, verify, and reproduce the exact bytes:

```sh
FASTPQ_UPDATE_FIXTURES=1 scripts/cargo_fast.sh --stable-local-metadata --no-incremental -- test -p fastpq_prover --features dev-tools --test transcript_replay --config 'profile.test.package.fastpq_isi.opt-level=3'
scripts/cargo_fast.sh --stable-local-metadata --no-incremental -- test -p fastpq_prover --features dev-tools --test transcript_replay --config 'profile.test.package.fastpq_isi.opt-level=3'
```

`--no-incremental` is required by the installed sccache wrapper on the local
build lane and reuses the existing target directory.

The command-local optimization affects only the primitive implementation's
build profile. It does not change parameters, byte encodings, or verification
policy. `ordering_hash.json` separately pins the public BLAKE2b ordering hash.

`transfer_ordering.norito.hex` is an independent 414-byte compact Norito
frame for the two sorted `StateTransition` rows. It was assembled from
the UUID for `xor#fixture.universal`, the sample Alice and Bob Ed25519
public keys committed as [50-byte account IDs](../../../../specs/account_id_commitment.md),
and their little-endian balances (1,000 to 925 and 75 to 150). Each
`FastpqBalanceKeyV1` frame occupies 132 bytes. Both rows use transfer
tag 32. The ordering digest covers `fastpq:v1:ordering` followed by the
complete frame. Keep this reference independent of the hash fixture writer.

`public_frames.json` contains 45 complete frames captured before separating
Norito payload serialization from explicit frame identity. It covers the Fp4
scalar, public IO, all six operation variants, and a transition batch at root,
optional, and vector boundaries. The unit test decodes these original bytes,
reproduces them exactly, checks nominal and root identities, and rejects
incorrect identities, truncation, and trailing data. This fixture describes
wire records; it does not qualify execution or proofs.

The 2026-09-09 capture used source fingerprint
`e2dbd01b24db3226a4d28ed24a46e9908dbd1281cac256e0b17cb6169795c258`.
Both original codec directions agreed on every captured identity. The JSON
SHA-256 is `bce4b2bf50ef9ed93a1ab97082d8b31845170abeaf890f8e0b0817c91d92d5ac`.
Do not regenerate this reference from the implementation under test.
