//! Same-block registration and ordered append with genuine, independently funded spends.
//! This case has four Global validators and two four-voter participant committees.

#[path = "atomic_private_settlement_registered_restart.rs"]
mod registered_restart;

use super::*;
use iroha::client::{PreparedTransactionPayload, PrivateSettlementPhaseQuorumError};
use iroha_data_model::nexus::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1;

const WINNERS: u8 = 4;

struct FundedPool {
    leg: GovernedLeg,
    data: PrivateSettlementLegPrivateData,
    commitments: Vec<PrivacyCommitmentV1>,
}

impl FundedPool {
    fn key(&self) -> PrivateSettlementPoolKeyV1 {
        PrivateSettlementPoolKeyV1 {
            route: self.leg.route,
            pool_id: self.leg.governance.body.pool_id,
        }
    }

    fn new(network: NetworkId, ordinal: usize, leg: GovernedLeg) -> Result<Self> {
        let data = default_private_settlement_leg_data(ordinal);
        let amount = funding_input_amount(ordinal, &data)?;
        // Only the losing payment on the first pool will reuse a note.
        let count = if ordinal == 0 { WINNERS } else { WINNERS + 1 };
        let mut commitments = (0..count)
            .map(|note| {
                Ok(
                    funded_note(network, &leg.governance, ordinal, note, amount)?
                        .0
                        .commitment,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        commitments.sort_unstable();
        commitments.dedup();
        ensure!(
            commitments.len() == usize::from(count),
            "duplicate activation note"
        );
        Ok(Self {
            leg,
            data,
            commitments,
        })
    }

    fn prove(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: usize,
        payment: u8,
        cut: &(QualificationCutEvidenceV1, VerifiedSumeragiBlock),
    ) -> Result<PreparedLeg> {
        let ordinal_u8 = u8::try_from(ordinal)?;
        let selected = cut.0.contexts.contexts[0].verify(
            intent.network_id,
            native_world_schema_family_v1().as_slice(),
            self.key(),
            &cut.1,
        )?;
        selected.verify_intent(intent, ordinal_u8)?;
        let governance = &self.leg.governance;
        let openings = selected.verify_openings(
            governance,
            &self.leg.policy,
            &governance.body.asset_definition_id,
            governance.body.asset_binding_salt,
            intent.expiry_height,
        )?;
        let pool = selected.pool_cut().pool();
        ensure!(pool.epoch == 1, "the initial pool has advanced");
        let wallet = self.authorize(intent, ordinal, payment, pool.root)?;
        Ok(PreparedLeg {
            governed: self.leg.clone(),
            prepared: prepare_atomic_private_settlement_leg_v1(
                intent, ordinal_u8, &openings, wallet,
            )?,
        })
    }

    fn authorize(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: usize,
        payment: u8,
        expected_root: PrivacyRootV1,
    ) -> Result<AtomicPrivateSettlementAuthorizedWalletLegV1> {
        let governance = &self.leg.governance;
        let note = if ordinal == 0 && payment == WINNERS {
            0
        } else {
            payment
        };
        let (opening, secret) = funded_note(
            intent.network_id,
            governance,
            ordinal,
            note,
            funding_input_amount(ordinal, &self.data)?,
        )?;
        let index = self
            .commitments
            .binary_search(&opening.commitment)
            .map_err(|_| eyre!("positive input missing from activation"))?;
        let (root, path) = note_tree_path(
            pool_namespace(self.key().pool_id)?,
            &self.commitments,
            index,
        )?;
        ensure!(
            expected_root == PrivacyRootV1::new(root),
            "opening is not under the authenticated activation root"
        );
        let position = u32::try_from(index)?;
        wallet_input::authorize_funded_leg(
            intent,
            ordinal,
            governance,
            &self.data,
            opening,
            secret,
            |[positive, dummy]| {
                Ok([
                    AtomicPrivateSettlementInputSecretV1::new(positive, position, &path)?,
                    AtomicPrivateSettlementInputSecretV1::new(
                        dummy,
                        position ^ 1,
                        &[DUMMY_PATH_SIBLING; PRIVATE_NOTE_TREE_DEPTH_V1],
                    )?,
                ])
            },
        )
    }
}

struct Payments {
    winners: Vec<FaultPreparedBundleV1>,
    conflict: FaultPreparedBundleV1,
    frontiers: Vec<ProofManagedFrontierPartsV1>,
}

fn prepare_payments(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    routes: &[PrivateSettlementRouteV1],
) -> Result<Payments> {
    let (mut winners, frontiers) = prepare_funded_bundles(case, chain, routes, 0..=WINNERS, None)?;
    let conflict = winners.pop().ok_or_else(|| eyre!("no competing payment"))?;
    Ok(Payments {
        winners,
        conflict,
        frontiers,
    })
}

fn prepare_funded_bundles(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    routes: &[PrivateSettlementRouteV1],
    payments: std::ops::RangeInclusive<u8>,
    lifetime_after_activation: Option<NonZeroU64>,
) -> Result<(Vec<FaultPreparedBundleV1>, Vec<ProofManagedFrontierPartsV1>)> {
    let network = case.network.network_id();
    let start = require_genesis_private_note_profile(case.sponsor)?;
    let expiry = start
        .checked_add(1_000)
        .ok_or_else(|| eyre!("expiry overflow"))?;
    let governed = governed_legs(routes, start, expiry)?;
    let pools = governed
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, leg)| FundedPool::new(network, i, leg))
        .collect::<Result<Vec<_>>>()?;
    let activations = pools
        .iter()
        .map(|p| {
            Ok(ActivatePrivateSettlementPoolV1::from_restricted(
                &p.leg.governance,
                p.commitments.clone(),
            )?)
        })
        .collect::<Result<Vec<_>>>()?;
    let height = submit_pool_activations(case.sponsor, &governed, activations, expiry)?;
    let cuts = pools
        .iter()
        .map(|p| read_cut(case, chain, p.key()))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        cuts.iter().all(|(cut, _)| cut.height == height),
        "pool cuts differ"
    );
    let frontiers = pools
        .iter()
        .map(|p| {
            Ok(build_proof_managed_frontier_v1(
                pool_namespace(p.key().pool_id)?,
                &p.commitments,
            )?)
        })
        .collect::<Result<Vec<_>>>()?;
    // Shorten only the signed intent. Governance and the funded pool lifetimes
    // remain unchanged. Activation may take more than the minimum block count.
    let expiry = match lifetime_after_activation {
        None => expiry,
        Some(blocks) => height
            .checked_add(blocks.get())
            .filter(|deadline| *deadline <= expiry)
            .ok_or_else(|| eyre!("test deadline outside pool governance"))?,
    };
    let mut winners = Vec::new();
    for payment in payments {
        // Vary only the signed expiry to get independent bundle-bound wallet material.
        let deadline = expiry
            .checked_sub(u64::from(payment))
            .filter(|deadline| height.checked_add(1).is_some_and(|next| next < *deadline))
            .ok_or_else(|| eyre!("no registration height before expiry"))?;
        let manifest = proof_manifest(network, height, deadline, &governed)?;
        let intent = manifest.proof_intent();
        let prepared = pools
            .iter()
            .zip(&cuts)
            .enumerate()
            .map(|(i, (pool, cut))| pool.prove(&intent, i, payment, cut))
            .collect::<Result<Vec<_>>>()?;
        let materials = provisional_materials(manifest.clone(), &prepared, case.committees)?;
        let mut bundle = FaultPreparedBundleV1 {
            manifest,
            authorities: case
                .committees
                .iter()
                .map(|committee| committee.authority.clone())
                .collect(),
            deltas: prepared
                .iter()
                .map(|leg| leg.prepared.delta.clone())
                .collect(),
            prepared,
            materials,
        };
        certify_and_upload_fault_bundle(case.sponsor, &mut bundle, case.committees)?;
        audit_fault_bundle(case.sponsor, &bundle, case.committees)?;
        winners.push(bundle);
    }
    Ok((winners, frontiers))
}

