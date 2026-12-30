//! Offline effects of Taira's two archived TON decisions. Delete after adoption.
//!
//! The parent authenticates both ordered row batches and the original Parliament
//! decisions. Only the two pinned proposal preimages can enter this projection.
//! No mutable state, execution hook, profile choice or authorization leaves it.
//! Verify the bootstrap with the recorded V2 profile at the certified time.
//! Historical replay grants no live profile selection or governance permission.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::{AccountController, protocol_domains},
    bridge::SccpNetworkV1,
    governance::types::{ProposalContentId, ProposalKind},
    sccp::{
        escrow::SCCP_XOR_ASSET_ID_TEXT,
        governance::{
            SCCP_TON_MAX_WRAPPED_SUPPLY_EXCLUSIVE_V1, SccpGovernanceActionV1,
            SccpGovernanceProposalV1, SccpGovernanceStaticError, SccpGovernanceSubjectV1,
            SccpInitializeLightClientActionV1,
        },
        light_client::{
            SccpLcInitExpectationV1, SccpLcProfileActivationV1, SccpLightClientParamsV1,
            SccpLightClientV1,
        },
        registry::{SccpRouteActivationV1, SccpRouteRevisionV1, route_id_for},
    },
    sumeragi_finality::{KeyedStateRowsV1, keyed_state::StateKeyV1},
};
use iroha_sccp::{
    light_client::{
        SccpLcBootstrapDataV1, initialize_light_client_with_profiles,
        profile::{COMPILED_CATALOG, SccpLcProfileRefV1, TON_TESTNET},
        state::{SccpLcMemoryStateV1, state_hash},
    },
    ton_canonical_boc_single_root_hash_v1, ton_header_key_block_v1,
    ton_masterchain_generation_time_seconds,
};
use norito::codec::{Encode, decode_adaptive, encode_adaptive};
use sha2::{Digest, Sha256};

use crate::{PredecessorDerivation, predecessor::predecessor_controller};

#[cfg(test)]
mod tests;

const TON: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
const NETWORK: &str = "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91";
const REGISTER: u64 = 18_071;
const ACTIVATE: u64 = 21_669;
// Creation time of the certified H21669 header, SHA-256 of the original
// finality frame 0d1d2c45ada93f426f955471f4d798a162155ac306769d0f2b7234708eb74d04.
const ACTIVATE_MS: u64 = 1_796_964_541_177;
const PROFILE_V2: &str = "d21c1806c417edcaaada6bc7f583af2853ea2ddf3bb8531c7c42f52932ca5795";
const SUBJECTS: [SccpGovernanceSubjectV1; 2] = [
    SccpGovernanceSubjectV1::Route(TON),
    SccpGovernanceSubjectV1::LightClient(TON),
];

struct Original {
    len: usize,
    wire: &'static str,
    content: &'static str,
    actions: &'static str,
}

// Accepted CreateAnonymousParliamentAttempt inputs at H17892 and H21448.
// These are the unframed ProposalKind fields in the original transactions,
// independently pinned in scripts/taira_parliament_archive/pins.json.
const FIRST: Original = Original {
    len: 448,
    wire: "592d3ae9f7a585d195ea81a3d4004542797b67b57e78adba3b3a56f91865ef96",
    content: "1aa11c0a5a55fb03845e3c64f5eae3f2cbc31ec85e7699d6afa03a60cc96e9d4",
    actions: "c84f4c278feb06553b8ae186b8e947a9dffbb292c490b55064b96287d2fbf6d0",
};
const SECOND: Original = Original {
    len: 4_676,
    wire: "eafa2f1e2f5eeb28d3245cfa302cd7d06ba507c9537a0e83b724aed3eac3a4be",
    content: "c4401ae91c2204a87e1d72b4b129bff76c618b155833fb7751f8d4fdb65cb2ce",
    actions: "a5b12245769abd00006e5c95bfaf7ad7ffe7eb715da756db38d167b854393761",
};

type Check<T> = Result<T, &'static str>;

impl Original {
    fn decode(&self, wire: &[u8]) -> Check<(SccpGovernanceProposalV1, [u8; 32])> {
        if wire.len() != self.len || hex::encode(Sha256::digest(wire)) != self.wire {
            return Err("unexpected historical SCCP input");
        }
        let kind: ProposalKind = decode_adaptive(wire).map_err(|_| "SCCP proposal encoding")?;
        let id = kind
            .checked_fingerprint_v1()
            .map_err(|_| "SCCP fingerprint")?;
        if encode_adaptive(&kind) != wire
            || hex::encode(id) != self.content
            || ProposalContentId::derive_checked_v1(&kind)
                .map_err(|_| "SCCP content ID")?
                .to_hex()
                != self.content
        {
            return Err("SCCP original content mismatch");
        }
        let ProposalKind::SccpRouteGovernance(input) = kind else {
            return Err("historical action is not SCCP");
        };
        let proposal = *input.proposal;
        if hex::encode(proposal.network_id.as_bytes()) != NETWORK
            || hex::encode(Sha256::digest(encode_adaptive(&proposal.actions))) != self.actions
        {
            return Err("SCCP network or ordered action mismatch");
        }
        Ok((proposal, id))
    }
}

