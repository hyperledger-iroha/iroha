//! Rows of the network's own offices, for tests: one of every kind that `account_rows` and
//! `native_rows` read, also of those that end with the cut.
//!
//! [`appointed`] works on the text of any old State, and on that of its converted State. Both
//! forms of a row come from one description, and only the accounts in it differ. Each encoded
//! row of the converted State must decode as its type of this release. The rows in the storage
//! keep the rules that the converter asks for. Nothing is signed.

use super::{
    network_accounts::OldAccount,
    old_stakes::decoded,
    open_acts::extended,
    stake_acts::joined,
    wire::{join, list},
    *,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_adoption_import::{decode_retired_literal, rekey_controller_id, retired_controller};
use iroha_core::sns::alias_auto_renew_storage_key;
use iroha_crypto::{Algorithm, Hash, KeyPair, blake3_256, numeric::XorQuantity, sha256};
use iroha_data_model::{
    account::{AccountController, recovery::AccountRecoveryRequest, rekey::AccountAlias},
    alias_setup::{AliasAutoRenewStateV1, AliasTargetV1, ResolvedDataSpaceV1},
    asset::{
        AssetDefinitionId,
        fi_link::{AssetFiLinkAttestationV1, AssetFiLinkV1, AssetFiTransferReceiptV1, AssetFiV1},
        retail_daily_limit::{
            RetailDailyActivationV1, RetailDailyLimitPolicyV1, RetailMonetaryPurposeV1,
        },
        uid::{AssetUidBindingV1, AssetUidDailyWindowV1, AssetUidPolicyV1},
        uid_enrollment::AssetUidSystemAccountV1,
    },
    events::data::sorafs::{SorafsReserveLedgerEvent, SorafsReserveLedgerEventKind},
    isi::{
        InstructionBox, asset_fi::TransferToLinkedFiV1,
        retail_daily_limit::RetailMonetaryMovementV1,
    },
    nexus::AxtAssetIncarnationV1,
    sccp::escrow::sccp_taira_xor_asset_definition_id,
    sns::{
        ACCOUNT_ALIAS_SUFFIX_ID, ControllerType, NameRecordV1, NameSelectorV1, NameStatus,
        SuffixFeeSplitV1, SuffixPolicyV1, SuffixStatus,
    },
    sorafs::{
        capacity::ProviderId,
        pin_registry::{PinResourceUsage, StorageClass},
        provider_admission::history::AdmissionHistoryRecordV1,
        reserve::{
            ReserveAppealRecordV1, ReserveAppealStatusV1, ReserveAuthorityPolicyV1,
            ReserveDuration, ReserveLifecycleStage, ReserveMovementKindV1, ReserveMovementRecordV1,
            ReserveMovementStatusV1, ReservePolicyV1, ReserveProviderAccountV1, ReserveTier,
            history::ReserveStateV1,
        },
    },
};
use iroha_model_base::{domain::DomainId, metadata::Metadata, topology::DataSpaceId};
use norito::{
    codec::Encode as _,
    core::{frame_bare_with_header_flags, header_flags::COMPACT_LEN},
};

const STORAGE: &str = "smart_contract_state";
const CLAIMS: &str = "faucet_claim_consumed_v1/";
/// The tables of guardians, storage providers and sponsors, with two smaller ones.
pub(super) const OFFICES: [&str; 14] = [
    "account_recovery_policies",
    "account_recovery_requests",
    "asset_metadata",
    "capacity_declarations",
    "fee_sponsor_budget_counters",
    "fee_sponsor_enrollments",
    "fee_sponsor_program_revisions",
    "fee_sponsor_programs",
    "fee_sponsor_vaults",
    "pin_manifests",
    "provider_ingest_completion_authorities",
    "provider_owners",
    "replication_orders",
    "tx_sequences",
];
/// The rows of the release in the storage that go on, and those that end.
pub(super) const CARRIED: usize = 27;
/// Those of them about the holders of an asset and about institutions.
pub(super) const HOLDERS: usize = 9;
pub(super) const ENDED: usize = 8;
/// Those that end and that the last block changed.
pub(super) const UNDONE: usize = 6;

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::sorafs_reserve::ReservePersistedEventV1")]
struct Event {
    sequence: u64,
    target_block_height: u64,
    event_index: u32,
    event: SorafsReserveLedgerEvent,
}

/// The private quota record stored by `iroha_core::da::quota`.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::da::quota::DaIngestQuotaUsageV1")]
struct Quota {
    version: u8,
    window: u64,
    count: u64,
    bytes: u64,
}

/// How one of the two releases writes the two accounts of these rows.
pub(super) struct Form {
    converted: bool,
    accounts: [(String, AccountId); 2],
}

pub(super) const OWNER: usize = 0;
pub(super) const OTHER: usize = 1;

pub(super) fn some(value: Vec<u8>) -> Vec<u8> {
    let mut bytes = vec![1];
    bytes.extend(join(&[value]));
    bytes
}

fn none() -> Vec<u8> {
    vec![0]
}

impl Form {
    pub(super) fn new(old: [&str; 2], converted: bool) -> Self {
        let accounts = old.map(|old| {
            let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).unwrap();
            let id = AccountId::from_id_bytes(rekey_controller_id(&retired).unwrap());
            (old.to_owned(), id)
        });
        Self {
            converted,
            accounts,
        }
    }

    pub(super) fn text(&self, who: usize) -> String {
        let (old, id) = &self.accounts[who];
        if self.converted {
            id.to_string()
        } else {
            old.clone()
        }
    }

    fn controller(&self, who: usize) -> AccountController {
        let old = &self.accounts[who].0;
        retired_controller(&decode_retired_literal(old, TAIRA_DISCRIMINANT).unwrap()).unwrap()
    }

    /// An encoded account.
    pub(super) fn account(&self, who: usize) -> Vec<u8> {
        if self.converted {
            self.accounts[who].1.encode()
        } else {
            self.controller(who).encode()
        }
    }

    /// The encoded bytes of an address.
    fn address(&self, who: usize) -> Vec<u8> {
        if self.converted {
            return self.account(who);
        }
        let old = &self.accounts[who].0;
        decode_retired_literal(old, TAIRA_DISCRIMINANT)
            .unwrap()
            .encode()
    }

    /// Both accounts in the order of a set. The old release sorted by the key and this one sorts
    /// by the ID, so it can differ.
    fn ordered(&self) -> [usize; 2] {
        let mut accounts = [OWNER, OTHER];
        if self.converted {
            accounts.sort_by_key(|who| self.accounts[*who].1.clone());
        } else {
            accounts.sort_by_key(|who| self.controller(*who));
        }
        accounts
    }

    /// The digest over the text of an address, as a step of a path.
    fn digest(&self, who: usize) -> String {
        hex::encode(Hash::new(self.text(who)).as_ref())
    }

    /// The digest over a framed account, as a step of a path.
    fn frame(&self, who: usize) -> String {
        let frame = if self.converted {
            norito::encode_canonical(&self.accounts[who].1)
        } else {
            norito::encode_canonical(&OldAccount(self.controller(who)))
        };
        hex::encode(blake3_256(frame.unwrap()))
    }

    /// A row without a frame.
    fn bare<T>(&self, members: &[Vec<u8>]) -> Vec<u8>
    where
        T: norito::SerializePayload + for<'de> norito::DeserializePayload<'de>,
    {
        let row = join(members);
        assert!(!self.converted || decoded::<T>(&row).is_some());
        row
    }

    fn framed<T>(&self, members: &[Vec<u8>]) -> Vec<u8>
    where
        T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
    {
        let row = frame_bare_with_header_flags::<T>(&join(members), COMPACT_LEN).unwrap();
        if self.converted {
            let limits = norito::canonical_decode_limits(row.len());
            let value: T = norito::decode_canonical_with_limits(&row, limits).unwrap();
            assert_eq!(norito::encode_canonical(&value).unwrap(), row);
        }
        row
    }
}

