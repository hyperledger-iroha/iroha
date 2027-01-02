// Differential tests on signed proposals with real Network execution and sealing.

use super::*;
use crate::{
    block::valid::payment_overlap_probe::{Counts, Mode, counts, on_worker, run},
    sumeragi::driver::{
        exec::{ExecDone, ExecOp},
        traits::PublicationError,
    },
    sumeragi::test_chain::native_payment::{
        PaymentKind, asset, fee_asset, payment_config, recipient,
    },
};
use iroha_data_model::{
    asset::AssetId,
    isi::{Mint, Transfer},
    parameter::system::BlockParameters,
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent},
};

/// A late held input still leaves four complete 64-input signature groups.
const COUNT: u32 = 257;

/// Fund the ordinary transfer and one fee unit per input in signed genesis.
fn fixture(workers: usize) -> NativeValidationFixture {
    fixture_funding(workers, None)
}

/// [`fixture`] with a second payer that can afford `COUNT` of the same payments.
fn fixture_funding(workers: usize, other: Option<&KeyPair>) -> NativeValidationFixture {
    let mut config = payment_config(World::new(), PaymentKind::Applied, COUNT + 1, COUNT + 1);
    config.pipeline.workers = workers;
    config.pipeline.signature_batch_max_ed25519 = 64;
    config.pipeline.stateless_cache_cap = COUNT as usize;
    config.genesis_parameters.extend(
        BlockParameters::throughput_benchmark(NonZeroU32::new(COUNT).unwrap())
            .unwrap()
            .parameters()
            .map(Parameter::Block),
    );
    config
        .genesis_instructions
        .push(Mint::asset_quantity(1_u32, AssetId::of(asset("cash"), recipient())).into());
    if let Some(other) = other {
        let payer = AccountId::new(other.public_key().clone());
        config.genesis_instructions.extend([
            Register::account(Account::new(payer.clone())).into(),
            Mint::asset_quantity(COUNT, AssetId::of(asset("cash"), payer.clone())).into(),
            Mint::asset_quantity(COUNT, AssetId::of(fee_asset(), payer)).into(),
        ]);
    }
    let user = config.genesis_key.clone();
    let chain = CertifiedTestChain::start(config).unwrap();
    NativeValidationFixture { chain, user }
}

/// The parent service gives the driver its earliest use of the block's gate. This is the
/// first height with one, after a parent whose only payment is returned for replay.
fn fixture_with_parent(workers: usize) -> (NativeValidationFixture, SignedTransaction) {
    with_parent(fixture(workers))
}

fn with_parent(mut node: NativeValidationFixture) -> (NativeValidationFixture, SignedTransaction) {
    let parent = numbered_payments(&node, COUNT..COUNT + 1, None).remove(0);
    assert_eq!(node.chain.commit(vec![parent.clone()]), vec![true]);
    (node, parent)
}

/// A distinct nonce per signed input. The optional overdraft has a valid
/// envelope and fails only in the execution phase.
fn payments(fixture: &NativeValidationFixture, overdraft: Option<u32>) -> Vec<SignedTransaction> {
    numbered_payments(fixture, 0..COUNT, overdraft)
}

fn numbered_payments(
    fixture: &NativeValidationFixture,
    numbers: std::ops::Range<u32>,
    overdraft: Option<u32>,
) -> Vec<SignedTransaction> {
    numbers
        .map(|index| {
            let amount = if Some(index) == overdraft {
                COUNT + 2
            } else {
                1
            };
            payment(fixture, &fixture.user, index, amount)
        })
        .collect()
}

/// One payment of `signer`, distinct from its others by `index`.
fn payment(
    fixture: &NativeValidationFixture,
    signer: &KeyPair,
    index: u32,
    amount: u32,
) -> SignedTransaction {
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            1_u32.into(),
        )],
        None,
    );
    let payer = AccountId::new(signer.public_key().clone());
    let source = AssetId::of(asset("cash"), payer.clone());
    let mut builder = TransactionBuilder::new(fixture.chain.network_id(), payer, fee)
        .with_instructions([Transfer::asset_quantity(source, amount, recipient())]);
    builder.set_creation_time(Duration::from_millis(10_001));
    builder.set_nonce(NonZeroU32::new(index + 1).unwrap());
    builder.sign(signer.private_key())
}

/// Compare all output bytes and witness bytes independently of model equality.
#[derive(Debug, PartialEq, Eq)]
struct Execution {
    /// Complete canonical block, including every signed fee receipt.
    block: Vec<u8>,
    /// Actual execution wire measurement from the independently checked seal.
    identity: (u64, Hash),
    /// Every witness field, including the retained FASTPQ inputs.
    witness: Vec<u8>,
    /// Native validation events in exact emission order.
    events: Vec<PipelineEventBox>,
}

/// Execute without publication and verify the retained witness against this original.
fn execute(
    fixture: &NativeValidationFixture,
    proposal: &SignedBlock,
    overdraft: Option<u32>,
) -> Execution {
    let mut events = Vec::new();
    let (valid, mut overlay) = fixture
        .validate(proposal.clone())
        .unpack_native(|event| events.push(event))
        .unwrap();
    let block = valid.as_ref();
    let witness = overlay.take_exec_witness().unwrap();
    let identity = block.executed_block_wire_identity().unwrap();
    assert_eq!(
        overlay
            .verify_valid_execution_witness(&valid, &witness)
            .unwrap(),
        identity
    );
    assert_eq!(block.external_entrypoint_count(), COUNT as usize);
    for index in 0..COUNT {
        let output = block.network_output_at(index).unwrap().1;
        assert_eq!(
            output.result.is_err(),
            overdraft == Some(index),
            "input {index}"
        );
        if Some(index) != overdraft {
            assert!(output.result.nexus_fee_receipt().is_some());
        }
    }
    Execution {
        block: block.encode_wire().unwrap(),
        identity,
        witness: norito::codec::Encode::encode(witness.wire()),
        events,
    }
}

