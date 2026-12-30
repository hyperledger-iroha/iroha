//! Cross-check the two disjoint native lookups selected at the donor height.
//! This is a projection at 22416. It cannot establish a permission or a
//! citizenship floor at an earlier height.

use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::light_client::{SccpLcConsensusSetV1, SccpLightClientV1},
};
use iroha_primitives::numeric::Quantity;
use iroha_sccp::light_client::state::state_hash;
use norito::{
    codec::{decode_adaptive, encode_adaptive},
    core::{default_encode_flags, inspect_raw_len_from_slice_with_flags},
};

use super::{ArchivedExecution, Error, Result, hash, proofs};

const TON: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
const CLIENT: &str = "e30e3230c5e889d03e3ed306c8e20d9ded918e99dbff1bda6a06e3059a60fe4d";
// Rows from the independent replay, in Norito key order, not numeric order.
const SETS: [(u64, Option<u64>, &str); 3] = [
    (
        105_454_866,
        None,
        "65b23adc55e7422cfb34199adabaeb4aae49802c1f5d1b938509db2f83fc0f71",
    ),
    (
        103_522_129,
        Some(1_796_959_455_000),
        "1ba47bbe7f1fb5e5274393c1a5212dae1d23ffe79df1e2a2f00fa8207d6b390b",
    ),
    (
        105_445_853,
        Some(1_797_747_855_000),
        "86307398f5590c7f2f0e55c3f4e123f44991b3a8f8653e7583651b4070a0e512",
    ),
];

// The original GovernanceAuthorityV1 has 52 fields. Select its fifth
// framed field only after verifying the exact historical selection.
fn check_policy(mut input: &[u8]) -> Result<()> {
    for index in 0..52 {
        let (len, start) = inspect_raw_len_from_slice_with_flags(input, default_encode_flags())
            .map_err(|_| Error::Record)?;
        let (field, next) = input
            .get(start..)
            .and_then(|x| x.split_at_checked(len))
            .ok_or(Error::Record)?;
        if index == 4 {
            let floor: Quantity = decode_adaptive(field).map_err(|_| Error::Record)?;
            if floor != Quantity::from(1_000_000_u64) || encode_adaptive(&floor) != field {
                return Err(Error::Record);
            }
        }
        input = next;
    }
    if !input.is_empty() {
        return Err(Error::Record);
    }
    Ok(())
}

impl ArchivedExecution {
    /// Reconcile governance, beacon session membership, and three sampled
    /// TON sets against the same original execution. The original committee,
    /// DKG, pulse signatures, and all intervening client deltas are verified
    /// separately by the two historical readers. This grants no live authority.
    ///
    /// # Errors
    /// Rejects a foreign, incomplete or changed response, invalid witness,
    /// altered client parameters, or disagreement with the pinned projection.
    pub fn check_donor_projections(&self, policy: &[u8], ton: &[u8]) -> Result<()> {
        let gov = proofs::DONOR_POLICY.authenticate(policy)?;
        let rows = proofs::DONOR_TON.authenticate(ton)?;
        let [authority, session] = gov.rows.as_slice() else {
            return Err(Error::Selection);
        };
        if authority.position.table != "state.gov"
            || !authority.position.key.is_empty()
            || session.position.table != "world.global_beacon_key_sessions"
            || session.value.as_deref().is_none_or(<[u8]>::is_empty)
        {
            return Err(Error::Selection);
        }
        check_policy(authority.value.as_deref().ok_or(Error::Record)?)?;
        let (client, sets) = rows.rows.split_last().ok_or(Error::Selection)?;
        if client.position.table != "world.sccp_light_clients"
            || client.position.key != encode_adaptive(&TON)
            || sets.len() != SETS.len()
        {
            return Err(Error::Selection);
        }
        let raw = client.value.as_deref().ok_or(Error::Client)?;
        let client: SccpLightClientV1 = decode_adaptive(raw).map_err(|_| Error::Client)?;
        if hash(raw) != CLIENT
            || encode_adaptive(&client) != raw
            || client.params != self.effects.params
            || client.is_frozen()
            || state_hash(&client.params, &client.head, None) != client.state_hash
            || client.head.latest_set_id != SETS[0].0
            || u64::from(self.effects.bootstrap_seqno) != SETS[1].0
        {
            return Err(Error::Client);
        }
        for (row, (id, superseded, expected)) in sets.iter().zip(SETS) {
            if row.position.table != "world.sccp_light_client_sets"
                || row.position.key != encode_adaptive(&(TON, id))
            {
                return Err(Error::Selection);
            }
            let raw = row.value.as_deref().ok_or(Error::Record)?;
            let set: SccpLcConsensusSetV1 = decode_adaptive(raw).map_err(|_| Error::Record)?;
            if hash(raw) != expected
                || encode_adaptive(&set) != raw
                || set.set_id != id
                || set.valid_from_source_height != id
                || set.superseded_at_source_ms != superseded
                || set.is_current() != (id == client.head.latest_set_id)
            {
                return Err(Error::ReadBack);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amount_at_another_position_or_extra_policy_fields_are_rejected() {
        let policy = |index, amount| {
            let mut bytes = Vec::new();
            for i in 0..52 {
                let value =
                    encode_adaptive(&Quantity::from(if i == index { amount } else { 0_u64 }));
                bytes.push(u8::try_from(value.len()).unwrap());
                bytes.extend(value);
            }
            bytes
        };
        let mut original = policy(4, 1_000_000);
        assert_eq!(check_policy(&original), Ok(()));
        for n in 0..original.len() {
            assert!(check_policy(&original[..n]).is_err());
        }
        original.push(0);
        assert!(check_policy(&original).is_err());
        assert!(check_policy(&policy(5, 1_000_000)).is_err());
        assert!(check_policy(&policy(4, 150)).is_err());
    }
}
