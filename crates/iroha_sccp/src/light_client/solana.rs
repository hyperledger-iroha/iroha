//! The light client of Solana (`specs/sccp.md` §4.13.6): events and clocks that Taira's own
//! committee attested. It keeps no validator set, no checkpoint and no evidence of conflicts.

use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::{
        inbound::SccpSourceLocatorV1,
        light_client::{SccpLcHeadV1, SccpLcPointV1},
        outbound::SccpVoidKindV1,
    },
};

use super::{
    prepared::{SccpNativeEventV1, SccpSourceSenderV1},
    proof::{SccpNormalizedEventV1, SccpSourceEmitterV1},
};
use crate::{
    solana::{
        proof::{SolanaLcAdvanceV1, SolanaProofError, SolanaSourceProofV1, SolanaVerifierV1},
        record::{SolanaEventV1, SolanaRecordError},
    },
    v1::{hashes::payload_hash, payload::SccpTransferPayloadRefV1},
};

/// Whether an advance names a later clock than the head. The signature is not checked.
pub(super) const fn claims_progress(advance: &SolanaLcAdvanceV1, head: &SccpLcHeadV1) -> bool {
    advance.seconds > head.latest_finalized.source_height
}

/// Check an advance and return the new head, or `None` when the head is already there.
pub(super) fn apply_advance(
    verifier: &SolanaVerifierV1<'_>,
    head: &SccpLcHeadV1,
    advance: &SolanaLcAdvanceV1,
) -> Result<Option<SccpLcHeadV1>, SolanaProofError> {
    let next = verifier.advance(head.latest_finalized.source_height, advance)?;
    Ok(next.map(|latest_finalized| SccpLcHeadV1 {
        latest_set_id: head.latest_set_id,
        latest_finalized,
        last_progress_taira_ms: verifier.taira_now_ms,
    }))
}

