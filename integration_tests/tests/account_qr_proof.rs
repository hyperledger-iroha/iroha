//! Account QR proof on four real validators (`specs/account_id_commitment.md` sections 8 and 10).
//!
//! Each proven account class is registered explicitly, funded, and then signs a real transfer
//! (single key: its own transaction; multisig: a member's proposal and another member's approval,
//! which execute the transfer as the multisig account). Before the network sees an account, every
//! key that acts for it must have the class's algorithm and public key length, so no class runs
//! with a key chosen by an SDK default. After the transfer is final, every peer must report the
//! same block at its height and the transaction as applied, the account, and both balances. The
//! account's QR code is then fetched from `GET /v1/explorer/accounts/{account_id}/qr` on every
//! peer, the bodies must be byte for byte identical, and two separate programs check them:
//! `scripts/account_qr_roundtrip.py --torii URL --account LITERAL` decodes the symbol back to the
//! exact UTF-8 bytes of the canonical literal, and `scripts/account_qr_vector_check.py` compares
//! the bodies with each other, requires level M, the capacity version and the network's sentinel,
//! and compares them with `fixtures/account/id_commitment_qr_vectors.json`.
//!
//! The account keys are the vector keys of section 10 wherever their private keys are public: V1
//! is RFC 8032 TEST 1, V4 is the ML-DSA-87 known-answer key of `fixtures/soranet_pq/pq_kat.json`,
//! and V6's members include the ML-DSA-65 known-answer key and a seed-derived fixture key.
//!
//! Set `ACCOUNT_QR_PROOF_EVIDENCE_DIR` to keep the evidence: `network.json` (every peer's Torii
//! and P2P endpoints), and per class `<class>-subject.json` (literal, lengths, key algorithms),
//! `<class>-finality.json` (transaction, height, block hash, per-peer applied status, balances),
//! the four route bodies, the two programs' output and `summary.txt`. A class that fails keeps
//! what it reached, so a route that cannot render the account still leaves its literal, its
//! finalized transfer and the route's answer. Set `ACCOUNT_QR_PROOF_CLASSES` (comma-separated
//! labels such as `ed25519,ml-dsa-65`) to run other classes than the proven ones, for example to
//! see how a class fails before the cutover.
use std::{
    fmt::Write as _,
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr, bail, ensure, eyre};
use integration_tests::{
    sandbox::{self, SerializedNetwork},
    sync::sumeragi_statuses_applied_through_commit,
};
use iroha::{
    crypto::{Algorithm, KeyPair, PrivateKey, PublicKey},
    data_model::{
        ValidationFail,
        account::{Account, AccountController, MultisigMember, MultisigPolicy},
        block::{consensus::SumeragiRootScope, decode_framed_signed_block},
        crypto_admission_policy::CryptoAdmissionPolicyV1,
        isi::{InstructionBox, Register, SetParameter, Transfer},
        parameter::Parameter,
        prelude::*,
        query::error::{FindError, QueryExecutionFail},
        transaction::FeePaymentIntent,
    },
    executor_data_model::isi::multisig::{
        DEFAULT_MULTISIG_TTL_MS, MultisigApprove, MultisigProposalId, MultisigProposalNonce,
        MultisigPropose, MultisigRegister, MultisigSpec,
    },
    query::QueryError,
};
use iroha_model_base::domain::DomainId;
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer, init_instruction_registry};
use iroha_test_samples::{ALICE_ID, BOB_ID};
use norito::json::Value;
use tokio::runtime::Runtime;

/// Classes the four-validator test proves end to end: every class, since the account-ID cutover
/// gave every account a 50-byte commitment, whose literal fits a QR code at about version 8.
const PROVEN_CLASSES: &[Class] = &Class::ALL;
/// Symbols after the sentinel of a commitment-layout literal: the 59 or 60 base-105 digits of the
/// 50 ID bytes and the six checksum symbols (`specs/account_id_commitment.md` section 2.4).
const COMMITMENT_PAYLOAD_SYMBOLS: core::ops::RangeInclusive<usize> = 65..=66;

/// RFC 8032 section 7.1 TEST 1 secret key; its public key is vector V1's.
const RFC8032_TEST1_SECRET: &str =
    "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
/// Seed of the ML-DSA-65 key `kotlin-fixture-gen multisig-accounts-v1` derives at index 4
/// (`[4, 0, 0, 0]` then 28 bytes `0xA5`), the second member of vector V6.
const FIXTURE_ML_DSA_SEED_INDEX: u8 = 4;
const FUNDING: u32 = 100;
const SIGNER_FUNDING: u32 = 10;
const TEST_NEXUS_LOCAL_STORAGE_BUDGET_BYTES: i64 = 1024 * 1024 * 1024;
const TRANSFERRED: u32 = 7;
const STATE_TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(200);
/// Chain discriminant of the configuration default, whose sentinel is the named `sora` (753).
const DEFAULT_CHAIN_DISCRIMINANT: u16 =
    iroha_config::parameters::defaults::common::CHAIN_DISCRIMINANT;
/// Chain discriminant of Taira (`specs/runbooks/sumeragi_taira_reset.md` section 4), 0x0171,
/// whose sentinel is the named `test`.
const TAIRA_CHAIN_DISCRIMINANT: u16 = 369;
/// The largest chain discriminant, whose sentinel `n65535` is the longest numeric one.
const LONGEST_NUMERIC_CHAIN_DISCRIMINANT: u16 = u16::MAX;
/// Selects the test network's chain discriminant (a decimal `u16`); unset, the network keeps
/// the configuration default. 369 proves the route under Taira's sentinel `test`, and 65535
/// under the numeric `n65535`; the QR vectors hold symbols under both.
const CHAIN_DISCRIMINANT_ENV: &str = "ACCOUNT_QR_PROOF_CHAIN_DISCRIMINANT";

/// The test network's chain discriminant: [`CHAIN_DISCRIMINANT_ENV`] when set, otherwise the
/// configuration default. Every peer and this test write literals under its sentinel.
fn network_chain_discriminant() -> Result<u16> {
    std::env::var(CHAIN_DISCRIMINANT_ENV).map_or(Ok(DEFAULT_CHAIN_DISCRIMINANT), |value| {
        value
            .trim()
            .parse()
            .map_err(|error| eyre!("{CHAIN_DISCRIMINANT_ENV}={value:?}: {error}"))
    })
}

/// The I105 sentinel of a chain discriminant, as the data model writes it.
fn i105_sentinel(discriminant: u16) -> String {
    let mut numeric = [0; 6];
    let sentinel =
        iroha::data_model::account::address::write_i105_sentinel(discriminant, &mut numeric);
    String::from_utf8(sentinel.to_vec()).expect("an I105 sentinel is ASCII")
}

