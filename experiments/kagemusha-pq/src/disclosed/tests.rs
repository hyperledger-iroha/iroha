//! Monetary, authorization and canonical encoding checks for disclosed replay.

use anyhow::{Context, Result};

use super::{
    frame::{FrameV1, MAX, Quote},
    grant::{Grant, issue},
    ots,
    proof::{Event, MAX_PROOF, Proof, State, Terms},
    wallet::{Book, Owner, Wallet, verify_transfer},
};
use crate::{
    EVENT_APPROVALS,
    auth::{Domain, Key},
};

// An explicitly supplied event signer lets the conflicting-prefix test
// exercise the verifier independently of Wallet's local state machine.
fn fixture(allowances: [u128; 4], signer: Option<&ots::Keys>) -> Result<(Grant, [Owner; 4])> {
    let issuers = [
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
        Key::generate()?,
    ];
    let owners = [
        Owner::generate()?,
        Owner::generate()?,
        Owner::generate()?,
        Owner::generate()?,
    ];
    let mut roster = std::array::from_fn(|i| owners[i].proposal(allowances[i]));
    if let Some(keys) = signer {
        roster[0].id = keys.id();
        roster[0].keys = keys.public_keys();
    }
    let scope = [17; 32];
    let bytes = issue(&issuers, scope, roster, owners.each_ref().map(|o| &o.key))?;
    let pins = issuers.each_ref().map(Key::public_key);
    let reserve = allowances
        .into_iter()
        .try_fold(0u128, u128::checked_add)
        .context("test allocation overflow")?;
    Ok((Grant::verify(&pins, scope, reserve, &bytes)?, owners))
}

#[test]
fn full_width_round_trip_binds_all_three_frames_and_retries_once() -> Result<()> {
    let (g, [a, b, c, _]) = fixture([u128::MAX, 0, 0, 0], None)?;
    assert!(Wallet::bootstrap(&g, 3, c).is_err());
    let mut a = Wallet::bootstrap(&g, 0, a)?;
    let mut b = Wallet::bootstrap(&g, 1, b)?;
    let t = Terms {
        from: 0,
        to: 1,
        amount: u128::MAX - 2,
        fee: 1,
    };
    let reverse = Terms {
        from: 1,
        to: 0,
        amount: 4,
        fee: 1,
    };
    assert!(a.request(reverse).is_err());
    a.load()?;
    assert!(a.load().is_err());
    assert!(b.load().is_err());
    assert!(b.redeem().is_err());
    for invalid in [
        Terms {
            amount: u128::MAX,
            ..t
        },
        Terms { amount: 0, ..t },
        Terms { from: 1, ..t },
        Terms { from: 4, ..t },
    ] {
        assert!(b.request(invalid).is_err());
    }
    let request = b.request(t)?;
    assert_eq!(request, b.request(t)?);
    let changed = Terms { fee: 0, ..t };
    assert!(b.request(changed).is_err());
    assert!(a.send(&request, changed).is_err());
    assert_eq!(a.balance(), u128::MAX);
    let payment = a.send(&request, t)?;
    assert_eq!(payment, a.send(&request, t)?);
    assert!(a.send(&request, changed).is_err());
    assert!(a.redeem().is_err());
    assert!(a.acknowledge(&payment).is_err());
    assert!(b.receive(&request).is_err());
    let credit = b.receive(&payment)?;
    assert_eq!(credit, b.receive(&payment)?);
    assert_eq!((a.balance(), b.balance()), (1, u128::MAX - 2));
    assert_eq!(verify_transfer(&g, &request, &payment, &credit)?, t);
    a.acknowledge(&credit)?;
    assert!(a.acknowledge(&credit).is_err());
    assert!(a.send(&request, t).is_err());
    assert!(
        b.request(Terms {
            amount: 3,
            fee: 0,
            ..t
        })
        .is_err()
    );

    let req2 = a.request(reverse)?;
    let pay2 = b.send(&req2, reverse)?;
    let ack2 = a.receive(&pay2)?;
    assert!(verify_transfer(&g, &req2, &payment, &ack2).is_err());
    assert!(verify_transfer(&g, &req2, &pay2, &credit).is_err());
    assert!(b.acknowledge(&credit).is_err());
    b.acknowledge(&ack2)?;
    assert_eq!(verify_transfer(&g, &req2, &pay2, &ack2)?, reverse);
    assert_eq!((a.balance(), b.balance()), (5, u128::MAX - 7));
    for frame in [&request, &payment, &credit, &req2, &pay2, &ack2] {
        assert!(frame.len() <= MAX);
    }
    let first = a.redeem()?;
    let second = b.redeem()?;
    assert_eq!(a.redeem()?, first);
    assert!(a.request(reverse).is_err());
    assert!(b.send(&req2, reverse).is_err());
    let mut book = Book::new(&g);
    assert!(book.settle(&ack2).is_err());
    assert_eq!(book.remaining, u128::MAX);
    assert_eq!(book.settle(&second)?, (1, u128::MAX - 7));
    assert!(book.settle(&second).is_err());
    assert_eq!(book.remaining, 7);
    assert_eq!(book.settle(&first)?, (0, 5));
    assert_eq!(book.remaining, 2);
    Ok(())
}

