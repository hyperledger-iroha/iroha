//! The guard on real signed bodies of a certified test chain at height 3.
//!
//! Every refused block here is valid for the ordinary executor, where a test says so. Without
//! the guard a seat would sign for it.

use super::super::tests::{chain, key, log};
use super::*;
use crate::{
    sumeragi::{
        driver::exec::{ExecDone, ExecOp},
        payload::{Assembly, MergeProposal},
        test_chain::{CertifiedTestChain, Signers},
    },
    tx::AcceptedTransaction,
};
use iroha_data_model::{sumeragi_lanes::SumeragiLaneMerge, transaction::SignedTransaction};
use iroha_model_base::topology::LaneId;
use iroha_primitives::time::TimeSource;
use iroha_sumeragi::{preimage::payload_hash, testing::valid_execution};
use std::{borrow::Cow, collections::VecDeque};

const TIME_MS: u64 = 30_000;

/// Records every call. It answers an execution as told and refuses the rest by name. With a
/// chain, the real executor of that chain builds.
#[derive(Default)]
struct Recorder {
    calls: Vec<String>,
    answers: VecDeque<Result<Option<ExecOutcome>, PublicationError>>,
    chain: Option<CertifiedTestChain>,
}

impl Recorder {
    fn refuse<T>(&mut self, call: String) -> Result<T, PublicationError> {
        self.calls.push(call.clone());
        Err(PublicationError::Retryable(call))
    }
}

impl Executor for Recorder {
    fn execute(
        &mut self,
        _: &AvailableBody,
        block_hash: &Hash32,
        certified: bool,
    ) -> Result<Option<ExecOutcome>, PublicationError> {
        self.calls
            .push(format!("execute {block_hash:?} {certified}"));
        self.answers.pop_front().expect("an expected execution")
    }

    fn discard(&mut self, height: u64, keep: &[Hash32]) {
        self.calls.push(format!("discard {height} {}", keep.len()));
    }

    fn prepare(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.refuse(format!(
            "prepare {} {}",
            block.header().height,
            commit_qc.height
        ))
    }

