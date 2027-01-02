//! Bind an AXT occurrence to the original ordered D7 quantity effects.

use fastpq_prover::gadgets::public_transfer_statement::{
    PublicTransferLimits, execution_effect::ExecutionEffectLimits,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    block::SignedBlock,
    fastpq::{
        FastpqExecutionEffectContextV1, FastpqExecutionEffectKindV1, FastpqExecutionEffectsV1,
        FastpqExecutionTransferV1, FastpqOrdinarySourceStatementLeafV1,
        FastpqOrdinarySourceStatementOpeningV1, FastpqSourceExecutionEntryV1,
        FastpqSourceExecutionKindV1, FastpqSourceLaneV1, FastpqSourceRouteV1,
        FastpqSourceStatementContextV1, TransferDeltaTranscript, TransferTranscript,
        execution_effects_digest_v1, verify_fastpq_ordinary_source_statement_opening_v1,
    },
    nexus::{
        AxtAnchoredSpendV1, MAX_AXT_FINALIZED_TRANSACTIONS_V1,
        MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1,
    },
};

use super::{FinalizedAxtSourceTransferErrorV1, State};

/// The caller authenticates this exact result-bearing block, its network and
/// ordinary write root, and supplies witnesses decoded under cumulative limits.
/// This verifies quantity coverage only. A complete State receipt, issuer
/// authorization and a valid FASTPQ proof are separate obligations.
///
/// # Errors
/// Returns only this node's own decode refusal. A mismatch is `Ok(false)`.
pub(super) fn verify_ordinary_source(
    block: &SignedBlock,
    spend: &AxtAnchoredSpendV1,
    ordinary_writes_root: Hash,
    opening: &FastpqOrdinarySourceStatementOpeningV1,
    effects: &FastpqExecutionEffectsV1,
) -> Result<bool, FinalizedAxtSourceTransferErrorV1> {
    let anchor = &spend.authorization.anchor;
    let occurrence = &spend.draft.source_occurrence;
    let index = occurrence.source_tx_index as usize;
    let limits = ExecutionEffectLimits::default();
    if block.network_entrypoint_count() > MAX_AXT_FINALIZED_TRANSACTIONS_V1
        || effects.effects.is_empty()
        || effects.effects.len() > limits.max_effects
        || effects.effects.len() != opening.leaf.effect_count as usize
        || opening.manifest_siblings.len() != 256
        || opening.membership.audit_path().len() > 32
        || (opening.manifest.executed_entry_count as usize) < block.network_entrypoint_count()
    {
        return Ok(false);
    }
    let Some(input) = block.network_entrypoint_at(index) else {
        return Ok(false);
    };
    // A Network output follows governance block-start rows. The D7 source
    // inventory starts with Network calls and omits those non-call rows.
    if !block
        .network_execution_output_at(occurrence.source_tx_index)
        .is_some_and(|(_, output)| output.result().is_ok())
    {
        return Ok(false);
    }
    let call = Hash::from(input.execution_call_hash());
    let Some(transcripts) = block.fastpq_transcripts().get(&call) else {
        return Ok(false);
    };
    // The committed inventory appends protocol-purpose entries only for
    // applied transcripts, after the ordinary execution-call entries.
    let Some(max_entries) = block
        .execution_outputs()
        .len()
        .checked_add(block.fastpq_transcripts().len())
        .and_then(|count| u32::try_from(count).ok())
    else {
        return Ok(false);
    };
    let source = FastpqSourceStatementContextV1 {
        network_id: anchor.network_id,
        height: block.header().height().get(),
    };
    let entry = FastpqSourceExecutionEntryV1 {
        entry_hash: call,
        execution_kind: FastpqSourceExecutionKindV1::ExecutionCall,
        route: FastpqSourceRouteV1::Lane(FastpqSourceLaneV1 {
            lane_id: anchor.lane_id,
            lane_incarnation: anchor.lane_incarnation,
        }),
        dataspace_id: anchor.dataspace_id,
    };
    if effects.context != (FastpqExecutionEffectContextV1 { source, entry })
        || !transfers_match(transcripts, effects, spend)
    {
        return Ok(false);
    }
    match State::verify_axt_source_transfer_in_block_v1(block, spend) {
        Ok(()) => {}
        Err(error @ FinalizedAxtSourceTransferErrorV1::Deferred(_)) => return Err(error),
        Err(_) => return Ok(false),
    }
    // The ordered digest enforces contiguous effect ordinals and includes
    // non-transfer effects, authority, purpose, scope and asset incarnation.
    let Ok(digest) = execution_effects_digest_v1(effects) else {
        return Ok(false);
    };
    let expected = FastpqOrdinarySourceStatementLeafV1 {
        source,
        statement_index: opening.membership.leaf_index(),
        entry_index: occurrence.source_tx_index,
        effect_count: opening.leaf.effect_count,
        entry_hash: call,
        execution_kind: entry.execution_kind,
        route: entry.route,
        dataspace_id: entry.dataspace_id,
        effects_digest: digest.into(),
        slot: block.header().creation_time_ms.saturating_mul(1_000_000),
        // Only the D7 inclusion authenticates the original role-table root.
        // This field makes no current permission or membership claim.
        perm_root: opening.leaf.perm_root,
        tx_set_hash: anchor.transaction_set_digest.into(),
    };
    Ok(verify_fastpq_ordinary_source_statement_opening_v1(
        opening,
        &expected,
        ordinary_writes_root,
        max_entries,
        max_entries,
    ))
}

