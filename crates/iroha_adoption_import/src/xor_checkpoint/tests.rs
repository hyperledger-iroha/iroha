//! Minamoto balance owners and burn beneficiaries share the same checked mapping.

use std::sync::Arc;

use super::*;
use crate::{
    sora2_claim::{ClaimDecision, ClaimRefusal, decide_claims},
    tests::{bytes, list, nested, rekey_with_derived, text, vectors},
};
use iroha_claim_issuer::{
    BurnRemark, ClaimRequest, IssuanceAccess, RESERVATION_START_BLOCK, Remark, Sora2TxHash,
};
use iroha_data_model::{Registrable, account::AccountId};

use iroha_primitives::numeric::NumericSpec;

fn signing_policy() -> publication::SigningPolicy {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;

    let key = KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519);
    publication::SigningPolicy {
        crypto: CryptoAdmissionPolicyV1::new(Algorithm::ALL.to_vec()).unwrap(),
        issuer: AccountId::new(key.public_key().clone()),
    }
}

fn target_definition(id: &AssetDefinitionId, total: &Quantity) -> AssetDefinition {
    target_definition_with_owner(id, total, 0)
}

fn target_definition_with_owner(
    id: &AssetDefinitionId,
    total: &Quantity,
    index: usize,
) -> AssetDefinition {
    definition_with_policy(
        id,
        total,
        index,
        NumericSpec::fractional(XOR_QUANTITY_SCALE),
        AssetBalancePolicy::Global,
    )
}

fn definition_with_policy(
    id: &AssetDefinitionId,
    total: &Quantity,
    index: usize,
    spec: NumericSpec,
    policy: AssetBalancePolicy,
) -> AssetDefinition {
    let root = vectors();
    let owner =
        AccountIdBytes::parse(&bytes(&list(&root, "positive")[index], "new_id_hex")).unwrap();
    let asset = AssetDefinition::new(id.clone(), "XOR", spec, policy, None)
        .build(&AccountId::from_id_bytes(owner));
    // Registration initializes the total to zero. Read back a persisted
    // definition whose total is independent of the imported holding rows.
    let mut value = norito::json::to_value(&asset).unwrap();
    value.as_object_mut().unwrap().insert(
        "total_quantity".into(),
        norito::json::to_value(total).unwrap(),
    );
    norito::json::from_value(value).unwrap()
}

fn claim_remark(version: u64, recipient: &str) -> Arc<Remark> {
    Arc::new(Remark::Claim {
        version,
        recipient: recipient.to_owned(),
    })
}

/// `mint` as a stranger's applied mint of its own asset.
fn foreign(mint: &CommittedClaim) -> CommittedClaim {
    let mut uuid = mint.definition.aid_bytes();
    uuid[15] ^= 0xFF;
    CommittedClaim {
        authority: vec![0x66; 36],
        definition: AssetDefinitionId::from_uuid_bytes(uuid).unwrap(),
        ..mint.clone()
    }
}

