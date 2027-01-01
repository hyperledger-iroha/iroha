//! Same-block registration and ordered append with genuine, independently funded spends.
//! This case has four Global validators and two four-voter participant committees.

#[path = "atomic_private_settlement_registered_restart.rs"]
mod registered_restart;
#[cfg(unix)]
#[path = "atomic_private_settlement_sustained.rs"]
mod sustained;

use super::*;
use iroha::client::{PreparedTransactionPayload, PrivateSettlementPhaseQuorumError};
use iroha_data_model::{
    nexus::{
        PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1, PrivateSettlementNullifierKeyV1,
        PrivateSettlementOutputKeyV1,
    },
    sumeragi_finality::{
        WorldStateElementKindV1, WorldStateSnapshotEntryV1, world_state_value_hash_v1,
    },
};

const WINNERS: u8 = 4;
const POOLS: usize = 2;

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
        let note = if ordinal == 0 && payment == WINNERS {
            0
        } else {
            payment
        };
        self.authorize_note(intent, ordinal, note, &self.data, None, expected_root)
    }

    /// Spend one activation note on the business terms of `data`.
    fn authorize_note(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: usize,
        note: u8,
        data: &PrivateSettlementLegPrivateData,
        addresses: Option<&[wallet_input::NoteAddress; 3]>,
        expected_root: PrivacyRootV1,
    ) -> Result<AtomicPrivateSettlementAuthorizedWalletLegV1> {
        let governance = &self.leg.governance;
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
            data,
            (opening, secret),
            addresses,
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
    // Common batch origin precedes the first authenticated read, including proving,
    // audit and the competing bundle. Pool activation is setup.
    started: Instant,
    winners: Vec<FaultPreparedBundleV1>,
    conflict: FaultPreparedBundleV1,
    frontiers: Vec<ProofManagedFrontierPartsV1>,
}

