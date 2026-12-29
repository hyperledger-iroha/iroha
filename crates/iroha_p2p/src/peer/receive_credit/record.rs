//! Mandatory canonical Norito credit records and authenticated payload binding.
use super::*;
use zstd::zstd_safe;

// The workspace belongs to the synchronous call's thread, never the peer.
// Cap idle native storage independently of the number of live connections.
// No caller holds a context across an await or shares frame history.
const MAX_ENCODER_WORKSPACE: usize = 640 * 1024;
const MAX_DECODER_WORKSPACE: usize = 128 * 1024;
thread_local! {
    static ENCODER: std::cell::Cell<Option<zstd_safe::CCtx<'static>>> = const { std::cell::Cell::new(None) };
    static DECODER: std::cell::Cell<Option<zstd_safe::DCtx<'static>>> = const { std::cell::Cell::new(None) };
}

pub(in crate::peer) const HEADER_CAP: usize = 512;
const RECORD_VERSION: u8 = 1;
const AAD_DOMAIN: &[u8] = b"iroha:p2p:receive-credit-record:v1|";

// The negotiated range covers both sender policies. A receiver cannot
// observe the sender's grant timing. Its size and savings checks are exact.
pub(super) const GOSSIP_ZSTD_LIMITS: [u32; 2] = [4 * 1024, 1024 * 1024];
/// Negotiated ceiling for a solicited equal-size successor grant. The
/// receiver's per-source headroom can reduce the run to one record.
pub(super) const GOSSIP_ADVANCE_MAX: u32 = 512 * 1024;
/// Small public gossip records can retain raw storage and use idle tail markers.
pub(super) const SMALL_GOSSIP_MAX: u32 = 16 * 1024;
/// One real post and at most three equal-size successors.
pub(super) const GOSSIP_RUN: usize = 4;
const _: () = assert!(GOSSIP_RUN == 4 && GOSSIP_RUN <= super::CREDIT_WINDOW);
/// Smallest canonical gossip record eligible for one idle tail marker.
pub(super) const GOSSIP_TAIL_MIN: u32 = 4 * 1024;

/// Canonical length at which Low posts can use fast compression.
pub(super) const MEDIUM_LOW_MIN: usize = 64 * 1024;
/// Only bulk Low records get longer read turns or extra requests before ready Data.
pub(super) const BULK_LOW_MIN: usize = 128 * 1024;

/// Sender-local estimate only. Every choice produces an independent frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GossipPath {
    Unknown,
    Delayed,
}

impl GossipPath {
    /// Limit synchronous compression work for medium and bulk frames.
    /// Keep the denser medium encoding on consistently delayed links.
    pub(super) fn level(self, length: usize) -> Option<i32> {
        if length < 16 * 1024 && self != Self::Delayed {
            None
        } else if length >= BULK_LOW_MIN || (length >= MEDIUM_LOW_MIN && self != Self::Delayed) {
            Some(-7)
        } else {
            Some(1)
        }
    }
}

fn compressed_limit(plaintext: usize) -> Option<usize> {
    let [min, max] = GOSSIP_ZSTD_LIMITS;
    (min as usize..=max as usize)
        .contains(&plaintext)
        .then(|| plaintext - plaintext.div_ceil(8))
}

/// Avoid a full codec pass over opaque data. Sample 256 words in each
/// quarter of an eligible frame. Count exact repeats in a direct-mapped
/// table (initially zero), never just hash collisions. This sender-only
/// estimate cannot authorize a larger body or affect canonical bytes.
fn has_repetition(frame: &[u8]) -> bool {
    const { assert!(GOSSIP_ZSTD_LIMITS[0] >= 4 * 1024) };
    let mut table = [0_u32; 256];
    let mut hits = 0_usize;
    for stripe in frame.chunks_exact(frame.len() / 4).take(4) {
        // Keep table updates in order. The hit count can only increase,
        // so checking it every eight words gives the same decision.
        for group in stripe[..1024].as_chunks::<32>().0 {
            for &word in group.as_chunks::<4>().0 {
                let word = u32::from_le_bytes(word);
                let slot = (word.wrapping_mul(0x9e37_79b1) >> 24) as usize;
                hits += usize::from(core::mem::replace(&mut table[slot], word) == word);
            }
            if hits >= 32 {
                return true;
            }
        }
    }
    false
}

/// Application credits never authorize these fixed transport-control records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::peer) enum Kind {
    Request,
    Grant,
    Data,
    Ping,
    Pong,
    RequestRun,
    GrantPair,
    GrantRun,
    Return,
    Tail,
}
impl Kind {
    const fn code(self) -> u8 {
        match self {
            Self::Request => 0,
            Self::Grant => 1,
            Self::Data => 2,
            Self::Ping => 3,
            Self::Pong => 4,
            Self::RequestRun => 5,
            Self::GrantPair => 6,
            Self::GrantRun => 9,
            Self::Return => 7,
            Self::Tail => 8,
        }
    }
}