fn exercise(test: impl FnOnce(XorSource<'_>, &AdoptionRekey)) {
    exercise_at(100, test);
}

fn exercise_at(height: u64, test: impl FnOnce(XorSource<'_>, &AdoptionRekey)) {
    let root = vectors();
    let keys = list(&root, "positive");
    let rekey = rekey_with_derived(&root);
    let derived = DerivedInventory::of(&rekey, height);
    let mut uuid = [0; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    uuid[15] = 1;
    let definition = AssetDefinitionId::from_uuid_bytes(uuid).unwrap();
    let holdings = vec![RetiredXorBalance {
        retired: bytes(&keys[0], "retired_id_hex"),
        definition: definition.clone(),
        scope: AssetBalanceScope::Global,
        amount: "15.000000001".parse().unwrap(),
    }];
    let total: XorQuantity = "15.000000001".parse().unwrap();
    let burns = VerifiedBurns::new(&[0u8, 1, 2].map(|n| BurnRemark {
        sora2_tx_hash: Sora2TxHash::from_bytes([n + 1; 32]),
        burn_index: 0,
        sora2_block: RESERVATION_START_BLOCK + u64::from(n),
        amount: 5_u32.into(),
        remark: claim_remark(1, nested(&keys[usize::from(n)], "retired_i105", "sora")),
    }))
    .unwrap();
    // The claim signer holds nothing and is never mapped.
    let signer = bytes(&keys[5], "retired_id_hex");
    let claim_authorities = BTreeSet::from([signer.clone()]);
    let mints = [CommittedClaim {
        height,
        applied: true,
        sora2_tx_hash: format!(" 0x{} ", "01".repeat(32)),
        recipient_literal: nested(&keys[0], "retired_i105", "sora").to_owned(),
        authority: signer,
        definition: definition.clone(),
        destination: bytes(&keys[0], "retired_id_hex"),
        amount: 5_u32.into(),
    }];
    let reservations = [ClaimStoreRecord {
        sora2_tx_hash: "02".repeat(32),
        claimed: true,
    }];
    test(
        XorSource {
            height: NonZeroU64::new(height).unwrap(),
            definition: &definition,
            definition_owner: &bytes(&keys[0], "retired_id_hex"),
            total: &total,
            holdings,
            derived: &derived,
            burns: &burns,
            mints: &mints,
            claim_authorities: &claim_authorities,
            reservations: &reservations,
        },
        &rekey,
    );
}

#[test]
fn one_inventory_preserves_balances_and_unpaid_claims_without_repaying_mints() {
    exercise(|source, rekey| {
        let snapshot = XorCheckpoint::prepare(source, rekey).unwrap();
        let root = vectors();
        let rows = list(&root, "positive");
        let target =
            |index: usize| AccountIdBytes::parse(&bytes(&rows[index], "new_id_hex")).unwrap();
        let table = snapshot.recipients(rekey).unwrap();
        assert_eq!(table.len(), 3);
        assert!(table[0].consumed);
        assert!(table[0].payable().is_none());
        assert!(!table[1].holds.is_empty());
        assert!(table[1].payable().is_none());
        assert_eq!(table[2].payable().unwrap().recipient.id(), target(2));
        assert!(matches!(
            snapshot.controllers()[&target(2)],
            AccountController::Multisig(_)
        ));
        assert_eq!(snapshot.balances().balances().len(), 1);
        assert_eq!(snapshot.accounts().rows().len(), 3);
        let claims = snapshot.claims();
        let first = Sora2TxHash::from_bytes([1; 32]);
        assert_eq!(
            claims.exclusions.consumed().claims(&first)[0].carried_destination,
            Some(target(0))
        );
        assert!(claims.exclusions.consumed().other_asset_mints().is_empty());
        assert!(claims.unexpected.is_empty());
        let hashes = [
            "01".repeat(32),
            "02".repeat(32),
            "03".repeat(32),
            "03".repeat(32),
        ];
        let requests = hashes.each_ref().map(|hash| ClaimRequest {
            sora2_tx_hash: hash,
            stated_recipient: None,
        });
        let mapping = ClaimRekey::attested(rekey, &claims.derived, 100).unwrap();
        let decisions = decide_claims(&requests, &claims.burns, &claims.exclusions, &mapping);
        assert!(matches!(
            decisions[0],
            ClaimDecision::Refuse(ClaimRefusal::AlreadyClaimed)
        ));
        assert!(matches!(
            decisions[1],
            ClaimDecision::Refuse(ClaimRefusal::Held(_))
        ));
        let ClaimDecision::Pay(payment) = &decisions[2] else {
            panic!("the unpaid multisig recipient must remain claimable");
        };
        assert_eq!(payment.recipient.recipient.id(), target(2));
        assert_eq!(payment.amount, "5".parse::<XorQuantity>().unwrap());
        assert!(matches!(
            decisions[3],
            ClaimDecision::Refuse(ClaimRefusal::RequestedTwice)
        ));
        assert!(snapshot.recipients(&AdoptionRekey::new()).is_err());
    });
}

#[test]
fn refuses_missing_controller_consumption_burn_and_reservation_even_with_matching_supply() {
    exercise(|source, rekey| {
        let id = source.definition;
        let definition = target_definition(id, source.total.as_quantity());
        let snapshot = XorCheckpoint::prepare(source, rekey).unwrap();
        let target = || {
            snapshot
                .balances()
                .balances()
                .iter()
                .map(|(asset, amount)| (asset.clone(), amount.as_quantity().clone()))
        };
        let claims = snapshot.claims();
        snapshot
            .reconcile(&definition, target(), snapshot.controllers(), claims)
            .unwrap();
        assert!(matches!(
            snapshot.reconcile(&definition, [], snapshot.controllers(), claims),
            Err(XorCheckpointError::Balance(_))
        ));
        assert!(matches!(
            snapshot.reconcile(&definition, target(), &BTreeMap::new(), claims),
            Err(XorCheckpointError::Controllers)
        ));
        let missing = XorClaimInventory {
            burns: VerifiedBurns::default(),
            ..claims.clone()
        };
        let unreserved = XorClaimInventory {
            exclusions: PaymentExclusions::new(claims.exclusions.consumed().clone(), &[], &[]),
            ..claims.clone()
        };
        let unpaid = XorClaimInventory {
            exclusions: PaymentExclusions::new(
                ConsumedBurns::at_checkpoint(&[], 100, id),
                &[],
                &[ClaimStoreRecord {
                    sora2_tx_hash: "02".repeat(32),
                    claimed: true,
                }],
            ),
            ..claims.clone()
        };
        for changed in [missing, unreserved, unpaid] {
            assert!(matches!(
                snapshot.reconcile(&definition, target(), snapshot.controllers(), &changed),
                Err(XorCheckpointError::Claims)
            ));
        }
    });
}

#[test]
fn refuses_mixed_heights_and_unreadable_payments_before_any_holding_is_carried() {
    exercise(|mut source, rekey| {
        source.height = NonZeroU64::new(101).unwrap();
        assert!(matches!(
            XorCheckpoint::prepare(source, rekey),
            Err(XorCheckpointError::Inventory(_))
        ));
    });
    exercise(|source, rekey| {
        let mut mints = source.mints.to_vec();
        mints[0].height = 101;
        assert!(matches!(
            XorCheckpoint::prepare(
                XorSource {
                    mints: &mints,
                    ..source
                },
                rekey
            ),
            Err(XorCheckpointError::ClaimHeight(101))
        ));
    });
    exercise(|source, rekey| {
        let records = [ClaimStoreRecord {
            sora2_tx_hash: "unreadable".into(),
            claimed: true,
        }];
        assert!(matches!(
            XorCheckpoint::prepare(
                XorSource {
                    reservations: &records,
                    ..source
                },
                rekey
            ),
            Err(XorCheckpointError::UnresolvedPayment)
        ));
    });
}

#[test]
fn an_applied_hash_requires_one_matching_burn_amount_and_destination() {
    for case in [
        "underpaid",
        "misdirected",
        "orphan",
        "duplicate",
        "zero",
        "ambiguous",
    ] {
        exercise(|source, rekey| {
            let mut mints = source.mints.to_vec();
            let mut burns = source
                .burns
                .in_table_order()
                .into_iter()
                .cloned()
                .collect::<Vec<_>>();
            match case {
                "underpaid" => mints[0].amount = 1_u32.into(),
                "misdirected" => {
                    mints[0].destination =
                        bytes(&list(&vectors(), "positive")[1], "retired_id_hex");
                }
                "orphan" => mints[0].sora2_tx_hash = "ff".repeat(32),
                "duplicate" => {
                    let mut duplicate = mints[0].clone();
                    duplicate.sora2_tx_hash = "01".repeat(32);
                    mints.push(duplicate);
                }
                "zero" => {
                    burns[0].amount = 0_u32.into();
                    mints[0].amount = 0_u32.into();
                }
                "ambiguous" => burns.push(BurnRemark {
                    burn_index: 1,
                    ..burns[0].clone()
                }),
                _ => unreachable!(),
            }
            let burns = VerifiedBurns::new(&burns).unwrap();
            let result = XorCheckpoint::prepare(
                XorSource {
                    mints: &mints,
                    burns: &burns,
                    ..source
                },
                rekey,
            );
            assert!(
                matches!(result, Err(XorCheckpointError::UnresolvedPayment)),
                "{case}"
            );
        });
    }
}

/// D1 through the import: a stranger mints its own asset with the hash of an
/// unpaid burn. For the exact entitlement it once counted as the payment, for
/// another amount it stopped the adoption, and so did a destination that `R`
/// refuses. It is evidence only.
#[test]
fn a_foreign_mint_neither_pays_nor_blocks_the_checkpoint() {
    let root = vectors();
    let refused = list(&root, "negative")
        .iter()
        .find(|entry| text(entry, "refusal") == "invalid_multisig_policy")
        .map(|entry| bytes(entry, "input_hex"))
        .unwrap();
    let beneficiary = bytes(&list(&root, "positive")[2], "retired_id_hex");
    for amount in [5_u32, 1] {
        for destination in [&beneficiary, &refused] {
            exercise(|source, rekey| {
                assert_eq!(rekey.rekey(destination).is_err(), destination == &refused);
                let stranger = CommittedClaim {
                    sora2_tx_hash: "03".repeat(32),
                    destination: destination.clone(),
                    amount: amount.into(),
                    ..foreign(&source.mints[0])
                };
                let mints = [source.mints[0].clone(), stranger.clone()];
                let source = XorSource {
                    mints: &mints,
                    ..source
                };
                let snapshot = XorCheckpoint::prepare(source, rekey).unwrap();
                let rows = snapshot.recipients(rekey).unwrap();
                assert!(rows[0].consumed);
                assert!(!rows[2].consumed && rows[2].holds.is_empty());
                assert!(rows[2].payable().is_some());
                assert_eq!(snapshot.accounts().rows().len(), 3);
                let claims = snapshot.claims();
                assert_eq!(claims.exclusions.consumed().other_asset_mints(), [stranger]);
                assert!(claims.unexpected.is_empty());
            });
        }
    }
}

#[test]
fn an_unexpected_claim_authority_is_reported_and_still_paid() {
    exercise(|source, rekey| {
        let paid = source.mints.to_vec();
        let mints = [paid[0].clone(), foreign(&paid[0])];
        for approved in [BTreeSet::new(), BTreeSet::from([vec![0x66; 36]])] {
            let snapshot = XorCheckpoint::prepare(
                XorSource {
                    holdings: source.holdings.clone(),
                    mints: &mints,
                    claim_authorities: &approved,
                    ..source
                },
                rekey,
            )
            .unwrap();
            assert_eq!(snapshot.claims().unexpected, paid);
            assert!(snapshot.recipients(rekey).unwrap()[0].consumed);
        }
    });
}

#[test]
fn a_rejected_mint_cannot_consume_an_unpaid_burn() {
    exercise(|source, rekey| {
        let rejected = [CommittedClaim {
            applied: false,
            ..source.mints[0].clone()
        }];
        let snapshot = XorCheckpoint::prepare(
            XorSource {
                mints: &rejected,
                ..source
            },
            rekey,
        )
        .unwrap();
        assert_eq!(snapshot.claims().rejected, rejected);
        let rows = snapshot.recipients(rekey).unwrap();
        assert!(rows[0].payable().is_some());
        assert!(rows[1].payable().is_none());
    });
}

#[test]
fn a_scoped_protocol_holding_keeps_its_derived_owner_without_a_signing_key() {
    exercise(|mut source, rekey| {
        let vectors = vectors();
        let derived = &list(&vectors, "derived")[0];
        let owner = AccountIdBytes::parse(&bytes(derived, "new_id_hex")).unwrap();
        let scope = AssetBalanceScope::Dataspace(7_u64.into());
        source.holdings[0].retired = bytes(derived, "retired_id_hex");
        source.holdings[0].scope = scope;
        let asset = AssetId::with_scope(
            source.definition.clone(),
            iroha_data_model::account::AccountId::from_id_bytes(owner),
            scope,
        );
        let definition = target_definition(source.definition, source.total.as_quantity());
        let total = source.total;
        let snapshot = XorCheckpoint::prepare(source, rekey).unwrap();
        assert_eq!(snapshot.balances().balances().get(&asset), Some(total));
        assert!(!snapshot.controllers().contains_key(&owner));
        assert_eq!(snapshot.accounts().rows().len(), 4);
        let claims = snapshot.claims();
        assert!(matches!(
            snapshot.reconcile(
                &definition,
                [(asset.clone(), total.as_quantity().clone())],
                snapshot.controllers(),
                claims,
            ),
            Err(XorCheckpointError::ScopedHolding)
        ));
        let mut changed = claims.clone();
        changed.derived = DerivedInventory::of(&AdoptionRekey::new(), 100);
        assert!(matches!(
            snapshot.reconcile(
                &definition,
                [(asset, total.as_quantity().clone())],
                snapshot.controllers(),
                &changed,
            ),
            Err(XorCheckpointError::Claims)
        ));
    });
}

#[test]
fn conservation_alone_cannot_approve_an_unusable_currency() {
    exercise(|source, rekey| {
        let id = source.definition;
        let total = source.total.as_quantity();
        let snapshot = XorCheckpoint::prepare(source, rekey).unwrap();
        let reconcile = |definition: &AssetDefinition| {
            let balances = snapshot
                .balances()
                .balances()
                .iter()
                .map(|(asset, amount)| (asset.clone(), amount.as_quantity().clone()));
            snapshot.reconcile(
                definition,
                balances,
                snapshot.controllers(),
                snapshot.claims(),
            )
        };
        for (spec, policy) in [
            (NumericSpec::default(), AssetBalancePolicy::Global),
            (NumericSpec::fractional(10), AssetBalancePolicy::Global),
            (
                NumericSpec::fractional(XOR_QUANTITY_SCALE),
                AssetBalancePolicy::DataspaceRestricted,
            ),
        ] {
            assert!(matches!(
                reconcile(&definition_with_policy(id, total, 0, spec, policy)),
                Err(XorCheckpointError::CurrencyShape)
            ));
        }
        let mut definition = target_definition(id, total);
        reconcile(&definition).unwrap();
        for policy in [Mintable::Once, Mintable::Not] {
            definition.set_mintable(policy);
            assert!(matches!(
                reconcile(&definition),
                Err(XorCheckpointError::MintPolicy)
            ));
        }
    });
}

#[test]
fn transparent_claims_must_stay_usable_after_adoption() {
    use iroha_data_model::asset::definition::AssetConfidentialPolicy;
    exercise(|source, _| {
        let mut definition = target_definition(source.definition, source.total.as_quantity());
        let check = |asset: &AssetDefinition| validate_network_currency(asset, source.height.get());
        definition.set_confidential_policy(AssetConfidentialPolicy::convertible());
        check(&definition).unwrap();
        definition.set_confidential_policy(AssetConfidentialPolicy::shielded_only());
        assert!(matches!(
            check(&definition),
            Err(XorCheckpointError::ConfidentialPolicy)
        ));
        let mut encoded = norito::json::to_value(&AssetConfidentialPolicy::convertible()).unwrap();
        encoded.as_object_mut().unwrap().insert(
            "pending_transition".into(),
            norito::json::Value::Object(
                [
                    ("previous_mode".into(), "Convertible".into()),
                    ("new_mode".into(), "ShieldedOnly".into()),
                    ("effective_height".into(), 200_u64.into()),
                    ("conversion_window".into(), 20_u64.into()),
                    (
                        "transition_id".into(),
                        norito::json::to_value(&iroha_crypto::Hash::prehashed([5; 32])).unwrap(),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
        );
        let policy: AssetConfidentialPolicy = norito::json::from_value(encoded).unwrap();
        assert!(policy.pending_transition_is_valid());
        definition.set_confidential_policy(policy);
        assert!(matches!(
            check(&definition),
            Err(XorCheckpointError::ConfidentialPolicy)
        ));
    });
}

#[test]
fn malformed_or_restrictive_issuer_rules_prevent_claim_activation() {
    use iroha_data_model::asset::AssetSubjectBindingV1;
    use iroha_primitives::json::Json;
    exercise(|source, _| {
        let mut definition = target_definition(source.definition, source.total.as_quantity());
        let subject = definition.owned_by().clone();
        let mut check = |value: Json| {
            definition.metadata_mut().insert(
                ASSET_ISSUER_USAGE_POLICY_METADATA_KEY.parse().unwrap(),
                value,
            );
            validate_network_currency(&definition, source.height.get())
        };
        let mut policy = AssetIssuerUsagePolicyV1::default();
        check(Json::new(&policy)).unwrap();
        policy.require_subject_binding = true;
        assert!(matches!(
            check(Json::new(&policy)),
            Err(XorCheckpointError::UsagePolicy)
        ));
        policy.require_subject_binding = false;
        policy.subject_bindings.insert(
            subject,
            AssetSubjectBindingV1 {
                allowed_dataspaces: [7_u64.into()].into(),
                ..AssetSubjectBindingV1::default()
            },
        );
        assert!(matches!(
            check(Json::new(&policy)),
            Err(XorCheckpointError::UsagePolicy)
        ));
        assert!(matches!(
            check(Json::new("invalid")),
            Err(XorCheckpointError::UsagePolicy)
        ));
    });
}

#[test]
fn unchanged_holdings_cannot_cover_a_wrong_stored_supply() {
    exercise(|source, rekey| {
        let id = source.definition;
        let checkpoint = XorCheckpoint::prepare(source, rekey).unwrap();
        let target = || {
            checkpoint
                .balances()
                .balances()
                .iter()
                .map(|(asset, amount)| (asset.clone(), amount.as_quantity().clone()))
        };
        for total in ["15", "15.000000002"] {
            let definition = target_definition(id, &total.parse().unwrap());
            assert!(matches!(
                checkpoint.reconcile(
                    &definition,
                    target(),
                    checkpoint.controllers(),
                    checkpoint.claims()
                ),
                Err(XorCheckpointError::StoredSupply { .. })
            ));
        }
    });
}

#[test]
fn empty_ledger_still_requires_the_certified_xor_definition() {
    exercise(|mut source, rekey| {
        source.holdings.clear();
        let zero = XorQuantity::zero();
        let source = XorSource {
            total: &zero,
            ..source
        };
        let definition = target_definition(source.definition, source.total.as_quantity());
        let checkpoint = XorCheckpoint::prepare(source, rekey).unwrap();
        checkpoint
            .reconcile(
                &definition,
                [],
                checkpoint.controllers(),
                checkpoint.claims(),
            )
            .unwrap();
        let mut uuid = [0; 16];
        uuid[6] = 0x40;
        uuid[8] = 0x80;
        uuid[15] = 2;
        let other = AssetDefinitionId::from_uuid_bytes(uuid).unwrap();
        let definition = target_definition(&other, zero.as_quantity());
        assert!(matches!(
            checkpoint.reconcile(
                &definition,
                [],
                checkpoint.controllers(),
                checkpoint.claims()
            ),
            Err(XorCheckpointError::Balance(
                XorBalanceError::WrongDefinition { .. }
            ))
        ));
    });
}

#[test]
fn signed_checkpoint_publication_restarts_without_double_issuance_or_balance_drift() {
    use super::publication::{Access, AdoptionPlan, Export, ExportPin, Target};
    use iroha_claim_issuer::{
        CertifiedHistory, ClaimService, FinalizedHeads, FreezeAnchor, HistoryView, Lookup, Outcome,
        Reservation, ServiceError,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::runtime::{
        adoption::certificate::{
            AdoptionCertificateV1, test_fixtures::synthetic_adoption_certificate,
        },
        checkpoint::RuntimeAdoptionAnchorV1,
    };
    let (fixture, keys) = synthetic_adoption_certificate();
    let network = fixture.record.network;
    let claim_signer = KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519);
    exercise_at(fixture.record.height, |mut source, rekey| {
        let anchor = FreezeAnchor {
            network: *network.as_bytes(),
            checkpoint: fixture.record.height,
            checkpoint_hash: fixture.record.block_hash,
            cutoff: RESERVATION_START_BLOCK + 2,
            cutoff_hash: [8; 32],
        };
        let definition = target_definition(source.definition, source.total.as_quantity());
        // The exact supply is independent of these rows. Exercise Ed25519,
        // multisig, both ML-DSA curves and a protocol escrow.
        let root = vectors();
        let positive = list(&root, "positive");
        let escrow = &list(&root, "derived")[0];
        let amounts = [
            (&positive[0], "1.123456789"),
            (&positive[2], "1.876543211"),
            (&positive[9], "0.000000001"),
            (&positive[24], "3"),
            (escrow, "9"),
        ];
        let mut proofs = BTreeMap::new();
        source.holdings.clear();
        for (number, (entry, value)) in (1_u8..).zip(amounts) {
            let row = RetiredXorBalance {
                retired: bytes(entry, "retired_id_hex"),
                definition: source.definition.clone(),
                scope: AssetBalanceScope::Global,
                amount: value.parse().unwrap(),
            };
            let release = (entry == escrow).then_some([8; 32]);
            proofs.insert(
                (row.retired.clone(), row.scope),
                Access::bind(anchor, &row, [number; 32], release).unwrap(),
            );
            source.holdings.push(row);
        }
        let rejected = CommittedClaim {
            applied: false,
            ..source.mints[0].clone()
        };
        // A stranger's own asset, minted for the unpaid beneficiary's exact
        // entitlement with that burn's hash.
        let stranger = CommittedClaim {
            sora2_tx_hash: "03".repeat(32),
            destination: bytes(&list(&vectors(), "positive")[2], "retired_id_hex"),
            ..foreign(&source.mints[0])
        };
        let mints = [source.mints[0].clone(), rejected.clone(), stranger.clone()];
        // A verified burn whose remark cannot be read.
        let mut burns: Vec<_> = source.burns.in_table_order().into_iter().cloned().collect();
        burns.push(BurnRemark {
            sora2_tx_hash: Sora2TxHash::from_bytes([4; 32]),
            burn_index: 0,
            sora2_block: anchor.cutoff,
            amount: 5_u32.into(),
            remark: Arc::new(Remark::Unreadable(b"not json".to_vec())),
        });
        for (hash, entry) in [(5, &positive[24]), (6, &positive[2])] {
            burns.push(BurnRemark {
                sora2_tx_hash: Sora2TxHash::from_bytes([hash; 32]),
                burn_index: 0,
                sora2_block: anchor.cutoff,
                amount: "0.000000001".parse().unwrap(),
                remark: claim_remark(2, nested(entry, "new_i105", "sora")),
            });
        }
        let burns = VerifiedBurns::new(&burns).unwrap();
        // Without an approved list the import reports every payment.
        let paid = source.mints[0].clone();
        let claim_authorities = BTreeSet::new();
        let source = XorSource {
            burns: &burns,
            mints: &mints,
            claim_authorities: &claim_authorities,
            ..source
        };
        let export = Export::encode_source(
            anchor,
            fixture.record.predecessor_world_root,
            source,
            definition,
            signing_policy(),
            proofs,
        )
        .unwrap();
        let pin = ExportPin::of(&export);
        let mut damaged = export.clone();
        damaged[5] ^= 1;
        assert!(Export::read(damaged.as_slice(), pin, rekey).is_err());
        assert!(Export::read(&export[1..], pin, rekey).is_err());
        assert!(Export::read(export.as_slice(), pin, &AdoptionRekey::new()).is_err());
        let candidate = Export::read(export.as_slice(), pin, rekey).unwrap();
        let target = candidate.target().unwrap();
        assert_eq!(target.balances.len(), amounts.len());
        assert_eq!(
            target.definition.total_quantity(),
            &"15.000000001".parse::<Quantity>().unwrap()
        );
        for (entry, value) in amounts {
            let id = AccountIdBytes::parse(&bytes(entry, "new_id_hex")).unwrap();
            let owner = AccountId::from_id_bytes(id);
            let asset = AssetId::new(target.definition.id().clone(), owner.clone());
            assert!(
                target
                    .balances
                    .contains(&(asset.clone(), value.parse().unwrap()))
            );
            let (_, proof) = target.access.iter().find(|(key, _)| key == &asset).unwrap();
            assert_eq!(proof.release.is_some(), entry == escrow);
            assert_eq!(
                target
                    .controllers
                    .iter()
                    .any(|(account, _)| *account == owner),
                entry != escrow
            );
        }
        let committee = keys
            .iter()
            .map(|key| key.public_key().clone())
            .collect::<Vec<_>>();
        let owner = tempfile::tempdir().unwrap();
        let path = owner.path().canonicalize().unwrap();
        // The requested name can match a naive first staging candidate.
        // Publication must still leave it in place after cleaning up.
        let file = path.join(format!(".xor-stage-{}-0", std::process::id()));
        target.publish(&file).unwrap();
        target.publish(&file).unwrap();
        let mut restored: Target =
            norito::decode_canonical(&std::fs::read(&file).unwrap()).unwrap();
        let reviewed = candidate.reconcile_evidence(&restored).unwrap();
        let plan = AdoptionPlan {
            network,
            imported_state_root: fixture.record.imported_state_root,
            selection: fixture.record.selection,
            committee: &committee,
            facts: &fixture.facts,
            approval: fixture.authorization.approval,
        };
        let reconcile = |value: &Target| candidate.reconcile(value, plan);
        for invalid in [
            AdoptionPlan {
                network: iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                        b"other network",
                    )),
                ),
                ..plan
            },
            AdoptionPlan {
                imported_state_root: [0; 32],
                ..plan
            },
            AdoptionPlan {
                approval: [0; 32],
                ..plan
            },
            AdoptionPlan {
                committee: &committee[..3],
                ..plan
            },
            AdoptionPlan {
                committee: &vec![committee[0].clone(); 4],
                ..plan
            },
        ] {
            assert!(candidate.reconcile(&restored, invalid).is_err());
        }
        restored.controllers.push(restored.controllers[0].clone());
        assert!(reconcile(&restored).is_err());
        restored.controllers.pop();
        let (one, rest) = restored.balances.split_first_mut().unwrap();
        std::mem::swap(&mut one.1, &mut rest[0].1);
        assert!(reconcile(&restored).is_err());
        let (one, rest) = restored.balances.split_first_mut().unwrap();
        std::mem::swap(&mut one.1, &mut rest[0].1);
        assert_eq!(restored.rejected, std::slice::from_ref(&rejected));
        restored.rejected.clear();
        assert!(reconcile(&restored).is_err());
        restored.rejected.push(rejected);
        // The read-back must return the same evidence lists.
        assert_eq!(restored.other_asset_mints, std::slice::from_ref(&stranger));
        assert_eq!(restored.unexpected_authorities, std::slice::from_ref(&paid));
        let refused = |value: &Target| {
            matches!(
                reconcile(value),
                Err(super::publication::ExchangeError::Evidence(
                    "claim execution evidence"
                ))
            )
        };
        restored.other_asset_mints.clear();
        assert!(refused(&restored));
        restored.other_asset_mints = vec![CommittedClaim {
            amount: 1_u32.into(),
            ..stranger.clone()
        }];
        assert!(refused(&restored));
        restored.other_asset_mints = vec![stranger];
        restored.unexpected_authorities.clear();
        assert!(refused(&restored));
        restored.unexpected_authorities = vec![paid.clone(), paid.clone()];
        assert!(refused(&restored));
        restored.unexpected_authorities = vec![paid];
        let original = restored.signing.clone();
        restored.signing.issuer = AccountId::new(keys[1].public_key().clone());
        assert!(reconcile(&restored).is_err());
        restored.signing = original.clone();
        restored.signing.crypto =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Ed25519,
            ])
            .unwrap();
        assert!(reconcile(&restored).is_err());
        restored.signing = original;
        let (record, authorization) = reconcile(&restored).unwrap();
        assert_eq!(authorization.import_evidence, reviewed);
        assert_eq!(authorization.boundary, fixture.facts.digest().unwrap());
        assert_eq!(authorization.digest().unwrap(), record.authorization);
        let statements = keys
            .iter()
            .map(|key| {
                RuntimeAdoptionAnchorV1::statement(&record, key.public_key().clone())
                    .unwrap()
                    .sign(key.private_key())
                    .unwrap()
            })
            .collect();
        let certificate = AdoptionCertificateV1 {
            record,
            authorization,
            facts: fixture.facts.clone(),
            statements,
        };
        let pin_id = record.id().unwrap();
        let mut incomplete = certificate.clone();
        incomplete.statements.pop();
        assert!(incomplete.verify(network, &pin_id).is_err());
        let mut changed = certificate.clone();
        changed.authorization.approval[0] ^= 1;
        assert!(changed.verify(network, &pin_id).is_err());
        let mut changed = certificate.clone();
        changed.authorization.import_evidence[0] ^= 1;
        assert!(changed.verify(network, &pin_id).is_err());
        let certificate =
            AdoptionCertificateV1::decode_canonical(&certificate.encode_canonical().unwrap())
                .unwrap();
        let approved = certificate.verify(network, &pin_id).unwrap();
        // Even a genuinely signed certificate for the same consensus facts
        // must not provision this issuer with different import evidence.
        let other_pin = fixture.record.id().unwrap();
        let foreign = fixture.clone().verify(network, &other_pin).unwrap();
        assert!(candidate.reopen(&file, &foreign).is_err());
        let restarted = Export::read(export.as_slice(), pin, rekey).unwrap();
        let verified = restarted.reopen(&file, &approved).unwrap();
        assert_eq!(verified.target().balances, target.balances);
        assert_eq!(verified.target().controllers.len(), 5);
        assert_eq!(verified.target().claims, target.claims);
        let approved_digest = verified.recipients().digest();
        assert_eq!(verified.recipients().anchor(), anchor);
        assert!(matches!(
            verified
                .recipients()
                .lookup(Sora2TxHash::from_bytes([1; 32])),
            Lookup::Consumed
        ));
        assert_eq!(
            verified
                .recipients()
                .lookup(Sora2TxHash::from_bytes([4; 32])),
            Lookup::Review
        );
        for (hash, entry) in [(5, &positive[24]), (6, &positive[2])] {
            let Lookup::Resolved(payment) = verified
                .recipients()
                .lookup(Sora2TxHash::from_bytes([hash; 32]))
            else {
                panic!("current commitment must remain payable");
            };
            assert_eq!(
                payment.recipient.id(),
                AccountIdBytes::parse(&bytes(entry, "new_id_hex")).unwrap()
            );
            assert_eq!(
                payment.amount,
                "0.000000001".parse::<XorQuantity>().unwrap()
            );
        }
        let definition = verified.target().definition.id().clone();
        let root = vectors();
        let original = &list(&root, "positive")[2];
        let beneficiary = AccountId::from_id_bytes(
            AccountIdBytes::parse(&bytes(original, "new_id_hex")).unwrap(),
        );
        let (_, AccountController::Multisig(policy)) = verified
            .target()
            .controllers
            .iter()
            .find(|(account, _)| account == &beneficiary)
            .expect("the approved image must retain the unpaid beneficiary")
        else {
            panic!("the approved controller must be multisig")
        };
        let mint = ApprovedMint {
            issuer: verified.target().signing.issuer.clone(),
            destination: AssetId::new(definition.clone(), beneficiary),
            heads: FinalizedHeads {
                minamoto: anchor.checkpoint,
                minamoto_hash: anchor.checkpoint_hash,
                sora2: anchor.cutoff,
                sora2_hash: anchor.cutoff_hash,
            },
            access: IssuanceAccess {
                crypto: verified.target().signing.crypto.clone(),
                registered_multisig: Some(policy.clone()),
            },
        };
        let issuer = AccountId::new(claim_signer.public_key().clone());
        let directory = path.join("issuer");
        let service = verified.initialize_issuer(&directory).unwrap();
        assert!(service.pending().unwrap().is_empty());
        struct Paused<'a>(&'a ApprovedMint);
        impl CertifiedHistory for Paused<'_> {
            fn verify_issuance(
                &self,
                heads: FinalizedHeads,
                issuer: &AccountId,
                destination: &AssetId,
                amount: &XorQuantity,
            ) -> Result<IssuanceAccess, ServiceError> {
                Ok(self.0.verify(heads, issuer, destination, amount))
            }

            fn reserve_submission(
                &self,
                _: iroha_claim_issuer::SubmissionRequest<'_>,
            ) -> Result<Vec<u8>, ServiceError> {
                Err(ServiceError::Evidence)
            }

            fn verify_extension(
                &self,
                _: FreezeAnchor,
                previous: FinalizedHeads,
                _: Sora2TxHash,
            ) -> Result<HistoryView, ServiceError> {
                Ok(HistoryView {
                    prior_issuer_envelopes: BTreeSet::new(),
                    heads: previous,
                    subsequent_burns: vec![],
                    receipts: vec![],
                    reservation: Reservation::Free,
                    pending_submission: None,
                })
            }
        }
        let check = |service: &ClaimService, hash: u8| {
            let request = ClaimRequest {
                sora2_tx_hash: &format!("{hash:02x}").repeat(32),
                stated_recipient: None,
            };
            service.process(request, &Paused(&mint), |_| Err(ServiceError::Transaction))
        };
        assert_eq!(check(&service, 1).unwrap(), Outcome::Paid);
        assert_eq!(check(&service, 2).unwrap(), Outcome::Held);
        assert_eq!(check(&service, 4).unwrap(), Outcome::Review);
        assert_eq!(check(&service, 7).unwrap(), Outcome::Missing);
        // A historical burn remains payable without accepting its original
        // spelling on a new request. Only the commitment reaches the signer.
        for field in ["retired_i105", "new_i105"] {
            let request = ClaimRequest {
                sora2_tx_hash: &"03".repeat(32),
                stated_recipient: Some(nested(original, field, "sora")),
            };
            let result =
                service.process(request, &Paused(&mint), |_| Err(ServiceError::Transaction));
            if field == "retired_i105" {
                assert_eq!(result.unwrap(), Outcome::Review);
            } else {
                assert!(matches!(result, Err(ServiceError::Transaction)));
            }
        }
        assert!(matches!(check(&service, 3), Err(ServiceError::Transaction)));
        drop(service);
        let reopen =
            |digest| ClaimService::open(&directory, digest, definition.clone(), issuer.clone());
        assert!(reopen([0; 32]).is_err());
        let service = reopen(approved_digest).unwrap();
        assert_eq!(
            service.pending().unwrap(),
            vec![
                Sora2TxHash::from_bytes([2; 32]),
                Sora2TxHash::from_bytes([3; 32])
            ]
        );
        assert_eq!(check(&service, 1).unwrap(), Outcome::Paid);
        assert_eq!(check(&service, 2).unwrap(), Outcome::Held);
        drop(service);
        // Independently open the same approved inventory. Both instances
        // must rely on one durable reservation and the same finalized receipt.
        let second = restarted
            .reopen(&file, &approved)
            .unwrap()
            .initialize_issuer(&path.join("issuer-two"))
            .unwrap();
        settle_imported_multisig_claim(
            mint,
            approved_digest,
            anchor,
            network,
            &claim_signer,
            &second,
            || reopen(approved_digest).unwrap(),
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};
            for item in [
                file.clone(),
                directory.join("journal.nrt"),
                directory.join("recipients.nrt"),
                directory.join("issuer.lock"),
            ] {
                assert_eq!(
                    std::fs::metadata(item).unwrap().permissions().mode() & 0o077,
                    0
                );
            }
            let link = path.join("link");
            symlink(&file, &link).unwrap();
            assert!(target.publish(&link).is_err());
            assert!(restarted.reopen(&link, &approved).is_err());
            std::fs::remove_file(link).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(target.publish(&file).is_err());
            assert!(restarted.reopen(&file, &approved).is_err());
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        std::fs::remove_dir_all(directory).unwrap();
        let swapped = target_definition_with_owner(
            target.definition.id(),
            target.definition.total_quantity(),
            1,
        );
        assert_ne!(swapped.owned_by(), target.definition.owned_by());
        assert_eq!(swapped.id(), target.definition.id());
        assert_eq!(swapped.total_quantity(), target.definition.total_quantity());
        restored.definition = swapped;
        assert!(reconcile(&restored).is_err());
        restored.definition = target.definition.clone();
        restored.access[0].1.control[0] ^= 1;
        assert!(reconcile(&restored).is_err());
        assert!(restored.publish(&file).is_err());
        restored.access[0].1.control[0] ^= 1;
        restored.claims[0] ^= 1;
        assert!(reconcile(&restored).is_err());
        restored.claims[0] ^= 1;
        restored.balances[0].1 = "15".parse::<XorQuantity>().unwrap().as_quantity().clone();
        assert!(reconcile(&restored).is_err());
        std::fs::write(&file, norito::encode_canonical(&restored).unwrap()).unwrap();
        assert!(restarted.reopen(&file, &approved).is_err());
        // Oversized sparse files fail at the metadata check, before allocation.
        let oversized = norito::core::max_archive_len().checked_add(4096).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(oversized)
            .unwrap();
        assert!(matches!(restarted.reopen(&file, &approved),
            Err(super::publication::ExchangeError::Storage(error)) if error.kind() == std::io::ErrorKind::InvalidInput));
        std::fs::remove_file(file).unwrap();
        owner.close().unwrap();
    });
}

