//! The builders give the transactions that the program accepted on a local validator.

use iroha_sccp::v1::destination::DestinationFlavor;
use norito::json::Value;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::{
    super::{
        bundle::{
            CertificateUseV1, DestinationContextV1, verify_certificate_bundle,
            verify_message_bundle,
        },
        control::{DestinationControlStateV1, verify_control_bundle},
        rotation::verify_rotation_steps,
        test_support::{Fixture, INSTANCE, NETWORK, NOW},
    },
    transaction::{SolanaKeyV1, SolanaMessageV1, compute_budget},
    *,
};

/// Where the hints of a `submit` instruction lie.
const HINTS: core::ops::Range<usize> = 434..434 + hints::HINT_LEN;

fn bytes(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().expect("a hex string")).expect("hex")
}

fn array<const N: usize>(value: &Value) -> [u8; N] {
    bytes(value).try_into().expect("the field's length")
}

fn arrays<const N: usize>(value: &Value) -> Vec<[u8; N]> {
    let rows = value.as_array().expect("a list");
    rows.iter().map(array).collect()
}

fn number<T: TryFrom<u64, Error: core::fmt::Debug>>(value: &Value) -> T {
    T::try_from(value.as_u64().expect("a number")).expect("the field's range")
}

fn header(value: &Value) -> SccpFinalityHeaderV1 {
    SccpFinalityHeaderV1::parse(&bytes(value)).expect("a header")
}

fn block(input: &Value) -> BlockRefV1 {
    BlockRefV1 {
        height: number(&input["height"]),
        sccp_root: array(&input["sccp_root"]),
        message_count: number(&input["message_count"]),
        history_index: number(&input["history_index"]),
        history_path: arrays(&input["history_path"]),
    }
}

fn proof(input: &Value) -> MessageProofV1 {
    MessageProofV1 {
        payload: bytes(&input["payload"]),
        leaf_index: number(&input["leaf_index"]),
        path: arrays(&input["path"]),
        block: block(input),
    }
}

/// The captured run and what its transactions share.
struct Run {
    fixture: Value,
    payer: SolanaKeyV1,
    holder: SolanaKeyV1,
    route: SolanaDeploymentV1,
}

impl Run {
    fn new() -> Self {
        let fixture: Value = norito::json::from_str(include_str!(
            "../../../../../fixtures/sccp/rpc/solana/transactions_v1.json"
        ))
        .expect("the captured transactions");
        let key = |name: &str| {
            let seed = Sha256::digest(format!("sccp local validator {name}"));
            let key = SolanaKeyV1::from_seed(&Zeroizing::new(seed.into()));
            assert_eq!(key.public_key(), array(&fixture[name]));
            key
        };
        let (payer, holder) = (key("payer"), key("holder"));
        let route =
            SolanaDeploymentV1::from_params(array(&fixture["program"]), &array(&fixture["params"]))
                .expect("a deployment");
        Self {
            fixture,
            payer,
            holder,
            route,
        }
    }

    fn row(&self, label: &str) -> &Value {
        let rows = self.fixture["rows"].as_array().expect("rows");
        rows.iter()
            .find(|row| row["label"].as_str() == Some(label))
            .expect("a row")
    }

    /// The last `len` bytes of a transaction: the end of its only call's data.
    fn tail(&self, label: &str, len: usize) -> Vec<u8> {
        let raw = bytes(&self.row(label)["transaction"]);
        raw[raw.len() - len..].to_vec()
    }

    fn accepted(&self, label: &str, call: InstructionV1) {
        let row = self.row(label);
        let [limit, _] = compute_budget(1_400_000, 0);
        let message = SolanaMessageV1::new(
            self.payer.public_key(),
            &array(&row["blockhash"]),
            &[limit, call],
        )
        .expect("a message");
        let signed = message
            .sign(&[&self.payer, &self.holder])
            .expect("a transaction");
        assert_eq!(
            hex::encode(signed),
            row["transaction"].as_str().expect("a transaction"),
            "{label}"
        );
    }

    /// The `submit` of these inputs, with the signs of the captured roots.
    fn submit(&self, input: &Value, captured: impl Fn(usize) -> Vec<u8>) -> InstructionV1 {
        let certificate = TairaCertificateV1 {
            qc: bytes(&input["qc"]),
            header: bytes(&input["header"]),
            signature: Vec::new(),
            committee: Vec::new(),
            signer_ys: Vec::new(),
            ton_signature: bytes(&input["signature"]),
        };
        let mut call = self
            .route
            .submit_wire(
                self.payer.public_key(),
                &array(&self.fixture["instance"]),
                &certificate,
                &arrays(&input["next_keys"]),
            )
            .expect("an instruction");
        let captured = captured(call.data.len());
        assert!(hints::agree(&captured[HINTS], &call.data[HINTS]));
        call.data[HINTS].copy_from_slice(&captured[HINTS]);
        call
    }
}