/// Each Data record carries one canonical message. A run names consecutive
/// sequences of the same length, each independently charged.
/// The Norito header declares the codec layout; V1 fixes the field meanings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito(decode_from_slice)]
#[norito_schema(name = "iroha_p2p::peer::receive_credit::RecordHeaderV1")]
pub(in crate::peer) struct Header {
    version: u8,
    kind: u8,
    class: u8,
    binding: [u8; 32],
    pub(in crate::peer) sequence: u64,
    pub(in crate::peer) plaintext: u64,
    /// Zero for raw records. Only public transaction Data may carry a
    /// single zstd frame. The grant always names the full canonical length.
    pub(super) zstd_len: u32,
}
impl Header {
    pub(in crate::peer) fn request(
        binding: [u8; 32],
        class: Class,
        sequence: u64,
        plaintext: usize,
    ) -> Result<Self, Error> {
        if sequence == 0 || plaintext == 0 {
            return Err(Error::Format);
        }
        Ok(Self {
            version: RECORD_VERSION,
            kind: Kind::Request.code(),
            class: class.wire_code(),
            binding,
            sequence,
            plaintext: u64::try_from(plaintext).map_err(|_| Error::Format)?,
            zstd_len: 0,
        })
    }
    pub(in crate::peer) fn ping(binding: [u8; 32], sequence: u64) -> Result<Self, Error> {
        // Fixed transport cells; Low is a canonical sentinel, not a Low grant.
        Ok(Self::request(binding, Class::Low, sequence, 1)?.with_kind(Kind::Ping))
    }
    pub(in crate::peer) fn class(&self) -> Result<Class, Error> {
        Class::ALL
            .get(usize::from(self.class))
            .copied()
            .ok_or(Error::Format)
    }
    pub(in crate::peer) fn kind(&self) -> Result<Kind, Error> {
        match self.kind {
            0 => Ok(Kind::Request),
            1 => Ok(Kind::Grant),
            2 => Ok(Kind::Data),
            3 => Ok(Kind::Ping),
            4 => Ok(Kind::Pong),
            5 => Ok(Kind::RequestRun),
            6 => Ok(Kind::GrantPair),
            9 => Ok(Kind::GrantRun),
            7 => Ok(Kind::Return),
            8 => Ok(Kind::Tail),
            _ => Err(Error::Format),
        }
    }
    pub(in crate::peer) fn with_kind(mut self, kind: Kind) -> Self {
        self.kind = kind.code();
        self
    }
    /// Exact bytes to authenticate, excluding the nonce and tag. Validate
    /// the representation before any variable-size read or grant transfer.
    pub(super) fn body_len(&self) -> Result<usize, Error> {
        let data = self.kind()? == Kind::Data;
        let plaintext = usize::try_from(self.plaintext).map_err(|_| Error::Format)?;
        if self.zstd_len == 0 {
            return Ok(if data { plaintext } else { 0 });
        }
        let stored = self.zstd_len as usize;
        if !data
            || self.class()? != Class::Low
            || stored > compressed_limit(plaintext).ok_or(Error::Format)?
        {
            return Err(Error::Format);
        }
        Ok(stored)
    }
    pub(in crate::peer) fn check(&self, binding: &[u8; 32]) -> Result<(), Error> {
        if self.version != RECORD_VERSION
            || &self.binding != binding
            || self.sequence == 0
            || self.plaintext == 0
        {
            return Err(Error::Format);
        }
        self.class()?;
        self.body_len()?;
        if matches!(self.kind()?, Kind::Ping | Kind::Pong)
            && (self.class()? != Class::Low || self.plaintext != 1)
        {
            return Err(Error::Format);
        }
        match self.kind()? {
            Kind::RequestRun | Kind::GrantPair | Kind::GrantRun | Kind::Return => {
                self.check_advance()?
            }
            Kind::Tail
                if self.class()? != Class::Low
                    || self.sequence == u64::MAX
                    || !self.allows_tail_length() =>
            {
                return Err(Error::Format);
            }
            _ => {}
        }
        Ok(())
    }
    /// Large runs only save control exchanges. Idle markers stay small.
    pub(super) fn allows_tail_length(&self) -> bool {
        (u64::from(GOSSIP_TAIL_MIN)..=u64::from(SMALL_GOSSIP_MAX)).contains(&self.plaintext)
    }
    /// A request needs room for a pair. A Return names the first unused slot.
    pub(super) fn check_advance(&self) -> Result<(), Error> {
        if self.class()? != Class::Low
            || self.plaintext > u64::from(GOSSIP_ADVANCE_MAX)
            || self.sequence == u64::MAX
            || (self.kind()? != Kind::Return && self.sequence == u64::MAX - 1)
            || (self.kind()? == Kind::GrantRun && self.sequence > u64::MAX - GOSSIP_RUN as u64)
        {
            return Err(Error::Format);
        }
        Ok(())
    }
    // The seven fields of RecordHeaderV1 have fixed widths. Each width is
    // below 128, so its only canonical Compact prefix is a single byte.
    const PAYLOAD_LEN: usize = 7 + 1 + 1 + 1 + 32 + 8 + 8 + 4;

    pub(super) fn layout() -> Result<ncore::FixedFrameLayout<Self>, Error> {
        const { assert!(ncore::default_encode_flags() == ncore::WireLayout::Compact.code()) };
        ncore::FixedFrameLayout::new(Self::PAYLOAD_LEN, ncore::WireLayout::Compact.code())
            .map_err(Error::NoritoCodec)
    }

    /// Write the canonical Norito frame directly into the transport prefix.
    fn write_into(
        &self,
        layout: &ncore::FixedFrameLayout<Self>,
        out: &mut [u8],
    ) -> Result<usize, Error> {
        let len = layout.frame_len();
        if len > HEADER_CAP || len > out.len() {
            return Err(Error::FrameTooLarge);
        }
        let mut payload = [0; Self::PAYLOAD_LEN];
        payload[..7].copy_from_slice(&[1, self.version, 1, self.kind, 1, self.class, 32]);
        payload[7..39].copy_from_slice(&self.binding);
        payload[39] = 8;
        payload[40..48].copy_from_slice(&self.sequence.to_le_bytes());
        payload[48] = 8;
        payload[49..57].copy_from_slice(&self.plaintext.to_le_bytes());
        payload[57] = 4;
        payload[58..].copy_from_slice(&self.zstd_len.to_le_bytes());
        layout.write(&mut &mut out[..len], &payload)?;
        Ok(len)
    }

    #[cfg(test)]
    pub(in crate::peer) fn bytes(&self) -> Result<Vec<u8>, Error> {
        norito::encode_canonical(self).map_err(Error::NoritoCodec)
    }

    #[cfg(test)]
    pub(in crate::peer) fn decode(bytes: &[u8]) -> Result<Self, Error> {
        Self::decode_with_layout(&Self::layout()?, bytes)
    }

    /// Validate the canonical header using the reader's fixed layout.
    pub(super) fn decode_with_layout(
        layout: &ncore::FixedFrameLayout<Self>,
        bytes: &[u8],
    ) -> Result<Self, Error> {
        if bytes.is_empty() || bytes.len() > HEADER_CAP {
            return Err(Error::Format);
        }
        // The layout validates the complete envelope and exact payload size.
        // Check every field prefix before interpreting its fixed-width bytes.
        let payload: &[u8; Self::PAYLOAD_LEN] = layout
            .payload(bytes)?
            .try_into()
            .map_err(|_| Error::Format)?;
        if [
            payload[0],
            payload[2],
            payload[4],
            payload[6],
            payload[39],
            payload[48],
            payload[57],
        ] != [1, 1, 1, 32, 8, 8, 4]
        {
            return Err(Error::Format);
        }
        Ok(Self {
            version: payload[1],
            kind: payload[3],
            class: payload[5],
            binding: payload[7..39].try_into().map_err(|_| Error::Format)?,
            sequence: u64::from_le_bytes(payload[40..48].try_into().map_err(|_| Error::Format)?),
            plaintext: u64::from_le_bytes(payload[49..57].try_into().map_err(|_| Error::Format)?),
            zstd_len: u32::from_le_bytes(payload[58..].try_into().map_err(|_| Error::Format)?),
        })
    }
}