struct ApprovedMint {
    issuer: AccountId,
    destination: AssetId,
    heads: iroha_claim_issuer::FinalizedHeads,
    access: IssuanceAccess,
}

impl ApprovedMint {
    fn verify(
        &self,
        heads: iroha_claim_issuer::FinalizedHeads,
        issuer: &AccountId,
        destination: &AssetId,
        amount: &XorQuantity,
    ) -> IssuanceAccess {
        assert_eq!(heads, self.heads);
        assert_eq!(issuer, &self.issuer);
        assert_eq!(destination, &self.destination);
        assert_eq!(amount, &"5".parse::<XorQuantity>().unwrap());
        IssuanceAccess {
            crypto: self.access.crypto.clone(),
            registered_multisig: self.access.registered_multisig.clone(),
        }
    }
}

// Exercise the approved issuer directory after the paused signer recovers.
// Only the test's history adapter supplies the certified execution outcome.
fn settle_imported_multisig_claim(
    mint: ApprovedMint,
    approval: [u8; 32],
    anchor: iroha_claim_issuer::FreezeAnchor,
    network: iroha_data_model::NetworkId,
    signer: &iroha_crypto::KeyPair,
    second: &iroha_claim_issuer::ClaimService,
    reopen: impl Fn() -> iroha_claim_issuer::ClaimService,
) {
    use std::cell::OnceCell;

    use iroha_claim_issuer::{
        CertifiedHistory, ClaimRecipient, FinalizedHeads, FreezeAnchor, HistoryView, MintReceipt,
        Outcome, Reservation, ServiceError, SubmissionRequest,
    };
    use iroha_data_model::{
        isi::mint_burn::Mint,
        transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
    };

    struct PaymentHistory {
        mint: ApprovedMint,
        anchor: FreezeAnchor,
        approval: [u8; 32],
        burn: Sora2TxHash,
        heads: FinalizedHeads,
        reserved: OnceCell<Vec<u8>>,
        receipts: Vec<MintReceipt>,
    }

    impl CertifiedHistory for PaymentHistory {
        fn verify_issuance(
            &self,
            heads: FinalizedHeads,
            issuer: &AccountId,
            destination: &AssetId,
            amount: &XorQuantity,
        ) -> Result<IssuanceAccess, ServiceError> {
            assert!(self.receipts.is_empty());
            Ok(self.mint.verify(heads, issuer, destination, amount))
        }

        fn verify_extension(
            &self,
            anchor: FreezeAnchor,
            previous: FinalizedHeads,
            burn: Sora2TxHash,
        ) -> Result<HistoryView, ServiceError> {
            assert_eq!(anchor, self.anchor);
            assert_eq!(burn, self.burn);
            assert!(previous.minamoto <= self.heads.minamoto);
            Ok(HistoryView {
                prior_issuer_envelopes: BTreeSet::new(),
                heads: self.heads,
                subsequent_burns: vec![],
                receipts: self.receipts.clone(),
                reservation: Reservation::Free,
                pending_submission: self.reserved.get().cloned(),
            })
        }

        fn reserve_submission(
            &self,
            request: SubmissionRequest<'_>,
        ) -> Result<Vec<u8>, ServiceError> {
            assert_eq!(request.anchor, self.anchor);
            assert_eq!(request.approval, self.approval);
            assert_eq!(request.burn, self.burn);
            assert_eq!(request.heads, self.heads);
            assert_eq!(request.reservation, Reservation::Free);
            assert!(self.receipts.is_empty());
            assert!(request.supersession.is_none());
            assert_eq!(request.expected, self.reserved.get().map(Vec::as_slice));
            let reserved = self.reserved.get_or_init(|| request.signed.to_vec());
            assert_eq!(reserved.as_slice(), request.signed);
            Ok(reserved.clone())
        }
    }

    let mut history = PaymentHistory {
        heads: mint.heads,
        mint,
        anchor,
        approval,
        burn: Sora2TxHash::from_bytes([3; 32]),
        reserved: OnceCell::new(),
        receipts: vec![],
    };
    let root = vectors();
    let vector = &list(&root, "positive")[2];
    let recipient = nested(vector, "new_i105", "sora");
    let id = AccountIdBytes::parse(&bytes(vector, "new_id_hex")).unwrap();
    let hash = history.burn.to_hex();
    let request = ClaimRequest {
        sora2_tx_hash: &hash,
        stated_recipient: Some(recipient),
    };
    let policy = history.mint.access.registered_multisig.take().unwrap();
    assert!(matches!(
        reopen().process(request, &history, |_| panic!(
            "an unregistered multisig cannot be paid"
        )),
        Err(ServiceError::Evidence)
    ));
    assert!(history.reserved.get().is_none());
    history.mint.access.registered_multisig = Some(policy);
    let mut signed = Vec::new();
    let submitted = reopen()
        .process(request, &history, |payment| {
            assert_eq!(payment.hash, history.burn);
            assert_eq!(payment.recipient.id(), id);
            assert_eq!(payment.amount, "5".parse::<XorQuantity>().unwrap());
            let ClaimRecipient::Multisig {
                policy: Some(policy),
                ..
            } = &payment.recipient
            else {
                panic!("the historical recipient must retain its multisig policy")
            };
            assert_eq!(
                history.mint.access.registered_multisig.as_ref(),
                Some(policy)
            );
            let metadata = norito::json::from_value(norito::json!({
                "expires_at_height": (anchor.checkpoint + 10),
                "sora_v2_claim_tx_hash": (hash.as_str()),
                "sora_nexus_claim_recipient": (recipient)
            }))
            .unwrap();
            let tx = TransactionBuilder::new(
                network,
                AccountId::new(signer.public_key().clone()),
                FeePaymentIntent::authority(vec![], None),
            )
            .with_instructions([Mint::asset_quantity(
                payment.amount.as_quantity().clone(),
                history.mint.destination.clone(),
            )])
            .with_metadata(metadata)
            .sign(signer.private_key());
            signed = norito::encode_canonical(&tx).unwrap();
            Ok(tx)
        })
        .unwrap();
    assert_eq!(history.reserved.get(), Some(&signed));
    assert_eq!(submitted, Outcome::Submit(signed.clone()));
    let recover = |history: &PaymentHistory| {
        reopen().process(request, history, |_| panic!("must not sign twice"))
    };
    assert_eq!(recover(&history).unwrap(), submitted);
    let recover_second = |history: &PaymentHistory| {
        second.process(request, history, |_| {
            panic!("a second issuer must not sign again")
        })
    };
    assert_eq!(recover_second(&history).unwrap(), submitted);

    let transaction: SignedTransaction = norito::decode_canonical(&signed).unwrap();
    history.heads.minamoto += 1;
    history.heads.minamoto_hash = [10; 32];
    history.receipts.push(MintReceipt {
        height: history.heads.minamoto,
        transaction_id: *transaction.hash_as_entrypoint().as_ref(),
        transaction,
        applied: true,
        mints: vec![(history.mint.destination.clone(), 5_u32.into())],
    });
    assert_eq!(recover(&history).unwrap(), Outcome::Paid);
    assert_eq!(recover_second(&history).unwrap(), Outcome::Paid);
    assert!(second.pending().unwrap().is_empty());
    // Only the unrelated predecessor hold remains pending across restarts.
    assert_eq!(
        reopen().pending().unwrap(),
        vec![Sora2TxHash::from_bytes([2; 32])]
    );
    assert_eq!(recover(&history).unwrap(), Outcome::Paid);
    history.receipts.clear();
    assert!(matches!(recover(&history), Err(ServiceError::Evidence)));
}

