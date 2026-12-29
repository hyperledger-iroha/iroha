//! Hub WebSocket messages: one record kind byte, then the record body.
use bytes::Bytes;
pub(crate) use iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_HUB_MESSAGE_MAX_BYTES_V1 as MAX_MESSAGE_BYTES;
use iroha_data_model::soranet::kaigi_route::{
    KaigiHubFrameV1, KaigiRouteCloseV1, KaigiRouteError, KaigiRouteRecordKindV1 as Kind,
};

/// Join a kind and its body into one message.
pub(crate) fn message(kind: Kind, body: &[u8]) -> Bytes {
    let mut bytes = Vec::with_capacity(1 + body.len());
    bytes.push(kind as u8);
    bytes.extend_from_slice(body);
    bytes.into()
}

/// Encode one frame as a message.
pub(crate) fn frame(frame: &KaigiHubFrameV1) -> Result<Bytes, KaigiRouteError> {
    Ok(message(Kind::Frame, &frame.encode_wire()?))
}

/// Encode a close code as a message.
pub(crate) fn close(code: KaigiRouteCloseV1) -> Bytes {
    message(Kind::Close, &[code as u8])
}

/// Split a message into its kind and a body within that kind's bound.
pub(crate) fn parse(message: &[u8]) -> Result<(Kind, &[u8]), KaigiRouteError> {
    let (&kind, body) = message.split_first().ok_or(KaigiRouteError::Encoding)?;
    let kind = Kind::from_u8(kind).ok_or(KaigiRouteError::Encoding)?;
    if body.is_empty() || body.len() > kind.max_body_bytes() {
        return Err(KaigiRouteError::Encoding);
    }
    Ok((kind, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_and_keep_the_bound_of_their_kind() {
        let bytes = close(KaigiRouteCloseV1::Slow);
        assert_eq!(parse(&bytes), Ok((Kind::Close, &[5_u8][..])));
        let left = KaigiHubFrameV1::PeerLeft { label: 7 };
        let bytes = frame(&left).expect("frame");
        let (kind, body) = parse(&bytes).expect("message");
        assert_eq!(kind, Kind::Frame);
        assert_eq!(KaigiHubFrameV1::decode_wire(body), Ok(left));

        for refused in [&[][..], &[3], &[3, 0, 0], &[99, 0]] {
            assert_eq!(parse(refused), Err(KaigiRouteError::Encoding));
        }
        for kind in [
            Kind::Frame,
            Kind::Open,
            Kind::HubOpen,
            Kind::Accepted,
            Kind::HubNonce,
            Kind::Revocation,
            Kind::Close,
            Kind::HubClose,
        ] {
            let longest = message(kind, &vec![0; kind.max_body_bytes()]);
            assert!(longest.len() <= MAX_MESSAGE_BYTES, "{kind:?}");
            let (parsed, body) = parse(&longest).expect("longest");
            assert_eq!((parsed, body.len()), (kind, kind.max_body_bytes()));
            let longer = message(kind, &vec![0; kind.max_body_bytes() + 1]);
            assert_eq!(parse(&longer), Err(KaigiRouteError::Encoding));
        }
    }
}
