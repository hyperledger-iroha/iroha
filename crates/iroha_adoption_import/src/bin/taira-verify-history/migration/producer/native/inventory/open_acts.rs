//! Rows that ordinary accounts leave behind, for tests: one of every kind.
//!
//! [`opened`] works on the text of any old State, and on that of its converted State. The rows
//! come from the types of this release, which have the members of the old ones. The old State
//! gets the old address in the place of every new ID, and it also gets the rows that must stay in
//! the archive. No rule of the old release is checked, and nothing is signed.

use super::{
    fixture::old,
    network_accounts::OldAccount,
    old_stakes::OldAsset,
    stake_acts::{joined, moved, object},
    work_acts::worked,
    *,
};
use iroha_adoption_import::{
    PredecessorDerivation, decode_retired_literal, rekey_controller_id, retired_controller,
    retired_literal,
};
use iroha_crypto::{
    Algorithm, Hash, HashOf, KeyPair, blake3_256,
    ram_lfe::{PolicyCommitment, RamLfeBackend, RamLfeVerificationMode},
};
use iroha_data_model::{
    NetworkId, Registrable,
    account::{
        AccountController, AccountDetails, OpaqueAccountId, ProtocolDomain, protocol_domains,
    },
    asset::{AssetBalanceScope, AssetDefinitionId},
    bond::{
        BondCashflowKind, BondCashflowState, BondCashflowStatus, BondCashflowTerms, BondDayCount,
        BondEntitlement, BondEntitlementId, BondIdentifiers, BondLifecycle, BondRecord,
        BondRecordingCursor, BondRecordingPhase, BondState, BondTerms,
    },
    domain::Domain,
    escrow::{
        AssetEscrowKind, AssetEscrowRecord, AssetEscrowResolution, AssetEscrowStatus,
        ConditionalEscrowAttestation, ConditionalEscrowCondition, ConditionalEscrowConditionState,
        ConditionalEscrowOracleCondition, ConditionalEscrowPredicate, ConditionalEscrowValue,
        EscrowId,
    },
    identifier::{
        IdentifierClaimRecord, IdentifierNormalization, IdentifierPolicy, IdentifierPolicyId,
    },
    isi::{
        AtomicSettlementDetails, ResolvedSettlementMovement, ResolvedSettlementMovements,
        SettlementDetails, SettlementReceipt,
    },
    kaigi::KaigiRelayAllowlist,
    ministry::{
        AGENDA_PROPOSAL_VERSION_V1, AgendaProposalAction, AgendaProposalRecordV1,
        AgendaProposalSubmitter, AgendaProposalSummary, AgendaProposalV1,
    },
    musubi::MusubiPinOutboxHighWaterV1,
    nexus::UniversalAccountId,
    nft::{NftData, NftId},
    nft_market::NftCustodyPurposeV1,
    ram_lfe::RamLfeProgramPolicy,
    repo::{RepoAgreement, RepoCashLeg, RepoCollateralLeg, RepoGovernance},
    rwa::{RwaControlPolicy, RwaData, RwaId},
    sccp::escrow::sccp_taira_xor_asset_definition_id,
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::{domain::DomainId, metadata::Metadata};
use iroha_primitives::numeric::NumericSpec;
use ivm_abi::{
    pointer_abi::{PointerType, encode_tlv},
    state_value::{StateValueAtomV1, StateValueRecordV1},
};
use norito::{
    codec::Encode as _,
    json::{JsonKeyCodec, JsonSerialize, Value},
};
use std::num::NonZeroU32;

const STORAGE: &str = "smart_contract_state";
/// What the escrow holds. The first account pays it.
const HELD: u32 = 5;

/// The accounts in the rows. The third one is not registered. The last five have no key.
#[derive(Clone, Copy)]
enum Who {
    Alice,
    Bob,
    Carol,
    Escrow,
    Vault,
    Lease,
    Game,
    Item,
}

struct Accounts {
    /// The old address and the new ID of each account.
    forms: [(String, AccountId); 8],
}

impl Accounts {
    fn new([alice, bob]: [&str; 2]) -> Self {
        let user = |old: &str| {
            let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).unwrap();
            let id = AccountId::from_id_bytes(rekey_controller_id(&retired).unwrap());
            (old.to_owned(), id)
        };
        let keyless = |domain: ProtocolDomain, fields: &[&[u8]]| {
            let owned = fields.iter().map(|field| field.to_vec()).collect();
            let retired = PredecessorDerivation::NonSigningKey(owned).retired_id(domain);
            let old = retired_literal(&retired, TAIRA_DISCRIMINANT).unwrap();
            (old, AccountId::protocol(domain, fields))
        };
        let coin = sccp_taira_xor_asset_definition_id().to_string();
        let network = TAIRA_NETWORK_ID_V1.as_slice();
        let placed = |domain, id: &[u8]| keyless(domain, &[network, id, coin.as_bytes()]);
        let [escrow, game] = ["escrow", "game"].map(|name| <[u8; 32]>::from(Hash::new(name)));
        let (purpose, nft) = (NftCustodyPurposeV1::GameWager.encode(), car().encode());
        Self {
            forms: [
                user(alice),
                user(bob),
                user(&old(8)),
                placed(protocol_domains::ESCROW_CUSTODY, &escrow),
                keyless(
                    protocol_domains::BOND_VAULT,
                    &[bond_id().aid_bytes().as_slice()],
                ),
                placed(protocol_domains::VPN_LEASE_CUSTODY, &[7; 32]),
                placed(protocol_domains::GAME_CUSTODY, &game),
                keyless(
                    protocol_domains::NFT_CUSTODY,
                    &[network, &game, &purpose, &nft],
                ),
            ],
        }
    }

    fn id(&self, who: Who) -> AccountId {
        self.forms[who as usize].1.clone()
    }

    fn old(&self, who: Who) -> &str {
        &self.forms[who as usize].0
    }

    /// The text with the old address in every place of a new ID.
    fn original(&self, text: &str) -> String {
        self.forms.iter().fold(text.to_owned(), |text, (old, id)| {
            text.replace(&id.to_string(), old)
        })
    }
}

