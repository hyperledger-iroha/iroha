"""Check that the G3 source lowering follows production control flow and rejects unknown effects."""

import importlib
from pathlib import Path
from types import MappingProxyType

import pytest


@pytest.fixture(scope="module")
def original_g3():
    """All lowering mutations share the same unmodified production source."""
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        g3 = importlib.import_module("parliament_g3_refinement")
        return g3, MappingProxyType(g3.source_items(g3.ROOT))


@pytest.mark.parametrize(("path", "before", "after", "error"), [
    ("STORAGE", '"storage/deferred_transaction.rs"', '"storage/other.rs"', "wrong G3 module owner"),
    ("STATE", "pub(crate) mod parliament_anonymous_tables;",
     '#[path = "different.rs"] pub(crate) mod parliament_anonymous_tables;', "must be unconditional"),
    ("STATE", "$($owner.$field.$method();)+", "", "expected one declaration"),
    ("STATE", "@finish $owner.$field, $method", "@finish $owner.$field, apply", "expected one declaration"),
    ("STATE", "DeferredTransaction as WorldMap", "ValueTransaction as WorldMap", "expected one declaration"),
    ("STATE", "WorldMap<'block, 'world, GovernanceAttemptId, RuntimeEnactmentReceiptV1>",
     "OtherMap<'block, 'world, GovernanceAttemptId, RuntimeEnactmentReceiptV1>", "unexpected G3 WorldMap"),
    ("DEFERRED", "#[cold]\n    #[inline(never)]\n    #[expect(",
     "#[cfg(test)]\n    #[cold]\n    #[inline(never)]\n    #[expect(",
     "must be unconditional"),
])
def test_g3_requires_the_original_deferred_storage_owner(monkeypatch, path, before, after, error):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    g3 = importlib.import_module("parliament_g3_refinement")
    file = g3.ROOT / getattr(g3, path)
    original = file.read_text()
    assert original.count(before) == 1
    read = Path.read_text

    def substitute(self, *args, **kwargs):
        if self == file:
            return original.replace(before, after)
        return read(self, *args, **kwargs)

    monkeypatch.setattr(Path, "read_text", substitute)
    with pytest.raises(ValueError, match=error):
        g3.source_items(g3.ROOT)


@pytest.mark.parametrize(("method", "before", "after"), [
    ("open_journal", "parent.transaction()", "other.transaction()"),
    ("insert_row", "self.journal_mut().insert(key, value)", "None"),
    ("drain_slot", "self.parent.take()", "self.parent.as_mut()"),
    ("drain_slot", "Self::apply_initialized(", "drop("),
    ("commit_journal", "journal.apply();", "drop(journal);"),
    ("world", "self.runtime_change_sets.apply_in_place();", "self.runtime_change_sets.apply();"),
])
def test_g3_requires_deferred_commit_before_projecting_a_write(original_g3, method, before, after):
    g3, source = original_g3
    assert source[method].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, method: source[method].replace(before, after)})


