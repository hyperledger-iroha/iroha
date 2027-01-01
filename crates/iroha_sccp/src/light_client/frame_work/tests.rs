//! The counts read in place equal the work of the decoded values.

use super::*;
use crate::{
    ethereum_source::EthereumNativeMptProofV1,
    light_client::{
        bsc::{
            BscFinalityV1, BscHeaderSegmentV1, BscLcEvidenceV1, BscProofAnchorV1, BscSourceProofV1,
            BscStoredCheckpointRefV1,
        },
        ethereum::{
            EthereumAncestryV1, EthereumEventSelectorV1, EthereumFinalizedAncestorV1,
            EthereumHeaderSegmentV1, EthereumHistoryProofV1, EthereumLcAdvanceV1,
            EthereumLcEvidenceV1, EthereumLogRefV1, EthereumProofAnchorV1, EthereumSourceProofV1,
            EthereumStoredCheckpointRefV1,
        },
        proof::SccpLcSegmentV1,
        shape::tests::{fixtures, frame},
        ton::{
            TonBackLinkV1, TonLcEvidenceV1, TonMasterchainAnchorV1, TonShardLinkV1,
            TonSignedBlockV1, TonSourceProofV1,
        },
    },
};

fn headers(lengths: &[usize]) -> Vec<Vec<u8>> {
    lengths.iter().map(|length| vec![7; *length]).collect()
}

/// Every advance variant, with more than one element where the count matters.
fn advances() -> Vec<SccpLcAdvanceV1> {
    let mut values = fixtures();
    let repeated = values
        .iter()
        .cloned()
        .map(|mut value| {
            match &mut value {
                SccpLcAdvanceV1::Ethereum(advance) => advance.updates.extend_from_within(..),
                SccpLcAdvanceV1::Bsc(advance) => advance.steps.extend_from_within(..),
                SccpLcAdvanceV1::Ton(advance) | SccpLcAdvanceV1::TonTestnet(advance) => {
                    advance.hops.extend_from_within(..);
                }
                SccpLcAdvanceV1::Solana(advance) => advance.seconds *= 2,
                SccpLcAdvanceV1::Backfill { segment } => {
                    *segment = SccpLcSegmentV1::Bsc(BscHeaderSegmentV1 {
                        headers: headers(&[3, 0, 200]),
                    });
                }
            }
            value
        })
        .collect::<Vec<_>>();
    values.extend(repeated);
    values
}

fn update() -> crate::ethereum_source::EthereumNativeLightClientUpdateV1 {
    fixtures()
        .into_iter()
        .find_map(|value| match value {
            SccpLcAdvanceV1::Ethereum(EthereumLcAdvanceV1 { updates }) => {
                updates.into_iter().next()
            }
            _ => None,
        })
        .expect("an update")
}

fn ton_blocks() -> Vec<TonSignedBlockV1> {
    fixtures()
        .into_iter()
        .filter_map(|value| match value {
            SccpLcAdvanceV1::Ton(advance) => advance.hops.into_iter().next(),
            _ => None,
        })
        .map(|hop| hop.block)
        .collect()
}

fn mpt() -> EthereumNativeMptProofV1 {
    EthereumNativeMptProofV1 {
        nodes: headers(&[32, 5]),
    }
}

fn ancestries() -> [EthereumAncestryV1; 3] {
    [
        EthereumAncestryV1::SameBlock,
        EthereumAncestryV1::HeaderChain(EthereumHeaderSegmentV1 {
            headers: headers(&[500, 0, 130]),
        }),
        EthereumAncestryV1::HistoryContract(EthereumHistoryProofV1 {
            account_proof: mpt(),
            storage_proof: mpt(),
        }),
    ]
}

fn proofs() -> Vec<SccpSourceProofV1> {
    let event = EthereumEventSelectorV1::TransferToTaira(EthereumLogRefV1 { log_index: 3 });
    let mut values = Vec::new();
    for ancestry in ancestries() {
        for anchor in [
            EthereumProofAnchorV1::FinalityUpdate(Box::new(update())),
            EthereumProofAnchorV1::StoredCheckpoint(EthereumStoredCheckpointRefV1 {
                source_height: 9,
            }),
        ] {
            values.push(SccpSourceProofV1::Ethereum(EthereumSourceProofV1 {
                anchor,
                ancestry: ancestry.clone(),
                event_header: vec![1; 600],
                transaction_index: 4,
                receipt_proof: mpt(),
                event,
            }));
        }
    }
    for anchor in [
        BscProofAnchorV1::Finality(finality()),
        BscProofAnchorV1::StoredCheckpoint(BscStoredCheckpointRefV1 { source_height: 9 }),
    ] {
        values.push(SccpSourceProofV1::Bsc(BscSourceProofV1 {
            anchor,
            headers: headers(&[600, 601]),
            transaction_index: 4,
            receipt_proof: mpt(),
            event,
        }));
    }
    for block in ton_blocks() {
        let link = TonBackLinkV1 {
            fresh: block.clone(),
            state_proof: vec![2; 40],
            block_id: block.block_id,
            header_proof: vec![3; 900],
        };
        for masterchain in [
            TonMasterchainAnchorV1::Signed(block.clone()),
            TonMasterchainAnchorV1::BackLink(link),
        ] {
            let proof = TonSourceProofV1 {
                masterchain,
                shard_blocks: vec![
                    TonShardLinkV1 {
                        block_id: block.block_id,
                        header_proof: vec![4; 70],
                    };
                    2
                ],
                event_block_proof: vec![5; 80],
                transaction: vec![6; 90],
                transaction_lt: 7,
                message_index: 8,
                minter: [9; 32],
            };
            values.push(SccpSourceProofV1::Ton(proof.clone()));
            values.push(SccpSourceProofV1::TonTestnet(proof));
        }
    }
    values.push(SccpSourceProofV1::Solana(
        crate::solana::proof::SolanaSourceProofV1 {
            program: [1; 32],
            record: vec![2; 300],
            attestation: crate::solana::attestation::SolanaAttestationV1 {
                generation: 3,
                signers: 7,
                signature: [4; 96],
            },
        },
    ));
    values
}