/// The I105 sentinel of the test network's chain discriminant.
fn network_sentinel() -> Result<String> {
    network_chain_discriminant().map(i105_sentinel)
}

/// Whether `fixtures/account/id_commitment_qr_vectors.json` holds symbols under `sentinel`.
fn qr_vectors_cover(sentinel: &str) -> Result<bool> {
    let vectors = read_json("fixtures/account/id_commitment_qr_vectors.json")?;
    Ok(field(&vectors, "sentinels")?
        .as_array()
        .ok_or_else(|| eyre!("the QR vectors' sentinels are not a list"))?
        .iter()
        .any(|covered| covered.as_str() == Some(sentinel)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Ed25519,
    MlDsa65,
    MlDsa87,
    MlDsaMultisig,
}

impl Class {
    const ALL: [Self; 4] = [
        Self::Ed25519,
        Self::MlDsa65,
        Self::MlDsa87,
        Self::MlDsaMultisig,
    ];

    fn from_label(label: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|class| class.label() == label.trim())
            .ok_or_else(|| eyre!("unknown account class {label:?}"))
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Ed25519 => "ed25519",
            Self::MlDsa65 => "ml-dsa-65",
            Self::MlDsa87 => "ml-dsa-87",
            Self::MlDsaMultisig => "ml-dsa-multisig",
        }
    }

    /// The section 10 vector the account equals in the commitment layout, if any.
    const fn vector_case(self) -> Option<&'static str> {
        match self {
            Self::Ed25519 => Some("V1"),
            Self::MlDsa65 => None,
            Self::MlDsa87 => Some("V4"),
            Self::MlDsaMultisig => Some("V6"),
        }
    }

    /// The algorithm and public key length of every key that acts for an account of the class
    /// (each member's, for the multisig policy).
    const fn key_shape(self) -> (Algorithm, usize) {
        match self {
            Self::Ed25519 => (Algorithm::Ed25519, 32),
            Self::MlDsa65 | Self::MlDsaMultisig => (Algorithm::MlDsa, 1952),
            Self::MlDsa87 => (Algorithm::MlDsa87, 2592),
        }
    }
}

/// One signer: a single-key account and its key pair.
struct Signer {
    account: AccountId,
    key_pair: KeyPair,
}

impl Signer {
    fn new(key_pair: KeyPair) -> Self {
        Self {
            account: AccountId::new(key_pair.public_key().clone()),
            key_pair,
        }
    }
}

/// An account of one class with the keys that act for it.
struct Subject {
    class: Class,
    account: AccountId,
    /// Single key: the account itself. Multisig: the proposer, then the approver.
    signers: Vec<Signer>,
    policy: Option<MultisigPolicy>,
    /// The controller in the shape of a vector's `controller` object.
    controller: Value,
}

/// What a proven class leaves behind for the summary.
struct Evidence {
    class: Class,
    literal: String,
    height: u64,
    block_hash: String,
    roundtrip: String,
    vector_check: String,
}

fn repo_path(relative: &str) -> PathBuf {
    iroha_test_network::repo_root().join(relative)
}

fn read_json(relative: &str) -> Result<Value> {
    let text = std::fs::read_to_string(repo_path(relative))
        .wrap_err_with(|| format!("read {relative}"))?;
    norito::json::from_str(&text).map_err(|error| eyre!("parse {relative}: {error}"))
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .ok_or_else(|| eyre!("missing field {key}"))
}

fn text_field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    field(value, key)?
        .as_str()
        .ok_or_else(|| eyre!("field {key} is not text"))
}

/// The `controller` object of a section 10 vector.
fn vector_controller(vectors: &Value, case_id: &str) -> Result<Value> {
    field(vectors, "positive")?
        .as_array()
        .ok_or_else(|| eyre!("positive vectors are not a list"))?
        .iter()
        .find(|case| text_field(case, "case_id").ok() == Some(case_id))
        .ok_or_else(|| eyre!("no vector {case_id}"))
        .and_then(|case| field(case, "controller").cloned())
}

/// The known-answer secret key of one ML-DSA parameter set, chosen by public key length.
fn kat_key_pair(algorithm: Algorithm, public_key_bytes: usize) -> Result<KeyPair> {
    let kat = read_json("fixtures/soranet_pq/pq_kat.json")?;
    let entry = field(&kat, "mldsa")?
        .as_array()
        .ok_or_else(|| eyre!("ML-DSA known answers are not a list"))?
        .iter()
        .find(|entry| text_field(entry, "pk").is_ok_and(|pk| pk.len() == 2 * public_key_bytes))
        .ok_or_else(|| eyre!("no ML-DSA known answer with a {public_key_bytes}-byte key"))?;
    let secret = hex::decode(text_field(entry, "sk")?)?;
    let key_pair = KeyPair::from_private_key(PrivateKey::from_bytes(algorithm, &secret)?)?;
    ensure!(
        hex::encode(key_pair.public_key().to_bytes().1) == text_field(entry, "pk")?,
        "the {algorithm:?} known-answer secret key does not derive its public key"
    );
    Ok(key_pair)
}

fn ed25519_vector_key_pair() -> Result<KeyPair> {
    let secret = hex::decode(RFC8032_TEST1_SECRET)?;
    Ok(KeyPair::from_private_key(PrivateKey::from_bytes(
        Algorithm::Ed25519,
        &secret,
    )?)?)
}

fn fixture_ml_dsa_key_pair() -> Result<KeyPair> {
    let mut seed = vec![0xA5; 32];
    seed[..4].copy_from_slice(&u32::from(FIXTURE_ML_DSA_SEED_INDEX).to_le_bytes());
    Ok(KeyPair::try_from_seed(seed, Algorithm::MlDsa)?)
}

fn single_controller(algorithm: &str, public_key: &PublicKey) -> Value {
    let mut object = norito::json::Map::new();
    object.insert("kind".into(), Value::from("single"));
    object.insert("algorithm".into(), Value::from(algorithm));
    object.insert(
        "public_key_hex".into(),
        Value::from(hex::encode(public_key.to_bytes().1)),
    );
    Value::Object(object)
}

