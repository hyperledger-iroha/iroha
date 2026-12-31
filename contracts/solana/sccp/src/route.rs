//! One destination revision: its account layout and the state machine of `specs/sccp.md` §5.1.
//!
//! Everything here works on plain bytes and a clock value, so the tests replay the shared vectors
//! without a Solana VM. A function that returns an error may have changed its buffers: the VM
//! discards every change of a failed transaction.

use crate::{
    constants::MINUS_G1,
    hash::{hash_to_g2, HINT_LEN},
    record::{record, BURN, CHECKPOINT, MINT, VOID},
    sys::{self, G1},
    wire::{
        commit_message, committee_matches, message_id, read_transfer, transfer_leaf, write_burn,
        Control, Header, LeafProof, Reader, Transfer, HEADER_LEN, MAX_FAST_PAUSE_MS,
        MAX_INIT_SLACK_MS, MAX_TAIRA_ACCOUNT_LEN, MAX_VALIDITY_MS, QC_LEN,
    },
    Error,
};

/// Bytes of the deployment parameters.
pub const PARAMS_LEN: usize = 132;
/// Bytes of a route account.
pub const STATE_LEN: usize = at::KEYS + 31 * 48;
const MAGIC: &[u8; 8] = b"SCCPRTE1";

/// Offsets in the route account. Integers are big-endian.
mod at {
    pub const STATE_BUMP: usize = 8;
    pub const MINT_BUMP: usize = 9;
    pub const KEY_COUNT: usize = 10;
    pub const EQUIVOCATED: usize = 11;
    pub const PARLIAMENT_PAUSED: usize = 12;
    pub const NETWORK_ID: usize = 16;
    pub const INSTANCE: usize = NETWORK_ID + 32;
    pub const REVISION: usize = INSTANCE + 32;
    pub const CAP: usize = REVISION + 4;
    pub const PIN_GENERATION: usize = CAP + 8;
    pub const PIN_ROOT: usize = PIN_GENERATION + 8;
    pub const PIN_START: usize = PIN_ROOT + 32;
    pub const PIN_UNTIL: usize = PIN_START + 8;
    pub const OWN: usize = NETWORK_ID + super::PARAMS_LEN;
    pub const MINT: usize = OWN + 32;
    pub const ROOT: usize = MINT + 32;
    pub const GENERATION: usize = ROOT + 32;
    pub const START: usize = GENERATION + 8;
    pub const HIGH: usize = START + 8;
    pub const UNTIL: usize = HIGH + 8;
    pub const FAST_PAUSE_UNTIL: usize = UNTIL + 8;
    pub const CONTROL_NONCE: usize = FAST_PAUSE_UNTIL + 8;
    pub const OP_COUNT: usize = CONTROL_NONCE + 8;
    pub const KEYS: usize = OP_COUNT + 8;
}

/// A certificate of a Taira block with the hints for its message.
#[derive(Clone, Copy)]
pub struct Certificate<'a> {
    /// `QC_FIXED`.
    pub qc: &'a [u8; QC_LEN],
    /// The finality header.
    pub header: &'a [u8; HEADER_LEN],
    /// The compressed aggregate signature.
    pub signature: &'a [u8; 96],
    /// Field hints of the hash to the curve.
    pub hints: &'a [u8; HINT_LEN],
}

impl<'a> Certificate<'a> {
    /// Reads the four fixed-size parts.
    ///
    /// # Errors
    ///
    /// The reader's error if the bytes are too short.
    pub fn read(reader: &mut Reader<'a>) -> Result<Self, Error> {
        Ok(Self {
            qc: reader.array()?,
            header: reader.array()?,
            signature: reader.array()?,
            hints: reader.array()?,
        })
    }
}

/// Seed of a deployment's address: a hash of all its parameters.
#[must_use]
pub fn params_hash(params: &[u8; PARAMS_LEN]) -> [u8; 32] {
    sys::keccak256(&[b"SCCP/SOLANA/ROUTE/V1", params])
}

/// A route account's bytes.
pub struct Route<'a> {
    data: &'a mut [u8],
}

