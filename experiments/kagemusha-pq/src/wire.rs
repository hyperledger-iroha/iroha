//! Canonical compact Norito frames for the isolated KAGEMUSHA PQ experiment.
//!
//! V1 has exactly twelve slots. Each slot is one Norito byte vector with its
//! own byte count. Only the first `count` slots may contain data. The fixed
//! outer array keeps a peer from choosing how many vectors the decoder creates.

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
        Domain::Head => 6,
    }
}

/// Encode nonempty fields under the fixed V1 stage and complete frame bound.
pub(crate) fn pack(domain: Domain, fields: &[&[u8]]) -> Result<Vec<u8>> {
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
    fn all_roles_have_one_canonical_projection() -> Result<()> {
        let roles = [
            Domain::Grant,
            Domain::Request,
            Domain::Payment,
            Domain::Credit,
            Domain::Redemption,
            Domain::Head,
        ];
        let proof = vec![0xa5; 300 * 1024];
        let fields: &[&[u8]] = &[b"id", &proof];
        for (index, domain) in roles.into_iter().enumerate() {
            let bytes = pack(domain, fields)?;
            assert!(bytes.len() < proof.len() + 256);
            let decoded: EnvelopeV1 = norito::decode_canonical(&bytes)?;
            assert_eq!(decoded.version, 1);
            assert_eq!(usize::from(decoded.stage), index + 1);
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
        let role = Domain::Payment;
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
        let role = Domain::Credit;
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