/// The V6 policy, read from the vectors, with the two members whose secret keys are public.
fn multisig_subject(vectors: &Value) -> Result<Subject> {
    let controller = vector_controller(vectors, "V6")?;
    let threshold = field(&controller, "threshold")?
        .as_u64()
        .ok_or_else(|| eyre!("V6 threshold"))?;
    let mut members = Vec::new();
    for member in field(&controller, "members")?
        .as_array()
        .ok_or_else(|| eyre!("V6 members"))?
    {
        ensure!(
            text_field(member, "algorithm")? == "ml-dsa",
            "V6 is an ML-DSA-65 policy"
        );
        let key = PublicKey::from_bytes(
            Algorithm::MlDsa,
            &hex::decode(text_field(member, "public_key_hex")?)?,
        )?;
        let weight = field(member, "weight")?
            .as_u64()
            .ok_or_else(|| eyre!("V6 weight"))?;
        members.push(MultisigMember::new(key, u16::try_from(weight)?)?);
    }
    let policy = MultisigPolicy::new(u16::try_from(threshold)?, members)?;
    let signers = vec![
        Signer::new(kat_key_pair(Algorithm::MlDsa, 1952)?),
        Signer::new(fixture_ml_dsa_key_pair()?),
    ];
    for signer in &signers {
        ensure!(
            policy
                .members()
                .iter()
                .any(|member| member.public_key() == signer.key_pair.public_key()),
            "every V6 signer is a member of the policy"
        );
    }
    Ok(Subject {
        class: Class::MlDsaMultisig,
        account: AccountId::new_multisig(policy.clone()),
        signers,
        policy: Some(policy),
        controller,
    })
}

fn subject(class: Class, vectors: &Value) -> Result<Subject> {
    let single = |key_pair: KeyPair, controller: Value| {
        let signer = Signer::new(key_pair);
        Subject {
            class,
            account: signer.account.clone(),
            signers: vec![signer],
            policy: None,
            controller,
        }
    };
    match class {
        Class::Ed25519 => Ok(single(
            ed25519_vector_key_pair()?,
            vector_controller(vectors, "V1")?,
        )),
        Class::MlDsa65 => {
            let key_pair = kat_key_pair(Algorithm::MlDsa, 1952)?;
            let controller = single_controller("ml-dsa", key_pair.public_key());
            Ok(single(key_pair, controller))
        }
        Class::MlDsa87 => Ok(single(
            kat_key_pair(Algorithm::MlDsa87, 2592)?,
            vector_controller(vectors, "V4")?,
        )),
        Class::MlDsaMultisig => multisig_subject(vectors),
    }
}

/// Require every key that acts for the subject to have the class's algorithm and public key
/// length: the signers' keys and, for a multisig account, every member of its policy. Returns
/// the keys as evidence (`role`, `algorithm`, `public_key_bytes`).
fn ensure_key_shape(subject: &Subject) -> Result<Value> {
    let (algorithm, length) = subject.class.key_shape();
    let mut keys: Vec<(&str, &PublicKey)> = subject
        .signers
        .iter()
        .map(|signer| ("signer", signer.key_pair.public_key()))
        .collect();
    if let Some(policy) = &subject.policy {
        keys.extend(
            policy
                .members()
                .iter()
                .map(|member| ("member", member.public_key())),
        );
    }
    ensure!(!keys.is_empty(), "{} has no key", subject.class.label());
    let mut evidence = Vec::new();
    for (role, key) in keys {
        let (found, bytes) = key.to_bytes();
        ensure!(
            found == algorithm && bytes.len() == length,
            "a {role} key of {} is {found} with {} bytes, not {algorithm} with {length}",
            subject.class.label(),
            bytes.len()
        );
        let mut object = norito::json::Map::new();
        object.insert("role".into(), Value::from(role));
        object.insert("algorithm".into(), Value::from(found.to_string()));
        object.insert("public_key_bytes".into(), Value::from(bytes.len() as u64));
        evidence.push(Value::Object(object));
    }
    Ok(Value::Array(evidence))
}

fn write_evidence(evidence: &Path, name: &str, value: &Value) -> Result<()> {
    let text =
        norito::json::to_string_pretty(value).map_err(|error| eyre!("render {name}: {error}"))?;
    std::fs::write(evidence.join(name), format!("{text}\n")).wrap_err_with(|| name.to_owned())
}

fn json_object(pairs: Vec<(&str, Value)>) -> Value {
    let mut object = norito::json::Map::new();
    for (key, value) in pairs {
        object.insert(key.into(), value);
    }
    Value::Object(object)
}

/// Every peer's endpoints, as the run used them.
fn network_evidence(network: &Network) -> Value {
    Value::Array(
        network
            .peers()
            .iter()
            .enumerate()
            .map(|(index, peer)| {
                json_object(vec![
                    ("peer", Value::from(index as u64)),
                    ("mnemonic", Value::from(peer.mnemonic())),
                    ("torii_url", Value::from(peer.torii_url())),
                    ("api_address", Value::from(peer.api_address().to_string())),
                    ("p2p_address", Value::from(peer.p2p_address().to_string())),
                ])
            })
            .collect(),
    )
}

/// The account's literal and keys, written before the network sees it.
fn subject_evidence(subject: &Subject, keys: Value) -> Result<Value> {
    let literal = subject.account.to_string();
    Ok(json_object(vec![
        ("class", Value::from(subject.class.label())),
        ("literal", Value::from(literal.as_str())),
        ("characters", Value::from(literal.chars().count() as u64)),
        ("utf8_bytes", Value::from(literal.len() as u64)),
        ("sentinel", Value::from(network_sentinel()?)),
        (
            "vector_case",
            subject.class.vector_case().map_or(Value::Null, Value::from),
        ),
        ("keys", keys),
        ("controller", subject.controller.clone()),
    ]))
}

fn fee_asset() -> Result<AssetDefinitionId> {
    Ok(iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?)
}

fn zero<T>() -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Debug,
{
    "0".parse().map_err(|error| eyre!("zero fee: {error:?}"))
}

fn zero_fee_builder(chain_discriminant: u16) -> Result<NetworkBuilder> {
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_sink_account_id = ALICE_ID.clone();
    fees.base_fee = zero()?;
    fees.per_byte_fee = zero()?;
    fees.per_instruction_fee = zero()?;
    fees.per_gas_unit_fee = zero()?;
    Ok(NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            fees.into_custom_parameter()
                .map_err(|error| eyre!("fee policy: {error:?}"))?,
        )))
        .with_config_layer(|layer| {
            layer.write(
                ["nexus", "storage", "local_budget_bytes"],
                TEST_NEXUS_LOCAL_STORAGE_BUDGET_BYTES,
            );
        })
        .with_config_layer(|layer| {
            if chain_discriminant != DEFAULT_CHAIN_DISCRIMINANT {
                layer.write("chain_discriminant", i64::from(chain_discriminant));
            }
        }))
}

fn intent() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), None)
}

