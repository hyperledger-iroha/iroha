# Makoto port note: load-attested demotion, work reports and the body store

This note lists every behavioural change of the `load-runs-on-optimizations` stream that a port
must reproduce, as rules with inputs, outputs and edge cases, with the Rust tests that pin each
rule and the captures to regenerate. It replaces the coordinator's scratch addendum to the port
list of `728dbe0610`. `specs/sumeragi.md` is normative; section numbers below refer to it.

The changes are baseline rules of Taira's fresh genesis: none has an activation height or a
compatibility path. Field layouts are those printed by `makoto_load_attestation_vectors` and
`makoto_pacemaker_wire`.

Every rule below is marked with one of two labels:
- **[consensus]**: it changes a wire byte, a signed preimage or a validity verdict, so a port
  must reproduce it exactly or split from the network;
- **[local]**: it changes only what this node does or when, so a port may differ in timing but
  must keep the stated guarantee.

Committee size: the first release freezes `n ≤ 31` (§3). A port for it must still implement
every [consensus] rule at every `n` up to the decode bound `MAX_COMMITTEE_SIZE = 1024`, because
validity is checked on decoded certificates whatever the committee.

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

## 2. Load window and certificate checks (§2.1, §3.4, §6.7) [consensus]

- `LOAD_WINDOW = 64`. `load_in_window(since, view) = since ≤ view ∧ view − since < 64`.
- `verify_timeout_signature`, checks in this order, the first failure returning its error:
  1. instance (`WrongInstance`);
  2. epoch (`WrongEpoch`);
  3. signer index in range (`SignerOutOfRange`);
  4. `loaded_since` within the window (`HqAboveView`);
  5. if a PrepareQC is carried: its kind is Prepare and its instance, epoch and height match
     (`HighQcMismatch`), and its view is `≤ view` (`HqAboveView`);
  6. one verification of the timeout message, or one aggregate verification of the timeout and
     load messages under the signer's key (`BadSignature`).

  `verify_timeout` adds the carried PrepareQC's own verification (`HighQcInvalid`).
- `verify_tc`, checks in this order:
  1. instance (`WrongInstance`);
  2. epoch (`WrongEpoch`);
  3. fewer than `q` entries (`TooFewSigners`), then more than `q` (`TooManySigners`);
  4. per entry, in canonical order:
     - strictly ascending signers (`UnorderedEntries`);
     - signer in range (`SignerOutOfRange`);
     - `hq ≤ view` (`HqAboveView`);
     - `loaded_since` within the window (`HqAboveView`);
  5. `high_pqc` against the maximal signed `hq`: both absent; or both present, with a Prepare of
     the same instance, epoch and height at exactly that view (`HighQcMismatch`), which itself
     verifies (`HighQcInvalid`). One present without the other is `HighQcPresence`;
  6. one aggregate verification over the entries grouped by `hq` (timeout preimages) and,
     separately, the attesting entries grouped by `since` (load preimages), both ascending
     (`BadSignature`).

  Steps 1–5 need no hash or pairing. A TC has at most `min(q, v + 2) + min(q, v + 1, 64)`
  groups.
- Edge cases: `since = view − 63` is accepted, `view − 64` is refused; `since > view` is
  refused; view `0` admits only `since = 0`.
- Reach: the window changes no naming verdict while `a_h ≤ 64` and no cost while `q ≤ 64`
  (`n ≤ 95`). It is still a validity rule at every `n` (§2.1, "Reach of the load window").

Pinned by `crypto::tests::det_la_load_outside_the_window_is_rejected`,
`adv_la_forged_tc_load_groups_are_bounded_by_the_window`; mutation MLA8.

## 3. Run, sampling and the timeout's statement (§2.1, §6.6) [local, except the signed statement]

The attestation's encoding and window are [consensus] (sections 1 and 2). When a node samples
and what run it attests are [local]: an honest node must never attest an anchor it did not
sample.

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

## 4. Header rule and demotion (§2.1) [consensus]

- A fresh proposal justified by `TC(v − 1)` names
  `skipped_leaders = [L(h, x) for x < min(v, a_h) if load_count(x) > f]`, where
  `load_count(x)` counts the TC's entries whose run `[since, tc.view]` covers slot `x`:
  `run_covers(s, view, x, a) = s ≤ view ∧ a > 0 ∧ s + offset ≤ view` with `r = s mod a`,
  `t = x mod a`, `offset = t − r` if `t ≥ r` else `a − (r − t)`, and the addition checked
  (false on overflow).
- Validators recompute the list from the proposal's own justifying TC, never from their local
  `high_tc`. A mismatch in either direction is a signed defect of the proposer: the validator
  reports `InvalidProposal{defect: SkippedLeaders}` as evidence and, when the proposal is for
  its current view, times out early (§6.2 step 7, §6.6).
- Only fresh headers are checked against the list. A re-proposal (the justifying TC has a
  `high_pqc`) is checked only for `bh == Q.block_hash` (`header_defect` returns there). Its
  header keeps the list of the fresh proposal that created the block, so a re-proposal names
  nobody new.