#[test]
fn overdrawn_debit_preserves_the_signing_position_and_balance() -> Result<()> {
    let (g, [a, b, c, _]) = fixture([7, 0, 0, 93], None)?;
    let mut a = Wallet::bootstrap(&g, 0, a)?;
    let mut b = Wallet::bootstrap(&g, 1, b)?;
    let mut c = Wallet::bootstrap(&g, 2, c)?;
    a.load()?;
    let too_much = Terms {
        from: 0,
        to: 1,
        amount: 7,
        fee: 1,
    };
    let request = b.request(too_much)?;
    assert_eq!(
        a.send(&request, too_much).unwrap_err().to_string(),
        "insufficient balance"
    );
    assert_eq!(a.balance(), 7);
    let t = Terms {
        to: 2,
        amount: 6,
        ..too_much
    };
    let request = c.request(t)?;
    let payment = a.send(&request, t)?;
    let credit = c.receive(&payment)?;
    a.acknowledge(&credit)?;
    assert_eq!((a.balance(), b.balance(), c.balance()), (0, 0, 6));
    if EVENT_APPROVALS {
        let closed = a.redeem()?;
        let mut book = Book::new(&g);
        assert_eq!(book.settle(&closed)?, (0, 0));
        assert!(book.settle(&closed).is_err());
        assert_eq!(book.settle(&c.redeem()?)?, (2, 6));
        let mut illegal =
            Proof::decode(&FrameV1::open(&g, Domain::Redemption, &[], &closed)?.body)?;
        illegal.rows[0].push(send(2, 1));
        assert_eq!(
            illegal
                .replay(&g, 0)
                .err()
                .context("reopened zero exit")?
                .to_string(),
            "successor after exit"
        );
    } else {
        assert!(a.redeem().is_err());
    }
    Ok(())
}

fn send(to: u8, amount: u128) -> Event {
    Event::Send {
        to,
        amount,
        fee: 0,
        offer: [7; 32],
    }
}

#[test]
fn replay_requires_a_closed_acyclic_history_and_both_exact_parents() -> Result<()> {
    let (g, _) = fixture([100, 0, 0, 0], None)?;
    let receive = |debit| Event::Receive {
        debit,
        nonce: [1; 32],
    };
    let invalid = |root, a, b, reason: &str| {
        let p = Proof {
            rows: [a, b, vec![], vec![]],
            ..Proof::default()
        };
        assert_eq!(
            p.replay(&g, root).err().expect("invalid graph").to_string(),
            reason
        );
    };
    use Event::{Boot, Exit, Load};
    invalid(1, vec![], vec![Boot, receive(2)], "missing monetary parent");
    invalid(
        1,
        vec![Boot],
        vec![Boot, receive(0)],
        "credit parent is not a debit",
    );
    invalid(0, vec![Boot, Load], vec![Boot], "unreachable history");
    // Each send spends a receipt that would require the other send first.
    invalid(
        0,
        vec![Boot, Load, receive(10), send(1, 1)],
        vec![Boot, receive(3), send(0, 1)],
        "causal cycle",
    );
    invalid(
        1,
        vec![Boot, Load, send(1, 1)],
        vec![Boot, receive(2)],
        "quote does not open debit",
    );
    invalid(
        0,
        vec![Boot, Load, send(1, 2), send(1, 2)],
        vec![],
        "replayed debit",
    );
    invalid(
        0,
        vec![Boot, Load, Exit, send(1, 1)],
        vec![],
        "successor after exit",
    );
    invalid(0, vec![Boot, Load, Load], vec![], "load outside allowance");
    invalid(0, vec![Boot, send(1, 1)], vec![], "incorrect load sequence");
    invalid(
        0,
        vec![
            Boot,
            Load,
            send(1, 1),
            send(1, 2),
            send(1, 3),
            send(1, 4),
            send(1, 5),
            send(1, 6),
        ],
        vec![],
        "last event reserved for redemption",
    );
    Ok(())
}

