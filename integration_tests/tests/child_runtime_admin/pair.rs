//! Exercise the issuer, prover, deployed contract and replay ledgers on the upgraded child.

use super::*;
use iroha_core::{
    fastpq::FastpqSourceOpeningBuildLimits,
    state::{State, StorageReadOnly as _, WorldReadOnly as _, prove_axt_transfers_for_testing},
};
use iroha_data_model::{
    ValidationFail,
    account::AccountController,
    asset::AssetDefinitionId,
    block::proofs::TrustedBlockProofAnchor,
    fastpq::TransferTranscript,
    isi::space_directory::PublishSpaceDirectoryManifest,
    nexus::{
        AssetPermissionManifest, AxtAnchoredSpendV1, AxtHandleIssuerContextV1,
        AxtSourceTransferReplayKeyV1, MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1, ManifestVersion,
        UniversalAccountId,
    },
    transaction::error::TransactionRejectionReason,
};
use iroha_executor_data_model::permission::{
    account::{AccountAliasPermissionScope, CanManageAccountAlias},
    nexus::CanPublishSpaceDirectoryManifestForUaid,
};
use pair_contract::Deployment;
use tokio::runtime::Runtime;

fn issuer() -> KeyPair {
    KeyPair::from_seed(vec![0x33; 32], Algorithm::Ed25519)
}

fn uaid() -> UniversalAccountId {
    UniversalAccountId::from_hash(Hash::new(b"child-runtime-pair-issuer"))
}

fn principal() -> Result<AssetDefinitionId> {
    Ok(AssetDefinitionId::derive_from_components(
        DomainId::try_new("fees", LABEL)?,
        "pair_principal".parse()?,
    ))
}

/// Only provision the identities, permissions and funds. No active manifest,
/// receipt, host, issuer counter or spend is present at genesis.
pub(super) fn builder() -> Result<NetworkBuilder> {
    let owner = AccountId::new(child_owner().public_key().clone());
    let public = issuer().public_key().clone();
    let domain = DomainId::try_new("fees", LABEL)?;
    let fee_asset = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let additional = vec![
        Register::account(
            Account::new(AccountId::new(public.clone()))
                .with_uaid(Some(uaid()))
                .with_controller(Some(AccountController::single(public))),
        )
        .into(),
        Grant::account_permission(
            CanPublishSpaceDirectoryManifestForUaid {
                dataspace: home(),
                uaid: uaid(),
            },
            ALICE_ID.clone(),
        )
        .into(),
        Grant::account_permission(
            CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Domain(domain.clone()),
            },
            owner.clone(),
        )
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            principal()?,
            "Pair principal",
            AssetBalancePolicy::DataspaceRestricted,
            Some(domain),
        ))
        .into(),
        Mint::asset_quantity(
            20_000_000_u32,
            AssetId::with_scope(fee_asset, owner, AssetBalanceScope::Dataspace(home())),
        )
        .into(),
    ];
    child_with_accounts(false, parent(), additional)
}

struct Source {
    height: u64,
    call: Hash,
    transcripts: Vec<TransferTranscript>,
    timestamp_ms: u64,
}

/// A single paid input with two equal transfers. Their positions in the
/// certified execution, not their amounts, distinguish the two redemptions.
fn transfer(network: &Network, owner: &KeyPair) -> Result<Source> {
    let sender = AccountId::new(owner.public_key().clone());
    let asset = principal()?;
    let from = AssetId::with_scope(
        asset.clone(),
        sender.clone(),
        AssetBalanceScope::Dataspace(home()),
    );
    let payment: Vec<InstructionBox> = vec![
        Mint::asset_quantity(10_u32, from.clone()).into(),
        Transfer::asset_quantity(from.clone(), 2_u32, ALICE_ID.clone()).into(),
        Transfer::asset_quantity(from, 2_u32, ALICE_ID.clone()).into(),
    ];
    let client = network.validators()[0].client_for(&sender, owner.private_key().clone());
    let hash = client.submit_all(payment, fee())?;
    let height = applied_on_every_validator(network, hash)?;
    let mut source = None;
    verify_history_with_tip(network, height, |verified| {
        let block = verified.block();
        ensure!(block.network_entrypoint_count() == 1);
        let tx = block
            .external_transactions()
            .next()
            .ok_or_else(|| eyre!("missing source"))?;
        ensure!(tx.hash() == hash);
        tx.verify_signature()?;
        let entry = tx.hash_as_entrypoint();
        let anchor = TrustedBlockProofAnchor::from_verified_finality(block, verified, &entry)?;
        let proof = block
            .network_execution_proof(&entry)
            .ok_or_else(|| eyre!("missing source proof"))?;
        ensure!(proof.verify(&anchor) && proof.output_proof.output().result().is_ok());
        let call = Hash::from(entry);
        let transcripts = proof
            .fastpq_transcripts
            .get(&call)
            .ok_or_else(|| eyre!("missing source transcripts"))?;
        let deltas = transcripts.iter().flat_map(|item| &item.deltas);
        ensure!(
            deltas.clone().count() == 2
                && deltas
                    .into_iter()
                    .all(|delta| delta.asset_definition == asset
                        && delta.from_account == sender
                        && delta.to_account == *ALICE_ID
                        && delta.amount == Quantity::from(2_u32))
        );
        let retained = source.get_or_insert_with(|| Source {
            height,
            call,
            transcripts: transcripts.clone(),
            timestamp_ms: block.header().creation_time_ms,
        });
        ensure!(retained.call == call && retained.transcripts == *transcripts);
        Ok(())
    })?;
    source.ok_or_else(|| eyre!("no certified source input"))
}

