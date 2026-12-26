//! Binary priced settlement transport. Every destination gets its own signed POST.

use super::*;
use iroha_torii_shared::private_swap::{
    PRICED_RESPONSE_MAX_BYTES_V1, PrivateSwapRequestV1, PrivateSwapTallyV1,
};

/// Redacted status of a non-successful priced settlement POST.
///
/// This identifies an HTTP response without exposing the endpoint, signed
/// request or response body. The status alone cannot identify the cause of
/// a uniform phase refusal or establish whether a prior request took effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapHttpError {
    /// HTTP status returned by the endpoint.
    pub status: u16,
    /// True only for HTTP 400 with the recognized uniform phase refusal code.
    /// This distinguishes a refused vote from a malformed request or overload.
    pub phase_rejected: bool,
}

impl std::fmt::Display for PrivateSwapHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "priced settlement request failed with HTTP {}",
            self.status
        )
    }
}

impl std::error::Error for PrivateSwapHttpError {}

/// When a quorum collection asks one member again.
///
/// A member answers HTTP 429 when its request admission is full, before it
/// runs the operation. It answers HTTP 503 when its committed state does not
/// hold what the request refers to. Neither answer comes from an executed
/// operation, so a repeated request replays no upload and no vote. Every
/// repeat is a new POST with its own nonce and account signature.
///
/// The pause before a repeat starts at ten milliseconds and doubles up to
/// 160. These refusals clear within one request or one block, far sooner
/// than the one-second `Retry-After` a member advertises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapQuorumPatienceV1 {
    /// Retries must begin before this duration has elapsed since dispatch.
    /// This does not cancel requests already in flight.
    pub window: Duration,
    /// Also ask again after HTTP 503. A sponsor learns of its registration
    /// from one peer and can ask for Commit before a committee member has
    /// committed that block.
    pub await_committed_state: bool,
}

impl PrivateSwapQuorumPatienceV1 {
    /// Ask every member exactly once.
    pub const ONCE: Self = Self {
        window: Duration::ZERO,
        await_committed_state: false,
    };
    const FIRST_PAUSE: Duration = Duration::from_millis(10);
    const LONGEST_PAUSE: Duration = Duration::from_millis(160);

    // An OS sleep can overrun the requested pause. Check the same dispatch
    // clock again on wake before counting or starting another request.
    fn pause_before_retry(
        self,
        pause: Duration,
        elapsed: impl Fn() -> Duration,
        sleep: impl FnOnce(Duration),
    ) -> bool {
        if pause >= self.window.saturating_sub(elapsed()) {
            return false;
        }
        sleep(pause);
        elapsed() < self.window
    }

    /// True when this failure is one a member is asked again after.
    fn covers(self, failure: &eyre::Report) -> bool {
        failure
            .downcast_ref::<PrivateSwapHttpError>()
            .is_some_and(|refusal| {
                refusal.status == 429 || (self.await_committed_state && refusal.status == 503)
            })
    }
}

/// The quorum of one priced operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSwapQuorumV1<T> {
    /// The first three accepted responses over one body, with their roster
    /// indices, in roster order.
    pub accepted: Vec<(usize, T)>,
    /// Repeated requests over all four members when the quorum formed.
    pub asked_again: u32,
}

/// What one member answered when it did not count towards a quorum. This holds
/// the status alone, never an address, a request or a response body.
fn priced_member_answer(cause: &eyre::Report) -> String {
    cause.downcast_ref::<PrivateSwapHttpError>().map_or_else(
        || "no valid response".to_owned(),
        |refusal| format!("HTTP {}", refusal.status),
    )
}

// Torii negotiates errors using the same Accept header as a successful vote.
// Only the status and the uniform public code cross this redaction boundary.
// A caller must never mistake a malformed request or overload for a refusal.
fn priced_phase_rejected(response: &Response<Vec<u8>>) -> bool {
    const REFUSAL: &str = "private_settlement_phase_rejected";
    if response.status() != StatusCode::BAD_REQUEST || response.body().len() > 4096 {
        return false;
    }
    let Ok(media) = exact_single_response_header_bytes(response, "content-type") else {
        return false;
    };
    let mut codes = response.headers().get_all("x-iroha-reject-code").iter();
    if codes
        .next()
        .is_some_and(|code| code.as_bytes() != REFUSAL.as_bytes())
        || codes.next().is_some()
    {
        return false;
    }
    let envelope: Option<iroha_torii_shared::ErrorEnvelope> =
        if media == APPLICATION_NORITO.as_bytes() {
            norito::decode_canonical(response.body()).ok()
        } else if Client::is_exact_json_content_type_bytes(media) {
            norito::json::from_slice(response.body()).ok()
        } else {
            None
        };
    envelope.is_some_and(|error| error.code() == REFUSAL)
}

