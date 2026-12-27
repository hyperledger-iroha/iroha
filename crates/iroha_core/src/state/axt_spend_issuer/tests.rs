//! Current deployment and issuer checks independent of finalized source admission.

use super::*;
use crate::{
    kura::Kura,
    nexus::space_directory::{
        SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet, UaidDataspaceBindings,
    },
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    state::{DEFAULT_TEST_CHAIN_ID, State, World},
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    IntoKeyValue, Registrable,
    account::{Account, AccountController, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId},
    block::BlockHeader,
    isi::space_directory::{PublishSpaceDirectoryManifest, RevokeSpaceDirectoryManifest},
    nexus::{
        AssetHandleDraft, AssetPermissionManifest, AxtAnchoredSpendDraftV1, AxtAssetIncarnationV1,
        AxtFastpqBinding, AxtFinalizedSpendAnchorV1, AxtHandleCounterRecord, AxtHandleReplayKey,
        AxtPolicyEntry, AxtProofEnvelope, AxtSourceSuccessReceiptV1, AxtSourceTransferOccurrenceV1,
        AxtSpendNonceV1, GroupBinding, HandleBudget, HandleSubject, ManifestVersion, ProofBlob,
        RemoteSpendIntent, SpendOp, UniversalAccountId, compute_remote_spend_intent_commitment_v1,
    },
    permission::{Permission, Permissions},
};
use iroha_executor_data_model::permission::nexus::CanPublishSpaceDirectoryManifestForUaid;
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_primitives::numeric::Quantity;
use ivm::PreparedContract;
use std::{num::NonZeroU64, sync::Arc};

pub(in crate::state) struct Fixture {
    pub(in crate::state) state: State,
    invocation: PreparedContract,
    pub(in crate::state) spend: AxtAnchoredSpendV1,
    pub(in crate::state) issuer: KeyPair,
    issuer_account: AccountId,
}

/// The certified source fixture registers its own asset through signed genesis.
pub(in crate::state) fn issuer_world(
    issuer: &KeyPair,
    definitions: Vec<AssetDefinition>,
    dsid: DataSpaceId,
) -> (World, [u8; 32]) {
    let issuer_account = AccountId::new(issuer.public_key().clone());
    let issuer_uaid = UniversalAccountId::from_hash(Hash::new(b"axt-current-issuer"));
    let lane = LaneId::new(0);
    let account = Account::new(issuer_account.clone())
        .with_uaid(Some(issuer_uaid))
        .build(&issuer_account);
    let mut world = World::with([], [account], definitions);
    world.record_account_controllers_for_tests([AccountController::single(
        issuer.public_key().clone(),
    )]);
    let mut manifest = SpaceDirectoryManifestRecord::new(AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid: issuer_uaid,
        dataspace: dsid,
        issued_ms: 1,
        activation_epoch: 1,
        expiry_epoch: None,
        entries: Vec::new(),
    });
    manifest.lifecycle.mark_activated(1);
    let manifest_root = manifest.manifest_hash.into();
    let mut manifests = SpaceDirectoryManifestSet::default();
    manifests.upsert(manifest);
    world
        .space_directory_manifests
        .insert(issuer_uaid, manifests);
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(dsid, issuer_account.clone());
    world.uaid_dataspaces.insert(issuer_uaid, bindings);
    world
        .axt_handle_counters
        .insert(dsid, AxtHandleCounterRecord::initial(1));
    world.axt_policies.insert(
        dsid,
        AxtPolicyEntry {
            manifest_root,
            target_lane: lane,
            // These are projections, not authority; the permanent ratchet wins.
            active_handle_era: 77,
            next_handle_counter: 88,
            current_slot: u64::MAX,
        },
    );
    (world, manifest_root)
}

pub(in crate::state) fn fixture() -> Fixture {
    fixture_for(DataSpaceId::UNIVERSAL)
}