def test_g3_translation_tracks_transaction_order_and_failure_recovery(original_g3):
    g3, source = original_g3
    checked = g3.lower(source)
    assert checked == g3.OUTPUT.read_text()

    # Move the public mutation before a fallible call. A refused receipt now leaves
    # the newly applied world visible in the generated failure branch.
    admit = "results.admit(receipt).map_err(Error::Results)?;"
    apply = "self.apply_prepared();"
    reordered = source["physical"].replace(apply, "").replace(admit, f"{apply}\n    {admit}")
    changes = g3.lower({**source, "physical": reordered})
    assert changes != checked
    assert changes.index("let world := rustStateApplyPrepared h world tx") < changes.index("if !c.admitReceipt receipt")

    # Keeping the original effect child after rejection exposes arbitrary partial writes.
    fresh = "tx = state.try_transaction().map_err(PassError::Storage)?;"
    dirty = source["prepare"].replace("drop(tx);", "").replace("\n                " + fresh, "")
    changes = g3.lower({**source, "prepare": dirty})
    assert "guard h.failureChild" not in changes
    assert "let tx := { tx with record := dirty }" in changes
    assert "let tx := before\n        guard h.markingAllowed" not in changes

    terminal = "self.parliament_anonymous_attempts.apply_in_place();"
    assert source["world"].count(terminal) == 1
    missing = source["world"].replace(terminal, "")
    changes = g3.lower({**source, "world": missing})
    assert "let world := { world with terminal := tx.terminal }" not in changes
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "world": source["world"].replace(terminal, "self.parliament_anonymous_attempts.clear();")})

    # Neither a nonempty transfer nor a second commit hidden in a scratch branch
    # is a permitted, unprojected effect after table publication.
    for mutation in ("self.event_scratch.internal = self.external_event_buf;",
                     "self.parliament_anonymous_runtime_enactments.apply_in_place();"):
        recycling = "self.event_scratch.internal = self.internal_event_buf;"
        assert source["world"].count(recycling) == 1
        with pytest.raises(ValueError, match="outside the checked lowering grammar"):
            g3.lower({**source, "world": source["world"].replace(recycling, mutation)})

    missing_catalog = source["world"].replace("self.dataspace_catalog.apply();", "")
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "world": missing_catalog})

    extra = source["physical"].replace(apply, f"unchecked_publish(); {apply}")
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "physical": extra})

    # Only the transaction's pre-reserved observations may move into the block before apply.
    handoff = ".append(pending_public_lane_slash_observability);"
    assert source["prepared"].count(handoff) == 1
    substituted = source["prepared"].replace(handoff, ".append(other_observations);")
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "prepared": substituted})


@pytest.mark.parametrize(("before", "after"), [
    ("axt_next_handle_counters,", "other_counters: axt_next_handle_counters,"),
    ("world.axt_handle_counters.touched_entries()", "world.other_counters.touched_entries()"),
    ("(change.before, change.after)", "(change.after, change.before)"),
    ("before.authorization_generation() == after.authorization_generation()", "true"),
    ("after.next() > before.next()", "after.next() >= before.next()"),
    ("axt_next_handle_counters.get_mut(change.key)", "axt_next_handle_counters.get_mut(other_key)"),
    ("*next = after.next();", "*next = before.next();"),
    ("*next = after.next();", "*next = after.next(); world.apply();"),
])
def test_prepared_requires_exact_block_counter_projection(original_g3, before, after):
    g3, source = original_g3
    assert source["prepared"].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, "prepared": source["prepared"].replace(before, after)})


@pytest.mark.parametrize(("item", "before", "after"), [
    ("recognized", "TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1",
     "TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1"),
    ("recognized", "GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1",
     "TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1"),
    ("recognized", "self.plan != [0; 32]", "true"),
    ("prepare", "!= Some(*bootstrap)", ".map(|b| b.plan) != Some(bootstrap.plan)"),
    ("prepare", "tx.network_id,", "other_network,"),
])
def test_bootstrap_requires_both_recognition_and_the_deployments_exact_authority(
        original_g3, item, before, after):
    g3, source = original_g3
    assert source[item].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, item: source[item].replace(before, after)})


@pytest.mark.parametrize(("item", "before", "after"), [
    ("prepare", "sccp::authenticate(&mut tx, &attempt, id, at)?", "untrusted()"),
    ("prepare", "Effect::Sccp(approved) => approved.enact(&mut tx)?",
     "Effect::Sccp(approved) => approved.enact(&mut other)?"),
    ("store_pass", "put_governance_proposal", "put_other_proposal"),
    ("sccp_proposal", "ParliamentBallotPurposeV1::Qualified(_)", "ParliamentBallotPurposeV1::CandidateTesting(_)"),
    ("authenticate", "policy_opening(tx, attempt, certificate)?", "at"),
    ("sccp_enact", "governance::require_parliament_attempt(tx)", "Ok(())"),
    ("sccp_enact", "tx.ensure_execution_ready().map_err(PassError::Execution)?;", ""),
])
def test_sccp_branch_requires_exact_original_authority(original_g3, item, before, after):
    g3, source = original_g3
    assert source[item].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, item: source[item].replace(before, after)})


