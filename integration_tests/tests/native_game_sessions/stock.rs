//! Stock release gate using the native four-validator harness in `core_api`.
//!
//! Two drivers sign a complete checkpoint. A third account reads it back after
//! validator restart and pays the normal fee to settle without any driver key.
//! Each local validator runs the supervised ML-DSA-65 publisher alongside
//! native BLS finality. Each daemon keeps both secret keys private and publishes
//! its finality and Stock witness public keys before the first successor.
//! This network has no production custody or funding.

#[path = "stock/quote.rs"]
mod quote;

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
    query::CommittedTransaction,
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
        StockActionV1, StockEvidenceV1, StockFinalityPolicyV1, StockMembershipV1, StockOrderV1,
        StockPositionV1, StockStatePolicyV1, StockSuccessorV1, StockTrustV1, VerifiedStockReadV1,
    },
};

#[test]
fn stock_gate_future_is_send() -> Result<()> {
    fn assert_send<T: Send>(_: T) {}

    // Check the entire read and restart path without polling the network future.
    assert_send(run(
        RelayWallet::Native(test_key(83)?),
        stringify!(stock_gate_future_is_send),
    ));
    Ok(())
}

#[test]
#[ignore = "explicit Stock gate: requires the stock_pq_validator example as TEST_NETWORK_BIN_IROHAD"]
fn ml_dsa_stock_relayer_settles_after_restart_four_validators() -> Result<()> {
    run_game_gate(|| async {
        run(
            RelayWallet::Native(test_key(83)?),
            stringify!(ml_dsa_stock_relayer_settles_after_restart_four_validators),
        )
        .await
    })
}

#[test]
#[ignore = "requires the desktop wallet's private test exchange and stock_pq_validator"]
fn desktop_wallet_settles_after_restart_four_validators() -> Result<()> {
    run_game_gate(|| async {
        let path = std::env::var_os("STOCK_TEST_EXCHANGE")
            .ok_or_else(|| eyre!("Start this gate from the desktop wallet native reader test"))?;
        let exchange = PrivateDirectory::open(path)?;
        let public = exchange.read("public.bin", 1952)?;
        ensure!(public.len() == 1952, "expected an ML-DSA-65 public key");
        let key = PublicKey::from_bytes(Algorithm::MlDsa, &public)?;
        run(
            RelayWallet::Desktop { key, exchange },
            stringify!(desktop_wallet_settles_after_restart_four_validators),
        )
        .await
    })
}

/// The desktop owns a fresh signing key. This process can only request
/// a fee quote and one reviewed settlement over the private test exchange.
enum RelayWallet {
    Native(KeyPair),
    Desktop {
        key: PublicKey,
        exchange: PrivateDirectory,
    },
}

