//! Four validators whose signed genesis selects citizen referenda (`iroha.governance.referenda.v1`).
//!
//! The network has the chain ID, the address prefix, the XOR definition, the citizenship bond and
//! the public voting policy of TAIRA (`configs/soranexus/taira/config.toml`). Only the notice, the
//! voting window and the conviction step are shorter, as the caller's [`Pace`] says. Nothing in it
//! refers to a deployed network.

use std::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sandbox::{self, SerializedNetwork};
use iroha::{
    blocking::Client,
    client::{TransactionFinalityFailure, TransactionWaitOptions},
    data_model::prelude::*,
    query::QueryError,
};
use iroha_core::runtime::catalog::citizen_referenda_genesis_parameter_v1;
use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::{
    NetworkId,
    account::address::set_chain_discriminant,
    query::error::{FindError, QueryExecutionFail},
    transaction::FeePaymentIntent,
};
use iroha_executor_data_model::permission::escrow::CanResolveEscrowDispute;
use iroha_test_network::{NetworkBuilder, NetworkPeer};
use norito::json::Value;
use tokio::runtime::Runtime;

/// Chain ID of TAIRA. It is display metadata; the genesis hash is what separates the networks.
pub const CHAIN_ID: &str = "fc56984b-2be7-431d-840e-21514d1883f0";
/// Address prefix of TAIRA.
pub const NETWORK_PREFIX: u16 = 369;
/// XOR that a citizen bonds, as on TAIRA.
pub const CITIZENSHIP_BOND: u64 = 1_000_000;
/// Least XOR behind one ballot, as on TAIRA.
pub const MINIMUM_BALLOT: u64 = 150;
/// XOR that genesis gives every founder: the bond, and enough for votes, escrows and fees.
pub const FOUNDER_FUNDS: u64 = 1_100_000;
/// Validators of the network.
pub const VALIDATORS: usize = 4;

/// Longest wait for one block, one transaction or one peer on a loaded host.
const PATIENCE: Duration = Duration::from_mins(10);
const POLL: Duration = Duration::from_millis(100);

/// How fast blocks come and referenda run.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// Target time between blocks.
    pub block_cadence: Duration,
    /// `gov.min_enactment_delay`: blocks between a creation and its first voting height.
    pub notice_blocks: u32,
    /// `gov.window_span`: longest voting window.
    pub window_blocks: u32,
    /// `gov.conviction_step_blocks`: blocks of lock behind one conviction step.
    pub conviction_step_blocks: u32,
}

/// Accounts that hold the bonds. They own no funds at genesis.
#[derive(Clone, Debug)]
pub struct Treasury {
    /// Holds the citizenship bonds.
    pub citizenship: AccountId,
    /// Holds the bonds of the ballots.
    pub ballots: AccountId,
    /// Receives what a double vote costs.
    pub slashed: AccountId,
}

impl Treasury {
    /// The three accounts of this test network.
    ///
    /// # Errors
    /// Fails when a key cannot be derived.
    pub fn new() -> Result<Self> {
        Ok(Self {
            citizenship: Person::new("citizenship-escrow")?.account,
            ballots: Person::new("ballot-escrow")?.account,
            slashed: Person::new("slash-receiver")?.account,
        })
    }
}

/// An account whose key the test holds.
#[derive(Clone, Debug)]
pub struct Person {
    /// Account.
    pub account: AccountId,
    keys: KeyPair,
}

impl Person {
    /// The person of this name. The key is a fixed function of the name.
    ///
    /// # Errors
    /// Fails when the key cannot be derived.
    pub fn new(name: &str) -> Result<Self> {
        let keys = KeyPair::try_from_seed(
            format!("civic-network/{name}").into_bytes(),
            Algorithm::Ed25519,
        )
        .wrap_err_with(|| format!("derive the key of {name}"))?;
        Ok(Self {
            account: AccountId::new(keys.public_key().clone()),
            keys,
        })
    }

    /// Address on this network.
    ///
    /// # Errors
    /// Fails when the account has no address.
    pub fn address(&self) -> Result<String> {
        address(&self.account)
    }
}

/// Address of an account on this network.
///
/// # Errors
/// Fails when the account has no address.
pub fn address(account: &AccountId) -> Result<String> {
    account
        .to_i105_for_discriminant(NETWORK_PREFIX)
        .map_err(|error| eyre!("render an account address: {error}"))
}

/// XOR: the asset of the fees, the citizenship bonds and the ballots.
///
/// # Errors
/// Fails when the default definition ID is malformed.
pub fn xor() -> Result<AssetDefinitionId> {
    iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
        .parse()
        .map_err(|error| eyre!("XOR definition: {error}"))
}

