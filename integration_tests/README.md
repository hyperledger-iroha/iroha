# Integration Tests

This crate hosts cross-component tests for Iroha.

## Running tests
- Default suite: `cargo test -p integration_tests -- --nocapture`
- Grouped harnesses:
  - `core_api`
  - `events_and_triggers`
  - `queries_and_proofs`
  - `network_functional`
  - `consensus_and_da`
  - `sumeragi`
  - `sumeragi_lanes`
  - `sccp_lanes`
  - `sumeragi_npos_committee_transition`
  - `nexus_and_streaming`
- One harness holds a whole user story: `civic_lifecycle`
  ([below](#citizens-referenda-and-the-escrow-court)).
- Sumeragi on real peers: `cargo test -p integration_tests --test sumeragi` and
  `--test sumeragi_lanes`; message loss, partitions, crashes and Byzantine
  behavior are covered by the deterministic simulator
  (`cargo test -p iroha_sumeragi --features sim`, `specs/sumeragi.md` §13).
- Target a harness directly with `cargo test -p integration_tests --test <harness>`.
- The [Kaigi lifecycle gate](../specs/kaigi_four_validator_lifecycle_v1.md)
  covers baseline and Parliament-enacted calls on separate four-validator networks.
  The typed campaign requires `privacy-release-evidence` and matching absolute
  `TEST_NETWORK_BIN_KAIGI_HUB` and `TEST_NETWORK_BIN_SORANET_RELAY` paths.
  Its `parliament::kaigi::media::encrypted_process_control` and
  `parliament::kaigi::media::strict_encrypted_process_control` check the loopback
  processes over ordinary and constant-rate transport before the full voting campaign.
  The nonshipping `privacy-release-evidence` feature enables
  `iroha_data_model/test-fixtures` for these controls. The campaign verifies
  membership against blocks certified by four real validators.
- Run `cargo test -p integration_tests --test consensus_and_da taikai_da:: -- --test-threads=1`
  with `IROHA_TEST_REQUIRE_NETWORK=1` and `TEST_NETWORK_BIN_IROHAD` pointing
  to the matching daemon. The [Taikai fixtures](../specs/taikai_ingest_plan.md)
  cover paid openings, restart, spool expiry and parity repair from the
  second operator's local store after the first peer stops. The
  [opt-in FFmpeg test](../specs/taikai_ingest_plan.md#decode-a-mirrored-stream-after-losing-the-first-operator)
  runs two CLI watchers and decodes both renditions from the surviving shards.
- Native SCCP genesis and finality: `cargo test -p integration_tests --test sccp_lanes -- --nocapture` requires four production validator processes, genuine NPoS registrations before SCCP initialization, an ordinary committed transaction and the same certified SCCP result on every peer, each authenticated against signed genesis with an exact quorum. It also rejects a privileged SCCP proposal while the qualified Parliament ballot is unavailable. No `parliament-test-signers` feature is used; this smoke test does not qualify an external value corridor. After success it exports only public signed genesis, the initial generation and an original live certificate to `target/sccp-continuation/live-fourpeer-sccp.json` for independent destination checkpoint replay. For concurrent runs set `IROHA_TEST_SCCP_EVIDENCE_DIR` to a fresh private directory per invocation. The checkpoint, heartbeat progress, rotation and forgery exports use the same directory.
- Native payment receipt and customer credit: `cargo test -p integration_tests --test core_api native_payment_receipt:: -- --nocapture` joins actual Core execution and nonzero fees to independently genesis-pinned SDK verification and the durable bank inbox/outbox. It covers distinct carriers for one payer-owned intent, insufficient funds, rejection of the duplicate as a successful receipt, recovery after certified replay, and credit recovery at the final block without successor traffic. A separately finalized full return uses one receiver-owned identity across gateways and restart, charges once, and preserves the original successful receipt. Its four fixture validators certify execution in process; it does not qualify a deployed four-peer network.
- Real native payment recovery: `cargo test -p integration_tests --test core_api native_payment_network:: -- --nocapture` requires four live validator processes, a funded payer and a nonzero fee. It restarts all validators and the payment/inbox owners, reauthenticates the final payment from independent genesis pins, retries from a second gateway journal and checks one monetary effect and one customer credit without producing a successor block. A skipped network startup fails this acceptance scenario.
- The explicit KAGEMUSHA network setup exporter is
  `cargo test --locked -p integration_tests --test sumeragi kagemusha_network_setup::export_four_validator_kagemusha_setup -- --exact --ignored --nocapture --test-threads=1`.
  Select same-candidate daemon and CLI binaries with `TEST_NETWORK_BIN_IROHAD`
  and `TEST_NETWORK_BIN_IROHA`, require `IROHA_TEST_REQUIRE_NETWORK=1`, and set
  `IROHA_TEST_SKIP_BUILD=1`. Supply a fresh `KAGEMUSHA_REAL_NETWORK_SETUP_OUTPUT`
  under checkout-local `target/qualification`, with test-network and temporary
  directories also under `target`. The exporter verifies each of four live
  validators' native H1/H2 prefix, exact three-vote successor certificate,
  registered supply, balances and reserve permission. The ordinary H2 transaction
  transfers 1,000 whole fee-asset units from ALICE to each wallet/reserve role;
  every validator must report those exact funded balances. It retains the original
  signed genesis and setup inputs for that network's catalog. Its source-only
  result does not establish genuine Load, offline exchange or Unload completion.
- The same-network KAGEMUSHA engineering issuer composer and its ordinary controls
  are documented in [`issuer/README.md`](tests/kagemusha_network_setup/continuation/issuer/README.md).
  Its explicit Linux-only invocation creates fresh private custody and a controller
  selection for the current registered Scheme. Empty eligibility state approves no
  subject; this startup helper does not establish online enrollment or phone acceptance.
- The focused `taira_consensus_contracts` target in `iroha_test_network` requires four real validators, three public routable lanes, and the exact signed Ordinary transaction to become state-resolved Applied while all four peers advance beyond genesis. It shares the existing multi-route NPoS/DA genesis fixture, keeps production proof defaults, and fails sandbox skips. Prebuild the native `iroha3d` daemon and `iroha` CLI and select them with `TEST_NETWORK_BIN_IROHAD` and `TEST_NETWORK_BIN_IROHA`; set `IROHA_TEST_SKIP_BUILD=1` and run `cargo test --locked -p iroha_test_network --test taira_consensus_contracts four_peer_multiroute_ordinary_transaction_reaches_applied -- --exact --nocapture`. The maintained Taira release gate supplies these binaries from the same warm native build before the Linux build.
- Target a single test with `cargo test -p integration_tests --test <harness> <filter> -- --nocapture`.
- Global candidate admission: `cargo test -p integration_tests --test consensus_and_da sumeragi_npos_candidate::fresh_global_candidate_bonds_before_authenticated_committee_activation -- --exact --nocapture`. This required-network scenario starts four NPoS validators and a separate signed observer, transfers canonical XOR from funded Alice to its ordinary account, rejects foreign peer consent without custody changes, and admits the operator's valid self-bonded candidacy for the E+2 boundary. All five replicas must agree on registration, exact liquid/escrow balances and pending eligibility, while authenticated current finality remains exactly four equal voters and three commit signatures. It fails a sandbox skip. This fee-policy-disabled admission fixture does not qualify fee-enabled quoting, subsequent election, runtime credential installation, observer-to-voter promotion or withdrawal.
- Exact test filters are now module-qualified inside the grouped harnesses; for example:
  `cargo test -p integration_tests --test core_api asset::client_add_asset_quantities_should_increase_asset_amounts -- --exact --nocapture`
- Release acceptance must require its network fixtures instead of accepting sandbox-related skips.
  Run the dynamic-access serialization gate with
  `IROHA_TEST_REQUIRE_NETWORK=1 cargo test -p integration_tests --test core_api contracts::dynamic_and_helper_hidden_contract_writes_serialize_on_four_peers -- --exact --nocapture`.
  Two callers prepare at different peers and sign their own drafts with a shared
  creation time 7.5 seconds ahead, within this fixture's signed 10-second clock
  drift bound. Every validator must acknowledge the same ordered pair before
  that time. Each round requires both hashes in one certified block. First the
  direct and helper calls add 3 and 5 to key 7. Then they add 11 and 13 to
  separate keys 8 and 9 in a later block. All four peers must report 8 at
  key 7 after both rounds and the two independent results after the second.
  A transport batch alone cannot guarantee inclusion in one block.
  `scripts/qualify_kotodama.py` checks the counter rounds, paid calls and
  escrow replay in each originating test’s captured output. It also checks
  process exits separately for the commit, restart, leader replacement and
  delayed observer tests. The final list of passed tests cannot supply a
  missing observation.
  Run the paid escrow case with
  `IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test core_api threshold_escrow::settlement::paid_progress_and_escrow_settle_on_four_validators -- --exact --show-output --test-threads=1`.
  It uses two fresh four-validator networks because the sample closes permanently.
  Each restarts all validators with funds in escrow and again after a charged
  duplicate close. One releases ten units to the recipient. The other returns
  three units to the payer through `refund`. Each checks all nine escrow fields,
  principal balances and exact charges, then replays all four stores from
  signed genesis. A missing network fails the case. Use the full qualification
  runner for the deploy binaries, proof binding and transcript checks.
  The Kotodama/IVM V1 release gate is
  `IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 cargo test --locked -p integration_tests --test core_api contracts::contract_v1_executes_and_survives_four_peer_native_finality_restart -- --exact --nocapture --test-threads=1`.
  It authenticates the signed NPoS/mandatory-DA genesis contract, requires
  the independently genesis-anchored native finality chain and exact deployment
  inclusion on every peer, decodes the canonical `int`
  result and persisted state on all four peers, then repeats both reads through
  a cold-restarted validator.
  The ordinary ABI V1 probe uses caller-signed gas and has no ZK trace bound.
  Its offline checks require the probe to reject both a lifecycle contract
  and a raw generic carrier before genesis signing or call preparation. Run
  `cargo test --locked -p integration_tests --test core_api -- contracts::contract_v1_probe_ contracts::contract_v1_four_validator_probe_compiles_final_syntax contracts::ivm_proved::counter_fixture_uses_real_v1_interface_and_zk_mode`
  to check the ordinary and ZK fixtures without starting validators.
  The pull-request test job sets this switch; ordinary developer runs keep the existing sandbox-skip behavior.
- Run the paid private sponsorship gate with
  `IROHA_TEST_REQUIRE_NETWORK=1 IROHA_FAIL_ON_SANDBOX_SKIP=1 cargo test --locked -p integration_tests --test core_api child_runtime_admin::private_fee_sponsor::four_validators_qualify_private_fee_sponsorship -- --exact --nocapture --test-threads=1`.
  Four validators start from a guarded signed child foundation. All four attest
  before activation. The test covers scoped funding, scheduled onboarding, exact
  payment restrictions, included rejection burns, beneficiary limits across
  revocation and rollover, concurrent submissions and cold restart. It checks
  certified input and output proofs and reconciles the custody balance at
  the same final tip on each peer. The upgrade draft binds the SHA-256 of
  the selected validator executable. The test checks it again at the end.
- Run the parent anchoring gate with two isolated network permits and
  `IROHA_TEST_NETWORK_PARALLELISM=2 IROHA_TEST_REQUIRE_NETWORK=1 IROHA_FAIL_ON_SANDBOX_SKIP=1 cargo test --locked --release -p integration_tests --test core_api child_runtime_admin::private_fee_sponsor::four_validators_anchor_private_fee_sponsorship -- --exact --include-ignored --nocapture --test-threads=1`.
  Leave network serialization unset. This case creates a four-validator
  Global parent and a signed private child with four distinct validators.
  After the paid child journey and restart, the owner pays for its alias,
  registers the signed genesis and relays each compact anchor in order.
  The test compares every parent record proof with the certified child
  decisions on all four parent peers, including after parent restart.
  The child stays idle during relay. To exercise a particular candidate,
  supply the ordinary validator via `TEST_NETWORK_BIN_IROHAD` and build the
  disposable test broker separately. An executable digest identifies a
  run. [Release admission](../docs/source/sumeragi_prebuilt_bundle.md)
  also requires independent provenance and a supported launch environment.
- The child runtime administrator gate is
  `IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test core_api child_runtime_admin::four_validators_authorize_support_activate_and_restart_child_runtime -- --exact --nocapture --test-threads=1`.
  It starts four validators from signed child-foundation genesis, rejects a foreign
  root, a consumed nonce and an uncompiled restricted-read predecessor, then
  schedules and cancels derived multisig registration through threshold certificates.
  Support from three validators lapses and support from all four activates the change.
  It verifies the certified child history on every peer before and after restart,
  then exercises the persisted rotated administrator threshold. The test requires
  actual sockets and same-candidate daemon/client artifacts. Qualification requires
  `IROHA_TEST_REQUIRE_NETWORK=1`; the shared harness's ordinary developer sandbox
  skip supplies no qualification evidence. Parent registration and anchoring remain separate gates.
- Generic ZK record/event scenarios use genuine canonical full-unshield keys and
  native wallet proofs over synthetic local trees. Generic proof verification does
  not authorize ledger execution or value movement.
  The focused filters are `proofs::submit_proof_and_query_record` in
  `queries_and_proofs`, `events::proof::proof_event_scenarios` in
  `events_and_triggers`, and `queries::proof::proof_query_scenarios` in
  `queries_and_proofs`. The mixed-backend query scenario requires
  `--features stark-network-tests`, which selects only the suite's prover and
  fixture dependencies: every daemon verifies STARK proofs, so no daemon feature
  is needed. Its negative STARK fixture corrupts an actual
  current-profile Binding proof while retaining valid framing and key material.
  All three networks have exactly four validators and retain production proof limits
  and verification deadlines. Require `IROHA_TEST_REQUIRE_NETWORK=1` and
  `IROHA_TEST_SERIALIZE_NETWORKS=1`; prebuild the same-candidate `iroha3d` and `iroha`,
  set their absolute `TEST_NETWORK_BIN_IROHAD` / `TEST_NETWORK_BIN_IROHA` paths, and
  set `IROHA_TEST_SKIP_BUILD=1`. Retain source, lockfile and artifact hashes; explicit
  binary paths alone do not attest candidate identity.
- The explicit full-capacity wallet regression is
  `cargo test --locked -p integration_tests --test queries_and_proofs proofs::full_tree_wallet::four_validator_full_tree_wallet_proof_records_reject_corruption_and_relabelling -- --exact --ignored --nocapture --test-threads=1`
  with the same mandatory-network and same-candidate artifact environment. It builds
  all 65,536 nonzero leaves, proves one actual note through the public
  `ConfidentialProver` API with one membership path, and requires the exact Verified
  record on all four validators. Native proof corruption and relabelling to a distinct
  canonical confidential-transfer key must produce Rejected records on every validator.
  The synthetic root is only a local proof statement: this test submits `VerifyProof`,
  authenticates no ledger asset root, and moves no confidential value. Native proving
  and network execution are expensive, so the scenario is explicitly ignored by default.
- The proof-backed execution rejection gate is
  `cargo test --locked -p integration_tests --test core_api contracts::ivm_proved::four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state -- --exact --ignored --nocapture --test-threads=1`
  with the same mandatory-network and same-candidate artifact environment. It
  deploys a real Kotodama counter and requires an ordinary authenticated call to
  increment it on all four validators. For empty and nonempty claimed overlays
  and different caller-supplied commitments, each peer receives a fresh
  `IvmProved` transaction signed with its exact fee quote. The response must have status
  400 and exactly one `x-iroha-reject-code` header equal to
  `PRTRY:PROVED_EXECUTION_UNAVAILABLE`. All four validators must then report the
  same Applied height for a separate barrier transaction and the counter must
  still equal one. The complete native execution relation and State-owned
  finalized anchor remain open.
- Feature flags: `telemetry` (default), `fault_injection`, `js_host_parity`, `stark-network-tests` (the opt-in STARK and ZK-ACE network suites; it adds their prover and conformance-fixture dependencies and no daemon feature, because native STARK/FRI verification is compiled into every build), and the non-shipping `privacy-release-evidence` gate. Enable with `cargo test -p integration_tests --features "<feature list>"`.
- The `js_host_parity` local test runs the Rust fetch owner, the actual Node module through the SDK's authenticated native loader, and the actual C ABI through `ctypes`. Build the current JavaScript native artifact first, then select the rebuilt host bridge directory with `IROHA_NATIVE_LIBRARY_PATH=/absolute/bridge/directory cargo test -p integration_tests --features js_host_parity --test nexus_and_streaming orchestrator_parity_across_runtimes`. `IROHA_PARITY_NODE` and `IROHA_PARITY_PYTHON` can select installed runtimes; absent or stale native artifacts fail the test. Comparisons cover payload bytes, scoreboard weights/eligibility, provider reports, receipts and native-call timing, excluding process startup.
- Norito FEC parity, missing-chunk recovery and corruption tests run in the ordinary `nexus_and_streaming` harness using its local GF(256) helpers; no optional external Reed–Solomon dependency is needed.
- Use `cargo test -p integration_tests -- --ignored --nocapture` for ignored tests in the default feature set. Check each test’s prerequisites before running it.
- Plain `cargo test` now uses Cargo's native jobserver and libtest's native thread selection; the workspace no longer serializes every developer build or test globally. Memory-constrained and release-evidence wrappers set scoped `--jobs`, `RUST_TEST_THREADS`, debug, and incremental limits only for their own runs.
- High-count integration-test suites in workspace crates use explicit grouped harnesses instead of Cargo's automatic one-file-one-binary discovery, reducing duplicate test binary linking in default workspace runs.
- Test networks run one-at-a-time by default so plain `cargo test` stays stable on WSL and memory-constrained VMs. Increase concurrency with `IROHA_TEST_NETWORK_PARALLELISM=<N>` on high-memory hosts; set `IROHA_TEST_SERIALIZE_NETWORKS=1` to force one-at-a-time startup explicitly.
- `scripts/run_full_tests.sh` now reuses the workspace-built `iroha3d`, `iroha`, and `kagami` binaries when they are available and isolates the integration-test permit directory by default.
- For WSL or memory-constrained VMs, first size WSL memory/swap/host disk headroom appropriately; use `scripts/run_full_tests.sh --wsl-safe --target-dir /tmp/iroha-wsl-tests` only when you still need a conservative local run. This mode runs non-integration workspace tests one package at a time, sets `CARGO_INCREMENTAL=0`, serializes network tests, writes resource snapshots to `<target-dir>/run_full_tests_resources.log`, and refuses to start the next Cargo step when `MemAvailable` is below `4096` MiB unless overridden with `--min-available-mib`.
- For faster local full runs, `scripts/run_full_tests.sh --fast` routes all cargo calls through `scripts/cargo_fast.sh`; add `--fast-zero-debug` and `--no-incremental` when you want the more aggressive local-throughput mode.

### Native Tides two-partition acceptance

`IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test core_api tides_native_two_partition:: -- --nocapture --test-threads=1` deploys genuine compiled Kotodama/IVM to four validator processes. One coordinator holds two logical area namespaces; this is not independent consensus roots or parallel partition execution. Finite native time schedules advance movement, combat and worker economics while no player writes or execution prover runs. One validator is stopped before the scheduled atomic unit transfer, then cold-restarted from its existing storage. The test checks both areas, exact work-budget debits, conservation, rejected-transfer rollback and replay rejection on every peer, and verifies native consensus finality against signed genesis. Use same-candidate prebuilt `iroha3d` and `iroha` via `TEST_NETWORK_BIN_IROHAD` and `TEST_NETWORK_BIN_IROHA`, with `IROHA_TEST_SKIP_BUILD=1`. Skipped network startup fails this scenario. The application's finite work counter is a prototype liability bound, not a qualified native fee settlement path, a complete RTS kernel or a live-XOR launch claim.

### Autonomous two-bank AMX acceptance

Run `python3 scripts/native_amx_network.py` from the repository root on Linux
or macOS with Python 3.11+. The nightly Sumeragi workflow runs the same command.
It builds the ordinary validator and ceremony launcher separately from the
disposable broker and crash probe. It discovers both compiled test targets,
requires all named paid scenarios and runs each AMX test individually with
`--include-ignored`. A missing case, skipped network or absent pass verdict
fails the run. The runner uses three isolated network permits and a private
temporary directory under the current user's home. Only test verdicts are
archived by CI. The local-release executables exercise the current source and
do not qualify shipping binaries.

For local runs, `python3.12 scripts/native_amx_network.py --local-release --jobs 4`
also builds the test harnesses in the daemons' profile so they can reuse warm
dependencies. The job limit applies to Cargo. The scenarios still run one at a time.

The runner also requires
`child_runtime_admin::four_validators_activate_amx_and_axt_source_receipts_then_restart`.
Four validators preserve a paid child's certified prefix while its administrators
approve the keyed kernel, the commitment cutover, AXT receipts, native AMX
capture and the paired AXT contract host in five separate actions. Each action
requires threshold approval and all four validators' support. The test checks
the host ABI and metering schedule, refuses premature and duplicate activation,
and verifies the original paid history after restart.

The issuer publishes a Space Directory manifest and uses an authenticated copy
of one stopped validator's execution archive to prove two transfers. The test
submits both spends to the deployed Kotodama contract in one paid transaction.
Every validator must certify rejection of a wrong second signature, then certify
one complete pair. A cold replay checks both permanent spend records and the
shared budget. After all four validators restart, a freshly signed transaction
carrying the same pair must fail the permanent handle counter check.

The paid `core_api` tests in `native_amx_network` require twelve actual
validators across one Global root and two independently signed bank roots. They use
distinct USD/EUR asset definitions, debit keys, and independently funded
Prepare and recovery keys for each bank. In
`autonomous_two_bank_paid_pvp_survives_all_root_restart_without_successor_traffic`,
bank B has exactly 130 fee units for one Prepare. The audit requires a zero
balance on that account and verifies the separate recovery signer and debit
for Settle across restart. Setup submits explicit owner consent and one final
Begin. The supervised daemon owns
all Prepare, Prepared, Expire and Settle carriers. Exact successful carriers,
Global decisions, paid fees and bank principal/escrow balances are verified from
independent signed-genesis pins. The fixture deliberately selects Nexus-only fees:
Global genesis commits empty PipelineGas asset/rate lists with a positive Nexus
base fee, while bank genesis commits a positive Nexus per-gas rate. Every carrier
signs the same finite Nexus-only cap. At the quiescent tips, the tests authenticate
every charged receipt, every seeded fee-account balance and the total burned supply
against the complete certified World cut. Genesis explicitly grants the test reader
the existing full-ledger read permission; HTTP/query responses alone are not evidence.
Status selection and fee verification share one bounded drain phase. A newer cut
restarts that phase only after independent authentication, without renewing its
deadline; proof and monetary failures remain fatal. Restart audits and the final
idle observation require the exact previously verified heights.
The tests currently require network qualification;
source presence and component tests do not establish this result.

The current approval representation discloses the complete World hash inventory.
Each bank therefore authors a dedicated `CanReadAllLedgerData` service role in
its own signed genesis, assigned only to its Prepare signer, and a separate
`CanManageRoles` administrative role. This explicitly privileged full-bank mode
does not qualify operation-scoped disclosure or G3 State-proof readiness. The
payer's exact direct `CanPrepareAmx` approval remains separate from both roles
and from the listener credential. Before Begin the fixture verifies the exact
role, membership and direct debit rows against the certified bank cut.

The `native_bank_read_role_revocation_preserves_debit_after_restart` case uses
actual paid role deletion and signed HTTP requests, then restarts all bank
validators at the same tip. Read access must remain denied while the separately
authenticated direct debit approval survives. It also checks that the identical
role name in the other independent bank still grants that bank's own service
read. A role administrator can delete any local role; this is existing broad
role-management authority, not recipient-scoped administration. Deleting the
last administrative role is irreversible through ordinary genesis-only issuance.
The suite includes this case under the current full-World disclosure containment gate.

Each `native_amx_network::crashes::` case commits Begin before the first Global
relay launch. Only the bank relays run during setup. One disposable Global
validator then exits at the selected publication of Bank A's Prepare.
The harness requires exit 71, an owner-only workflow ID
receipt and the expected on-disk journal state. It resumes with the ordinary
validator, checks the original identity and any retained signed wire against
the certified Prepare, and reconciles the three roots' fees and balances.
Probe timeouts report the last observed lifecycle event. The finalized
journal read and the original checkpoint retirement check must both finish
before the existing fee-drain deadline.
Each of the ten cuts uses new roots and ends without successor traffic.
After a peer restart the diagnostic status GET may lose a pooled connection.
The fixture allows one fresh GET within the same observation deadline. A second
transport failure reports both error categories and stops the read. Only a
successful response schedules proof reads. Neither a status height nor a
transport failure establishes delivery or authorizes a transaction retry.

In the healthy case, Bank B preinstalls both signing controllers. The primary
account starts with exactly one Prepare fee (130 units under the fixture's
signed schedule), and its recovery account starts with 10,000 units. The audit
requires the certified absence of Bank B's primary fee balance and an exact
Settle burn from the separate recovery account. Each signer pays once for
its successful instruction. The audit meters both carriers and rejects any
additional debit, including a paid rejection. No top-up is submitted.
The case restarts all twelve validators and the relay journals at the
final quiescent tips, rechecks the exact settlement carriers and requires no
successor blocks. The final polling round starts after the entire quiet interval
so each validator is checked again. Misaligned heights reset the interval.
Every validator reopens its own signed genesis under the
original expected hash. Service restart requires current-run HTTP readiness
and applied State on all four validators within the same 120-second deadline.
The harness polls State immediately. The first Sumeragi diagnostic is due
after ten seconds. If validator startup expires, the harness reports each
process's running flag, observed HTTP readiness, last lifecycle event and
any lost events from this restart. These observations never authorize
settlement or replace the applied State check.
Observers compare the complete signed wire digest as well as
the transaction identifier and reject a second successful Prepare or Settle.
The fee audit authenticates principal supply and checks the full inventory of
asset keys for residual escrow or an unexpected holder.
Both fee audits retry a signed definition read only for the exact HTTP 429
responses for query admission or exhausted fanout memory. They keep the same
certified cut and wait one second before signing a fresh read. The rotation
audit shares one 60-second deadline across both definitions on each root.
Size refusals, other errors and mismatched preimages fail the audit.

Cases decided by votes (paid PvP, the ten crash cuts and the refusal cases)
sign `VOTED_DECISION_EXPIRY_SECS`, which outlasts every phase deadline before
Global consumes the deciding vote. A slow host then fails at the phase that
overran instead of letting signed time pass and turning the expected Commit or
refusal into an expiry Abort. Only the silent-bank case signs a short expiry.

The refusal case gives bank B an approved debit larger than its balance. It
interrupts the resulting signed No while only two Global voters are available.
Bank A replaces its grant with changed terms after Yes. Its escrow survives
the lost quorum, the local permission change and a restart with delivery of
the certified Abort withheld. The test compares the recovered No to its
original journal bytes, then checks the bank refund, fees and final tips.

The case `signed_prepare_survives_bank_queue_refusal_partition_and_certified_abort`
holds Bank A’s first funded Prepare at ingress before its execution. The original
signed bytes must survive repeated queue refusals, a missing quorum and a restart
of the Global relay. Recovery verifies the certified bank transaction and escrow
before checking delivery of Global’s certified Abort, the refund and fees.

The case `signed_vote_survives_queue_refusal_partition_and_first_prepare_lag`
limits the Global ingress queue to one byte. It requires more complete
dispatch and non-admission journal pairs than the ambiguous dispatch limit,
all on the original signed No. It stops the ingress and one other voter,
restarts the sending bank without its route and observes the two remaining
Global voters through the signed genesis lag interval. Restoring the ordinary
validators and relay must produce a fresh certified Global block containing
only the retained vote. The test checks the exact finalized journal and Abort
before allowing the banks to receive the decision.

The silent-bank case stops all four bank B validators after
owner consent while leaving its delivery route configured. It verifies bank A's Yes on Global before
expiry, restarts the Global service before the signed time boundary, and requires
the original Abort to come from its actual paid Expire carrier below the height
deadline despite B's unavailable transport. It verifies the original escrow refund,
then restarts bank B and requires delivery of that same decision. Before the
final restart it waits for B's original authorized Prepare and its paid vote
on Global. It checks the vote against B's independently certified Prepare
block and result. A held Abort requires No. A Prepare executed first requires
Yes for the exact funded leg followed by a refund. After all three roots restart,
the test verifies Global history again and compares the original Expire block,
signed transaction bytes, execution output hash and fee receipt. No unrelated
transaction or empty block advances either test. Epoch handoff network
qualification remains separate.

The suite also runs the `sumeragi_npos_committee_transition` case
`amx_rotation::original_epoch_zero_commit_releases_paid_escrow_after_real_four_seven_four_rotation_and_restart`
with sixteen processes, four original Global voters, four candidate processes,
and two four-validator bank roots. It retains the exact fee-blocked epoch-zero
Settle bytes while authenticating three sequential boundaries at H64, H128 and
H192 (four retained seats, then seven, then four). Existing DKG custody owners
perform the ceremonies, and distinct durable customer payments supply the
required workload. Global ends at H193; no log padding, empty blocks or unrelated
successor traffic is submitted. The delayed bank restarts with both fee accounts
empty. Only the recovery account then receives the exact fees for Settle and one
replay. Both accounts must finish empty. A separately paid replay must reject,
and another bank restart must retain
the original successful carrier, execution-output hash, fee receipt and Decision.
The cold audit also requires exactly one rejection with the replay's original
signed wire. A service restart has one 120-second deadline covering peer
shutdown, process startup, Strict replay and fresh HTTP readiness. A timeout
reports the expired phase. When shutdown finished, the diagnostic includes
both elapsed times and the process running flag. Only the new server's
readiness event permits the test to continue. Shutdown must finish strictly
before that deadline to start a replacement. A ready result at the deadline
is late, including the final check after synchronous Global proof verification
or the last quiescent height observation.

The subsequent 240-second settlement deadline covers both banks. Failure
diagnostics report their certified heights, carriers and balance checks separately.
Before pausing for Prepare or Settle, setup requires exactly one unresolved
identity with at least one possible admission. A dispatch intent alone cannot
satisfy this check. The paused journal must remain unchanged.
The delayed Settle report includes the journal sequence, state, dispatch
ordinal, possible admissions and any retained signed deadline. On failure it
follows the original identity through any replacement, even before signing,
and reports the original outcome category and whether the current wire matches.
It omits transaction bytes and free-form evidence details.
This P0 isolation deliberately pauses the Global relay and is separate from the
autonomous healthy/idle-finality cases above.

Each bank must accept the authenticated Global header and result for each of
the three boundaries in order. The final fee audit checks the same signed
handoff carriers exactly once, including their heights and wire digests.
A repeated earlier boundary cannot substitute for its successor.

The rotation audit authenticates every H2-through-tip input and execution output
under finite bounds (193 Global blocks; at most ten per bank). It derives initial fee
supply from original signed-genesis mints, verifies complete `world.assets` key
and value preimages against the certified row count, and reconciles all charged
burns against supply and total inventory. The ten-block bank bound accounts for genesis, approval, original Prepare, two
funding transfers, three handoffs, original Settle and the paid replay rejection.
Bank fee accounts are reconstructed
from exact genesis funding, successful transfers and carrier fees. Global staking
custody remains under the existing native committee monetary owner; this audit
does not duplicate its executor. Ordinary query errors never establish absence.
Use a short absolute path under a trusted home directory for the Unix broker.
Every ancestor must be owned by the current user or root and must exclude
group and other writes. A private child of a shared temporary directory still
fails this check. The full socket path must fit the platform limit.

A same-source daemon, the full-World disclosure containment gate and privileged
bank roles are prerequisites. This source candidate is not network qualification
or G3 State-proof readiness.

The `sumeragi_npos_committee_transition` binary queues its live committee
scenarios before network startup. The SCCP rotation spans real one-hour epochs.
Waiting for another scenario in this binary does not consume the permit timeout
for contention with other processes. Each scenario keeps its own deadlines.

The staking cases cover validator exits,
a finality-owned slash and withdrawals on actual peers. Every genesis signs a
staking policy with a slash sink distinct from the stake escrow and a one-tenth
slash fraction. Evidence has no HTTP, CLI or instruction entry, so the fixture
acts as the offending validator's operator: it stops one separately running,
never-seated candidate process, runs the unchanged P2P stack under that
process's own transport identity and configuration, and delivers to every other
current voter two Prepare votes for the next uncommitted height, both signed
with the offender's real consensus key. The fixture signs once. It resends the
same frames only to witnesses still in the vote window that have yet to report
the conflict. The restarted candidate must serve HTTP using its retained
genesis before the fixture proceeds. No daemon has a fault control.

- `double_signing_voter_is_slashed_to_the_signed_sink_after_the_signed_delay`
  uses five processes (four bonded genesis voters and one candidate) and needs
  only the same-source `iroha3d` daemon. It requires the committed evidence
  record, the exact escrow, stake-reserve, sink and supply movement, continued
  exact-quorum finality and no second penalty.
- `three_new_stakers_expand_four_to_seven_and_certify_the_successor` runs
  four founders to height five. Three unlisted observers then start from
  signed genesis and serve the same height through Torii. They restart
  with validator capability and register their XOR bonds using signed peer
  consent. The harness checks the ceremony's `prepare-credentials.json`
  against the certified session and verifies each `admit-seat.json` proof
  before its owner submits the command. The test requires
  all seven readiness records, three votes through the activation boundary
  and five votes on the paid successor served by a new validator.
- `complete_real_xor_committee_rotates_four_to_seven_to_four` uses eight
  processes and the DKG/custody executables above. A departing seven-seat voter
  schedules its full bond for release, its operator double-signs, the pending
  principal is slashed in place, and the remainder is withdrawn only after
  certified replacement and liability expiry, followed by all-seat restarts and
  consumed-plan rejection.

Run all nine staking scenarios on Unix from the workspace root with

```bash
python3 scripts/validator_staking_network.py
```

The runner builds the optimized daemon, ceremony executable, disposable broker
and debug test harness in sequence with one Cargo job. It checks the identity
of all four executables before and after the scenarios and rejects a changed
binary. Each scenario uses its own network seed. The runner disables tracing
on the test process and uses libtest output capture so network warnings cannot
split a test name from its verdict. It runs the three cases above, retention
with five and eleven candidates, missing incumbent custody with eight candidates,
and missing target custody after successful DKG, separate pipeline gas, and
Parliament enactment of the payout lifecycle and the retail price. The runner
requires each exact test to execute and pass, uses a private temporary directory
under the user's home for broker sockets, and removes the disposable state on
exit.

For a candidate run, use a dedicated clean checkout and pass
`--require-commit "$CANDIDATE_SHA"` with the full lowercase commit ID.
Use `--target-dir` to select a private Cargo output directory. The runner
checks HEAD and Git status before the first build, after each build and
after the scenarios. It checks Cargo's source and output paths and reports
the four executable SHA-256 digests only after all nine scenarios pass.
Keep the checkout isolated throughout the run. Boundary checks cannot detect
an edit reverted between checks.

To diagnose the slash case alone with the daemon built first, run

```bash
IROHA_TEST_SKIP_BUILD=1 IROHA_TEST_REQUIRE_NETWORK=1 TEST_NETWORK_BIN_IROHAD="$PWD/target/debug/iroha3d" scripts/cargo_fast.sh --stable-local-metadata --incremental -- test -p integration_tests --test sumeragi_npos_committee_transition double_signing_voter_is_slashed -- --test-threads=1 --nocapture
```

The fixture sends credential preparation and seat admission through a voter in
the current certified committee. After the broker restart, the original genesis
peer can be an observer with no live route. Each owner signs and submits once
through the selected voter and waits for that voter's local application.

The complete rotation keeps its original deadlines: 600 seconds per progress window
and the ceremony transport and runtime bounds. On a heavily loaded host, debug-profile
daemons can miss them (they did above load 300 on a 16-core machine). Daemons built from
the same source with `--profile local-release` passed at load 550–690; the test binary
itself can stay a debug build.

No staking reward can exist on these fresh networks; both cases assert that the
node refuses to prepare a reward claim with its typed HTTP 409
`staking_preparation_refused` and the absent-entitlement reason. Retail charges,
funded conversion and claims need an authentically aged network
(`specs/staking_validator_completion.md`, "Real-network reward gate"). Found one
in a new private directory and advance it when its status says so:

```bash
python3 scripts/validator_staking_ledger.py init "$HOME/staking-ledger"
```

```bash
python3 scripts/validator_staking_ledger.py advance "$HOME/staking-ledger"
```

Each `advance` starts the four retained validators, does the work whose real
time has come, proves it survives an all-peer restart and stops them again.
`status` prints the next step and the earliest time to run `advance` again.
`verify` checks the finished ledger's evidence. The workspace holds the private keys of a loopback network;
never reuse them elsewhere.

## Fixtures

The native SoraFS repair corridor runs with
`IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test core_api sorafs_repair_ledger:: -- --nocapture`.
The SoraFS scenarios give genesis preexecution and Tokio workers explicit 32 MiB
stacks and configure a 1 GiB storage ceiling per validator through the ordinary
Nexus configuration. This bounds the local test allocation independently of the
capacity of a shared host filesystem. No extra stack environment setting is
required by the tests.
It uses four NPoS voting validators with mandatory DA, submits duplicate
reports and competing claims through different peers, revokes an active owner,
rejects stale completion, and verifies one terminal result plus byte-identical
finalized task/counter/event projections before and after a validator restart.
This is native-ledger qualification; provider storage execution, lease-expiry
timing, slash/appeal orchestration and production evidence require their own
tests and deployment runs.

The orderbook and reserve corridors use the same harness with the filters
`sorafs_orderbook_ledger::` and `sorafs_reserve_ledger::`. They bootstrap provider
ownership through the production pre-genesis configuration, then submit signed
native instructions for policy, funding and custody changes. Both check distinct
transaction races, exact authority failures, balance conservation and matching
finalized projections after a validator restart. Orderbook partial fills and
expiry, elapsed rent collection, and hardware signing remain separate coverage.

- `iroha_test_samples/build.rs` copies the canonical `fixtures/ivm/*.to` files listed in `crates/ivm/prebuilt_samples.txt` into that crate's Cargo `OUT_DIR`, together with the build profile. All consumers use `sample_ivm_path` and `ivm_build_profile_path`; sealed source trees remain read-only and no manual prebuild or source-tree output fallback is used. Fixture regeneration remains a separate compiler-owned task.
- Regenerate SoraFS gateway fixtures: `cargo run -p integration_tests --features dev-tools --bin sorafs-gateway-fixtures -- --out fixtures/sorafs_gateway`.
- Regenerate grouped `nexus_and_streaming` Norito instruction + streaming goldens:
  `cargo run -p integration_tests --features dev-tools --bin refresh_nexus_streaming_fixtures`.

## Notes
- Prepared confidential-settlement fixtures retain caller-keyed
  `FilePrivateSettlementFinality` custody alongside the original workflow journal.
  Cold one-call recovery checks the same bounded prefix record through the SDK,
  while `read_only_effects_unchanged` compares immutable context/proof artifacts,
  wallet reservations and exact journal effect identities. Authenticated pending
  prefixes may advance without authorizing another monetary effect. The evidence
  contract has no retired custody-assertion alias.
- The ignored N=3 smoke requires `atomic-private-settlement-smoke`.
  This test capability enables the common release harness and its CPU SHA3-384
  privacy proof, retaining every native proof and committee check. The ordinary
  `atomic-private-settlement-release` feature supports the explicit CPU fault,
  leakage and benchmark workloads without compiling the smoke entrypoint.
- For wallet pool reuse, build `iroha3d` from this checkout with
  `--release --features test-network-private-settlement-route-control`.
  Set `TEST_NETWORK_BIN_IROHAD_PRIVATE_SETTLEMENT_ROUTES` to its absolute path,
  `IROHA_TEST_REQUIRE_NETWORK=1`, `IROHA_TEST_SKIP_BUILD=1` and `RAYON_NUM_THREADS=8`.
  Run `cargo test --locked --release -p integration_tests --test nexus_and_streaming --features atomic-private-settlement-smoke nexus::atomic_private_settlement_localnet::atomic_private_settlement_n3_wallet_pool_reuse -- --ignored --exact --nocapture --test-threads=1`.
  On Unix this starts 16 validators and 16 separate wallet processes for five
  settlements on the same three pools. Each payment has a fresh post-Finalize
  scan to verify the append order and full frontier before change can be reused.
  Wallet steps and payment preparation retain the 300 s finality timeout and
  remaining case budget. Every finality GET, including a permitted retry after
  a typed capacity refusal, counts against the same 64 reads for that scan.
  Before the first wallet starts, all 16 validators must agree on the funded
  state at the exact activation height. Each wallet step requires the latest
  completed cut. The wallet still verifies finality and the private context
  independently. Before approving each leg the auditor waits for all four committee members
  to present the same signed view at the payment's `authority_context_height`,
  then checks each member's audited proof. Even unanimous agreement at a
  different height fails. This observation uses the original payment deadline.
  Eleven `APS_N16_V1` records report reopened wallet positions.
  Five `APS_N16_FINALIZED_V1` records report verified proofs and exactly-once
  effects. Require the test to pass after the final recipient scans the history.
  For repeated runs, set `IROHA_TEST_NETWORK_START_ATTEMPTS=1` and run the exact
  test once per empty private temporary directory with the same two binaries.
  Count every attempt, including startup failures. Record only public counters
  and closed failure categories. A failed wallet child can report its phase
  and category in `APS_N16_FAILURE_V1`. Keep its private streams out of reports.
  A context read can report `http_429`, `http_503` or `http_other` after
  admission handling. These statuses cannot establish a cause or authorize a retry.
  For a failed availability quorum, record the verified share count and the
  SDK's per-roster transport categories. Distinguish that failure from an
  auditor waiting for the quorum view or for a particular member's view.
  A transport error cannot establish whether a signed upload took effect.
- For concurrent wallet recovery use the same daemon, network settings and
  one-attempt rule. Run `cargo test --locked --release -p integration_tests --test nexus_and_streaming --features atomic-private-settlement-smoke nexus::atomic_private_settlement_localnet::atomic_private_settlement_n3_disjoint_wallet_recovery -- --ignored --exact --nocapture --test-threads=1`.
  Two wallet operations prove disjoint spends at the same cut on all three
  pools. The journal observer holds each operation after durable Prepare and
  Register. The received-note spend registers first. The change spend finalizes
  first. All 16 validators must report both registrations together, then the
  exact surviving registration, then empty locks. Each Commit must still be
  pending on every validator before submission of its Finalize. Both original
  signed Finalize carriers are retransmitted after the pair settles.
  The first pair uses a reopened recipient. A separate change payment advances
  all pools after backup and before restore. The second pair uses the restored
  recipient after catch-up. Require 18 separate wallet children, 12
  `APS_N16_V1` positions, two `APS_N16_OVERLAP_V1` and two
  `APS_N16_SURVIVOR_V1` observations, six `APS_N16_FINALIZED_V1` records and
  a successful terminal result after the destination scans all six receipts.
  Each pair shares the existing payment deadline. This exercise uses separate
  registration blocks.
- For same-block registration use the ordinary `iroha3d` built from the same
  source. Set `TEST_NETWORK_BIN_IROHAD` to its absolute path,
  `IROHA_TEST_REQUIRE_NETWORK=1`, `IROHA_TEST_SKIP_BUILD=1` and
  `IROHA_TEST_NETWORK_START_ATTEMPTS=1`. Run
  `cargo test --locked --release -p integration_tests --test nexus_and_streaming --features atomic-private-settlement-smoke nexus::atomic_private_settlement_localnet::atomic_private_settlement_padding_class_cases::pool_head::disjoint_spends_share_one_registration_block -- --ignored --exact --nocapture --test-threads=1`.
  Four Global validators and two four-voter committees run in 12 processes.
  All five bundles use the same two pools at epoch 1. Each voter must serve
  the original audited proof for its leg. Send the same signed batch once
  to each Global validator and require four full ordered acknowledgements.
  Require four distinct successful registration carriers in one certified
  block and four later finalizations using the original proofs. At each of
  the five heights, every process must return both complete frontiers under
  the same certified World root. Check the ordered receipt prefix, exact
  spent and output keys, and unchanged surviving locks as their count
  falls from 68 to 51, 34, 17 and zero.
  The fifth bundle shares one positive input. Require zero verified Prepare
  votes and four explicit refusals while the input is locked and again after
  it is spent. The committee redacts its reason. The test independently checks
  `ReplayConflict` against the certified winner's spent keys.
- For exploratory timings, keep the matching daemon, network settings and
  exact ignored-test invocation above. Substitute the appropriate selector.
  Both cases use the signed one-second cadence. The correctness cases keep
  four seconds. Count a sample only after a successful test exit.
  - With the ordinary daemon, run
    `nexus::atomic_private_settlement_localnet::atomic_private_settlement_padding_class_cases::pool_head::same_block_pool_completion_times`.
    Four `pool-head-timing` records share one origin after funding and before
    the first authenticated read. Each gives cumulative nanoseconds through
    Prepare, verified registration, receipt agreement and the authenticated
    cut on all 12 processes. The full batch includes proving and auditing
    the fifth bundle and both refusal probes. For each shared pool the batch
    rate is `4 × 10^9 / final verified_ns` completed bundles per second.
    Count each bundle once per pool. This measures one batch with sequential
    finalizations.
  - For sustained throughput, use the ordinary daemon and run
    `nexus::atomic_private_settlement_localnet::atomic_private_settlement_padding_class_cases::pool_head::sustained::sustained_same_pool_spenders`.
    Four spenders each settle four bundles in the same two pools, with one
    outstanding payment per spender. Rounds spend the activation note, a received
    note, change and a received note. Replace the last name with
    `sustained_same_pool_single_spender` for the same rounds without concurrency.
    The window runs from the first authenticated read to the last receipt verified
    by its wallet. `APS_SUSTAINED_V1` gives completed bundles per second per pool,
    `APS_SUSTAINED_BUNDLE_V1` the stages of each bundle, and
    `APS_SUSTAINED_RESOURCES_V1` the CPU time and peak memory. Every voter must refuse
    an audited payment of a spent note after each round of completions, and restored
    wallets must refuse spent notes. After the window, every process must hold the
    frontiers rebuilt from the ordered receipts, and replayed Finalize carriers must
    change nothing.
    `APS_ROUTE_TIME_V1` and `APS_ROUTE_REFUSAL_V1` total the requests, handler time and
    refusal codes of each Torii route over all validators for the same run. Handler
    times overlap, so do not add them to the wall time.
  - With the wallet recovery daemon and its authenticated observation route,
    run `nexus::atomic_private_settlement_localnet::atomic_private_settlement_n3_disjoint_wallet_times`.
    One `APS_N16_TIMING_V1` record pairs six finalization heights with SDK
    receipt times in milliseconds. The clocks start after any backup catch-up,
    authorization staging and the funded-state check, before owner setup.
    Funding and the intervening change spend have individual clocks.
    The two payments in each pair share a start time.
    The third and sixth payments use the reopened and restored wallets.
    Their clocks include the wait for the competing change payment and
    its verification. Each ends when the SDK returns the verified receipt.
    The subsequent replay, scan and shutdown checks remain mandatory.
  Compare the wallet times with 5,000 ms for diagnosis. The [registered
  performance campaign](../specs/private_settlement.md#leakage-and-performance)
  has separate workload, hardware, warmup and sampling requirements.
- The twelve-validator `registered_expiry_recovers_unpublished_payment_after_cursor_failure`
  smoke expires a funded private registration alongside public payment controls.
  While the original signer is stopped, an in-process Torii worker opens the
  parked job and cursor against a separate Core reader of that signer's frames.
  A foreign refund leaves it waiting. One byte returned to its own pool wakes
  the same task, which must refuse again without rereading the body. The worker
  stops before publication. The replacement validator authenticates history
  and completes delivery. Only the in-process worker experiences this pressure.
- To measure ordinary-account principal, build `iroha3d` from the same checkout
  with `--release --features test-network-private-settlement-route-control`.
  Set `TEST_NETWORK_BIN_IROHAD_PRIVATE_SETTLEMENT_ROUTES` to the absolute daemon
  path, `IROHA_TEST_REQUIRE_NETWORK=1`, `IROHA_TEST_SKIP_BUILD=1` and
  `IROHA_TEST_NETWORK_KEEP_DIRS=1`. Set `IROHA_ACCOUNT_SETTLEMENT_RESULT` to a
  new file in an existing private directory, then run
  `cargo test --locked --release -p integration_tests --test nexus_and_streaming --features atomic-private-settlement-smoke settlement_from_actual_debit_to_final_credit_on_sixteen_validators -- --ignored --nocapture --test-threads=1`.
  The test starts four global validators and twelve committee validators on one
  host. It queries the six ordinary endpoint balances at a global validator and
  checks the signed funding, finalization and local State publication on all
  sixteen peers. It also checks the public block bytes. Replay the publication clocks with
  `python3 scripts/private_settlement_account_timing.py "$IROHA_ACCOUNT_SETTLEMENT_RESULT"`.
- The retained benchmark session harness owns one warmed network per
  profile/topology/seed. Its control-channel, economic-vector and measurement
  boundary tests are ordinary tests under
  `nexus::atomic_private_settlement_localnet` with the
  `atomic-private-settlement-release` feature. Run that module without
  `--ignored` for the in-process checks. The ignored
  `atomic_private_settlement_real_process_benchmark_session_harness` requires
  the admitted session runner and is not a standalone one-shot benchmark.
  Both profiles use the same N+1 economic movements, including sponsor
  reimbursement; see [native_atomic_settlement.md](../specs/native_atomic_settlement.md).
- The five `nexus::atomic_private_settlement_localnet::benchmark_terminal_`
  regressions in `nexus_and_streaming` exercise the canonical Norito outcome
  envelope, typed completion deadlines, retained request identity and durable
  publication across success, failure and panic. With the
  `atomic-private-settlement-release` feature, run
  `cargo test --locked -p integration_tests --test nexus_and_streaming --features atomic-private-settlement-release benchmark_terminal_ -- --nocapture --test-threads=1`.
  These ordinary tests launch no validators. Python transport controls are in
  `scripts/tests/private_settlement_attempt_accounting_test.py`; their process
  boundaries are synthetic. Neither suite qualifies a real network or benchmark
  campaign. The complete accounting gate is specified in
  [private_settlement.md](../specs/private_settlement.md).
- `scripts/tests/private_settlement_scope_release_test.py` replays complete
  synthetic registered campaigns through the canonical accounting archive and
  release validators. It covers retained predecessor failures, exact requests,
  full-plan fail-fast closure, manifest coverage and recomputed public counts.
  Run it with the repository's ABI-23 native wheel installed in the selected
  Python environment. Missing native ownership is a failure, not a skipped gate.
- `core_api::config::startup_configuration_is_read_only_on_four_validators` reads the explicit startup configuration through native operator authentication on four validators. It requires a signed POST to `/v1/configuration` to fail with HTTP 405 and `method_not_allowed`, and verifies that the complete effective configuration remains unchanged. Runtime HTTP configuration mutation is not supported.
- The `network_functional` harness includes two offline suites.
  [Retained Kura](tests/retained_kura.rs) checks the published
  `blocks.count.norito` marker and each durable block hash. Fast inspection
  must preserve any unpublished suffix.
  [Staking genesis](tests/staking_genesis.rs) checks the signed election
  schedule, fee asset, funded validator registrations and staking custody
  for a four-validator NPoS genesis. Neither suite starts daemons.
- Canonical native Jindo actions use the default policy, then exercise signed
  future decreases and increases, malformed proofs, profile binding, atomic
  policy rollback, exact replay, and restarted-peer catch-up in
  `tests/privacy_exact12_jindo_network.rs`. Run the
  `privacy_exact12_jindo_network::canonical_jindo_actions_survive_four_peer_policy_replay_and_restart`
  selector in `network_functional` with `stark-network-tests privacy-release-evidence`.
- Canonical native Orchard and PQ-MASP proving uses the default protocol limits
  in `tests/privacy_exact12_orchard_pq_masp_network.rs`. The scenario exercises
  four-peer DA convergence, corrupted-proof rejection, stable-nullifier and
  exact transaction replay, failure atomicity, and a fresh nullifier replay
  through the restarted peer to authenticate recovered PQ state. The fixture
  builders are non-shipping and require the explicit feature. Run it with
  `IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 cargo test --locked -p integration_tests --test network_functional --features 'stark-network-tests privacy-release-evidence' privacy_exact12_orchard_pq_masp_network::canonical_orchard_and_pq_masp_actions_survive_four_peer_da_replay_and_restart -- --exact --nocapture --test-threads=1`.
- Canonical native Anonymous PGC, VeRange, Bootle/Lantern, FCMP++, and
  private-IVM proving, default protocol limits, independently corrupted proofs,
  cross-profile proof substitution, wrong statement binding, exact and
  stable-state replay, public-state atomicity, four-peer DA finality, and
  restarted-validator recovery live in `tests/privacy_exact12_retained_network.rs`.
  The same suite checks that ZK-ACE remains unavailable on every peer and that
  its production builder refuses without changing public state. Every
  available-engine setup action and proof traverses the production native
  executor path. The fixture builders are non-shipping and require the explicit
  feature. Run the enforced release gate with
  `IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 cargo test --locked -p integration_tests --test network_functional --features 'stark-network-tests privacy-release-evidence' privacy_exact12_retained_network::canonical_retained_exact12_actions_survive_four_peer_adversarial_replay_and_restart -- --exact --nocapture --test-threads=1`.
- The positive ZK-AMS/Vega acceptance suite in
  `tests/privacy_exact12_zk_ams_vega_network.rs` exercises canonical native
  proving under default protocol limits, issuer and registry governance,
  corrupted statement/proof and parameter binding rejection, exact replay,
  four-validator finality, and restarted-validator recovery. It remains an
  enforced release-evidence gate: an unavailable native relation is a failure.
  Run the combined scenario with
  `IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 cargo test --locked -p integration_tests --test network_functional --features 'stark-network-tests privacy-release-evidence' privacy_exact12_zk_ams_vega_network::canonical_zk_ams_and_vega_actions_survive_four_validator_activation_replay_and_restart -- --exact --nocapture --test-threads=1`.
- The positive ZK-X509 production-action scenario in
  `tests/privacy_exact12_zk_x509_network.rs` retains trust-anchor,
  certificate-policy and signed-CRL governance, native semantic negatives,
  exact replay, and cold-restart coverage. Its compiled profile currently
  refuses because the joint security reduction is incomplete, so the scenario
  fails before it can establish network acceptance. Resource receipts alone
  cannot satisfy that missing cryptographic construction. Run it with
  `IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 cargo test --locked -p integration_tests --test network_functional --features 'stark-network-tests privacy-release-evidence' privacy_exact12_zk_x509_network::canonical_zk_x509_action_survives_four_peer_activation_replay_and_restart -- --exact --nocapture --test-threads=1`.
- The canonical exact-12 catalog and ordinary resource-policy network scenario
  lives in `tests/privacy_exact12_activation_network.rs` in `network_functional`.
  It checks native availability without protocol registration, unauthorized and
  malformed policy updates, pending-update collision and idempotent signed replay
  without re-execution, quoted signature-bound transaction fees,
  exact future decreases and increases with three of four validators online,
  cold pending-policy recovery, and final restart/catch-up. This test does not
  claim valid privacy proof execution. Run it with
  `IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1 cargo test --locked -p integration_tests --test network_functional --features stark-network-tests privacy_exact12_activation_network::canonical_exact12_policy_updates_survive_four_peer_replay_and_restart -- --exact --nocapture --test-threads=1`.
- `tests/zk_confidential_localnet.rs` covers only the exclusion of retired
  confidential wires from the instruction registry.
- SoraNet web deploy + public DNS ALIAS/CNAME + NS/DS delegation placeholders coverage lives at `tests/soranet_web_deploy.rs`.
- The generic game-session retained-input release gate lives in
  `tests/native_game_sessions.rs` inside `core_api`. It starts four real
  validators, retains an application checkpoint and jointly certified pending
  controls through a fixed-height challenge, rejects conflicting evidence,
  resolves a withheld reveal with three validators online, and requires the
  restarted fourth validator to recover identical session bytes and dispute
  commitments. It then proves the actual RaceV1 technical-win transcript with the native
  prover, rejects altered proof bytes, submits the complete proof inside a typed
  `SettleGameSessionV1`, checks the exact proof receipt and settlement height on
  all four peers, and rejects duplicate settlement. The compiled profile stays
  unqualified; the test sets an explicit 8-MiB TxGossip frame budget and leaves
  default transaction and DA limits intact.
  Every convergence check also queries the same finalized height from each peer
  and authenticates the complete canonical block prefix from the locally generated
  signed genesis, including exact three-vote CommitQCs and application attestations.
  Each public ledger-state carrier must match that authenticated block and its
  witnessed execution post-state root. Complete game records are compared separately
  across every live peer; the witnessed root commits to the execution's changed rows.
  It uses zero stakes and never bypasses native proof admission.
  The test reserves 32-MiB stacks for its entry and runtime workers, and sets an explicit 1-GiB SORA Nexus storage budget per validator for the finite local workload.
  Finalized ledger-state observations are retained under each peer's
  `game-finality-evidence/`.
  Run with `IROHA_TEST_REQUIRE_NETWORK=1 scripts/cargo_fast.sh -- test -p integration_tests --test core_api native_game_sessions::generic_game_pending_inputs_forfeit_and_restart_four_validators -- --exact --ignored --nocapture`.
- To check paid Stock racing at 1 XOR per seat, build the test-only
  `stock_pq_validator` example and set `TEST_NETWORK_BIN_IROHAD` to its
  absolute path. Use a private temporary directory outside the checkout.
  Run `IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test core_api native_game_sessions::stock_gate::ml_dsa_stock_one_xor_four_validators -- --exact --ignored --nocapture --test-threads=1`.
  This disposable network commits a reduced root fee schedule with 0.0001
  test XOR per instruction and 0.000000005 per gas unit. It checks six paid
  game transactions, a validator restart, a separate bystander log fee and
  the winner's net gain of at least 0.95 XOR against certified balances.
  The desktop wallet can launch `desktop_wallet_enters_one_xor_four_validators`
  with the same schedule and a private approval exchange. The direct 3 XOR
  fixture keeps standard fees. Desktop deferred-delivery fixtures use the
  lower rates so the original 6 XOR award fits the wallet's claim fee cap.
  A skipped sandbox is an error in this gate. Successful execution is still
  required; source presence does not qualify authenticated state-root
  convergence or proof-backed payouts.
- To exercise a post-genesis fee change and exact rollback, use the same
  disposable `stock_pq_validator` setup with the following test.

  ```sh
  IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked --offline -p integration_tests \
    --test core_api native_game_sessions::stock_gate::custody::rollout::ml_dsa_stock_post_genesis_tariff_and_rollback \
    -- --exact --ignored --nocapture --test-threads=1
  ```

  Four permissioned ML-DSA validators start with the standard Global fee
  policy. A separate test authority changes only the instruction and gas
  rates at height 4, then restores the exact original parameter at height
  12. Both writes pay the predecessor tariff. The gate checks a 1 XOR
  Stock race, its 2 XOR payout, an untouched observer balance and an
  unrelated fee-paying transaction. The unrelated transaction also becomes
  cheaper. Every Global user shares this schedule. The test never changes
  a deployed network, proves no historical migration and grants no authority
  to lower a public tariff.

### Parliament availability-isolation corridor

The feature-isolated `sora_parliament_lifecycle_smoke` target includes
`four_validator_pending_parliament_request_never_blocks_unrelated_work_or_restart`.
Four NPoS validators run with fail-closed beacon signers and a Parliament
sortition request frozen on the far pre-boundary pulse height. Unrelated
carrier transactions keep committing on every peer past the retired
`request_height + delay` height, no global pulse appears, a restarted peer
rejoins, and the request stays pending on exactly its original slot
([ballot design](../specs/parliament_private_ballot_design.md) section 9).
It does not install a below-threshold key session and does not replace the
mandatory-NPoS corridors, which install the `test-network-parliament-signers`
beacon fixture. Sortition corridors run on a signed 128-block NPoS epoch and
compute each slot from the certified epoch length.

A pulse never creates a block ([Sumeragi](../specs/sumeragi.md)): a leader
starts pulse production only after selecting real work, and missing shares keep
that work pending. Every corridor therefore carries a transaction into each
pulse height, the mandatory pre-boundary heights and the sortition slots alike.
The below-threshold corridor carries one into its pulse height as well, so its
stall shows that one valid share does not meet the threshold of two rather than
an idle chain. Its faulty seat attests genuine custody but signs a corrupted
share; the native producer verifies its own share before retaining or
broadcasting it, so that seat contributes nothing. Protocol code carries no
fault-injection hook.

The fixture key session is an ordinary signed all-edge DKG session of exactly
four validators with threshold two. The harness owns every validator's
consensus key, so it runs the complete ceremony (signed recipient keys, signed
dealer broadcasts, all sixteen encrypted edges and their acceptances) with
`deterministic_parliament_beacon_key_record_v1`, and ordinary execution replays
that transcript when the lifecycle certificate installs it. A test daemon owns
only its seat: it reads the seat from the committed session's recipient keys,
re-derives the fixture dealers of that session and derives its one share
against the committed transcript. It never rebuilds a transcript, because
sealing an edge draws fresh randomness. Core installs a successor key only as
the session of a certified committee-transition preparation, so the rotation
corridor passes that exact session to
`deterministic_parliament_beacon_key_record_for_session_v1`.

`four_validator_certified_rotation_moves_mandatory_pulse_to_successor_session`
(`sora_parliament_committee_rotation.rs`) runs on a signed 16-block NPoS epoch.
The first boundary freezes the committee attempt for epoch 2. Inside the
preparing epoch the incumbent committee certifies the attempt's successor
transcript as the pending key, with the active bootstrap session as its
compare-and-set predecessor; a target owner binds it as the attempt's
credentials, and every target seat admits a readiness proof from its own
fixture custody. The incumbent boundary at height 32 activates the prepared
generation and the successor session together. The pulse at height 31 still
belongs to the bootstrap session; the pulse at height 47 belongs to the
successor and verifies against its replayed transcript. The four bonded
validators are the whole candidate pool, so the rotation re-keys the same
members in their election order; the uncredentialed attempt for epoch 3 is
cancelled while the rotated generation stays.

### Running the Parliament corridors

The reusable corridor support lives in `sora_parliament_lifecycle_support.rs`; it
funds registered citizens with signed transfers of the signed-genesis NPoS fee
asset. Its finality reader validates the independently constructed genesis bundle
and every contiguous embedded certificate, preserving exact four-validator,
three-vote roster authority comparisons. The corridors exercise sortition, native
pulses, public findings, epoch authorization, mandatory beacon custody and a
certified committee rotation of the beacon key.

Prebuild the same-source native `iroha3d` with `test-network-parliament-signers`
and the ordinary `iroha` CLI; point `TEST_NETWORK_BIN_IROHAD_PARLIAMENT_SIGNERS`
and `TEST_NETWORK_BIN_IROHA` to those exact artifacts. With
`IROHA_TEST_SKIP_BUILD=1 IROHA_TEST_REQUIRE_NETWORK=1 IROHA_TEST_SERIALIZE_NETWORKS=1`,
run `cargo test --locked -p integration_tests --features parliament-test-signers --test sora_parliament_lifecycle_smoke four_validator_pending_parliament_request_never_blocks_unrelated_work_or_restart -- --exact --nocapture --test-threads=1`.
`IROHA_TEST_REQUIRE_NETWORK=1` makes an unavailable network fail the target, so
sibling optional sandbox skips cannot be counted as successful qualification.
Deterministic test signers are feature isolated and are not a deployment-selected
custody provider. Source and unit-test presence do not establish successful network
qualification; each corridor must run successfully with its exact test filter.

### Native SoraFS publication lifecycle

The CLI service lifecycle fixtures use `tests/iroha_cli_storage.rs` to admit six
signed storage providers (three Hot and three Warm), their native reserves,
credit bonds and capacity before publishing service bundles. The capacity
window covers the later pin's complete ingest deadline. Setup is one quoted
native transaction; it does not inject storage state or bypass provider
eligibility. `core_api iroha_cli::soracloud_mutations_use_live_torii_control_plane`
checks deploy, upgrade, canary promotion and rollback with explicit authority
fee payment. Its service fixture retains client-encrypted state; native FHE
profile refusal remains covered by Core's dedicated security tests.

`core_api::sorafs_publication::four_peer_publication_replication_retrieval_restart_and_native_repair`
constructs four validators and three native software providers. Signed genesis
establishes admission; ordinary transfers of the actual configured fee asset fund
each distinct provider and worker account. Real reserve funding and capacity
registration precede challenged assignment/completion proofs. Only one provider receives publisher
staging, so the other two must use assignment-authorized source transport. The
scenario verifies public CID bytes, healthy restart, unavailable corrupt payload
after restart, and the production repair worker's finalized completion and readback.
It then executes the actual same-source `sorafs_cli deploy` with an independently
verified saved checkpoint, requires its complete success receipt and asset
readback, and independently challenges the resulting native completion again.
Set `TEST_NETWORK_BIN_SORAFS_CLI` to the absolute prebuilt `sorafs_cli` artifact
built with its default `cli-orchestrator` and `moderation-grpc` features. Missing CLI artifacts fail before network startup.
The publication qualification test fails if the four-validator network cannot
start; an unavailable sandbox cannot produce a passing skip.
Each provider explicitly declares and bounds two GiB for these two small pins;
the test does not preallocate that disk space.
The gateway uses a genuinely signed and acknowledged empty compliance catalog;
its configured optional HTTPS feed is not fetched by this scenario.

`core_api::sorafs_publication::replacement::four_peer_lost_copy_is_replaced_once_across_restarts`
covers the other failure: a provider loses its disk for good. Signed genesis selects
`iroha.sorafs.reliability.v1`, and the ledger places two copies on three providers. The
publisher stages bytes with the provider that is lost later, so the surviving copy already
came from a provider transfer. The fourth validator stores nothing and runs the recovery
issuer with a finite authorization for that one copy. The scenario

1. shows that an authorized issuer orders nothing while the repair is still open;
2. revokes the issuer's permission, finalizes the failed repair while the surviving provider
   is down, and shows that the issuer neither orders nor pays;
3. grants the permission again, observes one paid order for the independent spare, and
   restarts the issuer and the spare while that order is open;
4. refuses a second order that another authorized account prepared for the same loss;
5. brings the survivor back, which serves the open order to the spare and refuses the same
   request from the lost provider, and requires completion by the spare's own signer before
   any gateway routes to it;
6. reads identical bytes from the spare without the survivor and after another restart; and
7. compares every pin fee, publisher and reserve balance with the values before the loss.

The ledger records the loss together with the replacement order. From then on the lost
provider is not routed. The scenario does not stop the issuer between signing and submission,
and it cannot read reserved capacity from a node. The daemon's certified recovery test covers
the first, and the ledger's reliability tests cover the second. Set the same variables as for
the publication scenario.

`core_api::sorafs_publication::expiry::four_peer_ended_admission_gets_no_copy_source_or_route`
lets every provider admission end while a paid replacement is open. Permissions, reserves,
capacity and content stay as they are, and each refused operation succeeded or was owed just
before. Afterwards the surviving provider refuses the source request, its gateway refuses the
content, a new advert is refused, and no provider is routed. The replacement provider returns and
does not fetch the bytes. The ledger refuses a completion signed by that provider's own signer,
refuses a new paid pin, and changes no fee, reserve or order. The refusals hold after the survivor
restarts. The run waits for admissions that last 15 minutes, and it fails if setup outlasts them.
Revoking an admission before it ends needs an enacted Parliament action, so that case has only the
certified and ledger tests. Set the same variables as for the publication scenario.

The `core_api` target also contains
`sorafs_publication::da_lifecycle::four_peer_multipart_da_publication_and_cold_parity_recovery`.
Its signed multipart upload is included with paid ordinary work. The test
independently verifies finality and calls native `deploy --da-source`. It rechecks
the receipt's retained signed assignment and completion assertions and their
compact proofs against the inclusion checkpoint, including the canonical
replication order and all three provider IDs. After restarting two providers
and stopping ingress, it checks each survivor's CID lookup against the published
SoraFS manifest and recovers the original bytes using native `da-recover`. A second execution of the native CLI uses a bounded loopback
gateway that withholds one data shard and serves each remaining request from a
cold provider. This run requires an observed parity read and exact output bytes.

### Signed RS16 data availability

The Unix `sumeragi` target's
`rs16_validator_loss::four_voters_recover_signed_rows_after_exact_quorum_finality`
stops one voter before paid work, checks the surviving signers and each process's
signed row custody, then verifies fresh row acquisition after the voter restarts.
The test then stops a different voter and requires the returning voter to sign
a funded transfer. All four validators restart on their own stores before a
second transfer. Each prefix is checked against signed genesis. Peers must agree
on the decision, inputs, execution results, balances and fee burns. The test
compares certificate bytes only against the same peer's pre-restart block.
Run `rs16_validator_loss::production_committee_recovers_signed_rows_after_exact_quorum_finality`
with `--ignored --exact --test-threads=1` and set
`IROHA_RS16_QUALIFICATION_COMMITTEE` to one of 7, 10, 13, 16, 19, 22, 25, 28,
or 31 on a host provisioned for that many daemons. Each size stops all
`f = (n - 1) / 3` voters before submission. The separate
`observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality`
test holds the observer's encrypted inbound link during paid consensus work.
The Unix `rs16_last_row::observer_recovers_on_the_last_required_signed_row`
test runs a real observer on a previously applied prefix. Four validators certify
the target transaction before the observer starts its acquisition. With the
validators offline, one authenticated test peer supplies the original signed
metadata and rows. It opens the stopped validator's ticket replay ledger in
that validator's working directory. The observer's admission log must show exactly one stripe
at `k − 1`, every other stripe at `k`, and the same acquisition pending through
duplicate deliveries. The source releases only the first parity coordinate of that
stripe, so the observer must reconstruct the missing systematic row. Recovery must produce signed body custody,
application of the original certified result, and the target account in local
State. For each larger size, select
`rs16_last_row::production_committee_recovers_on_the_last_required_signed_row`
with the same committee variable and ignored-test flags as voter loss. Allow
one extra daemon for the observer. The nightly `ci/sumeragi_last_row.sh committees`
step checks all sizes with the executables pinned by the four-validator run.
Each case verifies the actual signing committee and counts every clean process
exit, including the observer restart or all returning voters. The `prove` phase
verifies the retained matrix hashes and checks all ten observer admission
histories against the Lean readiness rule. Each daemon test runs with a single
startup attempt so that a replacement network cannot hide an earlier failure.

The separately selected macOS
`rs16_repair_profile::eight_paid_blocks_meet_observer_repair_limits` measures
receiver repair on an Apple M4 Max with 128 GiB. Four validators and one
observer first apply a warm block. With the observer offline, the validators
then certify eight successive account registrations. Each pays one fee unit
and carries a distinct 16 KiB metadata string generated from its height by
a BLAKE3 stream over a 64-character alphabet. After every
validator stops, one authenticated source retains all eight original blocks
and serves them serially to the restarted observer. Each repair uses the
signed 4+2 layout, holds the terminal stripe at three admitted rows and releases
one parity row. The test requires one acquisition per block, the original
certified result, and local account absence before release and presence after
application.

The receipt prints each original payload length, metadata digest, block hash, acquisition,
observer PID/run and monotonic time from parity send to observed application.
The nearest-rank p95 must be at most 10 seconds across all eight blocks. The
test samples each daemon on both phase boundaries and a fixed 250 ms monotonic
schedule during warmup, certification and each repair, including after
application. Darwin `proc_pidinfo(PROC_PIDTASKALLINFO)` supplies the PID,
process start time and current resident bytes together. The sampler retains the
KiB granularity of Darwin `ps -o rss=` and writes receipts after the phase.
Every requested PID and lifetime must match. A sample gap over one second
invalidates the run. The error includes the measured gap, collection duration
and PIDs. The sampled RSS peak per daemon must be at most 8 GiB. Allocation
peaks between OS samples lie outside this measurement.

Two earlier diagnostics using `ps` failed the one-second sampling criterion
during certification. The first certified all eight blocks, with its last
accepted RSS sample at 9.662 seconds. Its failed interval's exact duration
was unavailable. The native sampler retains that one-second criterion along
with the original 250 ms schedule, RSS limit and release latency limit.

Select `--success-output immediate` in nextest, or `--show-output` in libtest,
to retain the receipts from a passing run.

For the Sumeragi tests, point `TEST_NETWORK_BIN_IROHAD` and
`TEST_NETWORK_BIN_IROHA` at the absolute prebuilt candidate executables.
The separate SoraFS publication test also uses `TEST_NETWORK_BIN_SORAFS_CLI`.
Set `IROHA_TEST_REQUIRE_NETWORK=1` and `IROHA_TEST_SKIP_BUILD=1`. Run each
required selection with an anchored filter and an empty-selection failure.
For example:

```sh
cargo nextest run --locked -p integration_tests --test core_api --no-tests=fail --test-threads=1 \
  -E 'test(/^sorafs_publication::da_lifecycle::four_peer_multipart_da_publication_and_cold_parity_recovery$/)'
cargo nextest run --locked -p integration_tests --test sumeragi --no-tests=fail --test-threads=1 \
  -E 'test(/^observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality$/)'
cargo nextest run --locked -p integration_tests --test sumeragi --no-tests=fail --test-threads=1 \
  -E 'test(/^rs16_last_row::observer_recovers_on_the_last_required_signed_row$/)'
cargo nextest run --locked -p integration_tests --test sumeragi --no-tests=fail --test-threads=1 \
  -E 'test(/^rs16_validator_loss::four_voters_recover_signed_rows_after_exact_quorum_finality$/)'
cargo nextest run --locked -p integration_tests --test sumeragi --run-ignored only \
  --no-tests=fail --test-threads=1 --success-output immediate \
  -E 'test(/^rs16_repair_profile::eight_paid_blocks_meet_observer_repair_limits$/)'
IROHA_RS16_QUALIFICATION_COMMITTEE=7 cargo nextest run --locked -p integration_tests \
  --test sumeragi --run-ignored only --no-tests=fail --test-threads=1 \
  -E 'test(/^rs16_validator_loss::production_committee_recovers_signed_rows_after_exact_quorum_finality$/)'
IROHA_RS16_QUALIFICATION_COMMITTEE=7 cargo nextest run --locked -p integration_tests \
  --test sumeragi --run-ignored only --no-tests=fail --test-threads=1 --success-output immediate \
  -E 'test(/^rs16_last_row::production_committee_recovers_on_the_last_required_signed_row$/)'
```

Repeat the last command independently for each larger committee.

The standard Cargo harness is also supported. Its exact filter can succeed with
zero matches. The following shell function checks discovery, the child exit,
the completed list of passing tests and the one-test summary. Worker logs can
interrupt the live status line. Successful test receipts appear in the transcript.

```sh
da_test() (
  set -eu
  target=$1
  name=$2
  shift 2
  output=$(mktemp -d)
  trap 'rm -rf "$output"' EXIT
  cargo test --locked -p integration_tests --test "$target" "$name" -- \
    --exact --list --format terse "$@" > "$output/list"
  if ! awk -v name="$name" '/: test$/ { count++; if ($0 != name ": test") bad=1 }
       END { exit !(count == 1 && !bad) }' "$output/list"; then
    cat "$output/list" >&2
    exit 1
  fi
  if ! cargo test --locked -p integration_tests --test "$target" "$name" -- \
    --exact --format pretty --color never --test-threads=1 --show-output "$@" > "$output/run"; then
    cat "$output/run" >&2
    exit 1
  fi
  cat "$output/run"
  awk -v name="$name" '
    $0 == "    " name { passed++ }
    /^test result:/ {
      summaries++
      if ($0 !~ /^test result: ok[.] 1 passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out; finished in [0-9.]+s$/) bad=1
    }
    END { exit !(passed == 1 && summaries == 1 && !bad) }' "$output/run"
)

set -e
da_test core_api sorafs_publication::da_lifecycle::four_peer_multipart_da_publication_and_cold_parity_recovery
da_test sumeragi observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality
da_test sumeragi rs16_last_row::observer_recovers_on_the_last_required_signed_row
da_test sumeragi rs16_validator_loss::four_voters_recover_signed_rows_after_exact_quorum_finality
da_test sumeragi rs16_repair_profile::eight_paid_blocks_meet_observer_repair_limits --ignored
IROHA_RS16_QUALIFICATION_COMMITTEE=7 da_test sumeragi rs16_validator_loss::production_committee_recovers_signed_rows_after_exact_quorum_finality --ignored
```


The Taira-only repair is specified in `specs/sorafs/taira_repair_v1.md`.
Its deployment identity deliberately refuses a freshly generated test network.
Focused Core tests cover the signed certificate boundary, original selection,
SoraFS initialization, preservation of existing data space state and rollback.
Retained-history replay and actual client verification across the repair remain separate.
The retired lifecycle-carrier publication scenario is removed because its action
changed an already selected immutable definition and was never deployed.

### Paid linked full return at the final block

The ignored `native_payment_network::full_return::paid_full_return_preserves_original_and_recovers_both_at_final_tip_without_new_effect` case uses four real validators. The payer's 250,000-unit original succeeds at H2; the receiver's linked full reverse succeeds at H3 with its own fee. All four processes restart at H3. Fresh signed-genesis verifiers recover both original successful inputs, a new return gateway recovers the same reverse without creating a signed carrier, and the two durable inbox identities remain once-only. Complete account snapshots establish the returned receiver principal is absent; query errors do not mean zero. The fee supply must be exactly genesis 300 minus two independently verified one-unit burns.

Use the same-source immutable daemon/core_api candidate, an isolated permit/network directory, `IROHA_TEST_NETWORK_KEEP_DIRS=1`, and `--exact --ignored --test-threads=1 --nocapture`. Workflow and inbox custody is under each retained `network.env_dir()/linked-return-workflows` directory so failures preserve the original recovery records. This test submits only the original payment and its linked reverse; it does not create successor traffic for recovery.

The ignored four-validator payment rejection control is
`native_payment_network::rejected_payment::included_rejected_payment_never_credits_customer_across_restart_and_explicit_gateway_retry`.
Use the same immutable daemon, isolated permit directory and `IROHA_TEST_NETWORK_KEEP_DIRS=1` as the native-payment cases,
then run `cargo test -p integration_tests --test core_api native_payment_network::rejected_payment:: -- --ignored --nocapture --test-threads=1`.
It authenticates an included insufficient-principal rejection at H2, restarts all validators and recovers at that final tip without credit or new work.
A missing-journal resume refuses to sign without explicit authorization. A deliberately requested fresh-gateway submit is a separate paid H3 rejected attempt: the test explicitly distinguishes read-only recovery from retry authorization and does not promise exactly-once rejection fees.

### KAGEMUSHA monetary continuation

The ignored `sumeragi` selector
`kagemusha_network_setup::continuation::execute_four_validator_monetary_continuation`
owns the same four Linux validators and stores across registration, external enrollment and
proof work, funding, settlement, and once-only payout checks after restart. Select
same-candidate `TEST_NETWORK_BIN_IROHAD` and `TEST_NETWORK_BIN_IROHA`, set
`IROHA_TEST_REQUIRE_NETWORK=1` and `IROHA_TEST_SKIP_BUILD=1`, and supply a new absolute
`KAGEMUSHA_REAL_NETWORK_CAMPAIGN` under checkout-local `target/qualification`. Keep
test-network and temporary directories under `target`; select the exact ignored test
with `--exact --ignored --nocapture --test-threads=1`. The owner creates fresh
canonical signed genesis with current chain parameters and retains its runtime-only
signer alongside the four validator owners. It completes native beacon provisioning
at H2–H5, restarts all four validators, then funds the ordinary fee buckets before
exporting that same live network's setup. Registration follows its authenticated
predecessor height. Historical genesis selection and fixed fixture signing keys
are removed from this owner.
The asset incarnation uses its lifecycle ordinal, independently of its instruction
position. Retired genesis layouts cannot be used as catalog inputs. This disposable
engineering network does not deploy to production.

The maintained [acceptance controller](../scripts/kagemusha_network_acceptance/README.md)
coordinates explicit compiler captures, the current 22-route catalog and the
six receipt-bound stages below. Its pure tests do not establish a real network
result. Actual issuer provisioning, matching native artifacts and the complete
monetary campaign remain required.

After `ready.json`, publish `registration-command.json` with schema
`iroha.kagemusha.real-network-command.v1`, phase `registration`, the exact
`setup_sha256`, `previous_sha256` of `ready.json`, canonical nonzero `scheme_id` and
`manifest_digest`, and `verifier_pack` containing its absolute `path` and `sha256`.
The native pack is independently admitted before Register/Install. `registered.json`
binds genuine finality at its recorded `certified_height` and
`registration/package/registration-source.norito`,
which the existing native registration publisher verifies before sealing. Enrollment
can obtain its registration authority before activation. This stage issues no
credential or mobile admission.

After registration, publish `issuer-command.json` bound to `registered.json`. It uses
that same command schema with phase `issuer`, `peer_index` selecting exactly one of
the four existing validators (0–3), and `configuration:{path,sha256}` selecting an
existing owner-private, single-link TOML original within the native 1 MiB config
bound. Its sole subtree is `[torii.kagemusha_enrollment]`; it cannot override peer
identities, committee, genesis, storage, listeners, or any other node settings.
Every provider must select the exact registered Scheme and installed manifest.
Private signer, middleware credential and worker-store paths remain runtime-only;
no configuration bytes or secrets are copied into the readiness receipt.

The owner stops and restarts only that peer using its existing config layers,
keys, genesis and stores, with the selected issuer subtree appended. The other
three validators remain running. Normal native startup authenticates the issuer
journal, signer, worker and transport dependencies. `issuer-ready.json` appears
only after actual Torii startup and all four validators' unchanged registration finality are
verified. This is startup evidence, not an enrollment or eligibility verdict.
Missing or failed startup retains partial state without a fallback issuer. The
owner retains this exact selection through the final full-network restart.

Next publish `funding-command.json` bound to `issuer-ready.json`. Its closed fields
are `schema`, `phase`, `setup_sha256`, `previous_sha256`, and
`target:{path,sha256}`. It selects the exact new-anchor
`iroha.kagemusha.native-load-target.v1` original. The owner verifies its setup,
scheme, asset, and manifest against registration, prepares and signs Activate
once, and retains its complete canonical versioned `SignedTransaction` wire in
`funding/activate-signed.wire`. It atomically publishes `activation-prepared.json`
after that wire is durable. This closed receipt contains `schema` equal to
`iroha.kagemusha.network-activation-prepared.v1`, `setup_sha256`,
`registration_sha256`, `funding_command_sha256`, `target_sha256`,
`transaction_hash_hex`, and `signed_transaction:{name,bytes,sha256}`. The signed
original's name is exactly `funding/activate-signed.wire`. A transaction hash alone
is insufficient because it does not bind every signature in the complete wire.

The controller delivers those exact wire bytes to the same A wallet's real
`retainActivationAttempt` call before any submission. A successful initial Native
return produces a portable UTF-8 JSON original with exactly nine string fields:
`schema` equal to `iroha.kagemusha.wallet-activation-retained.v1`, `action` equal to
`retain-activation`, `signedWireSHA256`, `signedWireBytes`, `nativeResult` equal to
`awaiting`, `entrypointHex`, `nativeReturnedTicks`, `invocation`, and `sequence`.
`entrypointHex` is the lowercase entrypoint hash Native derived from the retained wire;
the controller requires it to equal the prepared transaction's hash. Decimal strings
are canonical unsigned integers; ticks are positive and sequence is 0–9999.
Invocation preserves the driver's UUID identity. The driver emits no such receipt
for a confirmed or rejected outcome. Its command,
started/finished observations, and invocation remain independently pinned by the
controller; an activation export, host boolean, or normalized host substitute is
never a wallet-retention receipt.

Only then publish `activation-retained-command.json`, using the same command
schema, phase `activation-retained`, `setup_sha256`,
`previous_sha256` equal to the exact prepared receipt SHA-256, and
`retention:{path,sha256}` selecting the device-produced original. Those are its
only fields. The owner validates the closed receipt and exact wire hash/extent,
retains it, rechecks its original signed bytes, campaign deadline, explicit abort,
and unchanged registration height, then submits the already-signed transaction
unchanged. It never re-signs while waiting. Activation executes immediately after
registration, and funded Load immediately after activation; `funded.json` records
all three certified heights.
`funded.json` binds prepared, acknowledgment, retention, and signed-wire hashes.
This observed controller DATA is not a signature, a finality certificate, or a
physical-device qualification verdict. The software native-exchange caller uses the explicit ignored test
`native_exchange::load::activation_retention::retain_actual_a_activation_before_network_submission`.
It selects `KAGEMUSHA_NATIVE_ACTIVATION_PREPARED` and its `_SHA256`, the existing
`KAGEMUSHA_NATIVE_LOAD_TARGET` and its `_SHA256`,
`KAGEMUSHA_NATIVE_ACTIVATION_INVOCATION` (a fresh UUID), and a fresh private
`KAGEMUSHA_NATIVE_ACTIVATION_RETENTION_OUTPUT`, with the same admitted-source and
executed-setup inputs as the target producer. The selected prepared receipt sits
beside its `funding/activate-signed.wire`; paths remain under the native
qualification root. It restores the same saved `wallet-a`, checks existing
Bootstrap and activation originals, actually retains the signed attempt, and
reopens the same owner before emitting `activation-retained.json`. Its separate
`component-scope.json` declares software custody, no new payment signatures and
no physical qualification. The controller retains this scope record and the
actual successful test result; it must never treat this receipt as a phone
observation. Retaining only after activation commits does not satisfy the handshake.

`settlement-command.json` binds `funded.json` and has exactly `schema`, `phase`,
`setup_sha256`, `previous_sha256`, `exchange`, `target`, `verifier_pack`, and
`adversarial`. Each selected original uses `{path,sha256}`. `adversarial` must be
explicitly `{"kind":"none"}` or
`{"kind":"software_bad_sigma","claim":{"path":"/absolute/original","sha256":"..."}}`.
The optional software fixture must have valid model authentication, the same
payout/public binding as genuine C, only the permitted proof/receipt change, and
actual rejection by the installed verifier. It is separate from physical C's
nonexportable payment key. Genuine C's installed proof verification is mandatory
for either choice. Omitting the fixture still permits genuine settlement and
replay checks but leaves adversarial and native proof-rejection coverage false;
no missing coverage is inferred from the successful payout. The native software
exchange's exported bad-sigma original is never selected implicitly.

`confirmed-command.json` binds `settled.json` and selects `confirmation`. Commands
and originals must be bounded, owner-private, single-link regular files. Publish
complete commands atomically before exposing their final names. Existing and
partial outputs remain for inspection. Controller aborts use the explicit
`abort-command.json` setup/failure record and normal shutdown of owned peers.

The continuation reports actual network execution. Registration, controller
receipts, optional software adversarial inputs, and network settlement alone do
not establish physical enrollment or phone latency; device custody and native
consumer qualification are separately retained evidence.

The cold private one-call fixture uses the production `FilePrivateSettlementWallet` with
caller-retained runtime encryption key and bounded pending witness custody. Only explicit initial
preparation stages its three real fixture-authorized legs. Every Recover makes zero policy-open,
stage and input-reservation calls, and successful receipts trigger the production wallet's atomic
all-leg cleanup. The parent pins the exact pending ciphertext across cold children, independently
verifies native finality and the original receipt before permitting its one smaller consumed-marker
envelope, then requires every later recovery to retain identical terminal bytes. Exact file roles,
empty lock, the production 64 MiB index allowance and its two-envelope physical bound are checked;
original transaction identities and encrypted prepared artifacts remain unchanged. Deterministic
input/signature seeds remain confined to the test supplier; component tests alone do not qualify
this full-network path. The parent creates hybrid audit keys once and sends the exact original
governance and audit-policy openings through the bounded runtime-only child input. Its input
binding covers those openings; cold children never regenerate hybrid keys from fixture seeds.
The original-note component test reopens and validates those same openings in a separate process,
retains identical reservation bytes, and refuses a valid opening for another authority context
before publishing any wallet state.

### Independent-root Tides unit transport

`tides_independent_roots::tides_independent_roots_native_restart` in `core_api`
starts eight actual validators: two separate four-validator global-root networks.
It installs an immutable common world/kernel and authenticates each peer from its
signed genesis and actual H2. A pinned, bounded IVM artifact advances a unit;
export removes it irreversibly and commits an ordinary-write receipt. Native
destination validators fetch and verify that receipt, then pay ordinary fees to
import it with their existing validator identities. There is no relay wallet,
operator journal, player keeper or execution prover.

After installing finite schedules, the test issues no player writes while one
destination validator is stopped before export and restarted after import. It
checks exact HP/position/work conservation and all eight native finality views.
Post-observation duplicate delivery and a complete destination restart test the
persisted inbox. This is independent-root movement and transfer evidence, not a
full combat benchmark, execution-proof qualification or production native fee
escrow. The earlier four-validator combat test has one State and is reported
separately.

The unit prototype deliberately does not claim unconditional delivery liveness:
there is no certified destination slot reservation yet. A full 64-unit destination
or permanently exhausted 256-receipt table refuses import, leaving the source
irreversibly exported rather than duplicating it. The restart fixture provides
available capacity. Production needs reservation and retention protocols, foreign
committee handoff, and native fee funding before this can serve an open world.

Native Time matches overdue occurrences by trigger ID, not global chronological
order. The four-validator fixture therefore uses explicit pre/transfer/post IDs:
nine pre-advances per area, then transfer, then 47 post-advances per area. This
keeps the source guard at 4 HP and source unit at 98 HP at transfer; the destination
ends at 95 HP after killing its guard and completing a 60-second logical hold.
The independent-root source similarly orders eight moves before export. Its
destination grants 64 attempts for 16 successful advances, preserving the finite
24-step work allowance through temporary pre-import refusals. These fixtures do
not qualify a production chronological multi-area dispatcher or its output quotas.

Time progress currently reuses the internal SCCP Keepalive duty, its enabled
configuration and node-local generated Ed25519 credential. The consensus keys
are BLS-normal and cannot replace that credential without changing Keepalive's
authenticated signer policy. Unit-import delivery separately uses the existing
validator key and ordinary fees. No Tides execution proof is supplied; the
validator binary's unrelated background FastPQ worker may still be active.

The independent-root test requires `IROHA_TEST_NETWORK_PARALLELISM=2`,
`IROHA_TEST_SERIALIZE_NETWORKS` unset, an isolated `IROHA_TEST_NETWORK_PERMIT_DIR`
and `--test-threads=1`. Each `NetworkBuilder::build()` takes its own file permit;
the scenario's in-process serial guard does not replace those two permits. Wrong
settings fail immediately rather than hanging on the second root. The separate
four-validator fixture needs one permit and logs the SHA-256 of its exact compiled
and deployed artifact for comparison with the component benchmark.

The independent-root test stays ignored until both roots can activate game partitions
through governance and the scenario and daemon delivery worker use certified reservations.
The draft route refuses `iroha.game_partition.v1` on its own. The draftable
`iroha.runtime.native_game_capture.v1` rejects the unreserved export and import used here.

### Citizens, referenda and the escrow court

`civic_lifecycle` founds four NPoS validators whose signed genesis selects
`iroha.governance.referenda.v1` (`citizen_referenda_genesis_parameter_v1`), with TAIRA's chain ID,
address prefix, XOR definition, citizenship bond and ballot minimum. Only the notice, the voting
window and the conviction step are shorter. Neither scenario needs a Cargo feature.

`citizens_decide_and_a_court_rules_on_four_validators` sends every step as a signed transaction
and compares the six signed account reads (`/v1/gov/referenda`, `/v1/gov/parliament/attempts`,
`/v1/gov/citizenship/release`, `/v1/gov/escrows`, `/v1/gov/escrows/{escrow_id}`,
`/v1/gov/court/disputes`) of all four validators with the whole answer that the rules require:
three citizens bond and join, one asks a question, they vote, one raises her ballot, the referendum
closes, she takes her bond back, and the ballot bonds return when their locks end. Meanwhile a
sale goes to court and the escrow is split as ruled. It also covers the refusals: outsiders cannot
ask or vote, a second open question, a change of sides (and its slash), leaving while the own
question or a ballot is open, ruling without the permission, and the 401, 403 and 404 answers, also
to a key that has no account. At every stage the release read must say what the next block does
with `UnregisterCitizen`. Only the scenario's own transactions make blocks, so its heights do not
depend on the speed of the host.

```bash
IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test civic_lifecycle -- --nocapture
```

`wallet_localnet` keeps the same network up for the wallet's end-to-end script when
`IROHA_CIVIC_LOCALNET_DIR` names a private directory. It reads the account IDs to fund and the court
account from `accounts.json`, writes `network.json` when every validator serves them, makes a block
per second, and stops when a file named `stop` appears or after `IROHA_CIVIC_LOCALNET_MAX_SECS`
(two hours by default). It refuses anything but account IDs, so no wallet key can enter it. Without
the variable the test plays the script's part against itself.

```bash
IROHA_CIVIC_LOCALNET_DIR=<directory> IROHA_TEST_REQUIRE_NETWORK=1 \
  cargo test --locked -p integration_tests --test civic_lifecycle wallet_localnet -- --exact --nocapture
```

### Governed runtime activation

`governed_activation` in `core_api` drives a release addition's activation through public
interfaces only (`tests/support/governed_activation.rs`, `specs/runtime_upgrades.md`
"Lifecycle"): every validator drafts the change set from its release catalog
(`POST /v1/runtime/upgrades/draft`) and all must agree; Alice, granted
`CanProposeRuntimeChangeSet` in genesis beside the committed `runtime_upgrade_policy_v1`
notice, signs the baseline proposal the node drafts (`POST /v1/runtime/upgrades/propose`) and
opens its baseline Parliament attempt; Parliament's enactment records the change set
`Scheduled`; every node signs its support (`POST /v1/runtime/upgrades/attest/{id}`); and
signed carriers reach the effective height, where every peer must report the activation, the
successor selection and a release that executes it. There is no configuration toggle, no
injected certificate or record, and no fixture activation.

This fixture stops at Parliament approval (`ParliamentApprovalUnavailable`). The baseline
requires the Policy Jury's retired timed-OVN ballot and has no authority to bootstrap the
anonymous family. Its draft includes the G3 result service and all five World tables.
The four-validator control checks the draft and verifies that no node attests or changes
selection without approval. Run the control against a same-source `iroha3d` with
`IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test core_api governed_activation::governed_activation_reaches_parliament_and_schedules_nothing_without_it -- --exact`.

The ignored `governed_activation::four_validators_activate_the_anonymous_ballot_candidate_and_replay`
uses a separate disposable genesis grant, a four-signature candidate certificate, four
node attestations, native DKG workers and the three ballot examples. That grant authorizes
only the anonymous ballot candidate. Production ballot qualification and permission to
enact other additions remain separate requirements.

The [deployment-specific bootstrap](../specs/runtime/taira_parliament_bootstrap_v1.md)
binds a proposer and enables runtime proposals only after activation. The Core
`universal_g3_` tests use a local bootstrap certificate and compact ballot records for
three separate additions (multisig registration, C10 and runtime lifecycle). Each test
restores the same enacted G3 schedule twice to check lapse with three statements and
activation with all four. The delayed C10 case also restores three statements in a
three-height window and checks last-height activation or lapse after a policy change.
Run `cargo test --locked -p iroha_core --lib universal_g3_`
for World snapshot and block-start coverage. Real-peer enactment and ballot qualification
remain separate.
