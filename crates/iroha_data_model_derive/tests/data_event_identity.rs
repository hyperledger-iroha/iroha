//! Canonical identities for generated ledger data event enums.

use iroha_data_model::{
    account::AccountAlias,
    bridge::BridgeReceipt,
    events::data::prelude::*,
    nexus::{DataSpaceId, LaneId},
    prelude::{AccountId, AssetDefinitionId, AssetId, DomainId, Hash, PublicKey},
    rwa::RwaId,
};
use norito::codec::Encode as _;

fn check_frame<T>(value: &T, captured: [u8; 16])
where
    T: norito::NoritoSerialize
        + for<'de> norito::NoritoDeserialize<'de>
        + core::fmt::Debug
        + PartialEq,
{
    let frame = norito::encode_canonical(value).expect("canonical generated data event");
    let header = norito::core::Header::read(frame.as_slice()).expect("data event header");
    assert_eq!(
        header.schema, captured,
        "actual encoder uses captured identity"
    );
    let decoded: T = norito::decode_canonical(&frame).expect("typed data event frame");
    assert_eq!(&decoded, value);
    let reencoded = norito::encode_canonical(&decoded).expect("reconstructed data event frame");
    let decoded_header =
        norito::core::Header::read(reencoded.as_slice()).expect("reconstructed event header");
    assert_eq!(
        decoded_header.schema, captured,
        "actual decoder uses captured identity"
    );
    assert_eq!(reencoded, frame);
    let mut foreign = frame;
    foreign[6] ^= 1;
    norito::core::from_bytes_view(&foreign).expect("otherwise valid foreign-schema frame");
    assert!(matches!(
        norito::decode_canonical::<T>(&foreign),
        Err(norito::Error::SchemaMismatch)
    ));
}

#[test]
fn production_data_events_preserve_captured_identities() {
    // Fixed public fixtures exercise codec identity only; no signing or live state.
    let public_key: PublicKey =
        "ed0120EDF6D7B52C7032D03AEC696F2068BD53101528F3C7B6081BFF05A1662D7FC245"
            .parse()
            .expect("fixture public key");
    let account = AccountId::new(public_key.clone());
    let domain = DomainId::try_new("identity", "universal").expect("fixture domain");
    let definition = AssetDefinitionId::derive_from_components(
        domain.clone(),
        "coin".parse().expect("fixture asset name"),
    );
    let asset = AssetId::of(definition.clone(), account.clone());
    macro_rules! check {
        ($ty:ty, $nominal:literal, $hash:literal, $value:expr) => {
            assert_eq!(<$ty as norito::NoritoSchema>::nominal_name(), $nominal);
            assert_eq!(<$ty as norito::NoritoSchema>::frame_name(), $nominal);
            let actual = norito::schema::identity::frame_hash::<$ty>();
            let rendered = format!("{:032x}", u128::from_be_bytes(actual));
            assert_eq!(rendered, $hash);
            check_frame::<$ty>(&$value, actual);
        };
    }
    check!(
        iroha_data_model::events::data::prelude::AccountEvent,
        "iroha_data_model::events::data::events::account::AccountEvent",
        "db18c88fefff3a631a1a41f7a1cd6339",
        AccountEvent::Deleted(account.clone())
    );
    check!(
        iroha_data_model::events::data::prelude::AccountRecoveryEvent,
        "iroha_data_model::events::data::events::account::AccountRecoveryEvent",
        "cf653dd79a09dd62ecdac3e36cb692c0",
        AccountRecoveryEvent::PolicyCleared(AccountRecoveryPolicyCleared {
            account: account.clone(),
            alias: AccountAlias::domainless(
                "schema".parse().expect("fixture alias label"),
                DataSpaceId::new(0),
            ),
        })
    );
    check!(
        iroha_data_model::events::data::prelude::AssetDefinitionEvent,
        "iroha_data_model::events::data::events::asset::AssetDefinitionEvent",
        "11034f4bd49cc4141a7810c986f1b170",
        AssetDefinitionEvent::Deleted(definition)
    );
    check!(
        iroha_data_model::events::data::prelude::AssetEvent,
        "iroha_data_model::events::data::events::asset::AssetEvent",
        "d165a1ca62eb7a3082edcf667fb8eac1",
        AssetEvent::Deleted(asset.clone())
    );
    check!(
        iroha_data_model::events::data::prelude::BridgeEvent,
        "iroha_data_model::events::data::events::bridge::BridgeEvent",
        "49bbc190c9a141b41d7c878d1fffa1cc",
        BridgeEvent::Emitted(BridgeReceipt {
            lane: LaneId::from(1),
            direction: b"mint".to_vec(),
            source_tx: [0x11; 32],
            dest_tx: Some([0x22; 32]),
            proof_hash: [0x33; 32],
            amount: 42_u64.into(),
            asset_id: asset.encode(),
            recipient: account.encode(),
        })
    );
    check!(
        iroha_data_model::events::data::prelude::DomainEvent,
        "iroha_data_model::events::data::events::domain::DomainEvent",
        "e2808b61348fbd17fa6bad14ce1839cc",
        DomainEvent::Deleted(domain.clone())
    );
    check!(
        iroha_data_model::events::data::prelude::NftEvent,
        "iroha_data_model::events::data::events::nft::NftEvent",
        "bc70ac5ba9a7fa3b30d4398c845872fd",
        NftEvent::Deleted(
            "fixture$identity.universal"
                .parse()
                .expect("fixture NFT ID")
        )
    );
    check!(
        iroha_data_model::events::data::prelude::PeerEvent,
        "iroha_data_model::events::data::events::peer::PeerEvent",
        "0efc0d538275b31036aba8ac5a0b11d7",
        PeerEvent::Removed(public_key.into())
    );
    check!(
        iroha_data_model::events::data::prelude::RepoAccountEvent,
        "iroha_data_model::events::data::events::repo_account::RepoAccountEvent",
        "eae66f4d2c571836599270a993c417a3",
        RepoAccountEvent::MarginCalled(RepoAccountMarginCalled {
            account: account.clone(),
            counterparty: account,
            agreement_id: "fixture_repo".parse().expect("fixture agreement ID"),
            margin_timestamp_ms: 17,
            role: RepoAccountRole::Initiator,
        })
    );
    check!(
        iroha_data_model::events::data::prelude::RoleEvent,
        "iroha_data_model::events::data::events::role::RoleEvent",
        "a8fe5c8d4e8c93fff60a8d90f344b5d2",
        RoleEvent::Deleted("fixture_role".parse().expect("fixture role ID"))
    );
    check!(
        iroha_data_model::events::data::prelude::RwaEvent,
        "iroha_data_model::events::data::events::rwa::RwaEvent",
        "9f88f122848493e8aba6aa4b3426683e",
        RwaEvent::Frozen(RwaId::new(
            domain,
            Hash::new(b"fixture data event identity")
        ))
    );
    check!(
        iroha_data_model::events::data::prelude::TriggerEvent,
        "iroha_data_model::events::data::events::trigger::TriggerEvent",
        "3d5f39da65ee92de0c519bbc9fc11bb3",
        TriggerEvent::Deleted("fixture_trigger".parse().expect("fixture trigger ID"))
    );
}