/// The signed genesis and the configuration of the network.
///
/// Genesis gives every founder [`FOUNDER_FUNDS`], and lets `court` rule on escrow disputes.
///
/// # Errors
/// Fails when this release cannot found a network with citizen referenda.
pub fn builder(pace: Pace, founders: &[AccountId], court: &AccountId) -> Result<NetworkBuilder> {
    ensure!(
        founders.contains(court),
        "the court must be one of the funded accounts"
    );
    // The clients write account IDs on their own threads, with the prefix of the process. Every
    // network of this harness has the same one.
    set_chain_discriminant(NETWORK_PREFIX);
    let xor = xor()?;
    let treasury = Treasury::new()?;
    let asset = xor.to_string();
    let [citizenship_escrow, ballot_escrow, slash_receiver] = [
        address(&treasury.citizenship)?,
        address(&treasury.ballots)?,
        address(&treasury.slashed)?,
    ];
    let register = |account: &AccountId| Register::account(Account::new(account.clone()));
    let mut builder = NetworkBuilder::new()
        .with_peers(VALIDATORS)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_block_cadence(pace.block_cadence)
        .with_config_layer(|layer| {
            layer
                .write("chain", CHAIN_ID)
                .write("chain_discriminant", i64::from(NETWORK_PREFIX))
                // Bound the local cost of proving and of the handshake puzzle on a shared host, as
                // the Parliament corridors do.
                .write(["concurrency", "rayon_global_threads"], 2_i64)
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    1_073_741_824_i64,
                )
                .write(
                    [
                        "network",
                        "soranet_handshake",
                        "pow",
                        "puzzle",
                        "memory_kib",
                    ],
                    i64::from(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB),
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "time_cost"],
                    1_i64,
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "lanes"],
                    1_i64,
                )
                .write(["gov", "plain_voting_enabled"], true)
                .write(["gov", "voting_asset_id"], asset.clone())
                .write(["gov", "citizenship_asset_id"], asset)
                .write(
                    ["gov", "citizenship_bond_amount"],
                    CITIZENSHIP_BOND.to_string(),
                )
                .write(["gov", "min_bond_amount"], MINIMUM_BALLOT.to_string())
                .write(["gov", "min_turnout"], 1_i64)
                .write(["gov", "citizenship_escrow_account"], citizenship_escrow)
                .write(["gov", "bond_escrow_account"], ballot_escrow)
                .write(["gov", "slash_receiver_account"], slash_receiver)
                .write(
                    ["gov", "min_enactment_delay"],
                    i64::from(pace.notice_blocks),
                )
                .write(["gov", "window_span"], i64::from(pace.window_blocks))
                .write(
                    ["gov", "conviction_step_blocks"],
                    i64::from(pace.conviction_step_blocks),
                );
        })
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            citizen_referenda_genesis_parameter_v1()
                .wrap_err("this release cannot found citizen referenda")?,
        )));
    for account in [&treasury.citizenship, &treasury.ballots, &treasury.slashed]
        .into_iter()
        .chain(founders)
    {
        builder = builder.with_genesis_instruction(register(account));
    }
    // XOR exists only after the generated bootstrap, so the funds come after it.
    Ok(builder
        .with_genesis_instruction(Grant::account_permission(
            CanResolveEscrowDispute,
            court.clone(),
        ))
        .with_genesis_post_bootstrap_isi(
            founders
                .iter()
                .map(|account| {
                    Mint::asset_quantity(FOUNDER_FUNDS, AssetId::new(xor.clone(), account.clone()))
                        .into()
                })
                .collect(),
        ))
}

/// Four running validators.
pub struct CivicNetwork {
    network: SerializedNetwork,
    runtime: Runtime,
    http: reqwest::Client,
}

impl CivicNetwork {
    /// Found the network and wait for its first block, or `None` if this host allows no sockets.
    ///
    /// # Errors
    /// Fails when genesis is refused or a validator does not start.
    pub fn start(builder: NetworkBuilder, name: &str) -> Result<Option<Self>> {
        let Some((network, runtime)) = sandbox::start_network_blocking_or_skip(builder, name)?
        else {
            return Ok(None);
        };
        let network = Self {
            network,
            runtime,
            http: integration_tests::http::client(),
        };
        ensure!(
            network.peers().len() == VALIDATORS && network.network.validators().len() == VALIDATORS,
            "the network must have exactly {VALIDATORS} validators"
        );
        Ok(Some(network))
    }

    /// The validators.
    pub fn peers(&self) -> &[NetworkPeer] {
        self.network.peers()
    }

