# Final Kaigi four-validator lifecycle gate

The opt-in `network_functional` gate exercises the production Kaigi authorization and
usage circuits against four real permissioned validators. A run against a local debug
daemon provides diagnostic evidence only. The current local diagnostic passed
both room policies, concurrent joins, group media delivery, host eviction and
two cold restarts using an isolated Kaigi source snapshot. The gate checks
the reported expiry deadline but does not advance through it. Operator lease
expiry and relay traffic remain outside this run.

`iroha_core::privacy_release_evidence::kaigi` owns pure fixture construction under the
nonshipping `privacy-release-evidence` feature. It uses the migrated native PIPA-R
`kaigi_zk` owner and entropy dependencies. The helper returns
ordinary configuration references, `RegisterVerifyingKey` instructions and real canonical
proof carriers. It never reads or mutates `StateTransaction`, installs a key or grants
permission. Fixed fixture openings are unsuitable for production; proof generation uses
real PIPA-R proofs and the canonical circuit-owned authorization/usage context.

The existing `crates/iroha_core/tests/kaigi_privacy.rs` assertions remain intact. Their
pure key-generation, proof framing and circuit helpers supply the fixture implementation;
the network gate installs the returned keys in signed genesis. The
network builder projects both ordinary Kaigi key references and enabled native PIPA-R state
into signed genesis through its existing policy-hash owner. Daemon policy equality
must remain enforced: a stale daemon failure cannot be repaired by altering genesis.

## State and authority assertions

The single ignored network leaf is
`kaigi_privacy_network::four_validator_kaigi_private_lifecycle_replay_and_restart`.

- Seed the universal host and two participant identities through ordinary genesis.
  Fund each independent signer with an Applied transfer of the default fee asset.
  Signed genesis installs both governed keys, because the default executor refuses
  post-genesis key registration even with `CanManageVerifyingKeys`.
- In a public room with a private roster, prove two joins from one snapshot,
  then apply them on either side of a usage update. Prepare the first departure
  before the second join and the other departure before the first leave.
- In a second, authenticated private room, reject a non-host invitation. Grant
  both invitations with one host transaction. Check that neither grant adds a
  member or discloses the host through the invitee's standing. Reject a private
  join that supplies the global root in place of the subject's digest and
  require both invitations to survive.
- Generate both participant proofs from the same invited record. Quote and
  sign both transactions before submitting either. Submit concurrently through
  two different validators without re-proving or retrying. Require both exact
  transactions to succeed on all four peers. Accept either commit order and
  check the complete record against that order, including the matching
  nullifier order and consumption of both grants. The transactions may land
  in different blocks.
- Build an SDK group from the agreed record and the committed header clock.
  Deliver one host-signed encrypted frame to both participants. Reject replay.
  This exercises the SDK in the harness process. The validators never receive
  the content keys or transport media frames.
- Evict one authenticated participant with an artifact-free host signature.
  Require both receivers and the sender to invalidate the old group keys
  and refuse a new handshake with the evicted account.
  Only that participant's sequence advances. The other commitment and all
  nullifiers survive. After restart, reject a valid sequence-two join until
  the host issues a fresh invitation. Reject the original proof on its spent
  nullifier, then accept the same sequence-two proof with the surviving grant.
- Sign Create, Join, Usage, Leave, Rejoin and End as their actual host or participant.
  Every positive submission must converge as the exact successful external transaction
  on all four peers, with identical complete call records and expected private counters,
  commitments, roots, nullifiers, original identity and sequence.
- Reject forbidden envelope metadata, an actual native proof-byte mutation, host
  impersonation, altered usage billing, repeated Join/Usage, the old Join after departure
  and restart, an End proved against a superseded roster root, repeated End and recreation.
  Require the exact native error variant and message. The signer reads the
  rejection through the signed transaction-details route because the public
  status route carries none. Transport, timeout and unrelated failures cannot
  count. After each rejection, an
  independently Applied barrier must converge before comparing the unchanged record.
- Cold-restart one validator after voluntary departures in the public room and
  eviction in the authenticated room. Restart it again after both rooms end.
  Each time, commit a new barrier with the remaining three, restart the fourth
  with its persisted configuration and storage, require a changed process ID,
  catch up that exact transaction, and compare both complete records. The
  original public-room Create must remain visible after both restarts.
- Read each signer's own standing from `/v1/kaigi/calls/{call_id}/participation`
  and check admission separately from active membership. Compare the sequence,
  live commitment, expiry, segment count and root with the retained record.
- Require all four status responses to pass the SDK's protocol-version check,
  report no halt and converge to one committed height. The normal daemon owns
  the three-vote quorum, authenticated certificates and signed RS16 data
  availability. This gate does not independently verify certificate signatures.

The shared test helper owns a 32-MiB parent thread and four 32-MiB Tokio worker stacks.
Each validator receives one GiB of ordinary local storage. Fee checks, proof byte limits,
verification timeout, RS16 admission and exact quorum rules keep their production values.
Do not set `RUST_MIN_STACK` globally, since daemon children would inherit it.

## Focused compile and execution inventory

Only the coordinated build owner should execute these commands:

```sh
cargo test --locked -p iroha_core --lib --features privacy-release-evidence --no-run --message-format=json-render-diagnostics
cargo test --locked -p integration_tests --test network_functional --features privacy-release-evidence,stark-network-tests --no-run --message-format=json-render-diagnostics
```

First run these exact non-network leaves from the captured binaries with `--exact`:

- Core: `privacy_release_evidence::kaigi::tests::real_kaigi_release_builders_preserve_governed_keys_and_final_carriers`
- Network harness: `kaigi_privacy_network::kaigi_rejection_control_requires_exact_native_reason`
- Network harness: `kaigi_privacy_network::kaigi_proof_corruption_preserves_framing_and_public_instances`
- Network harness: `kaigi_privacy_network::kaigi_standing_requires_exact_admission_and_usage`

The real leaf needs `--ignored --exact --nocapture --test-threads=1` and explicitly
`IROHA_TEST_REQUIRE_NETWORK=1`; a skipped network fails the gate. For a local diagnostic,
use an absolute newly built `TEST_NETWORK_BIN_IROHAD` and `IROHA_TEST_SKIP_BUILD=1`,
preserving source, binary and invocation hashes. The daemon needs no feature for this:
native STARK/FRI verification is compiled into every build. This is
separate from official release evidence, which also requires the clean signed source
identity, release-profile daemon/tools/harness and authenticated same-candidate program
bundle consumed by `iroha_test_network`'s release runner.

Retain the source seal, exact Cargo artifact/features, raw test log, four process logs,
signed genesis, effective configuration, Kura/state stores, restart observations and
pre/post binary hashes. Keep raw disposable signing configuration private. Successful
execution covers this lifecycle only: relay transport, independent audits, physical
hardware and complete product qualification remain separate gates.