    fn commit(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError> {
        self.refuse(format!(
            "commit {} {}",
            block.header().height,
            commit_qc.height
        ))
    }

    fn build_control_witness(
        &mut self,
        context: &ControlWitnessContext,
    ) -> Result<ControlWitness, PublicationError> {
        self.refuse(format!("witness {} {}", context.height, context.view))
    }

    fn drive_control(
        &mut self,
        context: &ApplicationControlContext,
    ) -> Result<Option<ApplicationControl>, PublicationError> {
        self.refuse(format!("drive {}", context.height))
    }

    fn receive_application_control(
        &mut self,
        _: &PublicKey,
        message: &ApplicationControl,
    ) -> Result<(), PublicationError> {
        self.refuse(format!("receive {}", message.context.height))
    }

    fn build(
        &mut self,
        height: u64,
        view: u64,
        max_bytes: u32,
        exec_budget_ms: u32,
    ) -> Result<Option<BuiltPayload>, PublicationError> {
        let Some(chain) = &mut self.chain else {
            return self.refuse(format!(
                "build {height} {view} {max_bytes} {exec_budget_ms}"
            ));
        };
        let built = chain.replay_worker(ExecOp::Build {
            req: 1,
            height,
            view,
            max_bytes,
            exec_budget_ms,
        });
        match built {
            ExecDone::Built(built) => built,
            other => panic!("another answer than a build: {other:?}"),
        }
    }

    fn recover_proposal_admission(
        &mut self,
        body: &AvailableBody,
    ) -> Result<ProposalAdmission, PublicationError> {
        self.refuse(format!("recover {}", body.header().height))
    }

    fn reject(&mut self, height: u64, view: u64, _: &Hash32) {
        self.calls.push(format!("reject {height} {view}"));
    }

    fn time_to_next_block(&mut self) -> Option<Duration> {
        self.calls.push("next".into());
        Some(Duration::from_millis(7))
    }
}

fn digest(transaction: &SignedTransaction) -> [u8; 32] {
    Sha256::digest(transaction.encode_wire_v1().unwrap()).into()
}

/// The guard of the first choices.
fn guard(archived: u64, chosen: [&SignedTransaction; 2]) -> ChosenBlocks<Recorder> {
    guard_after(&[], archived, chosen)
}

/// The guard of choices that replace the `earlier` ones.
fn guard_after(
    earlier: &[[&SignedTransaction; 2]],
    archived: u64,
    chosen: [&SignedTransaction; 2],
) -> ChosenBlocks<Recorder> {
    let (_, time) = TimeSource::new_mock(Duration::ZERO);
    let queue = Queue::test(iroha_config::parameters::actual::Queue::default(), &time);
    ChosenBlocks::new(
        Recorder::default(),
        Arc::new(queue),
        archived,
        chosen.map(digest),
        earlier.iter().map(|link| link.map(digest)).collect(),
    )
}

/// The signed body at height 4 with exactly these transactions.
fn body(chain: &CertifiedTestChain, transactions: Vec<SignedTransaction>) -> AvailableBody {
    let proposal = chain.proposal(None, transactions);
    chain.author_proposal(proposal, ControlWitness::default())
}

fn assert_invalid(guard: &mut ChosenBlocks<Recorder>, body: &AvailableBody) {
    let hash = body.source().block_hash();
    for certified in [false, true] {
        let outcome = guard.execute(body, &hash, certified);
        assert!(
            matches!(outcome, Ok(Some(ExecOutcome::Invalid))),
            "{outcome:?}"
        );
    }
    assert!(guard.inner.calls.is_empty(), "nothing was executed");
}

/// Without the guard this body would become a first Prepare.
fn assert_valid_for_the_executor(chain: &mut CertifiedTestChain, body: &AvailableBody) {
    if let Err(reason) = chain.begin_available_proposal(body.clone()) {
        panic!("the ordinary executor must accept this block: {reason}");
    }
}

/// Three transactions of the known account: for A+1, for A+2, and one that nobody chose.
fn transactions(chain: &CertifiedTestChain) -> [SignedTransaction; 3] {
    [3, 2, 1].map(|before| log(chain, &key(1), TIME_MS - before))
}

#[test]
fn a_foreign_transaction_is_invalid() {
    let mut chain = chain();
    let [one, two, foreign] = transactions(&chain);
    let body = body(&chain, vec![foreign]);
    assert_invalid(&mut guard(3, [&one, &two]), &body);
    assert_valid_for_the_executor(&mut chain, &body);
}

#[test]
fn two_transactions_are_invalid() {
    let mut chain = chain();
    let [one, two, foreign] = transactions(&chain);
    for second in [foreign, two.clone()] {
        let body = body(&chain, vec![one.clone(), second]);
        assert_invalid(&mut guard(3, [&one, &two]), &body);
        assert_valid_for_the_executor(&mut chain, &body);
    }
}

#[test]
fn the_transaction_of_the_other_block_is_invalid() {
    let mut chain = chain();
    let [one, two, _] = transactions(&chain);
    let second = body(&chain, vec![two.clone()]);
    assert_invalid(&mut guard(3, [&one, &two]), &second);
    assert_valid_for_the_executor(&mut chain, &second);
    // Height 4 is A+2 here.
    let first = body(&chain, vec![one.clone()]);
    assert_invalid(&mut guard(2, [&one, &two]), &first);
}

#[test]
fn a_merge_section_is_invalid() {
    let chain = chain();
    let [one, two, _] = transactions(&chain);
    let accepted = [AcceptedTransaction::new_unchecked(Cow::Owned(one.clone()))];
    let parent = chain.committed(3);
    let with = |merges: Vec<SumeragiLaneMerge>| {
        let proposal = payload::assemble_with_parent_service(
            chain.state(),
            Assembly {
                parent: parent.block(),
                view: 0,
                cadence: Duration::from_millis(1),
                proposed_time: Duration::ZERO,
            },
            &accepted,
            &MergeProposal {
                merges,
                ..MergeProposal::default()
            },
            None,
            false,
        )
        .unwrap();
        chain.author_proposal(proposal, ControlWitness::default())
    };
    let merged = with(vec![SumeragiLaneMerge {
        lane: LaneId::new(16),
        incarnation: [1; 32],
        from: 1,
        to: 2,
        tip_hash: [2; 32],
        tip_result: [3; 32],
    }]);
    let decoded = payload::decode(merged.payload().as_slice()).unwrap();
    assert!(decoded.lane_merge().is_some());
    assert_eq!(decoded.external_entrypoints_slice().len(), 1);
    let mut guard = guard(3, [&one, &two]);
    assert_invalid(&mut guard, &merged);
    // The same transaction without the section is the chosen block.
    assert_eq!(guard.named(&with(Vec::new())).unwrap(), Named::Present);
}

/// A proposer takes these records from an upload queue. The cut runs none, so a chosen block has
/// no such record.
#[test]
fn a_block_with_data_availability_records_is_invalid() {
    use iroha_data_model::{
        da::{
            commitment::{DaCommitmentBundle, DaCommitmentRecord, DaProofScheme},
            pin_intent::DaPinIntentBundle,
            types::{BlobDigest, RetentionPolicy, StorageTicketId},
        },
        sorafs::pin_registry::ManifestDigest,
    };
    let chain = chain();
    let [one, two, _] = transactions(&chain);
    let lane = LaneId::new(1);
    let record = DaCommitmentRecord::new(
        lane,
        1,
        1,
        BlobDigest::new([1; 32]),
        ManifestDigest::new([2; 32]),
        DaProofScheme::SorafsPorBlake3,
        BlobDigest::new([3; 32]),
        None,
        RetentionPolicy::default(),
        StorageTicketId::new([4; 32]),
        iroha_crypto::Signature::try_from_bytes(&[5; 64]).unwrap(),
    );
    let owner = key(1);
    let intent = crate::da::signed_test_pin_intent(
        crate::da::signed_test_ingest_authorization(chain.network_id(), &owner, lane, 1, 1, 1),
        &owner,
        StorageTicketId::new([4; 32]),
        ManifestDigest::new([2; 32]),
        None,
    );
    let with = |change: &dyn Fn(&mut SignedBlock)| {
        let mut proposal = chain.proposal(None, vec![one.clone()]);
        change(&mut proposal);
        chain.author_proposal(proposal, ControlWitness::default())
    };
    let commitments = with(&|proposal| {
        proposal.set_da_commitments(Some(DaCommitmentBundle::new(vec![record.clone()])));
    });
    let pins = with(&|proposal| {
        proposal.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![intent.clone()])));
    });
    let mut guard = guard(3, [&one, &two]);
    for body in [&commitments, &pins] {
        // The bytes are a proposal with one chosen transaction, so only the record is refused.
        assert_eq!(digest(&only(body)), digest(&one));
        assert_invalid(&mut guard, body);
    }
    assert_eq!(guard.named(&with(&|_| {})).unwrap(), Named::Present);
}

