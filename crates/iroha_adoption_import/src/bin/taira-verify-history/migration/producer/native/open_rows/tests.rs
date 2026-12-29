//! One present row, one undo row and one refused or archived row of every open table.
//!
//! Each expected table is built from the types of this release. Its original form has the old
//! address of every account instead of the new ID. All accounts are synthetic.
use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{
    Algorithm, Hash, HashOf, KeyPair,
    ram_lfe::{PolicyCommitment, RamLfeBackend, RamLfeVerificationMode},
};
use iroha_data_model::{
    NetworkId, Registrable,
    account::{AccountController, OpaqueAccountId, protocol_domains as domains},
    asset::{AssetDefinitionId, AssetIssuerUsagePolicyV1},
    bond::{
        BondCashflowKind, BondCashflowState, BondCashflowStatus, BondCashflowTerms, BondDayCount,
        BondEntitlement, BondIdentifiers, BondLifecycle, BondRecord, BondRecordingCursor,
        BondRecordingPhase, BondState, BondTerms,
    },
    domain::Domain,
    escrow::{
        AssetEscrowKind, AssetEscrowRecord, AssetEscrowResolution, AssetEscrowStatus,
        ConditionalEscrowAttestation, ConditionalEscrowCondition, ConditionalEscrowConditionState,
        ConditionalEscrowOracleCondition, ConditionalEscrowPredicate, ConditionalEscrowValue,
        EscrowId,
    },
    identifier::{IdentifierClaimRecord, IdentifierNormalization},
    isi::{
        AtomicSettlementDetails, ResolvedSettlementMovement, ResolvedSettlementMovements,
        SettlementDetails, SettlementReceipt,
    },
    ministry::{
        AGENDA_PROPOSAL_VERSION_V1, AgendaProposalAction, AgendaProposalRecordV1,
        AgendaProposalSubmitter, AgendaProposalSummary, AgendaProposalV1,
    },
    musubi::MusubiPinOutboxHighWaterV1,
    nexus::UniversalAccountId,
    nft::NftData,
    repo::{RepoAgreement, RepoCashLeg, RepoCollateralLeg, RepoGovernance},
    rwa::{RwaControlPolicy, RwaData},
};
use iroha_model_base::{domain::DomainId, metadata::Metadata};
use iroha_primitives::numeric::NumericSpec;
use norito::json::JsonSerialize;
use std::{borrow::Cow, num::NonZeroU32, slice::from_ref};

const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;
/// Every table that [`convert`] reads.
const TABLES: [&str; 18] = [
    "domains",
    "asset_escrows",
    "bonds",
    "bond_entitlements",
    "contract_code_uploads",
    "contract_code_upload_chunks",
    "game_sessions",
    "identifier_claims",
    "identifier_policies",
    "ministry_agenda_proposals",
    "musubi_pin_outbox_high_waters",
    "nft_custody_records",
    "nfts",
    "ram_lfe_program_policies",
    "repo_agreements",
    "rwas",
    "settlement_receipts",
    "vpn_leases",
];

fn retired(bytes: &[u8]) -> String {
    retired_literal(bytes, TAIRA_DISCRIMINANT).unwrap()
}

/// The old address of an ordinary account.
fn address(n: u8) -> String {
    let key = KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519);
    let controller = AccountController::single(key.public_key().clone());
    retired(&predecessor_id_bytes(&controller).unwrap())
}

/// Two ordinary accounts of the State, one account that only a row names, and two custody
/// accounts. The new ID of a custody account cannot be found from its old address alone.
struct Ledger {
    tables: BTreeMap<&'static str, String>,
    addresses: Addresses,
    /// Old and new form of every account.
    forms: Vec<(String, AccountId)>,
    names: Vec<&'static str>,
}

impl Ledger {
    fn new() -> Self {
        let mut forms: Vec<_> = (1..=3)
            .map(|n| {
                let old = address(n);
                let id = unlisted(&old).unwrap();
                (old, id)
            })
            .collect();
        forms.push((
            address(4),
            AccountId::protocol(domains::ESCROW_CUSTODY, &[&[4]]),
        ));
        forms.push((
            address(5),
            AccountId::protocol(domains::BOND_VAULT, &[&[5]]),
        ));
        let mut addresses: Addresses = forms
            .iter()
            .map(|(old, id)| (old.clone(), id.to_string()))
            .collect();
        // The third account is not in the State.
        addresses.remove(&forms[2].0).unwrap();
        Self {
            tables: TABLES.map(|name| (name, EMPTY.to_owned())).into(),
            addresses,
            forms,
            names: vec!["alice", "bob", "carol", "custody", "vault"],
        }
    }

    fn position(&self, name: &str) -> usize {
        self.names.iter().position(|known| *known == name).unwrap()
    }

    fn id(&self, name: &str) -> AccountId {
        self.forms[self.position(name)].1.clone()
    }

    fn old(&self, name: &str) -> &str {
        &self.forms[self.position(name)].0
    }

    /// The text of the original release: the old address in every place of a new ID.
    fn original(&self, text: &str) -> String {
        self.forms.iter().fold(text.to_owned(), |text, (old, id)| {
            text.replace(&id.to_string(), old)
        })
    }

    /// Install a table in its original form.
    fn install(&mut self, table: &'static str, now: &[(String, Value)], before: &[Undo]) {
        let text = self.original(&json::to_json(&storage(now, before)).unwrap());
        self.tables.insert(table, text);
    }

    fn convert(&self) -> Outcome {
        let world: Parts<'_> = self
            .tables
            .iter()
            .map(|(name, text)| (*name, Cow::Borrowed(text.as_str())))
            .collect();
        convert(&world, &self.addresses).unwrap()
    }
}

type Undo = (String, Option<Value>);