/// Bind the issuer, manifest, proof template and handle to the executing data space.
pub(in crate::state) fn fixture_for(dsid: DataSpaceId) -> Fixture {
    let issuer = KeyPair::from_seed(vec![0x33; 32], Algorithm::Ed25519);
    let issuer_account = AccountId::new(issuer.public_key().clone());
    let issuer_uaid = UniversalAccountId::from_hash(Hash::new(b"axt-current-issuer"));
    let lane = LaneId::new(0);
    // The generic test network is logical zero, which cannot identify a
    // permanent replay entry. Bind the issuer, source and State to one root.
    let network_id = iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"AXT current issuer genesis")),
    );
    let binding = AxtBinding::new([0xA5; 32]);
    let program = kotodama_lang::compiler::Compiler::new()
        .compile_source(
            "seiyaku IssuerFixture { permission issuer_fixture_run;  kotoage fn main() authorize(issuer_fixture_run) {} }",
        )
        .expect("compile current ABI V1 artifact");
    let invocation = crate::ivm_test_support::prepare_declared(Arc::<[u8]>::from(program))
        .expect("admit current ABI V1 artifact");
    let asset =
        AssetDefinitionId::from_uuid_bytes([0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1])
            .expect("canonical asset id");
    let incarnation = AxtAssetIncarnationV1::derive(
        &network_id,
        &asset,
        &HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"asset registration")),
        &Hash::new(b"asset execution"),
        0,
    );
    let definition = AssetDefinition::numeric(
        asset.clone(),
        "issuer-freshness",
        AssetBalancePolicy::Global,
        None,
    )
    .build(&issuer_account);
    let (mut world, manifest_root) = issuer_world(&issuer, vec![definition], dsid);
    // Only the component fixture lacks signed genesis. Give artifact lookup
    // the same explicit Global scope that the certified chain authenticates.
    let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        crate::sumeragi::lanes::routing::test_support::metadata(
            iroha_data_model::block::consensus::SumeragiRootScope::Global,
        ),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
    world
        .axt_asset_incarnations
        .insert(asset.clone(), incarnation);
    let context = AxtHandleIssuerContextV1 {
        network_id,
        asset_dsid: dsid,
        asset_definition_incarnation: incarnation,
        issuer: issuer_uaid,
        issuer_manifest_root: manifest_root,
        code_root: invocation.code_hash().into(),
        abi_version: 1,
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
    };
    let handle = AssetHandleDraft {
        asset_definition_id: asset.clone(),
        scope: vec!["transfer".into()],
        subject: HandleSubject {
            account: issuer_account.to_string(),
            origin_dsid: Some(dsid),
        },
        budget: HandleBudget {
            remaining: Quantity::from(10_u64),
            per_use: Some(Quantity::from(5_u64)),
        },
        handle_era: 1,
        sub_nonce: 1,
        group_binding: GroupBinding {
            composability_group_id: b"settlement".to_vec(),
            epoch_id: 1,
        },
        target_lane: lane,
        axt_binding: binding,
        manifest_view_root: manifest_root,
        expiry_slot: 100,
        max_clock_skew_ms: Some(5),
    }
    .sign_by_issuer_v1(context, issuer.private_key())
    .expect("sign handle");
    let intent = RemoteSpendIntent {
        asset_dsid: dsid,
        op: SpendOp {
            asset_definition_id: asset,
            kind: "transfer".into(),
            from: handle.subject.account.clone(),
            to: iroha_test_samples::BOB_ID.to_string(),
            amount: Some(Quantity::from(5_u64)),
        },
    };
    let claim = compute_remote_spend_intent_commitment_v1(
        AxtHandleReplayKey::from_handle(dsid, &handle),
        &intent.op.asset_definition_id,
        &intent.op.kind,
        &intent.op.from,
        &intent.op.to,
        intent.op.amount.as_ref().expect("clear amount"),
    );
    let anchor = AxtFinalizedSpendAnchorV1 {
        network_id,
        genesis_hash: *network_id.as_bytes(),
        dataspace_id: dsid,
        lane_id: lane,
        lane_incarnation: Hash::new(b"lane incarnation"),
        finalized_height: 2,
        block_header_hash: HashOf::from_untyped_unchecked(Hash::new(b"source block")),
        quorum_certificate_digest: Hash::new(b"source QC"),
        committee_digest: Hash::new(b"source committee"),
        pre_state_root: Hash::new(b"source prestate").into(),
        post_state_root: Hash::new(b"source poststate").into(),
        transaction_set_digest: Hash::new(b"source transaction set"),
        da_manifest_digest: Hash::new(b"source DA"),
    };
    let receipt = AxtSourceSuccessReceiptV1 {
        finalized_anchor_digest: anchor.digest_v1(),
        source_tx_commitment: [0xAA; 32],
        source_tx_index: 0,
        post_transaction_state_root: [0xBB; 32],
        effect_set_digest: [0xCC; 32],
    };
    let occurrence = AxtSourceTransferOccurrenceV1 {
        source_tx_commitment: receipt.source_tx_commitment,
        source_success_receipt_digest: receipt.digest_v1(),
        source_tx_index: receipt.source_tx_index,
        transcript_index: 0,
        delta_index: 0,
        pair_ordinal: 0,
        transfer_digest: [0xDD; 32],
        remote_spend_claim_commitment: claim,
    };
    let proof = AxtProofEnvelope {
        dsid,
        manifest_root,
        da_commitment: Some(anchor.da_manifest_digest.into()),
        // Issuer verification authenticates these bytes, never their proof validity.
        proof: vec![0xA5, 0x5A],
        fastpq_binding: Some(AxtFastpqBinding {
            parameter: "fastpq-state-transition-stark-v1".into(),
            source_dsid: dsid.as_u64(),
            source_dataspace: "source".into(),
            source_receipt_id: "receipt".into(),
            source_tx_commitment: hex::encode(receipt.source_tx_commitment),
            claim_type: "tx_predicate".into(),
            claim_digest: "bb".repeat(32),
            witness_commitment: "cc".repeat(32),
            policy_commitment: "dd".repeat(32),
            verified_effect_type: "transfer".into(),
            corridor: "test".into(),
            verifier_id: "fastpq".into(),
            verifier_version: "v1".into(),
            target_dsids: vec![dsid.as_u64()],
            effect_binding: None,
            remote_spend_intent_commitments: vec![claim],
        }),
        committed_amount: Some(5),
        amount_commitment: None,
    };
    let spend = AxtAnchoredSpendDraftV1 {
        handle,
        intent,
        proof: Some(ProofBlob {
            payload: norito::to_bytes(&proof).expect("proof envelope"),
            expiry_slot: Some(100),
        }),
        amount: Some(Quantity::from(5_u64)),
        amount_commitment: None,
        source_receipt: receipt,
        source_occurrence: occurrence,
    }
    .sign_by_issuer_v1(
        anchor,
        100,
        AxtSpendNonceV1::try_new([0x77; 32]).expect("nonce"),
        issuer.private_key(),
    )
    .expect("sign spend");
    let state = State::new_with_chain_and_network_id_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        (*DEFAULT_TEST_CHAIN_ID).clone(),
        network_id,
    );
    {
        let mut nexus = state.nexus.write();
        nexus.axt.slot_length_ms = NonZeroU64::new(10).expect("positive slot length");
        nexus.axt.max_clock_skew_ms = 5;
    }
    Fixture {
        state,
        invocation,
        spend,
        issuer,
        issuer_account,
    }
}

/// Reuse a complete signing template in the certified source transfer tests.
pub(in crate::state) fn signed_spend_template() -> (AxtAnchoredSpendV1, KeyPair) {
    let Fixture { spend, issuer, .. } = fixture();
    (spend, issuer)
}

