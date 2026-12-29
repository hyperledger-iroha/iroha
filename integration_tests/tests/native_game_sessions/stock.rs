//! Stock release gate using the native four-validator harness in `core_api`.
//!
//! Two drivers deposit XOR and sign a complete checkpoint. A third account reads it back after
//! validator restart and pays the normal fee to settle without any driver key.
//! Each local validator runs the supervised ML-DSA-65 publisher alongside
//! native ML-DSA-65 finality. Each daemon keeps both secret keys private and publishes
//! its finality and Stock witness public keys before the first successor.
//! Before and after settlement, authenticate the exact test XOR balances and
//! custody against the same PQ-certified state roots as the wallet.

#[path = "stock/approval.rs"]
mod approval;
#[path = "stock/claim.rs"]
mod claim;
#[path = "stock/custody.rs"]
mod custody;
#[path = "stock/entry.rs"]
mod entry;
#[path = "stock/operator.rs"]
mod operator;
#[path = "stock/pricing.rs"]
mod pricing;
#[path = "stock/selection.rs"]
mod selection;
#[path = "stock/sponsor.rs"]
mod sponsor;
use pricing::Pricing;
#[path = "stock/quote.rs"]
mod quote;
#[path = "../../examples/stock_pq_validator/genesis.rs"]
mod stock_genesis;

use super::*;
use iroha::client::{
    canonical_network_request_signature_message, canonical_request_account_header_value,
    canonical_request_public_key_header_value, canonical_request_signature_header_value,
    canonical_request_timestamp_header_value,
};
use iroha_core::sumeragi::finality::pq::archive::PqArchivedDecisionV1;
use iroha_core_privacy::execution_proofs::{
    compiled_execution_profile_v1, derive_stock_checkpoint_v1, derive_stock_settlement_v1,
    validate_retained_stock_history_v1, verify_stock_settlement_v1,
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    block::SignedBlock,
    execution_proofs::RACE_MAX_TICKS_V1,
    game::stock::{
        stock_application_id_v1, stock_checkpoint_message_v1, stock_source_commitment_v1,
    },
    nexus::FeeDebitSource,
    query::{CommittedTransaction, game::FindReplayGameSessionById},
    sumeragi_finality::{
        FinalityValidator, authenticated_genesis,
        pq::{PqChallengeV1, SumeragiPqVerifierV1},
    },
    transaction::{FeeChargeKind, TransactionBuilder},
};
use iroha_executor_data_model::permission::query::CanReadCertifiedOriginals;
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use iroha_torii_shared::resource_names_state::{
    NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1, NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1,
    NativeResourceNamesStateV1, decode_unverified_native_resource_names_state_v1,
};
use iroha_version::codec::EncodeVersioned;
use iroha_wallet::{
    WalletNetwork, WalletStore,
    stock::{
        StockActionV1, StockEvidenceV1, StockFinalityPolicyV1, StockHistoryPageV1,
        StockMembershipV1, StockObservationV1, StockOrderV1, StockPositionV1, StockStatePolicyV1,
        StockSuccessorV1, StockTrustV1, VerifiedStockReadV1,
    },
};

// Stock requires the governed replay selection. Never retry the ordinary game
// query if the selected table or the typed replay result is unavailable.
async fn record(client: &Client, session_id: Hash) -> Result<ReplayGameSessionV1> {
    let client = client.clone();
    read_on_dedicated_thread(move || {
        Ok(client
            .client()
            .query_single(FindReplayGameSessionById { session_id })?)
    })
    .await
}

async fn assert_replicas(
    network: &Network,
    expected: &ReplayGameSessionV1,
    expected_running: usize,
) -> Result<()> {
    assert_replica_records(network, expected_running, |client| async move {
        Ok(record(&client, expected.session_id).await? == *expected)
    })
    .await?;
    let root = Hash::new(expected.encode());
    eprintln!(
        "Stock replay record: validators={expected_running}, revision={}, phase={:?}, record_hash={root}, dispute_root={}",
        expected.revision, expected.phase, expected.dispute_root
    );
    Ok(())
}

#[test]
fn stock_gate_future_is_send() -> Result<()> {
    fn assert_send<T: Send>(_: T) {}

    // Check the entire read and restart path without polling the network future.
    assert_send(run(
        RelayWallet::Native(test_key(83)?),
        None,
        stringify!(stock_gate_future_is_send),
    ));
    Ok(())
}

#[test]
#[ignore = "requires the isolated stock_pq_validator daemon and four peers"]
fn ml_dsa_stock_one_xor_four_validators() -> Result<()> {
    run_game_gate(|| async {
        run_priced(
            RelayWallet::Native(test_key(83)?),
            None,
            stringify!(ml_dsa_stock_one_xor_four_validators),
            Pricing::OneXor,
        )
        .await
    })
}

#[test]
#[ignore = "requires a one-XOR desktop exchange and stock_pq_validator"]
fn desktop_wallet_enters_one_xor_four_validators() -> Result<()> {
    run_game_gate(|| async {
        entry::run(
            desktop_wallet()?,
            stringify!(desktop_wallet_enters_one_xor_four_validators),
            Pricing::OneXor,
        )
        .await
    })
}

#[test]
#[ignore = "explicit Stock gate: requires the stock_pq_validator example as TEST_NETWORK_BIN_IROHAD"]
fn ml_dsa_stock_relayer_settles_after_restart_four_validators() -> Result<()> {
    run_game_gate(|| async {
        run(
            RelayWallet::Native(test_key(83)?),
            None,
            stringify!(ml_dsa_stock_relayer_settles_after_restart_four_validators),
        )
        .await
    })
}

#[test]
#[ignore = "explicit Stock deferred-claim gate: requires the stock_pq_validator example"]
fn ml_dsa_stock_relayer_claims_deferred_award_four_validators() -> Result<()> {
    run_game_gate(|| async {
        run(
            RelayWallet::Native(test_key(83)?),
            Some(test_key(85)?),
            stringify!(ml_dsa_stock_relayer_claims_deferred_award_four_validators),
        )
        .await
    })
}

#[test]
#[ignore = "requires the desktop wallet's private test exchange and stock_pq_validator"]
fn desktop_wallet_settles_after_restart_four_validators() -> Result<()> {
    run_game_gate(|| async {
        run(
            desktop_wallet()?,
            None,
            stringify!(desktop_wallet_settles_after_restart_four_validators),
        )
        .await
    })
}

