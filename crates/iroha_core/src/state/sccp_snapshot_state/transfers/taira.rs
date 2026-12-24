//! Immutable owner of Taira's one outbound transfer through 22,436.
//!
//! Before signing, the importer verifies the archived controller against
//! both the original payload and the current AccountId. This commitment
//! binds that exact pair and execution position to a block in the verified
//! prefix. It never decodes an old address, maps arbitrary senders, or
//! authorizes a refund. The current message id, leaf, nonce and status
//! checks still apply. Strict recovery must authenticate the prefix and
//! both migration publications before the decoded World can be used.
use super::{
    NetworkId, Outbox, SccpNetworkV1, SccpOutboundMessageRecordV1, SccpRestoreError, mismatch,
};
use iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1;
use sha2::{Digest as _, Sha256};

pub(in crate::state) const ANCHOR: u64 = 22_436;
const POSITION: (u64, u32) = (21_679, 0);
const KEY: (SccpNetworkV1, u32, u64) = (SccpNetworkV1::TonTestnet, 1, 0);

// Fixed-width opening. The id authenticates the original signed payload
// under its original lane. Bind the refund beneficiary separately. Status
// can advance after migration, subject to valid_transition and valid_status.
const OWNER: [u8; 32] = [
    0x90, 0xc4, 0xef, 0x7e, 0x63, 0x6f, 0x42, 0x12, 0xc7, 0x94, 0x32, 0x5d, 0x96, 0xfc, 0x4b, 0xd1,
    0x42, 0x85, 0x89, 0x59, 0x74, 0xef, 0xce, 0xd2, 0x56, 0x71, 0xe1, 0x50, 0x5b, 0xe9, 0xd2, 0xde,
];

fn commitment(
    network: &[u8; 32],
    anchor: &[u8; 32],
    id: &[u8; 32],
    row: &SccpOutboundMessageRecordV1,
) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"iroha:taira:outbound-owner:v1\0")
        .chain_update(network)
        .chain_update(anchor)
        .chain_update(row.height.to_be_bytes())
        .chain_update(row.commitment_index.to_be_bytes())
        .chain_update(id)
        .chain_update(row.leaf)
        .chain_update(Sha256::digest(&row.payload))
        .chain_update(Sha256::digest(row.sender.id_bytes().as_ref()))
        .finalize()
        .into()
}

// The only constructor checks the exact row. In particular an empty
// outbox, a rewritten payload naming the new owner, or a replacement
// nonce must never silently take the ordinary sender path.
#[derive(Clone, Copy)]
pub(super) struct Owner([u8; 32]);

impl Owner {
    pub(super) fn verify(
        network: &NetworkId,
        anchor: &[u8; 32],
        outbox: &Outbox<'_>,
        nonces: &mv::storage::History<'_, (SccpNetworkV1, u32, u64), [u8; 32]>,
    ) -> Result<Self, SccpRestoreError> {
        let id = nonces.current().get(&KEY).ok_or_else(mismatch)?;
        let record = outbox.current().get(id).ok_or_else(mismatch)?;
        if network.as_bytes() != &TAIRA_NETWORK_ID_V1
            || (record.height, record.commitment_index) != POSITION
            || (record.network, record.revision, record.nonce) != KEY
            || commitment(network.as_bytes(), anchor, id, record) != OWNER
            || nonces.get_before_block(&KEY) != Some(id)
            || outbox.get_before_block(id).is_none()
        {
            return Err(mismatch());
        }
        Ok(Self(*id))
    }

    pub(super) fn matches(self, id: &[u8; 32]) -> bool {
        self.0 == *id
    }
}

#[cfg(test)]
mod tests {
    use super::super::Outbound;
    use super::*;
    #[test]
    fn opening_binds_every_immutable_input_but_survives_status_progress() {
        let (id, row) = super::super::tests::transfer(false, Outbound::Recorded);
        let anchor = [3; 32];
        let check =
            |r: &SccpOutboundMessageRecordV1| commitment(&TAIRA_NETWORK_ID_V1, &anchor, &id, r);
        let expected = check(&row);
        assert_ne!(expected, OWNER);
        assert_ne!(expected, commitment(&[4; 32], &anchor, &id, &row));
        assert_ne!(
            expected,
            commitment(&TAIRA_NETWORK_ID_V1, &[4; 32], &id, &row)
        );
        assert_ne!(
            expected,
            commitment(&TAIRA_NETWORK_ID_V1, &anchor, &[4; 32], &row)
        );
        for index in 0..5 {
            let mut altered = row.clone();
            match index {
                0 => altered.height += 1,
                1 => altered.commitment_index += 1,
                2 => altered.leaf[0] ^= 1,
                3 => altered.payload[0] ^= 1,
                _ => altered.sender = crate::smartcontracts::isi::sccp::test_support::authority(2),
            }
            assert_ne!(check(&altered), expected);
        }
        let mut paid = row;
        paid.status =
            Outbound::Refunded(iroha_data_model::sccp::outbound::SccpStatusHeightV1 { height: 4 });
        assert_eq!(check(&paid), expected);
    }
}