/// The oracle is refused only its private digest scratch. All other worker groups, checks,
/// execution, witness capture, wire measurement and event delivery still run.
#[test]
fn paid_overlap_matches_ordered_execution_after_a_scratch_refusal() {
    let fixture = fixture(3);
    let proposal = fixture.proposal(payments(&fixture, None), fixture.cadence());
    let validate = || execute(&fixture, &proposal, None);
    let reference = run(Mode::Original, (1, 0), validate);
    assert_eq!(run(Mode::Complete, (1, 1), validate), reference);
    assert_eq!(fixture.chain.state().view().height(), 1);
}

/// Inspect the original panic object at the same consuming validation call
/// guarded by the executor. The probe checks all charges after the unwind.
fn assert_unwind(fixture: &NativeValidationFixture, proposal: &SignedBlock, mode: Mode) {
    let expected = match mode {
        Mode::DigestPanic => "injected digest unwind",
        Mode::WorkerPanic => "injected equation worker unwind",
        _ => unreachable!(),
    };
    let payload = run(mode, (1, 0), || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(fixture.validate(proposal.clone()));
        }))
        .expect_err("validation must unwind")
    });
    assert_eq!(payload.downcast_ref::<&str>(), Some(&expected));
}

/// A consuming panic latches the real executor. Retrying the identical signed
/// proposal requires a fresh worker on the same certified history.
#[test]
fn paid_overlap_panics_require_recovery_before_retry() {
    let reference = fixture(3);
    let proposal = reference.proposal(payments(&reference, None), reference.cadence());
    let expected = run(Mode::Original, (1, 0), || {
        execute(&reference, &proposal, None)
    });
    for mode in [Mode::WorkerPanic, Mode::DigestPanic] {
        // The unwind may leave a storage lock poisoned, so the executor gets its own node.
        assert_unwind(&fixture(3), &proposal, mode);
        let mut node = fixture(3);
        let pool = node.chain.state().pipeline_parallelism().pool().unwrap();
        let body = node
            .chain
            .author_proposal(proposal.clone(), Default::default());
        let op = ExecOp::Execute {
            block_hash: body.hash(&BlsCrypto::new()),
            block: Arc::new(body),
            certified: false,
        };
        let (first, seen) = on_worker(&pool, mode, || node.chain.replay_worker(op.clone()));
        assert_eq!((seen.staged, seen.resumed), (1, 0), "{mode:?}");
        for outcome in [first, node.chain.replay_worker(op)] {
            assert!(
                matches!(
                    &outcome,
                    ExecDone::Executed(Err(PublicationError::RecoveryRequired(reason)))
                        if reason == "block validation panicked"
                ),
                "{outcome:?}"
            );
        }
        assert_eq!(node.chain.state().view().height(), 1);
        let mut fresh = fixture(3);
        assert_eq!(
            node.chain.genesis().encode_wire().unwrap(),
            fresh.chain.genesis().encode_wire().unwrap()
        );
        let mut retry = fresh
            .chain
            .begin_proposal(proposal.clone(), Default::default())
            .unwrap();
        let (wire, identity, witness) = retry
            .inspect(|pending| {
                let block = pending.block.as_ref();
                (
                    block.encode_wire().unwrap(),
                    block.executed_block_wire_identity().unwrap(),
                    norito::codec::Encode::encode(pending.witness.wire()),
                )
            })
            .unwrap();
        assert_eq!(wire, expected.block);
        assert_eq!(identity, expected.identity);
        assert_eq!(witness, expected.witness);
    }
}

/// No pooled equation job is launched for genesis or on a single-worker node.
#[test]
fn paid_overlap_is_absent_at_genesis_and_without_a_pool() {
    let serial = run(Mode::Complete, (0, 0), || fixture(1));
    let parallel = run(Mode::Complete, (0, 0), || fixture(3));
    assert!(serial.chain.state().pipeline_parallelism().pool().is_none());
    assert_eq!(
        serial.chain.genesis().encode_wire().unwrap(),
        parallel.chain.genesis().encode_wire().unwrap()
    );
    let proposal = serial.proposal(payments(&serial, None), serial.cadence());
    let reference = run(Mode::Complete, (0, 0), || execute(&serial, &proposal, None));
    let actual = run(Mode::Complete, (1, 1), || {
        execute(&parallel, &proposal, None)
    });
    assert_eq!(actual, reference);
}

/// Measure the actual gate's caller-side byte visits through a given prefix.
/// The full proposal can then run out at the next input, independent of codec
/// layout, signature bytes or nonce width.
fn gate_visits(fixture: &NativeValidationFixture, proposal: &SignedBlock, prefix: usize) -> usize {
    use norito::core::{
        EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work, with_cumulative_encode_work,
    };
    let view = fixture.chain.state().view();
    let params = view.world().parameters();
    let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
    with_cumulative_encode_work(&mut budget, || {
        with_bounded_encode_work(
            EncodeWorkLimits {
                max_frame_bytes: 1 << 20,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 64,
            },
            || {
                let gate = crate::tx::BlockInputsChecked::gate(
                    proposal.external_transactions().take(prefix).collect(),
                    view.network_id(),
                    params.sumeragi().max_clock_drift(),
                    params.transaction(),
                    params.require_crypto_policy().unwrap(),
                    proposal.header().creation_time(),
                    None,
                );
                assert!(gate.covers_every(proposal.external_transactions().take(prefix)));
                Ok(())
            },
        )
    })
    .unwrap()
    .unwrap();
    usize::MAX - budget.remaining_byte_visits()
}

