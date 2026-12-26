//! Client paths of the anonymous Parliament family (`specs/parliament_private_ballot_design.md`
//! sections 6 and 12.3, slice 5). Each public whole-record read and ballot submission uses
//! a fresh transport, separate from the account-authenticated instruction drafts. Custom
//! backends must implement [`crate::http::HttpTransport::isolated_ballot_transport`].
//!
//! A ballot is submitted with **none** of this client's configured headers: no API token, no
//! canonical account authentication, no witness and no caller correlation header. The client
//! sends the canonical envelope frame and its media type alone, so the request carries nothing
//! that links it to an account. Network-origin hiding still needs a qualified anonymity
//! transport, which this path does not provide (design section 6).
//!
//! The wallet that proves and stamps a ballot is `iroha_parliament_ballot::wallet`; this
//! module never receives the credential secret or the proving tape.

use iroha_data_model::{
    governance::{
        anonymous_ballot::{
            BallotScopeV1, CanonicalAnonymousBallotEnvelopeV1, CreateAnonymousParliamentAttemptV1,
            RegisterParliamentCredentialV1, SubmitAnonymousParliamentTransitionV1,
        },
        types::GovernanceAttemptId,
    },
    isi::{InstructionBox, framed_instruction_payload},
};
use iroha_torii_shared::route_catalog::runtime_governance as routes;

use super::*;

/// A public ballot peer could not confirm handling. Retain the same intent and envelope,
/// check the board and retry with bounded backoff. No peer-controlled text is retained.
#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum AnonymousBallotPeerUnavailable {
    /// The public request failed in transport, possibly after reaching the peer.
    #[error("anonymous ballot transport failed")]
    Transport,
    /// The peer deferred the request or was unavailable.
    #[error("anonymous ballot peer returned HTTP {0}")]
    Deferred(StatusCode),
}

/// Path of the account- and session-free submission route.
pub(crate) const ANONYMOUS_BALLOT_SUBMIT_PATH: &str = "v1/gov/anonymous-ballots";
/// Prefix of the public board read; the scope follows as 128 lowercase hex digits.
pub(crate) const ANONYMOUS_BALLOT_BOARD_PATH: &str = "v1/gov/anonymous-ballots/boards";
/// Prefix of the public attempt read; the attempt id follows as 64 lowercase hex digits.
pub(crate) const ANONYMOUS_BALLOT_ATTEMPT_PATH: &str = "v1/gov/anonymous-ballots/attempts";
/// Largest board projection the node serves (`MAX_ANONYMOUS_BALLOT_BOARD_READ_BYTES_V1`).
pub(crate) const ANONYMOUS_BALLOT_BOARD_MAX_BYTES: usize = 1024 * 1024;
/// Largest attempt projection the node serves
/// (`MAX_ANONYMOUS_PARLIAMENT_ATTEMPT_READ_BYTES_V1`).
pub(crate) const ANONYMOUS_PARLIAMENT_ATTEMPT_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Lowercase hexadecimal of `bytes`.
fn lower_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            use core::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
            out
        })
}

impl Client {
    /// Authenticate a proposal draft and return the exact local instruction for signing.
    ///
    /// # Errors
    /// Fails on transport, encoding, HTTP or response-binding errors.
    pub fn post_anonymous_parliament_attempt_draft(
        &self,
        request: &CreateAnonymousParliamentAttemptV1,
    ) -> Result<InstructionBox> {
        if matches!(
            &request.proposal,
            iroha_data_model::governance::types::ProposalKind::RuntimeUpgrade(_)
        ) {
            return Err(eyre!(
                "runtime proposals require their original signed runtime creator"
            ));
        }
        self.anonymous_parliament_draft(
            routes::GOV_ANONYMOUS_PARLIAMENT_ATTEMPT_DRAFT.path(),
            request,
        )
    }

    /// Authenticate a fact or intent draft and return the exact local instruction for signing.
    ///
    /// # Errors
    /// Fails on transport, encoding, HTTP or response-binding errors.
    pub fn post_anonymous_parliament_transition_draft(
        &self,
        request: &SubmitAnonymousParliamentTransitionV1,
    ) -> Result<InstructionBox> {
        self.anonymous_parliament_draft(
            routes::GOV_ANONYMOUS_PARLIAMENT_TRANSITION_DRAFT.path(),
            request,
        )
    }

