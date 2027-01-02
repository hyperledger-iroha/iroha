//! A Solana route's program and bridge account, as finalized state shows them.

use iroha_data_model::{bridge::SccpNetworkV1, sccp::deployment::SccpSolanaDeploymentV1};
use iroha_sccp::v1::solana_bridge::{SOLANA_BRIDGE_BYTES, SolanaBridgeStateV1};
use sha2::{Digest as _, Sha256};

use super::{SolanaAccount, SolanaClient, base58};
use crate::{RpcError, http::invalid_response};

const LOADER: &str = "BPFLoaderUpgradeab1e11111111111111111111111";
const CLOCK: &str = "SysvarC1ock11111111111111111111111111111111";
const SYSVARS: &str = "Sysvar1111111111111111111111111111111111111";
/// Bytes of an executable account: its kind and the address of its program data.
const PROGRAM_BYTES: usize = 36;
/// Bytes of a program data account before the program: its kind, slot and upgrade authority.
const PROGRAM_HEAD_BYTES: usize = 45;
/// Bytes read of a program data account. The SCCP program takes a third of it.
const MAX_PROGRAM_BYTES: usize = 700_000;
/// Offset of the Unix time in the clock account.
const CLOCK_TIME: usize = 32;

/// A bridge account and the time of its cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaBridgeObservation {
    /// Content of the bridge account.
    pub state: SolanaBridgeStateV1,
    /// The clock that the program reads, in milliseconds.
    pub now_ms: u64,
}

fn named(text: &str) -> Result<[u8; 32], RpcError> {
    base58::decode_key(text).ok_or_else(|| invalid_response("a Solana address is malformed"))
}

/// The data of `account`, if `owner` owns it.
fn owned<'a>(account: Option<&'a SolanaAccount>, owner: &[u8; 32]) -> Option<&'a [u8]> {
    account
        .filter(|account| account.owner == *owner)
        .map(|account| account.data.as_slice())
}

impl SolanaClient {
    /// The bridge of `deployment` on `network` and the cluster time, both from one finalized
    /// slot.
    ///
    /// # Errors
    /// Any transport failure, or the account is not the bridge that the deployment names.
    pub fn bridge(
        &self,
        network: SccpNetworkV1,
        deployment: &SccpSolanaDeploymentV1,
    ) -> Result<SolanaBridgeObservation, RpcError> {
        let accounts =
            self.accounts(&[deployment.bridge, named(CLOCK)?], SOLANA_BRIDGE_BYTES + 1)?;
        let [bridge, clock] = accounts.as_slice() else {
            return Err(invalid_response("getMultipleAccounts skips accounts"));
        };
        let state = owned(bridge.as_ref(), &deployment.program)
            .and_then(|data| SolanaBridgeStateV1::decode(network, data))
            .filter(|state| state.args.address(&deployment.program) == Some(deployment.bridge))
            .ok_or_else(|| {
                invalid_response(format!(
                    "{} is no bridge of the Solana program {}",
                    base58::encode(&deployment.bridge),
                    base58::encode(&deployment.program)
                ))
            })?;
        let now_ms = owned(clock.as_ref(), &named(SYSVARS)?)
            .and_then(|data| data.get(CLOCK_TIME..)?.first_chunk())
            .and_then(|seconds| u64::try_from(i64::from_le_bytes(*seconds)).ok())
            .and_then(|seconds| seconds.checked_mul(1_000))
            .ok_or_else(|| invalid_response("the Solana clock is malformed"))?;
        Ok(SolanaBridgeObservation { state, now_ms })
    }

    /// Check that the program of `deployment` has the pinned bytes and that nobody can change
    /// them.
    ///
    /// # Errors
    /// Any transport failure, or another program.
    pub fn check_program(&self, deployment: &SccpSolanaDeploymentV1) -> Result<(), RpcError> {
        let refuse = |reason: &str| {
            invalid_response(format!(
                "the Solana program {} {reason}",
                base58::encode(&deployment.program)
            ))
        };
        let loader = named(LOADER)?;
        let program = self.accounts(&[deployment.program], PROGRAM_BYTES + 1)?;
        let data_address = program
            .first()
            .and_then(|account| owned(account.as_ref(), &loader))
            .and_then(|data| data.strip_prefix(&2_u32.to_le_bytes()))
            .and_then(|address| <[u8; 32]>::try_from(address).ok())
            .ok_or_else(|| refuse("does not exist"))?;
        let data = self.accounts(&[data_address], MAX_PROGRAM_BYTES)?;
        let (head, code) = data
            .first()
            .and_then(|account| owned(account.as_ref(), &loader))
            .and_then(|data| data.split_at_checked(PROGRAM_HEAD_BYTES))
            .filter(|(head, _)| head.starts_with(&3_u32.to_le_bytes()))
            .ok_or_else(|| refuse("has no code"))?;
        if head[12] != 0 {
            return Err(refuse("still has an upgrade authority"));
        }
        let length = code
            .iter()
            .rposition(|byte| *byte != 0)
            .map_or(0, |last| last + 1);
        if Sha256::digest(&code[..length])[..] != deployment.program_hash {
            return Err(refuse("differs from the registered one"));
        }
        Ok(())
    }
}
