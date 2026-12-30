//! Ordinary-account principal funding, private certification and ordinary redemption on sixteen peers.
use super::*;
use iroha_data_model::nexus::account_bridge::*;
use zeroize::Zeroizing;

pub(super) struct Leg {
    pub(super) principal: PrivateSettlementAuditNoteOpeningV1,
    spending_secret: Zeroizing<[u8; 32]>,
    pub(super) fee: Option<(PrivateSettlementAuditNoteOpeningV1, [u8; 32])>,
    origin: [PrivacyCommitmentV1; 2],
    seed: Zeroizing<[u8; 32]>,
    pub(super) redeem_blinding: [u8; 32],
}

impl Drop for Leg {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.redeem_blinding.zeroize();
        if let Some((_, secret)) = self.fee.as_mut() {
            secret.zeroize();
        }
    }
}

impl Leg {
    fn new(amount: u128, reimbursement: bool) -> Result<Self> {
        let make_note = |value| -> Result<_> {
            let secret = rand::random::<[u8; 32]>();
            let mut opening = PrivateSettlementAuditNoteOpeningV1 {
                active: true,
                commitment: PrivacyCommitmentV1::new([0; 32]),
                value,
                spending_authority: derive_note_authority_v1(&secret)?,
                rho: rand::random(),
                blinding: rand::random(),
                memo_digest: rand::random(),
                dummy_domain: None,
            };
            prepare_atomic_private_settlement_funding_note_v1(&mut opening)?;
            Ok((opening, secret))
        };
        let (principal, secret) = make_note(amount)?;
        let fee = reimbursement.then(|| make_note(5)).transpose()?;
        // Activation contains cover and, on the designated leg, the existing fee liquidity.
        // The ordinary payer's principal is introduced only by the later signed debit.
        let cover = || PrivacyCommitmentV1::new(rand::random());
        let origin = [
            cover(),
            fee.as_ref().map_or_else(cover, |(note, _)| note.commitment),
        ];
        ensure!(!origin.contains(&principal.commitment) && origin[0] != origin[1]);
        Ok(Self {
            principal,
            spending_secret: Zeroizing::new(secret),
            fee,
            origin,
            seed: Zeroizing::new(rand::random()),
            redeem_blinding: rand::random(),
        })
    }

    pub(super) fn material(&self, index: usize, purpose: &[u8]) -> [u8; 32] {
        Sha256::new()
            .chain_update(b"iroha.account-benchmark.wallet.v1")
            .chain_update(self.seed.as_slice())
            .chain_update((index as u64).to_be_bytes())
            .chain_update(purpose)
            .finalize()
            .into()
    }

    pub(super) fn retirement_authority(
        &self,
        network: iroha_data_model::NetworkId,
    ) -> Result<[u8; 32]> {
        Ok(
            PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new(self.redeem_blinding))?
                .redemption_authority(network),
        )
    }

    pub(super) fn wallet_funding(&self) -> PrivateSettlementFunding {
        PrivateSettlementFunding {
            opening: self.principal.clone(),
            spending_secret: *self.spending_secret,
            input_commitments: self.origin,
        }
    }
}
pub(super) struct Payment {
    pub(super) batch: PrivateSettlementAccountBatchV1,
    pub(super) legs: Vec<Leg>,
}
impl Payment {
    fn new(
        network: iroha_data_model::NetworkId,
        governed: &[GovernedLeg],
        data: &[PrivateSettlementLegPrivateData],
    ) -> Result<Self> {
        ensure!(governed.len() == 3 && data.len() == 3);
        let mut batch = PrivateSettlementAccountBatchV1 {
            network_id: network,
            debits: vec![],
            credits: vec![],
        };
        let mut legs = Vec::new();
        for (index, (gov, terms)) in governed.iter().zip(data).enumerate() {
            let leg = Leg::new(terms.amount, index == 0)?;
            for (direction, signer, blinding, binding) in [
                (
                    PrivateSettlementAccountDirectionV1::Fund,
                    &terms.payer,
                    leg.principal.blinding,
                    PrivateSettlementAccountNoteBindingV1::Funding(leg.principal.commitment),
                ),
                (
                    PrivateSettlementAccountDirectionV1::Redeem,
                    &terms.recipient,
                    leg.redeem_blinding,
                    PrivateSettlementAccountNoteBindingV1::Redemption,
                ),
            ] {
                let bucket = AssetId::new(
                    gov.governance.body.asset_definition_id.clone(),
                    AccountId::new(signer.public_key().clone()),
                );
                let quantity = Quantity::from(terms.amount);
                let note = PrivateSettlementAccountNoteV1 {
                    route: gov.route,
                    pool_id: gov.governance.body.pool_id,
                    slot: 0,
                    binding,
                };
                let ticket = PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new(blinding))?
                    .commitment(network, direction, &bucket, &quantity, note)?;
                let row = PrivateSettlementAccountRowV1 {
                    ticket,
                    bucket,
                    quantity,
                    atomic_scale: 0,
                };
                match direction {
                    PrivateSettlementAccountDirectionV1::Fund => batch.debits.push(row),
                    PrivateSettlementAccountDirectionV1::Redeem => batch.credits.push(row),
                }
            }
            legs.push(leg);
        }
        batch.debits.sort_by_key(|r| r.ticket);
        batch.credits.sort_by_key(|r| r.ticket);
        batch.authorization_for_pools(
            governed
                .iter()
                .map(|leg| (leg.route, leg.governance.body.pool_id)),
        )?;
        Ok(Self { batch, legs })
    }
}