/// A row with the new IDs. An archived row stands only in the old State.
struct Row {
    table: &'static str,
    key: String,
    row: Value,
    archived: bool,
}

fn encode<T: JsonSerialize>(value: &T) -> Value {
    json::to_value(value).unwrap()
}

fn raw(text: &str) -> Value {
    json::from_str(text).unwrap()
}

/// A key as this release writes it.
pub(super) fn written(key: &impl JsonKeyCodec) -> String {
    let mut quoted = String::new();
    key.encode_json_key(&mut quoted);
    json::from_str(&quoted).unwrap()
}

/// The text of a hash or of another value that is one string.
fn plain<T: JsonSerialize>(value: &T) -> String {
    encode(value).as_str().unwrap().to_owned()
}

fn bond_id() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(place(), "bond".parse().unwrap())
}

fn place() -> DomainId {
    DomainId::try_new("open", "universal").unwrap()
}

fn car() -> NftId {
    "car$open.universal".parse().unwrap()
}

/// Free words. They hold an old address, and the conversion must not touch it.
fn note(words: &str) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert("note".parse().unwrap(), words);
    metadata
}

fn escrow(all: &Accounts) -> (String, Value) {
    let id = EscrowId::new(Hash::new("escrow"));
    let words = ConditionalEscrowValue::Text(all.old(Who::Alice).to_owned());
    let record = AssetEscrowRecord {
        id,
        seller: all.id(Who::Alice),
        buyer: Some(all.id(Who::Bob)),
        asset_definition: sccp_taira_xor_asset_definition_id(),
        amount: HELD.into(),
        custody: all.id(Who::Escrow),
        status: AssetEscrowStatus::Open,
        kind: AssetEscrowKind::Conditional,
        remaining_amount: HELD.into(),
        release_authority: Some(all.id(Who::Carol)),
        expires_at_ms: Some(9),
        evidence_hashes: vec![Hash::new("evidence")],
        conditions: vec![ConditionalEscrowConditionState {
            condition: ConditionalEscrowCondition::Oracle(ConditionalEscrowOracleCondition {
                id: "delivered".parse().unwrap(),
                attestor: all.id(Who::Carol),
                predicate: ConditionalEscrowPredicate::Equals(words.clone()),
                sequence: NonZeroU32::MIN,
            }),
            attestation: Some(ConditionalEscrowAttestation {
                attestor: all.id(Who::Carol),
                value: words,
                evidence_hash: None,
                committed_at_ms: 3,
            }),
            satisfied_at_ms: Some(3),
        }],
        created_at_ms: 1,
        accepted_at_ms: None,
        payment_sent_at_ms: None,
        disputed_at_ms: None,
        closed_at_ms: None,
        resolution: Some(AssetEscrowResolution {
            resolver: all.id(Who::Bob),
            buyer_amount: 0u32.into(),
            seller_amount: 0u32.into(),
            evidence_hashes: Vec::new(),
            resolved_at_ms: 4,
        }),
    };
    (plain(&id), encode(&record))
}

