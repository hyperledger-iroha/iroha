//! Inline destinations for the closed fields of a Global AMX snapshot.
//!
//! The model represents these values with scalars and fixed arrays. Its ordinary
//! JSON decoder owns temporary tag strings and byte vectors. Here the same
//! Norito parser writes directly into bounded stack storage, with the original
//! string, sequence and cumulative logical allocation checks still active.
//! The enclosing restore compares the complete canonical cell with the input.

use super::*;
use arrayvec::ArrayVec;
use iroha_data_model::{
    NetworkId,
    parameter::system::ConsensusMode,
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorEpochAuthorizationV1,
        ValidatorEpochDecisionV1,
    },
    sumeragi_amx::AmxOutcomeV1,
    sumeragi_finality::CertifiedResultScope,
};

pub(super) fn network(parser: &mut Parser<'_>) -> Result<NetworkId, json::Error> {
    const NETWORK_BYTES: usize = "hash:".len() + 2 * iroha_crypto::Hash::LENGTH + "#".len() + 4;
    let text = parser.parse_string_with_buffer(|size| {
        (size == NETWORK_BYTES)
            .then_some([0_u8; NETWORK_BYTES])
            .ok_or_else(invalid)
    })?;
    std::str::from_utf8(&text)
        .map_err(|_| invalid())?
        .parse()
        .map_err(|_| invalid())
}

/// Numeric byte sequences use a different grammar from the hexadecimal instance ID.
pub(super) fn bytes(parser: &mut Parser<'_>) -> Result<[u8; 32], json::Error> {
    let bytes = parser.parse_array_with(
        |count| {
            if count != 32 {
                return Err(invalid());
            }
            // The model's fixed_bytes decoder collects a Vec<u8> at this point.
            norito::core::reserve_decode_allocation(count)
                .map_err(json::Error::from_decode_resource)?;
            Ok(ArrayVec::<u8, 32>::new())
        },
        u8::json_deserialize,
        |values, byte| values.push(byte),
    )?;
    bytes.into_inner().map_err(|_| invalid())
}

// Keep the payload as a checked input slice, even when it precedes the tag.
// Only an installed beacon has a non-null payload.
fn tagged<T>(
    parser: &mut Parser<'_>,
    tag: &'static str,
    content: &'static str,
    decode: impl FnOnce(&str, &str) -> Result<T, json::Error>,
) -> Result<T, json::Error> {
    const MAX_TAG_BYTES: usize = "retain_and_cancel".len();
    let mut text = None;
    let mut raw = None;
    let mut map = json::MapVisitor::new(parser)?;
    while let Some(key) = next_key(&mut map)? {
        match key {
            k if k == tag && text.is_none() => {
                text = Some(map.parse_value_with_parser(|p| {
                    p.parse_string_with_buffer(|n| {
                        if n > MAX_TAG_BYTES {
                            return Err(invalid());
                        }
                        let mut buffer = ArrayVec::from([0_u8; MAX_TAG_BYTES]);
                        buffer.truncate(n);
                        Ok(buffer)
                    })
                })?);
            }
            k if k == content && raw.is_none() => {
                raw = Some(map.parse_value_with_parser(Parser::raw_value_slice)?);
            }
            _ => return Err(invalid()),
        }
    }
    map.finish()?;
    let text = required(text, tag)?;
    let name = std::str::from_utf8(text.as_slice()).map_err(|_| invalid())?;
    decode(name, required(raw, content)?)
}

pub(super) fn mode(parser: &mut Parser<'_>) -> Result<ConsensusMode, json::Error> {
    tagged(parser, "mode", "details", |name, raw| {
        Parser::parse_unit_variant(raw, name)?;
        match name {
            "permissioned" => Ok(ConsensusMode::Permissioned),
            "npos" => Ok(ConsensusMode::Npos),
            _ => Err(invalid()),
        }
    })
}

pub(super) fn scope(parser: &mut Parser<'_>) -> Result<CertifiedResultScope, json::Error> {
    tagged(parser, "kind", "value", |name, raw| {
        Parser::parse_unit_variant(raw, name)?;
        match name {
            "TairaGlobal" => Ok(CertifiedResultScope::TairaGlobal),
            "NonGlobal" => Ok(CertifiedResultScope::NonGlobal),
            _ => Err(invalid()),
        }
    })
}

fn outcome(parser: &mut Parser<'_>) -> Result<AmxOutcomeV1, json::Error> {
    tagged(parser, "outcome", "value", |name, raw| {
        Parser::parse_unit_variant(raw, name)?;
        match name {
            "Commit" => Ok(AmxOutcomeV1::Commit),
            "Abort" => Ok(AmxOutcomeV1::Abort),
            _ => Err(invalid()),
        }
    })
}