fn prepare_payments(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    routes: &[PrivateSettlementRouteV1],
) -> Result<Payments> {
    let (started, mut winners, frontiers) =
        prepare_funded_bundles(case, chain, routes, 0..=WINNERS, None)?;
    let conflict = winners.pop().ok_or_else(|| eyre!("no competing payment"))?;
    Ok(Payments {
        started,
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
) -> Result<(
    Instant,
    Vec<FaultPreparedBundleV1>,
    Vec<ProofManagedFrontierPartsV1>,
)> {
    prepare_funded_bundles_with(
        case,
        chain,
        routes,
        payments,
        lifetime_after_activation,
        |bundle| certify_and_upload_fault_bundle(case.sponsor, bundle, case.committees),
    )
}

/// [`prepare_funded_bundles`] with another way to certify and upload each proved bundle.
fn prepare_funded_bundles_with(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    routes: &[PrivateSettlementRouteV1],
    payments: impl IntoIterator<Item = u8>,
    lifetime_after_activation: Option<NonZeroU64>,
    mut certify_and_upload: impl FnMut(&mut FaultPreparedBundleV1) -> Result<()>,
) -> Result<(
    Instant,
    Vec<FaultPreparedBundleV1>,
    Vec<ProofManagedFrontierPartsV1>,
)> {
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
    let started = Instant::now();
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
        certify_and_upload(&mut bundle)?;
        audit_fault_bundle(case.sponsor, &bundle, case.committees)?;
        // Check the original proof bytes and approval on every voter, including
        // those preparing the deliberately conflicting payment.
        verify_committee_proof_views(
            case.network,
            case.sponsor,
            &bundle.manifest,
            &bundle.prepared,
            case.committees,
        )?;
        winners.push(bundle);
    }
    Ok((started, winners, frontiers))
}

/// Check the actual public resource keys, including global recipient uniqueness.
/// The competing payment differs in bundle id and shares exactly one spent input.
fn check_resources(payments: &Payments) -> Result<()> {
    ensure!(
        payments.winners.len() == usize::from(WINNERS) && payments.frontiers.len() == POOLS,
        "incomplete registration batch"
    );
    let mut ids = BTreeSet::new();
    let mut spends = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    let mut recipients = BTreeSet::new();
    let mut proofs = BTreeSet::new();
    let mut proof_bytes = 0;
    for (i, bundle) in payments
        .winners
        .iter()
        .chain([&payments.conflict])
        .enumerate()
    {
        ensure!(
            ids.insert(bundle.manifest.bundle_id)
                && bundle.deltas.len() == payments.frontiers.len()
                && bundle.prepared.len() == POOLS,
            "duplicate or incomplete bundle"
        );
        for (j, delta) in bundle.deltas.iter().enumerate() {
            let prepared = &bundle.prepared[j].prepared;
            ensure!(
                delta.account_batch_digest.is_none()
                    && delta.nullifiers.len() == 2
                    && delta.output_commitments.len() == 3
                    && delta.encrypted_outputs.len() == 3
                    && delta == &prepared.delta
                    && !prepared.proof.is_empty()
                    && proofs.insert(delta.proof_digest),
                "incomplete or repeated note proof"
            );
            proof_bytes += prepared.proof.len();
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
    println!(
        "pool-head-proofs native={} proof_bytes={proof_bytes} anchor_epoch=1",
        proofs.len()
    );
    Ok(())
}

/// Torii acknowledges admission separately for each transaction. Deliver the
/// same four signed carriers directly to every possible Global proposer so
/// their joint eligibility does not depend on the next gossip tick.
fn register_together(
    case: &LiveCase<'_>,
    barriers: &[PrivateSettlementPrepareBarrierV1],
) -> Result<BlockHeader> {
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
    // Finish the endpoint capability probes before starting the common clock.
    let validators = case.network.validators();
    for peer in validators {
        peer.client().refresh_capabilities()?;
    }
    let dispatched = Instant::now();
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
    let hashes = requests
        .iter()
        .map(|r| r.transaction.hash())
        .collect::<Vec<_>>();
    ensure!(
        hashes.len() == usize::from(WINNERS)
            && hashes.iter().collect::<BTreeSet<_>>().len() == hashes.len(),
        "expected four distinct signed carriers"
    );
    let replies = collect_bounded_observations(validators.to_vec(), TEST_STACK_BYTES, |peer| {
        peer.client()
            .submit_prepared_transaction_payload_batch(&payloads)
    });
    ensure!(
        replies.len() == VALIDATORS_PER_LANE,
        "incomplete Global dispatch"
    );
    for (i, reply) in replies.into_iter().enumerate() {
        ensure!(
            reply.wrap_err_with(|| format!("registration admission on Global validator {i}"))?
                == hashes,
            "Global validator {i} did not acknowledge all original carriers in order"
        );
    }
    println!(
        "pool-head-admission validators={} distinct={} elapsed_ms={}",
        validators.len(),
        hashes.len(),
        dispatched.elapsed().as_millis()
    );
    let mut common: Option<CertifiedSettlement> = None;
    for hash in hashes {
        let mut id = [0; Hash::LENGTH];
        id.copy_from_slice(hash.as_ref());
        let evidence = wait_for_identical_settlement_finality(case.network, id)?;
        if let Some(first) = &common {
            ensure!(
                first.block_wire == evidence.block_wire
                    && first.context_id == evidence.context_id
                    && first.executed_wire == evidence.executed_wire,
                "registration mismatch heights={}+{} wire={} context={} execution={}",
                first.block_header.height(),
                evidence.block_header.height(),
                first.block_wire == evidence.block_wire,
                first.context_id == evidence.context_id,
                first.executed_wire == evidence.executed_wire
            );
        } else {
            common = Some(evidence);
        }
    }
    Ok(common
        .ok_or_else(|| eyre!("no registration evidence"))?
        .block_header)
}

/// Reproduce the committee replay decision on the authenticated winning receipt.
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

    require_prepare_refusals(case, conflict, receipt.finalized_height)
}

/// The phase endpoint redacts its refusal reason. Check the signed view at
/// each voter before counting a refusal, both under live locks and after spend.
fn require_prepare_refusals(
    case: &LiveCase<'_>,
    conflict: &FaultPreparedBundleV1,
    height: u64,
) -> Result<()> {
    probe_prepare_refusals(case, conflict, height..=height)?;
    ensure!(
        committed_height(case.sponsor)? == height,
        "tip moved during refusal checks"
    );
    Ok(())
}

/// Refusals at every voter while its own signed height lies in `heights`. A busy
/// chain moves between the four reads, an idle one is pinned by the caller.
fn probe_prepare_refusals(
    case: &LiveCase<'_>,
    conflict: &FaultPreparedBundleV1,
    heights: std::ops::RangeInclusive<u64>,
) -> Result<()> {
    let endpoints = &case.committees[0].endpoints;
    let digest = conflict.manifest.legs[0].payload_digest;
    let governed = &conflict.prepared[0].governed;
    let signer = BorrowedKeyPairIdentityRequestSignerV1::new(&governed.auditor_signing);
    let request = PrivateSettlementAuditorCapsuleRequestV1 {
        audit_policy: governed.policy.clone(),
    };
    for (index, endpoint) in endpoints.iter().enumerate() {
        let view = case
            .sponsor
            .client()
            .private_settlement_auditor_capsule_from_v1(endpoint, digest, &request, &signer)?;
        ensure!(
            responder_is_endpoint(&view, &conflict.authorities[0], index)
                && view.committee_authority == conflict.authorities[0]
                && view.manifest == conflict.manifest
                && view.statement == conflict.materials[0].statement
                && view.delta == conflict.deltas[0]
                && view.lifecycle == PrivateSettlementLifecycleDtoV1::Audited
                && heights.contains(&view.authoritative_height)
                && view.authoritative_height <= conflict.manifest.expiry_height,
            "conflicting leg missing or ineligible at voter {index}"
        );
    }
    let error = case
        .sponsor
        .client()
        .certify_private_settlement_prepare_v1(
            endpoints,
            &conflict.manifest,
            digest,
            &conflict.authorities[0],
        )
        .err()
        .ok_or_else(|| eyre!("a conflicting positive note obtained a second Prepare quorum"))?;
    let quorum = error
        .downcast_ref::<PrivateSettlementPhaseQuorumError>()
        .ok_or_else(|| eyre!("expected typed Prepare quorum refusal"))?;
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
    println!(
        "pool-head-refusal height={} audited={} verified_votes=0 refusals={}",
        heights.start(),
        endpoints.len(),
        endpoints.len()
    );
    Ok(())
}

/// The complete native World was authenticated before examining its rows. Compare
/// the exact resource keys, so matching counts cannot hide a substituted spend.
fn check_effects(
    entries: &[WorldStateSnapshotEntryV1],
    receipts: &[PrivateSettlementReceiptV1],
    previous: Option<&BTreeMap<Hash, Hash>>,
) -> Result<BTreeMap<Hash, Hash>> {
    let remaining = usize::from(WINNERS)
        .checked_sub(receipts.len())
        .ok_or_else(|| eyre!("unexpected extra settlement"))?;
    check_settled_effects(entries, remaining, receipts, previous)
}

/// Exactly the resources of `receipts` are spent and created, and `remaining`
/// registered bundles still hold their locks.
fn check_settled_effects(
    entries: &[WorldStateSnapshotEntryV1],
    remaining: usize,
    receipts: &[PrivateSettlementReceiptV1],
    previous: Option<&BTreeMap<Hash, Hash>>,
) -> Result<BTreeMap<Hash, Hash>> {
    // One bundle row plus two nullifiers, three outputs and three recipients per leg.
    let locks = remaining * (1 + 8 * POOLS);
    let mut nullifiers = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    for receipt in receipts {
        ensure!(receipt.legs.len() == POOLS, "wrong number of settled pools");
        for leg in &receipt.legs {
            let delta = &leg.delta;
            let pool = PrivateSettlementPoolKeyV1 {
                route: delta.route,
                pool_id: delta.pool_id,
            };
            for &nullifier in &delta.nullifiers {
                nullifiers.insert(world_state_value_hash_v1(
                    &PrivateSettlementNullifierKeyV1 { pool, nullifier },
                )?);
            }
            for &commitment in &delta.output_commitments {
                outputs.insert(world_state_value_hash_v1(&PrivateSettlementOutputKeyV1 {
                    pool,
                    commitment,
                })?);
            }
        }
    }
    ensure!(
        nullifiers.len() == receipts.len() * POOLS * 2
            && outputs.len() == receipts.len() * POOLS * 3,
        "repeated settlement resource"
    );
    let mut staged = BTreeMap::new();
    let mut finalized = 0;
    for entry in entries {
        match entry.field_id.as_str() {
            "world.private_settlement_staged_locks" => {
                let key = entry.key_hash.ok_or_else(|| eyre!("missing lock key"))?;
                ensure!(
                    staged.insert(key, entry.value_hash).is_none()
                        && previous.is_none_or(|old| old.get(&key) == Some(&entry.value_hash)),
                    "duplicate, new or changed lock during settlement"
                );
            }
            "world.private_settlement_receipts" => finalized += 1,
            "world.private_settlement_nullifiers" => ensure!(
                entry.key_hash.is_some_and(|key| nullifiers.remove(&key)),
                "unexpected spent marker"
            ),
            "world.private_settlement_outputs" => ensure!(
                entry.key_hash.is_some_and(|key| outputs.remove(&key)),
                "unexpected output"
            ),
            "world.private_settlement_aborts" => return Err(eyre!("unexpected abort")),
            _ => continue,
        }
        ensure!(
            entry.kind == WorldStateElementKindV1::Table && entry.key_hash.is_some(),
            "malformed settlement table entry"
        );
    }
    ensure!(
        staged.len() == locks
            && finalized == receipts.len()
            && nullifiers.is_empty()
            && outputs.is_empty(),
        "wrong replicated locks, receipts or settled resources"
    );
    Ok(staged)
}

/// Read both pools directly from every process at the same pinned Global block.
/// Reconstruct from the original activation and the ordered receipt prefix, never
/// from a replica's reported head. Registration itself must leave both heads intact.
fn check_replicas(
    case: &LiveCase<'_>,
    chain: &mut QualificationChain,
    payments: &Payments,
    registration: &BlockHeader,
    receipts: &[PrivateSettlementReceiptV1],
    previous: Option<&BTreeMap<Hash, Hash>>,
) -> Result<BTreeMap<Hash, Hash>> {
    let height = receipts
        .last()
        .map_or_else(|| registration.height().get(), |r| r.finalized_height);
    let block = chain.block_at(case.sponsor.client(), height)?;
    if receipts.is_empty() {
        ensure!(
            block.header() == *registration,
            "cut differs from registration block"
        );
    }
    let remaining = usize::from(WINNERS)
        .checked_sub(receipts.len())
        .ok_or_else(|| eyre!("unexpected extra settlement"))?;
    check_replica_cut(
        case,
        &block,
        &payments.frontiers,
        &payments.conflict,
        remaining,
        receipts,
        previous,
    )
}

/// Every process serves this exact cut, holds the frontiers reconstructed from
/// `activation` and the ordered receipts, and refuses the conflict's spent note.
fn check_replica_cut(
    case: &LiveCase<'_>,
    block: &VerifiedSumeragiBlock,
    activation: &[ProofManagedFrontierPartsV1],
    conflict: &FaultPreparedBundleV1,
    remaining: usize,
    receipts: &[PrivateSettlementReceiptV1],
    previous: Option<&BTreeMap<Hash, Hash>>,
) -> Result<BTreeMap<Hash, Hash>> {
    let deadline = Instant::now() + FINALITY_TIMEOUT;
    let network = case.network.network_id();
    let height = block.height();
    let request = PrivateSettlementContextRequestV1 {
        pools: conflict
            .deltas
            .iter()
            .map(|delta| PrivateSettlementPoolKeyV1 {
                route: delta.route,
                pool_id: delta.pool_id,
            })
            .collect(),
    };
    let mut expected = activation.to_vec();
    let epoch = u64::try_from(receipts.len())? + 1;
    for receipt in receipts {
        ensure!(receipt.legs.len() == expected.len(), "incomplete receipt");
        for (leg, frontier) in receipt.legs.iter().zip(&mut expected) {
            let next = append_outputs(
                pool_namespace(leg.delta.pool_id)?,
                frontier,
                &leg.delta.output_commitments,
            )?;
            ensure!(
                next.root != frontier.root,
                "settlement left the root unchanged"
            );
            *frontier = next;
        }
    }
    let schema = native_world_schema_family_v1();
    let mut endpoints = BTreeSet::new();
    let mut locks = None;
    for (index, peer) in case.network.all_peers().enumerate() {
        let client = peer.client();
        ensure!(
            endpoints.insert(peer.api_address())
                && client.account_client().endpoint() == &Url::parse(&peer.torii_url())?
                && committed_height(&client)? == height,
            "replica {index} is not at the requested endpoint and height"
        );
        let reader = client.client().with_request_deadline(deadline);
        let contexts = case
            .runtime
            .block_on(reader.get_private_settlement_context_async(
                NonZeroU64::new(height).ok_or_else(|| eyre!("invalid height"))?,
                request.clone(),
            ))
            .wrap_err_with(|| format!("replica {index} context at height {height}"))?;
        contexts.verify(network, schema.as_slice(), &request, block)?;
        let staged = check_settled_effects(
            &contexts.contexts[0].pool.world.entries,
            remaining,
            receipts,
            previous,
        )?;
        if let Some(first) = &locks {
            ensure!(
                first == &staged,
                "replicated locks differ at replica {index}"
            );
        } else {
            locks = Some(staged);
        }
        for (i, context) in contexts.contexts.iter().enumerate() {
            let verified =
                context
                    .pool
                    .verify(network, schema.as_slice(), request.pools[i], block)?;
            ensure!(
                row_matches(verified.pool(), &expected[i], epoch),
                "replica {index} pool {i} frontier differs at epoch {epoch}"
            );
            for receipt in receipts {
                ensure!(
                    verified.verify_receipt(receipt)? == &receipt.legs[i].delta,
                    "replica {index} receipt order differs"
                );
            }
            let candidate = &conflict.deltas[i];
            for (slot, &nullifier) in candidate.nullifiers.iter().enumerate() {
                if i == 0 && slot == 0 && !receipts.is_empty() {
                    // check_effects proved positive inclusion of this exact marker.
                    ensure!(
                        verified.verify_nullifier_absent(nullifier).is_err(),
                        "shared spend is still available"
                    );
                } else {
                    verified.verify_nullifier_absent(nullifier)?;
                }
            }
            for &output in &candidate.output_commitments {
                verified.verify_output_absent(output)?;
            }
        }
        ensure!(
            committed_height(&client)? == height,
            "replica {index} tip moved during read"
        );
    }
    ensure!(
        endpoints.len() == TopologyShape::new(POOLS).process_count()
            && committed_height(case.sponsor)? == height,
        "incomplete replica cut"
    );
    let locks = locks.ok_or_else(|| eyre!("no replica cut"))?;
    println!(
        "pool-head-cut height={height} replicas={} pools={POOLS} epoch={epoch} tree_sizes={:?} locks={} receipts={}",
        endpoints.len(),
        expected.iter().map(|p| p.tree_size).collect::<Vec<_>>(),
        locks.len(),
        receipts.len()
    );
    Ok(locks)
}

/// Cumulative monotonic offsets. Each bundle settles once in each shared pool.
/// Public receipt agreement precedes authentication of the complete replica cut.
struct BatchTiming {
    prepared: Duration,
    registered: Duration,
    completions: Vec<(u64, Duration, Duration)>,
}

impl BatchTiming {
    fn verify(&self, registration: u64) -> Result<()> {
        ensure!(
            !self.prepared.is_zero()
                && self.prepared < self.registered
                && self.completions.len() == usize::from(WINNERS),
            "missing or invalid batch milestone"
        );
        let mut previous = (registration, self.registered);
        for &(height, agreed, verified) in &self.completions {
            ensure!(
                height > previous.0 && previous.1 < agreed && agreed < verified,
                "out-of-order batch completion"
            );
            previous = (height, verified);
        }
        Ok(())
    }
}

fn settle(case: &LiveCase<'_>, routes: &[PrivateSettlementRouteV1]) -> Result<BatchTiming> {
    let started = Instant::now();
    let start = committed_height(case.sponsor)?;
    let mut chain = QualificationChain::new(case.network)?;
    let payments = prepare_payments(case, &mut chain, routes)?;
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
    let prepared = payments.started.elapsed();
    let registration = register_together(case, &barriers)?;
    let registered = registration.height().get();
    let mut last = registered;
    let mut receipts = Vec::new();
    let mut locks = check_replicas(case, &mut chain, &payments, &registration, &receipts, None)?;
    let mut timing = BatchTiming {
        prepared,
        registered: payments.started.elapsed(),
        completions: Vec::with_capacity(usize::from(WINNERS)),
    };
    require_prepare_refusals(case, &payments.conflict, registered)?;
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
        let agreed = payments.started.elapsed();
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
        receipts.push(receipt);
        locks = check_replicas(
            case,
            &mut chain,
            &payments,
            &registration,
            &receipts,
            Some(&locks),
        )?;
        timing
            .completions
            .push((last, agreed, payments.started.elapsed()));
        if receipts.len() == 1 {
            check_conflict(case, &payments.conflict, &receipts[0])?;
        }
    }
    let heights = receipts
        .iter()
        .map(|r| r.finalized_height)
        .collect::<Vec<_>>();
    ensure!(
        heights.len() == usize::from(WINNERS),
        "some registered bundles did not finalize"
    );
    timing.verify(registered)?;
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
    Ok(timing)
}

fn run_network<T, R>(
    build: impl FnOnce(TopologyShape) -> Result<(NetworkBuilder, T)>,
    name: &'static str,
    scenario: impl FnOnce(&LiveCase<'_>, &[PrivateSettlementRouteV1], T) -> Result<R>,
) -> Result<R> {
    let shape = TopologyShape::new(POOLS);
    shape.validate()?;
    let (builder, context) = build(shape)?;
    let builder = builder.with_base_seed(format!(
        "{name}-{}",
        hex::encode(rand::random::<[u8; 16]>())
    ));
    let started = sandbox::start_network_blocking_or_skip(builder, name)?;
    let Some((network, runtime)) = sandbox::enforce_network_start_requirement(started, name)?
    else {
        return Err(eyre!("required four-validator network was skipped"));
    };
    let result = (|| {
        let mut processes = BTreeSet::new();
        for peer in network.all_peers() {
            let pid = runtime
                .block_on(peer.process_id())
                .ok_or_else(|| eyre!("missing validator process"))?;
            ensure!(
                pid != std::process::id() && processes.insert(pid),
                "duplicate validator process"
            );
        }
        ensure!(
            network.validators().len() == 4
                && network.all_peers().count() == shape.process_count()
                && processes.len() == shape.process_count(),
            "missing Global or participant validators"
        );
        let genesis: Hash = network.genesis().0.hash().into();
        println!(
            "pool-head-start processes={} genesis={}",
            processes.len(),
            hash_hex(&genesis)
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
    for peer in network.all_peers() {
        ensure!(
            runtime.block_on(peer.process_id()).is_none(),
            "validator still running"
        );
    }
    result
}

fn run_case(name: &'static str, cadence: Duration) -> Result<()> {
    let timing = run_pool_case_with(
        move |shape| {
            let builder =
                localnet_builder_with_cadence(shape, cadence).with_config_layer(|layer| {
                    layer.write(
                ["logger", "filter"],
                "iroha_torii::queue_plan_admission=debug,iroha_core::sumeragi::driver::audit=debug",
            );
                });
            ensure!(builder.configured_block_cadence() == Some(cadence));
            Ok((builder, ()))
        },
        name,
        |case, routes, ()| settle(case, routes),
    )?;
    if cadence == REAL_PROCESS_BENCHMARK_BLOCK_CADENCE {
        // A failed run, including failed shutdown, cannot emit a sample.
        for (index, (height, agreed, verified)) in timing.completions.iter().enumerate() {
            println!(
                "pool-head-timing cadence_ms={} pools={POOLS} completed={} height={height} prepared_ns={} registered_ns={} receipt_ns={} verified_ns={}",
                cadence.as_millis(),
                index + 1,
                timing.prepared.as_nanos(),
                timing.registered.as_nanos(),
                agreed.as_nanos(),
                verified.as_nanos(),
            );
        }
    }
    Ok(())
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
fn run_pool_case_with<T: 'static, R: Send + 'static>(
    build: impl FnOnce(TopologyShape) -> Result<(NetworkBuilder, T)> + Send + 'static,
    name: &'static str,
    scenario: impl FnOnce(&LiveCase<'_>, &[PrivateSettlementRouteV1], T) -> Result<R> + Send + 'static,
) -> Result<R> {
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
#[ignore = "starts four Global validators and two four-member committees, proves ten native legs"]
fn disjoint_spends_share_one_registration_block() -> Result<()> {
    run_case(
        "disjoint_spends_share_one_registration_block",
        REAL_PROCESS_BLOCK_CADENCE,
    )
}

#[test]
#[ignore = "exploratory: four same-pool completions at the signed one-second cadence"]
fn same_block_pool_completion_times() -> Result<()> {
    run_case(
        "same_block_pool_completion_times",
        REAL_PROCESS_BENCHMARK_BLOCK_CADENCE,
    )
}

#[test]
fn batch_clock_requires_four_ordered_authenticated_completions() {
    let ns = Duration::from_nanos;
    let valid = || BatchTiming {
        prepared: ns(1),
        registered: ns(2),
        completions: (0..4)
            .map(|i| (7 + i, ns(3 + 2 * i), ns(4 + 2 * i)))
            .collect(),
    };
    valid().verify(6).unwrap();
    for broken in [
        BatchTiming {
            prepared: Duration::ZERO,
            ..valid()
        },
        BatchTiming {
            registered: ns(1),
            ..valid()
        },
    ] {
        assert!(broken.verify(6).is_err());
    }
    for bad in [
        (7, ns(5), ns(6)),
        (8, ns(4), ns(6)),
        (8, ns(5), ns(5)),
        (8, ns(6), ns(5)),
    ] {
        let mut changed = valid();
        changed.completions[1] = bad;
        assert!(changed.verify(6).is_err());
    }
    let mut incomplete = valid();
    incomplete.completions.pop();
    assert!(incomplete.verify(6).is_err());
    let mut extra = valid();
    extra.completions.push((11, ns(11), ns(12)));
    assert!(extra.verify(6).is_err());
}

#[test]
fn registration_rejects_missing_excess_and_premature_effects() -> Result<()> {
    let mut entries = (1..=68)
        .map(|i| WorldStateSnapshotEntryV1 {
            field_id: "world.private_settlement_staged_locks".into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(hash(i)),
            value_hash: hash(0xF0),
        })
        .collect::<Vec<_>>();
    let registered = check_effects(&entries, &[], None)?;
    assert_eq!(registered.len(), 68);
    assert!(check_effects(&entries[..67], &[], None).is_err());
    let mut changed = entries.clone();
    changed[1].value_hash = hash(0xF1);
    assert!(check_effects(&changed, &[], Some(&registered)).is_err());
    changed[1] = changed[0].clone();
    assert!(check_effects(&changed, &[], None).is_err());
    let mut extra = entries[0].clone();
    extra.key_hash = Some(hash(69));
    entries.push(extra);
    for field in [
        "world.private_settlement_staged_locks",
        "world.private_settlement_nullifiers",
        "world.private_settlement_outputs",
        "world.private_settlement_receipts",
        "world.private_settlement_aborts",
    ] {
        entries[68].field_id = field.into();
        assert!(
            check_effects(&entries, &[], None).is_err(),
            "accepted {field}"
        );
    }
    Ok(())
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