#[test]
fn a_route_is_created_as_on_the_validator() {
    let run = Run::new();
    let call = run
        .route
        .init(
            run.payer.public_key(),
            &array(&run.fixture["params"]),
            &arrays(&run.fixture["keys"]),
        )
        .expect("an instruction");
    run.accepted("init", call);
}

#[test]
fn a_certificate_is_submitted_as_on_the_validator() {
    let run = Run::new();
    let label = "submit, 4 validators";
    let call = run.submit(&run.row(label)["input"], |len| run.tail(label, len));
    run.accepted(label, call);
}

#[test]
fn a_new_committee_goes_through_a_buffer_as_on_the_validator() {
    let run = Run::new();
    let label = |part: usize| format!("submit, new keys, part {part}");
    let call = run.submit(&run.fixture["buffered"], |len| {
        let mut data = run.tail(&label(0), BUFFER_PART);
        data.extend(run.tail(&label(1), len - BUFFER_PART));
        data
    });
    let buffer = SolanaBufferV1::new(run.payer.public_key(), 0, call).expect("a buffer");
    let parts = buffer.parts();
    assert_eq!(parts.len(), 2);
    for (index, part) in parts.into_iter().enumerate() {
        run.accepted(&label(index), part);
    }
    run.accepted("submit, new keys", buffer.run());
    run.accepted("submit, new keys, close", buffer.close());
}

#[test]
fn transfers_end_as_on_the_validator() {
    let run = Run::new();
    let payer = run.payer.public_key();
    let input = &run.row("finalize")["input"];
    let call = run
        .route
        .finalize_proof(
            payer,
            &header(&input["header"]),
            &proof(input),
            0,
            run.holder.public_key(),
        )
        .expect("an instruction");
    run.accepted("finalize", call);

    let input = &run.row("void_expired")["input"];
    let call = run
        .route
        .void_expired_proof(payer, &header(&input["header"]), &proof(input), 1)
        .expect("an instruction");
    run.accepted("void_expired", call);

    let call = run.route.void_frozen(payer, 9).expect("an instruction");
    run.accepted("void_frozen", call);
}

#[test]
fn a_pause_is_applied_as_on_the_validator() {
    let run = Run::new();
    let label = "apply_control, pause";
    let input = &run.row(label)["input"];
    let control = ControlProofV1 {
        control_nonce: number(&input["control_nonce"]),
        track: number(&input["track"]),
        parliament_paused: number(&input["parliament_paused"]),
        fast_pause_until_ms: number(&input["fast_pause_until_ms"]),
        certificate_id: array(&input["certificate_id"]),
        effect_hash: array(&input["effect_hash"]),
        leaf_index: number(&input["leaf_index"]),
        path: arrays(&input["path"]),
        block: block(input),
    };
    let call = run
        .route
        .apply_control_proof(&header(&input["header"]), &control)
        .expect("an instruction");
    run.accepted(label, call);
}

#[test]
fn a_burn_is_sent_as_on_the_validator_and_never_above_the_daily_limit() {
    let run = Run::new();
    let payer = run.payer.public_key();
    let burn = SolanaBurnV1 {
        owner: run.holder.public_key(),
        nonce: 0,
        amount: 2_000_000_000,
        taira_account: b"taira-account-bytes",
    };
    // The captured burn is a fifth of its route's cap: the program itself has no such limit.
    let cap = 20_000_000_000;
    let call = run.route.transfer_to_taira(payer, &burn, cap);
    run.accepted("transfer_to_taira", call.expect("an instruction"));

    let refused = |burn: SolanaBurnV1<'_>, cap| run.route.transfer_to_taira(payer, &burn, cap);
    assert_eq!(
        refused(burn, cap - 1),
        Err(SolanaError::BadAmount {
            most: 1_999_999_999
        })
    );
    assert_eq!(
        refused(SolanaBurnV1 { amount: 0, ..burn }, cap),
        Err(SolanaError::BadAmount {
            most: 2_000_000_000
        })
    );
    for length in [0, MAX_TAIRA_ACCOUNT_BYTES + 1] {
        let taira_account = &vec![1; length];
        let burn = SolanaBurnV1 {
            taira_account,
            ..burn
        };
        assert_eq!(refused(burn, cap), Err(SolanaError::BadTairaAccount));
    }
}