fn wait_until(what: &str, mut ready: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + STATE_TIMEOUT;
    loop {
        let last = match ready() {
            Ok(true) => return Ok(()),
            Ok(false) => None,
            Err(error) => Some(error),
        };
        if Instant::now() >= deadline {
            return Err(match last {
                Some(error) => error.wrap_err(format!("{what}: not reached in {STATE_TIMEOUT:?}")),
                None => eyre!("{what}: not reached in {STATE_TIMEOUT:?}"),
            });
        }
        std::thread::sleep(POLL);
    }
}

fn account_exists(peer: &NetworkPeer, account: &AccountId) -> Result<bool> {
    let observed = peer
        .client()
        .client()
        .query_single(FindAccountById::new(account.clone()));
    checked_account(account, observed)
}

// Only the exact public missing-account response permits registration.
fn checked_account(account: &AccountId, observed: Result<Account, QueryError>) -> Result<bool> {
    match observed {
        Ok(found) => {
            ensure!(found.id() == account, "the peer returned another account");
            Ok(true)
        }
        Err(QueryError::Http {
            status,
            code,
            message,
        }) if status == 404
            && code == "query_validation_failed"
            && message == FindError::Account(account.clone()).to_string() =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

fn balance(peer: &NetworkPeer, account: &AccountId) -> Result<Quantity> {
    let asset = AssetId::new(fee_asset()?, account.clone());
    let observed = peer
        .client()
        .client()
        .query_single(FindAssetById::new(asset.clone()));
    checked_balance(&asset, observed)
}

// An absent recipient asset may be a genuine zero before the first transfer.
// A different identity or failed query cannot establish a balance.
fn checked_balance(asset: &AssetId, observed: Result<Asset, QueryError>) -> Result<Quantity> {
    match observed {
        Ok(found) if found.id() == asset => Ok(found.value().clone()),
        Ok(_) => Err(eyre!("the peer returned another asset")),
        Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(missing),
        )))) if missing.as_ref() == asset => Ok(Quantity::zero()),
        Err(error) => Err(error.into()),
    }
}

#[test]
fn qr_proof_requires_identity_bound_query_results() -> Result<()> {
    let absent = |id: &AccountId| QueryError::Http {
        status: reqwest::StatusCode::NOT_FOUND,
        code: "query_validation_failed".to_owned(),
        message: FindError::Account(id.clone()).to_string(),
    };
    assert!(!checked_account(&ALICE_ID, Err(absent(&ALICE_ID)))?);
    assert!(checked_account(&ALICE_ID, Err(absent(&BOB_ID))).is_err());
    assert!(checked_account(&ALICE_ID, Err(QueryError::Other(eyre!("read failed")))).is_err());

    let alice = AssetId::new(fee_asset()?, ALICE_ID.clone());
    let bob = AssetId::new(fee_asset()?, BOB_ID.clone());
    let missing = |id: &AssetId| {
        QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(Box::new(id.clone())),
        )))
    };
    assert_eq!(
        checked_balance(&alice, Ok(Asset::new(alice.clone(), FUNDING)))?,
        Quantity::from(FUNDING)
    );
    assert_eq!(
        checked_balance(&alice, Err(missing(&alice)))?,
        Quantity::zero()
    );
    assert!(checked_balance(&alice, Err(missing(&bob))).is_err());
    assert!(checked_balance(&alice, Ok(Asset::new(bob, FUNDING))).is_err());
    assert!(checked_balance(&alice, Err(absent(&ALICE_ID))).is_err());
    assert!(checked_balance(&alice, Err(QueryError::Other(eyre!("read failed")))).is_err());
    Ok(())
}

/// ML-DSA-87 is outside the test network's genesis crypto policy; Alice, who may set
/// parameters, admits it through an ordinary committed transaction.
fn admit_ml_dsa_87(network: &Network) -> Result<()> {
    let mut algorithms = vec![
        Algorithm::Ed25519,
        Algorithm::Secp256k1,
        Algorithm::BlsNormal,
        Algorithm::MlDsa,
        Algorithm::MlDsa87,
    ];
    algorithms.sort();
    let policy = CryptoAdmissionPolicyV1::new(algorithms)
        .map_err(|error| eyre!("crypto policy: {error:?}"))?
        .into_parameter()
        .map_err(|error| eyre!("crypto policy parameter: {error:?}"))?;
    network.peers()[0]
        .client()
        .submit(SetParameter::new(policy), intent())
        .wrap_err("admit ML-DSA-87 through the crypto admission policy")?;
    Ok(())
}

fn register_single(peer: &NetworkPeer, key: &PublicKey) -> Result<()> {
    let account = AccountId::new(key.clone());
    if account_exists(peer, &account)? {
        return Ok(());
    }
    // The registration reveals the key, so the controller record exists before the
    // account first signs (`specs/account_id_commitment.md` section 7.3).
    let account =
        Account::new(account).with_controller(Some(AccountController::single(key.clone())));
    peer.client()
        .submit(Register::account(account), intent())
        .wrap_err("register the single-key account")?;
    Ok(())
}

fn register(network: &Network, subject: &Subject) -> Result<()> {
    let peer = &network.peers()[0];
    match &subject.policy {
        None => register_single(peer, subject.signers[0].key_pair.public_key()),
        Some(policy) => {
            // Every member, including the one whose secret key is not public, is registered
            // explicitly before the policy that names it.
            for member in policy.members() {
                register_single(peer, member.public_key())?;
            }
            let spec = MultisigSpec::new(
                policy.clone(),
                NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("non-zero TTL"),
            );
            let domain = DomainId::try_new("wonderland", "universal")
                .map_err(|error| eyre!("home domain: {error:?}"))?;
            let register = MultisigRegister::from_spec(domain, spec);
            ensure!(
                register.account == subject.account,
                "the registration names the policy's account"
            );
            peer.client()
                .submit::<InstructionBox>(register.into(), intent())
                .wrap_err("register the multisig account")?;
            Ok(())
        }
    }
}