- `D_h` ranks every named member over the window `W` (no separate at-most-`f` evidence test);
  at most `f` members are demoted.
- Guarantees:
  - (a) A leader no honest member saw loaded is never named.
  - (b′) For one that `2f + 1` live honest holders saw loaded through the TC's view, the TC
    covers its slot more than `f` times, so it is named if the proposal justified by that TC is
    fresh. A faulty leader that gets its own block re-proposed through a PrepareQC it withheld
    is not named, and an earlier withheld lock shields a silent faulty leader of a later view.
  - The band `f + 1 … 2f` depends on which entries the TC carries.
  - With `f` honest members demoted, the faulty share of leader turns is `f/(2f + 1)` (§2.1,
    "When (G) fails").

Pinned by `det_la_proposer_names_only_attested_leaders`,
`det_la_validator_recomputes_the_named_leaders`, `det_la_band_is_decided_by_the_carried_entries`,
`adv_la_mixed_runs_at_the_threshold`, `adv_la_equivocating_attestations_do_not_split_validity`,
`message::tests::run_covers_matches_definition`, `run_covers_does_not_overflow_for_large_periods`,
and the idle-chain tests of `machine::tests::idle_demotion`, including
`faulty_minority_on_an_idle_chain_demotes_only_the_silent_member` (n = 7: one silent and one
load-forging faulty member through an idle rotation; only the silent member is ever named or
demoted, and it is demoted once it fails a turn under load).

## 5. TC intake order (§6.7 rules 0–1)

The rate limit and the order of the drops are [local]. Dropping a TC of view `u64::MAX` is
[local] as well: it decides no validity, because a proposal justified by such a TC is already a
signed defect of its proposer (§6.2 step 3, below). It is still state-visible, so Makoto drops the
same TCs: a TC of that view changes neither `high_tc` nor the lock.

For a TC from the wire or from a peer's `Status` (TCs carried in a `Status` are rate-limited in
exactly the same way), in this order:

1. drop if awaiting or the TC is for another height;
2. drop if `tc.view = u64::MAX` (no view follows it), without refusing the sender;
3. drop if `high_tc.view ≥ tc.view`;
4. drop if the instance differs, or if the sending peer is refused
   (`now < Peer::tc_refused_until`);
5. verify; on failure set the peer's `tc_refused_until = now + rebroadcast_interval`.

Other peers' TCs are verified as before; the refusal lapses on its own.

The `u64::MAX` drop is not only an intake rule. `on_verified_tc` drops a TC of view `u64::MAX`
whole, and every source of a TC reaches it:
- a TC formed locally from `q` timeouts of that view;
- one from the wire or a `Status` (rule 2 above already drops it);
- a proposal's `justify`.

It updates neither `high_tc` nor the lock, and advances nothing. A `justify` can never reach
the drop: it must be for view `w − 1 < u64::MAX`, so a justify of view `u64::MAX` is a signed
defect of the proposer before the TC handler runs (§6.2 step 3).

Pinned by `tc_of_the_last_view_is_dropped_before_verification`,
`adv_la_tc_sender_failing_verification_is_refused`; mutation MLA9.

## 6. Startup check (§2.1 (G2), §9.4) [local]

`validate_local` refuses `build_timeout + 6 · load_delay ≥ T_base` with
`ConfigError::LoadAttestationTiming { t_base, needed }`. `load_delay` (the stated one-way
delay `Δ`) defaults to 250 ms; the node reads `load_attestation_delay_ms`.

This check is not all of (G2). The full condition `build_timeout + E + A + 6Δ < T(level)`
also needs the execution time `E` and the body delivery time `A` of a full block, which are
unchecked assumptions. With every member honest, a view-0 block that executes or arrives
slower than `T(level)` gets its honest leader named and demoted (§2.1, "When (G) fails").

Pinned by `pacemaker::tests::validate_local_refuses_load_attestation_timing_beyond_the_gossip_bound`;
mutation MLA10; captures: pacemaker vectors (`LoadAttestationTiming` lines).

## 7. Work reports (driver, §2.1 (G1), §12.1) [local]

- `Event::Work { pending }` is sent only when the predicate's answer changes, at every member
  alike. An arrival or a build reports nothing by itself.
- Initial values: the core starts with `work = false` (after `Init` and after a restart); the
  driver starts with no report made, so its first predicate answer is always reported, even
  `false`.
- The predicate is the payload builder's own selection over the applied state, over the window
  the next build reads. That window is at most 4 096 queued inputs in admission order from the
  builder's sampling cursor, which any removal resets to the oldest input and which wraps to the
  front after the newest; the predicate peeks at it without moving the cursor
  (`pending_order::peek_window`). Within that window the selection is:
  - global route only (an input routed to a native lane is not work);
  - within `max_block_bytes` less the payload reserve;
  - at the local clock less `max_clock_drift`;
  - without inputs that expire within `refresh + S`.

  Work holds when the oldest selected input was admitted at least `S` ago (its admission time is
  the validation time the queue records on push).

  A port's predicate must be its own builder's selection over its own builder's next window:
  a node attests only what its own next build would propose. Different nodes' windows coincide
  only while their queues hold at most 4 096 resident inputs or their cursors are at the front
  (§2.1 (G1)).
