//! Reproduce the approved history using only the existing re-keying vectors.

use iroha_claim_issuer::{
    BurnRemark, ClaimRecipient, FreezeAnchor, FrozenRecipients, Lookup, RESERVATION_START_BLOCK,
    Sora2TxHash,
};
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

fn frozen_table() -> FrozenRecipients {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let attestation = DerivedInventory::of(&rekey, H);
    let mapping = ClaimRekey::attested(&rekey, &attestation, H).unwrap();
    let keys = list(&root, "positive");
    let original = |i: usize| nested(&keys[i], "retired_i105", "sora").to_owned();
    let mut rows = [0_u8, 1, 2, 3].map(|number| BurnRemark {
        sora2_tx_hash: hash(number),
        burn_index: 0,
        sora2_block: CUT,
        amount: "6.000000001".parse().unwrap(),
        version: 1,
        recipient: original(usize::from(number)).into(),
    });
    rows[3].recipient = nested(&keys[3], "new_i105", "sora").into();
    let burns = VerifiedBurns::new(&rows).unwrap();
    let history = [CommittedClaim {
        height: H,
        applied: true,
        sora2_tx_hash: hash(0).to_hex(),
        recipient_literal: original(0),
        destination: bytes(&keys[0], "retired_id_hex"),
        amount: rows[0].amount.clone(),
    }];
    let consumed = ConsumedBurns::at_checkpoint(&history, H)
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
    assert_eq!(rows.len(), 4);
    assert!(rows[0].consumed);
    assert!(rows[1].reserved);
    assert_eq!(rows[2].block, CUT);
    assert!(rows[2].destination.is_some());
    assert!(rows[3].review.is_some());
    assert!(rows[3].destination.is_none());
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
    assert_eq!(table.lookup(hash(4)), Lookup::Missing);
}