/// Only facts reproduced by this closed historical projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SccpReplay {
    /// Number of decisions checked.
    pub(super) decisions: u32,
    /// Number of ordered actions checked.
    pub(super) actions: u32,
    /// Number of distinct governance heads after both decisions.
    pub(super) subject_counters: u32,
    /// Number of matched activation records.
    pub(super) profiles: u32,
    /// First effective block for the two profile records.
    pub(super) profile_activation_height: u64,
    /// Block staging revision one.
    pub(super) registered_at: u64,
    /// Block initializing the client and activating revision one.
    pub(super) activated_at: u64,
    /// Only TON testnet route revision at the authenticated cut.
    pub(super) route_revision: u32,
    /// Observed after activation. Later transfers were not replayed here.
    pub(super) later_outbound_nonce: u64,
    /// TON sequence number of the key block in the accepted bootstrap.
    pub(super) bootstrap_seqno: u32,
    /// TON generation time authenticated by the original block ID.
    pub(super) bootstrap_time_ms: u64,
    /// Parameters from the approved initialization, excluding profile policy.
    pub(super) params: SccpLightClientParamsV1,
}

// The retired AccountId serialized its AccountController directly. Derive
// precisely that predecessor and compare the entire row. A new protocol ID
// or a caller-supplied escrow cannot stand in for this controller.
#[derive(Encode)]
struct RetiredRoute {
    network: SccpNetworkV1,
    route_id: String,
    escrow: AccountController,
    stranded: u128,
    revisions: BTreeMap<u32, SccpRouteRevisionV1>,
}

struct Projection {
    route: RetiredRoute,
    profiles: [SccpLcProfileActivationV1; 2],
    counters: [u64; 2],
    params: SccpLightClientParamsV1,
    receipt: SccpReplay,
}

fn advance(counters: &mut [u64; 2], proposal: &SccpGovernanceProposalV1) -> Check<()> {
    // One increment per subject per decision, even for two profile actions.
    if proposal.subjects() != SUBJECTS || proposal.base_revisions.len() != SUBJECTS.len() {
        return Err("historical SCCP subject coverage");
    }
    let mut next = *counters;
    for ((counter, subject), base) in next.iter_mut().zip(SUBJECTS).zip(&proposal.base_revisions) {
        if base.subject != subject || base.revision != *counter {
            return Err("historical SCCP revision conflict");
        }
        *counter = counter.checked_add(1).ok_or("SCCP revision overflow")?;
    }
    *counters = next;
    Ok(())
}

fn bootstrap(
    init: &SccpInitializeLightClientActionV1,
    profile: SccpLcProfileRefV1,
) -> Check<(u32, u64)> {
    if init.network != TON
        || init.expected != SccpLcInitExpectationV1::Absent
        || init.params.network != TON
        || init.params.validate().is_err()
        || init.bootstrap.network != TON
    {
        return Err("historical TON initialization mismatch");
    }
    let frame = SccpLcBootstrapDataV1::from_frame(&init.bootstrap.bytes)
        .map_err(|_| "historical TON bootstrap frame")?;
    let SccpLcBootstrapDataV1::TonTestnet(ton) = frame else {
        return Err("historical TON bootstrap chain");
    };
    // Preserve the independent header and configuration openings before
    // checking the native epoch and freshness rules.
    let time = ton_masterchain_generation_time_seconds(TON, ton.block_id, &ton.header_proof)
        .map_err(|_| "historical TON masterchain proof")?;
    let time_ms = u64::from(time) * 1_000;
    if !matches!(ton_header_key_block_v1(&ton.header_proof),
        Some((seqno, true, _)) if seqno == ton.block_id.seqno)
        || ton_canonical_boc_single_root_hash_v1(&ton.config_proof).is_none()
        || time_ms > ACTIVATE_MS
    {
        return Err("historical TON key block, configuration frame or timestamp");
    }

    // Only the TON entry is read by this bootstrap. Resolve the exact
    // version and hash from the first decision, never the latest version.
    let selected = COMPILED_CATALOG.genesis().with(TON, profile);
    let profiles = COMPILED_CATALOG
        .resolve(&selected)
        .map_err(|_| "historical TON profile unavailable or mismatched")?;
    let initial = initialize_light_client_with_profiles(
        &profiles,
        &SccpLcMemoryStateV1::new(),
        TON,
        init.expected,
        &init.params,
        &init.bootstrap,
        ACTIVATE_MS,
    )
    .map_err(|_| "historical TON bootstrap verification failed")?;
    let head = initial.light_client.head;
    let seqno = u64::from(ton.block_id.seqno);
    if !matches!(initial.sets.as_slice(), [set] if set.set_id == seqno)
        || head.latest_set_id != seqno
        || head.latest_finalized.source_height != seqno
        || head.latest_finalized.block_hash != ton.block_id.root_hash
        || head.latest_finalized.source_time_ms != time_ms
        || head.last_progress_taira_ms != ACTIVATE_MS
    {
        return Err("historical TON bootstrap result mismatch");
    }
    Ok((ton.block_id.seqno, time_ms))
}