impl Client {
    /// Send a priced private settlement request to one explicit committee endpoint.
    ///
    /// The caller owns endpoint selection, verification of returned signatures
    /// against the committed roster and comparison of observations with certified
    /// ledger state. A successful POST alone provides no finality guarantee.
    /// This call performs no automatic replay of a vote or upload.
    ///
    /// # Errors
    /// Rejects invalid endpoints, oversized messages, signing or transport
    /// failures, non-success statuses and ambiguous or noncanonical responses.
    /// A non-200 response carries a downcastable [`PrivateSwapHttpError`].
    pub fn private_swap_request_v1<R: PrivateSwapRequestV1>(
        &self,
        endpoint: &Url,
        request: &R,
    ) -> Result<R::Response> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let body = Self::encode_private_swap_v1(request)?;
        self.send_private_swap_v1::<R>(endpoint, body)
    }

    /// Encode one priced operation and send it to exactly four distinct members.
    ///
    /// Supply the endpoints of the receiving committee in authenticated roster
    /// order. The canonical body is shared only within this call. Each POST has
    /// an independent nonce and account signature. No failed POST is replayed.
    /// The roster must belong to the local leg. Never send a different leg's
    /// restricted material to these endpoints.
    /// The caller must check returned signer identities, votes and quorum.
    ///
    /// # Errors
    /// Invalid endpoints or an invalid body prevent dispatch. After dispatch all
    /// started workers are joined. Any failure fails the call, even if the other
    /// members replied successfully. A failure does not undo a member's vote.
    pub fn private_swap_committee_v1<R: PrivateSwapRequestV1>(
        &self,
        endpoints: &[Url],
        request: &R,
    ) -> Result<Vec<R::Response>>
    where
        R::Response: Send,
    {
        validate_private_settlement_committee_endpoints_v1(endpoints)?;
        let body = Self::encode_private_swap_v1(request)?;
        collect_private_settlement_committee_responses_v1(|index| {
            self.send_private_swap_v1::<R>(&endpoints[index], body.clone())
        })?
        .into_iter()
        .enumerate()
        .map(|(index, response)| {
            response.wrap_err_with(|| format!("priced operation {:?} member {index}", R::ROUTE))
        })
        .collect()
    }

    /// Send one priced operation to all four members and return at the first quorum.
    ///
    /// Supply the endpoints of the receiving committee in authenticated roster
    /// order, under the same restrictions as [`Self::private_swap_committee_v1`].
    /// `accept` receives each member's roster index and decoded response, and
    /// returns the body it certifies when it counts. It must check everything
    /// the certificate needs from one member: the signer identity at that index,
    /// the signature, and every body field the caller can derive from its own
    /// request. A member may answer with a genuine signature over another
    /// settlement. A refused response makes that member unavailable.
    ///
    /// The call returns the first three accepted responses over one body, in
    /// roster order, as soon as they exist ([`PrivateSwapTallyV1`]). Accepted
    /// responses over different bodies never count together, so one member
    /// cannot spoil the quorum through a field `accept` could not check. A
    /// certificate carries exactly three signatures,
    /// so the fourth answer cannot change it, and one slow, stopped or faulty
    /// member neither delays nor fails the phase. The request to the remaining
    /// member is not cancelled. Its worker completes in the background and its
    /// answer is dropped. Dropping it does not undo that member's upload or vote.
    ///
    /// `patience` bounds how long one member is asked again after an answer
    /// that ran nothing ([`PrivateSwapQuorumPatienceV1`]). Only that member is
    /// asked again, so a member that has answered receives no second request.
    /// No worker starts another request once the call has returned.
    ///
    /// # Errors
    /// Invalid endpoints or an invalid body prevent dispatch. After dispatch the
    /// call fails as soon as the members still to answer cannot complete three
    /// responses over one body, with the first member failure as its cause. In
    /// particular it fails once two members are unavailable. No executed POST is
    /// replayed.
    pub fn private_swap_committee_quorum_v1<R, A, B>(
        &self,
        endpoints: &[Url],
        request: &R,
        patience: PrivateSwapQuorumPatienceV1,
        accept: A,
    ) -> Result<PrivateSwapQuorumV1<R::Response>>
    where
        R: PrivateSwapRequestV1 + 'static,
        R::Response: Send + 'static,
        A: Fn(usize, &R::Response) -> Option<B>,
        B: PartialEq,
    {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicU32, Ordering},
        };

        /// Tells the workers that the caller has its answer.
        struct Returned(Arc<AtomicBool>);
        impl Drop for Returned {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        validate_private_settlement_committee_endpoints_v1(endpoints)?;
        let body = Arc::new(Self::encode_private_swap_v1(request)?);
        let runtime = tokio::runtime::Handle::try_current().ok();
        let returned = Returned(Arc::new(AtomicBool::new(false)));
        let asked_again = Arc::new(AtomicU32::new(0));
        let dispatched = std::time::Instant::now();
        let (results, inbox) = std::sync::mpsc::channel();
        for (index, endpoint) in endpoints.iter().enumerate() {
            let (client, endpoint) = (self.clone(), endpoint.clone());
            let body = Arc::clone(&body);
            let (results, runtime) = (results.clone(), runtime.clone());
            let (returned, asked_again) = (Arc::clone(&returned.0), Arc::clone(&asked_again));
            std::thread::Builder::new()
                .name(format!("aps-quorum-{index}"))
                .spawn(move || {
                    let _context = runtime.as_ref().map(tokio::runtime::Handle::enter);
                    let mut pause = PrivateSwapQuorumPatienceV1::FIRST_PAUSE;
                    let reply = loop {
                        let reply = client.send_private_swap_v1::<R>(&endpoint, body.to_vec());
                        let again = reply
                            .as_ref()
                            .is_err_and(|failure| patience.covers(failure))
                            && !returned.load(Ordering::Acquire)
                            && patience.pause_before_retry(
                                pause,
                                || dispatched.elapsed(),
                                std::thread::sleep,
                            );
                        if !again || returned.load(Ordering::Acquire) {
                            break reply;
                        }
                        asked_again.fetch_add(1, Ordering::Relaxed);
                        pause = (pause * 2).min(PrivateSwapQuorumPatienceV1::LONGEST_PAUSE);
                    };
                    // The caller may already have returned with a quorum.
                    let _ = results.send((index, reply));
                })
                .map_err(|_| eyre!("priced committee request worker could not start"))?;
        }
        drop(results);
        let mut tally = PrivateSwapTallyV1::default();
        let mut failure = None;
        let mut unavailable = Vec::with_capacity(endpoints.len());
        // A worker that panics drops its sender without a result. The loop then
        // ends once every other member has answered.
        while let Ok((index, reply)) = inbox.recv() {
            let (answer, cause) = match reply {
                Ok(response) => match accept(index, &response) {
                    Some(certified) => {
                        if let Some(accepted) = tally.count(index, certified, response) {
                            return Ok(PrivateSwapQuorumV1 {
                                accepted,
                                asked_again: asked_again.load(Ordering::Relaxed),
                            });
                        }
                        if tally.can_complete() {
                            continue;
                        }
                        break;
                    }
                    None => (
                        "refused response".to_owned(),
                        eyre!(
                            "priced operation {:?} member {index} returned a refused response",
                            R::ROUTE
                        ),
                    ),
                },
                Err(cause) => (
                    priced_member_answer(&cause),
                    cause.wrap_err(format!("priced operation {:?} member {index}", R::ROUTE)),
                ),
            };
            tally.exclude(index);
            unavailable.push(format!("member {index}: {answer}"));
            failure.get_or_insert(cause);
            if !tally.can_complete() {
                break;
            }
        }
        // Overload, a late block and a lost quorum differ only in what every
        // member answered and for how long, so the error keeps all of it.
        if tally.bodies() > 1 {
            unavailable.push(format!(
                "accepted replies certified {} different bodies",
                tally.bodies()
            ));
        }
        Err(failure
            .unwrap_or_else(|| {
                if tally.can_complete() {
                    eyre!("priced committee request worker stopped")
                } else {
                    eyre!(
                        "priced operation {:?} members certified different bodies",
                        R::ROUTE
                    )
                }
            })
            .wrap_err(format!(
                "priced operation {:?} accepted {} of {} required members after {} ms and {} repeated requests ({})",
                R::ROUTE,
                tally.leading(),
                PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1,
                dispatched.elapsed().as_millis(),
                asked_again.load(Ordering::Relaxed),
                unavailable.join(", ")
            )))
    }

    fn encode_private_swap_v1<R: PrivateSwapRequestV1>(request: &R) -> Result<Vec<u8>> {
        let body = norito::encode_canonical(request)
            .map_err(|_| eyre!("priced settlement request encoding failed"))?;
        if body.len() > R::ROUTE.request_limit() {
            return Err(eyre!("priced settlement request exceeds its route limit"));
        }
        Ok(body)
    }

    fn send_private_swap_v1<R: PrivateSwapRequestV1>(
        &self,
        endpoint: &Url,
        body: Vec<u8>,
    ) -> Result<R::Response> {
        let url = join_torii_url(endpoint, R::ROUTE.path());
        let request = self
            .account_signed_request(HttpMethod::POST, url, body)?
            .header("Content-Type", APPLICATION_NORITO)
            .header("Accept", APPLICATION_NORITO)
            .max_response_bytes(PRICED_RESPONSE_MAX_BYTES_V1);
        let response = self.send_builder(request)?;
        if response.status() != StatusCode::OK {
            return Err(PrivateSwapHttpError {
                status: response.status().as_u16(),
                phase_rejected: priced_phase_rejected(&response),
            }
            .into());
        }
        if response.headers().get_all("Content-Type").iter().count() != 1
            || !Self::is_norito_content_type(Self::response_content_type(&response))
            || response.body().len() > PRICED_RESPONSE_MAX_BYTES_V1
        {
            return Err(eyre!("unexpected priced settlement response envelope"));
        }
        norito::decode_canonical(response.body())
            .map_err(|_| eyre!("invalid canonical priced settlement response"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::evidence_http_tests::{base_url, capture_requests, client_with_base_url};
    use crate::client::tests::assert_canonical_account_signed_request;
    use iroha_torii_shared::private_swap::PrivateSwapRouteV1;

    #[derive(norito::derive::NoritoSerialize, norito::NoritoSchema)]
    #[norito_schema(name = "iroha::client::private_settlement::priced::tests::Selector")]
    struct Selector(Vec<u8>);

    impl PrivateSwapRequestV1 for Selector {
        type Response = u64;
        const ROUTE: PrivateSwapRouteV1 = PrivateSwapRouteV1::Pool;
    }

    #[test]
    fn priced_post_signs_the_exact_canonical_body_and_limits_the_reply() {
        let client = client_with_base_url(base_url());
        let payload = Selector(vec![19; 32]);
        let response = Response::builder()
            .header("content-type", APPLICATION_NORITO)
            .body(norito::encode_canonical(&42_u64).unwrap())
            .unwrap();
        let (result, sent) = capture_requests(response, |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .private_swap_request_v1(&base_url().join("member/").unwrap(), &payload)
        });
        assert_eq!(result.unwrap(), 42);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].url.path(), "/member/v1/nexus/private-swaps/pool");
        assert_eq!(sent[0].body, norito::encode_canonical(&payload).unwrap());
        assert_eq!(sent[0].max_response_bytes, PRICED_RESPONSE_MAX_BYTES_V1);
        assert_canonical_account_signed_request(&client, &sent[0]);
    }

    #[test]
    fn priced_committee_signs_one_canonical_body_independently_for_every_member() {
        let client = client_with_base_url(base_url());
        let endpoints = (0..4)
            .map(|i| base_url().join(&format!("member{i}/")).unwrap())
            .collect::<Vec<_>>();
        let payload = Selector(vec![21; 32]);
        let expected = norito::encode_canonical(&payload).unwrap();
        let response = Response::builder()
            .header("content-type", APPLICATION_NORITO)
            .body(norito::encode_canonical(&42_u64).unwrap())
            .unwrap();
        let (result, sent) = capture_requests(response, |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .private_swap_committee_v1(&endpoints, &payload)
        });
        assert_eq!(result.unwrap(), vec![42; 4]);
        assert_eq!(sent.len(), 4);
        let mut targets = BTreeSet::new();
        let mut nonces = BTreeSet::new();
        for request in &sent {
            assert!(targets.insert(request.url.clone()));
            assert_eq!(request.body, expected);
            assert_eq!(request.max_response_bytes, PRICED_RESPONSE_MAX_BYTES_V1);
            assert_canonical_account_signed_request(&client, request);
            let nonce = request
                .headers
                .iter()
                .find(|(name, _)| name == HEADER_NONCE)
                .unwrap();
            assert!(nonces.insert(nonce.1.clone()));
        }
        assert_eq!(
            targets,
            endpoints
                .iter()
                .map(|endpoint| { join_torii_url(endpoint, PrivateSwapRouteV1::Pool.path()) })
                .collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn priced_committee_validates_all_destinations_and_refuses_partial_success() {
        use crate::client::evidence_http_tests::with_mock_http;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let count = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&count);
        let endpoints = (0..4)
            .map(|i| base_url().join(&format!("member{i}/")).unwrap())
            .collect::<Vec<_>>();
        with_mock_http(
            move |snapshot| {
                calls.fetch_add(1, Ordering::Relaxed);
                let i = (0_u64..4)
                    .find(|i| snapshot.url.path().starts_with(&format!("/member{i}/")))
                    .unwrap();
                Ok(Response::builder()
                    .status(if i == 1 { 429 } else { 200 })
                    .header("content-type", APPLICATION_NORITO)
                    .body(norito::encode_canonical(&i).unwrap())
                    .unwrap())
            },
            |transport| {
                let client = client_with_base_url(base_url()).with_test_http_transport(transport);
                let payload = Selector(vec![7; 32]);
                let mut duplicate = endpoints.clone();
                duplicate[3] = duplicate[1].clone();
                assert!(
                    client
                        .private_swap_committee_v1(&duplicate, &payload)
                        .is_err()
                );
                assert!(
                    client
                        .private_swap_committee_v1(&endpoints[..3], &payload)
                        .is_err()
                );
                assert!(
                    client
                        .private_swap_committee_v1(&endpoints, &Selector(vec![0; 257]))
                        .is_err()
                );
                assert_eq!(count.load(Ordering::Relaxed), 0);
                let err = client
                    .private_swap_committee_v1(&endpoints, &payload)
                    .unwrap_err();
                assert!(err.to_string().contains("member 1"));
                assert!(format!("{err:#}").contains("HTTP 429"));
                assert_eq!(
                    err.downcast_ref::<PrivateSwapHttpError>(),
                    Some(&PrivateSwapHttpError {
                        status: 429,
                        phase_rejected: false
                    })
                );
                assert_eq!(count.load(Ordering::Relaxed), 4);
            },
        );
    }

    #[test]
    fn priced_quorum_returns_three_accepted_members_without_waiting_for_the_fourth() {
        use crate::client::evidence_http_tests::with_mock_http;
        use std::sync::{Arc, Condvar, Mutex};

        let endpoints = (0..4)
            .map(|i| base_url().join(&format!("member{i}/")).unwrap())
            .collect::<Vec<_>>();
        // Member 2 answers only after the call has returned.
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let held = Arc::clone(&gate);
        with_mock_http(
            move |snapshot| {
                let i = (0_u64..4)
                    .find(|i| snapshot.url.path().starts_with(&format!("/member{i}/")))
                    .unwrap();
                if i == 2 {
                    let (open, signal) = &*held;
                    let mut open = open.lock().unwrap();
                    while !*open {
                        open = signal.wait(open).unwrap();
                    }
                }
                Ok(Response::builder()
                    .header("content-type", APPLICATION_NORITO)
                    .body(norito::encode_canonical(&i).unwrap())
                    .unwrap())
            },
            |transport| {
                let client = client_with_base_url(base_url()).with_test_http_transport(transport);
                let payload = Selector(vec![7; 32]);
                let rows = client
                    .private_swap_committee_quorum_v1(
                        &endpoints,
                        &payload,
                        PrivateSwapQuorumPatienceV1::ONCE,
                        |index, reply| (u64::try_from(index) == Ok(*reply)).then_some(()),
                    )
                    .unwrap();
                assert_eq!(rows.accepted, vec![(0, 0), (1, 1), (3, 3)]);
                assert_eq!(rows.asked_again, 0);
                let (open, signal) = &*gate;
                *open.lock().unwrap() = true;
                signal.notify_all();
            },
        );
    }

    #[test]
    fn priced_quorum_never_mixes_accepted_replies_over_different_bodies() {
        use crate::client::evidence_http_tests::with_mock_http;
        use std::sync::{Arc, Condvar, Mutex};

        // Members of `first` answer before the others are answered at all. The
        // reply is the body it certifies; `accept` cannot tell the bodies apart.
        let collect = |bodies: [u64; 4], first: &'static [usize]| {
            let endpoints = (0..4)
                .map(|i| base_url().join(&format!("member{i}/")).unwrap())
                .collect::<Vec<_>>();
            let counted = Arc::new((Mutex::new(0_usize), Condvar::new()));
            let gate = Arc::clone(&counted);
            with_mock_http(
                move |snapshot| {
                    let i = (0..4)
                        .find(|i| snapshot.url.path().starts_with(&format!("/member{i}/")))
                        .unwrap();
                    if !first.contains(&i) {
                        let (seen, signal) = &*gate;
                        let mut seen = seen.lock().unwrap();
                        while *seen < first.len() {
                            seen = signal.wait(seen).unwrap();
                        }
                    }
                    Ok(Response::builder()
                        .header("content-type", APPLICATION_NORITO)
                        .body(norito::encode_canonical(&bodies[i]).unwrap())
                        .unwrap())
                },
                |transport| {
                    client_with_base_url(base_url())
                        .with_test_http_transport(transport)
                        .private_swap_committee_quorum_v1(
                            &endpoints,
                            &Selector(vec![7; 32]),
                            PrivateSwapQuorumPatienceV1::ONCE,
                            |_, body| {
                                *counted.0.lock().unwrap() += 1;
                                counted.1.notify_all();
                                Some(*body)
                            },
                        )
                },
            )
        };
        // One member certifies another body and answers first. The other three
        // still form the quorum, at every roster position.
        assert_eq!(
            collect([9, 5, 5, 5], &[0]).unwrap().accepted,
            vec![(1, 5), (2, 5), (3, 5)]
        );
        assert_eq!(
            collect([5, 5, 5, 9], &[3]).unwrap().accepted,
            vec![(0, 5), (1, 5), (2, 5)]
        );
        // Two bodies with two members each can never form a certificate.
        let split = collect([9, 5, 9, 5], &[0, 2]).unwrap_err();
        assert!(
            format!("{split:#}").contains("certified different bodies"),
            "{split:#}"
        );
    }

    #[test]
    fn priced_quorum_tolerates_one_unavailable_member_and_fails_at_two() {
        use crate::client::evidence_http_tests::with_mock_http;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let endpoints = (0..4)
            .map(|i| base_url().join(&format!("member{i}/")).unwrap())
            .collect::<Vec<_>>();
        let count = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&count);
        with_mock_http(
            move |snapshot| {
                calls.fetch_add(1, Ordering::Relaxed);
                let i = (0_u64..4)
                    .find(|i| snapshot.url.path().starts_with(&format!("/member{i}/")))
                    .unwrap();
                Ok(Response::builder()
                    .status(if i == 1 { 429 } else { 200 })
                    .header("content-type", APPLICATION_NORITO)
                    .body(norito::encode_canonical(&i).unwrap())
                    .unwrap())
            },
            |transport| {
                let client = client_with_base_url(base_url()).with_test_http_transport(transport);
                let payload = Selector(vec![7; 32]);
                let mut duplicate = endpoints.clone();
                duplicate[3] = duplicate[1].clone();
                let once = PrivateSwapQuorumPatienceV1::ONCE;
                for invalid in [&duplicate[..], &endpoints[..3]] {
                    assert!(
                        client
                            .private_swap_committee_quorum_v1(invalid, &payload, once, |_, _| {
                                Some(())
                            })
                            .is_err()
                    );
                }
                assert_eq!(count.load(Ordering::Relaxed), 0);
                // One overloaded member leaves exactly the quorum.
                let rows = client
                    .private_swap_committee_quorum_v1(&endpoints, &payload, once, |_, _| Some(()))
                    .unwrap();
                assert_eq!(rows.accepted, vec![(0, 0), (2, 2), (3, 3)]);
                assert_eq!(rows.asked_again, 0);
                // A response the caller refuses counts as a second unavailable member.
                let err = client
                    .private_swap_committee_quorum_v1(&endpoints, &payload, once, |index, _| {
                        (index != 3).then_some(())
                    })
                    .unwrap_err();
                let text = format!("{err:#}");
                // The two members may answer in either order, and the error
                // names both with their own cause.
                assert!(text.contains("of 3 required members after "), "{text}");
                assert!(text.contains(" and 0 repeated requests ("), "{text}");
                assert!(text.contains("member 1: HTTP 429"), "{text}");
                assert!(text.contains("member 3: refused response"), "{text}");
                assert!(!text.contains("member 0"), "{text}");
                assert!(!text.contains("http://"), "{text}");
            },
        );
    }

    #[test]
    fn priced_retry_rechecks_its_dispatch_window_after_sleep() {
        use std::cell::Cell;

        let patience = PrivateSwapQuorumPatienceV1 {
            window: Duration::from_millis(20),
            await_committed_state: false,
        };
        let pause = PrivateSwapQuorumPatienceV1::FIRST_PAUSE;
        for (wake_ms, expected) in [(15, true), (20, false), (35, false)] {
            let elapsed = Cell::new(Duration::from_millis(5));
            let wake = Duration::from_millis(wake_ms);
            let retry = patience.pause_before_retry(
                pause,
                || elapsed.get(),
                |requested| {
                    assert_eq!(requested, pause);
                    elapsed.set(wake);
                },
            );
            assert_eq!(elapsed.get(), wake);
            assert_eq!(retry, expected, "wake at {wake_ms} ms");
        }
        for elapsed_ms in [10, 20, 35] {
            assert!(!patience.pause_before_retry(
                pause,
                || Duration::from_millis(elapsed_ms),
                |_| panic!("no time to retry"),
            ));
        }
    }

    #[test]
    fn priced_quorum_asks_only_the_refusing_member_again_within_its_window() {
        use crate::client::evidence_http_tests::with_mock_http;
        use std::sync::{Arc, Mutex};

        // Each case has its own endpoints, so a request still in flight when
        // one case returns is never counted in another. In every case members
        // 1 and 2 answer the case's refusal status twice each, then succeed.
        let cases: [u16; 6] = [429, 429, 429, 503, 503, 400];
        let endpoints = |case: usize| {
            (0..4)
                .map(|i| base_url().join(&format!("case{case}/member{i}/")).unwrap())
                .collect::<Vec<_>>()
        };
        let calls = Arc::new(Mutex::new([[0_u32; 4]; 6]));
        let seen = Arc::clone(&calls);
        with_mock_http(
            move |snapshot| {
                let path = snapshot.url.path();
                let (case, i) = (0..6)
                    .flat_map(|case| (0..4).map(move |i| (case, i)))
                    .find(|(case, i)| path.starts_with(&format!("/case{case}/member{i}/")))
                    .unwrap();
                let call = {
                    let mut seen = seen.lock().unwrap();
                    seen[case][i] += 1;
                    seen[case][i]
                };
                let refuse = matches!(i, 1 | 2) && call <= 2;
                Ok(Response::builder()
                    .status(if refuse { cases[case] } else { 200 })
                    .header("content-type", APPLICATION_NORITO)
                    .body(norito::encode_canonical(&(i as u64)).unwrap())
                    .unwrap())
            },
            |transport| {
                let client = client_with_base_url(base_url()).with_test_http_transport(transport);
                let payload = Selector(vec![7; 32]);
                let ask = |case: usize, patience| {
                    client.private_swap_committee_quorum_v1(
                        &endpoints(case),
                        &payload,
                        patience,
                        |_, _| Some(()),
                    )
                };
                let seen = |case: usize| calls.lock().unwrap()[case];
                let patient = |await_committed_state| PrivateSwapQuorumPatienceV1 {
                    window: Duration::from_secs(30),
                    await_committed_state,
                };
                // The call fails at the second refusal, so the other two
                // members may not have been reached yet. Nobody is asked twice.
                let failed_at_once =
                    |case: usize, status: &str, outcome: Result<PrivateSwapQuorumV1<u64>>| {
                        let error = outcome.unwrap_err();
                        // Callers still find the typed refusal under the summary.
                        assert!(error.downcast_ref::<PrivateSwapHttpError>().is_some());
                        let text = format!("{error:#}");
                        for member in [1, 2] {
                            assert!(
                                text.contains(&format!("member {member}: {status}")),
                                "{text}"
                            );
                        }
                        let seen = seen(case);
                        assert_eq!((seen[1], seen[2]), (1, 1), "{seen:?}");
                        assert!(seen[0] <= 1 && seen[3] <= 1, "{seen:?}");
                    };
                // The quorum is members 0 and 3 and the first of 1 and 2 to
                // answer on its third request. The other may still be waiting.
                let waited = |case: usize, outcome: Result<PrivateSwapQuorumV1<u64>>| {
                    let rows = outcome.unwrap();
                    assert_eq!(rows.accepted.len(), 3);
                    assert!((2..=4).contains(&rows.asked_again), "{rows:?}");
                    let seen = seen(case);
                    assert_eq!((seen[0], seen[3]), (1, 1), "{seen:?}");
                    assert!(seen[1] == 3 || seen[2] == 3, "{seen:?}");
                    assert!(seen[1] <= 3 && seen[2] <= 3, "{seen:?}");
                };

                // Overload: each refusing member is asked again until it answers.
                waited(0, ask(0, patient(false)));
                // Without patience two overloaded members fail the phase at once.
                failed_at_once(1, "HTTP 429", ask(1, PrivateSwapQuorumPatienceV1::ONCE));
                // A window shorter than the first pause asks nobody again.
                let brief = PrivateSwapQuorumPatienceV1 {
                    window: Duration::from_millis(1),
                    await_committed_state: true,
                };
                failed_at_once(2, "HTTP 429", ask(2, brief));
                // HTTP 503 is waited out only when the caller says the member
                // may not have committed the state yet.
                failed_at_once(3, "HTTP 503", ask(3, patient(false)));
                waited(4, ask(4, patient(true)));
                // A refusal of the operation itself is never asked again.
                failed_at_once(5, "HTTP 400", ask(5, patient(true)));
            },
        );
    }

    #[test]
    fn priced_refusal_requires_the_uniform_public_code_and_bad_request_status() {
        for (status, code, rejected) in [
            (400, "private_settlement_phase_rejected", true),
            (400, "private_swap_invalid_request", false),
            (400, "bad_request", false),
            (429, "private_settlement_phase_rejected", false),
            (503, "private_settlement_phase_rejected", false),
        ] {
            let envelope = iroha_torii_shared::ErrorEnvelope::new(code, "sensitive detail");
            for (media, bytes) in [
                (APPLICATION_JSON, norito::json::to_vec(&envelope).unwrap()),
                (APPLICATION_NORITO, norito::to_bytes(&envelope).unwrap()),
            ] {
                let response = Response::builder()
                    .status(status)
                    .header("content-type", media)
                    .body(bytes)
                    .unwrap();
                let (result, sent) = capture_requests(response, |transport| {
                    client_with_base_url(base_url())
                        .with_test_http_transport(transport)
                        .private_swap_request_v1(&base_url(), &Selector(vec![7; 32]))
                });
                let err = result.unwrap_err();
                assert_eq!(sent.len(), 1);
                assert!(!format!("{err:?}").contains("sensitive detail"));
                assert_eq!(
                    err.downcast_ref::<PrivateSwapHttpError>(),
                    Some(&PrivateSwapHttpError {
                        status,
                        phase_rejected: rejected
                    }),
                    "unexpected {media} classification"
                );
            }
        }
    }

    #[test]
    fn priced_refusal_needs_an_unambiguous_bounded_envelope() {
        let code = "private_settlement_phase_rejected";
        let envelope = iroha_torii_shared::ErrorEnvelope::new(code, "The request is invalid.");
        let bytes = norito::to_bytes(&envelope).unwrap();
        let reply = || {
            Response::builder()
                .status(400)
                .header("content-type", APPLICATION_NORITO)
        };
        assert!(priced_phase_rejected(&reply().body(bytes.clone()).unwrap()));
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            reply().body(trailing).unwrap(),
            reply().body(bytes[..bytes.len() - 1].to_vec()).unwrap(),
            reply().body(vec![0; 4097]).unwrap(),
            reply()
                .body(norito::json::to_vec(&envelope).unwrap())
                .unwrap(),
            reply()
                .header("content-type", APPLICATION_NORITO)
                .body(bytes.clone())
                .unwrap(),
            reply()
                .header("x-iroha-reject-code", "bad_request")
                .body(bytes.clone())
                .unwrap(),
            reply()
                .header("x-iroha-reject-code", code)
                .header("x-iroha-reject-code", code)
                .body(bytes.clone())
                .unwrap(),
            Response::builder()
                .status(400)
                .header("x-iroha-reject-code", code)
                .body(vec![])
                .unwrap(),
        ] {
            assert!(!priced_phase_rejected(&invalid));
        }
    }

    #[test]
    fn priced_transport_refuses_invalid_inputs_and_never_replays_a_refusal() {
        let valid = norito::encode_canonical(&42_u64).unwrap();
        for (code, kind, extra) in [
            (429, APPLICATION_NORITO, false),
            (200, APPLICATION_JSON, false),
            (200, APPLICATION_NORITO, true),
        ] {
            let mut bytes = valid.clone();
            if extra {
                bytes.push(0);
            }
            let response = Response::builder()
                .status(code)
                .header("content-type", kind)
                .body(bytes)
                .unwrap();
            let (result, sent) = capture_requests(response, |transport| {
                let client = client_with_base_url(base_url()).with_test_http_transport(transport);
                assert!(
                    client
                        .private_swap_request_v1(&base_url(), &Selector(vec![0; 257]))
                        .is_err()
                );
                assert!(
                    client
                        .private_swap_request_v1(&base_url().join("?q").unwrap(), &Selector(vec![]))
                        .is_err()
                );
                client.private_swap_request_v1(&base_url(), &Selector(vec![0; 32]))
            });
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<PrivateSwapHttpError>()
                    .map(|e| e.status),
                (code == 429).then_some(429)
            );
            assert_eq!(sent.len(), 1);
        }
    }
}