/// Run the actual gate, which defers at step L of the first input after `covered`.
fn gate_prefix<'b>(
    fixture: &NativeValidationFixture,
    proposal: &'b SignedBlock,
    covered: usize,
) -> crate::tx::BlockInputsChecked<'b> {
    // Leave the same 64-byte allowance used by the single-input refusal fixture.
    let max_byte_visits = gate_visits(fixture, proposal, covered) + 64;
    let view = fixture.chain.state().view();
    let mut checked = None;
    let outcome = norito::core::with_bounded_encode_work(
        norito::core::EncodeWorkLimits {
            max_frame_bytes: 1 << 20,
            max_byte_visits,
            max_operations: usize::MAX,
            max_depth: 64,
        },
        || {
            checked = ValidBlock::gate_inputs_before_validation(proposal, &view, None);
            Ok(())
        },
    );
    assert!(matches!(
        outcome,
        Err(norito::core::BoundedEncodeWorkError::Refused(
            norito::core::EncodeWorkRefusal::ByteVisits
        ))
    ));
    let gate = checked.unwrap();
    for (index, tx) in proposal.external_transactions().enumerate() {
        assert_eq!(gate.covers(tx), index < covered, "input {index}");
    }
    gate
}

/// Keep the actual step L refusal at its original position across expansion.
fn deferred_proposal(
    fixture: &NativeValidationFixture,
    proposal: SignedBlock,
    covered: usize,
    mode: Mode,
) -> SignedBlock {
    let state = fixture.chain.state();
    let (header, original) = fixture.header(&proposal);
    let held = gate_prefix(fixture, &proposal, covered).into_refusals();
    let expansion = crate::sumeragi::lanes::merge::expand_for_validation(
        state,
        &proposal,
        &NoLanes,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
        held,
    )
    .unwrap();
    use crate::block::valid::{INSTALLED_ALIGNMENTS, commitment_probe};
    INSTALLED_ALIGNMENTS.set(0);
    let _ = commitment_probe::take();
    let (deferred, error) = run(mode, (0, 0), || {
        let result = fixture
            .validate_expanded(proposal, &header, &original, expansion)
            .unpack(|_| panic!("a deferral cannot emit a verdict"))
            .err()
            .unwrap();
        assert_eq!(counts().grouped, covered);
        result
    });
    assert!(
        matches!(&*error, BlockValidationError::ExecutionDeferred(reason)
        if reason.reason() == ivm::error::ExecutionDeferral::ActiveMemoryCapacity)
    );
    assert_eq!(INSTALLED_ALIGNMENTS.get(), 0);
    let mut expected = [[0; 4]; 6];
    expected[commitment_probe::Site::Static as usize] = [1, 0, 0, 0];
    assert_eq!(commitment_probe::take(), expected);
    assert_eq!(deferred.encode_wire().unwrap(), original);
    *deferred
}

/// A late held refusal leaves a full eligible worker walk. Neither the all-held
/// case nor that walk may start a prediction or issue a stateless receipt.
#[test]
fn paid_overlap_begins_only_on_the_successful_retry() {
    let fixture = fixture(3);
    let state = fixture.chain.state();
    let proposal = fixture.proposal(payments(&fixture, None), fixture.cadence());
    let generation = state.state_view_generation();
    let all = deferred_proposal(&fixture, proposal.clone(), 0, Mode::Complete);
    let baseline = deferred_proposal(&fixture, all, COUNT as usize - 1, Mode::Original);
    let deferred = deferred_proposal(&fixture, proposal, COUNT as usize - 1, Mode::Complete);
    assert_eq!(
        deferred.encode_wire().unwrap(),
        baseline.encode_wire().unwrap()
    );
    assert_eq!(state.state_view_generation(), generation);
    let cached = || {
        let cache = state.stateless_validation_cache().lock();
        deferred
            .external_transactions()
            .filter(|tx| cache.contains_key(&crate::tx::StatelessValidationCacheKey::new(tx)))
            .count()
    };
    assert_eq!(cached(), 0);
    let resumed = run(Mode::Complete, (1, 1), || {
        execute(&fixture, &deferred, None)
    });
    assert_eq!(cached(), COUNT as usize);
    let reference = run(Mode::Original, (1, 0), || {
        execute(&fixture, &baseline, None)
    });
    assert_eq!(resumed, reference);
    assert_eq!(cached(), COUNT as usize);
}

/// A signature from a different nonce keeps the authority witness and the
/// pre-signature gate intact. Check the actual offending signature as well
/// as the diagnostic, original wire, authenticated event and cache contents.
#[test]
fn paid_overlap_preserves_first_refusal_across_failures_and_held_retry() {
    let fixture = fixture(3);
    let state = fixture.chain.state();
    let generation = state.state_view_generation();
    let overdraft = Some(1);
    let inputs = payments(&fixture, overdraft);
    for index in [0, inputs.len() / 2, inputs.len() - 1] {
        let mut invalid = inputs.clone();
        let wrong = inputs[(index + 1) % inputs.len()].signature().clone();
        invalid[index].set_signature(wrong.clone());
        let proposal = fixture.proposal(invalid, fixture.cadence());
        let original = proposal.encode_wire().unwrap();
        let validate = || native_outcome(&fixture, proposal.clone());
        let reference = run(Mode::Original, (1, 0), validate);
        let Err((wire, _, Some(AcceptTransactionFail::SignatureVerification(failure)))) =
            &reference.0
        else {
            panic!("expected a signature refusal");
        };
        assert_eq!(
            failure.code(),
            crate::tx::SignatureRejectionCode::InvalidSignature
        );
        assert_eq!(failure.signature, wrong);
        assert_eq!(*wire, original);
        assert_eq!(reference.1.len(), 1);
        assert_eq!(run(Mode::Complete, (1, 0), validate), reference);
        if index == inputs.len() / 2 {
            // The refusal comes before anything needs a digest, so a digest worker's
            // panic is no outcome of this block. An equation worker's panic is.
            assert_eq!(run(Mode::DigestPanic, (1, 0), validate), reference);
            assert_unwind(&fixture, &proposal, Mode::WorkerPanic);
            assert_eq!(run(Mode::Complete, (1, 0), validate), reference);
            // The held attempt stages nothing. Only its retry does, and it must
            // return the same evidence.
            let error = run(Mode::Complete, (1, 0), || {
                retry_after_length_deferral(&fixture, proposal.clone())
            });
            assert!(matches!(
                error,
                BlockValidationError::TransactionAccept(
                    AcceptTransactionFail::SignatureVerification(ref actual)
                ) if actual == failure
            ));
        }
        for tx in proposal.external_transactions() {
            assert!(
                !state
                    .stateless_validation_cache()
                    .lock()
                    .contains_key(&crate::tx::StatelessValidationCacheKey::new(tx))
            );
        }
        assert_eq!(state.state_view_generation(), generation);
        assert_eq!(state.view().height(), 1);
    }
    let mut two_bad = inputs.clone();
    let first = inputs[2].signature().clone();
    two_bad[1].set_signature(first.clone());
    two_bad
        .last_mut()
        .unwrap()
        .set_signature(inputs[0].signature().clone());
    let proposal = fixture.proposal(two_bad, fixture.cadence());
    let validate = || native_outcome(&fixture, proposal.clone());
    let reference = run(Mode::Original, (1, 0), validate);
    assert_unwind(&fixture, &proposal, Mode::WorkerPanic);
    assert_eq!(run(Mode::Complete, (1, 0), validate), reference);
    assert!(matches!(
        reference.0,
        Err((_, _, Some(AcceptTransactionFail::SignatureVerification(failure))))
            if failure.signature == first
    ));
    let proposal = fixture.proposal(inputs, fixture.cadence());
    let validate = || execute(&fixture, &proposal, overdraft);
    assert_eq!(
        run(Mode::Original, (1, 0), validate),
        run(Mode::Complete, (1, 1), validate)
    );
}