/// Check the actual public resource keys, including global recipient uniqueness.
/// The competing payment differs in bundle id and shares exactly one spent input.
fn check_resources(payments: &Payments) -> Result<()> {
    ensure!(
        payments.winners.len() == usize::from(WINNERS),
        "incomplete registration batch"
    );
    let mut ids = BTreeSet::new();
    let mut spends = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut recipients = BTreeSet::new();
    for (i, bundle) in payments
        .winners
        .iter()
        .chain([&payments.conflict])
        .enumerate()
    {
        ensure!(
            ids.insert(bundle.manifest.bundle_id)
                && bundle.deltas.len() == payments.frontiers.len(),
            "duplicate or incomplete bundle"
        );
        for (j, delta) in bundle.deltas.iter().enumerate() {
            ensure!(
                delta.account_batch_digest.is_none(),
                "expected a note-only leg"
            );
            let origin = &payments.winners[0].deltas[j];
            let pool = (delta.route, delta.pool_id);
            ensure!(
                pool == (origin.route, origin.pool_id)
                    && delta.anchor_epoch == 1
                    && delta.anchor_root == payments.frontiers[j].root,
                "different preparation anchors"
            );
            for (slot, n) in delta.nullifiers.iter().enumerate() {
                if i == usize::from(WINNERS) && j == 0 && slot == 0 {
                    ensure!(
                        *n == origin.nullifiers[0],
                        "missing intended spend conflict"
                    );
                } else {
                    ensure!(spends.insert((pool, *n)), "unexpected spend overlap");
                }
            }
            for out in &delta.encrypted_outputs {
                ensure!(
                    outputs.insert((pool, out.commitment)) && recipients.insert(out.recipient),
                    "unexpected output or recipient overlap"
                );
            }
        }
    }
    Ok(())
}

