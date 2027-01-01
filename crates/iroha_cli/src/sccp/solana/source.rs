//! Solana events for Taira, attested by Taira's committee (`specs/sccp.md` §4.13.6).
//!
//! The wallet reads the finalized account from its own endpoint and asks one Torii for the
//! signatures. The caller verifies the answer against the committee it authenticated, so that
//! Torii can refuse or delay, but not lie.

use iroha::data_model::{
    bridge::SccpNetworkV1,
    sccp::light_client::{SccpLcAdvanceBytesV1, SccpLcHeadV1},
};
use iroha_sccp::{
    light_client::{
        proof::{SccpLcAdvanceV1, SccpLcBootstrapDataV1, SccpSourceProofV1},
        solana::{SolanaClusterV1, SolanaLcBootstrapV1},
    },
    solana::{
        address,
        record::{SolanaEventV1, SolanaRecordV1},
        request::{SolanaAttestationRequestV1, SolanaAttestedV1},
        statement::newest_clock,
    },
};
use iroha_sccp_rpc::{
    SourceSelection,
    builders::{
        AdvanceBudgetV1, BuildError, SourceChainBuilder, SourceEventRefV1, SourceEvidenceV1,
        TairaLightClientView,
    },
    solana::SolanaClient,
};

use super::{BlockingClient, Result, eyre};

/// How long ago the finalized clock must have reached a step before the wallet asks for it. The
/// endpoints of the validators then show it as well.
const SETTLED_SECONDS: u64 = 30;

/// Asks Taira's committee for its signatures.
type Collect<'a> =
    Box<dyn Fn(&SolanaAttestationRequestV1) -> std::result::Result<SolanaAttestedV1, String> + 'a>;

/// Builds Solana evidence from the wallet's endpoint and the committee's signatures.
pub(in crate::sccp) struct SolanaSource<'a> {
    rpc: SolanaClient,
    collect: Collect<'a>,
}

impl<'a> SolanaSource<'a> {
    pub(in crate::sccp) fn new(rpc: SolanaClient, torii: &'a BlockingClient) -> Self {
        Self {
            rpc,
            collect: Box::new(move |request| {
                torii
                    .sccp()
                    .solana_attestation(request)
                    .map_err(|error| error.to_string())
            }),
        }
    }

    fn finalized_step(&self, late: u64) -> std::result::Result<Option<u64>, BuildError> {
        let clock = self.rpc.clock_seconds().map_err(BuildError::Rpc)?;
        Ok(newest_clock(clock.saturating_sub(late)))
    }
}

/// The attested record, if the committee answered for this account and nothing else.
fn same_record(
    program: &[u8; 32],
    data: &[u8],
    answer: SolanaAttestedV1,
) -> std::result::Result<SccpSourceProofV1, BuildError> {
    match answer {
        SolanaAttestedV1::Record(proof) if proof.program == *program && proof.record == data => {
            Ok(SccpSourceProofV1::Solana(proof))
        }
        _ => Err(BuildError::Inconsistent(
            "the committee attested something else".into(),
        )),
    }
}

impl SourceSelection for SolanaSource<'_> {
    fn selections(&self) -> usize {
        self.rpc.transport().endpoints().selections()
    }

    fn selection(&self) -> usize {
        self.rpc.transport().endpoints().selection()
    }

    fn select(&self, index: usize) {
        self.rpc.transport().endpoints().select(index);
    }
}