#[test]
fn wallet_authorizes_the_debit_principal_and_only_the_designated_fee_note() -> Result<()> {
    use iroha_core_privacy::privacy_engines::atomic_private_settlement::inspect_atomic_private_settlement_authorized_leg_v1;

    let network = iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xF8)),
    );
    // Account tickets bind the complete cohort, including the ordered routes.
    let routes = measurement_routes_v1(3)?;
    let assets = (0..routes.len())
        .map(cbdc_asset_definition_id)
        .collect::<Vec<_>>();
    let pools = private_settlement_account_pools_v1(network, &routes, &assets)?;
    let governed = governed_legs_for_pools(&routes, 301, 401, Some(&assets), Some(&pools))?;
    let data: Vec<_> = (0..3).map(default_private_settlement_leg_data).collect();
    let plan = Payment::new(network, &governed, &data)?;
    let mut misplaced = pools;
    misplaced.swap(0, 1);
    assert_eq!(
        plan.batch
            .authorization_for_pools(routes.into_iter().zip(misplaced)),
        Err(PrivateSettlementAccountTicketErrorV1)
    );
    let intent = proof_manifest(network, 302, 400, &governed)?.proof_intent();
    for (i, leg) in plan.legs.iter().enumerate() {
        let funding = leg.wallet_funding();
        assert!(
            !funding
                .input_commitments
                .contains(&leg.principal.commitment)
        );
        let authorized = wallet_input::authorize_with_account_leg(
            &intent,
            i,
            &governed[i].governance,
            &data[i],
            funding,
            Some((leg, &plan.batch)),
            None,
        )?;
        let inspection = inspect_atomic_private_settlement_authorized_leg_v1(
            &intent,
            u8::try_from(i)?,
            &authorized,
        )?;
        let terms = authorized.plaintext();
        assert!(terms.account_batch.as_ref() == Some(&plan.batch));
        assert_eq!(terms.inputs[0].commitment, leg.principal.commitment);
        assert_eq!(inspection.input_ids.len(), if i == 0 { 2 } else { 1 });
        if let Some((fee, _)) = &leg.fee {
            assert_eq!(terms.inputs[1].commitment, fee.commitment);
        }
        assert_eq!(
            terms.outputs[0].note.spending_authority,
            leg.retirement_authority(network)?
        );
        assert!(!terms.outputs[1].note.active);
    }
    Ok(())
}

#[test]
fn account_payment_rejects_generic_note_pools() -> Result<()> {
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xF8)),
    );
    let governed = governed_legs(&measurement_routes_v1(3)?, 301, 401)?;
    let data: Vec<_> = (0..3).map(default_private_settlement_leg_data).collect();
    let Err(error) = Payment::new(network, &governed, &data) else {
        return Err(eyre!("account payment accepted pools outside the cohort"));
    };
    assert!(
        error
            .downcast_ref::<PrivateSettlementAccountTicketErrorV1>()
            .is_some()
    );
    Ok(())
}