/// The caller may construct this only from the *verified* identity handshake.
/// Both complete `PeerIds`, the network, full session key hash and mandatory
/// TLS/QUIC binding enter the directional record authority. No `ConnectionId` or
/// compact session disambiguator is used as a security identity.
#[derive(Clone, Debug)]
pub(in crate::peer) struct Binding {
    pub(in crate::peer) incoming: [u8; 32],
    pub(in crate::peer) outgoing: [u8; 32],
}
impl Binding {
    pub(in crate::peer) fn verified(
        network: &iroha_data_model::NetworkId,
        local: &PeerId,
        remote: &PeerId,
        session: [u8; 32],
        transport: TransportBinding,
        incoming_geometry: [u8; 32],
        outgoing_geometry: [u8; 32],
    ) -> Result<Self, Error> {
        fn direction(
            network: &iroha_data_model::NetworkId,
            sender: &PeerId,
            receiver: &PeerId,
            session: [u8; 32],
            transport: TransportBinding,
            geometry: [u8; 32],
        ) -> Result<[u8; 32], Error> {
            let bytes = ncore::to_bytes(&(
                b"iroha:p2p:receive-credit-binding:v1|".to_vec(),
                *network,
                sender.clone(),
                receiver.clone(),
                session,
                transport,
                geometry,
                RECORD_VERSION,
            ))
            .map_err(Error::NoritoCodec)?;
            Ok(iroha_crypto::Hash::new(&bytes).into())
        }
        if local == remote {
            return Err(Error::Format);
        }
        let _layout = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
        Ok(Self {
            incoming: direction(
                network,
                remote,
                local,
                session,
                transport,
                incoming_geometry,
            )?,
            outgoing: direction(
                network,
                local,
                remote,
                session,
                transport,
                outgoing_geometry,
            )?,
        })
    }
}

/// Header bytes are authenticated verbatim. Control records authenticate an
/// empty payload, so they never need an application grant to release capacity.
/// A plaintext Data header transfers an already exact bounded grant solely for
/// payload allocation. Its tag must verify before canonical application decoding
/// or delivery. Request/Grant ledger mutations require a verified empty-body tag.
/// A failed tag fences the unique reader; there is no early grant reuse.
#[cfg(test)]
pub(in crate::peer) fn seal<E: Enc>(
    crypto: &cryptographer::Cryptographer<E>,
    header: &Header,
    plaintext: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let record = seal_record(crypto, header, plaintext)?;
    let header_len = header_len_prefix(&record)?;
    let ciphertext = record[4 + header_len..].to_vec();
    let mut encoded = record;
    encoded.truncate(4 + header_len);
    encoded.drain(..4);
    Ok((encoded, ciphertext))
}
/// A record with the plaintext already in its final position. Only sealing
/// fills the nonce and tag slots and transfers the buffer to the writer.
pub(super) struct PreparedRecord {
    bytes: Vec<u8>,
    sealed_start: usize,
    /// Cleared canonical storage held under this record's two-body charge.
    pub(super) spare_raw: Vec<u8>,
}
impl PreparedRecord {
    /// Encode the requested message behind its Data header before the grant.
    pub(super) fn data<E: Enc>(
        request: Header,
        layout: &ncore::FixedFrameLayout<Header>,
        payload: &impl Pload,
        topic: crate::network::message::Topic,
        compression_level: Option<i32>,
        (recycled, spare_raw): (Vec<u8>, Vec<u8>),
        keep_raw: bool,
    ) -> Result<Self, Error> {
        let header = request.with_kind(Kind::Data);
        let length = usize::try_from(request.plaintext).map_err(|_| Error::FrameTooLarge)?;
        // A flushed raw allocation includes the envelope. Compressed
        // allocations always fit within the canonical length. Only reuse
        // storage, never the previous prefix, body, nonce or tag.
        let (raw, packed) = if recycled.capacity() > length {
            (recycled, Vec::new())
        } else {
            (spare_raw, recycled)
        };
        let compression = compression_level
            .filter(|_| topic == crate::network::message::Topic::TxGossip)
            .map(|level| (level, packed, keep_raw));
        Self::new::<E>(header, layout, length, raw, compression, |out, prefix| {
            run::receive_credit_encode_with_prefix(payload, out, prefix)
        })
    }

    pub(super) fn new<E: Enc>(
        mut header: Header,
        layout: &ncore::FixedFrameLayout<Header>,
        plaintext_len: usize,
        mut bytes: Vec<u8>,
        compression: Option<(i32, Vec<u8>, bool)>,
        encode: impl FnOnce(&mut Vec<u8>, &[u8]) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        let expected = header.body_len()?;
        if plaintext_len != expected || encrypted_len::<E>(0)? > MAX_CRYPTO_OVERHEAD {
            return Err(Error::Format);
        }
        let header_len = layout.frame_len();
        if header_len > HEADER_CAP {
            return Err(Error::FrameTooLarge);
        }
        let sealed_start = 4 + header_len;
        let headroom = sealed_start + core::mem::size_of::<aead::Nonce<E>>();
        let total = sealed_start
            .checked_add(encrypted_len::<E>(plaintext_len)?)
            .ok_or(Error::FrameTooLarge)?;
        bytes.clear();
        bytes
            .try_reserve_exact(total)
            .map_err(|_| Error::FrameTooLarge)?;
        // Compression may replace the body and its allocation. Leave room
        // for the fixed prefix but checksum only the final header.
        encode(&mut bytes, &[0_u8; ENVELOPE_BYTES][..headroom])?;
        if bytes.len() != headroom + plaintext_len {
            return Err(Error::Format);
        }
        bytes.resize(total, 0);
        let mut record = Self {
            bytes,
            sealed_start,
            spare_raw: Vec::new(),
        };
        if let Some((level, packed, keep_raw)) = compression {
            record.try_pack::<E>(&mut header, plaintext_len, level, packed, keep_raw)?;
        }
        let prefix = &mut record.bytes[..sealed_start];
        prefix[..4].copy_from_slice(
            &u32::try_from(header_len)
                .map_err(|_| Error::Format)?
                .to_be_bytes(),
        );
        if header.write_into(layout, &mut prefix[4..])? != header_len {
            return Err(Error::Format);
        }
        Ok(record)
    }

