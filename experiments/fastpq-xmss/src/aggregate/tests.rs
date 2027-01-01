//! Cross-check direct and shared-path verification of the same Commit votes.
use super::*;
use crate::fixture::{MAX_QCS, generate};
use iroha_sumeragi::types::Bitmap;
use std::sync::OnceLock;

fn fixture() -> &'static (Batch, Vec<Signature>) {
    static FIXTURE: OnceLock<(Batch, Vec<Signature>)> = OnceLock::new();
    FIXTURE.get_or_init(|| generate(4, 5))
}

#[test]
fn shares_only_repeated_paths_and_preserves_sparse_votes() {
    let (batch, signatures) = fixture();
    let mut prefix = batch.clone();
    prefix.commits.truncate(1);
    let one = verify_direct(&prefix, &signatures[..3])
        .unwrap()
        .aggregate()
        .unwrap();
    assert_eq!(one.payload_bytes(), 3 * SIG_SIZE);
    assert!(one.verify(&prefix));
    let aggregate = verify_direct(batch, signatures)
        .unwrap()
        .aggregate()
        .unwrap();
    assert!(aggregate.verify(batch));
    assert!(aggregate.payload_bytes() < signatures.len() * SIG_SIZE);
    assert!(!aggregate.verify(&prefix));
    assert!(!one.verify(batch));
    assert!(verify_direct(&prefix, signatures).is_none());
    assert!(verify_direct(batch, &signatures[1..]).is_none());
}

#[test]
fn public_inputs_are_authoritative_in_both_paths() {
    let (batch, signatures) = fixture();
    let proof = verify_direct(batch, signatures)
        .unwrap()
        .aggregate()
        .unwrap();
    let reject = |change: fn(&mut Batch)| {
        let mut other = batch.clone();
        change(&mut other);
        assert!(verify_direct(&other, signatures).is_none());
        assert!(!proof.verify(&other));
    };
    reject(|b| b.instance.0[0] ^= 1);
    reject(|b| b.epoch.epoch += 1);
    reject(|b| b.epoch.context.0[1] ^= 1);
    reject(|b| b.commits[1].block.0[0] ^= 1);
    reject(|b| b.commits[1].result.0[0] ^= 1);
    reject(|b| b.commits[1].view += 1);
    reject(|b| b.commits[1].height += 1);
    reject(|b| b.commits[0].signers = Bitmap::from_bytes(vec![0b1110]));
    reject(|b| b.commits[0].signers = Bitmap::from_bytes(vec![0b1111]));
    reject(|b| b.commits[0].signers = Bitmap::from_bytes(vec![0b011]));
    reject(|b| b.commits[0].signers = Bitmap::from_bytes(vec![0b110001]));
    reject(|b| b.keys[0] = b.keys[1]);
    reject(|b| b.keys.swap(0, 1));
    reject(|b| b.commits.clear());
    reject(|b| b.commits.resize(MAX_QCS + 1, b.commits[0].clone()));
}

#[test]
fn rejects_changed_openings_and_wrong_frontier_lengths() {
    let (batch, signatures) = fixture();
    let proof = verify_direct(batch, signatures)
        .unwrap()
        .aggregate()
        .unwrap();
    let reject = |change: fn(&mut Aggregate)| {
        let mut other = proof.clone();
        change(&mut other);
        assert!(!other.verify(batch));
    };
    reject(|p| p.siblings[0][0] ^= 1);
    reject(|p| {
        p.siblings.pop();
    });
    reject(|p| p.siblings.push([0; N]));
    reject(|p| p.openings[3].chains[0][0] ^= 1);
    reject(|p| p.openings[3].randomizer[0] ^= 1);
    reject(|p| p.openings[3].index = p.openings[1].index);
    reject(|p| p.openings.swap(0, 1));
    reject(|p| {
        p.openings.pop();
    });
    let mut changed = signatures.clone();
    changed[3] = signatures[1].clone();
    assert!(verify_direct(batch, &changed).is_none());
    let mut wire = signatures[0].to_bytes();
    wire[SIG_SIZE - 1] ^= 1;
    changed[0] = Signature::from_bytes(&wire);
    changed[3] = signatures[3].clone();
    assert!(verify_direct(batch, &changed).is_none());
}
