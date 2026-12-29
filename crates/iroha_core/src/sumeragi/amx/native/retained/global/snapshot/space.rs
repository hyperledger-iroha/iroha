//! Original-pool JSON destinations for a Global AMX foreign tracker.
//!
//! A tracker carries at most two complete epochs. Their only retained heap
//! allocations are committee arrays, compact peer keys and proof byte arrays.
//! We stage their exact charges on the stack until the row ledger is funded.

use super::*;
use arrayvec::ArrayVec;
use iroha_crypto::{
    Algorithm, ChargedPublicKey, MAX_PUBLIC_KEY_PAYLOAD_BYTES, PreparedPublicKeyDecode,
    PublicKeyJsonAdmissionError,
};
use iroha_data_model::{
    NetworkId,
    sumeragi::epoch::{MAX_VALIDATORS, ValidatorCommitteeMemberV1},
};
use iroha_model_base::peer::PeerId;
use norito::json::scratch::{AdmittedScratch, ScratchAdmissionError};

type Held = ArrayVec<AllocationCharge, { 2 * (1 + 2 * MAX_VALIDATORS) }>;

fn key(parser: &mut Parser<'_>, budget: &AllocationBudget) -> Result<ChargedPublicKey, Failure> {
    // Two canonical u64 varints followed by the compact payload in hex.
    // Reject oversized input before the shared parser allocates any text.
    let mut lookahead = *parser;
    lookahead.skip_ws();
    lookahead.skip_string_bounded(2 * (2 * 10 + MAX_PUBLIC_KEY_PAYLOAD_BYTES))?;
    PreparedPublicKeyDecode::try_from_json(parser, budget).map_err(|error| match error {
        PublicKeyJsonAdmissionError::Allocation(error) => Failure::NativeAmx(error.into()),
        PublicKeyJsonAdmissionError::Json(error) => Failure::Serialization(error),
        PublicKeyJsonAdmissionError::Codec(error) => {
            // The enclosing restore classifies live scopes and missing key parsers.
            Failure::Serialization(json::Error::from_decode_resource(error))
        }
    })
}

#[allow(
    unsafe_code,
    reason = "the two decoded allocations enter the private row ledger before publication"
)]
fn member(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
    held: &mut Held,
) -> Result<ValidatorCommitteeMemberV1, Failure> {
    let mut map = json::MapVisitor::new(parser)?;
    let mut validator: Option<ChargedPublicKey> = None;
    let mut proof = None;
    while let Some(field) = next_key(&mut map)? {
        match field {
            "validator" if validator.is_none() => {
                validator = Some(map.parse_value_with_parser_typed(|p| key(p, budget))?);
            }
            "proof_of_possession" if proof.is_none() => {
                // Test DOM values may place proof before validator. Admit only
                // published proof widths, and require the exact suite as soon
                // as both fields are present.
                let bls = Algorithm::BlsNormal.signature_payload_len();
                let ml_dsa = Algorithm::MlDsa.signature_payload_len();
                proof = Some(map.parse_value_with_parser_typed(|p| {
                    p.parse_array_with(
                        |count| {
                            if (count != bls && count != ml_dsa)
                                || validator.as_ref().is_some_and(|key| {
                                    key.get().algorithm().signature_payload_len() != count
                                })
                            {
                                return Err(invalid().into());
                            }
                            destination(count, bls.max(ml_dsa), budget)
                        },
                        |p| Ok(u8::json_deserialize(p)?),
                        |proof, byte| proof.push_reserved(byte),
                    )
                })?);
            }
            _ => return Err(invalid().into()),
        }
    }
    map.finish()?;
    let validator = required(validator, "validator")?;
    let proof = required(proof, "proof_of_possession")?;
    let algorithm = validator.get().try_algorithm().map_err(|_| invalid())?;
    if !matches!(algorithm, Algorithm::BlsNormal | Algorithm::MlDsa)
        || proof.as_slice().len() != algorithm.signature_payload_len()
    {
        return Err(invalid().into());
    }
    // SAFETY: both allocations are exact, fully initialized and never mutated.
    // The committee bound guarantees both free slots. The enclosing row keeps
    // every charge until all partial values have been destroyed on error.
    let (validator, key_charge) = unsafe { validator.into_allocation_parts() };
    let (proof_of_possession, proof_charge) = unsafe { proof.into_allocation_parts() };
    held.push(key_charge);
    held.push(proof_charge);
    Ok(ValidatorCommitteeMemberV1 {
        validator: PeerId::new(validator),
        proof_of_possession,
    })
}

