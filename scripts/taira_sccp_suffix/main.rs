//! Native half of check.py. Use the Python entry point with public archive
//! originals and trusted local Iroha libraries. Reads one fixed input from
//! stdin. Emits aggregate evidence only. No network, keys or filesystem writes.
//!
//! This consumes Taira's accepted decisions. It reconstructs key-block
//! progress and state hashes. V2 validator-set validation, fees, proof of
//! fresh TON consensus and wallet balances remain outside its scope.

use std::io::{self, Read};

use iroha_data_model::{
    bridge::SccpNetworkV1,
    governance::types::ProposalKind,
    isi::sccp::{AdvanceSccpLightClientV1, RecordSccpMessage, SubmitSccpInboundMessageV1},
    sccp::{
        deployment::SccpDeploymentV1,
        governance::{SccpGovernanceActionV1, SccpGovernanceProposalV1},
        light_client::{SccpLcHeadV1, SccpLcInitExpectationV1, SccpLcPointV1, SccpLightClientV1},
    },
};
use iroha_sccp::{
    TonBlockIdExtV1,
    light_client::{SccpLcAdvanceV1, SccpLcBootstrapDataV1, SccpSourceProofV1, state::state_hash},
    ton_canonical_boc_single_root_hash_v1, ton_header_key_block_v1,
    ton_masterchain_generation_time_seconds, ton_sccp_transfer_payload_v1,
    v1::{
        amount::{check_lane_amount, taira_units},
        network::account_codec,
        payload::{SccpTransferPayloadRefV1, is_valid_account},
    },
};
use norito::codec::{decode_adaptive, encode_adaptive};
use sha2::{Digest, Sha256};

// Additional offline diagnostics compiled only by rules.py.
#[cfg(ton_archive_rules)]
#[path = "rules.rs"]
pub(crate) mod rules;

type Check<T> = Result<T, ()>;
const TON: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
const TAIRA: SccpNetworkV1 = SccpNetworkV1::SoraTaira;
const STREAM_SIZE: usize = 2_671_655;
const STREAM: &str = "38d109b45c52f64b43ab1e2d299b2b2c761f73224a9023e83706f971a1020776";
// SHA-256 of the original client value at H22411, checked by the adoption
// importer's pinned H22411 SCCP batch and keyed execution-root witness.
const OBSERVED: &str = "4d6567423f112362bde0dc62a1ddd9e7ec6034698b1b5e45f8d50cd5ec0dc214";
const REGISTER: &[u8] = include_bytes!(
    "../../crates/iroha_adoption_import/src/taira_parliament/effects/proposal-18071.bin"
);
const INITIALIZE: &[u8] = include_bytes!(
    "../../crates/iroha_adoption_import/src/taira_parliament/effects/proposal-21669.bin"
);

