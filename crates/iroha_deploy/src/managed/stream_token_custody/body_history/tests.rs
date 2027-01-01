//! Genuine native predecessor plus local custody/opaque-wallet retirement controls.
//! Local reservation counting does not claim paid execution or current signing eligibility.

use super::*;
use crate::managed::native_operation::attempts::metadata;
use crate::managed::stream_token_custody::{
    bootstrap_test_support::NativeEnrollmentReads,
    renewal_tests::{Fixture, wait_until},
};
use iroha_wallet::operations::NativePreparationPhase;
use std::time::Duration;

// The predecessor has half its validity plus two seconds left at selection.
// `validity_ms` is the nominal validity. The fixture selects a longer one on a slow host, so
// requests take a share of the selected validity and waits end at the body's actual expiry.
fn ready(validity_ms: u64) -> Fixture {
    let fixture = Fixture::predecessor_with_renewal_validity(validity_ms);
    fixture.wait_renewable();
    fixture
}
fn fresh_unsigned(fixture: &Fixture) -> (UnsignedEnrollment, VerifiedStreamTokenCustodyStateV1) {
    let (checkpoint, current) = fixture.current();
    let terms = Terms::new(
        now_ms().unwrap() + fixture.policy.max_validity_ms / 4,
        &fixture.options(),
    )
    .unwrap();
    let unsigned = fixture
        .owner
        .select_renewal_unsigned(
            2,
            &fixture.policy,
            &current,
            &checkpoint,
            &terms,
            fixture.deadline(),
        )
        .unwrap();
    (unsigned, current)
}
fn retain_body(fixture: &Fixture) -> BodyHistory {
    let (unsigned, current) = fresh_unsigned(fixture);
    // The live signing turn lasts as long as the body it signs. Requests select their own
    // short intervals afterwards.
    let body_expiry = unsigned.statement.expires_at_unix_ms;
    fixture.owner.bootstrap_native_body(
        &fixture.native,
        &current,
        CustodyPurpose::Renewal(2),
        unsigned,
        body_expiry,
        &fixture.options(),
    )
}
/// Retain a request that lasts `numerator / denominator` of the selected body validity.
fn retain_request_for_share(
    fixture: &Fixture,
    history: &BodyHistory,
    (numerator, denominator): (u64, u64),
) -> Selected<Original> {
    assert!(numerator < denominator);
    retain_request(
        fixture,
        history,
        fixture.policy.max_validity_ms * numerator / denominator,
    )
}
fn retain_request(
    fixture: &Fixture,
    history: &BodyHistory,
    lifetime_ms: u64,
) -> Selected<Original> {
    let (directory, original, scope) = history.dispatch().unwrap();
    journal::explicit(
        directory,
        original,
        // A request authorization never outlives the body it dispatches.
        (now_ms().unwrap() + lifetime_ms).min(expiry(history)),
        &fixture.options(),
        &fixture.owner.wallet().unwrap(),
        scope,
    )
    .unwrap();
    history.retained_selected(&fixture.owner).unwrap()
}
fn expiry(history: &BodyHistory) -> u64 {
    history
        .bodies
        .last()
        .unwrap()
        .reservation
        .unsigned
        .statement
        .expires_at_unix_ms
}
fn reopen(fixture: &Fixture) -> BodyHistory {
    BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2))
        .unwrap()
        .unwrap()
}

#[test]
fn completed_body_and_high_water_loss_refuse_and_scope_rechecks_outer_names() {
    let _guard = crate::managed::native_test_guard();
    let fixture = ready(20_000);
    let history = retain_body(&fixture);
    let completed_original = history
        .original()
        .expect("fixture renewal must retain a signed body before completion-loss mutation");
    assert_eq!(
        history.anchor.completed,
        Some(completed_original.digest().unwrap()),
        "fixture renewal must complete before completion-loss mutation"
    );
    let reparsed = history.read_current(&fixture.owner).unwrap();
    assert!(Arc::ptr_eq(&history.root, &reparsed.root));
    assert!(Arc::ptr_eq(
        history.body_root.as_ref().unwrap(),
        reparsed.body_root.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
        &history.bodies[0].directory,
        &reparsed.bodies[0].directory
    ));
    assert_eq!(
        history.selection.digest().unwrap(),
        reparsed.selection.digest().unwrap()
    );
    drop(reparsed);
    // Ordinary crash parsing can admit Original-before-completion publication. An already
    // retained completed anchor cannot be reinterpreted as that earlier prefix.
    let completed_anchor = history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    let mut regressed = history.anchor.clone();
    regressed.completed = None;
    history
        .root
        .write_atomic(
            "anchor.nrt",
            &encode(&regressed, MAX_BODY_BYTES).unwrap(),
            PublishMode::Replace,
        )
        .unwrap();
    assert!(history.read_current(&fixture.owner).is_err());
    history
        .root
        .write_atomic("anchor.nrt", &completed_anchor, PublishMode::Replace)
        .unwrap();
    assert!(history.read_current(&fixture.owner).is_ok());
    let (body, original, scope) = history.dispatch().unwrap();
    let wire = encode(original, journal::MAX_ORIGINAL_BYTES).unwrap();
    let root_anchor = history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    let container = history.root.open_child("bodies").unwrap();
    container
        .write_atomic("unknown.nrt", b"local corruption", PublishMode::CreateNew)
        .unwrap();
    assert!(
        History::read(
            body,
            original.dispatch_purpose().unwrap(),
            original.digest().unwrap(),
            scope
        )
        .is_err()
    );
    std::fs::remove_file(container.path().join("unknown.nrt")).unwrap();
    assert!(history.read_current(&fixture.owner).is_ok());
    let selected_path = body.path().join("original.nrt");
    let held_path = fixture.temporary.path().join("held-completed-body.nrt");
    std::fs::rename(&selected_path, &held_path).unwrap();
    assert!(matches!(
        BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2)),
        Err(crate::managed::Error::Bootstrap(
            ManagedBootstrapFailure::RetainedMaterial
        ))
    ));
    assert!(history.read_current(&fixture.owner).is_err());
    assert!(!selected_path.exists());
    assert_eq!(
        history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap(),
        root_anchor
    );
    std::fs::rename(&held_path, &selected_path).unwrap();
    assert_eq!(
        body.read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap()
            .as_slice(),
        wire
    );
    let held_body = fixture.temporary.path().join("held-whole-body");
    let body_path = body.path().to_owned();
    let body_identity = body.identity().unwrap();
    #[cfg(windows)]
    {
        // Windows prevents displacement while the retained history owns this body.
        let error = std::fs::rename(&body_path, &held_body).unwrap_err();
        assert!(matches!(error.raw_os_error(), Some(5 | 32)));
        assert!(!held_body.exists());
        assert!(history.read_current(&fixture.owner).is_ok());
        drop(history);
    }
    std::fs::rename(&body_path, &held_body).unwrap();
    assert!(BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2)).is_err());
    assert!(!body_path.exists());
    std::fs::rename(&held_body, &body_path).unwrap();
    #[cfg(windows)]
    let history = reopen(&fixture);
    assert_eq!(
        history.dispatch().unwrap().0.identity().unwrap(),
        body_identity
    );
    let anchor_path = history.root.path().join("anchor.nrt");
    let held_anchor = fixture.temporary.path().join("held-anchor.nrt");
    std::fs::rename(&anchor_path, &held_anchor).unwrap();
    assert!(BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2)).is_err());
    assert!(history.read_current(&fixture.owner).is_err());
    assert!(!anchor_path.exists());
    std::fs::rename(&held_anchor, &anchor_path).unwrap();
    let original = reopen(&fixture);
    assert!(original.current_history().unwrap().last().is_none());
    assert_eq!(
        original.anchor.completed,
        Some(original.original().unwrap().digest().unwrap())
    );
}