pub(super) fn decision(parser: &mut Parser<'_>) -> Result<Option<AmxDecidedV1>, json::Error> {
    if parser.try_consume_null()? {
        return Ok(None);
    }
    let mut disposition = None;
    let mut height = None;
    let mut time_ms = None;
    let mut map = json::MapVisitor::new(parser)?;
    while let Some(key) = next_key(&mut map)? {
        match key {
            "outcome" if disposition.is_none() => {
                disposition = Some(map.parse_value_with_parser(outcome)?)
            }
            "height" if height.is_none() => height = Some(map.parse_value()?),
            "time_ms" if time_ms.is_none() => time_ms = Some(map.parse_value()?),
            _ => return Err(invalid()),
        }
    }
    map.finish()?;
    Ok(Some(AmxDecidedV1 {
        outcome: required(disposition, "outcome")?,
        height: required(height, "height")?,
        time_ms: required(time_ms, "time_ms")?,
    }))
}

fn epoch_decision(parser: &mut Parser<'_>) -> Result<ValidatorEpochDecisionV1, json::Error> {
    tagged(parser, "kind", "value", |name, raw| {
        Parser::parse_unit_variant(raw, name)?;
        match name {
            "genesis" => Ok(ValidatorEpochDecisionV1::Genesis),
            "activate" => Ok(ValidatorEpochDecisionV1::Activate),
            "retain" => Ok(ValidatorEpochDecisionV1::Retain),
            "retain_and_cancel" => Ok(ValidatorEpochDecisionV1::RetainAndCancel),
            _ => Err(invalid()),
        }
    })
}

fn beacon(parser: &mut Parser<'_>) -> Result<BeaconEpochBindingV1, json::Error> {
    tagged(parser, "kind", "value", |name, raw| {
        if name != "installed" {
            Parser::parse_unit_variant(raw, name)?;
            return match name {
                "bootstrap" => Ok(BeaconEpochBindingV1::Bootstrap),
                "pq_v1" => Ok(BeaconEpochBindingV1::PqV1),
                _ => Err(invalid()),
            };
        }
        let mut session_id = None;
        let mut transcript_hash = None;
        let mut payload = Parser::new(raw);
        let mut map = json::MapVisitor::new(&mut payload)?;
        while let Some(key) = next_key(&mut map)? {
            match key {
                "session_id" if session_id.is_none() => {
                    session_id = Some(map.parse_value_with_parser(bytes)?)
                }
                "transcript_hash" if transcript_hash.is_none() => {
                    transcript_hash = Some(map.parse_value_with_parser(bytes)?)
                }
                _ => return Err(invalid()),
            }
        }
        map.finish()?;
        payload.finish_document()?;
        Ok(BeaconEpochBindingV1::Installed(
            InstalledBeaconEpochBindingV1 {
                session_id: required(session_id, "session_id")?,
                transcript_hash: required(transcript_hash, "transcript_hash")?,
            },
        ))
    })
}

pub(super) fn authorization(
    parser: &mut Parser<'_>,
) -> Result<ValidatorEpochAuthorizationV1, json::Error> {
    let mut version = None;
    let mut network_id = None;
    let mut epoch = None;
    let mut first_height = None;
    let mut last_height = None;
    let mut authority_generation = None;
    let mut authority_id = None;
    let mut binding = None;
    let mut previous_authorization_id = None;
    let mut transition_id = None;
    let mut selection = None;
    let mut map = json::MapVisitor::new(parser)?;
    while let Some(key) = next_key(&mut map)? {
        match key {
            "version" if version.is_none() => version = Some(map.parse_value()?),
            "network_id" if network_id.is_none() => {
                network_id = Some(map.parse_value_with_parser(network)?)
            }
            "epoch" if epoch.is_none() => epoch = Some(map.parse_value()?),
            "first_height" if first_height.is_none() => first_height = Some(map.parse_value()?),
            "last_height" if last_height.is_none() => last_height = Some(map.parse_value()?),
            "authority_generation" if authority_generation.is_none() => {
                authority_generation = Some(map.parse_value()?)
            }
            "authority_id" if authority_id.is_none() => {
                authority_id = Some(map.parse_value_with_parser(bytes)?)
            }
            "beacon" if binding.is_none() => binding = Some(map.parse_value_with_parser(beacon)?),
            "previous_authorization_id" if previous_authorization_id.is_none() => {
                previous_authorization_id = Some(map.parse_value_with_parser(bytes)?)
            }
            "transition_id" if transition_id.is_none() => {
                transition_id = Some(map.parse_value_with_parser(bytes)?)
            }
            "decision" if selection.is_none() => {
                selection = Some(map.parse_value_with_parser(epoch_decision)?)
            }
            _ => return Err(invalid()),
        }
    }
    map.finish()?;
    Ok(ValidatorEpochAuthorizationV1 {
        version: required(version, "version")?,
        network_id: required(network_id, "network_id")?,
        epoch: required(epoch, "epoch")?,
        first_height: required(first_height, "first_height")?,
        last_height: required(last_height, "last_height")?,
        authority_generation: required(authority_generation, "authority_generation")?,
        authority_id: required(authority_id, "authority_id")?,
        beacon: required(binding, "beacon")?,
        previous_authorization_id: required(
            previous_authorization_id,
            "previous_authorization_id",
        )?,
        transition_id: required(transition_id, "transition_id")?,
        decision: required(selection, "decision")?,
    })
}

#[cfg(test)]
mod tests;