/// A bond with two payments. The list of holders of the first one stopped after a balance, so in
/// the converted State it starts again. The second one goes through the escrows.
fn bond(all: &Accounts, converted: bool) -> (String, Value) {
    let coin = sccp_taira_xor_asset_definition_id();
    let first = BondRecordingCursor {
        phase: BondRecordingPhase::Holders,
        after_asset: (!converted).then(|| AssetId::new(bond_id(), all.id(Who::Bob))),
        after_escrow: None,
    };
    let second = BondRecordingCursor {
        phase: BondRecordingPhase::Escrows,
        after_asset: None,
        after_escrow: Some(EscrowId::new(Hash::new("escrow"))),
    };
    let payment = |index: u16, mark: BondRecordingCursor, holders: u32| BondCashflowState {
        terms: BondCashflowTerms {
            index,
            kind: BondCashflowKind::Coupon,
            record_date_ms: 5,
            payment_date_ms: 6,
            amount_per_unit: 2u32.into(),
        },
        status: BondCashflowStatus::Recording,
        recording: Some(mark),
        holders,
        claimed_holders: 0,
        entitled_units: holders.into(),
        amount_due: (2 * holders).into(),
        funded: 0u32.into(),
        paid: 0u32.into(),
        recorded_at_ms: None,
        funded_at_ms: None,
        closed_at_ms: None,
        evidence_sha256: None,
    };
    let flows = vec![
        payment(0, first, u32::from(!converted)),
        payment(1, second, 1),
    ];
    let record = BondRecord {
        id: bond_id(),
        vault: all.id(Who::Vault),
        terms: BondTerms {
            issuer: all.id(Who::Alice),
            paying_agent: all.id(Who::Carol),
            payment_asset: coin,
            denomination: 50u32.into(),
            coupon_rate_bps: 650,
            coupon_frequency: 2,
            day_count: BondDayCount::Thirty360,
            issue_date_ms: 1,
            maturity_date_ms: 9,
            redemption_price_bps: 10_000,
            payment_grace_ms: 1,
            call: None,
            cashflows: flows.iter().map(|flow| flow.terms.clone()).collect(),
            identifiers: BondIdentifiers {
                isin: None,
                cfi: None,
                issuer_lei: None,
                bdt_version: all.old(Who::Bob).to_owned(),
                bdt_document_sha256: None,
            },
            terms_sha256: [9; 32],
        },
        state: BondState {
            lifecycle: BondLifecycle::Active,
            outstanding_units: 7u32.into(),
            redeemed_units: 0u32.into(),
            retired_units: 0u32.into(),
            transfers_frozen: false,
            cashflows: flows,
        },
    };
    (bond_id().to_string(), encode(&record))
}

fn entitlement(all: &Accounts, index: u16, holder: Who) -> (String, Value) {
    let id = BondEntitlementId {
        bond: bond_id(),
        index,
        holder: all.id(holder),
    };
    let key = json::to_json(&id).unwrap();
    let row = BondEntitlement {
        id,
        units: 1u32.into(),
        amount: 2u32.into(),
        claimed_at_ms: None,
    };
    (key, encode(&row))
}

fn item(all: &Accounts, owner: Who) -> (String, Value) {
    let row = NftData {
        content: note(all.old(Who::Alice)),
        owned_by: all.id(owner),
    };
    (car().to_string(), encode(&row))
}