/// Submit distinct, single-instruction carriers in one normal Torii batch. The common
/// creation time makes them eligible together. Only certified successful outputs in
/// one identical block on every process establish the property.
fn register_together(
    case: &LiveCase<'_>,
    barriers: &[PrivateSettlementPrepareBarrierV1],
) -> Result<u64> {
    let mut requests = barriers
        .iter()
        .map(|b| {
            case.sponsor
                .client()
                .build_private_settlement_prepare_registration_request_v1(
                    b,
                    u64::try_from(PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1)?,
                )
        })
        .collect::<Result<Vec<_>>>()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let due = u64::try_from(now.as_millis())?
        .checked_add(SumeragiParameters::default().max_clock_drift_ms() * 3 / 4)
        .ok_or_else(|| eyre!("registration clock overflow"))?;
    for request in &mut requests {
        let mut payload = request.transaction.payload().clone();
        payload.creation_time_ms = due;
        request.transaction = case.sponsor.account_client().sign_transaction(payload)?;
    }
    let payloads = requests
        .iter()
        .map(|r| PreparedTransactionPayload::from_transaction(&r.transaction))
        .collect::<Vec<_>>();
    let hashes = case
        .sponsor
        .submit_prepared_transaction_payload_batch(&payloads)?;
    ensure!(
        hashes
            .iter()
            .copied()
            .eq(requests.iter().map(|r| r.transaction.hash())),
        "batch response did not acknowledge all original carriers in order"
    );
    let mut common: Option<CertifiedSettlement> = None;
    for hash in hashes {
        let mut id = [0; Hash::LENGTH];
        id.copy_from_slice(hash.as_ref());
        let evidence = wait_for_identical_settlement_finality(case.network, id)?;
        if let Some(first) = &common {
            ensure!(
                first.block_wire == evidence.block_wire,
                "registrations split across heights {} and {}",
                first.block_header.height(),
                evidence.block_header.height()
            );
        } else {
            common = Some(evidence);
        }
    }
    Ok(common
        .ok_or_else(|| eyre!("no registration evidence"))?
        .block_header
        .height()
        .get())
}