#[test]
fn expired_request_retirement_recovers_after_actual_wallet_retirement_before_closed_record() {
    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::predecessor_with_renewal_validity(20_000);
    fixture.wait_renewable();
    let history = retain_body(&fixture);
    let old = retain_request_for_share(&fixture, &history, (1, 2));
    let account = fixture.owner.wallet().unwrap();
    let request_path = old.directory().path().join("transaction");
    let request_bytes = std::fs::read(request_path.join("preparation.json")).unwrap();
    let body_bytes = history
        .dispatch()
        .unwrap()
        .0
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    fixture.wait_body_expiry(expiry(&history));
    let mut turn = fixture.renewal_turn();
    let history = reopen(&fixture);
    let authorization = turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    let (_, current) = fixture.current();
    let mut reserved = history
        .reserve_successor(
            &fixture.owner,
            fresh_unsigned(&fixture).0,
            &current,
            authorization,
            fixture.deadline(),
        )
        .unwrap();
    assert!(reserved.has_pending());
    assert!(reserved.dispatch().is_err());
    let successor = reserved.successor(0).unwrap().unwrap();
    let active = reserved.active.take().unwrap();
    let original = reserved.bodies[0].original.as_ref().unwrap();
    let pending = active
        .history
        .prepare_unsigned_closure(
            &successor,
            authorization,
            fixture.deadline(),
            |attempt| {
                original
                    .request(attempt.terms(), attempt.observation()?, fixture.deadline())?
                    .inspect(&account, &attempt.wallet_path())
            },
            |attempt| {
                original
                    .request(attempt.terms(), attempt.observation()?, fixture.deadline())?
                    .retire(&account, attempt.directory())
            },
        )
        .unwrap();
    let failed = pending.finish(
        &successor,
        authorization,
        fixture.deadline(),
        |attempt| {
            original
                .request(attempt.terms(), attempt.observation()?, fixture.deadline())?
                .inspect(&account, &attempt.wallet_path())
        },
        |attempt| {
            original
                .request(attempt.terms(), attempt.observation()?, fixture.deadline())?
                .retire(&account, attempt.directory())?;
            Err(invalid(
                "stop after real wallet retirement before closure publication",
            ))
        },
    );
    assert!(failed.is_err());
    assert_eq!(
        old.request(fixture.deadline())
            .unwrap()
            .inspect(&account, &request_path)
            .unwrap()
            .phase(),
        NativePreparationPhase::Retired
    );
    assert!(
        metadata::test_read_component(&reserved.bodies[0].directory, None, "closed.nrt")
            .unwrap()
            .is_none()
    );
    let resumed = reopen(&fixture)
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(authorization),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert_eq!(resumed.anchor.highest, 2);
    assert_eq!(
        resumed
            .current_history()
            .unwrap()
            .cumulative_reserved_count(),
        1
    );
    assert!(resumed.current_history().unwrap().last().is_none());
    assert_eq!(
        resumed.bodies[0]
            .directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        body_bytes
    );
    assert_eq!(
        std::fs::read(request_path.join("preparation.json")).unwrap(),
        request_bytes
    );
    assert!(
        !request_path.join("payload.json").exists()
            && !request_path.join("operation.json").exists()
    );
    assert!(
        metadata::test_read_component(&resumed.bodies[0].directory, None, "closed.nrt")
            .unwrap()
            .is_some()
    );
    assert_ne!(
        resumed.original().unwrap().digest().unwrap(),
        old.digest().unwrap()
    );
    assert_eq!(fixture.native.chain.height(), 4); // Retirement itself executes no native transaction.
    // The replacement body then reaches the same paid wallet/native verifier, with the exact
    // original predecessor CAS; no synthetic completion or relaxed expiry is needed.
    let replacement = retain_request_for_share(&fixture, &resumed, (3, 4));
    let mut http = fixture.native.read_http(&fixture.owner.authority.config);
    let journal::Request::Enroll(request) = replacement.request(fixture.deadline()).unwrap() else {
        unreachable!()
    };
    account
        .prepare_stream_token_custody_enroll(
            &request,
            &replacement.directory().path().join("transaction"),
        )
        .unwrap();
    let signed = fixture
        .owner
        .verify_wallet(replacement.directory(), &replacement, fixture.deadline())
        .unwrap();
    http.finish();
    let carrier = fixture
        .native
        .bootstrap_commit(&fixture.owner.authority, &signed);
    let finalized = crate::managed::native_operation::verify_carrier(&carrier, &signed).unwrap();
    assert_eq!(finalized.height, 5);
    replacement
        .directory()
        .write_atomic(
            "carrier.nrt",
            &checkpoint_bytes(&carrier).unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    let retained = fixture
        .owner
        .retained_renewed_enrollment(2, &fixture.policy, fixture.deadline())
        .unwrap();
    let (_, current) = fixture.current();
    assert_eq!(
        current
            .current()
            .unwrap()
            .record()
            .active_enrollment
            .as_deref(),
        Some(retained.bytes())
    );
    assert_eq!(
        current
            .current()
            .unwrap()
            .control()
            .active_head
            .unwrap()
            .sequence,
        2
    );
    assert_eq!(retained.finalized().height, 5);
    assert_eq!(
        reopen(&fixture)
            .current_history()
            .unwrap()
            .cumulative_reserved_count(),
        2
    );
    assert_eq!(
        old.request(fixture.deadline())
            .unwrap()
            .inspect(&account, &request_path)
            .unwrap()
            .phase(),
        NativePreparationPhase::Retired
    );
}

#[test]
fn unused_expired_reservation_retires_without_inventing_a_wallet_or_dispatch_history() {
    let _guard = crate::managed::native_test_guard();
    let fixture = ready(8_000);
    let unsigned = fresh_unsigned(&fixture).0;
    let end = unsigned.statement.expires_at_unix_ms;
    // The live selection turn lasts as long as the body it reserves.
    let terms = Terms::new(end, &fixture.options()).unwrap();
    let history = BodyHistory::initialize(
        &fixture.owner,
        CustodyPurpose::Renewal(2),
        unsigned,
        &terms.fees,
        &SigningTurn::Explicit(&terms),
        fixture.deadline(),
    )
    .unwrap();
    assert!(history.has_pending());
    assert!(!history.root.path().join("bodies").exists());
    fixture.wait_body_expiry(end);
    let mut turn = fixture.renewal_turn();
    let authorization = turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    let (_, current) = fixture.current();
    let activated = history
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(authorization),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert!(!activated.has_pending());
    assert!(activated.original().is_none());
    assert_eq!(
        activated.bodies[0].directory.entries(2).unwrap(),
        vec![
            std::ffi::OsString::from(metadata::FILE),
            std::ffi::OsString::from("reserved.nrt")
        ]
    );
    let replacement = activated
        .reserve_successor(
            &fixture.owner,
            fresh_unsigned(&fixture).0,
            &current,
            authorization,
            fixture.deadline(),
        )
        .unwrap()
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(authorization),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert_eq!(
        replacement
            .current_history()
            .unwrap()
            .cumulative_reserved_count(),
        0
    );
    assert!(replacement.bodies[0].unused.is_some());
    assert!(replacement.bodies[0].original.is_none());
    assert!(
        metadata::test_read_component(&replacement.bodies[0].directory, None, "dispatch.nrt")
            .unwrap()
            .is_none()
    );
    assert!(
        !replacement.bodies[0]
            .directory
            .path()
            .join("attempts")
            .exists()
    );
    assert_eq!(fixture.native.chain.height(), 4);
}

#[test]
fn signed_applied_expired_body_preserves_wire_and_recovers_missing_carrier_before_current_use_refusal()
 {
    use crate::managed::stream_token_custody::renewal_tests::FixtureReads;
    let _guard = crate::managed::native_test_guard();
    let mut fixture = Fixture::predecessor_with_renewal_validity(30_000);
    fixture.wait_renewable();
    let history = retain_body(&fixture);
    let old = retain_request_for_share(&fixture, &history, (1, 2));
    let mut turn = fixture.renewal_turn();
    turn.authorize_retained(&fixture.owner, &reopen(&fixture), fixture.deadline())
        .unwrap();
    let account = fixture.owner.wallet().unwrap();
    let wallet_path = old.directory().path().join("transaction");
    let mut http = fixture.native.read_http(&fixture.owner.authority.config);
    let journal::Request::Enroll(request) = old.request(fixture.deadline()).unwrap() else {
        unreachable!()
    };
    account
        .prepare_stream_token_custody_enroll(&request, &wallet_path)
        .unwrap();
    let transaction = fixture
        .owner
        .verify_wallet(old.directory(), &old, fixture.deadline())
        .unwrap();
    http.finish();
    let wire = transaction.encode_wire_v1().unwrap();
    let body = history.bodies[0]
        .directory
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    let anchor = history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    assert_eq!(fixture.native.chain.commit(vec![transaction]), vec![true]);
    assert_eq!(fixture.native.chain.height(), 5);
    assert!(!old.directory().path().join("carrier.nrt").exists());
    fixture.wait_body_expiry(expiry(&history));
    assert!(reopen(&fixture).preserve_paid_body(&fixture.owner).unwrap());
    let result = fixture.owner.reconcile_generated_with_reads(
        &mut turn,
        fixture.deadline(),
        &FixtureReads {
            native: &fixture.native,
        },
    );
    assert!(matches!(
        result,
        Err(crate::managed::Error::Bootstrap(
            ManagedBootstrapFailure::EnrollmentExpired
        ))
    ));
    assert!(old.directory().path().join("carrier.nrt").exists());
    let retained = fixture
        .owner
        .retained_renewed_enrollment(2, &fixture.policy, fixture.deadline())
        .unwrap();
    assert_eq!(retained.finalized().height, 5);
    assert_eq!(
        fixture
            .owner
            .verify_wallet(old.directory(), &old, fixture.deadline())
            .unwrap()
            .encode_wire_v1()
            .unwrap(),
        wire
    );
    assert_eq!(
        history.bodies[0]
            .directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        body
    );
    assert_eq!(
        history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap(),
        anchor
    );
    assert_eq!(reopen(&fixture).anchor.highest, 1);
    assert!(!wallet_path.join("submission.json").exists());
    assert_eq!(fixture.native.chain.height(), 5);
}

#[test]
fn closed_body_count_carries_into_next_body_and_never_refunds_sixty_four_original_reservations() {
    use crate::managed::native_operation::authorization::DispatchAuthorization;
    let _guard = crate::managed::native_test_guard();
    let diagnostic = crate::managed::native_operation::deadline_diagnostics::Observer::begin();
    let fixture = ready(8_000);
    let history = retain_body(&fixture);
    let selected = retain_request_for_share(&fixture, &history, (1, 2));
    fixture.wait_body_expiry(expiry(&history));
    let (_, current) = fixture.current();
    diagnostic.successor();
    let mut turn = fixture.renewal_turn();
    let history = reopen(&fixture);
    let authorization = turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    let second = history
        .reserve_successor(
            &fixture.owner,
            fresh_unsigned(&fixture).0,
            &current,
            authorization,
            fixture.deadline(),
        )
        .unwrap()
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(authorization),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert_eq!(
        second
            .current_history()
            .unwrap()
            .cumulative_reserved_count(),
        1
    );
    let second_body = second.dispatch().unwrap().0.path().to_owned();
    // Exercise the shared reservation/census boundary with genuine issued origins and no wallet
    // effects. These exact finite Terms remain historical reservations even if the body expires
    // during this local stress control; no callback may turn them into a paid dispatch.
    let terms = authorization
        .terms(fixture.deadline(), Some(expiry(&second)))
        .unwrap_or_else(|error| {
            panic!(
                "cumulative reservation Terms refusal: {error:?}; after_failure_now={:?}; body_expiry={}; epoch_requested_deadline={}; epoch_signing_deadline={}",
                now_ms(),
                expiry(&second),
                authorization.lease().epoch.terms.requested_deadline_unix_ms,
                authorization.lease().epoch.terms.signing_deadline_unix_ms,
            )
        });
    let mut previous = second
        .current_history()
        .unwrap()
        .reserve(
            second.dispatch().unwrap().0,
            authorization.origin().unwrap(),
            terms.clone(),
        )
        .unwrap();
    for _ in 0..62 {
        diagnostic.replacement();
        let history = reopen(&fixture);
        let mut next_turn = fixture.renewal_turn();
        let live = next_turn
            .authorize_retained(&fixture.owner, &history, fixture.deadline())
            .unwrap();
        let (directory, _, _) = history.dispatch().unwrap();
        let next = history
            .current_history()
            .unwrap()
            .reserve(directory, live.origin().unwrap(), terms.clone())
            .unwrap();
        attempts::retire_missing(&previous, &next).unwrap();
        previous = next;
    }
    diagnostic.final_checks();
    let history = reopen(&fixture);
    assert_eq!(
        history.current_history().unwrap().reserved_attempt_count(),
        63
    );
    assert_eq!(
        history
            .current_history()
            .unwrap()
            .cumulative_reserved_count(),
        64
    );
    let before = history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    let before_names = PrivateDirectory::open_exact(&second_body)
        .unwrap()
        .open_child("attempts")
        .unwrap()
        .entries(64)
        .unwrap();
    let mut final_turn = fixture.renewal_turn();
    let live = final_turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    assert!(matches!(
        history.current_history().unwrap().reserve(
            history.dispatch().unwrap().0,
            live.origin().unwrap(),
            terms
        ),
        Err(crate::managed::Error::Bootstrap(
            ManagedBootstrapFailure::EpochLimit
        ))
    ));
    assert_eq!(
        history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap(),
        before
    );
    assert_eq!(
        PrivateDirectory::open_exact(&second_body)
            .unwrap()
            .open_child("attempts")
            .unwrap()
            .entries(64)
            .unwrap(),
        before_names
    );
    assert!(!second_body.join("attempts/0064").exists());
    assert_eq!(
        selected
            .request(fixture.deadline())
            .unwrap()
            .inspect(
                &fixture.owner.wallet().unwrap(),
                &selected.directory().path().join("transaction")
            )
            .unwrap()
            .phase(),
        NativePreparationPhase::Retired
    );
    assert_eq!(fixture.native.chain.height(), 4);
}

#[test]
fn paid_payload_and_signed_body_refuse_semantic_replacement_without_changing_originals() {
    let _guard = crate::managed::native_test_guard();
    let fixture = Fixture::predecessor_with_renewal_validity(20_000);
    fixture.wait_renewable();
    let history = retain_body(&fixture);
    let selected = retain_request_for_share(&fixture, &history, (3, 4));
    let account = fixture.owner.wallet().unwrap();
    let path = selected.directory().path().join("transaction");
    let mut http = fixture.native.read_http(&fixture.owner.authority.config);
    let journal::Request::Enroll(request) = selected.request(fixture.deadline()).unwrap() else {
        unreachable!()
    };
    account
        .prepare_stream_token_custody_enroll(&request, &path)
        .unwrap();
    http.finish();
    let signed = std::fs::read(path.join("operation.json")).unwrap();
    let payload = std::fs::read(path.join("payload.json")).unwrap();
    let original = history.bodies[0]
        .directory
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    let anchor = history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    fixture.wait_body_expiry(expiry(&history));
    let mut turn = fixture.renewal_turn();
    let retained = reopen(&fixture);
    let authorization = turn
        .authorize_retained(&fixture.owner, &retained, fixture.deadline())
        .unwrap();
    let (_, current) = fixture.current();
    assert!(retained.preserve_paid_body(&fixture.owner).unwrap());
    assert!(
        retained
            .reserve_successor(
                &fixture.owner,
                fresh_unsigned(&fixture).0,
                &current,
                authorization,
                fixture.deadline()
            )
            .is_err()
    );
    // This is a local crash-prefix control: the payload was emitted by the sole wallet owner.
    // Hiding its later signed record does not create authority or relax the retained payload.
    let held = fixture.temporary.path().join("held-signed-operation.json");
    std::fs::rename(path.join("operation.json"), &held).unwrap();
    assert_eq!(
        selected
            .request(fixture.deadline())
            .unwrap()
            .inspect(&account, &path)
            .unwrap()
            .phase(),
        NativePreparationPhase::PayloadRetained
    );
    let retained = reopen(&fixture);
    assert!(retained.preserve_paid_body(&fixture.owner).unwrap());
    assert!(
        retained
            .reserve_successor(
                &fixture.owner,
                fresh_unsigned(&fixture).0,
                &current,
                authorization,
                fixture.deadline()
            )
            .is_err()
    );
    assert_eq!(std::fs::read(path.join("payload.json")).unwrap(), payload);
    assert!(!path.join("operation.json").exists());
    assert_eq!(
        history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap(),
        anchor
    );
    assert_eq!(
        history.bodies[0]
            .directory
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        original
    );
    assert!(!history.root.path().join("bodies/0002").exists());
    assert!(!path.join("submission.json").exists());
    std::fs::rename(&held, path.join("operation.json")).unwrap();
    assert_eq!(std::fs::read(path.join("operation.json")).unwrap(), signed);
    assert_eq!(fixture.native.chain.height(), 4);
}

#[test]
fn same_body_retired_wallet_prefix_finishes_before_outer_terminal_closure() {
    use crate::managed::native_operation::authorization::DispatchAuthorization;
    let _guard = crate::managed::native_test_guard();
    // The same signed body must outlive two real reads and request reservations
    // before its expiry is allowed to close the outer body.
    let fixture = Fixture::predecessor_with_renewal_validity(30_000);
    fixture.wait_renewable();
    let history = retain_body(&fixture);
    // Split the remaining signed interval between durable wallet setup and replacement.
    // The first request must expire while the same body can still authorize its successor.
    let start_ms = now_ms().unwrap();
    let first_window_ms = expiry(&history).checked_sub(start_ms).unwrap() / 2;
    assert!(first_window_ms > 0);
    let first = retain_request(&fixture, &history, first_window_ms);
    assert!(first.terms.signing_deadline_unix_ms >= start_ms + first_window_ms);
    let account = fixture.owner.wallet().unwrap();
    let request = first.request(fixture.deadline()).unwrap();
    wait_until(
        first.terms.signing_deadline_unix_ms,
        Duration::from_millis(first_window_ms + 2_000),
    );
    let mut attempt_turn = fixture.renewal_turn();
    let retained = reopen(&fixture);
    let live = attempt_turn
        .authorize_retained(&fixture.owner, &retained, fixture.deadline())
        .unwrap();
    let second = retained
        .current_history()
        .unwrap()
        .reserve(
            retained.dispatch().unwrap().0,
            live.origin().unwrap(),
            live.terms(fixture.deadline(), Some(expiry(&retained)))
                .unwrap(),
        )
        .unwrap();
    assert!(first.terms.signing_deadline_unix_ms < second.terms().signing_deadline_unix_ms);
    assert!(second.terms().signing_deadline_unix_ms < expiry(&history));
    // Exact crash prefix: successor is retained, predecessor's genuine wallet is retired, and
    // its shared retirement component has not yet been published. No second wallet exists.
    request.retire(&account, first.directory()).unwrap();
    assert!(
        metadata::test_read_attempt_component(first.attempt(), "retired.nrt")
            .unwrap()
            .is_none()
    );
    assert!(!second.wallet_path().exists());
    fixture.wait_body_expiry(expiry(&history));
    let mut body_turn = fixture.renewal_turn();
    let retained = reopen(&fixture);
    let live = body_turn
        .authorize_retained(&fixture.owner, &retained, fixture.deadline())
        .unwrap();
    let (_, current) = fixture.current();
    let reserved = retained
        .reserve_successor(
            &fixture.owner,
            fresh_unsigned(&fixture).0,
            &current,
            live,
            fixture.deadline(),
        )
        .unwrap();
    let successor = reserved.successor(0).unwrap().unwrap();
    let original = reserved.bodies[0].original.as_ref().unwrap();
    assert!(
        reserved
            .current_history()
            .unwrap()
            .verify_unsigned_closure(&successor, |attempt| {
                original
                    .request(attempt.terms(), attempt.observation()?, fixture.deadline())?
                    .inspect(&account, &attempt.wallet_path())
            })
            .unwrap()
            .is_none()
    );
    assert!(
        metadata::test_read_attempt_component(first.attempt(), "retired.nrt")
            .unwrap()
            .is_none()
    );
    let resumed = reserved
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(live),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert!(
        metadata::test_read_attempt_component(first.attempt(), "retired.nrt")
            .unwrap()
            .is_some()
    );
    assert!(
        metadata::test_read_component(&resumed.bodies[0].directory, None, "closed.nrt")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        resumed
            .current_history()
            .unwrap()
            .cumulative_reserved_count(),
        2
    );
    assert!(resumed.current_history().unwrap().last().is_none());
    assert!(!second.wallet_path().exists());
    assert_eq!(fixture.native.chain.height(), 4);
}

#[test]
fn original_before_completion_anchor_finishes_same_bytes_and_foreign_scope_refuses() {
    let _guard = crate::managed::native_test_guard();
    let fixture = ready(20_000);
    let history = retain_body(&fixture);
    let (body, original, scope) = history.dispatch().unwrap();
    assert!(
        History::read(
            body,
            original.dispatch_purpose().unwrap(),
            [0x91; 32],
            scope
        )
        .is_err()
    );
    assert!(
        History::read(
            body,
            original.dispatch_purpose().unwrap(),
            original.digest().unwrap(),
            &HistoryScope::FixedBody
        )
        .is_err()
    );
    let original_bytes = body
        .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
        .unwrap();
    let exact_anchor = history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    let mut prior_anchor = history.anchor.clone();
    prior_anchor.completed = None;
    history
        .root
        .write_atomic(
            "anchor.nrt",
            &encode(&prior_anchor, MAX_BODY_BYTES).unwrap(),
            PublishMode::Replace,
        )
        .unwrap();
    let pending = reopen(&fixture);
    assert!(pending.dispatch().is_err());
    let mut turn = fixture.renewal_turn();
    let live = turn
        .authorize_retained(&fixture.owner, &pending, fixture.deadline())
        .unwrap();
    let (_, current) = fixture.current();
    let resumed = pending
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(live),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert_eq!(
        resumed.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap(),
        exact_anchor
    );
    assert_eq!(
        resumed
            .dispatch()
            .unwrap()
            .0
            .read("original.nrt", journal::MAX_ORIGINAL_BYTES)
            .unwrap(),
        original_bytes
    );
    assert!(resumed.current_history().unwrap().last().is_none());
    let mut foreign = resumed.anchor.clone();
    foreign.outer = [0x91; 32];
    resumed
        .root
        .write_atomic(
            "anchor.nrt",
            &encode(&foreign, MAX_BODY_BYTES).unwrap(),
            PublishMode::Replace,
        )
        .unwrap();
    assert!(BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2)).is_err());
    assert!(!body.path().join("attempts").exists());
    resumed
        .root
        .write_atomic("anchor.nrt", &exact_anchor, PublishMode::Replace)
        .unwrap();
    assert_eq!(reopen(&fixture).anchor.highest, 1);
    assert_eq!(fixture.native.chain.height(), 4);
}