fn lot(all: &Accounts) -> (String, Value) {
    let id = RwaId {
        domain: place(),
        hash: Hash::new("lot"),
    };
    let row = RwaData {
        quantity: 5u32.into(),
        spec: NumericSpec::integer(),
        primary_reference: all.old(Who::Bob).to_owned(),
        status: None,
        metadata: note(all.old(Who::Bob)),
        parents: Vec::new(),
        controls: RwaControlPolicy {
            controller_accounts: vec![all.id(Who::Bob), all.id(Who::Carol)],
            controller_roles: Vec::new(),
            freeze_enabled: true,
            hold_enabled: false,
            force_transfer_enabled: false,
            redeem_enabled: true,
        },
        owned_by: all.id(Who::Alice),
        is_frozen: false,
        held_quantity: 0u32.into(),
    };
    (id.to_string(), encode(&row))
}

fn agreement(all: &Accounts) -> (String, Value) {
    let (cash, collateral) = (sccp_taira_xor_asset_definition_id(), bond_id());
    let row = RepoAgreement::new(
        "daily".parse().unwrap(),
        all.id(Who::Alice),
        all.id(Who::Bob),
        RepoCashLeg {
            asset_definition_id: cash.clone(),
            quantity: 100u32.into(),
        },
        AssetId::new(cash, all.id(Who::Bob)),
        RepoCollateralLeg::new(collateral.clone(), 110u32),
        AssetId::new(collateral, all.id(Who::Carol)),
        250,
        9,
        1,
        RepoGovernance {
            haircut_bps: 100,
            margin_frequency_secs: 0,
            allow_early_repayment: true,
        },
        Some(all.id(Who::Carol)),
    );
    ("daily".to_owned(), encode(&row))
}

/// Three movements. This release reads them in one order only, and the old addresses had
/// another one.
fn receipt(all: &Accounts, converted: bool) -> (String, Value) {
    let coin = sccp_taira_xor_asset_definition_id();
    let mut movements: Vec<_> = [
        (Who::Alice, Who::Bob),
        (Who::Bob, Who::Carol),
        (Who::Carol, Who::Alice),
    ]
    .map(|(from, to)| ResolvedSettlementMovement {
        source: AssetId::new(coin.clone(), all.id(from)),
        destination: AssetId::new(coin.clone(), all.id(to)),
        quantity: 3u32.into(),
        metadata: Metadata::default(),
    })
    .into();
    movements.sort_by(|left, right| left.source.cmp(&right.source));
    let row = SettlementReceipt {
        authority: all.id(Who::Alice),
        metadata: note(all.old(Who::Carol)),
        block_height: 7,
        block_hash: HashOf::from_untyped_unchecked(Hash::new("block")),
        executed_at_ms: 8,
        details: SettlementDetails::Atomic(AtomicSettlementDetails {
            movements: ResolvedSettlementMovements::try_from(movements).unwrap(),
            intent_hash: Hash::new("intent"),
            escrow_ids: Vec::new(),
        }),
    };
    let mut row = encode(&row);
    if !converted {
        let list = ["details", "value", "movements"]
            .iter()
            .fold(&mut row, |row, name| {
                row.as_object_mut().unwrap().get_mut(*name).unwrap()
            });
        list.as_array_mut().unwrap().reverse();
    }
    (format!("trade${}", all.id(Who::Alice)), row)
}

fn proposal(all: &Accounts) -> (String, Value) {
    let row = AgendaProposalRecordV1 {
        proposal: AgendaProposalV1 {
            version: AGENDA_PROPOSAL_VERSION_V1,
            proposal_id: "AC-2026-001".into(),
            submitted_at_unix_ms: 1,
            language: "en".into(),
            action: AgendaProposalAction::AddToDenylist,
            summary: AgendaProposalSummary {
                title: "title".into(),
                motivation: format!("see {}", all.old(Who::Bob)),
                expected_impact: "impact".into(),
            },
            tags: vec![all.old(Who::Alice).to_owned()],
            targets: Vec::new(),
            evidence: Vec::new(),
            submitter: AgendaProposalSubmitter {
                name: "Citizen".into(),
                contact: all.old(Who::Alice).to_owned(),
                organization: None,
                pgp_fingerprint: None,
            },
            duplicates: Vec::new(),
        },
        authority: all.id(Who::Carol),
        submitted_tx_hash_hex: "00".repeat(32),
        submitted_height: 2,
    };
    ("AC-2026-001".to_owned(), encode(&row))
}