/// The phase endpoint intentionally redacts its refusal reason. Check the typed SDK
/// result, require explicit refusals from all four members and reproduce the committee
/// replay decision on the spent keys of the authenticated winning receipt.
fn check_conflict(
    case: &LiveCase<'_>,
    conflict: &FaultPreparedBundleV1,
    receipt: &PrivateSettlementReceiptV1,
) -> Result<()> {
    use iroha_core::private_settlement::{
        PrivateSettlementStateErrorV1, check_private_settlement_replay_v1,
    };
    let statement = &conflict.materials[0].statement;
    ensure!(
        statement.account_funding.is_none(),
        "expected a note-only conflict"
    );
    let spent = &receipt.legs[0].delta;
    let nullifiers = spent.nullifiers.iter().copied().collect();
    let outputs = spent.output_commitments.iter().copied().collect();
    check_private_settlement_replay_v1(statement, &BTreeSet::new(), &outputs)?;
    ensure!(
        check_private_settlement_replay_v1(statement, &nullifiers, &outputs)
            == Err(PrivateSettlementStateErrorV1::ReplayConflict),
        "missing typed replay conflict"
    );

    let endpoints = &case.committees[0].endpoints;
    let digest = conflict.manifest.legs[0].payload_digest;
    let error = case
        .sponsor
        .client()
        .certify_private_settlement_prepare_v1(
            endpoints,
            &conflict.manifest,
            digest,
            &conflict.authorities[0],
        )
        .expect_err("a spent positive note obtained a second Prepare quorum");
    let quorum = error
        .downcast_ref::<PrivateSettlementPhaseQuorumError>()
        .ok_or_else(|| eyre!("expected typed Prepare quorum refusal, got {error}"))?;
    ensure!(
        quorum.verified_votes() == 0
            && quorum.substituted_roster_indices().is_empty()
            && endpoints.len() == VALIDATORS_PER_LANE,
        "unexpected votes or roster for conflicting payment"
    );
    for (index, endpoint) in endpoints.iter().enumerate() {
        let reply = send_prepare_vote_route_loss_probe(
            case.sponsor.client(),
            case.runtime,
            endpoint,
            &conflict.manifest,
            digest,
        )?;
        ensure!(
            matches!(&reply, RouteLossResponseV1::Refused { status: 400, public_code: Some(code) }
              if code == "private_settlement_phase_rejected"),
            "expected explicit Prepare refusal from voter {index}, got {}",
            reply.describe()
        );
    }
    Ok(())
}

fn check_append(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    receipt: &PrivateSettlementReceiptV1,
    frontiers: &mut [ProofManagedFrontierPartsV1],
    epoch: u64,
    conflict: &FaultPreparedBundleV1,
) -> Result<()> {
    for (i, (leg, frontier)) in receipt.legs.iter().zip(frontiers).enumerate() {
        let d = &leg.delta;
        let key = PrivateSettlementPoolKeyV1 {
            route: d.route,
            pool_id: d.pool_id,
        };
        let next = append_outputs(
            pool_namespace(key.pool_id)?,
            frontier,
            &d.output_commitments,
        )?;
        let (cut, block) = read_cut(case, chain, key)?;
        ensure!(
            cut.height == receipt.finalized_height,
            "pool cut at height {} does not match receipt height {}",
            cut.height,
            receipt.finalized_height
        );
        ensure!(
            next.root != frontier.root && row_matches(cut_pool(&cut.contexts)?, &next, epoch),
            "authenticated pool does not extend the previous frontier at epoch {epoch}"
        );
        let proof = &cut.contexts.contexts[0].pool;
        let world = proof.world.authenticate(&block)?;
        world.verify_table_value(
            "world.private_settlement_receipts",
            &receipt.manifest.bundle_id,
            receipt,
        )?;
        if i == 0 && epoch == 2 {
            let verified = proof.verify(
                chain.network_id,
                native_world_schema_family_v1().as_slice(),
                key,
                &block,
            )?;
            let candidate = &conflict.deltas[0];
            verified.verify_nullifier_absent(candidate.nullifiers[1])?;
            ensure!(
                verified
                    .verify_nullifier_absent(candidate.nullifiers[0])
                    .is_err(),
                "shared spend is still available"
            );
            for output in &candidate.output_commitments {
                verified.verify_output_absent(*output)?;
            }
        }
        *frontier = next;
    }
    Ok(())
}

