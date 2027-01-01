//! Public-choice, anonymous-credential application polls. These proof statements
//! have no Parliament assignment, body, result or enactment authority.
use crate::{
    PROOF_ROW_V1,
    ballot::{BlockInvalidReasonV1 as Invalid, VerificationUnavailableV1 as Local},
    inputs::ProofValueV1,
};
use iroha_data_model::{
    NetworkId,
    governance::anonymous_ballot::{
        AnonymousBallotEnvelopeV1, Digest512,
        digests::{STAMP_PAYLOAD_TAG_V1, leading_zero_bits_v1, stamp_work_digest_v1},
        framing::{enc, frame_digest},
    },
};
use iroha_parliament_ballot_proof::{
    credential::{body_digest, policy_hash, proposal_digest, scope_digest},
    framing::{BodyContext, OpaqueField},
    proving::VerifyError,
    sealed_list::{self, SealedList},
    vote::{self, VoteStatement},
};

/// Work threshold of the separate application profile. Parliament has its own policy.
pub const STAMP_BITS: u32 = 16;

/// Invalid public inputs and local inability to verify have different block outcomes.
#[derive(Debug)]
pub enum Error {
    /// The block contains invalid evidence.
    Invalid(Invalid),
    /// The verifier could not evaluate the statement.
    Local(Local),
}

/// Validate the canonical header and rate-limit stamp before doing proof work.
/// The caller checks the scope against the board derived from ledger state.
///
/// # Errors
/// Rejects a foreign network, wrong profile, or insufficient work.
pub fn precheck(
    network: &NetworkId,
    envelope: &AnonymousBallotEnvelopeV1,
) -> Result<(Digest512, u32), Error> {
    if envelope.network_id != *network {
        return Err(Error::Invalid(Invalid::WrongNetwork));
    }
    if !envelope.ballot.profile_id.is_v1() {
        return Err(Error::Invalid(Invalid::UnknownProfile));
    }
    let codec = |err| Error::Local(Local::Codec(err));
    let auth = enc(&envelope.authorization()).map_err(codec)?;
    let payload = frame_digest(
        STAMP_PAYLOAD_TAG_V1,
        &[&auth, envelope.ballot.scope.as_bytes()],
    )
    .map_err(codec)?;
    let work = stamp_work_digest_v1(&payload, &envelope.ballot.stamp.nonce).map_err(codec)?;
    let bits = leading_zero_bits_v1(&work);
    if bits < STAMP_BITS {
        return Err(Error::Invalid(Invalid::InsufficientStamp));
    }
    Ok((payload, bits))
}

/// Verify an application vote over a ledger-owned, canonically sorted electorate.
/// The wire scope is the session and poll digests. The relation additionally
/// binds the sealed list, the deployment-specific body and the public choice.
///
/// # Errors
/// Invalid or unavailable proof. No state mutation takes place here.
pub fn verify(
    session: &[u8; 32],
    poll: &[u8; 32],
    roster: &[[u8; 128]],
    envelope: &AnonymousBallotEnvelopeV1,
) -> Result<(), Error> {
    let ballot = &envelope.ballot;
    if ballot.scope.as_bytes()[..32] != session[..]
        || ballot.scope.as_bytes()[32..] != poll[..]
        || !(3..=100).contains(&roster.len())
    {
        return Err(Error::Invalid(Invalid::UnknownScope));
    }
    let bad = || Error::Invalid(Invalid::ProofRejected);
    let body = body_digest(&BodyContext::new(session).map_err(|_| bad())?).map_err(|_| bad())?;
    let list = SealedList::new(sealed_list::split(roster.as_flattened()).map_err(|_| bad())?)
        .map_err(|_| bad())?;
    let opaque = |bytes: &[u8]| OpaqueField::new(bytes).map_err(|_| bad());
    let scope = scope_digest(
        &opaque(b"uranai/taira/advisory/v1")?,
        &proposal_digest(poll).map_err(|_| bad())?,
        &opaque(body.as_bytes())?,
        &opaque(list.digest(&body).map_err(|_| bad())?.as_bytes())?,
    )
    .map_err(|_| bad())?;
    let statement = VoteStatement::new(
        body,
        scope,
        &list,
        ballot.nullifier.to_proof(),
        ballot.auth_v.to_proof(),
        ballot.vote.to_proof(),
        policy_hash(poll).map_err(|_| bad())?,
    )
    .map_err(|err| Error::Local(Local::Verifier(VerifyError::Statement(err))))?;
    vote::verify(PROOF_ROW_V1, &statement, ballot.proof.as_bytes()).map_err(|err| match err {
        VerifyError::Rejected | VerifyError::ProofLength { .. } => bad(),
        other => Error::Local(Local::Verifier(other)),
    })
}

