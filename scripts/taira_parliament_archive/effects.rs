//! Check only the effects of the original two proposal action lists against the retained route projection.

use super::{KeyedStateRowsV1, StateKeyV1, archive::Window};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, &'static str>;
const DEST: &str = "world.sccp_destination_words";
const CLIENTS: &str = "world.sccp_light_clients";
const PROFILES: &str = "world.sccp_light_client_profiles";
const REVISIONS: &str = "world.sccp_governance_revisions";
const ROUTES: &str = "world.sccp_routes";
// Read only authenticated projections. These historical facts are not an admission or replay rule.
use iroha_data_model::{
    bridge::SccpNetworkV1,
    governance::types::{ProposalContentId, ProposalKind},
    sccp::{
        escrow::sccp_xor_route_escrow_account_id_v1,
        governance::{SccpGovernanceActionV1::*, SccpGovernanceStaticError},
        light_client::{SccpLcInitExpectationV1, SccpLcProfileActivationV1, SccpLightClientV1},
        registry::{SccpRouteActivationV1, SccpRouteRevisionV1, SccpRouteV1},
    },
};
use norito::codec::{decode_adaptive, encode_adaptive};

fn lookup<'a>(proof: &'a KeyedStateRowsV1, table: &str, key: Vec<u8>) -> Result<&'a [u8]> {
    let pos = StateKeyV1 {
        table: table.into(),
        key,
    };
    let index = proof
        .rows
        .binary_search_by(|row| row.position.cmp(&pos))
        .map_err(|_| "key not selected")?;
    proof.rows[index].value.as_deref().ok_or("key not present")
}
pub fn verify(
    windows: &BTreeMap<u64, Window>,
    proof: &KeyedStateRowsV1,
    destination: &KeyedStateRowsV1,
) -> Result<()> {
    let first: ProposalKind =
        decode_adaptive(&windows[&18071].proposal).map_err(|_| "first proposal")?;
    let second: ProposalKind =
        decode_adaptive(&windows[&21669].proposal).map_err(|_| "second proposal")?;
    if ProposalContentId::derive_checked_v1(&first)
        .map_err(|_| "first content")?
        .to_hex()
        != hex::encode(
            first
                .checked_fingerprint_v1()
                .map_err(|_| "first fingerprint")?,
        )
        || ProposalContentId::derive_checked_v1(&second)
            .map_err(|_| "second content")?
            .to_hex()
            != hex::encode(
                second
                    .checked_fingerprint_v1()
                    .map_err(|_| "second fingerprint")?,
            )
    {
        return Err("unexpected proposal content");
    }
    let ProposalKind::SccpRouteGovernance(a) = &first else {
        return Err("first proposal");
    };
    let ProposalKind::SccpRouteGovernance(b) = &second else {
        return Err("second proposal");
    };
    let (p, q) = (&a.proposal, &b.proposal);
    let network = SccpNetworkV1::TonTestnet;
    if p.network_id != q.network_id || p.subjects() != q.subjects() || p.subjects().len() != 2 {
        return Err("subject coverage");
    }
    for (i, s) in p.subjects().iter().enumerate() {
        let mut before = 0_u64;
        for proposal in [p, q] {
            if proposal.base_revisions.len() != 2
                || &proposal.base_revisions[i].subject != s
                || proposal.base_revisions[i].revision != before
            {
                return Err("revision base");
            }
            before = before.checked_add(1).ok_or("revision overflow")?;
        }
        if lookup(proof, REVISIONS, encode_adaptive(s))? != encode_adaptive(&before) {
            return Err("revision counter");
        }
    }
    // Closed negative compatibility check: the current protocol prohibits activation of v1.
    if !matches!(
        p.validate_static(&p.network_id),
        Err(
            SccpGovernanceStaticError::GenesisLightClientProfileVersion {
                action: 0,
                version: 1
            }
        )
    ) {
        return Err("unexpected current V1 behavior");
    }
    q.validate_static(&p.network_id)
        .map_err(|_| "second static validation")?;
    let [
        ActivateLightClientProfile(v1),
        ActivateLightClientProfile(v2),
        RegisterRoute(reg),
    ] = p.actions.as_slice()
    else {
        return Err("first action order");
    };
    let [InitializeLightClient(init), ActivateRevision(activate)] = q.actions.as_slice() else {
        return Err("second action order");
    };
    for (version, update) in [(1_u32, v1), (2_u32, v2)] {
        if update.network != network || update.version != version || update.profile_hash == [0; 32]
        {
            return Err("profile order");
        }
        let profile = SccpLcProfileActivationV1 {
            profile_hash: update.profile_hash,
            activation_height: 18071 + 1,
            proposal_id: first.fingerprint(),
        };
        if lookup(proof, PROFILES, encode_adaptive(&(network, version)))?
            != encode_adaptive(&profile)
        {
            return Err("historical profile");
        }
    }
    if reg.network != network
        || reg.revision != 1
        || !reg.deployment.fits_network(network)
        || reg.initial_committee.validate_shape().is_err()
        || reg.max_wrapped_supply == 0
        || reg.max_wrapped_supply >= 1_u128 << 96
        || activate.network != network
        || activate.revision != reg.revision
    {
        return Err("route action preimages");
    }
    let escrow =
        sccp_xor_route_escrow_account_id_v1(&p.network_id, network).ok_or("missing escrow")?;
    let route = SccpRouteV1::empty(network, escrow).ok_or("no route")?;
    let mut expected = SccpRouteRevisionV1::staged(
        reg.revision,
        reg.deployment,
        reg.initial_committee,
        reg.max_wrapped_supply,
        18071,
    );
    if !expected
        .activation
        .can_transition_to(SccpRouteActivationV1::Bidirectional)
    {
        return Err("invalid activation");
    }
    expected.activation = SccpRouteActivationV1::Bidirectional;
    expected.ever_activated = true;
    let data = lookup(proof, ROUTES, encode_adaptive(&network))?;
    let observed: SccpRouteV1 = decode_adaptive(data).map_err(|_| "route")?;
    if encode_adaptive(&observed) != data
        || observed.network != network
        || observed.route_id != route.route_id
        || observed.escrow != route.escrow
        || observed.stranded != route.stranded
        || observed.revisions.len() != 1
    {
        return Err("route metadata");
    }
    let revision = observed.revisions.get(&reg.revision).ok_or("no revision")?;
    // Outbound activity occurs later, and does not belong to these two governance actions.
    let mut at_activation = *revision;
    at_activation.next_outbound_nonce = 0;
    if expected != at_activation {
        return Err("route revision fields");
    }
    let client_data = lookup(proof, CLIENTS, encode_adaptive(&network))?;
    let client: SccpLightClientV1 = decode_adaptive(client_data).map_err(|_| "light client")?;
    if encode_adaptive(&client) != client_data
        || init.network != network
        || init.expected != SccpLcInitExpectationV1::Absent
        || init.params.validate().is_err()
        || client.params != init.params
        || client.is_frozen()
    {
        return Err("client parameters");
    }
    let key = StateKeyV1 {
        table: DEST.into(),
        key: encode_adaptive(&expected.destination_word),
    };
    if key.key.len() != 64
        || proof.rows[1].position.key != expected.destination_word
        || proof.rows[1].value.is_some()
    {
        return Err("destination framing");
    }
    if proof.rows[1].position.table != DEST
        || destination.rows[0].position != key
        || destination.rows[0].value.as_ref() != Some(&encode_adaptive(&(network, reg.revision)))
    {
        return Err("destination does not bind the registered route");
    }
    Ok(())
}