/// Re-sign all the public claim mirrors after changing an ordered spend.
pub(in crate::state) fn sign_public_spend(
    mut draft: AxtAnchoredSpendDraftV1,
    anchor: AxtFinalizedSpendAnchorV1,
    nonce: AxtSpendNonceV1,
    issuer: &KeyPair,
) -> AxtAnchoredSpendV1 {
    draft.source_receipt.finalized_anchor_digest = anchor.digest_v1();
    draft.source_occurrence.source_success_receipt_digest = draft.source_receipt.digest_v1();
    draft.amount.clone_from(&draft.intent.op.amount);
    let op = &draft.intent.op;
    let amount = op.amount.as_ref().unwrap();
    let claim = compute_remote_spend_intent_commitment_v1(
        AxtHandleReplayKey::from_handle(draft.intent.asset_dsid, &draft.handle),
        &op.asset_definition_id,
        &op.kind,
        &op.from,
        &op.to,
        amount,
    );
    draft.source_occurrence.remote_spend_claim_commitment = claim;
    let proof = draft.proof.as_mut().unwrap();
    let mut envelope = norito::decode_canonical::<AxtProofEnvelope>(&proof.payload).unwrap();
    envelope.committed_amount = amount.as_numeric().try_mantissa_u128();
    envelope.da_commitment = Some(anchor.da_manifest_digest.into());
    let binding = envelope.fastpq_binding.as_mut().unwrap();
    binding.source_tx_commitment = hex::encode(draft.source_occurrence.source_tx_commitment);
    binding.remote_spend_intent_commitments = vec![claim];
    proof.payload = norito::to_bytes(&envelope).unwrap();
    let expiry = draft.handle.expiry_slot;
    draft
        .sign_by_issuer_v1(anchor, expiry, nonce, issuer.private_key())
        .unwrap()
}

pub(in crate::state) fn header(slot: u64) -> BlockHeader {
    BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, slot * 10, 0)
}

fn verify(
    transaction: &StateTransaction<'_, '_>,
    fixture: &Fixture,
) -> Result<(), AxtCurrentIssuerErrorV1> {
    transaction
        .verify_current_axt_spend_issuer_claims_v1(
            &fixture.spend,
            fixture.invocation.code_hash(),
            fixture.invocation.profile_id(),
            fixture.spend.draft.handle.axt_binding,
            &mut AxtSpendProjectionV1::default(),
        )
        .map(drop)
}

pub(in crate::state) fn deploy(
    tx: &mut StateTransaction<'_, '_>,
    fixture: &Fixture,
) -> (ContractEntrypointAuthorizationSnapshot, Permission) {
    use crate::{
        manifest_signing_test_support::ManifestSigningFixture,
        smartcontracts::code::{
            fetch_bound_contract_identity, register_code_bytes, register_manifest,
        },
    };
    use iroha_data_model::smart_contract::ContractAddress;
    use iroha_executor_data_model::permission::smart_contract::{
        CanManageSmartContractCode, CanUseContractPermission,
    };

    let caller = &fixture.issuer_account;
    let dsid = fixture.spend.draft.intent.asset_dsid;
    let address = ContractAddress::derive(tx.network_id(), caller, 42, dsid).unwrap();
    tx.world
        .add_account_permission(caller, CanManageSmartContractCode.into());
    let code_hash = register_code_bytes(caller, dsid, fixture.invocation.artifact().to_vec(), tx)
        .expect("register the actual invocation");
    let signing = ManifestSigningFixture::new();
    let mut manifest = fixture.invocation.manifest().clone();
    manifest.code_hash = Some(code_hash);
    let manifest = manifest
        .try_signed(
            signing.context(),
            signing.max_frame_bytes(),
            &fixture.issuer,
        )
        .expect("sign invocation manifest");
    let entrypoint = manifest
        .entrypoints
        .as_ref()
        .unwrap()
        .iter()
        .find(|entry| entry.name == "main")
        .unwrap();
    let declaration = entrypoint.authorization.clone();
    register_manifest(caller, dsid, manifest, tx).expect("register signed invocation");
    tx.world
        .bind_active_contract_subject_for_testing(address.clone(), code_hash);
    let identity = fetch_bound_contract_identity(tx, &address)
        .unwrap()
        .unwrap();
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        caller.clone(),
        "main".into(),
        declaration,
        &identity,
    );
    let grant = Permission::from(CanUseContractPermission {
        contract: address,
        permission: "issuer_fixture_run".parse().unwrap(),
    });
    tx.world.add_account_permission(caller, grant.clone());
    (authorization, grant)
}

#[test]
fn current_issuer_requires_the_live_entrypoint_caller_and_abi() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut tx = block.transaction();
    let caller = &fixture.issuer_account;
    let (authorization, grant) = deploy(&mut tx, &fixture);
    let check = |tx: &StateTransaction<'_, '_>, authority: &AccountId| {
        tx.verify_current_axt_spend_authority_v1(
            &fixture.spend,
            fixture.spend.draft.handle.axt_binding,
            authority,
            &authorization,
            &mut AxtSpendProjectionV1::default(),
        )
    };
    check(&tx, caller).expect("live caller permission and current issuer");
    assert!(check(&tx, &iroha_test_samples::BOB_ID).is_err());
    assert!(tx.world.remove_account_permission(caller, &grant));
    assert!(check(&tx, caller).is_err());
    tx.world.add_account_permission(caller, grant);
    let artifact =
        ContractArtifactId::for_address(&authorization.contract_address, authorization.code_hash)
            .unwrap();
    tx.world
        .contract_manifests
        .get_mut(&artifact)
        .unwrap()
        .abi_hash = Some(Hash::new(b"unselected ABI"));
    assert!(check(&tx, caller).is_err());
}

fn signed_use(
    fixture: &Fixture,
    sub_nonce: u64,
    nonce: u8,
    delta_index: u32,
) -> AxtAnchoredSpendV1 {
    let mut draft = fixture.spend.draft.clone();
    let mut handle = draft.handle.draft();
    handle.sub_nonce = sub_nonce;
    draft.handle = handle
        .sign_by_issuer_v1(draft.handle.issuer_context, fixture.issuer.private_key())
        .unwrap();
    draft.source_occurrence.delta_index = delta_index;
    draft.source_occurrence.pair_ordinal = delta_index;
    sign_public_spend(
        draft,
        fixture.spend.authorization.anchor,
        AxtSpendNonceV1::try_new([nonce; 32]).unwrap(),
        &fixture.issuer,
    )
}

