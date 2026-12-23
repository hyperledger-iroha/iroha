//! Private deliveries and receipts. Only a FrozenV1 permits a plaintext output.
use super::*;
use ceremony::{
    DeliveryV1, RecipientV1,
    storage::{self, StorageError},
};
use iroha_data_model::sumeragi_finality::pq_beacon::ReceiptV1;
use iroha_fs::PublishMode;
use soranet_pq::MlKemKeyPair;

pub(super) struct Participant {
    pub seat: u8,
    keys: PrivateDirectory,
    dealer: MlKemKeyPair,
    recipient: MlKemKeyPair,
    registration: Vec<u8>,
    sent: BTreeMap<u8, Vec<u8>>,
    acks: BTreeMap<u8, Vec<u8>>,
    receipts: BTreeMap<u8, ReceiptV1>,
    pub qualified: Option<Vec<u8>>,
    records: PrivateDirectory,
}
fn invalid(_: impl std::fmt::Display) -> StorageError {
    StorageError::Invalid
}
impl Participant {
    pub fn open(
        home: &PrivateDirectory,
        round: &RoundV1,
        signer: &KeyPair,
        seat: u8,
    ) -> Result<Self, StorageError> {
        home.revalidate()?;
        // List the round before its first key exists. A retired round stops here.
        retention::enroll(home, round, seat)?;
        let keys = home.open_child("keys")?;
        let records = home.open_child("deliveries")?;
        let name = storage::registration_name(round.slot(), seat);
        let original = records.read_optional(&name, ceremony::MAX_RECIPIENT_BYTES)?;
        let (dealer, recipient) = storage::role_keys(&keys, round, seat, original.is_none())?;
        let registration = if let Some(bytes) = original {
            let reg = RecipientV1::decode(&bytes).map_err(invalid)?;
            reg.verify(round)?;
            if reg.seat != seat
                || reg.public_key != recipient.public_key()
                || round.keys().get(seat as usize) != Some(signer.public_key())
            {
                return Err(StorageError::Conflict);
            }
            bytes.to_vec()
        } else {
            let reg = ceremony::register(round, signer, &recipient)?;
            if reg.seat != seat {
                return Err(StorageError::Invalid);
            }
            let bytes = norito::encode_canonical(&reg).map_err(invalid)?;
            records.write_atomic(name, &bytes, PublishMode::CreateNew)?;
            bytes
        };
        records.sync()?;
        let mut this = Self {
            seat,
            keys,
            dealer,
            recipient,
            registration,
            sent: BTreeMap::new(),
            acks: BTreeMap::new(),
            receipts: BTreeMap::new(),
            qualified: None,
            records,
        };
        // Route self traffic through the same durable checks as peers.
        this.accept(round, signer, seat, REG, &this.registration.clone())?;
        this.accept(round, signer, seat, DELIVERY, &this.sent[&seat].clone())?;
        this.accept(round, signer, seat, RECEIPT, &this.acks[&seat].clone())?;
        Ok(this)
    }
    pub fn needs(&self, peer: u8, kind: u8) -> bool {
        match kind {
            REG => !self.sent.contains_key(&peer),
            DELIVERY => !self.acks.contains_key(&peer),
            RECEIPT => {
                self.qualified.is_none()
                    && self.sent.contains_key(&peer)
                    && !self.receipts.contains_key(&peer)
            }
            _ => false,
        }
    }
    pub fn accept(
        &mut self,
        round: &RoundV1,
        signer: &KeyPair,
        peer: u8,
        kind: u8,
        bytes: &[u8],
    ) -> Result<(), StorageError> {
        if !self.needs(peer, kind) {
            return Ok(());
        }
        match kind {
            REG => {
                let reg = RecipientV1::decode(bytes).map_err(invalid)?;
                if reg.seat != peer {
                    return Err(StorageError::Invalid);
                }
                let mut addressed =
                    storage::deal(&self.records, round, signer, &self.dealer, &[reg])?;
                let delivery = addressed.pop().ok_or(StorageError::Invalid)?;
                self.sent
                    .insert(peer, norito::encode_canonical(&delivery).map_err(invalid)?);
            }
            DELIVERY => {
                let delivery = DeliveryV1::decode(bytes).map_err(invalid)?;
                if delivery.commitment.dealer != peer {
                    return Err(StorageError::Invalid);
                }
                let retained = storage::restored_recipient(&self.keys, round, self.seat)?;
                if retained.public_key() != self.recipient.public_key() {
                    return Err(StorageError::Conflict);
                }
                let (_, ack) =
                    storage::receive(&self.records, round, signer, &self.recipient, &delivery)?;
                self.acks.insert(
                    peer,
                    norito::encode_canonical(&Ack { receipt: ack }).map_err(invalid)?,
                );
            }
            RECEIPT => {
                let Ack { receipt } = decode(bytes).ok_or(StorageError::Invalid)?;
                if receipt.seat != peer {
                    return Err(StorageError::Invalid);
                }
                let delivery = DeliveryV1::decode(&self.sent[&peer]).map_err(invalid)?;
                round
                    .verify_receipt(&delivery.commitment, &receipt)
                    .map_err(invalid)?;
                self.receipts.insert(peer, receipt);
                if self.receipts.len() == round.quorum() {
                    let deal = DealV1 {
                        commitment: delivery.commitment,
                        signature: delivery.signature,
                        receipts: self.receipts.values().cloned().collect(),
                    };
                    round.verify_deal(&deal).map_err(invalid)?;
                    self.qualified =
                        Some(norito::encode_canonical(&Qualified { deal }).map_err(invalid)?);
                }
            }
            _ => return Err(StorageError::Invalid),
        }
        Ok(())
    }
    pub fn serve(&self, peer: u8, kind: u8) -> Option<&Vec<u8>> {
        match kind {
            REG => Some(&self.registration),
            DELIVERY => self.sent.get(&peer),
            RECEIPT => self.acks.get(&peer),
            DEAL => self.qualified.as_ref(),
            _ => None,
        }
    }
}

// Recover only pinned, previously acknowledged rows. A broken local copy
// must not suppress another dealer's valid release or generate a new key.
pub(super) fn release(
    home: &PrivateDirectory,
    round: &RoundV1,
    signer: &KeyPair,
    seat: u8,
    frozen: &FrozenV1,
    missing: &BTreeSet<u8>,
) -> Result<OpeningV1, StorageError> {
    let keys = home.open_child("keys")?;
    let records = home.open_child("deliveries")?;
    let recipient = storage::restored_recipient(&keys, round, seat)?;
    let mut proof = OpeningV1 {
        parent: *frozen.parent(),
        reveals: Vec::new(),
    };
    for deal in frozen.deals() {
        if !missing.contains(&deal.commitment.dealer)
            || !deal.receipts.iter().any(|ack| ack.seat == seat)
        {
            continue;
        }
        let dealer = deal.commitment.dealer;
        let Ok(custody) = storage::restore(&records, round, signer, &recipient, dealer) else {
            continue;
        };
        if let Ok(row) = custody.release(frozen) {
            proof.reveals.push(RevealV1 {
                dealer,
                rows: vec![row],
            });
        }
    }
    Ok(proof)
}
