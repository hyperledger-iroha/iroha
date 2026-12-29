//! One negative fact for restart of the immutable Taira prefix. Only the
//! original direct signed Network instruction can admit forgery evidence.
//! Inspect dispatch envelopes on the complete executed image (including lane
//! expansions). Never interpret old accounts, signatures or action payloads.
//! The caller must still verify every original context delta and both State cuts.

use super::{
    FinalityReadError, MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof, TairaHistoryV1,
    TairaOriginV1, field, malformed, need,
};
use norito::{Error, core as codec};
use sha2::{Digest as _, Sha256};

const SUBMIT: &str = "iroha.instruction.v1::sccp::SubmitSccpForgeryEvidenceV1";

impl TairaOriginV1 {
    /// Original signed NPoS penalty delay in blocks. The pinned proposal has
    /// one sumeragi_npos_parameters directive, at Network 0, instruction 38.
    ///
    /// # Errors
    /// Refuses a missing or changed original policy.
    pub fn sccp_slashing_delay_blocks(&self) -> Result<u64, FinalityReadError> {
        // Full signed custom parameter JSON, located as in origin::fee_policy.
        // Its slashing_delay_blocks is immutable, independent of later updates.
        const POLICY: [u8; 32] = [
            0x74, 0xf6, 0x35, 0xc0, 0x1d, 0xe3, 0x7a, 0xc3, 0x7d, 0x37, 0x2e, 0x33, 0xef, 0xe2,
            0x8e, 0x94, 0x77, 0x4f, 0x2d, 0xaf, 0x5d, 0x77, 0xd5, 0xd6, 0xf9, 0xd5, 0x84, 0x06,
            0xad, 0x3e, 0x5a, 0x19,
        ];
        let policy = self
            .proposal
            .get(13513..13856)
            .ok_or_else(|| malformed("missing original Taira NPoS policy"))?;
        need(
            <[u8; 32]>::from(Sha256::digest(policy)) == POLICY,
            "original Taira NPoS penalty policy differs",
        )?;
        Ok(3_600)
    }
}