/// Submit the transfer the account signs, returning the submitting peer's index and the hash of
/// the transaction that executes it.
fn transfer(network: &Network, subject: &Subject) -> Result<(usize, HashOf<SignedTransaction>)> {
    let asset = AssetId::new(fee_asset()?, subject.account.clone());
    let transfer: InstructionBox =
        Transfer::asset_quantity(asset, TRANSFERRED, BOB_ID.clone()).into();
    match &subject.policy {
        None => {
            let peer = &network.peers()[1];
            let signer = &subject.signers[0];
            let hash = peer
                .client_for(&signer.account, signer.key_pair.private_key().clone())
                .submit(transfer, intent())
                .wrap_err("the account signs its transfer")?;
            Ok((1, hash))
        }
        Some(_) => {
            let instructions = vec![transfer];
            let nonce = MultisigProposalNonce::new([0x51; 32])
                .map_err(|error| eyre!("proposal nonce: {error:?}"))?;
            let proposer = &subject.signers[0];
            let proposer_client = network.peers()[1]
                .client_for(&proposer.account, proposer.key_pair.private_key().clone());
            let proposal_id = MultisigProposalId::derive(
                proposer_client.client().network_id(),
                &subject.account,
                &nonce,
            );
            proposer_client
                .submit::<InstructionBox>(
                    MultisigPropose::new(
                        subject.account.clone(),
                        nonce,
                        instructions.clone(),
                        None,
                    )
                    .into(),
                    intent(),
                )
                .wrap_err("a member proposes the transfer")?;
            let approver = &subject.signers[1];
            let hash = network.peers()[2]
                .client_for(&approver.account, approver.key_pair.private_key().clone())
                .submit::<InstructionBox>(
                    MultisigApprove::new(
                        subject.account.clone(),
                        proposal_id,
                        HashOf::new(&instructions),
                    )
                    .into(),
                    intent(),
                )
                .wrap_err("another member approves, which executes the transfer")?;
            Ok((2, hash))
        }
    }
}

/// Where the transfer was finalized, as every peer reported it.
struct Finality {
    height: u64,
    block_hash: String,
    /// Each peer's own (local-scope) status read of the transaction: the height it reports as
    /// `Applied`, when the status carries one.
    applied_heights: Vec<Option<u64>>,
}

/// Wait until every peer committed the transaction's block, then require all four to report the
/// same block at its height and, each in its own local status, the transaction as applied.
fn finalized_everywhere(
    network: &Network,
    submitter: usize,
    hash: &HashOf<SignedTransaction>,
) -> Result<Finality> {
    let (height, block_hash) = same_block_everywhere(network, submitter, hash)?;
    let mut applied_heights = Vec::new();
    for (index, peer) in network.peers().iter().enumerate() {
        let outcome = peer
            .client()
            .wait_for_transaction_applied_local(
                *hash,
                iroha::client::TransactionWaitOptions {
                    timeout: STATE_TIMEOUT,
                    poll_interval: POLL,
                },
            )
            .wrap_err_with(|| format!("peer {index} reports the transaction as applied"))?;
        ensure!(
            outcome.block_height.is_none_or(|applied| applied == height),
            "peer {index} reports the transaction applied at height {:?}, not {height}",
            outcome.block_height
        );
        applied_heights.push(outcome.block_height);
    }
    Ok(Finality {
        height,
        block_hash,
        applied_heights,
    })
}

/// Require all four peers to report the same block at the height of the block that holds the
/// transaction. Returns the height and the block hash.
fn same_block_everywhere(
    network: &Network,
    submitter: usize,
    hash: &HashOf<SignedTransaction>,
) -> Result<(u64, String)> {
    let tip = network.peers()[submitter]
        .client()
        .client()
        .get_sumeragi_status()?
        .committed_height;
    // A CommitQC can precede publication of the block in the peer's State.
    // Wait for application before asking for proofs. A missing proof after
    // this barrier is still an error, including a missing certificate.
    let deadline = Instant::now() + STATE_TIMEOUT;
    loop {
        let statuses: Vec<_> = network
            .peers()
            .iter()
            .map(|peer| peer.client().client().get_sumeragi_status())
            .collect();
        if sumeragi_statuses_applied_through_commit(&statuses, tip)? {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "peers did not apply the committed tip at or above {tip} in {STATE_TIMEOUT:?}: {statuses:?}"
        );
        std::thread::sleep(POLL);
    }
    let block_at = |peer: &NetworkPeer, height: u64| -> Result<SignedBlock> {
        let proof = peer.client().client().get_sumeragi_finality_proof(
            NonZeroU64::new(height).ok_or_else(|| eyre!("height 0"))?,
            SumeragiRootScope::Global,
        )?;
        let block = decode_framed_signed_block(&proof.block_wire)
            .map_err(|error| eyre!("decode the finalized block at {height}: {error:?}"))?;
        ensure!(
            block.header() == proof.block_header,
            "the proof's header differs from its block at {height}"
        );
        Ok(block)
    };
    let mut height = tip;
    let reference = loop {
        let block = block_at(&network.peers()[submitter], height)?;
        if block.external_transactions().any(|tx| tx.hash() == *hash) {
            break block;
        }
        ensure!(
            height > 1 && tip - height < 8,
            "no block up to height {tip} holds the transfer"
        );
        height -= 1;
    };
    for (index, peer) in network.peers().iter().enumerate() {
        let block = block_at(peer, height)?;
        ensure!(
            block.hash() == reference.hash() && block.header() == reference.header(),
            "peer {index} finalized another block at height {height}"
        );
    }
    Ok((height, reference.hash().to_string()))
}

/// Balances of the account and of the transfer's recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Balances {
    account: Quantity,
    bob: Quantity,
}

/// Every peer reports every account and the given balances.
fn every_peer_agrees(
    network: &Network,
    accounts: &[&AccountId],
    subject: &AccountId,
    expected: &Balances,
    what: &str,
) -> Result<()> {
    for (index, peer) in network.peers().iter().enumerate() {
        wait_until(&format!("peer {index} {what}"), || {
            for account in accounts {
                if !account_exists(peer, account)? {
                    return Ok(false);
                }
            }
            Ok(balance(peer, subject)? == expected.account
                && balance(peer, &BOB_ID)? == expected.bob)
        })?;
    }
    Ok(())
}

fn fund(network: &Network, subject: &Subject) -> Result<Balances> {
    let source = AssetId::new(fee_asset()?, ALICE_ID.clone());
    let mut transfers = vec![Transfer::asset_quantity(
        source.clone(),
        FUNDING,
        subject.account.clone(),
    )];
    if subject.policy.is_some() {
        for signer in &subject.signers {
            transfers.push(Transfer::asset_quantity(
                source.clone(),
                SIGNER_FUNDING,
                signer.account.clone(),
            ));
        }
    }
    let peer = &network.peers()[0];
    peer.client()
        .submit_all(transfers, intent())
        .wrap_err("fund the account")?;
    Ok(Balances {
        account: balance(peer, &subject.account)?,
        bob: balance(peer, &BOB_ID)?,
    })
}

/// One peer's answer to the account QR route.
struct QrAnswer {
    status: u16,
    body: Vec<u8>,
}