#[test]
fn a_block_at_another_height_is_invalid() {
    let mut chain = chain();
    let [one, two, _] = transactions(&chain);
    let body = body(&chain, vec![one.clone()]);
    // Height 4 is A+3, far above, A itself and below A.
    for archived in [1, 0, 4, 9] {
        assert_invalid(&mut guard(archived, [&one, &one]), &body);
    }
    assert_invalid(&mut guard(1, [&one, &two]), &body);
    assert_valid_for_the_executor(&mut chain, &body);
}

#[test]
fn bytes_that_are_no_proposal_are_invalid() {
    let chain = chain();
    let [one, two, _] = transactions(&chain);
    let mut header = body(&chain, vec![one.clone()]).header().clone();
    let bytes = vec![7; 64];
    header.payload_hash = payload_hash(&BlsCrypto::new(), &bytes);
    header.payload_len = 64;
    header.availability_digest = Hash32::ZERO;
    let broken = chain.author_payload(header, bytes);
    assert_invalid(&mut guard(3, [&one, &two]), &broken);
}

#[test]
fn the_chosen_block_is_executed_as_before() {
    let mut chain = chain();
    let [one, two, foreign] = transactions(&chain);
    let body = body(&chain, vec![one.clone()]);
    let hash = body.source().block_hash();
    let result = Hash32([5; 32]);
    // Height 4 is A+1 in the first case and A+2 in the second one.
    for (archived, chosen) in [(3, [&one, &two]), (2, [&foreign, &one])] {
        let mut guard = guard(archived, chosen);
        guard.inner.answers = VecDeque::from([
            Ok(Some(valid_execution(result))),
            Ok(None),
            Ok(Some(ExecOutcome::Invalid)),
            Err(PublicationError::Retryable("busy".into())),
        ]);
        assert!(matches!(
            guard.execute(&body, &hash, false),
            Ok(Some(ExecOutcome::Valid { result: actual, .. })) if actual == result
        ));
        assert!(matches!(guard.execute(&body, &hash, true), Ok(None)));
        assert!(matches!(
            guard.execute(&body, &hash, false),
            Ok(Some(ExecOutcome::Invalid))
        ));
        assert!(matches!(
            guard.execute(&body, &hash, false),
            Err(PublicationError::Retryable(reason)) if reason == "busy"
        ));
        assert_eq!(
            guard.inner.calls,
            [false, true, false, false].map(|certified| format!("execute {hash:?} {certified}"))
        );
    }
    assert_valid_for_the_executor(&mut chain, &body);
}

