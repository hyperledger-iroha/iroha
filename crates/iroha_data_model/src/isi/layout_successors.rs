//! Explicit wire contracts for the governed layout replacement.
//!
//! These codecs prepare and inspect candidates. They grant no execution rights.
//! In particular a signature over an installed instruction is never replayed
//! as a successor signature. The new wire ID is part of the signed envelope.

use super::{
    Instruction, InstructionBox, installed_sccp as network, installed_settlement as settlement,
    installed_soracloud as cloud,
};
use norito::{NoritoDeserialize, NoritoSerialize};

/// One fixed source and destination pair. The wire ID alone selects the decoder.
#[derive(Clone, Copy, Debug)]
pub struct LayoutPair {
    /// Strict installed instruction.
    pub installed: &'static str,
    /// New instruction. Releases without its activation keep this frame opaque.
    pub successor: &'static str,
    /// The authority family does not change across the transition.
    pub governance_only: bool,
    /// Nominal Norito identity of the concrete target payload.
    pub payload: fn() -> std::borrow::Cow<'static, str>,
    source: fn(&[u8]) -> Result<(), norito::Error>,
    target: fn(&[u8]) -> Result<(), norito::Error>,
    #[cfg(test)]
    layouts: fn() -> (String, String),
}

impl LayoutPair {
    /// Validate an exact, canonical payload against the named side of the pair.
    ///
    /// # Errors
    /// Reject a different ID or a malformed frame without trying the other decoder.
    pub fn validate(&self, wire_id: &str, frame: &[u8]) -> Result<(), norito::Error> {
        if wire_id == self.installed {
            (self.source)(frame)
        } else if wire_id == self.successor {
            (self.target)(frame)
        } else {
            Err(norito::Error::Message(
                "unrelated instruction layout".into(),
            ))
        }
    }
}

/// Payload of one distinct governed successor.
pub trait Successor: Instruction + NoritoSerialize + for<'de> NoritoDeserialize<'de> {
    /// This payload's unique successor ID.
    const SUCCESSOR_ID: &'static str;

    /// Prepare an unsigned instruction for a new transaction. Transport
    /// preserves the envelope even before a release supports its execution.
    ///
    /// # Errors
    /// Propagates refusal of the canonical codec or envelope.
    fn successor_envelope(&self) -> Result<InstructionBox, norito::Error>
    where
        Self: Sized,
    {
        let frame = norito::encode_canonical(self)?;
        check::<Self>(&frame)?;
        super::decode_instruction_envelope(Self::SUCCESSOR_ID, &frame)
    }
}

fn check<T: Instruction + NoritoSerialize + for<'de> NoritoDeserialize<'de>>(
    frame: &[u8],
) -> Result<(), norito::Error> {
    norito::decode_canonical::<T>(frame).map(drop)
}

