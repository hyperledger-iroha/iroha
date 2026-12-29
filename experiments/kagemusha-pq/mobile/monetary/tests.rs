//! Direct field checks using fresh in-memory event keys. Wallet tests
//! separately cover issuer verification and both recursive proof slots.
use super::*;
use authorization::Signer;
use graph::Layout;
use reduce::{check_private, prove, reduce};

fn member(slot: u32, signer: &Signer) -> Opening {
    Opening {
        slot,
        secret: [F::from_canonical_u32(77 + slot); 4].into(),
        key_id: [F::from_canonical_u32(91 + slot); 4].into(),
        scope: [F::ONE; 4].into(),
        allowance: if slot == 0 { u128::MAX } else { 0 },
        tree: signer.root(),
        path: [Digest::ZERO; 2],
    }
}
fn leaf(o: &Opening) -> Digest {
    let secret = hash(OWNER, &[&o.secret.elements]);
    hash(
        LEAF,
        &[
            &o.scope.elements,
            &[F::from_canonical_u32(o.slot)],
            &secret.elements,
            &o.key_id.elements,
            &limbs(o.allowance),
            &o.tree.elements,
        ],
    )
}
fn signed(
    g: &Layout,
    o: &Opening,
    signer: &mut Signer,
    step: Step,
    own: &[F; WIDTH],
    peer: &[F; WIDTH],
) -> Result<([F; WIDTH], Private)> {
    let local = (step.op != BOOT)
        .then(|| Statement::parse(own))
        .transpose()?;
    let sent = (step.op == RECEIVE)
        .then(|| Statement::parse(peer))
        .transpose()?;
    let i = Intent::new(enrollment(o), o, step, local.as_ref(), sent.as_ref())?;
    let sig = signer.authorize(i.statement.seq, i.message())?;
    let (child, w) = prepare(o, &step, &sig, own, peer)?;
    let io = Ports {
        child: &child,
        own,
        peer,
        witness: &w.0,
    };
    let (seal, t) = prove(g, &io)?;
    check_private(&reduce(g, &child, &t)?, &t, &seal)?;
    Ok((child, w))
}
#[test]
fn directed_receipt_binds_both_parents_raw_fee_and_all_event_routes() -> Result<()> {
    let g = Layout::build();
    let mut a = Signer::generate()?;
    let mut b = Signer::generate()?;
    let mut alice = member(0, &a);
    let mut bob = member(1, &b);
    alice.path[0] = leaf(&bob);
    bob.path[0] = leaf(&alice);
    assert_eq!(enrollment(&alice), enrollment(&bob));
    let blank = [F::ZERO; WIDTH];
    let boot = Step::empty(BOOT, 0, 0);
    let (p, _) = signed(&g, &alice, &mut a, boot, &blank, &blank)?;
    let (q, _) = signed(&g, &bob, &mut b, boot, &blank, &blank)?;
    let (loaded, _) = signed(
        &g,
        &alice,
        &mut a,
        Step::empty(LOAD, 0, u128::MAX),
        &p,
        &blank,
    )?;
    let amount = (1u128 << 96) - 1;
    let send = Step {
        op: SEND,
        balance: u128::MAX,
        amount,
        fee: amount,
        peer: 1,
        opening: read(&q, HEAD).into(),
        nonce: [F::TWO; 4].into(),
    };
    let (debit, _) = signed(&g, &alice, &mut a, send, &loaded, &blank)?;
    let receive = Step {
        op: RECEIVE,
        peer: 0,
        balance: 0,
        ..send
    };
    let (credit, w) = signed(&g, &bob, &mut b, receive, &q, &debit)?;
    let exit = Step {
        opening: bob.key_id,
        ..Step::empty(REDEEM, amount, amount)
    };
    signed(&g, &bob, &mut b, exit, &credit, &blank)?;
    let accepts = |child: &[F], own: &[F], peer: &[F], witness: &[F]| -> Result<()> {
        let (v, _) = g.fill(&Ports {
            child,
            own,
            peer,
            witness,
        })?;
        g.exact(&v.0)
    };
    for i in [
        ROOT,
        SLOT,
        SEQ,
        OP,
        HEAD,
        TAG,
        EVENT,
        HISTORY,
        HISTORY + 4 * COUNT - 1,
    ] {
        let mut c = credit;
        c[i] += F::ONE;
        assert!(accepts(&c, &q, &debit, &w.0).is_err(), "child index {i}");
    }
    for i in [
        ROOT,
        SLOT,
        SEQ,
        OP,
        HEAD,
        EVENT,
        HISTORY + 4 * history::EVENTS,
    ] {
        let mut altered = q;
        altered[i] += F::ONE;
        assert!(
            accepts(&credit, &altered, &debit, &w.0).is_err(),
            "local index {i}"
        );
    }
    for i in [
        ROOT,
        SLOT,
        SEQ,
        OP,
        HEAD,
        TAG,
        EVENT,
        HISTORY,
        HISTORY + 4 * COUNT - 1,
    ] {
        let mut altered = debit;
        altered[i] += F::ONE;
        assert!(
            accepts(&credit, &q, &altered, &w.0).is_err(),
            "peer index {i}"
        );
    }
    for i in [
        SECRET,
        ACCOUNT,
        SCOPE,
        ALLOWANCE,
        TREE,
        PATH,
        OTHER,
        OPEN,
        NONCE,
        OLD,
        AMOUNT,
        FEE,
        PAIRS,
        PAIRS + 4,
        AUTH_PATH,
        ROUTES,
        ROUTES + history::EVENTS + 1,
    ] {
        let mut other = Private(w.0.clone());
        other.0[i] += F::ONE;
        assert!(
            accepts(&credit, &q, &debit, &other.0).is_err(),
            "private index {i}"
        );
    }
    Ok(())
}

