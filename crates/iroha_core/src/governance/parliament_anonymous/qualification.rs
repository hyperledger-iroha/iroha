//! Release-owned ballot authority. Verify once, outside metered execution, when building
//! the release catalog. No State row, genesis operator or node option supplies a pin.
use std::sync::OnceLock;

use iroha_crypto::{Algorithm, PublicKey, Signature};
use iroha_data_model::governance::anonymous_ballot::{
    BallotQualificationRecordV1 as Record, Digest512, PARLIAMENT_BALLOT_QUALIFICATION_V1,
    framing::decode_enc,
};

use super::schedule::latency::SccpServiceAssumptionsV1 as Service;

#[derive(Clone, Copy)]
struct Artifacts<'a> {
    encoded: &'a [u8],
    signature: &'a [u8; 64],
    schemas: &'a [u8],
    implementation: &'a [u8],
    evidence: &'a [u8],
    security: &'a [u8],
    service: Option<(Service, &'a [u8])>,
}

// TODO: The owner-approved release must supply the independently pinned public key,
// canonical record, signature and exact reviewed files together with the data-model pin.
const OWNER: Option<[u8; 32]> = None;
const RELEASE: Option<Artifacts<'static>> = None;

struct Verified {
    record: Record,
    service: Option<Service>,
}
type Validation = Result<Option<Verified>, &'static str>;
static VERIFIED: OnceLock<Validation> = OnceLock::new();

fn verify(
    pin: Option<Digest512>,
    owner: Option<[u8; 32]>,
    artifacts: Option<Artifacts<'_>>,
) -> Validation {
    let (pin, key, files) = match (pin, owner, artifacts) {
        (None, None, None) => return Ok(None),
        (Some(pin), Some(key), Some(files)) => (pin, key, files),
        _ => return Err("incomplete Parliament ballot qualification"),
    };
    let record: Record = decode_enc(files.encoded).map_err(|_| "invalid qualification frame")?;
    if !record.matches_compiled_candidate()
        || record
            .record_digest()
            .map_err(|_| "invalid qualification digest")?
            != pin
    {
        return Err("qualification does not name this candidate");
    }
    let owner = PublicKey::from_bytes(Algorithm::Ed25519, &key)
        .map_err(|_| "invalid qualification owner")?;
    Signature::from_bytes(files.signature)
        .verify(&owner, pin.as_bytes())
        .map_err(|_| "invalid qualification signature")?;
    for (bytes, digest) in [
        (files.schemas, record.schema_digest),
        (files.implementation, record.implementation_manifest_digest),
        (files.evidence, record.evidence_manifest_digest),
        (files.security, record.security_contract.statement_digest),
    ] {
        if bytes.is_empty() || Record::artifact_digest(bytes) != digest {
            return Err("missing or altered qualification artifact");
        }
    }
    // The signed statement also binds the service assumptions and committed inputs.
    // That check belongs to the root and is repeated on every attempt.
    let service = match (record.service_contract, files.service) {
        (None, None) => None,
        (Some(_), Some((service, evidence)))
            if !evidence.is_empty()
                && Record::artifact_digest(evidence) == service.evidence_digest =>
        {
            Some(service)
        }
        _ => return Err("missing or altered service evidence"),
    };
    Ok(Some(Verified { record, service }))
}

fn verified() -> &'static Validation {
    VERIFIED.get_or_init(|| verify(PARLIAMENT_BALLOT_QUALIFICATION_V1, OWNER, RELEASE))
}

/// Refuse an inconsistent compiled release even before any root selects the family.
pub(crate) fn validate_release() -> Result<(), &'static str> {
    verified().as_ref().map(|_| ()).map_err(|reason| *reason)
}

/// Only successfully verified owner authority supplies the production envelope.
pub(crate) fn qualified_record() -> Option<&'static Record> {
    verified()
        .as_ref()
        .ok()?
        .as_ref()
        .map(|value| &value.record)
}