fn name(form: &Form) -> (String, Vec<u8>) {
    let selector = NameSelectorV1::new(ACCOUNT_ALIAS_SUFFIX_ID, "merchant").unwrap();
    let hash: [u8; 32] = selector.name_hash();
    let controller = join(&[
        ControllerType::Account.encode(),
        some(form.address(OTHER)),
        none(),
        Metadata::default().encode(),
    ]);
    let path = format!(
        "sns/records/{ACCOUNT_ALIAS_SUFFIX_ID}/{}",
        hex::encode(hash)
    );
    let row = form.bare::<NameRecordV1>(&[
        selector.encode(),
        // Derived struct fields of type [u8; 32] carry 32 raw bytes. A standalone
        // array encoding would also prefix the length of each byte.
        hash.to_vec(),
        form.account(OWNER),
        4_u64.encode(),
        list(&[controller]),
        NameStatus::Active.encode(),
        1_u8.encode(),
        10_u64.encode(),
        20_u64.encode(),
        30_u64.encode(),
        40_u64.encode(),
        Metadata::default().encode(),
        none(),
    ]);
    (path, row)
}

fn suffix(form: &Form) -> (String, Vec<u8>) {
    let reserved = join(&[
        "bank".to_owned().encode(),
        some(form.account(OTHER)),
        none(),
        String::new().encode(),
    ]);
    let split = SuffixFeeSplitV1 {
        treasury_bps: 10_000,
        steward_bps: 0,
        referral_max_bps: 0,
        escrow_bps: 0,
    };
    let row = form.bare::<SuffixPolicyV1>(&[
        ACCOUNT_ALIAS_SUFFIX_ID.encode(),
        "account".to_owned().encode(),
        form.account(OWNER),
        SuffixStatus::Active.encode(),
        1_u8.encode(),
        5_u8.encode(),
        30_u16.encode(),
        60_u16.encode(),
        0_u16.encode(),
        list(&[reserved]),
        sccp_taira_xor_asset_definition_id().to_string().encode(),
        list(&[]),
        split.encode(),
        form.account(OTHER),
        1_u16.encode(),
        Metadata::default().encode(),
    ]);
    (format!("sns/policies/{ACCOUNT_ALIAS_SUFFIX_ID}"), row)
}