fn storage(now: &[(String, Value)], before: &[Undo]) -> Value {
    let undo = |row: &Option<Value>| row.clone().map_or(Value::Null, wrapped);
    let now: Map = now.iter().cloned().collect();
    let before: Map = before
        .iter()
        .map(|(key, row)| (key.clone(), undo(row)))
        .collect();
    Value::Object(Map::from([
        ("blocks".to_owned(), Value::Object(now)),
        ("revert".to_owned(), Value::Object(before)),
    ]))
}

/// The storage text that this release writes for the rows.
fn native(table: &str, now: &[(String, Value)], before: &[Undo]) -> String {
    cold::open_table(table, &json::to_json(&storage(now, before)).unwrap()).unwrap()
}

fn encode<T: JsonSerialize>(value: &T) -> Value {
    json::from_str(&json::to_json(value).unwrap()).unwrap()
}

/// The text of a value that is a plain string in JSON, such as a hash.
fn plain<T: JsonSerialize>(value: &T) -> String {
    encode(value).as_str().unwrap().to_owned()
}

fn raw(text: &str) -> Value {
    json::from_str(text).unwrap()
}

fn definition(name: &str) -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("open", "universal").unwrap(),
        name.parse().unwrap(),
    )
}

/// Free words of an author. An address in them is no account of the ledger.
fn note(words: &str) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert("note".parse().unwrap(), words);
    metadata
}