#[cfg(unix)]
fn pay(client: &Client, instructions: Vec<InstructionBox>) -> Result<SignedTransaction> {
    let account = client.account_client();
    let tx = account.sign_transaction(account.prepare_transaction(
        iroha::client::AccountTransactionDraft::new(
            instructions,
            bounded_nexus_fee(),
            Metadata::default(),
        ),
    )?)?;
    ensure!(client.submit_transaction_and_wait(&tx)? == tx.hash());
    Ok(tx)
}

#[cfg(unix)]
fn balances(
    network: &Network,
    batch: &PrivateSettlementAccountBatchV1,
    funded: bool,
    redeemed: bool,
) -> Result<()> {
    let rows = batch.debits.iter().chain(&batch.credits);
    let ids = rows.clone().map(|r| r.bucket.clone()).collect::<Vec<_>>();
    // Each customer keeps one unrelated unit in the same ordinary bucket.
    // Every observation must therefore succeed, including the pre-credit and
    // post-debit observations.
    let reserve = Quantity::from(1_u64);
    let mut expected = Vec::with_capacity(ids.len());
    for (index, row) in rows.enumerate() {
        let retains_payment = if index < batch.debits.len() {
            !funded
        } else {
            redeemed
        };
        expected.push(if retains_payment {
            reserve.checked_add(&row.quantity)?
        } else {
            reserve.clone()
        });
    }
    // Global balance queries on a participant's Torii endpoint are proxied.
    // Read the authoritative buckets directly. The independent evidence for
    // every replica is its local State publication of the certified result.
    let primary = network
        .validators()
        .first()
        .ok_or_else(|| eyre!("missing global validator"))?
        .client();
    let client = primary.client();
    let started = Instant::now();
    loop {
        let height = client.get_privacy_capabilities()?.committed_height;
        let mut actual = Vec::with_capacity(ids.len());
        for id in &ids {
            let asset = client
                .query_single(FindAssetById::new(id.clone()))
                .wrap_err("read the exact global balance of a payment account")?;
            ensure!(
                &asset.id == id,
                "ordinary balance query returned another bucket"
            );
            actual.push(asset.value().clone());
        }
        if client.get_privacy_capabilities()?.committed_height == height && actual == expected {
            return Ok(());
        }
        ensure!(
            started.elapsed() < FINALITY_TIMEOUT,
            "ordinary balances did not converge"
        );
        thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(unix)]
fn boundary(
    history: &[iroha_core::sumeragi::certified_chain::CertifiedBlock],
    tx: &SignedTransaction,
) -> Result<HarnessJsonValue> {
    let mut found = None;
    for row in history {
        let committed = row.committed();
        let block = committed.block();
        for (i, entry) in block.network_entrypoints().enumerate() {
            if let TransactionEntrypoint::External(signed) = entry
                && signed == tx
            {
                let (_, out) = block
                    .network_execution_output_at(u32::try_from(i)?)
                    .ok_or_else(|| eyre!("missing transaction result"))?;
                ensure!(
                    out.result().is_ok() && found.is_none(),
                    "monetary transaction rejected or repeated"
                );
                let h = committed
                    .header()
                    .ok_or_else(|| eyre!("genesis monetary boundary"))?;
                found = Some(
                    norito::json!({"instance": (h.instance.to_string()),"height": (committed.height()),
                    "block": (committed.core_hash().to_string()), "result": (committed.result().to_string())}),
                );
            }
        }
    }
    found.ok_or_else(|| eyre!("certified history omitted a monetary transaction"))
}

#[cfg(unix)]
#[test]
#[ignore = "sixteen standalone validators with signed DA, real APZ1 proofs and ordinary account funding"]
fn settlement_from_actual_debit_to_final_credit_on_sixteen_validators() -> Result<()> {
    let worker = thread::Builder::new()
        .name("account-payment".into())
        .stack_size(TEST_STACK_BYTES)
        .spawn(run_account_payment)?;
    worker
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[cfg(unix)]
fn run_account_payment() -> Result<()> {
    use rand::seq::SliceRandom;
    let context = "account_funded_private_settlement";
    let shape = TopologyShape::new(3);
    let mut payments = (0..3)
        .map(|index| {
            (
                cbdc_asset_definition_id(index),
                PrivateSettlementLegPrivateData {
                    payer: KeyPair::random_with_algorithm(Algorithm::Ed25519),
                    recipient: KeyPair::random_with_algorithm(Algorithm::Ed25519),
                    amount: 100,
                    memo: vec![],
                },
            )
        })
        .collect::<Vec<_>>();
    // One authored genesis carrier preserves the signed FASTPQ input limit.
    // Its three fee mints are within the per-carrier monetary bounds.
    let mut endowments = Vec::<InstructionBox>::new();
    for (_, payment) in &payments {
        let source = AccountId::new(payment.payer.public_key().clone());
        let receiver = AccountId::new(payment.recipient.public_key().clone());
        endowments.extend([
            InstructionBox::from(Register::account(Account::new(source.clone()))),
            Register::account(Account::new(receiver)).into(),
            Mint::asset_quantity(
                NEXUS_FEE_SEED_BALANCE,
                AssetId::new(nexus_fee_asset_definition_id(), source),
            )
            .into(),
        ]);
    }
    let builder = n3_smoke_builder_with_genesis(shape, vec![endowments])
        .with_base_seed(format!(
            "account-bridge-{}",
            hex::encode(rand::random::<[u8; 16]>())
        ))
        .with_config_layer(|layer| {
            layer.write(
                ["logger", "filter"],
                format!(
                    "{N3_DIAGNOSTIC_LOG_FILTER},iroha_core::state::publication::balance_clock=debug"
                ),
            );
        });
    let started = sandbox::start_network_blocking_or_skip(builder, context)?;
    let (network, runtime) = sandbox::enforce_network_start_requirement(started, context)?
        .ok_or_else(|| eyre!("sixteen-process network is required"))?;
    let run = (|| -> Result<()> {
        ensure!(network.all_peers().count() == 16);
        let sponsor = network.client();
        // Public setup is done in asset order. The private permutation is sampled afterwards.
        for (asset, payment) in &payments {
            let source = AccountId::new(payment.payer.public_key().clone());
            let receiver = AccountId::new(payment.recipient.public_key().clone());
            pay(
                &sponsor,
                vec![
                    Register::asset_definition(AssetDefinition::new(
                        asset.clone(),
                        "Settlement asset",
                        NumericSpec::integer(),
                        AssetBalancePolicy::Global,
                        Some(settlement_domain_id()),
                    ))
                    .into(),
                    Mint::asset_quantity(
                        payment
                            .amount
                            .checked_add(1)
                            .ok_or_else(|| eyre!("fixture supply overflow"))?,
                        AssetId::new(asset.clone(), source.clone()),
                    )
                    .into(),
                    Mint::asset_quantity(1_u64, AssetId::new(asset.clone(), receiver)).into(),
                ],
            )?;
        }
        payments.shuffle(&mut rand::rng());
        let (assets, data): (Vec<_>, Vec<_>) = payments.into_iter().unzip();
        let network_id = network.network_id();
        let height = require_genesis_private_note_profile(&sponsor)?;
        let expiry = height + 1000;
        let routes = routes_from_network(&network, shape)?;
        let pools = private_settlement_account_pools_v1(network_id, &routes, &assets)?;
        let governed =
            governed_legs_for_pools(&routes, height, expiry, Some(&assets), Some(&pools))?;
        let committees = committees_from_network(&network, shape, &routes)?;
        let plan = Payment::new(network_id, &governed, &data)?;
        for (leg, gov) in plan.legs.iter().zip(&governed) {
            let mut initial = leg.origin;
            initial.sort_unstable();
            pay(
                &sponsor,
                vec![
                    ActivatePrivateSettlementPoolV1::from_restricted(
                        &gov.governance,
                        initial.to_vec(),
                    )?
                    .into(),
                ],
            )?;
        }
        balances(&network, &plan.batch, false, false)?;
        let digest = plan.batch.authorization(data.len())?;
        let expires_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis(),
        )? + 3_600_000;
        let signed_funding = benchmark_fanout(plan.batch.debits.len(), |index| {
            let row = &plan.batch.debits[index];
            let i = data
                .iter()
                .position(|t| &AccountId::new(t.payer.public_key().clone()) == row.bucket.account())
                .ok_or_else(|| eyre!("missing funding signer"))?;
            let leg = &plan.legs[i];
            let note = PrivateSettlementAccountNoteV1 {
                route: routes[i],
                pool_id: pools[i],
                slot: 0,
                binding: PrivateSettlementAccountNoteBindingV1::Funding(leg.principal.commitment),
            };
            let secret = PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new(
                leg.principal.blinding,
            ))?;
            let lock = prepare_private_settlement_account_funding_v1(
                network_id,
                &row.bucket,
                &row.quantity,
                note,
                &secret,
                digest,
                expires_ms,
            )?;
            let client = network.validators()[0]
                .client_for(row.bucket.account(), data[i].payer.private_key().clone());
            pay(&client, vec![lock.into()])
        })?;
        let authority = sponsor
            .client()
            .get_privacy_capabilities()?
            .committed_height;
        validate_pool_activation_context(&governed, authority, expiry)?;
        let manifest = proof_manifest(network_id, authority, expiry, &governed)?;
        observer_cannot_recompute_the_mapping(&manifest, &governed, &assets)?;
        let applied = thread::scope(|scope| -> Result<_> {
            let observer = scope.spawn(|| balances(&network, &plan.batch, true, false));
            let wallet = benchmark_one_call::Case::with_accounts(
                &network,
                &sponsor,
                &governed,
                &data,
                &committees,
                &manifest,
                Some(&plan),
            )?;
            let payment =
                wallet.measure(&network, &sponsor, &governed, &committees, Instant::now());
            observer
                .join()
                .map_err(|_| eyre!("funding balance observer panicked"))??;
            payment
        })?;
        ensure!(wait_for_identical_receipt(&network, manifest.bundle_id)? == applied.receipt);
        balances(&network, &plan.batch, true, true)?;
        let history = authenticated_native_history(&network, &sponsor)?;
        // Ordinary accounts and asset definitions are public. The openings that
        // identify a specific private pool or match its account tickets are restricted.
        for row in &history {
            let wire = row.committed().block().encode_wire()?;
            for (leg, governance) in plan.legs.iter().zip(&governed) {
                for opening in [
                    &governance.governance.body.asset_binding_salt,
                    &leg.principal.blinding,
                    &leg.redeem_blinding,
                ] {
                    ensure!(
                        !wire
                            .windows(opening.len())
                            .any(|window| window == opening.as_slice()),
                        "public block disclosed a pool or ticket opening"
                    );
                }
            }
        }
        let funded = signed_funding
            .iter()
            .map(|tx| boundary(&history, tx))
            .collect::<Result<Vec<_>>>()?;
        let credited = boundary(&history, &applied.submit.transaction)?;
        for height in funded
            .iter()
            .chain(std::iter::once(&credited))
            .map(|v| {
                v.get("height")
                    .and_then(|x| x.as_u64())
                    .ok_or_else(|| eyre!("missing monetary height"))
            })
            .collect::<Result<BTreeSet<_>>>()?
        {
            let (finality, _) = collect_signed_rs16_finality(
                &network,
                &runtime,
                height,
                FinalityObservationV1::LiveTransport(
                    (height == applied.receipt.finalized_height).then_some(&applied.fees),
                ),
                None,
            )?;
            ensure!(finality.observations == 16);
        }
        let snaps = network.startup_snapshot();
        ensure!(snaps.len() == 16);
        let mut boots = Vec::with_capacity(snaps.len());
        for (peer, snapshot) in network.all_peers().zip(snaps) {
            let pid = runtime
                .block_on(peer.process_id())
                .ok_or_else(|| eyre!("validator exited before clock collection"))?;
            let stdout = snapshot
                .logs
                .stdout_log
                .ok_or_else(|| eyre!("missing validator log"))?;
            boots.push(norito::json!({
                "validator": (peer.id().to_string()),
                "pid": (pid),
                "stdout": (stdout.to_string_lossy().to_string())
            }));
        }
        let campaign = norito::json!({
            "clock_domain": "single_host_boot",
            "boots": (boots),
            "funded": (funded),
            "settled": (credited.clone()),
            "redeemed": (vec![credited]),
            "proof_generation_ms": (applied.proof_generation),
            "public_blocks_checked_for_openings": (history.len()),
            "wallet_observations_ms": {
                "restricted_upload_and_availability": (applied.restricted_upload_availability),
                "auditor_response": (applied.auditor_response),
                "committee_verification": (applied.committee_verification),
                "prepare": (applied.prepare),
                "prepare_registration": (applied.prepare_registration),
                "commit": (applied.commit),
                "global_finality": (applied.global_finality)
            }
        });
        let path = std::env::var_os("IROHA_ACCOUNT_SETTLEMENT_RESULT")
            .ok_or_else(|| eyre!("result destination missing"))?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        file.write_all(&canonical_harness_json_bytes(&campaign)?)?;
        file.sync_all()?;
        let result = std::process::Command::new("python3")
            .arg("-B")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../scripts/private_settlement_account_timing.py"
            ))
            .arg(path)
            .output()?;
        ensure!(
            result.status.success(),
            "State publication evidence failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        println!("{}", String::from_utf8(result.stdout)?);
        Ok(())
    })();
    runtime.block_on(network.shutdown());
    run
}

