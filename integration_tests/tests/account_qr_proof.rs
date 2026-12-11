//! Account QR proof on four real validators (`specs/account_id_commitment.md` sections 8 and 10).
//!
//! Each proven account class is registered explicitly, funded, and then signs a real transfer
//! (single key: its own transaction; multisig: a member's proposal and another member's approval,
//! which execute the transfer as the multisig account). After the transfer is final, every peer
//! must report the same block at its height, the account, and both balances. The account's QR
//! code is then fetched from `GET /v1/explorer/accounts/{account_id}/qr` on every peer, the bodies
//! must be byte for byte identical, and two separate programs check them:
//! `scripts/account_qr_roundtrip.py --torii URL --account LITERAL` decodes the symbol back to the
//! exact UTF-8 bytes of the canonical literal, and `scripts/account_qr_vector_check.py` compares
//! the bodies with each other, requires level M and the capacity version, and compares them with
//! `fixtures/account/id_commitment_qr_vectors.json`.
//!
//! The account keys are the vector keys of section 10 wherever their private keys are public: V1
//! is RFC 8032 TEST 1, V4 is the ML-DSA-87 known-answer key of `fixtures/soranet_pq/pq_kat.json`,
//! and V6's members include the ML-DSA-65 known-answer key and a seed-derived fixture key.
//!
//! Set `ACCOUNT_QR_PROOF_EVIDENCE_DIR` to keep the bodies and program outputs, and
//! `ACCOUNT_QR_PROOF_CLASSES` (comma-separated labels such as `ed25519,ml-dsa-65`) to run other
//! classes than the proven ones, for example to see how a class fails before the cutover.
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
    sync::sumeragi_statuses_reach_height,
};
use iroha::{
    crypto::{Algorithm, KeyPair, PrivateKey, PublicKey},
    data_model::{
        account::{Account, MultisigMember, MultisigPolicy},
        block::{consensus::SumeragiRootScope, decode_framed_signed_block},
        crypto_admission_policy::CryptoAdmissionPolicyV1,
        isi::{InstructionBox, Register, SetParameter, Transfer},
        parameter::Parameter,
        prelude::*,
        transaction::FeePaymentIntent,
    },
    executor_data_model::isi::multisig::{
        DEFAULT_MULTISIG_TTL_MS, MultisigApprove, MultisigProposalId, MultisigProposalNonce,
        MultisigPropose, MultisigRegister, MultisigSpec,
    },
};
use iroha_model_base::domain::DomainId;
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer, init_instruction_registry};
use iroha_test_samples::{ALICE_ID, BOB_ID};
use norito::json::Value;
use tokio::runtime::Runtime;

/// Classes the four-validator test proves end to end. The ML-DSA classes join this list at the
/// account-ID cutover (spec section 9.4, the flip): before it their literals embed the controller
/// and exceed every QR version, so the route cannot render them.
const PROVEN_CLASSES: &[Class] = &[Class::Ed25519];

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

