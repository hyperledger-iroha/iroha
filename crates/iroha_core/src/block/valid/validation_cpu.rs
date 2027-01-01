//! Isolated CPU measurement of the original proposal decoder and production static validation.
//!
//! Each round decodes a fresh block and measures one of three modes on it: `baseline` replays the
//! replaced serial stages (clone-and-hash context alignment, serial metadata preparation and
//! the original serial Ed25519 group verifier), `cold` runs the current stages without local
//! signature evidence and `warm` runs them with evidence recorded at admission.
use super::super::StaticValidationData;
use super::{ValidBlock, setup_world_with_account};
use crate::state::{State, StateReadOnly};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    block::{
        BlockExecutionContextBundle, BlockHeader, BlockSignatures, ExternalExecutionContext,
        PreparedSignedBlockSignaturesDecode, builder::BlockBuilder,
    },
    prelude::{AccountId, AssetDefinitionId, AssetId, NetworkId, Transfer},
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_primitives::numeric::Quantity;
use iroha_version::codec::EncodeVersioned;
use std::sync::Arc;
use std::{
    num::{NonZeroU32, NonZeroU64},
    time::{Duration, Instant},
};
const INPUTS: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Baseline,
    Cold,
    Warm,
}

impl Mode {
    const ALL: [Self; 3] = [Self::Baseline, Self::Cold, Self::Warm];

    fn label(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Cold => "cold",
            Self::Warm => "warm",
        }
    }
}

#[allow(
    unsafe_code,
    reason = "POSIX clocks are sampled only by this ignored benchmark"
)]
fn clock_ns(id: libc::clockid_t) -> u128 {
    let mut stamp = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: stamp is live and writable for this synchronous call.
    assert_eq!(unsafe { libc::clock_gettime(id, &mut stamp) }, 0);
    u128::try_from(stamp.tv_sec).unwrap() * 1_000_000_000 + u128::try_from(stamp.tv_nsec).unwrap()
}

#[allow(
    unsafe_code,
    reason = "POSIX load average is measured only by this ignored benchmark"
)]
fn host_load() -> f64 {
    let mut load = 0.;
    // SAFETY: one writable double is provided for one returned sample.
    assert_eq!(unsafe { libc::getloadavg(&mut load, 1) }, 1);
    load
}

fn sample<T>(
    round: usize,
    shape: &str,
    mode: Mode,
    phase: &str,
    operation: impl FnOnce() -> T,
) -> T {
    let wall = Instant::now();
    let process = clock_ns(libc::CLOCK_PROCESS_CPUTIME_ID);
    let thread = clock_ns(libc::CLOCK_THREAD_CPUTIME_ID);
    let output = operation();
    let thread = clock_ns(libc::CLOCK_THREAD_CPUTIME_ID) - thread;
    let process = clock_ns(libc::CLOCK_PROCESS_CPUTIME_ID) - process;
    let wall = wall.elapsed().as_nanos();
    println!(
        "validation-cpu,{round},{shape},{},{phase},{:.2},{process},{thread},{wall}",
        mode.label(),
        host_load()
    );
    output
}