fn project(first: &[u8], second: &[u8]) -> Check<Projection> {
    use SccpGovernanceActionV1::{
        ActivateLightClientProfile, ActivateRevision, InitializeLightClient, RegisterRoute,
    };
    let (one, first_id) = FIRST.decode(first)?;
    let (two, _) = SECOND.decode(second)?;
    // V1 was already installed at genesis under today's protocol. This
    // refusal must stay in force. Historical acceptance is pinned above.
    if !matches!(
        one.validate_static(&one.network_id),
        Err(
            SccpGovernanceStaticError::GenesisLightClientProfileVersion {
                action: 0,
                version: 1
            }
        )
    ) || two.validate_static(&one.network_id).is_err()
    {
        return Err("unexpected SCCP admission boundary");
    }
    let [
        ActivateLightClientProfile(v1),
        ActivateLightClientProfile(v2),
        RegisterRoute(reg),
    ] = one.actions.as_slice()
    else {
        return Err("historical SCCP registration order");
    };
    let [InitializeLightClient(init), ActivateRevision(live)] = two.actions.as_slice() else {
        return Err("historical SCCP activation order");
    };
    let mut counters = [0_u64; 2];
    advance(&mut counters, &one)?;
    if (v1.network, v1.version, v1.profile_hash) != (TON, 1, TON_TESTNET.profile_hash())
        || (v2.network, v2.version) != (TON, 2)
        || hex::encode(v2.profile_hash) != PROFILE_V2
        || reg.network != TON
        || reg.revision != 1
        || !reg.deployment.fits_network(TON)
        || reg.initial_committee.validate_shape().is_err()
        || !(1..SCCP_TON_MAX_WRAPPED_SUPPLY_EXCLUSIVE_V1).contains(&reg.max_wrapped_supply)
    {
        return Err("historical SCCP registration fields");
    }
    let profiles = [v1, v2].map(|action| SccpLcProfileActivationV1 {
        profile_hash: action.profile_hash,
        activation_height: REGISTER + 1,
        proposal_id: first_id,
    });
    let route_id = route_id_for(TON).ok_or("missing TON route")?;
    let retired_id = PredecessorDerivation::NonSigningKey(vec![
        one.network_id.as_bytes().to_vec(),
        route_id.as_bytes().to_vec(),
        SCCP_XOR_ASSET_ID_TEXT.as_bytes().to_vec(),
    ])
    .retired_id(protocol_domains::SCCP_ROUTE_ESCROW);
    let escrow = predecessor_controller(&retired_id).map_err(|_| "TON escrow predecessor")?;
    let mut revision = SccpRouteRevisionV1::staged(
        reg.revision,
        reg.deployment,
        reg.initial_committee,
        reg.max_wrapped_supply,
        REGISTER,
    );

    advance(&mut counters, &two)?;
    let recorded = SccpLcProfileRefV1 {
        version: v2.version,
        profile_hash: v2.profile_hash,
    };
    let (bootstrap_seqno, bootstrap_time_ms) = bootstrap(init, recorded)?;
    if live.network != TON
        || live.revision != revision.revision
        || revision.activation != SccpRouteActivationV1::Staged
        || revision.ever_activated
        || !revision
            .activation
            .can_transition_to(SccpRouteActivationV1::Bidirectional)
    {
        return Err("historical SCCP activation fields");
    }
    revision.activation = SccpRouteActivationV1::Bidirectional;
    revision.ever_activated = true;
    let route = RetiredRoute {
        network: TON,
        route_id: route_id.to_owned(),
        escrow,
        stranded: 0,
        revisions: BTreeMap::from([(revision.revision, revision)]),
    };
    Ok(Projection {
        route,
        profiles,
        counters,
        params: init.params,
        receipt: SccpReplay {
            params: init.params,
            decisions: 2,
            actions: 5,
            subject_counters: 2,
            profiles: 2,
            profile_activation_height: REGISTER + 1,
            registered_at: REGISTER,
            activated_at: ACTIVATE,
            route_revision: revision.revision,
            later_outbound_nonce: 0,
            bootstrap_seqno,
            bootstrap_time_ms,
        },
    })
}