fn escrow(ledger: &Ledger) -> (String, Value) {
    let id = EscrowId::new(Hash::new(b"escrow"));
    let words = ConditionalEscrowValue::Text(ledger.old("alice").to_owned());
    let record = AssetEscrowRecord {
        id,
        seller: ledger.id("alice"),
        buyer: Some(ledger.id("bob")),
        asset_definition: definition("cash"),
        amount: 10u32.into(),
        custody: ledger.id("custody"),
        status: AssetEscrowStatus::Open,
        kind: AssetEscrowKind::Conditional,
        remaining_amount: 10u32.into(),
        release_authority: Some(ledger.id("carol")),
        expires_at_ms: Some(9),
        evidence_hashes: vec![Hash::new(b"evidence")],
        conditions: vec![ConditionalEscrowConditionState {
            condition: ConditionalEscrowCondition::Oracle(ConditionalEscrowOracleCondition {
                id: "delivered".parse().unwrap(),
                attestor: ledger.id("carol"),
                predicate: ConditionalEscrowPredicate::Equals(words.clone()),
                sequence: NonZeroU32::MIN,
            }),
            attestation: Some(ConditionalEscrowAttestation {
                attestor: ledger.id("carol"),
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
            resolver: ledger.id("bob"),
            buyer_amount: 0u32.into(),
            seller_amount: 0u32.into(),
            evidence_hashes: Vec::new(),
            resolved_at_ms: 4,
        }),
    };
    (plain(&id), encode(&record))
}

/// A payment of a bond whose list of holders is open. `after` is its mark.
fn payment(index: u16, mark: BondRecordingCursor, holders: u32) -> BondCashflowState {
    BondCashflowState {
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
    }
}

fn bond(ledger: &Ledger, flows: Vec<BondCashflowState>) -> (String, Value) {
    let id = definition("bond");
    let record = BondRecord {
        id: id.clone(),
        vault: ledger.id("vault"),
        terms: BondTerms {
            issuer: ledger.id("alice"),
            paying_agent: ledger.id("carol"),
            payment_asset: definition("cash"),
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
                bdt_version: ledger.old("bob").to_owned(),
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
    (id.to_string(), encode(&record))
}

fn entitlement(ledger: &Ledger, index: u16, holder: &str) -> (String, Value) {
    let id = BondEntitlementId {
        bond: definition("bond"),
        index,
        holder: ledger.id(holder),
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

fn nft(ledger: &Ledger, owner: &str) -> (String, Value) {
    let row = NftData {
        content: note(ledger.old("alice")),
        owned_by: ledger.id(owner),
    };
    ("painting$open.universal".to_owned(), encode(&row))
}

fn lot(ledger: &Ledger, owner: &str) -> (String, Value) {
    let id = iroha_data_model::rwa::RwaId {
        domain: DomainId::try_new("open", "universal").unwrap(),
        hash: Hash::new(b"lot"),
    };
    let row = RwaData {
        quantity: 5u32.into(),
        spec: NumericSpec::integer(),
        primary_reference: ledger.old("bob").to_owned(),
        status: None,
        metadata: note(ledger.old("bob")),
        parents: Vec::new(),
        controls: RwaControlPolicy {
            controller_accounts: vec![ledger.id("bob"), ledger.id("carol")],
            controller_roles: Vec::new(),
            freeze_enabled: true,
            hold_enabled: false,
            force_transfer_enabled: false,
            redeem_enabled: true,
        },
        owned_by: ledger.id(owner),
        is_frozen: false,
        held_quantity: 0u32.into(),
    };
    (id.to_string(), encode(&row))
}

fn agreement(ledger: &Ledger) -> (String, Value) {
    let [cash, collateral] = ["cash", "bond"].map(definition);
    let row = RepoAgreement::new(
        "daily".parse().unwrap(),
        ledger.id("alice"),
        ledger.id("bob"),
        RepoCashLeg {
            asset_definition_id: cash.clone(),
            quantity: 100u32.into(),
        },
        AssetId::new(cash, ledger.id("bob")),
        RepoCollateralLeg::new(collateral.clone(), 110u32),
        AssetId::new(collateral, ledger.id("carol")),
        250,
        9,
        1,
        RepoGovernance {
            haircut_bps: 100,
            margin_frequency_secs: 0,
            allow_early_repayment: true,
        },
        Some(ledger.id("carol")),
    );
    ("daily".to_owned(), encode(&row))
}

/// An atomic settlement with three movements, which its reader accepts in one order only.
fn receipt(ledger: &Ledger) -> (String, Value) {
    let cash = definition("cash");
    let mut movements: Vec<_> = [("alice", "bob"), ("bob", "carol"), ("carol", "alice")]
        .map(|(from, to)| ResolvedSettlementMovement {
            source: AssetId::new(cash.clone(), ledger.id(from)),
            destination: AssetId::new(cash.clone(), ledger.id(to)),
            quantity: 3u32.into(),
            metadata: Metadata::default(),
        })
        .into();
    movements.sort_by(|left, right| left.source.cmp(&right.source));
    let row = SettlementReceipt {
        authority: ledger.id("alice"),
        metadata: note(ledger.old("carol")),
        block_height: 7,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"block")),
        executed_at_ms: 8,
        details: SettlementDetails::Atomic(AtomicSettlementDetails {
            movements: ResolvedSettlementMovements::try_from(movements).unwrap(),
            intent_hash: Hash::new(b"intent"),
            escrow_ids: Vec::new(),
        }),
    };
    (format!("trade${}", ledger.id("alice")), encode(&row))
}

/// The movements in the opposite order, as another order of the old addresses leaves them.
fn backwards(receipt: &(String, Value)) -> (String, Value) {
    let (key, mut row) = receipt.clone();
    let Some(Value::Array(list)) = inner(&mut row, &["details", "value", "movements"]) else {
        panic!("an atomic receipt has movements");
    };
    list.reverse();
    (key, row)
}

fn proposal(ledger: &Ledger) -> (String, Value) {
    let row = AgendaProposalRecordV1 {
        proposal: AgendaProposalV1 {
            version: AGENDA_PROPOSAL_VERSION_V1,
            proposal_id: "AC-2026-001".into(),
            submitted_at_unix_ms: 1,
            language: "en".into(),
            action: AgendaProposalAction::AddToDenylist,
            summary: AgendaProposalSummary {
                title: "title".into(),
                motivation: format!("see {}", ledger.old("bob")),
                expected_impact: "impact".into(),
            },
            tags: vec![ledger.old("alice").to_owned()],
            targets: Vec::new(),
            evidence: Vec::new(),
            submitter: AgendaProposalSubmitter {
                name: "Citizen".into(),
                contact: ledger.old("alice").to_owned(),
                organization: None,
                pgp_fingerprint: None,
            },
            duplicates: Vec::new(),
        },
        authority: ledger.id("carol"),
        submitted_tx_hash_hex: "00".repeat(32),
        submitted_height: 2,
    };
    ("AC-2026-001".to_owned(), encode(&row))
}

fn pin(ledger: &Ledger, name: &str) -> (String, Value) {
    let row = MusubiPinOutboxHighWaterV1 {
        version: 1,
        network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"network",
        ))),
        pin_authority: ledger.id(name),
        session_id: [1; 32],
        revision: 2,
        inventory_digest: [3; 32],
        recorded_at_height: 4,
        transaction_hash: [5; 32],
    };
    (ledger.id(name).to_string(), encode(&row))
}

fn program(ledger: &Ledger, name: &str, algorithm: Algorithm) -> (String, Value) {
    let resolver = KeyPair::from_seed(vec![9; 32], algorithm);
    let row = RamLfeProgramPolicy::new(
        name.parse().unwrap(),
        ledger.id("bob"),
        RamLfeBackend::HkdfSha3_512PrfV1,
        RamLfeVerificationMode::Signed,
        PolicyCommitment {
            backend: RamLfeBackend::HkdfSha3_512PrfV1,
            policy_hash: Hash::new(b"policy"),
            public_parameters: Vec::new(),
        },
        resolver.public_key().clone(),
    );
    (name.to_owned(), encode(&row))
}

fn policy(ledger: &Ledger, kind: &str, program: &str) -> (String, Value) {
    let id = IdentifierPolicyId::new(kind.parse().unwrap(), "retail".parse().unwrap());
    let row = IdentifierPolicy {
        id,
        owner: ledger.id("carol"),
        normalization: IdentifierNormalization::Exact,
        program_id: program.parse().unwrap(),
        phone_retail_attestor_public_key: None,
        active: true,
        note: Some(ledger.old("alice").to_owned()),
    };
    (format!("{kind}#retail"), encode(&row))
}

fn claim(ledger: &Ledger, kind: &str) -> (String, Value) {
    let hash = Hash::new(kind.as_bytes());
    let opaque_id = OpaqueAccountId::from_hash(hash);
    let row = IdentifierClaimRecord {
        policy_id: IdentifierPolicyId::new(kind.parse().unwrap(), "retail".parse().unwrap()),
        opaque_id,
        receipt_hash: hash,
        phone_retail_nullifier: None,
        uaid: UniversalAccountId::from_hash(hash),
        account_id: ledger.id("alice"),
        verified_at_ms: 1,
        expires_at_ms: Some(120_001),
    };
    assert!(row.has_bounded_lease());
    // OpaqueAccountId storage keys use the tagged hash, unlike the display literal.
    (plain(opaque_id.as_hash()), encode(&row))
}

/// A game in its original form: this release never reads one.
fn game(ledger: &Ledger, phase: &str, liability: &str, back: bool) -> Value {
    let player = ledger.old("alice");
    let released = if back { "9" } else { "null" };
    raw(&format!(
        r#"{{"custody":"{}","liability":"{liability}","phase":{{"kind":"{phase}","value":null}},
        "participants":[{{"account":"{player}"}}],"item_stakes":[{{"claimed":{back}}}],
        "resources":[{{"released_at_height":{released}}}]}}"#,
        ledger.old("custody")
    ))
}