fn renewal(form: &Form) -> (String, Vec<u8>) {
    let space = ResolvedDataSpaceV1::new("bank".parse().unwrap(), DataSpaceId::new(7));
    let target = AliasTargetV1::Dataspace(space);
    let path = alias_auto_renew_storage_key(&target).unwrap();
    let row = form.bare::<AliasAutoRenewStateV1>(&[
        1_u8.encode(),
        target.encode(),
        form.account(OTHER),
        1_u64.encode(),
        none(),
        0_u32.encode(),
        none(),
        none(),
    ]);
    (path.to_string(), row)
}

fn claim(form: &Form) -> (String, Vec<u8>) {
    let (account, request) = (form.account(OWNER), [9_u8; 32]);
    let domain: &[u8] = b"iroha.faucet.claim.consumed.key.v1\0";
    let digest = Hash::new([domain, &account, &request].concat());
    let row = join(&[
        1_u64.encode(),
        account,
        request.to_vec(),
        Hash::new("tx").encode(),
    ]);
    (format!("{CLAIMS}{}", hex::encode(digest.as_ref())), row)
}

/// The rules for the holders of an asset, and the institutions that may move it.
///
/// An account has one part for each asset: a holder, an account of the system, or an institution.
/// So there are three assets. Their owner chose the number of the person and the reference of
/// the bank account freely. Both are a digest of an old address here, and they must stay.
fn holders(form: &Form) -> [(String, Vec<u8>); HOLDERS] {
    let coin = sccp_taira_xor_asset_definition_id();
    let [till, wire] = ["till", "wire"].map(|name| {
        let domain = DomainId::try_new("bank", "universal").unwrap();
        AssetDefinitionId::derive_from_components(domain, name.parse().unwrap())
    });
    let step = |asset: &AssetDefinitionId| hex::encode(Hash::new(asset.to_string()).as_ref());
    let asset = step(&coin);
    let uid: [u8; 32] = sha256(form.accounts[OWNER].0.as_bytes());
    let reference: [u8; 32] = blake3_256(form.accounts[OTHER].0.as_bytes());
    let policy = form.framed::<AssetUidPolicyV1>(&[
        coin.encode(),
        uid.to_vec(),
        1_u64.encode(),
        list(&form.ordered().map(|who| form.account(who))),
        none(),
        AssetUidDailyWindowV1::UtcDay.encode(),
        none(),
        none(),
    ]);
    let binding = |who: usize| {
        let row = [coin.encode(), form.account(who), uid.to_vec()];
        let path = format!("asset_uid_binding_v1/{asset}/{}", form.digest(who));
        (path, form.framed::<AssetUidBindingV1>(&row))
    };
    let office = |asset: &AssetDefinitionId| {
        [
            asset.encode(),
            form.account(OTHER),
            1_u64.encode(),
            true.encode(),
        ]
    };
    let attestation = [
        wire.encode(),
        form.account(OWNER),
        form.account(OTHER),
        reference.to_vec(),
        1_u64.encode(),
        true.encode(),
    ];
    let link = [
        wire.encode(),
        form.account(OWNER),
        form.account(OTHER),
        reference.to_vec(),
        1_u64.encode(),
        1_u64.encode(),
        1_u64.encode(),
        true.encode(),
        none(),
        true.encode(),
        false.encode(),
    ];
    let payment = join(&[
        wire.encode(),
        form.account(OWNER),
        Quantity::from(3_u32).encode(),
        1_u64.encode(),
        1_u64.encode(),
    ]);
    // The old digest is a fact of the old network. Nothing compares it.
    let paid = if form.converted {
        let payment: TransferToLinkedFiV1 = decoded(&payment).unwrap();
        Hash::new(norito::encode_canonical(&InstructionBox::from(payment)).unwrap())
    } else {
        Hash::new("payment")
    };
    let call = Hash::new("call");
    let receipt = form.framed::<AssetFiTransferReceiptV1>(&[
        AxtAssetIncarnationV1::try_from_bytes(Hash::new("incarnation").into())
            .unwrap()
            .encode(),
        Hash::new("network").encode(),
        call.encode(),
        paid.encode(),
        payment,
        form.account(OWNER),
        none(),
        join(&office(&wire)),
        join(&attestation),
        join(&link),
        uid.to_vec(),
        1_u64.encode(),
        Hash::new("rules").encode(),
        5_u64.encode(),
        6_u64.encode(),
        0_u64.encode(),
    ]);
    let (owner, other) = (form.digest(OWNER), form.digest(OTHER));
    let (bank, reference) = (step(&wire), hex::encode(reference));
    [
        (
            format!("asset_uid_policy_v1/{asset}/{}", hex::encode(uid)),
            policy,
        ),
        binding(OWNER),
        binding(OTHER),
        (
            format!("asset_uid_system_v1/{}/{other}", step(&till)),
            form.framed::<AssetUidSystemAccountV1>(&office(&till)),
        ),
        (
            format!("asset_fi_v1/{bank}/{other}"),
            form.framed::<AssetFiV1>(&office(&wire)),
        ),
        (
            format!("asset_fi_link_attestation_v1/{bank}/{owner}/{other}/{reference}"),
            form.framed::<AssetFiLinkAttestationV1>(&attestation),
        ),
        (
            format!("asset_fi_link_v1/{bank}/{owner}"),
            form.framed::<AssetFiLinkV1>(&link),
        ),
        (
            format!(
                "sc/native/asset_fi_transfer_receipt_v1/{bank}/{owner}/{}/0",
                hex::encode(call.as_ref())
            ),
            receipt,
        ),
        // The value has the address of a contract and no account, so it is any frame here.
        (
            format!("asset_uid_reader_v1/{asset}/{owner}"),
            norito::encode_canonical(&coin).unwrap(),
        ),
    ]
}