// Exactly the seven relevant presences. The parent has already authenticated
// their witnesses. Neither the execution receipt nor the caller selects a key.
type Originals<'a> = BTreeMap<StateKeyV1, &'a [u8]>;

fn position(table: &str, key: Vec<u8>) -> StateKeyV1 {
    StateKeyV1 {
        table: table.to_owned(),
        key,
    }
}

impl Projection {
    fn compare(mut self, mut originals: Originals<'_>) -> Check<SccpReplay> {
        let mut take = |table: &str, key| {
            originals
                .remove(&position(table, key))
                .ok_or("missing historical SCCP row")
        };
        for (subject, count) in SUBJECTS.iter().zip(self.counters) {
            if take("world.sccp_governance_revisions", encode_adaptive(subject))?
                != encode_adaptive(&count)
            {
                return Err("SCCP subject counter");
            }
        }
        for (version, profile) in [1_u32, 2].into_iter().zip(&self.profiles) {
            if take(
                "world.sccp_light_client_profiles",
                encode_adaptive(&(TON, version)),
            )? != encode_adaptive(profile)
            {
                return Err("SCCP profile activation");
            }
        }
        let client_bytes = take("world.sccp_light_clients", encode_adaptive(&TON))?;
        let client: SccpLightClientV1 =
            decode_adaptive(client_bytes).map_err(|_| "TON client encoding")?;
        if encode_adaptive(&client) != client_bytes
            || client.params != self.params
            || client.is_frozen()
            || state_hash(&client.params, &client.head, None) != client.state_hash
            || client.head.latest_set_id < u64::from(self.receipt.bootstrap_seqno)
            || client.head.latest_finalized.source_time_ms < self.receipt.bootstrap_time_ms
        {
            return Err("TON client parameters or retained state");
        }
        let revision = self
            .route
            .revisions
            .get_mut(&self.receipt.route_revision)
            .ok_or("missing TON revision")?;
        // The destination table uses the Norito fixed-array encoding, not
        // the raw 32-byte word. Its authenticated presence is at H22412.
        if take(
            "world.sccp_destination_words",
            encode_adaptive(&revision.destination_word),
        )? != encode_adaptive(&(TON, revision.revision))
        {
            return Err("TON destination binding");
        }
        // At activation the nonce is zero. H22411 records precisely one
        // later outbound nonce. Only that field differs from our projection.
        // Never copy a nonce, liability or any other value from the donor.
        if revision.next_outbound_nonce != 0 {
            return Err("initial TON outbound nonce");
        }
        revision.next_outbound_nonce = 1;
        if take("world.sccp_routes", encode_adaptive(&TON))? != encode_adaptive(&self.route)
            || !originals.is_empty()
        {
            return Err("historical TON route mismatch");
        }
        self.receipt.later_outbound_nonce = 1;
        Ok(self.receipt)
    }
}

/// Replay the two pinned proposals against the authenticated H22411 and H22412
/// cuts. Returns evidence of the historical effects only.
pub(super) fn replay(
    first: &[u8],
    second: &[u8],
    sccp: &KeyedStateRowsV1,
    destination: &KeyedStateRowsV1,
) -> Check<SccpReplay> {
    let [_, raw_word, counters_and_effects @ ..] = sccp.rows.as_slice() else {
        return Err("historical SCCP batch");
    };
    let [destination_row] = destination.rows.as_slice() else {
        return Err("TON destination batch");
    };
    if sccp.height != 22_411
        || destination.height != 22_412
        || counters_and_effects.len() != 6
        || raw_word.value.is_some()
        || raw_word.position.table != "world.sccp_destination_words"
        || destination_row.position.table != "world.sccp_destination_words"
    {
        return Err("historical SCCP cut");
    }
    let projected = project(first, second)?;
    if projected
        .route
        .revisions
        .get(&projected.receipt.route_revision)
        .is_none_or(|revision| raw_word.position.key != revision.destination_word)
    {
        return Err("incorrect historical raw destination query");
    }
    let mut originals = Originals::new();
    for row in counters_and_effects.iter().chain([destination_row]) {
        let bytes = row
            .value
            .as_deref()
            .ok_or("missing historical SCCP value")?;
        if originals.insert(row.position.clone(), bytes).is_some() {
            return Err("duplicate historical SCCP position");
        }
    }
    projected.compare(originals)
}