fn original_proposal(state: &Arc<State>, network: NetworkId, shared: bool) -> Vec<u8> {
    let keypairs = (0..=255u8)
        .map(|index| {
            let mut seed = vec![0xa5; 32];
            seed[0] = index;
            KeyPair::try_from_seed(seed, Algorithm::Ed25519).unwrap()
        })
        .collect::<Vec<_>>();
    let asset = |byte| {
        AssetDefinitionId::from_uuid_bytes([0, 0, 0, 0, 0, 0, 64, 0, 128, 0, 0, 0, 0, 0, 0, byte])
            .unwrap()
    };
    let principal = asset(1);
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            asset(2),
            Quantity::one(),
        )],
        None,
    );
    let header = BlockHeader::new(NonZeroU64::new(2).unwrap(), None, None, 1_001, 0);
    let mut builder = BlockBuilder::new(header);
    let mut contexts = Vec::with_capacity(INPUTS);
    let parameters = state.transaction_admission_parameters();
    let policy = parameters.require_crypto_policy().unwrap();
    for index in 0..INPUTS {
        let payer_index = index % 128;
        let signer = &keypairs[payer_index];
        let from = AccountId::new(signer.public_key().clone());
        let recipient_index = if shared { 128 } else { 128 + payer_index };
        let to = AccountId::new(keypairs[recipient_index].public_key().clone());
        let mut tx =
            TransactionBuilder::new(network, from.clone(), fee.clone()).with_instructions([
                Transfer::asset_quantity(AssetId::of(principal.clone(), from), 1u32, to),
            ]);
        tx.set_creation_time(Duration::from_secs(1));
        tx.set_ttl(Duration::from_secs(3600));
        tx.set_nonce(NonZeroU32::new(u32::try_from(index + 1).unwrap()).unwrap());
        let signed = tx.sign(signer.private_key());
        let decoded = crate::tx::DecodedVersionedSignedTransaction::decode_versioned(
            &signed.encode_versioned(),
        )
        .unwrap();
        assert!(
            decoded
                .single_ed25519_batch_parts(
                    &network,
                    parameters.sumeragi().max_clock_drift(),
                    parameters.transaction(),
                    policy,
                    &crate::tx::AdmissionTime::fixed_for_test(signed.creation_time()),
                )
                .is_some()
        );
        assert!(decoded.record_verified_ed25519(state, policy).is_some());
        contexts.push(ExternalExecutionContext::new(
            signed.hash_as_entrypoint(),
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
        ));
        builder.push_transaction(signed);
    }
    builder.set_execution_context(Some(BlockExecutionContextBundle::new(contexts)));
    let mut wire = Vec::new();
    builder
        .build(BlockSignatures::default())
        .write_resultless_proposal_wire(&mut wire)
        .unwrap();
    wire
}