#[test]
fn maximum_shape_round_trips_but_cannot_authorize_an_invalid_history() -> Result<()> {
    let (g, [a, b, _, _]) = fixture([100, 0, 0, 0], None)?;
    // Fill the syntactic bound. The unrelated rows cannot all belong to
    // one valid exit without replacing some sends with shorter receipts.
    let mut p = Proof::default();
    if EVENT_APPROVALS {
        for row in &mut p.rows {
            row.extend([Event::Boot, Event::Load]);
        }
        p.rows[0].extend((1..=4).map(|n| send(1, n)));
        p.rows[0].push(Event::Exit);
        p.approvals[0] = vec![0; 5 * ots::BYTES];
    } else {
        for (i, row) in p.rows.iter_mut().enumerate() {
            row.push(Event::Boot);
            row.extend((1..=6).map(|n| send((i as u8 + 1) % 4, n)));
            row.push(Event::Exit);
            p.approvals[i] = vec![0; ots::BYTES];
        }
    }
    let body = p.encode()?;
    assert_eq!(body.len(), MAX_PROOF);
    assert_eq!(body.len(), if EVENT_APPROVALS { 5_893 } else { 6_068 });
    assert_eq!(Proof::decode(&body)?, p);
    assert!(Proof::decode(&body[..body.len() - 1]).is_err());
    for (i, bad) in [(0, 9), (4, 3), (5, 0x24)] {
        let mut altered = body.clone();
        altered[i] = bad;
        assert!(Proof::decode(&altered).is_err());
    }
    let wrap = |bytes| FrameV1::seal(&g, &a.key, 0, Domain::Redemption, &[], bytes);
    let frame = wrap(body.clone())?;
    assert_eq!(MAX, 10_033);
    assert!(frame.len() <= MAX);
    let open = |bytes: &[u8]| FrameV1::open(&g, Domain::Redemption, &[], bytes);
    assert_eq!(open(&frame)?.body, body);
    assert!(Book::new(&g).settle(&frame).is_err());
    assert!(FrameV1::open(&g, Domain::Redemption, b"parent", &frame).is_err());
    assert!(FrameV1::open(&g, Domain::Credit, &[], &frame).is_err());
    assert!(FrameV1::seal(&g, &b.key, 0, Domain::Redemption, &[], body.clone()).is_err());
    assert!(FrameV1::seal(&g, &a.key, 0, Domain::Grant, &[], body.clone()).is_err());
    assert!(wrap(vec![]).is_err());
    assert!(wrap(vec![1; MAX_PROOF + 1]).is_err());
    assert!(open(&vec![0; MAX + 1]).is_err());
    assert!(open(&frame[..frame.len() - 1]).is_err());
    let mut altered = open(&frame)?;
    altered.version = 2;
    assert!(open(&norito::encode_canonical(&altered)?).is_err());
    altered.version = 1;
    altered.signature[0] ^= 1;
    assert!(open(&norito::encode_canonical(&altered)?).is_err());
    let first_send = if EVENT_APPROVALS { 2 } else { 1 };
    p.rows[0][first_send] = send(32, 1);
    assert_eq!(p.encode().unwrap_err().to_string(), "invalid recipient");
    p.rows[0][first_send] = Event::Receive {
        debit: 64,
        nonce: [1; 32],
    };
    assert_eq!(
        p.encode().unwrap_err().to_string(),
        "invalid sender reference"
    );
    p.rows[0].clear();
    assert!(p.encode().is_err());
    assert!(Proof::decode(&[0; 5]).is_err());
    Ok(())
}