#[test]
fn current_issuer_limits_all_spends_in_the_block_including_overflow() {
    let max = MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1;
    assert_eq!(checked_spend_count(max - 1, 1).unwrap(), max);
    assert!(checked_spend_count(max, 1).is_err());
    assert!(checked_spend_count(usize::MAX, 1).is_err());
}

#[test]
fn current_issuer_checks_deployment_target_even_for_an_issuer_signed_proof() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut tx = block.transaction();
    let (leaf, _) = deploy(&mut tx, &fixture);
    let mut draft = fixture.spend.draft.clone();
    let proof = draft.proof.as_mut().unwrap();
    let mut envelope = norito::decode_canonical::<AxtProofEnvelope>(&proof.payload).unwrap();
    envelope.fastpq_binding.as_mut().unwrap().target_dsids = vec![41];
    proof.payload = norito::to_bytes(&envelope).unwrap();
    let wrong = sign_public_spend(
        draft,
        fixture.spend.authorization.anchor,
        fixture.spend.authorization.nonce,
        &fixture.issuer,
    );
    // The static issuer checks alone cannot distinguish the two deployments.
    tx.verify_current_axt_spend_issuer_claims_v1(
        &wrong,
        leaf.code_hash,
        fixture.invocation.profile_id(),
        wrong.draft.handle.axt_binding,
        &mut AxtSpendProjectionV1::default(),
    )
    .unwrap();
    let mut projection = AxtSpendProjectionV1::default();
    assert!(
        tx.verify_current_axt_spend_authority_v1(
            &wrong,
            wrong.draft.handle.axt_binding,
            &leaf.authority,
            &leaf,
            &mut projection,
        )
        .is_err()
    );
    assert!(projection.ordered.is_empty());
    assert!(projection.counters.is_empty());
}

fn project_batch<'a>(
    tx: &StateTransaction<'_, '_>,
    leaf: &'a ContractEntrypointAuthorizationSnapshot,
    spends: &[&AxtAnchoredSpendV1],
) -> AxtSpendProjectionV1<'a> {
    let mut projection = AxtSpendProjectionV1::default();
    for spend in spends {
        tx.verify_current_axt_spend_authority_v1(
            spend,
            spend.draft.handle.axt_binding,
            &leaf.authority,
            leaf,
            &mut projection,
        )
        .unwrap();
    }
    projection
}

fn assert_unspent(tx: &StateTransaction<'_, '_>) {
    assert_eq!(
        tx.world
            .axt_handle_counters
            .get(&DataSpaceId::UNIVERSAL)
            .unwrap()
            .next(),
        1,
    );
    assert!(tx.world.axt_handle_budget_ledger.is_empty());
    assert!(tx.world.axt_spend_nonce_ledger.is_empty());
    assert!(tx.world.axt_source_transfer_replay_ledger.is_empty());
    assert!(tx.world.axt_replay_ledger.is_empty());
}

#[test]
fn current_issuer_publishes_ordered_pairs_once_and_rolls_back_with_transaction() {
    let fixture = fixture();
    let source = AxtSourceTransferReplayKeyV1::from_spend_v1(&fixture.spend).unwrap();
    source.validate().expect("persistent source identity");
    assert_eq!(&source.network_id, fixture.state.network_id_ref());
    let mut block = fixture.state.block(header(100));
    let mut tx = block.transaction();
    let (leaf, _) = deploy(&mut tx, &fixture);
    let second = signed_use(&fixture, 2, 0x78, 1);
    let spends = [&fixture.spend, &second];
    let sources = spends.map(VerifiedAxtSourceV1::for_test);
    let projected = project_batch(&tx, &leaf, &spends);
    let replay = project_batch(&tx, &leaf, &spends);
    assert_unspent(&tx);
    tx.publish_verified_axt_spends_v1(projected, &sources)
        .unwrap();
    assert!(tx.publish_verified_axt_spends_v1(replay, &sources).is_err());
    let dsid = fixture.spend.draft.intent.asset_dsid;
    let family = AxtHandleBudgetKey::from_handle(&fixture.spend.draft.handle);
    let budget = tx.world.axt_handle_budget_ledger.get(&family).unwrap();
    assert_eq!(budget.consumed(), &Quantity::from(10_u64));
    assert_eq!(budget.retain_until_slot(), 101);
    assert_eq!(tx.world.axt_handle_counters.get(&dsid).unwrap().next(), 3);
    for spend in spends {
        let nonce = spend.replay_key_v1();
        let transfer = AxtSourceTransferReplayKeyV1::from_spend_v1(spend).unwrap();
        let handle = AxtHandleReplayKey::from_handle(dsid, &spend.draft.handle);
        assert_eq!(tx.world.axt_spend_nonce_ledger.get(&nonce), Some(&100));
        let pair = tx
            .world
            .axt_source_transfer_replay_ledger
            .get(&transfer)
            .unwrap();
        assert_eq!(pair.issuer_nonce, nonce);
        assert_eq!(pair.consumed_slot, 100);
        let record = tx.world.axt_replay_ledger.get(&handle).unwrap();
        assert_eq!(record.budget_key, family);
        assert_eq!((record.used_slot, record.retain_until_slot), (100, 101));
        record.validate_for_key(&handle).unwrap();
    }
    drop(tx);
    assert_unspent(&block.transaction());
}