/// Observe the entire local cache including receipts, bounds and eviction order.
fn cache_image(fixture: &NativeValidationFixture) -> String {
    format!(
        "{:?}",
        &*fixture.chain.state().stateless_validation_cache().lock()
    )
}

/// Exercise the actual static consumer and both output checks, including
/// reauthentication at the first height with a native parent service proof.
#[test]
fn proposal_commitments_match_serial_paid_outputs_with_and_without_parent_service() {
    use crate::block::valid::INSTALLED_ALIGNMENTS;
    let mut serial = fixture(1);
    let mut parallel = fixture(3);
    for height in [2, 3] {
        if height == 3 {
            let previous = crate::sumeragi::test_chain::native_payment::signed_payment(
                &serial.chain,
                &serial.user,
                "parent",
                10_001,
                0,
                PaymentKind::Applied,
            );
            assert_eq!(serial.chain.commit(vec![previous.clone()]), vec![true]);
            assert_eq!(parallel.chain.commit(vec![previous]), vec![true]);
        }
        let proposal = serial.proposal(payments(&serial, None), serial.cadence());
        assert_eq!(proposal.header().height().get(), height);
        use crate::block::valid::commitment_probe::{Site, take};
        let both = [1, 0, 1, 0];
        let context = [1, 0, 0, 0];
        let parent = if height == 3 { both } else { [0; 4] };
        let mut expected = [parent, both, context, context, both, parent];
        let _ = take();
        INSTALLED_ALIGNMENTS.set(0);
        let reference = execute(&serial, &proposal, None);
        assert_eq!(take(), expected, "serial height {height}");
        assert_eq!(INSTALLED_ALIGNMENTS.get(), 0);
        let result = execute(&parallel, &proposal, None);
        expected[Site::Staged as usize] = [0, 1, 0, 0];
        expected[Site::Output as usize] = [0, 1, 0, 1];
        if height == 3 {
            expected[Site::Parent as usize] = [0, 1, 0, 1];
        }
        assert_eq!(take(), expected, "pooled height {height}");
        assert_eq!(INSTALLED_ALIGNMENTS.replace(0), 1);
        assert_eq!(result, reference);
        assert_eq!(cache_image(&parallel), cache_image(&serial));
        if height == 3 {
            for faults in [
                &[Fault::Context][..],
                &[Fault::Root],
                &[Fault::Root, Fault::Context],
                &[Fault::Context, Fault::Root],
            ] {
                let bad = faulty_proposal(&proposal, faults);
                let expected = reject_original_parent(&serial, &bad, faults.contains(&Fault::Root));
                assert_eq!(
                    reject_original_parent(&parallel, &bad, faults.contains(&Fault::Root)),
                    expected
                );
            }
        }
    }
}

/// The height-three fixture normally requires successful parent preparation.
/// Exercise that boundary directly for original-root and context failures.
fn reject_original_parent(
    fixture: &NativeValidationFixture,
    original: &SignedBlock,
    bad_root: bool,
) -> String {
    use crate::block::valid::commitment_probe::{Site, take};
    use crate::sumeragi::certified_chain::{
        ParentServiceError, ParentServicePreparation, admit_parent_service_fixture,
    };
    let mut proposal = original.clone();
    let before = cache_image(fixture);
    let state = fixture.chain.state();
    admit_parent_service_fixture(&mut proposal, &state.ivm_execution_budget()).unwrap();
    let view = state.view();
    let mut parent = ParentServicePreparation::default();
    parent.prepare(&view, 2).unwrap();
    let gate = ValidBlock::gate_inputs_before_validation(&proposal, &view, None).unwrap();
    let _ = take();
    let error = parent
        .prepare_proposal_qc(&view, &proposal, Some(&gate))
        .unwrap_err();
    let ParentServiceError::Invalid(reason) = error else {
        panic!("malformed proposal must fail before QC decoding");
    };
    let mut expected = [[0; 4]; 6];
    expected[Site::Original as usize] = [usize::from(!bad_root), 0, 1, 0];
    assert_eq!(take(), expected);
    assert_eq!(
        reason,
        "proposal header commitments differ from their actual payload"
    );
    assert_eq!(
        proposal.encode_wire().unwrap(),
        original.encode_wire().unwrap()
    );
    assert_eq!(cache_image(fixture), before);
    reason
}

/// Distinct checks ordered by their original positions in validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Wrong native payload digest, independently of the encoded proposal.
    Payload,
    /// Wrong commitment to the unchanged routing bundle.
    Context,
    /// Changed signed intent under the original routing row.
    Intent(usize),
    /// A different route with a correct context commitment and the same intent.
    Route,
    /// Alter the signature alone. Its intent still aligns.
    Signature,
    /// Wrong input root under an otherwise intact proposal.
    Root,
}