fn pin(all: &Accounts) -> (String, Value) {
    let network = HashOf::from_untyped_unchecked(Hash::prehashed(TAIRA_NETWORK_ID_V1));
    let row = MusubiPinOutboxHighWaterV1 {
        version: 1,
        network_id: NetworkId::from_genesis_hash(network),
        pin_authority: all.id(Who::Bob),
        session_id: [1; 32],
        revision: 2,
        inventory_digest: [3; 32],
        recorded_at_height: 4,
        transaction_hash: [5; 32],
    };
    (all.id(Who::Bob).to_string(), encode(&row))
}

fn program(all: &Accounts, name: &str, algorithm: Algorithm) -> (String, Value) {
    let resolver = KeyPair::from_seed(vec![9; 32], algorithm);
    let mut row = RamLfeProgramPolicy::new(
        name.parse().unwrap(),
        all.id(Who::Bob),
        RamLfeBackend::HkdfSha3_512PrfV1,
        RamLfeVerificationMode::Signed,
        PolicyCommitment {
            backend: RamLfeBackend::HkdfSha3_512PrfV1,
            policy_hash: Hash::new("policy"),
            public_parameters: Vec::new(),
        },
        resolver.public_key().clone(),
    );
    // Both programs were active. Only the attestation suite separates their outcomes.
    row.active = true;
    (name.to_owned(), encode(&row))
}

fn rule_of(kind: &str) -> IdentifierPolicyId {
    IdentifierPolicyId::new(kind.parse().unwrap(), "retail".parse().unwrap())
}

fn policy(all: &Accounts, kind: &str, program: &str) -> (String, Value) {
    let row = IdentifierPolicy {
        id: rule_of(kind),
        owner: all.id(Who::Carol),
        normalization: IdentifierNormalization::Exact,
        program_id: program.parse().unwrap(),
        phone_retail_attestor_public_key: None,
        active: true,
        note: Some(all.old(Who::Alice).to_owned()),
    };
    (format!("{kind}#retail"), encode(&row))
}

fn claim(all: &Accounts, kind: &str) -> (String, Value) {
    let hash = Hash::new(kind);
    let opaque_id = OpaqueAccountId::from_hash(hash);
    let row = IdentifierClaimRecord {
        policy_id: rule_of(kind),
        opaque_id,
        receipt_hash: hash,
        phone_retail_nullifier: None,
        uaid: UniversalAccountId::from_hash(hash),
        account_id: all.id(Who::Alice),
        verified_at_ms: 1,
        expires_at_ms: Some(120_001),
    };
    assert!(row.has_bounded_lease());
    (written(&opaque_id), encode(&row))
}