    /// Authenticate the public credential proof draft for a seat. This request identifies the
    /// registering account. Use the returned instruction alone in a direct signed transaction.
    ///
    /// # Errors
    /// Fails on transport, encoding, HTTP or response-binding errors.
    pub fn post_parliament_credential_draft(
        &self,
        request: &RegisterParliamentCredentialV1,
    ) -> Result<InstructionBox> {
        self.anonymous_parliament_draft(
            routes::GOV_ANONYMOUS_PARLIAMENT_CREDENTIAL_DRAFT.path(),
            request,
        )
    }

    fn anonymous_parliament_draft<T>(&self, path: &str, request: &T) -> Result<InstructionBox>
    where
        T: norito::json::JsonSerialize + Clone + Into<InstructionBox>,
    {
        let instruction = request.clone().into();
        let (wire_id, payload) = framed_instruction_payload(&instruction)
            .ok_or_else(|| eyre!("unregistered Parliament instruction"))?;
        let limit = payload
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(4096))
            .ok_or_else(|| eyre!("Parliament draft size overflow"))?;
        let url = join_torii_url(&self.torii_url, path);
        let response = self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, norito::json::to_vec(request)?)?
                .replace_header("Content-Type", APPLICATION_JSON)
                .replace_header("Accept", APPLICATION_JSON)
                .max_response_bytes(limit),
        )?;
        if response.status() != StatusCode::OK {
            return Err(eyre!(
                "Parliament draft returned HTTP {}",
                response.status()
            ));
        }
        let draft: ParliamentInstructionDraftV1 = norito::json::from_slice(response.body())?;
        if draft.wire_id != wire_id || draft.payload_hex != hex::encode(payload) {
            return Err(eyre!("Parliament draft differs from the local instruction"));
        }
        Ok(instruction)
    }

    /// Validate the public endpoint before constructing a ballot request or forwarding
    /// a relay destination to another process. Plain HTTP is limited to loopback.
    ///
    /// # Errors
    /// Rejects URL credentials, query strings, fragments and insecure remote origins.
    pub fn validate_anonymous_ballot_endpoint(url: &Url) -> Result<()> {
        let local = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain("localhost")) => true,
            _ => false,
        };
        eyre::ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && (url.scheme() == "https" || (url.scheme() == "http" && local)),
            "use a credential-free HTTPS or loopback ballot endpoint"
        );
        Ok(())
    }

    fn public_ballot_request(&self, method: HttpMethod, url: Url) -> Result<DefaultRequestBuilder> {
        Self::validate_anonymous_ballot_endpoint(&self.torii_url)?;
        let transport = self.http_transport.isolated_ballot_transport()?;
        let builder = DefaultRequestBuilder::new(method, url).with_transport(transport);
        Ok(if self.torii_request_timeout.is_zero() {
            builder
        } else {
            builder.timeout(self.torii_request_timeout)
        })
    }

    /// The submission request: the envelope frame and its media type, and none of this client's
    /// configured headers.
    pub(crate) fn anonymous_ballot_submission_request(
        &self,
        envelope: &CanonicalAnonymousBallotEnvelopeV1,
    ) -> Result<DefaultRequestBuilder> {
        let url = join_torii_url(&self.torii_url, ANONYMOUS_BALLOT_SUBMIT_PATH);
        Ok(self
            .public_ballot_request(HttpMethod::POST, url)?
            .header("Content-Type", APPLICATION_NORITO)
            .max_response_bytes(4096)
            .body(envelope.as_bytes().to_vec()))
    }

    fn send_public_ballot_request(
        &self,
        builder: DefaultRequestBuilder,
    ) -> Result<Response<Vec<u8>>> {
        let response = builder
            .build()?
            .send_blocking()
            .map_err(|_| AnonymousBallotPeerUnavailable::Transport)?;
        if matches!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            return Err(AnonymousBallotPeerUnavailable::Deferred(response.status()).into());
        }
        self.enforce_alias_policy(&response)
            .map_err(|_| eyre!("anonymous ballot peer failed alias verification"))?;
        Ok(response)
    }

    /// POST `/v1/gov/anonymous-ballots`: submit one canonical signerless ballot envelope.
    ///
    /// `Ok(())` means the node handled the ballot: it is resident in its queue, or its nullifier
    /// is already pending or committed. It is **not** finalized acceptance; confirm acceptance
    /// from the scope's corpus ([`Self::anonymous_ballot_board`]), and resubmit through several
    /// peers until it is there (design section 6).
    ///
    /// # Errors
    /// Wrong network, transport failure, or any response other than an empty `202`:
    /// a stable rejection code (`400`),
    /// a body above the node's limit (`413`), local back-pressure or deferral (`429`) and an
    /// unavailable node (`503`). Only the status is reported. An untrusted peer's response
    /// body can contain identifying material. Transport errors, 429 and 503 return
    /// [`AnonymousBallotPeerUnavailable`].
    pub fn submit_anonymous_ballot(
        &self,
        envelope: &CanonicalAnonymousBallotEnvelopeV1,
    ) -> Result<()> {
        if &envelope.envelope()?.network_id != self.network_id() {
            return Err(eyre!("anonymous ballot belongs to another network"));
        }
        let response =
            self.send_public_ballot_request(self.anonymous_ballot_submission_request(envelope)?)?;
        if response.status() != StatusCode::ACCEPTED {
            return Err(eyre!(
                "anonymous ballot returned HTTP {}",
                response.status()
            ));
        }
        if !response.body().is_empty() {
            return Err(eyre!("unexpected anonymous ballot acknowledgement body"));
        }
        Ok(())
    }

    /// GET `/v1/gov/anonymous-ballots/boards/{scope}`: the canonical Norito bytes of the public
    /// board of `scope` (`ParliamentBallotBoardRecordV1`): its sealed context, casting window and
    /// whole corpus. A wallet builds its proof context from it and confirms acceptance in it.
    ///
    /// # Errors
    /// Transport failure, a missing board (`404`) or any other non-`200` response.
    pub fn anonymous_ballot_board(&self, scope: &BallotScopeV1) -> Result<Vec<u8>> {
        let url = join_torii_url_with_path_segments(
            &self.torii_url,
            ANONYMOUS_BALLOT_BOARD_PATH,
            &[&lower_hex(scope.as_bytes())],
        );
        self.anonymous_family_read(
            url,
            ANONYMOUS_BALLOT_BOARD_MAX_BYTES,
            "anonymous-ballot board",
        )
    }

    /// GET `/v1/gov/anonymous-ballots/attempts/{governance_attempt_id}`: the canonical Norito
    /// bytes of one anonymous Parliament attempt (its elections, assignments, bodies and
    /// committed schedule).
    ///
    /// # Errors
    /// Transport failure, a missing attempt (`404`) or any other non-`200` response.
    pub fn anonymous_parliament_attempt(
        &self,
        governance_attempt_id: &GovernanceAttemptId,
    ) -> Result<Vec<u8>> {
        let url = join_torii_url_with_path_segments(
            &self.torii_url,
            ANONYMOUS_BALLOT_ATTEMPT_PATH,
            &[&lower_hex(governance_attempt_id.as_bytes())],
        );
        self.anonymous_family_read(
            url,
            ANONYMOUS_PARLIAMENT_ATTEMPT_MAX_BYTES,
            "anonymous Parliament attempt",
        )
    }

    fn anonymous_family_read(&self, url: Url, max_bytes: usize, what: &str) -> Result<Vec<u8>> {
        let response = self.send_public_ballot_request(
            self.public_ballot_request(HttpMethod::GET, url)?
                .header("Accept", APPLICATION_NORITO)
                .max_response_bytes(max_bytes),
        )?;
        if response.status() != StatusCode::OK {
            return Err(eyre!("failed to read {what}, HTTP {}", response.status()));
        }
        Ok(response.into_body())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{
        evidence_http_tests::{
            base_url, capture_request, capture_requests, client_with_base_url, empty_response,
            json_response, with_mock_http,
        },
        tests::assert_canonical_account_signed_json_request,
    };

    #[test]
    fn public_peer_urls_cannot_carry_credentials_or_insecure_remote_origins() {
        for url in [
            "https://peer.example/path",
            "http://127.0.0.1:8080",
            "http://[::1]:8081",
        ] {
            Client::validate_anonymous_ballot_endpoint(&url.parse().unwrap()).unwrap();
        }
        for url in [
            "http://peer.example",
            "https://account@peer.example",
            "https://peer.example/?key=value",
            "https://peer.example/#account",
        ] {
            let url = url.parse().unwrap();
            assert!(Client::validate_anonymous_ballot_endpoint(&url).is_err());
            let mut client = client_with_base_url(base_url());
            client.torii_url = url;
            let ballot = envelope(*client.network_id());
            assert!(client.anonymous_ballot_submission_request(&ballot).is_err());
            let err = client
                .anonymous_ballot_board(&BallotScopeV1::new([1; 64]))
                .unwrap_err();
            assert!(err.to_string().contains("credential-free"));
            assert!(!err.to_string().contains("peer.example"));
        }
    }

    #[test]
    fn public_ballot_routes_refuse_an_account_only_transport_before_dispatch() {
        use crate::http::{HttpTransport, TransportFuture, TransportRequest};

        #[derive(Debug)]
        struct AccountOnly;
        impl HttpTransport for AccountOnly {
            fn send_blocking(&self, _: TransportRequest) -> Result<Response<Vec<u8>>> {
                panic!("ballot reached the account pool")
            }

            fn send(&self, _: TransportRequest) -> TransportFuture<'_> {
                panic!("ballot reached the account pool")
            }
        }

        let client = client_with_base_url("https://mock.local/".parse().unwrap())
            .to_builder()
            .http_transport(std::sync::Arc::new(AccountOnly))
            .build()
            .unwrap();
        for error in [
            client
                .submit_anonymous_ballot(&envelope(*client.network_id()))
                .unwrap_err(),
            client
                .anonymous_ballot_board(&BallotScopeV1::new([7; 64]))
                .unwrap_err(),
            client
                .anonymous_parliament_attempt(&GovernanceAttemptId::new([2; 32]))
                .unwrap_err(),
        ] {
            assert!(error.to_string().contains("cannot isolate"));
            assert!(!error.is::<AnonymousBallotPeerUnavailable>());
        }
    }

    #[test]
    fn public_records_and_acknowledgements_never_use_account_headers() {
        let mut client = client_with_base_url("https://mock.local/".parse().unwrap());
        for name in [
            "Authorization",
            "Cookie",
            "X-API-Token",
            HEADER_ACCOUNT,
            "X-Request-Id",
        ] {
            client.headers.insert(name.into(), "configured".into());
        }
        let ballot = envelope(*client.network_id());
        let scope = BallotScopeV1::new([7; 64]);
        let attempt = GovernanceAttemptId::new([2; 32]);
        let (_, reads) = capture_requests(empty_response(StatusCode::OK), |transport| {
            let c = client.clone().with_test_http_transport(transport);
            c.anonymous_ballot_board(&scope).unwrap();
            c.anonymous_parliament_attempt(&attempt).unwrap();
        });
        assert_eq!(reads.len(), 2);
        for (read, limit) in reads.iter().zip([
            ANONYMOUS_BALLOT_BOARD_MAX_BYTES,
            ANONYMOUS_PARLIAMENT_ATTEMPT_MAX_BYTES,
        ]) {
            assert_eq!(read.method, HttpMethod::GET);
            assert_eq!(
                read.headers,
                vec![("accept".to_owned(), APPLICATION_NORITO.to_owned())]
            );
            assert_eq!(read.max_response_bytes, limit);
            assert!(read.body.is_empty());
        }
        for (response, success) in [
            (empty_response(StatusCode::ACCEPTED), true),
            (json_response(StatusCode::ACCEPTED, "{}"), false),
            (empty_response(StatusCode::OK), false),
        ] {
            let (result, snapshot) = capture_request(response, |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .submit_anonymous_ballot(&ballot)
            });
            assert_eq!(result.is_ok(), success);
            assert_eq!(snapshot.max_response_bytes, 4096);
            assert_eq!(snapshot.body, ballot.as_bytes());
        }
        let mut other = ballot.envelope().unwrap();
        other.network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"another-genesis",
        )));
        let foreign = CanonicalAnonymousBallotEnvelopeV1::from_envelope(&other).unwrap();
        let (result, sent) = capture_requests(empty_response(StatusCode::ACCEPTED), |transport| {
            client
                .with_test_http_transport(transport)
                .submit_anonymous_ballot(&foreign)
        });
        assert!(result.is_err());
        assert!(sent.is_empty());
    }

    #[test]
    fn only_transient_ballot_responses_invite_an_exact_retry() {
        let client = client_with_base_url("https://mock.local/".parse().unwrap());
        let ballot = envelope(*client.network_id());
        with_mock_http(
            |_| Err(eyre!("untrusted peer-identifier")),
            |transport| {
                let error = client
                    .clone()
                    .with_test_http_transport(transport)
                    .submit_anonymous_ballot(&ballot)
                    .unwrap_err();
                assert!(matches!(
                    error.downcast_ref::<AnonymousBallotPeerUnavailable>(),
                    Some(AnonymousBallotPeerUnavailable::Transport)
                ));
                assert!(!format!("{error:?}").contains("peer-identifier"));
            },
        );
        for status in [
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::BAD_REQUEST,
            StatusCode::PAYLOAD_TOO_LARGE,
            StatusCode::OK,
        ] {
            let mut response = json_response(status, "peer-identifier");
            response
                .headers_mut()
                .insert(HEADER_SORA_PROOF, "invalid!".parse().unwrap());
            let (_, requests) = capture_requests(response, |transport| {
                let c = client.clone().with_test_http_transport(transport);
                for error in [
                    c.submit_anonymous_ballot(&ballot).unwrap_err(),
                    c.anonymous_ballot_board(&BallotScopeV1::new([7; 64]))
                        .unwrap_err(),
                ] {
                    assert_eq!(
                        error.is::<AnonymousBallotPeerUnavailable>(),
                        matches!(
                            status,
                            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
                        )
                    );
                    assert!(!format!("{error:?}").contains("peer-identifier"));
                    if status == StatusCode::OK {
                        assert!(error.to_string().contains("alias verification"));
                    }
                }
            });
            assert_eq!(requests.len(), 2);
        }
    }

    #[test]
    fn untrusted_error_bodies_are_not_returned_to_the_wallet() {
        let client = client_with_base_url("https://mock.local/".parse().unwrap());
        let ballot = envelope(*client.network_id());
        let (_, sent) = capture_requests(
            json_response(StatusCode::BAD_REQUEST, r#"{"message":"peer-identifier"}"#),
            |transport| {
                let c = client.with_test_http_transport(transport);
                for error in [
                    c.submit_anonymous_ballot(&ballot).unwrap_err(),
                    c.anonymous_ballot_board(&BallotScopeV1::new([7; 64]))
                        .unwrap_err(),
                ] {
                    assert!(error.to_string().contains("400"));
                    assert!(!format!("{error:?}").contains("peer-identifier"));
                }
            },
        );
        assert_eq!(sent.len(), 2);
    }

    #[test]
    fn a_generic_draft_cannot_supply_runtime_notice_or_proposal_time() {
        use iroha_data_model::{
            governance::types::{ProposalKind, RuntimeUpgradeProposal},
            runtime::lifecycle::{ChangeSetId, RuntimeNoticeV1, RuntimeUpgradeActionV1},
        };
        let client = client_with_base_url("https://mock.local/".parse().unwrap());
        let request = CreateAnonymousParliamentAttemptV1 {
            proposal: ProposalKind::RuntimeUpgrade(RuntimeUpgradeProposal {
                proposal_operator: client.account.clone(),
                action: RuntimeUpgradeActionV1::Cancel(ChangeSetId([9; 32])),
                notice: RuntimeNoticeV1 {
                    blocks: 0,
                    ms: 0,
                    approval_cushion_ms: 0,
                },
                proposed_ms: 0,
            }),
            attempt_sequence: 0,
        };
        let (result, sent) = capture_requests(empty_response(StatusCode::OK), |transport| {
            client
                .with_test_http_transport(transport)
                .post_anonymous_parliament_attempt_draft(&request)
        });
        assert!(result.is_err());
        assert!(sent.is_empty());
    }

    #[test]
    fn drafts_authenticate_the_exact_json_and_reject_substituted_frames() {
        use iroha_data_model::governance::{
            anonymous_ballot::{
                AnonymousParliamentTransitionV1, CredentialCommitmentV1, CredentialRegistrationV1,
                RegistrationAuthorizationV1, RegistrationProofBytesV1,
            },
            types::{
                AbiVersion, BodyElectionAttemptId, ContractAbiHash, ContractCodeHash,
                DeployContractProposal, ProposalKind,
            },
        };
        let mut client = client_with_base_url("https://mock.local/".parse().unwrap());
        for name in [
            HEADER_ACCOUNT,
            HEADER_PUBLIC_KEY,
            HEADER_WITNESS,
            HEADER_NONCE,
            HEADER_SIGNATURE,
            "Content-Type",
            "Accept",
        ] {
            client.headers.insert(name.into(), "configured".into());
        }
        let attempt = CreateAnonymousParliamentAttemptV1 {
            proposal: ProposalKind::DeployContract(DeployContractProposal {
                proposal_operator: client.account.clone(),
                contract_address: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
                    .parse()
                    .unwrap(),
                code_hash: ContractCodeHash::new([1; 32]),
                abi_hash: ContractAbiHash::new([2; 32]),
                abi_version: AbiVersion::new(1),
                manifest_provenance: None,
            }),
            attempt_sequence: 0,
        };
        let governance_attempt_id = attempt.governance_attempt_id();
        let transition = SubmitAnonymousParliamentTransitionV1 {
            governance_attempt_id,
            transition: AnonymousParliamentTransitionV1::RegisterInitialSortition,
        };
        let registration = RegisterParliamentCredentialV1 {
            governance_attempt_id,
            election_attempt_id: BodyElectionAttemptId::new([3; 32]),
            registration: CredentialRegistrationV1 {
                commitment: CredentialCommitmentV1::new([4; 128]),
                authorization: RegistrationAuthorizationV1::new([5; 64]),
                proof: RegistrationProofBytesV1::new(vec![6; RegistrationProofBytesV1::LENGTH])
                    .unwrap(),
            },
        };
        let check = |path: &str,
                     body: Vec<u8>,
                     expected: InstructionBox,
                     call: &dyn Fn(&Client) -> Result<InstructionBox>| {
            let (wire_id, payload) = framed_instruction_payload(&expected).unwrap();
            let exact = ParliamentInstructionDraftV1 {
                wire_id: wire_id.into(),
                payload_hex: hex::encode(&payload),
            };
            for (draft, valid) in [
                (exact.clone(), true),
                (
                    ParliamentInstructionDraftV1 {
                        wire_id: "another.instruction".into(),
                        ..exact.clone()
                    },
                    false,
                ),
                (
                    ParliamentInstructionDraftV1 {
                        payload_hex: "01abef".into(),
                        ..exact
                    },
                    false,
                ),
            ] {
                let response =
                    json_response(StatusCode::OK, &norito::json::to_json(&draft).unwrap());
                let (result, sent) = capture_request(response, |transport| {
                    call(&client.clone().with_test_http_transport(transport))
                });
                assert_eq!(sent.url.path(), path);
                assert_eq!(sent.method, HttpMethod::POST);
                assert_eq!(sent.body, body);
                assert_eq!(sent.max_response_bytes, 2 * payload.len() + 4096);
                assert_canonical_account_signed_json_request(&client, &sent);
                if valid {
                    assert_eq!(result.unwrap(), expected);
                } else {
                    assert!(result.is_err());
                }
            }
        };
        check(
            "/v1/gov/anonymous-parliament/attempts/draft",
            norito::json::to_vec(&attempt).unwrap(),
            attempt.clone().into(),
            &|c| c.post_anonymous_parliament_attempt_draft(&attempt),
        );
        check(
            "/v1/gov/anonymous-parliament/transitions/draft",
            norito::json::to_vec(&transition).unwrap(),
            transition.clone().into(),
            &|c| c.post_anonymous_parliament_transition_draft(&transition),
        );
        check(
            "/v1/gov/anonymous-parliament/credentials/draft",
            norito::json::to_vec(&registration).unwrap(),
            registration.clone().into(),
            &|c| c.post_parliament_credential_draft(&registration),
        );
    }

    /// A canonical envelope frame on `network`: structural bytes only, no valid proof.
    fn envelope(network_id: iroha_data_model::NetworkId) -> CanonicalAnonymousBallotEnvelopeV1 {
        use iroha_data_model::governance::anonymous_ballot::{
            AdmissionNonceV1, AdmissionStampV1, AnonymousBallotEnvelopeV1, AnonymousBallotV1,
            BallotChoiceV1, BallotProofBytesV1, NullifierV1, ProofProfileIdV1, VoteAuthorizationV1,
        };
        CanonicalAnonymousBallotEnvelopeV1::from_envelope(&AnonymousBallotEnvelopeV1 {
            network_id,
            ballot: AnonymousBallotV1 {
                scope: BallotScopeV1::new([0x44; 64]),
                vote: BallotChoiceV1::Aye,
                nullifier: NullifierV1::new([0x33; 128]),
                auth_v: VoteAuthorizationV1::new([0x55; 64]),
                profile_id: ProofProfileIdV1::V1,
                stamp: AdmissionStampV1 {
                    nonce: AdmissionNonceV1::new([0x66; 32]),
                },
                proof: BallotProofBytesV1::new(vec![0x6b; BallotProofBytesV1::LENGTH])
                    .expect("exact proof length"),
            },
        })
        .expect("a canonical frame")
    }

    #[test]
    fn a_ballot_request_carries_none_of_the_clients_credentials() {
        let mut client = client_with_base_url("https://mock.local/".parse().unwrap());
        for (name, value) in [
            ("X-API-Token", "listener-secret"),
            ("Authorization", "Bearer session"),
            (HEADER_ACCOUNT, "alice"),
            (HEADER_SIGNATURE, "c2lnbmF0dXJl"),
            (HEADER_PUBLIC_KEY, "cHVibGljLWtleQ=="),
            (HEADER_WITNESS, "d2l0bmVzcw"),
            ("X-Request-Id", "correlate-me"),
        ] {
            client.headers.insert(name.to_owned(), value.to_owned());
        }
        let envelope = envelope(*client.network_id());
        let snapshot = client
            .anonymous_ballot_submission_request(&envelope)
            .expect("valid endpoint")
            .build()
            .expect("a request")
            .snapshot();
        assert_eq!(snapshot.method, HttpMethod::POST);
        assert!(snapshot.url.path().ends_with("/v1/gov/anonymous-ballots"));
        // Only the media type: no token, account authentication, witness or correlation.
        assert_eq!(
            snapshot.headers,
            vec![("content-type".to_owned(), APPLICATION_NORITO.to_owned())]
        );
        assert_eq!(snapshot.body, envelope.as_bytes());
        // An ordinary read of this client keeps its configured listener credential.
        let read = client
            .default_request(HttpMethod::GET, base_url())
            .build()
            .expect("a request")
            .snapshot();
        assert!(read.headers.iter().any(|(name, _)| name == "x-api-token"));
    }

    #[test]
    fn read_paths_carry_one_canonical_lowercase_key() {
        assert_eq!(lower_hex(&[0x00, 0xab, 0x5f]), "00ab5f");
        let scope = BallotScopeV1::new([0xcd; 64]);
        let client = client_with_base_url("https://mock.local/".parse().unwrap());
        let url = join_torii_url_with_path_segments(
            &client.torii_url,
            ANONYMOUS_BALLOT_BOARD_PATH,
            &[&lower_hex(scope.as_bytes())],
        );
        assert!(url.path().ends_with(&format!(
            "/v1/gov/anonymous-ballots/boards/{}",
            "cd".repeat(64)
        )));
        let attempt = GovernanceAttemptId::new([0x5a; 32]);
        let url = join_torii_url_with_path_segments(
            &client.torii_url,
            ANONYMOUS_BALLOT_ATTEMPT_PATH,
            &[&lower_hex(attempt.as_bytes())],
        );
        assert!(url.path().ends_with(&format!(
            "/v1/gov/anonymous-ballots/attempts/{}",
            "5a".repeat(32)
        )));
    }
}