#[test]
fn no_publication_without_exact_holder_proof_coverage() {
    use super::publication::{Access, Export, ExportPin};
    use iroha_claim_issuer::FreezeAnchor;
    let anchor = FreezeAnchor {
        network: [5; 32],
        checkpoint: 100,
        checkpoint_hash: [6; 32],
        cutoff: RESERVATION_START_BLOCK + 2,
        cutoff_hash: [7; 32],
    };
    exercise(|source, _| {
        let definition = target_definition(source.definition, source.total.as_quantity());
        assert!(
            Export::encode_source(
                anchor,
                [8; 32],
                source,
                definition,
                signing_policy(),
                BTreeMap::new()
            )
            .is_err()
        );
    });
    exercise(|source, rekey| {
        let row = &source.holdings[0];
        assert!(Access::bind(anchor, row, [0; 32], None).is_err());
        assert!(Access::bind(anchor, row, [5; 32], Some([0; 32])).is_err());
        let proof = Access::bind(anchor, row, [5; 32], Some([9; 32])).unwrap();
        let access = BTreeMap::from([((row.retired.clone(), row.scope), proof)]);
        let definition = target_definition(source.definition, source.total.as_quantity());
        let bytes = Export::encode_source(
            anchor,
            [8; 32],
            source,
            definition,
            signing_policy(),
            access,
        )
        .unwrap();
        assert!(Export::read(bytes.as_slice(), ExportPin::of(&bytes), rekey).is_err());
    });
}

