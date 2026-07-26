//! Print canonical native conditional-escrow query JSON fixtures.

use core::num::{NonZeroU32, NonZeroU64};

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::AccountId,
    asset::AssetDefinitionId,
    escrow::{
        AssetEscrowKind, AssetEscrowRecord, AssetEscrowStatus, ConditionalEscrowAttestation,
        ConditionalEscrowCondition, ConditionalEscrowConditionState,
        ConditionalEscrowOracleCondition, ConditionalEscrowPredicate, ConditionalEscrowValue,
        ConditionalEscrowWithinCondition, EscrowId,
    },
};
use iroha_primitives::numeric::Quantity;

fn account(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("fixture key")
            .public_key()
            .clone(),
    )
}

fn main() {
    let seller = account(0x71);
    let buyer = account(0x72);
    let oracle = account(0x73);
    let asset_definition: AssetDefinitionId =
        "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().expect("asset id");
    let base_conditions = vec![
        ConditionalEscrowConditionState {
            condition: ConditionalEscrowCondition::Oracle(ConditionalEscrowOracleCondition {
                id: "delivery".parse().expect("condition id"),
                attestor: oracle.clone(),
                predicate: ConditionalEscrowPredicate::Equals(ConditionalEscrowValue::Bool(true)),
                sequence: NonZeroU32::new(1).expect("sequence"),
            }),
            attestation: None,
            satisfied_at_ms: None,
        },
        ConditionalEscrowConditionState {
            condition: ConditionalEscrowCondition::Oracle(ConditionalEscrowOracleCondition {
                id: "days".parse().expect("condition id"),
                attestor: oracle.clone(),
                predicate: ConditionalEscrowPredicate::QuantityAtMost(Quantity::from(5_u32)),
                sequence: NonZeroU32::new(2).expect("sequence"),
            }),
            attestation: None,
            satisfied_at_ms: None,
        },
        ConditionalEscrowConditionState {
            condition: ConditionalEscrowCondition::Within(ConditionalEscrowWithinCondition {
                id: "window".parse().expect("condition id"),
                duration_ms: NonZeroU64::new(8_000).expect("duration"),
            }),
            attestation: None,
            satisfied_at_ms: None,
        },
    ];
    let open = AssetEscrowRecord {
        id: EscrowId::new(Hash::new("conditional-json-shape")),
        seller: seller.clone(),
        buyer: Some(buyer),
        asset_definition,
        amount: Quantity::from(42_u32),
        custody: seller,
        status: AssetEscrowStatus::Locked,
        kind: AssetEscrowKind::Conditional,
        remaining_amount: Quantity::from(42_u32),
        release_authority: None,
        expires_at_ms: Some(9_000),
        evidence_hashes: vec![Hash::new("opening-evidence")],
        conditions: base_conditions,
        created_at_ms: 1_000,
        accepted_at_ms: None,
        payment_sent_at_ms: None,
        disputed_at_ms: None,
        closed_at_ms: None,
        resolution: None,
    };
    let mut partial = open.clone();
    partial.conditions[0].attestation = Some(ConditionalEscrowAttestation {
        attestor: oracle.clone(),
        value: ConditionalEscrowValue::Bool(true),
        evidence_hash: Some(Hash::new("delivery-evidence")),
        committed_at_ms: 2_000,
    });
    partial.conditions[0].satisfied_at_ms = Some(2_000);
    let mut released = partial.clone();
    released.status = AssetEscrowStatus::Released;
    released.remaining_amount = Quantity::zero();
    released.conditions[1].attestation = Some(ConditionalEscrowAttestation {
        attestor: oracle,
        value: ConditionalEscrowValue::Quantity(Quantity::from(4_u32)),
        evidence_hash: None,
        committed_at_ms: 3_000,
    });
    released.conditions[1].satisfied_at_ms = Some(3_000);
    released.conditions[2].satisfied_at_ms = Some(3_000);
    released.closed_at_ms = Some(3_000);
    let mut expired = partial.clone();
    expired.status = AssetEscrowStatus::Expired;
    expired.remaining_amount = Quantity::zero();
    expired.closed_at_ms = Some(9_000);

    for (label, record) in [
        ("OPEN", open),
        ("PARTIAL", partial),
        ("RELEASED", released),
        ("EXPIRED", expired),
    ] {
        println!(
            "{label}\n{}",
            norito::json::to_string_pretty(&record).expect("serialize")
        );
    }
}