#[test]
#[ignore = "requires the desktop wallet's private test exchange and stock_pq_validator"]
fn desktop_wallet_claims_deferred_award_four_validators() -> Result<()> {
    run_game_gate(|| async {
        run_priced(
            desktop_wallet()?,
            Some(test_key(85)?),
            stringify!(desktop_wallet_claims_deferred_award_four_validators),
            Pricing::DeferredDesktop,
        )
        .await
    })
}

#[test]
#[ignore = "requires the paid entry desktop wallet exchange and stock_pq_validator"]
fn desktop_wallet_enters_four_validators() -> Result<()> {
    run_game_gate(|| async {
        entry::run(
            desktop_wallet()?,
            stringify!(desktop_wallet_enters_four_validators),
            Pricing::Standard,
        )
        .await
    })
}

// The disposable genesis uses the Taira test XOR definition. Bind its
// display prefix on the validators, clients and this gate's block_on thread
// so the real release wallet can enforce the exact profile/asset pair.
// Keep the local chain ID and genesis hash independent of the public network.
fn wallet_profile(
    desktop: bool,
    build: impl FnOnce() -> Result<NetworkBuilder>,
) -> Result<(
    NetworkBuilder,
    Option<iroha_data_model::account::address::ChainDiscriminantGuard>,
)> {
    use iroha_data_model::account::address::ChainDiscriminantGuard;
    const TEST_PREFIX: u16 = 369;
    if !desktop {
        return Ok((build()?, None));
    }
    // Permission grants encode I105 literals when constructed. Enter the
    // profile before creating any genesis instruction, including a payout hold.
    let guard = ChainDiscriminantGuard::enter(TEST_PREFIX);
    let builder = build()?.with_config_layer(|layer| {
        layer.write("chain_discriminant", i64::from(TEST_PREFIX));
    });
    Ok((builder, Some(guard)))
}

fn desktop_wallet() -> Result<RelayWallet> {
    let path = std::env::var_os("STOCK_TEST_EXCHANGE")
        .ok_or_else(|| eyre!("Start this gate from the desktop wallet native reader test"))?;
    let exchange = PrivateDirectory::open(path)?;
    let public = exchange.read("public.bin", 1952)?;
    ensure!(public.len() == 1952, "expected an ML-DSA-65 public key");
    let key = PublicKey::from_bytes(Algorithm::MlDsa, &public)?;
    Ok(RelayWallet::Desktop { key, exchange })
}

/// The desktop owns its fresh signing key. Each operation has a distinct
/// exchange directory for one quote, one approval and one execution receipt.
enum RelayWallet {
    Native(KeyPair),
    Desktop {
        key: PublicKey,
        exchange: PrivateDirectory,
    },
}

impl RelayWallet {
    fn exchange(&self) -> Option<&PrivateDirectory> {
        match self {
            Self::Desktop { exchange, .. } => Some(exchange),
            Self::Native(_) => None,
        }
    }

    fn account(&self) -> AccountId {
        match self {
            Self::Native(key) => account(key),
            Self::Desktop { key, .. } => AccountId::new(key.clone()),
        }
    }

    fn publish_receipt(
        &self,
        tip: StockPositionV1,
        approved: &SignedTransaction,
        before: &ReplayGameSessionV1,
        after: &ReplayGameSessionV1,
        execution_frame: &[u8],
    ) -> Result<()> {
        let Self::Desktop { exchange, .. } = self else {
            return Ok(());
        };
        // This fixture always has exactly one winning slot. Report the actual
        // change in outstanding debt, including zero on a deferred settlement.
        let transferred = before.liability.checked_sub(&after.liability)?;
        let result = norito::json!({
            "height": (tip.height.to_string()),
            "digest_hex": (hex::encode(tip.digest)),
            "hash_hex": (hex::encode(approved.hash_as_entrypoint().as_ref())),
            "paid_slot": (after.payout_claims[0].slot),
            "paid_owner": (after.participants[0].account.to_string()),
            "paid_amount": (transferred.to_string()),
            "liability": (after.liability.to_string())
        });
        exchange.write_atomic("execution.norito", execution_frame, PublishMode::CreateNew)?;
        exchange.write_atomic(
            "receipt.json",
            &norito::json::to_vec(&result)?,
            PublishMode::CreateNew,
        )?;
        Ok(())
    }
}