// The recipient owns the outer signing key. Re-sign each malformed body and
// verify that envelope before checking the quote and payer independently.
fn reject_modified_requests(
    g: &Grant,
    recipient: &Key,
    history: &Proof,
    payer: &mut Wallet<'_>,
) -> Result<()> {
    const PRIOR_OFFSET: usize = 1 + 16 + 16;
    const QUOTE_BYTES: usize = PRIOR_OFFSET + 48 + 32;
    let terms = Terms {
        from: 1,
        to: 0,
        amount: 4,
        fee: 1,
    };
    let prior = history.verify(g, 0)?.tip(0)?.head;
    let request = Quote {
        terms,
        prior,
        nonce: [5; 32],
        history: EVENT_APPROVALS.then(|| history.clone()),
    }
    .seal(g, recipient)?;
    let quote = Quote::open(g, &request)?;
    assert_eq!(quote.history.as_ref(), EVENT_APPROVALS.then_some(history));
    let original = FrameV1::open(g, Domain::Request, &[], &request)?;
    let balance = payer.balance();
    let mut reject = |body: Vec<u8>| -> Result<()> {
        let signed = FrameV1::seal(g, recipient, 0, Domain::Request, &[], body)?;
        FrameV1::open(g, Domain::Request, &[], &signed)?;
        assert!(Quote::open(g, &signed).is_err());
        assert!(payer.send(&signed, terms).is_err());
        assert_eq!(payer.balance(), balance);
        Ok(())
    };
    let (fields, proof) = original.body.split_at(QUOTE_BYTES);
    if EVENT_APPROVALS {
        assert_eq!(proof, history.encode()?);
        reject(fields.to_vec())?;
        let mut bad_approval = original.body.clone();
        *bad_approval.last_mut().context("missing approval")? ^= 1;
        reject(bad_approval)?;
        let mut wrong_prior = original.body.clone();
        wrong_prior[PRIOR_OFFSET] ^= 1;
        reject(wrong_prior)?;
        // A valid earlier prefix cannot replace the advertised predecessor.
        let mut earlier = history.clone();
        assert!(matches!(earlier.rows[0].pop(), Some(Event::Send { .. })));
        earlier.approvals[0].clear();
        assert_ne!(earlier.verify(g, 0)?.tip(0)?.head, prior);
        let mut stale = fields.to_vec();
        stale.extend(earlier.encode()?);
        reject(stale)?;
    } else {
        assert!(proof.is_empty());
        let mut extra = fields.to_vec();
        extra.extend(history.encode()?);
        reject(extra)?;
    }
    reject(original.body[..original.body.len() - 1].to_vec())?;
    let mut trailing = original.body;
    trailing.push(0);
    reject(trailing)
}