#[test]
fn current_issuer_publication_requires_exact_ordered_sources_and_live_authority() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut tx = block.transaction();
    let (leaf, grant) = deploy(&mut tx, &fixture);
    let second = signed_use(&fixture, 2, 0x78, 1);
    let spends = [&fixture.spend, &second];
    let sources = spends.map(VerifiedAxtSourceV1::for_test);
    let project = |tx: &StateTransaction<'_, '_>| project_batch(tx, &leaf, &spends);
    // An earlier invocation already advertised this proof claim. Isolate
    // that check from the independent replay ledgers and counter.
    let projection = project(&tx);
    tx.pending_axt_envelopes
        .push(iroha_data_model::nexus::AxtEnvelopeRecord {
            descriptor: iroha_data_model::nexus::AxtDescriptor {
                dsids: vec![second.draft.intent.asset_dsid],
                touches: Vec::new(),
            },
            binding: second.draft.handle.axt_binding,
            lane: second.draft.handle.target_lane,
            commit_height: 1,
            touches: Vec::new(),
            proofs: Vec::new(),
            spends: vec![second.clone()],
        });
    assert!(
        tx.publish_verified_axt_spends_v1(projection, &sources)
            .is_err()
    );
    tx.pending_axt_envelopes.clear();
    assert_unspent(&tx);
    // Same replay keys, amount, destination, family and slot. A different
    // issuer-signed receipt still cannot replace the approved second use.
    let mut draft = second.draft.clone();
    draft.source_receipt.effect_set_digest[0] ^= 1;
    let replacement = sign_public_spend(
        draft,
        second.authorization.anchor,
        second.authorization.nonce,
        &fixture.issuer,
    );
    for batch in [
        vec![&fixture.spend],
        vec![&second, &fixture.spend],
        vec![&fixture.spend, &replacement],
    ] {
        let changed = batch
            .into_iter()
            .map(VerifiedAxtSourceV1::for_test)
            .collect::<Vec<_>>();
        let projection = project(&tx);
        assert!(
            tx.publish_verified_axt_spends_v1(projection, &changed)
                .is_err()
        );
        assert_unspent(&tx);
    }
    let projection = project(&tx);
    tx._curr_block = header(101);
    assert!(
        tx.publish_verified_axt_spends_v1(projection, &sources)
            .is_err()
    );
    assert_unspent(&tx);
    tx._curr_block = header(100);
    let projection = project(&tx);
    assert!(tx.world.remove_account_permission(&leaf.authority, &grant));
    assert!(
        tx.publish_verified_axt_spends_v1(projection, &sources)
            .is_err()
    );
    assert_unspent(&tx);
    assert!(!tx.world.add_account_permission(&leaf.authority, grant));
    let projection = project(&tx);
    tx.world
        .axt_spend_nonce_ledger
        .insert(second.replay_key_v1(), 99);
    assert!(
        tx.publish_verified_axt_spends_v1(projection, &sources)
            .is_err()
    );
    assert_eq!(
        tx.world
            .axt_spend_nonce_ledger
            .remove(second.replay_key_v1()),
        Some(99)
    );
    assert_unspent(&tx);
}

#[test]
fn current_issuer_projects_ordered_nonces_sources_and_family_budget_without_writes() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let tx = block.transaction();
    let signed =
        |sub_nonce, nonce, delta_index| signed_use(&fixture, sub_nonce, nonce, delta_index);
    let mut projected = AxtSpendProjectionV1::default();
    let mut check = |spend: &AxtAnchoredSpendV1| {
        tx.verify_current_axt_spend_issuer_claims_v1(
            spend,
            fixture.invocation.code_hash(),
            fixture.invocation.profile_id(),
            fixture.spend.draft.handle.axt_binding,
            &mut projected,
        )
        .map(drop)
    };
    assert_eq!(check(&fixture.spend), Ok(()));
    assert_eq!(
        check(&signed(3, 0x78, 1)),
        Err(AxtCurrentIssuerErrorV1::HandleCounter)
    );
    assert_eq!(
        check(&signed(2, 0x77, 1)),
        Err(AxtCurrentIssuerErrorV1::NonceConsumed)
    );
    assert_eq!(
        check(&signed(2, 0x78, 0)),
        Err(AxtCurrentIssuerErrorV1::SourceTransferConsumed)
    );
    assert_eq!(check(&signed(2, 0x78, 1)), Ok(()));
    assert_eq!(
        check(&signed(3, 0x79, 2)),
        Err(AxtCurrentIssuerErrorV1::Budget(
            AxtHandleBudgetConsumeError::RemainingExceeded,
        ))
    );
    let dsid = fixture.spend.draft.intent.asset_dsid;
    assert_eq!(projected.counters[&dsid].next(), 3);
    assert_eq!(projected.nonces.len(), 2);
    assert_eq!(projected.transfers.len(), 2);
    assert_eq!(projected.claims.len(), 2);
    assert_eq!(projected.budgets.len(), 1);
    assert_eq!(tx.world.axt_handle_counters.get(&dsid).unwrap().next(), 1);
    assert!(tx.world.axt_spend_nonce_ledger.is_empty());
    assert!(tx.world.axt_source_transfer_replay_ledger.is_empty());
    assert!(tx.world.axt_handle_budget_ledger.is_empty());
}

#[test]
fn current_issuer_rejects_replayed_source_handle_and_exhausted_family() {
    use iroha_data_model::nexus::{AxtReplayRecord, AxtSourceTransferReplayRecordV1};

    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let handle = &fixture.spend.draft.handle;
    let dsid = fixture.spend.draft.intent.asset_dsid;
    let family = AxtHandleBudgetKey::from_handle(handle);
    {
        let mut tx = block.transaction();
        let mut previous = fixture.spend.replay_key_v1();
        previous.nonce = AxtSpendNonceV1::try_new([0x25; 32]).unwrap();
        tx.world.axt_spend_nonce_ledger.insert(previous, 99);
        tx.world.axt_source_transfer_replay_ledger.insert(
            AxtSourceTransferReplayKeyV1::from_spend_v1(&fixture.spend).unwrap(),
            AxtSourceTransferReplayRecordV1 {
                issuer_nonce: previous,
                consumed_slot: 99,
            },
        );
        assert_eq!(
            verify(&tx, &fixture),
            Err(AxtCurrentIssuerErrorV1::SourceTransferConsumed)
        );
    }
    {
        let mut tx = block.transaction();
        tx.world.axt_replay_ledger.insert(
            AxtHandleReplayKey::from_handle(dsid, handle),
            AxtReplayRecord {
                dataspace: dsid,
                budget_key: family.clone(),
                used_slot: 99,
                retain_until_slot: 101,
            },
        );
        assert_eq!(
            verify(&tx, &fixture),
            Err(AxtCurrentIssuerErrorV1::HandleConsumed)
        );
    }
    let mut tx = block.transaction();
    let mut record = AxtHandleBudgetRecord::empty();
    for _ in 0..2 {
        record
            .try_consume(&family, &Quantity::from(4_u64), 101)
            .unwrap();
    }
    tx.world
        .axt_handle_budget_ledger
        .insert(family.clone(), record.clone());
    assert_eq!(
        verify(&tx, &fixture),
        Err(AxtCurrentIssuerErrorV1::Budget(
            AxtHandleBudgetConsumeError::RemainingExceeded
        ))
    );
    assert_eq!(
        tx.world.axt_handle_budget_ledger.get(&family),
        Some(&record)
    );
}