#[test]
fn approved_policy_must_admit_the_issuer_holders_and_outstanding_burns() {
    use super::publication::{Access, ExchangeError, Export, ExportPin};
    use iroha_claim_issuer::FreezeAnchor;
    use iroha_crypto::Algorithm;
    use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;

    let root = vectors();
    // R7 is an assigned secp256k1 commitment. The rest of this fixture
    // (including the pending R3 multisig) is controlled by Ed25519.
    let secp = &list(&root, "positive")[6];
    let retired = bytes(secp, "retired_id_hex");
    let id = AccountIdBytes::parse(&bytes(secp, "new_id_hex")).unwrap();
    assert_eq!(id.single_key_algorithm().unwrap(), Algorithm::Secp256k1);
    let anchor = FreezeAnchor {
        network: [5; 32],
        checkpoint: 100,
        checkpoint_hash: [6; 32],
        cutoff: RESERVATION_START_BLOCK + 3,
        cutoff_hash: [7; 32],
    };
    let check = |source: XorSource<'_>, rekey: &AdoptionRekey, issuer: AccountId| {
        let definition = target_definition(source.definition, source.total.as_quantity());
        let access = BTreeMap::from([(
            (source.holdings[0].retired.clone(), source.holdings[0].scope),
            Access::bind(anchor, &source.holdings[0], [5; 32], None).unwrap(),
        )]);
        let signing = publication::SigningPolicy {
            crypto: CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap(),
            issuer,
        };
        let bytes = Export::encode_source(anchor, [8; 32], source, definition, signing, access)?;
        Export::read(bytes.as_slice(), ExportPin::of(&bytes), rekey)
    };
    exercise(|source, rekey| {
        assert!(check(source, rekey, signing_policy().issuer).is_ok());
    });
    exercise(|source, rekey| {
        assert!(matches!(
            check(source, rekey, AccountId::from_id_bytes(id)),
            Err(ExchangeError::Evidence("ineligible XOR claim issuer"))
        ));
    });
    exercise(|mut source, rekey| {
        source.holdings[0].retired.clone_from(&retired);
        assert!(matches!(
            check(source, rekey, signing_policy().issuer),
            Err(ExchangeError::Evidence("ineligible mapped XOR controller"))
        ));
    });
    for (version, field, error) in [
        (1, "retired_i105", "ineligible mapped XOR controller"),
        (2, "new_i105", "ineligible XOR claim recipient"),
    ] {
        exercise(|source, rekey| {
            let mut rows = source
                .burns
                .in_table_order()
                .into_iter()
                .cloned()
                .collect::<Vec<_>>();
            rows.push(BurnRemark {
                sora2_tx_hash: Sora2TxHash::from_bytes([4; 32]),
                burn_index: 0,
                sora2_block: anchor.cutoff,
                amount: 1_u32.into(),
                remark: claim_remark(version, nested(secp, field, "sora")),
            });
            let burns = VerifiedBurns::new(&rows).unwrap();
            let source = XorSource {
                burns: &burns,
                ..source
            };
            assert!(matches!(
                check(source, rekey, signing_policy().issuer),
                Err(ExchangeError::Evidence(reason)) if reason == error
            ));
        });
    }
}