fn require(ok: bool) -> Check<()> {
    ok.then_some(()).ok_or(())
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn proposal(bytes: &[u8], pin: &str) -> Check<SccpGovernanceProposalV1> {
    require(digest(bytes) == pin)?;
    let decoded: ProposalKind = decode_adaptive(bytes).map_err(|_| ())?;
    require(encode_adaptive(&decoded) == bytes)?;
    let ProposalKind::SccpRouteGovernance(value) = decoded else {
        return Err(());
    };
    Ok(*value.proposal)
}

fn point(
    id: TonBlockIdExtV1,
    header: &[u8],
    config: &[u8],
    previous: Option<u64>,
) -> Check<SccpLcPointV1> {
    let seconds = ton_masterchain_generation_time_seconds(TON, id, header).map_err(|_| ())?;
    let (seq, key, prior) = ton_header_key_block_v1(header).ok_or(())?;
    require(
        key && seq == id.seqno
            && seq > prior
            && previous.is_none_or(|last| last == u64::from(prior))
            && ton_canonical_boc_single_root_hash_v1(config).is_some(),
    )?;
    Ok(SccpLcPointV1 {
        source_height: u64::from(seq),
        block_hash: id.root_hash,
        source_time_ms: u64::from(seconds) * 1_000,
    })
}

struct Replay {
    client: SccpLightClientV1,
    minter: [u8; 32],
    cap: u128,
    liability: u128,
    nonce: u64,
    inbound: u64,
    advances: u32,
    rejected: u32,
    hops: u32,
    observed: bool,
}

impl Replay {
    fn initialize() -> Check<Self> {
        use SccpGovernanceActionV1::{ActivateRevision, InitializeLightClient, RegisterRoute};
        let first = proposal(
            REGISTER,
            "592d3ae9f7a585d195ea81a3d4004542797b67b57e78adba3b3a56f91865ef96",
        )?;
        let second = proposal(
            INITIALIZE,
            "eafa2f1e2f5eeb28d3245cfa302cd7d06ba507c9537a0e83b724aed3eac3a4be",
        )?;
        let [_, _, RegisterRoute(reg)] = first.actions.as_slice() else {
            return Err(());
        };
        let [InitializeLightClient(init), ActivateRevision(live)] = second.actions.as_slice()
        else {
            return Err(());
        };
        let SccpDeploymentV1::Ton(deployment) = reg.deployment else {
            return Err(());
        };
        require(
            reg.network == TON
                && reg.revision == 1
                && live.network == TON
                && live.revision == 1
                && init.expected == SccpLcInitExpectationV1::Absent
                && init.network == TON
                && init.params.network == TON
                && init.bootstrap.network == TON,
        )?;
        let SccpLcBootstrapDataV1::TonTestnet(data) =
            SccpLcBootstrapDataV1::from_frame(&init.bootstrap.bytes).map_err(|_| ())?
        else {
            return Err(());
        };
        let first_point = point(data.block_id, &data.header_proof, &data.config_proof, None)?;
        let head = SccpLcHeadV1 {
            latest_set_id: first_point.source_height,
            latest_finalized: first_point,
            last_progress_taira_ms: 1_796_964_541_177, // H21669
        };
        let client = SccpLightClientV1 {
            params: init.params,
            head,
            frozen: None,
            state_hash: state_hash(&init.params, &head, None),
        };
        Ok(Self {
            client,
            minter: deployment.master_account,
            cap: reg.max_wrapped_supply,
            liability: 0,
            nonce: 0,
            inbound: 0,
            advances: 0,
            rejected: 0,
            hops: 0,
            observed: false,
        })
    }

    fn advance(&mut self, bytes: &[u8], now: u64, rejected: bool) -> Check<()> {
        let input: AdvanceSccpLightClientV1 = decode_adaptive(bytes).map_err(|_| ())?;
        require(encode_adaptive(&input) == bytes && input.network == TON)?;
        if rejected {
            // Use the recorded execution outcome. Never apply a rejected advance.
            self.rejected += 1;
            return Ok(());
        }
        require(input.expected_state_hash == Some(self.client.state_hash))?;
        let SccpLcAdvanceV1::TonTestnet(update) =
            SccpLcAdvanceV1::from_frame(input.advance.as_bytes()).map_err(|_| ())?
        else {
            return Err(());
        };
        require(
            !update.hops.is_empty()
                && update.hops.len() <= self.client.params.max_updates_per_advance as usize,
        )?;
        let mut head = self.client.head;
        for hop in update.hops {
            let next = point(
                hop.block.block_id,
                &hop.block.header_proof,
                &hop.config_proof,
                Some(head.latest_set_id),
            )?;
            require(next.source_time_ms >= head.latest_finalized.source_time_ms)?;
            head.latest_set_id = next.source_height;
            head.latest_finalized = next;
            self.hops += 1;
        }
        head.last_progress_taira_ms = now;
        self.client.head = head;
        self.client.state_hash = state_hash(&self.client.params, &head, None);
        self.advances += 1;
        Ok(())
    }

    fn outbound(&mut self, bytes: &[u8]) -> Check<()> {
        let send: RecordSccpMessage = decode_adaptive(bytes).map_err(|_| ())?;
        require(
            encode_adaptive(&send) == bytes
                && send.network == TON
                && send.expected_revision == 1
                && is_valid_account(account_codec(TON), &send.recipient)
                && send.recipient.get(4..) != Some(self.minter.as_slice()),
        )?;
        let units = taira_units(&send.amount).map_err(|_| ())?;
        check_lane_amount(units, TAIRA, TON).map_err(|_| ())?;
        let liability = self.liability.checked_add(units).ok_or(())?;
        require(liability <= self.cap)?;
        self.nonce = self.nonce.checked_add(1).ok_or(())?;
        self.liability = liability;
        Ok(())
    }

    fn receive(&mut self, bytes: &[u8]) -> Check<()> {
        let claim: SubmitSccpInboundMessageV1 = decode_adaptive(bytes).map_err(|_| ())?;
        require(encode_adaptive(&claim) == bytes && claim.network == TON && claim.revision == 1)?;
        let SccpSourceProofV1::TonTestnet(proof) =
            SccpSourceProofV1::from_frame(claim.proof.as_bytes()).map_err(|_| ())?
        else {
            return Err(());
        };
        require(proof.minter == self.minter)?;
        let payload = ton_sccp_transfer_payload_v1(
            &proof.transaction,
            proof.minter,
            proof.transaction_lt,
            proof.message_index,
        )
        .ok_or(())?;
        require(payload == claim.payload)?;
        let transfer = SccpTransferPayloadRefV1::decode(&payload).map_err(|_| ())?;
        require(
            transfer.source() == Some(TON)
                && transfer.target() == Some(TAIRA)
                && transfer.route_revision == 1
                && transfer.nonce == 0,
        )?;
        check_lane_amount(transfer.amount, TON, TAIRA).map_err(|_| ())?;
        self.liability = self.liability.checked_sub(transfer.amount).ok_or(())?;
        self.inbound = self.inbound.checked_add(1).ok_or(())?;
        Ok(())
    }
}

struct Record<'a> {
    height: u64,
    now: u64,
    kind: u8,
    rejected: bool,
    wire: &'a [u8],
}