async fn signature(exchange: &PrivateDirectory, name: &str) -> Result<Signature> {
    timeout(Duration::from_secs(90), async {
        loop {
            if let Some(raw) = exchange.read_optional(name, 3309)? {
                ensure!(raw.len() == 3309, "wrong ML-DSA-65 signature length");
                return Ok(Signature::try_from_bytes(&raw)?);
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| eyre!("timed out awaiting desktop {name}"))?
}

fn test_key(seed: u8) -> Result<KeyPair> {
    Ok(KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa)?)
}

fn account(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

fn client(peer: &NetworkPeer, key: &KeyPair) -> Result<Client> {
    let signer = peer.client_for(&account(key), key.private_key().clone());
    let mut builder = signer.client().to_builder();
    builder.transaction_status_timeout = Duration::from_secs(120);
    Client::from_client(builder.build()?)
}

/// Only this disposable localhost harness uses the authenticated full-World
/// transport. A separate observer has the narrow certified-originals grant.
/// Drivers and the relayer have no such permission.
/// Never log or publish the private response. Only its synthetic World
/// snapshot is included in the isolated local test wallet's evidence.
async fn world_cut(network: &Network, peer: &NetworkPeer) -> Result<NativeResourceNamesStateV1> {
    use sha2::{Digest as _, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NONCE: AtomicU64 = AtomicU64::new(0);
    let observer = test_key(84)?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    for attempt in 0..4 {
        let timestamp = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis(),
        )?;
        let nonce = format!(
            "stock-world-{timestamp}-{}",
            NONCE.fetch_add(1, Ordering::Relaxed)
        );
        let challenge: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
        let url: reqwest::Url = format!(
            "{}{NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1}{}",
            peer.torii_url().trim_end_matches('/'),
            hex::encode(challenge)
        )
        .parse()?;
        let message = canonical_network_request_signature_message(
            &network.network_id(),
            &reqwest::Method::GET,
            &url,
            &[],
            timestamp,
            &nonce,
        )?;
        let signature = Signature::try_new(observer.private_key(), &message)?;
        let mut response = http
            .get(url)
            .header("Accept", "application/x-norito")
            .header("X-Iroha-Finality-Challenge", hex::encode(challenge))
            .header(
                "x-iroha-account",
                canonical_request_account_header_value(&account(&observer))?,
            )
            .header(
                "x-iroha-signature",
                canonical_request_signature_header_value(&signature)?,
            )
            .header(
                "x-iroha-public-key",
                canonical_request_public_key_header_value(observer.public_key())?,
            )
            .header(
                "x-iroha-timestamp-ms",
                canonical_request_timestamp_header_value(timestamp)?,
            )
            .header("x-iroha-nonce", nonce)
            .send()
            .await?;
        if attempt < 3
            && matches!(
                response.status(),
                reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE
            )
        {
            let delay = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
                .unwrap_or(1)
                .clamp(1, 10);
            sleep(Duration::from_secs(delay)).await;
            continue;
        }
        ensure!(
            response.status().is_success(),
            "Stock World read failed with {}",
            response.status()
        );
        ensure!(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                == Some("application/x-norito"),
            "expected canonical Stock World response"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                chunk.len() <= NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1.saturating_sub(bytes.len()),
                "Stock World response exceeds the native limit"
            );
            bytes.extend_from_slice(&chunk);
        }
        let cut = decode_unverified_native_resource_names_state_v1(&bytes)?;
        ensure!(
            cut.attestation.body.challenge == challenge
                && cut.attestation.body.network_id == network.network_id()
                && cut.attestation.body.node_id == peer.id(),
            "different Stock World challenge, network or node"
        );
        cut.attestation
            .verify(iroha_data_model::block::consensus::SumeragiRootScope::Global.into())?;
        return Ok(cut);
    }
    Err(eyre!("Stock World read unavailable"))
}

/// One precommissioned test signer per peer, in canonical consensus order.
/// The harness never signs a finality vote. Each validator selects its own
/// durable execution and publishes a checked quorum in a separate archive.
struct TestFinality {
    verifier: SumeragiPqVerifierV1,
    balances: custody::Balances,
    policy: StockFinalityPolicyV1,
    voters: Vec<usize>,
    exchange: PrivateDirectory,
    next_read: u8,
    genesis: Option<SumeragiFinalityProof>,
    successors: Vec<StockSuccessorV1>,
    prefix_bytes: usize,
}

struct WitnessedCut<'a> {
    checked: VerifiedStockReadV1<'a>,
    membership: StockMembershipV1,
    responses: Vec<Vec<u8>>,
}

impl TestFinality {
    async fn new(
        network: &Network,
        accounts: [AccountId; 3],
        operator: Option<AccountId>,
        bystander: Option<AccountId>,
        pricing: Pricing,
    ) -> Result<Self> {
        let genesis = network.genesis().0;
        let (epoch, _) = authenticated_genesis(&genesis)?.into_parts();
        ensure!(epoch.committee.len() == 4, "expected four Global voters");
        let mut committee = Vec::new();
        let mut voters = Vec::new();
        let mut pins = Vec::new();
        let mut witnesses = Vec::new();
        let exchange = OwnerDirectory::open(network.env_dir())?.create_private_child("stock-pq")?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        for member in epoch.committee {
            let peer = network
                .peers()
                .iter()
                .position(|peer| {
                    peer.bls_public_key() == Some(member.validator.public_key())
                        && peer.bls_pop() == Some(member.proof_of_possession.as_slice())
                })
                .ok_or_else(|| eyre!("signed Global voter is absent from the local harness"))?;
            committee.push(FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession,
            });
            let slot = voters.len();
            exchange.create_child(format!("archive-{slot}"))?;
            exchange.create_child(format!("witness-{slot}"))?;
            voters.push(peer);
            // Disposable enrollment only. Trust the local launcher for the
            // native identities and these public pins, never the proof mirror.
            let native = member.validator.public_key();
            ensure!(
                native.try_algorithm().ok() == Some(Algorithm::MlDsa),
                "expected native ML-DSA consensus"
            );
            let digest = Hash::new(native.to_bytes().1);
            let name = format!("keys-{}.norito", hex::encode(digest.as_ref()));
            let (finality, witness): (PublicKey, PublicKey) = loop {
                if let Some(bytes) = exchange.read_optional(&name, 8192)? {
                    break norito::decode_canonical_with_limits(
                        &bytes,
                        norito::canonical_decode_limits(bytes.len()),
                    )?;
                }
                ensure!(
                    tokio::time::Instant::now() < deadline,
                    "missing Stock key enrollment at validator slot {slot}"
                );
                sleep(Duration::from_millis(100)).await;
            };
            ensure!(
                finality.algorithm() == Algorithm::MlDsa
                    && witness.algorithm() == Algorithm::MlDsa
                    && finality != witness,
                "expected independent ML-DSA validator keys"
            );
            pins.push(finality);
            witnesses.push((native.clone(), witness));
        }
        let verifier = SumeragiPqVerifierV1::new(
            &genesis,
            network.network_id(),
            network.chain_id().as_str(),
            committee.clone(),
            pins.clone(),
        )?;
        let policy = StockFinalityPolicyV1 {
            genesis: genesis.encode_wire()?,
            network: network.network_id(),
            chain: network.chain_id().as_str().to_owned(),
            initial_keys: pins,
            witnesses,
            initial: committee,
            schema: StockStatePolicyV1::World(
                iroha_core::state::State::native_world_schema_hash_v1().map_err(|e| eyre!(e))?,
            ),
            first: 2,
            last: epoch.authorization.last_height,
        };
        Ok(Self {
            verifier,
            balances: custody::Balances::new(accounts, operator, bystander, pricing),
            policy,
            voters,
            exchange,
            next_read: 0,
            genesis: None,
            successors: Vec::new(),
            prefix_bytes: 0,
        })
    }

    /// Check every publisher, including the one that must resume its original
    /// signing reservation after restart. Different honest quorum subsets are
    /// permitted, but every archive must bind the exact same execution.
    async fn validator_votes(&self, challenge: &PqChallengeV1) -> Result<Vec<(u8, Signature)>> {
        let height = challenge.height();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        let mut selected = None;
        for (slot, &peer) in self.voters.iter().enumerate() {
            let path = self.exchange.path().join(format!("archive-{slot}"));
            let decision = loop {
                match PqArchivedDecisionV1::read(&path, height) {
                    Ok(decision) => break decision,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        ensure!(
                            tokio::time::Instant::now() < deadline,
                            "missing validator PQ archive at slot {slot}, height {height}"
                        );
                        sleep(Duration::from_millis(100)).await;
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            let mut replay = self.verifier.clone();
            decision.verify(&mut replay)?;
            ensure!(
                replay.tip_digest() == Some(challenge.message())
                    && decision.beacon.is_none()
                    && decision
                        .votes
                        .iter()
                        .any(|(voter, _)| usize::from(*voter) == slot),
                "validator {slot} did not co-sign the selected execution at {height}"
            );
            if peer == 3 {
                selected = Some(decision.votes);
            }
        }
        selected.ok_or_else(|| eyre!("missing restarted validator quorum"))
    }

    /// A new challenged cut and exact Stock quorum for every wallet read.
    /// Reuse the verified prefix and recheck the supplied native tip, including
    /// its PQ digest, in StockTrustV1::prepare. Never cache the World response.
    async fn witnessed_cut<'a>(
        &mut self,
        network: &Network,
        trust: &'a StockTrustV1,
        session: &'a ReplayGameSessionV1,
    ) -> Result<WitnessedCut<'a>> {
        // Each witness must see its own peer's challenged native cut. Omit
        // peer zero so that the restarted validator also supplies a witness.
        let read = self.next_read;
        ensure!(read < 16, "exhausted disposable Stock read budget");
        self.next_read = read + 1;
        let height = self
            .verifier
            .authenticated_height()
            .ok_or_else(|| eyre!("missing PQ tip"))?;
        // Start all three independent challenges together. A slow peer must
        // not delay issuing another peer's challenge. Collect in slot order
        // and require all responses, including the restarted peer's own cut.
        let voters = self
            .voters
            .iter()
            .copied()
            .enumerate()
            .filter(|&(_, index)| index != 0);
        let verifier = &self.verifier;
        let exchange = &self.exchange;
        let replies = futures_util::future::try_join_all(voters.map(|(slot, index)| {
            Box::pin(async move {
                let cut = Box::pin(world_cut(network, &network.peers()[index])).await?;
                let membership =
                    StockMembershipV1::World(norito::encode_canonical(&cut.world_snapshot)?);
                let pending = trust.prepare(
                    verifier,
                    &cut.attestation.body.finality_proof,
                    &membership,
                    session.session_id,
                    session,
                )?;
                // Each daemon selects its own archived tip, checks membership
                // and repeats the replay. No signing preimage crosses this boundary.
                let directory = exchange.open_child(format!("witness-{slot}"))?;
                let request = (height, session.clone(), membership.clone());
                ensure!(
                    norito::canonical_frame_len(&request)?
                        <= StockFinalityPolicyV1::MAX_EVIDENCE_BYTES,
                    "oversized Stock witness request"
                );
                let name = format!("request-{read}.norito");
                directory.write_atomic(
                    &name,
                    &norito::encode_canonical(&request)?,
                    PublishMode::CreateNew,
                )?;
                let reply = format!("response-{read}.norito");
                let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
                let response = loop {
                    if let Some(bytes) = directory.read_optional(
                        &reply,
                        iroha_wallet::stock::StockWitnessCollectorV1::MAX_RESPONSE_BYTES,
                    )? {
                        ensure!(
                            directory.remove_private(&name)?,
                            "missing private Stock request"
                        );
                        break bytes.to_vec();
                    }
                    ensure!(
                        tokio::time::Instant::now() < deadline,
                        "no Stock witness from validator slot {slot} at height {height}"
                    );
                    sleep(Duration::from_millis(100)).await;
                };
                Ok::<_, eyre::Report>((response, (index == 3).then_some((pending, membership))))
            })
        }))
        .await?;
        let mut responses = Vec::with_capacity(replies.len());
        let mut selected = None;
        for (response, cut) in replies {
            responses.push(response);
            if cut.is_some() {
                selected = cut;
            }
        }
        let (pending, membership) =
            selected.ok_or_else(|| eyre!("missing restarted peer witness"))?;
        let mut collector = pending.collect_witnesses();
        for response in &responses {
            collector.accept(response)?;
        }
        Ok(WitnessedCut {
            checked: collector.finish()?,
            membership,
            responses,
        })
    }

    /// The desktop consumes the original decision frames, never an archive
    /// partition. Only this isolated fixture may publish a synthetic World cut.
    /// Write the height after the observation and all missing decisions.
    fn publish_pages(
        &self,
        exchange: &PrivateDirectory,
        from: u64,
        session: &ReplayGameSessionV1,
        membership: &StockMembershipV1,
        responses: &[Vec<u8>],
        stage: &str,
    ) -> Result<()> {
        let through = self
            .verifier
            .authenticated_height()
            .ok_or_else(|| eyre!("missing verified tip"))?;
        ensure!(
            from > 0 && from <= through,
            "invalid Stock publication range"
        );
        for height in from..=through {
            let page = if height == 1 {
                StockHistoryPageV1 {
                    genesis: self.genesis.clone(),
                    successors: Vec::new(),
                }
            } else {
                let step = self
                    .successors
                    .get(usize::try_from(height - 2)?)
                    .ok_or_else(|| eyre!("missing verified decision"))?;
                ensure!(step.proof.height() == height, "noncontiguous Stock history");
                StockHistoryPageV1 {
                    genesis: None,
                    successors: vec![step.clone()],
                }
            };
            exchange.write_atomic(
                &format!("history-{height}.norito"),
                &page.encode_frame()?,
                PublishMode::CreateNew,
            )?;
        }
        let observation = StockObservationV1 {
            session: session.clone(),
            membership: membership.clone(),
            responses: responses.to_vec(),
        };
        exchange.write_atomic(
            &format!("{stage}-observation.norito"),
            &observation.encode_frame()?,
            PublishMode::CreateNew,
        )?;
        exchange.write_atomic(
            &format!("{stage}-height.txt"),
            through.to_string().as_bytes(),
            PublishMode::CreateNew,
        )?;
        Ok(())
    }

    /// The small archive remains a separate oracle for the desktop page stream.
    async fn wallet_read<'a>(
        &mut self,
        network: &Network,
        trust: &'a StockTrustV1,
        session: &'a ReplayGameSessionV1,
        previous: Option<StockPositionV1>,
        exchange: Option<&PrivateDirectory>,
        execution: bool,
    ) -> Result<(StockPositionV1, VerifiedStockReadV1<'a>, Vec<u8>)> {
        let WitnessedCut {
            checked,
            membership,
            responses,
        } = Box::pin(self.witnessed_cut(network, trust, session)).await?;
        let tip = self
            .successors
            .last()
            .ok_or_else(|| eyre!("missing terminal execution"))?;
        self.balances
            .verify(&self.verifier, &tip.proof, &membership, session)?;
        if let Some(dir) = exchange {
            let (stage, from) = if execution {
                let prior = previous.map_or(0, |position| position.height);
                (
                    "execution",
                    prior.checked_add(1).ok_or_else(|| eyre!("invalid prior"))?,
                )
            } else {
                ("approval", 1)
            };
            self.publish_pages(dir, from, session, &membership, &responses, stage)?;
        }
        let evidence = StockEvidenceV1 {
            genesis: self
                .genesis
                .clone()
                .ok_or_else(|| eyre!("missing original genesis"))?,
            successors: self.successors.clone(),
            session: session.clone(),
            membership,
            responses,
        };
        ensure!(
            norito::canonical_frame_len(&evidence)? <= StockFinalityPolicyV1::MAX_EVIDENCE_BYTES,
            "complete Stock evidence exceeds the wallet transport limit"
        );
        let frame = norito::encode_canonical(&evidence)?;
        let public = StockFinalityPolicyV1::read(
            &norito::encode_canonical(&self.policy)?,
            &frame,
            network.network_id(),
            session.session_id,
            previous,
        )?;
        ensure!(
            public.session == *session
                && self.verifier.authenticated_height() == Some(public.tip.height)
                && self.verifier.tip_digest() == Some(&public.tip.digest),
            "wallet replay diverged from the validator streams"
        );
        Ok((public.tip, checked, frame))
    }

    /// Extend exactly once per height, retaining progress across the real peer restart.
    /// Return the unique authenticated input and execution of the exact transaction.
    async fn prove_through(
        &mut self,
        network: &Network,
        through: u64,
        approved: &SignedTransaction,
    ) -> Result<(u64, CommittedTransaction)> {
        let start = self
            .verifier
            .authenticated_height()
            .unwrap_or(0)
            .checked_add(1)
            .and_then(std::num::NonZeroU64::new)
            .ok_or_else(|| eyre!("finality height exhausted"))?;
        ensure!(
            (start.get()..=self.policy.last.min(128)).contains(&through),
            "expected a new Global decision within the test epoch"
        );
        let mut streams = Vec::new();
        for index in &self.voters {
            streams.push(
                network.peers()[*index]
                    .client()
                    .account_client()
                    .blocks()
                    .subscribe(start)
                    .await?,
            );
        }
        let mut executed = None;
        for height in start.get()..=through {
            let mut first: Option<SumeragiFinalityProof> = None;
            let mut challenge: Option<PqChallengeV1> = None;
            for (slot, stream) in streams.iter_mut().enumerate() {
                let block = stream
                    .try_next()
                    .await?
                    .ok_or_else(|| eyre!("validator stream ended before height {height}"))?;
                let proof = SumeragiFinalityProof {
                    block_header: block.header(),
                    block_wire: block.encode_wire()?,
                    committee: self.policy.initial.clone(),
                };
                ensure!(
                    proof.height() == height,
                    "validator stream skipped a height"
                );
                if height == 1 {
                    ensure!(
                        first.as_ref().is_none_or(|original| original == &proof),
                        "validator streams disagree on genesis execution"
                    );
                } else {
                    // This short permissioned fixture has one fixed Global committee.
                    // A boundary without a separately authorized next assignment fails.
                    let candidate = self.verifier.challenge(&proof, None)?;
                    ensure!(
                        candidate.committee() == self.policy.initial
                            && candidate.keys().get(slot) == self.policy.initial_keys.get(slot)
                            && challenge
                                .as_ref()
                                .is_none_or(|prior| prior.message() == candidate.message()),
                        "Global vote identity or execution differs at height {height}"
                    );
                    challenge.get_or_insert(candidate);
                }
                first.get_or_insert(proof);
            }
            let proof = first.ok_or_else(|| eyre!("missing Global decision"))?;
            self.prefix_bytes = self
                .prefix_bytes
                .checked_add(proof.block_wire.len())
                .filter(|&used| used <= StockFinalityPolicyV1::MAX_EVIDENCE_BYTES)
                .ok_or_else(|| eyre!("Stock block prefix exceeds the wallet transport limit"))?;
            if height == 1 {
                self.verifier.verify_genesis(&proof)?;
                let start = norito::encode_canonical(&(self.policy.clone(), proof.clone()))?;
                self.exchange
                    .write_atomic("start.norito", &start, PublishMode::CreateNew)?;
                self.exchange.sync()?;
                self.genesis = Some(proof);
                continue;
            }
            let challenge = challenge.ok_or_else(|| eyre!("missing Global challenge"))?;
            let votes = Box::pin(self.validator_votes(&challenge)).await?;
            ensure!(votes.len() == challenge.quorum(), "wrong test quorum size");
            let receipt = self.verifier.verify(&proof, None, &votes)?;
            ensure!(
                self.verifier.tip_digest() == Some(challenge.message()),
                "PQ digest changed"
            );
            self.successors.push(StockSuccessorV1 {
                proof,
                next_keys: None,
                beacon: None,
                votes,
            });
            let block = receipt.block();
            self.balances.charge(block)?;
            if let Some(index) = block.network_entrypoints().position(|entry| {
                matches!(entry, TransactionEntrypoint::External(tx) if tx.hash() == approved.hash())
            }) {
                ensure!(executed.is_none(), "game transaction appeared in multiple blocks");
                assert_paid_game_transaction(block, approved)?;
                let entrypoint = block.network_entrypoint_at(index)
                    .ok_or_else(|| eyre!("missing Stock transaction"))?.clone();
                let input = u32::try_from(index)?;
                let (index, output) = block.network_execution_output_at(input)
                    .ok_or_else(|| eyre!("missing Stock output"))?;
                let committed = CommittedTransaction {
                    block_hash: block.hash(),
                    entrypoint_hash: entrypoint.hash(),
                    entrypoint_proof: block.network_input_proof(input)
                        .ok_or_else(|| eyre!("missing Stock input proof"))?,
                    entrypoint,
                    output_hash: HashOf::new(output),
                    output_proof: block.output_proof(index)
                        .ok_or_else(|| eyre!("missing Stock output proof"))?,
                    output: output.clone(),
                };
                receipt.verify_committed_transaction(&network.network_id(), &committed)?;
                executed = Some((height, committed));
            }
        }
        for stream in streams {
            stream.close().await?;
        }
        executed
            .ok_or_else(|| eyre!("signed game transaction missing from PQ-authenticated history"))
    }
}