/// A domain with a list of allowed relays. The old one also has a call.
fn room(all: &Accounts, converted: bool) -> (String, Value) {
    let domain = Domain::new(place())
        .with_metadata(note(all.old(Who::Bob)))
        .build(&all.id(Who::Alice));
    let mut row = encode(&domain);
    let mut relays = encode(&KaigiRelayAllowlist {
        allowed_relays: [Who::Alice, Who::Carol]
            .map(|who| all.id(who))
            .into_iter()
            .collect(),
    });
    let members = row.as_object_mut().unwrap();
    let metadata = members.get_mut("metadata").unwrap();
    let metadata = metadata.as_object_mut().unwrap();
    if !converted {
        let call = format!(r#"{{"host":"{}"}}"#, all.old(Who::Bob));
        metadata.insert("kaigi__daily".to_owned(), raw(&call));
        let list = relays.as_object_mut().unwrap().get_mut("allowed_relays");
        list.unwrap().as_array_mut().unwrap().reverse();
    }
    metadata.insert("kaigi_relay_allowlist".to_owned(), relays);
    (place().to_string(), row)
}

/// The rows that this release does not take over, in their old form.
fn finished(all: &Accounts) -> Vec<(&'static str, (String, Value))> {
    let coin = sccp_taira_xor_asset_definition_id();
    let network = plain(&Hash::prehashed(TAIRA_NETWORK_ID_V1));
    let common = format!(r#""network_id":"{network}","asset_definition":"{coin}""#);
    let game = plain(&Hash::new("game"));
    let (alice, bob) = (all.old(Who::Alice), all.old(Who::Bob));
    let session = format!(
        r#"{{"custody":"{}",{common},"liability":"0","phase":{{"kind":"settled","value":null}},
        "participants":[{{"account":"{alice}"}}],"item_stakes":[{{"claimed":true}}],
        "payout_claims":[{{"remaining":"0"}}],"resources":[{{"released_at_height":9}}]}}"#,
        all.old(Who::Game)
    );
    let item = format!(
        r#"{{"custody":"{}",{common},"reservation_id":"{game}","original_owner":"{alice}",
        "nft_id":"{}","purpose":{{"kind":"game_wager","value":null}},"released_to":"{alice}"}}"#,
        all.old(Who::Item),
        car()
    );
    let lease = format!(
        r#"{{"custody_account_id":"{}",{common},"client_account_id":"{alice}",
        "operator_account_id":"{bob}","status":{{"status":"Settled","value":null}}}}"#,
        all.old(Who::Lease)
    );
    let upload = format!("{}|0|{}", all.old(Who::Carol), "ab".repeat(32));
    let chunk = (format!("{upload}|0"), raw(r#"{"data":"b2xk"}"#));
    vec![
        ("bond_entitlements", entitlement(all, 0, Who::Bob)),
        ("contract_code_upload_chunks", chunk),
        ("contract_code_uploads", (upload, raw("{}"))),
        ("game_sessions", (game, raw(&session))),
        ("identifier_claims", claim(all, "number")),
        ("identifier_policies", policy(all, "number", "weak")),
        (
            "nft_custody_records",
            (all.old(Who::Item).to_owned(), raw(&item)),
        ),
        // This release accepts another suite for the answers of a hidden function.
        (
            "ram_lfe_program_policies",
            program(all, "weak", Algorithm::Ed25519),
        ),
        ("vpn_leases", (written(&[7_u8; 32]), raw(&lease))),
    ]
}

fn rows(all: &Accounts, converted: bool) -> Vec<Row> {
    let carried = [
        ("asset_escrows", escrow(all)),
        ("bond_entitlements", entitlement(all, 1, Who::Carol)),
        ("bonds", bond(all, converted)),
        (DOMAINS, room(all, converted)),
        ("identifier_claims", claim(all, "email")),
        ("identifier_policies", policy(all, "email", "mail")),
        ("ministry_agenda_proposals", proposal(all)),
        ("musubi_pin_outbox_high_waters", pin(all)),
        ("nfts", item(all, Who::Alice)),
        (
            "ram_lfe_program_policies",
            program(all, "mail", Algorithm::MlDsa87),
        ),
        ("repo_agreements", agreement(all)),
        ("rwas", lot(all)),
        ("settlement_receipts", receipt(all, converted)),
    ];
    let archived = if converted { Vec::new() } else { finished(all) };
    let row = |archived| {
        move |(table, (key, row))| Row {
            table,
            key,
            row,
            archived,
        }
    };
    carried
        .into_iter()
        .map(row(false))
        .chain(archived.into_iter().map(row(true)))
        .collect()
}

fn controller(old: &str) -> AccountController {
    let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).unwrap();
    retired_controller(&retired).unwrap()
}

fn pointer(kind: PointerType, frame: &[u8]) -> StateValueAtomV1 {
    StateValueAtomV1::Pointer(encode_tlv(kind, frame).unwrap())
}

/// A pointer to an ordinary account in the form of the old release or of this one.
fn account(old: &str, converted: bool) -> StateValueAtomV1 {
    let frame = if converted {
        let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).unwrap();
        let id = AccountId::from_id_bytes(rekey_controller_id(&retired).unwrap());
        norito::encode_canonical(&id)
    } else {
        norito::encode_canonical(&OldAccount(controller(old)))
    };
    pointer(PointerType::AccountId, &frame.unwrap())
}