fn held(ledger: &Ledger, purpose: &str, game: &str, back: bool) -> Value {
    let owner = ledger.old("alice");
    let released = if back {
        format!("\"{owner}\"")
    } else {
        "null".to_owned()
    };
    raw(&format!(
        r#"{{"custody":"{}","reservation_id":"{game}","original_owner":"{owner}",
        "purpose":{{"kind":"{purpose}","value":null}},"released_to":{released}}}"#,
        ledger.old("custody")
    ))
}

fn lease(ledger: &Ledger, status: &str) -> Value {
    raw(&format!(
        r#"{{"client_account_id":"{}","operator_account_id":"{}","custody_account_id":"{}",
        "status":{{"status":"{status}","value":null}}}}"#,
        ledger.old("alice"),
        ledger.old("bob"),
        ledger.old("custody")
    ))
}

fn room(ledger: &Ledger, entries: &[(&str, Value)]) -> (String, Value) {
    let id = DomainId::try_new("open", "universal").unwrap();
    let domain = Domain::new(id.clone())
        .with_metadata(note(ledger.old("bob")))
        .build(&ledger.id("alice"));
    let mut row = encode(&domain);
    let metadata = inner(&mut row, &["metadata"]).unwrap();
    for (name, entry) in entries {
        let metadata = metadata.as_object_mut().unwrap();
        metadata.insert((*name).to_owned(), entry.clone());
    }
    (id.to_string(), row)
}

/// The rows with one answer for every table: each of them goes on.
fn ordinary(ledger: &Ledger) -> Vec<(&'static str, (String, Value))> {
    vec![
        ("asset_escrows", escrow(ledger)),
        ("nfts", nft(ledger, "carol")),
        ("rwas", lot(ledger, "alice")),
        ("ministry_agenda_proposals", proposal(ledger)),
        ("musubi_pin_outbox_high_waters", pin(ledger, "bob")),
        ("repo_agreements", agreement(ledger)),
        ("settlement_receipts", receipt(ledger)),
        (
            "ram_lfe_program_policies",
            program(ledger, "mail", Algorithm::MlDsa87),
        ),
        ("identifier_policies", policy(ledger, "email", "mail")),
        ("identifier_claims", claim(ledger, "email")),
    ]
}

#[test]
fn a_state_without_open_rows_keeps_every_byte() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let domain = room(&ledger, &[]);
    // `owners` has converted the domains already, and they have no call.
    let native = native("domains", from_ref(&domain), &[(domain.0.clone(), None)]);
    ledger.tables.insert("domains", native);
    let outcome = ledger.convert();
    assert!(outcome.tables.is_empty());
    assert!(outcome.archived.is_empty() && outcome.refused.is_empty());
}

#[test]
fn every_row_with_an_account_goes_on_in_the_present_and_in_the_undo_image() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let clean = Ledger::new();
    for (table, row) in ordinary(&clean) {
        let mut ledger = Ledger::new();
        // An identifier rule needs its function, and a claim needs its rule.
        for (needed, row) in ordinary(&clean).split_off(7) {
            ledger.install(needed, &[row], &[]);
        }
        let expected = native(
            table,
            from_ref(&row),
            &[(row.0.clone(), Some(row.1.clone()))],
        );
        let source = if table == "settlement_receipts" {
            backwards(&row)
        } else {
            row
        };
        ledger.install(
            table,
            from_ref(&source),
            &[(source.0.clone(), Some(source.1.clone()))],
        );
        // The old addresses are really there: without the change this table cannot be read.
        assert!(cold::open_table(table, &ledger.tables[table]).is_err());
        let outcome = ledger.convert();
        assert!(outcome.refused.is_empty(), "{table}: {:?}", outcome.refused);
        assert!(
            outcome.archived.is_empty(),
            "{table}: {:?}",
            outcome.archived
        );
        assert_eq!(outcome.tables[table], expected, "{table}");
    }
}

#[test]
fn a_row_without_a_usable_account_is_refused_in_both_images() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let clean = Ledger::new();
    let rows: BTreeMap<_, _> = ordinary(&clean).into_iter().collect();
    for (table, name) in [
        ("asset_escrows", "seller"),
        ("nfts", "owned_by"),
        ("rwas", "owned_by"),
        ("ministry_agenda_proposals", "authority"),
        ("musubi_pin_outbox_high_waters", "pin_authority"),
        ("repo_agreements", "initiator"),
        ("settlement_receipts", "authority"),
        ("identifier_claims", "account_id"),
    ] {
        let (key, mut wrong) = rows[table].clone();
        *inner(&mut wrong, &[name]).unwrap() = Value::String("somebody".to_owned());
        for present in [true, false] {
            let mut ledger = Ledger::new();
            for (&other, row) in &rows {
                ledger.install(other, from_ref(row), &[]);
            }
            if present {
                ledger.install(table, &[(key.clone(), wrong.clone())], &[]);
            } else {
                ledger.install(table, &[], &[(key.clone(), Some(wrong.clone()))]);
            }
            let outcome = ledger.convert();
            assert_eq!(outcome.refused.len(), 1, "{table}: {:?}", outcome.refused);
            let refusal = &outcome.refused[0];
            assert_eq!((refusal.code, refusal.table), (105, table));
            assert_eq!(refusal.key, clean.original(&key));
            assert!(!outcome.tables.contains_key(table));
            // The refusal of one table takes nothing from the others.
            assert_eq!(outcome.tables.len(), rows.len() - 1);
        }
    }
}

#[test]
fn a_row_that_began_in_the_last_block_keeps_its_empty_undo_row() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let (bob, carol) = (pin(&ledger, "bob"), pin(&ledger, "carol"));
    let table = "musubi_pin_outbox_high_waters";
    // One row began in the last block and one was removed in it.
    let undo = [(bob.0.clone(), None), (carol.0, Some(carol.1))];
    let expected = native(table, from_ref(&bob), &undo);
    ledger.install(table, &[bob], &undo);
    assert_eq!(ledger.convert().tables[table], expected);
}

