//! Canonical compact Norito frames for the isolated KAGEMUSHA PQ experiment.
//!
//! Payment and Credit share a fixed transfer schema. Other stages have twelve
//! slots. Only the first `count` slots may contain data. Neither schema lets a
//! peer choose how many byte vectors the decoder creates.

use anyhow::{Result, ensure};
use norito::{
    DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize,
    core::{WireLayout, WireLayoutGuard, to_bytes_bounded},
};

use crate::auth::Domain;

const VERSION: u8 = 1;
const MAX_FIELDS: usize = 12;
const MAX_FIELD_BYTES: usize = 1 << 20;
pub(crate) const MAX_FRAME_BYTES: usize = 2 << 20;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::EnvelopeV1")]
struct EnvelopeV1 {
    version: u8,
    stage: u8,
    count: u8,
    slots: [Vec<u8>; MAX_FIELDS],
}

// The borrowed projection streams each proof directly into the bounded frame.
// Norito gives &[u8] and Vec<u8> identical byte-count and raw-byte encodings.
#[derive(NoritoSchema, NoritoSerialize)]
#[norito_schema(
    name = "iroha::kagemusha_pq::EnvelopeRefV1",
    frame = "iroha::kagemusha_pq::EnvelopeV1"
)]
struct EnvelopeRefV1<'a> {
    version: u8,
    stage: u8,
    count: u8,
    slots: [&'a [u8]; MAX_FIELDS],
}

fn stage(domain: Domain) -> u8 {
    match domain {
        Domain::Grant => 1,
        Domain::Request => 2,
        Domain::Payment => 3,
        Domain::Credit => 4,
        Domain::Redemption => 5,
        Domain::OwnerPrefix => 6,
        Domain::Delegation => 7,
    }
}

// No slot count, spare vectors, mask length or signature length on this path.
// The role comes from the caller, never from a peer-selected schema.
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::TransferFrameV1")]
pub(crate) struct TransferFrameV1 {
    version: u8,
    stage: u8,
    pub(crate) occupied: u32,
    pub(crate) transcript: Vec<u8>,
    pub(crate) heads: Vec<u8>,
    pub(crate) openings: Vec<u8>,
    pub(crate) signature: [u8; 3309],
}

impl TransferFrameV1 {
    fn check(&self, domain: Domain, proof_limit: usize) -> Result<()> {
        ensure!(
            matches!(domain, Domain::Payment | Domain::Credit)
                && self.version == VERSION
                && self.stage == stage(domain),
            "invalid transfer role or version"
        );
        let limit = proof_limit.min(MAX_FIELD_BYTES);
        ensure!(
            (1..=limit).contains(&self.transcript.len())
                && (1..=limit).contains(&self.openings.len())
                && (1..=32 * crate::history::COUNT).contains(&self.heads.len())
                && self.heads.len().is_multiple_of(32),
            "invalid transfer field length"
        );
        Ok(())
    }

    pub(crate) fn pack(
        domain: Domain,
        occupied: u32,
        transcript: Vec<u8>,
        heads: Vec<u8>,
        openings: Vec<u8>,
        signature: &[u8],
    ) -> Result<Vec<u8>> {
        let frame = Self {
            version: VERSION,
            stage: stage(domain),
            occupied,
            transcript,
            heads,
            openings,
            signature: signature.try_into()?,
        };
        frame.check(domain, MAX_FIELD_BYTES)?;
        let _layout = WireLayoutGuard::enter(WireLayout::Compact);
        Ok(to_bytes_bounded(&frame, MAX_FRAME_BYTES)?)
    }

    pub(crate) fn unpack(domain: Domain, bytes: &[u8], proof_limit: usize) -> Result<Self> {
        let n = bytes.len();
        ensure!((1..=MAX_FRAME_BYTES).contains(&n), "PQ frame length");
        let largest = proof_limit.clamp(crate::approvals::SIZE, MAX_FIELD_BYTES);
        let budget = DecodeLimits::new(largest, n, n, 3 * n + 4096, 8);
        let frame: Self = norito::decode_canonical_with_limits(bytes, budget)?;
        frame.check(domain, proof_limit)?;
        Ok(frame)
    }
}

