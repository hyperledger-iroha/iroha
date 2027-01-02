//! Only verified local decisions advance this window. A peer may return its own
//! share or request a previously published one. Neither path invokes signing.
use super::super::{MAX_BATCH, valid_range};
use super::*;
use iroha_data_model::{
    isi::SetKeyValueBox,
    transaction::{Executable, TransactionEntrypoint},
};
use std::collections::{BTreeMap, BTreeSet};

const PACKET_LIMIT: usize = super::super::MAX_PACKET_BYTES;

#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::xmss::MessageV1")]
pub(crate) enum Message {
    Request(NetworkId, u64),
    Share(AttestationV1),
}

impl Message {
    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        let bytes = norito::encode_canonical(self).map_err(|_| invalid())?;
        if !(1..=PACKET_LIMIT).contains(&bytes.len()) {
            return Err(invalid());
        }
        Ok(bytes)
    }
    pub(crate) fn decode(bytes: &[u8]) -> io::Result<Self> {
        if !(1..=PACKET_LIMIT).contains(&bytes.len()) {
            return Err(invalid());
        }
        norito::decode_canonical_for_admission(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|_| invalid())
    }
}

fn name(network: NetworkId, height: u64) -> io::Result<String> {
    if !valid_range(height, height) {
        return Err(invalid());
    }
    Ok(format!(
        "{}-{height}.share",
        hex::encode(network.as_bytes())
    ))
}

// A scheduling hint only. It cannot grant authority to a cursor or a signer.
// Native replay still starts from signed genesis and validates every decision.
const PROGRESS: &str = "published-prefix.norito";
const MAX_PROGRESS: usize = 1024 * 1024;

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::xmss::ProgressV1")]
struct Progress {
    network: NetworkId,
    public: [u8; 40],
    first: u64,
    last: u64,
    proof: iroha_crypto::Hash,
    deadlines: Vec<u64>,
}

impl Progress {
    fn resume(
        root: &Path,
        network: NetworkId,
        signer: &ValidatorV1,
    ) -> io::Result<(u64, BTreeSet<u64>)> {
        let Some(bytes) = signer.directory.read_optional(PROGRESS, MAX_PROGRESS)? else {
            return Ok((2, BTreeSet::new()));
        };
        let saved: Self = norito::decode_canonical_for_admission(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|_| invalid())?;
        if saved.network != network
            || signer.state.network != Some(network)
            || saved.public != signer.credential()
            || !valid_range(saved.first, saved.last)
            || saved.last > signer.state.last
            || (saved.last == signer.state.last && signer.state.signature.is_empty())
            || saved.deadlines.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(invalid());
        }
        let proof = super::super::read_proof(root, network, saved.first, saved.last)?;
        if iroha_crypto::Hash::new(&proof) != saved.proof {
            return Err(invalid());
        }
        Ok((saved.last + 1, saved.deadlines.into_iter().collect()))
    }
}

pub(crate) struct Collector {
    pub(crate) network: NetworkId,
    pub(crate) seat: usize,
    roster: GenesisXmssRosterV1,
    chain: String,
    signer: ValidatorV1,
    archive: PrivateDirectory,
    batch: Batch,
    first: u64,
    next: u64,
    received: BTreeMap<(u64, usize), AttestationV1>,
    deadlines: BTreeSet<u64>,
    // A closing poll needs a prefix proof without resetting the epoch window.
    publish: bool,
    end: bool,
    keys: Vec<[u8; 40]>,
}

