//! Synthetic, publicly known credentials and inputs for component tests only.
//! The signed fixture uses the native keys of the selected fixture committee.
use super::*;
use crate::sumeragi_finality::test_fixtures::NativeFinalityFixture;
use iroha_crypto::KeyPair;

/// Produce the four fixture incumbent keys in signed committee order.
pub fn validators() -> Vec<KeyPair> {
    NativeFinalityFixture::validator_signers(4, Algorithm::MlDsa)
}

/// Make an exact quorum of deals, each with an exact quorum of receipts. The inputs
/// are deliberately deterministic and known to all test participants.
pub fn proposal(round: &RoundV1) -> FreezeV1 {
    let keys = NativeFinalityFixture::validator_signers(round.keys().len(), Algorithm::MlDsa);
    assert!(
        keys.iter()
            .zip(round.keys())
            .all(|(a, b)| a.public_key() == b)
    );
    let deals = (0..u8::try_from(round.quorum()).unwrap())
        .map(|dealer| {
            let (commitment, rows) = distribution(round, dealer);
            let signature = sign(
                &keys[usize::from(dealer)],
                &round.deal_message(&commitment).unwrap(),
            );
            let receipts = rows
                .iter()
                .take(round.quorum())
                .map(|row| ReceiptV1 {
                    seat: row.seat,
                    signature: sign(
                        &keys[usize::from(row.seat)],
                        &round.receipt_message(&commitment, row).unwrap(),
                    ),
                })
                .collect();
            DealV1 {
                commitment,
                signature,
                receipts,
            }
        })
        .collect();
    FreezeV1 {
        slot: *round.slot(),
        deals,
    }
}

fn distribution(round: &RoundV1, dealer: u8) -> (CommitmentV1, Vec<RowV1>) {
    let words = (0..round.entropy_words())
        .map(|i| digest(b"public-fixture", &[&[dealer], &(i as u64).to_be_bytes()]))
        .collect::<Vec<_>>();
    round.distribute(dealer, &words).unwrap()
}

fn sign(key: &KeyPair, message: &Word) -> Vec<u8> {
    Signature::try_new(key.private_key(), message)
        .unwrap()
        .payload()
        .to_vec()
}

/// Produce one panel of openings. Only the first quorum acknowledged rows.
pub fn opening(round: &RoundV1, parent: Word, seats: &[u8]) -> OpeningV1 {
    OpeningV1 {
        parent,
        reveals: (0..u8::try_from(round.quorum()).unwrap())
            .map(|dealer| {
                let (_, rows) = distribution(round, dealer);
                RevealV1 {
                    dealer,
                    rows: rows
                        .into_iter()
                        .filter(|row| seats.contains(&row.seat))
                        .collect(),
                }
            })
            .collect(),
    }
}