/// The reserves of a storage provider. The digest of the rules covers four accounts.
fn reserves(form: &Form) -> Vec<(String, Vec<u8>)> {
    let provider = ProviderId::new([4; 32]);
    let rules = join(&[
        1_u8.encode(),
        1_u64.encode(),
        none(),
        ReservePolicyV1::default().encode(),
        sccp_taira_xor_asset_definition_id().encode(),
        form.account(OWNER),
        form.account(OTHER),
        form.account(OWNER),
        form.account(OWNER),
        7_u16.encode(),
        30_u16.encode(),
        XorQuantity::try_from_micro(1_000_000).unwrap().encode(),
        4_u32.encode(),
        2_u32.encode(),
    ]);
    let digest = if form.converted {
        let rules: ReserveAuthorityPolicyV1 = decoded(&rules).unwrap();
        rules.digest().unwrap()
    } else {
        [5; 32]
    };
    let nothing = || XorQuantity::try_from_micro(0).unwrap().encode();
    let record = join(&[rules, digest.to_vec(), form.account(OWNER), 5_u64.encode()]);
    let head = join(&[3_u64.encode(), 5_u64.encode(), 0_u32.encode()]);
    let terms = join(&[
        provider.encode(),
        form.account(OWNER),
        ReserveTier::TierA.encode(),
        StorageClass::Hot.encode(),
        ReserveDuration::Monthly.encode(),
        4_u64.encode(),
    ]);
    let account = form.framed::<ReserveProviderAccountV1>(&[
        terms,
        digest.to_vec(),
        1_u64.encode(),
        nothing(),
        nothing(),
        nothing(),
        nothing(),
        ReserveLifecycleStage::Active.encode(),
        0_u16.encode(),
        0_u32.encode(),
        0_u32.encode(),
        1_u64.encode(),
        1_u64.encode(),
        1_u64.encode(),
    ]);
    let movement = form.framed::<ReserveMovementRecordV1>(&[
        vec![8_u8; 32],
        provider.encode(),
        ReserveMovementKindV1::TopUp.encode(),
        nothing(),
        form.account(OWNER),
        1_u64.encode(),
        digest.to_vec(),
        ReserveMovementStatusV1::Approved.encode(),
        1_u64.encode(),
        some(form.account(OTHER)),
        some(2_u64.encode()),
        none(),
    ]);
    let appeal = form.framed::<ReserveAppealRecordV1>(&[
        vec![9_u8; 32],
        provider.encode(),
        form.account(OWNER),
        ReserveLifecycleStage::Active.encode(),
        // The provider and the judge chose their words, and one is an old address.
        form.accounts[OTHER].0.encode(),
        none(),
        1_u64.encode(),
        ReserveAppealStatusV1::Rejected.encode(),
        1_u64.encode(),
        some(form.account(OTHER)),
        some(2_u64.encode()),
        some("late".to_owned().encode()),
    ]);
    // One event under the rules in force, and one under rules that nobody has any more.
    let event = |sequence: u64, rules: [u8; 32]| {
        let event = join(&[
            SorafsReserveLedgerEventKind::PolicyActivated.encode(),
            none(),
            none(),
            rules.to_vec(),
            0_u64.encode(),
            none(),
            form.account(OTHER),
            77_u64.encode(),
        ]);
        let row = form.framed::<Event>(&[sequence.encode(), 5_u64.encode(), 0_u32.encode(), event]);
        (format!("sorafs_reserve_event_v1_{sequence:016x}"), row)
    };
    vec![
        (
            "sorafs_reserve_state_v1".to_owned(),
            form.framed::<ReserveStateV1>(&[record, head]),
        ),
        (
            format!("sorafs_reserve_provider_v1_{}", "04".repeat(32)),
            account,
        ),
        (
            format!("sorafs_reserve_movement_v1_{}", "08".repeat(32)),
            movement,
        ),
        (
            format!("sorafs_reserve_appeal_v1_{}", "09".repeat(32)),
            appeal,
        ),
        event(2, [1; 32]),
        event(3, digest),
    ]
}

