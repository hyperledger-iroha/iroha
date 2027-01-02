//! Founding XMSS keys are positional credentials of the signed ML-DSA committee.
//! Never infer an assignment from a key's sort order or from a proof provider.

use super::{
    BeaconEpochBindingV1, ConsensusMode, CustomParameter, NetworkId, ValidatorEpochContextV1,
};
use iroha_crypto::{Algorithm, PublicKey};
use iroha_primitives::json::Json;

/// The signed policy is a single JSON string of concatenated lowercase hex keys.
/// Its version fixes the key width, signing domain and height-to-index mapping.
pub const XMSS_PARAMETER_ID_V1: &str = "sumeragi_xmss_v1";
const WIDTH: usize = 40;
const MAX_SEATS: usize = 31;
type Key = [u8; WIDTH];

fn validate(keys: &[Key]) -> Result<(), &'static str> {
    if !(4..=MAX_SEATS).contains(&keys.len()) || !(keys.len() - 1).is_multiple_of(3) {
        return Err("invalid XMSS committee size");
    }
    if keys
        .iter()
        .enumerate()
        .any(|(i, k)| *k == [0; WIDTH] || keys[..i].contains(k))
    {
        return Err("empty or duplicate XMSS credential");
    }
    Ok(())
}

/// Construct a signed-genesis parameter in **native committee order**.
///
/// # Errors
/// Refuses an unsupported committee size or a missing or repeated credential.
pub fn xmss_parameter_v1(keys: &[Key]) -> Result<CustomParameter, &'static str> {
    validate(keys)?;
    Ok(CustomParameter::new(
        XMSS_PARAMETER_ID_V1
            .parse()
            .expect("fixed XMSS parameter name"),
        Json::new(hex::encode(keys.as_flattened())),
    ))
}

/// Validate the exact signed parameter without accepting JSON aliases or escapes.
///
/// # Errors
/// Rejects non-canonical encoding, extra data and invalid key arrays.
pub fn decode_xmss_parameter_v1(value: &CustomParameter) -> Result<Vec<Key>, &'static str> {
    if value.id().name().as_ref() != XMSS_PARAMETER_ID_V1 {
        return Err("wrong XMSS parameter id");
    }
    let text = value.payload().get();
    let raw = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or("XMSS requires one canonical string")?;
    if raw.len() > 2 * WIDTH * MAX_SEATS
        || !raw.len().is_multiple_of(2 * WIDTH)
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid XMSS credential encoding");
    }
    let mut keys = vec![[0; WIDTH]; raw.len() / (2 * WIDTH)];
    hex::decode_to_slice(raw, keys.as_flattened_mut()).map_err(|_| "invalid XMSS key")?;
    validate(&keys)?;
    Ok(keys)
}

/// Auxiliary credentials authenticated by the original genesis authority.
/// No public constructor can install a provider-selected roster.
#[derive(Clone, Debug)]
pub struct GenesisXmssRosterV1 {
    network: NetworkId,
    // Only the threshold family advances from bootstrap to an installed transcript.
    pq_beacon: bool,
    validators: Vec<PublicKey>,
    keys: Vec<Key>,
}

impl GenesisXmssRosterV1 {
    pub(super) fn bind(
        epoch: &ValidatorEpochContextV1,
        keys: Vec<Key>,
    ) -> Result<Self, &'static str> {
        if epoch.mode != ConsensusMode::Npos
            || epoch.validator_algorithm().ok() != Some(Algorithm::MlDsa)
            || keys.len() != epoch.committee.len()
        {
            return Err("XMSS requires the complete signed ML-DSA NPoS committee");
        }
        let pq_beacon = match &epoch.authorization.beacon {
            BeaconEpochBindingV1::Bootstrap => false,
            BeaconEpochBindingV1::PqV1 => true,
            BeaconEpochBindingV1::Installed(_) => return Err("invalid XMSS founding beacon"),
        };
        Ok(Self {
            network: epoch.network_id,
            pq_beacon,
            validators: epoch
                .committee
                .iter()
                .map(|m| m.validator.public_key().clone())
                .collect(),
            keys,
        })
    }

    /// Original network identity. The credential assignment is scoped to these genesis bytes.
    #[must_use]
    pub fn network_id(&self) -> NetworkId {
        self.network
    }

    /// The caller authenticates the current epoch using the native finality reader.
    /// V1 cannot authorize new seats after a rotation. Fail closed at that boundary.
    #[must_use]
    pub fn for_epoch(&self, epoch: &ValidatorEpochContextV1) -> Option<&[Key]> {
        (epoch.network_id == self.network
            && epoch.mode == ConsensusMode::Npos
            && matches!(
                (self.pq_beacon, &epoch.authorization.beacon),
                (true, BeaconEpochBindingV1::PqV1)
                    | (
                        false,
                        BeaconEpochBindingV1::Bootstrap | BeaconEpochBindingV1::Installed(_)
                    )
            )
            && epoch
                .committee
                .iter()
                .map(|m| m.validator.public_key())
                .eq(&self.validators))
        .then_some(&self.keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_encoding_preserves_seat_order_and_refuses_shared_keys() {
        let keys = [[4; WIDTH], [1; WIDTH], [3; WIDTH], [2; WIDTH]];
        let parameter = xmss_parameter_v1(&keys).unwrap();
        assert_eq!(decode_xmss_parameter_v1(&parameter).unwrap(), keys);
        assert!(xmss_parameter_v1(&[[1; WIDTH]; 4]).is_err());
        assert!(xmss_parameter_v1(&keys[..3]).is_err());
        let mut missing = keys;
        missing[0] = [0; WIDTH];
        assert!(xmss_parameter_v1(&missing).is_err());
        for text in [
            "AB".repeat(160),
            "01".repeat(161),
            "01".repeat(160),
            "00".repeat(1280),
        ] {
            let bad = CustomParameter::new(parameter.id().clone(), Json::new(text));
            assert!(decode_xmss_parameter_v1(&bad).is_err());
        }
    }
}