#[allow(
    clippy::too_many_lines,
    reason = "one ignored benchmark keeps each measured phase in input order"
)]
fn measure_snapshot(
    state: &State,
    authority: &AccountId,
    original: &[u8],
    round: usize,
    shape: &str,
    mode: Mode,
) {
    let backing = AllocationBudget::new(256 << 20);
    let mut source = ChargedBuffer::new(original.len(), &backing).unwrap();
    source.append(original).unwrap();
    let block = sample(round, shape, mode, "prepared_decode", || {
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&backing).unwrap();
        let span = norito::core::SequenceSpan {
            start: 0,
            end: original.len(),
        };
        decoder
            .decode(
                &source,
                span,
                norito::canonical_decode_limits(original.len()),
            )
            .unwrap()
    });
    let view = state.query_view();
    let params = view.world().transaction_admission_parameters();
    let policy = params.require_crypto_policy().unwrap();
    let mut pipeline = view.pipeline().clone();
    pipeline.workers = 8;
    let parallelism = crate::state::PipelineParallelism::new(&pipeline);
    let mut snapshot = StaticValidationData {
        expected_block_height: 2,
        max_clock_drift: params.sumeragi().max_clock_drift(),
        tx_params: params.transaction(),
        crypto_policy: Some(policy),
        pipeline_parallelism: parallelism,
        pipeline_cfg: pipeline,
        aggregate_lane: LaneId::SINGLE,
        inputs_checked: ValidBlock::inputs_checked_for_test(&block),
    };
    let workers = snapshot.pipeline_parallelism.pool();
    assert!(workers.is_some());
    // The replaced stages ran serially on the validating thread.
    let pool = (mode != Mode::Baseline)
        .then(|| workers.as_deref())
        .flatten();
    sample(round, shape, mode, "combined_source_static", || {
        assert!(sample(round, shape, mode, "original_source_match", || {
            block.matches_resultless_proposal_wire(original).unwrap()
        }));
        let identities = sample(round, shape, mode, "context_header_alignment", || {
            let context = ValidBlock::checked_execution_context_header(&block)
                .unwrap()
                .unwrap();
            if mode == Mode::Baseline {
                // The replaced alignment hashed a clone of every entrypoint.
                for (entrypoint, recorded) in block
                    .external_entrypoints_cloned()
                    .zip(context.external.iter())
                {
                    assert_eq!(recorded.entrypoint_hash, entrypoint.hash());
                }
                Vec::new()
            } else {
                ValidBlock::validate_execution_context_alignment(
                    &block,
                    context,
                    pool,
                    &snapshot.inputs_checked,
                )
                .unwrap()
            }
        });
        let prepared = sample(round, shape, mode, "metadata", || {
            let prepare = || {
                ValidBlock::prepare_external_transactions(
                    &block,
                    (mode == Mode::Warm)
                        .then(|| crate::tx::Ed25519EvidenceContext::new(state, policy)),
                    pool,
                    identities,
                    &snapshot.inputs_checked,
                )
            };
            if mode == Mode::Baseline {
                // The replaced preparation serialized every payload separately per identity.
                // A decode-limit scope selects that original derivation; no encode is metered.
                norito::with_decode_limits_scope(
                    norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
                    prepare,
                )
            } else {
                prepare()
            }
        });
        assert_eq!(prepared.len(), INPUTS);
        assert_eq!(
            prepared.iter().filter(|row| row.equation.is_some()).count(),
            if mode == Mode::Warm { INPUTS } else { 0 }
        );
        let signed = ValidBlock::collect_external_signed_transactions(&block);
        // A fresh thread starts with an empty scalar success cache, as a validating thread
        // does for a block it has not seen.
        let checked = sample(round, shape, mode, "signatures", || {
            std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let mut verdicts = vec![None; prepared.len()];
                        ValidBlock::verify_ed25519_groups(
                            &signed,
                            &prepared,
                            snapshot.pipeline_cfg.signature_batch_max_ed25519,
                            pool,
                            &crate::tx::BatchGate {
                                expected_network_id: state.network_id_ref(),
                                max_clock_drift: snapshot.max_clock_drift,
                                limits: snapshot.tx_params,
                                admission_policy: Some(policy),
                                now: block.header().creation_time(),
                            },
                            &mut verdicts,
                        );
                        verdicts
                    })
                    .join()
                    .unwrap()
            })
        });
        assert!(
            checked
                .iter()
                .all(|verdict| matches!(verdict, Some(crate::tx::SignatureCheck::Verified(_))))
        );
        let (committed, carriers) = sample(round, shape, mode, "replay", || {
            let transactions = state.transactions.view();
            ValidBlock::committed_transaction_heights(
                &block,
                &prepared,
                &transactions,
                &snapshot.inputs_checked,
                pool,
            )
        });
        if mode == Mode::Baseline {
            return;
        }
        #[cfg(feature = "telemetry")]
        let metrics = Some(&state.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let metrics = ();
        sample(round, shape, mode, "snapshot", || {
            ValidBlock::validate_static_with_snapshot(
                &block,
                state.network_id_ref(),
                authority,
                &mut snapshot,
                &committed,
                &carriers,
                &prepared,
                metrics,
            )
            .unwrap()
        });
    });
}

#[test]
#[ignore = "release CPU measurement of 2,048-input validation; run alone with --ignored --nocapture"]
fn measure_full_static_validation_cpu() {
    let _cache = crate::tx::isolate_ed25519_evidence();
    let (state, authority, network, _) = setup_world_with_account(Algorithm::Ed25519);
    let state = Arc::new(state);
    let disjoint = original_proposal(&state, network, false);
    let shared = original_proposal(&state, network, true);
    let cases = [("disjoint", disjoint), ("shared", shared)];
    for round in 0..8 {
        for offset in 0..2 {
            let (shape, original) = &cases[(round + offset) % 2];
            for step in 0..Mode::ALL.len() {
                let mode = Mode::ALL[(round + step) % Mode::ALL.len()];
                // Isolate the scalar verifier's thread-local success cache between runs.
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            measure_snapshot(&state, &authority, original, round, shape, mode)
                        })
                        .join()
                        .unwrap()
                });
            }
        }
    }
}