    /// Keep the raw body unless a bounded frame saves at least one eighth.
    fn try_pack<E: Enc>(
        &mut self,
        header: &mut Header,
        length: usize,
        level: i32,
        mut packed: Vec<u8>,
        keep_raw: bool,
    ) -> Result<(), Error> {
        let Some(limit) = compressed_limit(length) else {
            return Ok(());
        };
        let start = self.sealed_start + core::mem::size_of::<aead::Nonce<E>>();
        let canonical = &self.bytes[start..start + length];
        if !has_repetition(canonical) {
            return Ok(());
        }

        // Compress directly into the second buffer's final wire position.
        // The required savings pay for its prefix, nonce and tag, so the
        // two buffers together still fit 2 * length + ENVELOPE_BYTES.
        let capacity = self.sealed_start + encrypted_len::<E>(limit)?;
        packed.clear();
        if capacity > length || packed.try_reserve_exact(capacity).is_err() {
            return Ok(());
        }
        packed.resize(start, 0);
        let mut destination = std::io::Cursor::new(&mut packed);
        destination.set_position(start as u64);
        let Some(mut codec) = ENCODER.take().or_else(zstd_safe::CCtx::try_create) else {
            return Ok(());
        };
        use zstd_safe::CParameter;
        if codec
            .set_parameter(CParameter::CompressionLevel(level))
            .is_err()
            // A 1,024-entry table limits setup work per independent fast
            // frame. Below 128 KiB, skip short matches in this smaller table.
            || (level < 0 && codec.set_parameter(CParameter::HashLog(10)).is_err())
            || (level < 0
                && length < BULK_LOW_MIN
                && codec.set_parameter(CParameter::MinMatch(6)).is_err())
        {
            return Ok(());
        }
        let Ok(n) = codec.compress2(&mut destination, canonical) else {
            return Ok(());
        };
        if n > limit {
            return Ok(());
        }

        if codec.sizeof() <= MAX_ENCODER_WORKSPACE
            && codec
                .reset(zstd_safe::ResetDirective::SessionAndParameters)
                .is_ok()
        {
            ENCODER.set(Some(codec));
        }
        header.zstd_len = u32::try_from(n).map_err(|_| Error::FrameTooLarge)?;
        if header.body_len()? != n || packed.len() != start + n {
            return Err(Error::Format);
        }
        packed.resize(self.sealed_start + encrypted_len::<E>(n)?, 0);
        // The writer may keep the cleared canonical allocation for a
        // matching successor, including one arriving during the write.
        // Both allocations remain under one lease through the flush.
        if keep_raw {
            self.bytes.clear();
            self.spare_raw = core::mem::take(&mut self.bytes);
        }
        self.bytes = packed;
        Ok(())
    }

    pub(super) fn seal<E: Enc>(
        mut self,
        crypto: &cryptographer::Cryptographer<E>,
    ) -> Result<Vec<u8>, Error> {
        let (header, body) = self.bytes.split_at_mut(self.sealed_start);
        with_aad(&header[4..], |aad| {
            crypto.encryptor.encrypt_easy_in_place(aad, body)
        })?;
        Ok(self.bytes)
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Fill a single bounded write with independently authenticated controls.
/// Each empty body has its own nonce, tag and associated header.
pub(super) fn seal_controls<E: Enc>(
    crypto: &cryptographer::Cryptographer<E>,
    layout: &ncore::FixedFrameLayout<Header>,
    headers: &[Header],
    mut bytes: Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let header_len = layout.frame_len();
    let overhead = encrypted_len::<E>(0)?;
    if headers.is_empty() || header_len > HEADER_CAP || overhead > MAX_CRYPTO_OVERHEAD {
        return Err(Error::Format);
    }
    let width = 4 + header_len + overhead;
    if headers.len() > ENVELOPE_BYTES / width {
        return Err(Error::FrameTooLarge);
    }
    // Reuse only the allocation. Clear the old extent and initialize each
    // slot again, including the space for its fresh nonce and tag.
    bytes.clear();
    let total = width * headers.len();
    bytes
        .try_reserve_exact(total)
        .map_err(|_| Error::FrameTooLarge)?;
    bytes.resize(total, 0);
    let prefix = u32::try_from(header_len)
        .map_err(|_| Error::FrameTooLarge)?
        .to_be_bytes();
    for (slot, header) in bytes.chunks_exact_mut(width).zip(headers) {
        let (head, body) = slot.split_at_mut(4 + header_len);
        head[..4].copy_from_slice(&prefix);
        if header.body_len()? != 0 || header.write_into(layout, &mut head[4..])? != header_len {
            return Err(Error::Format);
        }
        with_aad(&head[4..], |aad| {
            crypto.encryptor.encrypt_easy_in_place(aad, body)
        })?;
    }
    Ok(bytes)
}

/// Seal pre-encoded test or benchmark bodies.
#[cfg(any(test, feature = "bench"))]
pub(in crate::peer) fn seal_record<E: Enc>(
    crypto: &cryptographer::Cryptographer<E>,
    header: &Header,
    plaintext: &[u8],
) -> Result<Vec<u8>, Error> {
    PreparedRecord::new::<E>(
        *header,
        &Header::layout()?,
        plaintext.len(),
        Vec::new(),
        None,
        |out, prefix| {
            out.extend_from_slice(prefix);
            out.extend_from_slice(plaintext);
            Ok(())
        },
    )?
    .seal(crypto)
}
/// Expand one authenticated, dictionary-free frame. The destination is
/// sized by the original grant, never by an embedded zstd length or window.
pub(super) fn expand_gossip<'a>(
    packed: &[u8],
    length: usize,
    align: usize,
    scratch: &'a mut Vec<u8>,
) -> Result<&'a [u8], Error> {
    if packed.len() > compressed_limit(length).ok_or(Error::Format)?
        || !packed.starts_with(&zstd_safe::MAGICNUMBER.to_le_bytes())
        || zstd_safe::get_dict_id_from_frame(packed).is_some()
        || zstd_safe::get_frame_content_size(packed).ok().flatten() != Some(length as u64)
        || zstd_safe::find_frame_compressed_size(packed) != Ok(packed.len())
    {
        return Err(Error::Format);
    }
    // A Vec destination lets zstd initialize the output directly. Only
    // expose its full capacity when it matches the grant exactly and the
    // allocation already satisfies the archive's alignment.
    scratch.clear();
    if scratch.capacity() < length {
        *scratch = Vec::new();
        scratch
            .try_reserve_exact(length)
            .map_err(|_| Error::FrameTooLarge)?;
    }
    let mut offset = stream::aligned_body_start(scratch, 0, align);
    if scratch.capacity() == length && offset == 0 {
        decompress_gossip(scratch, packed, length)?;
        if scratch.len() != length {
            return Err(Error::Format);
        }
        return Ok(scratch);
    }
    // Drop an unaligned allocation before reserving padded space. The
    // grant covers one scratch buffer, including its alignment padding.
    if scratch.capacity() < offset + length {
        *scratch = Vec::new();
        scratch
            .try_reserve_exact(length + align - 1)
            .map_err(|_| Error::FrameTooLarge)?;
        offset = stream::aligned_body_start(scratch, 0, align);
    }
    // An oversized destination must still expose only the granted length.
    scratch.resize(offset + length, 0);
    let frame = &mut scratch[offset..];
    decompress_gossip(frame, packed, length)?;
    Ok(frame)
}