#[test]
fn an_unfinished_list_of_holders_starts_again_and_the_other_payment_keeps_its_place() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let mark = |asset: Option<AssetId>, escrow: bool| BondRecordingCursor {
        phase: if escrow {
            BondRecordingPhase::Escrows
        } else {
            BondRecordingPhase::Holders
        },
        after_asset: asset,
        after_escrow: escrow.then(|| EscrowId::new(Hash::new(b"escrow"))),
    };
    let bob = AssetId::new(definition("bond"), ledger.id("bob"));
    let half = vec![
        payment(0, mark(Some(bob), false), 1),
        payment(1, mark(None, true), 1),
    ];
    let again = vec![
        payment(0, mark(None, false), 0),
        payment(1, mark(None, true), 1),
    ];
    let source = bond(&ledger, half);
    let expected = bond(&ledger, again);
    let undo = |row: &(String, Value)| [(row.0.clone(), Some(row.1.clone()))];
    ledger.install("bonds", from_ref(&source), &undo(&source));
    let (first, second) = (
        entitlement(&ledger, 0, "bob"),
        entitlement(&ledger, 1, "carol"),
    );
    ledger.install(
        "bond_entitlements",
        &[first.clone(), second.clone()],
        &undo(&second),
    );
    let outcome = ledger.convert();
    assert!(outcome.refused.is_empty(), "{:?}", outcome.refused);
    assert_eq!(
        outcome.tables["bonds"],
        native("bonds", from_ref(&expected), &undo(&expected))
    );
    assert_eq!(
        outcome.tables["bond_entitlements"],
        native("bond_entitlements", from_ref(&second), &undo(&second))
    );
    let [gone] = &outcome.archived[..] else {
        panic!("one entitlement starts again: {:?}", outcome.archived);
    };
    assert_eq!(gone.table, "bond_entitlements");
    assert_eq!(gone.owner, ledger.old("bob"));
    assert_eq!(gone.key, ledger.original(&first.0));
    // Anybody can send units of a bond to bob. He never signed for them.
    assert!(!gone.signed);
}

#[test]
fn a_custody_without_a_known_kind_never_becomes_an_ordinary_account() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let clean = Ledger::new();
    for (table, row, custody) in [
        ("asset_escrows", escrow(&clean), "custody"),
        ("bonds", bond(&clean, Vec::new()), "vault"),
    ] {
        let mut ledger = Ledger::new();
        ledger.install(table, from_ref(&row), &[]);
        assert!(ledger.convert().refused.is_empty());
        // The custody account is not in the address map, or it is there as an ordinary account.
        let old = ledger.old(custody).to_owned();
        for wrong in [None, Some(unlisted(&old).unwrap().to_string())] {
            ledger.addresses.remove(&old);
            ledger
                .addresses
                .extend(wrong.map(|wrong| (old.clone(), wrong)));
            let outcome = ledger.convert();
            let [refusal] = &outcome.refused[..] else {
                panic!("the row is refused: {:?}", outcome.refused);
            };
            assert_eq!((refusal.code, refusal.table), (1776, table));
            assert_eq!(refusal.key, row.0);
            assert!(!outcome.tables.contains_key(table));
        }
    }
}

#[test]
fn a_game_with_a_stake_is_refused_with_the_act_that_ends_it() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let key = plain(&Hash::new(b"game"));
    for (phase, liability, back, act) in [
        ("lobby", "4", true, "ExpireGameSession"),
        ("settled", "4", true, "ClaimGamePayout"),
        ("live", "4", true, "SettleGameSession"),
        // No money, but an item of a player.
        ("settled", "0", false, "ClaimGamePayout"),
    ] {
        let mut ledger = Ledger::new();
        let row = game(&ledger, phase, liability, back);
        ledger.install("game_sessions", &[(key.clone(), row)], &[]);
        let outcome = ledger.convert();
        let [refusal] = &outcome.refused[..] else {
            panic!("the game is refused: {:?}", outcome.refused);
        };
        assert_eq!((refusal.code, refusal.key.as_str()), (1780, key.as_str()));
        assert!(refusal.about.contains(act), "{refusal}");
        assert!(refusal.about.contains(ledger.old("alice")), "{refusal}");
        assert!(outcome.archived.is_empty());
        assert!(!outcome.tables.contains_key("game_sessions"));
    }
}

#[test]
fn an_empty_game_and_its_returned_item_stay_in_the_archive() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let key = plain(&Hash::new(b"game"));
    let item = "nft-custody".to_owned();
    let row = game(&ledger, "settled", "0", true);
    // The undo row still held the stake. It goes with the present row.
    let before = game(&ledger, "settled", "4", false);
    ledger.install(
        "game_sessions",
        &[(key.clone(), row)],
        &[(key.clone(), Some(before))],
    );
    let back = held(&ledger, "game_wager", &key, true);
    let inside = held(&ledger, "game_wager", &key, false);
    ledger.install(
        "nft_custody_records",
        &[(item.clone(), back)],
        &[(item.clone(), Some(inside))],
    );
    let outcome = ledger.convert();
    assert!(outcome.refused.is_empty(), "{:?}", outcome.refused);
    assert_eq!(outcome.tables["game_sessions"], EMPTY);
    assert_eq!(outcome.tables["nft_custody_records"], EMPTY);
    let rows: Vec<_> = outcome.archived.iter().map(|row| row.table).collect();
    assert_eq!(rows, ["game_sessions", "nft_custody_records"]);
    assert_eq!(outcome.archived[0].owner, ledger.old("alice"));

    // The item is still inside, or it is for sale, or its game goes on.
    let other = plain(&Hash::new(b"other"));
    for wrong in [
        held(&ledger, "game_wager", &key, false),
        held(&ledger, "sale", &key, true),
        held(&ledger, "game_wager", &other, true),
    ] {
        ledger.install("nft_custody_records", &[(item.clone(), wrong)], &[]);
        let refused = ledger.convert().refused;
        assert_eq!(refused.len(), 1);
        assert_eq!(
            (refused[0].code, refused[0].key.as_str()),
            (1781, "nft-custody")
        );
    }
}