/// A movement under a daily limit. A mint or a burn names no account.
fn movement(form: &Form, purpose: RetailMonetaryPurposeV1, account: Vec<u8>) -> (String, Vec<u8>) {
    let coin = sccp_taira_xor_asset_definition_id();
    let path = format!(
        "retail_day_monetary_operation_v1/{}",
        hex::encode(Hash::new(purpose.encode()).as_ref())
    );
    let row = form.framed::<RetailMonetaryMovementV1>(&[
        coin.encode(),
        purpose.encode(),
        account,
        Quantity::from(3_u32).encode(),
        vec![1_u8; 32],
    ]);
    (path, row)
}

/// The rules of a daily limit, the row that names them by a digest, and a mint.
fn retail(form: &Form) -> [(String, Vec<u8>); 3] {
    let coin = sccp_taira_xor_asset_definition_id();
    let space = DataSpaceId::new(7);
    let signer = KeyPair::from_seed(vec![21; 32], Algorithm::Ed25519);
    let rules = form.framed::<RetailDailyLimitPolicyV1>(&[
        coin.encode(),
        space.encode(),
        1_u64.encode(),
        Quantity::from(9_u32).encode(),
        form.account(OWNER),
        signer.public_key().encode(),
        form.account(OTHER),
        form.account(OWNER),
        list(&[]),
    ]);
    let digest: [u8; 32] = Hash::new(&rules).into();
    let start = form.framed::<RetailDailyActivationV1>(&[
        coin.encode(),
        space.encode(),
        digest.to_vec(),
        1_u64.encode(),
        2_u64.encode(),
    ]);
    let asset = hex::encode(Hash::new(coin.to_string()).as_ref());
    [
        (format!("retail_day_policy_v1/{asset}/7"), rules),
        (format!("retail_day_activation_v1/{asset}"), start),
        movement(form, RetailMonetaryPurposeV1::MintToReserve, none()),
    ]
}

