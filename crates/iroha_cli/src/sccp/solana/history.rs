//! One page of the certificates that a Solana route took, for `iroha sccp monitor`.

use iroha::data_model::{
    isi::sccp::SubmitSccpForgeryEvidenceV1, sccp::deployment::SccpCommitteePinV1,
};
use iroha_sccp::{
    light_client::proof::SccpRotationObservationV1,
    v1::finality::{SccpFinalityHeaderV1, checkpoint_id},
};
use iroha_sccp_rpc::solana::history::{SolanaCertificateV1, SolanaEntryV1, SolanaTransactionId};

use super::*;

/// Transactions of one monitor pass.
const TRANSACTIONS: usize = 16;

/// Where the next pass goes on: the last transaction that this one read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::sccp) struct SolanaCursor(pub(in crate::sccp) SolanaTransactionId);

impl std::str::FromStr for SolanaCursor {
    type Err = eyre::Report;

    fn from_str(text: &str) -> Result<Self> {
        address::decode_bytes(text, 64)
            .and_then(|bytes| bytes.try_into().ok())
            .map(Self)
            .ok_or_else(|| eyre!("a Solana cursor is a transaction signature in Base58"))
    }
}

impl std::fmt::Display for SolanaCursor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&address::encode(&self.0))
    }
}

/// The certificate in the form that Taira takes as evidence.
fn evidence(certificate: &SolanaCertificateV1) -> SubmitSccpForgeryEvidenceV1 {
    SubmitSccpForgeryEvidenceV1 {
        qc: certificate.qc,
        header: certificate.header,
        aggregate_signature: certificate.signature,
        anchor: None,
    }
}

/// The committee that the checkpoint record of `header` installed. A certificate that latched the
/// route instead has another id than the record at its height.
fn installation(
    header: &SccpFinalityHeaderV1,
    record: &SolanaRecordV1<'_>,
) -> Option<SccpRotationObservationV1> {
    let SolanaEventV1::Checkpoint {
        height,
        id,
        installed: Some(installed),
    } = record.event
    else {
        return None;
    };
    (height == header.height() && id == checkpoint_id(header.as_bytes())).then_some(())?;
    Some(SccpRotationObservationV1 {
        installed: SccpCommitteePinV1 {
            generation: installed.generation,
            committee_root: installed.root,
            start_height: height.checked_add(1)?,
            until_ms: installed.until_ms,
        },
        checkpoint_id: id,
        source_time_ms: record.time_ms,
    })
}

impl SolanaDestination {
    /// Read one page of the route's history, newest first, from the transaction before `after` or
    /// from the newest.
    pub(in crate::sccp) fn monitor_certificates(
        &self,
        after: Option<SolanaCursor>,
        result: &mut monitor::Discovery,
    ) -> Result<()> {
        let route = self.deployment.route();
        let page = self
            .client
            .history(&route, after.as_ref().map(|SolanaCursor(id)| id))?;
        // A route has at least the transaction that opened it, and a pass that read that one
        // prints no cursor. So an empty page only shows an endpoint without the older blocks.
        ensure!(
            !page.is_empty(),
            "the Solana endpoint does not have this part of the route's history"
        );
        let mut complete = false;
        for entry in page.iter().take(TRANSACTIONS) {
            complete = self.read_entry(entry, result)?;
            result.next_solana = (!complete).then_some(SolanaCursor(entry.id));
            if complete {
                break;
            }
        }
        // The program installs one committee per certificate and refuses a stored one.
        result.rotations.reverse();
        result.includes_deployment = complete;
        result.solana_history_complete = complete;
        result.includes_tip = after.is_none();
        Ok(())
    }

    /// Take in one transaction; true when it opened the route.
    fn read_entry(&self, entry: &SolanaEntryV1, result: &mut monitor::Discovery) -> Result<bool> {
        if !entry.succeeded {
            return Ok(false);
        }
        let actions =
            self.client
                .route_actions(&self.program, &self.deployment.route(), &entry.id)?;
        ensure!(
            !actions.unread,
            "transaction {} ran a buffer that this endpoint does not show in full; ask another \
             endpoint or inspect it by hand",
            address::encode(&entry.id)
        );
        for certificate in &actions.certificates {
            result.certificates.push(evidence(certificate));
            let header = SccpFinalityHeaderV1::parse(&certificate.header)?;
            if !header.is_rotation() {
                continue;
            }
            // Stored by this transaction or by an earlier one, so the account is there.
            let (_, data) = self
                .checkpoint(header.height())?
                .ok_or_else(|| eyre!("the checkpoint of a rotation is missing"))?;
            result
                .rotations
                .extend(installation(&header, &SolanaRecordV1::parse(&data)?));
        }
        Ok(actions.opened)
    }
}

#[cfg(test)]
mod tests {
    use iroha_sccp::{
        solana::record::SolanaInstalledCommitteeV1,
        v1::finality::{FLAG_ACTIVE, FLAG_ROTATION, SccpFinalityHeaderFieldsV1},
    };

    use super::*;

    #[test]
    fn a_cursor_is_one_signature() {
        let cursor = SolanaCursor([7; 64]);
        assert_eq!(cursor.to_string().parse::<SolanaCursor>().unwrap(), cursor);
        for wrong in ["", "0", &address::encode(&[7; 32]), "1:2"] {
            assert!(wrong.parse::<SolanaCursor>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_the_stored_certificate_installed_a_committee() {
        let header = |timestamp_ms| {
            SccpFinalityHeaderV1::from_fields(&SccpFinalityHeaderFieldsV1 {
                network_id: [7; 32],
                height: 100,
                timestamp_ms,
                flags: FLAG_ACTIVE | FLAG_ROTATION,
                generation: 1,
                committee_root: [1; 32],
                next_committee_root: [2; 32],
                validity_ms: 1_209_600_000,
                ..Default::default()
            })
            .unwrap()
        };
        let stored = header(10_000);
        let installed = SolanaInstalledCommitteeV1 {
            generation: 2,
            until_ms: 1_209_610_000,
            root: [2; 32],
        };
        let record = |installed| SolanaRecordV1 {
            route: [3; 32],
            time_ms: 11_000,
            event: SolanaEventV1::Checkpoint {
                height: 100,
                id: checkpoint_id(stored.as_bytes()),
                installed,
            },
        };
        let found = installation(&stored, &record(Some(installed))).expect("an installation");
        assert!(found.matches_handoff(&stored));
        assert_eq!(found.source_time_ms, 11_000);
        assert_eq!(found.installed.start_height, 101);
        assert!(installation(&stored, &record(None)).is_none());
        // The second certificate of a height latches the route and installs nothing.
        assert!(installation(&header(20_000), &record(Some(installed))).is_none());
        let mint = SolanaRecordV1 {
            event: SolanaEventV1::Mint {
                nonce: 1,
                message_id: [1; 32],
            },
            ..record(None)
        };
        assert!(installation(&stored, &mint).is_none());
    }
}
