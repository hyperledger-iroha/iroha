//! Host transfer lookup, snapshot reads and the principal projection.

use super::{
    CompileRequest, ObligationKind, ObligationStatus, VerificationOptions, describe, fails, proved,
    seiyaku, session, verify,
};

const PAYER: &str = r"seiyaku Payer {
    error enum PayError { Same = 1 }
    kotoage fn pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount) authorize(anyone)
        requires(source != destination, PayError::Same)
        ensures(ledger::asset::balance(account: destination, asset_definition: asset) ==
            old(ledger::asset::balance(account: destination, asset_definition: asset)) + amount)
    {
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
    }
    kotoage fn try_pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount, bool refuse) authorize(anyone) -> Result<int, PayError>
        requires(source != destination, PayError::Same)
        ensures(ledger::asset::balance(account: destination, asset_definition: asset) ==
            old(ledger::asset::balance(account: destination, asset_definition: asset)) + (result.is_ok() ? amount : 0))
    {
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
        if refuse { return Result::err(PayError::Same); }
        Result::ok(1)
    }
}";

#[test]
fn payer_proves_the_commit_and_rollback_effects_without_promising_a_scope() {
    proved(PAYER);
    for entry in ["pay", "try_pay"] {
        let start = format!("kotoage fn {entry}(");
        fails(
            &PAYER.replace(&start, &format!("#[verified] {start}")),
            ObligationStatus::Unknown,
            Some(ObligationKind::Presence),
            "transfer scope",
        );
    }
}

#[test]
fn payment_claims_detect_changes_to_authority_amount_asset_direction_and_rollback() {
    let source = seiyaku(
        r"
        kotoage fn pay(AccountId src, AccountId dst, AssetDefinitionId coin,
                       AssetDefinitionId other, quantity amount, bool refuse)
            authorize(anyone) -> Result<int, E>
            requires(context::authority() == src, E::Bad)
            requires(src != dst, E::Bad)
            ensures(context::authority() == src)
            ensures(result.is_err() == refuse)
            ensures(ledger::asset::balance(account: src, asset_definition: coin)
                == old(ledger::asset::balance(account: src, asset_definition: coin))
                    - (!refuse ? amount : 0))
            ensures(ledger::asset::balance(account: dst, asset_definition: coin)
                == old(ledger::asset::balance(account: dst, asset_definition: coin))
                    + (!refuse ? amount : 0))
            ensures(forall(AccountId account, AssetDefinitionId asset:
                implies(asset != coin || (account != src && account != dst),
                    ledger::asset::balance(account: account, asset_definition: asset)
                        == old(ledger::asset::balance(account: account, asset_definition: asset)))))
        {
            ledger::asset::transfer(source: src, destination: dst, asset_definition: coin, amount: amount);
            if refuse { return Result::err(E::Bad); }
            Result::ok(1)
        }
    ",
    );
    proved(&source);
    for (before, after) in [
        ("requires(context::authority() == src, E::Bad)", ""),
        ("amount: amount);", "amount: amount + 1);"),
        ("coin, amount: amount);", "other, amount: amount);"),
        (
            "source: src, destination: dst",
            "source: dst, destination: src",
        ),
        ("return Result::err(E::Bad);", "return Result::ok(1);"),
        (
            "ledger::asset::transfer(source: src, destination: dst, asset_definition: coin, amount: amount);",
            "",
        ),
        (
            "if refuse",
            "ledger::asset::mint(account: dst, asset_definition: other, amount: amount); if refuse",
        ),
    ] {
        let mutated = source.replace(before, after);
        assert_ne!(mutated, source);
        let report = verify(&mutated);
        assert!(
            report
                .obligations()
                .any(|(_, item)| item.kind == Some(ObligationKind::Ensures)
                    && item.status == ObligationStatus::Refuted),
            "{before} -> {after}\n{}",
            describe(&report)
        );
    }
}

const ISSUE: &str = r#"#[verified]
    kotoage fn issue(AccountId source, AccountId destination, AssetDefinitionId asset,
                     AssetDefinitionId other, DomainId home, quantity amount, DataSpaceId space) authorize(Operator)
        requires(source != destination, E::Bad)
        ensures(ledger::asset::balance(account: destination, asset_definition: asset, dataspace: space) ==
            old(ledger::asset::balance(account: destination, asset_definition: asset, dataspace: space)) + amount)
    {
        ledger::asset::register(asset_definition: asset, name: "SALE",
            spec: NumericSpec::fractional(28), mintable: Mintable::Once, owning_domain: home);
        ledger::asset::mint(account: source, asset_definition: asset, amount: amount);
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
    }"#;