fn fetch_qr(rt: &Runtime, peer: &NetworkPeer, literal: &str) -> Result<QrAnswer> {
    let mut url = reqwest::Url::parse(&peer.torii_url())?;
    url.path_segments_mut()
        .map_err(|()| eyre!("Torii URL cannot carry a path"))?
        .pop_if_empty()
        .extend(["v1", "explorer", "accounts", literal, "qr"]);
    rt.block_on(async {
        let response = reqwest::Client::new()
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.bytes().await?.to_vec();
        Ok::<_, eyre::Report>(QrAnswer { status, body })
    })
}

/// One program run: whether it succeeded, and its standard output and error, trimmed.
struct ProgramRun {
    success: bool,
    stdout: String,
    stderr: String,
}

fn run_python(arguments: &[&str]) -> Result<ProgramRun> {
    // Native CPython installs python.exe on Windows. Isolated mode ignores
    // PYTHONUTF8, so request UTF-8 explicitly for the non-ASCII account text.
    let interpreter = if cfg!(windows) {
        "python.exe"
    } else {
        "python3"
    };
    let output = Command::new(interpreter)
        .args(["-I", "-X", "utf8"])
        .args(arguments)
        .current_dir(iroha_test_network::repo_root())
        .output()
        .wrap_err_with(|| format!("run {interpreter}"))?;
    Ok(ProgramRun {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    })
}

#[test]
fn isolated_python_preserves_unicode_account_arguments() {
    let literal = "いろは";
    let output = run_python(&[
        "-c",
        "import sys; assert sys.flags.isolated; print(sys.argv[1])",
        literal,
    ])
    .expect("run the isolated QR reader interpreter");
    assert!(output.success, "{}", output.stderr);
    assert_eq!(output.stdout, literal);
}

fn python(arguments: &[&str]) -> Result<String> {
    let run = run_python(arguments)?;
    ensure!(
        run.success,
        "{} failed: {} {}",
        arguments[0],
        run.stdout,
        run.stderr
    );
    Ok(run.stdout)
}

/// Fetch the account's QR code from every peer and check it with the two programs.
///
/// Every peer's body is kept, whatever its status. When a peer does not answer 200, the
/// independent reader still runs against the route, so the evidence shows what it reports for
/// an account the route cannot render, and the class then fails with the peer's answer.
fn prove_qr(
    rt: &Runtime,
    network: &Network,
    subject: &Subject,
    evidence: &Path,
) -> Result<(String, String, String)> {
    let literal = subject.account.to_string();
    let label = subject.class.label();
    let script = repo_path("scripts/account_qr_roundtrip.py");
    let script = script.to_str().ok_or_else(|| eyre!("script path"))?;
    let mut responses = Vec::new();
    let mut refusal = None;
    for (index, peer) in network.peers().iter().enumerate() {
        let answer = fetch_qr(rt, peer, &literal)?;
        let path = evidence.join(format!("{label}-peer{index}.json"));
        std::fs::write(&path, &answer.body)?;
        std::fs::write(
            evidence.join(format!("{label}-peer{index}.status")),
            format!("{}\n", answer.status),
        )?;
        if answer.status != 200 && refusal.is_none() {
            refusal = Some(format!(
                "peer {index} answered HTTP {} for a literal of {} characters and {} UTF-8 bytes: {}",
                answer.status,
                literal.chars().count(),
                literal.len(),
                String::from_utf8_lossy(&answer.body)
            ));
        }
        responses.push(path);
    }
    if let Some(refusal) = refusal {
        let reader = run_python(&[
            script,
            "--torii",
            &network.peers()[3].torii_url(),
            "--account",
            &literal,
        ])?;
        std::fs::write(
            evidence.join(format!("{label}-programs.txt")),
            format!(
                "account_qr_roundtrip.py --torii (peer 3) success={}\nstdout: {}\nstderr: {}\n",
                reader.success, reader.stdout, reader.stderr
            ),
        )?;
        bail!("{refusal}");
    }
    let body: Value = norito::json::from_slice(&std::fs::read(&responses[0])?)
        .map_err(|error| eyre!("QR body: {error}"))?;
    ensure!(
        text_field(&body, "literal")? == literal && text_field(&body, "canonical_id")? == literal,
        "the route answered for another literal"
    );
    ensure!(
        text_field(&body, "error_correction")? == "M",
        "the route reports a level other than M"
    );
    let discriminant = network_chain_discriminant()?;
    ensure!(
        field(&body, "network_prefix")?.as_u64() == Some(u64::from(discriminant)),
        "the route reports another network prefix than the network's {discriminant}"
    );
    let sentinel = i105_sentinel(discriminant);
    let payload = literal.strip_prefix(&sentinel).ok_or_else(|| {
        eyre!("the literal does not start with the network's sentinel {sentinel:?}")
    })?;
    ensure!(
        COMMITMENT_PAYLOAD_SYMBOLS.contains(&payload.chars().count()),
        "the literal has {} symbols after its sentinel, outside the commitment layout's \
         {COMMITMENT_PAYLOAD_SYMBOLS:?}",
        payload.chars().count()
    );
    let reported = field(&body, "qr_version")?
        .as_u64()
        .ok_or_else(|| eyre!("qr_version"))?;
    let roundtrip = python(&[
        script,
        "--torii",
        &network.peers()[3].torii_url(),
        "--account",
        &literal,
    ])?;
    ensure!(
        roundtrip.starts_with(&format!("ok: version {reported}, level M, ")),
        "the independent reader disagrees with the reported version or level: {roundtrip}"
    );
    let controller_path = evidence.join(format!("{}-controller.json", subject.class.label()));
    std::fs::write(
        &controller_path,
        norito::json::to_string(&subject.controller)
            .map_err(|error| eyre!("controller JSON: {error}"))?,
    )?;
    let check_script = repo_path("scripts/account_qr_vector_check.py");
    let mut arguments: Vec<String> = vec![
        check_script
            .to_str()
            .ok_or_else(|| eyre!("script path"))?
            .to_owned(),
    ];
    for path in &responses {
        arguments.push("--response".to_owned());
        arguments.push(path.to_str().ok_or_else(|| eyre!("path"))?.to_owned());
    }
    // The controller check recomputes the commitment under any sentinel; the vector comparison
    // needs a sentinel the QR vectors hold (named `sora`, `test`, `dev`; numeric `n1`, `n65535`).
    let case = match subject.class.vector_case() {
        Some(case) if qr_vectors_cover(&sentinel)? => Some(case),
        _ => None,
    };
    if let Some(case_id) = case {
        arguments.push("--case".to_owned());
        arguments.push(case_id.to_owned());
    }
    arguments.push("--expect-controller".to_owned());
    arguments.push(
        controller_path
            .to_str()
            .ok_or_else(|| eyre!("path"))?
            .to_owned(),
    );
    arguments.push("--expect-sentinel".to_owned());
    arguments.push(sentinel.clone());
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let vector_check = python(&arguments)?;
    ensure!(
        vector_check.contains(&format!("; sentinel {sentinel}; ")),
        "the vector check names another sentinel than {sentinel:?}: {vector_check}"
    );
    ensure!(
        vector_check.contains("commitment of the expected"),
        "the vector check did not recompute the commitment: {vector_check}"
    );
    if let Some(case_id) = case {
        ensure!(
            vector_check.contains(&format!("equals vector {case_id}/{sentinel}")),
            "the vector check did not compare with the {case_id}/{sentinel} symbol: {vector_check}"
        );
    }
    std::fs::write(
        evidence.join(format!("{}-programs.txt", subject.class.label())),
        format!("{roundtrip}\n{vector_check}\n"),
    )?;
    Ok((literal, roundtrip, vector_check))
}