impl RelayWallet {
    fn account(&self) -> AccountId {
        match self {
            Self::Native(key) => account(key),
            Self::Desktop { key, .. } => AccountId::new(key.clone()),
        }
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
    async fn new(network: &Network) -> Result<Self> {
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
            let name = format!("keys-{}.norito", hex::encode(native.to_bytes().1));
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
        session: &'a GameSessionRecordV1,
    ) -> Result<WitnessedCut<'a>> {
        // Each witness must see its own peer's challenged native cut. Omit
        // peer zero so that the restarted validator also supplies a witness.
        let mut selected = None;
        let mut responses = Vec::new();
        let read = self.next_read;
        ensure!(read < 8, "exhausted disposable Stock read budget");
        self.next_read = read + 1;
        let height = self
            .verifier
            .authenticated_height()
            .ok_or_else(|| eyre!("missing PQ tip"))?;
        for (slot, &index) in self.voters.iter().enumerate() {
            if index == 0 {
                continue;
            }
            let cut = Box::pin(world_cut(network, &network.peers()[index])).await?;
            let membership =
                StockMembershipV1::World(norito::encode_canonical(&cut.world_snapshot)?);
            let pending = trust.prepare(
                &self.verifier,
                &cut.attestation.body.finality_proof,
                &membership,
                session.session_id,
                session,
            )?;
            // Each daemon selects its own archived tip, checks membership
            // and repeats the replay. No signing preimage crosses this boundary.
            let directory = self.exchange.open_child(format!("witness-{slot}"))?;
            let request = (height, session.clone(), membership.clone());
            ensure!(
                norito::canonical_frame_len(&request)? <= StockFinalityPolicyV1::MAX_EVIDENCE_BYTES,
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
            loop {
                if let Some(bytes) = directory.read_optional(
                    &reply,
                    iroha_wallet::stock::StockWitnessCollectorV1::MAX_RESPONSE_BYTES,
                )? {
                    responses.push(bytes.to_vec());
                    ensure!(
                        directory.remove_private(&name)?,
                        "missing private Stock request"
                    );
                    break;
                }
                ensure!(
                    tokio::time::Instant::now() < deadline,
                    "no Stock witness from validator slot {slot} at height {height}"
                );
                sleep(Duration::from_millis(100)).await;
            }
            if index == 3 {
                selected = Some((pending, membership));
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

    /// Assemble both real wallet frames and independently replay the whole prefix
    /// before and after settlement. The complete hash inventory stays in memory.
    async fn wallet_read<'a>(
        &mut self,
        network: &Network,
        trust: &'a StockTrustV1,
        session: &'a GameSessionRecordV1,
        previous: Option<StockPositionV1>,
    ) -> Result<(StockPositionV1, VerifiedStockReadV1<'a>, Vec<u8>)> {
        let WitnessedCut {
            checked,
            membership,
            responses,
        } = Box::pin(self.witnessed_cut(network, trust, session)).await?;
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
                votes,
            });
            let block = receipt.block();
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

async fn run(wallet: RelayWallet, gate: &'static str) -> Result<()> {
    init_instruction_registry();
    let profile = compiled_execution_profile_v1(&stock_replay_profile_id_v1())
        .ok_or_else(|| eyre!("Stock replay profile is missing from this build"))?;
    ensure!(
        !profile.qualified,
        "expected the unqualified zero-stake Stock profile"
    );

    let drivers = [test_key(81)?, test_key(82)?];
    let accounts = [account(&drivers[0]), account(&drivers[1]), wallet.account()];
    let observer = account(&test_key(84)?);
    let builder = game_network_builder(&accounts)?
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
        let mut finality = Box::pin(TestFinality::new(&network)).await?;
        let trust = StockTrustV1::from_pinned_roster(
            finality.policy.network,
            finality.policy.chain.clone(),
            finality.policy.schema,
            finality.policy.first..=finality.policy.last,
            finality.policy.witnesses.clone(),
        )?;
        let (source, checkpoint) = Box::pin(publish_terminal(&network, drivers)).await?;
        Box::pin(assert_replicas(&network, &source, 4)).await?;
        let through = height(&network.peers()[0].client()).await?;
        Box::pin(finality.prove_through(&network, through, &checkpoint)).await?;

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
        // A separate client may transport the externally signed transaction.
        // It cannot sign the fee quote or the transaction for the wallet.
        let relay_client = match &wallet {
            RelayWallet::Native(key) => client(peer, key)?,
            RelayWallet::Desktop { .. } => peer.client(),
        };
        Box::pin(settle(
            &network,
            &relay_client,
            &wallet,
            &source,
            &mut finality,
            &trust,
        ))
        .await
    }))
    .await;
    network.shutdown().await;
    result.map_err(|_| eyre!("four-validator Stock gate exceeded twenty minutes"))?
}

