//! Read-only catch-up from an authenticated historical frame. No signing or lane driver.

use std::io;

use iroha_allocation::AllocationBudget;
use iroha_sumeragi::{
    availability::AvailableBody,
    crypto::Crypto,
    message::{Qc, SyncEntry, SyncResponse, VoteKind, WireMessage},
    types::{Hash32, PublicKey},
};

use crate::sumeragi::driver::{
    payload_jobs::{DisseminationError, PayloadDissemination},
    serve::frame,
    traits::{Frame, Net, PendingSend, SendOutcome},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Request {
    Certificate,
    Sync,
    Payload(Hash32),
}

enum Delivery {
    Ready(Frame),
    Pending(Box<dyn PendingSend>, u64),
}

/// One peer and one immutable frame. Keep the original row cursor and queue ticket
/// until the transport admits that occurrence. Only admitted bytes consume rate credit.
pub(super) struct Response {
    peer: Option<PublicKey>,
    delivery: Option<Delivery>,
    stream: PayloadDissemination,
    // Metadata precedes the first row, including on transport retry.
    next_row: Option<usize>,
    rows: usize,
    refusal: Option<DisseminationError>,
}

impl Response {
    /// The read owner has already authenticated the commit certificate and restored
    /// the complete signed body under the historical committee. Bind the pair again
    /// before dispatch, including the exact hash requested for a payload.
    pub(super) fn new(request: Request, body: AvailableBody, qc: Qc) -> io::Result<Self> {
        let source = body.source();
        if qc.kind != VoteKind::Commit
            || qc.instance != source.instance()
            || qc.epoch != source.config().epoch.id
            || qc.height != source.height()
            || qc.block_hash != source.block_hash()
            || matches!(request, Request::Payload(hash) if hash != qc.block_hash)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "historical lane response differs from its certified source",
            ));
        }
        let stream = PayloadDissemination::new(source.clone(), body, None);
        let (message, rows) = match request {
            Request::Certificate => (WireMessage::Qc(qc), 0),
            Request::Sync => (
                WireMessage::SyncResponse(SyncResponse {
                    instance: qc.instance,
                    blocks: vec![SyncEntry {
                        manifest: stream.manifest(),
                        commit_qc: qc,
                    }],
                }),
                0,
            ),
            Request::Payload(_) => {
                let body = stream.body();
                let shape = body
                    .source()
                    .config()
                    .epoch
                    .da_layout
                    .shape(u64::from(body.header().payload_len))
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                (
                    WireMessage::PayloadManifest(stream.manifest()),
                    shape.chunk_count(),
                )
            }
        };
        let first =
            frame(&message).ok_or_else(|| io::Error::other("historical lane metadata encoding"))?;
        Ok(Self {
            peer: None,
            delivery: Some(Delivery::Ready(first)),
            stream,
            next_row: None,
            rows,
            refusal: None,
        })
    }

    /// At most one frame per poll. Return completion and this poll's admitted bytes.
    pub(super) fn poll(
        &mut self,
        net: &dyn Net,
        budget: &AllocationBudget,
        crypto: &dyn Crypto,
        peer: &PublicKey,
        authorized: impl Fn() -> bool,
    ) -> io::Result<(bool, u64)> {
        if !self.stream.body().admitted_to(budget)
            || self.peer.get_or_insert_with(|| peer.clone()) != peer
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "historical lane response changed pool or peer",
            ));
        }
        if self.delivery.is_none() {
            let index = self.next_row.expect("metadata admitted before rows");
            if index == self.rows {
                return Ok((true, 0));
            }
            let chunk = match self.stream.chunk(index, budget, crypto) {
                Ok(Some(chunk)) => chunk,
                Err(error) if error.is_local_refusal() => {
                    self.refusal = Some(error);
                    return Ok((false, 0));
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid historical lane signed row",
                    ));
                }
            };
            self.refusal = None;
            let row = frame(&WireMessage::PayloadChunk(chunk))
                .ok_or_else(|| io::Error::other("historical lane row encoding"))?;
            self.delivery = Some(Delivery::Ready(row));
        }
        // Deriving and checking a full codeword can span a State publication.
        // Rejoin the reader's authority immediately before every send or retry.
        if !authorized() {
            return Ok((false, 0));
        }
        let (outcome, bytes) = match self.delivery.take().expect("prepared delivery") {
            Delivery::Ready(frame) => (net.send(peer, &frame), frame.bytes.len() as u64),
            Delivery::Pending(ticket, bytes) => (ticket.retry(), bytes),
        };
        match outcome {
            SendOutcome::Admitted => {
                let next = self
                    .next_row
                    .map_or(0, |index| self.stream.next_row_index(index));
                self.next_row = Some(next);
                Ok((next == self.rows, bytes))
            }
            SendOutcome::Backpressured(ticket) => {
                self.delivery = Some(Delivery::Pending(ticket, bytes));
                Ok((false, 0))
            }
            SendOutcome::Closed => Err(io::ErrorKind::BrokenPipe.into()),
            SendOutcome::Rejected => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use iroha_sumeragi::availability::{AcquisitionError, PayloadAcquisition};

    use super::*;
    use crate::sumeragi::lanes::record::tests::{fixture, verify};

    // Every new transport post is refused. Only its own ticket can admit it.
    #[derive(Default)]
    struct Transport(Arc<Mutex<Vec<Frame>>>);

    struct Ticket(Arc<Mutex<Vec<Frame>>>, Frame);

    impl PendingSend for Ticket {
        fn retry(self: Box<Self>) -> SendOutcome {
            self.0.lock().unwrap().push(self.1);
            SendOutcome::Admitted
        }
    }

    impl Net for Transport {
        fn send(&self, _: &PublicKey, frame: &Frame) -> SendOutcome {
            SendOutcome::Backpressured(Box::new(Ticket(Arc::clone(&self.0), frame.clone())))
        }
    }

    #[test]
    fn publication_during_row_preparation_preserves_metadata_rows_and_original_tickets() {
        let (body, qc, source, budget, crypto) = fixture(1025);
        let peer = &source.config().committee.members()[1];
        let net = Transport::default();
        let mut reply = Response::new(Request::Payload(source.block_hash()), body, qc).unwrap();
        let prepared = |reply: &Response| {
            let Some(Delivery::Ready(frame)) = &reply.delivery else {
                panic!("the prepared frame must remain unsent");
            };
            Arc::clone(&frame.bytes)
        };
        let pending = |reply: &Response| {
            let Some(Delivery::Pending(ticket, bytes)) = &reply.delivery else {
                panic!("the original transport ticket must remain pending");
            };
            (std::ptr::from_ref(ticket.as_ref()).cast::<()>(), *bytes)
        };
        // The manifest and first row both cross a publication before posting,
        // then a second publication while their transport ticket is pending.
        for (sent, cursor) in [None, Some(0)].into_iter().enumerate() {
            let before = budget.reserved_bytes();
            let result = reply.poll(&net, &budget, &crypto, peer, || {
                if cursor.is_some() {
                    assert!(
                        budget.reserved_bytes() > before,
                        "row must be derived first"
                    );
                }
                false
            });
            assert_eq!(result.unwrap(), (false, 0));
            let original = prepared(&reply);
            assert_eq!(
                reply.poll(&net, &budget, &crypto, peer, || false).unwrap(),
                (false, 0)
            );
            assert!(Arc::ptr_eq(&original, &prepared(&reply)));
            assert_eq!(
                reply.poll(&net, &budget, &crypto, peer, || true).unwrap(),
                (false, 0)
            );
            let ticket = pending(&reply);
            assert_eq!(ticket.1, original.len() as u64);
            assert_eq!(
                reply.poll(&net, &budget, &crypto, peer, || false).unwrap(),
                (false, 0)
            );
            assert_eq!(pending(&reply), ticket);
            assert_eq!(reply.next_row, cursor);
            assert_eq!(net.0.lock().unwrap().len(), sent);
            assert_eq!(
                reply.poll(&net, &budget, &crypto, peer, || true).unwrap(),
                (false, ticket.1)
            );
            let frames = net.0.lock().unwrap();
            assert_eq!(frames.len(), sent + 1);
            assert!(Arc::ptr_eq(&frames[sent].bytes, &original));
            assert_eq!(reply.next_row, Some(sent));
        }
        drop(reply);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn historical_status_and_sync_preserve_the_original_commit_and_charge_once() {
        let (body, qc, source, budget, crypto) = fixture(1025);
        let peer = &source.config().committee.members()[1];
        for request in [Request::Certificate, Request::Sync] {
            let net = Transport::default();
            let mut reply = Response::new(request, body.clone(), qc.clone()).unwrap();
            assert_eq!(
                reply.poll(&net, &budget, &crypto, peer, || true).unwrap(),
                (false, 0)
            );
            let (done, charged) = reply.poll(&net, &budget, &crypto, peer, || true).unwrap();
            assert!(done);
            assert_eq!(
                reply.poll(&net, &budget, &crypto, peer, || true).unwrap(),
                (true, 0)
            );
            let frames = net.0.lock().unwrap();
            assert_eq!(frames.len(), 1);
            assert_eq!(charged, frames[0].bytes.len() as u64);
            let message = WireMessage::decode(&frames[0].bytes, usize::MAX).unwrap();
            match (request, message) {
                (Request::Certificate, WireMessage::Qc(certificate)) => {
                    verify(&source, &certificate, &crypto);
                    assert_eq!(certificate, qc);
                }
                (Request::Sync, WireMessage::SyncResponse(response)) => {
                    assert_eq!(response.instance, source.instance());
                    assert_eq!(response.blocks.len(), 1);
                    let entry = &response.blocks[0];
                    assert_eq!(entry.commit_qc, qc);
                    assert_eq!(&entry.manifest.header, body.header());
                    assert_eq!(&entry.manifest.availability, body.availability());
                }
                _ => panic!("historical request returned the wrong frame"),
            }
        }
    }

    #[test]
    fn historical_rows_reconstruct_after_original_pool_and_transport_refusals() {
        let (body, qc, source, budget, crypto) = fixture(1025);
        let peer = &source.config().committee.members()[1];
        let net = Transport::default();
        let mut reply =
            Response::new(Request::Payload(source.block_hash()), body.clone(), qc).unwrap();
        assert_eq!(
            reply.poll(&net, &budget, &crypto, peer, || true).unwrap(),
            (false, 0)
        );
        assert!(
            reply
                .poll(
                    &net,
                    &budget,
                    &crypto,
                    &source.config().committee.members()[2],
                    || true,
                )
                .is_err()
        );
        let foreign = AllocationBudget::new(budget.limit_bytes());
        assert!(reply.poll(&net, &foreign, &crypto, peer, || true).is_err());
        let (done, mut charged) = reply.poll(&net, &budget, &crypto, peer, || true).unwrap();
        assert!(!done);
        let held = budget
            .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
            .unwrap();
        assert_eq!(
            reply.poll(&net, &budget, &crypto, peer, || true).unwrap(),
            (false, 0)
        );
        assert!(
            reply
                .refusal
                .as_ref()
                .is_some_and(DisseminationError::is_local_refusal)
        );
        assert_eq!(net.0.lock().unwrap().len(), 1);
        drop(held);
        for i in 0..reply.rows {
            assert_eq!(
                reply.poll(&net, &budget, &crypto, peer, || true).unwrap(),
                (false, 0)
            );
            let (complete, bytes) = reply.poll(&net, &budget, &crypto, peer, || true).unwrap();
            assert_eq!(complete, i + 1 == reply.rows);
            charged += bytes;
        }
        assert!(reply.refusal.is_none());
        let frames = net.0.lock().unwrap();
        assert_eq!(frames.len(), 7);
        assert_eq!(
            charged,
            frames
                .iter()
                .map(|frame| frame.bytes.len() as u64)
                .sum::<u64>()
        );
        let mut messages = frames.iter().map(|frame| {
            let mut message = WireMessage::decode(&frame.bytes, usize::MAX).unwrap();
            message.admit_owned_bytes(&budget).unwrap();
            message
        });
        let Some(WireMessage::PayloadManifest(manifest)) = messages.next() else {
            panic!("historical rows must follow the original signed manifest")
        };
        assert_eq!(&manifest.availability, body.availability());
        let data_rows = usize::from(source.config().epoch.da_layout.data_shards);
        let mut acquisition = PayloadAcquisition::new(source, manifest);
        for (index, message) in messages.enumerate() {
            let WireMessage::PayloadChunk(chunk) = message else {
                panic!("expected an actual signed row")
            };
            // In this single stripe, all data rows precede the signed repair rows.
            assert_eq!(chunk.index as usize, index);
            if index == 0 {
                continue;
            }
            if index == data_rows {
                // A complete manifest cannot make up for one missing systematic row.
                let Err((retained, AcquisitionError::Incomplete)) =
                    acquisition.complete(&budget, &crypto)
                else {
                    panic!("expected incomplete custody before the first repair row")
                };
                acquisition = retained;
            }
            assert!(acquisition.push(chunk, &budget, &crypto).unwrap());
        }
        let recovered = acquisition
            .complete(&budget, &crypto)
            .unwrap_or_else(|_| panic!("missing row was not repaired"));
        assert_eq!(recovered, body);
        drop((recovered, reply, body));
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn historical_response_rejects_another_hash_incarnation_or_certificate_kind() {
        let (body, qc, _, _, _) = fixture(1025);
        assert!(Response::new(Request::Payload(Hash32::ZERO), body.clone(), qc.clone()).is_err());
        let mut stale = qc.clone();
        stale.epoch.context = Hash32::ZERO;
        for changed in [
            stale,
            Qc {
                instance: Hash32::ZERO,
                ..qc.clone()
            },
            Qc {
                height: 2,
                ..qc.clone()
            },
            Qc {
                block_hash: Hash32::ZERO,
                ..qc.clone()
            },
            Qc {
                kind: VoteKind::Prepare,
                ..qc
            },
        ] {
            assert!(Response::new(Request::Certificate, body.clone(), changed).is_err());
        }
    }
}
