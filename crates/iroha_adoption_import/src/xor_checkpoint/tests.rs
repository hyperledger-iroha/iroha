//! Minamoto balance owners and burn beneficiaries share the same checked mapping.

use super::*;
use crate::{
    sora2_claim::{ClaimDecision, ClaimRefusal, decide_claims},
    tests::{bytes, list, nested, rekey_with_derived, vectors},
};
use iroha_claim_issuer::{
    BurnRemark, ClaimRequest, IssuanceAccess, RESERVATION_START_BLOCK, Sora2TxHash,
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

fn exercise(test: impl FnOnce(XorSource<'_>, &AdoptionRekey)) {
    let root = vectors();
    let keys = list(&root, "positive");
    let rekey = rekey_with_derived(&root);
    let derived = DerivedInventory::of(&rekey, 100);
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
        version: 1,
        recipient: nested(&keys[usize::from(n)], "retired_i105", "sora").into(),
    }))
    .unwrap();
    let mints = [CommittedClaim {
        height: 100,
        applied: true,
        sora2_tx_hash: format!(" 0x{} ", "01".repeat(32)),
        recipient_literal: nested(&keys[0], "retired_i105", "sora").to_owned(),
        destination: bytes(&keys[0], "retired_id_hex"),
        amount: 5_u32.into(),
    }];
    let reservations = [ClaimStoreRecord {
        sora2_tx_hash: "02".repeat(32),
        claimed: true,
    }];
    test(
        XorSource {
            height: NonZeroU64::new(100).unwrap(),
            definition: &definition,
            total: &total,
            holdings,
            derived: &derived,
            burns: &burns,
            mints: &mints,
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
        let definition = target_definition(source.definition, source.total.as_quantity());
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
                ConsumedBurns::at_checkpoint(&[], 100),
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
        let check = |asset: &AssetDefinition| {
            validate_network_currency(asset, source.height.get(), [AssetBalanceScope::Global])
        };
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
            validate_network_currency(
                &definition,
                source.height.get(),
                [AssetBalanceScope::Global],
            )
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
    use super::publication::{Access, Export, ExportPin, Target};
    use iroha_claim_issuer::{
        CertifiedHistory, ClaimService, FinalizedHeads, FreezeAnchor, HistoryView, Lookup, Outcome,
        Reservation, ServiceError,
    };
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        runtime::{checkpoint::RuntimeAdoptionAnchorV1, definition::SelectionId},
    };
    exercise(|source, rekey| {
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([7; 32])));
        let anchor = FreezeAnchor {
            network: *network.as_bytes(),
            checkpoint: 100,
            checkpoint_hash: [9; 32],
            cutoff: RESERVATION_START_BLOCK + 2,
            cutoff_hash: [8; 32],
        };
        let definition = target_definition(source.definition, source.total.as_quantity());
        let proofs = BTreeMap::from([(
            (source.holdings[0].retired.clone(), source.holdings[0].scope),
            Access {
                control: [1; 32],
                release: None,
            },
        )]);
        let rejected = CommittedClaim {
            applied: false,
            ..source.mints[0].clone()
        };
        let mints = [source.mints[0].clone(), rejected.clone()];
        let source = XorSource {
            mints: &mints,
            ..source
        };
        let export = Export::encode_source(
            anchor,
            [2; 32],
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
        let keys = (1..=4)
            .map(|n| KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519))
            .collect::<Vec<_>>();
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
        let reconcile = |value: &Target| {
            candidate.reconcile(value, network, [3; 32], SelectionId([4; 32]), &committee)
        };
        assert_eq!(restored.rejected, std::slice::from_ref(&rejected));
        restored.rejected.clear();
        assert!(reconcile(&restored).is_err());
        restored.rejected.push(rejected);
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
        let record = reconcile(&restored).unwrap();
        let approved = record;
        let statements = keys
            .iter()
            .map(|key| {
                RuntimeAdoptionAnchorV1::statement(&record, key.public_key().clone())
                    .unwrap()
                    .sign(key.private_key())
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert!(
            candidate
                .reopen(&file, &approved, &committee, &statements[..3])
                .is_err()
        );
        for authorization in [[0_u8; 32], [9; 32]] {
            let mut changed = approved;
            changed.authorization = authorization;
            let other_signatures = keys
                .iter()
                .map(|key| {
                    RuntimeAdoptionAnchorV1::statement(&changed, key.public_key().clone())
                        .unwrap()
                        .sign(key.private_key())
                        .unwrap()
                })
                .collect::<Vec<_>>();
            assert!(
                candidate
                    .reopen(&file, &changed, &committee, &other_signatures)
                    .is_err()
            );
        }
        let restarted = Export::read(export.as_slice(), pin, rekey).unwrap();
        let verified = restarted
            .reopen(&file, &approved, &committee, &statements)
            .unwrap();
        assert_eq!(verified.target().balances, target.balances);
        assert_eq!(verified.target().controllers.len(), 3);
        assert_eq!(verified.target().claims, target.claims);
        let approved_digest = verified.recipients().digest();
        assert_eq!(verified.recipients().anchor(), anchor);
        assert!(matches!(
            verified
                .recipients()
                .lookup(Sora2TxHash::from_bytes([1; 32])),
            Lookup::Consumed
        ));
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
        let issuer = AccountId::new(keys[0].public_key().clone());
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
        settle_imported_multisig_claim(mint, approved_digest, anchor, network, &keys[0], || {
            reopen(approved_digest).unwrap()
        });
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
            assert!(
                restarted
                    .reopen(&link, &approved, &committee, &statements)
                    .is_err()
            );
            std::fs::remove_file(link).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(target.publish(&file).is_err());
            assert!(
                restarted
                    .reopen(&file, &approved, &committee, &statements)
                    .is_err()
            );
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
        assert!(
            restarted
                .reopen(&file, &approved, &committee, &statements)
                .is_err()
        );
        // Oversized sparse files fail at the metadata check, before allocation.
        let oversized = norito::core::max_archive_len().checked_add(4096).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(oversized)
            .unwrap();
        assert!(
            matches!(restarted.reopen(&file, &approved, &committee, &statements),
            Err(super::publication::ExchangeError::Storage(error)) if error.kind() == std::io::ErrorKind::InvalidInput)
        );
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

    let transaction: SignedTransaction = norito::decode_canonical(&signed).unwrap();
    history.heads.minamoto += 1;
    history.heads.minamoto_hash = [10; 32];
    history.receipts.push(MintReceipt {
        height: history.heads.minamoto,
        transaction_id: *transaction.hash_as_entrypoint().as_ref(),
        transaction,
        applied: true,
    });
    assert_eq!(recover(&history).unwrap(), Outcome::Paid);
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
    for proof in [
        Access {
            control: [0; 32],
            release: None,
        },
        Access {
            control: [5; 32],
            release: Some([9; 32]),
        },
    ] {
        exercise(|source, rekey| {
            let access = BTreeMap::from([(
                (source.holdings[0].retired.clone(), source.holdings[0].scope),
                proof,
            )]);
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
            Access {
                control: [5; 32],
                release: None,
            },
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
                version,
                recipient: nested(secp, field, "sora").into(),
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