/// A seat that cannot read a block has no verdict on it, good or bad.
#[test]
fn a_decoder_shortage_is_an_error() {
    let chain = chain();
    let [one, two, foreign] = transactions(&chain);
    let limits = norito::DecodeLimits::new(usize::MAX, 1, usize::MAX, usize::MAX, 64);
    let old = log(&chain, &key(1), TIME_MS - 4);
    for (transaction, named) in [
        (one.clone(), Named::Present),
        (foreign, Named::Never),
        (old.clone(), Named::Earlier),
    ] {
        let body = body(&chain, vec![transaction]);
        let hash = body.source().block_hash();
        let mut guard = guard_after(&[[&old, &two]], 3, [&one, &two]);
        let outcome =
            norito::with_decode_limits_scope(limits, || guard.execute(&body, &hash, false));
        assert!(
            matches!(outcome, Err(PublicationError::Deferred(_))),
            "{outcome:?}"
        );
        assert!(guard.inner.calls.is_empty());
        // With the resource back, the same guard decides on the same body.
        assert_eq!(guard.named(&body).unwrap(), named);
    }
}

/// The core keeps `Invalid` for good and asks again after a local failure, then with the
/// certificate that came in the meantime. So this seat can still finish a block of earlier
/// choices that it saw first without its certificate.
#[test]
fn a_block_of_earlier_choices_waits_for_its_certificate() {
    let mut chain = chain();
    let [one, two, old] = transactions(&chain);
    let body = body(&chain, vec![old.clone()]);
    let hash = body.source().block_hash();
    let result = Hash32([5; 32]);
    // Height 4 is A+1 in the first case and A+2 in the second one. Every link counts, not only
    // the one before the present choices.
    for (archived, earlier) in [
        (3, [[&old, &two], [&two, &one]]),
        (2, [[&two, &one], [&one, &old]]),
    ] {
        let mut guard = guard_after(&earlier, archived, [&one, &two]);
        let outcome = guard.execute(&body, &hash, false);
        let Ok(Some(ExecOutcome::Failed(reason))) = &outcome else {
            panic!("the seat must not vote and must be asked again: {outcome:?}");
        };
        assert_eq!(
            reason,
            "block 4 carries the transaction of earlier choices and has no certificate: no vote"
        );
        assert!(guard.inner.calls.is_empty(), "nothing was executed");
        guard.inner.answers = VecDeque::from([Ok(Some(valid_execution(result)))]);
        assert!(matches!(
            guard.execute(&body, &hash, true),
            Ok(Some(ExecOutcome::Valid { result: actual, .. })) if actual == result
        ));
        assert_eq!(guard.inner.calls, [format!("execute {hash:?} true")]);
    }
    assert_valid_for_the_executor(&mut chain, &body);
}

