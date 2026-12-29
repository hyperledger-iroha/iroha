//! Translate only the embedded account fields in the authenticated SCCP
//! stores. Retain each key, payload, leaf, deadline and historical version.
//! This importer does not make the old transfer eligible for payment.

use super::TAIRA_DISCRIMINANT;
use iroha_adoption_import::{
    PredecessorDerivation, predecessor::predecessor_id_bytes, retired_literal,
};
use iroha_data_model::{
    account::{
        AccountClass, AccountController, AccountId, address::ChainDiscriminantGuard,
        protocol_domains,
    },
    bridge::SccpNetworkV1,
    sccp::{
        escrow::SCCP_XOR_ASSET_ID_TEXT,
        generation::{
            SccpCommitteeGenerationV1, SccpGenerationCauseV1, SccpGenerationEndV1,
            SccpGenerationMemberV1,
        },
        outbound::{SccpOutboundMessageRecordV1, SccpOutboundStatusV1},
        registry::{SccpRouteRevisionV1, SccpRouteV1, route_id_for},
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::topology::LaneId;
use iroha_sccp::v1::{hashes, payload::SccpTransferPayloadRefV1};
use norito::{
    codec::{Decode, DecodeAll, Encode, encode_adaptive_into, verify_exact_payload},
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use std::{collections::BTreeMap, ops::Range};

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
const ROUTES: &str = "sccp_routes";
const OUTBOX: &str = "sccp_outbound_messages";
const GENERATIONS: &str = "sccp_committee_generations";
/// Any account can start a transfer over a bridge for the fee alone, and its row stays. So only the
/// limit of the complete State stands here.
const STORE_LIMIT: usize = iroha_adoption_import::OLD_SNAPSHOT_LIMIT;

// The predecessor's bare AccountId encoded exactly its AccountController.
// RetiredRoute matches the independent historical Parliament effects reader.
// These are unframed snapshot values. A nominal type alias is not a codec.
#[derive(Encode, Decode)]
struct RetiredRoute {
    network: SccpNetworkV1,
    route_id: String,
    escrow: AccountController,
    stranded: u128,
    revisions: BTreeMap<u32, SccpRouteRevisionV1>,
}

#[derive(Encode, Decode)]
struct RetiredOutbound {
    network: SccpNetworkV1,
    revision: u32,
    nonce: u64,
    height: u64,
    commitment_index: u32,
    deadline_ms: u64,
    sender: AccountController,
    amount: u128,
    payload: Vec<u8>,
    leaf: [u8; 32],
    status: SccpOutboundStatusV1,
}

#[derive(Encode, Decode)]
struct RetiredMember {
    lane_id: LaneId,
    validator: AccountController,
    activation_height: u64,
}

#[derive(Encode, Decode)]
struct RetiredGeneration {
    generation: u64,
    committee_root: [u8; 32],
    keys: Vec<[u8; 48]>,
    members: Vec<Option<RetiredMember>>,
    cause: SccpGenerationCauseV1,
    start_height: u64,
    start_timestamp_ms: u64,
    start_lc: u64,
    validity_ms: u64,
    deadline_ms: u64,
    grace_ms: u64,
    progress_cap_ms: u64,
    liable_until_lc: u64,
    dest_cleared_lc: Option<u64>,
    end: Option<SccpGenerationEndV1>,
}

// Match state::snapshot_storage, which stores an ordered vector of binary
// key/value pairs. Undo uses a nullable blob rather than the mv wrapper.
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Blob {
    encoded_hex: String,
}

impl Blob {
    fn read<T: DecodeAll>(&self) -> Checked<T> {
        let bytes = hex::decode(&self.encoded_hex).map_err(|_| 600u32)?;
        if hex::encode(&bytes) != self.encoded_hex {
            return Err(601);
        }
        let value = T::decode_all(&mut bytes.as_slice()).map_err(|_| 602u32)?;
        verify_exact_payload(&value, &bytes).map_err(|_| 603u32)?;
        Ok(value)
    }
    fn write<T: DecodeAll + Eq>(value: &T) -> Checked<Self> {
        let mut bytes = Vec::new();
        encode_adaptive_into(value, &mut bytes).map_err(|_| 604u32)?;
        let blob = Self {
            encoded_hex: hex::encode(bytes),
        };
        if &blob.read::<T>()? != value {
            return Err(605);
        }
        Ok(blob)
    }
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Entry {
    key: Blob,
    #[norito(required)]
    value: Option<Blob>,
}
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Storage {
    revert: Vec<Entry>,
    blocks: Vec<Entry>,
}

struct Converted<K, V> {
    text: String,
    blocks: BTreeMap<K, V>,
    revert: BTreeMap<K, Option<V>>,
}
impl<K: Ord, V> Converted<K, V> {
    fn get(&self, key: &K, before: bool) -> Option<&V> {
        if before && let Some(prior) = self.revert.get(key) {
            return prior.as_ref();
        }
        self.blocks.get(key)
    }
}

fn table<K: DecodeAll + Ord, S: DecodeAll, V: DecodeAll + Eq>(
    raw: &str,
    mut migrate: impl FnMut(&K, S) -> Checked<V>,
) -> Checked<Converted<K, V>> {
    if raw.len() > STORE_LIMIT {
        return Err(606);
    }
    let mut store: Storage = json::from_str(raw).map_err(|_| 607u32)?;
    let encode = |s: &Storage| json::to_json_bounded(s, STORE_LIMIT).map_err(|_| 608u32);
    if encode(&store)? != raw {
        return Err(609);
    }
    let mut blocks = BTreeMap::<K, V>::new();
    let mut revert = BTreeMap::<K, Option<V>>::new();
    for entry in &mut store.blocks {
        let key = entry.key.read()?;
        if blocks.last_key_value().is_some_and(|(k, _)| k >= &key) {
            return Err(610);
        }
        let blob = entry.value.as_mut().ok_or(611u32)?;
        let value = migrate(&key, blob.read()?)?;
        *blob = Blob::write(&value)?;
        blocks.insert(key, value);
    }
    for entry in &mut store.revert {
        let key = entry.key.read()?;
        if revert.last_key_value().is_some_and(|(k, _)| k >= &key) {
            return Err(612);
        }
        let value = if let Some(blob) = entry.value.as_mut() {
            let value = migrate(&key, blob.read()?)?;
            *blob = Blob::write(&value)?;
            Some(value)
        } else {
            None
        };
        revert.insert(key, value);
    }
    Ok(Converted {
        text: encode(&store)?,
        blocks,
        revert,
    })
}

fn literal(c: &AccountController) -> Checked<Vec<u8>> {
    predecessor_id_bytes(c).map_err(|_| 613)
}
fn controller(ids: &Addresses, c: &AccountController) -> Checked<AccountId> {
    let old = retired_literal(&literal(c)?, TAIRA_DISCRIMINANT).map_err(|_| 614u32)?;
    let target = ids.get(&old).ok_or(615u32)?;
    let account = AccountId::parse_encoded(target).map_err(|_| 616u32)?;
    if account.to_string() != *target || !account.is_bound_to(c) {
        return Err(617);
    }
    Ok(account)
}

/// The new ID of the account that sent a transfer.
///
/// The message binds the old ID, so the sender may have another key since, or it may be gone.
/// The new release pays a refund to this ID, and registers it again if it is absent.
fn sender(ids: &Addresses, c: &AccountController) -> Checked<AccountId> {
    let old = retired_literal(&literal(c)?, TAIRA_DISCRIMINANT).map_err(|_| 614u32)?;
    if let Some(listed) = ids.get(&old) {
        // A protocol account has no key, so its ID does not follow from the controller.
        let listed = AccountId::parse_encoded(listed).map_err(|_| 616u32)?;
        if listed.class() == AccountClass::Protocol {
            return Err(617);
        }
    }
    c.account_id().map_err(|_| 616)
}

// Even unactivated routes have escrow coordinates. They need not have a
// balance or registration, so authenticate both IDs by derivation first.
fn escrow(ids: &Addresses, network: SccpNetworkV1) -> Checked<(Vec<u8>, AccountId)> {
    let route = route_id_for(network).ok_or(618u32)?;
    let domain = protocol_domains::SCCP_ROUTE_ESCROW;
    let fields: [&[u8]; 3] = [
        &TAIRA_NETWORK_ID_V1,
        route.as_bytes(),
        SCCP_XOR_ASSET_ID_TEXT.as_bytes(),
    ];
    let old = PredecessorDerivation::NonSigningKey(fields.iter().map(|s| s.to_vec()).collect())
        .retired_id(domain);
    let new = AccountId::protocol(domain, &fields);
    let label = retired_literal(&old, TAIRA_DISCRIMINANT).map_err(|_| 619u32)?;
    if ids
        .get(&label)
        .is_some_and(|mapped| mapped != &new.to_string())
    {
        return Err(620);
    }
    Ok((old, new))
}

fn route(ids: &Addresses, key: &SccpNetworkV1, row: RetiredRoute) -> Checked<SccpRouteV1> {
    let (old, escrow) = escrow(ids, *key)?;
    if row.network != *key
        || route_id_for(*key) != Some(&row.route_id)
        || literal(&row.escrow)? != old
        || row.revisions.iter().any(|(k, v)| *k != v.revision)
    {
        return Err(621);
    }
    Ok(SccpRouteV1 {
        network: row.network,
        route_id: row.route_id,
        escrow,
        stranded: row.stranded,
        revisions: row.revisions,
    })
}

fn generation(
    ids: &Addresses,
    key: &u64,
    row: RetiredGeneration,
) -> Checked<SccpCommitteeGenerationV1> {
    if row.generation != *key {
        return Err(622);
    }
    let members = row
        .members
        .into_iter()
        .map(|slot| {
            slot.map(|m| {
                Ok(SccpGenerationMemberV1 {
                    lane_id: m.lane_id,
                    validator: controller(ids, &m.validator)?,
                    activation_height: m.activation_height,
                })
            })
            .transpose()
        })
        .collect::<Checked<Vec<_>>>()?;
    let result = SccpCommitteeGenerationV1 {
        generation: row.generation,
        committee_root: row.committee_root,
        keys: row.keys,
        members,
        cause: row.cause,
        start_height: row.start_height,
        start_timestamp_ms: row.start_timestamp_ms,
        start_lc: row.start_lc,
        validity_ms: row.validity_ms,
        deadline_ms: row.deadline_ms,
        grace_ms: row.grace_ms,
        progress_cap_ms: row.progress_cap_ms,
        liable_until_lc: row.liable_until_lc,
        dest_cleared_lc: row.dest_cleared_lc,
        end: row.end,
    };
    if !result.is_well_formed() {
        return Err(623);
    }
    Ok(result)
}

fn outbound(
    ids: &Addresses,
    key: &[u8; 32],
    row: RetiredOutbound,
) -> Checked<SccpOutboundMessageRecordV1> {
    let payload = SccpTransferPayloadRefV1::decode(&row.payload).map_err(|_| 624u32)?;
    let lane = payload
        .lane_bytes(&TAIRA_NETWORK_ID_V1)
        .map_err(|_| 625u32)?;
    let source = literal(&row.sender)?;
    let revision = row.revision;
    if !payload.is_outbound()
        || payload.target() != Some(row.network)
        || payload.nonce != row.nonce
        || payload.route_revision != revision
        || payload.amount != row.amount
        || payload.deadline_ms != row.deadline_ms
        || payload.sender.bytes != source
        || hashes::message_id(&lane, &hashes::payload_hash(&row.payload)) != *key
    {
        return Err(626);
    }
    let (old, escrow) = escrow(ids, row.network)?;
    let sender = if source == old {
        escrow
    } else {
        self::sender(ids, &row.sender)?
    };
    Ok(SccpOutboundMessageRecordV1 {
        network: row.network,
        revision: row.revision,
        nonce: row.nonce,
        height: row.height,
        commitment_index: row.commitment_index,
        deadline_ms: row.deadline_ms,
        sender,
        amount: row.amount,
        payload: row.payload,
        leaf: row.leaf,
        status: row.status,
    })
}

fn check_leaves(
    routes: &Converted<SccpNetworkV1, SccpRouteV1>,
    outbox: &Converted<[u8; 32], SccpOutboundMessageRecordV1>,
) -> Checked<()> {
    for (id, now) in &outbox.blocks {
        for before in [false, true] {
            let Some(row) = outbox.get(id, before) else {
                continue;
            };
            let revision = routes
                .get(&row.network, before)
                .and_then(|r| r.revisions.get(&row.revision))
                .ok_or(627u32)?;
            if row.leaf != hashes::transfer_leaf(id, &revision.destination_word)
                || !revision.ever_activated
                || row.height < revision.registered_at_height
                || row.nonce >= revision.next_outbound_nonce
                || row.payload != now.payload
                || row.leaf != now.leaf
                || row.height != now.height
                || row.commitment_index != now.commitment_index
            {
                return Err(628);
            }
        }
    }
    // Permanent outbound records cannot disappear across a retained cut.
    if outbox
        .revert
        .iter()
        .any(|(k, v)| v.is_some() && !outbox.blocks.contains_key(k))
    {
        return Err(629);
    }
    Ok(())
}

// Capture byte spans only. Re-serializing other SCCP fields could alter a
// signed extension, a light-client record or its original numeric spelling.
fn spans(input: &str) -> Checked<BTreeMap<&str, Range<usize>>> {
    let mut parser = json::Parser::new(input);
    let mut map = json::MapVisitor::new(&mut parser).map_err(|_| 630u32)?;
    if map.total_entries() > 128 {
        return Err(631);
    }
    let mut entries = BTreeMap::new();
    while let Some(name) = map.next_key().map_err(|_| 632u32)? {
        let json::KeyRef::Borrowed(name) = name else {
            return Err(633);
        };
        let range = map
            .parse_value_with_parser(|p| {
                p.skip_ws();
                let start = p.position();
                p.skip_value_lexical()?;
                Ok(start..p.position())
            })
            .map_err(|_| 634u32)?;
        if entries.insert(name, range).is_some() {
            return Err(635);
        }
    }
    map.finish().map_err(|_| 636u32)?;
    parser.skip_ws();
    if parser.position() != input.len() {
        return Err(637);
    }
    Ok(entries)
}

/// Recover the two independently ordered counters on both cuts. The source
/// actions consumed revisions zero and one. An absent key must never be
/// interpreted as the initial revision during adoption.
pub(super) fn historical_revisions(raw: &str) -> Checked<[u64; 4]> {
    use iroha_data_model::sccp::governance::SccpGovernanceSubjectV1 as Subject;
    let fields = spans(raw)?;
    let span = fields.get("sccp_governance_revisions").ok_or(641u32)?;
    let source = &raw[span.clone()];
    let revisions = table::<Subject, u64, u64>(source, |_, v| Ok(v))?;
    if revisions.text != source {
        return Err(642);
    }
    let route = Subject::Route(SccpNetworkV1::TonTestnet);
    let client = Subject::LightClient(SccpNetworkV1::TonTestnet);
    let at = |key: &Subject, before| revisions.get(key, before).copied().ok_or(643u32);
    Ok([
        at(&route, true)?,
        at(&route, false)?,
        at(&client, true)?,
        at(&client, false)?,
    ])
}

/// Project the closed TON registration into the disposable custody view.
/// Parliament at 18,071 recorded V1 and V2 with the same effective height.
/// V1 is now implicit in the genesis catalog, which the current activation
/// store cannot represent as a post-genesis change. Retain the signed source
/// separately. Never turn this representation change into a new activation.
pub(super) fn project_profiles(raw: &str) -> Checked<String> {
    use iroha_data_model::sccp::light_client::SccpLcProfileActivationV1;
    use iroha_sccp::light_client::profile::{COMPILED_CATALOG, TON_TESTNET};
    const TON: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
    const PROPOSAL: &str = "1aa11c0a5a55fb03845e3c64f5eae3f2cbc31ec85e7699d6afa03a60cc96e9d4";
    const V2: &str = "d21c1806c417edcaaada6bc7f583af2853ea2ddf3bb8531c7c42f52932ca5795";
    if historical_revisions(raw)? != [2; 4] {
        return Err(644);
    }
    let fields = spans(raw)?;
    let span = fields.get("sccp_light_client_profiles").ok_or(645u32)?;
    let original = &raw[span.clone()];
    let profiles =
        table::<(SccpNetworkV1, u32), SccpLcProfileActivationV1, _>(original, |_, v| Ok(v))?;
    if profiles.text != original || profiles.blocks.len() != 2 || !profiles.revert.is_empty() {
        return Err(646);
    }
    for version in [1, 2] {
        let row = profiles.blocks.get(&(TON, version)).ok_or(647u32)?;
        if row.activation_height != 18_072
            || hex::encode(row.proposal_id) != PROPOSAL
            || COMPILED_CATALOG.profile_hash(TON, version) != Some(row.profile_hash)
            || (version == 1 && row.profile_hash != TON_TESTNET.profile_hash())
            || (version == 2 && hex::encode(row.profile_hash) != V2)
        {
            return Err(648);
        }
    }
    // Require canonical keys and prove that reinserting the exact V1 entry
    // alongside the unchanged V2 recovers every original byte.
    let mut image: Storage = json::from_str(original).map_err(|_| 649u32)?;
    for (entry, version) in image.blocks.iter().zip([1u32, 2]) {
        if entry.key.encoded_hex != Blob::write(&(TON, version))?.encoded_hex {
            return Err(650);
        }
    }
    let genesis = image.blocks.remove(0);
    let projected = json::to_json_bounded(&image, STORE_LIMIT).map_err(|_| 651u32)?;
    let mut roundtrip: Storage = json::from_str(&projected).map_err(|_| 652u32)?;
    roundtrip.blocks.insert(0, genesis);
    if json::to_json_bounded(&roundtrip, STORE_LIMIT).map_err(|_| 651u32)? != original {
        return Err(653);
    }
    let mut output = raw.to_owned();
    output.replace_range(span.clone(), &projected);
    Ok(output)
}

// Commissioning reopens the signed source with its own account derivation.
// The candidate, including its status and undo image, must equal the full
// converted source. The transition block cannot also settle or void a claim.
// No pending burn can be reinterpreted with a new recipient codec.
pub(super) fn verify_transfers(original: &str, projected: &str) -> Checked<()> {
    use iroha_data_model::sccp::inbound::SccpInboundRecordV1;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let old = spans(original)?;
    let new = spans(projected)?;
    let source = |name: &str| old.get(name).map(|r| &original[r.clone()]).ok_or(654u32);
    let target = |name: &str| new.get(name).map(|r| &projected[r.clone()]).ok_or(654u32);
    let expected = table::<[u8; 32], RetiredOutbound, _>(source(OUTBOX)?, |id, row| {
        let key = row.sender.single_signatory().ok_or(655u32)?;
        let owner = AccountId::new(key.clone());
        let old =
            retired_literal(&literal(&row.sender)?, TAIRA_DISCRIMINANT).map_err(|_| 655u32)?;
        let ids = BTreeMap::from([(old, owner.to_string())]);
        let mapped = outbound(&ids, id, row)?;
        if mapped.sender != owner
            || mapped.network != SccpNetworkV1::TonTestnet
            || (
                mapped.height,
                mapped.commitment_index,
                mapped.revision,
                mapped.nonce,
            ) != (21_679, 0, 1, 0)
        {
            return Err(655);
        }
        Ok(mapped)
    })?;
    if expected.blocks.len() != 1 || !expected.revert.is_empty() || expected.text != target(OUTBOX)?
    {
        return Err(656);
    }
    for name in [
        "sccp_outbound_by_nonce",
        "sccp_block_leaves",
        "sccp_inbound_messages",
    ] {
        if source(name)? != target(name)? {
            return Err(657);
        }
    }
    let burns = source("sccp_inbound_messages")?;
    let history = table::<[u8; 32], SccpInboundRecordV1, _>(burns, |_, row| {
        if row.status.is_pending() {
            return Err(658);
        }
        Ok(row)
    })?;
    if history.text != burns || !history.revert.is_empty() {
        return Err(659);
    }
    Ok(())
}

/// Convert precisely the three stores containing direct historical account
/// references. The caller authenticates the donor and performs cold restore.
pub(super) fn convert(raw: &str, addresses: &BTreeMap<String, String>) -> Checked<String> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let fields = spans(raw)?;
    let field = |name: &str| fields.get(name).cloned().ok_or(638u32);
    let registry = field(ROUTES)?;
    let history = field(GENERATIONS)?;
    let messages = field(OUTBOX)?;
    let routes = table(&raw[registry.clone()], |key, row| {
        route(addresses, key, row)
    })?;
    let generations = table(&raw[history.clone()], |key, row| {
        generation(addresses, key, row)
    })?;
    let outbound = table(&raw[messages.clone()], |key, row| {
        outbound(addresses, key, row)
    })?;
    check_leaves(&routes, &outbound)?;
    let mut edits = [
        (registry, routes.text),
        (history, generations.text),
        (messages, outbound.text),
    ];
    edits.sort_unstable_by_key(|(span, _)| span.start);
    let mut out = String::new();
    let size = edits
        .iter()
        .try_fold(raw.len(), |n, (r, s)| {
            n.checked_sub(r.len())?.checked_add(s.len())
        })
        .ok_or(639u32)?;
    out.try_reserve_exact(size).map_err(|_| 640u32)?;
    let mut at = 0;
    for (range, text) in edits {
        out.push_str(&raw[at..range.start]);
        out.push_str(&text);
        at = range.end;
    }
    out.push_str(&raw[at..]);
    Ok(out)
}

#[cfg(test)]
#[path = "sccp/tests.rs"]
mod tests;