/// Apply mutations without re-deriving the independent header claims.
fn faulty_proposal(original: &SignedBlock, faults: &[Fault]) -> SignedBlock {
    with_changed_payload(original, |payload| {
        // Recommit the changed row before applying any independent header fault.
        if faults.contains(&Fault::Route) {
            let bundle = payload.execution_context.as_mut().unwrap();
            let intent = bundle.external[128].entrypoint_hash;
            bundle.external[128] =
                ExternalExecutionContext::new(intent, LaneId::new(7), DataSpaceId::UNIVERSAL);
            payload
                .header
                .set_execution_context_hash(Some(HashOf::new(&*bundle)));
        }
        for &fault in faults {
            match fault {
                Fault::Payload | Fault::Route => {}
                Fault::Root => {
                    payload.header.merkle_root = Some(HashOf::from_untyped_unchecked(Hash::new(
                        b"foreign input root",
                    )));
                }
                Fault::Context => {
                    payload.header.set_execution_context_hash(Some(
                        HashOf::from_untyped_unchecked(Hash::new(b"foreign context")),
                    ));
                }
                Fault::Intent(index) => {
                    payload.external_entrypoints[index] =
                        original.external_entrypoints_slice()[1].clone();
                }
                Fault::Signature => {
                    let TransactionEntrypoint::External(tx) = &mut payload.external_entrypoints[2]
                    else {
                        unreachable!();
                    };
                    tx.set_signature(
                        original
                            .external_transactions()
                            .next()
                            .unwrap()
                            .signature()
                            .clone(),
                    );
                }
            }
        }
    })
}

/// Refusal bytes, complete error and actual event bytes.
type Refusal = (Vec<u8>, String, Vec<Vec<u8>>);

/// Refuse through the ordinary schedule.
fn rejected_input(
    fixture: &NativeValidationFixture,
    proposal: &SignedBlock,
    header: &NativeHeader,
    bytes: &[u8],
) -> Refusal {
    rejected(fixture, bytes, || {
        fixture.validate_bound(proposal.clone(), header, bytes)
    })
}

/// No refusal in these matrices may issue a receipt or publish the disposable overlay.
fn rejected<'a>(
    fixture: &'a NativeValidationFixture,
    bytes: &[u8],
    validate: impl FnOnce() -> WithEvents<Result<(ValidBlock, Box<StateBlock<'a>>), Error>>,
) -> Refusal {
    let before = cache_image(fixture);
    let generation = fixture.chain.state().state_view_generation();
    let mut events = Vec::new();
    let (refused, error) = validate()
        .unpack(|event| events.push(norito::codec::Encode::encode(&event)))
        .err()
        .expect("malformed input");
    assert_eq!(cache_image(fixture), before);
    assert_eq!(fixture.chain.state().state_view_generation(), generation);
    assert_eq!(
        refused.canonical_wire_identity().unwrap(),
        (bytes.len() as u64, Hash::new(bytes))
    );
    (refused.encode_wire().unwrap(), format!("{error:?}"), events)
}

/// All single faults and all ordered pairs, including a bad signature
/// alongside a completed but incorrect root. Earlier errors win in both modes.
#[test]
fn proposal_commitments_preserve_first_fault_events_and_cache() {
    use crate::block::valid::INSTALLED_ALIGNMENTS;
    let serial = fixture(1);
    let parallel = fixture(3);
    let original = serial.proposal(payments(&serial, None), serial.cadence());
    let faults = [
        Fault::Payload,
        Fault::Context,
        Fault::Intent(0),
        Fault::Intent(128),
        Fault::Intent(256),
        Fault::Route,
        Fault::Signature,
        Fault::Root,
    ];
    let mut singles = Vec::new();
    for &first in &faults {
        let proposal = faulty_proposal(&original, &[first]);
        let (mut header, bytes) = serial.header(&proposal);
        if first == Fault::Payload {
            header.payload_hash.0[0] ^= 1;
        }
        let expected = rejected_input(&serial, &proposal, &header, &bytes);
        assert_eq!(expected.0, bytes);
        let reason = match first {
            Fault::Payload => {
                "native header differs from its exact original work payload".to_owned()
            }
            Fault::Context => "execution context hash mismatch".to_owned(),
            Fault::Intent(index) => {
                format!("execution context entrypoint hash mismatch at index {index}")
            }
            Fault::Route => {
                "input 128 differs from its native committed execution route".to_owned()
            }
            Fault::Signature => "SignatureVerification".to_owned(),
            Fault::Root => "MerkleRootMismatch".to_owned(),
        };
        assert!(expected.1.contains(&reason), "{first:?} got {}", expected.1);
        // Also validate a warm copy of the same bytes. The ordered pairs
        // below take the ordinary cold alignment path after decoding.
        for tx in proposal.external_transactions() {
            let _ = tx.hash_as_entrypoint();
        }
        INSTALLED_ALIGNMENTS.set(0);
        assert_eq!(
            rejected_input(&parallel, &proposal, &header, &bytes),
            expected
        );
        assert_eq!(
            INSTALLED_ALIGNMENTS.replace(0),
            usize::from(!matches!(first, Fault::Payload | Fault::Context))
        );
        singles.push(expected.1);
    }
    for (left, &first) in faults.iter().enumerate() {
        for (right, &second) in faults.iter().enumerate() {
            if left == right {
                continue;
            }
            let pair = [first, second];
            let proposal = faulty_proposal(&original, &pair);
            let (mut header, bytes) = serial.header(&proposal);
            if pair.contains(&Fault::Payload) {
                header.payload_hash.0[0] ^= 1;
            }
            let expected = rejected_input(&serial, &proposal, &header, &bytes);
            assert_eq!(expected.1, singles[left.min(right)], "{pair:?}");
            let actual = rejected_input(&parallel, &proposal, &header, &bytes);
            assert_eq!(actual, expected, "{pair:?}");
        }
    }
}

