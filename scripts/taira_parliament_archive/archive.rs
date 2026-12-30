//! Read only the two hash-pinned original proof intervals. The historical
//! result wrapper carries a retired item 9. It must not enter live dispatch.

use super::{HistoricalTerminal, hash, read_file};
use iroha_data_model::governance::anonymous_ballot::{
    LifecycleAppliedV1, SubmitAnonymousParliamentTransitionV1,
};
use iroha_data_model::{
    governance::GovernanceAnchorV1,
    governance::anonymous_ballot::{
        BallotClosureRecordV1, CastingClockEstablishedV1, CastingOpenedV1,
        GovernanceBlockStartEventV1 as Event, GovernanceBlockStartOutputV1,
        GovernanceLifecycleItemV1, GovernanceOutputAnchorV1 as Anchor, LifecycleBoardDigestV1,
        SealedCredentialListPublishedV1,
    },
    sumeragi_finality::SumeragiFinalityProof,
};
use norito::codec::{decode_adaptive, encode_adaptive};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

const WINDOWS: [(u64, u64, &str); 2] = [
    (
        17891,
        18071,
        "a99131c80bca3ab2222a0dd95e900742d86bf81fdb69084c7c58a10cafadad74",
    ),
    (
        21447,
        21669,
        "5515b180d423951db51dc50cb560f0bab52c81285ac94e4ae43c083ecebb2fc7",
    ),
];
const MAX_BYTES: usize = 1 << 20;
pub struct Registration {
    pub height: u64,
    pub index: u64,
    pub instruction: u32,
    pub entry: Vec<u8>,
    pub member: Vec<u8>,
    pub wire: Vec<u8>,
}
pub enum Request {
    Propose,
    Create,
    Transition(SubmitAnonymousParliamentTransitionV1),
}

#[derive(Default)]
pub struct Window {
    pub pulse: Option<iroha_data_model::consensus::FinalizedGlobalThresholdBeaconPulseV1>,
    pub requests: Vec<(u64, Vec<u8>, Request)>,
    pub passes: Vec<(GovernanceAnchorV1, LifecycleAppliedV1)>,
    pub proposal: Vec<u8>,
    pub registrations: Vec<Registration>,
    pub ballots: Vec<(u64, u32, Vec<u8>)>,
    pub timestamps: BTreeMap<u64, u64>,
    pub updates: Vec<(GovernanceLifecycleItemV1, LifecycleBoardDigestV1)>,
    pub publication: Option<SealedCredentialListPublishedV1>,
    pub closure: Option<BallotClosureRecordV1>,
    pub opened: Option<(GovernanceAnchorV1, CastingOpenedV1)>,
    pub clock: Option<(u64, u64, CastingClockEstablishedV1)>,
    pub certified: Option<(
        GovernanceAnchorV1,
        iroha_data_model::governance::anonymous_ballot::LifecycleAppliedV1,
    )>,
    pub terminal: Option<HistoricalTerminal>,
    pub lifecycle: Vec<u8>,
    prior: Vec<u8>,
    schedule: Vec<u8>,
    scheduling_transaction: Vec<u8>,
}

// This compact field cursor is restricted to the exact, pre-authenticated
// archive. Never use it to select a decoder for an incoming network message.
pub(super) fn fields(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut result = Vec::new();
    while !bytes.is_empty() {
        let mut size: usize = 0;
        for shift in [0, 7, 14] {
            let b = bytes[0];
            bytes = &bytes[1..];
            size |= usize::from(b & 127) << shift;
            if b < 128 {
                assert!(shift == 0 || b != 0);
                let (field, tail) = bytes.split_at(size);
                result.push(field);
                bytes = tail;
                break;
            }
            assert!(shift < 14);
        }
    }
    result
}
pub(super) fn one(raw: &[u8]) -> &[u8] {
    let [value] = fields(raw).try_into().unwrap();
    value
}
pub(super) fn number(raw: &[u8]) -> u64 {
    u64::from_le_bytes(raw.try_into().unwrap())
}
pub(super) fn vector(raw: &[u8]) -> Vec<&[u8]> {
    let items = fields(&raw[8..]);
    assert_eq!(number(&raw[..8]), items.len() as u64);
    items
}
pub(super) fn tag(raw: &[u8]) -> u32 {
    u32::from_le_bytes(raw[..4].try_into().unwrap())
}
pub(super) fn payload(raw: &[u8]) -> &[u8] {
    assert!(raw.len() >= 40 && raw[..6] == *b"NRT0\0\0" && raw[22] == 0 && raw[39] == 2);
    assert_eq!(number(&raw[23..31]), (raw.len() - 40) as u64);
    &raw[40..]
}
pub(super) fn frame(raw: &[u8]) -> &[u8] {
    assert_eq!(number(&raw[..8]), (raw.len() - 8) as u64);
    payload(&raw[8..])
}