#[test]
fn body_ordinal_and_cumulative_frame_bounds_refuse_without_wrapping_or_mutating_count() {
    assert!(body_name(0).is_err());
    assert_eq!(body_name(1).unwrap(), "0001");
    assert_eq!(body_name(64).unwrap(), "0064");
    assert!(body_name(65).is_err());
    let mut total = 0;
    add_bytes(&mut total, MAX_ALL_BODY_BYTES / 2).unwrap();
    add_bytes(&mut total, MAX_ALL_BODY_BYTES / 2).unwrap();
    assert_eq!(total, MAX_ALL_BODY_BYTES);
    assert!(add_bytes(&mut total, 1).is_err());
    assert_eq!(total, MAX_ALL_BODY_BYTES);
    assert!(add_bytes(&mut total, usize::MAX).is_err());
    assert_eq!(total, MAX_ALL_BODY_BYTES);
}

#[test]
fn expired_reserved_successor_keeps_one_claim_per_turn_and_later_fresh_turn_progresses() {
    let _guard = crate::managed::native_test_guard();
    let fixture = ready(8_000);
    let first = retain_body(&fixture);
    fixture.wait_body_expiry(expiry(&first));
    let (_, current) = fixture.current();
    let mut original_turn = fixture.renewal_turn();
    let live = original_turn
        .authorize_retained(&fixture.owner, &first, fixture.deadline())
        .unwrap();
    let reserved = first
        .reserve_successor(
            &fixture.owner,
            fresh_unsigned(&fixture).0,
            &current,
            live,
            fixture.deadline(),
        )
        .unwrap();
    assert_eq!(reserved.anchor.highest, 2);
    assert!(reserved.anchor.pending.is_some());
    assert!(!reserved.root.path().join("bodies/0002").exists());
    let exact_reservation =
        encode(reserved.anchor.pending.as_ref().unwrap(), MAX_BODY_BYTES).unwrap();
    fixture.wait_body_expiry(
        reserved
            .anchor
            .pending
            .as_ref()
            .unwrap()
            .unsigned
            .statement
            .expires_at_unix_ms,
    );
    // A fresh invocation may complete this exact prior selection but owns only one replacement
    // claim. It may not silently issue another epoch or redraw a second target in this turn.
    let retained = reopen(&fixture);
    let mut completing_turn = fixture.renewal_turn();
    let live = completing_turn
        .authorize_retained(&fixture.owner, &retained, fixture.deadline())
        .unwrap();
    let completed = retained
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(live),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert_eq!(completed.anchor.highest, 2);
    assert_eq!(completed.anchor.active, Some(2));
    assert!(completed.original().is_none());
    assert_eq!(
        completed.bodies[1]
            .directory
            .read("reserved.nrt", MAX_BODY_BYTES)
            .unwrap()
            .as_slice(),
        exact_reservation
    );
    let anchor = completed.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    let root_path = completed.root.path().to_owned();
    assert!(matches!(
        completed.reserve_successor(
            &fixture.owner,
            fresh_unsigned(&fixture).0,
            &current,
            live,
            fixture.deadline()
        ),
        Err(crate::managed::Error::Bootstrap(
            ManagedBootstrapFailure::ReplacementLimit
        ))
    ));
    assert_eq!(
        PrivateDirectory::open_exact(&root_path)
            .unwrap()
            .read("anchor.nrt", MAX_BODY_BYTES)
            .unwrap(),
        anchor
    );
    assert!(!root_path.join("bodies/0002/original.nrt").exists());
    let reserved_body =
        PrivateDirectory::open_exact(root_path.join("bodies").join("0002")).unwrap();
    metadata::require_reserved(&reserved_body).unwrap();
    assert!(
        metadata::test_read_component(&reserved_body, None, "dispatch.nrt")
            .unwrap()
            .is_none()
    );
    assert!(!root_path.join("bodies/0003").exists());
    let retained = reopen(&fixture);
    let mut later_turn = fixture.renewal_turn();
    let live = later_turn
        .authorize_retained(&fixture.owner, &retained, fixture.deadline())
        .unwrap();
    let third = retained
        .reserve_successor(
            &fixture.owner,
            fresh_unsigned(&fixture).0,
            &current,
            live,
            fixture.deadline(),
        )
        .unwrap()
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(live),
            fixture.deadline(),
            &NativeEnrollmentReads(&fixture.native),
        )
        .unwrap();
    assert_eq!(third.anchor.highest, 3);
    assert!(third.original().is_some());
    assert!(third.bodies[1].unused.is_some());
    assert_eq!(
        third.current_history().unwrap().cumulative_reserved_count(),
        0
    );
    assert!(third.current_history().unwrap().last().is_none());
    assert_eq!(fixture.native.chain.height(), 4);
}