#[test]
fn current_issuer_checks_da_and_expiry_and_refuses_even_signed_private_amounts() {
    let mut fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let tx = block.transaction();
    let proof = fixture.spend.draft.proof.as_mut().unwrap();
    let mut envelope = norito::decode_canonical::<AxtProofEnvelope>(&proof.payload).unwrap();
    proof.expiry_slot = Some(101);
    assert_eq!(
        verify(&tx, &fixture),
        Err(AxtCurrentIssuerErrorV1::Authentication(
            AxtAnchoredSpendValidationErrorV1::Expiry,
        ))
    );
    let proof = fixture.spend.draft.proof.as_mut().unwrap();
    proof.expiry_slot = Some(100);
    let da = envelope.da_commitment.replace([0x77; 32]);
    proof.payload = norito::to_bytes(&envelope).unwrap();
    assert_eq!(
        verify(&tx, &fixture),
        Err(AxtCurrentIssuerErrorV1::Authentication(
            AxtAnchoredSpendValidationErrorV1::DaManifest,
        ))
    );
    let mut draft = fixture.spend.draft.clone();
    envelope.da_commitment = da;
    envelope.committed_amount = None;
    envelope.amount_commitment = Some([0x55; 32]);
    draft.proof.as_mut().unwrap().payload = norito::to_bytes(&envelope).unwrap();
    draft.intent.op.amount = None;
    draft.amount = None;
    draft.amount_commitment = envelope.amount_commitment;
    fixture.spend = draft
        .sign_by_issuer_v1(
            fixture.spend.authorization.anchor,
            100,
            fixture.spend.authorization.nonce,
            fixture.issuer.private_key(),
        )
        .expect("the issuer can sign a private claim");
    assert_eq!(
        verify(&tx, &fixture),
        Err(AxtCurrentIssuerErrorV1::InvalidTransfer)
    );
    fixture.spend.draft.intent.op.amount = Some(Quantity::zero());
    assert_eq!(
        verify(&tx, &fixture),
        Err(AxtCurrentIssuerErrorV1::InvalidTransfer)
    );
}

#[test]
fn current_issuer_checks_both_signatures_without_reserving_state() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut transaction = block.transaction();
    let dsid = fixture.spend.draft.intent.asset_dsid;
    let cached_policy = transaction.world.axt_policies.get_mut(&dsid).unwrap();
    cached_policy.active_handle_era = 77;
    cached_policy.next_handle_counter = 88;
    cached_policy.current_slot = u64::MAX;
    assert_eq!(verify(&transaction, &fixture), Ok(()));
    assert_eq!(verify(&transaction, &fixture), Ok(()));
    assert_eq!(
        transaction
            .world
            .axt_handle_counters
            .get(&dsid)
            .unwrap()
            .next(),
        1
    );
    assert!(
        transaction
            .world
            .axt_spend_nonce_ledger
            .get(&fixture.spend.replay_key_v1())
            .is_none()
    );
    assert!(
        transaction
            .world
            .axt_source_transfer_replay_ledger
            .iter()
            .next()
            .is_none()
    );
    assert!(
        transaction
            .world
            .axt_handle_budget_ledger
            .iter()
            .next()
            .is_none()
    );
    let mut tampered = fixture.spend.clone();
    tampered.authorization.nonce = AxtSpendNonceV1::try_new([0x78; 32]).unwrap();
    assert_eq!(
        transaction.verify_current_axt_spend_issuer_claims_v1(
            &tampered,
            fixture.invocation.code_hash(),
            fixture.invocation.profile_id(),
            tampered.draft.handle.axt_binding,
            &mut AxtSpendProjectionV1::default(),
        ),
        Err(AxtCurrentIssuerErrorV1::Authentication(
            AxtAnchoredSpendValidationErrorV1::SpendSignature
        )),
    );
    tampered = fixture.spend.clone();
    tampered.draft.handle.budget.remaining = Quantity::from(11_u64);
    assert_eq!(
        transaction.verify_current_axt_spend_issuer_claims_v1(
            &tampered,
            fixture.invocation.code_hash(),
            fixture.invocation.profile_id(),
            tampered.draft.handle.axt_binding,
            &mut AxtSpendProjectionV1::default(),
        ),
        Err(AxtCurrentIssuerErrorV1::Authentication(
            AxtAnchoredSpendValidationErrorV1::HandleSignature
        )),
    );
}

#[test]
fn current_issuer_expiry_uses_consensus_slot_and_capped_signed_skew() {
    let mut fixture = fixture();
    for (slot, expected) in [
        (0, Err(AxtCurrentIssuerErrorV1::ZeroLedgerSlot)),
        (100, Ok(())),
        (101, Ok(())),
        (102, Err(AxtCurrentIssuerErrorV1::Expired)),
    ] {
        let mut block = fixture.state.block(header(slot));
        assert_eq!(verify(&block.transaction(), &fixture), expected);
    }
    let mut handle = fixture.spend.draft.handle.draft();
    handle.max_clock_skew_ms = Some(0);
    let mut draft = fixture.spend.draft.clone();
    draft.handle = handle
        .sign_by_issuer_v1(
            fixture.spend.draft.handle.issuer_context,
            fixture.issuer.private_key(),
        )
        .unwrap();
    fixture.spend = draft
        .sign_by_issuer_v1(
            fixture.spend.authorization.anchor,
            fixture.spend.authorization.expiry_slot,
            fixture.spend.authorization.nonce,
            fixture.issuer.private_key(),
        )
        .unwrap();
    let mut block = fixture.state.block(header(101));
    assert_eq!(
        verify(&block.transaction(), &fixture),
        Err(AxtCurrentIssuerErrorV1::Expired)
    );
}

