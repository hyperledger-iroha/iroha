//! Generate an authorized monetary witness and prove its complete
//! batched verification. The disposable grant never leaves this test.

use super::*;
use crate::grant::issue;

#[test]
#[ignore = "real grant, three wallet proofs, batched payment and outer proof"]
fn prove_batched_payment_parent_in_circuit() -> Result<()> {
    println!("building wallet");
    let engine = Engine::compile()?;
    let issuers = [
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
    ];
    let pins = AuthoritySet::new(issuers.each_ref().map(Key::public_key))?;
    let [mut a, mut b, mut c, mut d] = [
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
    ];
    let scope = [71; 32];
    let pin = engine.key_id();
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
    engine.test_payment_parent(pw, &intent.statement)
}