impl Window {
    fn input(&mut self, h: u64, start: u64, index: usize, tx: &[u8], accepted: bool) {
        if tag(tx) == 4 {
            assert!(accepted);
            let envelope = one(one(&tx[4..]));
            assert_eq!(number(&envelope[..8]), (envelope.len() - 8) as u64);
            self.ballots
                .push((h, index.try_into().unwrap(), envelope[8..].to_vec()));
            return;
        }
        assert_eq!(tag(tx), 0);
        let body = fields(fields(one(&tx[4..]))[1]);
        assert_eq!(body.len(), 9);
        assert_eq!(tag(body[3]), 0);
        for (i, input) in vector(one(&body[3][4..])).into_iter().enumerate() {
            let [name, raw] = fields(input).try_into().unwrap();
            match one(name) {
                b"iroha.chain.keepalive.v1" => {}
                b"iroha.runtime.taira_keyed_state.schedule.v1" => {
                    assert!(accepted && h == 17188 && self.schedule.is_empty());
                    assert_eq!(vector(one(&body[3][4..])).len(), 1);
                    self.schedule = one(frame(raw)).to_vec();
                    self.scheduling_transaction = tx.to_vec();
                }
                b"iroha.instruction.v1::governance::ProposeSccpRouteGovernance" => {
                    assert!(accepted && h == start && self.prior.is_empty());
                    self.requests.push((h, tx.to_vec(), Request::Propose));
                    self.prior = frame(raw).to_vec();
                }
                b"iroha.governance.parliament.anonymous.attempt.create.v1" => {
                    let [proposal, sequence] = fields(frame(raw)).try_into().unwrap();
                    assert!(accepted && h == start + 1 && self.proposal.is_empty());
                    assert!(
                        sequence == [0; 4]
                            && tag(proposal) == 2
                            && one(one(&proposal[4..])) == self.prior
                    );
                    self.proposal = proposal.to_vec();
                    self.requests.push((h, tx.to_vec(), Request::Create));
                }
                b"iroha.governance.parliament.credential.register.v1" => {
                    assert!(accepted);
                    self.registrations.push(Registration {
                        height: h,
                        index: index as u64,
                        instruction: i.try_into().unwrap(),
                        entry: tx.to_vec(),
                        member: body[1].to_vec(),
                        wire: frame(raw).to_vec(),
                    });
                }
                b"iroha.governance.parliament.anonymous.transition.submit.v1" => {
                    let parts = fields(frame(raw));
                    assert!(parts.len() == 2 && matches!(tag(parts[1]), 2 | 4 | 7));
                    if accepted {
                        let input: SubmitAnonymousParliamentTransitionV1 =
                            decode_adaptive(frame(raw)).unwrap();
                        assert!(encode_adaptive(&input) == frame(raw));
                        input.validate_static().expect("static transition");
                        self.requests
                            .push((h, tx.to_vec(), Request::Transition(input)));
                    }
                }
                _ => panic!("unexpected historical instruction"),
            }
        }
    }