/// Compare one certified quantity effect with its original transcript row, value by value.
pub(crate) fn transfer_leg_matches(
    leg: &FastpqExecutionTransferV1,
    delta: &TransferDeltaTranscript,
) -> bool {
    leg.source.asset == leg.destination.asset
        && leg.source.asset.definition == delta.asset_definition
        && leg.source.account == delta.from_account
        && leg.destination.account == delta.to_account
        && leg.source.scope == leg.destination.scope
        && leg.amount == delta.amount
        && leg.source_before == delta.from_balance_before
        && leg.source_after == delta.from_balance_after
        && leg.destination_before == delta.to_balance_before
        && leg.destination_after == delta.to_balance_after
}

/// Match every transfer once, in order. Mint, burn and retirement still
/// contribute to the D7 ordinal but do not consume a transcript pair.
fn transfers_match(
    transcripts: &[TransferTranscript],
    effects: &FastpqExecutionEffectsV1,
    spend: &AxtAnchoredSpendV1,
) -> bool {
    let limits = PublicTransferLimits::default();
    if transcripts.len() > limits.max_transcripts {
        return false;
    }
    let mut transfers = effects
        .effects
        .iter()
        .filter_map(|effect| match &effect.kind {
            FastpqExecutionEffectKindV1::Transfer(leg) => Some((effect.authority_digest, leg)),
            _ => None,
        });
    let selected = spend.draft.source_occurrence.pair_ordinal as usize;
    let mut pair = 0;
    for transcript in transcripts {
        if transcript.batch_hash != effects.context.entry.entry_hash || transcript.deltas.is_empty()
        {
            return false;
        }
        for delta in &transcript.deltas {
            if pair >= limits.max_deltas || pair >= MAX_REMOTE_SPEND_INTENT_COMMITMENTS_V1 {
                return false;
            }
            let Some((authority, leg)) = transfers.next() else {
                return false;
            };
            if authority != transcript.authority_digest || !transfer_leg_matches(leg, delta) {
                return false;
            }
            if pair == selected
                && (leg.source.asset.incarnation.validate().is_err()
                    || leg.source.asset.incarnation
                        != spend
                            .draft
                            .handle
                            .issuer_context
                            .asset_definition_incarnation
                    || ivm_abi::axt::validate_remote_spend_asset_scope(
                        spend.draft.intent.asset_dsid,
                        leg.source.scope,
                    )
                    .is_err())
            {
                return false;
            }
            pair += 1;
        }
    }
    pair > selected && transfers.next().is_none()
}

