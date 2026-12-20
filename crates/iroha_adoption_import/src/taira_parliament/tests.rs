//! Exact set comparison and rejection before historical parsing.
use super::*;

fn key(table: &str, id: u8) -> StateKeyV1 {
    StateKeyV1 {
        table: table.into(),
        key: vec![id],
    }
}

#[test]
fn independent_scan_is_bijective_and_includes_due_absences() {
    let a = key("attempts", 1);
    let b = key("boards", 1);
    let due = key("due", 1);
    let empty = BTreeMap::new();
    let x = b"x".as_slice();
    let y = b"y".as_slice();
    let records = BTreeMap::from([(a.clone(), x.to_vec()), (b.clone(), y.to_vec())]);
    assert_eq!(compare(&records, [(&b, y), (&a, x)]), Ok(()));
    for bad in [
        vec![],
        vec![(&a, x)],
        vec![(&a, x), (&a, x)],
        vec![(&a, x), (&b, y), (&b, y)],
        vec![(&a, y), (&b, x)],
        vec![(&a, x), (&b, y), (&due, &[])],
    ] {
        assert_eq!(compare(&records, bad), Err(Error::ReadBack));
    }
    assert_eq!(compare(&empty, [(&due, x)]), Err(Error::ReadBack));
}

#[test]
fn reject_truncated_and_fabricated_responses_before_decoding() {
    let blank = Originals {
        schedule: &[],
        registration: &[],
        activation: &[],
        parliament: &[],
        sccp: &[],
        destination: &[],
        tip: &[],
        wallet: &[],
    };
    assert!(matches!(
        replay(&blank),
        Err(Error::Proof(ProofError::Original))
    ));
    for (batch, n) in [
        (proofs::PARLIAMENT, 225_971),
        (proofs::SCCP, 87_751),
        (proofs::DESTINATION, 1_533),
        (proofs::TIP, 236_981),
        (proofs::WALLET, 482_086),
        (proofs::HEAD, 236_981),
        (proofs::HEAD_WALLET, 482_086),
        (proofs::FOLLOWING, 236_981),
        (proofs::FOLLOWING_WALLET, 482_086),
        (proofs::LAST, 236_981),
        (proofs::LAST_WALLET, 482_086),
    ] {
        for delta in [-1, 0, 1] {
            let raw = vec![0u8; (n + delta) as usize];
            assert!(matches!(
                batch.authenticate(&raw),
                Err(ProofError::Original)
            ));
        }
    }
}

#[test]
fn retained_decisions_are_exact_and_the_schedule_is_mandatory() {
    let one = include_bytes!("effects/proposal-18071.bin");
    let two = include_bytes!("effects/proposal-21669.bin");
    assert_eq!(
        hash(one),
        "592d3ae9f7a585d195ea81a3d4004542797b67b57e78adba3b3a56f91865ef96"
    );
    assert_eq!(
        hash(two),
        "eafa2f1e2f5eeb28d3245cfa302cd7d06ba507c9537a0e83b724aed3eac3a4be"
    );
    for data in [&[][..], &[0; 47_928][..]] {
        assert_eq!(records::purpose(data), Err(Error::Schedule));
    }
}
