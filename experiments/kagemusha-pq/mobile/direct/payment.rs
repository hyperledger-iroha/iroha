//! A disposable grant, a signed batched Send and optionally a terminal Credit.
//! Only public parameters and signed test records cross the process boundary.

use super::*;
use crate::grant::{MAX_GRANT, PublicKey, issue};
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

const SCOPE: [u8; 32] = [71; 32];
const CIRCUIT: [u8; 32] = [
    0x78, 0x07, 0x75, 0x2b, 0x31, 0xe0, 0xec, 0x94, 0x40, 0xfb, 0x8c, 0xc4, 0x36, 0xb3, 0xa0, 0x7e,
    0x63, 0x9f, 0x35, 0x77, 0x1a, 0xba, 0x99, 0xbe, 0x7c, 0xec, 0xe8, 0x11, 0x44, 0x24, 0x62, 0x33,
];
const PROOF_LIMIT: usize = 1 << 20;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::test::PaymentV1")]
struct Payment {
    authorities: [PublicKey; 4],
    grant: Vec<u8>,
    request: Vec<u8>,
    payment: Vec<u8>,
}

fn with_payment<T>(run: impl FnOnce(Wallet<'_>, Payment) -> Result<T>) -> Result<T> {
    println!("building wallet");
    let engine = Engine::compile()?;
    let issuers = [
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
    ];
    let authorities = issuers.each_ref().map(Key::public_key);
    let pins = AuthoritySet::new(authorities)?;
    let [mut a, mut b, mut c, mut d] = [
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
    ];
    let scope = SCOPE;
    let pin = engine.key_id();
    ensure!(pin == CIRCUIT, "unexpected wallet pin");
    let roster = [
        a.enrollment(100),
        b.enrollment(0),
        c.enrollment(0),
        d.enrollment(0),
    ];
    let entries = [
        a.entry(&pins, scope, pin, 0, &roster)?,
        b.entry(&pins, scope, pin, 1, &roster)?,
        c.entry(&pins, scope, pin, 2, &roster)?,
        d.entry(&pins, scope, pin, 3, &roster)?,
    ];
    let signed = issue(
        &pins,
        scope,
        engine.key_id(),
        &entries,
        [(0, &issuers[0]), (1, &issuers[1]), (3, &issuers[3])],
    )?;
    drop(issuers);
    let grant = Grant::verify(&pins, scope, engine.key_id(), 100, &signed)?;
    println!("building bootstrap and load proofs");
    let mut sender = Wallet::bootstrap(&engine, &grant, 0, &mut Some(a))?;
    let mut recipient = Wallet::bootstrap(&engine, &grant, 1, &mut Some(b))?;
    sender.load()?;
    let request = recipient.request(0, 7, 1)?;
    let t = Terms::parse(&grant, &request)?;
    ensure!((t.sender, t.recipient, t.amount, t.fee) == (0, 1, 7, 1));
    sender.ready(false)?;
    ensure!(sender.owner.slot == t.sender && !sender.paid.contains(&t.opening));
    ensure!(
        sender
            .balance
            .checked_sub(t.amount)
            .and_then(|n| n.checked_sub(t.fee))
            == Some(92)
    );
    t.delivery().check_recipient(&sender.state)?;
    let step = Step {
        op: SEND,
        balance: sender.balance,
        amount: t.amount,
        fee: t.fee,
        peer: t.recipient,
        opening: t.opening,
        nonce: t.nonce,
    };
    let intent =
        relation::Intent::new(grant.root(), &sender.owner, step, Some(&sender.state), None)?;
    let signature = sender
        .signer
        .authorize(intent.statement.seq, intent.message())?;
    let pw = engine.prepare(&sender.owner, &step, Some(&sender.proof), None, &signature)?;
    ensure!(intent.statement.tag == t.tag(&grant));
    println!("building non-FRI parent");
    let proof = engine.test_batched_parent(pw, &intent.statement)?;
    // Exactly one payment signature for this intent. No cyclic twin,
    // no exported wallet and no further use of this payer.
    let approval = sender.approvals.seal(
        t.delivery(),
        &sender.key,
        &intent.statement,
        &[&Sha384::digest(&request), &proof],
    )?;
    let payment = t.payment(&grant).pack(&proof, approval.signature()?)?;
    drop(sender);
    run(
        recipient,
        Payment {
            authorities,
            grant: signed,
            request,
            payment,
        },
    )
}

// Test-only provisioning. The harness delivers a separate pin for exactly
// the four issuer keys, public setup and column cache. None of the request,
// grant or proof bytes select that pin or enter its computation.
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::test::ParentInputV1")]
struct ParentInput {
    setup: Vec<u8>,
    columns: Vec<u8>,
    records: Payment,
    credit: Vec<u8>,
}

const PIN_ENV: &str = "KAGEMUSHA_TEST_PARENT_PUBLIC_SHA384";
const PIPE_LIMIT: usize =
    crate::MAX_SETUP + Verifier::MAX_PUBLIC_COLUMNS + MAX_GRANT + 3 * wire::MAX_FRAME_BYTES + 16384;

impl ParentInput {
    fn prepare(engine: &Verifier, records: Payment, credit: Vec<u8>) -> Result<Self> {
        let setup = engine.public_setup()?;
        let columns = engine.export_public_columns(Sha384::digest(&setup).into())?;
        Ok(Self {
            setup,
            columns,
            records,
            credit,
        })
    }

    fn pin(&self) -> String {
        let digest: [u8; 48] = Sha384::new()
            .chain_update(self.records.authorities.as_flattened())
            .chain_update(Sha384::digest(&self.setup))
            .chain_update(Sha384::digest(&self.columns))
            .finalize()
            .into();
        digest.map(|byte| format!("{byte:02x}")).concat()
    }

    fn read(input: impl Read, pin: &str) -> Result<Self> {
        let mut buf = Vec::new();
        input.take(PIPE_LIMIT as u64 + 1).read_to_end(&mut buf)?;
        let n = buf.len();
        ensure!((1..=PIPE_LIMIT).contains(&n), "invalid pipe length");
        let limits = DecodeLimits::new(Verifier::MAX_PUBLIC_COLUMNS, n, n, 4 * n + 4096, 8);
        let value: Self = norito::decode_canonical_with_limits(&buf, limits)?;
        ensure!(
            value.setup.len() <= crate::MAX_SETUP
                && value.columns.len() <= Verifier::MAX_PUBLIC_COLUMNS
                && value.records.grant.len() <= MAX_GRANT
                && value.records.request.len() <= wire::MAX_FRAME_BYTES
                && value.records.payment.len() <= wire::MAX_FRAME_BYTES
                && value.credit.len() <= wire::MAX_FRAME_BYTES
                && value.pin() == pin,
            "wrong provisioning or record size"
        );
        Ok(value)
    }

    fn receive(self) -> Result<()> {
        let setup_pin = Sha384::digest(&self.setup).into();
        let v = Verifier::from_approved(&self.setup, setup_pin, CIRCUIT)?;
        v.install_public_columns(
            &self.columns,
            Sha384::digest(&self.columns).into(),
            setup_pin,
        )?;
        drop((self.setup, self.columns));
        let Payment {
            authorities,
            grant,
            request,
            mut payment,
        } = self.records;
        let pins = AuthoritySet::new(authorities)?;
        let grant = Grant::verify(&pins, SCOPE, CIRCUIT, 100, &grant)?;
        let t = Terms::parse(&grant, &request)?;
        ensure!((t.sender, t.recipient, t.amount, t.fee) == (0, 1, 7, 1));
        let public = &grant.entry(t.sender)?.key;
        let context = t.payment(&grant);
        let authenticate = |key: &[u8], req: &[u8], frame: &[u8]| {
            authenticate_transfer(key, context, req, frame, PROOF_LIMIT)
        };
        let (bound, proof) = authenticate(public, &request, &payment)?;
        ensure!(authenticate(&grant.entry(t.recipient)?.key, &request, &payment).is_err());
        ensure!(authenticate(public, &request[1..], &payment).is_err());
        let last = payment.len() - 1;
        payment[last] ^= 1;
        ensure!(authenticate(public, &request, &payment).is_err());
        payment[last] ^= 1;
        ensure!(
            v.read(&proof).is_err(),
            "terminal proof passed cyclic verification"
        );
        let sent = v.test_batched_statement(&proof)?;
        ensure!(
            sent.op == SEND
                && sent.root == grant.root()
                && sent.slot == t.sender
                && sent.tag == t.tag(&grant),
            "wrong payment statement"
        );
        let peer = bound.verify(&grant, &sent, t.delivery())?;
        println!(
            "recipient_process signed_payment_bytes={} compact_payment_bytes={} authority=verified request=verified owner=verified auth_rejected=3 cyclic_rejected=1",
            payment.len(),
            proof.len()
        );
        if self.credit.is_empty() {
            ensure!(v.test_prove_batched_parent(&proof)? == sent);
            println!("recipient_parent_verified=true");
        } else {
            let context = t.credit(&sent);
            let key = &grant.entry(t.recipient)?.key;
            let (bound, credit) =
                authenticate_transfer(key, context, &payment, &self.credit, PROOF_LIMIT)?;
            ensure!(v.read(&credit).is_err());
            let received = v.test_verify_batched_credit(&credit)?;
            ensure!(
                received.op == RECEIVE
                    && received.root == grant.root()
                    && received.slot == t.recipient
                    && received.tag == relation::credit_tag(&sent)
                    && (1..EVENTS).contains(&(received.seq as usize))
                    && received.history[t.recipient as usize * EVENTS + received.seq as usize - 1]
                        == t.opening
                    && request_prefix(&received, true)? == t.recipient_prefix,
                "credit context mismatch"
            );
            bound.verify(&grant, &received, Delivery::Credit(&peer))?;
            println!(
                "recipient_credit_verified=true signed_credit_bytes={} compact_credit_bytes={}",
                self.credit.len(),
                credit.len()
            );
        }
        Ok(())
    }
}

#[test]
fn provisioning_pin_excludes_untrusted_records_and_binds_public_inputs() -> Result<()> {
    // Exercise only the test harness codec. Empty records must never pass
    // the independent verifier, even under a matching provisioning pin.
    let mut input = ParentInput {
        setup: vec![],
        columns: vec![],
        credit: vec![],
        records: Payment {
            authorities: [[0; 1952]; 4],
            grant: vec![],
            request: vec![],
            payment: vec![],
        },
    };
    let pin = input.pin();
    let encoded = norito::encode_canonical(&input)?;
    let decoded = ParentInput::read(encoded.as_slice(), &pin)?;
    assert!(decoded.receive().is_err());
    assert!(ParentInput::read(&encoded[1..], &pin).is_err());
    assert!(ParentInput::read(encoded.as_slice(), "wrong pin").is_err());
    input.credit.push(5);
    input.records.grant.push(1);
    input.records.request.push(2);
    input.records.payment.push(3);
    assert_eq!(input.pin(), pin);
    input.records.authorities[3][1951] ^= 1;
    assert_ne!(input.pin(), pin);
    input.records.authorities[3][1951] ^= 1;
    input.setup.push(4);
    assert_ne!(input.pin(), pin);
    input.columns.push(input.setup.pop().unwrap());
    assert_ne!(input.pin(), pin);
    input.records.grant.resize(MAX_GRANT + 1, 0);
    let encoded = norito::encode_canonical(&input)?;
    assert!(ParentInput::read(encoded.as_slice(), &input.pin()).is_err());
    Ok(())
}

#[test]
#[ignore = "requires the test provision pin and a bounded Norito input on stdin"]
fn verify_batched_records_from_stdin() -> Result<()> {
    let pin = std::env::var(PIN_ENV).context("missing test provision pin")?;
    ParentInput::read(std::io::stdin().lock(), &pin)?.receive()
}

#[test]
#[ignore = "real grant, three wallet proofs, signed batched payment and outer proof"]
fn prove_batched_payment_parent_in_circuit() -> Result<()> {
    let input =
        with_payment(|recipient, records| ParentInput::prepare(recipient.engine, records, vec![]))?;
    independent_check(input, "recipient_parent_verified=true")
}

fn independent_check(input: ParentInput, marker: &str) -> Result<()> {
    // All wallets, engines and signing keys have been dropped. Re-run the
    // reader in a fresh address space with only bounded public data.
    let pin = input.pin();
    let name = if input.credit.is_empty() {
        "payment"
    } else {
        "pair"
    };
    let bytes = norito::encode_canonical(&input)?;
    drop(input);
    ensure!(bytes.len() <= PIPE_LIMIT);
    // Test-only opt-in export. The bundle contains plaintext test terms
    // and public parameters. No secret or prover state is serialized.
    if let Some(dir) = std::env::var_os("KAGEMUSHA_TEST_PUBLIC_DIR") {
        let path = std::path::PathBuf::from(dir).join(format!("{name}.norito"));
        let mut file = std::fs::File::create_new(path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        println!(
            "test_bundle={name} bytes={} provision_sha384={pin}",
            bytes.len()
        );
    }
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "wallet::payment::verify_batched_records_from_stdin",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(PIN_ENV, pin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .context("missing pipe")?
        .write_all(&bytes);
    drop(bytes);
    let output = child.wait_with_output()?;
    let report = String::from_utf8(output.stdout)?;
    print!("{report}");
    sent?;
    ensure!(
        output.status.success() && report.contains(marker),
        "independent recipient failed"
    );
    Ok(())
}

#[path = "payment/receive.rs"]
mod receive;
