//! One nonce, stream lease and quota charge cover one contiguous block CAR response.
use super::*;
use crate::{
    ChunkFetchSpec,
    multi_fetch::CarRangeRequest,
    verifier::{CarVerifyError, ParsedCar, verify_retained_car},
};
use std::io::Read;

pub(super) fn prepare(
    range: &CarRangeRequest,
    first: &ChunkFetchSpec,
    headers: &mut HeaderMap,
) -> Option<usize> {
    let chunk = range.plan.chunks.first()?;
    let end = first.offset.checked_add(range.length())?.checked_sub(1)?;
    if end >= range.total || first.length != chunk.length || first.digest != chunk.digest {
        return None;
    }
    let size = usize::try_from(range.plan.car_size().ok()?).ok()?;
    if size > MAX_GATEWAY_RESPONSE_BYTES {
        return None;
    }
    headers.insert(
        reqwest::header::RANGE,
        HeaderValue::from_str(&format!("bytes={}-{end}", first.offset)).ok()?,
    );
    headers.insert("dag-scope", HeaderValue::from_static("block"));
    Some(size.max(MAX_GATEWAY_ERROR_BODY_BYTES))
}

pub(super) fn verify(
    mut range: CarRangeRequest,
    start: u64,
    nonce: &str,
    response: &HttpResponse,
) -> Option<ChunkResponse> {
    let end = start.checked_add(range.length())?.checked_sub(1)?;
    let content_range = format!("bytes {start}-{end}/{}", range.total);
    for (header, expected) in [
        ("content-range", content_range.as_str()),
        ("content-type", "application/vnd.ipld.car"),
        (HEADER_SORA_NONCE, nonce),
    ] {
        let mut values = response.headers.get_all(header).iter();
        if values.next()?.as_bytes() != expected.as_bytes() || values.next().is_some() {
            return None;
        }
    }
    if response.status != StatusCode::PARTIAL_CONTENT
        || response.body.len() as u64 != range.plan.car_size().ok()?
    {
        return None;
    }
    // The slice digest is not an authority. The plan's chunk digests, offsets and lengths
    // were selected before dispatch. Reproduction checks the complete DAG and index as well.
    let parsed = ParsedCar::parse(&response.body).ok()?;
    range.plan.payload_digest = parsed.payload_digest();
    let verified = verify_retained_car(
        parsed,
        &range.plan,
        &response.body,
        CarVerifyError::BlockRootMismatch,
    )
    .ok()?;
    let mut bytes = vec![0; usize::try_from(range.length()).ok()?];
    verified.payload_reader().read_exact(&mut bytes).ok()?;
    Some(ChunkResponse::new(bytes))
}