#[test]
fn first_reservation_refuses_changed_original_before_activation_and_preserves_exact_prefix() {
    let _guard = crate::managed::native_test_guard();
    let fixture = Fixture::predecessor();
    fixture.wait_renewable();
    let peers = fixture.unavailable_peers();
    let mut turn = fixture.renewal_turn();
    let unsigned = fresh_unsigned(&fixture).0;
    let unsigned_bytes = encode(&unsigned, MAX_BODY_BYTES).unwrap();
    let (_, current) = fixture.current();
    let history = BodyHistory::initialize(
        &fixture.owner,
        CustodyPurpose::Renewal(2),
        unsigned,
        &Fees::from_options(&fixture.options()).unwrap(),
        &SigningTurn::RenewalSelection(&turn),
        fixture.deadline(),
    )
    .unwrap();
    assert_eq!(history.anchor.highest, 1);
    assert!(history.anchor.active.is_none());
    assert!(history.anchor.completed.is_none());
    assert!(history.bodies.is_empty());
    let authorization = turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    let anchor = history.root.read("anchor.nrt", MAX_BODY_BYTES).unwrap();
    let reservation = encode(history.anchor.pending.as_ref().unwrap(), MAX_BODY_BYTES).unwrap();
    let reference = fixture
        .owner
        .authority
        .directory
        .read(
            reference_name(CustodyPurpose::Renewal(2)).unwrap(),
            MAX_SELECTION_BYTES,
        )
        .unwrap();
    let container = history.root.ensure_child("bodies").unwrap();
    let mut changed = reservation.clone();
    *changed.last_mut().unwrap() ^= 1;
    let image = metadata::reserved_body(&reservation).unwrap();
    let body = private_parent(&container)
        .unwrap()
        .publish_private_child(
            "0001",
            &[
                ("reserved.nrt", changed.as_slice()),
                (metadata::FILE, image.as_slice()),
            ],
        )
        .unwrap();
    let root = Arc::clone(&history.root);
    let reads = NativeEnrollmentReads(&fixture.native);
    let error = match history.finish_pending_with_reads(
        &fixture.owner,
        &current,
        &SigningTurn::Generated(authorization),
        fixture.deadline(),
        &reads,
    ) {
        Ok(_) => panic!("changed original reservation must refuse before activation"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("retained body reservation changed")
    );
    assert_eq!(root.read("anchor.nrt", MAX_BODY_BYTES).unwrap(), anchor);
    assert!(!container.path().join("0001-activation.nrt").exists());
    assert!(!container.path().join("0001-unused.nrt").exists());
    assert_eq!(
        body.entries(2).unwrap(),
        vec![
            std::ffi::OsString::from(metadata::FILE),
            std::ffi::OsString::from("reserved.nrt")
        ]
    );
    assert_eq!(fixture.native.chain.height(), 4);
    assert!(peers.requests.lock().unwrap().is_empty());

    body.write_atomic("reserved.nrt", &reservation, PublishMode::Replace)
        .unwrap();
    let restored = BodyHistory::open(&fixture.owner, CustodyPurpose::Renewal(2))
        .unwrap()
        .unwrap();
    let completed = restored
        .finish_pending_with_reads(
            &fixture.owner,
            &current,
            &SigningTurn::Generated(authorization),
            fixture.deadline(),
            &reads,
        )
        .unwrap();
    assert_eq!(completed.anchor.highest, 1);
    assert_eq!(completed.anchor.active, Some(1));
    assert!(completed.anchor.pending.is_none());
    assert_eq!(
        completed.anchor.completed,
        Some(completed.original().unwrap().digest().unwrap())
    );
    let retained = &completed.bodies[0];
    assert_eq!(
        encode(&retained.reservation.unsigned, MAX_BODY_BYTES).unwrap(),
        unsigned_bytes
    );
    assert_eq!(
        retained
            .directory
            .read("reserved.nrt", MAX_BODY_BYTES)
            .unwrap()
            .as_slice(),
        reservation
    );
    assert!(
        retained
            .activation
            .as_ref()
            .unwrap()
            .preceding_retirement
            .is_none()
    );
    assert!(retained.unused.is_none());
    assert_eq!(
        fixture
            .owner
            .authority
            .directory
            .read(
                reference_name(CustodyPurpose::Renewal(2)).unwrap(),
                MAX_SELECTION_BYTES
            )
            .unwrap(),
        reference
    );
    assert!(completed.current_history().unwrap().last().is_none());
    assert!(
        metadata::test_read_component(&retained.directory, None, "dispatch.nrt")
            .unwrap()
            .is_none()
    );
    assert!(!retained.directory.path().join("attempts").exists());
    assert_eq!(fixture.native.chain.height(), 4);
    assert!(peers.requests.lock().unwrap().is_empty());
}

#[test]
fn body_reads_create_wallet_only_for_observed_attempts_and_recheck_every_request() {
    use crate::managed::stream_token_custody::tests::count_wallet_constructions;

    let _guard = crate::managed::native_test_guard();
    let fixture = Fixture::predecessor_with_renewal_validity(20_000);
    fixture.wait_renewable();
    // Production starts the turn before selecting a body; its original inventory is preflight.
    // Actual authorization is still issued below against the retained body and fresh checks.
    let mut turn = fixture.renewal_turn();
    // Renewal selection inspects the existing paid initial enrollment. Count that required
    // wallet separately from the new body, which has no observed wallet attempts yet.
    let ((unsigned, current), prerequisite_constructions) =
        count_wallet_constructions(|| fresh_unsigned(&fixture));
    assert_eq!(prerequisite_constructions, 1);
    // The live signing turn lasts as long as the body it signs.
    let body_expiry = unsigned.statement.expires_at_unix_ms;
    let (history, constructions) = count_wallet_constructions(|| {
        fixture.owner.bootstrap_native_body(
            &fixture.native,
            &current,
            CustodyPurpose::Renewal(2),
            unsigned,
            body_expiry,
            &fixture.options(),
        )
    });
    assert_eq!(constructions, 0);
    assert!(history.current_history().unwrap().last().is_none());
    let (read, constructions) = count_wallet_constructions(|| history.read_current(&fixture.owner));
    assert!(read.is_ok());
    assert_eq!(constructions, 0);
    drop(read);

    let first = retain_request_for_share(&fixture, &history, (1, 3));
    // Keep the authenticated historical cut that selected this body. The generated helper
    // independently verifies a fresh current proof before retaining the successor request.
    fixture.wait_body_expiry(first.terms.signing_deadline_unix_ms);
    let authorization = turn
        .authorize_retained(&fixture.owner, &history, fixture.deadline())
        .unwrap();
    let second = fixture
        .retain_generated_attempt(authorization, &history, &current)
        .unwrap_or_else(|error| {
            let failed_at = now_ms().unwrap();
            panic!(
                "generated replacement failed: {error:?}; now_unix_ms={failed_at}, body_expiry_unix_ms={}, first_request_deadline_unix_ms={}, options_remaining_ms={}, policy_expiry_unix_ms={}",
                expiry(&history),
                first.terms.signing_deadline_unix_ms,
                fixture
                    .deadline()
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
                fixture.policy.active_until_unix_ms,
            );
        });
    assert_ne!(first.directory().path(), second.directory().path());
    let (read, constructions) = count_wallet_constructions(|| history.read_current(&fixture.owner));
    let read = read.unwrap();
    assert_eq!(constructions, 1);
    assert_eq!(read.current_history().unwrap().reserved_attempt_count(), 2);
    drop(read);

    // Both observations belong to genuine canonical wallet requests. Damage each one in turn;
    // neither a retired predecessor nor the selected successor may escape fresh inspection.
    for selected in [&first, &second] {
        let path = selected.directory().path().join("transaction");
        let bytes = std::fs::read(path.join("preparation.json")).unwrap();
        let directory = PrivateDirectory::open_exact(&path).unwrap();
        directory
            .write_atomic("preparation.json", b"invalid request", PublishMode::Replace)
            .unwrap();
        let (read, constructions) =
            count_wallet_constructions(|| history.read_current(&fixture.owner));
        assert!(read.is_err());
        assert_eq!(constructions, 1);
        assert_eq!(
            std::fs::read(path.join("preparation.json")).unwrap(),
            b"invalid request"
        );
        assert!(!path.join("payload.json").exists());
        assert!(!path.join("operation.json").exists());
        assert!(!path.join("submission.json").exists());
        directory
            .write_atomic("preparation.json", &bytes, PublishMode::Replace)
            .unwrap();
        let (read, constructions) =
            count_wallet_constructions(|| history.read_current(&fixture.owner));
        assert!(read.is_ok());
        assert_eq!(constructions, 1);
        assert_eq!(std::fs::read(path.join("preparation.json")).unwrap(), bytes);
    }
    assert_eq!(fixture.native.chain.height(), 4);
}

#[test]
fn body_outside_provider_interval_is_refused_before_publication_and_valid_body_still_publishes() {
    let _guard = crate::managed::native_test_guard();
    let fixture = Fixture::predecessor_with_renewal_validity(30_000);
    fixture.wait_renewable();
    let purpose = CustodyPurpose::Renewal(2);
    let unsigned = fresh_unsigned(&fixture).0;
    let fees = Fees::from_options(&fixture.options()).unwrap();
    // The provider's original admission interval exactly as a selection records it.
    let selection = Selection::new(&fixture.owner, purpose, &unsigned, &fees).unwrap();
    let (from, until) = (selection.provider_from, selection.provider_until);
    let refused = |result: Result<()>| {
        matches!(result, Err(crate::managed::Error::Invalid(message))
            if message == "enrollment body exceeds original provider interval")
    };
    // The one rule shared by a new selection and every retained parse, at its exact bounds.
    let bounded = |issued, expires| {
        let mut statement = unsigned.statement.clone();
        statement.issued_at_unix_ms = issued;
        statement.expires_at_unix_ms = expires;
        within_provider_interval(&statement, from, until)
    };
    bounded(from, until).unwrap();
    assert!(refused(bounded(from - 1, until)));
    assert!(refused(bounded(from, until + 1)));

    let directory = &fixture.owner.authority.directory;
    let root = directory.path().join(purpose.directory_name().unwrap());
    let reference = directory.path().join(reference_name(purpose).unwrap());
    let terms = Terms::new(unsigned.statement.expires_at_unix_ms, &fixture.options()).unwrap();
    let initialize = |unsigned| {
        BodyHistory::initialize(
            &fixture.owner,
            purpose,
            unsigned,
            &fees,
            &SigningTurn::Explicit(&terms),
            fixture.deadline(),
        )
    };
    // Issued before the interval opens, then expiring after it closes: each is refused with
    // its own typed error before anything is published, so no retained material can later be
    // refused on every open.
    for (issued, expires) in [
        (from - 1, unsigned.statement.expires_at_unix_ms),
        (unsigned.statement.issued_at_unix_ms, until + 1),
    ] {
        let mut outside = unsigned.clone();
        outside.statement.issued_at_unix_ms = issued;
        outside.statement.expires_at_unix_ms = expires;
        let error = match initialize(outside) {
            Ok(_) => panic!("a body outside its provider interval must not be retained"),
            Err(error) => error,
        };
        assert!(refused(Err(error)));
        assert!(!root.exists());
        assert!(!reference.exists());
        assert!(
            BodyHistory::open(&fixture.owner, purpose)
                .unwrap()
                .is_none()
        );
    }

    // The unchanged body inside the interval still publishes its exact selection.
    let history = initialize(unsigned).unwrap();
    assert!(history.has_pending());
    assert_eq!(
        history.selection.digest().unwrap(),
        selection.digest().unwrap()
    );
    assert!(root.join("original.nrt").is_file());
    assert!(root.join("anchor.nrt").is_file());
    assert!(reference.is_file());
    assert_eq!(
        BodyHistory::open(&fixture.owner, purpose)
            .unwrap()
            .unwrap()
            .selection
            .digest()
            .unwrap(),
        selection.digest().unwrap()
    );
}

/// A genuine initial selection, made as public `enroll` makes it from a caller's interval, that
/// every other selection check accepts but that is issued before its provider's admission
/// interval opens.
#[test]
fn initial_body_issued_before_provider_interval_is_refused_unretained_and_valid_retry_publishes() {
    use crate::managed::native_operation::test_support::native_fixture::{
        NativeFixture, quote_instructions,
    };
    let _guard = crate::managed::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let ports = crate::managed::LocalnetPorts::reserve().unwrap();
    let prepared = crate::localnet::prepare_localnet_at(
        "custody-provider-interval",
        &temporary.path().join("generation"),
        &ports,
        crate::localnet::LocalnetServiceProfile::StreamTokenAuthorities,
        None,
    )
    .unwrap();
    let mut owner = ManagedStreamTokenCustody::open(
        &prepared,
        crate::managed::native_operation::test_support::provider_id(&prepared, 0),
    )
    .unwrap();
    let mut native = NativeFixture::from_generated(&prepared, &owner.authority);
    native.retain_http_listeners(&prepared, &ports);
    let log = quote_instructions(
        &native,
        &owner.authority.config,
        [iroha_data_model::isi::InstructionBox::from(
            iroha_data_model::isi::Log::new(
                iroha_data_model::Level::INFO,
                "custody provider interval prerequisites".into(),
            ),
        )],
    );
    assert_eq!(native.chain.commit(vec![log]), vec![true]);
    let provider_from = owner
        .authority
        .provider_plan()
        .unwrap()
        .admission_material()
        .issued_at
        .checked_mul(1000)
        .unwrap();
    // The governed policy admits a body issued before the provider interval opens, so only the
    // provider interval can refuse it.
    let mut policy = crate::managed::stream_token_custody::transport_tests::policy(&owner);
    policy.active_from_unix_ms = policy.active_from_unix_ms.min(provider_from - 60_000);
    policy.active_until_unix_ms = now_ms().unwrap() + 1_200_000;
    policy.max_validity_ms = 600_000;
    policy.max_anchor_age_ms = 600_000;
    let asset = iroha_data_model::asset::AssetDefinitionId::parse_address_literal(
        crate::genesis::profile::TAIRA_XOR_ASSET_DEFINITION_ID,
    )
    .unwrap();
    let options = BoundedTransactionOptions {
        fee_payment: iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        max_total_fees: std::collections::BTreeMap::from([(
            asset,
            iroha_primitives::numeric::Quantity::from(1_000u64),
        )]),
        deadline: Instant::now() + Duration::from_secs(600),
    };
    drop(ports);
    owner.bootstrap_native_configure(&mut native, &policy, now_ms().unwrap() + 240_000, &options);

    let verifier = native.observe(&owner.authority);
    let current = native.bootstrap_custody(&owner.authority, &policy, &verifier);
    let now = now_ms().unwrap();
    let select = |issued| {
        let interval = ManagedCustodyEnrollmentInterval {
            issued_at_unix_ms: issued,
            expires_at_unix_ms: now + 300_000,
            deadline_unix_ms: now + 300_000,
        };
        validate_interval(interval, now).unwrap();
        owner
            .unsigned_enrollment(&policy, &current, &verifier, interval, now)
            .unwrap()
    };
    let purpose = CustodyPurpose::InitialEnroll;
    let directory = &owner.authority.directory;
    let root = directory.path().join(purpose.directory_name().unwrap());
    let reference = directory.path().join(reference_name(purpose).unwrap());
    let fees = Fees::from_options(&options).unwrap();
    let terms = Terms::new(now + 300_000, &options).unwrap();
    let initialize = |unsigned| {
        BodyHistory::initialize(
            &owner,
            purpose,
            unsigned,
            &fees,
            &SigningTurn::Explicit(&terms),
            options.deadline,
        )
    };
    let error = match initialize(select(provider_from - 1_000)) {
        Ok(_) => panic!("a body issued before its provider interval must not be retained"),
        Err(error) => error,
    };
    assert!(
        matches!(&error, crate::managed::Error::Invalid(message)
            if message == "enrollment body exceeds original provider interval"),
        "{error:?}"
    );
    assert!(!root.exists());
    assert!(!reference.exists());
    assert!(BodyHistory::open(&owner, purpose).unwrap().is_none());

    // Nothing was retained, so the same operation still selects a valid interval.
    let history = initialize(select(provider_from)).unwrap();
    assert!(history.has_pending());
    assert!(root.join("original.nrt").is_file());
    assert!(root.join("anchor.nrt").is_file());
    assert!(reference.is_file());
    assert!(BodyHistory::open(&owner, purpose).unwrap().is_some());
    // The parser and inspector both close custody even while no dispatch is selected.
    let (interval, paths) =
        crate::managed::service_authority::profile_validation_test_support::operation_paths(|| {
            owner.inspect_local_initial_interval_if_present(&policy)
        });
    assert_eq!(interval.unwrap(), None);
    assert_eq!(paths, vec![directory.path().to_owned(); 8]);
}