fn record(atoms: Vec<StateValueAtomV1>) -> Vec<u8> {
    let record = StateValueRecordV1 {
        schema_hash: [7; 32],
        atoms,
    };
    norito::encode_canonical(&record).unwrap()
}

fn words(text: &str) -> Vec<u8> {
    record(vec![pointer(PointerType::Blob, text.as_bytes())])
}

/// The beginning of every path in the storage of the one contract.
fn contract() -> String {
    format!("sc/{}", hex::encode(Hash::new("contract").as_ref()))
}

/// Two accounts that nobody registered. A row of the contract points to the first one.
fn guests() -> [String; 2] {
    [11, 12].map(old)
}

/// The storage of one contract: an account, a balance inside a list, an account in a map key, an
/// account that the State does not know, and a word that is no address.
fn storage(all: &Accounts, converted: bool) -> Vec<(String, Vec<u8>)> {
    let account = |who| account(all.old(who), converted);
    let coin = sccp_taira_xor_asset_definition_id;
    let balance = |who| {
        let frame = if converted {
            norito::encode_canonical(&AssetId::new(coin(), all.id(who)))
        } else {
            norito::encode_canonical(&OldAsset {
                account: controller(all.old(who)),
                definition: coin(),
                scope: AssetBalanceScope::Global,
            })
        };
        pointer(PointerType::AssetId, &frame.unwrap())
    };
    let [guest, stranger] = guests();
    let contract = contract();
    let list = StateValueAtomV1::List(vec![
        vec![balance(Who::Bob), StateValueAtomV1::Bool(true)],
        vec![account(Who::Carol), StateValueAtomV1::Unit],
    ]);
    let wallet = hex::encode(record(vec![account(Who::Bob)]));
    vec![
        (
            format!("{contract}/Guest"),
            record(vec![self::account(&guest, converted)]),
        ),
        (
            format!("{contract}/Owner"),
            record(vec![account(Who::Alice)]),
        ),
        (
            format!("{contract}/Quote"),
            words(&format!("test{stranger}")),
        ),
        (format!("{contract}/Shares"), record(vec![list])),
        (format!("{contract}/Wallets/{wallet}"), words("note")),
    ]
}

/// What no rule can convert in the storage of the same contract: the path, the value after the
/// last block and the value before it. Both States have the same bytes.
///
/// The value of the last row has a rule now and had none before the last block.
fn unread(all: &Accounts) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let alice = all.old(Who::Alice);
    let [guest, stranger] = guests();
    let contract = contract();
    let digest = {
        let account = norito::encode_canonical(&OldAccount(controller(&guest))).unwrap();
        record(vec![pointer(PointerType::Blob, &blake3_256(account))])
    };
    // The new ID of an account in the old State. The converted row of the same account would get
    // this path.
    let [slot, taken] =
        [false, true].map(|converted| record(vec![account(all.old(Who::Bob), converted)]));
    let paid = words(&format!("paid by {alice} in May"));
    let same = |path: String, value: Vec<u8>| (path, value.clone(), value);
    vec![
        same(
            format!("{contract}/By_{}", hex::encode(Sha256::digest(alice))),
            words("note"),
        ),
        same(format!("{contract}/Bytes"), vec![1, 2, 3]),
        same(format!("{contract}/Hidden"), digest),
        same(
            format!("{contract}/Nested"),
            record(vec![pointer(PointerType::NoritoBytes, b"any")]),
        ),
        same(format!("{contract}/Paid"), paid.clone()),
        same(
            format!("{contract}/Slots/{}", hex::encode(slot)),
            words("one"),
        ),
        same(
            format!("{contract}/Slots/{}", hex::encode(taken)),
            words("two"),
        ),
        same(format!("{contract}/Stranger"), words(&stranger)),
        (format!("{contract}/Was"), words("note"), paid),
    ]
}