impl TairaHistoryV1 {
    /// Check the exact last authenticated archive carrier, including genesis,
    /// for absence of any direct SCCP forgery submission, even a rejected one.
    /// This grants no claim, payment or authority over earlier carriers.
    ///
    /// # Errors
    /// Refuses current-format history, a different proof, unsupported dispatch
    /// shapes, missing indexed results or any forgery submission.
    pub fn require_no_sccp_submit(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> Result<(), FinalityReadError> {
        let (height, tip) = self
            .native
            .decisions
            .last_key_value()
            .ok_or_else(|| malformed("missing original Taira decision"))?;
        let roster = &tip.schedule.current.committee;
        // The wire pin is installed only after the archive verifier checks the
        // entire executed projection against the certified hash and length.
        need(
            !self.current
                && proof.height() == *height
                && proof.block_header.try_hash().map_err(malformed)? == tip.block_hash
                && proof.committee.len() == roster.len()
                && proof.committee.iter().zip(roster).all(|(row, member)| {
                    row.public_key == *member.validator.public_key()
                        && row.proof_of_possession == member.proof_of_possession
                })
                && proof.block_wire.len() <= MAX_FINALITY_BLOCK_BYTES
                && <[u8; 32]>::from(Sha256::digest(&proof.block_wire)) == self.archive_wire_sha256,
            "SCCP inspection requires the exact authenticated Taira archive tip",
        )?;
        let checked = codec::classify_decode_attempt(|| {
            codec::with_decode_limits_scope(
                norito::canonical_decode_limits(proof.block_wire.len()),
                || {
                    let _flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
                    let payload = proof
                        .block_wire
                        .get(1 + codec::Header::SIZE..)
                        .ok_or(Error::LengthMismatch)?;
                    let [_, body, result, _] = fields(payload)?;
                    let [_, inputs, _, _, _, _, _, _] = fields(body)?;
                    let [applied] =
                        fields(result.strip_prefix(&[1]).ok_or(Error::LengthMismatch)?)?;
                    let [events, _, _, _, _, _, _] = fields(applied)?;
                    check_network(*height, inputs, events)
                },
            )
        });
        codec::reset_decode_state();
        Ok(checked?)
    }
}

// The predecessor uses compact field lengths, u64 sequence counts and
// u32 enum tags. Require complete fixed envelopes and no trailing bytes.
// All accessed fields, including encoded empty collections, have a body.
fn fields<const N: usize>(mut rest: &[u8]) -> Result<[&[u8]; N], Error> {
    let mut fields = [&[][..]; N];
    for slot in &mut fields {
        *slot = field(&mut rest)?;
        if slot.is_empty() {
            return Err(Error::LengthMismatch);
        }
    }
    if !rest.is_empty() {
        return Err(Error::LengthMismatch);
    }
    Ok(fields)
}

fn tagged(bytes: &[u8]) -> Result<(u32, &[u8]), Error> {
    let (tag, body) = bytes
        .split_first_chunk::<4>()
        .ok_or(Error::LengthMismatch)?;
    let [payload] = fields(body)?;
    Ok((u32::from_le_bytes(*tag), payload))
}

fn sequence(bytes: &[u8]) -> Result<(usize, &[u8]), Error> {
    let (count, width) = codec::inspect_seq_len_slice(bytes)?;
    let rows = bytes.get(width..).ok_or(Error::LengthMismatch)?;
    if count > rows.len() {
        return Err(Error::LengthMismatch);
    }
    Ok((count, rows))
}

fn check_instruction(bytes: &[u8]) -> Result<(), Error> {
    let [label, framed] = fields(bytes)?;
    let [name] = fields(label)?;
    let id = std::str::from_utf8(name).map_err(|_| Error::LengthMismatch)?;
    if !crate::isi::is_well_formed_wire_id(id) {
        return Err(Error::LengthMismatch);
    }
    if id == SUBMIT {
        return Err(Error::Message(
            "Taira archive contains an SCCP forgery submission".into(),
        ));
    }
    let (len, payload) = sequence(framed)?;
    if len != payload.len() {
        return Err(Error::LengthMismatch);
    }
    // The predecessor's opaque instruction frames declare fixed or compact V1.
    let flags = codec::from_bytes_view(payload)?.flags();
    if flags != 0 && flags != codec::default_encode_flags() {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}

fn check_input(height: u64, bytes: &[u8]) -> Result<(), Error> {
    let signed = match tagged(bytes)? {
        (0, signed) => signed,
        (4, _) if height > 1 => return Ok(()), // Anonymous ballot, no signed action.
        // No sealed inputs in this archive. A reveal could itself carry a Submit.
        _ => return Err(Error::LengthMismatch),
    };
    let [_, intent, _] = fields(signed)?;
    let [_, _, _, executable, _, _, _, _, _] = fields(intent)?;
    let (kind, body) = tagged(executable)?;
    if kind == 1 && height > 1 {
        // A contract invocation cannot supply a direct signed instruction.
        fields::<4>(body)?;
        return Ok(());
    }
    if kind != 0 && !(kind == 4 && height > 1) {
        return Err(Error::LengthMismatch);
    }
    let (count, mut items) = sequence(body)?;
    if count == 0 {
        return Err(Error::LengthMismatch);
    }
    for _ in 0..count {
        let item = field(&mut items)?;
        if kind == 0 {
            check_instruction(item)?;
        } else {
            match tagged(item)? {
                (0, instruction) => check_instruction(instruction)?,
                (1, invocation) => {
                    fields::<4>(invocation)?;
                }
                _ => return Err(Error::LengthMismatch),
            }
        }
    }
    if !items.is_empty() {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}

// Match the archived execution order used by RetainedHistory::project.
// Keep rejected inputs in the scan, so no result can hide a forbidden label.
fn check_network(height: u64, inputs: &[u8], events: &[u8]) -> Result<(), Error> {
    let (count, mut inputs) = sequence(inputs)?;
    let (event_count, mut events) = sequence(events)?;
    let mut position = 0usize;
    let mut timer = false;
    for _ in 0..event_count {
        let network = match tagged(field(&mut events)?)? {
            (6, start) if position == 0 && !timer => {
                fields::<2>(start)?;
                continue;
            }
            (5, time) if position == count => {
                fields::<2>(time)?;
                timer = true;
                continue;
            }
            (0, network) => network,
            (3, lifecycle) => fields::<2>(lifecycle)?[0],
            _ => return Err(Error::LengthMismatch),
        };
        let [index, execution, _] = fields(network)?;
        let index = u32::from_le_bytes(index.try_into().map_err(|_| Error::LengthMismatch)?);
        if timer || position >= count || index as usize != position {
            return Err(Error::LengthMismatch);
        }
        let [status, _, _, _] = fields(execution)?;
        let (tag, detail) = status.split_first().ok_or(Error::LengthMismatch)?;
        if !matches!(*tag, 0 | 1) {
            return Err(Error::LengthMismatch);
        }
        fields::<1>(detail)?;
        check_input(height, field(&mut inputs)?)?;
        position += 1;
    }
    if position != count || !inputs.is_empty() || !events.is_empty() {
        return Err(Error::LengthMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sumeragi_finality::taira_history::tests::proof;

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn pinned_genesis_has_the_original_sccp_penalty_delay() {
        let mut origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
        assert_eq!(origin.sccp_slashing_delay_blocks().unwrap(), 3_600);
        let policy: norito::json::Value =
            norito::json::from_slice(&origin.proposal[13513..13856]).unwrap();
        assert_eq!(policy["slashing_delay_blocks"].as_u64(), Some(3_600));
        origin.proposal[13513] ^= 1;
        assert!(origin.sccp_slashing_delay_blocks().is_err());
        origin.proposal.clear();
        assert!(origin.sccp_slashing_delay_blocks().is_err());
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn sccp_requires_exact_authenticated_archived_tip_even_after_refusal() {
        let first = proof(1);
        let second = proof(2);
        let third = proof(3);
        let mut walk = TairaOriginV1::authenticate(&first).unwrap().into_history();
        walk.require_no_sccp_submit(&first).unwrap();
        assert!(walk.require_no_sccp_submit(&second).is_err());
        assert!(walk.advance(&third).is_err());
        walk.require_no_sccp_submit(&first).unwrap();

        walk.advance_with_lane_merge(&second).unwrap();
        walk.require_no_sccp_submit(&second).unwrap();
        assert!(walk.require_no_sccp_submit(&first).is_err());
        let mut different = second.clone();
        different.committee.swap(0, 1);
        assert!(walk.require_no_sccp_submit(&different).is_err());
        let mut different = second.clone();
        different.block_header.creation_time_ms += 1;
        assert!(walk.require_no_sccp_submit(&different).is_err());
        let mut different = second.clone();
        different.block_wire = third.block_wire.clone();
        assert!(walk.require_no_sccp_submit(&different).is_err());
        let mut changed = second.clone();
        *changed.block_wire.last_mut().unwrap() ^= 1;
        assert!(walk.require_no_sccp_submit(&changed).is_err());
        walk.require_no_sccp_submit(&second).unwrap();
        walk.advance(&third).unwrap();
        walk.require_no_sccp_submit(&third).unwrap();
        walk.current = true;
        assert!(walk.require_no_sccp_submit(&third).is_err());
    }

    // Mutate only the projection, without constructing or accepting a certificate.
    fn record(rows: &[&[u8]]) -> Vec<u8> {
        let mut result = Vec::new();
        for row in rows {
            codec::write_len_to_vec(&mut result, row.len() as u64);
            result.extend_from_slice(row);
        }
        result
    }

    fn variant(tag: u32, bytes: &[u8]) -> Vec<u8> {
        let mut result = tag.to_le_bytes().to_vec();
        result.extend(record(&[bytes]));
        result
    }

    fn one(row: &[u8]) -> Vec<u8> {
        let mut result = 1u64.to_le_bytes().to_vec();
        result.extend(record(&[row]));
        result
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn direct_or_batched_submit_is_refused_even_with_rejected_status() {
        let _flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
        assert_eq!(
            crate::isi::wire_id_of::<crate::isi::sccp::SubmitSccpForgeryEvidenceV1>(),
            Some(SUBMIT)
        );
        let second = proof(2);
        let [_, body, result, _] = fields(&second.block_wire[1 + codec::Header::SIZE..]).unwrap();
        let inputs = fields::<8>(body).unwrap()[1];
        let [applied] = fields(&result[1..]).unwrap();
        let events = fields::<7>(applied).unwrap()[0];
        check_network(2, inputs, events).unwrap();
        let [entry] = fields(sequence(inputs).unwrap().1).unwrap();
        let [sig, intent, witness] = fields(tagged(entry).unwrap().1).unwrap();
        let tx = fields::<9>(intent).unwrap();
        let [instruction] = fields(sequence(tagged(tx[3]).unwrap().1).unwrap().1).unwrap();
        let frame = fields::<2>(instruction).unwrap()[1];
        let input = |executable: &[u8]| {
            let mut parts = tx;
            parts[3] = executable;
            one(&variant(0, &record(&[sig, &record(&parts), witness])))
        };
        let [event] = fields(sequence(events).unwrap().1).unwrap();
        let [index, execution, receipt] = fields(tagged(event).unwrap().1).unwrap();
        let [status, a, b, c] = fields(execution).unwrap();
        let output = |position: &[u8], kind: u8| {
            let mut status = status.to_vec();
            status[0] = kind;
            one(&variant(
                0,
                &record(&[position, &record(&[&status, a, b, c]), receipt]),
            ))
        };
        assert_eq!(output(index, 0), events);
        assert_eq!(input(tx[3]), inputs);
        let rejected = output(index, 1);
        check_network(2, inputs, &rejected).unwrap();
        let forbidden = record(&[&record(&[SUBMIT.as_bytes()]), frame]);
        let batch = |isi: &[u8]| variant(4, &one(&variant(0, isi)));
        check_network(2, &input(&batch(instruction)), events).unwrap();
        for executable in [variant(0, &one(&forbidden)), batch(&forbidden)] {
            for outcomes in [events, rejected.as_slice()] {
                assert!(matches!(
                    check_network(2, &input(&executable), outcomes),
                    Err(Error::Message(message)) if message.contains("forgery submission")
                ));
            }
        }
        for invalid in [
            one(&variant(2, tagged(entry).unwrap().1)),
            input(&variant(99, &one(instruction))),
            input(&variant(4, &one(&variant(2, instruction)))),
            input(&variant(0, &0u64.to_le_bytes())),
            0u64.to_le_bytes().to_vec(),
        ] {
            assert!(check_network(2, &invalid, events).is_err());
        }
        assert!(check_network(2, inputs, &output(index, 2)).is_err());
        assert!(check_network(2, inputs, &output(&1u32.to_le_bytes(), 0)).is_err());
        assert!(check_network(2, inputs, &events[..events.len() - 1]).is_err());
        assert!(check_network(2, inputs, &0u64.to_le_bytes()).is_err());
    }
}