#[test]
fn current_issuer_checks_signed_clock_skew_before_rounding_to_slots() {
    let fixture = fixture();
    // The slot length is 10 ms. Both 5 ms and 6 ms would round to one slot.
    for (limit, requested, slot, expected) in [
        (5, None, 101, Ok(())),
        (5, Some(1), 101, Ok(())),
        (5, Some(5), 101, Ok(())),
        (
            5,
            Some(6),
            99,
            Err(AxtCurrentIssuerErrorV1::ExcessiveClockSkew),
        ),
        (
            5,
            Some(u32::MAX),
            100,
            Err(AxtCurrentIssuerErrorV1::ExcessiveClockSkew),
        ),
        (
            0,
            Some(1),
            100,
            Err(AxtCurrentIssuerErrorV1::ExcessiveClockSkew),
        ),
        (0, None, 100, Ok(())),
        (0, None, 101, Err(AxtCurrentIssuerErrorV1::Expired)),
    ] {
        fixture.state.nexus.write().axt.max_clock_skew_ms = limit;
        let mut draft = fixture.spend.draft.clone();
        let mut handle = draft.handle.draft();
        handle.max_clock_skew_ms = requested;
        draft.handle = handle
            .sign_by_issuer_v1(draft.handle.issuer_context, fixture.issuer.private_key())
            .unwrap();
        let spend = sign_public_spend(
            draft,
            fixture.spend.authorization.anchor,
            fixture.spend.authorization.nonce,
            &fixture.issuer,
        );
        let mut block = fixture.state.block(header(slot));
        let mut projected = AxtSpendProjectionV1::default();
        let result = block
            .transaction()
            .verify_current_axt_spend_issuer_claims_v1(
                &spend,
                fixture.invocation.code_hash(),
                fixture.invocation.profile_id(),
                spend.draft.handle.axt_binding,
                &mut projected,
            )
            .map(drop);
        assert_eq!(
            result, expected,
            "limit={limit} requested={requested:?} slot={slot}"
        );
        if result.is_err() {
            assert!(projected.counters.is_empty());
            assert!(projected.budgets.is_empty());
            assert!(projected.nonces.is_empty());
            assert!(projected.transfers.is_empty());
        }
    }
}

#[test]
fn current_issuer_rejects_revocation_in_the_same_transaction_view() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut transaction = block.transaction();
    assert_eq!(verify(&transaction, &fixture), Ok(()));
    transaction
        .world
        .uaid_dataspaces
        .remove(fixture.spend.draft.handle.issuer_context.issuer);
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::Issuer(
            AxtIssuerResolutionError::MissingDataspaceBinding
        ))
    );
    let uaid = fixture.spend.draft.handle.issuer_context.issuer;
    let dsid = fixture.spend.draft.intent.asset_dsid;
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(dsid, fixture.issuer_account.clone());
    transaction.world.uaid_dataspaces.insert(uaid, bindings);
    let mut manifests = transaction
        .world
        .space_directory_manifests
        .get(&uaid)
        .unwrap()
        .clone();
    let mut manifest = manifests.get(&dsid).unwrap().clone();
    manifest.lifecycle.mark_expired(2);
    manifests.upsert(manifest);
    transaction
        .world
        .space_directory_manifests
        .insert(uaid, manifests);
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::Issuer(
            AxtIssuerResolutionError::MissingManifest
        ))
    );
}

/// Drive the real instruction owners; never synthesize a transition marker.
fn revoke_and_republish_identical_authority(
    transaction: &mut StateTransaction<'_, '_>,
    fixture: &Fixture,
) {
    let uaid = fixture.spend.draft.handle.issuer_context.issuer;
    let dataspace = fixture.spend.draft.intent.asset_dsid;
    let manifest = transaction
        .world
        .space_directory_manifests
        .get(&uaid)
        .unwrap()
        .get(&dataspace)
        .unwrap()
        .manifest
        .clone();
    let mut permissions = Permissions::new();
    permissions.insert(Permission::from(CanPublishSpaceDirectoryManifestForUaid {
        dataspace,
        uaid,
    }));
    transaction
        .world
        .account_permissions
        .insert(fixture.issuer_account.clone(), permissions);
    RevokeSpaceDirectoryManifest {
        uaid,
        dataspace,
        revoked_epoch: 2,
        reason: Some("issuer freshness control".to_owned()),
    }
    .execute(&fixture.issuer_account, transaction)
    .expect("revoke current manifest");
    PublishSpaceDirectoryManifest { manifest }
        .execute(&fixture.issuer_account, transaction)
        .expect("republish identical manifest and issuer");
    assert_eq!(
        transaction
            .world
            .axt_policies
            .get(&dataspace)
            .unwrap()
            .manifest_root,
        fixture.spend.draft.handle.manifest_view_root
    );
    assert_eq!(
        transaction
            .world
            .axt_handle_counters
            .get(&dataspace)
            .copied(),
        Some(AxtHandleCounterRecord::initial(1)),
        "the permanent generation advances at block finalization"
    );
    assert!(
        transaction
            .world
            .axt_authorization_transitioned
            .contains(&dataspace)
    );
}

#[test]
fn current_issuer_rejects_reactivated_authority_before_local_generation_finalization() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut transaction = block.transaction();
    assert_eq!(verify(&transaction, &fixture), Ok(()));
    revoke_and_republish_identical_authority(&mut transaction, &fixture);
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::PendingAuthorizationTransition)
    );
}

#[test]
fn current_issuer_rejects_reactivation_from_an_earlier_accepted_transaction() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut previous = block.transaction();
    revoke_and_republish_identical_authority(&mut previous, &fixture);
    previous.apply();
    let current = block.transaction();
    let dataspace = fixture.spend.draft.intent.asset_dsid;
    assert!(
        !current
            .world
            .axt_authorization_transitioned
            .contains(&dataspace),
        "this transaction has not changed authority"
    );
    assert!(
        current
            .block_axt_authorization_transitioned
            .contains(&dataspace)
    );
    assert_eq!(
        verify(&current, &fixture),
        Err(AxtCurrentIssuerErrorV1::PendingAuthorizationTransition)
    );
}