async fn run(wallet: RelayWallet, operator: Option<KeyPair>, gate: &'static str) -> Result<()> {
    run_priced(wallet, operator, gate, Pricing::Standard).await
}

async fn run_priced(
    wallet: RelayWallet,
    operator: Option<KeyPair>,
    gate: &'static str,
    pricing: Pricing,
) -> Result<()> {
    init_instruction_registry();
    let profile = compiled_execution_profile_v1(&stock_replay_profile_id_v1())
        .ok_or_else(|| eyre!("Stock replay profile is missing from this build"))?;
    ensure!(
        profile.profile_id == stock_replay_profile_id_v1() && profile.target_soundness_bits == 0,
        "expected the native Stock replay profile without succinct proof claims"
    );

    let drivers = [test_key(81)?, test_key(82)?];
    let accounts = [account(&drivers[0]), account(&drivers[1]), wallet.account()];
    let observer = account(&test_key(84)?);
    let control = operator.as_ref().map(account);
    // A cold restart can outlast the wallet's 60-second freshness limit.
    // As in desktop mode, charge a nonparticipant for the intervening block.
    let activity = if pricing == Pricing::OneXor {
        Some(test_key(87)?)
    } else {
        wallet
            .exchange()
            .map(|_| KeyPair::try_random_with_algorithm(Algorithm::MlDsa))
            .transpose()?
    };
    let bystander = activity.as_ref().map(account);
    let (builder, _profile) = wallet_profile(wallet.exchange().is_some(), || {
        pricing.configure(custody::builder(
            &accounts,
            control.as_ref(),
            bystander.as_ref(),
        )?)
    })?;
    let builder = builder
        .with_ml_dsa_validators()
        .with_genesis_keypair(stock_genesis::authority())
        .with_genesis_instruction(Register::account(Account::new(observer.clone())))
        .with_genesis_instruction(Grant::account_permission(
            CanReadCertifiedOriginals,
            observer,
        ));
    let network = sandbox::start_network_async_or_skip(builder, gate)
        .await?
        .ok_or_else(|| eyre!("Stock release gate cannot succeed with sandbox startup skipped"))?;
    let result = Box::pin(timeout(Duration::from_mins(20), async {
        ensure!(
            network.peers().len() == 4,
            "expected exactly four validators"
        );
        let mut finality = Box::pin(TestFinality::new(
            &network, accounts, control, bystander, pricing,
        ))
        .await?;
        let trust = StockTrustV1::from_pinned_roster(
            finality.policy.network,
            finality.policy.chain.clone(),
            finality.policy.schema,
            finality.policy.first..=finality.policy.last,
            finality.policy.witnesses.clone(),
        )?;
        let (source, checkpoint) =
            Box::pin(publish_terminal_priced(&network, drivers, pricing)).await?;
        // Both checks authenticate the published checkpoint independently.
        // Finish them before restart without serializing the two block reads.
        let through = height(&network.peers()[0].client()).await?;
        futures_util::future::try_join(
            Box::pin(assert_replicas(&network, &source, 4)),
            Box::pin(finality.prove_through(&network, through, &checkpoint)),
        )
        .await?;

        // Recover the actual signed prefix from the same store. No second
        // genesis or fixture record is supplied to the restarted process.
        let layers: Vec<_> = network
            .config_layers()
            .map(|layer| ConfigLayer(layer.into_owned()))
            .collect();
        let peer = &network.peers()[3];
        peer.shutdown().await;
        ensure!(!peer.is_running(), "fourth validator did not stop");
        peer.start_checked(layers.iter(), None).await?;
        Box::pin(assert_replicas(&network, &source, 4)).await?;
        if let Some(key) = &activity {
            // The tip on a quiet test chain may now be minutes old. Exercise
            // a real intervening block, without relying on the drivers, the
            // wallet or the snapshot observer to sign a refresh. This account
            // has no grant. The fee and the unchanged race are both audited.
            let other = client(peer, key)?;
            let signed = prepare_instruction(
                &other,
                Log::new(Level::INFO, "Stock test network resumed".to_owned()),
                fees(),
            )
            .await?;
            ensure!(
                other
                    .account_client()
                    .submit_transaction_and_wait(&signed)
                    .await?
                    == signed.hash(),
                "wrong intervening transaction"
            );
            let at = height(&other).await?;
            let (executed, _) = Box::pin(finality.prove_through(&network, at, &signed)).await?;
            ensure!(
                at == through + 1
                    && executed == at
                    && record(&other, source.session_id).await? == source,
                "intervening block changed the terminal Stock session"
            );
        }
        // A separate client may transport the externally signed transaction.
        // It cannot sign the fee quote or the transaction for the wallet.
        let relay_client = match &wallet {
            RelayWallet::Native(key) => client(peer, key)?,
            RelayWallet::Desktop { .. } => peer.client(),
        };
        let (settled, position) = Box::pin(settle(
            &network,
            &relay_client,
            &wallet,
            &source,
            &mut finality,
            &trust,
            operator.is_some(),
        ))
        .await?;
        if let Some(operator) = operator {
            let control_client = client(peer, &operator)?;
            Box::pin(claim::enable_receiving(
                &network,
                &control_client,
                &settled,
                &mut finality,
            ))
            .await?;
            let claim_wallet = match &wallet {
                RelayWallet::Desktop { key, exchange } => RelayWallet::Desktop {
                    key: key.clone(),
                    exchange: exchange.create_child("claim")?,
                },
                RelayWallet::Native(_) => wallet,
            };
            Box::pin(claim::redeem(
                &network,
                &relay_client,
                &claim_wallet,
                &settled,
                &mut finality,
                &trust,
                position,
            ))
            .await?;
        }
        Ok(())
    }))
    .await;
    network.shutdown().await;
    result.map_err(|_| eyre!("four-validator Stock gate exceeded twenty minutes"))?
}