/// The other seats can have finished the old block already. This seat must follow them.
#[test]
fn a_final_block_of_earlier_choices_is_applied() {
    let chain = chain();
    let [one, two, old] = transactions(&chain);
    let body = body(&chain, vec![old.clone()]);
    let hash = body.source().block_hash();
    let qc = chain.commit_qc(4, hash, Hash32([5; 32]), Signers::Quorum);
    let mut guard = guard_after(&[[&old, &two]], 3, [&one, &two]);
    // The recorder refuses every call that reaches it.
    assert!(guard.prepare(&body, &qc).is_err());
    assert!(guard.commit(&body, &qc).is_err());
    assert_eq!(guard.inner.calls, ["prepare 4 4", "commit 4 4"]);
}

/// A certificate helps only a block that some signed choices name for exactly its height.
#[test]
fn a_certificate_does_not_help_a_block_that_no_choices_name() {
    let chain = chain();
    let [one, two, old] = transactions(&chain);
    let [old_two, unknown] = [5, 4].map(|before| log(&chain, &key(1), TIME_MS - before));
    let carries = |transactions: &[&SignedTransaction]| {
        body(&chain, transactions.iter().copied().cloned().collect())
    };
    for (archived, body) in [
        (3, carries(&[&unknown])),
        // Of the other height.
        (3, carries(&[&old_two])),
        (2, carries(&[&old])),
        // Not alone.
        (3, carries(&[&old, &one])),
        (3, carries(&[&old, &old_two])),
        // Above A+2, and at A.
        (1, carries(&[&old])),
        (4, carries(&[&old])),
    ] {
        let mut guard = guard_after(&[[&old, &old_two]], archived, [&one, &two]);
        assert_invalid(&mut guard, &body);
        let hash = body.source().block_hash();
        let qc = chain.commit_qc(4, hash, Hash32([5; 32]), Signers::Quorum);
        let Err(PublicationError::RecoveryRequired(_)) = guard.prepare(&body, &qc) else {
            panic!("the seat must stop");
        };
        assert!(guard.inner.calls.is_empty(), "nothing was prepared");
        // The guard knows this link. Alone and at its own height its transaction counts.
        let expected = match archived {
            3 => Named::Earlier,
            _ => Named::Never,
        };
        assert_eq!(guard.named(&carries(&[&old])).unwrap(), expected);
    }
}

/// Hand a transaction in, as the run does.
fn hand_in(chain: &CertifiedTestChain, queue: &Queue, transaction: &SignedTransaction) {
    let state = chain.state();
    let accepted = AcceptedTransaction::accept_with_time_source(
        transaction.clone(),
        state.network_id_ref(),
        Duration::from_secs(1),
        state.view().world().parameters().transaction(),
        &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
            iroha_crypto::Algorithm::Ed25519,
            iroha_crypto::Algorithm::Secp256k1,
        ])
        .unwrap(),
        &chain.execution_time_source(),
    )
    .unwrap();
    queue.push(accepted, state.view()).unwrap();
}