fn settle(case: &LiveCase<'_>, routes: &[PrivateSettlementRouteV1]) -> Result<()> {
    let started = Instant::now();
    let start = committed_height(case.sponsor)?;
    let mut chain = QualificationChain::new(case.network)?;
    let mut payments = prepare_payments(case, &mut chain, routes)?;
    check_resources(&payments)?;
    let matrix = fault_endpoint_matrix(case.committees);
    let client = case.sponsor.client();
    let barriers = payments
        .winners
        .iter()
        .map(|b| {
            client.prepare_private_settlement_bundle_v1(
                &matrix,
                &b.manifest,
                &b.authorities,
                &b.deltas,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let prepared_at = started.elapsed();
    let registered = register_together(case, &barriers)?;
    let mut last = registered;
    let mut heights = Vec::new();
    // Only the original barriers and their pinned proof digests enter this loop.
    // Each subsequent Commit round starts after the preceding append was verified.
    for (bundle, barrier) in payments.winners.iter().zip(barriers) {
        let commits = client.commit_private_settlement_bundle_v1(&matrix, &barrier)?;
        let receipt = finalize_fault_bundle(
            case.sponsor,
            case.network,
            bundle,
            barrier.clone(),
            commits.clone(),
        )?;
        ensure!(
            receipt.finalized_height > last,
            "expected a new finalization after height {last}"
        );
        ensure!(
            receipt.manifest == barrier.manifest
                && receipt.authority_catalog == barrier.authority_catalog,
            "finalization changed the manifest or committee authorities"
        );
        ensure!(
            receipt
                .legs
                .iter()
                .map(|leg| &leg.delta)
                .eq(&barrier.deltas),
            "finalization changed the prepared deltas or their order"
        );
        ensure!(
            receipt
                .legs
                .iter()
                .map(|leg| &leg.prepare)
                .eq(&barrier.prepare_certificates)
                && receipt.legs.iter().map(|leg| &leg.commit).eq(&commits),
            "finalization changed the Prepare or Commit certificates"
        );
        last = receipt.finalized_height;
        heights.push(last);
        check_append(
            case,
            &mut chain,
            &receipt,
            &mut payments.frontiers,
            u64::try_from(heights.len())? + 1,
            &payments.conflict,
        )?;
        if heights.len() == 1 {
            check_conflict(case, &payments.conflict, &receipt)?;
        }
    }
    ensure!(
        heights.len() == usize::from(WINNERS),
        "some registered bundles did not finalize"
    );
    println!(
        "pool-head validators=4 processes={} bundles={} registration_blocks=1 registered_height={registered} \
        finalization_blocks={} finalized_heights={heights:?} blocks_since_setup={} elapsed_ms={} prepared_ms={} \
        conflict=ReplayConflict verified_votes=0 refusals=4",
        case.network.all_peers().count(),
        WINNERS,
        heights.len(),
        last - start,
        started.elapsed().as_millis(),
        prepared_at.as_millis()
    );
    Ok(())
}

fn run_network<T>(
    build: fn(TopologyShape) -> Result<(NetworkBuilder, T)>,
    name: &'static str,
    scenario: impl FnOnce(&LiveCase<'_>, &[PrivateSettlementRouteV1], T) -> Result<()>,
) -> Result<()> {
    let shape = TopologyShape::new(2);
    shape.validate()?;
    let (builder, context) = build(shape)?;
    let started = sandbox::start_network_blocking_or_skip(builder.with_base_seed(name), name)?;
    let Some((network, runtime)) = sandbox::enforce_network_start_requirement(started, name)?
    else {
        return Err(eyre!("required four-validator network was skipped"));
    };
    let result = (|| {
        ensure!(
            network.validators().len() == 4 && network.all_peers().count() == shape.process_count(),
            "missing Global or participant validators"
        );
        let sponsor = network.client();
        prepare_participant_assets(&network, shape)?;
        let routes = routes_from_network(&network, shape)?;
        let committees = committees_from_network(&network, shape, &routes)?;
        let case = LiveCase {
            network: &network,
            runtime: &runtime,
            sponsor: &sponsor,
            committees: &committees,
        };
        scenario(&case, &routes, context)
    })();
    runtime.block_on(network.shutdown());
    result
}

#[test]
#[ignore = "starts four Global validators and two four-member committees, proves ten native legs"]
fn disjoint_spends_share_one_registration_block() -> Result<()> {
    run_pool_case("disjoint_spends_share_one_registration_block", settle)
}

fn run_pool_case(
    name: &'static str,
    scenario: fn(&LiveCase<'_>, &[PrivateSettlementRouteV1]) -> Result<()>,
) -> Result<()> {
    run_pool_case_with(
        |shape| Ok((localnet_builder(shape), ())),
        name,
        move |case, routes, ()| scenario(case, routes),
    )
}

// Carry the listener from configuration to the case without a global socket,
// a second bind or a generated port shared across parallel tests.
fn run_pool_case_with<T: 'static>(
    build: fn(TopologyShape) -> Result<(NetworkBuilder, T)>,
    name: &'static str,
    scenario: impl FnOnce(&LiveCase<'_>, &[PrivateSettlementRouteV1], T) -> Result<()> + Send + 'static,
) -> Result<()> {
    let handle = thread::Builder::new()
        .name("pool-head".to_owned())
        .stack_size(TEST_STACK_BYTES)
        .spawn(move || run_network(build, name, scenario))?;
    match handle.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[test]
fn funded_paths_share_only_the_competing_positive_note() -> Result<()> {
    let network =
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(hash(0xF8)));
    let governed = governed_legs(&measurement_routes_v1(2)?, 301, 401)?;
    let intents = (0..=WINNERS)
        .map(|i| Ok(proof_manifest(network, 302, 400 - u64::from(i), &governed)?.proof_intent()))
        .collect::<Result<Vec<_>>>()?;
    for (ordinal, leg) in governed.into_iter().enumerate() {
        let pool = FundedPool::new(network, ordinal, leg)?;
        ActivatePrivateSettlementPoolV1::from_restricted(
            &pool.leg.governance,
            pool.commitments.clone(),
        )?;
        let root = build_proof_managed_frontier_v1(
            pool_namespace(pool.key().pool_id)?,
            &pool.commitments,
        )?
        .root;
        let mut seen = BTreeSet::new();
        let mut first = None;
        for (payment, intent) in (0..=WINNERS).zip(&intents) {
            let leg = pool.authorize(intent, ordinal, payment, root)?;
            let inspection = inspect_atomic_private_settlement_authorized_leg_v1(
                intent,
                u8::try_from(ordinal)?,
                &leg,
            )?;
            let [positive, dummy] = inspection.nullifiers;
            if ordinal == 0 && payment == WINNERS {
                assert_eq!(Some(positive), first);
            } else {
                assert!(seen.insert(positive));
            }
            assert!(seen.insert(dummy));
            first.get_or_insert(positive);
        }
    }
    Ok(())
}