#[test]
fn zero_height_and_unreadable_applied_xor_mints_refuse_the_checkpoint() {
    for case in ["height", "hash"] {
        exercise(|source, rekey| {
            let mut mints = source.mints.to_vec();
            if case == "height" {
                mints[0].height = 0;
            } else {
                mints[0].sora2_tx_hash = "unreadable".to_owned();
            }
            let result = XorCheckpoint::prepare(
                XorSource {
                    mints: &mints,
                    ..source
                },
                rekey,
            );
            if case == "height" {
                assert!(matches!(result, Err(XorCheckpointError::ClaimHeight(0))));
            } else {
                assert!(matches!(result, Err(XorCheckpointError::UnresolvedPayment)));
            }
        });
    }
}

#[test]
fn unfunded_multisig_definition_owner_must_survive_the_same_mapping() {
    exercise(|source, rekey| {
        let root = vectors();
        let original = &list(&root, "positive")[2];
        let owner = bytes(original, "retired_id_hex");
        let definition =
            target_definition_with_owner(source.definition, source.total.as_quantity(), 2);
        let wrong_owner = target_definition(source.definition, source.total.as_quantity());
        let snapshot = XorCheckpoint::prepare(
            XorSource {
                definition_owner: &owner,
                burns: &VerifiedBurns::default(),
                mints: &[],
                reservations: &[],
                ..source
            },
            rekey,
        )
        .unwrap();
        assert!(matches!(
            snapshot.controllers()[definition.owned_by().id_bytes()],
            AccountController::Multisig(_)
        ));
        let reconcile = |candidate| {
            snapshot.reconcile(
                candidate,
                snapshot
                    .balances()
                    .balances()
                    .iter()
                    .map(|(key, amount)| (key.clone(), amount.as_quantity().clone())),
                snapshot.controllers(),
                snapshot.claims(),
            )
        };
        reconcile(&definition).unwrap();
        assert!(matches!(
            reconcile(&wrong_owner),
            Err(XorCheckpointError::DefinitionOwner)
        ));
    });
}