/// An observer knows the network, heights, fee digest, sponsor, every route, pool and
/// governance digest, and the cohort's assets. Recomputing either public commitment from
/// those values for every route and asset must match nothing, while the secret salts
/// reproduce the published values for the true pairs.
fn observer_cannot_recompute_the_mapping(
    manifest: &AtomicPrivateSettlementV1,
    governed: &[GovernedLeg],
    assets: &[AssetDefinitionId],
) -> Result<()> {
    use iroha_data_model::nexus::{
        private_settlement_asset_binding_commitment_v1,
        private_settlement_reimbursement_terms_commitment_v1,
    };
    use sha2::Digest as _;
    ensure!(governed.len() == assets.len() && manifest.legs.len() == governed.len());
    let reimbursement_leg = usize::from(manifest.reimbursement_leg_ordinal);
    let reimbursement = |asset: &AssetDefinitionId, salt: [u8; 32]| {
        private_settlement_reimbursement_terms_commitment_v1(
            manifest.network_id,
            manifest.reimbursement_leg_ordinal,
            manifest.legs[reimbursement_leg].route,
            manifest.sponsor(),
            asset,
            5,
            manifest.fee_intent_digest,
            manifest.expiry_height,
            salt,
        )
    };
    // The salt this test used before it mixed in the secret governance salt: only public values.
    let public_salts = governed.iter().map(|leg| {
        let mut digest = sha2::Sha256::new();
        digest.update(PRIVATE_SETTLEMENT_REIMBURSEMENT_SALT_DOMAIN_V1);
        digest.update(manifest.network_id.as_bytes());
        digest.update(manifest.authority_context_height.to_le_bytes());
        digest.update(manifest.expiry_height.to_le_bytes());
        digest.update(manifest.fee_intent_digest.as_ref());
        digest.update(leg.governance.governance_digest.as_ref());
        <[u8; 32]>::from(digest.finalize())
    });
    for salt in public_salts {
        for asset in assets {
            ensure!(
                reimbursement(asset, salt)? != manifest.reimbursement_terms_commitment,
                "the reimbursement commitment is recomputable from public values"
            );
        }
    }
    let secret =
        private_settlement_reimbursement_terms_salt(manifest, &governed[reimbursement_leg]);
    ensure!(
        reimbursement(
            &governed[reimbursement_leg]
                .governance
                .body
                .asset_definition_id,
            secret
        )? == manifest.reimbursement_terms_commitment,
        "the secret reimbursement salt reproduces the published commitment"
    );
    for (ordinal, (leg, published)) in governed.iter().zip(&manifest.legs).enumerate() {
        let candidates = [
            bytes(0x70 + u8::try_from(ordinal)?),
            *leg.governance.governance_digest.as_ref(),
            *manifest.network_id.as_bytes(),
        ];
        for asset in assets {
            for salt in candidates {
                ensure!(
                    private_settlement_asset_binding_commitment_v1(
                        published.route,
                        published.pool_id,
                        asset,
                        salt
                    )? != published.asset_binding_commitment,
                    "a pool's asset binding is recomputable from public values"
                );
            }
        }
        ensure!(
            private_settlement_asset_binding_commitment_v1(
                published.route,
                published.pool_id,
                &leg.governance.body.asset_definition_id,
                leg.governance.body.asset_binding_salt,
            )? == published.asset_binding_commitment,
            "the secret binding salt reproduces the published commitment"
        );
    }
    Ok(())
}