fn finality() -> BscFinalityV1 {
    BscFinalityV1 {
        set_id: 17,
        successor_set_id: Some(18),
        attestation: vec![3; 150],
    }
}

fn records() -> Vec<SccpLcEvidenceV1> {
    let mut values = vec![
        SccpLcEvidenceV1::Ethereum(EthereumLcEvidenceV1::Update(Box::new(update()))),
        SccpLcEvidenceV1::Bsc(BscLcEvidenceV1 {
            finality: finality(),
            headers: headers(&[600, 0]),
        }),
    ];
    values.extend(ancestries().map(|ancestry| {
        SccpLcEvidenceV1::Ethereum(EthereumLcEvidenceV1::FinalizedAncestor(Box::new(
            EthereumFinalizedAncestorV1 {
                update: update(),
                ancestry,
                header: vec![1; 610],
            },
        )))
    }));
    for block in ton_blocks() {
        values.push(SccpLcEvidenceV1::Ton(TonLcEvidenceV1 {
            block: block.clone(),
        }));
        values.push(SccpLcEvidenceV1::TonTestnet(TonLcEvidenceV1 { block }));
    }
    values
}

#[test]
fn advances_ask_for_the_work_of_the_decoded_value() {
    for value in advances() {
        let bytes = value.to_bytes().expect("bounded");
        assert_eq!(advance(&bytes), value.work(bytes.len()), "{value:?}");
    }
}

#[test]
fn source_proofs_ask_for_the_work_of_the_decoded_value() {
    let proofs = proofs();
    assert_eq!(proofs.len(), 17);
    for value in proofs {
        let bytes = value.to_bytes().expect("bounded");
        assert_eq!(source_proof(&bytes), value.work(bytes.len()), "{value:?}");
    }
}

#[test]
fn evidence_asks_for_the_work_of_the_decoded_value() {
    let records = records();
    assert_eq!(records.len(), 9);
    for value in records {
        let bytes = value.to_bytes().expect("bounded");
        assert_eq!(evidence(&bytes), value.work(bytes.len()), "{value:?}");
    }
}

/// A sender cannot raise a price beyond what the frame holds, or make the reader loop, with a
/// count that has no elements behind it.
#[test]
fn a_frame_without_readable_counts_asks_for_no_check() {
    let bytes_only = |len: usize| SccpVerifierWorkV1::default().with_frame_bytes(len);
    let wrap = |bytes: Vec<u8>| SccpLcAdvanceBytesV1::new(bytes).expect("bounded");
    let value = SccpLcAdvanceV1::Ethereum(EthereumLcAdvanceV1 { updates: vec![] });
    let bytes = value.to_frame().expect("frame");
    let payload = frame_payload::<SccpLcAdvanceV1>(&bytes)
        .expect("canonical")
        .to_vec();
    let mut huge = payload.clone();
    huge[6..14].copy_from_slice(&u64::MAX.to_le_bytes());
    let mut unknown = payload.clone();
    unknown[..4].copy_from_slice(&9_u32.to_le_bytes());
    let mut trailing = payload;
    trailing.push(0);
    for payload in [huge, unknown, trailing, Vec::new()] {
        let bytes = wrap(frame(&payload));
        assert_eq!(advance(&bytes), bytes_only(bytes.len()), "{payload:?}");
    }
    let mut damaged = bytes.clone();
    *damaged.last_mut().expect("payload") ^= 1;
    for bytes in [damaged, vec![1], Vec::new()] {
        // Empty bytes are not a frame that an instruction can carry.
        let Ok(bytes) = SccpLcAdvanceBytesV1::new(bytes) else {
            continue;
        };
        assert_eq!(advance(&bytes), bytes_only(bytes.len()));
    }
    // A proof is not an advance: the schema in the frame's header differs.
    let proof = proofs().remove(0).to_frame().expect("frame");
    let bytes = wrap(proof);
    assert_eq!(advance(&bytes), bytes_only(bytes.len()));
}