/// Encode nonempty fields under the fixed V1 stage and complete frame bound.
pub(crate) fn pack(domain: Domain, fields: &[&[u8]]) -> Result<Vec<u8>> {
    ensure!(
        !matches!(domain, Domain::Payment | Domain::Credit),
        "transfers require the transfer schema"
    );
    pack_slots(domain, fields)
}

// Negative fixtures deliberately label the wrong schema as a transfer.
#[cfg(test)]
pub(crate) fn wrong_schema(domain: Domain, fields: &[&[u8]]) -> Result<Vec<u8>> {
    assert!(matches!(domain, Domain::Payment | Domain::Credit));
    pack_slots(domain, fields)
}

fn pack_slots(domain: Domain, fields: &[&[u8]]) -> Result<Vec<u8>> {
    ensure!((1..=MAX_FIELDS).contains(&fields.len()), "PQ field count");
    ensure!(
        fields
            .iter()
            .all(|field| (1..=MAX_FIELD_BYTES).contains(&field.len())),
        "PQ field length"
    );
    let mut slots = [b"".as_slice(); MAX_FIELDS];
    slots[..fields.len()].copy_from_slice(fields);
    let envelope = EnvelopeRefV1 {
        version: VERSION,
        stage: stage(domain),
        count: u8::try_from(fields.len())?,
        slots,
    };
    let _layout = WireLayoutGuard::enter(WireLayout::Compact);
    Ok(to_bytes_bounded(&envelope, MAX_FRAME_BYTES)?)
}

