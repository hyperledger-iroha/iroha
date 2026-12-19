//! Minamoto balance owners and burn beneficiaries share the same checked mapping.

use super::*;
use crate::{
    sora2_claim::{
        BurnRemark, ClaimDecision, ClaimRefusal, ClaimRequest, RESERVATION_START_BLOCK,
        Sora2TxHash, decide_claims,
    },
    tests::{bytes, list, nested, rekey_with_derived, vectors},
};
use iroha_data_model::{
    Registrable,
    account::AccountId,
    asset::{AssetBalancePolicy, AssetBalanceScope},
};

fn target_definition(id: &AssetDefinitionId, total: &Quantity) -> AssetDefinition {
    let root = vectors();
    let owner = AccountIdBytes::parse(&bytes(&list(&root, "positive")[0], "new_id_hex")).unwrap();
    let asset = AssetDefinition::numeric(id.clone(), "XOR", AssetBalancePolicy::Global, None)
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