- `S = gossip_period + load_delay`, `refresh = max(gossip_period, 100 ms)`
  (`WorkTiming::for_gossip`); both and `load_delay` enter the configuration fingerprint.
- Reads:
  - after every apply;
  - after an arrival, only when no work is held and no read is scheduled (an arrival queues
    behind every resident input and cannot change the selected one), and always while a read
    is in flight (that read may have taken the queue before the arrival and then answer that
    nothing is held);
  - when the oldest selected input becomes `S` old;
  - every `refresh` while work is reported. The read is the executor's lowest-priority operation and is held back while the
  core has a due `Tick` or undelivered local events (whose actions may queue a Build). An
  executor that cannot answer disables the query.

Pinned by `driver::tests::sched::work_reports_follow_the_predicate_with_slack`,
`an_arrival_during_a_work_read_is_read_again`,
`queue::pending_order::tests::the_attestation_window_is_the_next_build_window`,
`payload::resource_contract_tests::attestable_work_is_the_global_builders_selection`,
`driver_reports_work_from_the_production_predicate`, the threaded
`actual_run_loop_reopens_transactions_before_build_and_preserves_empty_arrival` and
`actual_run_loop_retains_build_arrival_before_dispatch_turn_finishes`, and in the simulator
`sim_work_reports_follow_the_builder_selection`,
`gossiped_idle_work_never_names_a_running_honest_leader`,
`gossip_bound_names_honest_leaders_only_beyond_it`. Round-driver traces print each report as
`E <now> work 0|1`, consumed by the Makoto reducer as an event.

## 8. Body store (§7.4 body durability and body store bound, §12.3 O2) [local]

Behaviour that changed on this branch (reviewer finding F1). It changes no wire byte and no
validity rule.
- A body the store refuses for capacity is not retried, and the persistence queue holds nothing
  behind it. The refusal is `StorageFull` carrying the store's own marker; a filesystem `ENOSPC`
  (also `StorageFull` in Rust) is an I/O fault and is retried. A port must keep the two apart. Records behind it become durable, and their effects and the
  `CommitBlock` of the height go out.
- The driver reports `LocalFault::BodyStoreFull { height, block_hash }`. Until that height is
  applied, it drops every proposal of that block and Prepare vote for it and the dissemination of
  its rows. It never delivers that block's `Executed` verdict to the core: it answers `Cancelled`
  in its place and to every later `Execute` of the block, which it does not run again, so the core
  never Prepare-votes it and does not count its execution as slow (re-review finding N6).
- It holds a block's `Executed` verdict while a write of its body is pending, and delivers it
  once the body is durable. The core reserves its Prepare only after that, because an own vote
  enters its vote pool once signed and a PrepareQC it aggregates would carry the signature.
- It holds a proposal of a block, a Prepare vote for it and the dissemination of its rows, with
  every gated effect after them, until every queued write of that block's body is resolved, also
  when no record comes between (a recorded proposal re-sent after a restart; re-review finding
  N5).
- A body write that fails at a height already pruned (a `Prune` queued or performed for it) is
  dropped: a `Prune` of its height takes its place at the head of the queue under its sequence
  number (re-review finding N1). The file store keeps one pending publication, which refuses
  every other body until a success, a capacity refusal or a prune releases it, so a port whose
  store has such a publication must release it before a body of the next height is written.
- The file store releases a refused body's prepared bytes, and a `Prune` releases a pending
  publication of its height.

A port must keep the invariant "the body of every block this node proposed or Prepare-voted is
durable before that signature leaves". It need not use this mechanism.

Not implemented, so a port keeps the present behaviour (bodies kept until their height is
applied). §7.4 points 3–6 hold the designs: Rule R with `y(b)`, eviction at a TC, and the
per-view unavailability certificate. Point 8 holds the model that checks them
(`scripts/formal/sumeragi_body_store_model.py`). The certificate is [consensus] and goes to
review before any implementation.

Pinned by `driver::persist::tests::a_failed_body_at_a_pruned_height_is_dropped`,
`a_body_refused_for_capacity_holds_nothing_behind_it`, `perform_marks_a_capacity_refusal`,
`driver::tests::body_store_full::a_full_body_store_holds_no_record_and_the_apply_frees_it`,
`a_body_failing_in_flight_behind_the_prune_of_its_height_is_dropped`,
`a_transient_fault_of_a_pruned_body_releases_the_file_store`,
`no_vote_or_proposal_of_a_refused_body_leaves`,
`signatures_and_rows_of_a_block_wait_for_its_body_write`, and
`bodies::tests::distinct_body_handles_share_one_capacity_lock_and_a_capacity_refusal_is_final`,
`explicit_retirement_releases_a_pending_publication_of_its_height`; mutations HC817–HC819 and
HC822–HC825.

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
