# Makoto port note: load-attested demotion, work reports and the body store

This note lists every behavioural change of the `load-runs-on-optimizations` stream that a port
must reproduce, as rules with inputs, outputs and edge cases, with the Rust tests that pin each
rule and the captures to regenerate. It replaces the coordinator's scratch addendum to the port
list of `728dbe0610`. `specs/sumeragi.md` is normative; section numbers below refer to it.

The changes are baseline rules of Taira's fresh genesis: none has an activation height or a
compatibility path. Field layouts are those printed by `makoto_load_attestation_vectors` and
`makoto_pacemaker_wire`.

## 1. Wire and preimages (from `728dbe0610`)

- `TimeoutVote` gains a last field `loaded_since: Option<u64>`: `None` encodes as `01 00`,
  `Some(s)` as `0a 01 08 ‖ le64(s)` (vote frame 659 bytes, 661 or 670 with the field).
- `TcEntry { signer, hq, loaded_since }`: the same field appended (+2 or +11 bytes).
- `tc_digest` preimage per entry: `be32(signer) ‖ enc(hq) ‖ enc(loaded_since)` with
  `enc(None) = 00`, `enc(Some(x)) = 01 ‖ be64(x)`.
- `tmo_preimage = TAG_SIG ‖ 04 ‖ I ‖ E ‖ be64 h ‖ be64 v ‖ enc(hq)` (102 or 110 bytes);
  `load_preimage = TAG_SIG ‖ 07 ‖ I ‖ E ‖ be64 h ‖ be64 v ‖ be64 since` (109 bytes). BLS
  allowlist rows: `(04, 102, byte 101 = 00)`, `(04, 110, byte 101 = 01)`, `(07, 109)`.
- An attested timeout's `sig` is the aggregate of the timeout signature and the signer's
  `SigningKind::Load` signature over `load_preimage`; nobody can separate them.

Pinned by `crypto::tests::det_la_attestation_cannot_be_stripped`,
`det_la_malformed_load_is_rejected`, `det_la_tc_groups_by_hq_and_load`; captures: load
attestation vectors (section 8).

## 2. Load window and certificate checks (§2.1, §3.4, §6.7)

- `LOAD_WINDOW = 64`. `load_in_window(since, view) = since ≤ view ∧ view − since < 64`.
- `verify_timeout`: key lookup; `loaded_since` outside the window → `HqAboveView`; carried-QC
  shape; then one verification of the timeout message, or one aggregate verification of the
  timeout and load messages under the signer's key.
- `verify_tc`: per entry, in the structural pass before any hash or pairing, `hq ≤ view` and
  `loaded_since` within the window (else `HqAboveView`). Then entries are grouped by `hq`
  (timeout preimages) and, separately, attesting entries by `since` (load preimages), both
  ascending, in one aggregate verification. A TC has at most
  `min(q, v + 2) + min(q, v + 1, 64)` groups.
- Edge cases: `since = view − 63` is accepted, `view − 64` is refused; `since > view` is
  refused; view `0` admits only `since = 0`.

Pinned by `crypto::tests::det_la_load_outside_the_window_is_rejected`,
`adv_la_forged_tc_load_groups_are_bounded_by_the_window`; mutation MLA8.

## 3. Run, sampling and the timeout's statement (§2.1, §6.6)

- State in memory only: `run = (height, since, last)` and `load_sampled = (height, view)`.
  Nothing is persisted; a restart starts both empty.
- Sampling: at the first event with `now ≥ anchor(h, view)` while not awaiting, before that
  event is applied, sample once per `(h, view)`: loaded iff the last `Event::Work` said
  `pending = true` or the view's proposal was accepted (`t_prop` set). Loaded extends the run
  when it is at the same height with `last + 1 = view`, otherwise starts `[view, view]`;
  unloaded ends it. A missed anchor (the node left the view first) ends it.
- `build_timeout(w)`: when the run is `(h, since, w)`, attest `max(since, w − 63)`; sign the
  load preimage and aggregate it with the timeout signature. Any signing or aggregation
  failure sends the timeout without attestation.
- `RecordedTimeout` stays `(view, high_pqc)`; a timeout re-sent after a restart carries no
  attestation. A pooled timeout of the signer at a higher view, or at the same view with the
  same `hq`, makes a new one a duplicate before verification, whatever its attestation.

Pinned by `machine::tests::load_attestation::det_la_load_is_sampled_at_the_anchor`,
`det_la_run_needs_every_anchor`, `det_la_long_run_is_attested_within_the_window`,
`det_la_attestation_is_not_equivocation`,
`det_la_restart_resends_the_recorded_timeout_without_its_attestation`,
`det_la_run_is_lost_on_restart`, `pacemaker::tests::run_since_attests_at_most_the_load_window`;
mutations MLA6, MLA7, MLA8.

## 4. Header rule and demotion (§2.1)

- A fresh proposal justified by `TC(v − 1)` names
  `skipped_leaders = [L(h, x) for x < min(v, a_h) if load_count(x) > f]`, where
  `load_count(x)` counts the TC's entries whose run `[since, tc.view]` covers slot `x`:
  `run_covers(s, view, x, a) = s ≤ view ∧ a > 0 ∧ s + offset ≤ view` with `r = s mod a`,
  `t = x mod a`, `offset = t − r` if `t ≥ r` else `a − (r − t)`, and the addition checked
  (false on overflow).
- Validators recompute the list from the proposal's own justifying TC, never from their local
  `high_tc`; a mismatch in either direction is a signed defect of the proposer.