// Fixed little-endian record of check.py, pinned before parsing.
fn record<'a>(data: &mut &'a [u8]) -> Check<Record<'a>> {
    let (meta, rest) = data.split_at_checked(22).ok_or(())?;
    let height = u64::from_le_bytes(meta[..8].try_into().map_err(|_| ())?);
    let now = u64::from_le_bytes(meta[8..16].try_into().map_err(|_| ())?);
    let len = u32::from_le_bytes(meta[18..].try_into().map_err(|_| ())?);
    let (wire, remaining) = rest.split_at_checked(len as usize).ok_or(())?;
    require(meta[17] <= 1)?;
    *data = remaining;
    Ok(Record {
        height,
        now,
        kind: meta[16],
        rejected: meta[17] == 1,
        wire,
    })
}

fn replay(mut data: &[u8]) -> Check<Replay> {
    require(data.len() == STREAM_SIZE && digest(data) == STREAM)?;
    let mut state = Replay::initialize()?;
    let mut last = 21_669;
    while !data.is_empty() {
        let Record {
            height,
            now,
            kind,
            rejected,
            wire,
        } = record(&mut data)?;
        require((last..=22_412).contains(&height))?;
        if height == 22_412 && !state.observed {
            require(last == 22_411 && digest(&encode_adaptive(&state.client)) == OBSERVED)?;
            state.observed = true;
        }
        match (kind, rejected) {
            (0, _) => state.advance(wire, now, rejected)?,
            (1, false) => state.outbound(wire)?,
            (2, false) => state.receive(wire)?,
            _ => return Err(()),
        }
        last = height;
    }
    require(
        last == 22_412
            && state.observed
            && state.advances == 275
            && state.rejected == 2
            && state.hops == 439
            && state.nonce == 1
            && state.inbound == 1
            && state.liability == 0,
    )?;
    Ok(state)
}

fn main() {
    let mut data = Vec::new();
    if io::stdin()
        .take(STREAM_SIZE as u64 + 1)
        .read_to_end(&mut data)
        .is_ok()
        && let Ok(result) = replay(&data)
    {
        println!(
            concat!(
                "{{\"accepted_advances\":{},\"rejected_advances\":{},\"key_block_hops\":{},",
                "\"matched_state_guards\":{},\"outbound_count\":{},\"inbound_count\":{},",
                "\"liability_zero\":true,\"client_row_matched_at\":22411,",
                "\"computed_client_sha256_at_22412\":\"{}\",",
                "\"last_input_height\":22412,\"v2_validator_rules_verified\":false,",
                "\"ton_consensus_verified\":false,\"live_authority\":false}}"
            ),
            result.advances,
            result.rejected,
            result.hops,
            result.advances,
            result.nonce,
            result.inbound,
            digest(&encode_adaptive(&result.client))
        );
        return;
    }
    eprintln!("historical SCCP suffix mismatch");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sccp::light_client::SccpLcAdvanceBytesV1;

    #[test]
    fn original_bootstrap_and_fixed_input_only() -> Check<()> {
        let state = Replay::initialize()?;
        require(state.client.head.latest_set_id == 103_522_129)?;
        require(state.nonce == 0 && state.liability == 0 && state.advances == 0)?;
        let mut altered = REGISTER.to_vec();
        altered[8] ^= 1;
        require(proposal(&altered, &digest(REGISTER)).is_err())?;
        require(replay(&[]).is_err())?;
        require(replay(&vec![0; STREAM_SIZE]).is_err())
    }

    #[test]
    fn rejected_advance_never_changes_the_client() -> Check<()> {
        let mut state = Replay::initialize()?;
        let before = state.client;
        let mut input = AdvanceSccpLightClientV1 {
            network: TON,
            expected_state_hash: None,
            advance: SccpLcAdvanceBytesV1::new(vec![1]).map_err(|_| ())?,
        };
        let now = before.head.last_progress_taira_ms + 1;
        state.advance(&encode_adaptive(&input), now, true)?;
        require(state.rejected == 1 && state.advances == 0 && state.client == before)?;
        for guard in [None, Some([0; 32]), Some(before.state_hash)] {
            input.expected_state_hash = guard;
            require(state.advance(&encode_adaptive(&input), now, false).is_err())?;
        }
        input.network = SccpNetworkV1::TonMainnet;
        require(state.advance(&encode_adaptive(&input), now, true).is_err())?;
        require(state.rejected == 1 && state.advances == 0 && state.client == before)
    }

    #[test]
    fn outbound_requires_the_original_lane_and_rejects_minter_and_excess() -> Check<()> {
        let mut state = Replay::initialize()?;
        let mut send = RecordSccpMessage {
            network: TON,
            expected_revision: 1,
            amount: 1_u32.into(),
            recipient: [[0; 4].as_slice(), state.minter.as_slice()].concat(),
        };
        require(state.outbound(&encode_adaptive(&send)).is_err())?;
        send.recipient[4] ^= 1;
        send.expected_revision = 2;
        require(state.outbound(&encode_adaptive(&send)).is_err())?;
        send.expected_revision = 1;
        state.cap = 0;
        require(state.outbound(&encode_adaptive(&send)).is_err())?;
        require(state.liability == 0 && state.nonce == 0)
    }
}