#[test]
fn valid_outer_signatures_cannot_override_money_authority_or_prior_settlement() -> Result<()> {
    let mut signer = ots::Keys::generate()?;
    let (g, [a, b, _, _]) = fixture([100, 0, 0, 0], Some(&signer))?;
    let mut b = Wallet::bootstrap(&g, 1, b)?;
    let t = Terms {
        from: 0,
        to: 1,
        amount: 20,
        fee: 1,
    };
    let request = b.request(t)?;
    let quote = Quote::open(&g, &request)?;
    let debit = |t: Terms| Event::Send {
        to: t.to,
        amount: t.amount,
        fee: t.fee,
        offer: t.commitment(&g, &quote.prior, &quote.nonce),
    };
    let mut p = Proof::default();
    p.rows[0] = vec![Event::Boot, Event::Load, debit(t)];
    let checked = p.replay(&g, 0)?;
    assert_ne!(checked.tip(0)?.head, State::EMPTY.head);
    for (q, state) in checked.states[0].iter().enumerate() {
        if EVENT_APPROVALS && q < 2 {
            signer.retire(q)?;
        } else {
            p.approvals[0] = signer.sign(q, &state.head)?;
        }
    }
    let seal = |p: &Proof| -> Result<Vec<u8>> {
        let bytes = FrameV1::seal(&g, &a.key, 0, Domain::Payment, &request, p.encode()?)?;
        FrameV1::open(&g, Domain::Payment, &request, &bytes)?;
        Ok(bytes)
    };
    let mut bad = p.clone();
    bad.approvals[0][36] ^= 1;
    assert!(bad.replay(&g, 0).is_ok());
    assert!(b.receive(&seal(&bad)?).is_err());
    if EVENT_APPROVALS {
        assert_eq!(
            bad.merge(&p).unwrap_err().to_string(),
            "conflicting event approvals"
        );
    }
    let mut over = p.clone();
    over.rows[0].insert(2, send(2, 80));
    if EVENT_APPROVALS {
        assert!(over.encode().is_err());
        // Keep the row structurally complete so replay reaches the overdraft.
        over.approvals[0].resize(2 * ots::BYTES, 0);
    }
    assert_eq!(
        b.receive(&seal(&over)?).unwrap_err().to_string(),
        "insufficient balance"
    );
    assert_eq!(b.balance(), 0);
    assert_eq!(b.request(t)?, request);
    let payment = seal(&p)?;
    let credit = b.receive(&payment)?;
    assert_eq!(verify_transfer(&g, &request, &payment, &credit)?, t);
    reject_modified_requests(&g, &a.key, &p, &mut b)?;

    let f = FrameV1::open(&g, Domain::Credit, &payment, &credit)?;
    let original = Proof::decode(&f.body)?;
    let mut duplicate = original.clone();
    duplicate.rows[1].push(original.tip(1)?.1);
    assert_eq!(
        duplicate
            .replay(&g, 1)
            .err()
            .context("accepted duplicate")?
            .to_string(),
        "duplicate receive"
    );
    let mut changed = original.clone();
    changed.rows[0][2] = debit(Terms { amount: 21, ..t });
    // The altered terms still balance and match the changed offer, but the
    // original event signatures bind both the debit and its receipt.
    assert_eq!(changed.replay(&g, 1)?.tip(1)?.balance, 21);
    assert!(changed.verify(&g, 1).is_err());
    assert!(changed.merge(&original).is_err());

    let mut book = Book::new(&g);
    assert_eq!(book.settle(&b.redeem()?)?, (1, 20));
    // A later key signs the altered prefix without reusing the debit key.
    // Only the per-event proof still carries the original debit approval.
    let mut fork = p;
    fork.rows[0][2] = changed.rows[0][2];
    fork.rows[0].push(Event::Exit);
    let exit = fork.replay(&g, 0)?.tip(0)?;
    assert_eq!(exit.payout, 78);
    let signature = signer.sign(3, &exit.head)?;
    ots::verify(
        &signer.id(),
        3,
        &signer.public_keys()[3],
        &exit.head,
        &signature,
    )?;
    if EVENT_APPROVALS {
        fork.approvals[0].extend(signature);
    } else {
        fork.approvals[0] = signature;
    }
    let note = FrameV1::seal(&g, &a.key, 0, Domain::Redemption, &[], fork.encode()?)?;
    FrameV1::open(&g, Domain::Redemption, &[], &note)?;
    let mut fresh = Book::new(&g);
    let rejection = if EVENT_APPROVALS {
        assert!(fork.verify(&g, 0).is_err());
        let reason = "wrong LM-OTS prefix signature";
        assert_eq!(fresh.settle(&note).unwrap_err().to_string(), reason);
        assert_eq!(fresh.remaining, 100);
        reason
    } else {
        fork.verify(&g, 0)?;
        assert_eq!(fresh.settle(&note)?, (0, 78));
        "conflicting wallet histories"
    };
    for _ in 0..2 {
        assert_eq!(book.settle(&note).unwrap_err().to_string(), rejection);
        assert_eq!(book.remaining, 80);
    }
    Ok(())
}

#[test]
fn lost_ack_survives_second_credit_and_settlement_requires_both_exits() -> Result<()> {
    use super::wallet::Transfer;
    let (grant, [a, b, c, _]) = fixture([70, 0, 30, 0], None)?;
    let mut a = Wallet::bootstrap(&grant, 0, a)?;
    let mut b = Wallet::bootstrap(&grant, 1, b)?;
    let mut c = Wallet::bootstrap(&grant, 2, c)?;
    a.load()?;
    c.load()?;
    let first = Terms {
        from: 0,
        to: 1,
        amount: 5,
        fee: 1,
    };
    let second = Terms {
        from: 2,
        to: 1,
        amount: 7,
        fee: 2,
    };
    let request = b.request(first)?;
    let payment = a.send(&request, first)?;
    let credit = b.receive(&payment)?;
    let second_leg = super::exchange(&mut c, &mut b, second, "interleaved")?;
    assert_eq!(b.balance(), 12);
    assert_eq!(b.receive(&payment)?, credit);
    a.acknowledge(&credit)?;
    let first_leg = Transfer {
        request,
        payment,
        credit,
    };
    let mut book = Book::new(&grant);
    assert!(book.cover(&first_leg).is_err());
    assert_eq!(book.settle(&b.redeem()?)?, (1, 12));
    assert!(book.cover(&first_leg).is_err());
    assert!(book.cover(&second_leg).is_err());
    assert_eq!(book.settle(&a.redeem()?)?, (0, 64));
    assert_eq!(book.cover(&first_leg)?, first);
    assert!(book.cover(&second_leg).is_err());
    assert_eq!(book.settle(&c.redeem()?)?, (2, 21));
    assert_eq!(book.cover(&second_leg)?, second);
    assert_eq!(book.remaining, 3);
    Ok(())
}
