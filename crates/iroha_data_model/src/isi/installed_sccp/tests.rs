//! Frozen wire coverage and the boundary of the installed network set.
use super::*;
use crate::{bridge::sccp::SccpNetworkV1 as Network, isi::registry::payload_layout};

#[test]
fn every_source_instruction_matches_its_installed_layout() {
    const PINS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../specs/runtime_baseline_instruction_layouts.tsv"
    ));
    macro_rules! check {
        ($name:ident, $id:literal) => {
            assert_eq!(
                payload_layout::<$name>(),
                PINS.lines()
                    .filter_map(|row| row.split_once('\t'))
                    .find(|(id, _)| *id == $id)
                    .unwrap()
                    .1,
                "{}",
                $id
            );
        };
    }
    check!(
        CreateParliamentGovernanceAttemptV1,
        "iroha.governance.parliament.attempt.create.v1"
    );
    check!(
        ProposeSccpRouteGovernance,
        "iroha.instruction.v1::governance::ProposeSccpRouteGovernance"
    );
    check!(
        AdvanceSccpLightClientV1,
        "iroha.instruction.v1::sccp::AdvanceSccpLightClientV1"
    );
    check!(
        EndorseSccpFastPauseV1,
        "iroha.instruction.v1::sccp::EndorseSccpFastPauseV1"
    );
    check!(
        ProveSccpForgedMintV1,
        "iroha.instruction.v1::sccp::ProveSccpForgedMintV1"
    );
    check!(
        RecordSccpMessage,
        "iroha.instruction.v1::sccp::RecordSccpMessage"
    );
    check!(
        ReportSccpLightClientEquivocationV1,
        "iroha.instruction.v1::sccp::ReportSccpLightClientEquivocationV1"
    );
    check!(SettleSccpV1, "iroha.instruction.v1::sccp::SettleSccpV1");
    check!(
        SubmitSccpInboundMessageV1,
        "iroha.instruction.v1::sccp::SubmitSccpInboundMessageV1"
    );
    check!(
        SubmitSccpOutboundVoidV1,
        "iroha.instruction.v1::sccp::SubmitSccpOutboundVoidV1"
    );
    check!(
        RegisterSmartContractCode,
        "iroha.instruction.v1::smart_contract_code::RegisterSmartContractCode"
    );
    check!(RegisterBox, "iroha.register");
}

#[test]
fn source_network_domain_is_closed_even_in_an_event_filter() {
    use crate::events::data::prelude::SccpEventFilter as TargetFilter;
    for (source, target) in [
        (SccpNetworkV1::SoraTaira, Network::SoraTaira),
        (SccpNetworkV1::EthereumMainnet, Network::EthereumMainnet),
        (SccpNetworkV1::BscMainnet, Network::BscMainnet),
        (SccpNetworkV1::TonMainnet, Network::TonMainnet),
        (SccpNetworkV1::TonTestnet, Network::TonTestnet),
    ] {
        let bytes = norito::encode_canonical(&source).unwrap();
        assert_eq!(norito::decode_canonical::<Network>(&bytes).unwrap(), target);
        assert_eq!(bytes, norito::encode_canonical(&target).unwrap());
    }
    for network in [
        Network::TonTestnetKusd,
        Network::SolanaTestnet,
        Network::EthereumSepolia,
    ] {
        let bytes = norito::encode_canonical(&network).unwrap();
        assert!(norito::decode_canonical::<SccpNetworkV1>(&bytes).is_err());
        let target = TargetFilter::new().for_network(network);
        let bytes = norito::encode_canonical(&target).unwrap();
        assert!(norito::decode_canonical::<SccpEventFilter>(&bytes).is_err());
    }
}

#[test]
fn record_message_keeps_the_installed_payload_bytes() {
    let source = RecordSccpMessage {
        network: SccpNetworkV1::TonTestnet,
        expected_revision: 4,
        amount: Numeric::from(123_u32),
        recipient: vec![3; 32],
    };
    let frame = norito::encode_canonical(&source).unwrap();
    let current = norito::decode_canonical::<crate::isi::sccp::RecordSccpMessage>(&frame).unwrap();
    assert_eq!(frame, norito::encode_canonical(&current).unwrap());
    assert_eq!(
        norito::decode_canonical::<RecordSccpMessage>(&frame).unwrap(),
        source
    );
}

#[test]
fn installed_trigger_branch_preserves_the_entire_registration_frame() {
    use crate::{
        transaction::{Executable, IvmBytecode},
        trigger::action::Repeats,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    let key = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519).unwrap();
    let source = RegisterBox::Trigger(Register {
        object: Trigger {
            id: "source_fixture".parse().unwrap(),
            action: Action {
                executable: Executable::Ivm(IvmBytecode::from_compiled(vec![0, 1, 255])),
                repeats: Repeats::Exactly(1),
                authority: AccountId::new(key.public_key().clone()),
                filter: EventFilterBox::Data(DataEventFilter::Sccp(SccpEventFilter {
                    network_matcher: Some(SccpNetworkV1::TonTestnet),
                    event_set: crate::sccp::events::SccpEventSet::all(),
                })),
                retry_policy: None,
                metadata: Default::default(),
            },
        },
    });
    let frame = norito::encode_canonical(&source).unwrap();
    let current = norito::decode_canonical::<crate::isi::RegisterBox>(&frame).unwrap();
    assert_eq!(norito::encode_canonical(&current).unwrap(), frame);
    assert_eq!(
        norito::decode_canonical::<RegisterBox>(&frame).unwrap(),
        source
    );
}
