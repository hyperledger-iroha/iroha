//! Bounded configured TON observations and linked account certificate discovery.

use super::*;
use crate::sccp::monitor::{Discovery, Observation as MonitorObservation, TonCursor};
use iroha::data_model::isi::sccp::SubmitSccpForgeryEvidenceV1;

impl TonDestination {
    pub(crate) fn monitor_connect(
        config: &iroha_sccp_wallet::config::SccpClientConfig,
        deployment: &SccpTonDeploymentV1,
        destination: DestinationV1,
    ) -> Result<Self> {
        Self::connect(config, "", deployment, destination)
    }

    pub(crate) fn monitor_observe(&self) -> Result<MonitorObservation> {
        let observed = self.observe()?;
        Ok(MonitorObservation {
            network: observed.network,
            instance: observed.instance,
            committee: observed.committee,
            checkpoints: observed.checkpoints,
            now_ms: observed.now_ms,
            pause: iroha_sccp::v1::evm_abi::PauseViewV1 {
                parliament_paused: observed.control.parliament_paused,
                fast_pause_until_ms: observed.control.fast_pause_until_ms,
                control_nonce: observed.control.control_nonce,
                effective: observed.paused,
            },
        })
    }

    pub(crate) fn monitor_certificates(
        &self,
        after: Option<TonCursor>,
        result: &mut Discovery,
    ) -> Result<()> {
        use iroha_sccp::ton_watch;
        let account = AccountId {
            workchain: 0,
            address: self.minter,
        };
        let cursor = if let Some(cursor) = after {
            ton_watch::Cursor {
                lt: cursor.lt,
                hash: cursor.hash,
            }
        } else {
            let state = self
                .lite
                .get_account_state(last_block(&self.lite)?, account)?;
            ton_watch::account_cursor(self.lite.network(), &state.proof, &self.minter)
                .ok_or_else(|| eyre!("original minter account history cursor unavailable"))?
        };
        let page = self
            .lite
            .get_transactions(16, account, cursor.lt, cursor.hash)?;
        discovery_page(&page.transactions, &self.minter, cursor, result)?;
        result.includes_tip = after.is_none();
        Ok(())
    }
}

fn discovery_page(
    transactions: &[u8],
    minter: &[u8; 32],
    cursor: iroha_sccp::ton_watch::Cursor,
    result: &mut Discovery,
) -> Result<()> {
    use iroha_sccp::ton_watch;
    let mut overflow = false;
    let next = ton_watch::certificates(
        transactions,
        minter,
        cursor,
        |cert| {
            if result.certificates.len() == 16 {
                return false;
            }
            result.certificates.push(SubmitSccpForgeryEvidenceV1 {
                qc: cert.qc,
                header: cert.header,
                aggregate_signature: cert.aggregate_signature,
                anchor: None,
            });
            true
        },
        |progress| {
            if let ton_watch::Progress::Rotation(pair) = progress {
                if result.rotations.len() == 16 {
                    overflow = true;
                } else {
                    result.rotations.push(pair);
                }
            }
        },
    )?;
    ensure!(!overflow, "too many TON rotations in one discovery page");
    // The minter installs at most one successor per transaction. The
    // liteserver supplies linked transactions from newest to oldest.
    result.rotations.reverse();
    result.next_ton = next.map(|cursor| TonCursor {
        lt: cursor.lt,
        hash: cursor.hash,
    });
    result.ton_history_complete = next.is_none();
    result.includes_deployment = next.is_none();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_sccp::{
        test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1},
        ton_watch::Cursor,
    };

    #[test]
    fn cached_ton_rotation_preserves_the_original_checkpoint_and_transaction_clock() {
        let account = [5; 32];
        for succeeds in [true, false] {
            let (wire, hash) = SyntheticTonChainV1::transaction_boc(
                &account,
                100,
                &SyntheticTonEventV1::Rotation {
                    generation: 3,
                    committee_root: [4; 32],
                    start_height: 21,
                    until_ms: 50_000,
                    now: 12,
                    checkpoint: Some((account, 20, [8; 32])),
                },
                succeeds,
            );
            let cursor = Cursor { lt: 100, hash };
            let mut page = Discovery::default();
            assert!(discovery_page(&wire, &account, Cursor { lt: 99, hash }, &mut page).is_err());
            let result = discovery_page(&wire, &account, cursor, &mut page);
            if succeeds {
                result.unwrap();
                assert!(page.certificates.is_empty());
                assert_eq!(page.rotations.len(), 1);
                let pair = page.rotations[0];
                assert_eq!(pair.installed.generation, 3);
                assert_eq!(pair.installed.start_height, 21);
                assert_eq!(pair.checkpoint_id, [8; 32]);
                assert_eq!(pair.source_time_ms, 12_000);
                assert_eq!(page.next_ton.unwrap().lt, 99);
                assert!(!page.ton_history_complete);
            } else {
                assert!(result.is_err());
                assert!(page.next_ton.is_none());
                assert!(page.rotations.is_empty());
            }
        }
    }
}