/// The digest of the only transaction in the block that this seat would propose. Like the
/// driver, it asks again after a deferral.
fn proposed(guard: &mut ChosenBlocks<Recorder>, height: u64) -> Option<[u8; 32]> {
    for _ in 0..2_000 {
        match guard.build(height, 0, 1 << 20, 1_000) {
            Ok(built) => {
                return built.map(|built| {
                    let proposal = payload::decode(built.payload.as_slice()).unwrap();
                    let [TransactionEntrypoint::External(only)] =
                        proposal.external_entrypoints_slice()
                    else {
                        panic!("a proposal of this seat carries exactly one transaction");
                    };
                    digest(only)
                });
            }
            Err(PublicationError::Deferred(_)) => std::thread::sleep(Duration::from_millis(1)),
            Err(error) => panic!("{error}"),
        }
    }
    panic!("the State stays busy");
}

/// The unused first transaction is still in the queue when A+1 is final with the one of earlier
/// choices. In A+2 it would make every proposal of every seat invalid, so A+2 would never come.
/// The executor, the queue and A+1 are real here.
#[test]
fn a_plus_2_follows_an_a_plus_1_of_earlier_choices() {
    let chain = chain();
    let [one, two, old] = transactions(&chain);
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &chain.execution_time_source(),
    ));
    chain.attach_queue(Arc::clone(&queue));
    chain.set_execution_time(Duration::from_millis(TIME_MS));
    hand_in(&chain, &queue, &old);
    hand_in(&chain, &queue, &one);
    let mut guard = ChosenBlocks::new(
        Recorder {
            chain: Some(chain),
            ..Recorder::default()
        },
        Arc::clone(&queue),
        3,
        [&one, &two].map(digest),
        vec![[&old, &two].map(digest)],
    );
    // A new proposal carries only the present transaction, whatever the queue holds.
    assert_eq!(proposed(&mut guard, 4), Some(digest(&one)));
    assert_eq!(queue.queued_len(), 1);

    // The protocol forces the block of the earlier choices.
    let chain = guard.inner.chain.as_mut().unwrap();
    let first = body(chain, vec![old.clone()]);
    chain
        .begin_available_proposal(first)
        .unwrap()
        .publish(Signers::Quorum)
        .unwrap();
    assert_eq!(chain.height(), 4);
    assert_eq!(queue.queued_len(), 1, "nobody took the unused one out");

    chain.set_execution_time(Duration::from_millis(TIME_MS + 1_000));
    assert_eq!(proposed(&mut guard, 5), None);
    assert_eq!(queue.queued_len(), 0);
    hand_in(guard.inner.chain.as_ref().unwrap(), &queue, &two);
    assert_eq!(proposed(&mut guard, 5), Some(digest(&two)));
}

fn only(body: &AvailableBody) -> SignedTransaction {
    let proposal = payload::decode(body.payload().as_slice()).unwrap();
    proposal.external_transactions().next().unwrap().clone()
}

/// Three seats without this check could certify a foreign block. The driver asks `prepare` first,
/// so this seat stops before the block reaches its store.
#[test]
fn a_certified_block_that_was_not_chosen_stops_this_seat() {
    let chain = chain();
    let [one, two, foreign] = transactions(&chain);
    let certified = |body: &AvailableBody| {
        let hash = body.source().block_hash();
        chain.commit_qc(4, hash, Hash32([5; 32]), Signers::Quorum)
    };
    let chosen = body(&chain, vec![one.clone()]);
    let other = body(&chain, vec![foreign]);
    // Height 4 is A+1 in the first case and A+3 in the others, where no block is right.
    for (archived, body) in [(3, &other), (1, &chosen), (1, &other)] {
        let mut guard = guard(archived, [&one, &two]);
        let Err(PublicationError::RecoveryRequired(reason)) = guard.prepare(body, &certified(body))
        else {
            panic!("the seat must stop");
        };
        assert_eq!(
            reason,
            "height 4 has a certificate for a block that was not chosen for the Taira cut"
        );
        assert!(guard.inner.calls.is_empty(), "nothing was prepared");
    }
    // The recorder refuses every call that reaches it.
    let mut guard = guard(3, [&one, &two]);
    assert!(guard.prepare(&chosen, &certified(&chosen)).is_err());
    assert_eq!(guard.inner.calls, ["prepare 4 4"]);
}