/// The rows in the storage of the contract, those of them that no rule can convert, and the
/// entries of these in the list for the image before A.
pub(super) fn stored(last_block: bool) -> [usize; 3] {
    let (rows, unread) = (14, 9);
    if last_block {
        [rows, unread, unread]
    } else {
        [rows, unread - 1, 0]
    }
}

/// The table with one more row in each image. `None` adds nothing there.
pub(super) fn extended(table: &str, key: &str, now: Option<&str>, before: Option<&str>) -> String {
    let images = parts(table).unwrap();
    let key = json::to_json(&key.to_owned()).unwrap();
    let add = |image: &str, row: Option<&str>| {
        let rows: &str = &images[image];
        let Some(row) = row else {
            return rows.to_owned();
        };
        let rows = rows.strip_suffix('}').unwrap();
        let comma = if rows == "{" { "" } else { "," };
        format!("{rows}{comma}{key}:{row}}}")
    };
    let (undo, now) = (add("revert", before), add("blocks", now));
    object([("revert", undo.as_str()), ("blocks", now.as_str())])
}

/// `state` after ordinary accounts left one row of every kind, or the converted form of that
/// State if `converted`.
///
/// The first of the two `accounts` holds some of the bridged currency and pays into the escrow.
/// Both are named in the form of `state`'s release only through their old addresses. In the last
/// block, every row changed or began, the item moved, and a part of an upload was removed.
/// [`worked`] adds the triggers, the attempt in Parliament and the programs.
///
/// With `storage`, a contract also has rows in its storage. The captured State has its own.
pub(in crate::migration) fn opened(
    state: &str,
    accounts: [&str; 2],
    last_block: bool,
    converted: bool,
    storage: bool,
) -> String {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let all = Accounts::new(accounts);
    let form = |text: String| {
        if converted { text } else { all.original(&text) }
    };
    let mut members = parts(state).unwrap();
    let text = members.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    let mut put = |table: &'static str, key: &str, now: Option<&str>, before: Option<&str>| {
        let before = before.filter(|_| last_block);
        let text = extended(&world[table], key, now, before);
        world.insert(table, Cow::Owned(text));
    };
    let wrapped = |row: &str| format!(r#"{{"value":{row}}}"#);

    for Row {
        table,
        key,
        row,
        archived,
    } in rows(&all, converted)
    {
        let [key, now] = [key, json::to_json(&row).unwrap()].map(form);
        let before = match table {
            // It belonged to another account.
            "nfts" => wrapped(&form(json::to_json(&item(&all, Who::Bob).1).unwrap())),
            "musubi_pin_outbox_high_waters" => "null".to_owned(),
            _ => wrapped(&now),
        };
        let removed = archived && last_block && table == "contract_code_upload_chunks";
        put(
            table,
            &key,
            (!removed).then_some(now.as_str()),
            Some(&before),
        );
    }
    if storage {
        let mut rows = unread(&all);
        for (path, value) in self::storage(&all, converted) {
            rows.push((path, value.clone(), value));
        }
        // The old release wrote its rows in this order, and the converter asks for its exact text.
        rows.sort();
        for (path, now, before) in rows {
            let [now, before] = [now, before].map(|value| json::to_json(&value).unwrap());
            put(STORAGE, &path, Some(&now), Some(&wrapped(&before)));
        }
    }

    // Both accounts without a key began in the last block.
    let details = AccountDetails::new(Metadata::default(), None, None, Vec::new());
    let details = json::to_json(&details).unwrap();
    for who in [Who::Escrow, Who::Vault] {
        let id = form(all.id(who).to_string());
        put("accounts", &id, Some(&details), Some("null"));
    }
    let coin = sccp_taira_xor_asset_definition_id();
    let [payer, held] =
        [Who::Alice, Who::Escrow].map(|who| form(format!("{coin}#{}", all.id(who))));
    put("assets", &held, Some(r#""0""#), Some("null"));
    let changes = [(payer.as_str(), false, HELD), (held.as_str(), true, HELD)];
    let balances = moved(&world["assets"], changes, last_block);
    world.insert("assets", Cow::Owned(balances));
    worked(&mut world, accounts, last_block, converted);

    let world = joined(&world);
    members.insert("world", Cow::Owned(world));
    joined(&members)
}