#[allow(
    unsafe_code,
    reason = "the committee and its nested allocations remain in one private tracker"
)]
fn committee(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
    held: &mut Held,
) -> Result<Vec<ValidatorCommitteeMemberV1>, Failure> {
    let members = parser.parse_array_with(
        |count| {
            if !(4..=MAX_VALIDATORS).contains(&count) || !(count - 1).is_multiple_of(3) {
                return Err(invalid().into());
            }
            destination(count, MAX_VALIDATORS, budget)
        },
        |p| member(p, budget, held),
        |members, value| members.push_reserved(value),
    )?;
    // SAFETY: at most one original array per epoch follows the charges for
    // this epoch's keys and proofs. No code mutates its length or backing.
    let (members, charge) = unsafe { members.into_allocation_parts() };
    held.push(charge);
    Ok(members)
}

fn network(parser: &mut Parser<'_>) -> Result<NetworkId, json::Error> {
    let text = parser.parse_string_with_buffer(|size| {
        if size != NETWORK_BYTES {
            return Err(invalid());
        }
        Ok([0_u8; NETWORK_BYTES])
    })?;
    std::str::from_utf8(&text)
        .map_err(|_| invalid())?
        .parse()
        .map_err(|_| invalid())
}

fn context(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
    held: &mut Held,
) -> Result<ValidatorEpochContextV1, Failure> {
    let mut map = json::MapVisitor::new(parser)?;
    let mut layout = None;
    let mut version = None;
    let mut network_id = None;
    let mut mode = None;
    let mut authorization = None;
    let mut members = None;
    let mut leader_seed: Option<[u8; 32]> = None;
    while let Some(field) = next_key(&mut map)? {
        match field {
            "da_layout" if layout.is_none() => {
                layout = Some(map.parse_value_with_parser_typed(|p| {
                    iroha_sumeragi::availability::DataAvailabilityLayout::json_decode_with(
                        p,
                        &AdmittedScratch::new(budget),
                    )
                    .map_err(|error| match error {
                        ScratchAdmissionError::Json(error) => Failure::Serialization(error),
                        ScratchAdmissionError::Allocation(error) => {
                            Failure::NativeAmx(error.into())
                        }
                    })
                })?);
            }
            "version" if version.is_none() => version = Some(map.parse_value::<u16>()?),
            "network_id" if network_id.is_none() => {
                network_id = Some(map.parse_value_with_parser(network)?)
            }
            "mode" if mode.is_none() => mode = Some(map.parse_value_with_parser(fixed)?),
            "authorization" if authorization.is_none() => {
                authorization = Some(map.parse_value_with_parser(fixed)?)
            }
            "committee" if members.is_none() => {
                members = Some(map.parse_value_with_parser_typed(|p| committee(p, budget, held))?)
            }
            "leader_seed" if leader_seed.is_none() => {
                // Unlike the tracker's hex instance, this fixed field is a
                // numeric byte sequence and consumes the ordinary Vec charge.
                let bytes = map.parse_value_with_parser_typed(|p| {
                    array(p, budget, 32, |p| Ok(u8::json_deserialize(p)?))
                })?;
                leader_seed = Some(bytes.as_slice().try_into().map_err(|_| invalid())?);
            }
            _ => return Err(invalid().into()),
        }
    }
    map.finish()?;
    Ok(ValidatorEpochContextV1 {
        da_layout: required(layout, "da_layout")?,
        version: required(version, "version")?,
        network_id: required(network_id, "network_id")?,
        mode: required(mode, "mode")?,
        authorization: required(authorization, "authorization")?,
        committee: required(members, "committee")?,
        leader_seed: required(leader_seed, "leader_seed")?,
    })
}