impl<'a> Route<'a> {
    /// Opens an initialized route account.
    ///
    /// # Errors
    ///
    /// [`Error::NotInitialized`] for any other bytes.
    pub fn open(data: &'a mut [u8]) -> Result<Self, Error> {
        if data.len() == STATE_LEN && data[..8] == *MAGIC {
            Ok(Self { data })
        } else {
            Err(Error::NotInitialized)
        }
    }

    /// Writes the first state of a deployment (§5.1.1).
    ///
    /// # Errors
    ///
    /// [`Error::BadConfig`] for a zero or out-of-range parameter, [`Error::BadCommittee`] if `keys`
    /// is not the canonical committee under the pinned root.
    pub fn init(
        data: &'a mut [u8],
        params: &[u8; PARAMS_LEN],
        keys: &[u8],
        own: (&[u8; 32], u8),
        mint: (&[u8; 32], u8),
        now_ms: u64,
    ) -> Result<Self, Error> {
        if data.len() != STATE_LEN || data[..8] != [0; 8] {
            return Err(Error::AlreadyInitialized);
        }
        data[..8].copy_from_slice(MAGIC);
        data[at::STATE_BUMP] = own.1;
        data[at::MINT_BUMP] = mint.1;
        data[at::NETWORK_ID..at::NETWORK_ID + PARAMS_LEN].copy_from_slice(params);
        data[at::OWN..at::OWN + 32].copy_from_slice(own.0);
        data[at::MINT..at::MINT + 32].copy_from_slice(mint.0);
        let mut route = Self { data };
        let until = route.u64_at(at::PIN_UNTIL);
        let start = route.u64_at(at::PIN_START);
        let valid = *route.network_id() != [0; 32]
            && *route.hash_at(at::INSTANCE) != [0; 32]
            && route.revision() != 0
            && route.supply_cap() != 0
            && route.u64_at(at::PIN_GENERATION) != 0
            && *route.hash_at(at::PIN_ROOT) != [0; 32]
            && start != 0
            && now_ms < until
            && until - now_ms <= MAX_VALIDITY_MS + MAX_INIT_SLACK_MS;
        if !valid {
            return Err(Error::BadConfig);
        }
        let root = *route.hash_at(at::PIN_ROOT);
        route.set_committee(keys, &root)?;
        route.set_u64(at::GENERATION, route.u64_at(at::PIN_GENERATION));
        route.set_u64(at::START, start);
        route.set_u64(at::HIGH, start - 1);
        route.set_u64(at::UNTIL, until);
        Ok(route)
    }

    fn u64_at(&self, at: usize) -> u64 {
        let mut out = [0_u8; 8];
        out.copy_from_slice(&self.data[at..at + 8]);
        u64::from_be_bytes(out)
    }

    fn hash_at(&self, at: usize) -> &[u8; 32] {
        self.data[at..at + 32].try_into().expect("a 32-byte range")
    }

    fn set_u64(&mut self, at: usize, value: u64) {
        self.data[at..at + 8].copy_from_slice(&value.to_be_bytes());
    }

    fn set_committee(&mut self, keys: &[u8], root: &[u8; 32]) -> Result<(), Error> {
        if !committee_matches(keys, root) {
            return Err(Error::BadCommittee);
        }
        self.data[at::KEY_COUNT] = (keys.len() / 48) as u8;
        self.data[at::KEYS..at::KEYS + keys.len()].copy_from_slice(keys);
        self.data[at::ROOT..at::ROOT + 32].copy_from_slice(root);
        Ok(())
    }

    /// Taira's network id.
    #[must_use]
    pub fn network_id(&self) -> &[u8; 32] {
        self.hash_at(at::NETWORK_ID)
    }

    /// The deployment parameters.
    #[must_use]
    pub fn params(&self) -> &[u8; PARAMS_LEN] {
        self.data[at::NETWORK_ID..at::NETWORK_ID + PARAMS_LEN]
            .try_into()
            .expect("the parameter range")
    }

    /// The route's own address, its destination word on Taira.
    #[must_use]
    pub fn own(&self) -> &[u8; 32] {
        self.hash_at(at::OWN)
    }

    /// The token mint.
    #[must_use]
    pub fn mint(&self) -> &[u8; 32] {
        self.hash_at(at::MINT)
    }

    /// Bump seed of the route's address.
    #[must_use]
    pub fn bump(&self) -> u8 {
        self.data[at::STATE_BUMP]
    }