#[test]
fn terminal_read_is_derived_without_an_assignment() -> Result<()> {
    let g = Layout::build();
    assert!(g.rows.len() <= 2 * ((1 << reduce::R) - 1));
    let mut a = Signer::generate()?;
    let alice = member(0, &a);
    let blank = [F::ZERO; WIDTH];
    let (child, w) = signed(&g, &alice, &mut a, Step::empty(BOOT, 0, 0), &blank, &blank)?;
    let io = Ports {
        child: &child,
        own: &blank,
        peer: &blank,
        witness: &w.0,
    };
    let (mut seal, t) = prove(&g, &io)?;
    let (another, t2) = prove(&g, &io)?;
    assert_ne!(t.digest, t2.digest);
    let q = reduce(&g, &child, &t)?;
    check_private(&q, &t, &seal)?;
    assert!(check_private(&q, &t, &another).is_err());
    for i in [0, reduce::R - 1] {
        for j in 0..2 {
            let mut changed = t.clone();
            changed.pairs[i][j] += reduce::E::ONE;
            assert!(check_private(&reduce(&g, &child, &changed)?, &changed, &seal).is_err());
        }
    }
    for i in 0..2 {
        let mut changed = t.clone();
        changed.first[i] += reduce::E::ONE;
        assert!(check_private(&reduce(&g, &child, &changed)?, &changed, &seal).is_err());
    }
    let mut malformed = t.clone();
    malformed.digest[0] = F::from_canonical_u64(1 << 48);
    assert!(reduce(&g, &child, &malformed).is_err());
    assert!(reduce(&g, &child[..WIDTH - 1], &t).is_err());
    let mut changed = child;
    changed[EVENT] += F::ONE;
    assert!(check_private(&reduce(&g, &changed, &t)?, &t, &seal).is_err());
    let count = seal.vector.0.len();
    eprintln!(
        "direct_shape rows={} perms={} scalar_words={} private_bytes={}",
        g.rows.len(),
        g.permutations,
        count,
        count * 8
    );
    for i in [0, PRIVATE, PRIVATE + WIDTH, g.words - 1, g.words, count - 1] {
        seal.vector.0[i] += F::ONE;
        assert!(check_private(&q, &t, &seal).is_err());
        seal.vector.0[i] -= F::ONE;
    }
    Ok(())
}