/// Expand `proposal` as the driver does above height two: once the gate has covered every
/// input, the pool starts on the equations before the second wire comparison.
fn expand_ahead<'a>(
    fixture: &'a NativeValidationFixture,
    proposal: &SignedBlock,
    covered: usize,
) -> crate::sumeragi::lanes::merge::Expansion<'a> {
    use crate::sumeragi::certified_chain::{
        ParentServicePreparation, admit_parent_service_fixture,
    };
    let state = fixture.chain.state();
    let pool = state.pipeline_parallelism().pool();
    let mut proposal = proposal.clone();
    admit_parent_service_fixture(&mut proposal, &state.ivm_execution_budget()).unwrap();
    let view = state.view();
    let gate = if covered == COUNT as usize {
        ValidBlock::gate_inputs_before_validation(&proposal, &view, pool.as_deref()).unwrap()
    } else {
        gate_prefix(fixture, &proposal, covered)
    };
    let evidence = ValidBlock::equations_ahead(&proposal, state, &view);
    let mut parent = ParentServicePreparation::default();
    parent.prepare(&view, 2).unwrap();
    let equations = parent
        .prepare_original_proposal_qc(
            &view,
            &proposal,
            Some(&gate),
            pool.as_deref(),
            evidence.as_ref(),
        )
        .unwrap();
    let held = gate.into_refusals().with_equations(equations);
    drop(view);
    crate::sumeragi::lanes::merge::expand_for_validation(
        state,
        &proposal,
        &NoLanes,
        Duration::ZERO,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
        held,
    )
    .unwrap()
}

// Concurrent genesis decoding replaces the instruction registry and correctly
// cancels preparation. Measure uninterrupted early work in its own process.
fn isolate_early_work(test: &str) -> bool {
    crate::unit_test_support::run_in_isolated_harness(&format!(
        "block::valid::tests::native_validation_tests::payment_overlap::{test}"
    ))
}

/// Every check that comes before the verdicts today still gives its own refusal, although
/// the equations of the same block, one of them bad, are already running or have failed.
#[test]
fn early_equations_yield_to_every_earlier_refusal() {
    if isolate_early_work("early_equations_yield_to_every_earlier_refusal") {
        return;
    }
    let (node, parent) = fixture_with_parent(3);
    let inputs = payments(&node, None);
    let assemble = |inputs| node.proposal(inputs, node.cadence());
    let original = assemble(inputs.clone());
    let mut replayed = inputs.clone();
    replayed[5] = parent;
    let mut repeated = inputs;
    repeated[5] = repeated[4].clone();
    let bad = |original: &SignedBlock| faulty_proposal(original, &[Fault::Signature]);
    for (proposal, wrong_wire, staged, reason) in [
        (
            bad(&original),
            true,
            0,
            "native header differs from its exact original work payload",
        ),
        (
            faulty_proposal(&original, &[Fault::Route, Fault::Signature]),
            false,
            0,
            "input 128 differs from its native committed execution route",
        ),
        (
            bad(&assemble(replayed)),
            false,
            1,
            "HasCommittedTransactions",
        ),
        (bad(&assemble(repeated)), false, 1, "DuplicateTransactions"),
        (bad(&original), false, 1, "SignatureVerification"),
    ] {
        let (mut header, bytes) = node.header(&proposal);
        if wrong_wire {
            header.payload_hash.0[0] ^= 1;
        }
        let reference = run(Mode::Original, (staged, 0), || {
            rejected_input(&node, &proposal, &header, &bytes)
        });
        assert!(reference.1.contains(reason), "{reason}: {}", reference.1);
        let ahead = || {
            let expansion = expand_ahead(&node, &proposal, COUNT as usize);
            assert_eq!(counts().ahead, COUNT as usize);
            node.validate_expanded(proposal.clone(), &header, &bytes, expansion)
        };
        let refuse = |mode| run(mode, (staged, 0), || rejected(&node, &bytes, ahead));
        assert_eq!(refuse(Mode::Complete), reference);
        assert_eq!(refuse(Mode::DigestPanic), reference);
        if staged == 1 {
            // State gets this far while a worker still holds the first equations.
            assert_eq!(refuse(Mode::Held), reference);
        }
        if reason == "SignatureVerification" {
            // Only this block needed the verdicts of the workers that failed.
            let panic = run(Mode::WorkerPanic, (1, 0), || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(ahead())))
                    .expect_err("validation must unwind")
            });
            assert_eq!(
                panic.downcast_ref::<&str>(),
                Some(&"injected equation worker unwind")
            );
        } else {
            assert_eq!(refuse(Mode::WorkerPanic), reference);
        }
    }
}

/// A held input keeps every identity cold, so no equation starts. Its refusal still waits
/// for its own position, behind a wrong wire and an earlier input's bad signature.
#[test]
fn a_held_refusal_starts_no_equation_and_keeps_its_position() {
    let (node, _) = fixture_with_parent(3);
    let original = node.proposal(payments(&node, None), node.cadence());
    for (faults, reason) in [
        (
            &[Fault::Payload, Fault::Signature][..],
            "native header differs from its exact original work payload",
        ),
        (&[Fault::Signature], "SignatureVerification"),
        (&[], "ExecutionDeferred"),
    ] {
        let proposal = faulty_proposal(&original, faults);
        let (mut header, bytes) = node.header(&proposal);
        if faults.contains(&Fault::Payload) {
            header.payload_hash.0[0] ^= 1;
        }
        let refuse = |mode| {
            run(mode, (0, 0), || {
                let refusal = rejected(&node, &bytes, || {
                    let expansion = expand_ahead(&node, &proposal, COUNT as usize - 1);
                    node.validate_expanded(proposal.clone(), &header, &bytes, expansion)
                });
                assert_eq!(counts().ahead, 0);
                refusal
            })
        };
        let reference = refuse(Mode::Original);
        assert!(reference.1.contains(reason), "{reason}: {}", reference.1);
        assert_eq!(refuse(Mode::Complete), reference);
    }
}