#[test]
fn a_block_is_built_only_at_a_plus_1_and_a_plus_2() {
    let chain = chain();
    let [one, two, _] = transactions(&chain);
    let mut guard = guard(3, [&one, &two]);
    for height in [0, 3, 6, 7, u64::MAX] {
        assert!(matches!(guard.build(height, 0, 100, 7), Ok(None)));
    }
    assert!(guard.inner.calls.is_empty());
    for height in [4, 5] {
        assert!(guard.build(height, 0, 100, 7).is_err());
    }
    assert_eq!(guard.inner.calls, ["build 4 0 100 7", "build 5 0 100 7"]);
}

#[test]
fn every_other_call_is_handed_on() {
    fn same<T>(result: Result<T, PublicationError>, call: &str) {
        assert!(
            matches!(&result, Err(PublicationError::Retryable(text)) if text == call),
            "{call}"
        );
    }
    let chain = chain();
    let [one, two, _] = transactions(&chain);
    let body = body(&chain, vec![one.clone()]);
    let hash = body.source().block_hash();
    let qc = chain.commit_qc(4, hash, Hash32([5; 32]), Signers::Quorum);
    let header = body.header();
    let context = ApplicationControlContext {
        instance: header.instance,
        epoch: header.epoch,
        height: 4,
        parent_hash: header.parent_hash,
        parent_result: header.parent_result,
    };
    let witness = ControlWitnessContext {
        height: 4,
        view: 2,
        epoch: header.epoch,
        parent_hash: header.parent_hash,
        parent_result: header.parent_result,
    };
    let message = ApplicationControl {
        context,
        bytes: ControlWitness::default(),
    };
    let from = PublicKey::new(vec![1; 32]).unwrap();
    let mut guard = guard(3, [&one, &two]);
    same(guard.prepare(&body, &qc), "prepare 4 4");
    same(guard.commit(&body, &qc), "commit 4 4");
    same(guard.build_control_witness(&witness), "witness 4 2");
    same(guard.drive_control(&context), "drive 4");
    same(
        guard.receive_application_control(&from, &message),
        "receive 4",
    );
    same(guard.build(4, 2, 100, 7), "build 4 2 100 7");
    same(guard.recover_proposal_admission(&body), "recover 4");
    guard.discard(4, &[hash]);
    guard.reject(4, 2, &hash);
    assert_eq!(guard.time_to_next_block(), Some(Duration::from_millis(7)));
    assert_eq!(guard.inner.calls.len(), 10);
    assert_eq!(
        guard.inner.calls[7..],
        ["discard 4 1", "reject 4 2", "next"]
    );
}

/// The start needs the live records of a seat, so no test here runs the driver. The type of the
/// driver and this check keep the guard on the one path that can sign.
#[test]
fn the_start_gives_the_driver_the_guarded_executor() {
    let source = include_str!("../../taira_cut.rs");
    assert_eq!(source.matches("Driver::new(").count(), 1);
    let (_, start) = source.split_once("pub fn start<").unwrap();
    let (_, driver) = start
        .split_once("let owner: CutDriver<N> = Driver::new(")
        .unwrap();
    let (arguments, _) = driver.split_once(");").unwrap();
    assert!(
        arguments
            .contains("ChosenBlocks::new(executor, queue, archived.height(), chosen, earlier),")
    );
    // It is the queue from which the executor builds.
    assert!(start.contains(".attach_queue(Arc::clone(&queue))"));
    let (_, driver) = source.split_once("type CutDriver<N> = Driver<").unwrap();
    let (parameters, _) = driver.split_once(";").unwrap();
    assert!(parameters.contains("ChosenBlocks<StateExecutor>,"));
}