    fn event(&mut self, h: u64, end: u64, index: usize, raw: &[u8]) {
        if h == end && index == 2 {
            let terminal: HistoricalTerminal =
                decode_adaptive(raw).expect("original terminal item");
            assert!(encode_adaptive(&terminal) == raw);
            assert!(self.terminal.replace(terminal).is_none());
            self.lifecycle = raw.to_vec();
            return;
        }
        let out: GovernanceBlockStartOutputV1 = decode_adaptive(raw).expect("typed pass output");
        assert!(encode_adaptive(&out) == raw);
        if let Anchor::Pass(at) = out.anchor {
            assert_eq!(at.height, h);
            assert_eq!(at.timestamp_ms, self.timestamps[&h]);
        }
        match (out.anchor, out.event) {
            (Anchor::Pass(at), Event::LifecycleApplied(item)) => {
                self.passes.push((at, item.clone()));
                if h == end {
                    assert!(index == 0 && at.position == 0 && item.board.is_some());
                    assert!(self.certified.replace((at, item.clone())).is_none());
                }
                if let Some(board) = item.board {
                    self.updates.push((item.item, board));
                }
            }
            (Anchor::Pass(_), Event::SealedCredentialListPublished(seal)) => {
                assert!(self.publication.replace(seal).is_none())
            }
            (Anchor::Pass(at), Event::CastingOpened(opened)) => {
                assert!(self.opened.replace((at, opened)).is_none())
            }
            (
                Anchor::CastingClockPrelude {
                    height,
                    timestamp_ms,
                },
                Event::CastingClockEstablished(clock),
            ) => {
                assert!(height == h && timestamp_ms == self.timestamps[&h]);
                assert!(self.clock.replace((height, timestamp_ms, clock)).is_none());
            }
            (Anchor::Pass(at), Event::BallotClosed(closure)) => {
                assert!(index == 1 && h == end && at.position == 0 && closure.closure_anchor == at);
                assert!(self.closure.replace(closure).is_none());
            }
            (Anchor::Pass(_), Event::NativeSlotAdvanced(_)) => {}
            _ => panic!("unexpected event scope"),
        }
    }
    fn block(&mut self, h: u64, start: u64, end: u64, raw: &[u8]) {
        let [header, wire, _] = fields(payload(raw)).try_into().unwrap();
        assert_eq!(number(fields(header)[0]), h);
        assert!(wire[8] == 1 && number(&wire[..8]) as usize == wire.len() - 8);
        let [_, body, result, _] = fields(payload(&wire[9..])).try_into().unwrap();
        let body = fields(body);
        assert!(body[0] == header && result[0] == 1);
        self.timestamps.insert(h, number(fields(header)[7]));
        let txs = vector(body[1]);
        let mut accepted = vec![None; txs.len()];
        let mut events = 0;
        for item in vector(fields(one(&result[1..]))[0]) {
            let content = one(&item[4..]);
            if tag(item) == 6 {
                assert!(accepted.iter().all(Option::is_none));
                self.event(h, end, events, content);
                events += 1;
            } else {
                assert_eq!(tag(item), 3);
                let [record, _] = fields(content).try_into().unwrap();
                let [pos, result, _] = fields(record).try_into().unwrap();
                let i = u32::from_le_bytes(pos.try_into().unwrap()) as usize;
                let status = fields(result)[0];
                let ok = status == [0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
                assert!(ok || status[0] == 1);
                assert!(accepted[i].replace(ok).is_none());
            }
        }
        if h == end {
            assert_eq!(events, 3)
        }
        for (i, tx) in txs.into_iter().enumerate() {
            self.input(h, start, i, tx, accepted[i].expect("missing input result"));
        }
    }
}

pub fn schedule(path: &Path, selection: &[u8]) -> Vec<u8> {
    let bytes = read_file(&path.join("17188.norito"), MAX_BYTES);
    assert_eq!(
        hash(&bytes),
        "f6d1148374f0aee3f06aeaac7e1728e815cc075e9dd878335a16a10d3b8db4bc"
    );
    let mut w = Window::default();
    w.block(17188, 17188, 17201, &bytes);
    let proof: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap();
    assert!(proof.height() == 17188 && norito::encode_canonical(&proof).unwrap() == bytes);
    proof
        .decode_checked(iroha_data_model::block::consensus::SumeragiRootScope::Global.into())
        .expect("original schedule decision");
    let cert: super::TairaKeyedStateCertificateV1 = decode_adaptive(&w.schedule).unwrap();
    assert!(
        proof
            .committee
            .iter()
            .map(|member| &member.public_key)
            .eq(cert.plan.committee.iter())
    );
    super::rules::scope(
        &cert,
        &w.scheduling_transaction,
        w.timestamps[&17188],
        selection,
    );
    w.schedule
}

pub fn windows(path: &Path) -> BTreeMap<u64, Window> {
    let mut result = BTreeMap::new();
    for (start, end, pin) in WINDOWS {
        let mut digest = Sha256::new();
        let mut images = Vec::new();
        for h in start..=end {
            let raw = read_file(&path.join(format!("{h}.norito")), MAX_BYTES);
            digest.update(Sha256::digest(&raw));
            images.push(raw);
        }
        assert_eq!(hex::encode(digest.finalize()), pin);
        let mut window = Window::default();
        let mut prior = None;
        for (h, raw) in (start..=end).zip(images) {
            let proof: SumeragiFinalityProof = norito::decode_canonical_with_limits(
                &raw,
                norito::canonical_decode_limits(raw.len()),
            )
            .unwrap();
            assert!(proof.height() == h && norito::encode_canonical(&proof).unwrap() == raw);
            if let Some(parent) = prior {
                assert!(proof.block_header.prev_block_hash() == Some(parent));
            }
            prior = Some(proof.block_header.hash());
            window.block(h, start, end, &raw);
            if window.passes.iter().any(|(at, event)| {
                at.height == h
                    && matches!(event.item, GovernanceLifecycleItemV1::DrawGeneration { .. })
            }) {
                // The item was drawn in the exact slot on these two histories. The
                // QC binds the pulse to the block. Independent DKG transcript
                // validation would additionally require the retained key session.
                use iroha_data_model::{
                    block::{consensus::SumeragiRootScope, decode_framed_signed_block},
                    sumeragi_finality::{CertifiedResultV1, validate_beacon_pulse_shape},
                };
                proof
                    .decode_checked(SumeragiRootScope::Global.into())
                    .expect("slot decision");
                let block = decode_framed_signed_block(&proof.block_wire).unwrap();
                let cert = block.commit_certificate().unwrap();
                let result = CertifiedResultV1::decode(
                    cert.result_preimage(),
                    SumeragiRootScope::Global.into(),
                )
                .unwrap();
                let pulse = result.commitment().beacon.unwrap();
                assert_eq!(pulse.height, h);
                validate_beacon_pulse_shape(&pulse).unwrap();
                // Reconstruct the pulse's external context from the independently
                // certified consensus header and the linked parent block.
                let header: iroha_sumeragi::message::BlockHeader =
                    norito::decode_canonical_with_limits(
                        cert.consensus_header(),
                        norito::canonical_decode_limits(cert.consensus_header().len()),
                    )
                    .unwrap();
                assert!(
                    proof.block_header.prev_block_hash()
                        == Some(pulse.finalized_chain_anchor.block_hash)
                );
                assert_eq!(pulse.finalized_chain_anchor.height.checked_add(1), Some(h));
                assert!(header.height == h && header.instance.0 == pulse.context.instance);
                assert!(
                    header.epoch.epoch == pulse.context.epoch
                        && header.epoch.context.0 == pulse.context.epoch_context_id
                );
                assert!(
                    header.parent_hash.0 == pulse.context.parent_consensus_hash
                        && header.parent_result.0 == pulse.context.parent_result
                );
                assert!(window.pulse.replace(pulse).is_none());
            }
        }
        assert!(
            window.registrations.len() == 5
                && window.ballots.len() == 5
                && window.updates.len() == 4
        );
        result.insert(end, window);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::catch_unwind;

    #[test]
    fn reject_noncanonical_compact_fields() {
        for raw in [&[0x80, 0x00][..], &[1], &[0x80, 0x80, 0x80], &[0x81, 0, 1]] {
            assert!(catch_unwind(|| fields(raw)).is_err());
        }
        assert_eq!(one(&[1, 9]), [9]);
    }

    #[test]
    fn reject_truncated_or_mismatched_vectors() {
        assert!(catch_unwind(|| vector(&[0; 7])).is_err());
        assert!(
            catch_unwind(|| {
                vector(&1_u64.to_le_bytes());
            })
            .is_err()
        );
        assert!(vector(&0_u64.to_le_bytes()).is_empty());
    }

    #[test]
    fn unrecognized_lifecycle_items_are_never_enactments() {
        for index in [0_u32, 1, 7, 8, 10, u32::MAX] {
            assert!(decode_adaptive::<super::super::TerminalItem>(&index.to_le_bytes()).is_err());
        }
        let encoded = encode_adaptive(&super::super::TerminalItem::Enact);
        assert_eq!(encoded, 9_u32.to_le_bytes());
    }
}