/// Driver wallets and separate, non-spending input keys live only in this step.
async fn publish_terminal(
    network: &Network,
    drivers: [KeyPair; 2],
) -> Result<(ReplayGameSessionV1, SignedTransaction)> {
    publish_terminal_priced(network, drivers, Pricing::Standard).await
}

async fn publish_terminal_priced(
    network: &Network,
    drivers: [KeyPair; 2],
    pricing: Pricing,
) -> Result<(ReplayGameSessionV1, SignedTransaction)> {
    selection::check(network).await?;
    let clients = [
        client(&network.peers()[0], &drivers[0])?,
        client(&network.peers()[0], &drivers[1])?,
    ];
    let host = &clients[0];
    let session_id = Hash::new(b"stock-retained-checkpoint-four-validator-gate-v1");
    let mut rules = manifest(stock_application_id_v1(), stock_replay_profile_id_v1());
    rules.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    // Stake and Nexus charges use the test network's actual global XOR asset.
    let asset_definition: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    pricing
        .submit(
            host,
            OpenGameSessionV1 {
                session_id,
                manifest: rules.clone(),
                asset_definition: asset_definition.clone(),
                stake: Quantity::from(pricing.stake()),
                join_deadline_height: height(host).await? + 100,
            },
        )
        .await?;
    let opened = record(host, session_id).await?;
    ensure!(
        opened.network_id == network.network_id()
            && opened.session_id == session_id
            && opened.manifest == rules
            && opened.manifest_hash
                == game_message_hash_v1(&opened.network_id, "session-manifest", &rules)
            && opened.asset_definition == asset_definition
            && opened.stake == Quantity::from(pricing.stake())
            && opened.liability.is_zero()
            && opened.payout_claims.is_empty(),
        "Stock entry terms changed"
    );
    let gameplay = [test_key(91)?, test_key(92)?];
    for (slot, driver) in clients.iter().enumerate() {
        pricing
            .submit(
                driver,
                JoinGameSessionV1 {
                    session_id,
                    input_key: gameplay[slot].public_key().clone(),
                    application_data: vec![u8::try_from(slot)?],
                    resources: Vec::new(),
                    invitation: None,
                    expected_manifest_hash: opened.manifest_hash,
                    expected_asset_definition: asset_definition.clone(),
                    expected_stake: Quantity::from(pricing.stake()),
                },
            )
            .await?;
    }
    pricing
        .submit(host, StartGameSessionV1 { session_id })
        .await?;
    let started = record(host, session_id).await?;
    ensure!(
        started.phase == GamePhaseV1::Playing
            && started.participants.len() == 2
            && started.liability == Quantity::from(pricing.prize())
            && started.payout_claims.is_empty(),
        "unexpected Stock admission state"
    );
    for (slot, player) in started.participants.iter().enumerate() {
        ensure!(
            player.account == account(&drivers[slot])
                && player.input_key == *gameplay[slot].public_key()
                && player.application_data == [u8::try_from(slot)?],
            "unexpected Stock admission at slot {slot}"
        );
    }
    // The first driver accelerates and the second stays still, leaving
    // the race open until the hard time limit. Retain every input byte.
    let replay = [1_u8, 0].repeat(usize::try_from(RACE_MAX_TICKS_V1)?);
    let checkpoint = derive_stock_checkpoint_v1(&started, &replay)?;
    ensure!(
        checkpoint.terminal && checkpoint.tick == RACE_MAX_TICKS_V1,
        "wrong terminal tick"
    );
    let mut signed = SignedStockCheckpointV1 {
        checkpoint,
        replay,
        signatures: Vec::new(),
    };
    let message = stock_checkpoint_message_v1(&started, &signed);
    for (slot, key) in gameplay.iter().enumerate() {
        signed.signatures.push(GameSlotSignatureV1 {
            slot: u8::try_from(slot)?,
            signature: Signature::new(key.private_key(), &message),
        });
    }
    let approved = pricing
        .prepare(
            host,
            CommitStockCheckpointV1 {
                session_id,
                checkpoint: signed.clone(),
                frontier: None,
            },
        )
        .await?;
    ensure!(
        host.account_client()
            .submit_transaction_and_wait(&approved)
            .await?
            == approved.hash(),
        "wrong Stock checkpoint confirmation"
    );
    let source = record(host, session_id).await?;
    ensure!(
        source.phase == GamePhaseV1::AwaitingProof
            && source.next_tick == RACE_MAX_TICKS_V1
            && source.checkpoint.as_ref() == Some(&signed)
            && source.participants == started.participants
            && source.verification_id.is_none()
            && source.result.is_none()
            && source.liability == Quantity::from(pricing.prize())
            && source.payout_claims.is_empty(),
        "consensus did not retain the signed terminal Stock checkpoint"
    );
    Ok((source, approved))
}

