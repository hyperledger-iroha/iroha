//! Contiguous stop-and-wait transfers over the authenticated peer channel.
use super::*;
use iroha_data_model::sumeragi_finality::pq_beacon::Word;
// Individual acknowledgements and qualified deals are nested fields
// in the public freeze. Give standalone objects their own frame types.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconAckV1")]
#[norito(deny_unknown_fields)]
pub(super) struct Ack {
    pub receipt: iroha_data_model::sumeragi_finality::pq_beacon::ReceiptV1,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconQualifiedV1")]
#[norito(deny_unknown_fields)]
pub(super) struct Qualified {
    pub deal: DealV1,
}

pub(super) const REG: u8 = 1;
pub(super) const DELIVERY: u8 = 2;
pub(super) const RECEIPT: u8 = 3;
pub(super) const DEAL: u8 = 4;
pub(super) const FREEZE: u8 = 5;
pub(super) const ROWS: u8 = 6;
pub(super) const OPENING: u8 = 7;
const CHUNK: usize = 48 * 1024;
fn cap(kind: u8) -> usize {
    match kind {
        REG => ceremony::MAX_RECIPIENT_BYTES,
        DELIVERY => ceremony::MAX_DELIVERY_BYTES,
        RECEIPT => 8192,
        DEAL => 256 * 1024,
        FREEZE => MAX_FREEZE_BYTES,
        ROWS => 64 * 1024,
        OPENING => MAX_OPENING_BYTES,
        _ => 0,
    }
}
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconPacketV1")]
#[norito(deny_unknown_fields)]
pub(super) struct Packet {
    pub slot: Word,
    pub boundary: u64,
    pub kind: u8,
    pub offset: u32,
    // Zero length indicates a request. The completed response is authenticated
    // by the ceremony before use.
    pub total: u32,
    pub body: Vec<u8>,
}
impl Packet {
    pub fn request(round: &RoundV1, kind: u8, offset: usize) -> Self {
        Self {
            slot: *round.slot(),
            boundary: round.boundary(),
            kind,
            offset: offset as u32,
            total: 0,
            body: Vec::new(),
        }
    }
    pub fn reply(&self, bytes: &[u8]) -> Option<Self> {
        let offset = self.offset as usize;
        if self.total != 0 || bytes.len() > cap(self.kind) || offset >= bytes.len() {
            return None;
        }
        Some(Self {
            slot: self.slot,
            boundary: self.boundary,
            kind: self.kind,
            offset: self.offset,
            total: bytes.len() as u32,
            body: bytes[offset..(offset + CHUNK).min(bytes.len())].to_vec(),
        })
    }
    pub fn encode(&self) -> Option<Arc<Vec<u8>>> {
        let bytes = norito::encode_canonical(self).ok()?;
        (bytes.len() <= MAX_PACKET_BYTES).then(|| Arc::new(bytes))
    }
    /// Bound the whole frame before the decoder reads it.
    pub fn frame_limits(bytes: &[u8]) -> Option<norito::DecodeLimits> {
        (!bytes.is_empty() && bytes.len() <= MAX_PACKET_BYTES).then(|| {
            norito::DecodeLimits::new(
                CHUNK,
                MAX_PACKET_BYTES,
                2 * MAX_PACKET_BYTES,
                4 * MAX_PACKET_BYTES,
                8,
            )
        })
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let p: Self =
            norito::decode_canonical_with_limits(bytes, Self::frame_limits(bytes)?).ok()?;
        let start = p.offset as usize;
        let total = p.total as usize;
        if p.boundary < 4
            || start >= cap(p.kind)
            || !start.is_multiple_of(CHUNK)
            || total > cap(p.kind)
            // A locked freeze can be requested by its exact signed control.
            || (total == 0 && !p.body.is_empty() && !(p.kind == FREEZE && p.body.len() == 48))
            || (total != 0 && (total <= start || p.body.len() != (total - start).min(CHUNK)))
        {
            return None;
        }
        Some(p)
    }
}
#[derive(Default)]
pub(super) struct Partial {
    bytes: Vec<u8>,
    total: u32,
    updated: Option<Instant>,
}
impl Partial {
    pub fn offset(&self) -> usize {
        self.bytes.len()
    }
    // A peer can restart with a different (and shorter) valid quorum.
    // Never wait forever for an offset beyond the end of its new object.
    pub fn expire(&mut self, now: Instant) {
        if self
            .updated
            .is_some_and(|last| now.saturating_duration_since(last) >= Duration::from_secs(8))
        {
            *self = Self::default();
        }
    }
    pub fn accept(&mut self, packet: Packet) -> Option<Vec<u8>> {
        if packet.offset as usize != self.offset() || packet.total == 0 {
            return None;
        }
        if self.offset() > 0 && self.total != packet.total {
            *self = Self::default();
            return None;
        }
        self.total = packet.total;
        self.updated = Some(Instant::now());
        self.bytes.extend_from_slice(&packet.body);
        if self.offset() != self.total as usize {
            return None;
        }
        Some(std::mem::take(&mut self.bytes))
    }
}

// Only public evidence can outlive its original voter set. Keep one
// additional transfer, pin every chunk to a single authenticated sender,
// and give the next online peer a turn if the current one stops responding.
pub(super) struct PublicPull {
    pub peer: PeerId,
    kind: u8,
    progress: Instant,
    pub partial: Partial,
}

impl PublicPull {
    pub fn new(peer: PeerId, kind: u8, now: Instant) -> Self {
        Self {
            peer,
            kind,
            progress: now,
            partial: Partial::default(),
        }
    }

    pub fn active(&self, kind: u8, now: Instant) -> bool {
        self.kind == kind && now.saturating_duration_since(self.progress) < Duration::from_secs(8)
    }

    pub fn accept(&mut self, peer: &PeerId, packet: Packet, now: Instant) -> Option<Vec<u8>> {
        if peer != &self.peer || !self.active(packet.kind, now) {
            return None;
        }
        let before = self.partial.offset();
        // Pin the declared length, too. A relay that changes lengths must
        // not restart at offset zero and keep renewing its turn forever.
        if before != 0 && self.partial.total != packet.total {
            return None;
        }
        let result = self.partial.accept(packet);
        if self.partial.offset() > before {
            self.progress = now;
        }
        result
    }
}