impl SourceChainBuilder for SolanaSource<'_> {
    fn network(&self) -> SccpNetworkV1 {
        SccpNetworkV1::SolanaMainnet
    }

    fn bootstrap(
        &self,
    ) -> std::result::Result<iroha::data_model::sccp::light_client::SccpLcBootstrapV1, BuildError>
    {
        let genesis_hash = self.rpc.genesis_hash().map_err(BuildError::Rpc)?;
        let seconds = self
            .finalized_step(SETTLED_SECONDS)?
            .ok_or_else(|| BuildError::NotServed("Solana's clock has not started".into()))?;
        SccpLcBootstrapDataV1::Solana(SolanaLcBootstrapV1 {
            cluster: SolanaClusterV1 { genesis_hash },
            seconds,
        })
        .to_bootstrap()
        .map_err(|error| BuildError::Inconsistent(error.to_string()))
    }

    fn advance(
        &self,
        head: &SccpLcHeadV1,
        _: AdvanceBudgetV1,
    ) -> std::result::Result<SccpLcAdvanceBytesV1, BuildError> {
        // A height of Solana's light client is a second of its clock.
        let seconds = self
            .finalized_step(SETTLED_SECONDS)?
            .filter(|seconds| *seconds > head.latest_finalized.source_height)
            .ok_or_else(|| BuildError::UpToDate("no later step of Solana's clock".into()))?;
        match (self.collect)(&SolanaAttestationRequestV1::Clock { seconds }) {
            Ok(SolanaAttestedV1::Clock(advance)) if advance.seconds == seconds => {
                SccpLcAdvanceV1::Solana(advance)
                    .to_bytes()
                    .map_err(|error| BuildError::Inconsistent(error.to_string()))
            }
            Ok(_) => Err(BuildError::Inconsistent(
                "the committee attested something else".into(),
            )),
            Err(reason) => Err(BuildError::NotServed(reason)),
        }
    }

    fn evidence(
        &self,
        event: &SourceEventRefV1,
        _: &dyn TairaLightClientView,
        _: u64,
    ) -> std::result::Result<SourceEvidenceV1, BuildError> {
        let SourceEventRefV1::Solana {
            program,
            route,
            record,
        } = event
        else {
            return Err(BuildError::Inconsistent("not a Solana event".into()));
        };
        let account = self
            .rpc
            .account(record)
            .map_err(BuildError::Rpc)?
            .filter(|account| account.owner == *program)
            .ok_or_else(|| {
                BuildError::NotServed(format!(
                    "the route's program has no finalized account at {}",
                    address::encode(record)
                ))
            })?;
        let written_by = SolanaRecordV1::parse(&account.data)
            .map_err(|error| BuildError::Inconsistent(error.to_string()))?
            .route;
        if written_by != *route {
            return Err(BuildError::Inconsistent(
                "the record belongs to another route".into(),
            ));
        }
        let answer = (self.collect)(&SolanaAttestationRequestV1::Record { address: *record })
            .map_err(BuildError::NotServed)?;
        Ok(SourceEvidenceV1 {
            backfills: Vec::new(),
            proof: same_record(program, &account.data, answer)?
                .to_bytes()
                .map_err(|error| BuildError::Inconsistent(error.to_string()))?,
        })
    }
}

/// The payload of the burn that `record` holds, whichever route of `program` wrote it, with the
/// address of that route.
pub(in crate::sccp) fn burned_payload(
    rpc: &SolanaClient,
    program: &[u8; 32],
    record: &[u8; 32],
) -> Result<([u8; 32], Vec<u8>)> {
    let account = rpc
        .account(record)?
        .filter(|account| account.owner == *program)
        .ok_or_else(|| {
            eyre!(
                "the route's program has no finalized account at {}",
                address::encode(record)
            )
        })?;
    let SolanaRecordV1 {
        route,
        event: SolanaEventV1::Burn { payload, .. },
        ..
    } = SolanaRecordV1::parse(&account.data)?
    else {
        return Err(eyre!("{} records no burn", address::encode(record)));
    };
    Ok((route, payload.to_vec()))
}

#[cfg(test)]
mod tests {
    use iroha_sccp::solana::{
        attestation::SolanaAttestationV1,
        proof::{SolanaLcAdvanceV1, SolanaSourceProofV1},
    };

    use super::*;

    #[test]
    fn only_the_account_that_the_wallet_read_counts() {
        let attestation = SolanaAttestationV1 {
            generation: 3,
            signers: 7,
            signature: [2; 96],
        };
        let proof = SolanaSourceProofV1 {
            program: [4; 32],
            record: vec![1, 2, 3],
            attestation,
        };
        let answer = || SolanaAttestedV1::Record(proof.clone());
        assert!(matches!(
            same_record(&[4; 32], &[1, 2, 3], answer()),
            Ok(SccpSourceProofV1::Solana(found)) if found == proof
        ));
        assert!(same_record(&[5; 32], &[1, 2, 3], answer()).is_err());
        assert!(same_record(&[4; 32], &[1, 2, 4], answer()).is_err());
        let clock = SolanaAttestedV1::Clock(SolanaLcAdvanceV1 {
            seconds: 600,
            attestation,
        });
        assert!(same_record(&[4; 32], &[1, 2, 3], clock).is_err());
    }
}