#[test]
fn current_issuer_rolled_back_reactivation_does_not_revoke_unchanged_authority() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    {
        let mut abandoned = block.transaction();
        revoke_and_republish_identical_authority(&mut abandoned, &fixture);
        assert_eq!(
            verify(&abandoned, &fixture),
            Err(AxtCurrentIssuerErrorV1::PendingAuthorizationTransition)
        );
    }
    let current = block.transaction();
    assert!(current.world.axt_authorization_transitioned.is_empty());
    assert!(current.block_axt_authorization_transitioned.is_empty());
    assert_eq!(verify(&current, &fixture), Ok(()));
}

#[test]
fn current_issuer_rejects_stale_counter_generation_and_consumed_nonce() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut transaction = block.transaction();
    let dsid = fixture.spend.draft.intent.asset_dsid;
    for counter in [
        AxtHandleCounterRecord::try_from_parts(2, 1).unwrap(),
        AxtHandleCounterRecord::try_from_parts(1, 2).unwrap(),
    ] {
        transaction.world.axt_handle_counters.insert(dsid, counter);
        assert_eq!(
            verify(&transaction, &fixture),
            Err(AxtCurrentIssuerErrorV1::HandleCounter)
        );
    }
    transaction.world.axt_handle_counters.remove(dsid);
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::HandleCounter)
    );
    transaction
        .world
        .axt_handle_counters
        .insert(dsid, AxtHandleCounterRecord::initial(1));
    transaction
        .world
        .axt_spend_nonce_ledger
        .insert(fixture.spend.replay_key_v1(), 99);
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::NonceConsumed)
    );
}

#[test]
fn current_issuer_rejects_removed_asset_and_changed_registration_incarnation() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut transaction = block.transaction();
    let asset = fixture.spend.draft.handle.asset_definition_id.clone();
    transaction.world.axt_asset_incarnations.insert(
        asset.clone(),
        AxtAssetIncarnationV1::derive(
            fixture.state.network_id_ref(),
            &asset,
            &HashOf::from_untyped_unchecked(Hash::new(b"new registration")),
            &Hash::new(b"new execution"),
            0,
        ),
    );
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::Authentication(
            AxtAnchoredSpendValidationErrorV1::HandleSignature
        ))
    );
    transaction.world.asset_definitions.remove(asset);
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::AssetIncarnation)
    );
}

#[test]
fn current_issuer_rejects_changed_policy_envelope_code_and_key() {
    let fixture = fixture();
    let mut block = fixture.state.block(header(100));
    let mut transaction = block.transaction();
    let dsid = fixture.spend.draft.intent.asset_dsid;
    let original = *transaction.world.axt_policies.get(&dsid).unwrap();
    for changed in [
        AxtPolicyEntry {
            manifest_root: [0x88; 32],
            ..original
        },
        AxtPolicyEntry {
            target_lane: LaneId::new(1),
            ..original
        },
    ] {
        transaction.world.axt_policies.insert(dsid, changed);
        assert_eq!(
            verify(&transaction, &fixture),
            Err(AxtCurrentIssuerErrorV1::PolicyMismatch)
        );
    }
    transaction.world.axt_policies.remove(dsid);
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::MissingPolicy)
    );
    transaction.world.axt_policies.insert(dsid, original);
    assert_eq!(
        transaction.verify_current_axt_spend_issuer_claims_v1(
            &fixture.spend,
            fixture.invocation.code_hash(),
            fixture.invocation.profile_id(),
            AxtBinding::new([0x99; 32]),
            &mut AxtSpendProjectionV1::default(),
        ),
        Err(AxtCurrentIssuerErrorV1::InvocationBinding)
    );
    let other_program = kotodama_lang::compiler::Compiler::new().compile_source(
        "seiyaku OtherIssuerFixture { permission other_issuer_fixture_run;  kotoage fn other() authorize(other_issuer_fixture_run) {} }",
    ).unwrap();
    let other =
        crate::ivm_test_support::prepare_declared(Arc::<[u8]>::from(other_program)).unwrap();
    assert_eq!(
        transaction.verify_current_axt_spend_issuer_claims_v1(
            &fixture.spend,
            other.code_hash(),
            other.profile_id(),
            fixture.spend.draft.handle.axt_binding,
            &mut AxtSpendProjectionV1::default(),
        ),
        Err(AxtCurrentIssuerErrorV1::Authentication(
            AxtAnchoredSpendValidationErrorV1::HandleSignature
        ))
    );
    let changed_key = KeyPair::from_seed(vec![0x34; 32], Algorithm::Ed25519);
    let changed_account_id = AccountId::new(changed_key.public_key().clone());
    let uaid = fixture.spend.draft.handle.issuer_context.issuer;
    transaction
        .world
        .accounts
        .remove(fixture.issuer_account.clone());
    let (changed_account_id, changed_account) = Account::new(changed_account_id.clone())
        .with_uaid(Some(uaid))
        .build(&changed_account_id)
        .into_key_value();
    transaction
        .world
        .accounts
        .insert(changed_account_id.clone(), changed_account);
    transaction
        .world
        .uaid_accounts
        .insert(uaid, changed_account_id.clone());
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(dsid, changed_account_id.clone());
    transaction.world.uaid_dataspaces.insert(uaid, bindings);
    assert_ne!(fixture.issuer.public_key(), changed_key.public_key());
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::Issuer(
            AxtIssuerResolutionError::IssuerControllerUnrevealed
        ))
    );
    assert_eq!(
        transaction.world.record_account_controller(
            &changed_account_id,
            &AccountController::single(changed_key.public_key().clone()),
        ),
        Ok(true)
    );
    assert_eq!(
        verify(&transaction, &fixture),
        Err(AxtCurrentIssuerErrorV1::Authentication(
            AxtAnchoredSpendValidationErrorV1::HandleSignature
        ))
    );
}