impl Collector {
    pub(crate) fn new(
        root: &Path,
        roster: GenesisXmssRosterV1,
        epoch: &iroha_data_model::sumeragi::epoch::ValidatorEpochContextV1,
        chain: String,
        signer: ValidatorV1,
    ) -> io::Result<Self> {
        let seat = epoch
            .committee
            .iter()
            .position(|m| m.validator.public_key() == &signer.state.validator)
            .ok_or_else(invalid)?;
        let keys = roster.for_epoch(epoch).ok_or_else(invalid)?.to_vec();
        let network = roster.network_id();
        if keys.get(seat) != Some(&signer.credential())
            || signer.state.network.is_some_and(|n| n != network)
        {
            return Err(invalid());
        }
        let archive = PrivateDirectory::open_or_create(root.join(super::super::SHARES))?;
        // A reserved leaf can be completed only through authenticated replay,
        // and only if no publication escaped from that incomplete operation.
        if signer.state.last > 0
            && signer.state.signature.is_empty()
            && archive
                .read_optional(name(network, signer.state.last)?, PACKET_LIMIT)?
                .is_some()
        {
            return Err(invalid());
        }
        // A rolled-back record beside a newer durable share must never sign.
        if valid_range(signer.state.last.max(1) + 1, signer.state.last.max(1) + 1)
            && archive
                .read_optional(name(network, signer.state.last.max(1) + 1)?, PACKET_LIMIT)?
                .is_some()
        {
            return Err(invalid());
        }
        let (first, deadlines) = Progress::resume(root, network, &signer)?;
        Ok(Self {
            network,
            seat,
            roster,
            chain,
            signer,
            archive,
            batch: Batch::new(&keys).ok_or_else(invalid)?,
            keys,
            first,
            next: first,
            received: BTreeMap::new(),
            deadlines,
            publish: false,
            end: false,
        })
    }

    pub(crate) fn pending_proof(&self) -> bool {
        self.publish
    }

    pub(crate) fn wanted(&self) -> Option<u64> {
        (!self.publish && valid_range(self.first, self.next)).then_some(self.next)
    }

    pub(crate) fn published(
        &self,
        network: NetworkId,
        height: u64,
    ) -> io::Result<Option<AttestationV1>> {
        if network != self.network || height > self.signer.state.last {
            return Ok(None);
        }
        let Some(bytes) = self
            .archive
            .read_optional(name(network, height)?, PACKET_LIMIT)?
        else {
            return Ok(None);
        };
        match Message::decode(&bytes)? {
            Message::Share(share)
                if share.network == network
                    && share.height == height
                    && usize::from(share.seat) == self.seat
                    && share.signature.len() == SIG_SIZE =>
            {
                Ok(Some(share))
            }
            _ => Err(invalid()),
        }
    }

    // Durable signature first, then cache it before any wire send. A restart can
    // project the final completed signer record even if publication was interrupted.
    pub(crate) fn advance(
        &mut self,
        tip: &VerifiedSumeragiBlock,
        owner: Option<&crate::kura::Kura>,
    ) -> io::Result<AttestationV1> {
        let h = tip.height();
        if self.wanted() != Some(h) {
            return Err(invalid());
        }
        let one = prepare(&self.roster, &self.chain, std::slice::from_ref(tip))?;
        let (vote, mask) = commit(tip, self.keys.len())?;
        let local = if let Some(share) = self.published(self.network, h)? {
            share
        } else {
            let share = self.signer.attest(&self.roster, &self.chain, tip)?;
            let wire = Message::Share(share.clone()).encode()?;
            append_archive(owner, &self.archive, &name(self.network, h)?, &wire)?;
            share
        };
        if !one.verify_share(self.seat, h, &decode_signature(&local.signature)?) {
            return Err(invalid());
        }
        let now = u64::try_from(tip.header().creation_time().as_millis()).map_err(|_| invalid())?;
        let due = self.deadlines.first().is_some_and(|time| *time <= now);
        while self.deadlines.first().is_some_and(|time| *time <= now) {
            self.deadlines.pop_first();
        }
        collect_deadlines(tip, now, &mut self.deadlines)?;
        self.batch.push(&vote, mask).ok_or_else(invalid)?;
        self.next += 1;
        self.end = self.next - self.first == MAX_BATCH as u64
            || h == tip.commitment().schedule.current.authorization.last_height
            || tip.commitment().schedule.boundary.is_some();
        // The first successor is the release readiness proof, without
        // changing the prefix used by later opening and closing proofs.
        self.publish = h == 2 || due || self.end;
        if mask & (1u32 << self.seat) != 0 {
            self.received.insert((h, self.seat), local.clone());
        }
        Ok(local)
    }