async fn settle(
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    expected: &ReplayGameSessionV1,
    finality: &mut TestFinality,
    trust: &StockTrustV1,
    defer: bool,
) -> Result<(ReplayGameSessionV1, StockPositionV1)> {
    let relayer = &wallet.account();
    let session_id = expected.session_id;
    let source = record(relay, session_id).await?;
    ensure!(
        &source == expected,
        "restarted validator returned a different source"
    );
    let (position, authenticated, approval_frame) =
        Box::pin(finality.wallet_read(network, trust, &source, None, wallet.exchange(), false))
            .await?;
    ensure!(
        authenticated.settlement_source()? == source.encode(),
        "wallet selected a different Stock source"
    );
    ensure!(
        source
            .participants
            .iter()
            .all(|p| &p.account != relayer && &AccountId::new(p.input_key.clone()) != relayer),
        "the Stock relayer must be independent of both drivers"
    );
    let (proof, outcome) = derive_stock_settlement_v1(&source)?;
    verify_stock_settlement_v1(&source, &proof, &outcome)?;
    ensure!(
        proof.proof_bytes == stock_source_commitment_v1(&source)
            && outcome.terminal_tick == RACE_MAX_TICKS_V1
            && outcome.winner_slots == [0],
        "incorrect retained-source commitment, terminal tick or winner"
    );
    let statement_hash =
        game_message_hash_v1(&source.network_id, "execution-statement", &proof.statement);
    let verification_id = game_message_hash_v1(
        &source.network_id,
        "execution-proof-verification",
        &(proof.profile_id, statement_hash),
    );
    let proof_hash = Hash::new(proof.encode());
    let before = position.height;
    let approved = Box::pin(approval::sign(
        network,
        relay,
        wallet,
        finality,
        trust,
        approval::Request {
            source: &source,
            outcome: &outcome,
            position,
            approval_frame: &approval_frame,
            instruction: SettleStockSessionV1::new(session_id, proof, outcome.clone()).into(),
            action: StockActionV1::Settle,
        },
    ))
    .await?;
    let tx_hash = relay
        .account_client()
        .submit_transaction_and_wait(&approved)
        .await?;
    ensure!(tx_hash == approved.hash(), "wrong settlement confirmation");
    let settled = record(relay, session_id).await?;
    let at = settled
        .terminal_at_height
        .ok_or_else(|| eyre!("missing Stock settlement height"))?;
    ensure!(
        at > before && at <= height(relay).await?,
        "incorrect Stock finality height"
    );
    let mut expected = source.clone();
    expected.revision += 1;
    expected.phase = GamePhaseV1::Settled;
    expected.result = Some(outcome);
    expected.verification_id = Some(verification_id);
    expected.terminal_at_height = Some(at);
    if !defer {
        expected.liability = Quantity::zero();
    }
    expected.payout_claims = vec![GamePayoutClaimV1 {
        slot: 0,
        amount: Quantity::from(finality.balances.pricing.prize()),
        remaining: expected.liability.clone(),
    }];
    ensure!(
        settled == expected,
        "Stock settlement changed history or the expected payment and reserve"
    );
    validate_retained_stock_history_v1(&settled)?;
    Box::pin(assert_replicas(network, &settled, 4)).await?;
    let peers: Vec<_> = network.peers().iter().collect();
    Box::pin(assert_finalized_state_at(
        network,
        &peers,
        at,
        Some(&approved),
    ))
    .await?;
    let (executed, committed) = Box::pin(finality.prove_through(network, at, &approved)).await?;
    ensure!(
        executed == at,
        "PQ decision differs from the reported Stock settlement height"
    );
    let (executed_position, after, execution_frame) = Box::pin(finality.wallet_read(
        network,
        trust,
        &settled,
        Some(position),
        wallet.exchange(),
        true,
    ))
    .await?;
    after.verify_settlement(&authenticated, approved.hash_as_entrypoint(), &committed)?;
    ensure!(
        after.claim_source().is_ok() == defer,
        "wallet claim availability disagrees with the reconciled reserve"
    );
    // Run the portable verifier used by the desktop bridge on the same actual
    // executed entrypoint. Only the isolated test wallet can read the frames.
    let confirmed = StockFinalityPolicyV1::verify_receipt(
        &norito::encode_canonical(&finality.policy)?,
        &approval_frame,
        &execution_frame,
        network.network_id(),
        session_id,
        position,
        approved.hash_as_entrypoint(),
    )?;
    ensure!(
        confirmed.tip == executed_position && confirmed.session == settled,
        "desktop receipt and native ledger verification disagree"
    );
    let receipt = ExecutionProofVerificationV1 {
        profile_id: settled.profile_id,
        statement_hash,
        proof_hash,
        verified_at_height: at,
    };
    for peer in peers {
        ensure!(
            verification(&peer.client(), verification_id).await? == receipt,
            "Stock receipt differs from the exact finalized envelope"
        );
    }
    wallet.publish_receipt(
        executed_position,
        &approved,
        &source,
        &settled,
        &execution_frame,
    )?;
    let award = &settled.payout_claims[0];
    eprintln!(
        "Stock settlement with four local ML-DSA-65 publishers: height={at} transaction={tx_hash} receipt={verification_id} stake={} winner=0 paid={} liability={}",
        source.stake,
        award.amount.checked_sub(&award.remaining)?,
        settled.liability
    );
    Ok((settled, executed_position))
}