    /// Identity: the hash of the genesis block header.
    pub fn network_id(&self) -> NetworkId {
        self.network.network_id()
    }

    /// Process IDs of the validators.
    pub fn process_ids(&self) -> Vec<Option<u32>> {
        self.runtime.block_on(async {
            let mut ids = Vec::new();
            for peer in self.peers() {
                ids.push(peer.process_id().await);
            }
            ids
        })
    }

    /// Stop the four validators, and wait until they are gone.
    pub fn shutdown(self) {
        self.network.shutdown_blocking();
    }

    /// A client that signs for the funded sample account of the test network.
    pub fn founder(&self) -> Client {
        self.network.client()
    }

    /// A client of one validator that signs for `person`.
    pub fn client(&self, peer: usize, person: &Person) -> Client {
        self.peers()[peer].client_for(&person.account, person.keys.private_key().clone())
    }

    /// Send one instruction through one validator, and wait until all four have applied it.
    ///
    /// Returns the height of the block that holds it.
    ///
    /// # Errors
    /// Fails when the ledger refuses the transaction or a validator does not apply it.
    pub fn send(
        &self,
        peer: usize,
        signer: &Person,
        instruction: impl Into<InstructionBox>,
    ) -> Result<u64> {
        let hash = self.client(peer, signer).submit(instruction, fee())?;
        let mut height = None;
        for peer in self.peers() {
            let applied = peer
                .client()
                .wait_for_transaction_applied_local(
                    hash,
                    TransactionWaitOptions {
                        timeout: PATIENCE,
                        poll_interval: POLL,
                    },
                )
                .wrap_err_with(|| format!("{} did not apply the transaction", peer.torii_url()))?
                .block_height
                .ok_or_else(|| eyre!("an applied transaction has no height"))?;
            ensure!(
                height.is_none_or(|height| height == applied),
                "validators applied one transaction at heights {height:?} and {applied}"
            );
            height = Some(applied);
        }
        height.ok_or_else(|| eyre!("the network has no validators"))
    }

    /// Send one instruction that the ledger must refuse for `reason`.
    ///
    /// Returns the height at which the refusal is final on the validator that took it.
    ///
    /// # Errors
    /// Fails when the transaction is applied, or refused for another reason.
    pub fn refuse(
        &self,
        peer: usize,
        signer: &Person,
        instruction: impl Into<InstructionBox>,
        reason: &str,
    ) -> Result<u64> {
        let Err(error) = self.client(peer, signer).submit(instruction, fee()) else {
            return Err(eyre!("the ledger accepted what it must refuse: {reason}"));
        };
        ensure!(
            error
                .chain()
                .any(|cause| cause.to_string().contains(reason)),
            "expected the refusal {reason:?}, got {error:?}"
        );
        // A refused transaction is still in a block. Without one, the refusal came earlier.
        let refused = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<TransactionFinalityFailure>())
            .or_else(|| error.downcast_ref::<TransactionFinalityFailure>())
            .and_then(|failure| failure.response().status.block_height);
        refused.map_or_else(|| self.height(), Ok)
    }

    /// Committed height of the first validator.
    ///
    /// # Errors
    /// Fails when the validator does not answer.
    pub fn height(&self) -> Result<u64> {
        Ok(self
            .network
            .client()
            .client()
            .get_sumeragi_status()?
            .committed_height)
    }

    /// Carry the chain to `height`. A quiet network makes no blocks, so this sends log entries.
    ///
    /// # Errors
    /// Fails when the chain stops.
    pub fn pass_blocks_to(&self, height: u64) -> Result<()> {
        let client = self.network.client();
        while self.height()? < height {
            client
                .submit(
                    Log::new(Level::INFO, format!("civic network: on to {height}")),
                    fee(),
                )
                .wrap_err_with(|| format!("the chain stopped before height {height}"))?;
        }
        Ok(())
    }

    /// Balance of `account` on one validator.
    ///
    /// # Errors
    /// Fails when the validator does not answer.
    pub fn balance(
        &self,
        peer: usize,
        asset: &AssetDefinitionId,
        account: &AccountId,
    ) -> Result<Quantity> {
        let id = AssetId::new(asset.clone(), account.clone());
        match self.peers()[peer]
            .client()
            .client()
            .query_single(FindAssetById::new(id.clone()))
        {
            Ok(asset) => Ok(asset.value().clone()),
            Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
                FindError::Asset(missing),
            )))) if *missing == id => Ok(Quantity::zero()),
            Err(error) => Err(eyre!(error)),
        }
    }

    /// One answer of one validator: the HTTP status and the JSON body.
    ///
    /// # Errors
    /// Fails when the validator does not answer with JSON.
    pub fn get(&self, peer: usize, target: &str, signer: Option<&Person>) -> Result<(u16, Value)> {
        self.runtime.block_on(fetch(
            &self.http,
            &self.peers()[peer].torii_url(),
            &self.network_id(),
            target,
            signer,
        ))
    }

    /// Read `target` as `signer` from one validator, once it has reached `height`.
    ///
    /// # Errors
    /// Fails when the validator refuses the read or does not reach `height`.
    pub fn read_at(
        &self,
        peer: usize,
        height: u64,
        target: &str,
        signer: &Person,
    ) -> Result<Value> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let (status, answer) = self.get(peer, target, Some(signer))?;
            ensure!(status == 200, "{target} answered {status}: {answer:?}");
            if number(&answer["clock"]["current_height"])? >= height {
                return Ok(answer);
            }
            ensure!(
                Instant::now() < deadline,
                "validator {peer} did not reach height {height}"
            );
            std::thread::sleep(POLL);
        }
    }

    /// Read `target` as `signer` from every validator that has reached `height`, and check each
    /// answer.
    ///
    /// # Errors
    /// Fails when a validator refuses the read or an answer fails its check.
    pub fn read_everywhere(
        &self,
        height: u64,
        target: &str,
        signer: &Person,
        check: impl Fn(&Value) -> Result<()>,
    ) -> Result<()> {
        for peer in 0..self.peers().len() {
            let answer = self.read_at(peer, height, target, signer)?;
            check(&answer).wrap_err_with(|| {
                format!(
                    "{target} on validator {peer}: {}",
                    norito::json::to_string(&answer).unwrap_or_default()
                )
            })?;
        }
        Ok(())
    }
}

