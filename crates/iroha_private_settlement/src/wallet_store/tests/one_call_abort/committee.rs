//! Four authenticated fixture responders per leg for the ordinary prepared SDK rounds.
use super::*;
use iroha::client::{
    PrivateSettlementAvailabilityShareRequestV1, PrivateSettlementAvailabilityShareResponseV1,
    PrivateSettlementLegUploadDispositionV1, PrivateSettlementLegUploadRequestV1,
    PrivateSettlementLegUploadResponseV1, PrivateSettlementLifecycleDtoV1,
    PrivateSettlementPhaseCertificateRequestV1, PrivateSettlementPhaseCertificateResponseV1,
    PrivateSettlementPhaseCertificatesResponseV1, PrivateSettlementPhaseVoteResponseV1,
    PrivateSettlementPrepareVoteRequestV1,
};
use iroha_crypto::Signature;

#[derive(Default)]
pub(super) struct Committees {
    legs: BTreeMap<Hash, (Hash, u8, PrivateSettlementCommitteeAuthorityV1)>,
    certificates: BTreeMap<(Hash, usize), PrivateSettlementPhaseCertificateV1>,
}
fn sign(
    authority: &PrivateSettlementCommitteeAuthorityV1,
    index: usize,
    preimage: &[u8],
) -> Vec<u8> {
    // context_fixture assigns this same deterministic roster to both lanes.
    let (_, keys) = finalization_authority_v1(authority.route, 0);
    let key = keys
        .iter()
        .find(|key| key.public_key() == authority.validators[index].public_key())
        .unwrap();
    Signature::try_new(key.private_key(), preimage)
        .unwrap()
        .payload()
        .to_vec()
}
impl Committees {
    pub(super) fn respond(
        &mut self,
        http: &TransportRequest,
    ) -> eyre::Result<http::Response<Vec<u8>>> {
        let path = http.url.path();
        let index = http
            .url
            .host_str()
            .unwrap()
            .strip_prefix("member-")
            .unwrap()
            .split('.')
            .next()
            .unwrap()
            .parse::<usize>()?;
        if path.ends_with("/availability-shares") {
            let request: PrivateSettlementAvailabilityShareRequestV1 =
                norito::json::from_slice(&http.body)?;
            let material = request.material;
            let body = material.availability_body;
            let authority = material.committee_authority;
            let share = PrivateSettlementAvailabilityShareV1 {
                version: 1,
                body,
                signer: authority.validators[index].clone(),
                signature: sign(&authority, index, &body.signature_preimage()?),
            };
            self.legs.insert(
                body.payload_digest,
                (body.bundle_id, body.leg_ordinal, authority),
            );
            return json(&PrivateSettlementAvailabilityShareResponseV1 {
                bundle_id: body.bundle_id,
                payload_digest: body.payload_digest,
                leg_ordinal: body.leg_ordinal,
                disposition: PrivateSettlementLegUploadDispositionV1::Stored,
                share,
            });
        }
        if path.ends_with("/legs") {
            let request: PrivateSettlementLegUploadRequestV1 =
                norito::json::from_slice(&http.body)?;
            return json(&PrivateSettlementLegUploadResponseV1 {
                bundle_id: request.manifest.bundle_id,
                payload_digest: request.payload.availability.body.payload_digest,
                leg_ordinal: request.payload.statement.leg_ordinal,
                disposition: PrivateSettlementLegUploadDispositionV1::Stored,
                lifecycle: PrivateSettlementLifecycleDtoV1::Collecting,
            });
        }
        if path.ends_with("/prepare-votes") {
            let request: PrivateSettlementPrepareVoteRequestV1 =
                norito::json::from_slice(&http.body)?;
            let (bundle_id, ordinal, authority) = &self.legs[&request.payload_digest];
            let manifest = request.manifest;
            let leg = manifest.legs[usize::from(*ordinal)];
            let body = PrivateSettlementPhaseBodyV1 {
                network_id: manifest.network_id,
                bundle_id: *bundle_id,
                manifest_digest: manifest.manifest_digest()?,
                leg_ordinal: *ordinal,
                route: leg.route,
                delta_digest: leg.delta_digest,
                authority_digest: authority.digest()?,
                prepared_bundle_digest: Hash::prehashed([0; 32]),
                phase: PrivateSettlementPhaseV1::Prepare,
                authority_context_height: manifest.authority_context_height,
                expiry_height: manifest.expiry_height,
            };
            let vote = PrivateSettlementPhaseVoteV1 {
                version: 1,
                body,
                signer: authority.validators[index].clone(),
                signature: sign(authority, index, &body.signature_preimage()?),
            };
            return json(&PrivateSettlementPhaseVoteResponseV1 {
                bundle_id: *bundle_id,
                payload_digest: request.payload_digest,
                leg_ordinal: *ordinal,
                vote,
            });
        }
        if path.ends_with("/phases/certificates") {
            let request: PrivateSettlementPhaseCertificateRequestV1 =
                norito::json::from_slice(&http.body)?;
            let body = request.certificate.body;
            self.certificates
                .insert((request.payload_digest, index), request.certificate);
            return json(&PrivateSettlementPhaseCertificateResponseV1 {
                bundle_id: body.bundle_id,
                payload_digest: request.payload_digest,
                leg_ordinal: body.leg_ordinal,
                phase: body.phase,
                lifecycle: PrivateSettlementLifecycleDtoV1::Prepared,
            });
        }
        assert!(
            path.ends_with("/phase-certificates"),
            "unexpected endpoint {path}"
        );
        let digest = path.split('/').rev().nth(1).unwrap().parse::<Hash>()?;
        let (id, ordinal, _) = &self.legs[&digest];
        let certificate = self.certificates.get(&(digest, index)).cloned();
        json(&PrivateSettlementPhaseCertificatesResponseV1 {
            bundle_id: *id,
            payload_digest: digest,
            leg_ordinal: *ordinal,
            lifecycle: if certificate.is_some() {
                PrivateSettlementLifecycleDtoV1::Prepared
            } else {
                PrivateSettlementLifecycleDtoV1::Collecting
            },
            prepare_certificate: certificate,
            commit_certificate: None,
        })
    }
}
