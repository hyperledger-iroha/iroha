//! The way back: a Solana event with the signatures of Taira's committee (`specs/sccp.md`
//! §4.13.6).
//!
//! A wallet reads the record of its burn or void from Solana itself and asks one Torii for the
//! signatures. Whatever that Torii answers, only a proof that Core accepts comes out of here.

use iroha_sccp::solana::{
    member::SolanaAccountV1,
    proof::{SolanaProofError, SolanaSourceProofV1, SolanaVerifierV1},
    request::SolanaAttestedV1,
    statement::{SolanaDeploymentRefV1, SolanaRefusal},
};

/// Why a wallet does not submit a Solana event to Taira.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaClaimError {
    /// The account is no record of the deployment.
    Refused(SolanaRefusal),
    /// The answer is about something else than the account.
    OtherAnswer,
    /// Taira would refuse the proof.
    Proof(SolanaProofError),
}

impl core::fmt::Display for SolanaClaimError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Refused(error) => error.fmt(formatter),
            Self::OtherAnswer => formatter.write_str("the node answered another question"),
            Self::Proof(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SolanaClaimError {}

/// The proof of the record in `account`, if `answer` holds one that Core accepts now.
///
/// `account` is the finalized account that the wallet read from its own Solana endpoint, and
/// `verifier` holds the committee that the wallet verified. A committee rotation makes a proof
/// useless; the wallet then asks again.
///
/// # Errors
///
/// Any [`SolanaClaimError`].
pub fn attested_record(
    deployment: &SolanaDeploymentRefV1,
    account: &SolanaAccountV1,
    answer: SolanaAttestedV1,
    verifier: &SolanaVerifierV1<'_>,
) -> Result<SolanaSourceProofV1, SolanaClaimError> {
    deployment
        .signable(&verifier.context, &account.owner, &account.data)
        .map_err(SolanaClaimError::Refused)?;
    match answer {
        SolanaAttestedV1::Record(proof)
            if (&proof.program, &proof.record) == (&deployment.program, &account.data) =>
        {
            verifier.open(&proof).map_err(SolanaClaimError::Proof)?;
            Ok(proof)
        }
        _ => Err(SolanaClaimError::OtherAnswer),
    }
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    use iroha_sccp::solana::{
        attestation::{SolanaAttestationError, SolanaCommitteeV1, SolanaSharesV1},
        proof::SolanaLcAdvanceV1,
        record::VOID_MAGIC,
        statement::SolanaStatementContextV1,
    };

    use super::*;

    const NOW_MS: u64 = 1_798_700_400_000;
    const DEPLOYMENT: SolanaDeploymentRefV1 = SolanaDeploymentRefV1 {
        program: [4; 32],
        route: [5; 32],
    };

    fn account(nonce: u64) -> SolanaAccountV1 {
        let (time, nonce) = (NOW_MS.to_be_bytes(), nonce.to_be_bytes());
        let fields: [&[u8]; 5] = [VOID_MAGIC, &DEPLOYMENT.route, &time, &nonce, &[0; 32]];
        SolanaAccountV1 {
            owner: DEPLOYMENT.program,
            data: fields.concat(),
        }
    }

    #[test]
    fn only_a_proof_that_core_accepts_comes_out() {
        let mut members: Vec<([u8; 48], KeyPair)> = (0_u8..4)
            .map(|index| {
                let pair = KeyPair::from_seed(vec![b'c', index], Algorithm::BlsNormal);
                let key = pair.public_key().to_bytes().1.try_into();
                (key.expect("a 48-byte key"), pair)
            })
            .collect();
        members.sort_by_key(|(key, _)| *key);
        let keys: Vec<_> = members.iter().map(|(key, _)| *key).collect();
        let verifier = SolanaVerifierV1 {
            context: SolanaStatementContextV1 {
                network_id: [1; 32],
                instance: [2; 32],
                genesis_hash: [3; 32],
            },
            committee: SolanaCommitteeV1 {
                generation: 3,
                keys: &keys,
            },
            taira_now_ms: NOW_MS,
        };
        let own = account(7);
        let statement = verifier.context.record(&DEPLOYMENT.program, &own.data);
        let mut shares = SolanaSharesV1::new(verifier.committee, &statement).expect("a committee");
        for (key, pair) in &members[1..] {
            let signature = Signature::new(pair.private_key(), &statement);
            let signature = signature.payload().try_into().expect("96 bytes");
            shares.add(key, &signature).expect("a good share");
        }
        let proof = SolanaSourceProofV1 {
            program: DEPLOYMENT.program,
            record: own.data.clone(),
            attestation: shares.finish().expect("three shares"),
        };
        let ask = |account: &SolanaAccountV1, answer| {
            attested_record(&DEPLOYMENT, account, answer, &verifier)
        };
        assert_eq!(
            ask(&own, SolanaAttestedV1::Record(proof.clone())),
            Ok(proof.clone())
        );

        // Signatures over another record or over a clock are no answer.
        let clock = SolanaAttestedV1::Clock(SolanaLcAdvanceV1 {
            seconds: 600,
            attestation: proof.attestation,
        });
        for (account, answer) in [
            (account(8), SolanaAttestedV1::Record(proof.clone())),
            (own.clone(), clock),
        ] {
            assert_eq!(ask(&account, answer), Err(SolanaClaimError::OtherAnswer));
        }
        let mut stale = proof.clone();
        stale.attestation.generation = 2;
        assert_eq!(
            ask(&own, SolanaAttestedV1::Record(stale)),
            Err(SolanaClaimError::Proof(SolanaProofError::Attestation(
                SolanaAttestationError::OtherGeneration {
                    current: 3,
                    found: 2,
                }
            )))
        );
        let mut foreign = own;
        foreign.owner = [9; 32];
        assert_eq!(
            ask(&foreign, SolanaAttestedV1::Record(proof)),
            Err(SolanaClaimError::Refused(SolanaRefusal::OtherOwner))
        );
    }
}