/// Decode exactly one canonical frame with one inclusive maximum per expected field.
pub(crate) fn unpack(domain: Domain, bytes: &[u8], limits: &[usize]) -> Result<Vec<Vec<u8>>> {
    ensure!(
        !matches!(domain, Domain::Payment | Domain::Credit),
        "transfers require the transfer schema"
    );
    ensure!(
        (1..=MAX_FRAME_BYTES).contains(&bytes.len()),
        "PQ frame length"
    );
    ensure!((1..=MAX_FIELDS).contains(&limits.len()), "PQ field count");
    let largest = limits
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .min(MAX_FIELD_BYTES);
    // Only raw bytes are variable-length sequences. Bound each allocation and
    // their sum before decoding. Allow for the enclosing array's field prefix
    // and the decoder's temporary storage as well as the byte vectors.
    let budget = DecodeLimits::new(largest, bytes.len(), bytes.len(), 3 * bytes.len() + 4096, 8);
    let envelope: EnvelopeV1 = norito::decode_canonical_with_limits(bytes, budget)?;
    ensure!(envelope.version == VERSION, "PQ envelope version");
    ensure!(envelope.stage == stage(domain), "PQ envelope stage");
    ensure!(
        usize::from(envelope.count) == limits.len(),
        "PQ field count"
    );
    let (used, spare) = envelope.slots.split_at(limits.len());
    for (field, &limit) in used.iter().zip(limits) {
        ensure!(
            (1..=limit.min(MAX_FIELD_BYTES)).contains(&field.len()),
            "PQ field length"
        );
    }
    ensure!(spare.iter().all(Vec::is_empty), "unexpected PQ field");
    Ok(envelope.slots.into_iter().take(limits.len()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers_require_the_exact_role_layout_and_schema() -> Result<()> {
        let transcript = vec![1; 1624];
        let heads = vec![2; 96];
        let openings = vec![3; 75_536];
        let signature = [4; crate::approvals::SIZE];
        for (role, other, expected) in [
            (Domain::Payment, Domain::Credit, 3),
            (Domain::Credit, Domain::Payment, 4),
        ] {
            let encode = || {
                TransferFrameV1::pack(
                    role,
                    7,
                    transcript.clone(),
                    heads.clone(),
                    openings.clone(),
                    &signature,
                )
            };
            let frame = encode()?;
            let limit = openings.len();
            let mut f = TransferFrameV1::unpack(role, &frame, limit)?;
            assert_eq!((f.version, f.stage, f.occupied), (1, expected, 7));
            assert_eq!(f.transcript, transcript);
            assert_eq!(f.heads, heads);
            assert_eq!(f.openings, openings);
            assert_eq!(f.signature, signature);
            assert_eq!(norito::encode_canonical(&f)?, frame);
            assert!(TransferFrameV1::unpack(other, &frame, limit).is_err());
            assert!(TransferFrameV1::unpack(role, &frame, limit - 1).is_err());
            assert!(TransferFrameV1::unpack(role, &frame[..frame.len() - 1], limit).is_err());
            let mut trailing = frame.clone();
            trailing.push(0);
            assert!(TransferFrameV1::unpack(role, &trailing, limit).is_err());
            for layout in [WireLayout::Fixed, WireLayout::Dense] {
                let alternate = norito::encode_canonical_with_layout(&f, layout)?;
                assert!(TransferFrameV1::unpack(role, &alternate, limit).is_err());
                let _layout = WireLayoutGuard::enter(layout);
                assert_eq!(encode()?, frame);
            }
            // Compare identical fields under the other schema and reject it
            // even when its checksum, mask and stage are all correct.
            let mask = f.occupied.to_le_bytes();
            for bytes in [mask.as_slice(), &mask[..3]] {
                let fields: &[&[u8]] = &[&transcript, bytes, &heads, &openings, &signature];
                let slots = wrong_schema(role, fields)?;
                assert!(frame.len() < slots.len());
                assert!(pack(role, fields).is_err());
                assert!(unpack(role, &slots, &[limit; 5]).is_err());
                assert!(TransferFrameV1::unpack(role, &slots, limit).is_err());
                assert!(unpack(Domain::Request, &frame, &[limit; 5]).is_err());
            }
            f.version += 1;
            let alternate = norito::encode_canonical(&f)?;
            assert!(TransferFrameV1::unpack(role, &alternate, limit).is_err());
        }
        Ok(())
    }

    #[test]
    fn transfers_enforce_allocation_and_frame_limits() -> Result<()> {
        let sig = [5; crate::approvals::SIZE];
        let make = |role, t, h, o, s: &[u8]| {
            TransferFrameV1::pack(role, u32::MAX, vec![1; t], vec![2; h], vec![3; o], s)
        };
        let role = Domain::Payment;
        assert!(make(Domain::Request, 1, 32, 1, &sig).is_err());
        assert!(make(role, 1, 32, 1, &sig[1..]).is_err());
        for (t, h, o) in [
            (0, 32, 1),
            (1, 0, 1),
            (1, 31, 1),
            (1, 1056, 1),
            (1, 32, 0),
            (MAX_FIELD_BYTES + 1, 32, 1),
            (1, 32, MAX_FIELD_BYTES + 1),
            (MAX_FIELD_BYTES, 32, MAX_FIELD_BYTES),
        ] {
            assert!(make(role, t, h, o, &sig).is_err());
        }
        let frame = make(role, 1, 1024, MAX_FIELD_BYTES, &sig)?;
        let mut f = TransferFrameV1::unpack(role, &frame, MAX_FIELD_BYTES)?;
        f.openings.push(0);
        let oversized = norito::encode_canonical(&f)?;
        assert!(TransferFrameV1::unpack(role, &oversized, usize::MAX).is_err());
        assert!(TransferFrameV1::unpack(role, &vec![0; MAX_FRAME_BYTES + 1], usize::MAX).is_err());
        Ok(())
    }

    #[test]
    fn slot_roles_have_one_canonical_projection() -> Result<()> {
        let roles = [
            Domain::Grant,
            Domain::Request,
            Domain::Redemption,
            Domain::OwnerPrefix,
            Domain::Delegation,
        ];
        let proof = vec![0xa5; 300 * 1024];
        let fields: &[&[u8]] = &[b"id", &proof];
        for (index, domain) in roles.into_iter().enumerate() {
            let bytes = pack(domain, fields)?;
            assert!(bytes.len() < proof.len() + 256);
            let decoded: EnvelopeV1 = norito::decode_canonical(&bytes)?;
            assert_eq!(decoded.version, 1);
            assert_eq!(decoded.stage, [1, 2, 5, 6, 7][index]);
            assert_eq!(bytes, norito::encode_canonical(&decoded)?);
            let limits = [2, proof.len()];
            assert_eq!(unpack(domain, &bytes, &limits)?, fields);
            assert!(unpack(roles[(index + 1) % roles.len()], &bytes, &limits).is_err());
            assert!(unpack(domain, &bytes, &[1, proof.len()]).is_err());
            assert!(unpack(domain, &bytes, &[2, proof.len() - 1]).is_err());
        }
        Ok(())
    }

    #[test]
    fn exact_field_count_and_byte_bounds() -> Result<()> {
        let role = Domain::Request;
        let fields = [b"x".as_slice(); MAX_FIELDS];
        let bytes = pack(role, &fields)?;
        assert_eq!(unpack(role, &bytes, &[1; MAX_FIELDS])?, fields);
        assert!(pack(role, &[]).is_err());
        assert!(pack(role, &[b""]).is_err());
        assert!(pack(role, &[b"x".as_slice(); MAX_FIELDS + 1]).is_err());
        assert!(unpack(role, &bytes, &[]).is_err());
        assert!(unpack(role, &bytes, &[1; MAX_FIELDS - 1]).is_err());
        assert!(unpack(role, &bytes, &[1; MAX_FIELDS + 1]).is_err());
        let large = vec![7; MAX_FIELD_BYTES + 1];
        assert!(pack(role, &[&large]).is_err());
        let full = &large[..MAX_FIELD_BYTES];
        let bytes = pack(role, &[full])?;
        assert_eq!(unpack(role, &bytes, &[MAX_FIELD_BYTES])?[0], full);
        assert!(unpack(role, &bytes, &[MAX_FIELD_BYTES - 1]).is_err());
        Ok(())
    }

    #[test]
    fn complete_frame_cap_includes_norito_overhead() -> Result<()> {
        let role = Domain::Redemption;
        let full = vec![3; MAX_FIELD_BYTES];
        // Both element prefixes stay in the same compact length class.
        let near = &full[..MAX_FIELD_BYTES - 1024];
        let overhead = pack(role, &[&full, near])?.len() - full.len() - near.len();
        let second = MAX_FIELD_BYTES - overhead;
        let mut frame = pack(role, &[&full, &full[..second]])?;
        assert_eq!(frame.len(), MAX_FRAME_BYTES);
        assert_eq!(
            unpack(role, &frame, &[full.len(), second])?[1].len(),
            second
        );
        assert!(pack(role, &[&full, &full[..second + 1]]).is_err());
        frame.push(0);
        assert!(unpack(role, &frame, &[full.len(), second]).is_err());
        Ok(())
    }

    #[test]
    fn refuses_alternate_layout_truncation_suffix_and_corruption() -> Result<()> {
        let role = Domain::Request;
        let mut bytes = pack(role, &[b"abc"])?;
        let envelope: EnvelopeV1 = norito::decode_canonical(&bytes)?;
        for layout in [WireLayout::Fixed, WireLayout::Dense] {
            let alternate = norito::encode_canonical_with_layout(&envelope, layout)?;
            assert!(unpack(role, &alternate, &[3]).is_err());
            let _layout = WireLayoutGuard::enter(layout);
            assert_eq!(pack(role, &[b"abc"])?, bytes);
        }
        for end in 0..bytes.len() {
            assert!(unpack(role, &bytes[..end], &[3]).is_err());
        }
        bytes.push(0);
        assert!(unpack(role, &bytes, &[3]).is_err());
        bytes.pop();
        *bytes.last_mut().unwrap() ^= 1;
        assert!(unpack(role, &bytes, &[3]).is_err());
        Ok(())
    }

    #[test]
    fn valid_checksums_do_not_authorize_contradictory_slots_or_version() -> Result<()> {
        let role = Domain::Grant;
        let mut envelope: EnvelopeV1 = norito::decode_canonical(&pack(role, &[b"one"])?)?;
        let refused = |value: &EnvelopeV1| -> Result<()> {
            let bytes = norito::encode_canonical(value)?;
            assert!(unpack(role, &bytes, &[usize::MAX]).is_err());
            Ok(())
        };
        envelope.version = 2;
        refused(&envelope)?;
        envelope.version = VERSION;
        envelope.count = u8::MAX;
        refused(&envelope)?;
        envelope.count = 1;
        envelope.slots[MAX_FIELDS - 1].push(1);
        refused(&envelope)?;
        envelope.slots[MAX_FIELDS - 1].clear();
        envelope.slots[0].clear();
        refused(&envelope)?;
        envelope.slots[0].resize(MAX_FIELD_BYTES + 1, 0);
        refused(&envelope)
    }
}