/// Expand exactly one frame. Discard the workspace after a native error
/// or an unexpected output length, even if the next frame is on this thread.
fn decompress_gossip<B: zstd_safe::WriteBuf + ?Sized>(
    frame: &mut B,
    packed: &[u8],
    length: usize,
) -> Result<(), Error> {
    let mut codec = DECODER
        .take()
        .or_else(zstd_safe::DCtx::try_create)
        .ok_or(Error::Format)?;
    if codec.decompress(frame, packed) != Ok(length) {
        return Err(Error::Format);
    }
    if codec.sizeof() <= MAX_DECODER_WORKSPACE
        && codec
            .reset(zstd_safe::ResetDirective::SessionAndParameters)
            .is_ok()
    {
        DECODER.set(Some(codec));
    }
    Ok(())
}
/// Length of the header carried by a sealed record.
#[cfg(test)]
fn header_len_prefix(record: &[u8]) -> Result<usize, Error> {
    let prefix: [u8; 4] = record
        .get(..4)
        .ok_or(Error::Format)?
        .try_into()
        .map_err(|_| Error::Format)?;
    Ok(u32::from_be_bytes(prefix) as usize)
}
/// Run `f` with the record AAD (`domain || header bytes`) on the stack.
fn with_aad<R>(header_bytes: &[u8], f: impl FnOnce(&[u8]) -> R) -> R {
    let mut aad = [0_u8; AAD_DOMAIN.len() + HEADER_CAP];
    let header_bytes = &header_bytes[..header_bytes.len().min(HEADER_CAP)];
    let len = AAD_DOMAIN.len() + header_bytes.len();
    aad[..AAD_DOMAIN.len()].copy_from_slice(AAD_DOMAIN);
    aad[AAD_DOMAIN.len()..len].copy_from_slice(header_bytes);
    f(&aad[..len])
}
pub(in crate::peer) fn open<'a, E: Enc>(
    crypto: &cryptographer::Cryptographer<E>,
    header_bytes: &[u8],
    ciphertext: &'a mut [u8],
) -> Result<&'a mut [u8], Error> {
    if header_bytes.len() > HEADER_CAP {
        return Err(Error::Format);
    }
    with_aad(header_bytes, |aad| {
        crypto.encryptor.decrypt_easy_in_place(aad, ciphertext)
    })
    .map_err(Into::into)
}
pub(in crate::peer) fn encrypted_len<E: Enc>(plaintext: usize) -> Result<usize, Error> {
    plaintext
        .checked_add(core::mem::size_of::<aead::Nonce<E>>())
        .and_then(|n| n.checked_add(core::mem::size_of::<aead::Tag<E>>()))
        .ok_or(Error::FrameTooLarge)
}

#[cfg(test)]
mod header_tests {
    use super::*;

    #[test]
    fn run_controls_require_bounded_low_frames_and_usable_sequences() {
        let binding = [9; 32];
        for kind in [
            Kind::RequestRun,
            Kind::GrantPair,
            Kind::GrantRun,
            Kind::Return,
            Kind::Tail,
        ] {
            let header = Header::request(
                binding,
                Class::Low,
                u64::MAX - GOSSIP_RUN as u64,
                if kind == Kind::Tail {
                    SMALL_GOSSIP_MAX as usize
                } else {
                    GOSSIP_ADVANCE_MAX as usize
                },
            )
            .unwrap()
            .with_kind(kind);
            header.check(&binding).unwrap();
            assert_eq!(
                Header::decode(&norito::encode_canonical(&header).unwrap()).unwrap(),
                header
            );
            assert_eq!(header.body_len().unwrap(), 0);
            assert!(header.check(&[8; 32]).is_err());
            for bad in [
                Header {
                    class: Class::Safety.wire_code(),
                    ..header
                },
                Header {
                    plaintext: header.plaintext + 1,
                    ..header
                },
                Header {
                    sequence: u64::MAX,
                    ..header
                },
                Header {
                    zstd_len: 1,
                    ..header
                },
            ] {
                assert!(bad.check(&binding).is_err());
            }
            let final_slot = Header {
                sequence: u64::MAX - 1,
                ..header
            };
            assert_eq!(
                final_slot.check(&binding).is_ok(),
                matches!(kind, Kind::Return | Kind::Tail)
            );
            let near_end = Header {
                sequence: u64::MAX - 3,
                ..header
            };
            assert_eq!(near_end.check(&binding).is_err(), kind == Kind::GrantRun);
            let small = Header {
                plaintext: u64::from(GOSSIP_TAIL_MIN) - 1,
                ..header
            };
            assert_eq!(small.check(&binding).is_err(), kind == Kind::Tail);
        }
    }

    #[test]
    fn fixed_header_matches_derived_norito_in_every_ambient_layout() {
        let fixed = Header::layout().unwrap();
        let binding = std::array::from_fn(|i| u8::try_from(i).unwrap());
        let ping = Header::ping(binding, u64::MAX).unwrap();
        let request =
            Header::request(binding, Class::Low, 0x0102_0304_0506_0708, 0x8_7654).unwrap();
        let data = request.with_kind(Kind::Data);
        let compressed = Header {
            zstd_len: 0x1_2345,
            ..data
        };
        for header in [
            ping,
            ping.with_kind(Kind::Pong),
            request,
            request.with_kind(Kind::Grant),
            data,
            compressed,
            Header::request(binding, Class::Safety, 1, usize::MAX).unwrap(),
        ] {
            let canonical = header.bytes().unwrap();
            for layout in [
                ncore::WireLayout::Fixed,
                ncore::WireLayout::Compact,
                ncore::WireLayout::Dense,
            ] {
                let _flags = ncore::DecodeFlagsGuard::enter(layout.code());
                let mut out = [0xa5; HEADER_CAP];
                let len = header.write_into(&fixed, &mut out[1..]).unwrap();
                assert_eq!(&out[1..=len], canonical);
                assert_eq!(out[0], 0xa5);
                assert!(out[1 + len..].iter().all(|&b| b == 0xa5));
                assert_eq!(Header::decode(&out[1..=len]).unwrap(), header);
            }
        }
    }

    #[test]
    fn fixed_header_rejects_noncanonical_fields_even_with_valid_checksum() {
        let header = Header::ping([7; 32], 1).unwrap();
        let canonical = header.bytes().unwrap();
        let layout = Header::layout().unwrap();
        for index in [0, 2, 4, 6, 39, 48, 57] {
            let mut payload = layout.payload(&canonical).unwrap().to_vec();
            payload[index] |= 0x80;
            let mut frame = Vec::new();
            layout.write(&mut frame, &payload).unwrap();
            assert_eq!(layout.payload(&frame).unwrap(), payload);
            assert!(matches!(Header::decode(&frame), Err(Error::Format)));
        }
        for other in [ncore::WireLayout::Fixed, ncore::WireLayout::Dense] {
            let frame = norito::encode_canonical_with_layout(&header, other).unwrap();
            assert!(Header::decode(&frame).is_err());
        }
        for end in 0..canonical.len() {
            assert!(Header::decode(&canonical[..end]).is_err());
            let mut damaged = canonical.clone();
            damaged[end] ^= 1;
            assert!(Header::decode(&damaged).is_err());
        }
        let mut short = vec![0xa5; canonical.len() - 1];
        assert!(matches!(
            header.write_into(&layout, &mut short),
            Err(Error::FrameTooLarge)
        ));
        assert!(short.iter().all(|&b| b == 0xa5));
    }
}