fn tracker(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
    held: &mut Held,
) -> Result<AmxForeignInstanceV1, Failure> {
    let mut map = json::MapVisitor::new(parser)?;
    let mut instance = None;
    let mut scope = None;
    let mut current = None;
    let mut previous = None;
    while let Some(field) = next_key(&mut map)? {
        match field {
            "instance" if instance.is_none() => {
                instance = Some(map.parse_value_with_parser(digest)?)
            }
            "result_scope" if scope.is_none() => scope = Some(map.parse_value_with_parser(fixed)?),
            "current" if current.is_none() => {
                current = Some(map.parse_value_with_parser_typed(|p| context(p, budget, held))?)
            }
            "previous" if previous.is_none() => {
                previous = Some(map.parse_value_with_parser_typed(|p| {
                    if p.try_consume_null()? {
                        Ok(None)
                    } else {
                        context(p, budget, held).map(Some)
                    }
                })?);
            }
            _ => return Err(invalid().into()),
        }
    }
    map.finish()?;
    Ok(AmxForeignInstanceV1 {
        instance: required(instance, "instance")?,
        result_scope: required(scope, "result_scope")?,
        current: required(current, "current")?,
        previous: required(previous, "previous")?,
    })
}

/// Move the complete row and its original ledger into the caller's private tables.
pub(super) fn space(
    parser: &mut Parser<'_>,
    budget: &AllocationBudget,
) -> Result<(AmxDataspaceV1, Ledger), Failure> {
    // Declare the charges first so every partial epoch is destroyed before them.
    let mut held = Held::new();
    let mut map = json::MapVisitor::new(parser)?;
    let mut dataspace = None;
    let mut foreign = None;
    while let Some(field) = next_key(&mut map)? {
        match field {
            "dataspace" if dataspace.is_none() => {
                dataspace = Some(map.parse_value::<DataSpaceId>()?)
            }
            "tracker" if foreign.is_none() => {
                foreign =
                    Some(map.parse_value_with_parser_typed(|p| tracker(p, budget, &mut held))?)
            }
            _ => return Err(invalid().into()),
        }
    }
    map.finish()?;
    let row = AmxDataspaceV1 {
        dataspace: required(dataspace, "dataspace")?,
        tracker: required(foreign, "tracker")?,
    };
    let mut charges =
        Ledger::new(held.len(), budget).map_err(|error| Failure::NativeAmx(error.into()))?;
    for original in held {
        charges.push_reserved(original);
    }
    Ok((row, charges))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::{
        CertifiedResultScope, authenticated_genesis, test_fixtures::NativeFinalityFixture,
    };

    fn fixture() -> AmxDataspaceV1 {
        let chain = NativeFinalityFixture::start("global-amx-tracker-restore");
        let current = authenticated_genesis(chain.genesis())
            .unwrap()
            .into_parts()
            .0;
        let tracker = AmxForeignInstanceV1::new(
            chain.verifier().instance().0,
            current,
            CertifiedResultScope::NonGlobal,
        )
        .unwrap();
        AmxDataspaceV1 {
            dataspace: DataSpaceId::new(8),
            tracker,
        }
    }

    #[test]
    fn global_amx_tracker_moves_both_rosters_with_exact_original_charges() {
        let mut source = fixture();
        // This is a decoder-only overlap control. The enclosing state separately
        // validates the authority relation between successive epochs.
        source.tracker.previous = Some(source.tracker.current.clone());
        let members = &source.tracker.current.committee;
        let ledger_len = 2 * (1 + 2 * members.len());
        let one_epoch = std::mem::size_of_val(members.as_slice())
            + members
                .iter()
                .map(|m| {
                    m.validator.public_key().retained_allocation_layout().size()
                        + m.proof_of_possession.len()
                })
                .sum::<usize>();
        let bytes = 2 * one_epoch + ledger_len * size_of::<AllocationCharge>();
        let text = json::to_json(&source).unwrap();
        let pool = AllocationBudget::new(bytes - 1);
        assert!(matches!(
            space(&mut Parser::new(&text), &pool),
            Err(Failure::NativeAmx(GraphError::Admission(_)))
        ));
        assert_eq!(pool.reserved_bytes(), 0);

        pool.set_limit_bytes(bytes);
        let mut parser = Parser::new(&text);
        let (restored, ledger) = space(&mut parser, &pool).unwrap();
        parser.finish_document().unwrap();
        assert_eq!(restored, source);
        assert_eq!(json::to_json(&restored).unwrap(), text);
        assert_eq!(ledger.as_slice().len(), ledger_len);
        assert!(
            ledger
                .as_slice()
                .iter()
                .all(|charge| charge.belongs_to(&pool))
        );
        assert_eq!(pool.reserved_bytes(), bytes);
        drop(restored);
        drop(ledger);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn global_amx_tracker_refuses_bad_seat_counts_before_array_or_key_admission() {
        let pool = AllocationBudget::new(0);
        for count in [0, 1, 3, 5, MAX_VALIDATORS + 1] {
            let text = json::to_json(&vec![0u8; count]).unwrap();
            let mut held = Held::new();
            assert!(matches!(
                committee(&mut Parser::new(&text), &pool, &mut held),
                Err(Failure::Serialization(_))
            ));
            assert!(held.is_empty());
            assert_eq!(pool.reserved_bytes(), 0);
        }
    }

    #[test]
    fn global_amx_key_refusal_releases_text_and_does_not_retain_a_partial_member() {
        let source = fixture();
        let first = &source.tracker.current.committee[0];
        let input = json::to_json(&first.validator).unwrap();
        let compact = first
            .validator
            .public_key()
            .retained_allocation_layout()
            .size();
        let peak = input.len() - 2 + compact;
        let pool = AllocationBudget::new(peak - 1);
        assert!(matches!(
            key(&mut Parser::new(&input), &pool),
            Err(Failure::NativeAmx(GraphError::Admission(
                AllocationRefusal::Capacity { .. }
            )))
        ));
        assert_eq!(pool.reserved_bytes(), 0);
        pool.set_limit_bytes(peak);
        let restored = key(&mut Parser::new(&input), &pool).unwrap();
        assert_eq!(restored.get(), first.validator.public_key());
        assert_eq!(pool.reserved_bytes(), compact);
        drop(restored);

        // An invalid proof width is rejected without attempting allocation
        // even when the parser encounters the proof before its key.
        pool.set_limit_bytes(0);
        let mut held = Held::new();
        assert!(matches!(
            member(
                &mut Parser::new(r#"{"proof_of_possession":[1,2,3]}"#),
                &pool,
                &mut held
            ),
            Err(Failure::Serialization(_))
        ));
        assert!(held.is_empty());
        pool.set_limit_bytes(1 << 20);
        let mut invalid_member = first.clone();
        invalid_member.proof_of_possession.pop().unwrap();
        let input = json::to_json(&invalid_member).unwrap();
        assert!(matches!(
            member(&mut Parser::new(&input), &pool, &mut held),
            Err(Failure::Serialization(_))
        ));
        assert!(held.is_empty());
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn global_amx_tracker_releases_a_complete_roster_on_late_schema_failure() {
        let source = fixture();
        let input = json::to_json(&source).unwrap();
        let missing_previous = input.replace(",\"previous\":null", "");
        assert_ne!(missing_previous, input);
        let pool = AllocationBudget::new(1 << 20);
        assert!(matches!(
            space(&mut Parser::new(&missing_previous), &pool),
            Err(Failure::Serialization(_))
        ));
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