#[test]
fn a_reviewed_proof_cannot_be_moved_between_checkpoints_or_holdings() {
    use super::publication::{Access, ExchangeError, Export};
    use iroha_claim_issuer::FreezeAnchor;
    let anchor = FreezeAnchor {
        network: [5; 32],
        checkpoint: 100,
        checkpoint_hash: [6; 32],
        cutoff: RESERVATION_START_BLOCK + 2,
        cutoff_hash: [7; 32],
    };
    for case in [
        "network",
        "height",
        "block",
        "asset",
        "owner",
        "scope",
        "amount",
        "control",
        "release",
        "extra",
        "duplicate",
    ] {
        exercise(|mut source, _| {
            let mut proof_anchor = anchor;
            let mut reviewed = source.holdings[0].clone();
            match case {
                "network" => proof_anchor.network[0] ^= 1,
                "height" => proof_anchor.checkpoint -= 1,
                "block" => proof_anchor.checkpoint_hash[0] ^= 1,
                "asset" => reviewed.definition = foreign(&source.mints[0]).definition,
                "owner" => {
                    reviewed.retired = bytes(&list(&vectors(), "positive")[1], "retired_id_hex")
                }
                "scope" => reviewed.scope = AssetBalanceScope::Dataspace(7_u64.into()),
                "amount" => reviewed.amount = "15".parse().unwrap(),
                "duplicate" => source.holdings.push(reviewed.clone()),
                _ => {}
            }
            let mut proof = Access::bind(proof_anchor, &reviewed, [1; 32], None).unwrap();
            if case == "control" {
                proof.control[0] ^= 1;
            }
            if case == "release" {
                proof.release = Some([2; 32]);
            }
            let row = &source.holdings[0];
            let mut proofs = BTreeMap::from([((row.retired.clone(), row.scope), proof)]);
            if case == "extra" {
                proofs.insert(
                    (
                        row.retired.clone(),
                        AssetBalanceScope::Dataspace(7_u64.into()),
                    ),
                    proof,
                );
            }
            let definition = target_definition(source.definition, source.total.as_quantity());
            let result = Export::encode_source(
                anchor,
                [8; 32],
                source,
                definition,
                signing_policy(),
                proofs,
            );
            let expected = match case {
                "extra" => "extraneous access proof",
                "duplicate" => "missing or repeated access proof",
                _ => "access proof binding",
            };
            assert!(
                matches!(result, Err(ExchangeError::Evidence(reason)) if reason == expected),
                "{case}"
            );
        });
    }
}

