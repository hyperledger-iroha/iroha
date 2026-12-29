//! Test-only canonical reconstruction of a routed query. The final
//! public graph value is derived locally. No acceptance bit is returned.
use super::*;
const TIGHT: usize = BODY - 8 * 16;
const START: usize = P * 8 + 48;
const SIZE: usize = TIGHT + 2 * 6 * 16;
const MAX: usize = SIZE + 80;
const _: () = assert!(SIZE == 4792 && TRANSCRIPT + 64 == 3552);

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::MaskedRoutedQueryV1")]
struct Request {
    version: u8,
    body: Vec<u8>,
}

fn encode_query(p: &[F], t: &Tape, m: &point::Messages, b: &narrow::Query) -> Result<Vec<u8>> {
    ensure!(p.len() == P + 28);
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    let v = encode(&p[..P], t, m, &b.seal)?;
    let PublicRequest { mut body, version } = norito::decode_canonical_with_limits(
        &v,
        DecodeLimits::new(BODY, MAX_BYTES, MAX_BYTES, 4 * MAX_BYTES, 8),
    )?;
    ensure!(version == 1 && body.len() == BODY);
    // Only the body is shared. No nested Norito frame travels.
    for i in (0..8).rev() {
        let pos = START + 16 * (i * D + D - 1);
        ensure!(body[pos..pos + 16] == [0; 16]);
        body.drain(pos..pos + 16);
    }
    ensure!(body.len() == TIGHT);
    for half in p[P..].chunks_exact(14) {
        for &x in &half[..12] {
            body.extend(x.to_canonical_u64().to_le_bytes());
        }
    }
    ensure!(body.len() == SIZE);
    Ok(to_bytes_bounded(&Request { version: 1, body }, MAX)?)
}

fn decode(bytes: &[u8]) -> Result<(Parsed, [[E; 6]; 2])> {
    ensure!((SIZE..=MAX).contains(&bytes.len()));
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    let frame: Request =
        norito::decode_canonical_with_limits(bytes, DecodeLimits::new(SIZE, MAX, MAX, 4 * MAX, 8))?;
    ensure!(frame.version == 1 && frame.body.len() == SIZE);
    ensure!(to_bytes_bounded(&frame, MAX)? == bytes);
    let (prefix, mut s) = frame.body.split_at(TIGHT);
    let mut prefix = prefix.to_vec();
    for i in 0..8 {
        let pos = START + 16 * (i * D + D - 1);
        prefix.splice(pos..pos, [0; 16]);
    }
    let mut x = [[E::ZERO; 6]; 2];
    for v in x.iter_mut().flatten() {
        *v = read_ext(&mut s)?;
    }
    ensure!(s.is_empty() && x[0] != x[1]);
    ensure!(x.iter().flatten().all(|&t| t != E::ZERO && t != E::ONE));
    let common = to_bytes_bounded(
        &PublicRequest {
            version: 1,
            body: prefix,
        },
        MAX_BYTES,
    )?;
    Ok((parse(&common)?, x))
}

fn derive_query(
    plan: &Plan,
    child: &[F],
    bytes: &[u8],
    read: impl Fn([E; 6]) -> E,
) -> Result<(Vec<F>, narrow::Query)> {
    let (
        Parsed {
            public,
            tape,
            messages,
            split,
        },
        x,
    ) = decode(bytes)?;
    ensure!(child == public);
    crate::relation::Statement::parse(&public)?;
    let mut p = public.to_vec();
    for half in x {
        p.extend(half.into_iter().chain([read(half)]).flat_map(|c| c.0));
    }
    let q = plan.query(&p, &tape)?;
    let v = point::reduce(&public, &tape, &q, &messages)?;
    let s = Statement {
        public,
        source: tape.digest,
        point: v.point,
        y: v.value,
    };
    let query = narrow::Query::derive(&p, &s, split)?;
    Ok((p, query))
}

pub(in crate::recursive::whole) fn replay_route(
    plan: &Plan,
    p: &[F],
    t: &Tape,
    m: &point::Messages,
    b: &narrow::Query,
    read: impl Fn([E; 6]) -> E,
) -> Result<()> {
    let bytes = encode_query(p, t, m, b)?;
    let (restored, boundary) = derive_query(plan, &p[..P], &bytes, read)?;
    ensure!(p == restored && &boundary == b);
    ensure!(decode(&bytes[1..]).is_err());
    let mut extended = bytes.clone();
    extended.push(0);
    ensure!(decode(&extended).is_err());
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    let mut malformed: Request = norito::decode_canonical_with_limits(
        &bytes,
        DecodeLimits::new(SIZE, MAX, MAX, 4 * MAX, 8),
    )?;
    let good = malformed.body.clone();
    for j in 0..12 {
        for x in [0u8, 1] {
            malformed.body.copy_from_slice(&good);
            let i = TIGHT + 16 * j;
            malformed.body[i..i + 16].fill(0);
            malformed.body[i] = x;
            ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
        }
    }
    malformed.body.copy_from_slice(&good);
    malformed.body.copy_within(TIGHT..TIGHT + 96, TIGHT + 96);
    ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
    malformed.body.copy_from_slice(&good);
    malformed.body[TIGHT..TIGHT + 8].fill(255);
    ensure!(decode(&to_bytes_bounded(&malformed, MAX)?).is_err());
    eprintln!(
        "route_replay request={} body={SIZE} inline=3552 carry=192 omitted=128 reconstructed=32 reads=2 authentication_pending=true",
        bytes.len()
    );
    Ok(())
}
