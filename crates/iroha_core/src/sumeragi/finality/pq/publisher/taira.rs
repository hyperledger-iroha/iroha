//! Independent operator assignments for Taira. No archive or mirror selects keys.

use std::collections::BTreeSet;

use super::*;
use crate::sumeragi::finality::pq::RecordV1;
use iroha_crypto::Hash;
use iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1;

pub(super) struct TairaSeats {
    pub(super) cut: u64,
    pub(super) binding: Hash,
    native: Vec<PublicKey>,
    non_voters: BTreeSet<PublicKey>,
}

impl TairaSeats {
    pub(super) fn new(
        verifier: &SumeragiPqVerifierV1,
        transitions: &BTreeMap<u64, Vec<PublicKey>>,
        authority: &PublicKey,
        seats: Vec<(PublicKey, PublicKey)>,
    ) -> Result<Self, PqPublisherErrorV1> {
        let cut = verifier
            .taira_activation_height()
            .ok_or(PqPublisherErrorV1::Genesis)?;
        let result = verifier
            .taira_activation_result()
            .ok_or(PqPublisherErrorV1::Genesis)?;
        let keys = verifier
            .taira_initial_execution_keys()
            .ok_or(PqPublisherErrorV1::Genesis)?;
        if seats.len() != keys.len()
            || transitions.len() > PqFinalityPublisherV1::MAX_TRANSITIONS
            || transitions
                .iter()
                .any(|(&height, roster)| height <= cut || !is_valid_committee_size(roster.len()))
        {
            return Err(PqPublisherErrorV1::Transition);
        }
        let binding = norito::encode_canonical(&(
            verifier.taira_encoding_boundary().copied(),
            cut,
            result,
            keys.to_vec(),
            seats.clone(),
            authority.clone(),
        ))
        .map_err(|_| PqPublisherErrorV1::Genesis)?;
        let mut non_voters = BTreeSet::from([authority.clone()]);
        for key in keys.iter().chain(transitions.values().flatten()) {
            if key == authority {
                return Err(PqPublisherErrorV1::Transition);
            }
            non_voters.insert(key.clone());
        }
        let native = Self::validate_roles(keys.len(), seats, &mut non_voters)?;
        Ok(Self {
            cut,
            binding: Hash::new(binding),
            native,
            non_voters,
        })
    }

    fn validate_roles(
        count: usize,
        seats: Vec<(PublicKey, PublicKey)>,
        non_voters: &mut BTreeSet<PublicKey>,
    ) -> Result<Vec<PublicKey>, PqPublisherErrorV1> {
        let valid = |key: &PublicKey| {
            key.try_to_bytes().is_ok_and(|(algorithm, bytes)| {
                algorithm == Algorithm::MlDsa
                    && bytes.len() == ML_DSA_65_PUBLIC_KEY_BYTES
                    && bytes.iter().any(|&byte| byte != 0)
            })
        };
        if !is_valid_committee_size(count) || seats.len() != count {
            return Err(PqPublisherErrorV1::Transition);
        }
        let mut native = Vec::with_capacity(count);
        for (validator, witness) in seats {
            if !valid(&validator)
                || !valid(&witness)
                || !non_voters.insert(witness)
                || native.contains(&validator)
            {
                return Err(PqPublisherErrorV1::Transition);
            }
            native.push(validator);
        }
        if native.iter().any(|v| non_voters.contains(v)) {
            return Err(PqPublisherErrorV1::Transition);
        }
        Ok(native)
    }

    pub(super) fn check_signer(
        &self,
        record: &RecordV1,
        verifier: &SumeragiPqVerifierV1,
        transitions: &BTreeMap<u64, Vec<PublicKey>>,
    ) -> Result<(), PqPublisherErrorV1> {
        let keys = verifier
            .taira_initial_execution_keys()
            .ok_or(PqPublisherErrorV1::Genesis)?;
        let assigned = match keys.iter().position(|key| key == &record.signing_key) {
            Some(index) => self.native.get(index) == Some(&record.validator),
            None => transitions
                .values()
                .any(|keys| keys.contains(&record.signing_key)),
        };
        if record.network.as_bytes() != &TAIRA_NETWORK_ID_V1
            || !assigned
            || self.non_voters.contains(&record.validator)
        {
            return Err(PqSigningErrorV1::Identity.into());
        }
        if record.last.is_some_and(|last| last.height <= self.cut) {
            return Err(PqSigningErrorV1::Conflict.into());
        }
        Ok(())
    }

    pub(super) fn check_history(
        &self,
        block: &VerifiedSumeragiBlock,
    ) -> Result<(), PqPublisherErrorV1> {
        let schedule = &block.commitment().schedule;
        if schedule
            .current
            .committee
            .iter()
            .any(|v| self.non_voters.contains(v.validator.public_key()))
        {
            return Err(PqPublisherErrorV1::Transition);
        }
        if let Some(boundary) = &schedule.boundary {
            self.check_voters(
                block
                    .height()
                    .checked_add(1)
                    .ok_or(PqPublisherErrorV1::Height)?,
                boundary
                    .next
                    .committee
                    .iter()
                    .map(|m| m.validator.public_key()),
            )?;
        } else if block.height() == self.cut {
            return Err(PqPublisherErrorV1::Transition);
        }
        Ok(())
    }

    pub(super) fn check_voters<'a>(
        &self,
        height: u64,
        voters: impl Iterator<Item = &'a PublicKey>,
    ) -> Result<(), PqPublisherErrorV1> {
        let first = height.checked_sub(1) == Some(self.cut);
        let mut count = 0;
        for key in voters {
            if self.non_voters.contains(key) || (first && self.native.get(count) != Some(key)) {
                return Err(PqPublisherErrorV1::Transition);
            }
            count += 1;
        }
        if first && count != self.native.len() {
            return Err(PqPublisherErrorV1::Transition);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;

    fn key(seed: u8) -> PublicKey {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa)
            .unwrap()
            .public_key()
            .clone()
    }

    #[test]
    fn assignments_exclude_other_roles_and_require_the_exact_first_roster() {
        let seats = (1..=4).map(|n| (key(n), key(n + 4))).collect::<Vec<_>>();
        let roles = BTreeSet::from([key(9), key(10)]);
        for collision in [seats[0].0.clone(), seats[1].1.clone(), key(9), key(10)] {
            let mut bad = seats.clone();
            bad[3].1 = collision.clone();
            assert!(TairaSeats::validate_roles(4, bad, &mut roles.clone()).is_err());
            let mut bad = seats.clone();
            bad[3].0 = collision;
            assert!(TairaSeats::validate_roles(4, bad, &mut roles.clone()).is_err());
        }
        assert!(TairaSeats::validate_roles(7, seats.clone(), &mut roles.clone()).is_err());
        let mut forbidden = roles;
        let native = TairaSeats::validate_roles(4, seats, &mut forbidden).unwrap();
        let pins = TairaSeats {
            cut: 99,
            binding: Hash::new(b"fixture"),
            native: native.clone(),
            non_voters: forbidden,
        };
        assert!(pins.check_voters(100, native.iter()).is_ok());
        assert!(pins.check_voters(100, native.iter().rev()).is_err());
        assert!(pins.check_voters(100, native.iter().take(3)).is_err());
        assert!(pins.check_voters(101, native.iter().rev()).is_ok());
        assert!(pins.check_voters(101, [&key(5)].into_iter()).is_err());
        assert!(pins.check_voters(101, [&key(10)].into_iter()).is_err());
    }
}