#[cfg(test)]
mod contract;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fastpq::{
            AxtIssuanceAuthorityV1, AxtIssuanceBundleV1, AxtIssuanceErrorV1, AxtIssuanceTermsV1,
            AxtUnsignedIssuanceV1, FastpqSourceOpeningBuildLimits, check_issuance_rules,
            encode_axt_issuance_v1, fastpq_ordinary_source_statement_opening_v1,
            prepare_axt_issuance_v1,
        },
        runtime::child_admin::certified_tests::axt as governed,
        state::axt_spend_issuer::tests::{deploy, fixture_for, issuer_world, sign_public_spend},
        sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    };
    use iroha_data_model::{
        account::Account,
        asset::{
            AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetDefinitionId, AssetId,
        },
        domain::Domain,
        fastpq::FastpqPublicTransferDeltaV1,
        isi::{Log, Mint, Register, Transfer},
        nexus::{
            AxtDescriptor, GroupBinding, HandleBudget, axt_ordered_transaction_slice_digest_v1,
            axt_source_transfer_digest_v1,
        },
        smart_contract::ContractArtifactId,
    };
    use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
    use iroha_test_samples::{ALICE_KEYPAIR, BOB_ID};

    #[test]
    fn ordinary_source_joins_the_original_opening_tape_and_exact_transfer() {
        run_certified_transfer(DataSpaceId::UNIVERSAL, Scenario::Source);
    }

    #[test]
    fn axt_certified_source_authorizes_standalone_remote_spends_once() {
        run_certified_transfer(DataSpaceId::UNIVERSAL, Scenario::Overlay);
    }

    // All scenarios construct the full certified transfer fixture. Its debug
    // stack frame can exceed the libtest worker stack even on the universal path.
    fn run_certified_transfer(home: DataSpaceId, scenario: Scenario) {
        std::thread::Builder::new()
            .stack_size(32 * 1024 * 1024)
            .spawn(move || certified_transfer(home, scenario))
            .expect("spawn certified transfer fixture")
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
    }

    #[test]
    fn axt_governed_activation_authorizes_standalone_remote_spends_once() {
        run_certified_transfer(DataSpaceId::new(119), Scenario::Overlay);
    }

    #[test]
    fn axt_governed_contract_rejects_unverified_claim() {
        run_certified_transfer(DataSpaceId::new(119), Scenario::InvalidCall);
    }

    #[test]
    fn axt_governed_signed_contract_redeems_once_after_restart() {
        run_certified_transfer(DataSpaceId::new(119), Scenario::SignedCall);
    }

    #[test]
    fn axt_governed_signed_pair_redeems_atomically_once_after_restart() {
        run_certified_transfer(DataSpaceId::new(119), Scenario::SignedPair);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Scenario {
        Source,
        Overlay,
        InvalidCall,
        SignedCall,
        SignedPair,
    }

    fn certified_transfer(home: DataSpaceId, scenario: Scenario) {
        let combined = scenario == Scenario::SignedPair;
        let signed_call =
            combined || matches!(scenario, Scenario::InvalidCall | Scenario::SignedCall);
        let two_legs = combined || !signed_call;
        let _epoch = crossbeam_epoch::pin();
        let child = home != DataSpaceId::UNIVERSAL;
        let alias = if child {
            "child-runtime-certified"
        } else {
            "universal"
        };
        let domain = DomainId::try_new("wonderland", alias).unwrap();
        let definition = AssetDefinitionId::derive_from_components(
            domain.clone(),
            "ordinary_source".parse().unwrap(),
        );
        let fixture = fixture_for(home);
        let issuer = &fixture.issuer;
        let template = fixture.spend.clone();
        let expected_manifest = template.draft.handle.manifest_view_root;
        let start = || {
            let (world, manifest_root) = issuer_world(issuer, Vec::new(), home);
            assert_eq!(manifest_root, expected_manifest);
            let mut config = if child {
                governed::config(world, home)
            } else {
                let mut config = TestChainConfig::new(world, 1_000);
                config
                    .genesis_parameters
                    .push(iroha_data_model::parameter::Parameter::Custom(
                        crate::runtime::catalog::axt_source_receipts_genesis_parameter_v1()
                            .unwrap(),
                    ));
                config.genesis_key = ALICE_KEYPAIR.clone();
                config
            };
            let payer = config.genesis_key.clone();
            let (policy, scope) = if child {
                (
                    AssetBalancePolicy::DataspaceRestricted,
                    AssetBalanceScope::Dataspace(home),
                )
            } else {
                (AssetBalancePolicy::Global, AssetBalanceScope::Global)
            };
            config.genesis_instructions.extend([
                Register::domain(Domain::new(domain.clone())).into(),
                Register::account(Account::new(BOB_ID.clone())).into(),
                Register::asset_definition(AssetDefinition::numeric(
                    definition.clone(),
                    "ordinary source",
                    policy,
                    Some(domain.clone()),
                ))
                .into(),
            ]);
            if signed_call {
                use iroha_executor_data_model::permission::account::{
                    AccountAliasPermissionScope, CanManageAccountAlias,
                };
                let account = iroha_data_model::account::AccountId::new(payer.public_key().clone());
                config.genesis_instructions.push(
                    iroha_data_model::isi::Grant::account_permission(
                        CanManageAccountAlias {
                            scope: AccountAliasPermissionScope::Domain(domain.clone()),
                        },
                        account.clone(),
                    )
                    .into(),
                );
                // Pre-fund the signed gas limits on the same paid child policy.
                config.genesis_instructions.push(
                    Mint::asset_quantity(
                        1_000_000_000u32,
                        AssetId::with_scope(
                            iroha_config::parameters::defaults::nexus::fees::genesis_policy()
                                .fee_asset_id,
                            account,
                            scope,
                        ),
                    )
                    .into(),
                );
            }
            (CertifiedTestChain::start(config).unwrap(), payer, scope)
        };
        let (mut chain, payer, scope) = start();
        if child {
            governed::activate(&mut chain);
        }
        if combined {
            governed::activate_pair(&mut chain);
        }
        let deployed = signed_call
            .then(|| contract::Deployment::install(&mut chain, &payer, home, alias, combined));
        let asset = AssetId::with_scope(definition.clone(), chain.genesis_account().clone(), scope);
        let issued = chain.committed(chain.height()).block_time_ms() + 1;
        // The paid child burns a fee even for a log. Its first input has
        // a quantity statement, unlike the fee-free global fixture.
        let first = chain.sign(
            &payer,
            [Log::new(iroha_data_model::Level::INFO, "before transfer".into()).into()],
            issued,
        );
        // The same two-leg payment and complete proof exercise the transaction
        // overlay and the governed paired entrypoint. Neither may split claims.
        let mut instructions = vec![
            Mint::asset_quantity(10_u32, asset.clone()).into(),
            Transfer::asset_quantity(asset.clone(), 2_u32, BOB_ID.clone()).into(),
        ];
        if two_legs {
            instructions.push(Transfer::asset_quantity(asset, 2_u32, BOB_ID.clone()).into());
        }
        let pair = usize::from(two_legs);
        let payment = chain.sign(&payer, instructions, issued);
        let payment_hash = Hash::from(payment.hash_as_entrypoint());
        let proposal = chain.proposal(None, vec![first, payment]);
        let mut pending = chain
            .begin_proposal(proposal, iroha_sumeragi::types::ControlWitness::default())
            .unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        pending.publish(Signers::Quorum).unwrap();
        let original = pending.take_finalized_fastpq_source().unwrap();
        drop(pending);
        let committed = original.native().committed();
        let block = committed.block();
        let (_, output) = block.network_execution_output_at(1).unwrap();
        assert!(output.result().is_ok(), "{output:?}");
        let statement = original
            .leaves()
            .iter()
            .position(|leaf| leaf.entry_index == 1 && leaf.entry_hash == payment_hash)
            .expect("the second Network input owns the payment statement");
        assert_eq!(statement, usize::from(child));
        let limits = FastpqSourceOpeningBuildLimits {
            max_ordinary_writes: 1_024,
            max_ordinary_write_bytes: 1 << 20,
            max_executed_entries: 16,
            max_statements: 16,
            manifest_decode: norito::DecodeLimits::new(1_024, 32_768, 65_536, 524_288, 32),
        };
        let (opening, root) = fastpq_ordinary_source_statement_opening_v1(
            original.offered_wire_for_test(),
            original.manifest().source,
            original.entries(),
            original.leaves(),
            u32::try_from(statement).unwrap(),
            limits,
        )
        .unwrap();
        assert_eq!(root, committed.commitment().execution.ordinary_writes_root);
        assert_eq!(opening.leaf.entry_index, 1);
        let effects = original.entry(statement).unwrap().effects();
        let payer_account = chain.genesis_account().clone();
        let FastpqExecutionEffectKindV1::Transfer(leg) = &effects.effects[1 + pair].kind else {
            panic!("expected a transfer after the mint");
        };
        let transcripts = &block.fastpq_transcripts()[&opening.leaf.entry_hash];
        let (transcript_index, transcript) = transcripts.iter().enumerate().next_back().unwrap();
        let delta_index = transcript.deltas.len() - 1;
        let mut anchor = template.authorization.anchor;
        anchor.network_id = chain.network_id();
        anchor.genesis_hash = *anchor.network_id.as_bytes();
        anchor.finalized_height = committed.height();
        anchor.block_header_hash = block.hash();
        let certificate = block.commit_certificate().unwrap();
        anchor.quorum_certificate_digest = Hash::new(certificate.commit_qc());
        anchor.da_manifest_digest = Hash::new(certificate.availability());
        anchor.committee_digest = Hash::prehashed(
            committed
                .commitment()
                .schedule
                .current
                .context_id()
                .unwrap(),
        );
        let FastpqSourceRouteV1::Lane(route) = opening.leaf.route else {
            panic!("Network source requires a routed execution");
        };
        anchor.lane_id = route.lane_id;
        anchor.lane_incarnation = route.lane_incarnation;
        anchor.pre_state_root = committed.commitment().execution.parent_world_state_root;
        anchor.post_state_root = committed.commitment().execution.world_state_root;
        anchor.transaction_set_digest =
            axt_ordered_transaction_slice_digest_v1(block.external_entrypoints_slice()).unwrap();
        let mut draft = template.draft;
        let mut context = draft.handle.issuer_context;
        let previous_incarnation = context.asset_definition_incarnation;
        context.network_id = anchor.network_id;
        context.asset_definition_incarnation = leg.source.asset.incarnation;
        if let Some(contract) = &deployed {
            context.code_root = contract.code_hash().into();
            context.abi_hash = contract.abi_hash();
        }
        let mut handle = draft.handle.draft();
        handle.target_lane = route.lane_id;
        handle.axt_binding = iroha_data_model::nexus::AxtDescriptor {
            dsids: vec![anchor.dataspace_id],
            touches: Vec::new(),
        }
        .binding()
        .unwrap();
        handle.expiry_slot = 1_000_000;
        handle.max_clock_skew_ms = None;
        draft.proof.as_mut().unwrap().expiry_slot = Some(handle.expiry_slot);
        handle.asset_definition_id = leg.source.asset.definition.clone();
        handle.subject.account = leg.source.account.to_string();
        draft.handle = handle
            .sign_by_issuer_v1(context, issuer.private_key())
            .unwrap();
        draft.intent.op.asset_definition_id = leg.source.asset.definition.clone();
        draft.intent.op.from = leg.source.account.to_string();
        draft.intent.op.to = leg.destination.account.to_string();
        draft.intent.op.amount = Some(leg.amount.clone());
        let (receipt, receipt_siblings) = iroha_data_model::nexus::axt_source_receipt_opening_v1(
            original.offered_wire_for_test(),
            anchor.digest_v1(),
            1,
            1_024,
            1 << 20,
        )
        .expect("accepted Network transfer emitted a keyed receipt");
        assert_eq!(
            receipt.source_tx_commitment,
            *opening.leaf.entry_hash.as_ref()
        );
        assert!(
            iroha_data_model::nexus::verify_axt_source_receipt_opening_v1(
                &receipt,
                1,
                root,
                &receipt_siblings,
            )
        );
        draft.source_receipt = receipt;
        draft.source_occurrence.source_tx_commitment = opening.leaf.entry_hash.into();
        draft.source_occurrence.source_tx_index = 1;
        draft.source_occurrence.transcript_index = u32::try_from(transcript_index).unwrap();
        draft.source_occurrence.delta_index = u32::try_from(delta_index).unwrap();
        draft.source_occurrence.pair_ordinal = u32::try_from(pair).unwrap();
        draft.source_occurrence.transfer_digest = axt_source_transfer_digest_v1(
            &FastpqPublicTransferDeltaV1::from(&transcript.deltas[delta_index]),
        );
        let sign =
            |draft, anchor| sign_public_spend(draft, anchor, template.authorization.nonce, issuer);
        // Compare the bounded issuer read against the original worker handoff.
        // Only the durable read supplies the evidence used to authorize redemption.
        let archived = chain
            .state()
            .axt_transfer_evidence_v1(
                committed.height(),
                1,
                payment_hash,
                limits,
                32,
                4 * 1024 * 1024,
            )
            .expect("recover both exact openings and the original effects from certified history");
        assert_eq!(archived.anchor, anchor);
        assert_eq!(archived.receipt, draft.source_receipt);
        assert_eq!(&archived.transcripts, transcripts);
        let evidence = archived.evidence.clone();
        assert_eq!(
            evidence,
            iroha_data_model::nexus::AxtSourceEvidenceV1 {
                certificate: certificate.clone(),
                opening: opening.clone(),
                effects: effects.clone(),
                receipt_siblings,
            }
        );
        let spend = sign(draft.clone(), anchor)
            .with_source_evidence(&evidence)
            .unwrap();
        assert_eq!(
            super::super::decode_source_evidence(&spend.source_evidence).unwrap(),
            evidence
        );
        let target =
            ContractArtifactId::new(anchor.dataspace_id, Hash::prehashed(context.code_root));
        let mut authority = AxtIssuanceAuthorityV1 {
            observed_height: committed.height(),
            observed_block: block.hash(),
            observed_slot: 1,
            context,
            issuer_public_key: issuer.public_key().clone(),
            target_lane: anchor.lane_id,
            handle_era: spend.draft.handle.handle_era,
            next_handle_counter: 1,
            source_dataspace: alias.to_owned(),
            target,
            slot_length_ms: 1,
            max_clock_skew_ms: 0,
        };
        if deployed.is_some() {
            // The exporter reads the same authority from State that this test derives itself.
            let read = |target: &ContractArtifactId| {
                chain.state().axt_issuance_authority_v1(&archived, target)
            };
            let current = read(&target).expect("current issuing authority");
            authority.observed_slot = current.observed_slot;
            authority.slot_length_ms = current.slot_length_ms;
            authority.max_clock_skew_ms = current.max_clock_skew_ms;
            assert_eq!(current, authority);
            let absent = ContractArtifactId::new(anchor.dataspace_id, Hash::new(b"not deployed"));
            assert!(matches!(
                read(&absent),
                Err(AxtIssuanceErrorV1::MissingAuthority(
                    "deployed target contract"
                ))
            ));
        }
        let bundle = AxtIssuanceBundleV1 {
            source: archived.clone(),
            authority,
        };
        let terms = AxtIssuanceTermsV1 {
            descriptor: AxtDescriptor {
                dsids: vec![anchor.dataspace_id],
                touches: Vec::new(),
            },
            budget: HandleBudget {
                remaining: 10_u64.into(),
                per_use: Some(5_u64.into()),
            },
            group_binding: GroupBinding {
                composability_group_id: b"settlement".to_vec(),
                epoch_id: 1,
            },
            first_handle_counter: None,
            expiry_slot: spend.authorization.expiry_slot,
            max_clock_skew_ms: None,
        };
        if deployed.is_some() {
            let exported = |target: &ContractArtifactId| {
                chain
                    .state()
                    .axt_issuance_bundle_v1(committed.height(), 1, payment_hash, target)
            };
            assert_eq!(exported(&target).expect("export the source call"), bundle);
            assert!(exported(&ContractArtifactId::new(home, Hash::new(b"other"))).is_err());
        }
        if scenario == Scenario::Source {
            check_issuance_rules(&bundle, &terms, &payer_account);
        }
        let prove = || {
            let issuance = prepare_axt_issuance_v1(bundle.clone(), terms.clone())
                .expect("check the exported source call")
                .prove_with(|batch, binding, bytes| {
                    Ok(
                        crate::unit_test_support::prove_axt_bound_batch_with_tree_bytes(
                            batch, binding, bytes,
                        ),
                    )
                })
                .expect("prove the exported source call");
            let file = encode_axt_issuance_v1(&issuance).unwrap();
            // This fixture already fills a third of a test stack. Decode as a caller does, with
            // an ordinary stack of its own.
            let decoded: AxtUnsignedIssuanceV1 = std::thread::scope(|scope| {
                scope
                    .spawn(|| norito::decode_canonical(&file))
                    .join()
                    .expect("decode on an ordinary stack")
            })
            .unwrap();
            assert_eq!(decoded, issuance);
            if combined {
                // The proof covers the terms, so any later change to them is refused.
                let mut changed = decoded.clone();
                changed.terms.expiry_slot += 1;
                assert!(changed.verify().is_err());
                // Matching public values around altered proof bytes are not a proof.
                let mut forged = decoded.clone();
                let mut envelope: iroha_data_model::nexus::AxtProofEnvelope =
                    norito::decode_canonical(&forged.proof.payload).unwrap();
                let mut artifact: iroha_data_model::fastpq::FastpqAxtCompactArtifactV1 =
                    norito::decode_canonical(&envelope.proof).unwrap();
                *artifact.bundle_frame.last_mut().unwrap() ^= 1;
                envelope.proof = norito::encode_canonical(&artifact).unwrap();
                forged.proof.payload = norito::encode_canonical(&envelope).unwrap();
                assert!(matches!(
                    forged.verify(),
                    Err(AxtIssuanceErrorV1::Prover(_))
                ));
            }
            let issuance = decoded.verify().expect("verify the proved issuance");
            assert!(matches!(
                issuance.sign(&ALICE_KEYPAIR),
                Err(AxtIssuanceErrorV1::IssuerKeyMismatch)
            ));
            let spends = issuance.sign(issuer).expect("sign the proved issuance");
            // The original template selects the last transfer with the first handle.
            assert_eq!(spends[0].draft.handle, spend.draft.handle);
            assert_eq!(
                spends[pair].draft.source_occurrence.pair_ordinal,
                spend.draft.source_occurrence.pair_ordinal
            );
            assert_eq!(
                spends[pair].draft.source_occurrence.transfer_digest,
                spend.draft.source_occurrence.transfer_digest
            );
            for signed in &spends {
                assert_eq!(signed.draft.intent, spend.draft.intent);
                assert_eq!(signed.source_evidence, spend.source_evidence);
            }
            spends
        };
        assert!(super::super::decode_source_evidence(&[]).is_err());
        let mut trailing = spend.source_evidence.clone();
        trailing.push(0);
        assert!(super::super::decode_source_evidence(&trailing).is_err());
        let valid = |spend: &AxtAnchoredSpendV1,
                     root: Hash,
                     opening: &FastpqOrdinarySourceStatementOpeningV1,
                     effects: &FastpqExecutionEffectsV1| {
            verify_ordinary_source(block, spend, root, opening, effects)
                .expect("reach a verdict on the ordinary source")
        };
        assert!(valid(&spend, root, &opening, effects));
        use super::super::FinalizedAxtSourceTransferErrorV1 as Error;
        let check = |opening| {
            chain.state().verify_finalized_axt_transfer_claim_v1(
                &spend,
                certificate,
                opening,
                effects,
                32,
                4 * 1024 * 1024,
            )
        };
        // The original tape passes. The fixture's placeholder proof cannot authorize it.
        let invalid_proof = check(&opening);
        assert!(
            matches!(invalid_proof, Err(Error::SourceProof)),
            "{invalid_proof:?}"
        );
        {
            use crate::smartcontracts::ivm::host::{CompletedAxt, HostExecutionArtifacts};
            use iroha_data_model::block::BlockHeader;
            use mv::storage::StorageReadOnly;
            let next = BlockHeader::new(
                (anchor.finalized_height + 1).try_into().unwrap(),
                Some(block.hash()),
                None,
                block.header().creation_time_ms + 2_000,
                0,
            );
            let mut destination = chain.state().block(next);
            destination.check_axt_source_selector_v1(&anchor).unwrap();
            let mut tx = destination.transaction();
            // The genuine certificate, receipt and D7 opening reach the proof verifier.
            assert!(matches!(
                tx.verify_axt_source_v1(&spend),
                Err(Error::SourceProof)
            ));
            let mut substituted = evidence.clone();
            substituted.receipt_siblings[0][0] ^= 1;
            let substituted = spend.clone().with_source_evidence(&substituted).unwrap();
            assert!(matches!(
                tx.verify_axt_source_v1(&substituted),
                Err(Error::SourceReceipt)
            ));
            if scenario == Scenario::Overlay {
                let spends = prove();
                assert_eq!(spends.len(), 2);
                let (leaf, _) = deploy(&mut tx, &fixture);
                CompletedAxt::from_signed_spends_for_test(&spends, &leaf)
                    .check_inline_proof_for_test(&tx);
                let invoke = |tx: &mut crate::state::StateTransaction<'_, '_>,
                              rows: &[AxtAnchoredSpendV1]| {
                    HostExecutionArtifacts::record_completed_axt_states(
                        tx,
                        vec![CompletedAxt::from_signed_spends_for_test(rows, &leaf)],
                        Some(&leaf),
                        &leaf.authority,
                    )
                };
                let mut corrupt = spends.clone();
                corrupt[1].source_evidence = substituted.source_evidence;
                assert!(invoke(&mut tx, &corrupt).is_err());
                assert!(tx.pending_axt_envelopes.is_empty());
                assert!(tx.world.axt_spend_nonce_ledger.is_empty());
                assert!(tx.world.axt_source_transfer_replay_ledger.is_empty());
                invoke(&mut tx, &spends).expect("both exact spends publish together");
                assert!(invoke(&mut tx, &spends).is_err());
                assert_eq!(tx.pending_axt_envelopes.len(), 1);
                assert_eq!(tx.pending_axt_envelopes[0].spends, spends);
                assert_eq!(
                    tx.world
                        .axt_handle_counters
                        .get(&anchor.dataspace_id)
                        .unwrap()
                        .next(),
                    3
                );
                for use_record in &spends {
                    assert!(
                        tx.world
                            .axt_spend_nonce_ledger
                            .get(&use_record.replay_key_v1())
                            .is_some()
                    );
                    let coordinate =
                        iroha_data_model::nexus::AxtSourceTransferReplayKeyV1::from_spend_v1(
                            use_record,
                        )
                        .unwrap();
                    assert_eq!(
                        tx.world
                            .axt_source_transfer_replay_ledger
                            .get(&coordinate)
                            .unwrap()
                            .issuer_nonce,
                        use_record.replay_key_v1()
                    );
                }
                tx.apply();
                assert_eq!(destination.axt_envelopes()[0].spends, spends);
            }
        }
        assert!(!valid(
            &spend,
            Hash::new(b"other write root"),
            &opening,
            effects
        ));
        let mut wrong = opening.clone();
        wrong.manifest_siblings[0] = Hash::new(b"other D7 path");
        assert!(matches!(check(&wrong), Err(Error::OrdinaryEffects)));
        assert!(!valid(&spend, root, &wrong, effects));
        let mut wrong = opening.clone();
        wrong.leaf.perm_root[0] ^= 1;
        assert!(!valid(&spend, root, &wrong, effects));
        let mut other_lane = anchor;
        other_lane.lane_incarnation = Hash::new(b"replacement lane");
        assert!(!valid(
            &sign(draft.clone(), other_lane),
            root,
            &opening,
            effects
        ));
        let mut wrong = draft;
        wrong.source_occurrence.pair_ordinal ^= 1;
        assert!(!valid(&sign(wrong, anchor), root, &opening, effects));
        let mut wrong = effects.clone();
        wrong.effects[0].authorization_context = Hash::new(b"different mint context");
        assert!(!valid(&spend, root, &opening, &wrong));
        let mut wrong = effects.clone();
        wrong.effects[1 + pair].ordinal = 0;
        assert!(!valid(&spend, root, &opening, &wrong));

        // Isolate the join from the inclusion check. Every transfer has to
        // match, including the one before the selected pair.
        for field in 0..5 {
            let mut changed = effects.clone();
            let FastpqExecutionEffectKindV1::Transfer(leg) = &mut changed.effects[1 + pair].kind
            else {
                unreachable!();
            };
            match field {
                0 => {
                    leg.source.asset.incarnation = previous_incarnation;
                    leg.destination.asset.incarnation = previous_incarnation;
                }
                1 => {
                    leg.source.scope = AssetBalanceScope::Dataspace(DataSpaceId::new(5));
                    leg.destination.scope = leg.source.scope;
                }
                2 => leg.destination_after = 88_u32.into(),
                3 => changed.effects[1].authority_digest = Hash::new(b"different authority"),
                _ if pair == 0 => {
                    changed.effects.remove(1);
                }
                _ => changed.effects.swap(1, 2),
            }
            assert!(!transfers_match(transcripts, &changed, &spend));
        }

        if let Some(contract) = deployed {
            use crate::state::axt_spend_issuer::AxtCurrentIssuerErrorV1;
            use iroha_data_model::ValidationFail;
            if scenario == Scenario::InvalidCall {
                assert_eq!(
                    contract
                        .submit(&mut chain, &payer, std::slice::from_ref(&spend))
                        .unwrap_err(),
                    ValidationFail::NotPermitted(Error::SourceProof.to_string())
                );
                contract::check_journals(&chain, std::slice::from_ref(&spend), false);
                return;
            }
            let spends = prove();
            if combined {
                use iroha_data_model::nexus::AxtAnchoredSpendValidationErrorV1;
                assert_eq!(spends.len(), 2);
                contract.reject_noncanonical_pair(&mut chain, &payer, &spends);
                // The envelope and joint proof remain valid. Only the second
                // issuer signature is wrong. No pending use may be published.
                let mut substituted = spends.clone();
                substituted[1].authorization.issuer_signature =
                    spends[0].authorization.issuer_signature.clone();
                let error = AxtCurrentIssuerErrorV1::Authentication(
                    AxtAnchoredSpendValidationErrorV1::SpendSignature,
                );
                assert_eq!(
                    contract
                        .submit(&mut chain, &payer, &substituted)
                        .unwrap_err(),
                    ValidationFail::NotPermitted(error.to_string())
                );
                contract::check_journals(&chain, &spends, false);
            } else {
                assert_eq!(spends.len(), 1);
                contract.reject_malformed_inputs(&mut chain, &payer, &spends[0]);
            }
            let mut altered = evidence;
            altered.receipt_siblings[0][0] ^= 1;
            let corrupt: Vec<_> = spends
                .iter()
                .cloned()
                .map(|s| s.with_source_evidence(&altered).unwrap())
                .collect();
            assert_eq!(
                contract.submit(&mut chain, &payer, &corrupt).unwrap_err(),
                ValidationFail::NotPermitted(Error::SourceReceipt.to_string())
            );
            contract::check_journals(&chain, &spends, false);
            contract.submit(&mut chain, &payer, &spends).unwrap();
            contract::check_journals(&chain, &spends, true);

            // Re-execute the exact signed blocks under the original genesis.
            // A new outer transaction after restart must not consume the spend again.
            let (mut restarted, _, _) = start();
            restarted.replay_from(&chain).unwrap();
            assert_eq!(
                restarted.committed(restarted.height()).result(),
                chain.committed(chain.height()).result()
            );
            contract::check_journals(&restarted, &spends, true);
            assert_eq!(
                contract
                    .submit(&mut restarted, &payer, &spends)
                    .unwrap_err(),
                ValidationFail::NotPermitted(AxtCurrentIssuerErrorV1::HandleCounter.to_string())
            );
            contract::check_journals(&restarted, &spends, true);
        }
    }
}