/// Driver wallets and separate, non-spending input keys live only in this step.
async fn publish_terminal(
    network: &Network,
    drivers: [KeyPair; 2],
) -> Result<(GameSessionRecordV1, SignedTransaction)> {
    let clients = [
        client(&network.peers()[0], &drivers[0])?,
        client(&network.peers()[0], &drivers[1])?,
    ];
    let host = &clients[0];
    let session_id = Hash::new(b"stock-retained-checkpoint-four-validator-gate-v1");
    let rules = manifest(stock_application_id_v1(), stock_replay_profile_id_v1());
    // Match the dedicated wallet's pool and Nexus fee asset even at zero stake.
    let asset_definition: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    submit_instruction(
        host,
        OpenGameSessionV1 {
            session_id,
            manifest: rules.clone(),
            asset_definition: asset_definition.clone(),
            stake: Quantity::zero(),
            join_deadline_height: height(host).await? + 100,
        },
        fees(),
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
            && opened.stake.is_zero(),
        "Stock entry terms changed"
    );
    let gameplay = [test_key(91)?, test_key(92)?];
    for (slot, driver) in clients.iter().enumerate() {
        submit_instruction(
            driver,
            JoinGameSessionV1 {
                session_id,
                input_key: gameplay[slot].public_key().clone(),
                application_data: vec![u8::try_from(slot)?],
                resources: Vec::new(),
                invitation: None,
                expected_manifest_hash: opened.manifest_hash,
                expected_asset_definition: asset_definition.clone(),
                expected_stake: Quantity::zero(),
            },
            fees(),
        )
        .await?;
    }
    submit_instruction(host, StartGameSessionV1 { session_id }, fees()).await?;
    let started = record(host, session_id).await?;
    ensure!(
        started.phase == GamePhaseV1::Playing
            && started.participants.len() == 2
            && started.liability.is_zero()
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
    let mut signed = SignedGameCheckpointV1 {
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
    let approved = prepare_instruction(
        host,
        CommitGameCheckpointV1 {
            session_id,
            checkpoint: signed.clone(),
            frontier: None,
        },
        fees(),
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
            && source.liability.is_zero()
            && source.payout_claims.is_empty(),
        "consensus did not retain the signed terminal Stock checkpoint"
    );
    Ok((source, approved))
}

async fn settle(
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    expected: &GameSessionRecordV1,
    finality: &mut TestFinality,
    trust: &StockTrustV1,
) -> Result<()> {
    let relayer = &wallet.account();
    let session_id = expected.session_id;
    let source = record(relay, session_id).await?;
    ensure!(
        &source == expected,
        "restarted validator returned a different source"
    );
    let (position, authenticated, approval_frame) =
        Box::pin(finality.wallet_read(network, trust, &source, None)).await?;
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
    let before = height(relay).await?;
    ensure!(
        before == position.height,
        "Stock source advanced before the fee quote"
    );
    let creation_time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let ttl = Duration::from_secs(120);
    let mut builder = TransactionBuilder::new(source.network_id, relayer.clone(), fees())
        .with_instructions([SettleGameSessionV1::new(session_id, proof, outcome.clone())]);
    builder.set_creation_time(creation_time).set_ttl(ttl);
    let mut payload = builder.into_payload()?;
    let intent = match wallet {
        RelayWallet::Native(_) => {
            relay
                .account_client()
                .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
                .await?
                .intent
        }
        RelayWallet::Desktop { key, exchange } => {
            quote::quote(relay, &payload, key, exchange).await?
        }
    };
    let [charge] = intent.charge_limits() else {
        return Err(eyre!("expected exactly one Stock fee limit"));
    };
    ensure!(
        payload.fee_payment.has_same_payer_and_gas_bound(&intent)
            && charge.kind == FeeChargeKind::Nexus
            && charge.asset_definition_id == source.asset_definition
            && !charge.max_amount.is_zero()
            && charge.max_amount <= Quantity::from(1_000_000_u32),
        "unexpected Stock fee payer, asset or limit"
    );
    let max_fee = charge.max_amount.clone();
    payload.fee_payment = intent;
    let requested = TransactionBuilder::from_payload(payload)?;
    let approved = match wallet {
        RelayWallet::Native(_) => {
            // The wallet owns the approval and signature. Its test-only confirmation
            // checks the exact reviewed digest and outcome, with no ambient signing API.
            let temp = tempfile::tempdir()?;
            let store = WalletStore::open(&temp.path().join("wallets"), None)?;
            let context = WalletNetwork::new(
                network.network_id(),
                network.chain_id(),
                relay.client().endpoint().clone(),
                relay.client().account_chain_discriminant(),
            )?;
            let wallet =
                store.import_key_pair("stock-relayer", &context, relay.client().key_pair())?;
            let order = StockOrderV1 {
                wallet,
                session_id,
                revision: source.revision,
                xor_asset: source.asset_definition.clone(),
                max_fee,
                creation_time_ms: u64::try_from(creation_time.as_millis())?,
                ttl_ms: u64::try_from(ttl.as_millis())?,
                action: StockActionV1::Settle,
            };
            tokio::task::block_in_place(|| {
                store.approve_stock(
                    &order,
                    &requested.encode_payload(),
                    || {
                        // Refresh under a new signed challenge on all three wallet reads.
                        let cut = tokio::runtime::Handle::current()
                            .block_on(Box::pin(finality.witnessed_cut(network, trust, &source)))?;
                        Ok(cut.checked)
                    },
                    |review| {
                        ensure!(
                            // The review borrows the wallet's exact selection.
                            std::ptr::eq(review.order, &order)
                                && review.height == position.height
                                && review.session == &source
                                && review.outcome == &outcome
                                && review.awards == [Quantity::zero(), Quantity::zero()]
                                && review.payload_hash == requested.payload_hash(),
                            "Stock wallet review differs from the requested zero-stake action"
                        );
                        Ok(Some(review.payload_hash))
                    },
                )
            })?
        }
        RelayWallet::Desktop { key, exchange } => {
            // One-time private files. Publish metadata last so the desktop
            // never observes a partial request or a mixed evidence snapshot.
            let endpoint = relay.client().endpoint();
            ensure!(
                endpoint.scheme() == "http" && endpoint.host_str() == Some("127.0.0.1"),
                "account inspection requires the test network on IPv4 loopback"
            );
            let port = endpoint
                .port()
                .ok_or_else(|| eyre!("expected local Torii port"))?;
            let request = norito::json!({
                "torii_port": (port),
                "network_hex": (hex::encode(source.network_id.encode())),
                "session_id": (session_id),
                "asset_definition": (source.asset_definition.to_string()),
                "max_fee": (max_fee.to_string()),
                "height": (position.height.to_string()),
                "digest_hex": (hex::encode(position.digest))
            });
            exchange.write_atomic(
                "policy.norito",
                &norito::encode_canonical(&finality.policy)?,
                PublishMode::CreateNew,
            )?;
            exchange.write_atomic("approval.norito", &approval_frame, PublishMode::CreateNew)?;
            exchange.write_atomic(
                "payload.bin",
                &requested.encode_payload(),
                PublishMode::CreateNew,
            )?;
            exchange.write_atomic(
                "request.json",
                &norito::json::to_vec(&request)?,
                PublishMode::CreateNew,
            )?;
            let signed = signature(exchange, "signature.bin").await?;
            let transaction = requested.try_build_with_signature(signed, key)?;
            // The app and Rust independently build the versioned signed
            // envelope. An intent hash alone would not compare the signature
            // or the authority witness actually supplied to the ledger.
            let envelope = transaction.encode_versioned();
            ensure!(
                exchange.read("signed.bin", envelope.len())?.as_slice() == envelope.as_slice(),
                "browser and Rust assembled different signed transactions"
            );
            transaction
        }
    };
    ensure!(
        approved.network_id() == Some(&source.network_id)
            && approved.authority() == relayer
            && relayer.single_key_algorithm() == Ok(Algorithm::MlDsa),
        "settlement requires the independent ML-DSA-65 relayer on the original network"
    );
    approved.verify_signature()?;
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
    ensure!(
        settled == expected,
        "Stock settlement rewrote history or created a liability"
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
    let (executed_position, after, execution_frame) =
        Box::pin(finality.wallet_read(network, trust, &settled, Some(position))).await?;
    after.verify_settlement(&authenticated, approved.hash_as_entrypoint(), &committed)?;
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
    if let RelayWallet::Desktop { exchange, .. } = wallet {
        let result = norito::json!({
            "height": (confirmed.tip.height.to_string()),
            "digest_hex": (hex::encode(confirmed.tip.digest)),
            "hash_hex": (hex::encode(approved.hash_as_entrypoint().as_ref()))
        });
        exchange.write_atomic("execution.norito", &execution_frame, PublishMode::CreateNew)?;
        exchange.write_atomic(
            "receipt.json",
            &norito::json::to_vec(&result)?,
            PublishMode::CreateNew,
        )?;
    }
    eprintln!(
        "Stock settlement with four local ML-DSA-65 publishers: height={at} transaction={tx_hash} receipt={verification_id}"
    );
    Ok(())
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