#[test]
fn a_closed_lease_stays_in_the_archive_and_an_open_one_is_refused() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let id = "07".repeat(32);
    for status in ["Settled", "Refunded"] {
        let row = lease(&ledger, status);
        // It was open before the last block. The undo row goes with the present one.
        let before = lease(&ledger, "Active");
        ledger.install(
            "vpn_leases",
            &[(id.clone(), row)],
            &[(id.clone(), Some(before))],
        );
        let outcome = ledger.convert();
        assert!(outcome.refused.is_empty(), "{:?}", outcome.refused);
        assert_eq!(outcome.tables["vpn_leases"], EMPTY);
        assert_eq!(outcome.archived.len(), 1);
        assert_eq!(outcome.archived[0].owner, ledger.old("alice"));
    }
    let row = lease(&ledger, "Active");
    ledger.install("vpn_leases", &[(id.clone(), row)], &[]);
    let refused = ledger.convert().refused;
    assert_eq!(refused.len(), 1);
    assert_eq!((refused[0].code, &refused[0].key), (1782, &id));
    for part in ["alice", "bob"].map(|name| ledger.old(name)) {
        assert!(refused[0].about.contains(part));
    }
}

#[test]
fn an_unfinished_upload_stays_in_the_archive_with_its_author() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let key = format!("{}|0|{}", ledger.old("carol"), "ab".repeat(32));
    let text = r#"{"data":"b2xk"}"#;
    ledger.install("contract_code_uploads", &[(key.clone(), raw("{}"))], &[]);
    // One part was removed in the last block, and another one came then.
    ledger.install(
        "contract_code_upload_chunks",
        &[(format!("{key}|1"), raw(text))],
        &[
            (format!("{key}|0"), Some(raw(text))),
            (format!("{key}|1"), None),
        ],
    );
    let outcome = ledger.convert();
    assert!(outcome.refused.is_empty(), "{:?}", outcome.refused);
    for table in ["contract_code_uploads", "contract_code_upload_chunks"] {
        assert_eq!(outcome.tables[table], EMPTY);
    }
    let owner = ledger.old("carol");
    assert!(
        outcome
            .archived
            .iter()
            .all(|row| row.owner == owner && row.signed)
    );
    let rows: Vec<_> = outcome.archived.iter().map(|row| row.undo).collect();
    assert_eq!(rows, [false, false, true]);
    let sha256 = hex::encode(hash(text.as_bytes()));
    assert_eq!(outcome.archived[1].sha256, sha256);
}

#[test]
fn a_function_with_other_keys_takes_its_rules_and_claims_into_the_archive() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let good = program(&ledger, "mail", Algorithm::MlDsa87);
    // This release accepts only one suite for the answers of a hidden function.
    let weak = program(&ledger, "phone", Algorithm::Ed25519);
    let rules = [
        policy(&ledger, "email", "mail"),
        policy(&ledger, "number", "phone"),
        policy(&ledger, "orphan", "nothing"),
        // A phone number has its own form and its own function.
        policy(&ledger, "phone", "mail"),
    ];
    let claims = ["email", "number", "orphan", "phone"].map(|kind| claim(&ledger, kind));
    ledger.install("ram_lfe_program_policies", &[good.clone(), weak], &[]);
    ledger.install("identifier_policies", &rules, &[]);
    ledger.install("identifier_claims", &claims, &[]);
    let outcome = ledger.convert();
    assert!(outcome.refused.is_empty(), "{:?}", outcome.refused);
    for (table, row) in [
        ("ram_lfe_program_policies", good),
        ("identifier_policies", rules[0].clone()),
        ("identifier_claims", claims[0].clone()),
    ] {
        assert_eq!(outcome.tables[table], native(table, &[row], &[]), "{table}");
    }
    let count = |name| {
        outcome
            .archived
            .iter()
            .filter(|row| row.table == name)
            .count()
    };
    assert_eq!(count("ram_lfe_program_policies"), 1);
    assert_eq!(count("identifier_policies"), 3);
    assert_eq!(count("identifier_claims"), 3);
    // The owner of the rule enters the account of a claim.
    for row in &outcome.archived {
        assert_eq!(row.signed, row.table != "identifier_claims", "{row:?}");
    }
}

