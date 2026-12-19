//! Explicit private Policy Jury participation in the order of sealed assignment IDs.

use eyre::{Result, ensure, eyre};
use iroha_data_model::governance::{
    anonymous_ballot::{BallotChoiceV1, MAX_SEALED_SEATS_V1},
    types::ParliamentSeatAssignmentV1,
};
use iroha_fs::PrivateDirectory;
use std::{collections::BTreeSet, path::Path};

pub(super) fn load(path: &Path) -> Result<Vec<Option<BallotChoiceV1>>> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| eyre!("expected a private Policy vote file"))?;
    let bytes = PrivateDirectory::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(".")),
    )?
    .read(name, 10 * usize::from(MAX_SEALED_SEATS_V1))?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<Vec<Option<BallotChoiceV1>>> {
    let mut votes = Vec::new();
    for line in std::str::from_utf8(bytes)?.lines() {
        ensure!(
            votes.len() < usize::from(MAX_SEALED_SEATS_V1),
            "too many Policy seat choices"
        );
        votes.push(match line {
            "aye" => Some(BallotChoiceV1::Aye),
            "nay" => Some(BallotChoiceV1::Nay),
            "abstain" => Some(BallotChoiceV1::Abstain),
            "withhold" => None,
            _ => {
                return Err(eyre!(
                    "invalid Policy seat choice at line {}",
                    votes.len() + 1
                ));
            }
        });
    }
    ensure!(!votes.is_empty(), "empty Policy vote file");
    Ok(votes)
}

pub(super) fn for_seat(
    votes: &[Option<BallotChoiceV1>],
    sealed: &[ParliamentSeatAssignmentV1],
    seat: &ParliamentSeatAssignmentV1,
) -> Result<Option<BallotChoiceV1>> {
    ensure!(
        votes.len() == sealed.len() && sealed.contains(seat),
        "private Policy vote file does not cover this exact sealed jury"
    );
    let ordinal = sealed
        .iter()
        .filter(|s| s.assignment_id < seat.assignment_id)
        .count();
    Ok(votes[ordinal])
}

/// Reconstruct genesis membership only after the signed original matches the configured network.
pub(super) fn genesis_roster(
    path: &Path,
    network: &iroha_data_model::NetworkId,
) -> Result<BTreeSet<iroha_data_model::account::AccountId>> {
    use iroha_data_model::{
        NetworkId,
        isi::governance::{RegisterCitizen, UnregisterCitizen},
        transaction::Executable,
    };
    let genesis = iroha_genesis::read_signed_genesis(path)?;
    ensure!(
        NetworkId::from_genesis_hash(genesis.hash()) == *network,
        "signed genesis differs from citizen network"
    );
    iroha_data_model::sumeragi_finality::authenticated_genesis(&genesis)?;
    let mut roster = BTreeSet::new();
    for transaction in genesis.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return Err(eyre!("genesis roster needs explicit instructions"));
        };
        for instruction in instructions {
            if let Some(register) = instruction.as_any().downcast_ref::<RegisterCitizen>() {
                roster.insert(register.owner.clone());
            }
            if let Some(unregister) = instruction.as_any().downcast_ref::<UnregisterCitizen>() {
                roster.remove(&unregister.owner);
            }
        }
    }
    Ok(roster)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_membership_requires_the_matching_signed_genesis_and_final_registration()
    -> Result<()> {
        use iroha_data_model::{
            NetworkId,
            account::AccountId,
            isi::governance::{RegisterCitizen, UnregisterCitizen},
            sumeragi_finality::test_fixtures::NativeFinalityFixture,
        };
        let retained = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
        let removed = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
        let register = |owner| RegisterCitizen {
            owner,
            amount: 1_u32.into(),
        };
        let fixture = NativeFinalityFixture::start_with_genesis_extension(
            "private-participation",
            [0x51; 32],
            vec![
                register(retained.clone()).into(),
                register(removed.clone()).into(),
                UnregisterCitizen { owner: removed }.into(),
            ],
        );
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("signed-genesis.nrt");
        std::fs::write(&path, fixture.genesis().encode_wire()?)?;
        let network = NetworkId::from_genesis_hash(fixture.genesis().hash());
        assert_eq!(genesis_roster(&path, &network)?, BTreeSet::from([retained]));
        let other = NativeFinalityFixture::start_with_genesis_extension(
            "other-private-participation",
            [0x51; 32],
            Vec::new(),
        );
        assert!(
            genesis_roster(&path, &NetworkId::from_genesis_hash(other.genesis().hash())).is_err()
        );
        Ok(())
    }

    #[test]
    fn uses_the_sealed_assignment_order_for_aye_nay_and_missing_seats() {
        use iroha_data_model::{account::AccountId, governance::types::AssignmentId};
        let member = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
        let seat = |tag| ParliamentSeatAssignmentV1 {
            member: member.clone(),
            assignment_id: AssignmentId::new([tag; 32]),
        };
        let sealed = [seat(9), seat(2)];
        let votes = [Some(BallotChoiceV1::Aye), Some(BallotChoiceV1::Nay)];
        assert_eq!(
            for_seat(&votes, &sealed, &seat(9)).unwrap(),
            Some(BallotChoiceV1::Nay)
        );
        assert_eq!(
            for_seat(&votes, &sealed, &seat(2)).unwrap(),
            Some(BallotChoiceV1::Aye)
        );
        assert!(for_seat(&votes[..1], &sealed, &seat(9)).is_err());
        assert!(for_seat(&votes, &sealed, &seat(3)).is_err());
    }

    #[test]
    fn a_withheld_ballot_is_distinct_from_abstention_and_invalid_rows_refuse() {
        assert_eq!(
            parse(b"aye\nnay\nabstain\nwithhold\n").unwrap(),
            vec![
                Some(BallotChoiceV1::Aye),
                Some(BallotChoiceV1::Nay),
                Some(BallotChoiceV1::Abstain),
                None
            ]
        );
        for input in [b"".as_slice(), b"aye\n\nnay", b"no"] {
            assert!(parse(input).is_err());
        }
    }
}