    /// The route revision.
    #[must_use]
    pub fn revision(&self) -> u32 {
        let at = at::REVISION;
        u32::from_be_bytes([
            self.data[at],
            self.data[at + 1],
            self.data[at + 2],
            self.data[at + 3],
        ])
    }

    /// Most tokens that may exist.
    #[must_use]
    pub fn supply_cap(&self) -> u64 {
        self.u64_at(at::CAP)
    }

    /// Whether the route may still act on certificates.
    #[must_use]
    pub fn is_live(&self, now_ms: u64) -> bool {
        self.data[at::EQUIVOCATED] == 0 && now_ms <= self.u64_at(at::UNTIL)
    }

    fn require_live(&self, now_ms: u64) -> Result<(), Error> {
        if self.data[at::EQUIVOCATED] != 0 {
            Err(Error::Equivocated)
        } else if now_ms > self.u64_at(at::UNTIL) {
            Err(Error::CommitteeNotAccepted)
        } else {
            Ok(())
        }
    }

    /// Whether minting is paused at `now_ms`.
    #[must_use]
    pub fn is_paused(&self, now_ms: u64) -> bool {
        self.data[at::PARLIAMENT_PAUSED] != 0 || now_ms < self.u64_at(at::FAST_PAUSE_UNTIL)
    }

    fn count_operation(&mut self) {
        self.set_u64(at::OP_COUNT, self.u64_at(at::OP_COUNT).saturating_add(1));
    }

    fn is_current(&self, header: &Header<'_>) -> bool {
        header.generation() == self.u64_at(at::GENERATION)
            && header.committee_root() == self.hash_at(at::ROOT)
    }

