//! Recursively authorized transfers with real proofs and canonical frame measurements.

use anyhow::Result;
use kagemusha_pq_recursive::{
    Engine, Identity, Key, Settlement, Wallet,
    grant::{AuthoritySet, Grant, issue},
    verify_transfer,
};

struct Exchange {
    terms: (u32, u32, u128, u128),
    request: Vec<u8>,
    payment: Vec<u8>,
    credit: Vec<u8>,
}

#[test]
fn four_wallets_merge_unequal_histories_and_settle_in_reverse() -> Result<()> {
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
    let mut wallets = [
        Wallet::bootstrap(&engine, &grant, 0, &mut Some(a))?,
        Wallet::bootstrap(&engine, &grant, 1, &mut Some(b))?,
        Wallet::bootstrap(&engine, &grant, 2, &mut Some(c))?,
        Wallet::bootstrap(&engine, &grant, 3, &mut Some(d))?,
    ];
    wallets[0].load()?;
    let mut exchanges = Vec::<Exchange>::new();
    // B knows A's first Send. C holds the longer prefix from A's second
    // Send and must prove that longer prefix in its Credit to B. D then
    // pays A after importing both histories. Even at settlement the active
    // approval must stay fixed in size, irrespective of the foreign rows.
    for (payer, payee, amount) in [
        (0, 1, 40),
        (0, 2, 20),
        (1, 2, 15),
        (2, 3, 10),
        (3, 0, 5),
        (0, 1, 2),
    ] {
        let fee = 1;
        let terms = (payer, payee, amount, fee);
        let from = payer as usize;
        let to = payee as usize;
        let request = wallets[to].request(payer, amount, fee)?;
        let payment = wallets[from].send(&request, payee, amount, fee)?;
        if let Some(prior) = exchanges.last() {
            let before = (wallets[to].sequence(), wallets[to].balance());
            assert!(wallets[to].receive(&prior.payment).is_err());
            assert_eq!(before, (wallets[to].sequence(), wallets[to].balance()));
            assert_eq!(wallets[to].pending_request(), Some(request.as_slice()));
        }
        let credit = wallets[to].receive(&payment)?;
        assert!(wallets[to].receive(&payment).is_err());
        assert_eq!(wallets[to].receipt(&payment), Some(credit.as_slice()));
        wallets[from].acknowledge(&credit)?;
        assert_eq!(
            verify_transfer(&engine, &grant, &request, &payment, &credit)?,
            terms
        );
        eprintln!(
            "proved {payer} -> {payee} amount={amount} fee={fee} payment_bytes={} credit_bytes={}",
            payment.len(),
            credit.len()
        );
        let (sent, _) = measure_record(exchanges.len(), 3, &payment)?;
        let (received, fresh) = measure_record(exchanges.len(), 4, &credit)?;
        assert_eq!(received & sent, sent);
        let current = to * 8 + wallets[to].sequence() as usize;
        let prior = 1 << (current - 1);
        assert_eq!(sent & (1 << current), 0);
        assert_ne!(received & prior, 0);
        assert_eq!(fresh, (received & !(sent | prior)).count_ones() as usize);
        exchanges.push(Exchange {
            terms,
            request,
            payment,
            credit,
        });
    }
    let expected = [40, 26, 24, 4];
    assert_eq!(wallets.each_ref().map(Wallet::balance), expected);
    let mut book = Settlement::new(&engine, &grant)?;
    for (i, wallet) in wallets.iter_mut().enumerate().rev() {
        let note = wallet.redeem()?;
        assert_eq!(book.settle(&note)?, (i as u32, expected[i]));
        assert!(book.settle(&note).is_err());
        measure_record(i, 5, &note)?;
    }
    assert_eq!(book.remaining(), 6);
    for Exchange {
        terms,
        request,
        payment,
        credit,
    } in exchanges
    {
        assert_eq!(book.covered_transfer(&request, &payment, &credit)?, terms);
    }
    assert_eq!(book.remaining(), 6);
    Ok(())
}

use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
// Independent Norito projection of frames already accepted by the wallet.
const MAX_FIELDS: usize = 12;
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::EnvelopeV1")]
struct EnvelopeV1 {
    version: u8,
    stage: u8,
    count: u8,
    slots: [Vec<u8>; MAX_FIELDS],
}

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::TransferFrameV1")]
struct TransferFrameV1 {
    version: u8,
    stage: u8,
    occupied: u32,
    transcript: Vec<u8>,
    heads: Vec<u8>,
    openings: Vec<u8>,
    signature: [u8; 3309],
}

/// Count only canonical frames after payment or settlement checks.
fn measure_record(index: usize, stage: u8, bytes: &[u8]) -> Result<(u32, usize)> {
    let n = bytes.len();
    assert!((1..=2 << 20).contains(&n));
    let budget = || DecodeLimits::new(n, n, n, 4 * n + 4096, 8);
    let (proof, auth, occupied, fresh) = if stage == 5 {
        let f: EnvelopeV1 = norito::decode_canonical_with_limits(bytes, budget())?;
        assert_eq!(norito::encode_canonical(&f)?, bytes);
        assert_eq!((f.stage, f.version, f.count), (stage, 1, 5));
        assert!(f.slots[..5].iter().all(|slot| !slot.is_empty()));
        assert!(f.slots[5..].iter().all(Vec::is_empty));
        let signature = f.slots[4].len();
        assert_eq!(signature, 3309);
        assert_eq!(f.slots[0].len(), 4);
        assert_eq!(f.slots[1].len(), 16);
        assert_eq!(f.slots[3].len(), 48);
        (f.slots[2].len(), signature + f.slots[3].len(), 0, 0)
    } else {
        assert!(matches!(stage, 3 | 4));
        let f: TransferFrameV1 = norito::decode_canonical_with_limits(bytes, budget())?;
        assert_eq!(norito::encode_canonical(&f)?, bytes);
        assert_eq!((f.stage, f.version), (stage, 1));
        assert!(!f.transcript.is_empty() && !f.heads.is_empty() && !f.openings.is_empty());
        let occupied = f.occupied;
        assert_eq!(f.heads.len() % 32, 0);
        let fresh = f.heads.len() / 32;
        let count = occupied.count_ones() as usize;
        if stage == 3 {
            assert_eq!(fresh, count);
        } else {
            assert!((1..count).contains(&fresh));
        }
        (
            f.transcript.len() + 4 + f.heads.len() + f.openings.len(),
            f.signature.len(),
            occupied,
            fresh,
        )
    };
    let other = n - proof - auth;
    eprintln!(
        "verified_frame={stage} index={index} bytes={n} proof={proof} auth={auth} other={other}"
    );
    Ok((occupied, fresh))
}