#[test]
fn nobody_else_signs_a_buffered_instruction() {
    let run = Run::new();
    let burn = SolanaBurnV1 {
        owner: run.holder.public_key(),
        nonce: 0,
        amount: 1,
        taira_account: &[1; MAX_TAIRA_ACCOUNT_BYTES],
    };
    let call = |payer| {
        run.route
            .transfer_to_taira(payer, &burn, 10)
            .expect("an instruction")
    };
    let payer = run.payer.public_key();
    assert_eq!(
        SolanaBufferV1::new(payer, 0, call(payer)),
        Err(SolanaError::ForeignSigner)
    );
    // An owner that pays for itself can send a long account through its own buffer.
    let own = SolanaBufferV1::new(burn.owner, 3, call(burn.owner)).expect("a buffer");
    let written: Vec<u8> = own
        .parts()
        .iter()
        .flat_map(|part| part.data[6..].to_vec())
        .collect();
    assert_eq!(written, own.call.data);
    assert_eq!(own.run().data, [tag::RUN_BUFFER, 3]);

    let holding = |owner, data: &[u8]| {
        let data = [BUFFER_MAGIC.as_slice(), data].concat();
        own.state(Some(&SolanaAccountV1 { owner, data }))
    };
    let (program, wanted) = (own.call.program, own.call.data.as_slice());
    assert_eq!(own.state(None), SolanaBufferStateV1::Writable);
    // Anyone can send lamports to the address, which leaves an account of the system program.
    assert_eq!(holding([0; 32], &[]), SolanaBufferStateV1::Writable);
    assert_eq!(holding(program, wanted), SolanaBufferStateV1::Filled);
    let other = vec![0; wanted.len()];
    assert_eq!(holding(program, &other), SolanaBufferStateV1::Writable);
    assert_eq!(holding(program, &other[1..]), SolanaBufferStateV1::Occupied);
}

fn context(fixture: &Fixture) -> DestinationContextV1<'_> {
    DestinationContextV1 {
        taira_network_id: NETWORK,
        consensus_instance: INSTANCE,
        destination: fixture.destination,
        flavor: DestinationFlavor::Ton,
        committee_state: fixture.state,
        ton_keys: Some(&fixture.keys),
        checkpoints: &fixture.checkpoints,
        now_ms: NOW,
    }
}

#[test]
fn a_proof_needs_its_stored_checkpoint() {
    let mut fixture = Fixture::new();
    let route = SolanaDeploymentV1::new([4; 32], [5; 32]).expect("a deployment");
    let (message, control) = (fixture.historical_message(), fixture.control());
    let before = DestinationControlStateV1::default();
    let verify = |fixture: &Fixture, usage| {
        let context = context(fixture);
        (
            verify_message_bundle(&message, &context, BundlePurposeV1::Finalize, usage)
                .expect("a message"),
            verify_control_bundle(&control, &context, &before, usage).expect("a control"),
        )
    };
    let (inline, pause) = verify(&fixture, CertificateUseV1::Inline);
    let payer = [6; 32];
    let refused = Err(SolanaError::WrongSource);
    assert_eq!(route.finalize(payer, &inline), refused);
    assert_eq!(route.apply_control(&pause), refused);
    let call = route
        .submit(payer, &INSTANCE, &inline.certificate)
        .expect("an instruction");
    assert_eq!(call.data.len(), HINTS.end);

    for header in [inline.header(), pause.certificate.header()] {
        let id = iroha_sccp::v1::finality::checkpoint_id(header.as_bytes());
        fixture.checkpoints.insert(header.height(), id);
    }
    let (stored, pause) = verify(&fixture, CertificateUseV1::Checkpoint);
    assert_eq!(route.submit(payer, &INSTANCE, &stored.certificate), refused);
    assert!(route.apply_control(&pause).is_ok());
    assert_eq!(
        route.void_expired(payer, &stored),
        Err(SolanaError::WrongPurpose)
    );
    // This message goes to an account of 20 bytes on another network.
    assert_eq!(
        route.finalize(payer, &stored),
        Err(SolanaError::BadRecipient)
    );
    let call = route
        .finalize_proof(payer, stored.header(), &stored.proof, 1, [7; 32])
        .expect("an instruction");
    let history: &[u8] = stored.proof.block.history_path.as_flattened();
    let tail = [&[1], history, &stored.proof.payload].concat();
    assert!(!history.is_empty() && call.data.ends_with(&tail));
}

#[test]
fn a_new_committee_brings_its_keys() {
    let (fixture, next) = (Fixture::new(), Fixture::with_tag(1));
    let route = SolanaDeploymentV1::new([4; 32], [5; 32]).expect("a deployment");
    let step = fixture.rotation(1, 10, &next);
    let context = context(&fixture);
    let certificate =
        verify_certificate_bundle(&step.certificate, &context, CertificateUseV1::Inline)
            .expect("a certificate");
    assert_eq!(
        route.submit([6; 32], &INSTANCE, &certificate),
        Err(SolanaError::SuccessorKeysMissing)
    );
    let plan = verify_rotation_steps(&[step], &context, 2).expect("a plan");
    let call = route
        .submit_rotation([6; 32], &INSTANCE, &plan.steps()[0])
        .expect("an instruction");
    assert_eq!(call.data[HINTS.end..], *next.keys.as_flattened());
}