#[test]
fn pinned_export_requires_the_checkpoint_owner_and_escrow_release_evidence() {
    use super::publication::{Access, ExchangeError, Export, ExportPin};
    use iroha_claim_issuer::FreezeAnchor;
    let anchor = FreezeAnchor {
        network: [5; 32],
        checkpoint: 100,
        checkpoint_hash: [6; 32],
        cutoff: RESERVATION_START_BLOCK + 2,
        cutoff_hash: [7; 32],
    };
    for case in [
        "owner",
        "release",
        "scope",
        "height",
        "root",
        "supply",
        "definition",
    ] {
        exercise(|mut source, rekey| {
            let mut header = anchor;
            let mut world_root = [8; 32];
            let mut definition = target_definition(source.definition, source.total.as_quantity());
            match case {
                "owner" => {
                    definition = target_definition_with_owner(
                        source.definition,
                        source.total.as_quantity(),
                        1,
                    )
                }
                "release" => {
                    source.holdings[0].retired =
                        bytes(&list(&vectors(), "derived")[0], "retired_id_hex")
                }
                "scope" => source.holdings[0].scope = AssetBalanceScope::Dataspace(7_u64.into()),
                "height" => header.checkpoint -= 1,
                "root" => world_root = [0; 32],
                "supply" => definition = target_definition(source.definition, &Quantity::zero()),
                "definition" => {
                    definition = target_definition(
                        &foreign(&source.mints[0]).definition,
                        source.total.as_quantity(),
                    )
                }
                _ => unreachable!(),
            }
            let row = &source.holdings[0];
            let proof = Access::bind(header, row, [1; 32], None).unwrap();
            let proofs = BTreeMap::from([((row.retired.clone(), row.scope), proof)]);
            let result = Export::encode_source(
                header,
                world_root,
                source,
                definition,
                signing_policy(),
                proofs,
            )
            .and_then(|bytes| Export::read(bytes.as_slice(), ExportPin::of(&bytes), rekey));
            match case {
                "owner" => assert!(matches!(
                    result,
                    Err(ExchangeError::Inventory(
                        XorCheckpointError::DefinitionOwner
                    ))
                )),
                "release" => assert!(matches!(
                    result,
                    Err(ExchangeError::Evidence("control or release proof"))
                )),
                "scope" => {
                    let import = result.unwrap();
                    let audit = import.audited_balances();
                    assert_eq!(
                        audit.total(),
                        &"15.000000001".parse::<XorQuantity>().unwrap()
                    );
                    let (key, amount) = audit.balances().iter().next().unwrap();
                    assert_eq!(*key.scope(), AssetBalanceScope::Dataspace(7_u64.into()));
                    assert_eq!(amount, audit.total());
                    assert!(matches!(
                        import.target(),
                        Err(ExchangeError::Inventory(XorCheckpointError::ScopedHolding))
                    ));
                }
                "height" | "root" => assert!(matches!(
                    result,
                    Err(ExchangeError::Evidence("source height or root"))
                )),
                _ => assert!(matches!(
                    result,
                    Err(ExchangeError::Evidence("proposed XOR definition or supply"))
                )),
            }
        });
    }
}