fn prove_class(
    rt: &Runtime,
    network: &Network,
    subject: &Subject,
    evidence: &Path,
) -> Result<Evidence> {
    let label = subject.class.label();
    let keys = ensure_key_shape(subject).wrap_err("key algorithms")?;
    write_evidence(
        evidence,
        &format!("{label}-subject.json"),
        &subject_evidence(subject, keys)?,
    )?;
    register(network, subject).wrap_err("explicit registration")?;
    let before = fund(network, subject)?;
    let mut accounts = vec![&subject.account];
    accounts.extend(subject.signers.iter().map(|signer| &signer.account));
    every_peer_agrees(
        network,
        &accounts,
        &subject.account,
        &before,
        "applies the registration and funding",
    )?;
    let (submitter, hash) = transfer(network, subject).wrap_err("signed transfer")?;
    let Finality {
        height,
        block_hash,
        applied_heights,
    } = finalized_everywhere(network, submitter, &hash).wrap_err("finality on four peers")?;
    let after = Balances {
        account: before
            .account
            .checked_sub(&Quantity::from(TRANSFERRED))
            .map_err(|error| eyre!("the account's balance: {error:?}"))?,
        bob: before
            .bob
            .checked_add(&Quantity::from(TRANSFERRED))
            .map_err(|error| eyre!("Bob's balance: {error:?}"))?,
    };
    every_peer_agrees(
        network,
        &accounts,
        &subject.account,
        &after,
        "applies the transfer",
    )
    .wrap_err("state on four peers")?;
    let balances = |balances: &Balances| {
        json_object(vec![
            ("account", Value::from(balances.account.to_string())),
            ("bob", Value::from(balances.bob.to_string())),
        ])
    };
    write_evidence(
        evidence,
        &format!("{label}-finality.json"),
        &json_object(vec![
            ("transaction_hash", Value::from(hash.to_string())),
            ("submitted_to_peer", Value::from(submitter as u64)),
            ("height", Value::from(height)),
            ("block_hash", Value::from(block_hash.as_str())),
            ("peers_with_this_block", Value::from(4_u64)),
            (
                "applied_heights_by_peer",
                Value::Array(
                    applied_heights
                        .iter()
                        .map(|applied| applied.map_or(Value::Null, Value::from))
                        .collect(),
                ),
            ),
            ("balances_before", balances(&before)),
            ("balances_after_on_every_peer", balances(&after)),
        ]),
    )?;
    let (literal, roundtrip, vector_check) =
        prove_qr(rt, network, subject, evidence).wrap_err("QR route")?;
    Ok(Evidence {
        class: subject.class,
        literal,
        height,
        block_hash,
        roundtrip,
        vector_check,
    })
}

fn start(context: &str, chain_discriminant: u16) -> Result<(SerializedNetwork, Runtime)> {
    init_instruction_registry();
    sandbox::start_network_blocking_or_skip(zero_fee_builder(chain_discriminant)?, context)?
        .ok_or_else(|| eyre!("{context} needs a real four-validator network and cannot skip"))
}

/// Run every proven class on one network. A class that fails is reported with the step it
/// failed in, and the remaining classes still run, so one run shows every class's outcome.
fn prove(classes: &[Class], context: &str) -> Result<()> {
    let chain_discriminant = network_chain_discriminant()?;
    // This thread renders every literal the test sends or compares (the route path, the
    // expected body) under the network's sentinel.
    let _literals =
        iroha::data_model::account::address::ChainDiscriminantGuard::enter(chain_discriminant);
    let vectors = read_json("fixtures/account/id_commitment_vectors.json")?;
    let subjects = classes
        .iter()
        .map(|class| subject(*class, &vectors))
        .collect::<Result<Vec<_>>>()?;
    let kept = std::env::var_os("ACCOUNT_QR_PROOF_EVIDENCE_DIR").map(PathBuf::from);
    let scratch = tempfile::tempdir()?;
    let evidence = kept.unwrap_or_else(|| scratch.path().to_path_buf());
    std::fs::create_dir_all(&evidence)?;
    let (network, rt) = start(context, chain_discriminant)?;
    let result = (|| -> Result<String> {
        ensure!(
            network.peers().len() == 4,
            "the proof runs on exactly four validators"
        );
        write_evidence(&evidence, "network.json", &network_evidence(&network))?;
        if classes.contains(&Class::MlDsa87) {
            admit_ml_dsa_87(&network)?;
        }
        let mut report = String::new();
        let mut failed = 0;
        for subject in &subjects {
            let literal = subject.account.to_string();
            match prove_class(&rt, &network, subject, &evidence) {
                Ok(proof) => writeln!(
                    report,
                    "PASS {}: {} characters, {} UTF-8 bytes; block {} at height {} on 4 peers; \
                     {}; {}",
                    proof.class.label(),
                    proof.literal.chars().count(),
                    proof.literal.len(),
                    proof.block_hash,
                    proof.height,
                    proof.roundtrip,
                    proof.vector_check
                )?,
                Err(error) => {
                    failed += 1;
                    writeln!(
                        report,
                        "FAIL {}: literal of {} characters, {} UTF-8 bytes: {error:#}",
                        subject.class.label(),
                        literal.chars().count(),
                        literal.len()
                    )?;
                }
            }
        }
        std::fs::write(evidence.join("summary.txt"), &report)?;
        eprintln!("{report}evidence: {}", evidence.display());
        if failed > 0 {
            bail!("{failed} of {} classes failed:\n{report}", subjects.len());
        }
        Ok(report)
    })();
    network.shutdown_blocking();
    drop(rt);
    result.map(|_| ())
}

