//! Source-to-certificate checks for the premises of the fair-settlement theorem.

use super::{
    CompileRequest, ObligationKind, ObligationStatus, VerificationOptions, describe, proved,
    session, verify,
};

const DRAIN: &str = r"seiyaku Drain {
    state int pending;
    error enum E { Empty = 1 }
    progress finishes(pending, tick);
    hajimari() { pending = 3; }
    #[verified] kotoage fn tick() authorize(anyone)
        requires(pending > 0, E::Empty)
    { pending -= 1; }
    kotoage fn audit() authorize(anyone) {}
}";

fn request(source: &str) -> CompileRequest<'_> {
    CompileRequest {
        source,
        source_name: Some("drain.ko"),
    }
}

#[test]
fn progress_is_erased_and_certified_alongside_actual_bytecode() {
    let complete = session()
        .verify(
            request(DRAIN),
            &VerificationOptions {
                bytecode: true,
                emit_lean: true,
                ..VerificationOptions::default()
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.render_human()));
    assert!(complete.is_proved(), "{}", describe(&complete));
    assert_eq!(complete.bytecode.as_ref().unwrap().validated, 3);
    assert!(
        complete
            .assumptions
            .iter()
            .any(|s| s.contains("finishes") && s.contains("settle"))
    );
    for kind in [
        ObligationKind::DriverReturn,
        ObligationKind::Progress,
        ObligationKind::Invariant,
    ] {
        let items = complete
            .obligations()
            .filter(|(_, item)| item.kind == Some(kind))
            .collect::<Vec<_>>();
        assert!(!items.is_empty());
        assert!(
            items
                .iter()
                .all(|(_, item)| item.lean.is_some() && item.certificate.is_some())
        );
    }
    let plain = DRAIN.replace("progress finishes(pending, tick);", "");
    assert_eq!(
        session().build(request(DRAIN)).unwrap().artifact,
        session().build(request(&plain)).unwrap().artifact
    );
}

#[test]
fn progress_rejects_blocked_last_step_stalls_resets_and_negative_ranks() {
    // `pending > 1` still has a successful return model, yet the last step is blocked.
    for (before, after, kind) in [
        ("pending > 0", "pending > 1", ObligationKind::DriverReturn),
        (
            "pending -= 1;",
            "pending = pending;",
            ObligationKind::Progress,
        ),
        (
            "authorize(anyone) {}",
            "authorize(anyone) { pending = 1; }",
            ObligationKind::Progress,
        ),
        ("pending = 3;", "pending = -1;", ObligationKind::Invariant),
        ("pending -= 1;", "pending -= 2;", ObligationKind::Invariant),
    ] {
        let source = DRAIN.replace(before, after);
        let report = verify(&source);
        assert!(
            report.obligations().any(
                |(_, item)| item.kind == Some(kind) && item.status == ObligationStatus::Refuted
            ),
            "{after}\n{}",
            describe(&report)
        );
        assert!(session().build(request(&source)).is_err());
    }
}

#[test]
fn progress_rejects_outer_rollback_or_guard_in_an_unfolded_helper() {
    let rollback = DRAIN
        .replace("requires(", "-> Result<int, E> requires(")
        .replace(
            "pending -= 1;",
            "pending -= 1; if pending == 0 { return Result::err(E::Empty); } Result::ok(1)",
        );
    let blocked = DRAIN.replace("pending -= 1;", "work();").replace(
        "kotoage fn audit",
        "fn work() { require(pending > 1, E::Empty); pending -= 1; } kotoage fn audit",
    );
    for source in [rollback, blocked] {
        let report = verify(&source);
        assert!(
            report
                .obligations()
                .any(|(_, item)| item.kind == Some(ObligationKind::DriverReturn)
                    && item.status == ObligationStatus::Refuted),
            "{}",
            describe(&report)
        );
    }
    proved(&DRAIN.replace(
        "authorize(anyone) {}",
        "authorize(anyone) -> Result<int, E> { pending = 9; Result::err(E::Empty) }",
    ));
}

#[test]
fn progress_cannot_assume_a_queued_zero_mint_will_settle() {
    let source = DRAIN
        .replace("state int pending;", "state int pending; state AssetDefinitionId coin; state quantity amount;")
        .replace("hajimari() {", "hajimari(AssetDefinitionId id) { coin = id; amount = 0;")
        .replace("pending -= 1;", "pending -= 1; ledger::asset::mint(account: context::authority(), asset_definition: coin, amount: amount);");
    let report = verify(&source);
    assert!(
        report
            .obligations()
            .any(|(_, item)| item.kind == Some(ObligationKind::DriverReturn)
                && item.status != ObligationStatus::Proved),
        "{}",
        describe(&report)
    );
    assert!(session().build(request(&source)).is_err());
}

#[test]
fn progress_accepts_integer_expressions_and_rechecks_retained_state() {
    let count_up = DRAIN
        .replace("finishes(pending", "finishes(3 - pending")
        .replace("pending = 3", "pending = 0")
        .replace("pending > 0", "pending < 3")
        .replace("pending -= 1", "pending += 1");
    proved(&count_up);
    let upgrade = |text: &str| {
        session()
            .verify(
                request(text),
                &VerificationOptions {
                    upgrade: true,
                    ..VerificationOptions::default()
                },
            )
            .unwrap_or_else(|error| panic!("{}", error.render_human()))
    };
    let unchecked = upgrade(DRAIN);
    assert!(
        unchecked
            .obligations()
            .any(|(unit, item)| unit.kind == "upgrade" && item.status == ObligationStatus::Refuted)
    );
    let migrated = upgrade(&DRAIN.replace("#[verified]", "kaizen() { pending = 0; } #[verified]"));
    assert!(migrated.is_proved(), "{}", describe(&migrated));
}

#[test]
fn progress_requires_a_verified_public_driver_and_an_integer_state_rank() {
    for source in [
        DRAIN.replace("finishes(pending", "finishes(pending == 0"),
        DRAIN.replace("finishes(pending", "finishes(old(pending)"),
        DRAIN.replace("pending, tick", "pending, missing"),
        DRAIN.replace("pending, tick", "pending, audit"),
        DRAIN.replace("tick()", "tick(int arg)"),
        DRAIN.replace("#[verified]", ""),
        DRAIN.replace("pending, tick", "pending"),
        DRAIN.replace("pending, tick", "pending, tick, audit"),
    ] {
        assert!(
            session()
                .verify(request(&source), &VerificationOptions::default())
                .is_err(),
            "{source}"
        );
    }
}