fn admission(form: &Form) -> (String, Vec<u8>) {
    let row = form.framed::<AdmissionHistoryRecordV1>(&[
        vec![2_u8; 32],
        none(),
        1_u64.encode(),
        none(),
        5_u64.encode(),
        6_u64.encode(),
        some(form.account(OWNER)),
        false.encode(),
        vec![1_u8, 2].encode(),
    ]);
    let path = format!("sorafs/provider_admission/{}/head", "04".repeat(32));
    (path, row)
}

/// Every row in the storage that names an account, and one that names none.
fn storage(form: &Form) -> Vec<(String, Vec<u8>)> {
    // Only the paths change. Keep each counter's complete compact record in both images.
    let pins = norito::encode_canonical(&PinResourceUsage {
        manifest_count: 3,
        content_bytes: 1024,
    })
    .unwrap();
    let uploads = norito::encode_canonical(&Quota {
        version: 1,
        window: 1,
        count: 3,
        bytes: 1024,
    })
    .unwrap();
    let mut rows = vec![
        name(form),
        suffix(form),
        renewal(form),
        claim(form),
        admission(form),
        (
            format!("sorafs_pin_accounting_v1/authority/{}", form.frame(OWNER)),
            pins.clone(),
        ),
        (
            format!("da_ingest_quota_v1/authority/{}", form.frame(OTHER)),
            uploads,
        ),
        ("sorafs_pin_accounting_v1/global".to_owned(), pins),
        // The council signed these bytes. They are no journal of repairs.
        ("sorafs/repair/certificate".to_owned(), vec![4, 5]),
    ];
    rows.extend(holders(form));
    rows.extend(reserves(form));
    rows.extend(retail(form));
    assert_eq!(rows.len(), CARRIED);
    rows
}

/// What ends with the cut. These rows stand in the old State only.
///
/// A multisig proposal with one approval, a sealed transaction, the journal of repairs, two rows
/// about a sponsor's vault, a retail identity and a movement of its account, and the uploads of
/// an account that nothing names any more.
fn ended(form: &Form) -> [(String, Vec<u8>); ENDED] {
    let mut members = vec![Vec::new(); 8];
    members.push(99_u64.encode());
    members.push(list(&[form.account(OTHER)]));
    let proposal =
        frame_bare_with_header_flags::<OldAccount>(&join(&members), COMPACT_LEN).unwrap();
    let path = format!("multisig/proposal/{}/{}", form.text(OWNER), "cd".repeat(32));
    // Nothing in the other rows decides whether they end, so any bytes will do.
    let any = |path: &str| (format!("{path}{}", "ef".repeat(32)), vec![1, 2, 3]);
    let credit = some(form.account(OTHER));
    [
        (path, proposal),
        any("sealed_tx_commitment_"),
        any("sorafs_repair_task_"),
        any("pkdeploy_verified_fee_sponsor_vault_allocation_"),
        any("pkdeploy_fee_sponsor_vault_allocation_"),
        any("retail_day_identity_v1/"),
        movement(form, RetailMonetaryPurposeV1::CreditRetail, credit),
        any("da_ingest_quota_v1/authority/"),
    ]
}