    /// `VerifyCertificate` (§5.1.3) with the keys of the route account.
    #[inline(never)]
    fn verify<'c>(
        &self,
        certificate: &Certificate<'c>,
        stored: Option<&[u8; 32]>,
    ) -> Result<(Header<'c>, [u8; 32]), Error> {
        let header = Header::parse(certificate.header)?;
        if header.network_id() != self.network_id() {
            return Err(Error::BadHeader);
        }
        if !self.is_current(&header) {
            return Err(Error::CommitteeNotAccepted);
        }
        let count = usize::from(self.data[at::KEY_COUNT]);
        let qc = certificate.qc;
        let signers = u32::from_be_bytes([qc[112], qc[113], qc[114], qc[115]]);
        let quorum = count - (count - 1) / 3;
        if signers >> count != 0 || signers.count_ones() as usize != quorum {
            return Err(Error::BadCertificate);
        }
        let signature = certificate.signature;
        if signature[0] == 0xc0 && signature[1..].iter().all(|byte| *byte == 0) {
            return Err(Error::BadSignature);
        }
        let id = header.id();
        // The mandatory cheap path: the signature was checked when this header was stored.
        if stored == Some(&id) {
            return Ok((header, id));
        }
        let key = self.aggregate_key(count, signers)?;
        let point = sys::g2_decompress(signature).ok_or(Error::BadSignature)?;
        let message = commit_message(self.hash_at(at::INSTANCE), qc, certificate.header);
        let hashed = hash_to_g2(&message, certificate.hints)?;
        if !sys::pairing_product_is_one(&[key, MINUS_G1], &[hashed, point]) {
            return Err(Error::BadSignature);
        }
        sys::log(&[b"SccpCertificate", qc, certificate.header, signature]);
        Ok((header, id))
    }

    /// Sum of the signers' keys. Decompression checks each key's encoding, curve and subgroup.
    #[inline(never)]
    fn aggregate_key(&self, count: usize, signers: u32) -> Result<G1, Error> {
        let mut sum: Option<G1> = None;
        for index in (0..count).filter(|index| signers >> index & 1 == 1) {
            let at = at::KEYS + 48 * index;
            let key: &[u8; 48] = self.data[at..at + 48].try_into().expect("a 48-byte range");
            // The identity has a valid encoding but is no signer key.
            let point = (key[0] & 0x40 == 0)
                .then(|| sys::g1_decompress(key))
                .flatten();
            let point = point.ok_or(Error::BadSignature)?;
            sum = Some(match sum {
                Some(sum) => sys::g1_add(&sum, &point).ok_or(Error::BadSignature)?,
                None => point,
            });
        }
        // An uncompressed point has the infinity flag exactly for the identity.
        sum.filter(|sum| sum[0] & 0x40 == 0)
            .ok_or(Error::BadSignature)
    }

    /// Applies one certificate (§5.1.2): checkpoint, rotation or latch.
    ///
    /// `next_keys` is the successor committee, needed only where a rotation changes the keys.
    /// `stored` is the header id in the checkpoint of the header's height. Returns the checkpoint to
    /// store for that height, or nothing if the certificate stopped the route.
    ///
    /// # Errors
    ///
    /// The first failing check, or [`Error::NothingToDo`] if nothing changed.
    pub fn submit(
        &mut self,
        certificate: &Certificate<'_>,
        next_keys: &[u8],
        stored: Option<&[u8; 32]>,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, Error> {
        self.require_live(now_ms)?;
        let (header, id) = self.verify(certificate, stored)?;
        let height = header.height();
        let conflict = match stored {
            Some(stored) if *stored != id => Some((1, *stored)),
            _ if height < self.u64_at(at::START) => Some((2, *header.committee_root())),
            _ if header.is_rotation() && height < self.u64_at(at::HIGH) => {
                Some((3, *header.committee_root()))
            }
            _ => None,
        };
        if let Some((reason, first)) = conflict {
            self.data[at::EQUIVOCATED] = 1;
            self.set_u64(at::UNTIL, 0);
            let (generation, height) = (header.generation().to_be_bytes(), height.to_be_bytes());
            sys::log(&[b"SccpLatched", &[reason], &generation, &height, &first, &id]);
            return Ok(None);
        }
        if stored.is_some() {
            // The header was applied when it was stored.
            return Err(Error::NothingToDo);
        }
        sys::log(&[b"SccpCheckpointed", &height.to_be_bytes(), &id]);
        self.set_u64(at::HIGH, height.max(self.u64_at(at::HIGH)));
        let mut installed = [0_u8; 48];
        if header.is_rotation() {
            self.rotate(&header, next_keys, now_ms)?;
            installed[..8].copy_from_slice(&self.u64_at(at::GENERATION).to_be_bytes());
            installed[8..16].copy_from_slice(&self.u64_at(at::UNTIL).to_be_bytes());
            installed[16..].copy_from_slice(self.hash_at(at::ROOT));
        }
        let fields: [&[u8]; 3] = [&height.to_be_bytes(), &id, &installed];
        Ok(Some(record(CHECKPOINT, self.own(), now_ms, &fields)))
    }

    fn rotate(&mut self, header: &Header<'_>, next_keys: &[u8], now_ms: u64) -> Result<(), Error> {
        let root = *header.next_committee_root();
        if root != *self.hash_at(at::ROOT) {
            self.set_committee(next_keys, &root)?;
        }
        // X6 keeps both successor values within `u64`.
        let (generation, start) = (header.generation() + 1, header.height() + 1);
        let until = header
            .timestamp_ms()
            .min(now_ms)
            .saturating_add(header.validity_ms());
        self.set_u64(at::GENERATION, generation);
        self.set_u64(at::START, start);
        self.set_u64(at::HIGH, header.height());
        self.set_u64(at::UNTIL, until);
        let (generation, until, start) = (
            generation.to_be_bytes(),
            until.to_be_bytes(),
            start.to_be_bytes(),
        );
        sys::log(&[b"SccpCommitteeRotated", &generation, &root, &until, &start]);
        Ok(())
    }

    /// A stored header that may still be used (§5.1.3 "Using a checkpoint").
    fn usable<'c>(
        &self,
        header: &'c [u8; HEADER_LEN],
        stored: Option<&[u8; 32]>,
        now_ms: u64,
    ) -> Result<Header<'c>, Error> {
        if stored != Some(&sys::keccak256(&[header])) {
            return Err(Error::UnknownCheckpoint);
        }
        let header = Header::parse(header)?;
        self.require_live(now_ms)?;
        let installed_current = header.is_rotation()
            && header.generation() + 1 == self.u64_at(at::GENERATION)
            && header.height() + 1 == self.u64_at(at::START)
            && header.next_committee_root() == self.hash_at(at::ROOT);
        if self.is_current(&header) || installed_current {
            Ok(header)
        } else {
            Err(Error::CommitteeNotAccepted)
        }
    }

    fn proven_transfer(
        &self,
        header: &Header<'_>,
        payload: &[u8],
        proof: &LeafProof<'_>,
        now_ms: u64,
        void: bool,
    ) -> Result<(Transfer, [u8; 32]), Error> {
        proof.check_block(header)?;
        let transfer = read_transfer(payload, self.revision(), self.own())?;
        match (void, now_ms > transfer.deadline_ms) {
            (true, false) => return Err(Error::DeadlineNotReached),
            (false, true) => return Err(Error::DeadlinePassed),
            _ => {}
        }
        let id = message_id(self.network_id(), payload, true);
        proof.check_leaf(transfer_leaf(&id, self.own()))?;
        Ok((transfer, id))
    }

    /// `finalizeFromCheckpoint` (§5.1.5). The caller mints the transfer and stores the record.
    ///
    /// `stored` is the header id in the checkpoint of the header's height, `used` says whether the
    /// payload's nonce has a record, and `supply` is the current token supply.
    ///
    /// # Errors
    ///
    /// The first failing check.
    pub fn finalize(
        &mut self,
        (header, stored): (&[u8; HEADER_LEN], Option<&[u8; 32]>),
        payload: &[u8],
        proof: &LeafProof<'_>,
        used: bool,
        supply: u64,
        now_ms: u64,
    ) -> Result<(Transfer, Vec<u8>), Error> {
        let header = self.usable(header, stored, now_ms)?;
        if self.is_paused(now_ms) {
            return Err(Error::MintingIsPaused);
        }
        let (transfer, id) = self.proven_transfer(&header, payload, proof, now_ms, false)?;
        if used {
            return Err(Error::AlreadyConsumed);
        }
        if transfer.amount > self.supply_cap().saturating_sub(supply) {
            return Err(Error::SupplyCapExceeded);
        }
        self.count_operation();
        let (nonce, amount) = (transfer.nonce.to_be_bytes(), transfer.amount.to_be_bytes());
        sys::log(&[b"SccpFinalized", &id, &nonce, &transfer.recipient, &amount]);
        Ok((transfer, record(MINT, self.own(), now_ms, &[&nonce, &id])))
    }

    /// `voidExpiredFromCheckpoint` (§5.1.8) for a transfer whose deadline passed. Returns the record
    /// to store.
    ///
    /// # Errors
    ///
    /// The first failing check.
    pub fn void_expired(
        &mut self,
        (header, stored): (&[u8; HEADER_LEN], Option<&[u8; 32]>),
        payload: &[u8],
        proof: &LeafProof<'_>,
        used: bool,
        now_ms: u64,
    ) -> Result<Vec<u8>, Error> {
        let header = self.usable(header, stored, now_ms)?;
        let (transfer, id) = self.proven_transfer(&header, payload, proof, now_ms, true)?;
        self.void(transfer.nonce, &id, used, now_ms)
    }

    /// `voidFrozen` (§5.1.8) for one nonce. Returns the record to store.
    ///
    /// # Errors
    ///
    /// [`Error::NotFrozen`] on a live route, [`Error::AlreadyConsumed`] if the nonce was used.
    pub fn void_frozen(&mut self, nonce: u64, used: bool, now_ms: u64) -> Result<Vec<u8>, Error> {
        if self.is_live(now_ms) {
            return Err(Error::NotFrozen);
        }
        self.void(nonce, &[0; 32], used, now_ms)
    }

    fn void(
        &mut self,
        nonce: u64,
        id: &[u8; 32],
        used: bool,
        now_ms: u64,
    ) -> Result<Vec<u8>, Error> {
        if used {
            return Err(Error::AlreadyConsumed);
        }
        self.count_operation();
        let nonce = nonce.to_be_bytes();
        sys::log(&[b"SccpVoided", id, &nonce]);
        Ok(record(VOID, self.own(), now_ms, &[&nonce, id]))
    }

    /// `applyControlFromCheckpoint` (§5.1.6).
    ///
    /// # Errors
    ///
    /// The first failing check.
    pub fn apply_control(
        &mut self,
        (header, stored): (&[u8; HEADER_LEN], Option<&[u8; 32]>),
        control: &Control<'_>,
        proof: &LeafProof<'_>,
        now_ms: u64,
    ) -> Result<(), Error> {
        let header = self.usable(header, stored, now_ms)?;
        proof.check_block(&header)?;
        proof.check_leaf(control.leaf(self.network_id(), self.own(), self.revision()))?;
        if !control.is_valid() {
            return Err(Error::BadControl);
        }
        if control.nonce <= self.u64_at(at::CONTROL_NONCE) {
            return Err(Error::StaleControl);
        }
        let until = control
            .fast_pause_until_ms
            .min(now_ms.saturating_add(MAX_FAST_PAUSE_MS));
        self.data[at::PARLIAMENT_PAUSED] = control.parliament_paused;
        self.set_u64(at::FAST_PAUSE_UNTIL, until);
        self.set_u64(at::CONTROL_NONCE, control.nonce);
        self.count_operation();
        sys::log(&[
            b"SccpControlApplied",
            &control.nonce.to_be_bytes(),
            &[control.track, control.parliament_paused],
            &until.to_be_bytes(),
            control.certificate_id,
        ]);
        Ok(())
    }

    /// `transferToTaira` (§5.1.7). The caller burns the tokens and stores the returned record.
    ///
    /// `used` says whether `sender` has a record with this nonce.
    ///
    /// # Errors
    ///
    /// [`Error::BadRecipient`], [`Error::BadAmount`] or [`Error::BadNonce`] for the arguments.
    pub fn burn(
        &mut self,
        sender: &[u8; 32],
        amount: u64,
        (nonce, used): (u64, bool),
        recipient: &[u8],
        now_ms: u64,
    ) -> Result<Vec<u8>, Error> {
        if !(1..=MAX_TAIRA_ACCOUNT_LEN).contains(&recipient.len()) {
            return Err(Error::BadRecipient);
        }
        if amount == 0 {
            return Err(Error::BadAmount);
        }
        if used || nonce == u64::MAX {
            return Err(Error::BadNonce);
        }
        let payload = write_burn(nonce, self.revision(), amount, sender, recipient);
        let message_id = message_id(self.network_id(), &payload, false);
        self.count_operation();
        sys::log(&[
            b"SccpTransferToTaira",
            &message_id,
            sender,
            &nonce.to_be_bytes(),
            &payload,
        ]);
        let fields: [&[u8]; 2] = [&message_id, &payload];
        Ok(record(BURN, self.own(), now_ms, &fields))
    }

    /// A copy of the changing state.
    #[must_use]
    pub fn view(&self) -> View {
        let count = usize::from(self.data[at::KEY_COUNT]);
        View {
            root: *self.hash_at(at::ROOT),
            keys: self.data[at::KEYS..at::KEYS + 48 * count].to_vec(),
            generation: self.u64_at(at::GENERATION),
            start: self.u64_at(at::START),
            high: self.u64_at(at::HIGH),
            until_ms: self.u64_at(at::UNTIL),
            equivocated: self.data[at::EQUIVOCATED] != 0,
            parliament_paused: self.data[at::PARLIAMENT_PAUSED] != 0,
            fast_pause_until_ms: self.u64_at(at::FAST_PAUSE_UNTIL),
            control_nonce: self.u64_at(at::CONTROL_NONCE),
            operations: self.u64_at(at::OP_COUNT),
        }
    }
}

/// The changing state of a route (§5.1.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// Root of the current committee.
    pub root: [u8; 32],
    /// Its compressed keys.
    pub keys: Vec<u8>,
    /// Its generation.
    pub generation: u64,
    /// First height it may certify.
    pub start: u64,
    /// Highest height it certified here.
    pub high: u64,
    /// Last time at which its certificates are accepted.
    pub until_ms: u64,
    /// Whether two certificates conflicted.
    pub equivocated: bool,
    /// The Parliament's pause.
    pub parliament_paused: bool,
    /// End of the fast pause.
    pub fast_pause_until_ms: u64,
    /// Number of the last control.
    pub control_nonce: u64,
    /// Counted operations.
    pub operations: u64,
}
