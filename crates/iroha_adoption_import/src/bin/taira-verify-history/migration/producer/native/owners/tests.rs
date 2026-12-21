//! Synthetic ledger rows exercising ownership and authorization rebinding.
use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Registrable,
    nexus::{FeeSponsorBeneficiaryEpochBudgetWindow, FeeSponsorBudgetWindow},
    sccp::escrow::sccp_taira_xor_asset_definition_id as asset,
};

fn fixture() -> (AccountId, AccountId, Addresses) {
    let account = |n| {
        AccountId::new(
            KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    };
    let (a, b) = (account(1), account(2));
    let ids = Addresses::from([
        ("old1".to_owned(), a.to_string()),
        ("old2".to_owned(), b.to_string()),
    ]);
    (a, b, ids)
}

fn encoded(key: &impl JsonKeyCodec, row: &impl JsonSerialize) -> String {
    let mut s = String::from("{\"revert\":{},\"blocks\":{");
    key.encode_json_key(&mut s);
    s.push(':');
    s.push_str(&json::to_json(row).unwrap());
    s.push_str("}}");
    s
}

fn roundtrip(name: &str, ids: &Addresses, key: &impl JsonKeyCodec, row: &impl JsonSerialize) {
    let expected = encoded(key, row);
    let mut raw = expected.clone();
    for (old, new) in ids {
        raw = raw.replace(new, old);
    }
    assert_ne!(raw, expected);
    assert_eq!(convert(name, &raw, ids).unwrap(), expected, "{name}");
}

#[test]
fn empty_stores_preserve_both_images() {
    let empty = r#"{"revert":{},"blocks":{}}"#;
    for field in FIELDS {
        assert_eq!(convert(field, empty, &Addresses::new()).unwrap(), empty);
    }
}

#[test]
fn undo_unit_and_absence_are_distinct_and_collisions_are_rejected() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (a, b, mut ids) = fixture();
    let raw = r#"{"revert":{"old1|member":{"value":null},"old2|member":null},"blocks":{"old1|member":null}}"#;
    let expected = raw
        .replace("old1", &a.to_string())
        .replace("old2", &b.to_string());
    let parse = |s: &str| json::from_str::<Value>(s).unwrap();
    assert_eq!(
        parse(&convert("account_roles", raw, &ids).unwrap()),
        parse(&expected)
    );
    ids.remove("old2");
    assert_eq!(convert("account_roles", raw, &ids), Err(505));
    ids.insert("old2".to_owned(), a.to_string());
    assert_eq!(convert("account_roles", raw, &ids), Err(526));
}

#[test]
fn grants_rebind_only_declared_references() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (a, b, ids) = fixture();
    let raw=r#"{"revert":{},"blocks":{"old1":[{"name":"CanReadAccountData","payload":{"account":"old2"}},{"name":"AppCustom","payload":{"account":"old2"}},{"name":"CanTransferAsset","payload":{"asset":"DEF#old2#dataspace:7"}}]}}"#.replace("DEF",&asset().to_string());
    let out = convert("account_permissions", &raw, &ids).unwrap();
    assert!(out.contains(&a.to_string()));
    assert_eq!(out.matches(&b.to_string()).count(), 2);
    assert_eq!(out.matches("old2").count(), 1);
    let raw = r#"{"revert":{},"blocks":{"member":{"id":"member","permissions":[{"name":"CanReadAccountData","payload":{"account":"old2"}}]}}}"#;
    assert!(
        convert("roles", raw, &ids)
            .unwrap()
            .contains(&b.to_string())
    );
}

#[test]
fn domain_and_citizen_owners_are_bound() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (a, _, ids) = fixture();
    let domain = Domain::new(DomainId::try_new("unit", "universal").unwrap()).build(&a);
    roundtrip("domains", &ids, domain.id(), &domain);
    let citizen =
        r#"{"revert":{},"blocks":{"old1":{"owner":"old1","amount":"5","bonded_height":3}}}"#;
    assert_eq!(
        convert("citizens", citizen, &ids)
            .unwrap()
            .matches(&a.to_string())
            .count(),
        2
    );
    assert_eq!(
        convert("citizens", &citizen.replacen("old1", "old2", 1), &ids),
        Err(535)
    );
}

