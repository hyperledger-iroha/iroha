//! Reproduce the approved history using only the existing re-keying vectors.

use std::sync::Arc;

use iroha_claim_issuer::{
    BurnRemark, ClaimRecipient, FreezeAnchor, FrozenRecipients, Lookup, RESERVATION_START_BLOCK,
    Remark, Sora2TxHash,
};
use iroha_data_model::asset::AssetDefinitionId;
use iroha_primitives::numeric::XorQuantity;

use super::freeze;
use crate::{
    sora2_claim::{
        ClaimRekey, ClaimStoreRecord, CommittedClaim, ConsumedBurns, DerivedInventory,
        PaymentExclusions, VerifiedBurns,
    },
    tests::{bytes, list, nested, rekey_with_derived, vectors},
};

const H: u64 = 101;
const CUT: u64 = RESERVATION_START_BLOCK + 100;

fn hash(number: u8) -> Sora2TxHash {
    Sora2TxHash::from_bytes([number; 32])
}

/// Asset definition `last`. The tests pin 1 as network XOR.
fn asset(last: u8) -> AssetDefinitionId {
    let mut uuid = [0; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    uuid[15] = last;
    AssetDefinitionId::from_uuid_bytes(uuid).unwrap()
}

fn frozen_table() -> FrozenRecipients {
    frozen_with(|_| vec![])
}

/// The table over the same burns, one XOR payment and the applied mints that
/// `others` derives from that payment.
fn frozen_with(others: impl FnOnce(&CommittedClaim) -> Vec<CommittedClaim>) -> FrozenRecipients {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let attestation = DerivedInventory::of(&rekey, H);
    let mapping = ClaimRekey::attested(&rekey, &attestation, H).unwrap();
    let keys = list(&root, "positive");
    let original = |i: usize| nested(&keys[i], "retired_i105", "sora").to_owned();
    let version_1 = |recipient| {
        Arc::new(Remark::Claim {
            version: 1,
            recipient,
        })
    };
    let mut rows = [0_u8, 1, 2, 3, 4].map(|number| BurnRemark {
        sora2_tx_hash: hash(number),
        burn_index: 0,
        sora2_block: CUT,
        amount: "6.000000001".parse().unwrap(),
        remark: version_1(original(usize::from(number))),
    });
    rows[3].remark = version_1(nested(&keys[3], "new_i105", "sora").to_owned());
    rows[4].remark = Arc::new(Remark::Unreadable(b"not json".to_vec()));
    let burns = VerifiedBurns::new(&rows).unwrap();
    let mut history = vec![CommittedClaim {
        height: H,
        applied: true,
        sora2_tx_hash: hash(0).to_hex(),
        recipient_literal: original(0),
        authority: vec![0x33; 36],
        definition: asset(1),
        destination: bytes(&keys[0], "retired_id_hex"),
        amount: rows[0].amount.clone(),
    }];
    let others = others(&history[0]);
    history.extend(others);
    let consumed = ConsumedBurns::at_checkpoint(&history, H, &asset(1))
        .carry(&rekey)
        .unwrap();
    let holds = [ClaimStoreRecord {
        sora2_tx_hash: hash(1).to_hex(),
        claimed: true,
    }];
    let exclusions = PaymentExclusions::new(consumed, &[], &holds);
    let anchor = FreezeAnchor {
        network: [5; 32],
        checkpoint: H,
        checkpoint_hash: [3; 32],
        cutoff: CUT,
        cutoff_hash: [4; 32],
    };
    assert!(
        freeze(
            FreezeAnchor {
                cutoff: CUT - 1,
                ..anchor
            },
            &burns,
            &exclusions,
            &mapping
        )
        .is_err()
    );
    let table = freeze(anchor, &burns, &exclusions, &mapping).unwrap();
    rows.reverse();
    assert_eq!(
        table.digest(),
        freeze(
            anchor,
            &VerifiedBurns::new(&rows).unwrap(),
            &exclusions,
            &mapping
        )
        .unwrap()
        .digest()
    );
    table
}

#[test]
fn approved_lookup_preserves_cutoff_multisig_and_review_rows() {
    let table = frozen_table();
    let mut bytes = table.as_bytes().to_vec();
    assert!(FrozenRecipients::open(&bytes, [0; 32]).is_err());
    bytes[0] ^= 1;
    assert!(FrozenRecipients::open(&bytes, table.digest()).is_err());
    let rows: Vec<_> = table.rows().collect();
    assert_eq!(rows.len(), 5);
    assert!(rows[0].consumed);
    assert!(rows[1].reserved);
    assert_eq!(rows[2].block, CUT);
    assert!(rows[2].destination.is_some());
    assert!(rows[3].review.is_some());
    assert!(rows[3].destination.is_none());
    assert_eq!(rows[4].review, Some("remark"));
    assert_eq!(rows[4].remark, &Remark::Unreadable(b"not json".to_vec()));
    assert_eq!(table.lookup(hash(0)), Lookup::Consumed);
    let Lookup::Resolved(payment) = table.lookup(hash(2)) else {
        panic!("missing multisig entitlement")
    };
    assert!(matches!(
        payment.recipient,
        ClaimRecipient::Multisig {
            policy: Some(_),
            ..
        }
    ));
    assert_eq!(
        payment.amount,
        "6.000000001".parse::<XorQuantity>().unwrap()
    );
    assert_eq!(table.lookup(hash(3)), Lookup::Review);
    // A verified burn with an unreadable remark is not an absent burn.
    assert_eq!(table.lookup(hash(4)), Lookup::Review);
    assert_eq!(table.lookup(hash(5)), Lookup::Missing);
}

/// D1: mints of a stranger's own asset with every burn's hash, and with an
/// unreadable one, publish the same recipients, payments and holds.
#[test]
fn another_assets_mint_leaves_the_frozen_table_unchanged() {
    let table = frozen_with(|paid| {
        let foreign = |sora2_tx_hash, amount: &str| CommittedClaim {
            sora2_tx_hash,
            authority: vec![0x66; 36],
            definition: asset(2),
            amount: amount.parse().unwrap(),
            ..paid.clone()
        };
        let mut mints: Vec<_> = (0..=4)
            .map(|number| foreign(hash(number).to_hex(), "6.000000001"))
            .collect();
        mints.push(foreign(hash(2).to_hex(), "1"));
        mints.push(foreign("unreadable".to_owned(), "6.000000001"));
        mints
    });
    assert_eq!(table.digest(), frozen_table().digest());
    assert!(matches!(table.lookup(hash(2)), Lookup::Resolved(_)));
}

#[test]
fn freeze_refuses_mixed_heights_uncertain_payments_and_conflicting_burns() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let original = &list(&root, "positive")[0];
    let recipient = nested(original, "retired_i105", "sora").to_owned();
    let mapping = ClaimRekey::attested(&rekey, &DerivedInventory::of(&rekey, H), H).unwrap();
    let anchor = FreezeAnchor {
        network: [5; 32],
        checkpoint: H,
        checkpoint_hash: [3; 32],
        cutoff: CUT,
        cutoff_hash: [4; 32],
    };
    let burn = BurnRemark {
        sora2_tx_hash: hash(0),
        burn_index: 0,
        sora2_block: CUT,
        amount: 5_u32.into(),
        remark: Arc::new(Remark::Claim {
            version: 1,
            recipient: recipient.clone(),
        }),
    };
    let payment = CommittedClaim {
        height: H,
        applied: true,
        sora2_tx_hash: hash(0).to_hex(),
        recipient_literal: recipient,
        authority: bytes(&list(&root, "positive")[5], "retired_id_hex"),
        definition: asset(1),
        destination: bytes(original, "retired_id_hex"),
        amount: burn.amount.clone(),
    };
    for case in [
        "mapping",
        "consumption",
        "payment",
        "later",
        "unreadable-later",
        "reservation",
        "blocks",
        "mismatch",
    ] {
        let mut burns = vec![burn.clone()];
        let mut mints = vec![payment.clone()];
        let mut later = vec![];
        let mut store = vec![];
        let mut checkpoint = H;
        let mut proposed = anchor;
        match case {
            "mapping" => {
                proposed.checkpoint += 1;
                checkpoint += 1;
            }
            "consumption" => checkpoint += 1,
            "payment" => mints[0].sora2_tx_hash = "unreadable".to_owned(),
            "later" | "unreadable-later" => {
                mints.clear();
                later.push(CommittedClaim {
                    height: H + 1,
                    sora2_tx_hash: if case == "later" {
                        hash(0).to_hex()
                    } else {
                        "unreadable".to_owned()
                    },
                    ..payment.clone()
                });
            }
            "reservation" => store.push(ClaimStoreRecord {
                sora2_tx_hash: "unreadable".to_owned(),
                claimed: true,
            }),
            "blocks" => {
                mints.clear();
                burns.push(BurnRemark {
                    burn_index: 1,
                    sora2_block: CUT - 1,
                    ..burn.clone()
                });
            }
            "mismatch" => mints[0].amount = 1_u32.into(),
            _ => unreachable!(),
        }
        let burns = VerifiedBurns::new(&burns).unwrap();
        let consumed = ConsumedBurns::at_checkpoint(&mints, checkpoint, &asset(1))
            .carry(&rekey)
            .unwrap();
        let exclusions = PaymentExclusions::new(consumed, &later, &store);
        assert!(
            matches!(
                freeze(proposed, &burns, &exclusions, &mapping),
                Err(iroha_claim_issuer::ServiceError::Freeze)
            ),
            "{case}"
        );
    }
}