/// The qualified service inputs, if separately supplied.
pub(crate) fn service() -> Option<&'static Service> {
    verified().as_ref().ok()?.as_ref()?.service.as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;
    use iroha_data_model::governance::anonymous_ballot::{
        BallotSecurityContractV1, BallotSecurityTupleV1, ProofProfileIdV1,
        QualifiedBallotParameterBoundsV1, framing::enc,
    };

    #[test]
    fn sccp_unqualified_catalog_has_no_binding_or_service_authority() {
        assert_eq!(validate_release(), Ok(()));
        assert!(qualified_record().is_none());
        assert!(service().is_none());
    }

    #[test]
    fn sccp_binding_requires_the_exact_signed_release_and_separate_owner() {
        let record = Record {
            profile_id: ProofProfileIdV1::V1,
            schema_digest: Record::artifact_digest(b"schema"),
            implementation_manifest_digest: Record::artifact_digest(b"implementation"),
            evidence_manifest_digest: Record::artifact_digest(b"evidence"),
            security_contract: BallotSecurityContractV1 {
                tuple: BallotSecurityTupleV1::CANDIDATE_V1,
                statement_digest: Record::artifact_digest(b"security"),
            },
            parameter_bounds: QualifiedBallotParameterBoundsV1 {
                minimum: Default::default(),
                maximum: Default::default(),
            },
            service_contract: None,
        };
        let pin = record.record_digest().expect("digest");
        let signer = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
        let key = Some(signer.public_key().to_bytes().1.try_into().expect("key"));
        let signature = Signature::new(signer.private_key(), pin.as_bytes());
        let encoded = enc(&record).expect("canonical");
        let files = Artifacts {
            encoded: &encoded,
            signature: signature.payload().try_into().expect("signature"),
            schemas: b"schema",
            implementation: b"implementation",
            evidence: b"evidence",
            security: b"security",
            service: None,
        };
        let valid = verify(Some(pin), key, Some(files))
            .expect("verify")
            .expect("qualified");
        assert_eq!(valid.record, record);
        assert!(valid.service.is_none());
        assert!(verify(None, key, Some(files)).is_err());
        assert!(verify(Some(pin), None, Some(files)).is_err());
        assert!(verify(Some(pin), key, None).is_err());
        assert!(verify(Some(pin), Some([1; 32]), Some(files)).is_err());
        assert!(verify(Some(record.schema_digest), key, Some(files)).is_err());
        let service = Service {
            max_useful_block_ms: 2_000,
            max_registration_inclusion_ms: 4_000,
            max_pass_wait_blocks: 4,
            evidence_digest: Record::artifact_digest(b"service evidence"),
        };
        let timed = Record {
            service_contract: Some(
                iroha_data_model::governance::anonymous_ballot::BallotServiceContractV1 {
                    statement_digest: Record::artifact_digest(b"test statement"),
                    attempt_latency_ms: 10_000,
                },
            ),
            ..record
        };
        let timed_pin = timed.record_digest().unwrap();
        let timed_sig = Signature::new(signer.private_key(), timed_pin.as_bytes());
        let timed_encoded = enc(&timed).unwrap();
        let timed_files = Artifacts {
            encoded: &timed_encoded,
            signature: timed_sig.payload().try_into().unwrap(),
            service: Some((service, b"service evidence")),
            ..files
        };
        let verified = verify(Some(timed_pin), key, Some(timed_files))
            .unwrap()
            .unwrap();
        assert_eq!(
            verified.service.unwrap().evidence_digest,
            service.evidence_digest
        );
        for changed in [
            Artifacts {
                service: None,
                ..timed_files
            },
            Artifacts {
                service: Some((service, b"altered")),
                ..timed_files
            },
            Artifacts {
                signature: files.signature,
                ..timed_files
            },
        ] {
            assert!(verify(Some(timed_pin), key, Some(changed)).is_err());
        }
        for changed in [
            Artifacts {
                service: timed_files.service,
                ..files
            },
            Artifacts {
                signature: &[0; 64],
                ..files
            },
            Artifacts {
                encoded: &encoded[1..],
                ..files
            },
            Artifacts {
                schemas: b"",
                ..files
            },
            Artifacts {
                implementation: b"other",
                ..files
            },
            Artifacts {
                evidence: b"other",
                ..files
            },
            Artifacts {
                security: b"other",
                ..files
            },
        ] {
            assert!(verify(Some(pin), key, Some(changed)).is_err());
        }
    }
}