#[test]
fn sponsor_ledgers_bind_program_payout_and_beneficiary() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (a, b, ids) = fixture();
    let id = FeeSponsorProgramId::new(a, "fees".parse().unwrap());
    roundtrip(
        "fee_sponsor_programs",
        &ids,
        &id,
        &FeeSponsorProgram::new(id.clone(), b.clone()),
    );
    let key = FeeSponsorEnrollmentKey {
        program_id: id.clone(),
        beneficiary: b.clone(),
    };
    roundtrip(
        "fee_sponsor_enrollments",
        &ids,
        &key,
        &FeeSponsorEnrollment {
            key: key.clone(),
            enrolled_at_height: 1,
        },
    );
    let key = FeeSponsorVaultKey {
        program_id: id.clone(),
        asset_definition_id: asset(),
    };
    roundtrip(
        "fee_sponsor_vaults",
        &ids,
        &key,
        &FeeSponsorVault {
            key: key.clone(),
            balance: "2".parse().unwrap(),
        },
    );
    let key = FeeSponsorBudgetCounterKey {
        program_id: id,
        asset_definition_id: asset(),
        window: FeeSponsorBudgetWindow::BeneficiaryEpoch(FeeSponsorBeneficiaryEpochBudgetWindow {
            epoch: 3,
            beneficiary: b,
        }),
    };
    roundtrip(
        "fee_sponsor_budget_counters",
        &ids,
        &key,
        &FeeSponsorBudgetCounter {
            key: key.clone(),
            spent: "1".parse().unwrap(),
        },
    );
}

#[test]
fn only_the_multisig_read_scope_contains_an_account() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (_, b, ids) = fixture();
    let raw = r#"{"revert":{},"blocks":{"old1":[{"name":"CanReadStateScope","payload":{"scope":{"kind":"MultisigRecords","value":"old2"}}},{"name":"CanReadStateScope","payload":{"scope":{"kind":"ContractStatePrefix","value":"old2/"}}}]}}"#;
    let out = convert("account_permissions", raw, &ids).unwrap();
    assert!(out.contains(&b.to_string()));
    assert!(out.contains("old2/"));
}

#[test]
fn immutable_proposal_preserves_its_original_content_id() {
    use iroha_core::state::GovernanceProposalStatus;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        NetworkId,
        bridge::SccpNetworkV1,
        governance::types::{ProposalKind, SccpRouteGovernanceProposal},
        sccp::governance::{
            SccpFreezeLightClientActionV1, SccpGovernanceActionV1, SccpGovernanceProposalV1,
        },
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (proposer, _, ids) = fixture();
    let action = SccpGovernanceActionV1::FreezeLightClient(SccpFreezeLightClientActionV1 {
        network: SccpNetworkV1::TonTestnet,
    });
    let kind = ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
        proposal: Box::new(SccpGovernanceProposalV1 {
            network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"fixture",
            ))),
            base_revisions: vec![(action.subject(), 1).into()],
            actions: vec![action],
        }),
    });
    let mut id = kind.checked_fingerprint_v1().unwrap();
    let row = GovernanceProposalRecord {
        proposer,
        kind,
        created_height: 4,
        status: GovernanceProposalStatus::Enacted,
    };
    roundtrip("governance_proposals", &ids, &id, &row);
    id[0] ^= 1;
    let raw = encoded(&id, &row).replace(&row.proposer.to_string(), "old1");
    assert_eq!(convert("governance_proposals", &raw, &ids), Err(542));
}

#[test]
fn beneficiary_can_precede_registration_without_gaining_a_controller() {
    use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
    use iroha_core::state::taira_successor::encoding::owner_table;
    use iroha_data_model::account::{AccountController, MultisigMember, MultisigPolicy};
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (sponsor, _, mut ids) = fixture();
    ids.remove("old2");
    let key = |n| {
        KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    };
    let policy = MultisigPolicy::new(
        2,
        vec![
            MultisigMember::new(key(3), 1).unwrap(),
            MultisigMember::new(key(4), 1).unwrap(),
        ],
    )
    .unwrap();
    for c in [
        AccountController::single(key(2)),
        AccountController::multisig(policy),
    ] {
        let original =
            retired_literal(&predecessor_id_bytes(&c).unwrap(), TAIRA_DISCRIMINANT).unwrap();
        let target = c.account_id().unwrap();
        let key = FeeSponsorEnrollmentKey {
            program_id: FeeSponsorProgramId::new(sponsor.clone(), "first".parse().unwrap()),
            beneficiary: target.clone(),
        };
        let expected = encoded(
            &key,
            &FeeSponsorEnrollment {
                key: key.clone(),
                enrolled_at_height: 1,
            },
        );
        let source = expected
            .replace(&sponsor.to_string(), "old1")
            .replace(&target.to_string(), &original);
        let name = "fee_sponsor_enrollments";
        let converted = convert(name, &source, &ids).unwrap();
        assert_eq!(converted, expected);
        assert_eq!(owner_table(name, &converted).unwrap(), converted);
        assert_eq!(
            convert(name, &source.replace(&original, "bad"), &ids),
            Err(543)
        );
        assert_eq!(
            convert(name, &source.replace("old1", &original), &ids),
            Err(505)
        );
        assert_eq!(
            convert(name, &source.replacen(&original, "old1", 1), &ids),
            Err(518)
        );
        assert_eq!(
            convert(
                "account_permissions",
                &format!(r#"{{"revert":{{}},"blocks":{{"{original}":[]}}}}"#),
                &ids
            ),
            Err(505)
        );
        assert!(!ids.contains_key(&original));
    }
}
