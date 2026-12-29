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

/// As in the old release when somebody unregisters a trigger: an account without a permission has
/// no row any more, and a role stays.
#[test]
fn the_permissions_on_a_trigger_end_with_it_in_both_images() {
    let gone = BTreeSet::from(["bell".to_owned()]);
    let grant = |name: &str, trigger: &str| {
        format!(r#"{{"name":"{name}","payload":{{"trigger":"{trigger}"}}}}"#)
    };
    let run = grant("CanExecuteTrigger", "bell");
    let ends = [
        run.clone(),
        grant("CanModifyTrigger", "bell"),
        grant("CanModifyTriggerMetadata", "bell"),
        grant("CanUnregisterTrigger", "bell"),
    ]
    .join(",");
    // Another trigger, a permission of another kind, and one without a payload.
    let stays = [
        grant("CanExecuteTrigger", "gong"),
        grant("AppCustom", "bell"),
        r#"{"name":"CanManagePeers","payload":null}"#.to_owned(),
    ]
    .join(",");
    let raw = format!(
        concat!(
            r#"{{"revert":{{"a":{{"value":[{run}]}},"b":{{"value":[{run}]}},"c":null,"#,
            r#""d":{{"value":[{ends},{stays}]}},"e":null}},"#,
            r#""blocks":{{"b":[{stays}],"c":[{ends}],"d":[{ends},{stays}],"e":[{run},{stays}],"f":[]}}}}"#
        ),
        run = run,
        ends = ends,
        stays = stays,
    );
    // Nobody had "a" before the last block, and "c" is gone in both images. "f" was empty.
    let expected = format!(
        concat!(
            r#"{{"revert":{{"b":null,"d":{{"value":[{stays}]}},"e":null}},"#,
            r#""blocks":{{"b":[{stays}],"d":[{stays}],"e":[{stays}],"f":[]}}}}"#
        ),
        stays = stays,
    );
    let parse = |text: &str| json::from_str::<Value>(text).unwrap();
    let (left, ended) = without_triggers("account_permissions", &raw, &gone).unwrap();
    assert_eq!(parse(&left), parse(&expected));
    let words = &ended["bell"];
    assert_eq!(ended.len(), 1);
    // "a", "b" and four of "d" before the block. Four of "c", four of "d" and one of "e" now.
    assert_eq!(words.len(), 15);
    assert!(words.contains("CanExecuteTrigger of e"));
    assert!(words.contains("CanExecuteTrigger of a before the last block"));

    let role = |permissions: &str| {
        let row = format!(r#"{{"id":"ringer","permissions":[{permissions}]}}"#);
        format!(r#"{{"revert":{{"ringer":{{"value":{row}}}}},"blocks":{{"ringer":{row}}}}}"#)
    };
    let (left, ended) = without_triggers("roles", &role(&ends), &gone).unwrap();
    assert_eq!(parse(&left), parse(&role("")));
    assert!(ended["bell"].contains("CanModifyTrigger of role ringer"));

    let (same, ended) = without_triggers("roles", &role(&stays), &gone).unwrap();
    assert_eq!(parse(&same), parse(&role(&stays)));
    assert!(ended.is_empty());
    assert_eq!(without_triggers("domains", &raw, &gone), Err(540));
    let damaged = role("").replace(r#""permissions":[]"#, r#""permissions":{}"#);
    assert_eq!(without_triggers("roles", &damaged, &gone), Err(503));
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

/// The old literal of the account `old2` of the fixture.
fn left() -> String {
    use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
    let key = KeyPair::from_seed(vec![2; 32], Algorithm::Ed25519);
    let controller = iroha_data_model::account::AccountController::single(key.public_key().clone());
    retired_literal(
        &predecessor_id_bytes(&controller).unwrap(),
        TAIRA_DISCRIMINANT,
    )
    .unwrap()
}

/// The converted table with one row. Account `old1` is known and `old2` has left the network.
/// The second value is the text that the table must have.
fn after_departure(
    name: &str,
    key: &impl JsonKeyCodec,
    row: &impl JsonSerialize,
) -> (Checked<String>, String) {
    let (_, gone, mut ids) = fixture();
    ids.remove("old2");
    let expected = encoded(key, row);
    let mut raw = expected.replace(&gone.to_string(), &left());
    assert_ne!(raw, expected, "{name}");
    for (old, new) in &ids {
        raw = raw.replace(new, old);
    }
    (convert(name, &raw, &ids), expected)
}

/// In the old release an account can remove itself while a budget counter still names it. That
/// is one ordinary transaction, and it must not stop the cut.
#[test]
fn a_budget_counter_outlives_its_beneficiary() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (sponsor, gone, _) = fixture();
    let key = |sponsor: &AccountId, beneficiary: &AccountId| FeeSponsorBudgetCounterKey {
        program_id: FeeSponsorProgramId::new(sponsor.clone(), "fees".parse().unwrap()),
        asset_definition_id: asset(),
        window: FeeSponsorBudgetWindow::BeneficiaryEpoch(FeeSponsorBeneficiaryEpochBudgetWindow {
            epoch: 3,
            beneficiary: beneficiary.clone(),
        }),
    };
    let row = |key: FeeSponsorBudgetCounterKey| FeeSponsorBudgetCounter {
        key,
        spent: "1".parse().unwrap(),
    };
    let table = "fee_sponsor_budget_counters";
    let kept = key(&sponsor, &gone);
    let (converted, expected) = after_departure(table, &kept, &row(kept.clone()));
    assert_eq!(converted, Ok(expected));
    // The sponsor holds the money of the program. If it left, somebody has to decide.
    let orphan = key(&gone, &sponsor);
    let (converted, _) = after_departure(table, &orphan, &row(orphan.clone()));
    assert_eq!(converted, Err(505));
}

/// The sponsor of a program got another ID. The refusal names the row and that account, but not
/// an account that the row may name without its registration.
#[test]
fn a_refused_table_names_the_row_and_the_account_that_does_not_exist() {
    use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
    use iroha_data_model::account::AccountController;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let address = |seed| {
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let controller = AccountController::single(key.public_key().clone());
        retired_literal(
            &predecessor_id_bytes(&controller).unwrap(),
            TAIRA_DISCRIMINANT,
        )
        .unwrap()
    };
    let [known, gone, stranger] = [1, 2, 3].map(address);
    let ids = Addresses::from([(known.clone(), fixture().0.to_string())]);
    let key = |sponsor: &str, epoch: u8| {
        let program = format!(r#"{{"sponsor":"{sponsor}","name":"fees"}}"#);
        let window = format!(
            r#"{{"kind":"beneficiary_epoch","value":{{"epoch":{epoch},"beneficiary":"{stranger}"}}}}"#
        );
        let coin = asset();
        format!(r#"{{"program_id":{program},"asset_definition_id":"{coin}","window":{window}}}"#)
    };
    let rows = |keys: &[String]| {
        let rows = keys.iter().map(|key| {
            let name = json::to_json(key).unwrap();
            format!(r#"{name}:{{"key":{key},"spent":"1"}}"#)
        });
        rows.collect::<Vec<_>>().join(",")
    };
    let table = |keys: &[String]| format!(r#"{{"revert":{{}},"blocks":{{{}}}}}"#, rows(keys));
    let name = "fee_sponsor_budget_counters";

    let good = table(&[key(&known, 1)]);
    assert!(convert(name, &good, &ids).is_ok());
    assert_eq!(missing(name, &good, &ids), Vec::<String>::new());

    let first = key(&gone, 1);
    let bad = table(&[key(&known, 1), first.clone(), key(&gone, 2)]);
    assert_eq!(convert(name, &bad, &ids), Err(505));
    assert_eq!(
        missing(name, &bad, &ids),
        [format!(
            "505 in {name}, row {first} (2 such rows): the account {gone} does not exist; \
             anybody can register this address again"
        )]
    );
}

#[test]
fn a_program_outlives_the_accounts_it_only_names() {
    use iroha_data_model::nexus::{
        FeeSponsorAssetBudget, FeeSponsorEligibility, FeeSponsorMultisigOperation,
        FeeSponsorMultisigSelector, FeeSponsorProgramLifecycle, FeeSponsorRule,
        FeeSponsorRuleEffect, FeeSponsorRuleSelector,
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (sponsor, gone, _) = fixture();
    let id = FeeSponsorProgramId::new(sponsor.clone(), "fees".parse().unwrap());
    // Only a closed program can lose its payout account. An open one still pays it.
    for (lifecycle, passes) in [
        (FeeSponsorProgramLifecycle::Closed, true),
        (FeeSponsorProgramLifecycle::Closing, false),
        (FeeSponsorProgramLifecycle::Active, false),
    ] {
        let mut program = FeeSponsorProgram::new(id.clone(), gone.clone());
        program.lifecycle = lifecycle;
        let (converted, expected) = after_departure("fee_sponsor_programs", &id, &program);
        let expected = if passes { Ok(expected) } else { Err(505) };
        assert_eq!(converted, expected);
    }

    let mut rule = FeeSponsorRule::new("shared".parse().unwrap(), FeeSponsorRuleEffect::Allow);
    rule.selectors = vec![FeeSponsorRuleSelector::Multisig(
        FeeSponsorMultisigSelector {
            operations: vec![FeeSponsorMultisigOperation::Propose],
            account_ids: BTreeSet::from([sponsor, gone]).into_iter().collect(),
        },
    )];
    let amount = || "1".parse().unwrap();
    let revision = FeeSponsorProgramRevision {
        program_id: id.clone(),
        revision: 1,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![rule],
        asset_budgets: vec![FeeSponsorAssetBudget {
            asset_definition_id: asset(),
            per_transaction: amount(),
            per_block: amount(),
            per_program_epoch: amount(),
            per_beneficiary_epoch: amount(),
            reserve_floor: amount(),
            epoch_length_blocks: std::num::NonZeroU64::MIN,
        }],
    };
    let key = FeeSponsorProgramRevisionKey::new(id, 1);
    let (converted, expected) = after_departure("fee_sponsor_program_revisions", &key, &revision);
    assert_eq!(converted, Ok(expected));
}

#[test]
fn storage_records_outlive_their_accounts_and_the_authority_in_force_keeps_its_owner() {
    use iroha_data_model::sorafs::pin_registry::{
        ChunkerProfileHandle, ManifestRootCid, PinFeePayment, PinPolicy,
        ProviderIngestCompletionSignerPolicyV1, ProviderIngestFinalizedAnchorV1,
        ReplicationOrderCompletionRecord, ReplicationOrderStatus,
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (known, gone, _) = fixture();
    let authority = |owner: &AccountId, signer: &AccountId| {
        ProviderIngestCompletionAuthorityV1::new(
            owner.clone(),
            signer.clone(),
            ProviderIngestCompletionSignerPolicyV1 {
                policy_id: [1; 32],
                revision: 1,
                predecessor_digest: None,
                policy_digest: [2; 32],
            },
        )
    };
    let provider = ProviderId::new([3; 32]);
    let table = "provider_ingest_completion_authorities";
    let (converted, expected) = after_departure(table, &provider, &authority(&known, &gone));
    assert_eq!(converted, Ok(expected));
    let (converted, _) = after_departure(table, &provider, &authority(&gone, &known));
    assert_eq!(converted, Err(505));

    let digest = ManifestDigest::new([4; 32]);
    let root = [&[1u8, 113, 31, 32][..], &[5; 32]].concat();
    let root = ManifestRootCid::try_from(root).unwrap();
    let mut manifest = PinManifestRecord::new(
        digest,
        root,
        ChunkerProfileHandle {
            profile_id: 1,
            namespace: "sorafs".to_owned(),
            name: "sf1".to_owned(),
            semver: "1.0.0".to_owned(),
            multihash_code: 31,
        },
        [6; 32],
        [7; 32],
        8,
        PinPolicy::default(),
        gone.clone(),
        9,
        None,
        None,
        Default::default(),
    );
    manifest.record_pin_fee_payment(PinFeePayment {
        paid_by: gone.clone(),
        fee_asset_id: asset(),
        treasury_account_id: gone.clone(),
        amount: "1".parse().unwrap(),
    });
    let (converted, expected) = after_departure("pin_manifests", &digest, &manifest);
    assert_eq!(converted, Ok(expected));

    let id = ReplicationOrderId::new([10; 32]);
    let order = ReplicationOrderRecord {
        order_id: id,
        manifest_digest: digest,
        manifest_root_cid: root,
        musubi_archive: None,
        issued_by: gone.clone(),
        issued_epoch: 10,
        deadline_epoch: 20,
        canonical_order: vec![11],
        assignment_revision: 1,
        provider_completions: vec![ReplicationOrderCompletionRecord {
            provider_id: provider,
            completed_by: gone.clone(),
            completion_epoch: 12,
            assignment_revision: 1,
            // The authority of that time. The provider may have another owner now.
            completion_authority: authority(&gone, &gone),
            finalized_anchor: ProviderIngestFinalizedAnchorV1 {
                height: 13,
                block_hash: [14; 32],
            },
        }],
        status: ReplicationOrderStatus::Completed(12),
    };
    let (converted, expected) = after_departure("replication_orders", &id, &order);
    assert_eq!(converted, Ok(expected));
}

/// The owner of an asset definition can grant a permission that names an account which nobody
/// has registered. The holder of a permission is always an account.
#[test]
fn a_permission_may_name_an_account_that_does_not_exist() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (holder, gone, mut ids) = fixture();
    ids.remove("old2");
    let left = left();
    for (name, payload) in [
        ("CanMintAssetToAccount", r#"{"account":"GONE"}"#),
        ("CanSetAssetHoldingLimit", r#"{"account":"GONE"}"#),
        ("CanRegisterTrigger", r#"{"authority":"GONE"}"#),
        ("CanBurnAsset", r#"{"asset":"DEF#GONE"}"#),
        (
            "CanModifyAssetMetadata",
            r#"{"asset":"DEF#GONE#dataspace:7"}"#,
        ),
        (
            "CanReadStateScope",
            r#"{"scope":{"kind":"MultisigRecords","value":"GONE"}}"#,
        ),
        ("CanManageFeeSponsorProgram", r#"{"sponsor":"GONE"}"#),
        (
            "CanEnrollFeeSponsorProgram",
            r#"{"program_id":{"name":"fees","sponsor":"GONE"}}"#,
        ),
        // The signed digest of the order keeps its bytes.
        (
            "CanExecuteSettlement",
            concat!(
                r#"{"debited_asset":"DEF#GONE","intent_hash":"kept","#,
                r#""settlement_id":{"owner":"GONE","reference":"old1"}}"#
            ),
        ),
        (
            "CanPrepareAmx",
            r#"{"approval":{"debited_asset":"DEF#GONE","transaction_id":"kept"}}"#,
        ),
    ] {
        let table = |holder: &str, named: &str| {
            let payload = payload
                .replace("DEF", &asset().to_string())
                .replace("GONE", named);
            format!(
                r#"{{"revert":{{}},"blocks":{{"{holder}":[{{"name":"{name}","payload":{payload}}}]}}}}"#
            )
        };
        assert_eq!(
            convert("account_permissions", &table("old1", &left), &ids),
            Ok(table(&holder.to_string(), &gone.to_string())),
            "{name}"
        );
        assert_eq!(
            convert("account_permissions", &table(&left, &left), &ids),
            Err(505),
            "{name}"
        );
        let wrong = convert("account_permissions", &table("old1", "nobody"), &ids);
        assert_eq!(wrong, Err(543), "{name}");
    }
}

/// The rule for keys would make an ordinary account out of it.
#[test]
fn a_named_account_of_the_network_keeps_its_kind_without_a_registration() {
    use iroha_adoption_import::{PredecessorDerivation, retired_literal};
    use iroha_data_model::account::protocol_domains::PROFILE_KEYLESS_ROLE;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (_, _, ids) = fixture();
    let fields = [
        b"sora-nexus-v1".to_vec(),
        b"gov.bond_escrow_account".to_vec(),
    ];
    let id = AccountId::protocol(PROFILE_KEYLESS_ROLE, &[&fields[0], &fields[1]]);
    let retired = PredecessorDerivation::NonSigningKey(fields.to_vec());
    let retired = retired.retired_id(PROFILE_KEYLESS_ROLE);
    let old = retired_literal(&retired, TAIRA_DISCRIMINANT).unwrap();
    assert_eq!(named(&ids, &old), Ok(id.to_string()));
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
