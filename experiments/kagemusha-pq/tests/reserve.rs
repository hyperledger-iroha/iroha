//! Exercise a full-width reserve, an exact debit and one payout covering both histories.

use anyhow::Result;
use kagemusha_pq_recursive::{
    Engine, Identity, Key, Settlement, Wallet,
    grant::{AuthoritySet, Grant, issue},
    verify_transfer,
};

#[test]
fn full_reserve_crosses_three_limb_boundaries_and_leaves_only_the_fee() -> Result<()> {
    let engine = Engine::compile()?;
    let keys = [
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
    ];
    let pins = AuthoritySet::new(keys.each_ref().map(Key::public_key))?;
    let [mut a, mut b, mut c, mut d] = [
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
        Identity::generate()?,
    ];
    // Adding one to the amount carries through all three low 32-bit limbs.
    // Adding the amount to the recipient's old balance carries through them again.
    let old = (1u128 << 96) - 1;
    let funds = u128::MAX - old;
    let (amount, fee) = (funds - 1, 1);
    let roster = [
        a.enrollment(funds),
        b.enrollment(old),
        c.enrollment(0),
        d.enrollment(0),
    ];
    let scope = [93; 32];
    let pin = engine.key_id();
    let entries = [
        a.entry(&pins, scope, pin, 0, &roster)?,
        b.entry(&pins, scope, pin, 1, &roster)?,
        c.entry(&pins, scope, pin, 2, &roster)?,
        d.entry(&pins, scope, pin, 3, &roster)?,
    ];
    let signed = issue(
        &pins,
        scope,
        pin,
        &entries,
        [(0, &keys[0]), (1, &keys[1]), (3, &keys[3])],
    )?;
    let grant = Grant::verify(&pins, scope, pin, u128::MAX, &signed)?;
    let mut payer = Wallet::bootstrap(&engine, &grant, 0, &mut Some(a))?;
    let mut receiver = Wallet::bootstrap(&engine, &grant, 1, &mut Some(b))?;
    payer.load()?;
    receiver.load()?;
    // Check both ways a quote can overflow before it reserves a recipient.
    assert!(receiver.request(0, u128::MAX, fee).is_err());
    assert!(receiver.request(0, funds, fee).is_err());
    assert!(receiver.pending_request().is_none());
    assert_eq!(receiver.balance(), old);

    let request = receiver.request(0, amount, fee)?;
    let payment = payer.send(&request, 1, amount, fee)?;
    let credit = receiver.receive(&payment)?;
    payer.acknowledge(&credit)?;
    let terms = (0, 1, amount, fee);
    assert_eq!(
        verify_transfer(&engine, &grant, &request, &payment, &credit)?,
        terms
    );
    assert_eq!((payer.balance(), receiver.balance()), (0, u128::MAX - fee));
    assert!(payer.redeem().is_err());
    let note = receiver.redeem()?;
    let mut book = Settlement::new(&engine, &grant)?;
    assert!(book.covered_transfer(&request, &payment, &credit).is_err());
    assert_eq!(book.settle(&note)?, (1, u128::MAX - fee));
    assert_eq!(book.covered_transfer(&request, &payment, &credit)?, terms);
    assert!(book.settle(&note).is_err());
    assert_eq!(book.remaining(), fee);
    Ok(())
}