/// An input this node verified at ingress starts no second equation, and a block that one
/// ordinary group holds starts none at all.
#[test]
fn equations_start_ahead_only_where_they_save_work() {
    if isolate_early_work("equations_start_ahead_only_where_they_save_work") {
        return;
    }
    let _cache = crate::tx::isolate_ed25519_evidence();
    let (node, _) = fixture_with_parent(3);
    let state = node.chain.state();
    let inputs = payments(&node, None);
    for (len, started) in [(64, false), (65, true)] {
        let short = node.proposal(inputs[..len].to_vec(), node.cadence());
        let context = ValidBlock::equations_ahead(&short, state, &state.view());
        assert_eq!(context.is_some(), started);
    }
    for tx in &inputs[..3] {
        assert!(record_as_gossip(state, tx));
    }
    let proposal = node.proposal(inputs, node.cadence());
    let (header, bytes) = node.header(&proposal);
    let block = run(Mode::Complete, (1, 1), || {
        let expansion = expand_ahead(&node, &proposal, COUNT as usize);
        assert_eq!(counts().ahead, COUNT as usize - 3);
        let (valid, _overlay) = node
            .validate_expanded(proposal.clone(), &header, &bytes, expansion)
            .unpack(|_| {})
            .unwrap();
        // The records and the early proofs leave too few equations to divide again. The
        // counter does not see a remainder below 48.
        assert_eq!(counts().grouped, 0);
        valid.as_ref().encode_wire().unwrap()
    });
    let reference = run(Mode::Original, (1, 0), || execute(&node, &proposal, None));
    assert_eq!(block, reference.block);
}

/// Inputs of another signature kind have no place among the Ed25519 candidates. Every later
/// proof still finds its own input. A shifted or lost one would leave at least 48 equations,
/// which are enough to be divided among the workers again.
#[test]
fn skipped_signature_kinds_move_no_early_proof() {
    const OTHERS: u32 = 64;
    if isolate_early_work("skipped_signature_kinds_move_no_early_proof") {
        return;
    }
    let _cache = crate::tx::isolate_ed25519_evidence();
    let other = KeyPair::try_from_seed(vec![7; 32], Algorithm::Secp256k1).unwrap();
    let (node, _) = with_parent(fixture_funding(3, Some(&other)));
    let mut inputs: Vec<_> = (0..OTHERS)
        .map(|index| payment(&node, &other, index, 1))
        .collect();
    inputs.extend(numbered_payments(&node, OTHERS..COUNT, None));
    let proposal = node.proposal(inputs, node.cadence());
    let (header, bytes) = node.header(&proposal);
    // The digest plan covers only Ed25519 payers. One other payer gives up the whole plan.
    let block = run(Mode::Complete, (1, 0), || {
        let expansion = expand_ahead(&node, &proposal, COUNT as usize);
        assert_eq!(counts().ahead, (COUNT - OTHERS) as usize);
        let (valid, _overlay) = node
            .validate_expanded(proposal.clone(), &header, &bytes, expansion)
            .unpack(|_| {})
            .unwrap();
        assert_eq!(counts().grouped, 0);
        valid.as_ref().encode_wire().unwrap()
    });
    let reference = run(Mode::Original, (1, 0), || execute(&node, &proposal, None));
    assert_eq!(block, reference.block);
}

/// Canonical block with every receipt, its sealed identity and the witness, or the driver's
/// refusal.
type Driven = Result<(Vec<u8>, (u64, Hash), Vec<u8>), String>;

/// Execute one proposal through the driver's own worker, and discard it.
fn drive(
    node: &mut NativeValidationFixture,
    proposal: &SignedBlock,
    mode: Mode,
) -> (Driven, Counts) {
    let pool = node.chain.state().pipeline_parallelism().pool().unwrap();
    on_worker(&pool, mode, || {
        let mut pending = node
            .chain
            .begin_proposal(proposal.clone(), Default::default())?;
        pending.inspect(|pending| {
            let block = pending.block.as_ref();
            (
                block.encode_wire().unwrap(),
                block.executed_block_wire_identity().unwrap(),
                norito::codec::Encode::encode(pending.witness.wire()),
            )
        })
    })
}

/// The driver's real path, with the work ahead of State switched on, off and broken.
#[test]
fn driver_returns_the_same_blocks_receipts_and_refusals_with_early_work() {
    if isolate_early_work("driver_returns_the_same_blocks_receipts_and_refusals_with_early_work") {
        return;
    }
    let (mut early, _) = fixture_with_parent(3);
    let (mut ordinary, _) = fixture_with_parent(3);
    let original = early.proposal(payments(&early, Some(1)), early.cadence());
    let count = COUNT as usize;
    let mut refusals = Vec::new();
    for (faults, mode, expected) in [
        (
            &[Fault::Root, Fault::Signature][..],
            Mode::Complete,
            [count, 0, 0, 0],
        ),
        (
            &[Fault::Route, Fault::Signature],
            Mode::Complete,
            [count, 0, 0, 0],
        ),
        // One failed equation is too few to divide again. The ordinary verifier decides it.
        (&[Fault::Signature], Mode::Held, [count, 0, 1, 0]),
        (&[], Mode::Held, [count, 0, 1, 1]),
    ] {
        let proposal = faulty_proposal(&original, faults);
        let (reference, seen) = drive(&mut ordinary, &proposal, Mode::Original);
        assert_eq!((seen.ahead, seen.resumed), (0, 0));
        assert_eq!(reference.is_ok(), faults.is_empty(), "{faults:?}");
        let (actual, seen) = drive(&mut early, &proposal, mode);
        assert_eq!(actual, reference, "{faults:?}");
        assert_eq!(
            [seen.ahead, seen.grouped, seen.staged, seen.resumed],
            expected,
            "{faults:?}"
        );
        refusals.push((proposal, reference));
    }
    // A worker's panic changes no refusal that comes before the verdicts. Where the verdicts
    // are needed, the worker latches recovery instead of answering.
    let (mut broken, _) = fixture_with_parent(3);
    for (proposal, reference) in &refusals[..2] {
        let (actual, seen) = drive(&mut broken, proposal, Mode::WorkerPanic);
        assert_eq!(actual, *reference);
        assert_eq!(seen.ahead, count);
    }
    let (failed, seen) = drive(&mut broken, &refusals[2].0, Mode::WorkerPanic);
    let failed = failed.unwrap_err();
    assert!(
        failed.contains("RecoveryRequired(\"block validation panicked\")"),
        "{failed}"
    );
    assert_eq!(seen.ahead, count);
    for node in [&early, &ordinary, &broken] {
        assert_eq!(node.chain.state().view().height(), 2);
    }
}

