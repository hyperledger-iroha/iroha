# Final Kaigi four-validator lifecycle gate

Two ignored tests run Kaigi on four real validators. A run against a local debug daemon
provides diagnostic evidence only.

| Test | Calls | Covers |
| --- | --- | --- |
| [Baseline lifecycle](#state-and-authority-assertions) | Baseline record, from genesis | Production authorization and usage circuits, both room policies, concurrent joins, eviction, expiry, signed relay leases, two cold restarts |
| [Typed calls](#typed-calls-after-parliaments-vote) | [Typed calls](kaigi_sessions.md) | Activation by Parliament, certified membership, encrypted media, payment, cold restarts, strict replay |

The baseline campaign checks ledger behavior and sends no media. The typed campaign sends
encrypted media through two exit relay processes and a separate `kaigi-hub` for each call,
and tests relay failover and a hub restart. The
[component suite](soranet/kaigi_over_soranet.md#tests) runs the relay and hub in one process.

`iroha_core::privacy_release_evidence::kaigi` builds the fixtures of both tests.

The helper owns pure fixture construction under the
nonshipping `privacy-release-evidence` feature. It uses the migrated native PIPA-R
`kaigi_zk` owner and entropy dependencies. It returns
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

The baseline leaf is
`kaigi_privacy_network::four_validator_kaigi_private_lifecycle_replay_and_restart`.

- Seed the universal host and two participant identities through ordinary genesis.
  Fund each independent signer with an Applied transfer of the default fee asset.
  Signed genesis installs both governed keys, because the default executor refuses
  post-genesis key registration even with `CanManageVerifyingKeys`.
- Sign generated genesis with its first transaction dated 25 hours before the
  run. The genesis signer creates a transparent public call and registers a
  relay under its primary alias. Peer clocks and protocol deadlines are unchanged.
  After the first funded block, require Torii to report the call as expired
  while the stored call still awaits finalization. Reject a late join and an
  explicit end timestamp. An unrelated registered signer submits only the call
  ID and every peer records the exact 24-hour deadline as the end time.
- Fund three independent operators, bind their primary aliases and register
  their ML-KEM descriptors. Accept a route expiring exactly at the earliest
  lease and reject an extension of one millisecond. Reject a matching descriptor
  from the expired genesis lease, a spoofed update, and key rotation or removal
  while a live manifest pins a relay. Renew an unchanged descriptor without
  extending the route. Shorten the route and record health.
  After its deadline, retire one relay and rotate another while the call remains
  active. Reject stale feedback. Compare the historical manifest, descriptors,
  leases, feedback rows and finalized call on all peers after each restart.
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
- Evict one authenticated participant with an artifact-free host signature.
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
- Authenticate the signed genesis bundle and validator proofs of possession.
  Challenge the first validator for its latest durable tip. Use the native
  Sumeragi verifier to check every missing decision from genesis before taking
  a clock reading from a certified Global header. Require all four status
  responses to pass protocol-version checks, report no halt and agree on the
  final verified height. The harness compares domain reads across peers.
  This comparison does not authenticate individual State rows.

The shared test helper owns a 32-MiB parent thread and four 32-MiB Tokio worker stacks.
Each validator receives one GiB of ordinary local storage. Fee checks, proof byte limits,
verification timeout, RS16 admission and exact quorum rules keep their production values.
Do not set `RUST_MIN_STACK` globally, since daemon children would inherit it.

## Typed calls after Parliament's vote

The leaf is
`four_validators_enact_typed_calls_and_certify_membership_media_and_payment` in
[`parliament/kaigi.rs`](../integration_tests/tests/taira_keyed_state_campaign/parliament/kaigi.rs).
It uses the governed keyed State activation: the network takes its certified steps, installs the
Parliament family, and a real vote with notice and all four support signatures selects
`iroha.kaigi.sessions.v1`. Neither the ledger nor a client gets a test switch for it.

The Parliament decision reader acquires all four signed row batches at one applied
height. Only a 429 or 503 for that read can restart capture. It discards partial
batches, checks the tip again and signs fresh requests within the same eight
attempts. A denied grant, invalid binding or failed proof ends verification.
The harness waits for validators and their disposable brokers to shut down on
startup failure, on an early campaign exit and before the final file checks.

Every member uses the SDK against its own validator. Its trust is the signed genesis: it verifies
each decision up to the validator's tip with the native Sumeragi verifier, takes the State schema that
the harness computes from the enacted selection, and accepts rows only with a proof against that
block.

The [media driver](../integration_tests/tests/taira_keyed_state_campaign/parliament/kaigi/media.rs)
binds each SDK room and its relay channel to that member's certified reader. The host's
ticket desk uses the host's own reader. Signed ticket requests go directly to that desk.
Every seat claim, pairwise offer and answer, wrapped group key and sealed PCM frame goes
over an authenticated QUIC circuit to an exit relay, then over TLS WebSockets to the hub.
The exits authenticate against a signed, ephemeral guard directory. The qualification
worker only accepts loopback listeners and pinned loopback hubs. Public service stays disabled.

The test waits for validator commands and certified reads before sending new media.
The SDK allows the prior view for at most ten seconds during a refresh. A failed
refresh withdraws that view, and a late success breaks continuity with the old keys.
Both process controls force a stale read on the host, require the withdrawal and
then restore the current certified cut. The rooms must establish working links
again on the live channels. A rejected media frame always fails the test.

| Step | Required result |
| --- | --- |
| Admission | A guest without an invitation, and a guest who admits another, get the exact native refusal. An invitation opens the roster to its reader and adds no member. |
| Two joins at once through two validators | Quote and sign both transactions before sending either. Require both exact hashes and all four validators to prove the same three seats to the host. |
| Three simultaneous speakers | Establish every directed pairwise link. Each member authenticates one distinct group frame from each other speaker. |
| Incomplete, reordered, hidden and changed rows, an earlier block, an earlier schema | Each fails verification of a batch that verified before. The reader takes no earlier block. |
| An auditor's grants | The header alone is not enough. Header and page give a view without a seat. After a revocation Torii answers 403 and the reader has no view. A restored grant works again. |
| Eviction while the guest's validator is down | The guest's route reports revocation and its request for another ticket fails. The other two get new keys and go on. The guest, with its old view and all payloads, opens nothing. After the restart its validator refuses the roster. It needs a new invitation and returns with a fresh media identity. |
| Relay interruption | Match each live label to its initial ticket and join on the same hub connection. Both relays must carry live sessions. Stop the relay serving two members, even if admission retries changed their routes. Both affected members must open new sessions and receive fresh labels through the surviving exit. Ticket renewals do not count. All three exchange encrypted media. |
| Hub restart | On Unix, at least one joined member must authenticate the original hub's signed `Unavailable` for its prior session. Forced termination on other systems provides no such evidence. A new hub process reopens the same private state. All three members reconnect with fresh session labels and exchange encrypted media. |
| Cold restart of all four validators | The same roster is proven everywhere, and media goes on with a room that existed before. |
| Payment | A host's usage report and an idle session move no money. The claim of a third account pays the host the price of the acknowledged time once. A forged voucher and an early refund get the exact native refusal. |
| End and refund in one transaction | Payer and host together hold what the payer had at first. The ledger refuses early pruning. All three readers prove the end before the host revokes every route. |
| A private call | Prove joins, a voluntary leave and a return at sequence 2. Repeat the encrypted media, revocation and rejoin checks. At 17,250 gas per minute, two 1,200 ms segments total 690 gas. Replaying the first proof must fail with the stale usage context error. The end proven before anyone joined is still valid. |
| Strict replay | Each stopped copy replays from its verified snapshot. All four original stores reopen with the same height, block hash, selection, certified result and world-state root. |

The TLS tap on the two relay-to-hub connections observes the inner encrypted payloads.
Each must come from an SDK room. Each media frame must appear once on its way to the
hub and once per listener on its way out. The harness checks the messages and private
service files for account identifiers, the issuer secret and a plaintext marker.
After all four validators stop, it scans every canonical block and the daemon and Torii
logs for the same marker. The checks cover raw bytes, hexadecimal and Base64 at each
alignment. They do not inspect process memory.

The daemon differs from a release build in the genesis identity that the Taira certificates name, so
this leaf is no evidence for a signed release.

## Focused compile and execution inventory

Only the coordinated build owner should execute these commands:

```sh
cargo test --locked -p iroha_core --lib --features privacy-release-evidence --no-run --message-format=json-render-diagnostics
cargo test --locked -p integration_tests --test network_functional --features privacy-release-evidence,stark-network-tests --no-run --message-format=json-render-diagnostics
cargo test --locked -p integration_tests --test taira_keyed_state_campaign --features privacy-release-evidence --no-run --message-format=json-render-diagnostics
```

First run these exact non-network leaves from the captured binaries with `--exact`:

- Core: `privacy_release_evidence::kaigi::tests::real_kaigi_release_builders_preserve_governed_keys_and_final_carriers`
- Network harness: `kaigi_privacy_network::kaigi_rejection_control_requires_exact_native_reason`
- Network harness: `kaigi_privacy_network::kaigi_proof_corruption_preserves_framing_and_public_instances`
- Network harness: `kaigi_privacy_network::kaigi_standing_requires_exact_admission_and_usage`
- Core: `privacy_release_evidence::kaigi::tests::typed_call_proofs_bind_the_constant_authorization_root`
- Campaign harness: `parliament::campaign_shutdown_waits_on_error_and_hands_off_once`
- Campaign harness: `parliament::decision::row_backoff_respects_proof_capacity_and_never_retries_an_authority_error`
- Campaign harness: `parliament::decision::unavailable_row_discards_the_partial_cut_and_bounds_all_retries`
- Campaign harness: `parliament::kaigi::media::network::joins_pair_only_with_initial_opens_on_the_same_socket`
- Campaign harness: `parliament::kaigi::media::failover_uses_current_joins_even_after_a_route_retry`
- Campaign harness: `parliament::kaigi::private_usage_matches_the_release_segments`
- Campaign harness: `parliament::kaigi::signed_genesis_with_kaigi_keys_fits_the_input_limit`
- Campaign harness: `parliament::kaigi::media::processes::readiness_requires_a_bound_local_port`
- Campaign harness: `parliament::kaigi::media::only_a_verified_hub_shutdown_counts`
- Campaign harness: `parliament::kaigi::media::disclosure::detects_plaintext_in_logs_across_read_boundaries`
- Campaign harness: `parliament::kaigi::media::disclosure::disclosure_requires_the_exact_media_path`

Before starting the typed leaf, build the CLI, both Parliament wallet helpers,
the ceremony and broker programs, the hub and the relay worker from the same checkout. These local
diagnostic commands use the standard Cargo target layout.

```sh
cargo build --locked --release -p iroha_cli --bin iroha
cargo build --locked --release -p iroha --example parliament_credential_draft --example parliament_ballot_wallet
cargo build --locked --release -p irohad --features test-network-disposable-broker --bin iroha3d_taira --bin iroha_test_runtime_provider_broker
cargo build --locked --release -p iroha_kaigi_route --features hub-cli --bin kaigi-hub
cargo build --locked --release -p soranet-relay --features loopback-testing,dev-tools --bin soranet-relay-loopback
bin="$PWD/target/release"
export TEST_NETWORK_BIN_IROHA="$bin/iroha"
export TEST_NETWORK_BIN_IROHAD_TAIRA="$bin/iroha3d_taira"
export TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER="$bin/iroha_test_runtime_provider_broker"
export TEST_NETWORK_BIN_KAIGI_HUB="$bin/kaigi-hub"
export TEST_NETWORK_BIN_SORANET_RELAY="$bin/soranet-relay-loopback"
```

Before opening the voting window, run `parliament::kaigi::media::encrypted_process_control`
and `parliament::kaigi::media::strict_encrypted_process_control` from the captured
campaign harness with the network flags below. Both exercise the same relays, hub,
SDK channels, revocation, recovery and transport disclosure checks with fixture
finality. The second requires constant-rate circuits at both the clients and the two
loopback relay workers. The four-validator campaign uses the ordinary stream profile.
Only the full campaign proves the integration with the four validators.
The hub and the relay worker announce their loopback listeners on stdout. The shipping
relay has no such readiness record.

For a separate target directory or retained binaries, use absolute executable
paths. Keep `examples/parliament_credential_draft` and `examples/parliament_ballot_wallet`
beside the CLI. The [decision driver](../integration_tests/tests/taira_keyed_state_campaign/parliament/decision.rs)
checks for them only after proposal admission.

The typed campaign builds its daemon pair with
`scripts/tests/taira_parliament_campaign_daemons.py`. Set `TAIRA_PARLIAMENT_SOURCE_COMMIT`
to the full commit ID and `TAIRA_PARLIAMENT_SOURCE_REPO` to the matching Git checkout.
For a patched harness, pass the same ordered patches in `TAIRA_PARLIAMENT_CANDIDATE_PATCHES`
using the platform path separator. Use an absolute `TAIRA_PARLIAMENT_SOURCE_CACHE`,
an existing absolute `CARGO_TARGET_DIR` and one to six Cargo build jobs. Allow hours
for the builds. Point `TEST_NETWORK_BIN_IROHAD` at the future
`artifacts/iroha3d-fixture` under a private run directory. The builder creates
`artifacts` and refuses to reuse it.

Each network leaf needs `--ignored --exact --nocapture --test-threads=1` and explicitly
`IROHA_TEST_REQUIRE_NETWORK=1`. A skipped network fails the gate. For local diagnostics,
set `IROHA_TEST_SKIP_BUILD=1` and preserve source, binary and invocation hashes.
For the baseline leaf, set `TEST_NETWORK_BIN_IROHAD` to the absolute path of the
newly built daemon. The daemon needs no extra feature because
native STARK/FRI verification is compiled into every build. This is
separate from official release evidence, which also requires the clean signed source
identity, release-profile daemon/tools/harness and authenticated same-candidate program
bundle consumed by `iroha_test_network`'s release runner.

Retain the source seal, exact Cargo artifact/features, raw test log, four process logs,
signed genesis, effective configuration, Kura/state stores, restart observations and
pre/post binary hashes. Keep raw disposable signing configuration private. Retain the
`KAIGI_PROCESS`, `KAIGI_MEDIA` and `KAIGI_DISCLOSURE` observations from the harness with
the validator logs. The temporary relay and hub identities, tickets and captured messages
stay private and are discarded with the test directory. Successful execution covers these
lifecycles and the loopback transport path. Public transport qualification, independent
audits, release hardware and complete product qualification remain separate gates.