    pub(crate) fn accept(&mut self, peer: usize, share: AttestationV1) -> bool {
        let h = share.height;
        if share.network != self.network
            || peer == self.seat
            || usize::from(share.seat) != peer
            || !(self.first..self.next).contains(&h)
            || self.received.contains_key(&(h, peer))
            || !self
                .batch
                .attestations()
                .any(|(s, i, _)| s == peer && u64::from(i) == 2 * h - 1)
        {
            return false;
        }
        let Ok(sig) = decode_signature(&share.signature) else {
            return false;
        };
        if !self.batch.verify_share(peer, h, &sig) {
            return false;
        }
        self.received.insert((h, peer), share);
        true
    }

    pub(crate) fn missing(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.batch.attestations().filter_map(|(seat, index, _)| {
            let h = (u64::from(index) + 1) / 2;
            (!self.received.contains_key(&(h, seat))).then_some((seat, h))
        })
    }

    pub(crate) fn flush(
        &mut self,
        root: &Path,
        owner: Option<&crate::kura::Kura>,
    ) -> io::Result<bool> {
        if !self.publish {
            return Ok(false);
        }
        let last = self.next - 1;
        // Existing proofs are usable only after replaying the entire statement.
        let cached = super::super::read_proof(root, self.network, self.first, last)
            .is_ok_and(|proof| self.batch.verify(&proof));
        if !cached {
            if self.missing().next().is_some() {
                return Ok(false);
            }
            let signed: Vec<_> = self.received.values().cloned().collect();
            publish_verified(
                root,
                self.network,
                self.first,
                last,
                &self.batch,
                &signed,
                owner,
            )?;
        }
        if self.end {
            let proof = super::super::read_proof(root, self.network, self.first, last)?;
            let saved = Progress {
                network: self.network,
                public: self.signer.credential(),
                first: self.first,
                last,
                proof: iroha_crypto::Hash::new(&proof),
                deadlines: self.deadlines.iter().copied().collect(),
            };
            let bytes = norito::encode_canonical(&saved).map_err(|_| invalid())?;
            if bytes.len() > MAX_PROGRESS {
                return Err(invalid());
            }
            self.signer
                .directory
                .require_same_lock(LOCK, &self.signer.owner)?;
            self.signer
                .directory
                .write_atomic(PROGRESS, &bytes, PublishMode::Replace)?;
            self.signer.directory.sync()?;
            self.first = self.next;
            self.batch = Batch::new(&self.keys).ok_or_else(invalid)?;
            self.received.clear();
        }
        self.publish = false;
        self.end = false;
        Ok(true)
    }
}