#[test]
fn only_an_available_registration_supplies_the_transfer_scope() {
    for suffix in ["", ", dataspace: space"] {
        let source = ISSUE.replace(
            "destination, asset_definition: asset, amount: amount);",
            &format!("destination, asset_definition: asset, amount: amount{suffix});"),
        );
        proved(&seiyaku(&source));
        for absent in [
            source.replace(
                "register(asset_definition: asset",
                "register(asset_definition: other",
            ),
            source
                .replace(
                    "ledger::asset::register(",
                    "if asset == other { ledger::asset::register(",
                )
                .replace("owning_domain: home);", "owning_domain: home); }"),
            source.replace(
                "ledger::asset::transfer(",
                "ledger::asset::unregister(asset_definition: asset);
                ledger::asset::transfer(",
            ),
        ] {
            fails(
                &seiyaku(&absent),
                ObligationStatus::Unknown,
                Some(ObligationKind::Presence),
                "transfer scope",
            );
        }
    }
    let dynamic = ISSUE
        .replace("DomainId home", "string label, DomainId home")
        .replace("\"SALE\"", "label");
    fails(
        &seiyaku(&dynamic),
        ObligationStatus::Unknown,
        Some(ObligationKind::Presence),
        "display name",
    );
    let query = ISSUE.replace(
        "ledger::asset::transfer(",
        "let _ = ledger::asset::balance(account: source, asset_definition: asset);
         ledger::asset::transfer(",
    );
    fails(
        &seiyaku(&query),
        ObligationStatus::Unknown,
        Some(ObligationKind::Presence),
        "invocation snapshot",
    );
}

#[test]
fn executable_balance_reads_share_a_snapshot_independent_of_projected_payments() {
    let read = "ledger::asset::balance(account: destination, asset_definition: asset)";
    let source = seiyaku(&format!("
        kotoage fn pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount)
            authorize(Operator) -> quantity
            requires(source != destination, E::Bad)
            ensures({read} == old({read}) + amount)
        {{
            let before = {read};
            ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
            let after = {read};
            prove(before == after);
            after
        }}"));
    proved(&source);
    for claim in [
        format!("result == {read}"),
        format!("result == old({read})"),
    ] {
        unproved_ensures(&source.replace("ensures(", &format!("ensures({claim}) ensures(")));
    }
}

#[track_caller]
fn unproved_ensures(source: &str) {
    let report = verify(source);
    assert!(
        report
            .obligations()
            .any(|(_, item)| item.kind == Some(ObligationKind::Ensures)
                && matches!(
                    item.status,
                    ObligationStatus::Refuted | ObligationStatus::Unknown
                )),
        "{}",
        describe(&report)
    );
}

#[test]
fn named_transfer_debits_the_source_but_does_not_fix_destination_routing() {
    let source =
        "ledger::asset::balance(account: source, asset_definition: asset, dataspace: space)";
    let destination = source.replace("account: source", "account: destination");
    let other = source.replace("dataspace: space", "dataspace: other");
    let transfer = |claim: &str| {
        seiyaku(&format!("
        kotoage fn pay(AccountId source, AccountId destination, AssetDefinitionId asset,
                       quantity amount, DataSpaceId space, DataSpaceId other) authorize(Operator)
            requires(source != destination, E::Bad)
            ensures({claim})
        {{
            ledger::asset::transfer(source: source, destination: destination, asset_definition: asset,
                                    amount: amount, dataspace: space);
        }}"))
    };
    let debit = transfer(&format!("{source} == old({source}) - amount"));
    proved(&debit);
    proved(&transfer(&format!("{destination} >= old({destination})")));
    unproved_ensures(&transfer(&format!(
        "{destination} == old({destination}) + amount"
    )));
    unproved_ensures(&transfer(&format!("{other} == old({other}) - amount")));
    fails(
        &debit.replace("kotoage fn", "#[verified] kotoage fn"),
        ObligationStatus::Unknown,
        Some(ObligationKind::Presence),
        "transfer scope",
    );
}

#[test]
fn mint_and_burn_affect_one_ambient_partition() {
    let held = "ledger::asset::balance(account: owner, asset_definition: asset, dataspace: space)";
    for (operation, sign, bound) in [("mint", "+", ">="), ("burn", "-", "<=")] {
        let source = seiyaku(&format!("
            kotoage fn change(AccountId owner, AssetDefinitionId asset, quantity amount, DataSpaceId space) authorize(Operator)
                ensures({held} {bound} old({held}))
            {{
                ledger::asset::{operation}(account: owner, asset_definition: asset, amount: amount);
            }}"));
        proved(&source);
        unproved_ensures(&source.replace(
            &format!("{bound} old({held})"),
            &format!("== old({held}) {sign} amount"),
        ));
    }
}

#[test]
fn only_fresh_ledgers_have_nonnegative_partition_balances() {
    let source = seiyaku("
        view fn inspect(AccountId owner, AssetDefinitionId asset, DataSpaceId space) authorize(anyone) -> int
            ensures(ledger::asset::balance(dataspace: space, account: owner, asset_definition: asset) >= 0)
        { 0 }");
    proved(&source);
    let report = session()
        .verify(
            CompileRequest {
                source: &source,
                source_name: None,
            },
            &VerificationOptions {
                queued_ledger: true,
                ..VerificationOptions::default()
            },
        )
        .expect("well typed");
    assert!(!report.is_proved(), "{}", describe(&report));
}