macro_rules! successors {
    ($($old:ty => $new:ty, $id:literal => $successor:literal, $governance:literal;)+) => {
        $(impl Successor for $new { const SUCCESSOR_ID: &'static str = $successor; })+
        /// Closed transition inventory in source wire order.
        pub const LAYOUTS: &[LayoutPair] = &[
            $(LayoutPair {
                installed:$id,
                successor:<$new as Successor>::SUCCESSOR_ID,
                governance_only:$governance,
                payload:norito::schema::identity::nominal_name::<$new>,
                source:check::<$old>,
                target:check::<$new>,
                #[cfg(test)]
                layouts:|| (super::registry::payload_layout::<$old>(), super::registry::payload_layout::<$new>()),
            },)+
        ];
    };
}

successors! {
    network::CreateParliamentGovernanceAttemptV1 => super::governance::CreateParliamentGovernanceAttemptV1,
        "iroha.governance.parliament.attempt.create.v1" => "iroha.sccp.expanded.create_parliament_governance_attempt.v1", true;
    network::ProposeSccpRouteGovernance => super::governance::ProposeSccpRouteGovernance,
        "iroha.instruction.v1::governance::ProposeSccpRouteGovernance" => "iroha.sccp.expanded.propose_sccp_route_governance.v1", true;
    network::AdvanceSccpLightClientV1 => super::sccp::AdvanceSccpLightClientV1,
        "iroha.instruction.v1::sccp::AdvanceSccpLightClientV1" => "iroha.sccp.expanded.advance_sccp_light_client.v1", false;
    network::EndorseSccpFastPauseV1 => super::sccp::EndorseSccpFastPauseV1,
        "iroha.instruction.v1::sccp::EndorseSccpFastPauseV1" => "iroha.sccp.expanded.endorse_sccp_fast_pause.v1", false;
    network::ProveSccpForgedMintV1 => super::sccp::ProveSccpForgedMintV1,
        "iroha.instruction.v1::sccp::ProveSccpForgedMintV1" => "iroha.sccp.expanded.prove_sccp_forged_mint.v1", false;
    network::RecordSccpMessage => super::sccp::RecordSccpMessage,
        "iroha.instruction.v1::sccp::RecordSccpMessage" => "iroha.sccp.expanded.record_sccp_message.v1", false;
    network::ReportSccpLightClientEquivocationV1 => super::sccp::ReportSccpLightClientEquivocationV1,
        "iroha.instruction.v1::sccp::ReportSccpLightClientEquivocationV1" => "iroha.sccp.expanded.report_sccp_light_client_equivocation.v1", false;
    network::SettleSccpV1 => super::sccp::SettleSccpV1,
        "iroha.instruction.v1::sccp::SettleSccpV1" => "iroha.sccp.expanded.settle_sccp.v1", false;
    network::SubmitSccpInboundMessageV1 => super::sccp::SubmitSccpInboundMessageV1,
        "iroha.instruction.v1::sccp::SubmitSccpInboundMessageV1" => "iroha.sccp.expanded.submit_sccp_inbound_message.v1", false;
    network::SubmitSccpOutboundVoidV1 => super::sccp::SubmitSccpOutboundVoidV1,
        "iroha.instruction.v1::sccp::SubmitSccpOutboundVoidV1" => "iroha.sccp.expanded.submit_sccp_outbound_void.v1", false;
    network::RegisterSmartContractCode => super::smart_contract_code::RegisterSmartContractCode,
        "iroha.instruction.v1::smart_contract_code::RegisterSmartContractCode" => "iroha.sccp.expanded.register_smart_contract_code.v1", false;
    settlement::FinalizeAtomicPrivateSettlementV1 => super::private_settlement::FinalizeAtomicPrivateSettlementV1,
        "iroha.private_settlement.finalize_atomic_bundle.v1" => "iroha.private_settlement.certified.finalize_atomic_private_settlement.v1", false;
    settlement::RegisterAtomicPrivateSettlementPrepareV1 => super::private_settlement::RegisterAtomicPrivateSettlementPrepareV1,
        "iroha.private_settlement.register_atomic_prepare.v1" => "iroha.private_settlement.certified.register_atomic_private_settlement_prepare.v1", false;
    network::RegisterBox => super::RegisterBox,
        "iroha.register" => "iroha.register.scoped_filters.v1", false;
    super::installed_sponsor::StageFeeSponsorProgramRevision => super::nexus::StageFeeSponsorProgramRevision,
        "nexus::StageFeeSponsorProgramRevision" => "iroha.nexus.stage_fee_sponsor_program_revision.v1", false;
    cloud::AdvanceSoracloudRollout => super::soracloud::AdvanceSoracloudRollout,
        "soracloud::AdvanceSoracloudRollout" => "iroha.soracloud.observed.advance_soracloud_rollout.v1", false;
    cloud::ClearSoracloudInrouReplicaRuntimeState => super::soracloud::ClearSoracloudInrouReplicaRuntimeState,
        "soracloud::ClearSoracloudInrouReplicaRuntimeState" => "iroha.soracloud.observed.clear_soracloud_inrou_replica_runtime_state.v1", false;
    cloud::RollbackSoracloudService => super::soracloud::RollbackSoracloudService,
        "soracloud::RollbackSoracloudService" => "iroha.soracloud.observed.rollback_soracloud_service.v1", false;
    cloud::SetSoracloudInrouReplicaRuntimeState => super::soracloud::SetSoracloudInrouReplicaRuntimeState,
        "soracloud::SetSoracloudInrouReplicaRuntimeState" => "iroha.soracloud.observed.set_soracloud_inrou_replica_runtime_state.v1", false;
    cloud::WithdrawSoracloudInrouHost => super::soracloud::WithdrawSoracloudInrouHost,
        "soracloud::WithdrawSoracloudInrouHost" => "iroha.soracloud.observed.withdraw_soracloud_inrou_host.v1", false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::SccpNetworkV1;
    use std::collections::BTreeSet;

    #[test]
    fn unique_successors_and_exact_sources() {
        let mut ids = BTreeSet::new();
        let pins = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../specs/runtime_baseline_instruction_layouts.tsv"
        ));
        let mut targets = String::new();
        assert_eq!(LAYOUTS.len(), 20);
        assert!(LAYOUTS.windows(2).all(|w| w[0].installed < w[1].installed));
        for pair in LAYOUTS {
            let (source, target) = (pair.layouts)();
            assert!(ids.insert(pair.installed));
            assert!(ids.insert(pair.successor));
            assert!(super::super::is_well_formed_wire_id(pair.successor));
            assert!(
                pins.lines()
                    .any(|row| row.split_once('\t') == Some((pair.installed, source.as_str()))),
                "{}",
                pair.installed
            );
            assert!(
                !pins
                    .lines()
                    .any(|row| row.split_once('\t').unwrap().0 == pair.successor)
            );
            assert_ne!(source, target, "{}", pair.installed);
            use std::fmt::Write as _;
            writeln!(targets, "{}\t{target}", pair.successor).unwrap();
            assert!(pair.validate(pair.installed, &[]).is_err());
            assert!(pair.validate(pair.successor, &[]).is_err());
        }
        assert_eq!(
            LAYOUTS.iter().filter(|pair| pair.governance_only).count(),
            2
        );
        assert_eq!(
            targets,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../specs/runtime_successor_instruction_layouts.tsv"
            ))
        );
    }

    #[test]
    fn new_network_requires_a_fresh_envelope() {
        use crate::isi::{framed_instruction_payload, sccp::RecordSccpMessage};
        for network in [
            SccpNetworkV1::TonTestnetKusd,
            SccpNetworkV1::SolanaTestnet,
            SccpNetworkV1::EthereumSepolia,
        ] {
            let instruction = RecordSccpMessage {
                network,
                expected_revision: 1,
                amount: 1_u32.into(),
                recipient: vec![7; 32],
            };
            let envelope = instruction.successor_envelope().unwrap();
            let (id, frame) = framed_instruction_payload(&envelope).unwrap();
            assert_eq!(id, RecordSccpMessage::SUCCESSOR_ID);
            let pair = LAYOUTS.iter().find(|pair| pair.successor == id).unwrap();
            pair.validate(id, &frame).unwrap();
            assert!(pair.validate(pair.installed, &frame).is_err());
            assert!(pair.validate("iroha.register", &frame).is_err());
        }
    }
}