fn prove(
    state: &State,
    deployment: &Deployment,
    source: &Source,
    manifest_root: [u8; 32],
) -> Result<Vec<AxtAnchoredSpendV1>> {
    let limits = FastpqSourceOpeningBuildLimits {
        max_ordinary_writes: 1_024,
        max_ordinary_write_bytes: 1 << 20,
        max_executed_entries: 16,
        max_statements: 16,
        manifest_decode: norito::DecodeLimits::new(1_024, 32_768, 65_536, 524_288, 32),
    };
    let (anchor, receipt, evidence) = state.axt_transfer_evidence_v1(
        source.height,
        0,
        source.call,
        limits,
        source.height,
        source
            .height
            .checked_mul(MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1)
            .ok_or_else(|| eyre!("source read budget overflow"))?,
    )?;
    ensure!(anchor.network_id == *state.network_id_ref() && anchor.dataspace_id == home());
    let world = state.world_view();
    let policy = world
        .axt_policies()
        .get(&home())
        .copied()
        .ok_or_else(|| eyre!("issuer policy absent"))?;
    ensure!(policy.manifest_root == manifest_root && policy.target_lane == anchor.lane_id);
    let counter = world
        .axt_handle_counters()
        .get(&home())
        .copied()
        .ok_or_else(|| eyre!("issuer counter absent"))?;
    ensure!(counter.next() == 1 && counter.authorization_generation() == policy.active_handle_era);
    let context = AxtHandleIssuerContextV1 {
        network_id: anchor.network_id,
        asset_dsid: home(),
        asset_definition_incarnation: world
            .axt_asset_incarnations()
            .get(&principal()?)
            .copied()
            .ok_or_else(|| eyre!("missing principal incarnation"))?,
        issuer: uaid(),
        issuer_manifest_root: manifest_root,
        code_root: deployment.code_hash().into(),
        abi_version: 1,
        abi_hash: deployment.abi_hash(),
    };
    drop(world);
    // Authorize a bounded interval from the certified timestamp in real ledger slots.
    let expiry =
        (source.timestamp_ms + 3_600_000) / state.nexus_snapshot().axt.slot_length_ms.get();
    let spends = prove_axt_transfers_for_testing(
        &issuer(),
        anchor,
        receipt,
        &evidence,
        &source.transcripts,
        LABEL,
        context,
        counter.authorization_generation(),
        expiry,
    );
    ensure!(spends.len() == 2);
    Ok(spends)
}

enum Outcome<'a> {
    Accepted(&'a [AxtAnchoredSpendV1]),
    Refused(&'a str),
}

/// Authenticate the exact signed input and its fee-bearing outcome on every peer.
/// An admission error or a transaction timeout cannot count as a rejected spend.
fn check_call(
    network: &Network,
    height: u64,
    tx: &SignedTransaction,
    expected: Outcome<'_>,
) -> Result<Hash> {
    let wire = tx.encode_wire_v1()?;
    let entry = tx.hash_as_entrypoint();
    verify_history_with_tip(network, height, |verified| {
        let block = verified.block();
        ensure!(block.network_entrypoint_count() == 1);
        let included = block
            .external_transactions()
            .next()
            .ok_or_else(|| eyre!("missing paired input"))?;
        ensure!(included.encode_wire_v1()? == wire);
        included.verify_signature()?;
        let anchor = TrustedBlockProofAnchor::from_verified_finality(block, verified, &entry)?;
        let proof = block
            .network_execution_proof(&entry)
            .ok_or_else(|| eyre!("missing paired execution"))?;
        ensure!(proof.verify(&anchor));
        let result = proof.output_proof.output().result();
        let paid = result
            .nexus_fee_receipt()
            .ok_or_else(|| eyre!("missing paired fee receipt"))?;
        ensure!(paid.block_height == height && paid.fee_amount > Quantity::zero());
        let envelopes = block
            .axt_envelopes()
            .ok_or_else(|| eyre!("missing execution results"))?;
        match expected {
            Outcome::Accepted(spends) => {
                ensure!(
                    result.is_ok(),
                    "paired authorization failed: {:?}",
                    result.as_ref().err()
                );
                ensure!(
                    envelopes.len() == 1
                        && envelopes[0].commit_height == height
                        && envelopes[0].spends == spends,
                    "expected one complete ordered pair"
                );
            }
            Outcome::Refused(reason) => {
                let rejection = result
                    .as_ref()
                    .err()
                    .ok_or_else(|| eyre!("invalid pair was accepted"))?;
                ensure!(
                    matches!(rejection.baseline(),
                    Some(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(detail))) if detail == reason),
                    "unexpected paired refusal {rejection:?}"
                );
                ensure!(
                    envelopes.is_empty(),
                    "rejected pair published a partial envelope"
                );
            }
        }
        Ok(())
    })
}