@pytest.mark.parametrize(("item", "before", "after"), [
    ("prepare", "economics::authenticate(&tx, &attempt, id, at)?", "untrusted()"),
    ("prepare", "Effect::Economic(approved) => approved.enact(&mut tx)?",
     "Effect::Economic(approved) => approved.enact(&mut other)?"),
    ("economic_qualified", "ParliamentBallotPurposeV1::Qualified(_)",
     "ParliamentBallotPurposeV1::CandidateTesting(_)"),
    ("economic_authenticate", "certificate != &attempt.build_certificate()", "false"),
    ("economic_authenticate", "height: at.height", "height: at.height + 1"),
    ("economic_activation", "Activated(h)) if h <= height", "Activated(h)) if h < height"),
    ("economic_predecessor", "=> terms.interval_ms", "=> terms.notice_ms"),
    ("economic_predecessor", "previous_ms.checked_add(gap)", "previous_ms.checked_add(0)"),
    ("economic_enact", "self.attempt, self.certificate, self.height",
     "self.attempt, other_certificate, self.height"),
    ("economic_enact", "tx.require_storage_admission().map_err(PassError::Storage)?;", ""),
    ("economic_authenticate", "attempt.validate_restored_bodies(tx.network_id())?;", ""),
    ("economic_authenticate", "sccp::policy_opening(tx, attempt, certificate)?;", ""),
    ("economic_qualified", "qualification::qualified_record().is_some()", "true"),
    ("economic_enrollment", "height > terms.cutoff", "height >= terms.cutoff"),
    ("economic_authorization", "self.action.check_enrollment(mandate, self.activated_at)", "Ok(())"),
    ("economic_authorization", "self.certificate == [0; 32]", "false"),
    ("economic_authorization", "self.predecessor != mandate.predecessor", "false"),
    ("economic_movement", "balance.checked_sub(before - after)", "balance.checked_add(before - after)"),
    ("economic_movement", "add(balance, after - before)", "Ok(after)"),
    ("economic_origin_bound", "row.currency != m.currency", "false"),
    ("economic_origin_bound", "row.predecessor != m.predecessor", "false"),
    ("economic_origin_bound", "m.rules.priority == confirmed_order_priority()", "true"),
    ("economic_origin_bound", "!confirmed && row.outcomes.filed != 0", "false"),
    ("economic_origin_bound", "Some(c) => {", "Some(_) if confirmed => false, Some(c) => {"),
    ("economic_origin_bound", "c.sealed_at <= m.starts", "c.sealed_at < m.starts"),
    ("economic_origin_bound", "c.sealed_at > m.review", "c.sealed_at > m.expires"),
    ("economic_origin_bound", "m.expires.saturating_add(1)", "m.expires.saturating_add(2)"),
    ("economic_origin_bound", "c.positive > 0", "c.positive > 1"),
    ("economic_origin_bound", "m.review.saturating_sub(c.sealed_at) < 2", "false"),
    ("economic_origin_bound", "row.validate()", "Ok(())"),
    ("economic_post", "bound(previous, m, op.mandate)?;", ""),
    ("economic_post", "order.c.mandate != op.mandate", "false"),
    ("economic_post", "before.administration != after.administration", "false"),
    ("economic_post", "administration: 0,", "administration: after.administration,"),
    ("economic_post", "order.record_outcome(&op.action, &mut row.outcomes)?;", ""),
    ("economic_post", "bound(&row, m, op.mandate)?;", "row.validate()?;"),
    ("economic_post", "after.junior_recovered", "after.recovered"),
    ("economic_post", "before.custody", "before.fees"),
    ("economic_post", "before.reserved_payouts", "0"),
    ("economic_post", "after.reserved_payouts", "0"),
    ("economic_post", "reserved_payouts: 0,", "reserved_payouts: after.reserved_payouts,"),
    ("economic_book", "self.civic_reserved > t.reserved_payouts", "false"),
    ("economic_book", "self.civic_balance", "0"),
    ("economic_book", "self.producers.len() > 1024", "false"),
    ("economic_book", "if amount == 0", "if amount > 0"),
    ("economic_book", "by_cluster != self.clusters", "false"),
    ("economic_book", "add(*total, amount)?", "Ok(amount)?"),
    ("economic_post", "t.issued", "t.reserved_issue"),
    ("economic_funding", "FundingV1::Purchase", "FundingV1::Subscribed"),
    ("economic_predecessor", "previous.motion != current.motion", "false"),
    ("economic_binds", "qualified(purpose)", "true"),
    ("economic_binds", "#[cfg(test)]", "#[cfg(not(test))]"),
    ("economic_ballots_bind", "#[cfg(test)]", ""),
    ("economic_ballots_bind", "parliament_ballot_qualified_v1()", "true"),
    ("economic_attempt_of", "canonical_decode_attempt_error(original, invalid)", "invalid()"),
    ("economic_taken", "lineage::attempt_of(world, content, earlier)?", "None"),
    ("economic_roll_of", "attempt.sequence,", "0,"),
    ("economic_filter", "take_roll = true;", "take_roll = false;"),
    ("economic_filter", "first_assembly(world, proposal).map_err(refused)?", "None"),
    ("economic_roll_range", "size < SMALLEST_ROLL_V1", "false"),
    ("economic_roll_range", "*size <= MAX_SEALED_SEATS_V1", "true"),
    ("economic_roll_quorum", "self.0 / 3", "self.0 / 2"),
    ("economic_pool", "self.0 / 3", "self.0 / 2"),
    ("economic_check_present", "present < usize::from(needed)", "false"),
    ("economic_check_present", "present > eligible", "false"),
    ("economic_check_present", "eligible.saturating_mul(2)", "0"),
    ("economic_taken", ".first()", ".last()"),
    ("economic_assembly", "attempt.body(body)", "None"),
    ("economic_filter", "!seated.contains(account)", "true"),
    ("economic_filter", "let count = eligible.len();", "let count = 1;"),
    ("economic_filter", "bond.bonded_height < started", "true"),
    ("economic_filter", "roll.binary_search(account).is_ok() &&", "true &&"),
    ("economic_filter", "roll_of(world, first)", "roll_of(world, attempt)"),
    ("economic_taken", "0..sequence", "sequence..sequence"),
    ("economic_taken", "return Ok(Some(roll));", "break;"),
    ("economic_ballots_needed", "roll.two_thirds()", "0"),
    ("economic_decided", "closure.accepted_ballots >=", "closure.accepted_ballots >"),
    ("economic_repeatable", "!decided", "true"),
    ("economic_repeatable", "closure.outcome == BallotOutcomeV1::NoQuorum", "true"),
    ("economic_repeatable", "RequestLapsed", "SortitionExhausted"),
    ("economic_window", "checked_add(MOTION_WINDOW_MS_V1)", "wrapping_add(MOTION_WINDOW_MS_V1)"),
    ("economic_later", "created_ms >", "created_ms >="),
    ("economic_retry", "created_ms >=", "created_ms >"),
    ("economic_round", "created_ms <", "created_ms <="),
    ("economic_slots", "limit.saturating_sub(1).max(1)", "limit"),
    ("economic_book", "t.junior_lost > t.junior_released", "false"),
    ("economic_successor", "next.renewal_required = self.administrator.is_some()", "next.renewal_required = false"),
    ("economic_successor", "old.path != m.path", "old.path == m.path"),
    ("economic_successor", "self.vintage.is_some()", "self.vintage.is_none()"),
    ("economic_successor", "next.vintage_superseded = true;", ""),
    ("economic_ready", "!self.renewal_required", "true"),
    ("economic_fund", "require(signer, &self.terms.manager)?;", ""),
    ("economic_fund", "Cash::Refund(owner.clone(), n)", "Cash::Refund(signer.clone(), n)"),
    ("economic_fund", "Cash::Refund(owner.clone(), n)", "Cash::Pay(owner.clone(), n)"),
    ("economic_close", "self.administrator.as_ref() == Some(signer)", "true"),
    ("economic_close", "|| service", "|| false"),
    ("economic_close", "Cash::Refund(owner, self.totals.administration)", "Cash::Pay(owner, self.totals.administration)"),
    ("economic_clear", "check_order_id(mandate.facility, row.producer, row.order)?;", ""),
    ("economic_clear", "remaining.checked_sub(fill)", "remaining.checked_add(fill)"),
    ("economic_clear", "fill > row.requested", "false"),
    ("economic_clear", "grants.values().any(|&fill| fill > 0)", "false"),
    ("economic_clear", ".checked_add(2)", ".checked_add(1)"),
    ("economic_clear", ".is_none_or(|first|", ".is_some_and(|first|"),
    ("economic_clear", "first > mandate.review", "first >= mandate.review"),
    ("economic_clear", "first >= self.policy.expires_at", "first > self.policy.expires_at"),
    ("economic_clear", "fill > 0 && row.priority == PriorityV1::Plant", "false"),
    ("economic_clear", "mandate.limits.term_blocks < 3", "mandate.limits.term_blocks < 2"),
    ("economic_clear", "height.checked_add(4)", "height.checked_add(3)"),
    ("economic_clear", "due == u64::MAX", "false"),
    ("economic_seal", "!self.administration_ready()", "false"),
    ("economic_seal", "fills.values().any(|&n| n != 0)", "false"),
    ("economic_availability", "seal.fills.get(&row.order)", "seal.fills.get(&row.receipt)"),
    ("economic_availability", "== 0", "!= 0"),
    ("economic_availability", "row.order == self.terms.facility", "false"),
    ("economic_availability", "order_taken(row.order)", "false"),
    ("economic_availability", "title_taken(row.receipt)", "title_taken(row.order)"),
    ("economic_clearing_key", "hex::encode(m.rules.priority)", "hex::encode(m.root)"),
    ("economic_titles", "std::iter::once(c.title)", "std::iter::empty()"),
    ("economic_titles", "map(|v| v.id)", "map(|v| v.condition)"),
    ("economic_encumbrances", 'key("title", id)', 'key("order", id)'),
    ("economic_paid", "self.upfront_released", "false"),
    ("economic_paid", "m.paid", "m.cancelled"),
    ("economic_retained", "self.has_paid()", "false"),
    ("economic_deadline", "self.c.schedule.first()", "self.c.schedule.last()"),
    ("economic_deadline", "first.min(self.c.title_until)", "first.max(self.c.title_until)"),
    ("economic_deadline", "deadline.min(self.quote()?.valid_until)", "deadline"),
    ("economic_guidance", "if self.vintage_superseded", "if false"),
    ("economic_guidance", "q.state", "self.brakes"),
    ("economic_guidance", "q.budget,", "self.budget,"),
    ("economic_guidance", "q.budget == 0", "false"),
    ("economic_guidance", "Some(q.reserves)", "self.reserves"),
    ("economic_guidance", "!= (self.budget", "== (self.budget"),
    ("economic_assess", "self.senior.max(self.queued)", "self.senior"),
    ("economic_assess", "self.queued > self.senior", "false"),
    ("economic_assess", "self.import_gap != 0", "false"),
    ("economic_assess", "self.cash < due", "false"),
    ("economic_assess", "self.protection < terms.protection_floor", "false"),
    ("economic_assess", "RegimeV1::Red | RegimeV1::Black => 0", "RegimeV1::Red | RegimeV1::Black => BASIS"),
    ("economic_quota", "reserves.result.credit_bp,", "BASIS,"),
    ("economic_quota", "4 * unit.pow(4)", "4 * unit.pow(3)"),
    ("economic_quarter", "budget.saturating_sub(due)", "budget"),
    ("economic_projection", "slot.proposed > close.available", "false"),
    ("economic_projection", "carry.max(initial_carry)", "carry"),
    ("economic_projection", "requested == 0 && slot.proposed > 0", "false"),
    ("economic_projection", "reserve_room(cap, slot.due, 0, slot.proposed)?", "Ok(())?"),
    ("economic_projection", "carry = close.carry", "carry = 0"),
    ("economic_schedule", "self.guidance_period(height)?", "self.period(height)?"),
    ("economic_schedule", "total != sub(c.principal, c.junior()?)?", "false"),
    ("economic_review_at", ".max()", ".min()"),
    ("economic_review_at", ".checked_sub(last)", ".checked_add(last)"),
    ("economic_review_at", ".div_ceil(2)", ".div_ceil(3)"),
    ("economic_review_at", ".max(1)", ".max(0)"),
    ("economic_calendar", ".checked_add(2)", ".checked_add(1)"),
    ("economic_calendar", "first <= self.due", "first < self.due"),
    ("economic_purpose", "row.order == c.order", "true"),
    ("economic_purpose", "row.receipt == c.title", "true"),
    ("economic_purpose", "row.producer == producer", "true"),
    ("economic_purpose", "row.priority == guidance::PriorityV1::Plant", "false"),
    ("economic_resolved", "self.undrawn == 0", "true"),
    ("economic_resolved", "StageV1::Commissioning", "StageV1::Current"),
    ("economic_counts", "fill > 0", "fill >= 0"),
    ("economic_counts", "seal.fills.len() - positive", "seal.fills.len()"),
    ("economic_award", "!c.has_commissioning_window()", "false"),
    ("economic_award", ".get(&c.producer)", ".get(&c.buyer)"),
    ("economic_award", "*group != c.cluster", "false"),
    ("economic_award", "application.receipt != c.title", "false"),
    ("economic_award", "add(c.quote_until, 1)? >= batch.policy.expires_at", "false"),
    ("economic_award", "!c.deposits.is_empty()", "false"),
    ("economic_award", "n < required", "false"),
    ("economic_reserve", "self.check_award(c, height, Some(protection))?;", ""),
    ("economic_reserve", "next.validate()?;", ""),
    ("economic_reserve", ".entry(c.producer.clone())", ".entry(c.buyer.clone())"),
    ("economic_reserve", "add(*principal, c.principal)?", "c.principal"),
    ("economic_discharge", "sub(amount, junior)?", "amount"),
    ("economic_discharge", "self.producers.get_mut(&c.producer)", "self.producers.get_mut(&c.buyer)"),
    ("economic_discharge", "*group != c.cluster", "false"),
    ("economic_discharge", "sub(*principal, amount)?", "0"),
    ("economic_discharge", "*principal == 0", "true"),
    ("economic_discharge", "self.producers.remove(&c.producer);", ""),
    ("economic_can_release", "m.sequence > self.extinguished_through", "true"),
    ("economic_enact", "tx.ensure_execution_ready().map_err(PassError::Execution)?;", ""),
])
def test_economic_guards_require_fresh_correspondence(original_g3, item, before, after):
    g3, source = original_g3
    assert source[item].count(before) == 1
    with pytest.raises(ValueError, match="outside the checked lowering grammar"):
        g3.lower({**source, item: source[item].replace(before, after)})


def test_compiled_publisher_replays_in_lean(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    importlib.import_module("parliament_g3_publication_replay").replay()


@pytest.mark.parametrize(("original", "changed"), [
    ("results.admit(receipt).map_err(Error::Results)?;",
     "let _ = results.admit(receipt).map_err(Error::Results);"),
    ("self.ensure_execution_ready().map_err(Error::Execution)?;",
     "self.ensure_execution_ready().map_err(|_| Error::Execution(ivm::ExecutionDeferral::LocalInvariantViolation.into()))?;"),
])
def test_compiled_publisher_detects_changed_refusal(monkeypatch, original, changed):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    probe = importlib.import_module("parliament_g3_publication_replay")
    read = probe.read_body

    def mutated(*args):
        method = read(*args)
        assert method.count(original) == 1
        return method.replace(original, changed)

    monkeypatch.setattr(probe, "read_body", mutated)
    with pytest.raises(ValueError, match="unexpected call order or error"):
        probe.replay()