/// Check a proof for `route` and return its event with the point that orders it.
pub(super) fn verify_proof(
    verifier: &SolanaVerifierV1<'_>,
    route: SccpNetworkV1,
    proof: &SolanaSourceProofV1,
) -> Result<(SccpNativeEventV1, SccpLcPointV1), SolanaProofError> {
    let record = verifier.open(proof)?;
    let point = verifier.point(record.time_ms / 1_000)?;
    let emitter = SccpSourceEmitterV1::Solana {
        program: proof.program,
        route: record.route,
    };
    let locator = SccpSourceLocatorV1 {
        source_height: point.source_height,
        block_hash: point.block_hash,
        index_in_block: 0,
    };
    let event = match record.event {
        SolanaEventV1::Burn {
            message_id,
            payload,
        } => {
            let decoded = SccpTransferPayloadRefV1::decode(payload)
                .map_err(|_| SolanaRecordError::BadField)?;
            let sender = decoded
                .sender
                .bytes
                .try_into()
                .map(SccpSourceSenderV1::Solana)
                .map_err(|_| SolanaRecordError::BadField)?;
            if decoded.source() != Some(route) || decoded.sender.codec != sender.codec() {
                return Err(SolanaRecordError::BadField.into());
            }
            SccpNormalizedEventV1::TransferToTaira {
                emitter,
                message_id,
                sender,
                nonce: decoded.nonce,
                payload_hash: payload_hash(payload),
                locator,
            }
        }
        SolanaEventV1::Checkpoint {
            height,
            id,
            installed: Some(installed),
        } => SccpNormalizedEventV1::Rotation {
            emitter,
            generation: installed.generation,
            committee_root: installed.root,
            until_ms: installed.until_ms,
            start_height: height.checked_add(1).ok_or(SolanaRecordError::BadField)?,
            checkpoint_id: id,
            source_time_ms: record.time_ms,
            locator,
        },
        SolanaEventV1::Checkpoint {
            installed: None, ..
        } => return Err(SolanaProofError::NoEvent),
        SolanaEventV1::Void { nonce, message_id } => SccpNormalizedEventV1::Void {
            emitter,
            kind: if message_id.is_some() {
                SccpVoidKindV1::Expired
            } else {
                SccpVoidKindV1::Frozen
            },
            first_nonce: nonce,
            count: 1,
            message_id_or_zero: message_id.unwrap_or_default(),
            locator,
        },
        SolanaEventV1::Mint { nonce, message_id } => SccpNormalizedEventV1::Finalized {
            emitter,
            message_id,
            nonce,
            amount: None,
            locator,
        },
    };
    Ok((event, point))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        solana::{
            proof::tests::{NOW_SECONDS, PROGRAM, ROUTE, Taira},
            record::{BURN_MAGIC, CHECKPOINT_MAGIC, MINT_MAGIC, VOID_MAGIC},
        },
        v1::payload::SccpTransferPayloadV1,
    };

    const NETWORK: SccpNetworkV1 = SccpNetworkV1::SolanaMainnet;
    const EMITTER: SccpSourceEmitterV1 = SccpSourceEmitterV1::Solana {
        program: PROGRAM,
        route: ROUTE,
    };

    fn record(magic: &[u8; 8], fields: &[&[u8]]) -> Vec<u8> {
        let time = (NOW_SECONDS * 1_000).to_be_bytes();
        [&[magic.as_slice(), &ROUTE, &time], fields]
            .concat()
            .concat()
    }

    fn payload(source: SccpNetworkV1, sender: Vec<u8>) -> Vec<u8> {
        SccpTransferPayloadV1::inbound(source, 12, 1, 500, sender, b"recipient".to_vec())
            .and_then(|payload| payload.encode())
            .expect("a payload")
    }

    fn event(record: Vec<u8>) -> Result<SccpNativeEventV1, SolanaProofError> {
        let taira = Taira::new();
        let verifier = taira.verifier();
        let (event, point) = verify_proof(&verifier, NETWORK, &taira.proof(record))?;
        assert_eq!(Ok(point), verifier.point(NOW_SECONDS));
        Ok(event)
    }

    fn locator() -> SccpSourceLocatorV1 {
        let point = Taira::new()
            .verifier()
            .point(NOW_SECONDS)
            .expect("a point in time");
        SccpSourceLocatorV1 {
            source_height: NOW_SECONDS,
            block_hash: point.block_hash,
            index_in_block: 0,
        }
    }

    #[test]
    fn a_burn_becomes_a_transfer_from_its_owner() {
        let payload = payload(NETWORK, vec![7; 32]);
        assert_eq!(
            event(record(BURN_MAGIC, &[&[6; 32], &payload])),
            Ok(SccpNormalizedEventV1::TransferToTaira {
                emitter: EMITTER,
                message_id: [6; 32],
                sender: SccpSourceSenderV1::Solana([7; 32]),
                nonce: 12,
                payload_hash: payload_hash(&payload),
                locator: locator(),
            })
        );
    }

    #[test]
    fn a_burn_with_a_foreign_payload_is_refused() {
        let refused = Err(SolanaProofError::Record(SolanaRecordError::BadField));
        let foreign = payload(SccpNetworkV1::BscMainnet, vec![7; 20]);
        for payload in [foreign, b"no payload".to_vec()] {
            assert_eq!(event(record(BURN_MAGIC, &[&[6; 32], &payload])), refused);
        }
    }

    #[test]
    fn a_checkpoint_counts_only_as_a_rotation() {
        let checkpoint = |height: u64, generation: u64, until_ms: u64, root: [u8; 32]| {
            event(record(
                CHECKPOINT_MAGIC,
                &[
                    &height.to_be_bytes(),
                    &[6; 32],
                    &generation.to_be_bytes(),
                    &until_ms.to_be_bytes(),
                    &root,
                ],
            ))
        };
        assert_eq!(
            checkpoint(40, 3, 9_000, [8; 32]),
            Ok(SccpNormalizedEventV1::Rotation {
                emitter: EMITTER,
                generation: 3,
                committee_root: [8; 32],
                until_ms: 9_000,
                start_height: 41,
                checkpoint_id: [6; 32],
                source_time_ms: NOW_SECONDS * 1_000,
                locator: locator(),
            })
        );
        assert_eq!(
            checkpoint(40, 0, 0, [0; 32]),
            Err(SolanaProofError::NoEvent)
        );
        assert_eq!(
            checkpoint(u64::MAX, 3, 9_000, [8; 32]),
            Err(SolanaProofError::Record(SolanaRecordError::BadField))
        );
    }

    #[test]
    fn voids_and_mints_name_one_nonce() {
        for (id, kind) in [
            ([0; 32], SccpVoidKindV1::Frozen),
            ([6; 32], SccpVoidKindV1::Expired),
        ] {
            assert_eq!(
                event(record(VOID_MAGIC, &[&5_u64.to_be_bytes(), &id])),
                Ok(SccpNormalizedEventV1::Void {
                    emitter: EMITTER,
                    kind,
                    first_nonce: 5,
                    count: 1,
                    message_id_or_zero: id,
                    locator: locator(),
                })
            );
        }
        assert_eq!(
            event(record(MINT_MAGIC, &[&5_u64.to_be_bytes(), &[6; 32]])),
            Ok(SccpNormalizedEventV1::Finalized {
                emitter: EMITTER,
                message_id: [6; 32],
                nonce: 5,
                amount: None,
                locator: locator(),
            })
        );
    }

    #[test]
    fn an_advance_moves_only_the_clock() {
        let taira = Taira::new();
        let verifier = taira.verifier();
        let head = SccpLcHeadV1 {
            latest_set_id: 4,
            latest_finalized: verifier.point(NOW_SECONDS - 600).expect("a time"),
            last_progress_taira_ms: 1,
        };
        let advance = taira.clock(NOW_SECONDS);
        assert!(claims_progress(&advance, &head));
        let next = apply_advance(&verifier, &head, &advance)
            .expect("a good advance")
            .expect("a later clock");
        assert_eq!(next.latest_set_id, 4);
        assert_eq!(Ok(next.latest_finalized), verifier.point(NOW_SECONDS));
        assert_eq!(next.last_progress_taira_ms, verifier.taira_now_ms);
        assert!(!claims_progress(&advance, &next));
        assert_eq!(apply_advance(&verifier, &next, &advance), Ok(None));
    }
}