/// The key material is the vector keys': V1's and V4's keys and V6's policy, with the secret keys
/// of RFC 8032, the ML-DSA known answers and the seed-derived fixture key.
#[test]
fn account_classes_use_the_vector_keys() -> Result<()> {
    let vectors = read_json("fixtures/account/id_commitment_vectors.json")?;
    for class in Class::ALL {
        let subject = subject(class, &vectors)?;
        assert_eq!(subject.class, class);
        if let Some(case_id) = class.vector_case() {
            assert_eq!(
                subject.controller,
                vector_controller(&vectors, case_id)?,
                "{case_id}"
            );
        }
        match &subject.policy {
            None => {
                assert_eq!(subject.signers.len(), 1);
                let key = subject.signers[0].key_pair.public_key();
                assert_eq!(subject.account, AccountId::new(key.clone()));
                assert_eq!(
                    text_field(&subject.controller, "public_key_hex")?,
                    hex::encode(key.to_bytes().1)
                );
            }
            Some(policy) => {
                assert_eq!(subject.account, AccountId::new_multisig(policy.clone()));
                assert_eq!(policy.threshold(), 2);
                assert_eq!(subject.signers.len(), 2);
                assert_ne!(subject.signers[0].account, subject.signers[1].account);
            }
        }
    }
    // The multisig's proposer is the ML-DSA-65 single-key account.
    assert_eq!(
        subject(Class::MlDsaMultisig, &vectors)?.signers[0].account,
        subject(Class::MlDsa65, &vectors)?.account
    );
    Ok(())
}

/// Every class's account is a commitment-layout literal under the default, Taira's and the
/// longest numeric sentinel, and each vector class's account is the vectors' literal wherever
/// the vectors write one (`sora`, `test`).
#[test]
fn account_literals_are_commitments_and_equal_the_vectors() -> Result<()> {
    let vectors = read_json("fixtures/account/id_commitment_vectors.json")?;
    for discriminant in [
        DEFAULT_CHAIN_DISCRIMINANT,
        TAIRA_CHAIN_DISCRIMINANT,
        LONGEST_NUMERIC_CHAIN_DISCRIMINANT,
    ] {
        let _literals =
            iroha::data_model::account::address::ChainDiscriminantGuard::enter(discriminant);
        let sentinel = i105_sentinel(discriminant);
        for class in Class::ALL {
            let literal = subject(class, &vectors)?.account.to_string();
            let payload = literal
                .strip_prefix(&sentinel)
                .ok_or_else(|| eyre!("{class:?}: {literal} lacks {sentinel}"))?;
            assert!(
                COMMITMENT_PAYLOAD_SYMBOLS.contains(&payload.chars().count()),
                "{class:?}: {} symbols after {sentinel}",
                payload.chars().count()
            );
            let Some(case_id) = class.vector_case() else {
                continue;
            };
            let case = field(&vectors, "positive")?
                .as_array()
                .ok_or_else(|| eyre!("positive vectors"))?
                .iter()
                .find(|case| text_field(case, "case_id").ok() == Some(case_id))
                .ok_or_else(|| eyre!("no vector {case_id}"))?;
            if let Ok(expected) = text_field(field(case, "i105")?, &sentinel) {
                assert_eq!(literal, expected, "{case_id} ({sentinel})");
            }
        }
    }
    Ok(())
}

/// Every key of every class has the class's algorithm and length, and a key of another
/// algorithm, such as an SDK default, is refused before the network sees the account.
#[test]
fn every_key_has_its_class_algorithm() -> Result<()> {
    let vectors = read_json("fixtures/account/id_commitment_vectors.json")?;
    for class in Class::ALL {
        let subject = subject(class, &vectors)?;
        let keys = ensure_key_shape(&subject)?;
        let keys = keys.as_array().expect("the key evidence is a list");
        let members = subject
            .policy
            .as_ref()
            .map_or(0, |policy| policy.members().len());
        assert_eq!(keys.len(), subject.signers.len() + members, "{class:?}");
        let (algorithm, length) = class.key_shape();
        for key in keys {
            assert_eq!(text_field(key, "algorithm")?, algorithm.to_string());
            assert_eq!(
                field(key, "public_key_bytes")?.as_u64(),
                Some(length as u64)
            );
        }
    }
    let mut wrong = subject(Class::MlDsa65, &vectors)?;
    wrong.signers = vec![Signer::new(ed25519_vector_key_pair()?)];
    let error = ensure_key_shape(&wrong).expect_err("an Ed25519 key is not an ML-DSA-65 key");
    assert!(
        error.to_string().contains("not ml-dsa with 1952"),
        "{error}"
    );
    let mut wrong = subject(Class::MlDsa87, &vectors)?;
    wrong.signers = vec![Signer::new(kat_key_pair(Algorithm::MlDsa, 1952)?)];
    assert!(
        ensure_key_shape(&wrong).is_err(),
        "ML-DSA-65 is not ML-DSA-87"
    );
    Ok(())
}

/// The test network writes literals under the configuration default's named sentinel unless
/// [`CHAIN_DISCRIMINANT_ENV`] selects another, such as Taira's `test` or the numeric `n65535`;
/// the route reports the discriminant as its `network_prefix` and the vector check confirms the
/// sentinel.
#[test]
fn the_network_sentinels_are_named_and_numeric() -> Result<()> {
    for sentinel in ["sora", "test", "dev", "n1", "n65535"] {
        assert!(
            qr_vectors_cover(sentinel)?,
            "missing QR vectors for {sentinel}"
        );
    }
    assert_eq!(DEFAULT_CHAIN_DISCRIMINANT, 0x02F1);
    assert_eq!(i105_sentinel(DEFAULT_CHAIN_DISCRIMINANT), "sora");
    assert_eq!(TAIRA_CHAIN_DISCRIMINANT, 0x0171);
    assert_eq!(i105_sentinel(TAIRA_CHAIN_DISCRIMINANT), "test");
    assert_eq!(i105_sentinel(LONGEST_NUMERIC_CHAIN_DISCRIMINANT), "n65535");
    Ok(())
}

#[test]
fn account_qr_route_round_trips_on_four_validators() -> Result<()> {
    let classes = match std::env::var("ACCOUNT_QR_PROOF_CLASSES") {
        Ok(labels) => labels
            .split(',')
            .map(Class::from_label)
            .collect::<Result<Vec<_>>>()?,
        Err(_) => PROVEN_CLASSES.to_vec(),
    };
    prove(
        &classes,
        stringify!(account_qr_route_round_trips_on_four_validators),
    )
}