fn submit_call(
    network: &Network,
    tx: &SignedTransaction,
    outcome: Outcome<'_>,
) -> Result<(u64, Hash)> {
    // This private root has no successor traffic. Submit once and require its
    // next block to contain this exact transaction, including on rejection.
    let owner = child_owner();
    let account = AccountId::new(owner.public_key().clone());
    let client = network.validators()[0].client_for(&account, owner.private_key().clone());
    let height = harness::tip(&network.client())? + 1;
    ensure!(client.submit_transaction(tx)? == tx.hash());
    harness::await_height_on_every_peer(network, height)?;
    let certified = check_call(network, height, tx, outcome)?;
    Ok((height, certified))
}

/// Check permanent use records in an independent execution of the stopped store.
fn check_journals(state: &State, spends: &[AxtAnchoredSpendV1]) -> Result<()> {
    let world = state.world_view();
    ensure!(
        world
            .axt_handle_counters()
            .get(&home())
            .is_some_and(|counter| counter.next() == 3)
    );
    ensure!(world.axt_source_transfer_replay_ledger().iter().count() == 2);
    ensure!(world.axt_spend_nonce_ledger().iter().count() == 2);
    for spend in spends {
        let nonce = spend.replay_key_v1();
        let coordinate = AxtSourceTransferReplayKeyV1::from_spend_v1(spend)?;
        ensure!(world.axt_spend_nonce_ledger().get(&nonce).is_some());
        ensure!(
            world
                .axt_source_transfer_replay_ledger()
                .get(&coordinate)
                .is_some_and(|record| record.issuer_nonce == nonce)
        );
    }
    let budgets = world.axt_handle_budget_ledger();
    ensure!(
        budgets.iter().count() == 1
            && budgets
                .iter()
                .all(|(_, row)| *row.consumed() == Quantity::from(4_u32))
    );
    Ok(())
}

pub(super) fn redeem(network: &Network, runtime: &Runtime) -> Result<()> {
    let owner = child_owner();
    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid: uaid(),
        dataspace: home(),
        issued_ms: network.genesis().0.header().creation_time_ms,
        activation_epoch: 1,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let manifest_hash = Hash::from(HashOf::new(&manifest));
    let publish = PublishSpaceDirectoryManifest::new(manifest);
    applied_on_every_validator(network, network.client().submit(publish, fee())?)?;
    let deployment = Deployment::install(network, &owner)?;
    eprintln!("paired AXT deployed code={}", deployment.code_hash());
    let source = transfer(network, &owner)?;
    eprintln!(
        "paired AXT source height={} call={}",
        source.height, source.call
    );
    // The local issuer needs the durable effect tape. Copy only a stopped store
    // and restart this validator with its untouched retained genesis and Kura.
    let peer = &network.validators()[3];
    runtime.block_on(peer.shutdown());
    let state = retained_child::replay(network, peer, source.height)
        .wrap_err("authenticate transfer archive")?;
    let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
    runtime.block_on(peer.start_checked(layers.iter(), None))?;
    harness::await_height_on_every_peer(network, source.height)?;
    let spends = prove(&state, &deployment, &source, manifest_hash.into())?;
    drop(state);
    let mut invalid = spends.clone();
    invalid[1].authorization.issuer_signature = spends[0].authorization.issuer_signature.clone();
    let bad = deployment.sign(network, &owner, &invalid)?;
    let (height, _) = submit_call(
        network,
        &bad,
        Outcome::Refused(
            "AXT spend issuer authentication failed: AXT anchored spend issuer signature is invalid",
        ),
    )?;
    eprintln!("paired AXT invalid second signature rejected height={height}");
    let valid = deployment.sign(network, &owner, &spends)?;
    let (height, certified) = submit_call(network, &valid, Outcome::Accepted(&spends))?;
    eprintln!("paired AXT accepted both spends height={height} certified={certified}");

    runtime.block_on(network.shutdown());
    let restored =
        retained_child::replay(network, peer, height).wrap_err("replay paid paired redemption")?;
    check_journals(&restored, &spends)?;
    drop(restored);
    runtime.block_on(network.restart_with_first_validator_layer(&Table::new()))?;
    harness::await_height_on_every_peer(network, height)?;
    ensure!(check_call(network, height, &valid, Outcome::Accepted(&spends))? == certified);
    let replay = deployment.sign(network, &owner, &spends)?;
    ensure!(replay.hash() != valid.hash());
    let (rejected, _) = submit_call(
        network,
        &replay,
        Outcome::Refused("AXT spend does not match the permanent handle counter and generation"),
    )?;
    eprintln!("paired AXT fresh replay rejected after four-validator restart height={rejected}");
    Ok(())
}