fn zero_fee_builder() -> Result<NetworkBuilder> {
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
    match peer
        .client()
        .client()
        .query_single(FindAccountById::new(account.clone()))
    {
        Ok(found) => {
            ensure!(found.id() == account, "the peer returned another account");
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

fn balance(peer: &NetworkPeer, account: &AccountId) -> Result<Quantity> {
    let asset = AssetId::new(fee_asset()?, account.clone());
    match peer
        .client()
        .client()
        .query_single(FindAssetById::new(asset))
    {
        Ok(asset) => Ok(asset.value().clone()),
        Err(_) => Ok(Quantity::from(0_u32)),
    }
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
    // TODO(account-id cutover, series step 4): register with the controller record,
    // `Account::new(id).with_controller(AccountController::Single(key))`.
    peer.client()
        .submit(Register::account(Account::new(account)), intent())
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
            let spec = MultisigSpec::from_policy(
                policy.clone(),
                NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("non-zero TTL"),
            )
            .map_err(|error| eyre!("multisig spec: {error:?}"))?;
            let domain = DomainId::try_new("wonderland", "universal")
                .map_err(|error| eyre!("home domain: {error:?}"))?;
            let register = MultisigRegister::from_spec(domain, spec)
                .map_err(|error| eyre!("multisig registration: {error:?}"))?;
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

/// Wait until every peer committed the transaction's block, then require all four to report the
/// same block at its height. Returns the height and the block hash.
fn finalized_everywhere(
    network: &Network,
    submitter: usize,
    hash: &HashOf<SignedTransaction>,
) -> Result<(u64, String)> {
    let tip = network.peers()[submitter]
        .client()
        .client()
        .get_sumeragi_status()?
        .committed_height;
    wait_until("every peer commits the transfer's block", || {
        let statuses: Vec<_> = network
            .peers()
            .iter()
            .map(|peer| peer.client().client().get_sumeragi_status())
            .collect();
        sumeragi_statuses_reach_height(&statuses, tip)
    })?;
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

fn python(arguments: &[&str]) -> Result<String> {
    let output = Command::new("python3")
        .arg("-I")
        .args(arguments)
        .current_dir(iroha_test_network::repo_root())
        .output()
        .wrap_err("run python3")?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    ensure!(
        output.status.success(),
        "{} exited with {}: {stdout} {stderr}",
        arguments[0],
        output.status
    );
    Ok(stdout)
}

/// Fetch the account's QR code from every peer and check it with the two programs.
fn prove_qr(
    rt: &Runtime,
    network: &Network,
    subject: &Subject,
    evidence: &Path,
) -> Result<(String, String, String)> {
    let literal = subject.account.to_string();
    let mut responses = Vec::new();
    for (index, peer) in network.peers().iter().enumerate() {
        let answer = fetch_qr(rt, peer, &literal)?;
        ensure!(
            answer.status == 200,
            "peer {index} answered HTTP {} for a literal of {} characters and {} UTF-8 bytes: {}",
            answer.status,
            literal.chars().count(),
            literal.len(),
            String::from_utf8_lossy(&answer.body)
        );
        let path = evidence.join(format!("{}-peer{index}.json", subject.class.label()));
        std::fs::write(&path, &answer.body)?;
        responses.push(path);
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
    let reported = field(&body, "qr_version")?
        .as_u64()
        .ok_or_else(|| eyre!("qr_version"))?;
    let script = repo_path("scripts/account_qr_roundtrip.py");
    let roundtrip = python(&[
        script.to_str().ok_or_else(|| eyre!("script path"))?,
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
    // TODO(account-id cutover, flip): also pass `--case` with the class's `vector_case()` and
    // `--expect-controller` with `controller_path`; both hold only for the commitment layout.
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let vector_check = python(&arguments)?;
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
    let (height, block_hash) =
        finalized_everywhere(network, submitter, &hash).wrap_err("finality on four peers")?;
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

fn start(context: &str) -> Result<(SerializedNetwork, Runtime)> {
    init_instruction_registry();
    sandbox::start_network_blocking_or_skip(zero_fee_builder()?, context)?
        .ok_or_else(|| eyre!("{context} needs a real four-validator network and cannot skip"))
}

/// Run every proven class on one network. A class that fails is reported with the step it
/// failed in, and the remaining classes still run, so one run shows every class's outcome.
fn prove(classes: &[Class], context: &str) -> Result<()> {
    let vectors = read_json("fixtures/account/id_commitment_vectors.json")?;
    let subjects = classes
        .iter()
        .map(|class| subject(*class, &vectors))
        .collect::<Result<Vec<_>>>()?;
    let kept = std::env::var_os("ACCOUNT_QR_PROOF_EVIDENCE_DIR").map(PathBuf::from);
    let scratch = tempfile::tempdir()?;
    let evidence = kept.unwrap_or_else(|| scratch.path().to_path_buf());
    std::fs::create_dir_all(&evidence)?;
    let (network, rt) = start(context)?;
    let result = (|| -> Result<String> {
        ensure!(
            network.peers().len() == 4,
            "the proof runs on exactly four validators"
        );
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