- `D_h` ranks every named member over the window `W` (no separate at-most-`f` evidence test);
  at most `f` members are demoted.
- Guarantees: a leader no honest member saw loaded is never named (a); one that `2f + 1` live
  honest holders saw loaded through the TC's view always is (b′); the band `f + 1 … 2f` depends
  on which entries the TC carries.

Pinned by `det_la_proposer_names_only_attested_leaders`,
`det_la_validator_recomputes_the_named_leaders`, `det_la_band_is_decided_by_the_carried_entries`,
`adv_la_mixed_runs_at_the_threshold`, `adv_la_equivocating_attestations_do_not_split_validity`,
`message::tests::run_covers_matches_definition`, `run_covers_does_not_overflow_for_large_periods`,
and the idle-chain tests of `machine::tests::idle_demotion`, including
`faulty_minority_on_an_idle_chain_demotes_only_the_silent_member` (n = 7: one silent and one
load-forging faulty member through an idle rotation; only the silent member is ever named or
demoted, and it is demoted once it fails a turn under load).

## 5. TC intake order (§6.7 rule 0)

For a TC from the wire or from a peer's `Status`, in this order:

1. drop if awaiting or the TC is for another height;
2. drop if `tc.view = u64::MAX` (no view follows it), without refusing the sender;
3. drop if `high_tc.view ≥ tc.view`;
4. drop if the instance differs, or if the sending peer is refused
   (`now < Peer::tc_refused_until`);
5. verify; on failure set the peer's `tc_refused_until = now + rebroadcast_interval`.

Other peers' TCs are verified as before; the refusal lapses on its own.

Pinned by `tc_of_the_last_view_is_dropped_before_verification`,
`adv_la_tc_sender_failing_verification_is_refused`; mutation MLA9.

## 6. Startup check (§2.1 (G2), §9.4)

`validate_local` refuses `build_timeout + 6 · load_delay ≥ T_base` with
`ConfigError::LoadAttestationTiming { t_base, needed }`. `load_delay` (the stated one-way
delay `Δ`) defaults to 250 ms; the node reads `load_attestation_delay_ms`.

Pinned by `pacemaker::tests::validate_local_refuses_load_attestation_timing_beyond_the_gossip_bound`;
mutation MLA10; captures: pacemaker vectors (`LoadAttestationTiming` lines).

## 7. Work reports (driver, §2.1 (G1), §12.1)

- `Event::Work { pending }` is sent only when the predicate's answer changes, at every member
  alike. An arrival or a build reports nothing by itself.
- The predicate is the payload builder's own selection over the applied state: the first 4 096
  queued inputs in admission order, global route only (an input routed to a native lane is not
  work), within `max_block_bytes` less the payload reserve, at the local clock less
  `max_clock_drift`, without inputs that expire within `refresh + S`. Work holds when the oldest
  selected input was admitted at least `S` ago (its admission time is the validation time the
  queue records on push).
- `S = gossip_period + load_delay`, `refresh = max(gossip_period, 100 ms)`
  (`WorkTiming::for_gossip`); both and `load_delay` enter the configuration fingerprint.
- Reads: after every apply; after an arrival only when no work is held and no read is
  scheduled (an arrival queues behind every resident input and cannot change the selected
  one); when the oldest selected input becomes `S` old; every `refresh` while work is
  reported. The read is the executor's lowest-priority operation and is held back while the
  core has a due `Tick` or undelivered local events (whose actions may queue a Build). An
  executor that cannot answer disables the query.

Pinned by `driver::tests::sched::work_reports_follow_the_predicate_with_slack`,
`payload::resource_contract_tests::attestable_work_is_the_global_builders_selection`,
`driver_reports_work_from_the_production_predicate`, the threaded
`actual_run_loop_reopens_transactions_before_build_and_preserves_empty_arrival` and
`actual_run_loop_retains_build_arrival_before_dispatch_turn_finishes`, and in the simulator
`sim_work_reports_follow_the_builder_selection`,
`gossiped_idle_work_never_names_a_running_honest_leader`,
`gossip_bound_names_honest_leaders_only_beyond_it`. Round-driver traces print each report as
`E <now> work 0|1`, consumed by the Makoto reducer as an event.

## 8. Body store (§7.4 body store bound): no behavioural change

The store keeps every body until its height is applied and fails closed at its cap; a full
store stops the member. §7.4 states why no deletion rule is sound under the present
certificate rules, the sound reclamation rule R, eviction at the cap, the exposure that
remains, and the unavailability-certificate extension that would close it. None of these is
implemented, so a port keeps the present behaviour.

## 9. Captures to regenerate

From this branch (`CARGO_TARGET_DIR` of the stream, `--features sim`):

- `cargo run -p iroha_sumeragi --features sim --example makoto_load_attestation_vectors -- 1 2000`
  and `-- 2 2000` (window, `tc_verdict`, `vote_verdict` and `covers` lines);
- `cargo run -p iroha_sumeragi --features sim --example makoto_pacemaker_vectors -- 1 2000`
  (including `LoadAttestationTiming`);
- `cargo run -p iroha_sumeragi --features sim --example makoto_round_driver_traces -- <dir>`
  (the round-driver traces with `work` lines);
- `cargo run -p iroha_core --example makoto_pacemaker_wire` (wire layouts).

The Makoto conformance suites' traces were generated from `98db677833`
(`.toolchain/worktrees/rust-round-traces`); they predate the work lines and the load window
and must be regenerated from this branch with the commands above.
