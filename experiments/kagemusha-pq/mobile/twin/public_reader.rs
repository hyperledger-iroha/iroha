//! Public diagnostic for the two pending four-slice evaluations.
//! The request supplies a statement, source seal, masked transcript and split
//! seal. No challenge, projection, target, or private table is supplied.
//! TODO: authenticate both derived evaluations before replacing the wallet proof.
use super::*;

const WORDS: usize = 2 * BITS - 1;
const TAPE: usize = 48 + 16 * (R * D + W);
const TRANSCRIPT: usize = TAPE + 16 * WORDS + 48;
const BODY: usize = P * 8 + TRANSCRIPT;
const REPLY: usize = 2 * (BITS + 3 + 1) * 16;
pub(in crate::recursive::whole) const MAX_BYTES: usize = BODY + 80;
const _: () = assert!(
    P == crate::relation::WIDTH + 8
        && TAPE == RAW
        && TRANSCRIPT == 3488
        && BODY == 4728
        && REPLY == 768
);

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::BoundaryPublicRequestV1")]
struct PublicRequest {
    version: u8,
    body: Vec<u8>,
}

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::BoundaryPublicTargetsV1")]
struct PublicTargets {
    version: u8,
    body: Vec<u8>,
}

struct Parsed {
    public: [F; P],
    tape: Tape,
    messages: point::Messages,
    split: [F; 8],
}

// Version 1 fixes all limb offsets. Each extension word is real then
// imaginary, each limb little endian. Only seal limbs occupy six bytes.
fn encode(p: &[F], tape: &Tape, messages: &point::Messages, split: &[F; 8]) -> Result<Vec<u8>> {
    ensure!(p.len() == P, "public statement width");
    let mut body = Vec::with_capacity(BODY);
    for &v in p {
        body.extend(v.to_canonical_u64().to_le_bytes());
    }
    put_seal(&mut body, &tape.digest)?;
    for &v in tape
        .rounds
        .iter()
        .flatten()
        .chain(&tape.wires)
        .chain(&messages.0)
    {
        put_ext(&mut body, v);
    }
    put_seal(&mut body, split)?;
    ensure!(body.len() == BODY);
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    Ok(to_bytes_bounded(
        &PublicRequest { version: 1, body },
        MAX_BYTES,
    )?)
}

pub(in crate::recursive::whole) fn request(
    p: &[F],
    tape: &Tape,
    messages: &point::Messages,
    expected: &boundary::Boundary,
) -> Result<Vec<u8>> {
    // Reading the supplied seal here does not convey any expected targets.
    encode(p, tape, messages, &expected.seal)
}

fn parse(bytes: &[u8]) -> Result<Parsed> {
    ensure!(
        (BODY..=MAX_BYTES).contains(&bytes.len()),
        "public reader size"
    );
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    let frame: PublicRequest = norito::decode_canonical_with_limits(
        bytes,
        DecodeLimits::new(BODY, MAX_BYTES, MAX_BYTES, 4 * MAX_BYTES, 8),
    )?;
    ensure!(
        frame.version == 1 && frame.body.len() == BODY,
        "public reader layout"
    );
    let mut s = frame.body.as_slice();
    let mut public = [F::ZERO; P];
    for x in &mut public {
        *x = read_base(&mut s)?;
    }
    let mut tape = Tape {
        digest: read_seal(&mut s)?,
        rounds: [[E::ZERO; D]; R],
        wires: [E::ZERO; W],
    };
    let mut messages = point::Messages([E::ZERO; WORDS]);
    for x in tape
        .rounds
        .iter_mut()
        .flatten()
        .chain(&mut tape.wires)
        .chain(&mut messages.0)
    {
        *x = read_ext(&mut s)?;
    }
    let split = read_seal(&mut s)?;
    ensure!(s.is_empty(), "trailing public transcript bytes");
    ensure!(
        encode(&public, &tape, &messages, &split)?.as_slice() == bytes,
        "noncompact public transcript"
    );
    Ok(Parsed {
        public,
        tape,
        messages,
        split,
    })
}

// This returns the public key suffix as declared by the request. The caller
// must compare it with the independently compiled and pinned key.
pub(in crate::recursive::whole) fn key(bytes: &[u8]) -> Result<[F; 8]> {
    let frame = parse(bytes)?;
    Ok(frame.public[crate::relation::WIDTH..].try_into()?)
}

// Reconstruct from the local gate and routing plan plus the bounded bytes.
// The derived values are outstanding obligations, never a proof verdict.
pub(in crate::recursive::whole) fn derive(plan: &Plan, bytes: &[u8]) -> Result<boundary::Boundary> {
    let Parsed {
        public,
        tape,
        messages,
        split,
    } = parse(bytes)?;
    crate::relation::Statement::parse(&public)?;
    let q = plan.query(&public, &tape)?;
    let v = point::reduce(&public, &tape, &q, &messages)?;
    let statement = Statement {
        public,
        source: tape.digest,
        point: v.point,
        y: v.value,
    };
    boundary::Boundary::from_context(&statement, &split)
}