#[test]
fn calls_leave_the_domains_and_the_list_of_allowed_relays_goes_on() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let list = |ledger: &Ledger, names: &[&str]| {
        let ids = names.iter().map(|name| ledger.id(name));
        encode(&KaigiRelayAllowlist {
            allowed_relays: ids.collect(),
        })
    };
    let allowed = "kaigi_relay_allowlist";
    let expected = room(&ledger, &[(allowed, list(&ledger, &["alice", "carol"]))]);
    // `owners` runs first, so the owner of the domain has its new ID already.
    let mut turned = list(&ledger, &["alice", "carol"]);
    let Some(Value::Array(relays)) = inner(&mut turned, &["allowed_relays"]) else {
        panic!("the list has relays");
    };
    relays.reverse();
    let turned = raw(&ledger.original(&json::to_json(&turned).unwrap()));
    let call = raw(&format!(r#"{{"host":"{}"}}"#, ledger.old("bob")));
    let relay = raw(&format!(r#"{{"relay_id":"{}"}}"#, ledger.old("carol")));
    let source = room(
        &ledger,
        &[
            (allowed, turned),
            ("kaigi__daily", call),
            ("kaigi_relay__00", relay.clone()),
            ("kaigi_relay_feedback__00", relay),
        ],
    );
    let undo = [(source.0.clone(), Some(source.1.clone()))];
    let text = json::to_json(&storage(&[source], &undo)).unwrap();
    ledger.tables.insert("domains", text);
    let outcome = ledger.convert();
    assert!(outcome.refused.is_empty(), "{:?}", outcome.refused);
    let undo = [(expected.0.clone(), Some(expected.1.clone()))];
    assert_eq!(
        outcome.tables["domains"],
        native("domains", &[expected], &undo)
    );
    assert_eq!(outcome.archived.len(), 6);
    assert_eq!(outcome.archived[0].key, "open.universal/kaigi__daily");
    assert_eq!(outcome.archived[0].owner, ledger.old("bob"));
    assert_eq!(outcome.archived[1].owner, ledger.old("carol"));
    // Whoever owns the domain writes the host.
    assert!(outcome.archived.iter().all(|row| !row.signed));

    // Something else under the name of the list.
    let odd = room(&ledger, &[(allowed, raw(r#"{"allowed_relays":7}"#))]);
    let text = json::to_json(&storage(&[odd], &[])).unwrap();
    ledger.tables.insert("domains", text);
    let outcome = ledger.convert();
    assert_eq!(outcome.refused[0].table, "domains");
    assert_eq!(
        outcome.refused[0].key,
        "open.universal/kaigi_relay_allowlist"
    );
    assert!(!outcome.tables.contains_key("domains"));
}

#[test]
fn one_state_with_every_kind_of_row_gives_every_answer_at_once() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    let rows = ordinary(&ledger);
    for (table, row) in rows.clone() {
        ledger.install(table, from_ref(&row), &[]);
    }
    let issued = bond(&ledger, Vec::new());
    ledger.install("bonds", from_ref(&issued), &[]);
    let key = plain(&Hash::new(b"game"));
    let empty = game(&ledger, "cancelled", "0", true);
    ledger.install("game_sessions", &[(key.clone(), empty)], &[]);
    let closed = lease(&ledger, "Settled");
    ledger.install("vpn_leases", &[("07".repeat(32), closed)], &[]);
    let good = ledger.convert();
    assert!(good.refused.is_empty(), "{:?}", good.refused);
    for (table, row) in rows.iter().chain([&("bonds", issued)]) {
        assert_eq!(
            good.tables[table],
            native(table, from_ref(row), &[]),
            "{table}"
        );
    }
    assert_eq!(good.archived.len(), 2);

    // A funded game and an open lease: the refusals name both, and the other answers stay.
    let funded = game(&ledger, "live", "4", true);
    ledger.install("game_sessions", &[(key, funded)], &[]);
    let open = lease(&ledger, "Active");
    ledger.install("vpn_leases", &[("07".repeat(32), open)], &[]);
    let bad = ledger.convert();
    let codes: Vec<_> = bad.refused.iter().map(|refusal| refusal.code).collect();
    assert_eq!(codes, [1780, 1782]);
    assert!(bad.archived.is_empty());
    for (table, _) in &rows {
        assert_eq!(bad.tables[table], good.tables[table]);
    }
}

#[test]
fn a_member_in_another_form_is_refused_with_its_row() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let clean = Ledger::new();
    let (key, good) = nft(&clean, "alice");
    for (wrong, code) in [
        // Not a text.
        (raw("7"), 1773),
        // No address of the original release.
        (raw(r#""somebody""#), 105),
    ] {
        let mut row = good.clone();
        *inner(&mut row, &["owned_by"]).unwrap() = wrong;
        let mut ledger = Ledger::new();
        ledger.install("nfts", &[(key.clone(), row)], &[]);
        let outcome = ledger.convert();
        assert_eq!(outcome.refused.len(), 1);
        let refusal = &outcome.refused[0];
        assert_eq!((refusal.code, refusal.key.as_str()), (code, key.as_str()));
    }
    // A member that the converter does not know keeps its old address, so the reader refuses it.
    let mut row = good;
    row.as_object_mut()
        .unwrap()
        .insert("heir".into(), Value::String(clean.id("bob").to_string()));
    let mut ledger = Ledger::new();
    ledger.install("nfts", &[(key, row)], &[]);
    let outcome = ledger.convert();
    assert_eq!(outcome.refused[0].code, 1779);
    assert!(!outcome.tables.contains_key("nfts"));
}

#[test]
fn a_broken_table_is_refused_by_its_number() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let addresses = Addresses::new();
    let refused = |text: Option<&str>| {
        let mut ledger = Ledger::new();
        match text {
            Some(text) => ledger.tables.insert("nfts", text.to_owned()),
            None => ledger.tables.remove("nfts"),
        };
        let world: Parts<'_> = ledger
            .tables
            .iter()
            .map(|(name, text)| (*name, Cow::Borrowed(text.as_str())))
            .collect();
        convert(&world, &addresses).unwrap_err()
    };
    assert_eq!(refused(None), 1770);
    for text in [
        "",
        "[]",
        r#"{"blocks":{}}"#,
        r#"{"blocks":{},"revert":{},"other":{}}"#,
        r#"{"blocks":{},"revert":{}} {}"#,
        r#"{"blocks":{},"revert":{"a":{}}}"#,
        r#"{"blocks":{},"revert":{"a":{"value":1,"other":1}}}"#,
    ] {
        assert_eq!(refused(Some(text)), 1771, "{text}");
    }
}

#[test]
fn a_balance_keeps_its_definition_and_its_scope() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ledger = Ledger::new();
    let new = AssetId::new(definition("cash"), ledger.id("carol")).canonical_literal();
    let old = ledger.original(&new);
    assert_ne!(old, new);
    assert_eq!(balance(&ledger.addresses, &old).unwrap(), new);
    let scoped = AssetId::with_scope(
        definition("cash"),
        ledger.id("bob"),
        iroha_data_model::asset::AssetBalanceScope::Dataspace(
            iroha_model_base::topology::DataSpaceId::new(3),
        ),
    )
    .canonical_literal();
    let old = ledger.original(&scoped);
    assert_eq!(balance(&ledger.addresses, &old).unwrap(), scoped);
    let account = ledger.old("bob");
    for (wrong, code) in [
        (account.to_owned(), 1774),
        (format!("cash#{account}"), 1774),
        (format!("{}#somebody", definition("cash")), 105),
        (format!("{old}#more"), 1774),
    ] {
        assert_eq!(balance(&ledger.addresses, &wrong), Err(code), "{wrong}");
    }
}

#[test]
fn the_text_of_a_refusal_finds_the_row_with_an_old_address() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ledger = Ledger::new();
    let old = ledger.old("bob");
    let table = |now: &str, before: &str| format!(r#"{{"blocks":{now},"revert":{before}}}"#);
    for (text, found) in [
        (table("{}", "{}"), None),
        (
            table(r#"{"a":{"b":["free words"]}}"#, r#"{"c":null}"#),
            None,
        ),
        (
            table(&format!(r#"{{"a":{{}},"c":{{"d":["{old}"]}}}}"#), "{}"),
            Some("c".to_owned()),
        ),
        (
            table("{}", &format!(r#"{{"e|{old}":null}}"#)),
            Some(format!("e|{old}")),
        ),
        ("no table".to_owned(), None),
    ] {
        assert_eq!(locate(&text), found, "{text}");
    }
}

/// An asset definition with free words of its owner and a usage policy that binds `accounts`.
fn restricted(accounts: &[&str]) -> Value {
    let bindings = accounts.iter().enumerate().map(|(n, account)| {
        let binding = format!(r#"{{"allowed_domains":[],"allowed_dataspaces":[{n}]}}"#);
        ((*account).to_owned(), raw(&binding))
    });
    let policy = Map::from([
        ("require_subject_binding".to_owned(), Value::Bool(true)),
        (
            "subject_bindings".to_owned(),
            Value::Object(bindings.collect()),
        ),
    ]);
    let note = Value::String(accounts.first().copied().unwrap_or_default().to_owned());
    let metadata = Map::from([
        (
            ASSET_ISSUER_USAGE_POLICY_METADATA_KEY.to_owned(),
            Value::Object(policy),
        ),
        ("note".to_owned(), note),
    ]);
    let members = [("metadata".to_owned(), Value::Object(metadata))];
    Value::Object(Map::from(members))
}

/// Both releases read this map at every movement of the asset, with accounts as its keys.
#[test]
fn a_usage_policy_binds_the_same_accounts_under_their_new_ids() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ledger = Ledger::new();
    let new = |old: &str| ledger.addresses.get(old).cloned();
    let (alice, custody) = (ledger.old("alice"), ledger.old("custody"));
    let mut row = restricted(&[alice, custody]);
    assert_eq!(usage_policy(&mut row, new), Ok(true));
    let policy = inner(
        &mut row,
        &["metadata", ASSET_ISSUER_USAGE_POLICY_METADATA_KEY],
    );
    let policy = json::to_json(policy.unwrap()).unwrap();
    let policy: AssetIssuerUsagePolicyV1 = json::from_str(&policy).unwrap();
    assert!(policy.require_subject_binding);
    assert_eq!(policy.subject_bindings.len(), 2);
    for (name, space) in [("alice", 0), ("custody", 1)] {
        let binding = policy.binding_for(&ledger.id(name)).unwrap();
        let spaces = [iroha_model_base::topology::DataSpaceId::new(space)];
        assert_eq!(binding.allowed_dataspaces, BTreeSet::from(spaces));
    }
    // The other words of the owner stay, also an old address in them.
    let note = inner(&mut row, &["metadata", "note"]).unwrap();
    assert_eq!(note.as_str(), Some(alice));
    // The second time nothing is left to do.
    let same = row.clone();
    let id = |text: &str| AccountId::parse_encoded(text).ok().map(|id| id.to_string());
    assert_eq!(usage_policy(&mut row, id), Ok(false));
    assert_eq!(row, same);
}

/// No free metadata of an owner can stop the conversion, except two names of one account, and
/// the original release has only one.
#[test]
fn a_definition_without_a_readable_usage_policy_stays_as_it_is() {
    let ledger = Ledger::new();
    let new = |old: &str| ledger.addresses.get(old).cloned();
    let alice = ledger.old("alice");
    let policy = |text: &str| {
        raw(&format!(
            r#"{{"metadata":{{"{ASSET_ISSUER_USAGE_POLICY_METADATA_KEY}":{text}}}}}"#
        ))
    };
    for row in [
        raw(r#"{"metadata":{}}"#),
        raw(r#"{"metadata":null}"#),
        raw("{}"),
        policy("null"),
        policy(r#""words""#),
        policy(r#"{"subject_bindings":["words"]}"#),
        policy(r#"{"subject_bindings":{}}"#),
        // Not one name moves if one of them is no account.
        restricted(&[alice, "somebody"]),
    ] {
        let mut same = row.clone();
        assert_eq!(usage_policy(&mut same, new), Ok(false));
        assert_eq!(same, row);
    }
    let one = |_: &str| Some("one".to_owned());
    let mut row = restricted(&[alice, ledger.old("bob")]);
    assert_eq!(usage_policy(&mut row, one), Err(1783));
}