/// Check the authorization bytes separately from the unsigned intent hash,
/// then join the exact network input to its authenticated execution output.
pub(super) fn assert_paid_game_transaction(
    block: &SignedBlock,
    approved: &SignedTransaction,
) -> Result<()> {
    let fee_asset: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    let mut matches = 0;
    for (index, entry) in block.network_entrypoints().enumerate() {
        let TransactionEntrypoint::External(input) = entry else {
            continue;
        };
        if input.hash() != approved.hash() {
            continue;
        }
        input.verify_signature()?;
        ensure!(
            input.encode() == approved.encode(),
            "game transaction authorization changed"
        );
        let (_, output) = block
            .network_output_at(u32::try_from(index)?)
            .ok_or_else(|| eyre!("missing Stock execution output"))?;
        let fee = output
            .result
            .nexus_fee_receipt()
            .ok_or_else(|| eyre!("missing Stock fee receipt"))?;
        let [limit] = approved.fee_payment_intent().charge_limits() else {
            return Err(eyre!("expected one approved Stock fee limit"));
        };
        ensure!(
            output.result.0.is_ok()
                && limit.kind == FeeChargeKind::Nexus
                && limit.asset_definition_id == fee_asset
                && fee.fee_amount <= limit.max_amount
                && fee.program_revision.is_none()
                && fee.source_id == *Hash::from(input.hash_as_entrypoint()).as_ref()
                && fee.block_height == block.header().height().get()
                && fee.fee_asset_id == fee_asset
                && fee.debit_source == FeeDebitSource::Account(approved.authority().clone())
                && !fee.fee_amount.is_zero(),
            "Stock transaction did not execute successfully with an authority-paid fee"
        );
        matches += 1;
    }
    ensure!(
        matches == 1,
        "approved Stock transaction must appear exactly once"
    );
    Ok(())
}