// Follow the same successful, self-signed registration inputs as the browser.
// Ignore rejected writes. A close is the first certified time >= its deadline.
fn collect_deadlines(
    tip: &VerifiedSumeragiBlock,
    now: u64,
    deadlines: &mut BTreeSet<u64>,
) -> io::Result<()> {
    let block = tip.block();
    for (index, input) in block.network_entrypoints().enumerate() {
        let tx = match input {
            TransactionEntrypoint::External(tx) => tx,
            TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
            _ => continue,
        };
        let Executable::Instructions(body) = tx.instructions() else {
            continue;
        };
        if body.len() != 1 {
            continue;
        }
        let Some(SetKeyValueBox::Account(kv)) = body
            .iter()
            .next()
            .and_then(|i| i.as_any().downcast_ref::<SetKeyValueBox>())
        else {
            continue;
        };
        if kv.key().as_ref() != "app_poll_register_v1" || kv.object() != tx.authority() {
            continue;
        }
        let (_, output) = block
            .network_execution_output_at(u32::try_from(index).map_err(|_| invalid())?)
            .ok_or_else(invalid)?;
        if !output.result().is_ok() {
            continue;
        }
        let raw = kv
            .value()
            .try_into_any_norito::<String>()
            .map_err(|_| invalid())?;
        let mut entry = [0; 208];
        hex::decode_to_slice(raw, &mut entry).map_err(|_| invalid())?;
        let opens = u64::from_be_bytes(entry[64..72].try_into().map_err(|_| invalid())?);
        if opens > now {
            deadlines.insert(opens);
        }
        let closes = u64::from_be_bytes(entry[72..80].try_into().map_err(|_| invalid())?);
        if closes > now {
            deadlines.insert(closes);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::{
        authenticated_genesis, test_fixtures::NativeFinalityFixture,
    };

    #[test]
    fn exchange_is_seat_bound_and_recovers_lost_shares_after_restart() {
        const CHAIN: &str = "threshold-xmss-recovery";
        let directory = tempfile::tempdir().unwrap();
        let fixture = NativeFinalityFixture::start_mldsa_npos(CHAIN);
        let (founders, _) = authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts();
        let paths: Vec<_> = (0..4)
            .map(|i| directory.path().join(format!("issuer-{i}")))
            .collect();
        let stores: Vec<_> = (0..4)
            .map(|i| directory.path().join(format!("blocks-{i}")))
            .collect();
        let keys: Vec<_> = founders
            .committee
            .iter()
            .enumerate()
            .map(|(i, m)| {
                PrivateDirectory::open_or_create(&stores[i]).unwrap();
                ValidatorV1::enroll(&paths[i], m.validator.public_key(), 4).unwrap()
            })
            .collect();
        let mut chain = NativeFinalityFixture::start_pq_xmss_at(CHAIN, 1, &keys);
        let genesis = authenticated_genesis(chain.genesis()).unwrap();
        let roster = genesis.xmss_roster().unwrap().clone();
        let (epoch, _) = genesis.into_parts();
        let open = |i: usize| {
            let pk = epoch.committee[i].validator.public_key();
            let key = ValidatorV1::open_checked(&paths[i], pk, Some(&keys[i])).unwrap();
            Collector::new(&stores[i], roster.clone(), &epoch, CHAIN.to_owned(), key).unwrap()
        };
        let mut verifier = chain.verifier();
        let proof = chain.certify(chain.block_with_submitted_work(chain.next_header()));
        let tip = verifier.verify(&proof).unwrap();
        let mut active = open(0);
        active.deadlines.insert(2);
        let local = active.advance(&tip, None).unwrap();
        assert!(active.wanted().is_none());
        assert!(!active.flush(&stores[0], None).unwrap());
        assert!(!active.accept(0, local));
        let required: Vec<_> = active.missing().collect();
        assert!(!required.is_empty());
        for (seat, height) in required.into_iter().rev() {
            let mut peer = open(seat);
            let sent = peer.advance(&tip, None).unwrap();
            drop(peer);
            let peer = open(seat);
            let retry = peer
                .published(roster.network_id(), height)
                .unwrap()
                .unwrap();
            assert!(retry == sent);
            let bytes = Message::Share(retry).encode().unwrap();
            assert!(Message::decode(&bytes[..bytes.len() - 1]).is_err());
            let Message::Share(valid) = Message::decode(&bytes).unwrap() else {
                panic!()
            };
            let mut changed = valid.clone();
            *changed.signature.last_mut().unwrap() ^= 1;
            assert!(!active.accept(seat, changed));
            assert!(!active.accept((seat + 1) % 4, valid.clone()));
            assert!(active.accept(seat, valid.clone()));
            assert!(!active.accept(seat, valid));
        }
        assert!(active.flush(&stores[0], None).unwrap());
        let proof = super::super::super::read_proof(&stores[0], roster.network_id(), 2, 2).unwrap();
        assert!(active.batch.verify(&proof));
        assert_eq!(active.wanted(), Some(3));
        assert!(active.missing().next().is_none());
        // A published prefix is not a completed window. The first successor
        // must remain available as part of a later, longer prefix.
        drop(active);
        let mut resumed = open(0);
        assert_eq!(resumed.wanted(), Some(2));
        resumed.advance(&tip, None).unwrap();
        resumed.deadlines.insert(u64::MAX);
        resumed.end = true;
        assert!(resumed.flush(&stores[0], None).unwrap());
        drop(resumed);
        let restarted = open(0);
        assert_eq!(restarted.wanted(), Some(3));
        assert!(restarted.deadlines.contains(&u64::MAX));
        assert!(
            restarted
                .published(roster.network_id(), 2)
                .unwrap()
                .is_some()
        );
    }
}