/// Warm alignment and both computations are reused only outside every
/// metered, prepaid or alternate codec scope of the reading thread.
#[test]
fn bound_owner_reuses_nothing_inside_another_codec_scope() {
    use crate::block::valid::INSTALLED_ALIGNMENTS;
    let node = fixture(3);
    let mut block = node.proposal(payments(&node, None), node.cadence());
    let owner = OutputProposal::for_validation(&mut block, true);
    let inputs = owner.commitments();
    let source = inputs.block();
    let view = node.chain.state().view();
    let gate = ValidBlock::gate_inputs_before_validation(source, &view, None).unwrap();
    let bundle = source.execution_context().unwrap();
    for tx in source.external_transactions() {
        let _ = tx.hash_as_entrypoint();
    }
    // Rows returned, warm alignments, then root computations and reuses.
    let observe = || {
        INSTALLED_ALIGNMENTS.set(0);
        let before = SignedBlock::commitment_counts_for_tests();
        let rows = ValidBlock::validate_execution_context_alignment(inputs, bundle, None, &gate)
            .unwrap()
            .len();
        assert_eq!(inputs.input_root(), source.header().merkle_root());
        let after = SignedBlock::commitment_counts_for_tests();
        (
            rows,
            INSTALLED_ALIGNMENTS.replace(0),
            [after[2] - before[2], after[3] - before[3]],
        )
    };
    assert!(inputs.reusable());
    assert_eq!(observe(), (0, 1, [1, 0]));
    assert_eq!(observe(), (0, 1, [0, 1]));
    let complete = (COUNT as usize, 0, [1, 0]);
    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
        assert!(!inputs.reusable());
        assert_eq!(observe(), complete);
    });
    norito::core::with_bounded_encode_work(
        norito::core::EncodeWorkLimits {
            max_frame_bytes: 1 << 20,
            max_byte_visits: usize::MAX,
            max_operations: usize::MAX,
            max_depth: 64,
        },
        || {
            assert!(!inputs.reusable());
            assert_eq!(observe(), complete);
            Ok(())
        },
    )
    .unwrap();
    {
        let _flags = norito::core::DecodeFlagsGuard::enter(0);
        assert!(!inputs.reusable());
    }
    assert_eq!(observe(), (0, 1, [0, 1]));
}

/// An earlier successful check has no authority over another live bundle.
/// Entering a metered scope on the same owner restores every encode charge.
#[test]
fn staged_context_rechecks_other_owners_and_charges_nested_work() {
    use crate::block::valid::commitment_probe::{Site, take};
    use norito::core::{
        EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work, with_cumulative_encode_work,
    };
    let node = fixture(3);
    let mut block = node.proposal(payments(&node, None), node.cadence());
    let copy = block.clone();
    let owner = OutputProposal::for_validation(&mut block, true);
    let inputs = owner.commitments();
    let source = inputs.block();
    assert!(!std::ptr::eq(source, &copy));
    assert_eq!(source.encode_wire().unwrap(), copy.encode_wire().unwrap());
    let view = node.chain.state().view();
    let gate = ValidBlock::gate_inputs_before_validation(source, &view, None).unwrap();
    assert!(gate.covers_every(source.external_transactions()));
    assert_eq!(
        inputs.context_hash(),
        source.header().execution_context_hash()
    );
    assert_eq!(inputs.input_root(), source.header().merkle_root());
    let observe = |block: &SignedBlock, expected| {
        let before = SignedBlock::commitment_counts_for_tests();
        let result = block.validate_proposal_commitments_with(inputs);
        let after = SignedBlock::commitment_counts_for_tests();
        assert_eq!(
            std::array::from_fn::<_, 4, _>(|i| after[i] - before[i]),
            expected
        );
        assert_eq!(result, block.validate_proposal_commitments());
    };
    observe(source, [0, 1, 0, 1]);
    observe(&copy, [1, 0, 1, 0]);
    observe(&faulty_proposal(&copy, &[Fault::Route]), [1, 0, 1, 0]);
    observe(&faulty_proposal(&copy, &[Fault::Context]), [1, 0, 1, 0]);
    observe(&faulty_proposal(&copy, &[Fault::Root]), [0, 0, 1, 0]);
    let _ = take();
    let measure = |prior| {
        let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
        with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(
                EncodeWorkLimits {
                    max_frame_bytes: 1 << 20,
                    max_byte_visits: usize::MAX,
                    max_operations: usize::MAX,
                    max_depth: 64,
                },
                || {
                    ValidBlock::validate_staged_execution_controls(prior).unwrap();
                    Ok(())
                },
            )
        })
        .unwrap()
        .unwrap();
        assert_eq!(take()[Site::Staged as usize], [1, 0, 0, 0]);
        (
            budget.remaining_byte_visits(),
            budget.remaining_operations(),
        )
    };
    let ordinary = measure(source.into());
    assert!(ordinary.0 < usize::MAX);
    assert_eq!(measure(inputs), ordinary);
    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
        ValidBlock::validate_staged_execution_controls(inputs).unwrap();
        observe(source, [1, 0, 1, 0]);
    });
    assert_eq!(take()[Site::Staged as usize], [1, 0, 0, 0]);
}