/// The declared capacity of a provider, with its owner in the text of an encoded value.
fn declaration(form: &Form) -> String {
    let entry = |name: &str, text: String| join(&[join(&[name]), join(&[text])]);
    let mut members: Vec<Vec<u8>> = (0..9).map(|member| vec![member; 3]).collect();
    members.push(list(&[
        entry("sorafs.owner_account_id", form.text(OWNER)),
        entry("sorafs.storage_class", "hot".to_owned()),
    ]));
    let frame = frame_bare_with_header_flags::<OldAccount>(&join(&members), COMPACT_LEN);
    STANDARD.encode(frame.unwrap())
}

/// One row of each table in [`OFFICES`]. Only the members that matter are there.
fn tables(form: &Form) -> [(&'static str, String, String); 14] {
    let (owner, other) = (form.text(OWNER), form.text(OTHER));
    let coin = sccp_taira_xor_asset_definition_id();
    let label = AccountAlias::new(
        "boss".parse().unwrap(),
        Some("bank".parse().unwrap()),
        DataSpaceId::new(0),
    );
    let alias = json::to_json(&label).unwrap();
    let provider = "04".repeat(32);
    let program = format!(r#"{{"sponsor":"{owner}","name":"wallet"}}"#);
    let [first, second] = form.ordered().map(|who| form.text(who));
    let both = format!(r#"["{first}","{second}"]"#);
    let guardian = |account: &str| format!(r#"{{"account":"{account}","weight":1}}"#);
    let guardians = format!(
        r#"{{"guardians":[{},{}],"quorum":2,"timelock_ms":9}}"#,
        guardian(&other),
        guardian(&owner)
    );
    // The controller, generation and execution deadline stay the same. Only the
    // accounts and the order of the approvals depend on the release.
    let proposed = KeyPair::from_seed(vec![22; 32], Algorithm::Ed25519);
    let recovery = AccountRecoveryRequest::new(
        label,
        std::num::NonZeroU64::MIN,
        form.accounts[OWNER].1.clone(),
        AccountController::single(proposed.public_key().clone()),
        form.accounts[OTHER].1.clone(),
        10,
    );
    let mut request = json::to_value(&recovery).unwrap();
    let fields = request.as_object_mut().unwrap();
    *fields.get_mut("active_account_id_at_proposal").unwrap() = json::Value::String(owner.clone());
    *fields.get_mut("proposed_by").unwrap() = json::Value::String(other.clone());
    *fields.get_mut("approvals").unwrap() = json::from_str(&both).unwrap();
    let request = json::to_json(&request).unwrap();
    let capacity = format!(
        r#"{{"provider_id":["{provider}"],"declaration":"{}",
        "metadata":{{"sorafs.owner_account_id":"{owner}","sorafs.storage_class":"hot"}}}}"#,
        declaration(form)
    );
    // The author of a pin chose the words in its metadata, and one is an old address.
    let words = &form.accounts[OTHER].0;
    let pin = format!(
        r#"{{"submitted_by":"{owner}","metadata":{{"paid_by":"{words}"}},
        "payment":{{"paid_by":"{other}","treasury_account_id":"{owner}"}}}}"#
    );
    let signer = format!(r#"{{"provider_owner":"{owner}","completion_signer":"{other}"}}"#);
    let order = format!(
        r#"{{"issued_by":"{owner}","completions":[
        {{"completed_by":"{other}","completion_authority":{signer}}}]}}"#
    );
    let revision = format!(r#"{{"program_id":{program},"revision":1}}"#);
    let rules = format!(
        r#"{{"program_id":{program},"revision":1,"rules":[{{"id":"team","selectors":[
        {{"kind":"multisig","value":{{"account_ids":{both}}}}}]}}]}}"#
    );
    let vault = format!(r#"{{"program_id":{program},"asset_definition_id":"{coin}"}}"#);
    let enrollment = format!(r#"{{"program_id":{program},"beneficiary":"{other}"}}"#);
    let counter = format!(
        r#"{{"program_id":{program},"asset_definition_id":"{coin}","window":{{"kind":"beneficiary_epoch","value":{{"epoch":1,"beneficiary":"{other}"}}}}}}"#
    );
    let paid = format!(
        r#"{{"id":{program},"payout_account":"{other}","active_revision":1,
        "lifecycle":{{"state":"active","value":null}}}}"#
    );
    let with_key = |key: &str, rest: &str| format!(r#"{{"key":{key},{rest}}}"#);
    let spent = with_key(&counter, r#""spent":"0.5""#);
    let since = with_key(&enrollment, r#""enrolled_at_height":3"#);
    let held = with_key(&vault, r#""balance":"19.5""#);
    let note = format!(r#"{{"note":"{words}"}}"#);
    [
        ("account_recovery_policies", alias.clone(), guardians),
        ("account_recovery_requests", alias, request),
        ("asset_metadata", format!("{coin}#{owner}"), note),
        ("capacity_declarations", provider.clone(), capacity),
        ("fee_sponsor_budget_counters", counter, spent),
        ("fee_sponsor_enrollments", enrollment, since),
        ("fee_sponsor_program_revisions", revision, rules),
        ("fee_sponsor_programs", format!("{owner}/wallet"), paid),
        ("fee_sponsor_vaults", vault, held),
        ("pin_manifests", "05".repeat(32), pin),
        (
            "provider_ingest_completion_authorities",
            provider.clone(),
            signer,
        ),
        ("provider_owners", provider, format!(r#""{owner}""#)),
        ("replication_orders", "06".repeat(32), order),
        ("tx_sequences", owner, "11".to_owned()),
    ]
}

/// `state` after the offices of the network left one row of every kind, or the converted form
/// of that State if `converted`.
///
/// Both `accounts` are named by their old addresses. In the last block, each row in the storage
/// changed, and each row of the tables began. The same block also made three rows and removed
/// them again, so nothing was there before it and nothing is there now.
pub(super) fn appointed(
    state: &str,
    accounts: [&str; 2],
    last_block: bool,
    converted: bool,
) -> String {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let form = Form::new(accounts, converted);
    let mut members = parts(state).unwrap();
    let text = members.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    let mut put = |table: &'static str, key: &str, now: Option<&str>, before: Option<&str>| {
        let before = before.filter(|_| last_block);
        let text = extended(&world[table], key, now, before);
        world.insert(table, Cow::Owned(text));
    };
    for (table, key, row) in tables(&form) {
        put(table, &key, Some(&row), Some("null"));
    }
    let same = |row: &str| format!(r#"{{"value":{row}}}"#);
    for (path, row) in storage(&form) {
        let row = json::to_json(&row).unwrap();
        put(STORAGE, &path, Some(&row), Some(&same(&row)));
    }
    // The path of this one says nothing about an account, so it stays an empty change.
    put(STORAGE, "lc/today", None, Some("null"));
    if !converted {
        for (path, row) in ended(&form) {
            let row = json::to_json(&row).unwrap();
            let before = if path.starts_with("multisig/") {
                // The last block changed no multisig row, or the cut would refuse.
                None
            } else if path.starts_with("retail_day_identity") {
                Some("null".to_owned())
            } else {
                Some(same(&row))
            };
            put(STORAGE, &path, Some(&row), before.as_deref());
        }
        // Nobody can say whose digest is in these paths.
        for kind in ["asset_uid_binding_v1/ab/", CLAIMS] {
            let path = format!("{kind}{}", "0a".repeat(32));
            put(STORAGE, &path, None, Some("null"));
        }
    }
    let world = joined(&world);
    members.insert("world", Cow::Owned(world));
    joined(&members)
}