// For each read return all 23 ordered axes and then the required value.
// Axis zero already includes the independent evaluation challenge.
pub(in crate::recursive::whole) fn response(claim: &boundary::Boundary) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(REPLY);
    for (axes, target) in claim.points.iter().zip(&claim.targets) {
        for &x in axes.iter().chain([target]) {
            put_ext(&mut body, x);
        }
    }
    ensure!(body.len() == REPLY);
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    Ok(to_bytes_bounded(
        &PublicTargets { version: 1, body },
        REPLY + 80,
    )?)
}

#[cfg(test)]
pub(in crate::recursive::whole) fn replay(
    plan: &Plan,
    p: &[F],
    tape: &Tape,
    messages: &point::Messages,
    expected: &boundary::Boundary,
) -> Result<()> {
    let bytes = request(p, tape, messages, expected)?;
    ensure!(
        key(&bytes)?.as_slice() == &p[crate::relation::WIDTH..],
        "public key suffix"
    );
    let got = derive(plan, &bytes)?;
    ensure!(&got == expected, "public boundary reconstruction");
    let reply = response(&got)?;
    ensure!(reply == response(expected)?, "public response mismatch");
    eprintln!(
        "boundary_public_replay public={P} transcript_bytes={TRANSCRIPT} request={} response={} reads=2 authentication_pending=true",
        bytes.len(),
        reply.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_canonical_public_request() -> Result<()> {
        let p: [F; P] = from_fn(|i| F::from_canonical_usize(i + 1));
        let mut t = Tape {
            digest: [F::from_canonical_u64((1 << 48) - 1); 8],
            rounds: from_fn(|i| {
                from_fn(|j| QuadraticExtension([F::from_canonical_usize(i * D + j), F::ONE]))
            }),
            wires: from_fn(|j| QuadraticExtension([F::TWO, F::from_canonical_usize(j + 3)])),
        };
        let m = point::Messages(from_fn(|i| {
            QuadraticExtension([F::from_canonical_usize(i + 13), -F::ONE])
        }));
        let s = Statement {
            public: p,
            source: t.digest,
            point: [E::ONE; BITS],
            y: E::TWO,
        };
        let mut boundary = boundary::Boundary::from_context(&s, &[F::ONE; 8])?;
        let bytes = request(&p, &t, &m, &boundary)?;
        let parsed = parse(&bytes)?;
        ensure!(
            parsed.public == p
                && parsed.tape.digest == t.digest
                && parsed.tape.rounds == t.rounds
                && parsed.tape.wires == t.wires
                && parsed.messages == m
                && parsed.split == boundary.seal
        );
        ensure!(key(&bytes)?.as_slice() == &p[crate::relation::WIDTH..]);
        let reply = response(&boundary)?;
        let decoded: PublicTargets = norito::decode_canonical_with_limits(
            &reply,
            DecodeLimits::new(REPLY, REPLY + 80, REPLY + 80, 4 * REPLY, 8),
        )?;
        ensure!(decoded.version == 1 && decoded.body.len() == REPLY);
        let mut cursor = decoded.body.as_slice();
        for j in 0..2 {
            for &x in &boundary.points[j] {
                ensure!(read_ext(&mut cursor)? == x);
            }
            ensure!(read_ext(&mut cursor)? == boundary.targets[j]);
        }
        ensure!(cursor.is_empty());
        // Only the split seal may be read from the expected result.
        boundary.targets[0] += E::ONE;
        boundary.points[1][BITS] += E::ONE;
        ensure!(request(&p, &t, &m, &boundary)? == bytes && response(&boundary)? != reply);
        ensure!(parse(&reply).is_err() && request(&p[..P - 1], &t, &m, &boundary).is_err());
        for n in 0..bytes.len() {
            ensure!(parse(&bytes[..n]).is_err());
        }
        let mut extended = bytes.clone();
        extended.push(0);
        ensure!(parse(&extended).is_err() && key(&vec![0; MAX_BYTES + 1]).is_err());
        let _guard = WireLayoutGuard::enter(WireLayout::Compact);
        let frame: PublicRequest = norito::decode_canonical_with_limits(
            &bytes,
            DecodeLimits::new(BODY, MAX_BYTES, MAX_BYTES, 4 * MAX_BYTES, 8),
        )?;
        let malformed =
            |version, body| to_bytes_bounded(&PublicRequest { version, body }, MAX_BYTES);
        ensure!(parse(&malformed(2, frame.body.clone())?).is_err());
        ensure!(parse(&malformed(1, frame.body[..BODY - 1].to_vec())?).is_err());
        let mut long = frame.body.clone();
        long.push(0);
        ensure!(parse(&malformed(1, long)?).is_err());
        // Reframe malformed field representatives so the tests exercise
        // the limb checks after schema and checksum validation.
        for offset in [
            0,
            (P - 1) * 8,
            8 * P + 48,
            8 * P + 48 + 16 * R * D,
            8 * P + TAPE,
            BODY - 48 - 8,
        ] {
            let mut bad = frame.body.clone();
            bad[offset..offset + 8].copy_from_slice(&F::ORDER.to_le_bytes());
            ensure!(key(&malformed(1, bad)?).is_err());
        }
        t.digest[7] = F::from_canonical_u64(1 << 48);
        ensure!(request(&p, &t, &m, &boundary).is_err());
        t.digest[7] = F::ZERO;
        boundary.seal[7] = F::from_canonical_u64(1 << 48);
        ensure!(request(&p, &t, &m, &boundary).is_err());
        Ok(())
    }
}