#[cfg(test)]
mod gossip_tests {
    //! Public transaction record coding, bounds and exact delivery accounting.

    use super::{
        super::tests::{crypto, peer, pool_with_maximum, used},
        *,
    };
    use crate::network::message::Topic;
    use iroha_crypto::encryption::ChaCha20Poly1305 as Cipher;
    use rand::{Rng, SeedableRng, rngs::StdRng};

    #[test]
    fn repetition_threshold_counts_exact_matches_across_stripes() {
        for length in [4096, 65_827, GOSSIP_ZSTD_LIMITS[1] as usize] {
            let mut frame = vec![0_u8; length];
            let stride = length / 4;
            // Distinct nonzero words collide in the table without matching.
            for (index, stripe) in frame.chunks_exact_mut(stride).take(4).enumerate() {
                for (i, word) in stripe[..1024].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *word = u32::try_from(index * 256 + i + 1).unwrap().to_le_bytes();
                }
            }
            assert!(!has_repetition(&frame));
            // Eight adjacent repeats per stripe, then a ninth in the last
            // stripe. Hits 32 and 33 land in the same eight-word group.
            for hit in 0..33 {
                let stripe = (hit / 8).min(3);
                let start = stripe * stride + (hit - stripe * 8) * 4;
                frame.copy_within(start..start + 4, start + 4);
                assert_eq!(has_repetition(&frame), hit + 1 >= 32, "{length} {hit}");
            }
        }
    }

    fn prepared(payload: &Vec<u8>, topic: Topic) -> (Header, PreparedRecord, Vec<u8>) {
        prepared_on_path(payload, topic, GossipPath::Unknown)
    }

    fn prepared_on_path(
        payload: &Vec<u8>,
        topic: Topic,
        path: GossipPath,
    ) -> (Header, PreparedRecord, Vec<u8>) {
        let canonical = norito::encode_canonical(payload).unwrap();
        let class = Class::ordinary_for_topic(topic);
        let request = Header::request([5; 32], class, 1, canonical.len()).unwrap();
        let record = PreparedRecord::data::<Cipher>(
            request,
            &Header::layout().unwrap(),
            payload,
            topic,
            path.level(canonical.len()),
            (Vec::new(), Vec::new()),
            false,
        )
        .unwrap();
        let length = header_len_prefix(record.bytes()).unwrap();
        let data = Header::decode(&record.bytes()[4..4 + length]).unwrap();
        assert_eq!(data.plaintext, request.plaintext);
        assert_eq!(
            record.bytes().len(),
            4 + length + encrypted_len::<Cipher>(data.body_len().unwrap()).unwrap()
        );
        (data, record, canonical)
    }

    #[test]
    fn compressed_length_is_authenticated_and_canonical_bytes_survive_alignment() {
        let cipher = crypto();
        let payload = (0..=u8::MAX).cycle().take(64 * 1024).collect();
        let (data, record, canonical) = prepared(&payload, Topic::TxGossip);
        assert!(data.zstd_len > 0);
        let allocation = record.bytes().as_ptr();
        let mut sealed = record.seal(&cipher).unwrap();
        assert_eq!(sealed.as_ptr(), allocation);
        let len = header_len_prefix(&sealed).unwrap();
        let (prefix, body) = sealed.split_at_mut(4 + len);
        let mut tampered = data;
        tampered.zstd_len += 1;
        assert!(open(&cipher, &tampered.bytes().unwrap(), &mut body.to_vec()).is_err());
        let packed = open(&cipher, &prefix[4..], body).unwrap();
        assert_eq!(packed.len(), data.zstd_len as usize);
        for alignment in [1, 8, 64, 512] {
            let mut scratch = Vec::new();
            let frame = expand_gossip(packed, canonical.len(), alignment, &mut scratch).unwrap();
            assert_eq!(frame.as_ptr() as usize % alignment, 0);
            assert_eq!(frame, canonical);
            assert!(scratch.len() <= canonical.len() + ENVELOPE_BYTES);
        }
    }

    fn assert_prepared_bytes(record: &PreparedRecord, header: Header, body: &[u8]) {
        let encoded = header.bytes().unwrap();
        let mut expected = u32::try_from(encoded.len()).unwrap().to_be_bytes().to_vec();
        expected.extend_from_slice(&encoded);
        let start = expected.len();
        expected.resize(start + core::mem::size_of::<aead::Nonce<Cipher>>(), 0);
        expected.extend_from_slice(body);
        expected.resize(start + encrypted_len::<Cipher>(body.len()).unwrap(), 0);
        assert_eq!(record.bytes(), expected);
    }

    #[test]
    fn small_and_failed_compression_records_preserve_wire_bytes() {
        let mut opaque = vec![0; 64 * 1024];
        StdRng::from_seed([57; 32]).fill_bytes(&mut opaque[256..]);
        for payload in [vec![7; 4096], opaque] {
            let (data, record, canonical) = prepared(&payload, Topic::TxGossip);
            assert!(has_repetition(&canonical));
            let expected = Header::request([5; 32], Class::Low, 1, canonical.len())
                .unwrap()
                .with_kind(Kind::Data);
            assert_eq!(data, expected);
            assert_prepared_bytes(&record, expected, &canonical);
        }
    }

    #[test]
    fn compressed_records_fit_the_second_buffer_and_preserve_wire_bytes() {
        let cipher = crypto();
        for (size, path, level, hash_log) in [
            (4096, GossipPath::Delayed, 1, None),
            (64 * 1024, GossipPath::Unknown, -7, Some(10)),
            (64 * 1024, GossipPath::Delayed, 1, None),
            (128 * 1024, GossipPath::Delayed, -7, Some(10)),
            (256 * 1024, GossipPath::Unknown, -7, Some(10)),
        ] {
            // A partly opaque frame exercises both the output bound and a
            // nontrivial compressed body behind the fixed header.
            let mut payload = vec![0; size];
            StdRng::from_seed([54; 32]).fill_bytes(&mut payload[size / 4..]);
            let (header, record, canonical) = prepared_on_path(&payload, Topic::TxGossip, path);
            let mut expected = Vec::with_capacity(compressed_limit(canonical.len()).unwrap());
            let mut reference = zstd::bulk::Compressor::new(level).unwrap();
            if let Some(hash_log) = hash_log {
                reference
                    .set_parameter(zstd_safe::CParameter::HashLog(hash_log))
                    .unwrap();
                if size == 64 * 1024 {
                    reference
                        .set_parameter(zstd_safe::CParameter::MinMatch(6))
                        .unwrap();
                }
            }
            reference
                .compress_to_buffer(&canonical, &mut expected)
                .unwrap();
            let mut expected_header = Header::request([5; 32], Class::Low, 1, canonical.len())
                .unwrap()
                .with_kind(Kind::Data);
            expected_header.zstd_len = u32::try_from(expected.len()).unwrap();
            assert_eq!(header, expected_header);
            assert_prepared_bytes(&record, expected_header, &expected);
            assert!(record.bytes.capacity() <= canonical.len());
            let allocation = record.bytes.as_ptr();
            let mut wire = record.seal(&cipher).unwrap();
            assert_eq!(allocation, wire.as_ptr());
            let start = 4 + header_len_prefix(&wire).unwrap();
            let (prefix, sealed) = wire.split_at_mut(start);
            assert_eq!(prefix[4..], header.bytes().unwrap());
            assert_eq!(open(&cipher, &prefix[4..], sealed).unwrap(), expected);
        }
    }

    #[test]
    fn codec_workspaces_are_bounded_and_failed_frames_do_not_recycle_them() {
        ENCODER.set(None);
        DECODER.set(None);
        let payload = vec![12; 64 * 1024];
        let (header, _, canonical) = prepared(&payload, Topic::TxGossip);
        assert_ne!(header.zstd_len, 0);
        let encoder = ENCODER.take().expect("small encoder fits");
        assert!(encoder.sizeof() <= MAX_ENCODER_WORKSPACE);
        ENCODER.set(Some(encoder));

        // Pass the repetition estimate but exceed the compression limit.
        let mut opaque = vec![0; payload.len()];
        StdRng::from_seed([57; 32]).fill_bytes(&mut opaque[256..]);
        assert!(has_repetition(&opaque));
        assert_eq!(prepared(&opaque, Topic::TxGossip).0.zstd_len, 0);
        assert!(ENCODER.take().is_none());

        let packed = zstd::bulk::compress(&canonical, 1).unwrap();
        let mut scratch = Vec::new();
        let length = canonical.len();
        assert_eq!(
            expand_gossip(&packed, length, 1, &mut scratch).unwrap(),
            canonical
        );
        let decoder = DECODER.take().expect("single-frame decoder fits");
        assert!(decoder.sizeof() <= MAX_DECODER_WORKSPACE);
        DECODER.set(Some(decoder));
        scratch.clear();
        assert!(decompress_gossip(&mut scratch, &packed, length - 1).is_err());
        assert!(DECODER.take().is_none());

        // A new frame and an oversized destination still expose only its grant.
        let other = vec![97; 8192];
        let packed = zstd::bulk::compress(&other, 1).unwrap();
        assert_eq!(
            expand_gossip(&packed, other.len(), 8, &mut scratch).unwrap(),
            other
        );
        assert!(DECODER.take().is_some());
    }

    #[test]
    fn expansion_reuses_the_granted_scratch_and_exposes_only_the_frame() {
        let body = vec![37; 64 * 1024];
        let packed = zstd::bulk::compress(&body, 1).unwrap();
        for (alignment, extra) in [(1, 0), (8, 64), (512, 511)] {
            let mut scratch = vec![0xAA; body.len() + extra];
            let allocation = scratch.as_ptr();
            let frame = expand_gossip(&packed, body.len(), alignment, &mut scratch).unwrap();
            assert_eq!(frame.as_ptr() as usize % alignment, 0);
            assert_eq!(frame, body);
            assert_eq!(scratch.as_ptr(), allocation);
            assert_eq!(scratch.capacity(), body.len() + extra);
        }
        let mut small = vec![0; 10];
        let frame = expand_gossip(&packed, body.len(), 512, &mut small).unwrap();
        assert_eq!(frame.as_ptr() as usize % 512, 0);
        assert_eq!(frame, body);
        assert!(small.capacity() <= body.len() + 511);
    }

    #[test]
    fn opaque_small_restricted_and_non_gossip_records_stay_raw() {
        let mut opaque = vec![0; 64 * 1024];
        StdRng::from_seed([33; 32]).fill_bytes(&mut opaque);
        assert!(!has_repetition(&opaque));
        assert_eq!(prepared(&opaque, Topic::TxGossip).0.zstd_len, 0);
        // Repetitions in the sample can overpredict savings. The measured
        // minimum still governs the final choice of representation.
        opaque[..256].fill(0);
        assert!(has_repetition(&opaque));
        assert_eq!(prepared(&opaque, Topic::TxGossip).0.zstd_len, 0);
        assert_eq!(prepared(&vec![0; 4096], Topic::TxGossip).0.zstd_len, 0);
        let payload = vec![0; 32 * 1024];
        for topic in [
            Topic::TxGossipRestricted,
            Topic::Control,
            Topic::Connect,
            Topic::ConsensusPayload,
            Topic::BlockSync,
            Topic::Health,
        ] {
            let (data, record, canonical) = prepared(&payload, topic);
            assert_eq!(data.zstd_len, 0);
            let cipher = crypto();
            let mut wire = record.seal(&cipher).unwrap();
            let start = 4 + header_len_prefix(&wire).unwrap();
            assert_eq!(
                open(&cipher, &data.bytes().unwrap(), &mut wire[start..]).unwrap(),
                canonical
            );
        }
    }

    #[test]
    fn delayed_path_compresses_only_eligible_small_public_messages() {
        let payload = vec![0; 4096];
        let (data, record, canonical) =
            prepared_on_path(&payload, Topic::TxGossip, GossipPath::Delayed);
        assert!(data.zstd_len > 0);
        let cipher = crypto();
        let mut wire = record.seal(&cipher).unwrap();
        let start = 4 + header_len_prefix(&wire).unwrap();
        let packed = open(&cipher, &data.bytes().unwrap(), &mut wire[start..]).unwrap();
        let mut scratch = Vec::new();
        assert_eq!(
            expand_gossip(packed, canonical.len(), 8, &mut scratch).unwrap(),
            canonical
        );
        for topic in [Topic::TxGossipRestricted, Topic::Health, Topic::Consensus] {
            assert_eq!(
                prepared_on_path(&payload, topic, GossipPath::Delayed)
                    .0
                    .zstd_len,
                0
            );
        }
        let mut opaque = vec![0; 4096];
        StdRng::from_seed([37; 32]).fill_bytes(&mut opaque);
        assert!(!has_repetition(&opaque));
        assert_eq!(
            prepared_on_path(&opaque, Topic::TxGossip, GossipPath::Delayed)
                .0
                .zstd_len,
            0
        );
        assert_eq!(
            prepared_on_path(&vec![0; 2048], Topic::TxGossip, GossipPath::Delayed)
                .0
                .zstd_len,
            0
        );
    }

    #[test]
    fn compression_thresholds_preserve_dense_medium_frames_on_delayed_paths() {
        for (length, normal, delayed) in [
            (4096, None, Some(1)),
            (16 * 1024 - 1, None, Some(1)),
            (16 * 1024, Some(1), Some(1)),
            (MEDIUM_LOW_MIN - 1, Some(1), Some(1)),
            (MEDIUM_LOW_MIN, Some(-7), Some(1)),
            (BULK_LOW_MIN - 1, Some(-7), Some(1)),
            (BULK_LOW_MIN, Some(-7), Some(-7)),
            (1024 * 1024, Some(-7), Some(-7)),
        ] {
            assert_eq!(GossipPath::Unknown.level(length), normal);
            assert_eq!(GossipPath::Delayed.level(length), delayed);
        }
    }

    #[test]
    fn medium_public_gossip_uses_fast_matching_from_the_first_post() {
        let large = 64 * 1024;
        let payload = (0..=u8::MAX).cycle().take(large).collect();
        let (data, record, canonical) =
            prepared_on_path(&payload, Topic::TxGossip, GossipPath::Unknown);
        assert!(data.zstd_len > 0);
        let cipher = crypto();
        let mut wire = record.seal(&cipher).unwrap();
        let start = 4 + header_len_prefix(&wire).unwrap();
        let packed = open(&cipher, &data.bytes().unwrap(), &mut wire[start..]).unwrap();
        let mut reference = zstd::bulk::Compressor::new(-7).unwrap();
        reference
            .set_parameter(zstd_safe::CParameter::HashLog(10))
            .unwrap();
        reference
            .set_parameter(zstd_safe::CParameter::MinMatch(6))
            .unwrap();
        assert_eq!(packed, reference.compress(&canonical).unwrap());
        let mut scratch = Vec::new();
        assert_eq!(
            expand_gossip(packed, canonical.len(), 8, &mut scratch).unwrap(),
            canonical
        );
    }

    #[test]
    fn compressed_extent_is_limited_to_low_data_and_exact_saving() {
        let [min, max] = GOSSIP_ZSTD_LIMITS.map(|n| n as usize);
        assert_eq!(compressed_limit(min - 1), None);
        assert_eq!(compressed_limit(max + 1), None);
        for size in [min, min + 1, max] {
            let mut header = Header::request([1; 32], Class::Low, 1, size)
                .unwrap()
                .with_kind(Kind::Data);
            let stored = 7 * size / 8;
            header.zstd_len = u32::try_from(stored).unwrap();
            header.check(&[1; 32]).unwrap();
            assert_eq!(header.body_len().unwrap(), stored);
            for kind in [Kind::Request, Kind::Grant, Kind::Ping, Kind::Pong] {
                assert!(header.with_kind(kind).check(&[1; 32]).is_err());
            }
            header.zstd_len += 1;
            assert!(header.check(&[1; 32]).is_err());
        }
        for class in Class::ALL.into_iter().filter(|&c| c != Class::Low) {
            let mut header = Header::request([1; 32], class, 1, min)
                .unwrap()
                .with_kind(Kind::Data);
            header.zstd_len = 1024;
            assert!(header.check(&[1; 32]).is_err());
        }
    }

    #[test]
    fn one_standard_frame_must_declare_and_produce_the_granted_size() {
        let size = 32 * 1024;
        let body = vec![0; size];
        let packed = zstd::bulk::compress(&body, 1).unwrap();
        let mut codec = zstd::bulk::Compressor::new(1).unwrap();
        codec
            .set_parameter(zstd_safe::CParameter::ContentSizeFlag(false))
            .unwrap();
        let unknown_size = codec.compress(&body).unwrap();
        assert_eq!(
            zstd_safe::get_frame_content_size(&unknown_size).unwrap(),
            None
        );
        let mut scratch = Vec::new();
        for invalid in [
            &packed[..packed.len() - 1],
            &unknown_size,
            &[packed.clone(), packed.clone()].concat(),
            &[packed.clone(), vec![0]].concat(),
            &[0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0],
        ] {
            assert!(expand_gossip(invalid, size, 8, &mut scratch).is_err());
        }
        assert!(expand_gossip(&packed, size + 1, 8, &mut scratch).is_err());
        assert!(expand_gossip(&packed, size - 1, 8, &mut scratch).is_err());
        assert!(scratch.is_empty());
        assert_eq!(scratch.capacity(), 0);
        // Corrupt only the checksum. The length checks still pass, so this
        // case exercises rejection after the decoder writes to scratch.
        codec
            .set_parameter(zstd_safe::CParameter::ContentSizeFlag(true))
            .unwrap();
        codec
            .set_parameter(zstd_safe::CParameter::ChecksumFlag(true))
            .unwrap();
        let mut corrupt = codec.compress(&body).unwrap();
        *corrupt.last_mut().unwrap() ^= 1;
        assert_eq!(
            zstd_safe::find_frame_compressed_size(&corrupt),
            Ok(corrupt.len())
        );
        assert_eq!(expand_gossip(&packed, size, 8, &mut scratch).unwrap(), body);
        scratch = Vec::new();
        assert!(expand_gossip(&corrupt, size, 8, &mut scratch).is_err());
        assert!(DECODER.take().is_none());
        // The codec initializes the Vec's length only on success. Capacity
        // confirms this frame reached expansion after passing the size checks.
        assert!(scratch.capacity() >= size);
    }

    #[test]
    fn compressed_header_spends_one_full_grant_and_never_borrows_another_topic() {
        use crate::network::admission_class_tests::AdmissionFixture;

        let size = 24 * 1024;
        let pool = pool_with_maximum(6, size);
        let mut ledger = Ledger::new(pool.bind(peer(92).id()).unwrap());
        let request = Header::request([7; 32], Class::Low, 1, size).unwrap();
        ledger.request(request).unwrap();
        let mut data = ledger.next_grant().unwrap().unwrap().with_kind(Kind::Data);
        data.zstd_len = 100;
        let mut wrong = data;
        wrong.plaintext -= 1;
        assert!(ledger.consume(&wrong).is_err());
        wrong = data;
        wrong.zstd_len = u32::MAX;
        assert!(ledger.consume(&wrong).is_err());
        let reservation = ledger.consume(&data).unwrap();
        assert_eq!(reservation.plaintext, size);
        assert!(ledger.consume(&data).is_err());
        for budget in [
            &pool.frames.low,
            &pool.frames.low_decode_scratch,
            &pool.dispatch.low,
        ] {
            assert_eq!(used(budget), size + ENVELOPE_BYTES);
        }
        drop(reservation);
        assert_eq!(used(&pool.frames.low_decode_scratch), 0);
        let caps = crate::network::TopicFrameCaps::uniform(size);
        let health = norito::encode_canonical(&AdmissionFixture::Low(1)).unwrap();
        assert!(
            run::receive_credit_decode::<AdmissionFixture>(&health, Class::Low, caps, None).is_ok()
        );
        assert!(
            run::receive_credit_decode::<AdmissionFixture>(
                &health,
                Class::Low,
                caps,
                Some(Topic::TxGossip)
            )
            .is_err()
        );
    }
}
