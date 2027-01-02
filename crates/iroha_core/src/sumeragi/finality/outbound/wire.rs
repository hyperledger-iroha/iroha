//! The packets of the share round: network message 22 (`specs/sccp.md` §3.8).
//!
//! Nothing here carries authority. A receiver checks each share and aggregate against its own
//! final block, and a request names heights only.

use super::{MAX_BATCH, OutboundAggregateV1, OutboundShareV1};
use crate::SCCP_SHARE_MAX_PACKET;

/// Shares or aggregates in one packet; the packet limit holds with every field at its longest.
pub(super) const MAX_ITEMS: usize = 32;

/// One packet of the share round.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::outbound::MessageV1")]
pub(super) enum MessageV1 {
    /// Shares of the sender.
    Shares(Vec<OutboundShareV1>),
    /// Aggregates that the sender has checked.
    Aggregates(Vec<OutboundAggregateV1>),
    /// Request for what the receiver has of `count` heights starting at `from`.
    Want {
        /// Lowest requested height.
        from: u64,
        /// Number of heights, at most [`MAX_BATCH`].
        count: u8,
    },
}

impl MessageV1 {
    /// The canonical packet; `None` for a message that [`Self::decode`] would refuse.
    pub(super) fn encode(&self) -> Option<Vec<u8>> {
        let bytes = norito::encode_canonical(self).ok()?;
        (self.is_bounded() && bytes.len() <= SCCP_SHARE_MAX_PACKET).then_some(bytes)
    }

    /// Read one packet of a peer under the packet's own memory limit.
    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        if !(1..=SCCP_SHARE_MAX_PACKET).contains(&bytes.len()) {
            return None;
        }
        norito::decode_canonical_with_limits::<Self>(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .ok()
        .filter(Self::is_bounded)
    }

    fn is_bounded(&self) -> bool {
        match self {
            Self::Shares(items) => (1..=MAX_ITEMS).contains(&items.len()),
            Self::Aggregates(items) => (1..=MAX_ITEMS).contains(&items.len()),
            Self::Want { from, count } => *from >= 2 && (1..=MAX_BATCH).contains(&(*count).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share() -> OutboundShareV1 {
        OutboundShareV1 {
            height: u64::MAX,
            position: u8::MAX,
            digest: [0xff; 32],
            signature: [0xff; 96],
        }
    }

    fn aggregate() -> OutboundAggregateV1 {
        OutboundAggregateV1 {
            height: u64::MAX,
            signers: u32::MAX,
            signature: [0xff; 96],
        }
    }

    #[test]
    fn full_packets_fit_and_read_back() {
        for message in [
            MessageV1::Shares(vec![share(); MAX_ITEMS]),
            MessageV1::Aggregates(vec![aggregate(); MAX_ITEMS]),
            MessageV1::Want {
                from: u64::MAX,
                count: 64,
            },
        ] {
            let bytes = message.encode().expect("within the packet limit");
            assert_eq!(MessageV1::decode(&bytes), Some(message));
            assert_eq!(MessageV1::decode(&bytes[..bytes.len() - 1]), None);
        }
    }

    /// A validator that was away asks for what it missed. The answers are full packets and go
    /// straight to it.
    #[test]
    fn full_answers_reach_a_validator_with_ml_dsa_65() {
        use crate::NetworkMessage;
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_model_base::peer::PeerId;
        use iroha_p2p::network::{
            decode_link_record_for_test, link_record_for_test, message::Topic,
            signed_link_record_for_test,
        };
        let [origin, target] =
            [41_u8, 42].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa));
        let to = || Some(PeerId::new(target.public_key().clone()));
        for message in [
            MessageV1::Shares(vec![share(); MAX_ITEMS]),
            MessageV1::Aggregates(vec![aggregate(); MAX_ITEMS]),
        ] {
            let packet = NetworkMessage::SccpShare(message.encode().unwrap().into());
            let peer = PeerId::new(origin.public_key().clone());
            for record in [
                link_record_for_test(peer, to(), packet.clone()),
                signed_link_record_for_test(&origin, to(), packet.clone()),
            ] {
                let received = decode_link_record_for_test(
                    &record.unwrap(),
                    Topic::TxGossipRestricted,
                    usize::MAX,
                );
                let Ok(NetworkMessage::SccpShare(received)) = received else {
                    panic!("the answer is refused");
                };
                assert_eq!(MessageV1::decode(&received), Some(message.clone()));
            }
        }
    }

    #[test]
    fn empty_oversized_and_foreign_packets_are_refused() {
        for message in [
            MessageV1::Shares(Vec::new()),
            MessageV1::Shares(vec![share(); MAX_ITEMS + 1]),
            MessageV1::Aggregates(Vec::new()),
            MessageV1::Aggregates(vec![aggregate(); MAX_ITEMS + 1]),
            MessageV1::Want { from: 1, count: 1 },
            MessageV1::Want { from: 2, count: 0 },
            MessageV1::Want { from: 2, count: 65 },
        ] {
            assert_eq!(message.encode(), None, "{message:?}");
            let bytes = norito::encode_canonical(&message).unwrap();
            assert_eq!(MessageV1::decode(&bytes), None, "{message:?}");
        }
        assert_eq!(MessageV1::decode(&[]), None);
        assert_eq!(MessageV1::decode(&[0; SCCP_SHARE_MAX_PACKET + 1]), None);
    }
}