/// One answer of the validator at `torii`: the HTTP status and the JSON body.
///
/// `signer` signs the request the way a wallet does; `None` sends it unsigned.
///
/// # Errors
/// Fails when the validator does not answer with JSON.
pub async fn fetch(
    http: &reqwest::Client,
    torii: &str,
    network_id: &NetworkId,
    target: &str,
    signer: Option<&Person>,
) -> Result<(u16, Value)> {
    let url = reqwest::Url::parse(torii)?.join(target)?;
    let mut request = http.get(url.clone()).header("accept", "application/json");
    if let Some(person) = signer {
        for (name, value) in signed_headers(network_id, person, &url)? {
            request = request.header(name, value);
        }
    }
    let response = request.send().await?;
    let status = response.status().as_u16();
    let body = response.bytes().await?;
    let body = norito::json::from_slice(&body).wrap_err_with(|| {
        format!(
            "{target} answered {status} without JSON: {}",
            String::from_utf8_lossy(&body)
        )
    })?;
    Ok((status, body))
}

/// The account pays the quoted fee itself.
pub fn fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(1_000_000))
}

/// Headers that sign one `GET` for `person`.
fn signed_headers(
    network_id: &NetworkId,
    person: &Person,
    url: &reqwest::Url,
) -> Result<[(&'static str, String); 5]> {
    use iroha::client as signing;

    static NONCE: AtomicU64 = AtomicU64::new(0);
    let timestamp = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let nonce = format!(
        "civic-{}-{timestamp}-{}",
        std::process::id(),
        NONCE.fetch_add(1, Ordering::Relaxed)
    );
    let message = signing::canonical_network_request_signature_message(
        network_id,
        &iroha::http::Method::GET,
        url,
        &[],
        timestamp,
        &nonce,
    )?;
    let signature = Signature::try_new(person.keys.private_key(), &message)?;
    Ok([
        (
            "x-iroha-account",
            signing::canonical_request_account_header_value(&person.account)?,
        ),
        (
            "x-iroha-public-key",
            signing::canonical_request_public_key_header_value(person.keys.public_key())?,
        ),
        (
            "x-iroha-signature",
            signing::canonical_request_signature_header_value(&signature)?,
        ),
        (
            "x-iroha-timestamp-ms",
            signing::canonical_request_timestamp_header_value(timestamp)?,
        ),
        ("x-iroha-nonce", nonce),
    ])
}

/// The number in a canonical decimal string.
///
/// # Errors
/// Fails for anything else, such as a JSON number or a leading zero.
pub fn number(value: &Value) -> Result<u64> {
    value
        .as_str()
        .and_then(|text| {
            text.parse::<u64>()
                .ok()
                .filter(|number| number.to_string() == text)
        })
        .ok_or_else(|| eyre!("expected a decimal string, got {value:?}"))
}
