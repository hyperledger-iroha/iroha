//! First-release exact deposit and allocation wire contracts.
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::BlockHeader,
    game::{
        GameAdmissionBodyV1, GameAdmissionParticipantV1, GameOutcomeV1, GamePayoutAllocationV1,
        game_message_hash_v1, game_roster_hash_v1,
    },
};
use iroha_primitives::numeric::Quantity;
use norito::codec::{Decode, Encode};

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
        b"allocation-wire-network",
    )))
}
fn participant() -> GameAdmissionParticipantV1 {
    let wallet = KeyPair::try_from_seed(vec![1; 32], Algorithm::Ed25519).unwrap();
    let input = KeyPair::try_from_seed(vec![2; 32], Algorithm::Ed25519).unwrap();
    GameAdmissionParticipantV1 {
        account: AccountId::new(wallet.public_key().clone()),
        input_key: input.public_key().clone(),
        deposit: "1234567890123456789012345678.5".parse().unwrap(),
        application_data: vec![0],
    }
}

#[test]
fn exact_deposit_changes_roster_commitment_and_is_required_in_json_and_binary() {
    let entry = participant();
    let admission = GameAdmissionBodyV1 {
        version: 1,
        participants: vec![entry.clone()],
        wagers: Vec::new(),
        resources: Vec::new(),
    };
    admission.validate().unwrap();
    let session = Hash::new(b"allocation-wire-session");
    let root = game_roster_hash_v1(&network(), &session, &admission);
    let mut altered = admission.clone();
    altered.participants[0].deposit = "1234567890123456789012345678.6".parse().unwrap();
    assert_ne!(game_roster_hash_v1(&network(), &session, &altered), root);
    assert_eq!(
        GameAdmissionBodyV1::decode(&mut admission.encode().as_slice()).unwrap(),
        admission
    );
    let mut json = norito::json::to_value(&entry).unwrap();
    json.as_object_mut().unwrap().remove("deposit");
    assert!(norito::json::from_value::<GameAdmissionParticipantV1>(json).is_err());
    #[derive(Encode)]
    struct MissingDeposit {
        account: AccountId,
        input_key: iroha_crypto::PublicKey,
        application_data: Vec<u8>,
    }
    let missing = MissingDeposit {
        account: entry.account,
        input_key: entry.input_key,
        application_data: entry.application_data,
    }
    .encode();
    assert!(GameAdmissionParticipantV1::decode(&mut missing.as_slice()).is_err());
}

#[test]
fn complete_allocations_are_required_and_bound_to_outcome_hash() {
    let outcome = GameOutcomeV1 {
        terminal_tick: 120,
        winner_slots: vec![1],
        allocations: vec![
            GamePayoutAllocationV1 {
                slot: 0,
                amount: "0.0000000000000000000000000001".parse().unwrap(),
            },
            GamePayoutAllocationV1 {
                slot: 1,
                amount: "1234567890123456789012345678.5".parse().unwrap(),
            },
        ],
        result: vec![7, 8],
    };
    let bare = outcome.encode();
    assert_eq!(
        GameOutcomeV1::decode(&mut bare.as_slice()).unwrap(),
        outcome
    );
    let framed = norito::to_bytes(&outcome).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<GameOutcomeV1>(&framed).unwrap(),
        outcome
    );
    let digest = game_message_hash_v1(&network(), "session-outcome", &outcome);
    for mutation in 0..3 {
        let mut altered = outcome.clone();
        match mutation {
            0 => altered.allocations[0].amount = Quantity::one(),
            1 => altered.allocations.reverse(),
            _ => altered.allocations.clear(),
        }
        assert_ne!(
            game_message_hash_v1(&network(), "session-outcome", &altered),
            digest
        );
    }
    let mut json = norito::json::to_value(&outcome).unwrap();
    json.as_object_mut().unwrap().remove("allocations");
    assert!(norito::json::from_value::<GameOutcomeV1>(json).is_err());
    #[derive(Encode)]
    struct MissingAllocations {
        terminal_tick: u32,
        winner_slots: Vec<u8>,
        result: Vec<u8>,
    }
    let missing = MissingAllocations {
        terminal_tick: 120,
        winner_slots: vec![1],
        result: vec![7, 8],
    }
    .encode();
    assert!(GameOutcomeV1::decode(&mut missing.as_slice()).is_err());
    let empty = GameOutcomeV1 {
        allocations: Vec::new(),
        ..outcome
    };
    assert_eq!(
        GameOutcomeV1::decode(&mut empty.encode().as_slice()).unwrap(),
        empty
    );
}