/// Fixed public enrollment and vote for application poll integration tests only.
/// The poll binds deployment [11; 32], market [12; 32] and times 1700000..1900000.
#[cfg(any(test, feature = "test-fixtures"))]
#[must_use]
pub fn application_fixture_v1() -> (
    [[u8; 128]; 3],
    iroha_data_model::governance::anonymous_ballot::CanonicalAnonymousBallotEnvelopeV1,
) {
    use iroha_data_model::governance::anonymous_ballot::{
        AnonymousBallotAuthorizationV1, BallotChoiceV1, BallotProofBytesV1, BallotScopeV1,
        ProofProfileIdV1,
    };
    use iroha_parliament_ballot_proof::{
        credential::CredentialSecret, profile::Profile, proving::ProvingTape,
    };
    let network = "hash:2536F59628AD89451C8B54A43AD37D59C7A002381D38041A682624624FFAEE5B#21F5"
        .parse::<NetworkId>()
        .expect("Taira");
    let scope = BallotScopeV1::from_hex(
        "4bf50b77397fd0df3ed90f30b859c6d8604316ee6484db090cfea10d4e6a8432d86205b5fada365a59188df3ba4980f81454126815856ba35b7407328665492e"
        ).unwrap();
    let session: [u8; 32] = scope.as_bytes()[..32].try_into().unwrap();
    let poll: [u8; 32] = scope.as_bytes()[32..].try_into().unwrap();
    let body = body_digest(&BodyContext::new(&session).unwrap()).unwrap();
    let mut roster = [3, 5, 7].map(|seed| {
        CredentialSecret::from_bytes(&[seed; 48])
            .commitment(&body)
            .0
    });
    roster.sort_unstable();
    let list = SealedList::new(sealed_list::split(roster.as_flattened()).unwrap()).unwrap();
    let secret = CredentialSecret::from_bytes(&[5; 48]);
    let position = list.position(&secret.commitment(&body)).unwrap();
    let profile = Profile::new(PROOF_ROW_V1).unwrap();
    assert_eq!(
        profile.descriptor_digest().as_bytes(),
        ProofProfileIdV1::V1.as_bytes()
    );
    let relation_scope = scope_digest(
        &OpaqueField::new(b"uranai/taira/advisory/v1").unwrap(),
        &proposal_digest(&poll).unwrap(),
        &OpaqueField::new(body.as_bytes()).unwrap(),
        &OpaqueField::new(list.digest(&body).unwrap().as_bytes()).unwrap(),
    )
    .unwrap();
    let vote = BallotChoiceV1::Nay;
    let statement = VoteStatement::for_secret(
        &profile,
        &secret,
        body,
        relation_scope,
        &list,
        vote.to_proof(),
        policy_hash(&poll).unwrap(),
    )
    .unwrap();
    let proof = vote::prove(
        PROOF_ROW_V1,
        &statement,
        &secret,
        position,
        ProvingTape::from_bytes(&[0x33; 112]),
    )
    .unwrap();
    let mut scope = [0; 64];
    scope[..32].copy_from_slice(&session);
    scope[32..].copy_from_slice(&poll);
    let authorization = AnonymousBallotAuthorizationV1 {
        network_id: network,
        scope: BallotScopeV1::new(scope),
        vote,
        nullifier: ProofValueV1::from_proof(&statement.nullifier),
        auth_v: ProofValueV1::from_proof(&statement.auth_v),
        profile_id: ProofProfileIdV1::V1,
        proof: BallotProofBytesV1::new(proof).unwrap(),
    };
    // The client's first valid work nonce, counting from zero little-endian.
    let mut nonce = [0; 32];
    nonce[..3].copy_from_slice(&[0x59, 0x68, 0x01]);
    (
        roster,
        crate::fixtures::fixture_envelope_v1(&authorization, nonce).unwrap(),
    )
}

#[cfg(test)]
mod tests {
    use iroha_data_model::governance::anonymous_ballot::{AdmissionNonceV1, BallotChoiceV1};
    use sha3::{Digest as _, Sha3_512};

    use super::*;

    // Independent client vector from Uranai tools/ballot at proof revision
    // 62e814e676. Never reuse a fixed tape outside tests.
    #[test]
    fn client_application_ballot_matches_native_proof_and_stamp() {
        let (roster, envelope) = application_fixture_v1();
        let frame = envelope.as_bytes();
        let ballot = envelope.envelope().unwrap();
        let network = ballot.network_id;
        let session: [u8; 32] = ballot.ballot.scope.as_bytes()[..32].try_into().unwrap();
        let poll: [u8; 32] = ballot.ballot.scope.as_bytes()[32..].try_into().unwrap();
        assert_eq!(frame.len(), 233_455);
        assert_eq!(
            Digest512::new(Sha3_512::digest(frame).into()).to_hex(),
            "c75ce0944a4ffb7ea4bf1952239fb0ae0439221c7159ab105754a105194ce41c\
             fcfc9dce0fac44eb3ed81eacc51ea66dd5e4ccd585ca272861a100beb2ec6fae"
        );
        let mut received = AnonymousBallotEnvelopeV1::decode_canonical_bounded(frame).unwrap();
        let (_, bits) = precheck(&network, &received).expect("valid app stamp");
        assert!(bits >= 16);
        verify(&session, &poll, &roster, &received).expect("valid app proof");
        assert!(matches!(
            verify(&poll, &session, &roster, &received),
            Err(Error::Invalid(Invalid::UnknownScope))
        ));
        received.ballot.stamp.nonce = AdmissionNonceV1::new([0; 32]);
        assert!(matches!(
            precheck(&network, &received),
            Err(Error::Invalid(Invalid::InsufficientStamp))
        ));
        received.ballot.vote = BallotChoiceV1::Aye;
        assert!(matches!(
            verify(&session, &poll, &roster, &received),
            Err(Error::Invalid(Invalid::ProofRejected))
        ));
    }

    #[test]
    fn a_parliament_envelope_cannot_authorize_an_application_vote() {
        let bytes =
            include_bytes!("../../../fixtures/governance/anonymous_ballot_http_v1/ballot.nrt");
        let envelope = AnonymousBallotEnvelopeV1::decode_canonical_bounded(bytes).unwrap();
        assert!(matches!(
            verify(
                &[1; 32],
                &[2; 32],
                &[[1; 128], [2; 128], [3; 128]],
                &envelope
            ),
            Err(Error::Invalid(Invalid::UnknownScope))
        ));
        // The Parliament stamp commits a different domain.
        assert!(precheck(&envelope.network_id, &envelope).is_err());
    }
}
