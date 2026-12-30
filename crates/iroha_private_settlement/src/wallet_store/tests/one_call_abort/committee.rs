//! Four authenticated fixture responders per leg for the ordinary prepared SDK rounds.
use super::*;
use iroha::client::{
    PrivateSettlementAvailabilityShareRequestV1, PrivateSettlementAvailabilityShareResponseV1,
    PrivateSettlementCommitVoteRequestV1, PrivateSettlementLegUploadDispositionV1,
    PrivateSettlementLegUploadRequestV1, PrivateSettlementLegUploadResponseV1,
    PrivateSettlementLifecycleDtoV1, PrivateSettlementPhaseCertificateRequestV1,
    PrivateSettlementPhaseCertificateResponseV1, PrivateSettlementPhaseCertificatesResponseV1,
    PrivateSettlementPhaseVoteResponseV1, PrivateSettlementPrepareVoteRequestV1,
};
use iroha_data_model::nexus::PrivateSettlementMemberSignatureV1;

#[derive(Default)]
pub(super) struct Committees {
    legs: BTreeMap<Hash, (Hash, u8, PrivateSettlementCommitteeAuthorityV1)>,
    // Each member's durable Prepare QC of a leg: (payload digest, member).
    certificates: BTreeMap<(Hash, usize), PrivateSettlementPhaseCertificateV1>,
    // Each member's durable Commit QC of a leg: (payload digest, member).
    commits: BTreeMap<(Hash, usize), PrivateSettlementPhaseCertificateV1>,
    // Members holding a promoted leg: (payload digest, member). These responders audit at
    // promotion, so a promoted leg is `Audited` until a QC arrives. A real member refuses a
    // Prepare vote before `Audited`, and the SDK asks for none before three members of every
    // pending committee report it.
    promoted: BTreeSet<(Hash, usize)>,
    // Requests that never arrive: (stage, leg ordinal, member).
    pub(super) cut: BTreeSet<(&'static str, u8, usize)>,
    // Routes whose window has passed for one leg: every member rejects (stage, leg ordinal).
    pub(super) closed: BTreeSet<(&'static str, u8)>,
    // Members whose phase-certificate read of one leg reports what they store only once:
    // every later read omits that phase's QC (and, for Prepare, the Commit QC that would
    // need it). (leg ordinal, member) -> (phase, reads so far).
    pub(super) fickle: BTreeMap<(u8, usize), (PrivateSettlementPhaseV1, usize)>,
    // Members whose State has not yet applied the Register: each refuses this many more Commit
    // votes of its leg with the uniform phase rejection. (leg ordinal, member) -> refusals.
    pub(super) lagging: BTreeMap<(u8, usize), usize>,
    // Every request a member was sent, delivered or not: (stage, leg ordinal, member).
    pub(super) requests: Vec<(&'static str, u8, usize)>,
}
fn sign(
    authority: &PrivateSettlementCommitteeAuthorityV1,
    index: usize,
    preimage: &[u8],
) -> PrivateSettlementMemberSignatureV1 {
    // context_fixture assigns this same deterministic roster to both lanes.
    let (_, keys) = finalization_authority_v1(authority.route, 0);
    let key = keys
        .iter()
        .find(|key| key.public_key() == authority.validators[index].public_key())
        .unwrap();
    PrivateSettlementMemberSignatureV1::sign(key, preimage).unwrap()
}
fn rejected() -> eyre::Result<http::Response<Vec<u8>>> {
    Ok(http::Response::builder()
        .status(400)
        .header("content-type", "application/json")
        .body(norito::json::to_vec(&norito::json!({
            "code": "private_settlement_phase_rejected",
            "message": "simulated sidecar refusal",
        }))?)?)
}
impl Committees {
    /// Record one request and answer it as lost or rejected when its stage is cut or closed.
    fn admit(
        &mut self,
        stage: &'static str,
        leg: u8,
        member: usize,
    ) -> Option<eyre::Result<http::Response<Vec<u8>>>> {
        self.requests.push((stage, leg, member));
        if self.cut.contains(&(stage, leg, member)) {
            return Some(Err(eyre::eyre!(
                "simulated coordinator stop: the request never arrived"
            )));
        }
        self.closed.contains(&(stage, leg)).then(rejected)
    }

    /// Lifecycle of a member's leg that holds no QC: `Audited` once promoted, else `Collecting`.
    fn uncertified_lifecycle(
        &self,
        digest: Hash,
        member: usize,
    ) -> PrivateSettlementLifecycleDtoV1 {
        if self.promoted.contains(&(digest, member)) {
            PrivateSettlementLifecycleDtoV1::Audited
        } else {
            PrivateSettlementLifecycleDtoV1::Collecting
        }
    }

    /// Requests sent to members of leg `leg` from request number `first` on.
    pub(super) fn leg_stages_from(&self, first: usize, leg: u8) -> Vec<(&'static str, usize)> {
        self.requests[first..]
            .iter()
            .filter(|(_, sent, _)| *sent == leg)
            .map(|(stage, _, member)| (*stage, *member))
            .collect()
    }

    /// The QC of `phase` that `member` of leg `leg` durably holds.
    pub(super) fn held(
        &self,
        phase: PrivateSettlementPhaseV1,
        leg: u8,
        member: usize,
    ) -> Option<PrivateSettlementPhaseCertificateV1> {
        let digest = self
            .legs
            .iter()
            .find(|(_, (_, ordinal, _))| *ordinal == leg)
            .map(|(digest, _)| *digest)?;
        match phase {
            PrivateSettlementPhaseV1::Prepare => &self.certificates,
            PrivateSettlementPhaseV1::Commit => &self.commits,
        }
        .get(&(digest, member))
        .cloned()
    }

    // One member's vote on one leg's `phase` body.
    fn vote(
        &self,
        member: usize,
        payload_digest: Hash,
        manifest: &AtomicPrivateSettlementV1,
        phase: PrivateSettlementPhaseV1,
        prepared_bundle_digest: Hash,
    ) -> eyre::Result<http::Response<Vec<u8>>> {
        let (bundle_id, ordinal, authority) = &self.legs[&payload_digest];
        let leg = manifest.legs[usize::from(*ordinal)];
        let body = PrivateSettlementPhaseBodyV1 {
            network_id: manifest.network_id,
            bundle_id: *bundle_id,
            manifest_digest: manifest.manifest_digest()?,
            leg_ordinal: *ordinal,
            route: leg.route,
            delta_digest: leg.delta_digest,
            authority_digest: authority.digest()?,
            prepared_bundle_digest,
            phase,
            authority_context_height: manifest.authority_context_height,
            expiry_height: manifest.expiry_height,
        };
        let vote = PrivateSettlementPhaseVoteV1 {
            version: 1,
            body,
            signer: authority.validators[member].clone(),
            signature: sign(authority, member, &body.signature_preimage()?),
        };
        json(&PrivateSettlementPhaseVoteResponseV1 {
            bundle_id: *bundle_id,
            payload_digest,
            leg_ordinal: *ordinal,
            vote,
        })
    }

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
            if let Some(refused) = self.admit("availability", body.leg_ordinal, index) {
                return refused;
            }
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
            let ordinal = request.payload.statement.leg_ordinal;
            if let Some(refused) = self.admit("promotion", ordinal, index) {
                return refused;
            }
            let payload_digest = request.payload.availability.body.payload_digest;
            self.promoted.insert((payload_digest, index));
            return json(&PrivateSettlementLegUploadResponseV1 {
                bundle_id: request.manifest.bundle_id,
                payload_digest,
                leg_ordinal: request.payload.statement.leg_ordinal,
                disposition: PrivateSettlementLegUploadDispositionV1::Stored,
                lifecycle: self.uncertified_lifecycle(payload_digest, index),
            });
        }
        if path.ends_with("/prepare-votes") {
            let request: PrivateSettlementPrepareVoteRequestV1 =
                norito::json::from_slice(&http.body)?;
            let ordinal = self.legs[&request.payload_digest].1;
            if let Some(refused) = self.admit("prepare-vote", ordinal, index) {
                return refused;
            }
            return self.vote(
                index,
                request.payload_digest,
                &request.manifest,
                PrivateSettlementPhaseV1::Prepare,
                Hash::prehashed([0; 32]),
            );
        }
        if path.ends_with("/commit-votes") {
            let request: PrivateSettlementCommitVoteRequestV1 =
                norito::json::from_slice(&http.body)?;
            let ordinal = self.legs[&request.payload_digest].1;
            if let Some(refused) = self.admit("commit-vote", ordinal, index) {
                return refused;
            }
            // `commit_vote` refuses a barrier that is not registered in the member's own State.
            if let Some(refusals) = self.lagging.get_mut(&(ordinal, index))
                && *refusals > 0
            {
                *refusals -= 1;
                return rejected();
            }
            // Commit signing requires this member's own durable Prepare QC.
            if !self
                .certificates
                .contains_key(&(request.payload_digest, index))
            {
                return rejected();
            }
            let barrier = request.barrier;
            return self.vote(
                index,
                request.payload_digest,
                &barrier.manifest,
                PrivateSettlementPhaseV1::Commit,
                barrier.prepared_bundle_digest,
            );
        }
        if path.ends_with("/phases/certificates") {
            let request: PrivateSettlementPhaseCertificateRequestV1 =
                norito::json::from_slice(&http.body)?;
            let body = request.certificate.body;
            let stage = match body.phase {
                PrivateSettlementPhaseV1::Prepare => "prepare-handoff",
                PrivateSettlementPhaseV1::Commit => "commit-handoff",
            };
            if let Some(refused) = self.admit(stage, body.leg_ordinal, index) {
                return refused;
            }
            let (held, lifecycle) = match body.phase {
                PrivateSettlementPhaseV1::Prepare => (
                    &mut self.certificates,
                    PrivateSettlementLifecycleDtoV1::Prepared,
                ),
                PrivateSettlementPhaseV1::Commit => (
                    &mut self.commits,
                    PrivateSettlementLifecycleDtoV1::CommitCertified,
                ),
            };
            // A member keeps the first QC it stored for a leg and phase.
            held.entry((request.payload_digest, index))
                .or_insert(request.certificate);
            return json(&PrivateSettlementPhaseCertificateResponseV1 {
                bundle_id: body.bundle_id,
                payload_digest: request.payload_digest,
                leg_ordinal: body.leg_ordinal,
                phase: body.phase,
                lifecycle,
            });
        }
        assert!(
            path.ends_with("/phase-certificates"),
            "unexpected endpoint {path}"
        );
        let digest = path.split('/').rev().nth(1).unwrap().parse::<Hash>()?;
        let (id, ordinal) = (self.legs[&digest].0, self.legs[&digest].1);
        if let Some(refused) = self.admit("recover", ordinal, index) {
            return refused;
        }
        let mut certificate = self.certificates.get(&(digest, index)).cloned();
        let mut commit = self.commits.get(&(digest, index)).cloned();
        if let Some((phase, reads)) = self.fickle.get_mut(&(ordinal, index)) {
            *reads += 1;
            if *reads > 1 {
                if *phase == PrivateSettlementPhaseV1::Prepare {
                    certificate = None;
                }
                commit = None;
            }
        }
        json(&PrivateSettlementPhaseCertificatesResponseV1 {
            bundle_id: id,
            payload_digest: digest,
            leg_ordinal: ordinal,
            lifecycle: if commit.is_some() {
                PrivateSettlementLifecycleDtoV1::CommitCertified
            } else if certificate.is_some() {
                PrivateSettlementLifecycleDtoV1::Prepared
            } else {
                self.uncertified_lifecycle(digest, index)
            },
            prepare_certificate: certificate,
            commit_certificate: commit,
        })
    }
}
